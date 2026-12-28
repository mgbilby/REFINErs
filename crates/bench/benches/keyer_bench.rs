//! Benchmark: phonetic and fingerprint keyer encode throughput
//! (`Keyer::key`) over a realistic surname dataset — feeds the
//! side-by-side clustering comparison against OpenRefine.
//!
//! Dataset: [`datagen::generate_surnames`] — 1000 deterministic
//! surnames drawn from a hand-built base of 80 German umlaut-heavy
//! names plus international diacritic cases (García, Dvořák, Łukasik,
//! Živković, …), every seventh a hyphenated double name. The umlaut
//! and diacritic cases are what distinguish the phonetic keyers; the
//! generated dataset's ASCII names would not exercise them.
//!
//! Cases (one group per keyer, all over the same vector):
//! - `fingerprint` / `ngram_fingerprint` — also benched in
//!   `cluster_bench` over the generated dataset's 10K ASCII names;
//!   repeated here over the surname vector so all five keyers are
//!   directly comparable side by side;
//! - `cologne` — Cologne phonetics (Kölner Phonetik);
//! - `daitch_mokotoff` — Daitch-Mokotoff Soundex (first code);
//! - `beider_morse` — Beider-Morse (generic name type, approx rules,
//!   first phoneme).
//!
//! Throughput is names/sec (`Throughput::Elements`). Each timed
//! iteration encodes the whole vector; the per-name key is
//! `black_box`ed so nothing is optimized away.
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench keyer_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode).

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::Keyer;

/// The keyers benched, in side-by-side order.
const KEYERS: [(&str, Keyer); 6] = [
    ("fingerprint", Keyer::Fingerprint),
    ("ngram_fingerprint", Keyer::NGramFingerprint(2)),
    ("cologne", Keyer::Cologne),
    ("daitch_mokotoff", Keyer::DaitchMokotoff),
    ("beider_morse", Keyer::BeiderMorse),
    ("metaphone3", Keyer::Metaphone3),
];

fn bench_keyers(c: &mut Criterion) {
    let names = datagen::generate_surnames(1_000);
    let mut group = c.benchmark_group("keyer_encode");
    group.throughput(Throughput::Elements(names.len() as u64));

    for (name, keyer) in KEYERS {
        group.bench_function(name, |b| {
            b.iter(|| {
                for n in &names {
                    std::hint::black_box(keyer.key(n));
                }
            })
        });
    }
    group.finish();
}

criterion_group!(benches, bench_keyers);
criterion_main!(benches);
