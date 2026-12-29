//! CSV file→engine import through `read_csv_auto` — the first CSV
//! file→engine import path (JSON got one in `json_import.rs`; no CSV
//! equivalent existed).
//!
//! # Engine behavior (CLI-validated on v1.4.3, the vendored wasm
//! engine; scripts s16a–s16k.sql)
//!
//! - `read_csv_auto` **sniffs the delimiter** (a tab-separated file
//!   parses correctly with no options), **detects the header** (a
//!   heuristic — it guessed `header=false` on one test file, so
//!   explicit `header` override matters), and **guesses types** from a
//!   sample (`sample_size`, default 20480 rows): BIGINT/DOUBLE/
//!   BOOLEAN and date-like columns are inferred.
//! - `all_varchar=true` is the escape hatch: every column stays
//!   VARCHAR (no type guessing).
//! - `names=['k0','k1']` renames columns (list elements are SQL string
//!   literals — single quotes doubled) and enables the mapped variant.
//! - `delim` accepts the same `'\t'` escape literal as the other
//!   options (the option parser unescapes it).
//! - **Standing-note result (budget option)**: `maximum_line_size`
//!   (alias `max_line_size`) is a real parameter taking an **integer
//!   byte count** (string units like `'16B'` are rejected) and — unlike
//!   JSON's `maximum_object_size` — **IS enforced**: a 503-byte line
//!   under `maximum_line_size=16` rejects with "Maximum line size of
//!   16 bytes exceeded. Actual Size: 503 bytes." It is exposed in the
//!   whitelist below. Our importer budgets remain the enforced ceiling
//!   regardless (see the arbitration table).
//!
//! # Arbitration report: `read_csv_auto` vs `refiners-core`'s
//! `import_csv` (`CsvOptions`) — for main-session routing
//!
//! | aspect | `read_csv_auto` (this module) | `import_csv` (`CsvOptions`) |
//! |---|---|---|
//! | delimiter | sniffed automatically (tab detected with no options); explicit `delim` override | explicit `delimiter` byte |
//! | header | auto-detected heuristic (can guess wrong); `header=true/false` override | explicit `has_header` + `header_row` (#2199 metadata skipping) |
//! | types | guesses BIGINT/DOUBLE/BOOLEAN/date-like from `sample_size` rows (default 20480); `all_varchar` escape hatch | `infer_numbers`: Number cells only, everything else String; dates stay strings |
//! | quotes | full quoted-CSV handling (quote/escape auto-detected) | `csv` crate reader (quoted fields supported) |
//! | budgets | `maximum_line_size` **enforced** (integer bytes); `sample_size` bounds detection only | `MAX_IMPORT_BYTES` and cell budgets, enforced |
//! | skip | `skip=N` option | `header_row` skips metadata lines |
//! | mapped schema | optional `c{i}`/`c{i}__num` mapping (this module) | n/a (builds the grid directly) |
//!
//! **Recommendation**: the engine path wins for large files in the
//! browser (parse pushdown; the file never materializes in Rust); the
//! Rust importer wins wherever parity semantics matter (explicit
//! header control, Number-only inference, enforced byte budgets) and
//! for host-side imports. Routing per input is handled by the caller.
//! call.
//!
//! # Mapped-variant deviations (documented; same class as
//! `json_import.rs`)
//!
//! - `c{i}` is `CAST(column AS VARCHAR)`: engine float formatting may
//!   differ from Rust's Display in last-ulp cases; booleans render
//!   `true`/`false` (matching `CellValue::Boolean`'s Display).
//! - `c{i}__num` is `TRY_CAST(column AS DOUBLE)`: booleans populate
//!   the shadow as 1.0/0.0 and numeric-looking strings parse into it,
//!   where `plan_grid_load` leaves the shadow NULL (only
//!   `CellValue::Number` contributes there). Non-numeric strings and
//!   nulls → NULL, matching.
//! - With `all_varchar=true` every shadow is NULL (nothing is
//!   numeric), which actually matches a String-only grid exactly.
//!
//! # Whitelist discipline / host stubs
//!
//! Options are a closed struct ([`CsvReadOptions`]) with enum/bool/
//! optional fields — never raw strings. Paths, table names and column
//! names go through [`super::escape_literal`] / `escape_identifier`;
//! empty/NUL inputs and zero `sample_size`/`maximum_line_size` are
//! rejected fail-fast. Host targets: every executor plans and
//! validates (pure, unit-tested), then reports
//! [`DuckDbError::Unavailable`]. File sources must be registered in
//! the worker VFS first (see `vfs.rs`).

use std::fmt;
use std::fmt::Write as _;

use super::{CsvDelimiter, DuckDbError};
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

/// Why a CSV import statement could not be planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CsvImportError {
    /// The file path is empty.
    EmptyPath,
    /// The file path contains a NUL byte.
    NulByteInPath,
    /// The table name is empty.
    EmptyTableName,
    /// The table name contains a NUL byte.
    NulByteInTableName,
    /// The mapped import was given no column names.
    EmptyNameList,
    /// A column name contains a NUL byte.
    NulByteInName {
        /// Index of the offending name.
        index: usize,
    },
    /// `sample_size` was `Some(0)`.
    InvalidSampleSize,
    /// `maximum_line_size` was `Some(0)`.
    InvalidMaximumLineSize,
}

impl fmt::Display for CsvImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CsvImportError::EmptyPath => write!(f, "path is empty"),
            CsvImportError::NulByteInPath => write!(f, "path contains a NUL byte"),
            CsvImportError::EmptyTableName => write!(f, "table name is empty"),
            CsvImportError::NulByteInTableName => {
                write!(f, "table name contains a NUL byte")
            }
            CsvImportError::EmptyNameList => write!(f, "column name list is empty"),
            CsvImportError::NulByteInName { index } => {
                write!(f, "column name {index} contains a NUL byte")
            }
            CsvImportError::InvalidSampleSize => write!(f, "sample_size must be at least 1"),
            CsvImportError::InvalidMaximumLineSize => {
                write!(f, "maximum_line_size must be at least 1")
            }
        }
    }
}

impl std::error::Error for CsvImportError {}

/// The header handling for the import (closed whitelist).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsvHeader {
    /// Auto-detect (the `read_csv_auto` default; the option is
    /// omitted). A heuristic — it can guess wrong, so prefer an
    /// explicit choice when the file's shape is known.
    Auto,
    /// The first row is a header (`header=true`).
    FirstRow,
    /// No header; every row is data (`header=false`).
    None,
}

impl CsvHeader {
    /// The settings representation (round-trips [`CsvHeader::parse`]).
    pub fn as_str(&self) -> &'static str {
        match self {
            CsvHeader::Auto => "auto",
            CsvHeader::FirstRow => "first_row",
            CsvHeader::None => "none",
        }
    }

    /// Parses the settings representation.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(CsvHeader::Auto),
            "first_row" => Some(CsvHeader::FirstRow),
            "none" => Some(CsvHeader::None),
            _ => None,
        }
    }

    /// The `header=…` option, or `None` for auto-detect (omitted).
    fn as_sql_option(&self) -> Option<&'static str> {
        match self {
            CsvHeader::Auto => None,
            CsvHeader::FirstRow => Some("header=true"),
            CsvHeader::None => Some("header=false"),
        }
    }
}

/// The read options for a CSV import (closed struct — every field is
/// an enum, bool, or optional number; never raw strings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvReadOptions {
    /// Explicit delimiter override; `None` lets the engine sniff it.
    pub delimiter: Option<CsvDelimiter>,
    /// Header handling.
    pub header: CsvHeader,
    /// Keep every column VARCHAR (no type guessing).
    pub all_varchar: bool,
    /// Rows sampled for auto-detection (engine default 20480).
    pub sample_size: Option<u64>,
    /// Enforced per-line byte budget (integer bytes; string units are
    /// rejected by the engine).
    pub maximum_line_size: Option<u64>,
}

impl Default for CsvReadOptions {
    fn default() -> Self {
        Self {
            delimiter: None,
            header: CsvHeader::Auto,
            all_varchar: false,
            sample_size: None,
            maximum_line_size: None,
        }
    }
}

/// Validates the shared inputs and appends the `read_csv_auto(...)`
/// call directly into `out`. Option order is pinned by CLI validation
/// (s16j/s16k.sql): delim, header, all_varchar, sample_size,
/// maximum_line_size, names.
fn push_read_csv_auto_sql(
    out: &mut String,
    path: &str,
    options: &CsvReadOptions,
    names: Option<&[String]>,
) -> Result<(), CsvImportError> {
    if path.is_empty() {
        return Err(CsvImportError::EmptyPath);
    }
    if path.contains('\0') {
        return Err(CsvImportError::NulByteInPath);
    }
    if let Some(size) = options.sample_size {
        if size == 0 {
            return Err(CsvImportError::InvalidSampleSize);
        }
    }
    if let Some(limit) = options.maximum_line_size {
        if limit == 0 {
            return Err(CsvImportError::InvalidMaximumLineSize);
        }
    }
    out.push_str("read_csv_auto(");
    push_sql_literal(out, path);
    if let Some(delimiter) = options.delimiter {
        out.push_str(", delim=");
        out.push_str(delimiter.as_sql_literal());
    }
    if let Some(option) = options.header.as_sql_option() {
        out.push_str(", ");
        out.push_str(option);
    }
    if options.all_varchar {
        out.push_str(", all_varchar=true");
    }
    if let Some(size) = options.sample_size {
        let _ = write!(out, ", sample_size={size}");
    }
    if let Some(limit) = options.maximum_line_size {
        let _ = write!(out, ", maximum_line_size={limit}");
    }
    if let Some(names) = names {
        out.push_str(", names=[");
        for (i, name) in names.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            push_sql_literal(out, name);
        }
        out.push(']');
    }
    out.push(')');
    Ok(())
}

fn validate_table(table: &str) -> Result<(), CsvImportError> {
    if table.is_empty() {
        return Err(CsvImportError::EmptyTableName);
    }
    if table.contains('\0') {
        return Err(CsvImportError::NulByteInTableName);
    }
    Ok(())
}

/// The raw engine-schema import:
///
/// ```text
/// CREATE OR REPLACE TABLE "t" AS SELECT * FROM read_csv_auto('path',
///   delim=',', header=true, all_varchar=true, sample_size=1000,
///   maximum_line_size=1048576)
/// ```
///
/// The resulting table carries the engine's sniffed/inferred schema
/// (see the arbitration table in the module docs) — use
/// [`csv_import_mapped_sql`] when the analytics `c{i}`/`c{i}__num`
/// layout is needed.
pub fn csv_import_sql(
    path: &str,
    table: &str,
    options: &CsvReadOptions,
) -> Result<String, CsvImportError> {
    validate_table(table)?;
    let mut sql = String::with_capacity(table.len() + path.len() + 128);
    sql.push_str("CREATE OR REPLACE TABLE ");
    push_sql_identifier(&mut sql, table);
    sql.push_str(" AS SELECT * FROM ");
    push_read_csv_auto_sql(&mut sql, path, options, None)?;
    Ok(sql)
}

/// The mapped, `load_grid_batched`-compatible import:
///
/// ```text
/// CREATE OR REPLACE TABLE "t" AS SELECT CAST("k0" AS VARCHAR) AS "c0",
///   TRY_CAST("k0" AS DOUBLE) AS "c0__num", … FROM read_csv_auto('path',
///   names=['k0','k1'])
/// ```
///
/// `names` are the CSV column names to import, in column order (passed
/// to the engine via its `names` option so the SELECT can reference
/// them); each becomes a `c{i}` VARCHAR text column plus a `c{i}__num`
/// DOUBLE shadow — the same layout `plan_grid_load` builds. See the
/// module docs for the shadow deviations.
pub fn csv_import_mapped_sql(
    path: &str,
    table: &str,
    names: &[String],
    options: &CsvReadOptions,
) -> Result<String, CsvImportError> {
    validate_table(table)?;
    if names.is_empty() {
        return Err(CsvImportError::EmptyNameList);
    }
    for (i, name) in names.iter().enumerate() {
        if name.contains('\0') {
            return Err(CsvImportError::NulByteInName { index: i });
        }
    }
    let est = table
        .len()
        .saturating_add(path.len())
        .saturating_add(names.len().saturating_mul(96))
        .saturating_add(160);
    let mut sql = String::with_capacity(est);
    sql.push_str("CREATE OR REPLACE TABLE ");
    push_sql_identifier(&mut sql, table);
    sql.push_str(" AS SELECT ");
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            sql.push_str(", ");
        }
        sql.push_str("CAST(");
        push_sql_identifier(&mut sql, name);
        let _ = write!(sql, " AS VARCHAR) AS \"c{i}\", TRY_CAST(");
        push_sql_identifier(&mut sql, name);
        let _ = write!(sql, " AS DOUBLE) AS \"c{i}__num\"");
    }
    sql.push_str(" FROM ");
    push_read_csv_auto_sql(&mut sql, path, options, Some(names))?;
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
fn plan_err(err: CsvImportError) -> DuckDbError {
    DuckDbError::Failed(format!("csv import planning failed: {err}"))
}

/// Runs [`csv_import_sql`] (raw engine-schema import) and returns the
/// raw JSON result (the engine's `Count` row). The statement is a
/// single `CREATE OR REPLACE TABLE`, executable through the same query
/// path as `load_grid_batched`'s statements.
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn csv_import(
    path: &str,
    table: &str,
    options: &CsvReadOptions,
) -> Result<String, DuckDbError> {
    let sql = csv_import_sql(path, table, options).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn csv_import(
    path: &str,
    table: &str,
    options: &CsvReadOptions,
) -> Result<String, DuckDbError> {
    let sql = csv_import_sql(path, table, options).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`csv_import_mapped_sql`] (analytics-schema import) and
/// returns the raw JSON result (the engine's `Count` row).
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn csv_import_mapped(
    path: &str,
    table: &str,
    names: &[String],
    options: &CsvReadOptions,
) -> Result<String, DuckDbError> {
    let sql = csv_import_mapped_sql(path, table, names, options).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn csv_import_mapped(
    path: &str,
    table: &str,
    names: &[String],
    options: &CsvReadOptions,
) -> Result<String, DuckDbError> {
    let sql = csv_import_mapped_sql(path, table, names, options).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        vec!["k0".to_string(), "k1".to_string()]
    }

    // ----- exact generator shapes (CLI-validated, s16j/s16k.sql) -----

    #[test]
    fn raw_shapes_match_cli_validated_sql() {
        let default_options = CsvReadOptions::default();
        assert_eq!(
            csv_import_sql("/in.csv", "t", &default_options).unwrap(),
            "CREATE OR REPLACE TABLE \"t\" AS SELECT * FROM read_csv_auto('/in.csv')"
        );
        let full = CsvReadOptions {
            delimiter: Some(CsvDelimiter::Comma),
            header: CsvHeader::FirstRow,
            all_varchar: true,
            sample_size: Some(1000),
            maximum_line_size: Some(1_048_576),
        };
        assert_eq!(
            csv_import_sql("/in.csv", "t", &full).unwrap(),
            "CREATE OR REPLACE TABLE \"t\" AS SELECT * FROM read_csv_auto('/in.csv', delim=',', header=true, all_varchar=true, sample_size=1000, maximum_line_size=1048576)"
        );
        let tab_no_header = CsvReadOptions {
            delimiter: Some(CsvDelimiter::Tab),
            header: CsvHeader::None,
            ..Default::default()
        };
        assert_eq!(
            csv_import_sql("/in.tsv", "t", &tab_no_header).unwrap(),
            "CREATE OR REPLACE TABLE \"t\" AS SELECT * FROM read_csv_auto('/in.tsv', delim='\\t', header=false)"
        );
    }

    #[test]
    fn mapped_shapes_match_cli_validated_sql() {
        let ns = names();
        let default_options = CsvReadOptions::default();
        assert_eq!(
            csv_import_mapped_sql("/in.csv", "t", &ns, &default_options).unwrap(),
            "CREATE OR REPLACE TABLE \"t\" AS SELECT CAST(\"k0\" AS VARCHAR) AS \"c0\", TRY_CAST(\"k0\" AS DOUBLE) AS \"c0__num\", CAST(\"k1\" AS VARCHAR) AS \"c1\", TRY_CAST(\"k1\" AS DOUBLE) AS \"c1__num\" FROM read_csv_auto('/in.csv', names=['k0','k1'])"
        );
        // Full option order incl. names last (CLI-validated, s16k.sql)
        // with special-character names (single quotes doubled in the
        // names list, s16j.sql).
        let special = vec!["weird key".to_string(), "O'Brien".to_string()];
        let full = CsvReadOptions {
            delimiter: Some(CsvDelimiter::Comma),
            header: CsvHeader::FirstRow,
            all_varchar: false,
            sample_size: Some(1000),
            maximum_line_size: Some(1_048_576),
        };
        let sql = csv_import_mapped_sql("/in.csv", "t", &special, &full).unwrap();
        assert!(sql.contains("CAST(\"weird key\" AS VARCHAR) AS \"c0\""));
        assert!(sql.contains("CAST(\"O'Brien\" AS VARCHAR) AS \"c1\""));
        assert!(sql.ends_with(
            "delim=',', header=true, sample_size=1000, maximum_line_size=1048576, names=['weird key','O''Brien'])"
        ));
    }

    #[test]
    fn escaping_applies_to_paths_and_tables() {
        let options = CsvReadOptions::default();
        let sql = csv_import_sql("/O'Brien.csv", "my table", &options).unwrap();
        assert!(sql.contains("read_csv_auto('/O''Brien.csv')"));
        assert!(sql.contains("CREATE OR REPLACE TABLE \"my table\""));
    }

    // ----- validation -----

    #[test]
    fn invalid_inputs_are_rejected_fail_fast() {
        let options = CsvReadOptions::default();
        assert_eq!(
            csv_import_sql("", "t", &options),
            Err(CsvImportError::EmptyPath)
        );
        assert_eq!(
            csv_import_sql("/a\0b", "t", &options),
            Err(CsvImportError::NulByteInPath)
        );
        assert_eq!(
            csv_import_sql("/in.csv", "", &options),
            Err(CsvImportError::EmptyTableName)
        );
        assert_eq!(
            csv_import_sql("/in.csv", "t\0", &options),
            Err(CsvImportError::NulByteInTableName)
        );
        let bad_sample = CsvReadOptions {
            sample_size: Some(0),
            ..Default::default()
        };
        assert_eq!(
            csv_import_sql("/in.csv", "t", &bad_sample),
            Err(CsvImportError::InvalidSampleSize)
        );
        let bad_limit = CsvReadOptions {
            maximum_line_size: Some(0),
            ..Default::default()
        };
        assert_eq!(
            csv_import_sql("/in.csv", "t", &bad_limit),
            Err(CsvImportError::InvalidMaximumLineSize)
        );
        assert_eq!(
            csv_import_mapped_sql("/in.csv", "t", &[], &options),
            Err(CsvImportError::EmptyNameList)
        );
        let nul_name = vec!["ok".to_string(), "bad\0name".to_string()];
        assert_eq!(
            csv_import_mapped_sql("/in.csv", "t", &nul_name, &options),
            Err(CsvImportError::NulByteInName { index: 1 })
        );
    }

    #[test]
    fn header_settings_round_trip() {
        for header in [CsvHeader::Auto, CsvHeader::FirstRow, CsvHeader::None] {
            assert_eq!(CsvHeader::parse(header.as_str()), Some(header));
        }
        assert_eq!(CsvHeader::parse("true"), None);
        assert_eq!(CsvHeader::parse(""), None);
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
        let ns = names();
        let bad_names: Vec<String> = Vec::new();
        let options = CsvReadOptions::default();
        let full = CsvReadOptions {
            delimiter: Some(CsvDelimiter::Comma),
            header: CsvHeader::FirstRow,
            all_varchar: true,
            sample_size: Some(1000),
            maximum_line_size: Some(1_048_576),
        };

        // Valid requests report unavailable.
        let mut f = std::pin::pin!(csv_import("/in.csv", "t", &full));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(csv_import_mapped("/in.csv", "t", &ns, &options));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // Planning errors surface before the unavailable stub.
        let mut f = std::pin::pin!(csv_import_mapped("/in.csv", "t", &bad_names, &options));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("csv import planning failed"));
                assert!(message.contains("name list is empty"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
        let bad_limit = CsvReadOptions {
            maximum_line_size: Some(0),
            ..Default::default()
        };
        let mut f = std::pin::pin!(csv_import("/in.csv", "t", &bad_limit));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("maximum_line_size"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }
}
