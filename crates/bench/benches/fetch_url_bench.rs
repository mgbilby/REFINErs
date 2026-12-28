//! Benchmark: `refiners_core::plan_url_fetches` (fetch_url.rs) — the
//! pure planning path of the fetch-URL feature: the GREL expression is
//! evaluated in each row's context at the base column (`value` is the
//! base column's cell, as in master) and the resulting URLs are
//! collected. NO network I/O is benched — `fetch_url_values` and the
//! `UrlFetcher` transport are deliberately excluded.
//!
//! Cases: planning at 1K / 10K / 100K rows over the generated grid,
//! with an expression that builds a URL from the base column's cell
//! (`"https://bench.example/fetch?id=" + value`). The base column is
//! `id` (datagen::COL_ID): it never imports as null — blank CSV fields
//! become `CellValue::Null` and arithmetic/concatenation on null is a
//! GREL evaluation error (grel.rs), which would fail the whole plan
//! fast. String+number concatenation is native GREL semantics.
//! Throughput in rows (Elements).
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench fetch_url_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::plan_url_fetches;

/// GREL expression building a URL from the base cell: string
/// concatenation with `+` (native GREL string/number semantics).
const URL_EXPRESSION: &str = "\"https://bench.example/fetch?id=\" + value";

fn bench_fetch_url(c: &mut Criterion) {
    let mut group = c.benchmark_group("plan_url_fetches");
    group.sample_size(10);
    for rows in [1_000usize, 10_000, 100_000] {
        let grid = datagen::generate_grid(rows);
        group.throughput(Throughput::Elements(rows as u64));
        group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, grid| {
            b.iter(|| {
                plan_url_fetches(grid, datagen::COL_ID, URL_EXPRESSION, None).unwrap()
            })
        });
    }
    group.finish();
}

criterion_group!(benches, bench_fetch_url);
criterion_main!(benches);
