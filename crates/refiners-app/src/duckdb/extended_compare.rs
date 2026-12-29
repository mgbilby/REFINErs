//! Comparison helpers and proof orchestration for the extended pushdown
//! operations (aggregations, facets, correlation, percentile
//! contours, text length statistics, null counts — see `extended.rs`
//! for the SQL generators and reference implementations).
//!
//! The compare functions check the JSON rows returned by the extended
//! executors against the pure-Rust reference implementations, reusing
//! [`FacetMismatch`], [`PushdownError`] and [`FLOAT_TOLERANCE`] from
//! `compare.rs`. Counts, strings and orderings compare exactly; floats
//! compare within [`FLOAT_TOLERANCE`] (DuckDB `AVG`/`STDDEV`/`power`
//! may differ from the reference's operation order in the last ulp),
//! with `refiners-core`'s `NaN` convention mapping to JSON `null`.
//!
//! The by-name text facet reuses [`super::compare::compare_text_facet`]
//! directly (identical JSON shape); the count-descending variant is
//! the existing text-facet proof.
//!
//! # Implementation note
//!
//! The small JSON helpers below (`parse_rows`, `field`, `uint_field`,
//! `compare_float_field`, `floats_equal`) mirror the private helpers in
//! `compare.rs`; they are duplicated here so this module stays
//! self-contained. `serde_json` is a direct refiners-app dependency.

use refiners_core::Grid;
use serde_json::Value;

use super::compare::{FacetMismatch, PushdownError, FLOAT_TOLERANCE};
use super::extended::{self, ColumnAgg};
#[cfg(not(target_arch = "wasm32"))]
use super::DuckDbError;

// ----- local JSON helpers (see the implementation note above) -----

fn parse_rows(json: &str, what: &'static str) -> Result<Vec<Value>, FacetMismatch> {
    let value: Value = serde_json::from_str(json)
        .map_err(|e| FacetMismatch::Json(format!("{what}: invalid JSON: {e}")))?;
    match value {
        Value::Array(rows) => Ok(rows),
        _ => Err(FacetMismatch::Json(format!(
            "{what}: expected a JSON array of rows"
        ))),
    }
}

fn field<'a>(
    row: &'a Value,
    name: &str,
    what: &'static str,
    index: usize,
) -> Result<&'a Value, FacetMismatch> {
    row.as_object()
        .and_then(|obj| obj.get(name))
        .ok_or_else(|| FacetMismatch::Json(format!("{what} row {index}: missing field \"{name}\"")))
}

fn uint_field(
    row: &Value,
    name: &str,
    what: &'static str,
    index: usize,
) -> Result<usize, FacetMismatch> {
    field(row, name, what, index)?
        .as_u64()
        .map(|v| v as usize)
        .ok_or_else(|| {
            FacetMismatch::Json(format!("{what} row {index}: \"{name}\" is not an unsigned integer"))
        })
}

fn compare_float_field(
    row: &Value,
    name: &str,
    core: f64,
    what: &'static str,
    index: usize,
) -> Result<(), FacetMismatch> {
    let raw = field(row, name, what, index)?;
    let duckdb = match raw {
        Value::Null => None,
        v => Some(v.as_f64().ok_or_else(|| {
            FacetMismatch::Json(format!("{what} row {index}: \"{name}\" is not a number or null"))
        })?),
    };
    floats_equal(core, duckdb, what)
}

/// `core` NaN matches JSON null; otherwise the values must agree within
/// [`FLOAT_TOLERANCE`] (relative, with an absolute floor of 1.0).
fn floats_equal(core: f64, duckdb: Option<f64>, what: &'static str) -> Result<(), FacetMismatch> {
    match (core.is_nan(), duckdb) {
        (true, None) => Ok(()),
        (false, Some(d))
            if (core - d).abs() <= FLOAT_TOLERANCE * core.abs().max(d.abs()).max(1.0) =>
        {
            Ok(())
        }
        (_, d) => Err(FacetMismatch::Float {
            what,
            core,
            duckdb: d.unwrap_or(f64::NAN),
        }),
    }
}

/// Parses a single-row result (column aggregations, distinct counts).
fn parse_single_row(json: &str, what: &'static str) -> Result<Value, FacetMismatch> {
    let rows = parse_rows(json, what)?;
    if rows.len() != 1 {
        return Err(FacetMismatch::Length {
            what: "single-row result",
            core: 1,
            duckdb: rows.len(),
        });
    }
    Ok(rows.into_iter().next().expect("len checked"))
}

// ----- compare functions -----

/// Checks a [`column_agg_sql`](super::extended::column_agg_sql) result
/// row against [`extended::reference_column_agg`]. `count` compares
/// exactly; the float statistics map `NaN` ↔ JSON `null` and compare
/// within [`FLOAT_TOLERANCE`].
pub fn compare_column_agg(core: &ColumnAgg, json: &str) -> Result<(), FacetMismatch> {
    let row = parse_single_row(json, "column aggregation")?;
    let what = "column aggregation";
    let count = uint_field(&row, "count", what, 0)?;
    if count != core.count {
        return Err(FacetMismatch::Count {
            what: "column aggregation count",
            core: core.count,
            duckdb: count,
        });
    }
    compare_float_field(&row, "sum", core.sum, "column aggregation sum", 0)?;
    compare_float_field(&row, "mean", core.mean, "column aggregation mean", 0)?;
    compare_float_field(&row, "min", core.min, "column aggregation min", 0)?;
    compare_float_field(&row, "max", core.max, "column aggregation max", 0)?;
    compare_float_field(&row, "stddev", core.stddev, "column aggregation stddev", 0)?;
    Ok(())
}

/// Checks a [`text_facet_inverted_sql`](super::extended::text_facet_inverted_sql)
/// result (`[{"value": …, "non_matching": …}, …]`, in query order)
/// against [`extended::reference_text_facet_inverted`]. Compared
/// pairwise, so content and ordering must both match.
pub fn compare_text_facet_inverted(
    core: &[(String, usize)],
    json: &str,
) -> Result<(), FacetMismatch> {
    let rows = parse_rows(json, "inverted text facet")?;
    if rows.len() != core.len() {
        return Err(FacetMismatch::Length {
            what: "inverted text facet row count",
            core: core.len(),
            duckdb: rows.len(),
        });
    }
    for (index, ((core_value, core_count), row)) in core.iter().zip(rows.iter()).enumerate() {
        let what = "inverted text facet";
        let value = field(row, "value", what, index)?
            .as_str()
            .ok_or_else(|| {
                FacetMismatch::Json(format!("{what} row {index}: \"value\" is not a string"))
            })?;
        let count = uint_field(row, "non_matching", what, index)?;
        if value != core_value.as_str() {
            return Err(FacetMismatch::Value {
                what: "inverted text facet value",
                core: core_value.clone(),
                duckdb: value.to_string(),
            });
        }
        if count != *core_count {
            return Err(FacetMismatch::Count {
                what: "inverted text facet non_matching",
                core: *core_count,
                duckdb: count,
            });
        }
    }
    Ok(())
}

/// Checks a [`numeric_facet_log_buckets_sql`](super::extended::numeric_facet_log_buckets_sql)
/// result (`[{"idx", "lo", "hi", "c"}, …]`) against
/// [`extended::reference_log_buckets`]. Same comparison rules as the
/// linear buckets: `idx` must equal the row position, `lo`/`hi` within
/// [`FLOAT_TOLERANCE`], `c` exact.
pub fn compare_log_buckets(
    core: &[(f64, f64, usize)],
    json: &str,
) -> Result<(), FacetMismatch> {
    let rows = parse_rows(json, "log-scale buckets")?;
    if rows.len() != core.len() {
        return Err(FacetMismatch::Length {
            what: "log-scale bucket count",
            core: core.len(),
            duckdb: rows.len(),
        });
    }
    for (index, ((core_lo, core_hi, core_count), row)) in
        core.iter().zip(rows.iter()).enumerate()
    {
        let what = "log-scale buckets";
        let idx = uint_field(row, "idx", what, index)?;
        if idx != index {
            return Err(FacetMismatch::Value {
                what: "log-scale bucket index",
                core: index.to_string(),
                duckdb: idx.to_string(),
            });
        }
        compare_float_field(row, "lo", *core_lo, "log-scale bucket lo", index)?;
        compare_float_field(row, "hi", *core_hi, "log-scale bucket hi", index)?;
        let c = uint_field(row, "c", what, index)?;
        if c != *core_count {
            return Err(FacetMismatch::Count {
                what: "log-scale bucket count",
                core: *core_count,
                duckdb: c,
            });
        }
    }
    Ok(())
}

/// Checks a [`scatterplot_sql`](super::extended::scatterplot_sql)
/// result (`[{"x": …, "y": …}, …]`, in query order) against
/// [`extended::reference_scatter`]. Length compares exactly (the
/// sampling cap is part of the contract); coordinates compare within
/// [`FLOAT_TOLERANCE`].
pub fn compare_scatter(core: &[(f64, f64)], json: &str) -> Result<(), FacetMismatch> {
    let rows = parse_rows(json, "scatterplot")?;
    if rows.len() != core.len() {
        return Err(FacetMismatch::Length {
            what: "scatterplot point count",
            core: core.len(),
            duckdb: rows.len(),
        });
    }
    for (index, ((core_x, core_y), row)) in core.iter().zip(rows.iter()).enumerate() {
        compare_float_field(row, "x", *core_x, "scatterplot x", index)?;
        compare_float_field(row, "y", *core_y, "scatterplot y", index)?;
    }
    Ok(())
}

/// Checks a [`distinct_counts_sql`](super::extended::distinct_counts_sql)
/// result row against [`extended::reference_distinct_counts`]: the
/// object must have exactly one `"c{i}"` key per column, each an
/// exact unsigned integer.
pub fn compare_distinct_counts(core: &[usize], json: &str) -> Result<(), FacetMismatch> {
    let row = parse_single_row(json, "distinct counts")?;
    let obj = row.as_object().ok_or_else(|| {
        FacetMismatch::Json("distinct counts: expected a row object".to_string())
    })?;
    if obj.len() != core.len() {
        return Err(FacetMismatch::Length {
            what: "distinct counts column count",
            core: core.len(),
            duckdb: obj.len(),
        });
    }
    for (i, core_count) in core.iter().enumerate() {
        let key = format!("c{i}");
        let value = obj.get(key.as_str()).ok_or_else(|| {
            FacetMismatch::Json(format!("distinct counts: missing key \"{key}\""))
        })?;
        let count = value.as_u64().map(|v| v as usize).ok_or_else(|| {
            FacetMismatch::Json(format!("distinct counts: \"{key}\" is not an unsigned integer"))
        })?;
        if count != *core_count {
            return Err(FacetMismatch::Count {
                what: "distinct count",
                core: *core_count,
                duckdb: count,
            });
        }
    }
    Ok(())
}

/// Checks a [`null_counts_sql`](super::extended::null_counts_sql)
/// result row against [`extended::reference_null_counts`]. Identical
/// JSON shape to distinct counts (one `"c{i}"` key per column, exact
/// unsigned integers), so the distinct-counts comparer applies
/// directly.
pub fn compare_null_counts(core: &[usize], json: &str) -> Result<(), FacetMismatch> {
    compare_distinct_counts(core, json)
}

/// Checks a [`correlation_sql`](super::extended::correlation_sql)
/// result row (`[{"corr": …}]`) against
/// [`extended::reference_correlation`]. The single float field maps
/// `NaN` ↔ JSON `null` (DuckDB returns NaN for fewer than 2 pairs or
/// zero variance) and otherwise compares within [`FLOAT_TOLERANCE`].
pub fn compare_correlation(core: f64, json: &str) -> Result<(), FacetMismatch> {
    let row = parse_single_row(json, "correlation")?;
    compare_float_field(&row, "corr", core, "correlation", 0)
}

/// Checks a [`percentiles_sql`](super::extended::percentiles_sql)
/// result row (`[{"p25", "p50", "p75", "p90"}]`) against
/// [`extended::reference_percentiles`]. All four fields map `NaN` ↔
/// JSON `null` and compare within [`FLOAT_TOLERANCE`].
pub fn compare_percentiles(
    core: &extended::Percentiles,
    json: &str,
) -> Result<(), FacetMismatch> {
    let row = parse_single_row(json, "percentiles")?;
    compare_float_field(&row, "p25", core.p25, "percentiles p25", 0)?;
    compare_float_field(&row, "p50", core.p50, "percentiles p50", 0)?;
    compare_float_field(&row, "p75", core.p75, "percentiles p75", 0)?;
    compare_float_field(&row, "p90", core.p90, "percentiles p90", 0)?;
    Ok(())
}

/// Checks a [`text_length_stats_sql`](super::extended::text_length_stats_sql)
/// result row (`[{"count", "avg_len", "min_len", "max_len"}]`) against
/// [`extended::reference_text_length_stats`]. `count` compares
/// exactly; the three length statistics map `NaN` ↔ JSON `null` and
/// compare within [`FLOAT_TOLERANCE`].
pub fn compare_text_length_stats(
    core: &extended::TextLenStats,
    json: &str,
) -> Result<(), FacetMismatch> {
    let row = parse_single_row(json, "text length statistics")?;
    let what = "text length statistics";
    let count = uint_field(&row, "count", what, 0)?;
    if count != core.count {
        return Err(FacetMismatch::Count {
            what: "text length statistics count",
            core: core.count,
            duckdb: count,
        });
    }
    compare_float_field(&row, "avg_len", core.avg_len, "text length statistics avg_len", 0)?;
    compare_float_field(&row, "min_len", core.min_len, "text length statistics min_len", 0)?;
    compare_float_field(&row, "max_len", core.max_len, "text length statistics max_len", 0)?;
    Ok(())
}

// ----- prove_* orchestration (wasm32) + host stubs -----

/// Proves the column-aggregation pushdown for a grid already loaded
/// into `table` via [`super::load_grid`].
///
/// Host targets: the reference still runs (pure Rust), then reports
/// [`PushdownError::DuckDb`] with [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn prove_column_agg(
    grid: &Grid,
    table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let core = extended::reference_column_agg(grid, col_index)?;
    let json = extended::column_agg_json(table, col_index).await?;
    compare_column_agg(&core, &json)?;
    Ok(())
}

/// Host stub: runs the reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_column_agg(
    grid: &Grid,
    _table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let _ = extended::reference_column_agg(grid, col_index)?;
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

/// Proves the by-name text-facet pushdown (reuses
/// [`super::compare::compare_text_facet`], identical JSON shape).
///
/// Host targets: the reference still runs, then reports unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn prove_text_facet_by_name(
    grid: &Grid,
    table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let core = extended::reference_text_facet_by_name(grid, col_index)?;
    let json = extended::text_facet_by_name_json(table, col_index).await?;
    super::compare::compare_text_facet(&core, &json)?;
    Ok(())
}

/// Host stub: runs the reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_text_facet_by_name(
    grid: &Grid,
    _table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let _ = extended::reference_text_facet_by_name(grid, col_index)?;
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

/// Proves the inverted text-facet pushdown.
///
/// Host targets: the reference still runs, then reports unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn prove_text_facet_inverted(
    grid: &Grid,
    table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let core = extended::reference_text_facet_inverted(grid, col_index)?;
    let json = extended::text_facet_inverted_json(table, col_index).await?;
    compare_text_facet_inverted(&core, &json)?;
    Ok(())
}

/// Host stub: runs the reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_text_facet_inverted(
    grid: &Grid,
    _table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let _ = extended::reference_text_facet_inverted(grid, col_index)?;
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

/// Proves the log-scale bucket pushdown.
///
/// Host targets: the reference still runs, then reports unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn prove_log_buckets(
    grid: &Grid,
    table: &str,
    col_index: usize,
    bucket_count: usize,
) -> Result<(), PushdownError> {
    let core = extended::reference_log_buckets(grid, col_index, bucket_count)?;
    let json = extended::numeric_facet_log_buckets_json(table, col_index, bucket_count).await?;
    compare_log_buckets(&core, &json)?;
    Ok(())
}

/// Host stub: runs the reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_log_buckets(
    grid: &Grid,
    _table: &str,
    col_index: usize,
    bucket_count: usize,
) -> Result<(), PushdownError> {
    let _ = extended::reference_log_buckets(grid, col_index, bucket_count)?;
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

/// Proves the scatterplot pushdown (including the sampling cap).
///
/// Host targets: the reference still runs, then reports unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn prove_scatter(
    grid: &Grid,
    table: &str,
    col_x: usize,
    col_y: usize,
    max_points: usize,
) -> Result<(), PushdownError> {
    let core = extended::reference_scatter(grid, col_x, col_y, max_points)?;
    let json = extended::scatterplot_json(table, col_x, col_y, max_points).await?;
    compare_scatter(&core, &json)?;
    Ok(())
}

/// Host stub: runs the reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_scatter(
    grid: &Grid,
    _table: &str,
    col_x: usize,
    col_y: usize,
    max_points: usize,
) -> Result<(), PushdownError> {
    let _ = extended::reference_scatter(grid, col_x, col_y, max_points)?;
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

// ----- prepared sweep proofs (prepare once, query many) -----

/// Proves the log-scale bucket pushdown across a sweep of bucket counts
/// using ONE prepared statement ([`extended::numeric_facet_log_buckets_prepared_sql`]
/// binds the count as `?::BIGINT` parameters, CLI-validated with both
/// integer and double bindings against the bundled engine). Each
/// count's buckets are compared against [`extended::reference_log_buckets`].
/// An empty sweep passes vacuously.
///
/// Host targets: the reference runs for each count, then reports
/// unavailable (an empty sweep passes, mirroring wasm32).
#[cfg(target_arch = "wasm32")]
pub async fn prove_log_buckets_sweep(
    grid: &Grid,
    table: &str,
    col_index: usize,
    bucket_counts: &[usize],
) -> Result<(), PushdownError> {
    if bucket_counts.is_empty() {
        return Ok(());
    }
    let stmt = super::PreparedStatement::prepare(
        &extended::numeric_facet_log_buckets_prepared_sql(table, col_index),
    )
    .await?;
    let run: Result<(), PushdownError> = async {
        for &n in bucket_counts {
            let core = extended::reference_log_buckets(grid, col_index, n)?;
            let json = stmt
                .query(&extended::numeric_facet_log_buckets_params_json(n))
                .await?;
            compare_log_buckets(&core, &json)?;
        }
        Ok(())
    }
    .await;
    let close = stmt.close().await;
    run?;
    close?;
    Ok(())
}

/// Host stub: runs the reference for each count, then reports
/// unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_log_buckets_sweep(
    grid: &Grid,
    _table: &str,
    col_index: usize,
    bucket_counts: &[usize],
) -> Result<(), PushdownError> {
    if bucket_counts.is_empty() {
        return Ok(());
    }
    for &n in bucket_counts {
        let _ = extended::reference_log_buckets(grid, col_index, n)?;
    }
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

/// Proves the scatterplot pushdown across a sweep of max-point caps
/// using ONE prepared statement ([`extended::scatterplot_prepared_sql`]
/// binds the cap as `?::BIGINT` parameters, CLI-validated with both
/// integer and double bindings). Each cap's points are compared against
/// [`extended::reference_scatter`]. An empty sweep passes vacuously.
///
/// Host targets: the reference runs for each cap, then reports
/// unavailable (an empty sweep passes, mirroring wasm32).
#[cfg(target_arch = "wasm32")]
pub async fn prove_scatter_sweep(
    grid: &Grid,
    table: &str,
    col_x: usize,
    col_y: usize,
    max_points_list: &[usize],
) -> Result<(), PushdownError> {
    if max_points_list.is_empty() {
        return Ok(());
    }
    let stmt =
        super::PreparedStatement::prepare(&extended::scatterplot_prepared_sql(table, col_x, col_y))
            .await?;
    let run: Result<(), PushdownError> = async {
        for &max in max_points_list {
            let core = extended::reference_scatter(grid, col_x, col_y, max)?;
            let json = stmt.query(&extended::scatterplot_params_json(max)).await?;
            compare_scatter(&core, &json)?;
        }
        Ok(())
    }
    .await;
    let close = stmt.close().await;
    run?;
    close?;
    Ok(())
}

/// Host stub: runs the reference for each cap, then reports
/// unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_scatter_sweep(
    grid: &Grid,
    _table: &str,
    col_x: usize,
    col_y: usize,
    max_points_list: &[usize],
) -> Result<(), PushdownError> {
    if max_points_list.is_empty() {
        return Ok(());
    }
    for &max in max_points_list {
        let _ = extended::reference_scatter(grid, col_x, col_y, max)?;
    }
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

/// Proves the per-column distinct-count pushdown.
///
/// Host targets: the reference still runs, then reports unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn prove_distinct_counts(grid: &Grid, table: &str) -> Result<(), PushdownError> {
    let core = extended::reference_distinct_counts(grid);
    let json = extended::distinct_counts_json(table, grid.column_model().len()).await?;
    compare_distinct_counts(&core, &json)?;
    Ok(())
}

/// Host stub: runs the reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_distinct_counts(grid: &Grid, _table: &str) -> Result<(), PushdownError> {
    let _ = extended::reference_distinct_counts(grid);
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

/// Proves the cross-column correlation pushdown.
///
/// Host targets: the reference still runs, then reports unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn prove_correlation(
    grid: &Grid,
    table: &str,
    col_x: usize,
    col_y: usize,
) -> Result<(), PushdownError> {
    let core = extended::reference_correlation(grid, col_x, col_y)?;
    let json = extended::correlation_json(table, col_x, col_y).await?;
    compare_correlation(core, &json)?;
    Ok(())
}

/// Host stub: runs the reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_correlation(
    grid: &Grid,
    _table: &str,
    col_x: usize,
    col_y: usize,
) -> Result<(), PushdownError> {
    let _ = extended::reference_correlation(grid, col_x, col_y)?;
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

/// Proves the percentile-contour pushdown.
///
/// Host targets: the reference still runs, then reports unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn prove_percentiles(
    grid: &Grid,
    table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let core = extended::reference_percentiles(grid, col_index)?;
    let json = extended::percentiles_json(table, col_index).await?;
    compare_percentiles(&core, &json)?;
    Ok(())
}

/// Host stub: runs the reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_percentiles(
    grid: &Grid,
    _table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let _ = extended::reference_percentiles(grid, col_index)?;
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

/// Proves the text-length-statistics pushdown.
///
/// Host targets: the reference still runs, then reports unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn prove_text_length_stats(
    grid: &Grid,
    table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let core = extended::reference_text_length_stats(grid, col_index)?;
    let json = extended::text_length_stats_json(table, col_index).await?;
    compare_text_length_stats(&core, &json)?;
    Ok(())
}

/// Host stub: runs the reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_text_length_stats(
    grid: &Grid,
    _table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let _ = extended::reference_text_length_stats(grid, col_index)?;
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

/// Proves the per-column null-count pushdown.
///
/// Host targets: the reference still runs, then reports unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn prove_null_counts(grid: &Grid, table: &str) -> Result<(), PushdownError> {
    let core = extended::reference_null_counts(grid);
    let json = extended::null_counts_json(table, grid.column_model().len()).await?;
    compare_null_counts(&core, &json)?;
    Ok(())
}

/// Host stub: runs the reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_null_counts(grid: &Grid, _table: &str) -> Result<(), PushdownError> {
    let _ = extended::reference_null_counts(grid);
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

#[cfg(test)]
mod tests {
    use super::*;
    use refiners_core::{CellValue, ColumnModel, Row};

    fn grid(names: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap();
        let rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    fn agg(count: usize, sum: f64, mean: f64, min: f64, max: f64, stddev: f64) -> ColumnAgg {
        ColumnAgg {
            count,
            sum,
            mean,
            min,
            max,
            stddev,
        }
    }

    // ----- compare_column_agg -----

    #[test]
    fn column_agg_cli_captured_shape_passes() {
        // CLI-validated (s3a.sql): values 1,2,3,4 -> count 4, sum 10,
        // mean 2.5, min 1, max 4, sample stddev 1.2909944487358056.
        // JS numbers serialize without a trailing .0.
        let core = agg(4, 10.0, 2.5, 1.0, 4.0, 1.2909944487358056);
        let json = r#"[{"count":4,"sum":10,"mean":2.5,"min":1,"max":4,"stddev":1.2909944487358056}]"#;
        assert!(compare_column_agg(&core, json).is_ok());
    }

    // column agg empty and single value map null to nan
    #[test]
    fn col_agg_emp_single_val_map_null_nan() {
        // Empty column: every statistic null (CLI s3b.sql).
        let core = agg(0, f64::NAN, f64::NAN, f64::NAN, f64::NAN, f64::NAN);
        let json = r#"[{"count":0,"sum":null,"mean":null,"min":null,"max":null,"stddev":null}]"#;
        assert!(compare_column_agg(&core, json).is_ok());
        // Single value: sample stddev null (CLI s3b.sql).
        let core = agg(1, 5.0, 5.0, 5.0, 5.0, f64::NAN);
        let json = r#"[{"count":1,"sum":5,"mean":5,"min":5,"max":5,"stddev":null}]"#;
        assert!(compare_column_agg(&core, json).is_ok());
        // …but a number where the reference has NaN is a mismatch.
        let json = r#"[{"count":1,"sum":5,"mean":5,"min":5,"max":5,"stddev":0}]"#;
        assert!(matches!(
            compare_column_agg(&core, json),
            Err(FacetMismatch::Float { what: "column aggregation stddev", .. })
        ));
    }

    // column agg detects mismatches and applies tolerance
    #[test]
    fn col_agg_detects_mismatches_applies() {
        let core = agg(4, 10.0, 2.5, 1.0, 4.0, 1.2909944487358056);
        // Wrong count.
        let json = r#"[{"count":5,"sum":10,"mean":2.5,"min":1,"max":4,"stddev":1.2909944487358056}]"#;
        assert!(matches!(
            compare_column_agg(&core, json),
            Err(FacetMismatch::Count { what: "column aggregation count", core: 4, duckdb: 5 })
        ));
        // Last-ulp mean difference passes…
        let json = r#"[{"count":4,"sum":10,"mean":2.5000000001,"min":1,"max":4,"stddev":1.2909944487358056}]"#;
        assert!(compare_column_agg(&core, json).is_ok());
        // …a real difference fails.
        let json = r#"[{"count":4,"sum":10,"mean":3.0,"min":1,"max":4,"stddev":1.2909944487358056}]"#;
        assert!(matches!(
            compare_column_agg(&core, json),
            Err(FacetMismatch::Float { what: "column aggregation mean", .. })
        ));
        // Wrong row count / malformed.
        assert!(matches!(
            compare_column_agg(&core, "[]"),
            Err(FacetMismatch::Length { .. })
        ));
        assert!(matches!(
            compare_column_agg(&core, "not json"),
            Err(FacetMismatch::Json(_))
        ));
    }

    // ----- compare_text_facet_inverted -----

    #[test]
    fn inverted_facet_cli_captured_shape_passes() {
        // CLI-validated (s3a.sql): 5 rows, x(2), y(2), z(1), one null ->
        // non_matching z=4, x=3, y=3, ordered non_matching desc, value asc.
        let core = vec![
            ("z".to_string(), 4usize),
            ("x".to_string(), 3),
            ("y".to_string(), 3),
        ];
        let json = r#"[{"value":"z","non_matching":4},{"value":"x","non_matching":3},{"value":"y","non_matching":3}]"#;
        assert!(compare_text_facet_inverted(&core, json).is_ok());
        assert!(compare_text_facet_inverted(&[], "[]").is_ok());
    }

    #[test]
    fn inverted_facet_detects_mismatches() {
        let core = vec![("a".to_string(), 4usize), ("b".to_string(), 3)];
        // Swapped order.
        let json = r#"[{"value":"b","non_matching":3},{"value":"a","non_matching":4}]"#;
        assert!(matches!(
            compare_text_facet_inverted(&core, json),
            Err(FacetMismatch::Value { what: "inverted text facet value", .. })
        ));
        // Wrong count.
        let json = r#"[{"value":"a","non_matching":5},{"value":"b","non_matching":3}]"#;
        assert!(matches!(
            compare_text_facet_inverted(&core, json),
            Err(FacetMismatch::Count { what: "inverted text facet non_matching", .. })
        ));
        // Wrong length / malformed.
        let json = r#"[{"value":"a","non_matching":4}]"#;
        assert!(matches!(
            compare_text_facet_inverted(&core, json),
            Err(FacetMismatch::Length { .. })
        ));
        assert!(matches!(
            compare_text_facet_inverted(&core, r#"[{"value":"a","count":4},{"value":"b","count":3}]"#),
            Err(FacetMismatch::Json(_))
        ));
    }

    // ----- compare_log_buckets -----

    #[test]
    fn log_buckets_cli_captured_shape_passes() {
        // CLI-validated (s3c.sql): values 1,5,10,50,100,500,1000 (plus
        // -5, 0, null excluded), n=3 -> [1,10):2, [10,100):2, [100,1000]:3.
        let core = vec![
            (1.0, 10.0, 2usize),
            (10.0, 100.0, 2),
            (100.0, 1000.0, 3),
        ];
        let json = r#"[{"idx":0,"lo":1,"hi":10,"c":2},{"idx":1,"lo":10,"hi":100,"c":2},{"idx":2,"lo":100,"hi":1000,"c":3}]"#;
        assert!(compare_log_buckets(&core, json).is_ok());
        // Degenerate single bucket with exact bounds (CLI s3c g2).
        let core = vec![(5.0, 5.0, 2usize)];
        let json = r#"[{"idx":0,"lo":5,"hi":5,"c":2}]"#;
        assert!(compare_log_buckets(&core, json).is_ok());
        // No positive values -> no rows (CLI s3c g3).
        assert!(compare_log_buckets(&[], "[]").is_ok());
    }

    #[test]
    fn log_buckets_tolerance_and_mismatches() {
        let core = vec![(1.0, 10.0, 2usize), (10.0, 100.0, 2)];
        // power(10, log10(x)) ulp noise on an edge passes…
        let json = r#"[{"idx":0,"lo":1.0000000001,"hi":10,"c":2},{"idx":1,"lo":10,"hi":100,"c":2}]"#;
        assert!(compare_log_buckets(&core, json).is_ok());
        // …a real edge difference fails.
        let json = r#"[{"idx":0,"lo":2,"hi":10,"c":2},{"idx":1,"lo":10,"hi":100,"c":2}]"#;
        assert!(matches!(
            compare_log_buckets(&core, json),
            Err(FacetMismatch::Float { what: "log-scale bucket lo", .. })
        ));
        // Wrong bucket count.
        let json = r#"[{"idx":0,"lo":1,"hi":10,"c":3},{"idx":1,"lo":10,"hi":100,"c":2}]"#;
        assert!(matches!(
            compare_log_buckets(&core, json),
            Err(FacetMismatch::Count { what: "log-scale bucket count", .. })
        ));
        // Out-of-order indices.
        let json = r#"[{"idx":1,"lo":1,"hi":10,"c":2},{"idx":0,"lo":10,"hi":100,"c":2}]"#;
        assert!(matches!(
            compare_log_buckets(&core, json),
            Err(FacetMismatch::Value { what: "log-scale bucket index", .. })
        ));
        // Wrong length.
        let json = r#"[{"idx":0,"lo":1,"hi":10,"c":2}]"#;
        assert!(matches!(
            compare_log_buckets(&core, json),
            Err(FacetMismatch::Length { .. })
        ));
    }

    // ----- compare_scatter -----

    #[test]
    fn scatter_cli_captured_shape_passes() {
        // CLI-validated (s3e.sql): 8 matched rows, max=4 -> stride 2.
        let core = vec![
            (1.0, 10.0),
            (5.0, 50.0),
            (7.0, 70.0),
            (9.0, 90.0),
        ];
        let json = r#"[{"x":1,"y":10},{"x":5,"y":50},{"x":7,"y":70},{"x":9,"y":90}]"#;
        assert!(compare_scatter(&core, json).is_ok());
        assert!(compare_scatter(&[], "[]").is_ok());
    }

    // scatter detects mismatches and applies tolerance
    #[test]
    fn scatter_detects_mismatches_applies() {
        let core = vec![(1.0, 10.0), (5.0, 50.0)];
        // Ulp-level coordinate noise passes…
        let json = r#"[{"x":1.0000000001,"y":10},{"x":5,"y":50}]"#;
        assert!(compare_scatter(&core, json).is_ok());
        // …a real coordinate difference fails.
        let json = r#"[{"x":1,"y":10},{"x":5,"y":51}]"#;
        assert!(matches!(
            compare_scatter(&core, json),
            Err(FacetMismatch::Float { what: "scatterplot y", .. })
        ));
        // Length mismatch (sampling cap contract).
        let json = r#"[{"x":1,"y":10}]"#;
        assert!(matches!(
            compare_scatter(&core, json),
            Err(FacetMismatch::Length { what: "scatterplot point count", .. })
        ));
        // Missing field.
        let json = r#"[{"x":1,"y":10},{"x":5}]"#;
        assert!(matches!(
            compare_scatter(&core, json),
            Err(FacetMismatch::Json(_))
        ));
    }

    // ----- compare_distinct_counts -----

    // distinct counts cli captured shape passes
    #[test]
    fn distinct_cnts_cli_captured_shape_passes() {
        // CLI-validated (s3a.sql): c0 distinct 4, c1 distinct 3.
        let json = r#"[{"c0":4,"c1":3}]"#;
        assert!(compare_distinct_counts(&[4, 3], json).is_ok());
        assert!(compare_distinct_counts(&[0], r#"[{"c0":0}]"#).is_ok());
    }

    #[test]
    fn distinct_counts_detects_mismatches() {
        // Wrong value.
        let json = r#"[{"c0":4,"c1":2}]"#;
        assert!(matches!(
            compare_distinct_counts(&[4, 3], json),
            Err(FacetMismatch::Count { what: "distinct count", core: 3, duckdb: 2 })
        ));
        // Missing key.
        let json = r#"[{"c0":4}]"#;
        assert!(matches!(
            compare_distinct_counts(&[4, 3], json),
            Err(FacetMismatch::Length { .. }) | Err(FacetMismatch::Json(_))
        ));
        // Extra key.
        let json = r#"[{"c0":4,"c1":3,"c2":1}]"#;
        assert!(matches!(
            compare_distinct_counts(&[4, 3], json),
            Err(FacetMismatch::Length { .. })
        ));
        // Malformed.
        assert!(matches!(
            compare_distinct_counts(&[4], "not json"),
            Err(FacetMismatch::Json(_))
        ));
        assert!(matches!(
            compare_distinct_counts(&[4], r#"[{"c0":"4"}]"#),
            Err(FacetMismatch::Json(_))
        ));
    }

    // ----- by-name facet reuses the slice-2 comparer -----

    #[test]
    fn by_name_facet_proof_uses_slice2_comparer() {
        // The by-name variant has the same JSON shape as the default
        // facet, so the slice-2 comparer applies directly.
        // Data chosen so count-desc and by-name orderings differ:
        // Paris is most frequent but alphabetically last.
        let g = grid(
            &["city"],
            vec![
                vec![CellValue::string("Paris")],
                vec![CellValue::string("Lyon")],
                vec![CellValue::string("Paris")],
                vec![CellValue::string("Nice")],
                vec![CellValue::string("Paris")],
            ],
        );
        let core = extended::reference_text_facet_by_name(&g, 0).unwrap();
        // By-name ordering: value ascending.
        let json = r#"[{"value":"Lyon","count":1},{"value":"Nice","count":1},{"value":"Paris","count":3}]"#;
        assert!(super::super::compare::compare_text_facet(&core, json).is_ok());
        // The default (count-desc) ordering would NOT match this JSON:
        // count-desc gives Paris(3) first, then Lyon(1), Nice(1) by name.
        let default_order = refiners_core::text_facet(&g, 0).unwrap();
        assert!(super::super::compare::compare_text_facet(&default_order, json).is_err());
    }

    // ----- compare_correlation -----

    #[test]
    fn correlation_cli_captured_shape_passes() {
        // CLI-validated (s5e.sql): 3 complete pairs -> 0.6546536707079772.
        assert!(compare_correlation(0.6546536707079772, r#"[{"corr":0.6546536707079772}]"#).is_ok());
        // Undefined (fewer than 2 pairs / zero variance): DuckDB NaN ->
        // JSON null, reference NaN (CLI s5d.sql).
        assert!(compare_correlation(f64::NAN, r#"[{"corr":null}]"#).is_ok());
        // Perfectly linear data: DuckDB returns 0.9999999999999998
        // (fp noise) against the reference's exact 1.0 — inside
        // FLOAT_TOLERANCE.
        assert!(compare_correlation(1.0, r#"[{"corr":0.9999999999999998}]"#).is_ok());
    }

    #[test]
    fn correlation_detects_mismatches() {
        // A number where the reference has NaN.
        assert!(matches!(
            compare_correlation(f64::NAN, r#"[{"corr":0.5}]"#),
            Err(FacetMismatch::Float { what: "correlation", .. })
        ));
        // Null where the reference has a value.
        assert!(matches!(
            compare_correlation(0.6, r#"[{"corr":null}]"#),
            Err(FacetMismatch::Float { what: "correlation", .. })
        ));
        // Real value difference.
        assert!(matches!(
            compare_correlation(0.6, r#"[{"corr":0.9}]"#),
            Err(FacetMismatch::Float { what: "correlation", .. })
        ));
        // Wrong row count / missing field / malformed.
        assert!(matches!(
            compare_correlation(0.6, "[]"),
            Err(FacetMismatch::Length { .. })
        ));
        assert!(matches!(
            compare_correlation(0.6, r#"[{"value":0.6}]"#),
            Err(FacetMismatch::Json(_))
        ));
        assert!(matches!(
            compare_correlation(0.6, "not json"),
            Err(FacetMismatch::Json(_))
        ));
    }

    // ----- compare_percentiles -----

    fn percentiles(p25: f64, p50: f64, p75: f64, p90: f64) -> extended::Percentiles {
        extended::Percentiles { p25, p50, p75, p90 }
    }

    #[test]
    fn percentiles_cli_captured_shape_passes() {
        // CLI-validated (s5e.sql): values 1,2,3,4 -> 1.75/2.5/3.25/3.7.
        let core = percentiles(1.75, 2.5, 3.25, 3.7);
        let json = r#"[{"p25":1.75,"p50":2.5,"p75":3.25,"p90":3.7}]"#;
        assert!(compare_percentiles(&core, json).is_ok());
        // Empty column: all null (CLI s5d.sql).
        let core = percentiles(f64::NAN, f64::NAN, f64::NAN, f64::NAN);
        let json = r#"[{"p25":null,"p50":null,"p75":null,"p90":null}]"#;
        assert!(compare_percentiles(&core, json).is_ok());
        // Single value: JS numbers serialize without a trailing .0
        // (CLI s5d.sql shows 5.0; the glue's JSON.stringify gives 5).
        let core = percentiles(5.0, 5.0, 5.0, 5.0);
        let json = r#"[{"p25":5,"p50":5,"p75":5,"p90":5}]"#;
        assert!(compare_percentiles(&core, json).is_ok());
    }

    #[test]
    fn percentiles_detects_mismatches() {
        let core = percentiles(1.75, 2.5, 3.25, 3.7);
        // One contour off.
        let json = r#"[{"p25":1.75,"p50":2.5,"p75":3.25,"p90":4.0}]"#;
        assert!(matches!(
            compare_percentiles(&core, json),
            Err(FacetMismatch::Float { what: "percentiles p90", .. })
        ));
        // Number where the reference has NaN.
        let core = percentiles(f64::NAN, f64::NAN, f64::NAN, f64::NAN);
        let json = r#"[{"p25":null,"p50":null,"p75":null,"p90":1}]"#;
        assert!(matches!(
            compare_percentiles(&core, json),
            Err(FacetMismatch::Float { what: "percentiles p90", .. })
        ));
        // Wrong row count / missing field.
        let core = percentiles(1.75, 2.5, 3.25, 3.7);
        assert!(matches!(
            compare_percentiles(&core, "[]"),
            Err(FacetMismatch::Length { .. })
        ));
        assert!(matches!(
            compare_percentiles(&core, r#"[{"p25":1.75,"p50":2.5,"p75":3.25}]"#),
            Err(FacetMismatch::Json(_))
        ));
    }

    // ----- compare_text_length_stats -----

    fn len_stats(count: usize, avg: f64, min: f64, max: f64) -> extended::TextLenStats {
        extended::TextLenStats {
            count,
            avg_len: avg,
            min_len: min,
            max_len: max,
        }
    }

    // text length stats cli captured shape passes
    #[test]
    fn text_len_stats_cli_captured_shape_passes() {
        // CLI-validated (s5e.sql) c0: '1','2','3','4','ab' -> count 5,
        // avg 1.2, min 1, max 2.
        let core = len_stats(5, 1.2, 1.0, 2.0);
        let json = r#"[{"count":5,"avg_len":1.2,"min_len":1,"max_len":2}]"#;
        assert!(compare_text_length_stats(&core, json).is_ok());
        // c1 with an emoji: LENGTH counts code points -> avg 1.0
        // (serialized as 1 by JSON.stringify).
        let core = len_stats(5, 1.0, 1.0, 1.0);
        let json = r#"[{"count":5,"avg_len":1,"min_len":1,"max_len":1}]"#;
        assert!(compare_text_length_stats(&core, json).is_ok());
        // Empty column: count 0, statistics null (CLI s5d.sql).
        let core = len_stats(0, f64::NAN, f64::NAN, f64::NAN);
        let json = r#"[{"count":0,"avg_len":null,"min_len":null,"max_len":null}]"#;
        assert!(compare_text_length_stats(&core, json).is_ok());
    }

    #[test]
    fn text_length_stats_detects_mismatches() {
        let core = len_stats(5, 1.2, 1.0, 2.0);
        // Wrong count.
        let json = r#"[{"count":4,"avg_len":1.2,"min_len":1,"max_len":2}]"#;
        assert!(matches!(
            compare_text_length_stats(&core, json),
            Err(FacetMismatch::Count { what: "text length statistics count", core: 5, duckdb: 4 })
        ));
        // Byte-counting instead of code-point-counting would show up
        // here (emoji is 4 bytes, 1 code point).
        let core = len_stats(5, 1.0, 1.0, 1.0);
        let json = r#"[{"count":5,"avg_len":1.6,"min_len":1,"max_len":4}]"#;
        assert!(matches!(
            compare_text_length_stats(&core, json),
            Err(FacetMismatch::Float { what: "text length statistics avg_len", .. })
        ));
        // Number where the reference has NaN.
        let core = len_stats(0, f64::NAN, f64::NAN, f64::NAN);
        let json = r#"[{"count":0,"avg_len":0,"min_len":null,"max_len":null}]"#;
        assert!(matches!(
            compare_text_length_stats(&core, json),
            Err(FacetMismatch::Float { what: "text length statistics avg_len", .. })
        ));
        // Wrong row count / malformed.
        let core = len_stats(5, 1.2, 1.0, 2.0);
        assert!(matches!(
            compare_text_length_stats(&core, "[]"),
            Err(FacetMismatch::Length { .. })
        ));
        assert!(matches!(
            compare_text_length_stats(&core, "not json"),
            Err(FacetMismatch::Json(_))
        ));
    }

    // ----- compare_null_counts -----

    #[test]
    fn null_counts_cli_captured_shape_passes() {
        // CLI-validated (s5e.sql): one null per column.
        assert!(compare_null_counts(&[1, 1], r#"[{"c0":1,"c1":1}]"#).is_ok());
        // Empty grid (CLI s5d.sql).
        assert!(compare_null_counts(&[0], r#"[{"c0":0}]"#).is_ok());
        // Mismatches delegate to the distinct-counts comparer.
        assert!(matches!(
            compare_null_counts(&[1, 1], r#"[{"c0":1,"c1":2}]"#),
            Err(FacetMismatch::Count { what: "distinct count", .. })
        ));
    }

    // ----- prove_* host stubs -----

    #[cfg(not(target_arch = "wasm32"))]
    // prove stubs run references then report unavailable
    #[test]
    fn prove_stubs_run_references_then_report() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let g = grid(
            &["a", "b"],
            vec![
                vec![CellValue::number(1.0), CellValue::number(10.0)],
                vec![CellValue::number(2.0), CellValue::number(20.0)],
            ],
        );

        macro_rules! expect_unavailable {
            ($fut:expr) => {
                match std::pin::pin!($fut).as_mut().poll(&mut cx) {
                    std::task::Poll::Ready(Err(PushdownError::DuckDb(
                        DuckDbError::Unavailable,
                    ))) => {}
                    other => panic!("expected Unavailable, got {other:?}"),
                }
            };
        }

        expect_unavailable!(prove_column_agg(&g, "t", 0));
        expect_unavailable!(prove_text_facet_by_name(&g, "t", 0));
        expect_unavailable!(prove_text_facet_inverted(&g, "t", 0));
        expect_unavailable!(prove_log_buckets(&g, "t", 0, 10));
        expect_unavailable!(prove_scatter(&g, "t", 0, 1, 100));
        expect_unavailable!(prove_distinct_counts(&g, "t"));
        expect_unavailable!(prove_correlation(&g, "t", 0, 1));
        expect_unavailable!(prove_percentiles(&g, "t", 0));
        expect_unavailable!(prove_text_length_stats(&g, "t", 0));
        expect_unavailable!(prove_null_counts(&g, "t"));

        // Prepared sweep stubs: run every reference, then unavailable.
        expect_unavailable!(prove_log_buckets_sweep(&g, "t", 0, &[2, 4]));
        expect_unavailable!(prove_scatter_sweep(&g, "t", 0, 1, &[10, 100]));

        // Empty sweeps pass vacuously (mirroring the wasm32 path).
        match std::pin::pin!(prove_log_buckets_sweep(&g, "t", 0, &[]))
            .as_mut()
            .poll(&mut cx)
        {
            std::task::Poll::Ready(Ok(())) => {}
            other => panic!("expected Ok from empty log-buckets sweep, got {other:?}"),
        }
        match std::pin::pin!(prove_scatter_sweep(&g, "t", 0, 1, &[]))
            .as_mut()
            .poll(&mut cx)
        {
            std::task::Poll::Ready(Ok(())) => {}
            other => panic!("expected Ok from empty scatter sweep, got {other:?}"),
        }

        // Reference errors propagate as PushdownError::Core.
        let mut fut = std::pin::pin!(prove_column_agg(&g, "t", 5));
        match fut.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::Core(_))) => {}
            other => panic!("expected Core error, got {other:?}"),
        }
        let mut fut = std::pin::pin!(prove_log_buckets_sweep(&g, "t", 5, &[2]));
        match fut.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::Core(_))) => {}
            other => panic!("expected Core error from sweep stub, got {other:?}"),
        }
    }
}
