//! Benchmark: `refiners_core::text_facet` and `refiners_core::numeric_facet`
//! over the generated grids at 10K / 100K / 1M rows.
//!
//! Grid construction (generation + import) happens once per size outside
//! the timed routines; only the facet computation is timed.
//!
//! Columns exercised:
//! - `text_facet` on `name` (high cardinality: 40x40 base names plus
//!   padded/uppercased variants) and on `city` (12 distinct values —
//!   the low-cardinality case);
//! - `numeric_facet` on `age` (numeric with blanks) and on `score`
//!   (numeric with blanks AND non-numeric "N/A" strings, exercising the
//!   non-numeric counting path).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use refine_bench::datagen;
use refiners_core::{numeric_facet, text_facet, Grid};
use refiners_core::{blank_facet, duplicates_facet, text_length_facet, word_facet};
use refiners_core::judgment_facet;
use refiners_core::recon::{Recon, ReconCandidate, ReconJudgment};
use refiners_core::{best_score_facet, cross_column_search};
use refiners_core::{flag_facet, star_facet};

fn bench_facets(c: &mut Criterion) {
    let mut group = c.benchmark_group("facets");
    group.sample_size(10);
    for rows in datagen::SIZES {
        let grid: Grid = datagen::generate_grid(rows);
        group.bench_with_input(BenchmarkId::new("text_facet_name", rows), &grid, |b, g| {
            b.iter(|| text_facet(g, datagen::COL_NAME).unwrap())
        });
        group.bench_with_input(BenchmarkId::new("text_facet_city", rows), &grid, |b, g| {
            b.iter(|| text_facet(g, datagen::COL_CITY).unwrap())
        });
        group.bench_with_input(BenchmarkId::new("numeric_facet_age", rows), &grid, |b, g| {
            b.iter(|| numeric_facet(g, datagen::COL_AGE).unwrap())
        });
        group.bench_with_input(BenchmarkId::new("numeric_facet_score", rows), &grid, |b, g| {
            b.iter(|| numeric_facet(g, datagen::COL_SCORE).unwrap())
        });
    }
    group.finish();

    // ----- Patch-0014 facet types (appended groups; every existing
    // case above is byte-identical) -----
    // blank_facet / duplicates_facet / word_facet / text_length_facet
    // (facet.rs, re-exported at the crate root) had no bench coverage.
    // Column choices: blank_facet on name (null every 17th row — the
    // null vs empty-string vs non-blank distinction), duplicates_facet
    // on city (12 distinct values over 10K+ rows — the high-duplicate
    // case; nulls excluded by the facet), word_facet and
    // text_length_facet on name (two words per name; varied lengths
    // including the padded/uppercased variants).
    //
    // Closure-capture note (standing pre-report check): loop binding
    // is `rows`; no binding is named `a` or `b`; Bencher params stay
    // `b` and are used only as `b.iter(...)`. Each facet type gets its
    // own group with from_parameter sizes — no id collision with the
    // existing "facets" group or with each other.
    {
        let mut group = c.benchmark_group("blank_facet");
        group.sample_size(10);
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, g| {
                b.iter(|| blank_facet(g, datagen::COL_NAME).unwrap())
            });
        }
        group.finish();
    }
    {
        let mut group = c.benchmark_group("duplicates_facet");
        group.sample_size(10);
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, g| {
                b.iter(|| duplicates_facet(g, datagen::COL_CITY).unwrap())
            });
        }
        group.finish();
    }
    {
        let mut group = c.benchmark_group("word_facet");
        group.sample_size(10);
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, g| {
                b.iter(|| word_facet(g, datagen::COL_NAME).unwrap())
            });
        }
        group.finish();
    }
    {
        let mut group = c.benchmark_group("text_length_facet");
        group.sample_size(10);
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, g| {
                b.iter(|| text_length_facet(g, datagen::COL_NAME).unwrap())
            });
        }
        group.finish();
    }

    // ----- Judgment facets (appended group; every existing case above
    // is byte-identical) -----
    // judgment_facet (facet.rs:207) had no bench coverage (parity.md
    // "Unbenched headless surface": judgment facets). It counts recon
    // judgment states per column, so the fixture attaches recon data
    // with all four judgment states cycling across rows (see
    // attach_judgments below) — without recon data every cell would
    // count as None and the facet would measure almost nothing.
    //
    // Borrow check (standing checks, E0499 lesson): self-contained
    // block — judgment_group is created AND finished inside its `{ }`
    // scope, after every earlier group in this fn has finished (the
    // fn-level "facets" group and the four patch-0014 blocks), so no
    // two criterion groups are ever live from the same &mut Criterion.
    // Distinct binding name per standing checks.
    //
    // Closure-capture note (standing pre-report check): loop binding
    // is `rows`; no binding is named `a` or `b`; Bencher params stay
    // `b` and are used only as `b.iter(...)`. from_parameter ids
    // inside their own group — no collision with the groups above.
    {
        let mut judgment_group = c.benchmark_group("judgment_facets");
        judgment_group.sample_size(10);
        for rows in datagen::SIZES {
            let mut grid = datagen::generate_grid(rows);
            attach_judgments(&mut grid, datagen::COL_NAME);
            judgment_group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, g| {
                b.iter(|| judgment_facet(g, datagen::COL_NAME).unwrap())
            });
        }
        judgment_group.finish();
    }

    // ----- best_score_facet (appended group; every existing case above
    // is byte-identical) -----
    // best_score_facet (facet.rs:273, delegates to
    // best_score_facet_with_buckets with DEFAULT_BUCKET_COUNT) had no
    // bench coverage. It histograms the BEST (first) candidate's recon
    // score per cell, so the fixture attaches scored candidates via
    // attach_scored_candidates() below: best-candidate scores vary per
    // row (row % 97) so the histogram has real spread, and every 11th
    // row is left without recon data to exercise the null-count path.
    // Tier-2 follow-up per main-session ruling. No Throughput import —
    // consistent with this file's existing groups.
    //
    // Borrow check (standing checks, E0499 lesson): self-contained
    // block — score_group is created AND finished inside its `{ }`
    // scope after judgment_group has finished, so no two criterion
    // groups are ever live from the same &mut Criterion.
    //
    // Closure-capture note (standing pre-report check): loop binding
    // is `rows`; no binding is named `a` or `b`; Bencher params stay
    // `b` and are used only as `b.iter(...)`. from_parameter ids inside
    // their own group namespace.
    {
        let mut score_group = c.benchmark_group("best_score_facet");
        score_group.sample_size(10);
        for rows in datagen::SIZES {
            let mut grid = datagen::generate_grid(rows);
            attach_scored_candidates(&mut grid, datagen::COL_NAME);
            score_group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, g| {
                b.iter(|| best_score_facet(g, datagen::COL_NAME).unwrap())
            });
        }
        score_group.finish();
    }

    // ----- cross_column_search (appended group; every existing case
    // above is byte-identical) -----
    // cross_column_search (facet.rs:344) — pure multi-column substring
    // search returning (row, col, value) triples — had no bench
    // coverage. Tier-2 follow-up per main-session ruling. Query
    // "smith" matches the name column (LAST[0] = "smith", roughly 1/40
    // of names plus padded/uppercased variants); no fixture needed
    // beyond the datagen grid. Returns a Vec directly (infallible), so
    // no unwrap.
    //
    // Borrow check (standing checks, E0499 lesson): self-contained
    // block, created and finished inside its scope after score_group
    // has finished.
    //
    // Closure-capture note (standing pre-report check): loop binding
    // is `rows`; no binding is named `a` or `b`; Bencher params stay
    // `b` and are used only as `b.iter(...)`.
    {
        let mut search_group = c.benchmark_group("cross_column_search");
        search_group.sample_size(10);
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            search_group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, g| {
                b.iter(|| cross_column_search(g, "smith"))
            });
        }
        search_group.finish();
    }

    // ----- star_flag_facets (appended group; every existing case above
    // is byte-identical) -----
    // star_facet / flag_facet (facet.rs:710/:738) are row-level facets
    // (no column index) over the reserved row-metadata state — distinct
    // from judgment_facet (recon per-column) benched in the
    // judgment_facets group above, so no coverage overlap. Fixture:
    // datagen::generate_flagged_grid (every 3rd row flagged, every 5th
    // starred) so both facets get non-trivial counts.
    //
    // Borrow check (standing checks, E0499 lesson): self-contained
    // block — star_flag_group is created AND finished inside its `{ }`
    // scope, after every earlier group in this fn has finished, so no
    // two criterion groups are ever live from the same &mut Criterion.
    // Distinct binding name per standing checks.
    //
    // Closure-capture note (standing pre-report check): loop binding is
    // `rows`; no binding is named `a` or `b`; Bencher params stay `b`
    // and are used only as `b.iter(...)`; grid binding is `g` inside
    // the closures. Ids are BenchmarkId::new("star_facet"/"flag_facet",
    // rows) inside their own group namespace — no collision with the
    // from_parameter ids in the groups above.
    {
        let mut star_flag_group = c.benchmark_group("star_flag_facets");
        star_flag_group.sample_size(10);
        for rows in datagen::SIZES {
            let grid = datagen::generate_flagged_grid(rows);
            star_flag_group.bench_with_input(
                BenchmarkId::new("star_facet", rows),
                &grid,
                |b, g| b.iter(|| star_facet(g)),
            );
            star_flag_group.bench_with_input(
                BenchmarkId::new("flag_facet", rows),
                &grid,
                |b, g| b.iter(|| flag_facet(g)),
            );
        }
        star_flag_group.finish();
    }
}

criterion_group!(benches, bench_facets);
criterion_main!(benches);

/// Attaches recon data with cycling judgments to every cell of `col`
/// (appended helper for the judgment_facets group): None, Matched,
/// New and Error cycle across rows so all four judgment states are
/// exercised, with a matched candidate for Matched/New, a scored
/// candidate list on every cell, and an error message for Error.
/// ReconJudgment is Copy (recon.rs:124), so the match arms can reuse
/// the binding freely.
fn attach_judgments(grid: &mut Grid, col: usize) {
    for row in 0..grid.len() {
        let candidate = ReconCandidate {
            id: format!("Q{row}"),
            name: format!("candidate {row}"),
            types: vec!["Q5".to_string()],
            score: 75.0,
        };
        let recon = Recon {
            judgment: match row % 4 {
                0 => ReconJudgment::None,
                1 => ReconJudgment::Matched,
                2 => ReconJudgment::New,
                _ => ReconJudgment::Error,
            },
            matched: if matches!(row % 4, 1 | 2) {
                Some(candidate.clone())
            } else {
                None
            },
            candidates: vec![candidate],
            service: "https://bench.example/recon".to_string(),
            error: if row % 4 == 3 {
                Some("bench error".to_string())
            } else {
                None
            },
        };
        grid.row_mut(row)
            .unwrap()
            .get_mut(col)
            .unwrap()
            .set_recon(Some(recon));
    }
}

/// Attaches recon data with per-row-varying candidate scores to cells
/// of `col` (appended helper for the best_score_facet group): the
/// first (best) candidate's score cycles through 0..97 so the score
/// histogram has real spread, a second lower-scored candidate is
/// present on every reconciled cell, and every 11th row is left
/// without recon data to exercise the null-count path. Cells keep
/// their datagen values; only recon data is attached.
fn attach_scored_candidates(grid: &mut Grid, col: usize) {
    for row in 0..grid.len() {
        if row % 11 == 0 {
            continue; // no recon data — exercises the null-count path
        }
        let recon = Recon {
            judgment: ReconJudgment::None,
            matched: None,
            candidates: vec![
                ReconCandidate {
                    id: format!("Q{row}a"),
                    name: format!("candidate {row} a"),
                    types: vec!["Q5".to_string()],
                    score: (row % 97) as f64,
                },
                ReconCandidate {
                    id: format!("Q{row}b"),
                    name: format!("candidate {row} b"),
                    types: vec!["Q5".to_string()],
                    score: 10.0,
                },
            ],
            service: "https://bench.example/recon".to_string(),
            error: None,
        };
        grid.row_mut(row)
            .unwrap()
            .get_mut(col)
            .unwrap()
            .set_recon(Some(recon));
    }
}
