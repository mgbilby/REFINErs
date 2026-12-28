//! Benchmark: GREL evaluation via `refiners_core::eval` and
//! `refiners_core::transform_column` at 10K / 100K / 1M rows.
//!
//! Three representative expressions, all safe on every generated row
//! (no evaluation errors, so `transform_column`'s fail-fast policy never
//! triggers):
//!
//! - `value.trim().toLowercase()` — chained string functions with
//!   null-propagation on blank cells;
//! - `if(isBlank(value), "x", value)` — the `if` control (rewritten by
//!   `rewrite_controls`) plus `isBlank`;
//! - `cells["city"]` — cross-column access through the `cells` scope
//!   variable.
//!
//! Two distinct costs are measured:
//!
//! - `grel_eval_single_cell`: one `eval` call on a single cell. Note
//!   that `eval` currently rebuilds the rhai `Engine` on every call, so
//!   this measures per-call overhead including engine construction —
//!   useful as an upper bound, not as steady-state expression cost.
//! - `grel_transform_column`: `transform_column` over a whole column.
//!   The engine is built once per call, but the (rewritten) expression
//!   is re-parsed by rhai for every row; this is the honest end-to-end
//!   cost of a column transform as the API exists today.

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use refine_bench::datagen;
use refiners_core::{eval, transform_column};

/// (bench name, expression) pairs, evaluated in the context of the
/// `name` column.
const EXPRS: [(&str, &str); 3] = [
    ("trim_lower", "value.trim().toLowercase()"),
    ("if_blank", "if(isBlank(value), \"x\", value)"),
    ("cells_city", "cells[\"city\"]"),
];

fn bench_grel(c: &mut Criterion) {
    // Single-cell eval cost (includes per-call engine construction).
    let grid = datagen::generate_grid(10_000);
    let mut eval_group = c.benchmark_group("grel_eval_single_cell");
    for (name, expr) in EXPRS {
        eval_group.bench_function(name, |b| {
            b.iter(|| eval(expr, &grid, 0, datagen::COL_NAME).unwrap())
        });
    }
    eval_group.finish();

    // Full-column transform cost at each dataset size.
    let mut group = c.benchmark_group("grel_transform_column");
    group.sample_size(10);
    for rows in datagen::SIZES {
        let grid = datagen::generate_grid(rows);
        for (name, expr) in EXPRS {
            group.bench_with_input(BenchmarkId::new(name, rows), &expr, |b, expr| {
                b.iter(|| transform_column(&grid, datagen::COL_NAME, expr).unwrap())
            });
        }
    }
    group.finish();
}

criterion_group!(benches, bench_grel);
criterion_main!(benches);
