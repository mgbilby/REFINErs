//! Benchmark: refiners-core sort.rs — `compare_cell_values` /
//! `sorted_row_indices` / `sort_rows` (execution-batch step 3).
//!
//! Context: sort.rs landed with the execution batch (stable multi-key
//! sort, OpenRefine type-rank ordering boolean < date < error < number
//! < string < null, nulls last ascending). It had no bench coverage —
//! this target fills that gap. There is no Sort history operation
//! (history.rs has no Sort variant), so sort is a pure grid transform
//! and gets its own target rather than a history_bench group.
//!
//! Cases:
//! - `sort_compare_micro` — `compare_cell_values` per-call cost on four
//!   pair kinds: same-type string, same-type number, mixed
//!   string-vs-number (the `type_rank` path), and null-vs-string (the
//!   null-rank path). One comparison per iteration.
//! - `sort_indices_single_key` — `sorted_row_indices` with one key at
//!   datagen::SIZES (10K/100K/1M). This path sorts a Vec of (index,
//!   &Row) references — memory-light, safe at 1M. Five keys chosen to
//!   exercise distinct comparator paths in the datagen schema:
//!   `name_asc` (strings with i%17 blanks → null-rank path),
//!   `age_asc` (numbers with i%19 blanks), `score_asc` (mixed numbers
//!   + "N/A" strings i%23 → type_rank mixed-type path — the
//!   distinctive case), `city_asc` (12 distinct values → mass ties,
//!   exercises the stable-sort equal-comparison path), `name_desc`
//!   (direction-reversal path).
//! - `sort_indices_multi_key` — `sorted_row_indices` with two keys
//!   (city asc + age desc) at 10K/100K. Capped below SIZES on purpose:
//!   the per-comparison multi-key loop cost dominates and 1M adds
//!   runtime without new information.
//! - `sort_rows_materialized` — `sort_rows` (full materializing sort)
//!   at 10K/100K ONLY. Capped on purpose: `sort_rows` clones all rows
//!   (`grid.rows().to_vec()`) and then builds a new Grid, so at 1M rows
//!   it transiently holds ~2x grid memory — the known OOM class on this
//!   7 GB host (this shape can OOM under low RAM).
//!   Cases: `name_asc`, `score_asc` (mixed-type path).
//!
//! Throughput: rows/sec (`Throughput::Elements`) for the grid groups;
//! comparisons/sec (Elements(1)) for the micro group.
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench sort_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::{compare_cell_values, sort_rows, sorted_row_indices, CellValue, SortKey};

/// (bench name, left, right) — per-call micro cases for
/// `compare_cell_values`, one per comparator path. Built by a fn (not a
/// const) because `CellValue::String` allocates.
fn micro_pairs() -> [(&'static str, CellValue, CellValue); 4] {
    [
        (
            "string_vs_string",
            CellValue::string("smith"),
            CellValue::string("jones"),
        ),
        (
            "number_vs_number",
            CellValue::number(2.0),
            CellValue::number(10.0),
        ),
        (
            "mixed_string_vs_number",
            CellValue::string("abc"),
            CellValue::number(5.0),
        ),
        ("null_vs_string", CellValue::Null, CellValue::string("abc")),
    ]
}

fn bench_sort(c: &mut Criterion) {
    // ----- per-call comparator micro cost -----
    // Closure-capture note (standing pre-report check): pair bindings
    // are named left/right and the Bencher parameter is named
    // `bencher` — a pair binding named `b` would be shadowed by the
    // Bencher parameter inside the closure (E0308 class).
    let mut micro_group = c.benchmark_group("sort_compare_micro");
    micro_group.throughput(Throughput::Elements(1)); // comparisons/sec
    for (name, left, right) in micro_pairs() {
        micro_group.bench_function(name, |bencher| {
            bencher.iter(|| std::hint::black_box(compare_cell_values(&left, &right)))
        });
    }
    micro_group.finish();

    // ----- single-key index sort at full scales (memory-light path) -----
    // sample_size(10) mirrors the facet_bench judgment_facets
    // precedent for groups touching 1M rows. Each group below is
    // finished before the next is created (E0499 rule: two live groups
    // from the same &mut Criterion never compile).
    let mut single_group = c.benchmark_group("sort_indices_single_key");
    single_group.sample_size(10);
    for rows in datagen::SIZES {
        let grid = datagen::generate_grid(rows);
        for (label, key) in [
            ("name_asc", SortKey::asc(datagen::COL_NAME)),
            ("age_asc", SortKey::asc(datagen::COL_AGE)),
            ("score_asc", SortKey::asc(datagen::COL_SCORE)),
            ("city_asc", SortKey::asc(datagen::COL_CITY)),
            ("name_desc", SortKey::desc(datagen::COL_NAME)),
        ] {
            single_group.throughput(Throughput::Elements(rows as u64));
            single_group.bench_with_input(BenchmarkId::new(label, rows), &grid, |b, g| {
                b.iter(|| sorted_row_indices(g, &[key]).unwrap())
            });
        }
    }
    single_group.finish();

    // ----- multi-key index sort (capped at 10K/100K; see header) -----
    let mut multi_group = c.benchmark_group("sort_indices_multi_key");
    multi_group.sample_size(10);
    for rows in [10_000usize, 100_000] {
        let grid = datagen::generate_grid(rows);
        let keys = [
            SortKey::asc(datagen::COL_CITY),
            SortKey::desc(datagen::COL_AGE),
        ];
        multi_group.throughput(Throughput::Elements(rows as u64));
        multi_group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, g| {
            b.iter(|| sorted_row_indices(g, &keys).unwrap())
        });
    }
    multi_group.finish();

    // ----- materializing sort_rows (capped at 10K/100K; see header) -----
    let mut materialized_group = c.benchmark_group("sort_rows_materialized");
    materialized_group.sample_size(10);
    for rows in [10_000usize, 100_000] {
        let grid = datagen::generate_grid(rows);
        for (label, key) in [
            ("name_asc", SortKey::asc(datagen::COL_NAME)),
            ("score_asc", SortKey::asc(datagen::COL_SCORE)),
        ] {
            materialized_group.throughput(Throughput::Elements(rows as u64));
            materialized_group.bench_with_input(BenchmarkId::new(label, rows), &grid, |b, g| {
                b.iter(|| sort_rows(g, &[key]).unwrap())
            });
        }
    }
    materialized_group.finish();
}

criterion_group!(benches, bench_sort);
criterion_main!(benches);
