//! Benchmark: strsim-backed string-distance costs on name-like data —
//! the remaining per-pair strsim hot path plus reference measurements.
//!
//! Context (cluster.rs): the kNN Levenshtein path was already optimized
//! away from per-pair strsim (dedup + length pre-filter + banded DP with
//! early abandon, bit-identical, pinned by
//! `knn_optimized_matches_reference`). The distances still calling
//! strsim per pair are **JaroWinkler and SorensenDice**
//! (`knn_pair_links`'s `other => other.distance(...)` arm), and they are
//! user-facing in the app (state.rs offers all three kNN distances).
//! `cluster_bench` benches only Levenshtein kNN, so those two paths had
//! no kNN-style coverage — this target fills that gap.
//!
//! Cases (strsim-only; the candidate-crate column is deferred until a
//! wasm32 check of any candidate crate exists — see the turn-30
//! research report):
//! - `knn_pairwise_strsim` — JaroWinkler / SorensenDice pairwise loops
//!   over datagen surnames at 1K/10K pairs, calling `Distance::distance`
//!   per pair exactly as `knn_pair_links` does for these distances.
//! - `distance_micro` — `Distance::distance` per-call cost for all
//!   three distances on three name-like pair kinds (identical /
//!   one-edit / dissimilar), one pair per iteration.
//! - `levenshtein_full_reference` — **reference measurement, clearly
//!   labeled**: full-distance Levenshtein pairs with no band, no early
//!   abandon, and per-call allocation — i.e. what the kNN banded path
//!   avoids. Two sub-cases: `full_normalized` (`Distance::Levenshtein`
//!   — the exact semantics the banded path replicates) and
//!   `full_edit_distance_grel` ([`levenshtein_distance`], GREL
//!   semantics: inputs preprocessed trim → strip punctuation/control →
//!   collapse whitespace → lowercase, then the raw edit count).
//!
//! Data: [`datagen::generate_surnames`] (umlaut/diacritic-rich,
//! deterministic); pairs are consecutive `chunks(2)`, mirroring
//! cluster_bench's pair formation. Consecutive pairs always draw
//! distinct base surnames, so no identical-pair short-circuit skews
//! the loops.
//!
//! Throughput: pairs/sec (`Throughput::Elements`) for the loop groups;
//! calls/sec (Elements(1)) for the micro group.
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench distance_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::{levenshtein_distance, Distance};

/// (bench name, distance, s1, s2) — per-call micro cases on name-like
/// pairs: identical, one-edit (real-world spelling variant), and
/// dissimilar.
const MICRO: [(&str, Distance, &str, &str); 9] = [
    ("levenshtein_identical", Distance::Levenshtein, "Müller", "Müller"),
    ("levenshtein_one_edit", Distance::Levenshtein, "Schmidt", "Schmitt"),
    ("levenshtein_dissimilar", Distance::Levenshtein, "Müller", "Schneider"),
    ("jaro_winkler_identical", Distance::JaroWinkler, "Müller", "Müller"),
    ("jaro_winkler_one_edit", Distance::JaroWinkler, "Schmidt", "Schmitt"),
    ("jaro_winkler_dissimilar", Distance::JaroWinkler, "Müller", "Schneider"),
    ("sorensen_dice_identical", Distance::SorensenDice, "Müller", "Müller"),
    ("sorensen_dice_one_edit", Distance::SorensenDice, "Schmidt", "Schmitt"),
    ("sorensen_dice_dissimilar", Distance::SorensenDice, "Müller", "Schneider"),
];

/// Pairwise loop over consecutive surname pairs, calling `f` per pair
/// (the `knn_pair_links` inner-computation pattern for the strsim
/// distances). Shared by the loop groups.
fn pairwise_loop(names: &[String], f: impl Fn(&str, &str) -> f64) -> f64 {
    let mut acc = 0.0;
    for pair in names.chunks(2) {
        if pair.len() == 2 {
            acc += std::hint::black_box(f(&pair[0], &pair[1]));
        }
    }
    acc
}

fn bench_distance(c: &mut Criterion) {
    // ----- kNN-style pairwise loops: the remaining strsim hot path -----
    let mut group = c.benchmark_group("knn_pairwise_strsim");
    group.sample_size(10);
    for pairs in [1_000usize, 10_000] {
        let names = datagen::generate_surnames(2 * pairs);
        for (label, d) in [
            ("jaro_winkler", Distance::JaroWinkler),
            ("sorensen_dice", Distance::SorensenDice),
        ] {
            group.throughput(Throughput::Elements(pairs as u64));
            group.bench_with_input(BenchmarkId::new(label, pairs), &names, |b, names| {
                b.iter(|| pairwise_loop(names, |s1, s2| d.distance(s1, s2)))
            });
        }
    }
    group.finish();

    // ----- per-call micro cost, all three distances -----
    // NOTE: pair bindings are named s1/s2 and the Bencher parameter is
    // named `bencher` — a pair binding named `b` would be shadowed by
    // the Bencher parameter inside the closure (E0308 class).
    let mut group = c.benchmark_group("distance_micro");
    group.throughput(Throughput::Elements(1)); // calls/sec
    for (name, d, s1, s2) in MICRO {
        group.bench_function(name, |bencher| {
            bencher.iter(|| std::hint::black_box(d.distance(s1, s2)))
        });
    }
    group.finish();

    // ----- reference: full-distance Levenshtein, no band -----
    // What knn_pair_links' banded path avoids: full DP per pair, no
    // early abandon, per-call allocation inside strsim.
    let mut group = c.benchmark_group("levenshtein_full_reference");
    group.sample_size(10);
    for pairs in [1_000usize, 10_000] {
        let names = datagen::generate_surnames(2 * pairs);
        group.throughput(Throughput::Elements(pairs as u64));
        group.bench_with_input(
            BenchmarkId::new("full_normalized", pairs),
            &names,
            |b, names| {
                b.iter(|| {
                    pairwise_loop(names, |s1, s2| Distance::Levenshtein.distance(s1, s2))
                })
            },
        );
        group.bench_with_input(
            BenchmarkId::new("full_edit_distance_grel", pairs),
            &names,
            |b, names| {
                b.iter(|| {
                    let mut acc = 0usize;
                    for pair in names.chunks(2) {
                        if pair.len() == 2 {
                            acc += std::hint::black_box(levenshtein_distance(&pair[0], &pair[1]));
                        }
                    }
                    acc
                })
            },
        );
    }
    group.finish();
}

criterion_group!(benches, bench_distance);
criterion_main!(benches);
