//! Benchmark: `refiners_core::parse_project_grid_json` (importer.rs) —
//! the project-archive `grid.json` parser — over documents carrying
//! the reserved row-metadata keys (`flagged` / `starred`).
//!
//! Cases: parsing at 10K / 100K rows. The fixture
//! (`datagen::generate_project_grid_json`) is the generated grid with
//! every third row flagged and every fifth row starred, serialized
//! with `refiners_export::export_json` — the exporter whose output shape
//! the parser consumes — so the timed parse covers both the cell-value
//! mapping and the reserved-key stripping (the keys are excluded from
//! the column model and applied to the rows via
//! `Row::set_flagged`/`Row::set_starred`).
//!
//! The fixture JSON is generated once per size outside the timed
//! routine; only parsing + grid construction is timed. Throughput is
//! reported in input bytes (the import_bench convention for text
//! inputs). 1M rows is not benched: the pretty-printed JSON of a 1M-row
//! grid is ~100+ MB and the parse tree would not fit comfortably in
//! this machine's 7 GB RAM alongside criterion.
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench project_json_bench` (add `-- --quick` for a fast smoke
//! pass; criterion 0.5's built-in quick mode).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::parse_project_grid_json;

fn bench_project_json(c: &mut Criterion) {
    let mut group = c.benchmark_group("parse_project_grid_json");
    group.sample_size(10);
    for rows in [10_000usize, 100_000] {
        let json = datagen::generate_project_grid_json(rows);
        group.throughput(Throughput::Bytes(json.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(rows), &json, |b, json| {
            b.iter(|| parse_project_grid_json(json).unwrap())
        });
    }
    group.finish();
}

criterion_group!(benches, bench_project_json);
criterion_main!(benches);
