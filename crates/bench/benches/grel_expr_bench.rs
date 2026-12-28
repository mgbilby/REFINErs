//! Benchmark: per-row `refiners_core::eval` throughput over
//! representative GREL expressions not covered by `grel_bench`
//! (which benches `value.trim().toLowercase()`,
//! `if(isBlank(value), …)` and `cells["city"]` via `eval` /
//! `transform_column`).
//!
//! Expressions (each evaluated per row over 10K / 100K rows, in the
//! context of the noted base column):
//! - `arith` — `value + 1` over `id`: arithmetic on a never-null
//!   number column (blank CSV fields import as null and arithmetic
//!   on null is an evaluation error, so a nullable column would
//!   fail the whole loop fast);
//! - `concat` — `"id=" + value` over `id`: string/number
//!   concatenation (native GREL semantics);
//! - `regex_replace` — `value.replace(/\s+/, "_")` over `name`: a
//!   regex-literal replace with a null-safe receiver overload
//!   (null cells evaluate to null, so blank names are safe);
//! - `row_at` — `rowAt(row.index).cells["name"]`: cross-row access
//!   via `rowAt` (issue #200, landed in grel.rs). `row.index` is
//!   always in range, so no row errors; out-of-range or negative
//!   indices would error or yield null per the grel.rs docs.
//!
//! Honest-cost caveats (mirroring grel_bench's documentation):
//! - `eval` rebuilds the rhai `Engine` on every call, so these
//!   per-row loops measure per-call overhead including engine
//!   construction — an upper bound, not steady-state expression
//!   cost;
//! - a `rowAt` expression additionally captures one `Arc<Grid>`
//!   clone per engine build (grel.rs performance notes), so the
//!   `row_at` case includes that clone per row.
//!
//! Throughput is expression-evaluations/sec
//! (`Throughput::Elements` of the row count). The loop structure
//! mirrors `cluster_bench`'s per-item loops.
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench grel_expr_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::eval;

/// (bench name, expression, base column) triples.
const EXPRS: [(&str, &str, usize); 4] = [
    ("arith", "value + 1", datagen::COL_ID),
    ("concat", "\"id=\" + value", datagen::COL_ID),
    ("regex_replace", "value.replace(/\\s+/, \"_\")", datagen::COL_NAME),
    ("row_at", "rowAt(row.index).cells[\"name\"]", datagen::COL_NAME),
];

fn bench_grel_exprs(c: &mut Criterion) {
    let mut group = c.benchmark_group("grel_eval_per_row");
    group.sample_size(10);

    for rows in [10_000usize, 100_000] {
        let grid = datagen::generate_grid(rows);
        group.throughput(Throughput::Elements(rows as u64));
        for (name, expr, col) in EXPRS {
            group.bench_with_input(BenchmarkId::new(name, rows), &grid, |b, grid| {
                b.iter(|| {
                    for row in 0..grid.len() {
                        std::hint::black_box(eval(expr, grid, row, col).unwrap());
                    }
                })
            });
        }
    }
    group.finish();
}

criterion_group!(benches, bench_grel_exprs);
criterion_main!(benches);
