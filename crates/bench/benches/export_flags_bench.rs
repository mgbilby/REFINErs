//! Benchmark: the reserved-key (`flagged`/`starred`) emission overhead
//! in `refiners-export`'s JSON paths, plus output-bytes/sec throughput
//! for the JSON export family.
//!
//! The plain `export_json` / `export_project_archive` cases at these
//! sizes already live in `export_bench` (rows/sec only); this target
//! adds what that file does not measure:
//!
//! - `json_plain` / `json_flagged` — `export_json` over the generated
//!   grid vs over [`datagen::generate_flagged_grid`] (every third row
//!   flagged, every fifth starred), isolating the reserved-key
//!   emission overhead (extra row-object keys, emitted only when
//!   true);
//! - `archive_plain` / `archive_flagged` — `export_project_archive`
//!   (.tar.gz) over the same two grids;
//! - every case is benched twice per size: once with
//!   `Throughput::Elements` (rows/sec) and once with
//!   `Throughput::Bytes` (output bytes/sec, measured from one
//!   untimed reference export).
//!
//! Sizes: 10K / 100K rows (1M-row pretty JSON is ~100+ MB and would
//! not fit comfortably in this machine's 7 GB RAM alongside
//! criterion). The empty `History` is constructed once outside the
//! timed routines.
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench export_flags_bench` (add `-- --quick` for a fast smoke
//! pass; criterion 0.5's built-in quick mode).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::{Grid, History};
use refiners_export::{export_json, export_project_archive};

/// Benches one export case over `grid` twice: rows/sec and
/// output-bytes/sec (the output size is measured from one untimed
/// reference export).
fn bench_case(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
    name: &str,
    rows: usize,
    grid: &Grid,
    export: impl Fn(&Grid) -> Vec<u8>,
) {
    let output_len = export(grid).len();
    group.throughput(Throughput::Elements(rows as u64));
    group.bench_with_input(
        BenchmarkId::new(format!("{name}_records"), rows),
        grid,
        |b, g| b.iter(|| export(g)),
    );
    group.throughput(Throughput::Bytes(output_len as u64));
    group.bench_with_input(
        BenchmarkId::new(format!("{name}_bytes"), rows),
        grid,
        |b, g| b.iter(|| export(g)),
    );
}

fn bench_export_flags(c: &mut Criterion) {
    let mut group = c.benchmark_group("export_reserved_keys");
    group.sample_size(10);
    let history = History::new();

    for rows in [10_000usize, 100_000] {
        let plain = datagen::generate_grid(rows);
        let flagged = datagen::generate_flagged_grid(rows);

        bench_case(&mut group, "json_plain", rows, &plain, |g| {
            export_json(g, None).unwrap().into_bytes()
        });
        bench_case(&mut group, "json_flagged", rows, &flagged, |g| {
            export_json(g, None).unwrap().into_bytes()
        });
        bench_case(&mut group, "archive_plain", rows, &plain, |g| {
            export_project_archive(g, &history, None).unwrap()
        });
        bench_case(&mut group, "archive_flagged", rows, &flagged, |g| {
            export_project_archive(g, &history, None).unwrap()
        });
    }
    group.finish();
}

criterion_group!(benches, bench_export_flags);
criterion_main!(benches);
