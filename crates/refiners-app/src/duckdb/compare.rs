//! Pushdown proof: comparison helpers and proof orchestration.
//!
//! The helpers on this page check the JSON rows returned by the
//! pushdown queries ([`super::text_facet_sql`], [`super::numeric_facet_stats_sql`],
//! [`super::numeric_facet_buckets_sql`]) against the results of
//! `refiners-core`'s own facet functions, so a browser run can prove the
//! SQL pushdown agrees with the Rust implementation.
//!
//! Counts, strings and orderings compare exactly. Floats compare within
//! [`FLOAT_TOLERANCE`] because DuckDB's `AVG` may sum in a different
//! order than `refiners-core`'s sequential sum (min/max/bucket bounds are
//! computed with the same IEEE-754 operation order on both sides and
//! should be bit-identical; the tolerance absorbs any last-ulp
//! difference without masking real discrepancies). `refiners-core`'s `NaN`
//! convention for empty statistics maps to JSON `null`.
//!
//! # Wiring
//!
//! JSON parsing uses `serde_json`, which refiners-app does not currently
//! depend on. Required wiring: either add
//! `serde_json = "1"` to `crates/refiners-app/Cargo.toml` `[dependencies]`
//! (serde_json is already in the workspace lockfile), or add
//! `pub use serde_json;` to `crates/refiners-web/src/lib.rs` and change
//! the import below to `use refiners_web::serde_json::{...}`. Until one
//! lands, refiners-app does not compile; commenting out `mod compare;`
//! and its `pub use` in `mod.rs` restores a green build for everything
//! else.

use std::fmt;

use refiners_core::NumericFacetStats;
use serde_json::Value;

/// Relative tolerance for float comparisons (see the module docs).
pub const FLOAT_TOLERANCE: f64 = 1e-9;

/// How a DuckDB pushdown result disagreed with the `refiners-core` result.
#[derive(Debug)]
pub enum FacetMismatch {
    /// The JSON was malformed or had an unexpected shape.
    Json(String),
    /// Row/bucket counts differ.
    Length {
        what: &'static str,
        core: usize,
        duckdb: usize,
    },
    /// A string value differs (also used for index positions).
    Value {
        what: &'static str,
        core: String,
        duckdb: String,
    },
    /// An integer count differs.
    Count {
        what: &'static str,
        core: usize,
        duckdb: usize,
    },
    /// A float differs beyond [`FLOAT_TOLERANCE`] (or one side is
    /// null/NaN where the other is a number).
    Float {
        what: &'static str,
        core: f64,
        duckdb: f64,
    },
}

impl fmt::Display for FacetMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FacetMismatch::Json(msg) => write!(f, "malformed DuckDB JSON: {msg}"),
            FacetMismatch::Length {
                what,
                core,
                duckdb,
            } => write!(f, "{what}: refiners-core has {core}, DuckDB returned {duckdb}"),
            FacetMismatch::Value {
                what,
                core,
                duckdb,
            } => write!(f, "{what}: refiners-core has {core:?}, DuckDB returned {duckdb:?}"),
            FacetMismatch::Count {
                what,
                core,
                duckdb,
            } => write!(f, "{what}: refiners-core has {core}, DuckDB returned {duckdb}"),
            FacetMismatch::Float {
                what,
                core,
                duckdb,
            } => write!(
                f,
                "{what}: refiners-core has {core}, DuckDB returned {duckdb} (tolerance {FLOAT_TOLERANCE})"
            ),
        }
    }
}

impl std::error::Error for FacetMismatch {}

/// Why a [`prove_text_facet`] / [`prove_numeric_facet`] run failed.
///
/// Note for integrating code: the `ProofMismatch` variant was added for
/// the write-back round-trip proofs (`writeback.rs`); exhaustive
/// matches on this enum (e.g. proof-display code) need a new arm.
#[derive(Debug)]
pub enum PushdownError {
    /// The `refiners-core` facet itself failed (e.g. column out of bounds).
    Core(refiners_core::RefineError),
    /// The DuckDB side failed (unavailable, query error, …).
    DuckDb(super::DuckDbError),
    /// Both sides ran but disagree.
    Mismatch(FacetMismatch),
    /// A write-back round-trip proof failed: the applied grid differs
    /// from the pure-Rust reference, or undo did not restore the
    /// original grid.
    ProofMismatch(String),
}

impl fmt::Display for PushdownError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PushdownError::Core(err) => write!(f, "refiners-core facet failed: {err}"),
            PushdownError::DuckDb(err) => write!(f, "DuckDB pushdown failed: {err}"),
            PushdownError::Mismatch(err) => write!(f, "pushdown mismatch: {err}"),
            PushdownError::ProofMismatch(msg) => write!(f, "proof mismatch: {msg}"),
        }
    }
}

impl std::error::Error for PushdownError {}

impl From<refiners_core::RefineError> for PushdownError {
    fn from(err: refiners_core::RefineError) -> Self {
        Self::Core(err)
    }
}

impl From<super::DuckDbError> for PushdownError {
    fn from(err: super::DuckDbError) -> Self {
        Self::DuckDb(err)
    }
}

impl From<FacetMismatch> for PushdownError {
    fn from(err: FacetMismatch) -> Self {
        Self::Mismatch(err)
    }
}

/// Parses a glue JSON result into its rows.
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

/// Extracts a named field from a row object.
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

/// Extracts an unsigned-integer field.
fn uint_field(row: &Value, name: &str, what: &'static str, index: usize) -> Result<usize, FacetMismatch> {
    field(row, name, what, index)?
        .as_u64()
        .map(|v| v as usize)
        .ok_or_else(|| {
            FacetMismatch::Json(format!("{what} row {index}: \"{name}\" is not an unsigned integer"))
        })
}

/// Compares one float field, mapping `refiners-core`'s NaN convention to
/// JSON null and applying [`FLOAT_TOLERANCE`].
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

/// Checks DuckDB text-facet JSON rows (`[{"value": …, "count": …}, …]`,
/// in query order) against [`refiners_core::text_facet`] output. Row order
/// is compared pairwise, so both content and ordering must match.
pub fn compare_text_facet(
    core: &[(String, usize)],
    duckdb_json: &str,
) -> Result<(), FacetMismatch> {
    let rows = parse_rows(duckdb_json, "text facet")?;
    if rows.len() != core.len() {
        return Err(FacetMismatch::Length {
            what: "text facet row count",
            core: core.len(),
            duckdb: rows.len(),
        });
    }
    for (index, ((core_value, core_count), row)) in core.iter().zip(rows.iter()).enumerate() {
        let value = field(row, "value", "text facet", index)?
            .as_str()
            .ok_or_else(|| {
                FacetMismatch::Json(format!("text facet row {index}: \"value\" is not a string"))
            })?;
        let count = uint_field(row, "count", "text facet", index)?;
        if value != core_value.as_str() {
            return Err(FacetMismatch::Value {
                what: "text facet value",
                core: core_value.clone(),
                duckdb: value.to_string(),
            });
        }
        if count != *core_count {
            return Err(FacetMismatch::Count {
                what: "text facet count",
                core: *core_count,
                duckdb: count,
            });
        }
    }
    Ok(())
}

/// Checks DuckDB numeric-facet JSON (the one-row stats array and the
/// bucket array) against [`refiners_core::NumericFacetStats`].
pub fn compare_numeric_facet(
    core: &NumericFacetStats,
    stats_json: &str,
    buckets_json: &str,
) -> Result<(), FacetMismatch> {
    let stats_rows = parse_rows(stats_json, "numeric facet stats")?;
    if stats_rows.len() != 1 {
        return Err(FacetMismatch::Length {
            what: "numeric facet stats row count",
            core: 1,
            duckdb: stats_rows.len(),
        });
    }
    let stats = &stats_rows[0];
    let what = "numeric facet stats";
    let count = uint_field(stats, "count", what, 0)?;
    if count != core.count {
        return Err(FacetMismatch::Count {
            what: "numeric facet count",
            core: core.count,
            duckdb: count,
        });
    }
    let null_count = uint_field(stats, "null_count", what, 0)?;
    if null_count != core.null_count {
        return Err(FacetMismatch::Count {
            what: "numeric facet null_count",
            core: core.null_count,
            duckdb: null_count,
        });
    }
    let non_numeric = uint_field(stats, "non_numeric_count", what, 0)?;
    if non_numeric != core.non_numeric_count {
        return Err(FacetMismatch::Count {
            what: "numeric facet non_numeric_count",
            core: core.non_numeric_count,
            duckdb: non_numeric,
        });
    }
    compare_float_field(stats, "min", core.min, "numeric facet min", 0)?;
    compare_float_field(stats, "max", core.max, "numeric facet max", 0)?;
    compare_float_field(stats, "mean", core.mean, "numeric facet mean", 0)?;

    let rows = parse_rows(buckets_json, "numeric facet buckets")?;
    if rows.len() != core.buckets.len() {
        return Err(FacetMismatch::Length {
            what: "numeric facet bucket count",
            core: core.buckets.len(),
            duckdb: rows.len(),
        });
    }
    for (index, ((core_lo, core_hi, core_count), row)) in
        core.buckets.iter().zip(rows.iter()).enumerate()
    {
        let what = "numeric facet buckets";
        let idx = uint_field(row, "idx", what, index)?;
        if idx != index {
            return Err(FacetMismatch::Value {
                what: "bucket index",
                core: index.to_string(),
                duckdb: idx.to_string(),
            });
        }
        compare_float_field(row, "lo", *core_lo, "bucket lo", index)?;
        compare_float_field(row, "hi", *core_hi, "bucket hi", index)?;
        let c = uint_field(row, "c", what, index)?;
        if c != *core_count {
            return Err(FacetMismatch::Count {
                what: "bucket count",
                core: *core_count,
                duckdb: c,
            });
        }
    }
    Ok(())
}

/// Proves the text-facet pushdown against `refiners-core` for a grid that
/// has already been loaded into `table` via [`super::load_grid`]: runs
/// the Rust facet, runs the pushdown query, and compares.
///
/// Host targets: the Rust facet still runs (pure Rust), then reports
/// [`PushdownError::DuckDb`] with [`super::DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn prove_text_facet(
    grid: &refiners_core::Grid,
    table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let core = refiners_core::text_facet(grid, col_index)?;
    let json = super::text_facet_json(table, col_index).await?;
    compare_text_facet(&core, &json)?;
    Ok(())
}

/// Host stub: runs the Rust facet, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_text_facet(
    grid: &refiners_core::Grid,
    _table: &str,
    col_index: usize,
) -> Result<(), PushdownError> {
    let _ = refiners_core::text_facet(grid, col_index)?;
    Err(PushdownError::DuckDb(super::DuckDbError::Unavailable))
}

/// Proves the numeric-facet pushdown against `refiners-core` for a grid
/// that has already been loaded into `table` via [`super::load_grid`].
///
/// Host targets: the Rust facet still runs (pure Rust), then reports
/// [`PushdownError::DuckDb`] with [`super::DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn prove_numeric_facet(
    grid: &refiners_core::Grid,
    table: &str,
    col_index: usize,
    bucket_count: usize,
) -> Result<(), PushdownError> {
    let core = refiners_core::numeric_facet_with_buckets(grid, col_index, bucket_count)?;
    let json = super::numeric_facet_json(table, col_index, bucket_count).await?;
    compare_numeric_facet(&core, &json.stats_json, &json.buckets_json)?;
    Ok(())
}

/// Host stub: runs the Rust facet, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_numeric_facet(
    grid: &refiners_core::Grid,
    _table: &str,
    col_index: usize,
    bucket_count: usize,
) -> Result<(), PushdownError> {
    let _ = refiners_core::numeric_facet_with_buckets(grid, col_index, bucket_count)?;
    Err(PushdownError::DuckDb(super::DuckDbError::Unavailable))
}

// ----- prepared sweep proof (prepare once, query many) -----

/// Proves the numeric-facet bucket pushdown across a sweep of bucket
/// counts using ONE prepared statement.
///
/// This is the prepared-statement integration for the bucket-count
/// repetition pattern: the literal form
/// ([`super::numeric_facet_buckets_sql`]) bakes the count into the SQL
/// text, so a sweep would hand the engine a brand-new statement per
/// count. The prepared form
/// ([`super::numeric_facet_buckets_prepared_sql`]) binds the count as
/// `?::BIGINT` parameters — CLI-validated against the bundled engine
/// with both integer and double bindings, matching the literal form's
/// results exactly — so the sweep parses once and re-binds per count.
/// The count-independent stats query runs once via [`super::query`].
/// Each count's buckets are compared against `refiners-core`'s own facet.
/// An empty sweep passes vacuously.
///
/// Host targets: the Rust facet runs for each count, then reports
/// [`PushdownError::DuckDb`] with [`super::DuckDbError::Unavailable`]
/// (an empty sweep passes, mirroring wasm32).
#[cfg(target_arch = "wasm32")]
pub async fn prove_numeric_facet_buckets_sweep(
    grid: &refiners_core::Grid,
    table: &str,
    col_index: usize,
    bucket_counts: &[usize],
) -> Result<(), PushdownError> {
    if bucket_counts.is_empty() {
        return Ok(());
    }
    let stmt = super::PreparedStatement::prepare(&super::numeric_facet_buckets_prepared_sql(
        table, col_index,
    ))
    .await?;
    let run: Result<(), PushdownError> = async {
        // The stats query does not depend on the bucket count: run once.
        let stats_json = super::query(&super::numeric_facet_stats_sql(table, col_index)).await?;
        for &n in bucket_counts {
            let core = refiners_core::numeric_facet_with_buckets(grid, col_index, n)?;
            let buckets_json = stmt
                .query(&super::numeric_facet_buckets_params_json(n))
                .await?;
            compare_numeric_facet(&core, &stats_json, &buckets_json)?;
        }
        Ok(())
    }
    .await;
    // Always release the engine-side statement, even when a comparison
    // failed; report the run result first, then a close failure.
    let close = stmt.close().await;
    run?;
    close?;
    Ok(())
}

/// Host stub: runs the Rust facet for each count, then reports
/// unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_numeric_facet_buckets_sweep(
    grid: &refiners_core::Grid,
    _table: &str,
    col_index: usize,
    bucket_counts: &[usize],
) -> Result<(), PushdownError> {
    if bucket_counts.is_empty() {
        return Ok(());
    }
    for &n in bucket_counts {
        let _ = refiners_core::numeric_facet_with_buckets(grid, col_index, n)?;
    }
    Err(PushdownError::DuckDb(super::DuckDbError::Unavailable))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    use refiners_core::{ColumnModel, Grid, Row};

    #[cfg(not(target_arch = "wasm32"))]
    fn grid(names: &[&str], rows: Vec<Vec<refiners_core::CellValue>>) -> Grid {
        let cm = ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap();
        let rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    // ----- compare_text_facet -----

    #[test]
    fn text_facet_matching_rows_pass() {
        let core = vec![
            ("Lyon".to_string(), 3usize),
            ("Paris".to_string(), 2),
            ("Nice".to_string(), 1),
        ];
        let json = r#"[{"value":"Lyon","count":3},{"value":"Paris","count":2},{"value":"Nice","count":1}]"#;
        assert!(compare_text_facet(&core, json).is_ok());
        // Empty facet against empty result.
        assert!(compare_text_facet(&[], "[]").is_ok());
    }

    #[test]
    fn text_facet_json_escapes_round_trip() {
        // Values with quotes, backslashes, newlines and non-BMP unicode
        // must survive the JSON layer exactly.
        let core = vec![(
            "O'Brien \"q\" \\ \n emoji 🎉".to_string(),
            1usize,
        )];
        let json = "[{\"value\":\"O'Brien \\\"q\\\" \\\\ \\n emoji 🎉\",\"count\":1}]";
        assert!(compare_text_facet(&core, json).is_ok());
    }

    // text facet detects order value and count mismatches
    #[test]
    fn text_fct_detects_order_val_cnt() {
        let core = vec![("a".to_string(), 2usize), ("b".to_string(), 1)];
        // Swapped order.
        let json = r#"[{"value":"b","count":1},{"value":"a","count":2}]"#;
        assert!(matches!(
            compare_text_facet(&core, json),
            Err(FacetMismatch::Value { what: "text facet value", .. })
        ));
        // Wrong count.
        let json = r#"[{"value":"a","count":3},{"value":"b","count":1}]"#;
        assert!(matches!(
            compare_text_facet(&core, json),
            Err(FacetMismatch::Count { what: "text facet count", core: 2, duckdb: 3 })
        ));
        // Wrong length.
        let json = r#"[{"value":"a","count":2}]"#;
        assert!(matches!(
            compare_text_facet(&core, json),
            Err(FacetMismatch::Length { what: "text facet row count", core: 2, duckdb: 1 })
        ));
    }

    #[test]
    fn text_facet_rejects_malformed_json() {
        let core = vec![("a".to_string(), 1usize)];
        assert!(matches!(
            compare_text_facet(&core, "not json"),
            Err(FacetMismatch::Json(_))
        ));
        assert!(matches!(
            compare_text_facet(&core, "{}"),
            Err(FacetMismatch::Json(_))
        ));
        assert!(matches!(
            compare_text_facet(&core, r#"[{"count":1}]"#),
            Err(FacetMismatch::Json(_))
        ));
        assert!(matches!(
            compare_text_facet(&core, r#"[{"value":"a","count":"1"}]"#),
            Err(FacetMismatch::Json(_))
        ));
        assert!(matches!(
            compare_text_facet(&core, r#"[{"value":1,"count":1}]"#),
            Err(FacetMismatch::Json(_))
        ));
    }

    // ----- compare_numeric_facet -----

    fn stats(
        count: usize,
        null_count: usize,
        non_numeric_count: usize,
        min: f64,
        max: f64,
        mean: f64,
        buckets: Vec<(f64, f64, usize)>,
    ) -> NumericFacetStats {
        NumericFacetStats {
            count,
            null_count,
            non_numeric_count,
            min,
            max,
            mean,
            buckets,
        }
    }

    #[test]
    fn numeric_facet_matching_results_pass() {
        // Shape captured from the DuckDB v1.4.3 CLI validation runs:
        // JS numbers serialize without a trailing .0.
        let core = stats(
            4,
            1,
            0,
            58000.0,
            95000.0,
            75500.0,
            vec![
                (58000.0, 67250.0, 2),
                (67250.0, 76500.0, 0),
                (76500.0, 85750.0, 0),
                (85750.0, 95000.0, 2),
            ],
        );
        let stats_json = r#"[{"count":4,"null_count":1,"non_numeric_count":0,"min":58000,"max":95000,"mean":75500}]"#;
        let buckets_json = r#"[{"idx":0,"lo":58000,"hi":67250,"c":2},{"idx":1,"lo":67250,"hi":76500,"c":0},{"idx":2,"lo":76500,"hi":85750,"c":0},{"idx":3,"lo":85750,"hi":95000,"c":2}]"#;
        assert!(compare_numeric_facet(&core, stats_json, buckets_json).is_ok());
    }

    // numeric facet empty stats map nan to null
    #[test]
    fn num_fct_emp_stats_map_nan_to_null() {
        let core = stats(0, 3, 2, f64::NAN, f64::NAN, f64::NAN, vec![]);
        let stats_json =
            r#"[{"count":0,"null_count":3,"non_numeric_count":2,"min":null,"max":null,"mean":null}]"#;
        assert!(compare_numeric_facet(&core, stats_json, "[]").is_ok());
        // …but a number where refiners-core has NaN is a mismatch.
        let stats_json =
            r#"[{"count":0,"null_count":3,"non_numeric_count":2,"min":1,"max":null,"mean":null}]"#;
        assert!(matches!(
            compare_numeric_facet(&core, stats_json, "[]"),
            Err(FacetMismatch::Float { what: "numeric facet min", .. })
        ));
        // …and null where refiners-core has a number is a mismatch.
        let core = stats(1, 0, 0, 5.0, 5.0, 5.0, vec![(5.0, 5.0, 1)]);
        let stats_json =
            r#"[{"count":1,"null_count":0,"non_numeric_count":0,"min":null,"max":5,"mean":5}]"#;
        let buckets_json = r#"[{"idx":0,"lo":5,"hi":5,"c":1}]"#;
        assert!(matches!(
            compare_numeric_facet(&core, stats_json, buckets_json),
            Err(FacetMismatch::Float { what: "numeric facet min", .. })
        ));
    }

    // numeric facet degenerate single bucket passes
    #[test]
    fn num_fct_degenerate_single_bucket_passes() {
        let core = stats(2, 0, 0, 7.0, 7.0, 7.0, vec![(7.0, 7.0, 2)]);
        let stats_json =
            r#"[{"count":2,"null_count":0,"non_numeric_count":0,"min":7,"max":7,"mean":7}]"#;
        let buckets_json = r#"[{"idx":0,"lo":7,"hi":7,"c":2}]"#;
        assert!(compare_numeric_facet(&core, stats_json, buckets_json).is_ok());
    }

    #[test]
    fn numeric_facet_float_tolerance() {
        let core = stats(2, 0, 0, 1.0, 3.0, 2.0, vec![(1.0, 3.0, 2)]);
        let buckets_json = r#"[{"idx":0,"lo":1,"hi":3,"c":2}]"#;
        // Last-ulp difference in the mean passes…
        let stats_json =
            r#"[{"count":2,"null_count":0,"non_numeric_count":0,"min":1,"max":3,"mean":2.0000000001}]"#;
        assert!(compare_numeric_facet(&core, stats_json, buckets_json).is_ok());
        // …a real difference fails.
        let stats_json =
            r#"[{"count":2,"null_count":0,"non_numeric_count":0,"min":1,"max":3,"mean":2.5}]"#;
        assert!(matches!(
            compare_numeric_facet(&core, stats_json, buckets_json),
            Err(FacetMismatch::Float { what: "numeric facet mean", .. })
        ));
    }

    // numeric facet detects count and bucket mismatches
    #[test]
    fn num_fct_detects_cnt_bucket_mismatches() {
        let core = stats(2, 1, 0, 1.0, 3.0, 2.0, vec![(1.0, 2.0, 1), (2.0, 3.0, 1)]);
        let buckets_json =
            r#"[{"idx":0,"lo":1,"hi":2,"c":1},{"idx":1,"lo":2,"hi":3,"c":1}]"#;
        // Wrong stats count.
        let stats_json =
            r#"[{"count":3,"null_count":1,"non_numeric_count":0,"min":1,"max":3,"mean":2}]"#;
        assert!(matches!(
            compare_numeric_facet(&core, stats_json, buckets_json),
            Err(FacetMismatch::Count { what: "numeric facet count", core: 2, duckdb: 3 })
        ));
        // Wrong null_count.
        let stats_json =
            r#"[{"count":2,"null_count":0,"non_numeric_count":0,"min":1,"max":3,"mean":2}]"#;
        assert!(matches!(
            compare_numeric_facet(&core, stats_json, buckets_json),
            Err(FacetMismatch::Count { what: "numeric facet null_count", .. })
        ));
        // Wrong bucket count.
        let stats_json =
            r#"[{"count":2,"null_count":1,"non_numeric_count":0,"min":1,"max":3,"mean":2}]"#;
        let bad_buckets = r#"[{"idx":0,"lo":1,"hi":2,"c":2},{"idx":1,"lo":2,"hi":3,"c":0}]"#;
        assert!(matches!(
            compare_numeric_facet(&core, stats_json, bad_buckets),
            Err(FacetMismatch::Count { what: "bucket count", .. })
        ));
        // Wrong bucket row count.
        let few_buckets = r#"[{"idx":0,"lo":1,"hi":2,"c":1}]"#;
        assert!(matches!(
            compare_numeric_facet(&core, stats_json, few_buckets),
            Err(FacetMismatch::Length { what: "numeric facet bucket count", .. })
        ));
        // Out-of-order bucket indices.
        let swapped = r#"[{"idx":1,"lo":1,"hi":2,"c":1},{"idx":0,"lo":2,"hi":3,"c":1}]"#;
        assert!(matches!(
            compare_numeric_facet(&core, stats_json, swapped),
            Err(FacetMismatch::Value { what: "bucket index", .. })
        ));
        // Bucket bound beyond tolerance.
        let bad_lo = r#"[{"idx":0,"lo":1.5,"hi":2,"c":1},{"idx":1,"lo":2,"hi":3,"c":1}]"#;
        assert!(matches!(
            compare_numeric_facet(&core, stats_json, bad_lo),
            Err(FacetMismatch::Float { what: "bucket lo", .. })
        ));
    }

    // ----- prove_* host stubs -----

    // Host-target only: on wasm32 these are the real proof runs.
    #[cfg(not(target_arch = "wasm32"))]
    // prove stubs run the core facet then report unavailable
    #[test]
    fn prove_stubs_run_core_fct_then_report() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let g = grid(
            &["city"],
            vec![
                vec![refiners_core::CellValue::string("Lyon")],
                vec![refiners_core::CellValue::string("Paris")],
            ],
        );
        let mut prove_fn = std::pin::pin!(prove_text_facet(&g, "t", 0));
        match prove_fn.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::DuckDb(
                super::super::DuckDbError::Unavailable,
            ))) => {}
            other => panic!("expected Unavailable from host prove stub, got {other:?}"),
        }
        let mut prove_num = std::pin::pin!(prove_numeric_facet(&g, "t", 0, 10));
        match prove_num.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::DuckDb(
                super::super::DuckDbError::Unavailable,
            ))) => {}
            other => panic!("expected Unavailable from host prove stub, got {other:?}"),
        }
        // Core facet errors propagate as PushdownError::Core.
        let mut oob = std::pin::pin!(prove_text_facet(&g, "t", 5));
        match oob.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::Core(_))) => {}
            other => panic!("expected Core error from host prove stub, got {other:?}"),
        }
    }

    #[test]
    fn mismatch_display_is_human_readable() {
        assert_eq!(
            FacetMismatch::Count {
                what: "text facet count",
                core: 2,
                duckdb: 3
            }
            .to_string(),
            "text facet count: refiners-core has 2, DuckDB returned 3"
        );
        assert!(FacetMismatch::Json("bad".to_string())
            .to_string()
            .contains("malformed DuckDB JSON"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    // buckets sweep host stub runs each count then reports unavailable
    #[test]
    fn buckets_sweep_host_stub_runs_each_cnt() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let g = grid(
            &["v"],
            vec![
                vec![refiners_core::CellValue::Number(1.0)],
                vec![refiners_core::CellValue::Number(2.0)],
                vec![refiners_core::CellValue::Number(3.0)],
            ],
        );
        // A non-empty sweep runs every count's Rust facet, then reports
        // unavailable.
        let mut sweep = std::pin::pin!(prove_numeric_facet_buckets_sweep(&g, "t", 0, &[2, 4, 8]));
        match sweep.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::DuckDb(
                super::super::DuckDbError::Unavailable,
            ))) => {}
            other => panic!("expected Unavailable from host sweep stub, got {other:?}"),
        }
        // An empty sweep passes vacuously (mirroring the wasm32 path).
        let mut empty = std::pin::pin!(prove_numeric_facet_buckets_sweep(&g, "t", 0, &[]));
        match empty.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Ok(())) => {}
            other => panic!("expected Ok from empty host sweep, got {other:?}"),
        }
        // A core facet error (column out of bounds) propagates as Core.
        let mut oob = std::pin::pin!(prove_numeric_facet_buckets_sweep(&g, "t", 5, &[2]));
        match oob.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::Core(_))) => {}
            other => panic!("expected Core error from host sweep stub, got {other:?}"),
        }
    }
}
