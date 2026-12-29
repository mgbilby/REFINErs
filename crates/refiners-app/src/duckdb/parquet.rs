//! Parquet export/import SQL.
//!
//! Generates the DuckDB statements for writing the loaded grid table to
//! a Parquet file ([`parquet_export_sql`]) and loading a Parquet file
//! back into a table ([`parquet_read_sql`]), plus wasm32 executors that
//! run them through the existing query path.
//!
//! # Statements (validated against DuckDB CLI v1.4.3, the engine version
//! bundled in duckdb-wasm 1.32.0 — round-trip verified against the CLI)
//!
//! - Export: `COPY (SELECT * FROM "t") TO 'path' (FORMAT PARQUET)` —
//!   exports the full loaded schema: both the rendered-text `"c{i}"`
//!   VARCHAR columns and the `"c{i}__num"` DOUBLE shadow columns
//!   (`SELECT *`, since the generators only receive the table name; a
//!   column-selective variant can be added later).
//! - Import: `CREATE OR REPLACE TABLE "t" AS SELECT * FROM
//!   read_parquet('path')` — deliberately `CREATE OR REPLACE` (not the
//!   plain `CREATE TABLE` of the assignment sketch) so re-runs replace
//!   an existing table, consistent with `plan_grid_load`.
//!
//! # File access in the browser: the OPFS <-> VFS bridge
//!
//! In duckdb-wasm, `COPY TO` and `read_parquet` operate on **DuckDB's
//! virtual filesystem inside the Web Worker**, not on the host
//! filesystem, so the page cannot touch those files directly. The
//! implemented bridge (glue functions `exportFileToOpfs` /
//! `importFileFromOpfs`, Rust wrappers [`parquet_export_to_opfs`] /
//! [`parquet_import_from_opfs`]) works in two steps:
//!
//! - **Export**: SQL `COPY TO` writes into the worker VFS → the glue
//!   pulls the bytes out with `db.copyFileToBuffer` → writes them to
//!   OPFS (`navigator.storage.getDirectory()`), in [`OPFS_PARQUET_DIR`].
//! - **Import**: the glue reads the OPFS file into a `Uint8Array` →
//!   pushes it into the VFS with `db.registerFileBuffer` → SQL
//!   `read_parquet` reads it. A missing OPFS file rejects before any
//!   SQL runs.
//!
//! VFS copies are dropped after each transfer (best-effort). Not
//! currently implemented: user-picked files via the File System
//! Access API / upload download flows, and mounting OPFS directly as
//! DuckDB's filesystem so SQL paths could address OPFS natively.
//!
//! # Reserved API status (no caller yet)
//!
//! [`parquet_export_to_opfs`] / [`parquet_import_from_opfs`] currently
//! have **no callers** outside this module's tests. Project persistence
//! does not use Parquet — projects persist as canonical JSON
//! (`grid_json`) or as a native `.duckdb` file (`persistence.rs`,
//! native `opfs://` with a `registerFileBuffer` VFS fallback) — and
//! the export panel uses the `_download` executors (browser downloads
//! via `exportFileBytes`), not OPFS. The import side is additionally
//! superseded by the generic [`super::register_opfs_file`] +
//! [`parquet_read_sql`] composition (the bridge `vfs.rs` generalizes).
//! The wrappers are kept as reserved API: they are the only
//! OPFS-durable Parquet write path (the `_download` executors produce
//! browser downloads, not OPFS files), fully implemented and
//! host-tested, and available for a future "save export to OPFS /
//! re-open later" flow.
//!
//! Parquet support itself is compiled into the vendored engine: the
//! duckdb-wasm 1.32.0 wasm binary contains the Parquet read/write code
//! (`read_parquet`, `parquet_scan`, `WriteParquetRelation` symbols —
//! verified via `strings` on `duckdb-eh.wasm`). Whether extension
//! autoloading behaves identically in the worker build should be
//! verified in-browser.
//!
//! # Security
//!
//! - The path is a **string literal** escaped with
//!   [`super::escape_literal`] (standard-conforming: single quotes
//!   doubled, backslashes ordinary — verified against the bundled
//!   engine), so a path can never break out of the literal.
//! - NUL bytes and empty paths/tables are rejected fail-fast with
//!   [`ParquetError`], mirroring `plan_grid_load`'s NUL rejection
//!   (DuckDB's parser cannot accept NUL bytes in literals).
//! - The table name goes through `escape_identifier` (double-quoted,
//!   internal quotes doubled).
//! - As everywhere in this module, statements reach the engine only
//!   from application code; `validate_query` provides defense in depth.
//!
//! # Deviations from the assignment sketch
//!
//! - The generators return `Result<String, ParquetError>` rather than
//!   bare `String`: fail-fast validation (NUL/empty) needs an error
//!   channel, same pattern as `LoadError` in `plan_grid_load`.
//! - Executor errors map [`ParquetError`] into
//!   [`DuckDbError::Failed`] because `mod.rs` may not be edited in this
//!   slice to add a dedicated `DuckDbError` variant.
//!
//! # Wiring
//!
//! Done in `mod.rs`: `mod parquet;` plus the `pub use parquet::{…}`
//! re-export list (generators, OPFS helpers, executors, error type).
//!
//! No new dependencies; `serde_json` is not needed in this file.

use std::fmt;

use refiners_export::sql_exporter::escape_identifier;

use super::DuckDbError;
#[cfg(target_arch = "wasm32")]
use super::{bindings, validate_query};

/// Why a Parquet statement could not be planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParquetError {
    /// The table name is empty (not a valid quoted identifier).
    EmptyTableName,
    /// The path is empty.
    EmptyPath,
    /// The path contains a NUL byte, which DuckDB's SQL parser cannot
    /// accept in a literal (verified against the bundled engine).
    NulByteInPath,
    /// The OPFS filename is empty.
    EmptyFilename,
    /// The OPFS filename contains a NUL byte (it ends up inside a SQL
    /// literal via the VFS path).
    NulByteInFilename,
    /// The OPFS filename is invalid: contains a path separator ('/' or
    /// '\\') or exceeds [`MAX_FILENAME_BYTES`]. OPFS file names are
    /// single path segments, and the name is embedded in the DuckDB VFS
    /// path, which is embedded in a SQL literal.
    InvalidFilename,
}

impl fmt::Display for ParquetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParquetError::EmptyTableName => write!(f, "table name is empty"),
            ParquetError::EmptyPath => write!(f, "path is empty"),
            ParquetError::NulByteInPath => write!(
                f,
                "path contains a NUL byte, which SQL literals cannot represent"
            ),
            ParquetError::EmptyFilename => write!(f, "filename is empty"),
            ParquetError::NulByteInFilename => write!(
                f,
                "filename contains a NUL byte, which SQL literals cannot represent"
            ),
            ParquetError::InvalidFilename => write!(
                f,
                "filename is invalid (must be 1-{MAX_FILENAME_BYTES} bytes without '/' or '\\')"
            ),
        }
    }
}

impl std::error::Error for ParquetError {}

fn validate(table: &str, path: &str) -> Result<(), ParquetError> {
    if table.is_empty() {
        return Err(ParquetError::EmptyTableName);
    }
    if path.is_empty() {
        return Err(ParquetError::EmptyPath);
    }
    if path.contains('\0') {
        return Err(ParquetError::NulByteInPath);
    }
    Ok(())
}

/// `COPY (SELECT * FROM "table") TO 'path' (FORMAT PARQUET)` — exports
/// the loaded grid table (rendered-text columns and number shadow
/// columns) to a Parquet file in DuckDB's filesystem. See the module
/// docs for the browser file-access integration path.
pub fn parquet_export_sql(table: &str, path: &str) -> Result<String, ParquetError> {
    validate(table, path)?;
    let table_sql = escape_identifier(table);
    let path_sql = super::escape_literal(path);
    Ok(format!(
        "COPY (SELECT * FROM {table_sql}) TO {path_sql} (FORMAT PARQUET)"
    ))
}

/// `CREATE OR REPLACE TABLE "table" AS SELECT * FROM read_parquet('path')`
/// — loads a Parquet file from DuckDB's filesystem into a table,
/// replacing any existing table of that name.
pub fn parquet_read_sql(path: &str, table: &str) -> Result<String, ParquetError> {
    validate(table, path)?;
    let table_sql = escape_identifier(table);
    let path_sql = super::escape_literal(path);
    Ok(format!(
        "CREATE OR REPLACE TABLE {table_sql} AS SELECT * FROM read_parquet({path_sql})"
    ))
}

// ----- OPFS file bridge (Task: parquet file I/O) -----

/// OPFS directory (under the origin's OPFS root) used for Parquet
/// exchange files.
pub const OPFS_PARQUET_DIR: &str = "refine-parquet";

/// Maximum OPFS filename length in bytes.
pub const MAX_FILENAME_BYTES: usize = 255;

/// Validates an OPFS filename: non-empty, no NUL bytes, no path
/// separators (OPFS file names are single path segments), within
/// [`MAX_FILENAME_BYTES`].
pub fn validate_filename(filename: &str) -> Result<(), ParquetError> {
    if filename.is_empty() {
        return Err(ParquetError::EmptyFilename);
    }
    if filename.contains('\0') {
        return Err(ParquetError::NulByteInFilename);
    }
    if filename.contains('/') || filename.contains('\\') || filename.len() > MAX_FILENAME_BYTES {
        return Err(ParquetError::InvalidFilename);
    }
    Ok(())
}

/// Constructs the DuckDB worker-VFS path for an OPFS filename:
/// `/<filename>` (single segment at the VFS root). The path is embedded
/// in COPY TO / read_parquet SQL literals by [`parquet_export_sql`] /
/// [`parquet_read_sql`].
pub fn duckdb_vfs_path(filename: &str) -> Result<String, ParquetError> {
    validate_filename(filename)?;
    Ok(format!("/{filename}"))
}

/// The OPFS file name for a Parquet exchange file: the validated
/// filename itself, inside [`OPFS_PARQUET_DIR`].
pub fn opfs_file_name(filename: &str) -> Result<String, ParquetError> {
    validate_filename(filename)?;
    Ok(filename.to_string())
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

/// Maps a planning error into the module's error type (see the module
/// docs: `mod.rs` may not be edited to add a dedicated variant).
fn plan_err(err: ParquetError) -> DuckDbError {
    DuckDbError::Failed(format!("parquet statement planning failed: {err}"))
}

/// Runs [`parquet_export_sql`] and returns the raw JSON result.
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn parquet_export_json(table: &str, path: &str) -> Result<String, DuckDbError> {
    let sql = parquet_export_sql(table, path).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn parquet_export_json(table: &str, path: &str) -> Result<String, DuckDbError> {
    let sql = parquet_export_sql(table, path).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`parquet_read_sql`] and returns the raw JSON result.
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn parquet_read_json(path: &str, table: &str) -> Result<String, DuckDbError> {
    let sql = parquet_read_sql(path, table).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn parquet_read_json(path: &str, table: &str) -> Result<String, DuckDbError> {
    let sql = parquet_read_sql(path, table).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Whether OPFS is available (wasm32: queried from the glue; host: false).
#[cfg(target_arch = "wasm32")]
pub fn opfs_available() -> bool {
    bindings::opfs_available()
}

/// Host stub: OPFS does not exist off-browser.
#[cfg(not(target_arch = "wasm32"))]
pub fn opfs_available() -> bool {
    false
}

/// Exports a loaded table to Parquet and stores the file in OPFS:
/// runs [`parquet_export_sql`] against a VFS path, copies the result
/// out of the worker's virtual filesystem into
/// [`OPFS_PARQUET_DIR`]/`filename` via the glue, then drops the VFS
/// copy (best-effort). Returns the byte length written to OPFS.
///
/// **Reserved API — no caller yet** (see the module docs): kept as the
/// only OPFS-durable Parquet write path for a future "save export to
/// OPFS" flow; removal is a main-session decision.
///
/// The OPFS <-> VFS bridge pattern: DuckDB-WASM's engine lives in a
/// Web Worker with its own virtual filesystem, so files cannot be
/// read/written directly by the page. Export = SQL writes to the VFS,
/// then `copyFileToBuffer` pulls the bytes out and the glue writes
/// them to OPFS. Import = the glue reads OPFS bytes and
/// `registerFileBuffer` pushes them into the VFS, then SQL reads them.
///
/// Host targets: validates the filename and plans/validates the SQL,
/// then reports [`DuckDbError::Unavailable`] (planning errors surface
/// first).
#[cfg(target_arch = "wasm32")]
pub async fn parquet_export_to_opfs(table: &str, filename: &str) -> Result<usize, DuckDbError> {
    let vfs_path = duckdb_vfs_path(filename).map_err(plan_err)?;
    let opfs_name = opfs_file_name(filename).map_err(plan_err)?;
    let sql = parquet_export_sql(table, &vfs_path).map_err(plan_err)?;
    run_sql(&sql).await?;
    let bytes = bindings::export_file_to_opfs(&vfs_path, OPFS_PARQUET_DIR, &opfs_name)
        .await
        .map_err(DuckDbError::Failed)?;
    // Best-effort cleanup: the OPFS file is the durable copy.
    let _ = bindings::drop_file(&vfs_path).await;
    Ok(bytes)
}

/// Host stub: validates and plans, then reports unavailable.
/// Reserved API — no caller yet (see the module docs).
#[cfg(not(target_arch = "wasm32"))]
pub async fn parquet_export_to_opfs(table: &str, filename: &str) -> Result<usize, DuckDbError> {
    let vfs_path = duckdb_vfs_path(filename).map_err(plan_err)?;
    let _ = opfs_file_name(filename).map_err(plan_err)?;
    let sql = parquet_export_sql(table, &vfs_path).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Imports a Parquet file from OPFS into a DuckDB table: copies
/// [`OPFS_PARQUET_DIR`]/`filename` from OPFS into the worker VFS via the
/// glue (a missing OPFS file fails here, before any SQL runs), runs
/// [`parquet_read_sql`], then drops the VFS copy (best-effort). Returns
/// the byte length read from OPFS.
///
/// **Reserved API — no caller yet** (see the module docs): the import
/// side is superseded by the generic [`super::register_opfs_file`] +
/// [`parquet_read_sql`] composition; kept for API symmetry with
/// [`parquet_export_to_opfs`]. Removal is a main-session decision.
///
/// Host targets: validates the filename and plans/validates the SQL,
/// then reports [`DuckDbError::Unavailable`] (planning errors surface
/// first).
#[cfg(target_arch = "wasm32")]
pub async fn parquet_import_from_opfs(filename: &str, table: &str) -> Result<usize, DuckDbError> {
    let vfs_path = duckdb_vfs_path(filename).map_err(plan_err)?;
    let opfs_name = opfs_file_name(filename).map_err(plan_err)?;
    let bytes = bindings::import_file_from_opfs(OPFS_PARQUET_DIR, &opfs_name, &vfs_path)
        .await
        .map_err(DuckDbError::Failed)?;
    let sql = parquet_read_sql(&vfs_path, table).map_err(plan_err)?;
    run_sql(&sql).await?;
    let _ = bindings::drop_file(&vfs_path).await;
    Ok(bytes)
}

/// Host stub: validates and plans, then reports unavailable.
/// Reserved API — no caller yet (see the module docs).
#[cfg(not(target_arch = "wasm32"))]
pub async fn parquet_import_from_opfs(filename: &str, table: &str) -> Result<usize, DuckDbError> {
    let vfs_path = duckdb_vfs_path(filename).map_err(plan_err)?;
    let _ = opfs_file_name(filename).map_err(plan_err)?;
    let sql = parquet_read_sql(&vfs_path, table).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_sql_matches_cli_validated_shape() {
        // Shape executed against DuckDB CLI v1.4.3, including a
        // successful write + read round-trip.
        assert_eq!(
            parquet_export_sql("refine_grid", "/tmp/out.parquet").unwrap(),
            "COPY (SELECT * FROM \"refine_grid\") TO '/tmp/out.parquet' (FORMAT PARQUET)"
        );
    }

    #[test]
    fn read_sql_matches_cli_validated_shape() {
        assert_eq!(
            parquet_read_sql("/tmp/in.parquet", "t").unwrap(),
            "CREATE OR REPLACE TABLE \"t\" AS SELECT * FROM read_parquet('/tmp/in.parquet')"
        );
    }

    #[test]
    fn paths_and_tables_are_escaped() {
        // Quote in path: doubled (CLI-validated: wrote O'Brien.parquet
        // and read it back).
        assert_eq!(
            parquet_export_sql("t", "/tmp/O'Brien.parquet").unwrap(),
            "COPY (SELECT * FROM \"t\") TO '/tmp/O''Brien.parquet' (FORMAT PARQUET)"
        );
        assert_eq!(
            parquet_read_sql("/tmp/O'Brien.parquet", "t").unwrap(),
            "CREATE OR REPLACE TABLE \"t\" AS SELECT * FROM read_parquet('/tmp/O''Brien.parquet')"
        );
        // Backslashes stay single (standard-conforming literals).
        assert_eq!(
            parquet_export_sql("t", "C:\\tmp\\out.parquet").unwrap(),
            "COPY (SELECT * FROM \"t\") TO 'C:\\tmp\\out.parquet' (FORMAT PARQUET)"
        );
        // Quote in table name: doubled identifier (CLI-validated).
        assert_eq!(
            parquet_read_sql("/tmp/in.parquet", "my\"table").unwrap(),
            "CREATE OR REPLACE TABLE \"my\"\"table\" AS SELECT * FROM read_parquet('/tmp/in.parquet')"
        );
    }

    #[test]
    fn planning_rejects_empty_and_nul_inputs() {
        assert_eq!(
            parquet_export_sql("", "/tmp/x.parquet"),
            Err(ParquetError::EmptyTableName)
        );
        assert_eq!(
            parquet_export_sql("t", ""),
            Err(ParquetError::EmptyPath)
        );
        assert_eq!(
            parquet_export_sql("t", "bad\0path.parquet"),
            Err(ParquetError::NulByteInPath)
        );
        assert_eq!(
            parquet_read_sql("bad\0path.parquet", "t"),
            Err(ParquetError::NulByteInPath)
        );
        assert_eq!(
            parquet_read_sql("/tmp/x.parquet", ""),
            Err(ParquetError::EmptyTableName)
        );
    }

    #[test]
    fn error_display_is_human_readable() {
        assert_eq!(ParquetError::EmptyTableName.to_string(), "table name is empty");
        assert_eq!(ParquetError::EmptyPath.to_string(), "path is empty");
        assert!(ParquetError::NulByteInPath
            .to_string()
            .contains("NUL byte"));
    }

    #[test]
    fn generated_sql_passes_the_query_validator() {
        for sql in [
            parquet_export_sql("refine_grid", "/tmp/out.parquet").unwrap(),
            parquet_read_sql("/tmp/in.parquet", "t").unwrap(),
            // Tricky paths must not confuse the stacked-statement heuristic.
            parquet_export_sql("t", "a'; DROP TABLE x; --.parquet").unwrap(),
            parquet_export_sql("t", "line\nbreak.parquet").unwrap(),
            parquet_read_sql("q\"uote.parquet", "my\"table").unwrap(),
        ] {
            assert!(
                super::super::validate_query(&sql).is_ok(),
                "SQL failed validation: {sql}"
            );
            assert!(!super::super::has_stacked_statements(&sql));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    // host stubs validate then report unavailable
    #[test]
    fn host_stubs_vld_then_report_unavailable() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let mut f = std::pin::pin!(parquet_export_json("t", "/tmp/out.parquet"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(parquet_read_json("/tmp/in.parquet", "t"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        // Planning errors surface before the unavailable stub.
        let mut f = std::pin::pin!(parquet_export_json("t", "bad\0path.parquet"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("parquet statement planning failed"));
                assert!(message.contains("NUL byte"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
        let mut f = std::pin::pin!(parquet_read_json("", "t"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("path is empty"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }

    // ----- OPFS file bridge (host-testable parts) -----

    #[test]
    fn filename_validation_rules() {
        assert_eq!(validate_filename(""), Err(ParquetError::EmptyFilename));
        assert_eq!(
            validate_filename("bad\0name.parquet"),
            Err(ParquetError::NulByteInFilename)
        );
        assert_eq!(
            validate_filename("dir/file.parquet"),
            Err(ParquetError::InvalidFilename)
        );
        assert_eq!(
            validate_filename("dir\\file.parquet"),
            Err(ParquetError::InvalidFilename)
        );
        let too_long = "x".repeat(MAX_FILENAME_BYTES + 1);
        assert_eq!(
            validate_filename(&too_long),
            Err(ParquetError::InvalidFilename)
        );
        // Valid names, including unicode and spaces.
        assert!(validate_filename("out.parquet").is_ok());
        assert!(validate_filename("daten ☃ 2026.parquet").is_ok());
        let at_cap = "x".repeat(MAX_FILENAME_BYTES);
        assert!(validate_filename(&at_cap).is_ok());
    }

    #[test]
    fn vfs_path_and_opfs_name_construction() {
        assert_eq!(OPFS_PARQUET_DIR, "refine-parquet");
        assert_eq!(duckdb_vfs_path("out.parquet").unwrap(), "/out.parquet");
        assert_eq!(opfs_file_name("out.parquet").unwrap(), "out.parquet");
        // Validation errors propagate from both constructors.
        assert_eq!(
            duckdb_vfs_path("a/b.parquet"),
            Err(ParquetError::InvalidFilename)
        );
        assert_eq!(opfs_file_name(""), Err(ParquetError::EmptyFilename));
        // The VFS path embeds the filename in a SQL literal via
        // parquet_export_sql — escaping still applies.
        let sql = parquet_export_sql("t", &duckdb_vfs_path("O'Brien.parquet").unwrap()).unwrap();
        assert_eq!(
            sql,
            "COPY (SELECT * FROM \"t\") TO '/O''Brien.parquet' (FORMAT PARQUET)"
        );
    }

    #[test]
    fn opfs_error_display_is_human_readable() {
        assert_eq!(ParquetError::EmptyFilename.to_string(), "filename is empty");
        assert!(ParquetError::NulByteInFilename
            .to_string()
            .contains("NUL byte"));
        assert!(ParquetError::InvalidFilename.to_string().contains("invalid"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    // host opfs stubs validate then report unavailable
    #[test]
    fn host_opfs_stubs_vld_then_report() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        assert!(!opfs_available());

        let mut f = std::pin::pin!(parquet_export_to_opfs("t", "out.parquet"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(parquet_import_from_opfs("in.parquet", "t"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        // Filename planning errors surface before the unavailable stub.
        let mut f = std::pin::pin!(parquet_export_to_opfs("t", "bad\0name.parquet"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("NUL byte"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
        let mut f = std::pin::pin!(parquet_import_from_opfs("dir/file.parquet", "t"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("invalid"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }
}
