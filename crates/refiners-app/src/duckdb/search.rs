//! Engine-accelerated cross-column search — a de novo acceleration of
//! `refiners-core`'s [`cross_column_search`](refiners_core::cross_column_search)
//! for large grids.
//!
//! # Core semantics (mirrored)
//!
//! `refiners_core::cross_column_search` searches every cell of the grid
//! for a query: a **case-insensitive substring** match over the
//! rendered text of each non-null cell, across **all columns**, returning
//! `(row, column, rendered value)` triples in **row-major order**. An
//! empty query matches nothing; null cells never match; non-string
//! cells match through their rendered text (the number 30 matches
//! `"30"`, `true` matches `"true"`).
//!
//! # SQL mapping (CLI-validated on v1.4.3, the vendored wasm engine;
//! scripts s17a–s17c.sql)
//!
//! - The analytics table's `c{i}` VARCHAR columns hold **exactly the
//!   rendered text** core searches (`plan_grid_load` stores
//!   `CellValue`'s Display for every non-null cell), so searching them
//!   covers numbers, booleans and dates through their rendered text —
//!   the `__num` shadow columns are deliberately **not** searched (they
//!   would double-match numbers).
//! - `rowid` is **0-based** on this engine and maps 1:1 to grid row
//!   indices (the same convention `writeback.rs` documents and its
//!   proofs rely on) — `rowid AS "row"` needs no adjustment.
//! - One `SELECT` per text column, combined with `UNION ALL` and a
//!   trailing `ORDER BY "row", "col"` — which reproduces core's
//!   row-major ordering exactly.
//! - Case-insensitivity comes from `ILIKE`; Unicode folding works via
//!   ICU (`Ä` matches `ä` — CLI-validated; the vendored wasm binaries
//!   carry the ICU data strings). **Deviation risk**: Rust's
//!   `to_lowercase` and ICU case folding can differ for exotic scripts;
//!   ASCII and common Latin text match exactly.
//! - NULL cells never match automatically (`NULL ILIKE …` is NULL,
//!   which `WHERE` filters out).
//! - **LIKE wildcard escaping**: core matches the pattern literally
//!   (substring), so `%`, `_` and the escape character itself are
//!   escaped ([`escape_like_pattern`]) and every predicate carries
//!   `ESCAPE '\'`. Plain DuckDB string literals do not process
//!   backslash escapes, so the escape sequences reach the LIKE matcher
//!   intact — CLI-validated (`50%` matches only `50%`, `a_b` matches
//!   only `a_b` and not `aXb`, backslash needles match).
//!
//! # Deviations (documented)
//!
//! - **Empty query**: core returns an empty result list; the generator
//!   rejects it fail-fast ([`SearchError::EmptyQuery`]) — callers
//!   short-circuit empty patterns before calling, keeping the module's
//!   fail-fast discipline.
//! - The executor returns the raw JSON rows
//!   (`[{"row":…,"col":…,"value":…}, …]`); [`parse_search_results`]
//!   parses them into typed [`SearchHit`]s authoritatively (budget-
//!   capped, row-major order enforced).
//!
//! # Numeric-range search (de novo variant)
//!
//! [`numeric_range_search_sql`] searches the `__num` shadow columns
//! with `WHERE "c{i}__num" BETWEEN lo AND hi` (same UNION ALL +
//! row-major ORDER BY shape), returning the matched numeric values as
//! text via `CAST(… AS VARCHAR)`. Bounds are formatted with Rust's
//! Debug float formatting — the `plan_grid_load` convention, verified
//! to round-trip and parse as DOUBLE (`1.5`, `3.0`, `-0.0`, `1e300`,
//! `5e-324` — CLI-validated, s18a.sql). NaN/infinite bounds and
//! inverted ranges (`lo > hi`) are rejected fail-fast (the engine
//! silently matches nothing for inverted ranges). NULL shadows are
//! excluded automatically. **Deviation**: `CAST(-0.0 AS VARCHAR)`
//! renders `0.0`, and value strings use engine float formatting.
//!
//! # Result parsing
//!
//! [`parse_search_results`] is the authoritative parser for both
//! search shapes' JSON output: budget-capped
//! ([`MAX_SEARCH_HITS`], mirroring the module's `MAX_WRITEBACK_CHANGES`
//! pattern), field-validated, and row-major order-enforcing (hits must
//! be strictly increasing in `(row, col)` — the order both SQL shapes
//! guarantee).
//!
//! # Whitelist discipline / host stubs
//!
//! The SQL shape is fixed (one SELECT per text column + UNION ALL +
//! ORDER BY); the pattern is an escaped **value**, never structure.
//! Table names go through `escape_identifier`, patterns through
//! [`super::escape_literal`] after [`escape_like_pattern`]; empty/NUL
//! inputs are rejected fail-fast. Host targets: the executor plans and
//! validates (pure, unit-tested), then reports
//! [`DuckDbError::Unavailable`].

use std::fmt;

use refiners_core::Grid;
use refiners_export::sql_exporter::escape_identifier;

use super::DuckDbError;
#[cfg(target_arch = "wasm32")]
use super::{bindings, validate_query};

/// Why a cross-column search statement could not be planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchError {
    /// The table name is empty.
    EmptyTableName,
    /// The table name contains a NUL byte.
    NulByteInTableName,
    /// The table has no text columns to search.
    NoColumns,
    /// The search pattern is empty (core returns an empty result for
    /// this; the module rejects it fail-fast — see the module docs).
    EmptyQuery,
    /// The search pattern contains a NUL byte.
    NulByteInPattern,
    /// Result JSON is not parseable or not an array of hits.
    InvalidJson(String),
    /// A hit element is not a JSON object.
    InvalidHit {
        /// Index of the offending hit in the result array.
        index: usize,
    },
    /// A required field is absent from a hit object.
    MissingField {
        /// Index of the offending hit.
        index: usize,
        /// Name of the missing field.
        field: &'static str,
    },
    /// A field has the wrong JSON type (e.g. `row` as a
    /// string/float/negative, `value` as a number).
    BadFieldType {
        /// Index of the offending hit.
        index: usize,
        /// Name of the mistyped field.
        field: &'static str,
    },
    /// Hits are not in strictly increasing `(row, col)` order.
    OutOfOrder {
        /// Index of the first out-of-order hit.
        index: usize,
    },
    /// The result exceeds the hit budget.
    TooManyHits {
        /// The configured cap.
        limit: usize,
        /// The number of hits actually present.
        got: usize,
    },
    /// A numeric-range bound is NaN or infinite.
    NonFiniteBound,
    /// A numeric range is inverted (`lo > hi`).
    InvalidRange,
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SearchError::EmptyTableName => write!(f, "table name is empty"),
            SearchError::NulByteInTableName => {
                write!(f, "table name contains a NUL byte")
            }
            SearchError::NoColumns => write!(f, "table has no text columns to search"),
            SearchError::EmptyQuery => write!(f, "search pattern is empty"),
            SearchError::NulByteInPattern => write!(f, "search pattern contains a NUL byte"),
            SearchError::InvalidJson(message) => {
                write!(f, "invalid search result JSON: {message}")
            }
            SearchError::InvalidHit { index } => {
                write!(f, "hit {index} is not a JSON object")
            }
            SearchError::MissingField { index, field } => {
                write!(f, "hit {index} is missing field \"{field}\"")
            }
            SearchError::BadFieldType { index, field } => {
                write!(f, "hit {index} field \"{field}\" has the wrong type")
            }
            SearchError::OutOfOrder { index } => {
                write!(f, "hit {index} is out of row-major order")
            }
            SearchError::TooManyHits { limit, got } => {
                write!(f, "search result has {got} hits, over the {limit} cap")
            }
            SearchError::NonFiniteBound => {
                write!(f, "numeric range bound is NaN or infinite")
            }
            SearchError::InvalidRange => write!(f, "numeric range is inverted (lo > hi)"),
        }
    }
}

impl std::error::Error for SearchError {}

/// Escapes a search pattern for use as a LIKE literal body: the escape
/// character (`\`), `%` and `_` are backslash-escaped so the pattern
/// matches **literally** (core semantics: substring, not wildcard).
/// The caller wraps the result in `%…%` and adds `ESCAPE '\'`.
///
/// Pure, host-tested. NUL bytes are rejected fail-fast (they cannot be
/// represented in a SQL literal).
pub fn escape_like_pattern(pattern: &str) -> Result<String, SearchError> {
    if pattern.contains('\0') {
        return Err(SearchError::NulByteInPattern);
    }
    let mut out = String::with_capacity(pattern.len());
    for ch in pattern.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("\\%"),
            '_' => out.push_str("\\_"),
            c => out.push(c),
        }
    }
    Ok(out)
}

/// The SQL for an engine-accelerated cross-column search:
///
/// ```text
/// SELECT rowid AS "row", 0 AS "col", "c0" AS "value" FROM "t"
///   WHERE "c0" ILIKE '%paris%' ESCAPE '\'
/// UNION ALL
/// SELECT rowid AS "row", 1 AS "col", "c1" AS "value" FROM "t"
///   WHERE "c1" ILIKE '%paris%' ESCAPE '\'
/// ORDER BY "row", "col"
/// ```
///
/// One SELECT per text column (`c0`..`c{column_count-1}`; the `__num`
/// shadows are not searched), combined with `UNION ALL` and ordered
/// row-major — mirroring `refiners_core::cross_column_search`'s result
/// order. Every shape (multi-column, single-column, escaped patterns,
/// quoted patterns) is CLI-validated against the bundled engine
/// (s17a–s17c.sql); the inline tests pin the exact strings.
pub fn cross_column_search_sql(
    table: &str,
    column_count: usize,
    pattern: &str,
) -> Result<String, SearchError> {
    if table.is_empty() {
        return Err(SearchError::EmptyTableName);
    }
    if table.contains('\0') {
        return Err(SearchError::NulByteInTableName);
    }
    if column_count == 0 {
        return Err(SearchError::NoColumns);
    }
    if pattern.is_empty() {
        return Err(SearchError::EmptyQuery);
    }
    let escaped = escape_like_pattern(pattern)?;
    // One literal: '%' + escaped pattern + '%', single-quote-doubled.
    // Plain literals do not process backslashes, so the LIKE escapes
    // reach the matcher intact (CLI-validated).
    let mut pattern_sql = String::with_capacity(escaped.len() + 4);
    pattern_sql.push_str("'%");
    super::write_escaped_literal_body(&mut pattern_sql, &escaped);
    pattern_sql.push_str("%'");
    let table_sql = escape_identifier(table);
    let mut selects = Vec::with_capacity(column_count);
    for i in 0..column_count {
        let col_sql = super::text_column(i);
        selects.push(format!(
            "SELECT rowid AS \"row\", {i} AS \"col\", {col_sql} AS \"value\" FROM {table_sql} WHERE {col_sql} ILIKE {pattern_sql} ESCAPE '\\'"
        ));
    }
    let mut sql = selects.join("\nUNION ALL\n");
    sql.push_str("\nORDER BY \"row\", \"col\"");
    Ok(sql)
}

// ----- wasm32 executor + host stub -----

/// Runs one generated statement (wasm32).
#[cfg(target_arch = "wasm32")]
async fn run_sql(sql: &str) -> Result<String, DuckDbError> {
    validate_query(sql).map_err(DuckDbError::InvalidSql)?;
    bindings::query(sql).await.map_err(DuckDbError::Failed)
}

/// Host-side validation shared by the stub.
#[cfg(not(target_arch = "wasm32"))]
fn validate_generated(sql: &str) -> Result<(), DuckDbError> {
    super::validate_query(sql).map_err(DuckDbError::InvalidSql)
}

/// Maps a planning error into the module's error type (same pattern as
/// the other modules: no dedicated `DuckDbError` variant).
fn plan_err(err: SearchError) -> DuckDbError {
    DuckDbError::Failed(format!("search planning failed: {err}"))
}

/// Runs [`cross_column_search_sql`] and returns the matching triples as
/// a JSON array string (`[{"row":…,"col":…,"value":…}, …]`, row-major).
/// Parse with [`parse_search_results`].
///
/// Freshness: like every executor in this module, the caller must have
/// loaded the current grid first (see [`super::ensure_grid_loaded`] or
/// [`super::load_grid_batched`]) — this function does not reload.
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn cross_column_search_json(
    table: &str,
    column_count: usize,
    pattern: &str,
) -> Result<String, DuckDbError> {
    let sql = cross_column_search_sql(table, column_count, pattern).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn cross_column_search_json(
    table: &str,
    column_count: usize,
    pattern: &str,
) -> Result<String, DuckDbError> {
    let sql = cross_column_search_sql(table, column_count, pattern).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Cache-aware wrapper over [`cross_column_search_json`]: validates the
/// search statement first (so bad inputs never trigger a grid load),
/// ensures `table` is fresh via [`super::ensure_grid_loaded`] (zero
/// copy on cache hits), then runs the cross-column search.
pub async fn cross_column_search_cached_json(
    grid: &Grid,
    table: &str,
    rev: u64,
    pattern: &str,
) -> Result<String, DuckDbError> {
    let col_count = grid.column_model().names().len();
    let sql = cross_column_search_sql(table, col_count, pattern).map_err(plan_err)?;
    super::validate_query(&sql).map_err(DuckDbError::InvalidSql)?;
    super::ensure_grid_loaded(grid, table, rev)
        .await
        .map_err(super::pushdown_to_duckdb_err)?;
    #[cfg(target_arch = "wasm32")]
    {
        bindings::query(&sql).await.map_err(DuckDbError::Failed)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Err(DuckDbError::Unavailable)
    }
}

// ----- result parsing (authoritative, pure, host-tested) -----

/// One search hit: a `(row, column, rendered value)` triple.
///
/// `row` is the 0-based grid row index (`rowid` on this engine maps
/// 1:1 to grid rows), `col` the 0-based column index, `value` the
/// cell's rendered text (for numeric-range hits, the engine's float
/// formatting of the matched shadow value — see the module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// 0-based grid row index.
    pub row: usize,
    /// 0-based column index.
    pub col: usize,
    /// The matched cell's rendered text.
    pub value: String,
}

/// The maximum number of hits [`parse_search_results`] accepts
/// (mirrors the module's `MAX_WRITEBACK_CHANGES` budget pattern).
pub const MAX_SEARCH_HITS: usize = 100_000;

// Field names in the result JSON (the SQL aliases). Private: the
// writeback module re-exports its own `ROW_FIELD`/`VALUE_FIELD`
// constants at module level with different values.
const ROW_FIELD: &str = "row";
const COL_FIELD: &str = "col";
const VALUE_FIELD: &str = "value";

/// Parses a search executor's JSON result into typed [`SearchHit`]s.
///
/// Authoritative for both search shapes ([`cross_column_search_json`]
/// and [`numeric_range_search_json`]). Pure and host-tested.
///
/// Validation, in order:
/// 1. The JSON must parse and be an array ([`SearchError::InvalidJson`]).
/// 2. The array must not exceed [`MAX_SEARCH_HITS`]
///    ([`SearchError::TooManyHits`]).
/// 3. Every element must be an object with `row`/`col` as unsigned
///    integers and `value` as a string
///    ([`SearchError::InvalidHit`], [`SearchError::MissingField`],
///    [`SearchError::BadFieldType`]).
/// 4. Hits must be in strictly increasing `(row, col)` order — the
///    row-major order both SQL shapes guarantee
///    ([`SearchError::OutOfOrder`]).
pub fn parse_search_results(json: &str) -> Result<Vec<SearchHit>, SearchError> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| SearchError::InvalidJson(e.to_string()))?;
    let array = value.as_array().ok_or_else(|| {
        SearchError::InvalidJson("expected a JSON array of hits".to_string())
    })?;
    if array.len() > MAX_SEARCH_HITS {
        return Err(SearchError::TooManyHits {
            limit: MAX_SEARCH_HITS,
            got: array.len(),
        });
    }
    let mut hits = Vec::with_capacity(array.len());
    let mut prev: Option<(usize, usize)> = None;
    for (index, element) in array.iter().enumerate() {
        let object = element
            .as_object()
            .ok_or(SearchError::InvalidHit { index })?;
        let row = object
            .get(ROW_FIELD)
            .ok_or(SearchError::MissingField {
                index,
                field: ROW_FIELD,
            })?
            .as_u64()
            .ok_or(SearchError::BadFieldType {
                index,
                field: ROW_FIELD,
            })? as usize;
        let col = object
            .get(COL_FIELD)
            .ok_or(SearchError::MissingField {
                index,
                field: COL_FIELD,
            })?
            .as_u64()
            .ok_or(SearchError::BadFieldType {
                index,
                field: COL_FIELD,
            })? as usize;
        let hit_value = object
            .get(VALUE_FIELD)
            .ok_or(SearchError::MissingField {
                index,
                field: VALUE_FIELD,
            })?
            .as_str()
            .ok_or(SearchError::BadFieldType {
                index,
                field: VALUE_FIELD,
            })?
            .to_string();
        if let Some(prev_key) = prev {
            if (row, col) <= prev_key {
                return Err(SearchError::OutOfOrder { index });
            }
        }
        prev = Some((row, col));
        hits.push(SearchHit {
            row,
            col,
            value: hit_value,
        });
    }
    Ok(hits)
}

// ----- numeric-range search (de novo variant) -----

/// The SQL for an engine-accelerated numeric-range search over the
/// `__num` shadow columns:
///
/// ```text
/// SELECT rowid AS "row", 0 AS "col", CAST("c0__num" AS VARCHAR) AS "value"
///   FROM "t" WHERE "c0__num" BETWEEN 1.5 AND 3.0
/// UNION ALL
/// SELECT rowid AS "row", 1 AS "col", CAST("c1__num" AS VARCHAR) AS "value"
///   FROM "t" WHERE "c1__num" BETWEEN 1.5 AND 3.0
/// ORDER BY "row", "col"
/// ```
///
/// One SELECT per column's `__num` shadow, combined with `UNION ALL`
/// and ordered row-major — the same assembly as
/// [`cross_column_search_sql`]. Bounds use Rust Debug float
/// formatting (the `plan_grid_load` convention; CLI-validated to
/// parse as DOUBLE, s18a.sql). NULL shadows never match
/// (`NULL BETWEEN …` is NULL). Every shape is CLI-validated against
/// the bundled engine; the inline tests pin the exact strings.
///
/// Fail-fast validation: NaN/infinite bounds
/// ([`SearchError::NonFiniteBound`]) and inverted ranges
/// ([`SearchError::InvalidRange`]) are rejected (the engine silently
/// matches nothing for inverted ranges).
pub fn numeric_range_search_sql(
    table: &str,
    column_count: usize,
    lo: f64,
    hi: f64,
) -> Result<String, SearchError> {
    if table.is_empty() {
        return Err(SearchError::EmptyTableName);
    }
    if table.contains('\0') {
        return Err(SearchError::NulByteInTableName);
    }
    if column_count == 0 {
        return Err(SearchError::NoColumns);
    }
    if !lo.is_finite() || !hi.is_finite() {
        return Err(SearchError::NonFiniteBound);
    }
    if lo > hi {
        return Err(SearchError::InvalidRange);
    }
    let table_sql = escape_identifier(table);
    let mut selects = Vec::with_capacity(column_count);
    for i in 0..column_count {
        let num_sql = super::number_column(i);
        selects.push(format!(
            "SELECT rowid AS \"row\", {i} AS \"col\", CAST({num_sql} AS VARCHAR) AS \"value\" FROM {table_sql} WHERE {num_sql} BETWEEN {lo:?} AND {hi:?}"
        ));
    }
    let mut sql = selects.join("\nUNION ALL\n");
    sql.push_str("\nORDER BY \"row\", \"col\"");
    Ok(sql)
}

/// Runs [`numeric_range_search_sql`] and returns the matching triples
/// as a JSON array string (`[{"row":…,"col":…,"value":…}, …]`,
/// row-major; `value` is the engine's float formatting of the matched
/// shadow value). Parse with [`parse_search_results`].
///
/// Freshness: like every executor in this module, the caller must have
/// loaded the current grid first (see [`super::ensure_grid_loaded`] or
/// [`super::load_grid_batched`]) — this function does not reload.
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn numeric_range_search_json(
    table: &str,
    column_count: usize,
    lo: f64,
    hi: f64,
) -> Result<String, DuckDbError> {
    let sql = numeric_range_search_sql(table, column_count, lo, hi).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn numeric_range_search_json(
    table: &str,
    column_count: usize,
    lo: f64,
    hi: f64,
) -> Result<String, DuckDbError> {
    let sql = numeric_range_search_sql(table, column_count, lo, hi).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Cache-aware wrapper over [`numeric_range_search_json`]: validates
/// the range query first (so bad bounds never trigger a grid load),
/// ensures `table` is fresh via [`super::ensure_grid_loaded`] (zero
/// copy on cache hits), then runs the numeric range search.
pub async fn numeric_range_search_cached_json(
    grid: &Grid,
    table: &str,
    rev: u64,
    lo: f64,
    hi: f64,
) -> Result<String, DuckDbError> {
    let col_count = grid.column_model().names().len();
    let sql = numeric_range_search_sql(table, col_count, lo, hi).map_err(plan_err)?;
    super::validate_query(&sql).map_err(DuckDbError::InvalidSql)?;
    super::ensure_grid_loaded(grid, table, rev)
        .await
        .map_err(super::pushdown_to_duckdb_err)?;
    #[cfg(target_arch = "wasm32")]
    {
        bindings::query(&sql).await.map_err(DuckDbError::Failed)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Err(DuckDbError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ----- LIKE escaping (pure) -----

    // escape like pattern escapes wildcards and escape char
    #[test]
    fn esc_like_pattern_escapes_wildcards_esc() {
        assert_eq!(escape_like_pattern("paris").unwrap(), "paris");
        assert_eq!(escape_like_pattern("50%").unwrap(), "50\\%");
        assert_eq!(escape_like_pattern("a_b").unwrap(), "a\\_b");
        assert_eq!(escape_like_pattern("a\\b").unwrap(), "a\\\\b");
        assert_eq!(escape_like_pattern("%_\\").unwrap(), "\\%\\_\\\\");
        assert_eq!(escape_like_pattern("").unwrap(), "");
        assert_eq!(
            escape_like_pattern("a\0b"),
            Err(SearchError::NulByteInPattern)
        );
    }

    // ----- exact generator shapes (CLI-validated, s17a–s17c.sql) -----

    // multi column shape matches cli validated sql
    #[test]
    fn multi_col_shape_match_cli_validated_sql() {
        let sql = cross_column_search_sql("t", 2, "paris").unwrap();
        assert_eq!(
            sql,
            "SELECT rowid AS \"row\", 0 AS \"col\", \"c0\" AS \"value\" FROM \"t\" WHERE \"c0\" ILIKE '%paris%' ESCAPE '\\'\nUNION ALL\nSELECT rowid AS \"row\", 1 AS \"col\", \"c1\" AS \"value\" FROM \"t\" WHERE \"c1\" ILIKE '%paris%' ESCAPE '\\'\nORDER BY \"row\", \"col\""
        );
    }

    // single column shape matches cli validated sql
    #[test]
    fn single_col_shape_match_cli_validated_sql() {
        let sql = cross_column_search_sql("t", 1, "it's").unwrap();
        assert_eq!(
            sql,
            "SELECT rowid AS \"row\", 0 AS \"col\", \"c0\" AS \"value\" FROM \"t\" WHERE \"c0\" ILIKE '%it''s%' ESCAPE '\\'\nORDER BY \"row\", \"col\""
        );
    }

    // wildcard pattern is escaped in the literal
    #[test]
    fn wildcard_pattern_is_esc_in_the_literal() {
        let sql = cross_column_search_sql("t", 1, "50%_\\").unwrap();
        // The literal body is %50\%\_\\% — wildcards and the escape
        // char escaped, wrapped in %…%, single quotes doubled by
        // escape_literal.
        assert!(sql.contains("ILIKE '%50\\%\\_\\\\%' ESCAPE '\\'"));
    }

    #[test]
    fn invalid_inputs_are_rejected_fail_fast() {
        assert_eq!(
            cross_column_search_sql("", 1, "x"),
            Err(SearchError::EmptyTableName)
        );
        assert_eq!(
            cross_column_search_sql("t\0", 1, "x"),
            Err(SearchError::NulByteInTableName)
        );
        assert_eq!(
            cross_column_search_sql("t", 0, "x"),
            Err(SearchError::NoColumns)
        );
        assert_eq!(
            cross_column_search_sql("t", 1, ""),
            Err(SearchError::EmptyQuery)
        );
        assert_eq!(
            cross_column_search_sql("t", 1, "a\0b"),
            Err(SearchError::NulByteInPattern)
        );
    }

    // ----- host stub -----

    #[cfg(not(target_arch = "wasm32"))]
    // host stub validates then reports unavailable
    #[test]
    fn host_stub_vld_then_reports_unavailable() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        // Valid request reports unavailable.
        let mut f = std::pin::pin!(cross_column_search_json("t", 3, "paris"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // Planning errors surface before the unavailable stub.
        let mut f = std::pin::pin!(cross_column_search_json("t", 3, ""));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("search planning failed"));
                assert!(message.contains("pattern is empty"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }

    // ----- parse_search_results (pure) -----

    #[test]
    fn parse_valid_hits_row_major() {
        let json = r#"[
            {"row":0,"col":1,"value":"paris"},
            {"row":2,"col":0,"value":"ParIs"},
            {"row":2,"col":3,"value":"parisian"}
        ]"#;
        let hits = parse_search_results(json).unwrap();
        assert_eq!(
            hits,
            vec![
                SearchHit { row: 0, col: 1, value: "paris".to_string() },
                SearchHit { row: 2, col: 0, value: "ParIs".to_string() },
                SearchHit { row: 2, col: 3, value: "parisian".to_string() },
            ]
        );
    }

    #[test]
    fn parse_empty_array_is_ok() {
        assert_eq!(parse_search_results("[]").unwrap(), vec![]);
    }

    // parse rejects malformed and non array json
    #[test]
    fn parse_rej_malformed_and_non_array_json() {
        assert!(matches!(
            parse_search_results("not json"),
            Err(SearchError::InvalidJson(_))
        ));
        assert_eq!(
            parse_search_results("{\"row\":0}"),
            Err(SearchError::InvalidJson(
                "expected a JSON array of hits".to_string()
            ))
        );
        assert_eq!(
            parse_search_results("42"),
            Err(SearchError::InvalidJson(
                "expected a JSON array of hits".to_string()
            ))
        );
    }

    #[test]
    fn parse_rejects_non_object_elements() {
        assert_eq!(
            parse_search_results(r#"[{"row":0,"col":0,"value":"x"}, 7]"#),
            Err(SearchError::InvalidHit { index: 1 })
        );
    }

    #[test]
    fn parse_rejects_missing_fields() {
        assert_eq!(
            parse_search_results(r#"[{"col":0,"value":"x"}]"#),
            Err(SearchError::MissingField { index: 0, field: "row" })
        );
        assert_eq!(
            parse_search_results(r#"[{"row":0,"value":"x"}]"#),
            Err(SearchError::MissingField { index: 0, field: "col" })
        );
        assert_eq!(
            parse_search_results(r#"[{"row":0,"col":0}]"#),
            Err(SearchError::MissingField { index: 0, field: "value" })
        );
    }

    #[test]
    fn parse_rejects_wrong_field_types() {
        // row as string / float / negative.
        assert_eq!(
            parse_search_results(r#"[{"row":"0","col":0,"value":"x"}]"#),
            Err(SearchError::BadFieldType { index: 0, field: "row" })
        );
        assert_eq!(
            parse_search_results(r#"[{"row":1.5,"col":0,"value":"x"}]"#),
            Err(SearchError::BadFieldType { index: 0, field: "row" })
        );
        assert_eq!(
            parse_search_results(r#"[{"row":-1,"col":0,"value":"x"}]"#),
            Err(SearchError::BadFieldType { index: 0, field: "row" })
        );
        // col as string.
        assert_eq!(
            parse_search_results(r#"[{"row":0,"col":"1","value":"x"}]"#),
            Err(SearchError::BadFieldType { index: 0, field: "col" })
        );
        // value as number / null / bool.
        assert_eq!(
            parse_search_results(r#"[{"row":0,"col":0,"value":30}]"#),
            Err(SearchError::BadFieldType { index: 0, field: "value" })
        );
        assert_eq!(
            parse_search_results(r#"[{"row":0,"col":0,"value":null}]"#),
            Err(SearchError::BadFieldType { index: 0, field: "value" })
        );
    }

    // parse enforces strictly increasing row major order
    #[test]
    fn parse_enforces_strictly_increasing_row() {
        // Row decreases.
        assert_eq!(
            parse_search_results(
                r#"[{"row":2,"col":0,"value":"a"},{"row":1,"col":0,"value":"b"}]"#
            ),
            Err(SearchError::OutOfOrder { index: 1 })
        );
        // Same row, col decreases.
        assert_eq!(
            parse_search_results(
                r#"[{"row":0,"col":2,"value":"a"},{"row":0,"col":1,"value":"b"}]"#
            ),
            Err(SearchError::OutOfOrder { index: 1 })
        );
        // Duplicate (row, col).
        assert_eq!(
            parse_search_results(
                r#"[{"row":0,"col":1,"value":"a"},{"row":0,"col":1,"value":"b"}]"#
            ),
            Err(SearchError::OutOfOrder { index: 1 })
        );
    }

    #[test]
    fn parse_enforces_the_hit_budget() {
        // One over the cap: rejected before per-element validation.
        let mut json = String::from("[");
        for i in 0..=MAX_SEARCH_HITS {
            if i > 0 {
                json.push(',');
            }
            json.push_str("{\"row\":0,\"col\":0,\"value\":\"x\"}");
        }
        json.push(']');
        assert_eq!(
            parse_search_results(&json),
            Err(SearchError::TooManyHits {
                limit: MAX_SEARCH_HITS,
                got: MAX_SEARCH_HITS + 1,
            })
        );

        // Exactly at the cap with strictly increasing keys: accepted.
        let mut json = String::from("[");
        for i in 0..MAX_SEARCH_HITS {
            if i > 0 {
                json.push(',');
            }
            json.push_str(&format!("{{\"row\":{i},\"col\":0,\"value\":\"x\"}}"));
        }
        json.push(']');
        let hits = parse_search_results(&json).unwrap();
        assert_eq!(hits.len(), MAX_SEARCH_HITS);
        assert_eq!(hits[MAX_SEARCH_HITS - 1].row, MAX_SEARCH_HITS - 1);
    }

    // ----- numeric_range_search_sql shapes (CLI-validated, s18a.sql) -----

    // numeric range multi column shape matches cli validated sql
    #[test]
    fn num_range_multi_col_shape_match_cli() {
        let sql = numeric_range_search_sql("t", 2, 1.5, 3.0).unwrap();
        assert_eq!(
            sql,
            "SELECT rowid AS \"row\", 0 AS \"col\", CAST(\"c0__num\" AS VARCHAR) AS \"value\" FROM \"t\" WHERE \"c0__num\" BETWEEN 1.5 AND 3.0\nUNION ALL\nSELECT rowid AS \"row\", 1 AS \"col\", CAST(\"c1__num\" AS VARCHAR) AS \"value\" FROM \"t\" WHERE \"c1__num\" BETWEEN 1.5 AND 3.0\nORDER BY \"row\", \"col\""
        );
    }

    // numeric range single column shape and debug float formatting
    #[test]
    fn num_range_single_col_shape_debug_float() {
        // Debug formatting round-trips: 3.0 renders "3.0", -0.0
        // renders "-0.0", large/small magnitudes use exponent form —
        // all parse as DOUBLE on the engine (CLI-validated).
        let sql = numeric_range_search_sql("t", 1, -0.0, 1e300).unwrap();
        assert_eq!(
            sql,
            "SELECT rowid AS \"row\", 0 AS \"col\", CAST(\"c0__num\" AS VARCHAR) AS \"value\" FROM \"t\" WHERE \"c0__num\" BETWEEN -0.0 AND 1e300\nORDER BY \"row\", \"col\""
        );
        let sql = numeric_range_search_sql("my table", 1, 5e-324, 2.5).unwrap();
        assert!(sql.contains("FROM \"my table\" WHERE \"c0__num\" BETWEEN 5e-324 AND 2.5"));
    }

    // numeric range rejects invalid inputs fail fast
    #[test]
    fn num_range_rej_inv_inputs_fail_fast() {
        assert_eq!(
            numeric_range_search_sql("", 1, 0.0, 1.0),
            Err(SearchError::EmptyTableName)
        );
        assert_eq!(
            numeric_range_search_sql("t\0", 1, 0.0, 1.0),
            Err(SearchError::NulByteInTableName)
        );
        assert_eq!(
            numeric_range_search_sql("t", 0, 0.0, 1.0),
            Err(SearchError::NoColumns)
        );
        assert_eq!(
            numeric_range_search_sql("t", 1, f64::NAN, 1.0),
            Err(SearchError::NonFiniteBound)
        );
        assert_eq!(
            numeric_range_search_sql("t", 1, 0.0, f64::INFINITY),
            Err(SearchError::NonFiniteBound)
        );
        assert_eq!(
            numeric_range_search_sql("t", 1, f64::NEG_INFINITY, 1.0),
            Err(SearchError::NonFiniteBound)
        );
        assert_eq!(
            numeric_range_search_sql("t", 1, 3.0, 1.0),
            Err(SearchError::InvalidRange)
        );
        // Equal bounds are a valid (if narrow) range.
        assert!(numeric_range_search_sql("t", 1, 2.5, 2.5).is_ok());
    }

    // ----- numeric-range host stub -----

    #[cfg(not(target_arch = "wasm32"))]
    // numeric range host stub validates then reports unavailable
    #[test]
    fn num_range_host_stub_vld_then_reports() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        // Valid request reports unavailable.
        let mut f = std::pin::pin!(numeric_range_search_json("t", 2, 1.5, 3.0));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // Non-finite bound surfaces as a planning error first.
        let mut f = std::pin::pin!(numeric_range_search_json("t", 2, f64::NAN, 3.0));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("search planning failed"));
                assert!(message.contains("NaN or infinite"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }

        // Inverted range surfaces as a planning error first.
        let mut f = std::pin::pin!(numeric_range_search_json("t", 2, 3.0, 1.0));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("search planning failed"));
                assert!(message.contains("inverted"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    // cached search helpers validate before loading
    #[test]
    fn cached_search_helpers_vld_pre_loading() {
        use refiners_core::{CellValue, ColumnModel, Row};
        use std::future::Future;

        let cm = ColumnModel::new(vec!["name".to_string(), "score".to_string()]).unwrap();
        let grid = Grid::with_rows(
            cm,
            vec![Row::from_values(vec![
                CellValue::string("paris"),
                CellValue::number(2.0),
            ])],
        )
        .unwrap();
        let table = "search_cached_host_test";
        super::super::invalidate_table(table);

        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        // Planning errors surface before any load attempt.
        let mut bad_text = std::pin::pin!(cross_column_search_cached_json(&grid, table, 1, ""));
        match bad_text.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(msg))) => {
                assert!(msg.contains("search planning failed"));
            }
            other => panic!("expected planning error, got {other:?}"),
        }
        let mut bad_num = std::pin::pin!(numeric_range_search_cached_json(&grid, table, 1, 5.0, 1.0));
        match bad_num.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(msg))) => {
                assert!(msg.contains("inverted"));
            }
            other => panic!("expected range planning error, got {other:?}"),
        }

        // Valid calls on cold cache attempt load -> Unavailable on host.
        let mut text = std::pin::pin!(cross_column_search_cached_json(&grid, table, 1, "paris"));
        match text.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut num = std::pin::pin!(numeric_range_search_cached_json(&grid, table, 1, 1.0, 3.0));
        match num.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }
}
