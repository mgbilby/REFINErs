//! JSON export through DuckDB `COPY TO` (de novo extension — owner
//! philosophy: best functionality regardless of origin).
//!
//! `refiners-export`'s `json_exporter` stays the canonical
//! OpenRefine-parity JSON path. This module is the DuckDB
//! accelerator: the grid is already loaded as a table (see
//! [`super::plan_grid_load`]), so `COPY (SELECT ...) TO` writes the
//! file directly from the engine with the engine's own codecs.
//!
//! # Output shape (engine-determined — documented deviation)
//!
//! DuckDB's `FORMAT JSON` emits **row objects keyed by column name**:
//! newline-delimited JSON by default ([`JsonLayout::Ndjson`]), or a
//! single pretty-printed array with `ARRAY true`
//! ([`JsonLayout::Array`]). It does **not** reproduce OpenRefine's
//! export shape (which wraps rows with schema metadata) — use
//! `refiners-export`'s exporter when that parity matters.
//!
//! # Codecs (CLI-validated on v1.4.3, the vendored wasm engine;
//! scripts s12a–s12f.sql)
//!
//! `FORMAT JSON` accepts **both** `COMPRESSION gzip` and
//! `COMPRESSION zstd` (verified: gzip magic `1f8b`, zstd magic
//! `28b52ffd`, and full content round-trips via `gunzip` / `zstd -dc`).
//! The JSON extension is statically linked into the vendored wasm
//! binaries (they carry `json_each`, `json_group_array`,
//! `json_serialize_sql` and friends) — final in-browser confirmation
//! is scheduled for the Track B benchmarking milestone, as with zstd.
//!
//! # Sharing with `csv_export.rs`
//!
//! The compression codec, planning-error variants, download result,
//! table/path validation and SELECT-list construction are shared
//! through the neutral aliases [`ExportCompression`],
//! [`ExportError`](super::ExportError) and
//! [`ExportDownload`](super::ExportDownload) plus the `pub(crate)`
//! helpers `validate_table_and_path` / `select_list_sql` /
//! `as_sql_option` / `file_suffix` in `csv_export.rs`. The CSV-specific
//! original names remain the canonical definitions; the neutral aliases
//! above are the shared interface.
//!
//! # Download bridge
//!
//! Same as `csv_export.rs`: `COPY TO` writes into the worker VFS, the
//! glue's `exportFileBytes` pulls the bytes out (a `Uint8Array` crosses
//! the wasm-bindgen boundary directly — no new JS entry point needed),
//! then the VFS copy is dropped (best-effort). Turning the bytes into
//! an actual download is app-side wiring.
//!
//! # Whitelist discipline
//!
//! Layout and compression are closed enums ([`JsonLayout`],
//! [`ExportCompression`]) — never raw strings. Table/column/path values
//! go through `escape_identifier` / [`super::escape_literal`]; NUL bytes
//! and empty inputs are rejected fail-fast. Host targets: every
//! executor plans and validates (pure, unit-tested), then reports
//! [`DuckDbError::Unavailable`].

use super::{DuckDbError, ExportCompression, ExportDownload, ExportError};
#[cfg(target_arch = "wasm32")]
use super::{bindings, validate_query};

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

/// The JSON output layout (closed whitelist).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonLayout {
    /// Newline-delimited JSON: one row object per line (the engine
    /// default for `FORMAT JSON`; the `ARRAY` option is omitted).
    Ndjson,
    /// A single JSON array of row objects (`ARRAY true`; the engine
    /// pretty-prints the array).
    Array,
}

impl JsonLayout {
    /// The settings representation (round-trips [`JsonLayout::parse`]).
    pub fn as_str(&self) -> &'static str {
        match self {
            JsonLayout::Ndjson => "ndjson",
            JsonLayout::Array => "array",
        }
    }

    /// Parses the settings representation.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ndjson" => Some(JsonLayout::Ndjson),
            "array" => Some(JsonLayout::Array),
            _ => None,
        }
    }

    /// The `COPY TO` option, or `None` to omit it (NDJSON is the
    /// engine default).
    fn as_sql_option(&self) -> Option<&'static str> {
        match self {
            JsonLayout::Ndjson => None,
            JsonLayout::Array => Some("ARRAY true"),
        }
    }

    /// The format file extension (`.ndjson` / `.json`).
    fn file_extension(&self) -> &'static str {
        match self {
            JsonLayout::Ndjson => ".ndjson",
            JsonLayout::Array => ".json",
        }
    }
}

/// The MIME type for a download: the compression codec wins when
/// present (the payload is a compressed stream), otherwise the layout
/// decides between the NDJSON and JSON array types.
pub fn json_mime_type(layout: JsonLayout, compression: ExportCompression) -> &'static str {
    match compression {
        ExportCompression::None => match layout {
            JsonLayout::Ndjson => "application/x-ndjson",
            JsonLayout::Array => "application/json",
        },
        ExportCompression::Gzip => "application/gzip",
        ExportCompression::Zstd => "application/zstd",
    }
}

/// Builds the download file name from a base name: `base` + layout
/// extension + compression suffix, e.g. `export.ndjson.gz` or
/// `export.json.zst`. The base name is validated with
/// [`super::validate_filename`] (single path segment, no NUL, within
/// the byte cap).
pub fn json_download_file_name(
    base: &str,
    layout: JsonLayout,
    compression: ExportCompression,
) -> Result<String, ExportError> {
    super::validate_filename(base).map_err(|_| ExportError::InvalidBaseName)?;
    Ok(format!(
        "{base}{}{}",
        layout.file_extension(),
        compression.file_suffix()
    ))
}

/// The SQL for a JSON export:
///
/// ```text
/// COPY (SELECT "c0" AS "Name", "c1" AS "City" FROM "t") TO 'path'
///   (FORMAT JSON, ARRAY true, COMPRESSION gzip)
/// ```
///
/// The SELECT list is shared with `csv_export.rs`
/// (`select_list_sql`): the grid's text columns under their real column
/// names as row-object keys. Option order is `FORMAT JSON`, then
/// `ARRAY true` when the layout is [`JsonLayout::Array`], then
/// `COMPRESSION <codec>` when a codec is selected — every combination
/// CLI-validated against the bundled engine (s12c.sql); the inline
/// tests pin the exact strings.
pub fn json_export_sql(
    table: &str,
    path: &str,
    column_names: &[String],
    layout: JsonLayout,
    compression: ExportCompression,
) -> Result<String, ExportError> {
    json_export_sql_impl(table, path, column_names, layout, compression, false)
}

/// Ordered variant used by browser downloads; `rowid` preserves the
/// export loader's grid/view insertion order.
pub fn json_export_sql_ordered(
    table: &str,
    path: &str,
    column_names: &[String],
    layout: JsonLayout,
    compression: ExportCompression,
) -> Result<String, ExportError> {
    json_export_sql_impl(table, path, column_names, layout, compression, true)
}

fn json_export_sql_impl(
    table: &str,
    path: &str,
    column_names: &[String],
    layout: JsonLayout,
    compression: ExportCompression,
    ordered: bool,
) -> Result<String, ExportError> {
    super::csv_export::validate_table_and_path(table, path)?;
    let select = super::csv_export::select_list_sql(column_names)?;
    let mut sql = String::with_capacity(
        select
            .len()
            .saturating_add(table.len())
            .saturating_add(path.len())
            .saturating_add(96),
    );
    sql.push_str("COPY (SELECT ");
    sql.push_str(&select);
    sql.push_str(" FROM ");
    push_sql_identifier(&mut sql, table);
    if ordered {
        sql.push_str(" ORDER BY rowid");
    }
    sql.push_str(") TO ");
    push_sql_literal(&mut sql, path);
    sql.push_str(" (FORMAT JSON");
    if let Some(option) = layout.as_sql_option() {
        sql.push_str(", ");
        sql.push_str(option);
    }
    if let Some(codec) = compression.as_sql_option() {
        sql.push_str(", COMPRESSION ");
        sql.push_str(codec);
    }
    sql.push(')');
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
/// `parquet.rs` / `csv_export.rs`: no dedicated `DuckDbError` variant).
fn plan_err(err: ExportError) -> DuckDbError {
    DuckDbError::Failed(format!("json export planning failed: {err}"))
}

/// Runs [`json_export_sql`] against a caller-provided VFS path and
/// returns the raw JSON result (the engine's `Count` row).
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn json_export_json(
    table: &str,
    path: &str,
    column_names: &[String],
    layout: JsonLayout,
    compression: ExportCompression,
) -> Result<String, DuckDbError> {
    let sql = json_export_sql(table, path, column_names, layout, compression).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn json_export_json(
    table: &str,
    path: &str,
    column_names: &[String],
    layout: JsonLayout,
    compression: ExportCompression,
) -> Result<String, DuckDbError> {
    let sql = json_export_sql(table, path, column_names, layout, compression).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Exports the loaded table as a (optionally compressed) JSON download:
/// builds the file name with [`json_download_file_name`], runs
/// [`json_export_sql`] against the worker-VFS path, pulls the bytes out
/// with the glue's `exportFileBytes`, then drops the VFS copy
/// (best-effort).
///
/// Freshness: like every executor in this module, the caller must have
/// loaded the current grid first (see [`super::load_grid_batched`]) —
/// this function does not reload.
///
/// Host targets: validates the base name, plans and validates the SQL,
/// then reports [`DuckDbError::Unavailable`] (planning errors surface
/// first).
#[cfg(target_arch = "wasm32")]
pub async fn json_export_download(
    table: &str,
    base_name: &str,
    column_names: &[String],
    layout: JsonLayout,
    compression: ExportCompression,
) -> Result<ExportDownload, DuckDbError> {
    let file_name = json_download_file_name(base_name, layout, compression).map_err(plan_err)?;
    let vfs_path =
        super::duckdb_vfs_path(&file_name).map_err(|_| plan_err(ExportError::InvalidBaseName))?;
    let sql = json_export_sql_ordered(table, &vfs_path, column_names, layout, compression)
        .map_err(plan_err)?;
    run_sql(&sql).await?;
    let bytes = bindings::export_file_bytes(&vfs_path)
        .await
        .map_err(DuckDbError::Failed)?;
    // Best-effort cleanup: the returned bytes are the durable copy.
    let _ = bindings::drop_file(&vfs_path).await;
    Ok(ExportDownload {
        file_name,
        mime_type: json_mime_type(layout, compression),
        bytes,
    })
}

/// Host stub: validates and plans, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn json_export_download(
    table: &str,
    base_name: &str,
    column_names: &[String],
    layout: JsonLayout,
    compression: ExportCompression,
) -> Result<ExportDownload, DuckDbError> {
    let file_name = json_download_file_name(base_name, layout, compression).map_err(plan_err)?;
    let vfs_path =
        super::duckdb_vfs_path(&file_name).map_err(|_| plan_err(ExportError::InvalidBaseName))?;
    let sql = json_export_sql_ordered(table, &vfs_path, column_names, layout, compression)
        .map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Cache-aware counterpart to [`json_export_download`], mirroring
/// `csv_export_download_cached`: validates inputs and generated SQL
/// first, ensures the DuckDB table is fresh for `rev` via
/// `super::ensure_grid_loaded(grid, table, rev)`, then runs
/// [`json_export_download`] without reloading when fresh.
#[cfg(target_arch = "wasm32")]
pub async fn json_export_download_cached(
    grid: &refiners_core::Grid,
    table: &str,
    rev: u64,
    base_name: &str,
    layout: JsonLayout,
    compression: ExportCompression,
) -> Result<ExportDownload, DuckDbError> {
    let column_names = grid.column_model().names();
    let file_name = json_download_file_name(base_name, layout, compression).map_err(plan_err)?;
    let vfs_path =
        super::duckdb_vfs_path(&file_name).map_err(|_| plan_err(ExportError::InvalidBaseName))?;
    let sql = json_export_sql_ordered(table, &vfs_path, column_names, layout, compression)
        .map_err(plan_err)?;
    validate_query(&sql).map_err(DuckDbError::InvalidSql)?;
    super::ensure_grid_loaded(grid, table, rev).await?;
    json_export_download(table, base_name, column_names, layout, compression).await
}

/// Host stub for [`json_export_download_cached`]: validates and plans,
/// then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn json_export_download_cached(
    grid: &refiners_core::Grid,
    table: &str,
    _rev: u64,
    base_name: &str,
    layout: JsonLayout,
    compression: ExportCompression,
) -> Result<ExportDownload, DuckDbError> {
    let column_names = grid.column_model().names();
    let file_name = json_download_file_name(base_name, layout, compression).map_err(plan_err)?;
    let vfs_path =
        super::duckdb_vfs_path(&file_name).map_err(|_| plan_err(ExportError::InvalidBaseName))?;
    let sql = json_export_sql_ordered(table, &vfs_path, column_names, layout, compression)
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

    // ----- exact generator shapes (CLI-validated, s12c/s12f.sql) -----

    // ordered download sql preserves insertion order
    #[test]
    fn ordered_download_sql_keep_insertion() {
        let sql = json_export_sql_ordered(
            "t",
            "/out.ndjson",
            &names(),
            JsonLayout::Ndjson,
            ExportCompression::None,
        )
        .unwrap();
        assert_eq!(
            sql,
            "COPY (SELECT \"c0\" AS \"Name\", \"c1\" AS \"City\" FROM \"t\" ORDER BY rowid) TO '/out.ndjson' (FORMAT JSON)"
        );
    }

    #[test]
    fn ndjson_shapes_match_cli_validated_sql() {
        // Bound locals: results are compared within the statement, but
        // keep the inputs named for readability.
        let cols = names();
        assert_eq!(
            json_export_sql(
                "t",
                "/out.ndjson",
                &cols,
                JsonLayout::Ndjson,
                ExportCompression::None,
            )
            .unwrap(),
            "COPY (SELECT \"c0\" AS \"Name\", \"c1\" AS \"City\" FROM \"t\") TO '/out.ndjson' \
             (FORMAT JSON)"
        );
        assert_eq!(
            json_export_sql(
                "t",
                "/out.ndjson.gz",
                &cols,
                JsonLayout::Ndjson,
                ExportCompression::Gzip,
            )
            .unwrap(),
            "COPY (SELECT \"c0\" AS \"Name\", \"c1\" AS \"City\" FROM \"t\") TO '/out.ndjson.gz' \
             (FORMAT JSON, COMPRESSION gzip)"
        );
        assert_eq!(
            json_export_sql(
                "t",
                "/out.ndjson.zst",
                &cols,
                JsonLayout::Ndjson,
                ExportCompression::Zstd,
            )
            .unwrap(),
            "COPY (SELECT \"c0\" AS \"Name\", \"c1\" AS \"City\" FROM \"t\") TO '/out.ndjson.zst' \
             (FORMAT JSON, COMPRESSION zstd)"
        );
    }

    #[test]
    fn array_shapes_match_cli_validated_sql() {
        let cols = names();
        assert_eq!(
            json_export_sql(
                "t",
                "/out.json",
                &cols,
                JsonLayout::Array,
                ExportCompression::None,
            )
            .unwrap(),
            "COPY (SELECT \"c0\" AS \"Name\", \"c1\" AS \"City\" FROM \"t\") TO '/out.json' \
             (FORMAT JSON, ARRAY true)"
        );
        assert_eq!(
            json_export_sql(
                "t",
                "/out.json.gz",
                &cols,
                JsonLayout::Array,
                ExportCompression::Gzip,
            )
            .unwrap(),
            "COPY (SELECT \"c0\" AS \"Name\", \"c1\" AS \"City\" FROM \"t\") TO '/out.json.gz' \
             (FORMAT JSON, ARRAY true, COMPRESSION gzip)"
        );
    }

    #[test]
    fn escaping_applies_to_names_and_path() {
        let cols = vec!["a\"b".to_string(), "O'Brien".to_string()];
        let sql = json_export_sql(
            "my table",
            "/O'Brien.json",
            &cols,
            JsonLayout::Array,
            ExportCompression::None,
        )
        .unwrap();
        assert!(sql.contains("\"c0\" AS \"a\"\"b\""));
        assert!(sql.contains("\"c1\" AS \"O'Brien\""));
        assert!(sql.contains("FROM \"my table\""));
        assert!(sql.contains("TO '/O''Brien.json'"));
    }

    // ----- validation (shared ExportError variants) -----

    #[test]
    fn invalid_inputs_are_rejected_fail_fast() {
        let cols = names();
        assert_eq!(
            json_export_sql("", "/x.json", &cols, JsonLayout::Array, ExportCompression::None),
            Err(ExportError::EmptyTableName)
        );
        assert_eq!(
            json_export_sql("t\0", "/x.json", &cols, JsonLayout::Array, ExportCompression::None),
            Err(ExportError::NulByteInTableName)
        );
        assert_eq!(
            json_export_sql("t", "", &cols, JsonLayout::Array, ExportCompression::None),
            Err(ExportError::EmptyPath)
        );
        assert_eq!(
            json_export_sql("t", "/x\0.json", &cols, JsonLayout::Array, ExportCompression::None),
            Err(ExportError::NulByteInPath)
        );
        assert_eq!(
            json_export_sql("t", "/x.json", &[], JsonLayout::Array, ExportCompression::None),
            Err(ExportError::EmptyColumnList)
        );
        let nul_name = vec!["ok".to_string(), "bad\0name".to_string()];
        assert_eq!(
            json_export_sql("t", "/x.json", &nul_name, JsonLayout::Array, ExportCompression::None),
            Err(ExportError::NulByteInColumnName { index: 1 })
        );
    }

    // ----- file names, MIME types, settings round-trips -----

    // download file name appends extension and suffix
    #[test]
    fn download_file_name_appends_ext_suffix() {
        assert_eq!(
            json_download_file_name("export", JsonLayout::Ndjson, ExportCompression::None)
                .unwrap(),
            "export.ndjson"
        );
        assert_eq!(
            json_download_file_name("export", JsonLayout::Ndjson, ExportCompression::Gzip)
                .unwrap(),
            "export.ndjson.gz"
        );
        assert_eq!(
            json_download_file_name("export", JsonLayout::Array, ExportCompression::Zstd)
                .unwrap(),
            "export.json.zst"
        );
        assert_eq!(
            json_download_file_name("export", JsonLayout::Array, ExportCompression::None)
                .unwrap(),
            "export.json"
        );
        assert_eq!(
            json_download_file_name("a/b", JsonLayout::Array, ExportCompression::None),
            Err(ExportError::InvalidBaseName)
        );
        assert_eq!(
            json_download_file_name("", JsonLayout::Ndjson, ExportCompression::None),
            Err(ExportError::InvalidBaseName)
        );
    }

    #[test]
    fn mime_type_codec_wins_then_layout() {
        assert_eq!(
            json_mime_type(JsonLayout::Ndjson, ExportCompression::None),
            "application/x-ndjson"
        );
        assert_eq!(
            json_mime_type(JsonLayout::Array, ExportCompression::None),
            "application/json"
        );
        assert_eq!(
            json_mime_type(JsonLayout::Ndjson, ExportCompression::Gzip),
            "application/gzip"
        );
        assert_eq!(
            json_mime_type(JsonLayout::Array, ExportCompression::Zstd),
            "application/zstd"
        );
    }

    #[test]
    fn layout_settings_round_trip() {
        for layout in [JsonLayout::Ndjson, JsonLayout::Array] {
            assert_eq!(JsonLayout::parse(layout.as_str()), Some(layout));
        }
        assert_eq!(JsonLayout::parse("json"), None);
        assert_eq!(JsonLayout::parse(""), None);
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
        let mut f = std::pin::pin!(json_export_json(
            "t",
            "/out.json.gz",
            &cols,
            JsonLayout::Array,
            ExportCompression::Gzip,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(json_export_download(
            "t",
            "export",
            &cols,
            JsonLayout::Ndjson,
            ExportCompression::Zstd,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // Planning errors surface before the unavailable stub.
        let mut f = std::pin::pin!(json_export_json(
            "t",
            "/out.json",
            &bad_cols,
            JsonLayout::Array,
            ExportCompression::None,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("json export planning failed"));
                assert!(message.contains("column list is empty"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
        let mut f = std::pin::pin!(json_export_download(
            "t",
            "a/b",
            &cols,
            JsonLayout::Array,
            ExportCompression::None,
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("base name is invalid"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }
}
