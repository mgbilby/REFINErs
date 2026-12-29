//! Compressed CSV/TSV export through DuckDB `COPY TO` (upstream issue
//! #985).
//!
//! `refiners-export`'s [`csv_exporter`](refiners_export::csv_exporter) stays
//! the canonical, pure-Rust, uncompressed export path. This module is
//! the optional DuckDB accelerator: the grid is already loaded as a
//! table (see [`super::plan_grid_load`]), so `COPY (SELECT ...) TO`
//! writes the file directly from the engine — no Rust-side render pass
//! — and the engine's own codecs apply compression.
//!
//! # Codecs (verified against the vendored build)
//!
//! - **gzip** — core engine functionality; CLI-validated.
//! - **zstd** — CLI-validated, and statically linked into the vendored
//!   wasm binaries (zstd 1.5.6; the binaries contain the mangled
//!   `duckdb::ZSTDFun::*` symbols). The CLI used for validation is
//!   engine **v1.4.3**, and the vendored `duckdb-eh.wasm` /
//!   `duckdb-coi.wasm` binaries carry the same `v1.4.3` engine version
//!   string, so CLI validation transfers to the browser build. Final
//!   in-browser confirmation is scheduled for the Track B benchmarking
//!   milestone (no browser is available in the development
//!   environment).
//!
//! # The `DELIMITER '\t'` quirk (CLI-validated, scripts s10a/s10e.sql)
//!
//! Plain DuckDB string literals do **not** interpret backslash escapes
//! (`length('\t')` is 2), but the `COPY ... DELIMITER` option parser
//! **does**: `DELIMITER '\t'` (backslash-t in the SQL text) produces
//! real tab (0x09) separators. The TSV generator therefore emits the
//! two-character escape `\t` inside the literal, which also passes
//! through [`super::escape_literal`] untouched (it only doubles single
//! quotes). Both facts are pinned by the CLI scripts and by the inline
//! tests below.
//!
//! # Whitelist discipline
//!
//! Delimiter and compression are closed enums ([`CsvDelimiter`],
//! [`CsvCompression`]) — never raw strings — so the generated statement
//! shape is fixed and auditable, matching the module's
//! module-generated-SQL-only rule. Table/column/path values go through
//! [`escape_identifier`] / [`super::escape_literal`]; NUL bytes are
//! rejected fail-fast.
//!
//! # Download bridge
//!
//! `COPY TO` writes into the DuckDB worker's virtual filesystem. For a
//! browser download the bytes are pulled out with the glue's
//! `exportFileBytes` (a `Uint8Array` crosses the wasm-bindgen boundary
//! directly — no base64, no OPFS), then dropped from the VFS
//! (best-effort). Turning the bytes into an actual download (Blob +
//! anchor click) is app-side wiring; this
//! module returns [`CsvDownload`] with the file name and MIME type the
//! panel needs.
//!
//! Host targets: every executor validates and plans (all pure and
//! unit-tested), then reports [`DuckDbError::Unavailable`].

use std::fmt;

use refiners_core::Grid;
use refiners_export::sql_exporter::escape_identifier;

use super::{text_column, DuckDbError};
#[cfg(target_arch = "wasm32")]
use super::{bindings, validate_query};

/// Why a CSV/TSV export statement could not be planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CsvExportError {
    /// The table name is empty.
    EmptyTableName,
    /// The table name contains a NUL byte (it ends up inside a quoted
    /// identifier).
    NulByteInTableName,
    /// The path is empty.
    EmptyPath,
    /// The path contains a NUL byte (it ends up inside a SQL literal).
    NulByteInPath,
    /// No columns were given — `SELECT` with an empty list is invalid.
    EmptyColumnList,
    /// A column name contains a NUL byte (it ends up inside a quoted
    /// identifier used as the header alias).
    NulByteInColumnName {
        /// Index of the offending column name.
        index: usize,
    },
    /// The download base name is invalid (empty, NUL byte, path
    /// separator, or over-long — see [`super::validate_filename`]).
    InvalidBaseName,
}

impl fmt::Display for CsvExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CsvExportError::EmptyTableName => write!(f, "table name is empty"),
            CsvExportError::NulByteInTableName => write!(
                f,
                "table name contains a NUL byte, which quoted identifiers cannot represent"
            ),
            CsvExportError::EmptyPath => write!(f, "path is empty"),
            CsvExportError::NulByteInPath => write!(
                f,
                "path contains a NUL byte, which SQL literals cannot represent"
            ),
            CsvExportError::EmptyColumnList => write!(f, "column list is empty"),
            CsvExportError::NulByteInColumnName { index } => write!(
                f,
                "column name {index} contains a NUL byte, which quoted identifiers cannot represent"
            ),
            CsvExportError::InvalidBaseName => write!(
                f,
                "download base name is invalid (must be 1-{} bytes without '/' or '\\' or NUL)",
                super::MAX_FILENAME_BYTES
            ),
        }
    }
}

impl std::error::Error for CsvExportError {}

/// The compression codec applied by the engine's `COPY TO`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsvCompression {
    /// No compression (the `COMPRESSION` option is omitted).
    None,
    /// gzip (`.gz`).
    Gzip,
    /// zstd (`.zst`).
    Zstd,
}

impl CsvCompression {
    /// The settings representation (round-trips
    /// [`CsvCompression::parse`]).
    pub fn as_str(&self) -> &'static str {
        match self {
            CsvCompression::None => "none",
            CsvCompression::Gzip => "gzip",
            CsvCompression::Zstd => "zstd",
        }
    }

    /// Parses the settings representation.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "none" => Some(CsvCompression::None),
            "gzip" => Some(CsvCompression::Gzip),
            "zstd" => Some(CsvCompression::Zstd),
            _ => None,
        }
    }

    /// The `COPY TO` option value, or `None` to omit the option
    /// entirely (the engine default is uncompressed). Emitted as a bare
    /// identifier — CLI-validated in both identifier and string-literal
    /// form (s10a.sql). Shared with `json_export.rs`.
    pub(crate) fn as_sql_option(&self) -> Option<&'static str> {
        match self {
            CsvCompression::None => None,
            CsvCompression::Gzip => Some("gzip"),
            CsvCompression::Zstd => Some("zstd"),
        }
    }

    /// The file-name suffix appended after the format extension
    /// (`""`, `".gz"`, `".zst"`). Shared with `json_export.rs`.
    pub(crate) fn file_suffix(&self) -> &'static str {
        match self {
            CsvCompression::None => "",
            CsvCompression::Gzip => ".gz",
            CsvCompression::Zstd => ".zst",
        }
    }
}

/// The column delimiter: comma (CSV) or tab (TSV).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsvDelimiter {
    /// Comma — `.csv`.
    Comma,
    /// Tab — `.tsv`.
    Tab,
}

impl CsvDelimiter {
    /// The settings representation (round-trips
    /// [`CsvDelimiter::parse`]).
    pub fn as_str(&self) -> &'static str {
        match self {
            CsvDelimiter::Comma => "csv",
            CsvDelimiter::Tab => "tsv",
        }
    }

    /// Parses the settings representation.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "csv" => Some(CsvDelimiter::Comma),
            "tsv" => Some(CsvDelimiter::Tab),
            _ => None,
        }
    }

    /// The `DELIMITER` option literal. The tab form is the two-character
    /// escape `\t` inside the quotes — see the module docs for the
    /// CLI-validated quirk that makes the engine emit real tabs. Also
    /// used by `sample.rs` for `read_csv`'s `delim` option (same
    /// option-parser unescape behavior, CLI-validated in s11e.sql).
    pub(crate) fn as_sql_literal(&self) -> &'static str {
        match self {
            CsvDelimiter::Comma => "','",
            CsvDelimiter::Tab => "'\\t'",
        }
    }

    /// The format file extension (`.csv` / `.tsv`).
    fn file_extension(&self) -> &'static str {
        match self {
            CsvDelimiter::Comma => ".csv",
            CsvDelimiter::Tab => ".tsv",
        }
    }
}

/// The MIME type for a download: the compression codec wins when
/// present (the payload is a compressed stream), otherwise the
/// delimiter decides between the two text types.
pub fn csv_mime_type(delimiter: CsvDelimiter, compression: CsvCompression) -> &'static str {
    match compression {
        CsvCompression::None => match delimiter {
            CsvDelimiter::Comma => "text/csv",
            CsvDelimiter::Tab => "text/tab-separated-values",
        },
        CsvCompression::Gzip => "application/gzip",
        CsvCompression::Zstd => "application/zstd",
    }
}

/// Builds the download file name from a base name:
/// `base` + format extension + compression suffix, e.g. `export.tsv.gz`.
/// The base name is validated with [`super::validate_filename`]
/// (single path segment, no NUL, within the byte cap).
pub fn csv_download_file_name(
    base: &str,
    delimiter: CsvDelimiter,
    compression: CsvCompression,
) -> Result<String, CsvExportError> {
    super::validate_filename(base).map_err(|_| CsvExportError::InvalidBaseName)?;
    Ok(format!(
        "{base}{}{}",
        delimiter.file_extension(),
        compression.file_suffix()
    ))
}

/// Validates the table name and path shared by every export format
/// (empty / NUL-byte fail-fast, in this order). Pure; host-tested via
/// the format generators' tests.
pub(crate) fn validate_table_and_path(table: &str, path: &str) -> Result<(), CsvExportError> {
    if table.is_empty() {
        return Err(CsvExportError::EmptyTableName);
    }
    if table.contains('\0') {
        return Err(CsvExportError::NulByteInTableName);
    }
    if path.is_empty() {
        return Err(CsvExportError::EmptyPath);
    }
    if path.contains('\0') {
        return Err(CsvExportError::NulByteInPath);
    }
    Ok(())
}

/// Builds the export SELECT list — `"c0" AS "Name", "c1" AS "City", …`
/// over the grid's text columns under their real column names (the
/// `__num` shadow columns are internal and never exported). Shared by
/// every export format generator. Pure; host-tested via the format
/// generators' tests.
pub(crate) fn select_list_sql(column_names: &[String]) -> Result<String, CsvExportError> {
    if column_names.is_empty() {
        return Err(CsvExportError::EmptyColumnList);
    }
    let mut select = String::new();
    for (i, name) in column_names.iter().enumerate() {
        if name.contains('\0') {
            return Err(CsvExportError::NulByteInColumnName { index: i });
        }
        if i > 0 {
            select.push_str(", ");
        }
        select.push_str(&text_column(i));
        select.push_str(" AS ");
        select.push_str(&escape_identifier(name));
    }
    Ok(select)
}

/// The SQL for a compressed CSV/TSV export:
///
/// ```text
/// COPY (SELECT "c0" AS "Name", "c1" AS "City" FROM "t") TO 'path'
///   (FORMAT CSV, HEADER, DELIMITER ',', COMPRESSION gzip)
/// ```
///
/// The SELECT renders the grid's text columns (`c{i}`) under their real
/// column names as header aliases (the `__num` shadow columns are
/// internal and never exported). `HEADER` emits the alias row. The
/// shape is CLI-validated against the bundled engine (s10a.sql,
/// s10e.sql); the inline tests pin the exact string.
pub fn csv_export_sql(
    table: &str,
    path: &str,
    column_names: &[String],
    delimiter: CsvDelimiter,
    compression: CsvCompression,
) -> Result<String, CsvExportError> {
    csv_export_sql_impl(table, path, column_names, delimiter, compression, false)
}

/// Ordered variant used by browser downloads. DuckDB's implicit `rowid`
/// increases in insertion order, and the export loader inserts rows in
/// grid/view order, so this preserves filtered and sorted display order.
pub fn csv_export_sql_ordered(
    table: &str,
    path: &str,
    column_names: &[String],
    delimiter: CsvDelimiter,
    compression: CsvCompression,
) -> Result<String, CsvExportError> {
    csv_export_sql_impl(table, path, column_names, delimiter, compression, true)
}

fn csv_export_sql_impl(
    table: &str,
    path: &str,
    column_names: &[String],
    delimiter: CsvDelimiter,
    compression: CsvCompression,
    ordered: bool,
) -> Result<String, CsvExportError> {
    validate_table_and_path(table, path)?;
    let select = select_list_sql(column_names)?;
    let table_sql = escape_identifier(table);
    let order = if ordered { " ORDER BY rowid" } else { "" };
    let mut sql = String::with_capacity(
        select.len() + table_sql.len() + path.len() + order.len() + 96,
    );
    sql.push_str("COPY (SELECT ");
    sql.push_str(&select);
    sql.push_str(" FROM ");
    sql.push_str(&table_sql);
    sql.push_str(order);
    sql.push_str(") TO ");
    super::write_escaped_literal(&mut sql, path);
    sql.push_str(" (FORMAT CSV, HEADER, DELIMITER ");
    sql.push_str(delimiter.as_sql_literal());
    if let Some(codec) = compression.as_sql_option() {
        sql.push_str(", COMPRESSION ");
        sql.push_str(codec);
    }
    sql.push(')');
    Ok(sql)
}

/// A finished download export: the file bytes plus the metadata the
/// export panel needs to offer the download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvDownload {
    /// The full file name (format extension + compression suffix
    /// already applied).
    pub file_name: String,
    /// The MIME type for the download.
    pub mime_type: &'static str,
    /// The file bytes (compressed when a codec was selected).
    pub bytes: Vec<u8>,
}

/// Neutral alias for [`CsvCompression`]: the codec enum is shared by
/// every DuckDB export format (`csv_export.rs`, `json_export.rs`). The
/// CSV-specific original name remains the canonical definition; this
/// alias is the shared interface.
pub use CsvCompression as ExportCompression;

/// Neutral alias for [`CsvExportError`]: the planning-error variants
/// (table/path/column/base-name validation) are format-agnostic and
/// shared by every DuckDB export format.
pub use CsvExportError as ExportError;

/// Neutral alias for [`CsvDownload`]: the download result (file name,
/// MIME type, bytes) is format-agnostic and shared by every DuckDB
/// export format.
pub use CsvDownload as ExportDownload;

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
/// `parquet.rs`: no dedicated `DuckDbError` variant).
fn plan_err(err: CsvExportError) -> DuckDbError {
    DuckDbError::Failed(format!("csv export planning failed: {err}"))
}

/// Runs [`csv_export_sql`] against a caller-provided VFS path and
/// returns the raw JSON result (the engine's `Count` row).
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn csv_export_json(
    table: &str,
    path: &str,
    column_names: &[String],
    delimiter: CsvDelimiter,
    compression: CsvCompression,
) -> Result<String, DuckDbError> {
    let sql = csv_export_sql(table, path, column_names, delimiter, compression).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn csv_export_json(
    table: &str,
    path: &str,
    column_names: &[String],
    delimiter: CsvDelimiter,
    compression: CsvCompression,
) -> Result<String, DuckDbError> {
    let sql = csv_export_sql(table, path, column_names, delimiter, compression).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Exports the loaded table as a (optionally compressed) CSV/TSV
/// download: builds the file name with [`csv_download_file_name`], runs
/// [`csv_export_sql`] against the worker-VFS path, pulls the bytes out
/// with the glue's `exportFileBytes`, then drops the VFS copy
/// (best-effort).
///
/// Freshness: like every executor in this module, the caller must have
/// loaded the current grid first (see [`super::ensure_grid_loaded`] or
/// [`super::load_grid_batched`]) — this function does not reload.
///
/// Host targets: validates the base name, plans and validates the SQL,
/// then reports [`DuckDbError::Unavailable`] (planning errors surface
/// first).
#[cfg(target_arch = "wasm32")]
pub async fn csv_export_download(
    table: &str,
    base_name: &str,
    column_names: &[String],
    delimiter: CsvDelimiter,
    compression: CsvCompression,
) -> Result<CsvDownload, DuckDbError> {
    let file_name = csv_download_file_name(base_name, delimiter, compression).map_err(plan_err)?;
    let vfs_path = super::duckdb_vfs_path(&file_name).map_err(|_| {
        plan_err(CsvExportError::InvalidBaseName)
    })?;
    let sql = csv_export_sql_ordered(table, &vfs_path, column_names, delimiter, compression)
        .map_err(plan_err)?;
    run_sql(&sql).await?;
    let bytes = bindings::export_file_bytes(&vfs_path)
        .await
        .map_err(DuckDbError::Failed)?;
    // Best-effort cleanup: the returned bytes are the durable copy.
    let _ = bindings::drop_file(&vfs_path).await;
    Ok(CsvDownload {
        file_name,
        mime_type: csv_mime_type(delimiter, compression),
        bytes,
    })
}

/// Host stub: validates and plans, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn csv_export_download(
    table: &str,
    base_name: &str,
    column_names: &[String],
    delimiter: CsvDelimiter,
    compression: CsvCompression,
) -> Result<CsvDownload, DuckDbError> {
    let file_name = csv_download_file_name(base_name, delimiter, compression).map_err(plan_err)?;
    let vfs_path = super::duckdb_vfs_path(&file_name)
        .map_err(|_| plan_err(CsvExportError::InvalidBaseName))?;
    let sql = csv_export_sql_ordered(table, &vfs_path, column_names, delimiter, compression)
        .map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Cache-aware wrapper over [`csv_export_download`]: validates the
/// export file name, VFS path, and SQL first (so invalid requests never
/// trigger a grid load), ensures `table` is fresh via
/// [`super::ensure_grid_loaded`] (zero copy on cache hits), then runs
/// the ordered CSV/TSV export download.
pub async fn csv_export_download_cached(
    grid: &Grid,
    table: &str,
    rev: u64,
    base_name: &str,
    delimiter: CsvDelimiter,
    compression: CsvCompression,
) -> Result<CsvDownload, DuckDbError> {
    let column_names = grid.column_model().names();
    let file_name = csv_download_file_name(base_name, delimiter, compression).map_err(plan_err)?;
    let vfs_path = super::duckdb_vfs_path(&file_name)
        .map_err(|_| plan_err(CsvExportError::InvalidBaseName))?;
    let sql = csv_export_sql_ordered(table, &vfs_path, column_names, delimiter, compression)
        .map_err(plan_err)?;
    super::validate_query(&sql).map_err(DuckDbError::InvalidSql)?;
    super::ensure_grid_loaded(grid, table, rev)
        .await
        .map_err(super::pushdown_to_duckdb_err)?;
    #[cfg(target_arch = "wasm32")]
    {
        bindings::query(&sql).await.map_err(DuckDbError::Failed)?;
        let bytes = bindings::export_file_bytes(&vfs_path)
            .await
            .map_err(DuckDbError::Failed)?;
        let _ = bindings::drop_file(&vfs_path).await;
        Ok(CsvDownload {
            file_name,
            mime_type: csv_mime_type(delimiter, compression),
            bytes,
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Err(DuckDbError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        vec!["Name".to_string(), "City".to_string()]
    }

    // ----- SQL generation -----

    #[test]
    fn export_sql_matches_cli_validated_shape() {
        // Exact shape CLI-validated against engine v1.4.3 (s10a.sql):
        // gzip as a bare identifier, HEADER, real column-name aliases.
        let sql = csv_export_sql(
            "t",
            "/out.csv.gz",
            &names(),
            CsvDelimiter::Comma,
            CsvCompression::Gzip,
        )
        .unwrap();
        assert_eq!(
            sql,
            "COPY (SELECT \"c0\" AS \"Name\", \"c1\" AS \"City\" FROM \"t\") TO '/out.csv.gz' \
             (FORMAT CSV, HEADER, DELIMITER ',', COMPRESSION gzip)"
        );
    }

    // ordered download sql preserves insertion order
    #[test]
    fn ordered_download_sql_keep_insertion() {
        let sql = csv_export_sql_ordered(
            "t",
            "/out.csv",
            &names(),
            CsvDelimiter::Comma,
            CsvCompression::None,
        )
        .unwrap();
        assert_eq!(
            sql,
            "COPY (SELECT \"c0\" AS \"Name\", \"c1\" AS \"City\" FROM \"t\" ORDER BY rowid) TO '/out.csv' (FORMAT CSV, HEADER, DELIMITER ',')"
        );
        assert!(!csv_export_sql(
            "t",
            "/out.csv",
            &names(),
            CsvDelimiter::Comma,
            CsvCompression::None,
        )
        .unwrap()
        .contains("ORDER BY"));
    }

    // export sql omits compression option for none
    #[test]
    fn expt_sql_omits_compression_opt_for_none() {
        let sql = csv_export_sql(
            "t",
            "/out.csv",
            &names(),
            CsvDelimiter::Comma,
            CsvCompression::None,
        )
        .unwrap();
        assert!(!sql.contains("COMPRESSION"));
        assert!(sql.ends_with("(FORMAT CSV, HEADER, DELIMITER ',')"));
    }

    #[test]
    fn export_sql_zstd_and_tsv_forms() {
        let sql = csv_export_sql(
            "t",
            "/out.tsv.zst",
            &names(),
            CsvDelimiter::Tab,
            CsvCompression::Zstd,
        )
        .unwrap();
        // The tab delimiter is the two-character escape \t inside the
        // literal (CLI-validated to emit real tabs — s10e.sql).
        assert!(sql.contains("DELIMITER '\\t'"));
        assert!(sql.ends_with("COMPRESSION zstd)"));
        assert!(!sql.contains("DELIMITER '\t'"));
    }

    #[test]
    fn export_sql_escapes_names_and_path() {
        let cols = vec!["a\"b".to_string(), "O'Brien".to_string()];
        let sql = csv_export_sql(
            "my table",
            "/O'Brien.csv",
            &cols,
            CsvDelimiter::Comma,
            CsvCompression::None,
        )
        .unwrap();
        // Quoted identifiers double internal quotes; literals double
        // single quotes.
        assert!(sql.contains("\"c0\" AS \"a\"\"b\""));
        assert!(sql.contains("\"c1\" AS \"O'Brien\""));
        assert!(sql.contains("FROM \"my table\""));
        assert!(sql.contains("TO '/O''Brien.csv'"));
    }

    // ----- validation -----

    // export sql rejects invalid inputs fail fast
    #[test]
    fn expt_sql_rej_inv_inputs_fail_fast() {
        assert_eq!(
            csv_export_sql("", "/x.csv", &names(), CsvDelimiter::Comma, CsvCompression::None),
            Err(CsvExportError::EmptyTableName)
        );
        assert_eq!(
            csv_export_sql("t\0", "/x.csv", &names(), CsvDelimiter::Comma, CsvCompression::None),
            Err(CsvExportError::NulByteInTableName)
        );
        assert_eq!(
            csv_export_sql("t", "", &names(), CsvDelimiter::Comma, CsvCompression::None),
            Err(CsvExportError::EmptyPath)
        );
        assert_eq!(
            csv_export_sql("t", "/x\0.csv", &names(), CsvDelimiter::Comma, CsvCompression::None),
            Err(CsvExportError::NulByteInPath)
        );
        assert_eq!(
            csv_export_sql("t", "/x.csv", &[], CsvDelimiter::Comma, CsvCompression::None),
            Err(CsvExportError::EmptyColumnList)
        );
        let nul_name = vec!["ok".to_string(), "bad\0name".to_string()];
        assert_eq!(
            csv_export_sql("t", "/x.csv", &nul_name, CsvDelimiter::Comma, CsvCompression::None),
            Err(CsvExportError::NulByteInColumnName { index: 1 })
        );
    }

    // ----- file names, MIME types, settings round-trips -----

    // download file name appends extension and suffix
    #[test]
    fn download_file_name_appends_ext_suffix() {
        assert_eq!(
            csv_download_file_name("export", CsvDelimiter::Comma, CsvCompression::None).unwrap(),
            "export.csv"
        );
        assert_eq!(
            csv_download_file_name("export", CsvDelimiter::Tab, CsvCompression::Gzip).unwrap(),
            "export.tsv.gz"
        );
        assert_eq!(
            csv_download_file_name("export", CsvDelimiter::Comma, CsvCompression::Zstd).unwrap(),
            "export.csv.zst"
        );
        // Invalid base names are rejected (single path segment rules).
        assert_eq!(
            csv_download_file_name("", CsvDelimiter::Comma, CsvCompression::None),
            Err(CsvExportError::InvalidBaseName)
        );
        assert_eq!(
            csv_download_file_name("a/b", CsvDelimiter::Comma, CsvCompression::None),
            Err(CsvExportError::InvalidBaseName)
        );
        assert_eq!(
            csv_download_file_name("a\0b", CsvDelimiter::Comma, CsvCompression::None),
            Err(CsvExportError::InvalidBaseName)
        );
    }

    #[test]
    fn mime_type_codec_wins_then_delimiter() {
        assert_eq!(
            csv_mime_type(CsvDelimiter::Comma, CsvCompression::None),
            "text/csv"
        );
        assert_eq!(
            csv_mime_type(CsvDelimiter::Tab, CsvCompression::None),
            "text/tab-separated-values"
        );
        assert_eq!(
            csv_mime_type(CsvDelimiter::Tab, CsvCompression::Gzip),
            "application/gzip"
        );
        assert_eq!(
            csv_mime_type(CsvDelimiter::Comma, CsvCompression::Zstd),
            "application/zstd"
        );
    }

    #[test]
    fn settings_representations_round_trip() {
        for c in [
            CsvCompression::None,
            CsvCompression::Gzip,
            CsvCompression::Zstd,
        ] {
            assert_eq!(CsvCompression::parse(c.as_str()), Some(c));
        }
        assert_eq!(CsvCompression::parse("bz2"), None);
        for d in [CsvDelimiter::Comma, CsvDelimiter::Tab] {
            assert_eq!(CsvDelimiter::parse(d.as_str()), Some(d));
        }
        assert_eq!(CsvDelimiter::parse("tsv "), None);
    }

    // ----- host stubs -----

    #[cfg(not(target_arch = "wasm32"))]
    // host stubs validate then report unavailable
    #[test]
    fn host_stubs_vld_then_report_unavailable() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        // Bound local: the pinned futures below borrow the slice, so a
        // temporary `&names()` would be dropped while still in use.
        let cols = names();

        // Valid requests report unavailable.
        let mut f = std::pin::pin!(csv_export_json(
            "t",
            "/out.csv.gz",
            &cols,
            CsvDelimiter::Comma,
            CsvCompression::Gzip,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(csv_export_download(
            "t",
            "export",
            &cols,
            CsvDelimiter::Tab,
            CsvCompression::Zstd,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // Planning errors surface before the unavailable stub.
        let mut f = std::pin::pin!(csv_export_json(
            "t",
            "/out.csv",
            &[],
            CsvDelimiter::Comma,
            CsvCompression::None,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("csv export planning failed"));
                assert!(message.contains("column list is empty"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
        let mut f = std::pin::pin!(csv_export_download(
            "t",
            "a/b",
            &cols,
            CsvDelimiter::Comma,
            CsvCompression::None,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("base name is invalid"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    // cached export download validates before loading
    #[test]
    fn cached_expt_download_vld_pre_loading() {
        use refiners_core::{CellValue, ColumnModel, Row};
        use std::future::Future;

        let cm = ColumnModel::new(names()).unwrap();
        let grid = Grid::with_rows(
            cm,
            vec![Row::from_values(vec![
                CellValue::string("Alice"),
                CellValue::string("Paris"),
            ])],
        )
        .unwrap();
        let table = "csv_export_cached_host_test";
        super::super::invalidate_table(table);

        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        // Invalid base name fails before any grid load attempt.
        let mut bad = std::pin::pin!(csv_export_download_cached(
            &grid,
            table,
            1,
            "a/b",
            CsvDelimiter::Comma,
            CsvCompression::None,
        ));
        match bad.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("base name is invalid"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }

        // Valid request on cold cache attempts load -> Unavailable on host.
        let mut f = std::pin::pin!(csv_export_download_cached(
            &grid,
            table,
            1,
            "export",
            CsvDelimiter::Comma,
            CsvCompression::Gzip,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }
}
