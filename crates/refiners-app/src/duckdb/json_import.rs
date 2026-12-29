//! JSON import acceleration through the engine's `read_json_auto`.
//!
//! # Premise notes (verified)
//!
//! - "JSON imports flow through the engine like CSV does": no CSV
//!   *file→engine* import path exists yet either — the module has
//!   grid→engine loads (`plan_grid_load`) and file-source *sampling*
//!   reads (`sample.rs`), but no file→table import for any format.
//!   This module is the first file→engine import path; a CSV
//!   equivalent (`read_csv_auto` + `CREATE TABLE AS`) can follow the
//!   same pattern if wanted (flagged as a follow-up).
//! - Two import shapes are provided: a **raw** engine-schema import
//!   ([`json_import_sql`]) and a **mapped** import
//!   ([`json_import_mapped_sql`]) that produces the analytics
//!   `c{i}`/`c{i}__num` schema, making the result compatible with the
//!   tables `load_grid_batched` builds (same column names, same
//!   VARCHAR-text + DOUBLE-shadow layout).
//!
//! # Engine behavior (CLI-validated on v1.4.3, the vendored wasm
//! engine; scripts s15a–s15d.sql)
//!
//! - `read_json_auto` auto-detects array vs newline-delimited files
//!   and infers types natively: JSON numbers → BIGINT/DOUBLE,
//!   booleans → BOOLEAN, nested objects → STRUCT, arrays → LIST.
//! - Format guards: `format='array'` / `'newline_delimited'` /
//!   `'unstructured'` are accepted on both `read_json` and
//!   `read_json_auto`; violations reject with clear errors
//!   ("Expected top-level JSON array…", "Malformed JSON… Try
//!   auto-detecting").
//! - `maximum_object_size` and `maximum_depth` are accepted as named
//!   options. **Enforcement of `maximum_object_size` was not observed
//!   in testing** (even `maximum_object_size=1` parsed a file of small
//!   objects without error) — treat it as accepted-but-unverified and
//!   do not rely on it as a security budget. `maximum_depth` is
//!   accepted but deliberately not exposed in the whitelist (its
//!   semantics differ from `JsonOptions::max_depth`; see below).
//! - The mapped variant's exact shape
//!   (`CAST("key" AS VARCHAR) AS "c{i}"`,
//!   `TRY_CAST("key" AS DOUBLE) AS "c{i}__num"`) is validated,
//!   including quoted keys with spaces/quotes.
//!
//! # Arbitration report: `read_json_auto` vs `refiners-core`'s
//! `import_json` (`JsonOptions`) — for main-session arbitration
//!
//! | aspect | `read_json_auto` (this module) | `import_json` (`JsonOptions`) |
//! |---|---|---|
//! | format detection | auto-detects array vs NDJSON; explicit guards with clear errors | single parser; root value supplies rows by default |
//! | row selection | whole file | `record_path` (no engine equivalent — wrap in SQL) |
//! | types | native inference: numbers→BIGINT/DOUBLE, booleans→BOOLEAN, nested→STRUCT/LIST | numbers→Number cells; strings stay strings (no `infer_numbers`); nested objects flattened to `/`-joined path columns up to `max_depth` (default 8), deeper → compact JSON text |
//! | row limit | none (wrap in `LIMIT`) | `max_rows` soft limit |
//! | trimming | none | `trim_strings` |
//! | budgets | `maximum_object_size` accepted but enforcement unverified; `maximum_depth` accepted, not exposed here | `MAX_IMPORT_BYTES` / cell budgets, enforced |
//! | mapped schema | optional `c{i}`/`c{i}__num` mapping (this module) | n/a (builds the grid directly) |
//!
//! **Recommendation**: the engine path wins for large files in the
//! browser (parse pushdown; the file never materializes in Rust); the
//! Rust importer wins wherever parity semantics matter (`record_path`,
//! flattening, trimming, enforced budgets) and for host-side imports.
//! Which path wins for which inputs is chosen by the caller.
//!
//! # Mapped-variant deviations (documented)
//!
//! - `c{i}` is `CAST(key AS VARCHAR)`: booleans render `true`/`false`
//!   (matching `CellValue::Boolean`'s Display), numbers render with
//!   the engine's float formatting (may differ from Rust's Display in
//!   last-ulp cases).
//! - `c{i}__num` is `TRY_CAST(key AS DOUBLE)`: **booleans populate the
//!   shadow as 1.0/0.0** where `plan_grid_load` leaves it NULL
//!   (only `CellValue::Number` contributes there), and numeric-looking
//!   *strings* parse into the shadow where `plan_grid_load` also
//!   leaves NULL. Non-numeric strings and nulls → NULL, matching.
//!
//! # Whitelist discipline / host stubs
//!
//! Format is a closed enum ([`JsonReadFormat`]); paths, table names
//! and keys go through [`super::escape_literal`] /
//! `escape_identifier`; empty/NUL inputs and a zero
//! `maximum_object_size` are rejected fail-fast. Host targets: every
//! executor plans and validates (pure, unit-tested), then reports
//! [`DuckDbError::Unavailable`]. File sources must be registered in
//! the worker VFS first (see `vfs.rs`).

use std::fmt;
use std::fmt::Write as _;

use super::DuckDbError;
#[cfg(target_arch = "wasm32")]
use super::{bindings, validate_query};

/// Appends a single-quoted DuckDB string literal directly into `out`
/// (single quotes doubled, backslashes untouched — matching
/// [`super::escape_literal`]) with zero intermediate allocation.
fn push_sql_literal(out: &mut String, value: &str) {
    out.push('\'');
    let bytes = value.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\'' {
            if start < i {
                out.push_str(&value[start..i]);
            }
            out.push_str("''");
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.push_str(&value[start..]);
    }
    out.push('\'');
}

/// Appends a double-quoted SQL identifier directly into `out`
/// (double quotes doubled — matching `escape_identifier`) with zero
/// intermediate allocation.
fn push_sql_identifier(out: &mut String, name: &str) {
    out.push('"');
    let bytes = name.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'"' {
            if start < i {
                out.push_str(&name[start..i]);
            }
            out.push_str("\"\"");
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.push_str(&name[start..]);
    }
    out.push('"');
}

/// Why a JSON import statement could not be planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonImportError {
    /// The file path is empty.
    EmptyPath,
    /// The file path contains a NUL byte.
    NulByteInPath,
    /// The table name is empty.
    EmptyTableName,
    /// The table name contains a NUL byte.
    NulByteInTableName,
    /// The mapped import was given no JSON keys.
    EmptyKeyList,
    /// A JSON key contains a NUL byte.
    NulByteInKey {
        /// Index of the offending key.
        index: usize,
    },
    /// `maximum_object_size` was `Some(0)`.
    InvalidMaximumObjectSize,
}

impl fmt::Display for JsonImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JsonImportError::EmptyPath => write!(f, "path is empty"),
            JsonImportError::NulByteInPath => write!(f, "path contains a NUL byte"),
            JsonImportError::EmptyTableName => write!(f, "table name is empty"),
            JsonImportError::NulByteInTableName => {
                write!(f, "table name contains a NUL byte")
            }
            JsonImportError::EmptyKeyList => write!(f, "JSON key list is empty"),
            JsonImportError::NulByteInKey { index } => {
                write!(f, "JSON key {index} contains a NUL byte")
            }
            JsonImportError::InvalidMaximumObjectSize => {
                write!(f, "maximum_object_size must be at least 1")
            }
        }
    }
}

impl std::error::Error for JsonImportError {}

/// The JSON read format guard (closed whitelist — every variant
/// CLI-validated on the bundled engine, s15a–s15c.sql).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonReadFormat {
    /// Auto-detect (the `read_json_auto` default; the option is
    /// omitted).
    Auto,
    /// Top-level JSON array (`format='array'`; rejects NDJSON files).
    Array,
    /// Newline-delimited JSON (`format='newline_delimited'`; rejects
    /// array files).
    NewlineDelimited,
    /// Whole file as a single JSON value (`format='unstructured'`).
    Unstructured,
}

impl JsonReadFormat {
    /// The settings representation (round-trips
    /// [`JsonReadFormat::parse`]).
    pub fn as_str(&self) -> &'static str {
        match self {
            JsonReadFormat::Auto => "auto",
            JsonReadFormat::Array => "array",
            JsonReadFormat::NewlineDelimited => "newline_delimited",
            JsonReadFormat::Unstructured => "unstructured",
        }
    }

    /// Parses the settings representation.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(JsonReadFormat::Auto),
            "array" => Some(JsonReadFormat::Array),
            "newline_delimited" => Some(JsonReadFormat::NewlineDelimited),
            "unstructured" => Some(JsonReadFormat::Unstructured),
            _ => None,
        }
    }

    /// The `format='…'` option, or `None` for auto-detect (omitted —
    /// it is the `read_json_auto` default).
    fn as_sql_option(&self) -> Option<&'static str> {
        match self {
            JsonReadFormat::Auto => None,
            JsonReadFormat::Array => Some("format='array'"),
            JsonReadFormat::NewlineDelimited => Some("format='newline_delimited'"),
            JsonReadFormat::Unstructured => Some("format='unstructured'"),
        }
    }
}

/// Validates the shared inputs and appends the `read_json_auto(...)`
/// call directly into `out` (option order: path, format,
/// maximum_object_size — the exact order CLI-validated in s15c.sql).
fn push_read_json_auto_sql(
    out: &mut String,
    path: &str,
    format: JsonReadFormat,
    maximum_object_size: Option<u64>,
) -> Result<(), JsonImportError> {
    if path.is_empty() {
        return Err(JsonImportError::EmptyPath);
    }
    if path.contains('\0') {
        return Err(JsonImportError::NulByteInPath);
    }
    if let Some(limit) = maximum_object_size {
        if limit == 0 {
            return Err(JsonImportError::InvalidMaximumObjectSize);
        }
    }
    out.push_str("read_json_auto(");
    push_sql_literal(out, path);
    if let Some(option) = format.as_sql_option() {
        out.push_str(", ");
        out.push_str(option);
    }
    if let Some(limit) = maximum_object_size {
        let _ = write!(out, ", maximum_object_size={limit}");
    }
    out.push(')');
    Ok(())
}

fn validate_table(table: &str) -> Result<(), JsonImportError> {
    if table.is_empty() {
        return Err(JsonImportError::EmptyTableName);
    }
    if table.contains('\0') {
        return Err(JsonImportError::NulByteInTableName);
    }
    Ok(())
}

/// The raw engine-schema import:
///
/// ```text
/// CREATE OR REPLACE TABLE "t" AS SELECT * FROM read_json_auto('path',
///   format='array', maximum_object_size=1048576)
/// ```
///
/// The resulting table carries the engine's inferred schema (see the
/// arbitration table in the module docs) — use
/// [`json_import_mapped_sql`] when the analytics `c{i}`/`c{i}__num`
/// layout is needed.
pub fn json_import_sql(
    path: &str,
    table: &str,
    format: JsonReadFormat,
    maximum_object_size: Option<u64>,
) -> Result<String, JsonImportError> {
    validate_table(table)?;
    let mut sql = String::with_capacity(table.len() + path.len() + 128);
    sql.push_str("CREATE OR REPLACE TABLE ");
    push_sql_identifier(&mut sql, table);
    sql.push_str(" AS SELECT * FROM ");
    push_read_json_auto_sql(&mut sql, path, format, maximum_object_size)?;
    Ok(sql)
}

/// The mapped, `load_grid_batched`-compatible import:
///
/// ```text
/// CREATE OR REPLACE TABLE "t" AS SELECT CAST("id" AS VARCHAR) AS "c0",
///   TRY_CAST("id" AS DOUBLE) AS "c0__num", … FROM read_json_auto('path')
/// ```
///
/// `keys` are the JSON object keys to import, in column order; each
/// becomes a `c{i}` VARCHAR text column plus a `c{i}__num` DOUBLE
/// shadow — the same layout `plan_grid_load` builds, so the module's
/// `c{i}`-based generators (facets, exports, sampling) operate on the
/// result. See the module docs for the shadow deviations (booleans and
/// numeric-looking strings populate the shadow here).
pub fn json_import_mapped_sql(
    path: &str,
    table: &str,
    keys: &[String],
    format: JsonReadFormat,
    maximum_object_size: Option<u64>,
) -> Result<String, JsonImportError> {
    validate_table(table)?;
    if keys.is_empty() {
        return Err(JsonImportError::EmptyKeyList);
    }
    for (i, key) in keys.iter().enumerate() {
        if key.contains('\0') {
            return Err(JsonImportError::NulByteInKey { index: i });
        }
    }
    let est = table
        .len()
        .saturating_add(path.len())
        .saturating_add(keys.len().saturating_mul(96))
        .saturating_add(160);
    let mut sql = String::with_capacity(est);
    sql.push_str("CREATE OR REPLACE TABLE ");
    push_sql_identifier(&mut sql, table);
    sql.push_str(" AS SELECT ");
    for (i, key) in keys.iter().enumerate() {
        if i > 0 {
            sql.push_str(", ");
        }
        sql.push_str("CAST(");
        push_sql_identifier(&mut sql, key);
        let _ = write!(sql, " AS VARCHAR) AS \"c{i}\", TRY_CAST(");
        push_sql_identifier(&mut sql, key);
        let _ = write!(sql, " AS DOUBLE) AS \"c{i}__num\"");
    }
    sql.push_str(" FROM ");
    push_read_json_auto_sql(&mut sql, path, format, maximum_object_size)?;
    Ok(sql)
}

// ----- wasm32 executors + host stubs -----

/// Runs one generated statement (wasm32).
#[cfg(target_arch = "wasm32")]
async fn run_sql(sql: &str) -> Result<String, DuckDbError> {
    validate_query(sql).map_err(DuckDbError::InvalidSql)?;
    bindings::query(sql).await.map_err(DuckDbError::Failed)
}

/// Host-side validation shared by the stubs.
#[cfg(not(target_arch = "wasm32"))]
fn validate_generated(sql: &str) -> Result<(), DuckDbError> {
    super::validate_query(sql).map_err(DuckDbError::InvalidSql)
}

/// Maps a planning error into the module's error type (same pattern as
/// the other modules: no dedicated `DuckDbError` variant).
fn plan_err(err: JsonImportError) -> DuckDbError {
    DuckDbError::Failed(format!("json import planning failed: {err}"))
}

/// Runs [`json_import_sql`] (raw engine-schema import) and returns the
/// raw JSON result (the engine's `Count` row). The statement is a
/// single `CREATE OR REPLACE TABLE`, executable through the same query
/// path as `load_grid_batched`'s statements.
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn json_import(
    path: &str,
    table: &str,
    format: JsonReadFormat,
    maximum_object_size: Option<u64>,
) -> Result<String, DuckDbError> {
    let sql = json_import_sql(path, table, format, maximum_object_size).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn json_import(
    path: &str,
    table: &str,
    format: JsonReadFormat,
    maximum_object_size: Option<u64>,
) -> Result<String, DuckDbError> {
    let sql = json_import_sql(path, table, format, maximum_object_size).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`json_import_mapped_sql`] (analytics-schema import) and
/// returns the raw JSON result (the engine's `Count` row).
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn json_import_mapped(
    path: &str,
    table: &str,
    keys: &[String],
    format: JsonReadFormat,
    maximum_object_size: Option<u64>,
) -> Result<String, DuckDbError> {
    let sql =
        json_import_mapped_sql(path, table, keys, format, maximum_object_size).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn json_import_mapped(
    path: &str,
    table: &str,
    keys: &[String],
    format: JsonReadFormat,
    maximum_object_size: Option<u64>,
) -> Result<String, DuckDbError> {
    let sql =
        json_import_mapped_sql(path, table, keys, format, maximum_object_size).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Vec<String> {
        vec!["id".to_string(), "name".to_string()]
    }

    // ----- exact generator shapes (CLI-validated, s15c.sql) -----

    #[test]
    fn raw_shapes_match_cli_validated_sql() {
        assert_eq!(
            json_import_sql("/in.json", "t", JsonReadFormat::Auto, None).unwrap(),
            "CREATE OR REPLACE TABLE \"t\" AS SELECT * FROM read_json_auto('/in.json')"
        );
        assert_eq!(
            json_import_sql(
                "/in.json",
                "t",
                JsonReadFormat::Array,
                Some(1_048_576),
            )
            .unwrap(),
            "CREATE OR REPLACE TABLE \"t\" AS SELECT * FROM read_json_auto('/in.json', format='array', maximum_object_size=1048576)"
        );
        assert_eq!(
            json_import_sql(
                "/in.ndjson",
                "t",
                JsonReadFormat::NewlineDelimited,
                Some(1_048_576),
            )
            .unwrap(),
            "CREATE OR REPLACE TABLE \"t\" AS SELECT * FROM read_json_auto('/in.ndjson', format='newline_delimited', maximum_object_size=1048576)"
        );
        assert_eq!(
            json_import_sql("/in.json", "t", JsonReadFormat::Unstructured, None).unwrap(),
            "CREATE OR REPLACE TABLE \"t\" AS SELECT * FROM read_json_auto('/in.json', format='unstructured')"
        );
    }

    #[test]
    fn mapped_shapes_match_cli_validated_sql() {
        let ks = keys();
        assert_eq!(
            json_import_mapped_sql("/in.json", "t", &ks, JsonReadFormat::Auto, None).unwrap(),
            "CREATE OR REPLACE TABLE \"t\" AS SELECT CAST(\"id\" AS VARCHAR) AS \"c0\", TRY_CAST(\"id\" AS DOUBLE) AS \"c0__num\", CAST(\"name\" AS VARCHAR) AS \"c1\", TRY_CAST(\"name\" AS DOUBLE) AS \"c1__num\" FROM read_json_auto('/in.json')"
        );
        // Special-character keys are quoted identifiers (CLI-validated
        // with "weird key" / "O'Brien", s15c.sql).
        let special = vec!["weird key".to_string(), "O'Brien".to_string()];
        let sql = json_import_mapped_sql(
            "/in.json",
            "t",
            &special,
            JsonReadFormat::Array,
            Some(1_048_576),
        )
        .unwrap();
        assert!(sql.contains("CAST(\"weird key\" AS VARCHAR) AS \"c0\""));
        assert!(sql.contains("CAST(\"O'Brien\" AS VARCHAR) AS \"c1\""));
        assert!(sql.ends_with("format='array', maximum_object_size=1048576)"));
    }

    #[test]
    fn escaping_applies_to_paths_and_tables() {
        let sql = json_import_sql(
            "/O'Brien.json",
            "my table",
            JsonReadFormat::Auto,
            None,
        )
        .unwrap();
        assert!(sql.contains("read_json_auto('/O''Brien.json')"));
        assert!(sql.contains("CREATE OR REPLACE TABLE \"my table\""));
    }

    // ----- validation -----

    #[test]
    fn invalid_inputs_are_rejected_fail_fast() {
        assert_eq!(
            json_import_sql("", "t", JsonReadFormat::Auto, None),
            Err(JsonImportError::EmptyPath)
        );
        assert_eq!(
            json_import_sql("/a\0b", "t", JsonReadFormat::Auto, None),
            Err(JsonImportError::NulByteInPath)
        );
        assert_eq!(
            json_import_sql("/in.json", "", JsonReadFormat::Auto, None),
            Err(JsonImportError::EmptyTableName)
        );
        assert_eq!(
            json_import_sql("/in.json", "t\0", JsonReadFormat::Auto, None),
            Err(JsonImportError::NulByteInTableName)
        );
        assert_eq!(
            json_import_sql("/in.json", "t", JsonReadFormat::Auto, Some(0)),
            Err(JsonImportError::InvalidMaximumObjectSize)
        );
        assert_eq!(
            json_import_mapped_sql("/in.json", "t", &[], JsonReadFormat::Auto, None),
            Err(JsonImportError::EmptyKeyList)
        );
        let nul_key = vec!["ok".to_string(), "bad\0key".to_string()];
        assert_eq!(
            json_import_mapped_sql("/in.json", "t", &nul_key, JsonReadFormat::Auto, None),
            Err(JsonImportError::NulByteInKey { index: 1 })
        );
    }

    #[test]
    fn format_settings_round_trip() {
        for format in [
            JsonReadFormat::Auto,
            JsonReadFormat::Array,
            JsonReadFormat::NewlineDelimited,
            JsonReadFormat::Unstructured,
        ] {
            assert_eq!(JsonReadFormat::parse(format.as_str()), Some(format));
        }
        assert_eq!(JsonReadFormat::parse("ndjson"), None);
        assert_eq!(JsonReadFormat::parse(""), None);
    }

    // ----- host stubs -----

    #[cfg(not(target_arch = "wasm32"))]
    // host stubs validate then report unavailable
    #[test]
    fn host_stubs_vld_then_report_unavailable() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        // Bound locals: the futures borrow their arguments, so the
        // inputs must outlive the pinned futures (E0716 class).
        let ks = keys();
        let bad_keys: Vec<String> = Vec::new();

        // Valid requests report unavailable.
        let mut f = std::pin::pin!(json_import(
            "/in.json",
            "t",
            JsonReadFormat::Array,
            Some(1_048_576),
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(json_import_mapped(
            "/in.json",
            "t",
            &ks,
            JsonReadFormat::Auto,
            None,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // Planning errors surface before the unavailable stub.
        let mut f = std::pin::pin!(json_import_mapped(
            "/in.json",
            "t",
            &bad_keys,
            JsonReadFormat::Auto,
            None,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("json import planning failed"));
                assert!(message.contains("key list is empty"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
        let mut f = std::pin::pin!(json_import(
            "/in.json",
            "t",
            JsonReadFormat::Auto,
            Some(0),
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("maximum_object_size"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }
}
