//! Benchmark: Arrow IPC round-trip via `refiners_core::grid_to_record_batch`
//! and `refiners_core::record_batch_to_grid` (arrow_ipc.rs) over the
//! generated grids.
//!
//! FEATURE GATE: these cases compile only because crates/bench/Cargo.toml
//! enables refiners-core's `arrow-ipc` feature on the bench crate's
//! dependency. That enable is clean: the feature is additive (no
//! default-path behavior change in refiners-core), this crate is its own
//! workspace with its own lockfile (the root workspace build is
//! unaffected), the bench targets are host-only, and arrow 54.3.1 plus
//! its dependency tree are already vendored in the local cargo registry.
//!
//! Cases: `arrow_encode` (grid -> RecordBatch), `arrow_decode`
//! (RecordBatch -> grid, on a batch built once outside the timed
//! routine), and `arrow_roundtrip` (both directions per iteration).
//! Scales are capped at 10K / 100K rows: the round-trip holds the
//! source grid, the RecordBatch and the rebuilt grid simultaneously
//! (memory caveat, same pattern as the import/export benches).
//!
//! The datagen schema mixes numbers, strings and nulls within columns,
//! so `infer_column_kind` exercises its mixed/null paths on real data.

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::{grid_to_record_batch, record_batch_to_grid};

fn bench_arrow_ipc(c: &mut Criterion) {
    let mut group = c.benchmark_group("arrow_ipc");
    group.sample_size(10);
    for rows in [10_000usize, 100_000] {
        let grid = datagen::generate_grid(rows);
        let batch =
            grid_to_record_batch(&grid).expect("datagen grid must convert to a RecordBatch");
        group.throughput(Throughput::Elements(rows as u64));
        group.bench_with_input(BenchmarkId::new("arrow_encode", rows), &grid, |b, g| {
            b.iter(|| grid_to_record_batch(g).unwrap())
        });
        group.bench_with_input(BenchmarkId::new("arrow_decode", rows), &batch, |b, batch_ref| {
            b.iter(|| record_batch_to_grid(batch_ref).unwrap())
        });
        group.bench_with_input(BenchmarkId::new("arrow_roundtrip", rows), &grid, |b, g| {
            b.iter(|| {
                let bt = grid_to_record_batch(g).unwrap();
                record_batch_to_grid(&bt).unwrap()
            })
        });
    }
    group.finish();
}

criterion_group!(benches, bench_arrow_ipc);
criterion_main!(benches);
