//! Benchmark: column profiling via `refiners_core::profile_column` and
//! `refiners_core::profile_grid` (`profiling.rs`) over the
//! generated grids.
//!
//! - `profile_column` on `name` (string column with nulls every 17th
//!   row) and on `score` (mixed numeric / "N/A" strings — exercises
//!   the mixed-type inference path) at 10K / 100K / 1M rows, with
//!   `DEFAULT_TOP_N` frequent values.
//! - `profile_grid` (all 8 columns) at 10K / 100K only: each timed
//!   iteration profiles every column, so 1M rows would multiply the
//!   per-column cost by the column count inside one routine (time and
//!   memory caveat, same pattern as the import/export benches).
//!
//! Grid construction (generation + import) happens once per size
//! outside the timed routines; only the profiling computation is
//! timed. Throughput is reported in rows.

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::{profile_column, profile_grid, DEFAULT_TOP_N};

fn bench_profiling(c: &mut Criterion) {
    {
        let mut group = c.benchmark_group("profile_column");
        group.sample_size(10);
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            group.throughput(Throughput::Elements(rows as u64));
            group.bench_with_input(BenchmarkId::new("name", rows), &grid, |b, g| {
                b.iter(|| profile_column(g, datagen::COL_NAME, DEFAULT_TOP_N).unwrap())
            });
            group.bench_with_input(BenchmarkId::new("score", rows), &grid, |b, g| {
                b.iter(|| profile_column(g, datagen::COL_SCORE, DEFAULT_TOP_N).unwrap())
            });
        }
        group.finish();
    }
    {
        let mut group = c.benchmark_group("profile_grid");
        group.sample_size(10);
        for rows in [10_000usize, 100_000] {
            let grid = datagen::generate_grid(rows);
            group.throughput(Throughput::Elements(rows as u64));
            group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, g| {
                b.iter(|| profile_grid(g).unwrap())
            });
        }
        group.finish();
    }
}

criterion_group!(benches, bench_profiling);
criterion_main!(benches);
