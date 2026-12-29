//! Extended pushdown coverage: column aggregations, text-facet
//! variants, log-scale buckets, scatterplot sampling, and distinct counts.
//!
//! Builds on the slice-2 foundation (`plan_grid_load`, the facet SQL
//! generators, and the loaded-table schema: per grid column `i`, a
//! `"c{i}"` VARCHAR rendered-text column and a `"c{i}__num"` DOUBLE
//! finite-number shadow). Everything here is pure-Rust SQL generation
//! plus reference implementations, host-tested inline; the wasm32
//! executors follow the same pattern as `load_grid`/`text_facet_json`
//! (validate, run through `bindings::query`, host stubs report
//! [`DuckDbError::Unavailable`]).
//!
//! # Operations and their exact semantics
//!
//! - **Column aggregations** ([`column_agg_sql`]): `COUNT`, `SUM`,
//!   `AVG`, `MIN`, `MAX`, `STDDEV` over one `"c{i}__num"` column, one
//!   result row. `STDDEV` is DuckDB's *sample* stddev (n−1 denominator;
//!   verified against the bundled engine v1.4.3). Empty/all-null
//!   columns yield JSON `null` for every statistic (mapped to `NaN` by
//!   the reference/compare side, same convention as the numeric facet);
//!   a single value yields `null` stddev (sample stddev is undefined
//!   for n < 2).
//! - **Text facet by name** ([`text_facet_by_name_sql`]): same counts as
//!   the default facet, choices ordered by value ascending (byte-wise
//!   UTF-8, matching Rust's `str` ordering). The count-descending
//!   variant (OpenRefine default) is [`super::text_facet_sql`],
//!   re-exported here as [`text_facet_by_count_sql`] for a uniform API.
//! - **Text facet inverted** ([`text_facet_inverted_sql`]): per distinct
//!   non-null value, the count of *non-matching* rows = total rows −
//!   matching rows. Null cells never match any value, so they count
//!   toward every value's non-matching count. Ordered by non-matching
//!   count descending, then value ascending.
//! - **Log-scale buckets** ([`numeric_facet_log_buckets_sql`]): bucket
//!   boundaries on a log10 scale over *positive* finite numbers only
//!   (log10 is undefined for values ≤ 0; those rows are excluded, as
//!   are nulls). Edges are `power(10, lmin + i·width)` with
//!   `width = (log10(max) − log10(min)) / n`; the last bucket's `hi` is
//!   exactly `max` and the degenerate all-equal case yields a single
//!   `(min, max, count)` bucket with exact bounds, mirroring the linear
//!   facet. Bucket assignment is
//!   `floor((log10(v) − lmin) / width)` clamped to `[0, n−1]`.
//! - **Scatterplot** ([`scatterplot_sql`]): `(x, y)` pairs over rows
//!   where both `"c{x}__num"` and `"c{y}__num"` are non-null, in load
//!   order (DuckDB `rowid`). Capped at `max_points` (clamped to ≥ 1)
//!   with deterministic every-nth-row sampling: when the matched count
//!   exceeds the cap, `stride = ceil(count / max_points)` and rows
//!   1, 1+stride, 1+2·stride, … (1-based) are kept, so at most
//!   `max_points` points are returned.
//! - **Distinct counts** ([`distinct_counts_sql`]): one row with
//!   `COUNT(DISTINCT "c{i}")` per column — distinct *rendered-text*
//!   values, nulls ignored (so a `Number(3.5)` cell and a `String(
//!   "3.5")` cell count once, exactly like the text facet's choices).
//! - **Correlation** ([`correlation_sql`]): `CORR` between two number
//!   shadow columns over the rows where both hold finite numbers
//!   (NULL pairs ignored). Undefined cases — fewer than 2 pairs or
//!   zero variance on either side — yield DuckDB `NaN`, which the
//!   glue's JSON layer serializes as `null`; the reference returns
//!   `NaN` for the same inputs.
//! - **Percentile contours** ([`percentiles_sql`]): `quantile_cont`
//!   at 0.25/0.5/0.75/0.9 over one number shadow column — continuous
//!   percentiles with linear interpolation (the PERCENTILE.INC /
//!   type-7 definition: `rank = p·(n−1)`), verified against the
//!   bundled engine. Empty columns yield JSON `null` for all four.
//! - **Text length statistics** ([`text_length_stats_sql`]): `COUNT`,
//!   `AVG`/`MIN`/`MAX` of `LENGTH` over one rendered-text column.
//!   DuckDB's `LENGTH` counts Unicode **code points**, not bytes
//!   (verified: `LENGTH('🎉')` = 1), so the reference uses
//!   `chars().count()`.
//! - **Null counts** ([`null_counts_sql`]): one row with
//!   `COUNT(*) − COUNT("c{i}")` per column — the number of NULL cells
//!   per column. Naming deviation: this counts NULLs only, while
//!   `refiners-core`'s [`CellValue::is_blank`] also includes empty
//!   strings; the empty-string-inclusive variant
//!   (`COUNT(NULLIF("c{i}", ''))`) is a noted follow-up.
//!
//! # Semantic deviations (verified against DuckDB CLI v1.4.3, the engine
//! version bundled in duckdb-wasm 1.32.0)
//!
//! - `power(10, log10(x))` does not round-trip exactly
//!   (`power(10, log10(5.0))` = 5.000000000000001), so log-bucket edges
//!   can differ from the raw min/max by an ulp; the degenerate and
//!   last-bucket bounds use the exact min/max, and comparisons use
//!   [`FLOAT_TOLERANCE`](super::FLOAT_TOLERANCE). Rust's `log10`/`powf`
//!   and DuckDB's `log10`/`power` may also differ in the last ulp;
//!   bucket *assignment* at exact boundaries inherits the same
//!   boundary-sensitivity as the linear facet.
//! - `STDDEV` is the sample stddev; DuckDB's summation order may differ
//!   from the reference's two-pass computation — absorbed by
//!   [`FLOAT_TOLERANCE`](super::FLOAT_TOLERANCE).
//! - `CORR`'s internal computation order differs from the reference's
//!   `Sxy / sqrt(Sxx·Syy)`: perfectly linear data yields
//!   0.9999999999999998 in DuckDB against exactly 1.0 in the reference
//!   (verified against the CLI) — absorbed by the same tolerance.
//!   Undefined correlations (fewer than 2 pairs, zero variance) are
//!   DuckDB `NaN`, serialized as JSON `null` by the glue; the reference
//!   returns `NaN` for the same inputs and the compare maps the two.
//! - `quantile_cont` matches the reference's type-7 interpolation on
//!   all validated grids; last-ulp differences remain possible and are
//!   absorbed by the same tolerance.
//! - Scatterplot determinism rests on `rowid` = load order; re-loading
//!   a table (`CREATE OR REPLACE`) restarts rowids, so results are
//!   deterministic for a given load.
//! - Slice-3 generators interpolate only `escape_identifier`-quoted
//!   identifiers and clamped integer literals — no string literals are
//!   generated, so [`super::escape_literal`] is not needed here (it
//!   remains the escaping path for literal-generating code, and
//!   NUL-byte rejection stays in `plan_grid_load`).
//!
//! # Reference implementations
//!
//! `refiners-core` has no equivalents for these operations, so the proof
//! references live here as pure functions over [`Grid`]
//! ([`reference_column_agg`], [`reference_text_facet_by_name`],
//! [`reference_text_facet_inverted`], [`reference_log_buckets`],
//! [`reference_scatter`], [`reference_distinct_counts`],
//! [`reference_correlation`], [`reference_percentiles`],
//! [`reference_text_length_stats`], [`reference_null_counts`]). They
//! mirror the SQL semantics operation-for-operation (same IEEE-754
//! operation order where it matters) and are unit-tested on the host.
//! If any of these operations is promoted to a production feature, the
//! reference should move to `refiners-core` per the project's Rust-first
//! principle.
//!
//! # Wiring
//!
//! Done in `mod.rs`: `mod extended;` / `mod extended_compare;` plus the
//! `pub use` re-export lists (generators, references, executors,
//! compares, prove_*). No other existing file needs changes;
//! `serde_json` is already a refiners-app dependency
//! and is used by `extended_compare.rs` only.

use std::fmt::Write as _;

use refiners_core::{CellValue, Grid, RefineError};

use super::DuckDbError;
#[cfg(target_arch = "wasm32")]
use super::bindings;
#[cfg(target_arch = "wasm32")]
use super::validate_query;

/// Appends a double-quoted SQL identifier directly into `out` without
/// allocating intermediate `String`s. Fast path copies names without `"`
/// in a single `push_str`.
fn write_escaped_identifier(out: &mut String, name: &str) {
    out.push('"');
    if !name.contains('"') {
        out.push_str(name);
    } else {
        let mut rest = name;
        while let Some(pos) = rest.find('"') {
            out.push_str(&rest[..pos]);
            out.push_str("\"\"");
            rest = &rest[pos + 1..];
        }
        out.push_str(rest);
    }
    out.push('"');
}

/// Appends `"c{col_index}"` directly into `out` with zero allocations.
fn write_text_column(out: &mut String, col_index: usize) {
    out.push_str("\"c");
    let _ = write!(out, "{col_index}");
    out.push('"');
}

/// Appends `"c{col_index}__num"` directly into `out` with zero allocations.
fn write_number_column(out: &mut String, col_index: usize) {
    out.push_str("\"c");
    let _ = write!(out, "{col_index}");
    out.push_str("__num\"");
}

/// The default facet ordering (count descending, then value ascending)
/// is [`super::text_facet_sql`]; this delegate exists so all
/// three text-facet variants share one naming scheme.
pub fn text_facet_by_count_sql(table: &str, col_index: usize) -> String {
    super::text_facet_sql(table, col_index)
}

/// Per-column aggregations over the finite-number shadow column: one
/// row with `count`, `sum`, `mean`, `min`, `max`, `stddev` (sample
/// stddev). All statistics are JSON `null` when the column has no
/// finite numbers; `stddev` is also `null` for a single value.
pub fn column_agg_sql(table: &str, col_index: usize) -> String {
    let mut out = String::with_capacity(192 + table.len());
    out.push_str("SELECT COUNT(");
    write_number_column(&mut out, col_index);
    out.push_str(") AS \"count\", SUM(");
    write_number_column(&mut out, col_index);
    out.push_str(") AS \"sum\", AVG(");
    write_number_column(&mut out, col_index);
    out.push_str(") AS \"mean\", MIN(");
    write_number_column(&mut out, col_index);
    out.push_str(") AS \"min\", MAX(");
    write_number_column(&mut out, col_index);
    out.push_str(") AS \"max\", STDDEV(");
    write_number_column(&mut out, col_index);
    out.push_str(") AS \"stddev\" FROM ");
    write_escaped_identifier(&mut out, table);
    out
}

/// Text facet with choices ordered by value ascending (byte-wise UTF-8,
/// matching Rust's `str` ordering). Same counts as the default facet.
pub fn text_facet_by_name_sql(table: &str, col_index: usize) -> String {
    let mut out = String::with_capacity(128 + table.len());
    out.push_str("SELECT ");
    write_text_column(&mut out, col_index);
    out.push_str(" AS \"value\", COUNT(*) AS \"count\" FROM ");
    write_escaped_identifier(&mut out, table);
    out.push_str(" WHERE ");
    write_text_column(&mut out, col_index);
    out.push_str(" IS NOT NULL GROUP BY ");
    write_text_column(&mut out, col_index);
    out.push_str(" ORDER BY \"value\" ASC");
    out
}

/// Inverted text facet: per distinct non-null value, the count of
/// non-matching rows (total rows − matching rows; null cells count as
/// non-matching for every value). Ordered by non-matching count
/// descending, then value ascending.
pub fn text_facet_inverted_sql(table: &str, col_index: usize) -> String {
    let mut out = String::with_capacity(192 + table.len().saturating_mul(2));
    out.push_str("SELECT ");
    write_text_column(&mut out, col_index);
    out.push_str(" AS \"value\", (SELECT COUNT(*) FROM ");
    write_escaped_identifier(&mut out, table);
    out.push_str(") - COUNT(*) AS \"non_matching\" FROM ");
    write_escaped_identifier(&mut out, table);
    out.push_str(" WHERE ");
    write_text_column(&mut out, col_index);
    out.push_str(" IS NOT NULL GROUP BY ");
    write_text_column(&mut out, col_index);
    out.push_str(" ORDER BY \"non_matching\" DESC, \"value\" ASC");
    out
}

/// Log-scale numeric buckets over positive finite numbers only. One row
/// per bucket (`idx`, `lo`, `hi`, `c`), all buckets emitted including
/// empty ones, the last bucket's `hi` exactly `max`, a single exact
/// `(min, max, count)` bucket when all positive values are equal, and
/// no rows when there are no positive values. `bucket_count` is clamped
/// to at least 1.
pub fn numeric_facet_log_buckets_sql(table: &str, col_index: usize, bucket_count: usize) -> String {
    let n = bucket_count.max(1);
    let mut out = String::with_capacity(896 + table.len().saturating_mul(2));
    out.push_str("WITH \"stats\" AS (SELECT MIN(");
    write_number_column(&mut out, col_index);
    out.push_str(") AS mn, MAX(");
    write_number_column(&mut out, col_index);
    out.push_str(") AS mx FROM ");
    write_escaped_identifier(&mut out, table);
    out.push_str(" WHERE ");
    write_number_column(&mut out, col_index);
    out.push_str(" > 0), \"params\" AS (SELECT mn, mx, log10(mn) AS lmin, log10(mx) AS lmax, CASE WHEN mn IS NULL THEN 0 WHEN mx = mn THEN 1 ELSE ");
    let _ = write!(out, "{n}");
    out.push_str(" END AS n_eff, CASE WHEN mn IS NULL OR mx = mn THEN 0.0 ELSE (log10(mx) - log10(mn)) / ");
    let _ = write!(out, "{n}");
    out.push_str(" END AS width FROM \"stats\"), \"marked\" AS (SELECT CASE WHEN mx = mn THEN 0 ELSE LEAST(GREATEST(CAST(FLOOR((log10(");
    write_number_column(&mut out, col_index);
    out.push_str(") - lmin) / width) AS BIGINT), 0), n_eff - 1) END AS idx FROM ");
    write_escaped_identifier(&mut out, table);
    out.push_str(", \"params\" WHERE ");
    write_number_column(&mut out, col_index);
    out.push_str(" > 0), \"counts\" AS (SELECT idx, COUNT(*) AS c FROM \"marked\" GROUP BY idx) SELECT r.\"range\" AS idx, CASE WHEN mx = mn THEN mn ELSE power(10, lmin + r.\"range\" * width) END AS lo, CASE WHEN r.\"range\" = n_eff - 1 THEN mx ELSE power(10, lmin + (r.\"range\" + 1) * width) END AS hi, COALESCE(counts.c, 0) AS c FROM \"params\" CROSS JOIN range(0, (SELECT n_eff FROM \"params\")) AS r LEFT JOIN \"counts\" ON counts.idx = r.\"range\" ORDER BY r.\"range\"");
    out
}

/// Prepared form of [`numeric_facet_log_buckets_sql`]: the bucket count
/// is bound as two positional `?::BIGINT` parameters instead of baked
/// literals, so ONE engine-side statement serves every bucket count
/// (prepare once, query many — see
/// [`super::extended_compare::prove_log_buckets_sweep`]). The `::BIGINT` casts
/// make the statement agnostic to the driver's binding type
/// (CLI-validated with both integer and double bindings; a bare `?`
/// breaks when the driver binds doubles, as duckdb-wasm's JS numbers
/// do). Parameter values come from
/// [`numeric_facet_log_buckets_params_json`].
pub fn numeric_facet_log_buckets_prepared_sql(table: &str, col_index: usize) -> String {
    let mut out = String::with_capacity(912 + table.len().saturating_mul(2));
    out.push_str("WITH \"stats\" AS (SELECT MIN(");
    write_number_column(&mut out, col_index);
    out.push_str(") AS mn, MAX(");
    write_number_column(&mut out, col_index);
    out.push_str(") AS mx FROM ");
    write_escaped_identifier(&mut out, table);
    out.push_str(" WHERE ");
    write_number_column(&mut out, col_index);
    out.push_str(" > 0), \"params\" AS (SELECT mn, mx, log10(mn) AS lmin, log10(mx) AS lmax, CASE WHEN mn IS NULL THEN 0 WHEN mx = mn THEN 1 ELSE ?::BIGINT END AS n_eff, CASE WHEN mn IS NULL OR mx = mn THEN 0.0 ELSE (log10(mx) - log10(mn)) / ?::BIGINT END AS width FROM \"stats\"), \"marked\" AS (SELECT CASE WHEN mx = mn THEN 0 ELSE LEAST(GREATEST(CAST(FLOOR((log10(");
    write_number_column(&mut out, col_index);
    out.push_str(") - lmin) / width) AS BIGINT), 0), n_eff - 1) END AS idx FROM ");
    write_escaped_identifier(&mut out, table);
    out.push_str(", \"params\" WHERE ");
    write_number_column(&mut out, col_index);
    out.push_str(" > 0), \"counts\" AS (SELECT idx, COUNT(*) AS c FROM \"marked\" GROUP BY idx) SELECT r.\"range\" AS idx, CASE WHEN mx = mn THEN mn ELSE power(10, lmin + r.\"range\" * width) END AS lo, CASE WHEN r.\"range\" = n_eff - 1 THEN mx ELSE power(10, lmin + (r.\"range\" + 1) * width) END AS hi, COALESCE(counts.c, 0) AS c FROM \"params\" CROSS JOIN range(0, (SELECT n_eff FROM \"params\")) AS r LEFT JOIN \"counts\" ON counts.idx = r.\"range\" ORDER BY r.\"range\"");
    out
}

/// The positional parameters for
/// [`numeric_facet_log_buckets_prepared_sql`]: the clamped bucket count
/// in both placeholder positions, as a JSON array string for
/// [`PreparedStatement::query`](crate::duckdb::PreparedStatement::query).
pub fn numeric_facet_log_buckets_params_json(bucket_count: usize) -> String {
    let n = bucket_count.max(1);
    let mut out = String::with_capacity(24);
    let _ = write!(out, "[{n}, {n}]");
    out
}

/// Scatterplot `(x, y)` pairs over rows where both number columns are
/// non-null, in load order, capped at `max_points` (clamped to ≥ 1)
/// with deterministic every-nth-row sampling (`stride =
/// ceil(matched / max_points)` when over the cap, keeping rows 1,
/// 1+stride, … 1-based).
pub fn scatterplot_sql(table: &str, col_x: usize, col_y: usize, max_points: usize) -> String {
    let max = max_points.max(1);
    let mut out = String::with_capacity(384 + table.len());
    out.push_str("WITH \"matched\" AS (SELECT rowid AS rid, ");
    write_number_column(&mut out, col_x);
    out.push_str(" AS x, ");
    write_number_column(&mut out, col_y);
    out.push_str(" AS y FROM ");
    write_escaped_identifier(&mut out, table);
    out.push_str(" WHERE ");
    write_number_column(&mut out, col_x);
    out.push_str(" IS NOT NULL AND ");
    write_number_column(&mut out, col_y);
    out.push_str(" IS NOT NULL), \"params\" AS (SELECT CASE WHEN COUNT(*) <= ");
    let _ = write!(out, "{max}");
    out.push_str(" THEN 1 ELSE CAST(CEIL(COUNT(*)::DOUBLE / ");
    let _ = write!(out, "{max}");
    out.push_str(") AS BIGINT) END AS stride FROM \"matched\"), \"numbered\" AS (SELECT row_number() OVER (ORDER BY rid) AS rn, x, y FROM \"matched\") SELECT x, y FROM \"numbered\", \"params\" WHERE (rn - 1) % stride = 0 ORDER BY rn");
    out
}

/// Prepared form of [`scatterplot_sql`]: the max-point cap is bound as
/// two positional `?::BIGINT` parameters instead of baked literals, so
/// ONE engine-side statement serves every cap (prepare once, query
/// many — see [`super::extended_compare::prove_scatter_sweep`]). The `::BIGINT`
/// casts make the statement agnostic to the driver's binding type
/// (CLI-validated with both integer and double bindings). Parameter
/// values come from [`scatterplot_params_json`].
pub fn scatterplot_prepared_sql(table: &str, col_x: usize, col_y: usize) -> String {
    let mut out = String::with_capacity(400 + table.len());
    out.push_str("WITH \"matched\" AS (SELECT rowid AS rid, ");
    write_number_column(&mut out, col_x);
    out.push_str(" AS x, ");
    write_number_column(&mut out, col_y);
    out.push_str(" AS y FROM ");
    write_escaped_identifier(&mut out, table);
    out.push_str(" WHERE ");
    write_number_column(&mut out, col_x);
    out.push_str(" IS NOT NULL AND ");
    write_number_column(&mut out, col_y);
    out.push_str(" IS NOT NULL), \"params\" AS (SELECT CASE WHEN COUNT(*) <= ?::BIGINT THEN 1 ELSE CAST(CEIL(COUNT(*)::DOUBLE / ?::BIGINT) AS BIGINT) END AS stride FROM \"matched\"), \"numbered\" AS (SELECT row_number() OVER (ORDER BY rid) AS rn, x, y FROM \"matched\") SELECT x, y FROM \"numbered\", \"params\" WHERE (rn - 1) % stride = 0 ORDER BY rn");
    out
}

/// The positional parameters for [`scatterplot_prepared_sql`]: the
/// clamped max-point cap in both placeholder positions, as a JSON array
/// string for
/// [`PreparedStatement::query`](crate::duckdb::PreparedStatement::query).
pub fn scatterplot_params_json(max_points: usize) -> String {
    let max = max_points.max(1);
    let mut out = String::with_capacity(24);
    let _ = write!(out, "[{max}, {max}]");
    out
}

/// Distinct rendered-text value counts for every column in one row:
/// `COUNT(DISTINCT "c{i}")` aliased `"c{i}"`, nulls ignored. Requires
/// `column_count` ≥ 1 (the grid column-model invariant).
pub fn distinct_counts_sql(table: &str, column_count: usize) -> String {
    debug_assert!(column_count >= 1, "grids always have at least one column");
    let mut out = String::with_capacity(24 + table.len() + column_count.saturating_mul(32));
    out.push_str("SELECT ");
    for i in 0..column_count {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str("COUNT(DISTINCT ");
        write_text_column(&mut out, i);
        out.push_str(") AS ");
        write_text_column(&mut out, i);
    }
    out.push_str(" FROM ");
    write_escaped_identifier(&mut out, table);
    out
}

/// Bounds-checks a column index the same way `refiners-core`'s facets do.
fn check_column(grid: &Grid, col_index: usize) -> Result<(), RefineError> {
    let len = grid.column_model().len();
    if col_index >= len {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col_index,
            len,
        });
    }
    Ok(())
}

/// Collects the finite `Number` values of one column, in row order.
fn finite_numbers(grid: &Grid, col_index: usize) -> Vec<f64> {
    let mut values = Vec::new();
    for row in grid.rows() {
        if let CellValue::Number(n) = row.get(col_index).expect("row width invariant").value() {
            if n.is_finite() {
                values.push(*n);
            }
        }
    }
    values
}

/// Reference column aggregation over one column's finite numbers.
/// `sum`/`mean`/`min`/`max` are `NaN` when `count == 0`; `stddev` is
/// the sample stddev and `NaN` when `count < 2` (mirroring DuckDB's
/// `null` results, which the compare side maps back to `NaN`).
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnAgg {
    pub count: usize,
    pub sum: f64,
    pub mean: f64,
    pub min: f64,
    pub max: f64,
    pub stddev: f64,
}

/// Reference implementation of [`column_agg_sql`] over the grid.
/// `sum`/`mean` use sequential summation in row order (the same
/// convention as `refiners-core`'s numeric facet mean).
pub fn reference_column_agg(grid: &Grid, col_index: usize) -> Result<ColumnAgg, RefineError> {
    check_column(grid, col_index)?;
    let values = finite_numbers(grid, col_index);
    let count = values.len();
    if count == 0 {
        return Ok(ColumnAgg {
            count: 0,
            sum: f64::NAN,
            mean: f64::NAN,
            min: f64::NAN,
            max: f64::NAN,
            stddev: f64::NAN,
        });
    }
    let sum: f64 = values.iter().sum();
    let mean = sum / count as f64;
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let stddev = if count < 2 {
        f64::NAN
    } else {
        let var: f64 = values.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>()
            / (count - 1) as f64;
        var.sqrt()
    };
    Ok(ColumnAgg {
        count,
        sum,
        mean,
        min,
        max,
        stddev,
    })
}

/// Reference implementation of [`text_facet_by_name_sql`]: the default
/// facet's counts re-sorted by value ascending.
pub fn reference_text_facet_by_name(
    grid: &Grid,
    col_index: usize,
) -> Result<Vec<(String, usize)>, RefineError> {
    let mut items = refiners_core::text_facet(grid, col_index)?;
    items.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(items)
}

/// Reference implementation of [`text_facet_inverted_sql`]: per distinct
/// non-null value, `total rows − matching rows` (null cells count as
/// non-matching), ordered by non-matching count descending then value
/// ascending.
pub fn reference_text_facet_inverted(
    grid: &Grid,
    col_index: usize,
) -> Result<Vec<(String, usize)>, RefineError> {
    let total = grid.len();
    let mut items = refiners_core::text_facet(grid, col_index)?;
    for (_, count) in &mut items {
        *count = total - *count;
    }
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(items)
}

/// Reference implementation of [`numeric_facet_log_buckets_sql`] over
/// the grid's positive finite numbers. Mirrors the SQL's IEEE-754
/// operation order (`log10`, then `power(10, …)` for edges; exact
/// min/max for the degenerate and last buckets).
pub fn reference_log_buckets(
    grid: &Grid,
    col_index: usize,
    bucket_count: usize,
) -> Result<Vec<(f64, f64, usize)>, RefineError> {
    check_column(grid, col_index)?;
    let mut values = Vec::new();
    for row in grid.rows() {
        if let CellValue::Number(n) = row.get(col_index).expect("row width invariant").value() {
            if n.is_finite() && *n > 0.0 {
                values.push(*n);
            }
        }
    }
    let n = bucket_count.max(1);
    if values.is_empty() {
        return Ok(Vec::new());
    }
    let mn = values.iter().copied().fold(f64::INFINITY, f64::min);
    let mx = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if mn == mx {
        return Ok(vec![(mn, mx, values.len())]);
    }
    let lmin = mn.log10();
    let lmax = mx.log10();
    let width = (lmax - lmin) / n as f64;
    let mut counts = vec![0usize; n];
    for &v in &values {
        let idx = ((v.log10() - lmin) / width).floor() as isize;
        let idx = idx.clamp(0, n as isize - 1) as usize;
        counts[idx] += 1;
    }
    Ok((0..n)
        .map(|i| {
            let lo = 10f64.powf(lmin + i as f64 * width);
            let hi = if i == n - 1 {
                mx
            } else {
                10f64.powf(lmin + (i + 1) as f64 * width)
            };
            (lo, hi, counts[i])
        })
        .collect())
}

/// Reference implementation of [`scatterplot_sql`]: `(x, y)` pairs over
/// rows where both columns hold finite numbers, in row order, sampled
/// every `stride`-th row (1-based rows 1, 1+stride, …) when the matched
/// count exceeds `max_points` (clamped to ≥ 1).
pub fn reference_scatter(
    grid: &Grid,
    col_x: usize,
    col_y: usize,
    max_points: usize,
) -> Result<Vec<(f64, f64)>, RefineError> {
    check_column(grid, col_x)?;
    check_column(grid, col_y)?;
    let max_points = max_points.max(1);
    let mut matched: Vec<(f64, f64)> = Vec::new();
    for row in grid.rows() {
        let x = row.get(col_x).expect("row width invariant").value();
        let y = row.get(col_y).expect("row width invariant").value();
        if let (CellValue::Number(a), CellValue::Number(b)) = (x, y) {
            if a.is_finite() && b.is_finite() {
                matched.push((*a, *b));
            }
        }
    }
    let stride = if matched.len() <= max_points {
        1
    } else {
        matched.len().div_ceil(max_points)
    };
    Ok(matched.into_iter().step_by(stride).collect())
}

/// Reference implementation of [`distinct_counts_sql`]: per column, the
/// number of distinct rendered non-null values (nulls ignored; values
/// that render identically — e.g. `Number(3.5)` and `String("3.5")` —
/// count once).
pub fn reference_distinct_counts(grid: &Grid) -> Vec<usize> {
    use std::borrow::Cow;
    let col_count = grid.column_model().len();
    let mut counts = Vec::with_capacity(col_count);
    let mut buf = String::new();
    for i in 0..col_count {
        let mut seen: std::collections::HashSet<Cow<'_, str>> = std::collections::HashSet::new();
        for row in grid.rows() {
            let value = row.get(i).expect("row width invariant").value();
            match value {
                CellValue::Null => continue,
                CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => {
                    seen.insert(Cow::Borrowed(s.as_str()));
                }
                CellValue::Boolean(b) => {
                    seen.insert(Cow::Borrowed(if *b { "true" } else { "false" }));
                }
                CellValue::Number(n) => {
                    buf.clear();
                    let _ = write!(buf, "{n}");
                    if !seen.contains(buf.as_str()) {
                        seen.insert(Cow::Owned(buf.clone()));
                    }
                }
            }
        }
        counts.push(seen.len());
    }
    counts
}

// ----- additional operations (runtime batch): correlation, percentiles,
// ----- text length statistics, null counts -----

/// Pearson correlation between two number shadow columns over the rows
/// where both hold finite numbers (NULL pairs are ignored by CORR).
/// One row with a single `corr` field; JSON `null` when undefined
/// (fewer than 2 pairs or zero variance — DuckDB returns NaN for
/// those, which the glue's JSON layer serializes as null).
pub fn correlation_sql(table: &str, col_x: usize, col_y: usize) -> String {
    let mut out = String::with_capacity(64 + table.len());
    out.push_str("SELECT CORR(");
    write_number_column(&mut out, col_x);
    out.push_str(", ");
    write_number_column(&mut out, col_y);
    out.push_str(") AS \"corr\" FROM ");
    write_escaped_identifier(&mut out, table);
    out
}

/// Reference Pearson correlation over the rows where both columns hold
/// finite numbers. Returns NaN when undefined (fewer than 2 pairs, or
/// either side has zero variance) — matching DuckDB, whose NaN the
/// glue serializes as JSON null. The reference uses the
/// `Sxy / sqrt(Sxx * Syy)` form; DuckDB's internal form differs in the
/// last ulps (e.g. perfectly linear data yields 0.9999999999999998),
/// which [`super::FLOAT_TOLERANCE`] absorbs.
pub fn reference_correlation(
    grid: &Grid,
    col_x: usize,
    col_y: usize,
) -> Result<f64, RefineError> {
    check_column(grid, col_x)?;
    check_column(grid, col_y)?;
    let mut pairs: Vec<(f64, f64)> = Vec::new();
    for row in grid.rows() {
        let x = row.get(col_x).expect("row width invariant").value();
        let y = row.get(col_y).expect("row width invariant").value();
        if let (CellValue::Number(a), CellValue::Number(b)) = (x, y) {
            if a.is_finite() && b.is_finite() {
                pairs.push((*a, *b));
            }
        }
    }
    if pairs.len() < 2 {
        return Ok(f64::NAN);
    }
    let n = pairs.len() as f64;
    let mean_x = pairs.iter().map(|p| p.0).sum::<f64>() / n;
    let mean_y = pairs.iter().map(|p| p.1).sum::<f64>() / n;
    let mut sxy = 0.0;
    let mut sxx = 0.0;
    let mut syy = 0.0;
    for (x, y) in &pairs {
        let dx = x - mean_x;
        let dy = y - mean_y;
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    if sxx == 0.0 || syy == 0.0 {
        return Ok(f64::NAN);
    }
    Ok(sxy / (sxx * syy).sqrt())
}

/// Percentile contours (P25, P50, P75, P90) over one number shadow
/// column, one row. Uses DuckDB's `quantile_cont` — continuous
/// percentiles with linear interpolation (the PERCENTILE.INC / type-7
/// definition, verified against the bundled engine). All four fields
/// are JSON `null` when the column has no finite numbers.
pub fn percentiles_sql(table: &str, col_index: usize) -> String {
    let mut out = String::with_capacity(192 + table.len());
    out.push_str("SELECT quantile_cont(");
    write_number_column(&mut out, col_index);
    out.push_str(", 0.25) AS \"p25\", quantile_cont(");
    write_number_column(&mut out, col_index);
    out.push_str(", 0.5) AS \"p50\", quantile_cont(");
    write_number_column(&mut out, col_index);
    out.push_str(", 0.75) AS \"p75\", quantile_cont(");
    write_number_column(&mut out, col_index);
    out.push_str(", 0.9) AS \"p90\" FROM ");
    write_escaped_identifier(&mut out, table);
    out
}

/// Reference percentile contours. All fields are NaN when the column
/// has no finite numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct Percentiles {
    pub p25: f64,
    pub p50: f64,
    pub p75: f64,
    pub p90: f64,
}

/// Reference implementation of [`percentiles_sql`]: sorted finite
/// values, continuous percentile with linear interpolation
/// (`rank = p * (n - 1)`, interpolate between the floor and ceil
/// ranks) — the same definition as DuckDB's `quantile_cont`.
pub fn reference_percentiles(
    grid: &Grid,
    col_index: usize,
) -> Result<Percentiles, RefineError> {
    check_column(grid, col_index)?;
    let mut values = finite_numbers(grid, col_index);
    values.sort_by(f64::total_cmp);
    if values.is_empty() {
        return Ok(Percentiles {
            p25: f64::NAN,
            p50: f64::NAN,
            p75: f64::NAN,
            p90: f64::NAN,
        });
    }
    Ok(Percentiles {
        p25: percentile_of(&values, 0.25),
        p50: percentile_of(&values, 0.5),
        p75: percentile_of(&values, 0.75),
        p90: percentile_of(&values, 0.9),
    })
}

/// Continuous percentile of a non-empty sorted slice (type-7 / PERCENTILE.INC).
fn percentile_of(sorted: &[f64], p: f64) -> f64 {
    let n = sorted.len();
    debug_assert!(n > 0);
    let rank = p * (n - 1) as f64;
    let lo = rank.floor() as usize;
    if lo + 1 >= n {
        return sorted[n - 1];
    }
    let frac = rank - lo as f64;
    sorted[lo] + frac * (sorted[lo + 1] - sorted[lo])
}

/// Text length statistics over one rendered-text column: `COUNT`,
/// `AVG(LENGTH(col))`, `MIN(LENGTH(col))`, `MAX(LENGTH(col))` over the
/// non-null cells, one row. DuckDB's `LENGTH` counts Unicode code
/// points, not bytes (verified: `LENGTH('🎉')` = 1) — the reference
/// uses `chars().count()` to match. All statistics except `count` are
/// JSON `null` when the column has no non-null cells.
pub fn text_length_stats_sql(table: &str, col_index: usize) -> String {
    let mut out = String::with_capacity(160 + table.len());
    out.push_str("SELECT COUNT(");
    write_text_column(&mut out, col_index);
    out.push_str(") AS \"count\", AVG(LENGTH(");
    write_text_column(&mut out, col_index);
    out.push_str(")) AS \"avg_len\", MIN(LENGTH(");
    write_text_column(&mut out, col_index);
    out.push_str(")) AS \"min_len\", MAX(LENGTH(");
    write_text_column(&mut out, col_index);
    out.push_str(")) AS \"max_len\" FROM ");
    write_escaped_identifier(&mut out, table);
    out
}

/// Reference text length statistics. `avg_len`/`min_len`/`max_len` are
/// NaN when `count == 0`. Lengths are Unicode code-point counts of the
/// rendered text (matching DuckDB's `LENGTH` and the loaded text
/// column), so every non-null cell — including numbers and booleans —
/// contributes its rendered length.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLenStats {
    pub count: usize,
    pub avg_len: f64,
    pub min_len: f64,
    pub max_len: f64,
}

/// Reference implementation of [`text_length_stats_sql`].
pub fn reference_text_length_stats(
    grid: &Grid,
    col_index: usize,
) -> Result<TextLenStats, RefineError> {
    check_column(grid, col_index)?;
    let mut count = 0usize;
    let mut total = 0.0f64;
    let mut min_len = f64::INFINITY;
    let mut max_len = f64::NEG_INFINITY;
    let mut buf = String::new();
    for row in grid.rows() {
        let value = row.get(col_index).expect("row width invariant").value();
        // Code points, not bytes — matches DuckDB LENGTH.
        let len = match value {
            CellValue::Null => continue,
            CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => s.chars().count(),
            CellValue::Boolean(true) => 4,
            CellValue::Boolean(false) => 5,
            CellValue::Number(n) => {
                buf.clear();
                let _ = write!(buf, "{n}");
                buf.chars().count()
            }
        } as f64;
        count += 1;
        total += len;
        if len < min_len {
            min_len = len;
        }
        if len > max_len {
            max_len = len;
        }
    }
    if count == 0 {
        return Ok(TextLenStats {
            count: 0,
            avg_len: f64::NAN,
            min_len: f64::NAN,
            max_len: f64::NAN,
        });
    }
    Ok(TextLenStats {
        count,
        avg_len: total / count as f64,
        min_len,
        max_len,
    })
}

/// Per-column null counts in one row: `COUNT(*) - COUNT("c{i}")`
/// aliased `"c{i}"` (nulls are what `COUNT(col)` skips).
///
/// Naming deviation: the assignment called this "blank count", but the
/// given formula counts NULLs only, while `refiners-core`'s
/// [`CellValue::is_blank`] also includes empty strings. The
/// empty-string-inclusive variant would be
/// `COUNT(*) - COUNT(NULLIF("c{i}", ''))` — noted here as a follow-up.
pub fn null_counts_sql(table: &str, column_count: usize) -> String {
    debug_assert!(column_count >= 1, "grids always have at least one column");
    let mut out = String::with_capacity(24 + table.len() + column_count.saturating_mul(36));
    out.push_str("SELECT ");
    for i in 0..column_count {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str("COUNT(*) - COUNT(");
        write_text_column(&mut out, i);
        out.push_str(") AS ");
        write_text_column(&mut out, i);
    }
    out.push_str(" FROM ");
    write_escaped_identifier(&mut out, table);
    out
}

/// Reference implementation of [`null_counts_sql`]: per column, the
/// number of [`CellValue::Null`] cells.
pub fn reference_null_counts(grid: &Grid) -> Vec<usize> {
    (0..grid.column_model().len())
        .map(|i| {
            grid.rows()
                .iter()
                .filter(|row| {
                    row.get(i)
                        .expect("row width invariant")
                        .value()
                        .is_null()
                })
                .count()
        })
        .collect()
}

// ----- wasm32 executors + host stubs -----

/// Runs one generated statement (wasm32). Shared by the JSON accessors.
#[cfg(target_arch = "wasm32")]
async fn run_sql(sql: &str) -> Result<String, DuckDbError> {
    validate_query(sql).map_err(DuckDbError::InvalidSql)?;
    bindings::query(sql).await.map_err(DuckDbError::Failed)
}

/// Host-side validation shared by the stubs: generated SQL must pass
/// the ad-hoc query validator.
#[cfg(not(target_arch = "wasm32"))]
fn validate_generated(sql: &str) -> Result<(), DuckDbError> {
    super::validate_query(sql).map_err(DuckDbError::InvalidSql)
}

/// Runs [`column_agg_sql`] and returns the raw JSON row.
///
/// Host targets: validates the generated SQL, then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn column_agg_json(table: &str, col_index: usize) -> Result<String, DuckDbError> {
    run_sql(&column_agg_sql(table, col_index)).await
}

/// Host stub: validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn column_agg_json(table: &str, col_index: usize) -> Result<String, DuckDbError> {
    validate_generated(&column_agg_sql(table, col_index))?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`text_facet_by_name_sql`] and returns the raw JSON rows.
///
/// Host targets: validates the generated SQL, then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn text_facet_by_name_json(table: &str, col_index: usize) -> Result<String, DuckDbError> {
    run_sql(&text_facet_by_name_sql(table, col_index)).await
}

/// Host stub: validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn text_facet_by_name_json(table: &str, col_index: usize) -> Result<String, DuckDbError> {
    validate_generated(&text_facet_by_name_sql(table, col_index))?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`text_facet_inverted_sql`] and returns the raw JSON rows.
///
/// Host targets: validates the generated SQL, then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn text_facet_inverted_json(
    table: &str,
    col_index: usize,
) -> Result<String, DuckDbError> {
    run_sql(&text_facet_inverted_sql(table, col_index)).await
}

/// Host stub: validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn text_facet_inverted_json(
    table: &str,
    col_index: usize,
) -> Result<String, DuckDbError> {
    validate_generated(&text_facet_inverted_sql(table, col_index))?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`numeric_facet_log_buckets_sql`] and returns the raw JSON rows.
///
/// Host targets: validates the generated SQL, then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn numeric_facet_log_buckets_json(
    table: &str,
    col_index: usize,
    bucket_count: usize,
) -> Result<String, DuckDbError> {
    run_sql(&numeric_facet_log_buckets_sql(table, col_index, bucket_count)).await
}

/// Host stub: validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn numeric_facet_log_buckets_json(
    table: &str,
    col_index: usize,
    bucket_count: usize,
) -> Result<String, DuckDbError> {
    validate_generated(&numeric_facet_log_buckets_sql(
        table,
        col_index,
        bucket_count,
    ))?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`scatterplot_sql`] and returns the raw JSON rows.
///
/// Host targets: validates the generated SQL, then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn scatterplot_json(
    table: &str,
    col_x: usize,
    col_y: usize,
    max_points: usize,
) -> Result<String, DuckDbError> {
    run_sql(&scatterplot_sql(table, col_x, col_y, max_points)).await
}

/// Host stub: validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn scatterplot_json(
    table: &str,
    col_x: usize,
    col_y: usize,
    max_points: usize,
) -> Result<String, DuckDbError> {
    validate_generated(&scatterplot_sql(table, col_x, col_y, max_points))?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`distinct_counts_sql`] and returns the raw JSON row.
///
/// Host targets: validates the generated SQL, then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn distinct_counts_json(
    table: &str,
    column_count: usize,
) -> Result<String, DuckDbError> {
    run_sql(&distinct_counts_sql(table, column_count)).await
}

/// Host stub: validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn distinct_counts_json(
    table: &str,
    column_count: usize,
) -> Result<String, DuckDbError> {
    validate_generated(&distinct_counts_sql(table, column_count))?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`correlation_sql`] and returns the raw JSON row.
///
/// Host targets: validates the generated SQL, then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn correlation_json(
    table: &str,
    col_x: usize,
    col_y: usize,
) -> Result<String, DuckDbError> {
    run_sql(&correlation_sql(table, col_x, col_y)).await
}

/// Host stub: validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn correlation_json(
    table: &str,
    col_x: usize,
    col_y: usize,
) -> Result<String, DuckDbError> {
    validate_generated(&correlation_sql(table, col_x, col_y))?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`percentiles_sql`] and returns the raw JSON row.
///
/// Host targets: validates the generated SQL, then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn percentiles_json(
    table: &str,
    col_index: usize,
) -> Result<String, DuckDbError> {
    run_sql(&percentiles_sql(table, col_index)).await
}

/// Host stub: validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn percentiles_json(
    table: &str,
    col_index: usize,
) -> Result<String, DuckDbError> {
    validate_generated(&percentiles_sql(table, col_index))?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`text_length_stats_sql`] and returns the raw JSON row.
///
/// Host targets: validates the generated SQL, then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn text_length_stats_json(
    table: &str,
    col_index: usize,
) -> Result<String, DuckDbError> {
    run_sql(&text_length_stats_sql(table, col_index)).await
}

/// Host stub: validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn text_length_stats_json(
    table: &str,
    col_index: usize,
) -> Result<String, DuckDbError> {
    validate_generated(&text_length_stats_sql(table, col_index))?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`null_counts_sql`] and returns the raw JSON row.
///
/// Host targets: validates the generated SQL, then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn null_counts_json(
    table: &str,
    column_count: usize,
) -> Result<String, DuckDbError> {
    run_sql(&null_counts_sql(table, column_count)).await
}

/// Host stub: validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn null_counts_json(
    table: &str,
    column_count: usize,
) -> Result<String, DuckDbError> {
    validate_generated(&null_counts_sql(table, column_count))?;
    Err(DuckDbError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{has_stacked_statements, text_facet_sql, validate_query};
    use refiners_core::{ColumnModel, Row};

    fn grid(names: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap();
        let rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    // ----- SQL generation (shapes validated against DuckDB CLI v1.4.3) -----

    #[test]
    fn column_agg_sql_matches_validated_shape() {
        assert_eq!(
            column_agg_sql("refine_grid", 2),
            "SELECT COUNT(\"c2__num\") AS \"count\", SUM(\"c2__num\") AS \"sum\", AVG(\"c2__num\") AS \"mean\", MIN(\"c2__num\") AS \"min\", MAX(\"c2__num\") AS \"max\", STDDEV(\"c2__num\") AS \"stddev\" FROM \"refine_grid\""
        );
    }

    // text facet variant sql matches validated shapes
    #[test]
    fn text_fct_variant_sql_match_validated() {
        assert_eq!(
            text_facet_by_count_sql("t", 0),
            text_facet_sql("t", 0)
        );
        assert_eq!(
            text_facet_by_name_sql("t", 1),
            "SELECT \"c1\" AS \"value\", COUNT(*) AS \"count\" FROM \"t\" WHERE \"c1\" IS NOT NULL GROUP BY \"c1\" ORDER BY \"value\" ASC"
        );
        assert_eq!(
            text_facet_inverted_sql("t", 1),
            "SELECT \"c1\" AS \"value\", (SELECT COUNT(*) FROM \"t\") - COUNT(*) AS \"non_matching\" FROM \"t\" WHERE \"c1\" IS NOT NULL GROUP BY \"c1\" ORDER BY \"non_matching\" DESC, \"value\" ASC"
        );
    }

    // log buckets sql matches validated shape and clamps
    #[test]
    fn log_buckets_sql_match_validated_shape() {
        let sql = numeric_facet_log_buckets_sql("refine_grid", 2, 3);
        assert!(sql.contains("WHERE \"c2__num\" > 0"));
        assert!(sql.contains("log10(mn) AS lmin, log10(mx) AS lmax"));
        assert!(sql.contains("CASE WHEN mn IS NULL THEN 0 WHEN mx = mn THEN 1 ELSE 3 END AS n_eff"));
        assert!(sql.contains("(log10(mx) - log10(mn)) / 3 END AS width"));
        assert!(sql.contains("FLOOR((log10(\"c2__num\") - lmin) / width)"));
        assert!(sql.contains("CASE WHEN mx = mn THEN mn ELSE power(10, lmin + r.\"range\" * width) END AS lo"));
        assert!(sql.contains("CASE WHEN r.\"range\" = n_eff - 1 THEN mx ELSE power(10, lmin + (r.\"range\" + 1) * width) END AS hi"));
        // bucket_count clamped to at least 1.
        let clamped = numeric_facet_log_buckets_sql("refine_grid", 2, 0);
        assert!(clamped.contains("ELSE 1 END AS n_eff"));
        assert!(clamped.contains("(log10(mx) - log10(mn)) / 1 END AS width"));
    }

    // scatterplot sql matches validated shape and clamps
    #[test]
    fn scatterplot_sql_match_validated_shape() {
        let sql = scatterplot_sql("refine_grid", 0, 2, 10000);
        assert!(sql.contains("SELECT rowid AS rid, \"c0__num\" AS x, \"c2__num\" AS y FROM \"refine_grid\" WHERE \"c0__num\" IS NOT NULL AND \"c2__num\" IS NOT NULL"));
        assert!(sql.contains("CASE WHEN COUNT(*) <= 10000 THEN 1 ELSE CAST(CEIL(COUNT(*)::DOUBLE / 10000) AS BIGINT) END AS stride"));
        assert!(sql.contains("row_number() OVER (ORDER BY rid) AS rn"));
        assert!(sql.contains("WHERE (rn - 1) % stride = 0 ORDER BY rn"));
        // max_points clamped to at least 1 (avoids division by zero).
        let clamped = scatterplot_sql("refine_grid", 0, 2, 0);
        assert!(clamped.contains("COUNT(*) <= 1 THEN 1"));
        assert!(clamped.contains("COUNT(*)::DOUBLE / 1) AS BIGINT) END AS stride"));
    }

    // distinct counts sql matches validated shape
    #[test]
    fn distinct_cnts_sql_match_validated_shape() {
        assert_eq!(
            distinct_counts_sql("refine_grid", 3),
            "SELECT COUNT(DISTINCT \"c0\") AS \"c0\", COUNT(DISTINCT \"c1\") AS \"c1\", COUNT(DISTINCT \"c2\") AS \"c2\" FROM \"refine_grid\""
        );
    }

    #[test]
    fn generated_sql_passes_the_query_validator() {
        for sql in [
            column_agg_sql("refine_grid", 0),
            text_facet_by_count_sql("refine_grid", 0),
            text_facet_by_name_sql("refine_grid", 0),
            text_facet_inverted_sql("refine_grid", 0),
            numeric_facet_log_buckets_sql("refine_grid", 0, 10),
            scatterplot_sql("refine_grid", 0, 1, 10000),
            distinct_counts_sql("refine_grid", 2),
            column_agg_sql("my\"table", 1),
            scatterplot_sql("my\"table", 0, 1, 5),
            correlation_sql("refine_grid", 0, 1),
            percentiles_sql("refine_grid", 0),
            text_length_stats_sql("refine_grid", 0),
            null_counts_sql("refine_grid", 2),
            correlation_sql("my\"table", 0, 1),
            null_counts_sql("my\"table", 1),
        ] {
            assert!(
                validate_query(&sql).is_ok(),
                "SQL failed validation: {sql}"
            );
            assert!(!has_stacked_statements(&sql));
        }
    }

    // ----- reference implementations -----

    // reference column agg computes sample stats
    #[test]
    fn ref_col_agg_comp_sample_stats() {
        // Values 1,2,3,4 (plus a null and a non-numeric cell):
        // CLI-validated DuckDB result: count 4, sum 10, mean 2.5,
        // min 1, max 4, stddev 1.2909944487358056 (sample).
        let g = grid(
            &["n"],
            vec![
                vec![CellValue::number(1.0)],
                vec![CellValue::number(2.0)],
                vec![CellValue::number(3.0)],
                vec![CellValue::number(4.0)],
                vec![CellValue::Null],
                vec![CellValue::string("7")],
                vec![CellValue::number(f64::NAN)],
            ],
        );
        let agg = reference_column_agg(&g, 0).unwrap();
        assert_eq!(agg.count, 4);
        assert_eq!(agg.sum, 10.0);
        assert_eq!(agg.mean, 2.5);
        assert_eq!(agg.min, 1.0);
        assert_eq!(agg.max, 4.0);
        assert!((agg.stddev - 1.2909944487358056).abs() < 1e-12);
    }

    // reference column agg handles empty and single value
    #[test]
    fn ref_col_agg_hnd_emp_and_single_val() {
        let empty = grid(&["n"], vec![]);
        let agg = reference_column_agg(&empty, 0).unwrap();
        assert_eq!(agg.count, 0);
        assert!(agg.sum.is_nan() && agg.mean.is_nan() && agg.min.is_nan() && agg.max.is_nan() && agg.stddev.is_nan());

        let all_null = grid(&["n"], vec![vec![CellValue::Null], vec![CellValue::string("x")]]);
        assert_eq!(reference_column_agg(&all_null, 0).unwrap().count, 0);

        // Single value: sample stddev undefined (DuckDB returns null).
        let single = grid(&["n"], vec![vec![CellValue::number(5.0)]]);
        let agg = reference_column_agg(&single, 0).unwrap();
        assert_eq!(agg.count, 1);
        assert_eq!(agg.sum, 5.0);
        assert!(agg.stddev.is_nan());

        assert!(matches!(
            reference_column_agg(&single, 3),
            Err(RefineError::ColumnIndexOutOfBounds { index: 3, len: 1 })
        ));
    }

    // reference text facet by name sorts by value
    #[test]
    fn ref_text_fct_by_name_sorts_by_val() {
        let g = grid(
            &["city"],
            vec![
                vec![CellValue::string("Lyon")],
                vec![CellValue::string("Paris")],
                vec![CellValue::string("Lyon")],
                vec![CellValue::string("Nice")],
                vec![CellValue::string("Lyon")],
            ],
        );
        // Default facet: count desc (Lyon 3 first); by name: value asc.
        assert_eq!(
            reference_text_facet_by_name(&g, 0).unwrap(),
            vec![
                ("Lyon".to_string(), 3),
                ("Nice".to_string(), 1),
                ("Paris".to_string(), 1),
            ]
        );
    }

    // reference text facet inverted counts non matching rows
    #[test]
    fn ref_text_fct_inverted_cnts_non_match() {
        // CLI-validated shape: 5 rows total, values x(2), y(2), z(1),
        // one null row -> non_matching z=4, x=3, y=3 (nulls count as
        // non-matching for every value).
        let g = grid(
            &["c1"],
            vec![
                vec![CellValue::string("x")],
                vec![CellValue::string("y")],
                vec![CellValue::string("x")],
                vec![CellValue::Null],
                vec![CellValue::string("z")],
                vec![CellValue::string("y")],
            ],
        );
        // 6 rows here: x=2, y=2, z=1, null=1 -> non_matching x=4, y=4, z=5.
        assert_eq!(
            reference_text_facet_inverted(&g, 0).unwrap(),
            vec![
                ("z".to_string(), 5),
                ("x".to_string(), 4),
                ("y".to_string(), 4),
            ]
        );
        // Empty grid: no choices.
        let empty = grid(&["c1"], vec![]);
        assert_eq!(reference_text_facet_inverted(&empty, 0).unwrap(), vec![]);
    }

    // reference log buckets matches cli validated results
    #[test]
    fn ref_log_buckets_match_cli_validated() {
        // CLI-validated (s3c.sql): values 1,10,100,1000,5,50,500 plus
        // -5, 0, null; n=3 -> [1,10):2, [10,100):2, [100,1000]:3.
        let g = grid(
            &["n"],
            vec![
                vec![CellValue::number(1.0)],
                vec![CellValue::number(10.0)],
                vec![CellValue::number(100.0)],
                vec![CellValue::number(1000.0)],
                vec![CellValue::number(5.0)],
                vec![CellValue::number(50.0)],
                vec![CellValue::number(500.0)],
                vec![CellValue::number(-5.0)],
                vec![CellValue::number(0.0)],
                vec![CellValue::Null],
            ],
        );
        let buckets = reference_log_buckets(&g, 0, 3).unwrap();
        assert_eq!(buckets.len(), 3);
        assert_eq!(buckets[0].2, 2);
        assert_eq!(buckets[1].2, 2);
        assert_eq!(buckets[2].2, 3);
        assert!((buckets[0].0 - 1.0).abs() < 1e-9);
        assert!((buckets[0].1 - 10.0).abs() < 1e-9);
        assert!((buckets[1].0 - 10.0).abs() < 1e-9);
        assert!((buckets[1].1 - 100.0).abs() < 1e-9);
        assert!((buckets[2].0 - 100.0).abs() < 1e-9);
        assert_eq!(buckets[2].1, 1000.0); // last hi is exactly max
        // Non-positive and null values are excluded from the buckets.
        let total: usize = buckets.iter().map(|b| b.2).sum();
        assert_eq!(total, 7);
    }

    // reference log buckets degenerate and empty
    #[test]
    fn ref_log_buckets_degenerate_and_emp() {
        // All positive values equal -> single exact bucket (CLI s3c g2).
        let g = grid(
            &["n"],
            vec![
                vec![CellValue::number(5.0)],
                vec![CellValue::number(5.0)],
                vec![CellValue::number(-1.0)],
            ],
        );
        assert_eq!(reference_log_buckets(&g, 0, 3).unwrap(), vec![(5.0, 5.0, 2)]);
        // No positive values -> no buckets (CLI s3c g3).
        let g = grid(
            &["n"],
            vec![
                vec![CellValue::number(-1.0)],
                vec![CellValue::number(0.0)],
                vec![CellValue::Null],
            ],
        );
        assert_eq!(reference_log_buckets(&g, 0, 3).unwrap(), vec![]);
        // bucket_count clamped to >= 1.
        let g = grid(&["n"], vec![vec![CellValue::number(1.0)], vec![CellValue::number(100.0)]]);
        assert_eq!(reference_log_buckets(&g, 0, 0).unwrap().len(), 1);
    }

    // reference scatter filters and samples deterministically
    #[test]
    fn ref_scatter_filts_samples() {
        // CLI-validated (s3e.sql): 10 rows, 8 matched; max=4 -> stride 2
        // -> (1,10),(5,50),(7,70),(9,90); max=100 -> all 8; max=3 ->
        // stride 3 -> (1,10),(6,60),(9,90).
        let rows: Vec<Vec<CellValue>> = vec![
            vec![CellValue::number(1.0), CellValue::number(10.0)],
            vec![CellValue::number(2.0), CellValue::Null],
            vec![CellValue::Null, CellValue::number(30.0)],
            vec![CellValue::number(4.0), CellValue::number(40.0)],
            vec![CellValue::number(5.0), CellValue::number(50.0)],
            vec![CellValue::number(6.0), CellValue::number(60.0)],
            vec![CellValue::number(7.0), CellValue::number(70.0)],
            vec![CellValue::number(8.0), CellValue::number(80.0)],
            vec![CellValue::number(9.0), CellValue::number(90.0)],
            vec![CellValue::number(10.0), CellValue::number(100.0)],
        ];
        let g = grid(&["a", "b"], rows);
        assert_eq!(
            reference_scatter(&g, 0, 1, 4).unwrap(),
            vec![(1.0, 10.0), (5.0, 50.0), (7.0, 70.0), (9.0, 90.0)]
        );
        assert_eq!(reference_scatter(&g, 0, 1, 100).unwrap().len(), 8);
        assert_eq!(
            reference_scatter(&g, 0, 1, 3).unwrap(),
            vec![(1.0, 10.0), (6.0, 60.0), (9.0, 90.0)]
        );
        // max_points clamped to >= 1: stride = matched count -> 1 point.
        assert_eq!(reference_scatter(&g, 0, 1, 0).unwrap(), vec![(1.0, 10.0)]);
        // Non-finite numbers are excluded like nulls.
        let g = grid(
            &["a", "b"],
            vec![
                vec![CellValue::number(f64::NAN), CellValue::number(1.0)],
                vec![CellValue::number(2.0), CellValue::number(2.0)],
            ],
        );
        assert_eq!(reference_scatter(&g, 0, 1, 100).unwrap(), vec![(2.0, 2.0)]);
        // Out-of-bounds columns are errors.
        assert!(reference_scatter(&g, 0, 5, 100).is_err());
    }

    // reference distinct counts uses rendered text
    #[test]
    fn ref_distinct_cnts_uses_rendered_text() {
        // CLI-validated (s3a.sql): c0 distinct = 4 (null ignored),
        // c1 distinct = 3.
        let g = grid(
            &["c0", "c1"],
            vec![
                vec![CellValue::string("a"), CellValue::string("x")],
                vec![CellValue::string("b"), CellValue::string("y")],
                vec![CellValue::string("c"), CellValue::string("x")],
                vec![CellValue::Null, CellValue::string("y")],
                vec![CellValue::string("d"), CellValue::string("z")],
            ],
        );
        assert_eq!(reference_distinct_counts(&g), vec![4, 3]);
        // Rendered-text semantics: Number(3.5) and String("3.5") collide.
        let g = grid(
            &["n"],
            vec![
                vec![CellValue::number(3.5)],
                vec![CellValue::string("3.5")],
                vec![CellValue::number(3.5)],
                vec![CellValue::Null],
            ],
        );
        assert_eq!(reference_distinct_counts(&g), vec![1]);
    }

    // ----- additional operations: SQL shapes + references -----

    #[test]
    fn correlation_sql_matches_validated_shape() {
        assert_eq!(
            correlation_sql("refine_grid", 0, 1),
            "SELECT CORR(\"c0__num\", \"c1__num\") AS \"corr\" FROM \"refine_grid\""
        );
    }

    #[test]
    fn percentiles_sql_matches_validated_shape() {
        assert_eq!(
            percentiles_sql("refine_grid", 2),
            "SELECT quantile_cont(\"c2__num\", 0.25) AS \"p25\", quantile_cont(\"c2__num\", 0.5) AS \"p50\", quantile_cont(\"c2__num\", 0.75) AS \"p75\", quantile_cont(\"c2__num\", 0.9) AS \"p90\" FROM \"refine_grid\""
        );
    }

    // text length stats sql matches validated shape
    #[test]
    fn text_len_stats_sql_match_validated_shape() {
        assert_eq!(
            text_length_stats_sql("refine_grid", 1),
            "SELECT COUNT(\"c1\") AS \"count\", AVG(LENGTH(\"c1\")) AS \"avg_len\", MIN(LENGTH(\"c1\")) AS \"min_len\", MAX(LENGTH(\"c1\")) AS \"max_len\" FROM \"refine_grid\""
        );
    }

    #[test]
    fn null_counts_sql_matches_validated_shape() {
        assert_eq!(
            null_counts_sql("refine_grid", 2),
            "SELECT COUNT(*) - COUNT(\"c0\") AS \"c0\", COUNT(*) - COUNT(\"c1\") AS \"c1\" FROM \"refine_grid\""
        );
    }

    /// The grid whose loaded table was validated against the CLI
    /// (s5e.sql): number shadows 1,2,3,NULL,4,NULL and 2,1,4,3,NULL,NULL;
    /// rendered texts '1','2','3',NULL,'4','ab' and '2','1','4','3',NULL,'🎉'.
    fn cli_grid() -> Grid {
        grid(
            &["x", "y"],
            vec![
                vec![CellValue::number(1.0), CellValue::number(2.0)],
                vec![CellValue::number(2.0), CellValue::number(1.0)],
                vec![CellValue::number(3.0), CellValue::number(4.0)],
                vec![CellValue::Null, CellValue::number(3.0)],
                vec![CellValue::number(4.0), CellValue::Null],
                vec![CellValue::string("ab"), CellValue::string("🎉")],
            ],
        )
    }

    // reference correlation matches cli validated values
    #[test]
    fn ref_correlation_match_cli_validated_vals() {
        // CLI (s5e.sql): 0.6546536707079772 over the 3 complete pairs.
        let corr = reference_correlation(&cli_grid(), 0, 1).unwrap();
        assert!((corr - 0.6546536707079772).abs() < 1e-12);

        // Perfectly linear data: reference is exact; DuckDB returns
        // 0.9999999999999998 (fp noise) — inside FLOAT_TOLERANCE.
        let linear = grid(
            &["x", "y"],
            vec![
                vec![CellValue::number(1.0), CellValue::number(2.0)],
                vec![CellValue::number(2.0), CellValue::number(4.0)],
                vec![CellValue::number(3.0), CellValue::number(6.0)],
                vec![CellValue::number(4.0), CellValue::number(8.0)],
            ],
        );
        assert!((reference_correlation(&linear, 0, 1).unwrap() - 1.0).abs() < 1e-12);

        // Mixed: CLI-validated 0.6000000000000001, reference 0.6.
        let mixed = grid(
            &["x", "y"],
            vec![
                vec![CellValue::number(1.0), CellValue::number(2.0)],
                vec![CellValue::number(2.0), CellValue::number(1.0)],
                vec![CellValue::number(3.0), CellValue::number(4.0)],
                vec![CellValue::number(4.0), CellValue::number(3.0)],
            ],
        );
        assert!((reference_correlation(&mixed, 0, 1).unwrap() - 0.6).abs() < 1e-12);

        // Fewer than 2 complete pairs -> NaN (DuckDB: NaN -> JSON null).
        let single = grid(
            &["x", "y"],
            vec![vec![CellValue::number(1.0), CellValue::number(2.0)]],
        );
        assert!(reference_correlation(&single, 0, 1).unwrap().is_nan());
        let no_pairs = grid(
            &["x", "y"],
            vec![
                vec![CellValue::number(1.0), CellValue::Null],
                vec![CellValue::Null, CellValue::number(2.0)],
            ],
        );
        assert!(reference_correlation(&no_pairs, 0, 1).unwrap().is_nan());

        // Zero variance on either side -> NaN (CLI: single-value table
        // gives null).
        let constant = grid(
            &["x", "y"],
            vec![
                vec![CellValue::number(5.0), CellValue::number(1.0)],
                vec![CellValue::number(5.0), CellValue::number(2.0)],
            ],
        );
        assert!(reference_correlation(&constant, 0, 1).unwrap().is_nan());

        // Non-finite numbers are excluded like nulls.
        let non_finite = grid(
            &["x", "y"],
            vec![
                vec![CellValue::number(f64::NAN), CellValue::number(1.0)],
                vec![CellValue::number(2.0), CellValue::number(2.0)],
                vec![CellValue::number(3.0), CellValue::number(3.0)],
            ],
        );
        assert!((reference_correlation(&non_finite, 0, 1).unwrap() - 1.0).abs() < 1e-12);

        assert!(reference_correlation(&cli_grid(), 0, 5).is_err());
    }

    // reference percentiles matches cli validated values
    #[test]
    fn ref_percentiles_match_cli_validated_vals() {
        // CLI (s5e.sql): values 1,2,3,4 -> 1.75 / 2.5 / 3.25 / 3.7.
        let p = reference_percentiles(&cli_grid(), 0).unwrap();
        assert!((p.p25 - 1.75).abs() < 1e-12);
        assert!((p.p50 - 2.5).abs() < 1e-12);
        assert!((p.p75 - 3.25).abs() < 1e-12);
        assert!((p.p90 - 3.7).abs() < 1e-12);

        // Empty / all-null column -> all NaN (CLI: all null).
        let empty = grid(&["x"], vec![]);
        let p = reference_percentiles(&empty, 0).unwrap();
        assert!(p.p25.is_nan() && p.p50.is_nan() && p.p75.is_nan() && p.p90.is_nan());
        let all_null = grid(&["x"], vec![vec![CellValue::Null], vec![CellValue::string("a")]]);
        let p = reference_percentiles(&all_null, 0).unwrap();
        assert!(p.p25.is_nan() && p.p90.is_nan());

        // Single value -> that value for all contours (CLI s5d.sql).
        let single = grid(&["x"], vec![vec![CellValue::number(5.0)]]);
        let p = reference_percentiles(&single, 0).unwrap();
        assert_eq!(p.p25, 5.0);
        assert_eq!(p.p50, 5.0);
        assert_eq!(p.p75, 5.0);
        assert_eq!(p.p90, 5.0);

        // Unsorted input is sorted first; interpolation is type-7.
        let unsorted = grid(
            &["x"],
            vec![
                vec![CellValue::number(4.0)],
                vec![CellValue::number(1.0)],
                vec![CellValue::number(3.0)],
                vec![CellValue::number(2.0)],
            ],
        );
        let p = reference_percentiles(&unsorted, 0).unwrap();
        assert!((p.p25 - 1.75).abs() < 1e-12);
        assert!((p.p90 - 3.7).abs() < 1e-12);

        assert!(reference_percentiles(&cli_grid(), 7).is_err());
    }

    // reference text length stats matches cli validated values
    #[test]
    fn ref_text_len_stats_match_cli_validated() {
        // CLI (s5e.sql) c0: texts '1','2','3','4','ab' -> count 5,
        // avg 1.2, min 1, max 2 (numbers render via Rust Display).
        let stats = reference_text_length_stats(&cli_grid(), 0).unwrap();
        assert_eq!(stats.count, 5);
        assert!((stats.avg_len - 1.2).abs() < 1e-12);
        assert_eq!(stats.min_len, 1.0);
        assert_eq!(stats.max_len, 2.0);

        // CLI c1: '2','1','4','3','🎉' -> count 5, avg 1.0, min 1,
        // max 1 — LENGTH counts code points, not bytes.
        let stats = reference_text_length_stats(&cli_grid(), 1).unwrap();
        assert_eq!(stats.count, 5);
        assert!((stats.avg_len - 1.0).abs() < 1e-12);
        assert_eq!(stats.min_len, 1.0);
        assert_eq!(stats.max_len, 1.0);

        // Empty column -> count 0, statistics NaN (CLI: nulls).
        let empty = grid(&["x"], vec![]);
        let stats = reference_text_length_stats(&empty, 0).unwrap();
        assert_eq!(stats.count, 0);
        assert!(stats.avg_len.is_nan() && stats.min_len.is_nan() && stats.max_len.is_nan());

        // All-null column behaves the same.
        let all_null = grid(&["x"], vec![vec![CellValue::Null]]);
        assert_eq!(reference_text_length_stats(&all_null, 0).unwrap().count, 0);

        assert!(reference_text_length_stats(&cli_grid(), 3).is_err());
    }

    #[test]
    fn reference_null_counts_counts_null_cells() {
        // CLI (s5e.sql): one null per column.
        assert_eq!(reference_null_counts(&cli_grid()), vec![1, 1]);
        // Empty grid -> zeros.
        let empty = grid(&["x", "y"], vec![]);
        assert_eq!(reference_null_counts(&empty), vec![0, 0]);
        // All-null column.
        let g = grid(
            &["x", "y"],
            vec![
                vec![CellValue::Null, CellValue::string("a")],
                vec![CellValue::Null, CellValue::Null],
            ],
        );
        assert_eq!(reference_null_counts(&g), vec![2, 1]);
    }

    // ----- host stubs -----

    #[cfg(not(target_arch = "wasm32"))]
    // host stubs validate then report unavailable
    #[test]
    fn host_stubs_vld_then_report_unavailable() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let mut f = std::pin::pin!(column_agg_json("t", 0));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(text_facet_by_name_json("t", 0));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(text_facet_inverted_json("t", 0));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(numeric_facet_log_buckets_json("t", 0, 10));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(scatterplot_json("t", 0, 1, 100));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(distinct_counts_json("t", 2));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(correlation_json("t", 0, 1));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(percentiles_json("t", 0));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(text_length_stats_json("t", 0));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(null_counts_json("t", 2));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }
}
