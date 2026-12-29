//! Parquet export with explicit column-chunk compression (de novo
//! extension of the export surface).
//!
//! `parquet.rs`'s `parquet_export_sql` (integrated) exports
//! `SELECT *` with the engine default codec; this module adds the
//! panel-facing compressed export: named text columns (shared
//! `select_list_sql` with `csv_export.rs` / `json_export.rs`) and an
//! explicit codec whitelist.
//!
//! # Codecs (CLI-validated on v1.4.3, the vendored wasm engine;
//! scripts s13a–s13g.sql) — validated, not assumed
//!
//! Parquet codec support **differs from CSV/JSON**:
//! - The engine accepts **six** codecs: `uncompressed`, `snappy`,
//!   `gzip`, `zstd`, `lz4` (metadata: `LZ4_RAW`) and `brotli` — all
//!   verified via `parquet_metadata` (the codec is recorded per column
//!   chunk) and `read_parquet` round-trips.
//! - **The engine default is snappy, not uncompressed** (omitting
//!   `COMPRESSION` produces a byte-identical file to explicit
//!   `snappy` — confirmed with `cmp`). The whitelist is therefore
//!   explicit codecs only; there is no "omit" variant, and
//!   [`ParquetCompression::Snappy`] is the default-equivalent choice.
//! - `lz4`/`brotli` strings are present in the vendored wasm binaries
//!   (same evidence class as zstd); final in-browser confirmation of
//!   every codec is scheduled for the Track B benchmarking milestone.
//!
//! # Naming / MIME deviation from CSV/JSON (documented)
//!
//! Parquet codecs compress **internal column chunks** — the file
//! remains a single valid `.parquet` readable by any Parquet reader.
//! Unlike CSV/JSON (where the whole file is a compressed stream), the
//! file name carries **no codec suffix** and the MIME type is constant
//! ([`PARQUET_MIME_TYPE`]).
//!
//! # Sharing
//!
//! Table/path validation, the SELECT list, the planning-error variants
//! and the download result are shared with `csv_export.rs` /
//! `json_export.rs` through `validate_table_and_path`,
//! `select_list_sql` and the [`ExportError`] / [`ExportDownload`]
//! aliases. The download bridge reuses the glue's `exportFileBytes`
//! (no new JS entry point). Host targets: every executor plans and
//! validates (pure, unit-tested), then reports
//! [`DuckDbError::Unavailable`].

use refiners_export::sql_exporter::escape_identifier;

use super::{DuckDbError, ExportDownload, ExportError};
#[cfg(target_arch = "wasm32")]
use super::{bindings, validate_query};

/// The MIME type for a Parquet download (constant: the codec compresses
/// internal column chunks, so the container type never changes).
pub const PARQUET_MIME_TYPE: &str = "application/vnd.apache.parquet";

/// The Parquet column-chunk codec (closed whitelist — every variant
/// CLI-validated against the bundled engine, s13a/s13d.sql).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParquetCompression {
    /// No compression (`UNCOMPRESSED` in the file metadata).
    Uncompressed,
    /// Snappy — **the engine default** (omitting `COMPRESSION` is
    /// byte-identical to this, CLI-confirmed with `cmp`).
    Snappy,
    /// gzip (`GZIP` in the file metadata).
    Gzip,
    /// zstd (`ZSTD` in the file metadata).
    Zstd,
    /// LZ4 raw (`LZ4_RAW` in the file metadata).
    Lz4,
    /// Brotli (`BROTLI` in the file metadata).
    Brotli,
}

impl ParquetCompression {
    /// The settings representation (round-trips
    /// [`ParquetCompression::parse`]).
    pub fn as_str(&self) -> &'static str {
        match self {
            ParquetCompression::Uncompressed => "uncompressed",
            ParquetCompression::Snappy => "snappy",
            ParquetCompression::Gzip => "gzip",
            ParquetCompression::Zstd => "zstd",
            ParquetCompression::Lz4 => "lz4",
            ParquetCompression::Brotli => "brotli",
        }
    }

    /// Parses the settings representation.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "uncompressed" => Some(ParquetCompression::Uncompressed),
            "snappy" => Some(ParquetCompression::Snappy),
            "gzip" => Some(ParquetCompression::Gzip),
            "zstd" => Some(ParquetCompression::Zstd),
            "lz4" => Some(ParquetCompression::Lz4),
            "brotli" => Some(ParquetCompression::Brotli),
            _ => None,
        }
    }

    /// The `COPY TO` option value (a bare identifier, CLI-validated).
    /// Every variant emits an explicit codec — there is no omit
    /// variant because the engine default (snappy) is a codec choice,
    /// not an absence of one.
    fn as_sql_option(&self) -> &'static str {
        self.as_str()
    }
}

/// Builds the download file name: `base` + `.parquet`. **No codec
/// suffix** — Parquet compression is internal to the file (see the
/// module docs). The base name is validated with
/// [`super::validate_filename`].
pub fn parquet_download_file_name(base: &str) -> Result<String, ExportError> {
    super::validate_filename(base).map_err(|_| ExportError::InvalidBaseName)?;
    Ok(format!("{base}.parquet"))
}

/// The SQL for a compressed Parquet export:
///
/// ```text
/// COPY (SELECT "c0" AS "Name", "c1" AS "City" FROM "t") TO 'path'
///   (FORMAT PARQUET, COMPRESSION zstd)
/// ```
///
/// The SELECT list is shared with the other export formats
/// (`select_list_sql`): the grid's text columns under their real column
/// names as the Parquet schema. Every codec shape is CLI-validated
/// against the bundled engine (s13d.sql) including `read_parquet`
/// round-trips; the inline tests pin the exact strings.
pub fn parquet_compressed_export_sql(
    table: &str,
    path: &str,
    column_names: &[String],
    compression: ParquetCompression,
) -> Result<String, ExportError> {
    parquet_compressed_export_sql_impl(table, path, column_names, compression, false)
}

/// Ordered variant used by browser downloads; `rowid` preserves the
/// export loader's grid/view insertion order.
pub fn parquet_compressed_export_sql_ordered(
    table: &str,
    path: &str,
    column_names: &[String],
    compression: ParquetCompression,
) -> Result<String, ExportError> {
    parquet_compressed_export_sql_impl(table, path, column_names, compression, true)
}

fn parquet_compressed_export_sql_impl(
    table: &str,
    path: &str,
    column_names: &[String],
    compression: ParquetCompression,
    ordered: bool,
) -> Result<String, ExportError> {
    super::csv_export::validate_table_and_path(table, path)?;
    let select = super::csv_export::select_list_sql(column_names)?;
    let table_sql = escape_identifier(table);
    let path_sql = super::escape_literal(path);
    let order = if ordered { " ORDER BY rowid" } else { "" };
    Ok(format!(
        "COPY (SELECT {select} FROM {table_sql}{order}) TO {path_sql} (FORMAT PARQUET, COMPRESSION {})",
        compression.as_sql_option()
    ))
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
/// the other export modules: no dedicated `DuckDbError` variant).
fn plan_err(err: ExportError) -> DuckDbError {
    DuckDbError::Failed(format!("parquet export planning failed: {err}"))
}

/// Runs [`parquet_compressed_export_sql`] against a caller-provided
/// VFS path and returns the raw JSON result (the engine's `Count` row).
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn parquet_compressed_export_json(
    table: &str,
    path: &str,
    column_names: &[String],
    compression: ParquetCompression,
) -> Result<String, DuckDbError> {
    let sql =
        parquet_compressed_export_sql(table, path, column_names, compression).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn parquet_compressed_export_json(
    table: &str,
    path: &str,
    column_names: &[String],
    compression: ParquetCompression,
) -> Result<String, DuckDbError> {
    let sql =
        parquet_compressed_export_sql(table, path, column_names, compression).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Exports the loaded table as a compressed Parquet download: builds
/// the file name with [`parquet_download_file_name`], runs
/// [`parquet_compressed_export_sql`] against the worker-VFS path,
/// pulls the bytes out with the glue's `exportFileBytes`, then drops
/// the VFS copy (best-effort).
///
/// Freshness: like every executor in this module, the caller must have
/// loaded the current grid first (see [`super::load_grid_batched`]) —
/// this function does not reload.
///
/// Host targets: validates the base name, plans and validates the SQL,
/// then reports [`DuckDbError::Unavailable`] (planning errors surface
/// first).
#[cfg(target_arch = "wasm32")]
pub async fn parquet_compressed_export_download(
    table: &str,
    base_name: &str,
    column_names: &[String],
    compression: ParquetCompression,
) -> Result<ExportDownload, DuckDbError> {
    let file_name = parquet_download_file_name(base_name).map_err(plan_err)?;
    let vfs_path =
        super::duckdb_vfs_path(&file_name).map_err(|_| plan_err(ExportError::InvalidBaseName))?;
    let sql = parquet_compressed_export_sql_ordered(table, &vfs_path, column_names, compression)
        .map_err(plan_err)?;
    run_sql(&sql).await?;
    let bytes = bindings::export_file_bytes(&vfs_path)
        .await
        .map_err(DuckDbError::Failed)?;
    // Best-effort cleanup: the returned bytes are the durable copy.
    let _ = bindings::drop_file(&vfs_path).await;
    Ok(ExportDownload {
        file_name,
        mime_type: PARQUET_MIME_TYPE,
        bytes,
    })
}

/// Host stub: validates and plans, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn parquet_compressed_export_download(
    table: &str,
    base_name: &str,
    column_names: &[String],
    compression: ParquetCompression,
) -> Result<ExportDownload, DuckDbError> {
    let file_name = parquet_download_file_name(base_name).map_err(plan_err)?;
    let vfs_path =
        super::duckdb_vfs_path(&file_name).map_err(|_| plan_err(ExportError::InvalidBaseName))?;
    let sql = parquet_compressed_export_sql_ordered(table, &vfs_path, column_names, compression)
        .map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        vec!["Name".to_string(), "City".to_string()]
    }

    // ----- exact generator shapes (CLI-validated, s13d.sql) -----

    // ordered download sql preserves insertion order
    #[test]
    fn ordered_download_sql_keep_insertion() {
        let sql = parquet_compressed_export_sql_ordered(
            "t",
            "/out.parquet",
            &names(),
            ParquetCompression::Snappy,
        )
        .unwrap();
        assert_eq!(
            sql,
            "COPY (SELECT \"c0\" AS \"Name\", \"c1\" AS \"City\" FROM \"t\" ORDER BY rowid) TO '/out.parquet' (FORMAT PARQUET, COMPRESSION snappy)"
        );
    }

    #[test]
    fn codec_shapes_match_cli_validated_sql() {
        let cols = names();
        for (codec, option) in [
            (ParquetCompression::Uncompressed, "uncompressed"),
            (ParquetCompression::Snappy, "snappy"),
            (ParquetCompression::Gzip, "gzip"),
            (ParquetCompression::Zstd, "zstd"),
            (ParquetCompression::Lz4, "lz4"),
            (ParquetCompression::Brotli, "brotli"),
        ] {
            let sql = parquet_compressed_export_sql("t", "/out.parquet", &cols, codec).unwrap();
            assert_eq!(
                sql,
                format!(
                    "COPY (SELECT \"c0\" AS \"Name\", \"c1\" AS \"City\" FROM \"t\") TO '/out.parquet' (FORMAT PARQUET, COMPRESSION {option})"
                )
            );
        }
    }

    #[test]
    fn escaping_applies_to_names_and_path() {
        let cols = vec!["a\"b".to_string(), "O'Brien".to_string()];
        let sql = parquet_compressed_export_sql(
            "my table",
            "/O'Brien.parquet",
            &cols,
            ParquetCompression::Zstd,
        )
        .unwrap();
        assert!(sql.contains("\"c0\" AS \"a\"\"b\""));
        assert!(sql.contains("\"c1\" AS \"O'Brien\""));
        assert!(sql.contains("FROM \"my table\""));
        assert!(sql.contains("TO '/O''Brien.parquet'"));
    }

    // ----- validation (shared ExportError variants) -----

    #[test]
    fn invalid_inputs_are_rejected_fail_fast() {
        let cols = names();
        assert_eq!(
            parquet_compressed_export_sql("", "/x.parquet", &cols, ParquetCompression::Snappy),
            Err(ExportError::EmptyTableName)
        );
        assert_eq!(
            parquet_compressed_export_sql("t\0", "/x.parquet", &cols, ParquetCompression::Snappy),
            Err(ExportError::NulByteInTableName)
        );
        assert_eq!(
            parquet_compressed_export_sql("t", "", &cols, ParquetCompression::Snappy),
            Err(ExportError::EmptyPath)
        );
        assert_eq!(
            parquet_compressed_export_sql("t", "/x\0.parquet", &cols, ParquetCompression::Snappy),
            Err(ExportError::NulByteInPath)
        );
        assert_eq!(
            parquet_compressed_export_sql("t", "/x.parquet", &[], ParquetCompression::Snappy),
            Err(ExportError::EmptyColumnList)
        );
        let nul_name = vec!["ok".to_string(), "bad\0name".to_string()];
        assert_eq!(
            parquet_compressed_export_sql(
                "t",
                "/x.parquet",
                &nul_name,
                ParquetCompression::Snappy
            ),
            Err(ExportError::NulByteInColumnName { index: 1 })
        );
    }

    // ----- file name, MIME, settings round-trip -----

    #[test]
    fn download_file_name_has_no_codec_suffix() {
        // Parquet compression is internal to the file: the name is
        // always base + .parquet regardless of codec.
        assert_eq!(
            parquet_download_file_name("export").unwrap(),
            "export.parquet"
        );
        assert_eq!(
            parquet_download_file_name("a/b"),
            Err(ExportError::InvalidBaseName)
        );
        assert_eq!(
            parquet_download_file_name(""),
            Err(ExportError::InvalidBaseName)
        );
        assert_eq!(PARQUET_MIME_TYPE, "application/vnd.apache.parquet");
    }

    #[test]
    fn codec_settings_round_trip() {
        for codec in [
            ParquetCompression::Uncompressed,
            ParquetCompression::Snappy,
            ParquetCompression::Gzip,
            ParquetCompression::Zstd,
            ParquetCompression::Lz4,
            ParquetCompression::Brotli,
        ] {
            assert_eq!(ParquetCompression::parse(codec.as_str()), Some(codec));
        }
        assert_eq!(ParquetCompression::parse("lz4_raw"), None);
        assert_eq!(ParquetCompression::parse(""), None);
        assert_eq!(ParquetCompression::parse("none"), None);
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
        let cols = names();
        let bad_cols: Vec<String> = Vec::new();

        // Valid requests report unavailable.
        let mut f = std::pin::pin!(parquet_compressed_export_json(
            "t",
            "/out.parquet",
            &cols,
            ParquetCompression::Zstd,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(parquet_compressed_export_download(
            "t",
            "export",
            &cols,
            ParquetCompression::Gzip,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // Planning errors surface before the unavailable stub.
        let mut f = std::pin::pin!(parquet_compressed_export_json(
            "t",
            "/out.parquet",
            &bad_cols,
            ParquetCompression::Snappy,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("parquet export planning failed"));
                assert!(message.contains("column list is empty"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
        let mut f = std::pin::pin!(parquet_compressed_export_download(
            "t",
            "a/b",
            &cols,
            ParquetCompression::Snappy,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("base name is invalid"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }
}
