//! Benchmark: the clustering engine (`Keyer::key`, `Distance::distance`,
//! `cluster_column`, `cluster_column_knn`) over the generated grids.
//!
//! Grid construction (generation) happens once per size outside the
//! timed routines; only the clustering computation is timed.
//!
//! Cases exercised:
//! - `Keyer::key` on the `name` column values (fingerprint and n-gram
//!   fingerprint) at 10K rows — micro-level keyer throughput;
//! - `Distance::distance` on pairs of name values (Levenshtein) at 10K
//!   rows — micro-level distance throughput;
//! - `cluster_column` with the fingerprint keyer on `name` (high
//!   cardinality) and on `city` (12 distinct values — many collisions)
//!   at 10K/100K/1M rows;
//! - `cluster_column_knn` with the Levenshtein distance on `name` at
//!   10K/100K rows, with the default-style blocking (first 6 chars)
//!   and with blocking disabled (the quadratic worst case, 10K only).
//!
//! Size caveat: kNN clustering is quadratic within a block, and the
//! generated `name` column's first-6-char blocks grow linearly with
//! row count, so 1M-row kNN cases would take minutes per iteration.
//! `cluster_column` (hash-based key collision) is linear and runs at
//! all sizes.

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use refine_bench::datagen;
use refiners_core::{cluster_column, cluster_column_knn, Distance, Grid, Keyer};
use refiners_core::{import_csv, CsvOptions};

/// Builds a single-column `name` grid from datagen surnames via the CSV
/// importer (surnames contain no commas or newlines, so no quoting is
/// produced). Used by the appended JaroWinkler/SorensenDice full-path
/// kNN cases.
fn surname_grid(count: usize) -> Grid {
    let mut csv = String::from("name\n");
    for surname in datagen::generate_surnames(count) {
        csv.push_str(&surname);
        csv.push('\n');
    }
    import_csv(&csv, &CsvOptions::default()).expect("surname CSV must import cleanly")
}

fn bench_clustering(c: &mut Criterion) {
    let mut group = c.benchmark_group("clustering");
    group.sample_size(10);

    // Micro-level: keyer and distance throughput over the name column.
    {
        let grid: Grid = datagen::generate_grid(datagen::SIZES[0]);
        let names: Vec<String> = grid
            .rows()
            .iter()
            .map(|r| {
                r.get(datagen::COL_NAME)
                    .expect("row width invariant")
                    .value()
                    .to_string()
            })
            .collect();
        group.bench_function("keyer_fingerprint_10k", |b| {
            b.iter(|| {
                for n in &names {
                    std::hint::black_box(Keyer::Fingerprint.key(n));
                }
            })
        });
        group.bench_function("keyer_ngram_10k", |b| {
            b.iter(|| {
                for n in &names {
                    std::hint::black_box(Keyer::NGramFingerprint(2).key(n));
                }
            })
        });
        group.bench_function("distance_levenshtein_10k", |b| {
            b.iter(|| {
                for pair in names.chunks(2) {
                    if pair.len() == 2 {
                        std::hint::black_box(Distance::Levenshtein.distance(&pair[0], &pair[1]));
                    }
                }
            })
        });
    }

    // Key-collision clustering: linear, all sizes.
    for rows in datagen::SIZES {
        let grid: Grid = datagen::generate_grid(rows);
        group.bench_with_input(
            BenchmarkId::new("cluster_column_fingerprint_name", rows),
            &grid,
            |b, g| b.iter(|| cluster_column(g, datagen::COL_NAME, &Keyer::Fingerprint).unwrap()),
        );
        group.bench_with_input(
            BenchmarkId::new("cluster_column_fingerprint_city", rows),
            &grid,
            |b, g| b.iter(|| cluster_column(g, datagen::COL_CITY, &Keyer::Fingerprint).unwrap()),
        );
    }

    // Nearest-neighbor clustering: quadratic within blocks, 10K/100K only.
    for rows in [10_000usize, 100_000] {
        let grid: Grid = datagen::generate_grid(rows);
        group.bench_with_input(
            BenchmarkId::new("cluster_column_knn_levenshtein_name_block6", rows),
            &grid,
            |b, g| {
                b.iter(|| {
                    cluster_column_knn(g, datagen::COL_NAME, &Distance::Levenshtein, 0.2, 6)
                        .unwrap()
                })
            },
        );
    }

    // Quadratic worst case (no blocking): 10K rows only.
    {
        let grid: Grid = datagen::generate_grid(datagen::SIZES[0]);
        group.bench_function("cluster_column_knn_levenshtein_name_noblock_10k", |b| {
            b.iter(|| {
                cluster_column_knn(&grid, datagen::COL_NAME, &Distance::Levenshtein, 0.2, 0)
                    .unwrap()
            })
        });
    }

    // ----- Full-path kNN for the strsim distances (appended groups;
    // every existing case above is byte-identical) -----
    // JaroWinkler/SorensenDice still call strsim per pair inside
    // cluster_column_knn (knn_pair_links' `other` arm); the existing
    // kNN cases cover only Levenshtein (banded DP). These groups
    // exercise the complete path — dedup, blocking, pairwise strsim,
    // linking — for both distances.
    //
    // Closure-capture note (standing pre-report check): loop bindings
    // are `label`/`d`/`rows`/`count`; no binding is named `a` or `b`;
    // Bencher params stay `b` and are used only as `b.iter(...)`.

    // (a) Mirror of the existing Levenshtein kNN cases on the same
    // datagen grid name column: blocked (block 6) at 10K/100K rows,
    // unblocked (block 0) at 10K rows, max_distance 0.2 — same data,
    // sizes, and thresholds, so the numbers compare directly against
    // the Levenshtein cases above.
    for (label, d) in [
        ("jaro_winkler", Distance::JaroWinkler),
        ("sorensen_dice", Distance::SorensenDice),
    ] {
        for rows in [10_000usize, 100_000] {
            let grid: Grid = datagen::generate_grid(rows);
            group.bench_with_input(
                BenchmarkId::new(format!("cluster_column_knn_{label}_name_block6"), rows),
                &grid,
                |b, g| {
                    b.iter(|| cluster_column_knn(g, datagen::COL_NAME, &d, 0.2, 6).unwrap())
                },
            );
        }
        {
            // Quadratic worst case, mirroring the Levenshtein unblocked
            // case: 10K rows only.
            let grid: Grid = datagen::generate_grid(datagen::SIZES[0]);
            let name = format!("cluster_column_knn_{label}_name_noblock_10k");
            group.bench_function(&name, |b| {
                b.iter(|| cluster_column_knn(&grid, datagen::COL_NAME, &d, 0.2, 0).unwrap())
            });
        }
    }

    // (b) The same full path over datagen surnames (generate_surnames)
    // via a single-column CSV-imported grid. NOTE: generate_surnames
    // yields only ~160 distinct values (80 base + 80 hyphenated
    // variants), so kNN dedup collapses large inputs to the same
    // ~160-value pairwise workload — these cases price the full path
    // (dedup map construction scales with row count) at a fixed modest
    // distinct count rather than scaling the pairwise loop. Blocked at
    // 1K/10K rows, unblocked at 1K rows (the quadratic worst case).
    for (label, d) in [
        ("jaro_winkler", Distance::JaroWinkler),
        ("sorensen_dice", Distance::SorensenDice),
    ] {
        for count in [1_000usize, 10_000] {
            let grid = surname_grid(count);
            group.bench_with_input(
                BenchmarkId::new(format!("cluster_column_knn_{label}_surnames_block6"), count),
                &grid,
                |b, g| b.iter(|| cluster_column_knn(g, 0, &d, 0.2, 6).unwrap()),
            );
        }
        {
            let grid = surname_grid(1_000);
            let name = format!("cluster_column_knn_{label}_surnames_noblock_1k");
            group.bench_function(&name, |b| {
                b.iter(|| cluster_column_knn(&grid, 0, &d, 0.2, 0).unwrap())
            });
        }
    }

    group.finish();
}

criterion_group!(benches, bench_clustering);
criterion_main!(benches);
