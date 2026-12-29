//! DuckDB-backed project persistence: a grid (plus its history blob)
//! stored as tables inside a `.duckdb` database file persisted to OPFS.
//!
//! This is the persistence half of the DuckDB read-write milestone
//! (the write-back half is `writeback.rs`). It is an **opt-in
//! alternative** to the canonical grid-JSON/OPFS path
//! (`refiners_web::projects`): JSON stays the format for archives,
//! export and interchange; a DuckDB-persisted project is a per-project
//! choice (the toggle itself is main-session UI wiring, deliberately
//! out of this module). There is no dual-write.
//!
//! # Engine-version coupling (accepted risk, prominent by ruling)
//!
//! A `.duckdb` file's storage format is versioned to the engine that
//! wrote it. These files are written and read by the **vendored**
//! engine — duckdb-wasm 1.32.0 bundling DuckDB **v1.4.3** (see
//! `vendor/duckdb/VERSION`) — so a future duckdb-wasm upgrade may not
//! be able to open projects saved by this version. Mitigations:
//! [`PERSISTENCE_ENGINE_VERSION`] is recorded in every file's meta
//! table, [`PERSISTENCE_FORMAT_VERSION`] versions this module's own
//! schema, and the JSON path remains the migration route (export to
//! JSON with the old engine, import with the new one).
//!
//! # Storage mechanism (native OPFS saves, native/VFS loads)
//!
//! The wasm32 executors use a **separate persistent database
//! instance** — the in-memory analytics instance is untouched. The
//! glue (`duckdb-glue.js`) encapsulates mechanism detection:
//!
//! - **Native OPFS**: `db.open({ path: 'opfs://<name>.duckdb',
//!   opfs: { fileHandling: 'auto' } })` opens the database directly on
//!   the OPFS file with direct I/O. DuckDB owns the file format, WAL and
//!   durability. Saves require this path and issue `CHECKPOINT` before
//!   `flushFiles()` and connection close. The persistent worker uses the
//!   single-threaded EH bundle even when analytics uses COI.
//! - **Load fallback (VFS bridge)**: if the native read-only open
//!   throws, the OPFS file is registered into the worker VFS with
//!   `registerFileBuffer` before opening. DuckDB-WASM 1.32 cannot
//!   export its database file from the VFS with `copyFileToBuffer`, so
//!   this fallback is not used for saves. The Rust side stays
//!   mechanism-agnostic.
//!
//! Saves are **atomic**: all statements run inside one transaction
//! ([`BEGIN_STATEMENT`]/[`COMMIT_STATEMENT`]); a failed save rolls back
//! (the glue issues `ROLLBACK` on a non-save close) so a previously
//! saved project file is never left half-written.
//!
//! # Schema (full fidelity — deliberately NOT the pushdown schema)
//!
//! The pushdown schema (rendered text + number shadow) is lossy and
//! unsuitable for persistence. Instead:
//!
//! - `"cells"("row_idx" INTEGER, "col_idx" INTEGER, "value" VARCHAR,
//!   "recon" VARCHAR, "ext" VARCHAR)` — one row per cell, long format.
//!   `value` is the [`refiners_web::CellDto`] externally-tagged JSON
//!   (`{"string":"x"}`, `{"number":3.5}`, `{"date":"…"}`, `"null"`, …)
//!   — full `CellValue` type fidelity. `recon`/`ext` are the
//!   [`Recon::to_json`] / [`CellExtData::to_json`] shapes, NULL when
//!   absent. Columns are VARCHAR, not DuckDB JSON: no JSON-extension
//!   dependency, and all parsing/validation happens in Rust where it
//!   is host-testable (round-trip validated against the DuckDB CLI).
//! - `"meta"("key" VARCHAR, "value" VARCHAR)` — key/JSON-text rows:
//!   `format_version`, `engine_version`, `row_count`, `columns`,
//!   `key_column_index`, `mode`, and optionally `history_json` (the
//!   existing `refiners_export` history blob, stored verbatim so the
//!   replay-validated `refiners_web::history_json` restore applies
//!   unchanged as a JSON blob in meta).
//!
//! # Trust model
//!
//! OPFS-loaded data is **untrusted**, exactly like the JSON path.
//! [`parse_persistence_meta`] / [`parse_persistence_rows`] /
//! [`grid_from_persistence`] validate budgets (reusing
//! `refiners_core::importer`'s `MAX_IMPORT_BYTES` / `MAX_IMPORT_ROWS` /
//! `MAX_COLUMNS` / `MAX_TOTAL_CELLS`), shapes, index bounds, cell
//! uniqueness and complete grid coverage before any `Grid` is built;
//! cell values are decoded through the tagged [`CellDto`] enum with
//! strict date validation, and recon/ext data through
//! [`Recon::from_json`] / [`CellExtData::from_json`]. The history blob
//! is not parsed here — it is validated by the existing history
//! restore path when the caller applies it.
//!
//! # Fidelity limitations (documented, shared with the JSON path)
//!
//! - **Non-finite numbers are rejected at save time**
//!   ([`PersistenceError::NonFiniteNumber`]): serde_json cannot
//!   round-trip NaN/±∞ through `CellDto::Number`, so instead of
//!   writing an unloadable file the save fails fast (the same
//!   fail-fast philosophy as `plan_grid_load`'s NUL rejection).
//! - NUL bytes need no special check: every string embedded in SQL
//!   goes through serde_json encoding first, which escapes control
//!   characters, so raw NUL cannot reach a SQL literal.
//!
//! # Browser support
//!
//! Native OPFS saves require a browser that supports DuckDB-WASM's
//! `opfs://` direct I/O in the single-threaded EH worker. When it is
//! unavailable, the save rejects and the canonical JSON project path
//! remains available. The persistent instance uses its own EH worker
//! alongside the analytics instance; `open()` completes before
//! `connect()`.

use std::fmt;

use refiners_core::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use refiners_core::{Cell, CellExtData, CellValue, ColumnModel, Grid, GridMode, Recon, RefineError, Row};
use refiners_web::projects::validate_project_name;
use refiners_web::CellDto;
use serde_json::Value;

use super::DuckDbError;
#[cfg(target_arch = "wasm32")]
use super::bindings;

/// This module's persistence schema version. Bumped when the table
/// layout or meta keys change; loaders reject other versions.
pub const PERSISTENCE_FORMAT_VERSION: u32 = 1;

/// The DuckDB engine version that writes these files (the engine
/// bundled in the vendored duckdb-wasm 1.32.0 — see the module docs'
/// engine-version coupling note). Recorded in every file's meta table.
pub const PERSISTENCE_ENGINE_VERSION: &str = "1.4.3";

/// The cells table name (fixed: each project is its own database file,
/// so table names never depend on user input).
pub const CELLS_TABLE: &str = "cells";
/// The meta table name (fixed, same reasoning).
pub const META_TABLE: &str = "meta";

/// Transaction wrapper statements making a save atomic (DDL is
/// transactional in DuckDB — validated against the DuckDB CLI).
const BEGIN_STATEMENT: &str = "BEGIN TRANSACTION;";
const COMMIT_STATEMENT: &str = "COMMIT;";

/// Why a persistence operation could not be planned, parsed or
/// validated. Maps into [`DuckDbError::Failed`] at the executor
/// boundary (same pattern as `parquet.rs` / `writeback.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistenceError {
    /// The project name failed validation (delegated to
    /// [`validate_project_name`]).
    InvalidProjectName(String),
    /// A JSON document did not parse or had the wrong shape.
    InvalidJson(String),
    /// Encoding a value to JSON failed.
    EncodeFailed(String),
    /// An input budget was exceeded (`what` is "bytes", "rows",
    /// "columns" or "cells").
    BudgetExceeded {
        /// Which budget.
        what: &'static str,
        /// The budget limit.
        limit: usize,
        /// The offending size.
        got: usize,
    },
    /// The file's format version is not supported by this module.
    UnsupportedFormatVersion {
        /// The version found in the file.
        found: u64,
        /// The version this module supports.
        supported: u64,
    },
    /// A required meta key is absent.
    MissingMetaKey(&'static str),
    /// A meta key appears twice.
    DuplicateMetaKey(String),
    /// A meta value failed validation.
    BadMetaValue {
        /// The key whose value is bad.
        key: &'static str,
        /// Why.
        reason: String,
    },
    /// A cell holds a non-finite number, which JSON cannot round-trip.
    NonFiniteNumber {
        /// Row index.
        row: usize,
        /// Column index.
        col: usize,
    },
    /// A result row is missing a required field.
    MissingField {
        /// Row index within the result.
        index: usize,
        /// The missing field.
        field: &'static str,
    },
    /// A result row field has the wrong JSON type.
    BadFieldType {
        /// Row index within the result.
        index: usize,
        /// The field.
        field: &'static str,
    },
    /// A row/col index is not a non-negative integer.
    BadIndex {
        /// Row index within the result.
        index: usize,
        /// The field.
        field: &'static str,
    },
    /// A row index is outside the grid.
    RowOutOfBounds {
        /// The offending row index.
        row: usize,
        /// The grid's row count.
        len: usize,
    },
    /// A column index is outside the grid.
    ColumnOutOfBounds {
        /// The offending column index.
        col: usize,
        /// The grid's column count.
        len: usize,
    },
    /// Two rows claim the same cell.
    DuplicateCell {
        /// Row index.
        row: usize,
        /// Column index.
        col: usize,
    },
    /// The cells do not cover the grid exactly.
    IncompleteGrid {
        /// Expected cell count (rows × columns).
        expected: usize,
        /// Cells actually present.
        got: usize,
    },
    /// A cell value failed to decode.
    BadCellValue {
        /// Row index.
        row: usize,
        /// Column index.
        col: usize,
        /// Why.
        reason: String,
    },
    /// Recon data failed to parse.
    BadRecon {
        /// Row index.
        row: usize,
        /// Column index.
        col: usize,
        /// Why.
        reason: String,
    },
    /// Extended data failed to parse.
    BadExtData {
        /// Row index.
        row: usize,
        /// Column index.
        col: usize,
        /// Why.
        reason: String,
    },
    /// A `refiners-core` error (grid/column-model construction).
    Core(RefineError),
}

impl fmt::Display for PersistenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PersistenceError::InvalidProjectName(msg) => write!(f, "invalid project name: {msg}"),
            PersistenceError::InvalidJson(msg) => write!(f, "invalid persistence JSON: {msg}"),
            PersistenceError::EncodeFailed(msg) => write!(f, "failed to encode value: {msg}"),
            PersistenceError::BudgetExceeded { what, limit, got } => {
                write!(f, "{what} budget exceeded: {got} > {limit}")
            }
            PersistenceError::UnsupportedFormatVersion { found, supported } => write!(
                f,
                "unsupported persistence format version {found} (supported: {supported})"
            ),
            PersistenceError::MissingMetaKey(key) => write!(f, "missing meta key \"{key}\""),
            PersistenceError::DuplicateMetaKey(key) => write!(f, "duplicate meta key \"{key}\""),
            PersistenceError::BadMetaValue { key, reason } => {
                write!(f, "bad meta value for \"{key}\": {reason}")
            }
            PersistenceError::NonFiniteNumber { row, col } => write!(
                f,
                "cell at row {row}, column {col} holds a non-finite number, which JSON cannot round-trip"
            ),
            PersistenceError::MissingField { index, field } => {
                write!(f, "result row {index} is missing field \"{field}\"")
            }
            PersistenceError::BadFieldType { index, field } => {
                write!(f, "result row {index} field \"{field}\" has the wrong type")
            }
            PersistenceError::BadIndex { index, field } => {
                write!(f, "result row {index} field \"{field}\" is not a non-negative integer")
            }
            PersistenceError::RowOutOfBounds { row, len } => {
                write!(f, "row index {row} is outside the grid (len {len})")
            }
            PersistenceError::ColumnOutOfBounds { col, len } => {
                write!(f, "column index {col} is outside the grid (len {len})")
            }
            PersistenceError::DuplicateCell { row, col } => {
                write!(f, "duplicate rows for cell ({row}, {col})")
            }
            PersistenceError::IncompleteGrid { expected, got } => {
                write!(f, "cells cover {got} of {expected} grid cells")
            }
            PersistenceError::BadCellValue { row, col, reason } => {
                write!(f, "cell ({row}, {col}) value failed to decode: {reason}")
            }
            PersistenceError::BadRecon { row, col, reason } => {
                write!(f, "cell ({row}, {col}) recon data failed to parse: {reason}")
            }
            PersistenceError::BadExtData { row, col, reason } => {
                write!(f, "cell ({row}, {col}) extended data failed to parse: {reason}")
            }
            PersistenceError::Core(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for PersistenceError {}

/// Maps a persistence error into the module's error type (same pattern
/// as `parquet.rs` / `writeback.rs`: no new `DuckDbError` variant).
fn persist_err(err: PersistenceError) -> DuckDbError {
    DuckDbError::Failed(format!("persistence failed: {err}"))
}

/// One long-format cell row of the `"cells"` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistenceRow {
    /// Grid row index.
    pub row_idx: usize,
    /// Grid column index.
    pub col_idx: usize,
    /// The [`CellDto`] externally-tagged JSON text.
    pub value_json: String,
    /// The [`Recon::to_json`] shape text, `None` when absent.
    pub recon_json: Option<String>,
    /// The [`CellExtData::to_json`] shape text, `None` when absent.
    pub ext_json: Option<String>,
}

/// The project metadata stored in the `"meta"` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistenceMeta {
    /// Schema version ([`PERSISTENCE_FORMAT_VERSION`]).
    pub format_version: u32,
    /// Engine version that wrote the file ([`PERSISTENCE_ENGINE_VERSION`]).
    pub engine_version: String,
    /// Grid row count.
    pub row_count: usize,
    /// Column names, in order.
    pub columns: Vec<String>,
    /// Key column index.
    pub key_column_index: usize,
    /// Grid mode.
    pub mode: GridMode,
    /// The history JSON blob, when the project was saved with one.
    pub history_json: Option<String>,
}

/// A loaded project: the reconstructed grid plus the history blob.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedProjectDb {
    /// The reconstructed grid.
    pub grid: Grid,
    /// The history JSON blob, when present (validated by the caller's
    /// history restore path, not here).
    pub history_json: Option<String>,
}

// ----- project names and paths -----

/// Normalizes a project name for persistence: trims, strips a typed
/// `.duckdb` suffix (case-insensitive), then delegates to the shared
/// [`validate_project_name`] rules (no separators/control characters,
/// length cap, reserved names).
pub fn normalize_project_name(name: &str) -> Result<String, PersistenceError> {
    const SUFFIX: &str = ".duckdb";
    let trimmed = name.trim();
    let stripped = if trimmed.len() >= SUFFIX.len()
        && trimmed.as_bytes()[trimmed.len() - SUFFIX.len()..].eq_ignore_ascii_case(SUFFIX.as_bytes())
    {
        &trimmed[..trimmed.len() - SUFFIX.len()]
    } else {
        trimmed
    };
    validate_project_name(stripped).map_err(PersistenceError::InvalidProjectName)
}

/// The OPFS file name for a normalized project name.
pub fn project_file_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + ".duckdb".len());
    out.push_str(name);
    out.push_str(".duckdb");
    out
}

/// The native `opfs://` database path for a normalized project name.
/// Path semantics beyond the flat file name are a Track B
/// verification item (see the module docs).
pub fn opfs_db_path(name: &str) -> String {
    let mut out = String::with_capacity("opfs://".len() + name.len() + ".duckdb".len());
    out.push_str("opfs://");
    out.push_str(name);
    out.push_str(".duckdb");
    out
}

/// The worker-VFS database path for a normalized project name (the
/// fallback mechanism).
pub fn vfs_db_path(name: &str) -> String {
    let mut out = String::with_capacity(1 + name.len() + ".duckdb".len());
    out.push('/');
    out.push_str(name);
    out.push_str(".duckdb");
    out
}

/// Parses an OPFS root file name back into a project name for listing:
/// strips the `.duckdb` suffix (case-insensitive) and validates the
/// base with the shared project-name rules. Returns `None` when the
/// file name is not a valid persistence file (wrong suffix, empty or
/// invalid base) — project listing filters OPFS root entries with
/// this. The OPFS directory iteration itself lives in `refiners-web`
/// (web-sys, `projects.rs` territory); this helper is the pure,
/// host-testable half.
///
/// Note: the returned name is normalized (trimmed), so a file whose
/// base has surrounding whitespace lists under the normalized name —
/// saving/loading always normalizes the same way, so the pair stays
/// consistent.
pub fn project_name_from_file_name(file_name: &str) -> Option<String> {
    const SUFFIX: &str = ".duckdb";
    if file_name.len() <= SUFFIX.len() {
        return None;
    }
    let (base, suffix) = file_name.split_at(file_name.len() - SUFFIX.len());
    if !suffix.eq_ignore_ascii_case(SUFFIX) || base.is_empty() {
        return None;
    }
    normalize_project_name(base).ok()
}

/// Whether an OPFS root file name is a DuckDB-persisted project file
/// (valid `.duckdb` suffix and project name).
pub fn is_persistence_file_name(file_name: &str) -> bool {
    project_name_from_file_name(file_name).is_some()
}

// ----- UI integration helpers (pure, host-tested) -----
//
// These serve the app-side panel (refiners-app depends on refiners-web, so
// they can compose `refiners_web::projects`' own listing rules). Note the
// dependency direction: refiners-web cannot consume helpers defined here —
// if DuckDB file-name rules are needed inside `projects.rs` itself,
// the small pure parsers (`project_name_from_file_name`,
// `is_persistence_file_name`, `StorageFormat`) should move to
// refiners-core (main-session decision).

/// The storage format of a project — the opt-in toggle state. JSON is
/// the canonical default; DuckDB is the opt-in accelerator (no
/// dual-write).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageFormat {
    /// The canonical grid-JSON/OPFS path (`refiners_web::projects`).
    Json,
    /// The opt-in DuckDB-backed path (this module).
    DuckDb,
}

impl StorageFormat {
    /// The settings representation (round-trips [`StorageFormat::parse`]).
    pub fn as_str(&self) -> &'static str {
        match self {
            StorageFormat::Json => "json",
            StorageFormat::DuckDb => "duckdb",
        }
    }

    /// Parses the settings representation.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "json" => Some(StorageFormat::Json),
            "duckdb" => Some(StorageFormat::DuckDb),
            _ => None,
        }
    }
}

impl Default for StorageFormat {
    /// The canonical default for settings-load fallback: a missing or
    /// unparseable persisted toggle means JSON (the opt-in DuckDB path
    /// is never assumed).
    fn default() -> Self {
        StorageFormat::Json
    }
}

/// A display-ready project listing entry covering both storage formats,
/// so one panel can list JSON and DuckDB projects side by side.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectListingEntry {
    /// Display name (suffix stripped, normalized).
    pub name: String,
    /// File size in bytes.
    pub size_bytes: u64,
    /// `File.lastModified` (ms since the epoch).
    pub saved_at_ms: f64,
    /// Which storage format the file uses.
    pub format: StorageFormat,
}

/// Builds a listing entry from an OPFS root file name plus its metadata,
/// recognizing both storage formats. Returns `None` for files that are
/// not listable projects (history sidecars, foreign files).
///
/// The JSON arm reuses `refiners_web::projects`' own rules
/// (`is_project_file` / `project_display_name`) so the two formats
/// cannot drift apart; the DuckDB arm uses [`project_name_from_file_name`],
/// which additionally validates the base name (loading normalizes and
/// validates the same way). Display formatting of the entry (size,
/// saved-at) reuses `refiners_web::projects::format_saved_at` /
/// `format_project_info` at the call site.
pub fn listing_entry_from_file(
    file_name: &str,
    size_bytes: u64,
    saved_at_ms: f64,
) -> Option<ProjectListingEntry> {
    if let Some(name) = project_name_from_file_name(file_name) {
        return Some(ProjectListingEntry {
            name,
            size_bytes,
            saved_at_ms,
            format: StorageFormat::DuckDb,
        });
    }
    if refiners_web::projects::is_project_file(file_name) {
        return Some(ProjectListingEntry {
            name: refiners_web::projects::project_display_name(file_name),
            size_bytes,
            saved_at_ms,
            format: StorageFormat::Json,
        });
    }
    None
}

/// Inputs driving the save/load button state (all pure, host-testable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersistenceButtonInput {
    /// Whether a project is currently loaded (save only).
    pub project_loaded: bool,
    /// The project's storage format (the opt-in toggle state).
    pub format: StorageFormat,
    /// Whether the DuckDB engine initialized in this session.
    pub duckdb_available: bool,
    /// Whether OPFS is available in this browser.
    pub opfs_available: bool,
    /// Whether a save/load operation is in flight.
    pub busy: bool,
}

/// The resolved state of a save/load button: whether it is enabled
/// and, when disabled, why (surfaced as a tooltip by the UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonState {
    /// Whether the button is enabled.
    pub enabled: bool,
    /// Why the button is disabled, when it is.
    pub disabled_reason: Option<&'static str>,
}

impl ButtonState {
    fn enabled() -> Self {
        Self {
            enabled: true,
            disabled_reason: None,
        }
    }

    fn disabled(reason: &'static str) -> Self {
        Self {
            enabled: false,
            disabled_reason: Some(reason),
        }
    }
}

/// Resolves the save button state from the UI inputs. Disabled when
/// busy, when no project is loaded, when OPFS is unavailable, or when
/// the format is DuckDB but the engine did not initialize.
pub fn save_button_state(input: &PersistenceButtonInput) -> ButtonState {
    if input.busy {
        return ButtonState::disabled("operation in progress");
    }
    if !input.project_loaded {
        return ButtonState::disabled("no project loaded");
    }
    if !input.opfs_available {
        return ButtonState::disabled("OPFS unavailable");
    }
    if input.format == StorageFormat::DuckDb && !input.duckdb_available {
        return ButtonState::disabled("DuckDB engine unavailable");
    }
    ButtonState::enabled()
}

/// Resolves the load button state from the UI inputs. Disabled when
/// busy, when OPFS is unavailable, or when the format is DuckDB but
/// the engine did not initialize. (Loading needs no loaded project.)
pub fn load_button_state(input: &PersistenceButtonInput) -> ButtonState {
    if input.busy {
        return ButtonState::disabled("operation in progress");
    }
    if !input.opfs_available {
        return ButtonState::disabled("OPFS unavailable");
    }
    if input.format == StorageFormat::DuckDb && !input.duckdb_available {
        return ButtonState::disabled("DuckDB engine unavailable");
    }
    ButtonState::enabled()
}

// ----- grid -> rows / meta (save-side shaping, pure) -----

/// Encodes one cell value as [`CellDto`] JSON text. Non-finite numbers
/// are rejected (see the module docs' fidelity limitations).
fn encode_cell(value: &CellValue, row: usize, col: usize) -> Result<String, PersistenceError> {
    match value {
        CellValue::Null => Ok("\"null\"".to_string()),
        CellValue::Boolean(true) => Ok("{\"boolean\":true}".to_string()),
        CellValue::Boolean(false) => Ok("{\"boolean\":false}".to_string()),
        CellValue::Number(n) if n.is_finite() => {
            let mut out = Vec::with_capacity(24);
            out.extend_from_slice(b"{\"number\":");
            serde_json::to_writer(&mut out, n)
                .map_err(|e| PersistenceError::EncodeFailed(e.to_string()))?;
            out.push(b'}');
            // serde_json::to_writer emits valid ASCII/UTF-8.
            String::from_utf8(out).map_err(|e| PersistenceError::EncodeFailed(e.to_string()))
        }
        CellValue::Number(_) => Err(PersistenceError::NonFiniteNumber { row, col }),
        CellValue::String(s) => encode_tagged_str("{\"string\":", s),
        CellValue::Date(iso) => encode_tagged_str("{\"date\":", iso),
        CellValue::Error(msg) => encode_tagged_str("{\"error\":", msg),
    }
}

/// Encodes `{"<tag>":"<json-escaped value>"}` into a single pre-sized buffer.
fn encode_tagged_str(prefix: &str, value: &str) -> Result<String, PersistenceError> {
    let mut out = Vec::with_capacity(prefix.len() + value.len() + 3);
    out.extend_from_slice(prefix.as_bytes());
    serde_json::to_writer(&mut out, value)
        .map_err(|e| PersistenceError::EncodeFailed(e.to_string()))?;
    out.push(b'}');
    // serde_json::to_writer emits valid UTF-8 and prefix/'}' are ASCII.
    String::from_utf8(out).map_err(|e| PersistenceError::EncodeFailed(e.to_string()))
}

/// Shapes a grid into long-format cell rows for the `"cells"` table.
///
/// Fail-fast: a non-finite number anywhere rejects the whole save
/// before any statement is sent. Recon and extended data ride along as
/// their existing JSON shapes.
pub fn persistence_rows(grid: &Grid) -> Result<Vec<PersistenceRow>, PersistenceError> {
    let mut rows = Vec::with_capacity(grid.len() * grid.column_model().len());
    for (row_idx, row) in grid.rows().iter().enumerate() {
        for (col_idx, cell) in row.cells().iter().enumerate() {
            rows.push(PersistenceRow {
                row_idx,
                col_idx,
                value_json: encode_cell(cell.value(), row_idx, col_idx)?,
                recon_json: cell
                    .recon()
                    .map(|r| r.to_json().to_string()),
                ext_json: cell
                    .ext_data()
                    .map(|e| e.to_json().to_string()),
            });
        }
    }
    Ok(rows)
}

/// Builds the meta record for a grid saved with an optional history
/// blob.
pub fn persistence_meta(grid: &Grid, history_json: Option<&str>) -> PersistenceMeta {
    PersistenceMeta {
        format_version: PERSISTENCE_FORMAT_VERSION,
        engine_version: PERSISTENCE_ENGINE_VERSION.to_string(),
        row_count: grid.len(),
        columns: grid.column_model().names().to_vec(),
        key_column_index: grid.column_model().key_column_index(),
        mode: grid.mode(),
        history_json: history_json.map(str::to_string),
    }
}

/// The meta table's key/JSON-text rows for a meta record. Values are
/// JSON text (numbers as bare digits, strings/arrays as JSON), so the
/// VARCHAR column stores exactly what [`parse_persistence_meta`]
/// expects back.
pub fn meta_rows(meta: &PersistenceMeta) -> Vec<(String, String)> {
    let mode = match meta.mode {
        GridMode::Rows => "rows",
        GridMode::Records => "records",
    };
    let mut rows = Vec::with_capacity(6 + usize::from(meta.history_json.is_some()));
    rows.push(("format_version".to_string(), meta.format_version.to_string()));
    rows.push((
        "engine_version".to_string(),
        serde_json::to_string(&meta.engine_version).expect("string serialization cannot fail"),
    ));
    rows.push(("row_count".to_string(), meta.row_count.to_string()));
    rows.push((
        "columns".to_string(),
        serde_json::to_string(&meta.columns).expect("string vec serialization cannot fail"),
    ));
    rows.push((
        "key_column_index".to_string(),
        meta.key_column_index.to_string(),
    ));
    rows.push((
        "mode".to_string(),
        serde_json::to_string(mode).expect("string serialization cannot fail"),
    ));
    if let Some(history) = &meta.history_json {
        rows.push((
            "history_json".to_string(),
            serde_json::to_string(history).expect("string serialization cannot fail"),
        ));
    }
    rows
}

// ----- SQL generation (module-generated only; fixed table names) -----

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

/// Appends one `PersistenceRow` VALUES tuple directly into `out` using
/// `super::write_escaped_literal` (zero per-cell heap allocations).
fn write_persistence_row_tuple(out: &mut String, r: &PersistenceRow) {
    use fmt::Write;
    let _ = write!(out, "({}, {}, ", r.row_idx, r.col_idx);
    super::write_escaped_literal(out, &r.value_json);
    out.push_str(", ");
    match r.recon_json.as_deref() {
        Some(recon) => super::write_escaped_literal(out, recon),
        None => out.push_str("NULL"),
    }
    out.push_str(", ");
    match r.ext_json.as_deref() {
        Some(ext) => super::write_escaped_literal(out, ext),
        None => out.push_str("NULL"),
    }
    out.push(')');
}

/// Appends the DDL statements creating (or replacing) the persistence tables.
fn append_persistence_schema_sql(out: &mut Vec<String>) {
    let mut cells_ddl = String::with_capacity(140 + CELLS_TABLE.len());
    cells_ddl.push_str("CREATE OR REPLACE TABLE ");
    write_escaped_identifier(&mut cells_ddl, CELLS_TABLE);
    cells_ddl.push_str(
        " (\"row_idx\" INTEGER, \"col_idx\" INTEGER, \"value\" VARCHAR, \"recon\" VARCHAR, \"ext\" VARCHAR);",
    );

    let mut meta_ddl = String::with_capacity(72 + META_TABLE.len());
    meta_ddl.push_str("CREATE OR REPLACE TABLE ");
    write_escaped_identifier(&mut meta_ddl, META_TABLE);
    meta_ddl.push_str(" (\"key\" VARCHAR, \"value\" VARCHAR);");

    out.push(cells_ddl);
    out.push(meta_ddl);
}

/// The DDL statements creating (or replacing) the persistence tables.
pub fn persistence_schema_sql() -> Vec<String> {
    let mut out = Vec::with_capacity(2);
    append_persistence_schema_sql(&mut out);
    out
}

/// Streams batched cell INSERT statements directly into `out`, packed
/// under [`super::MAX_LOAD_STATEMENT_LEN`] with a single reusable row
/// buffer (exact same splitting behavior as `super::pack_statements`).
fn append_persistence_insert_sql(out: &mut Vec<String>, rows: &[PersistenceRow]) {
    if rows.is_empty() {
        return;
    }
    let mut prefix = String::with_capacity(76 + CELLS_TABLE.len());
    prefix.push_str("INSERT INTO ");
    write_escaped_identifier(&mut prefix, CELLS_TABLE);
    prefix.push_str(" (\"row_idx\", \"col_idx\", \"value\", \"recon\", \"ext\") VALUES ");

    let est_bytes: usize = rows
        .iter()
        .map(|r| {
            r.value_json.len()
                + r.recon_json.as_deref().map_or(4, |s| s.len() + 2)
                + r.ext_json.as_deref().map_or(4, |s| s.len() + 2)
                + 18
        })
        .sum();
    let total_est = prefix.len().saturating_add(est_bytes).saturating_add(2);
    let est_stmt_cap = total_est.min(super::MAX_LOAD_STATEMENT_LEN);
    out.reserve(total_est.div_ceil(super::MAX_LOAD_STATEMENT_LEN).max(1));

    let mut current = String::with_capacity(est_stmt_cap);
    current.push_str(&prefix);
    let mut row_buf = String::with_capacity(128);
    let mut in_statement = 0usize;

    for r in rows {
        row_buf.clear();
        write_persistence_row_tuple(&mut row_buf, r);

        let added = row_buf.len() + usize::from(in_statement > 0);
        // +1 accounts for the terminating ';'.
        if in_statement > 0 && current.len() + added + 1 > super::MAX_LOAD_STATEMENT_LEN {
            current.push(';');
            let next_cap = est_stmt_cap.max(prefix.len().saturating_add(row_buf.len()).saturating_add(2));
            out.push(std::mem::replace(
                &mut current,
                String::with_capacity(next_cap),
            ));
            current.push_str(&prefix);
            in_statement = 0;
        }
        if in_statement > 0 {
            current.push(',');
        }
        current.push_str(&row_buf);
        in_statement += 1;
    }
    if in_statement > 0 {
        current.push(';');
        out.push(current);
    }
}

/// The batched INSERT statements loading cell rows, packed under
/// [`super::MAX_LOAD_STATEMENT_LEN`] matching `pack_statements`.
/// JSON text goes through `super::write_escaped_literal` (apostrophes
/// doubled — validated against the DuckDB CLI).
pub fn persistence_insert_sql(rows: &[PersistenceRow]) -> Vec<String> {
    let mut out = Vec::new();
    append_persistence_insert_sql(&mut out, rows);
    out
}

/// Streams batched meta INSERT statements directly into `out`, packed
/// under [`super::MAX_LOAD_STATEMENT_LEN`] with a single reusable row
/// buffer (exact same splitting behavior as `super::pack_statements`).
fn append_persistence_meta_insert_sql(out: &mut Vec<String>, meta: &PersistenceMeta) {
    let rows = meta_rows(meta);
    if rows.is_empty() {
        return;
    }
    let mut prefix = String::with_capacity(48 + META_TABLE.len());
    prefix.push_str("INSERT INTO ");
    write_escaped_identifier(&mut prefix, META_TABLE);
    prefix.push_str(" (\"key\", \"value\") VALUES ");

    let est_bytes: usize = rows
        .iter()
        .map(|(k, v)| k.len() + v.len() + 9)
        .sum();
    let total_est = prefix.len().saturating_add(est_bytes).saturating_add(2);
    let est_stmt_cap = total_est.min(super::MAX_LOAD_STATEMENT_LEN);
    out.reserve(total_est.div_ceil(super::MAX_LOAD_STATEMENT_LEN).max(1));

    let mut current = String::with_capacity(est_stmt_cap);
    current.push_str(&prefix);
    let mut row_buf = String::with_capacity(128);
    let mut in_statement = 0usize;

    for (k, v) in &rows {
        row_buf.clear();
        row_buf.push('(');
        super::write_escaped_literal(&mut row_buf, k);
        row_buf.push_str(", ");
        super::write_escaped_literal(&mut row_buf, v);
        row_buf.push(')');

        let added = row_buf.len() + usize::from(in_statement > 0);
        // +1 accounts for the terminating ';'.
        if in_statement > 0 && current.len() + added + 1 > super::MAX_LOAD_STATEMENT_LEN {
            current.push(';');
            let next_cap = est_stmt_cap.max(prefix.len().saturating_add(row_buf.len()).saturating_add(2));
            out.push(std::mem::replace(
                &mut current,
                String::with_capacity(next_cap),
            ));
            current.push_str(&prefix);
            in_statement = 0;
        }
        if in_statement > 0 {
            current.push(',');
        }
        current.push_str(&row_buf);
        in_statement += 1;
    }
    if in_statement > 0 {
        current.push(';');
        out.push(current);
    }
}

/// The batched INSERT statements loading the meta rows.
pub fn persistence_meta_insert_sql(meta: &PersistenceMeta) -> Vec<String> {
    let mut out = Vec::new();
    append_persistence_meta_insert_sql(&mut out, meta);
    out
}

/// The SELECT reading all cell rows back, in grid order.
pub fn persistence_select_sql() -> String {
    let mut out = String::with_capacity(104 + CELLS_TABLE.len());
    out.push_str("SELECT \"row_idx\", \"col_idx\", \"value\", \"recon\", \"ext\" FROM ");
    write_escaped_identifier(&mut out, CELLS_TABLE);
    out.push_str(" ORDER BY \"row_idx\", \"col_idx\"");
    out
}

/// The SELECT reading the meta rows back.
pub fn persistence_meta_select_sql() -> String {
    let mut out = String::with_capacity(32 + META_TABLE.len());
    out.push_str("SELECT \"key\", \"value\" FROM ");
    write_escaped_identifier(&mut out, META_TABLE);
    out
}

/// The full statement list for a save: one transaction wrapping the
/// schema, cell inserts and meta inserts (atomicity — see the module
/// docs).
pub fn persistence_save_statements(rows: &[PersistenceRow], meta: &PersistenceMeta) -> Vec<String> {
    let mut statements = Vec::with_capacity(5);
    statements.push(BEGIN_STATEMENT.to_string());
    append_persistence_schema_sql(&mut statements);
    append_persistence_insert_sql(&mut statements, rows);
    append_persistence_meta_insert_sql(&mut statements, meta);
    statements.push(COMMIT_STATEMENT.to_string());
    statements
}

// ----- load-side parsing (untrusted input, pure) -----

/// Byte budget shared by both parse entry points (mirrors
/// `parse_grid`'s use of `MAX_IMPORT_BYTES`).
fn check_byte_budget(len: usize) -> Result<(), PersistenceError> {
    if len > MAX_IMPORT_BYTES {
        return Err(PersistenceError::BudgetExceeded {
            what: "bytes",
            limit: MAX_IMPORT_BYTES,
            got: len,
        });
    }
    Ok(())
}

/// Parses a JSON value as a usize meta number.
fn meta_usize(value: &Value, key: &'static str) -> Result<usize, PersistenceError> {
    value
        .as_u64()
        .map(|v| v as usize)
        .ok_or_else(|| PersistenceError::BadMetaValue {
            key,
            reason: "expected a non-negative integer".to_string(),
        })
}

/// Parses a meta value string as JSON.
fn meta_json_value(value: &str, key: &'static str) -> Result<Value, PersistenceError> {
    serde_json::from_str(value).map_err(|e| PersistenceError::BadMetaValue {
        key,
        reason: format!("value is not valid JSON: {e}"),
    })
}

/// Validates the budget invariants of a meta record (also re-checked
/// by [`grid_from_persistence`] for defense in depth).
fn check_meta_budgets(meta: &PersistenceMeta) -> Result<(), PersistenceError> {
    if meta.row_count > MAX_IMPORT_ROWS {
        return Err(PersistenceError::BudgetExceeded {
            what: "rows",
            limit: MAX_IMPORT_ROWS,
            got: meta.row_count,
        });
    }
    if meta.columns.is_empty() || meta.columns.len() > MAX_COLUMNS {
        return Err(PersistenceError::BudgetExceeded {
            what: "columns",
            limit: MAX_COLUMNS,
            got: meta.columns.len(),
        });
    }
    let cells = (meta.row_count as u64) * (meta.columns.len() as u64);
    if cells > MAX_TOTAL_CELLS {
        return Err(PersistenceError::BudgetExceeded {
            what: "cells",
            limit: MAX_TOTAL_CELLS as usize,
            got: cells as usize,
        });
    }
    if meta.key_column_index >= meta.columns.len() {
        return Err(PersistenceError::BadMetaValue {
            key: "key_column_index",
            reason: format!(
                "index {} is outside {} columns",
                meta.key_column_index,
                meta.columns.len()
            ),
        });
    }
    Ok(())
}

/// Looks up a required meta key.
fn meta_get<'a>(
    map: &'a std::collections::HashMap<String, String>,
    key: &'static str,
) -> Result<&'a str, PersistenceError> {
    map.get(key)
        .map(String::as_str)
        .ok_or(PersistenceError::MissingMetaKey(key))
}

/// Parses the meta SELECT result (`[{"key": …, "value": …}, …]`, where
/// `value` is a string holding JSON text) into a validated
/// [`PersistenceMeta`]. Unknown keys are ignored for forward
/// compatibility; required keys, budgets and the format version are
/// enforced.
pub fn parse_persistence_meta(json: &str) -> Result<PersistenceMeta, PersistenceError> {
    check_byte_budget(json.len())?;
    let value: Value =
        serde_json::from_str(json).map_err(|e| PersistenceError::InvalidJson(e.to_string()))?;
    let rows = value
        .as_array()
        .ok_or_else(|| PersistenceError::InvalidJson("expected a JSON array of meta rows".to_string()))?;
    let mut map: std::collections::HashMap<String, String> =
        std::collections::HashMap::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let obj = row
            .as_object()
            .ok_or(PersistenceError::BadFieldType {
                index,
                field: "meta row",
            })?;
        let key = obj
            .get("key")
            .and_then(Value::as_str)
            .ok_or(PersistenceError::BadFieldType {
                index,
                field: "key",
            })?;
        let val = obj
            .get("value")
            .and_then(Value::as_str)
            .ok_or(PersistenceError::BadFieldType {
                index,
                field: "value",
            })?;
        if map.insert(key.to_string(), val.to_string()).is_some() {
            return Err(PersistenceError::DuplicateMetaKey(key.to_string()));
        }
    }

    let format_version = meta_json_value(meta_get(&map, "format_version")?, "format_version")?
        .as_u64()
        .ok_or(PersistenceError::BadMetaValue {
            key: "format_version",
            reason: "expected a non-negative integer".to_string(),
        })?;
    if format_version != PERSISTENCE_FORMAT_VERSION as u64 {
        return Err(PersistenceError::UnsupportedFormatVersion {
            found: format_version,
            supported: PERSISTENCE_FORMAT_VERSION as u64,
        });
    }
    let engine_version = match meta_json_value(meta_get(&map, "engine_version")?, "engine_version")? {
        Value::String(s) => s,
        _ => {
            return Err(PersistenceError::BadMetaValue {
                key: "engine_version",
                reason: "expected a JSON string".to_string(),
            })
        }
    };
    let row_count = meta_usize(
        &meta_json_value(meta_get(&map, "row_count")?, "row_count")?,
        "row_count",
    )?;
    let columns = match meta_json_value(meta_get(&map, "columns")?, "columns")? {
        Value::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_string).ok_or_else(|| {
                    PersistenceError::BadMetaValue {
                        key: "columns",
                        reason: "expected an array of strings".to_string(),
                    }
                })
            })
            .collect::<Result<Vec<String>, PersistenceError>>()?,
        _ => {
            return Err(PersistenceError::BadMetaValue {
                key: "columns",
                reason: "expected a JSON array".to_string(),
            })
        }
    };
    let key_column_index = meta_usize(
        &meta_json_value(meta_get(&map, "key_column_index")?, "key_column_index")?,
        "key_column_index",
    )?;
    let mode = match meta_json_value(meta_get(&map, "mode")?, "mode")? {
        Value::String(s) if s == "rows" => GridMode::Rows,
        Value::String(s) if s == "records" => GridMode::Records,
        _ => {
            return Err(PersistenceError::BadMetaValue {
                key: "mode",
                reason: "expected \"rows\" or \"records\"".to_string(),
            })
        }
    };
    let history_json = match map.get("history_json") {
        Some(raw) => match meta_json_value(raw, "history_json")? {
            Value::String(s) => Some(s),
            _ => {
                return Err(PersistenceError::BadMetaValue {
                    key: "history_json",
                    reason: "expected a JSON string".to_string(),
                })
            }
        },
        None => None,
    };

    let meta = PersistenceMeta {
        format_version: PERSISTENCE_FORMAT_VERSION,
        engine_version,
        row_count,
        columns,
        key_column_index,
        mode,
        history_json,
    };
    check_meta_budgets(&meta)?;
    Ok(meta)
}

/// Parses the cells SELECT result (`[{"row_idx": …, "col_idx": …,
/// "value": …, "recon": …, "ext": …}, …]`) into typed rows, sorted by
/// (row, col). Validates structure, index bounds against `meta` and
/// cell uniqueness; value/recon/ext decoding happens in
/// [`grid_from_persistence`] so errors carry cell context. Missing
/// `recon`/`ext` fields are treated as NULL (they are semantically
/// optional); `value` is required.
pub fn parse_persistence_rows(
    json: &str,
    meta: &PersistenceMeta,
) -> Result<Vec<PersistenceRow>, PersistenceError> {
    check_byte_budget(json.len())?;
    let value: Value =
        serde_json::from_str(json).map_err(|e| PersistenceError::InvalidJson(e.to_string()))?;
    let items = value.as_array().ok_or_else(|| {
        PersistenceError::InvalidJson("expected a JSON array of cell rows".to_string())
    })?;
    let mut rows: Vec<PersistenceRow> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or(PersistenceError::BadFieldType {
                index,
                field: "cell row",
            })?;
        let index_field = |field: &'static str| -> Result<usize, PersistenceError> {
            let raw = obj
                .get(field)
                .ok_or(PersistenceError::MissingField { index, field })?;
            raw.as_u64()
                .map(|v| v as usize)
                .ok_or(PersistenceError::BadIndex { index, field })
        };
        let row_idx = index_field("row_idx")?;
        let col_idx = index_field("col_idx")?;
        if row_idx >= meta.row_count {
            return Err(PersistenceError::RowOutOfBounds {
                row: row_idx,
                len: meta.row_count,
            });
        }
        if col_idx >= meta.columns.len() {
            return Err(PersistenceError::ColumnOutOfBounds {
                col: col_idx,
                len: meta.columns.len(),
            });
        }
        let value_json = obj
            .get("value")
            .ok_or(PersistenceError::MissingField {
                index,
                field: "value",
            })?
            .as_str()
            .ok_or(PersistenceError::BadFieldType {
                index,
                field: "value",
            })?
            .to_string();
        let optional_text = |field: &'static str| -> Result<Option<String>, PersistenceError> {
            match obj.get(field) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.clone())),
                Some(_) => Err(PersistenceError::BadFieldType { index, field }),
            }
        };
        rows.push(PersistenceRow {
            row_idx,
            col_idx,
            value_json,
            recon_json: optional_text("recon")?,
            ext_json: optional_text("ext")?,
        });
    }
    rows.sort_by_key(|r| (r.row_idx, r.col_idx));
    for pair in rows.windows(2) {
        if pair[0].row_idx == pair[1].row_idx && pair[0].col_idx == pair[1].col_idx {
            return Err(PersistenceError::DuplicateCell {
                row: pair[0].row_idx,
                col: pair[0].col_idx,
            });
        }
    }
    Ok(rows)
}

/// Decodes one cell's value JSON text back into a [`CellValue`]
/// through the tagged [`CellDto`] enum (strict date validation for
/// untrusted input).
fn decode_cell(json: &str) -> Result<CellValue, String> {
    let dto: CellDto = serde_json::from_str(json).map_err(|e| e.to_string())?;
    match dto {
        CellDto::Null => Ok(CellValue::Null),
        CellDto::String(s) => Ok(CellValue::String(s)),
        CellDto::Number(n) => Ok(CellValue::Number(n)),
        CellDto::Boolean(b) => Ok(CellValue::Boolean(b)),
        CellDto::Date(iso) => CellValue::date(&iso).map_err(|e| e.to_string()),
        CellDto::Error(msg) => Ok(CellValue::Error(msg)),
    }
}

/// Reconstructs a [`Grid`] from parsed cell rows and meta.
///
/// Defense in depth: meta budgets are re-checked, row/col bounds and
/// uniqueness are re-verified, and the cell count must equal
/// rows × columns exactly — sorted, unique, in-bounds rows with the
/// exact count cover every cell precisely once. All decoding errors
/// carry cell context. The history blob is passed through untouched
/// (its validation belongs to the history restore path).
pub fn grid_from_persistence(
    rows: &[PersistenceRow],
    meta: &PersistenceMeta,
) -> Result<Grid, PersistenceError> {
    check_meta_budgets(meta)?;
    let col_count = meta.columns.len();
    // Safe after check_meta_budgets: row_count ≤ MAX_IMPORT_ROWS and
    // col_count ≤ MAX_COLUMNS, so the product cannot overflow usize.
    let expected = meta.row_count * col_count;
    if rows.len() != expected {
        return Err(PersistenceError::IncompleteGrid {
            expected,
            got: rows.len(),
        });
    }
    let mut sorted: Vec<&PersistenceRow> = rows.iter().collect();
    sorted.sort_by_key(|r| (r.row_idx, r.col_idx));
    for pair in sorted.windows(2) {
        if pair[0].row_idx == pair[1].row_idx && pair[0].col_idx == pair[1].col_idx {
            return Err(PersistenceError::DuplicateCell {
                row: pair[0].row_idx,
                col: pair[0].col_idx,
            });
        }
    }
    for r in &sorted {
        if r.row_idx >= meta.row_count {
            return Err(PersistenceError::RowOutOfBounds {
                row: r.row_idx,
                len: meta.row_count,
            });
        }
        if r.col_idx >= col_count {
            return Err(PersistenceError::ColumnOutOfBounds {
                col: r.col_idx,
                len: col_count,
            });
        }
    }

    let mut grid_rows: Vec<Vec<Cell>> = (0..meta.row_count)
        .map(|_| (0..col_count).map(|_| Cell::new(CellValue::Null)).collect())
        .collect();
    for r in sorted {
        let value = decode_cell(&r.value_json).map_err(|reason| PersistenceError::BadCellValue {
            row: r.row_idx,
            col: r.col_idx,
            reason,
        })?;
        let mut cell = Cell::new(value);
        if let Some(recon_json) = &r.recon_json {
            let recon_value: Value = serde_json::from_str(recon_json).map_err(|e| {
                PersistenceError::BadRecon {
                    row: r.row_idx,
                    col: r.col_idx,
                    reason: e.to_string(),
                }
            })?;
            let recon = Recon::from_json(&recon_value).map_err(|e| PersistenceError::BadRecon {
                row: r.row_idx,
                col: r.col_idx,
                reason: e.to_string(),
            })?;
            cell.set_recon(Some(recon));
        }
        if let Some(ext_json) = &r.ext_json {
            let ext_value: Value = serde_json::from_str(ext_json).map_err(|e| {
                PersistenceError::BadExtData {
                    row: r.row_idx,
                    col: r.col_idx,
                    reason: e.to_string(),
                }
            })?;
            let ext = CellExtData::from_json(&ext_value).map_err(|e| PersistenceError::BadExtData {
                row: r.row_idx,
                col: r.col_idx,
                reason: e.to_string(),
            })?;
            cell.set_ext_data(Some(ext));
        }
        grid_rows[r.row_idx][r.col_idx] = cell;
    }

    let rows: Vec<Row> = grid_rows.into_iter().map(Row::new).collect();
    let mut column_model =
        ColumnModel::new(meta.columns.clone()).map_err(PersistenceError::Core)?;
    column_model
        .set_key_column_index(meta.key_column_index)
        .map_err(PersistenceError::Core)?;
    let mut grid = Grid::with_rows(column_model, rows).map_err(PersistenceError::Core)?;
    grid.set_mode(meta.mode);
    Ok(grid)
}

// ----- wasm32 executors + host stubs -----

/// Saves a project as a DuckDB database file in OPFS: opens the
/// separate persistent instance on its native `opfs://` path, writes
/// the grid and meta inside one transaction, then checkpoints, flushes
/// and closes. A failed save rolls back and leaves any previously saved
/// file untouched.
///
/// Host targets: name validation, row shaping (including the
/// non-finite-number fail-fast) and SQL generation all still run,
/// then reports [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn save_project_db(
    grid: &Grid,
    history_json: Option<&str>,
    name: &str,
) -> Result<(), DuckDbError> {
    let name = normalize_project_name(name).map_err(persist_err)?;
    let rows = persistence_rows(grid).map_err(persist_err)?;
    let meta = persistence_meta(grid, history_json);
    let statements = persistence_save_statements(&rows, &meta);

    bindings::open_persistent_db_for_save(&name)
        .await
        .map_err(DuckDbError::Failed)?;
    let run_result: Result<(), DuckDbError> = async {
        let max_statements = super::MAX_STATEMENTS_PER_BATCH.max(1);
        let max_bytes = super::MAX_BATCH_BYTES.max(1);
        let mut start = 0usize;
        while start < statements.len() {
            let mut end = start;
            let mut chunk_bytes = 0usize;
            while end < statements.len() {
                let stmt_len = statements[end].len();
                if end > start
                    && (end - start >= max_statements
                        || chunk_bytes.saturating_add(stmt_len) > max_bytes)
                {
                    break;
                }
                chunk_bytes = chunk_bytes.saturating_add(stmt_len);
                end += 1;
            }
            let json = serde_json::to_string(&statements[start..end]).map_err(|e| {
                DuckDbError::Failed(format!("failed to serialize batch: {e}"))
            })?;
            bindings::run_persistent_batch(&json)
                .await
                .map_err(DuckDbError::Failed)?;
            start = end;
        }
        Ok(())
    }
    .await;
    // Close either way; only a successful run persists (the glue rolls
    // back the transaction on 'save-failed', leaving prior files
    // untouched).
    let mode = if run_result.is_ok() {
        "save-ok"
    } else {
        "save-failed"
    };
    let close_result = bindings::close_persistent_db(mode)
        .await
        .map_err(DuckDbError::Failed);
    run_result?;
    close_result?;
    Ok(())
}

/// Host stub: validates and plans, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn save_project_db(
    grid: &Grid,
    history_json: Option<&str>,
    name: &str,
) -> Result<(), DuckDbError> {
    let _ = normalize_project_name(name).map_err(persist_err)?;
    let rows = persistence_rows(grid).map_err(persist_err)?;
    let meta = persistence_meta(grid, history_json);
    let statements = persistence_save_statements(&rows, &meta);
    for statement in &statements {
        // Same guard as `load_grid`: planned statements may legitimately
        // exceed the ad-hoc query length cap, so only the
        // single-statement heuristic applies.
        if super::has_stacked_statements(statement) {
            return Err(DuckDbError::Failed(
                "planned persistence statement failed the single-statement check".to_string(),
            ));
        }
    }
    Err(DuckDbError::Unavailable)
}

/// Loads a project from its OPFS DuckDB file: opens the persistent
/// instance (native, or VFS fallback after copying the file in),
/// reads the cells and meta tables, closes, then reconstructs the
/// grid through the validated pure path. The history blob is returned
/// verbatim for the caller's history restore path.
///
/// Host targets: name validation and SQL generation still run, then
/// reports [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn load_project_db(name: &str) -> Result<LoadedProjectDb, DuckDbError> {
    let name = normalize_project_name(name).map_err(persist_err)?;
    bindings::open_persistent_db_for_load(&name)
        .await
        .map_err(DuckDbError::Failed)?;
    let run_result: Result<(String, String), DuckDbError> = async {
        let cells_json = bindings::run_persistent(&persistence_select_sql())
            .await
            .map_err(DuckDbError::Failed)?;
        let meta_json = bindings::run_persistent(&persistence_meta_select_sql())
            .await
            .map_err(DuckDbError::Failed)?;
        Ok((cells_json, meta_json))
    }
    .await;
    let close_result = bindings::close_persistent_db("load")
        .await
        .map_err(DuckDbError::Failed);
    let (cells_json, meta_json) = run_result?;
    close_result?;
    let meta = parse_persistence_meta(&meta_json).map_err(persist_err)?;
    let rows = parse_persistence_rows(&cells_json, &meta).map_err(persist_err)?;
    let grid = grid_from_persistence(&rows, &meta).map_err(persist_err)?;
    Ok(LoadedProjectDb {
        grid,
        history_json: meta.history_json,
    })
}

/// Host stub: validates and plans, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn load_project_db(name: &str) -> Result<LoadedProjectDb, DuckDbError> {
    let _ = normalize_project_name(name).map_err(persist_err)?;
    for sql in [persistence_select_sql(), persistence_meta_select_sql()] {
        super::validate_query(&sql).map_err(DuckDbError::InvalidSql)?;
    }
    Err(DuckDbError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use refiners_core::ReconJudgment;

    /// Builds a grid from explicit cells (so recon/ext data can be
    /// attached), with key column and mode set.
    fn grid_with_cells(
        names: &[&str],
        rows: Vec<Vec<Cell>>,
        key: usize,
        mode: GridMode,
    ) -> Grid {
        let mut cm = ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap();
        cm.set_key_column_index(key).unwrap();
        let rows = rows.into_iter().map(Row::new).collect();
        let mut g = Grid::with_rows(cm, rows).unwrap();
        g.set_mode(mode);
        g
    }

    fn cell(value: CellValue) -> Cell {
        Cell::new(value)
    }

    fn matched_recon() -> Recon {
        Recon {
            judgment: ReconJudgment::Matched,
            ..Recon::new("test-service")
        }
    }

    fn sample_ext() -> CellExtData {
        let mut ext = CellExtData::new();
        ext.insert("prop-1", CellValue::string("fetched"));
        ext
    }

    /// Simulates the cells SELECT result JSON for typed rows (VARCHAR
    /// columns arrive as JSON strings, NULLs as null — the shape
    /// validated against the DuckDB CLI).
    fn cells_select_json(rows: &[PersistenceRow]) -> String {
        let items: Vec<Value> = rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "row_idx": r.row_idx,
                    "col_idx": r.col_idx,
                    "value": r.value_json,
                    "recon": r.recon_json,
                    "ext": r.ext_json,
                })
            })
            .collect();
        serde_json::to_string(&items).unwrap()
    }

    /// Simulates the meta SELECT result JSON for a meta record.
    fn meta_select_json(meta: &PersistenceMeta) -> String {
        let items: Vec<Value> = meta_rows(meta)
            .iter()
            .map(|(k, v)| serde_json::json!({ "key": k, "value": v }))
            .collect();
        serde_json::to_string(&items).unwrap()
    }

    // ----- save-side shaping -----

    #[test]
    fn persistence_rows_shapes_each_cell_kind() {
        let g = grid_with_cells(
            &["a", "b", "c", "d", "e", "f"],
            vec![vec![
                cell(CellValue::Null),
                cell(CellValue::string("O'Brien")),
                cell(CellValue::number(3.5)),
                cell(CellValue::boolean(true)),
                cell(CellValue::date("2026-01-02T03:04:05Z").unwrap()),
                cell(CellValue::error("boom")),
            ]],
            0,
            GridMode::Rows,
        );
        let rows = persistence_rows(&g).unwrap();
        assert_eq!(rows.len(), 6);
        // CellDto is serde's externally-tagged enum, lowercased.
        assert_eq!(rows[0].value_json, "\"null\"");
        assert_eq!(rows[1].value_json, "{\"string\":\"O'Brien\"}");
        assert_eq!(rows[2].value_json, "{\"number\":3.5}");
        assert_eq!(rows[3].value_json, "{\"boolean\":true}");
        assert_eq!(
            rows[4].value_json,
            "{\"date\":\"2026-01-02T03:04:05Z\"}"
        );
        assert_eq!(rows[5].value_json, "{\"error\":\"boom\"}");
        assert!(rows.iter().all(|r| r.recon_json.is_none() && r.ext_json.is_none()));
        assert_eq!(rows[2].row_idx, 0);
        assert_eq!(rows[2].col_idx, 2);
    }

    // persistence rows carries recon and ext data
    #[test]
    fn persist_rows_carries_recon_and_ext_data() {
        let mut c = cell(CellValue::string("x"));
        c.set_recon(Some(matched_recon()));
        c.set_ext_data(Some(sample_ext()));
        let g = grid_with_cells(&["a"], vec![vec![c]], 0, GridMode::Rows);
        let rows = persistence_rows(&g).unwrap();
        assert_eq!(rows.len(), 1);
        let recon_json = rows[0].recon_json.as_deref().unwrap();
        assert!(recon_json.contains("\"matched\""));
        let ext_json = rows[0].ext_json.as_deref().unwrap();
        assert!(ext_json.contains("prop-1"));
    }

    // persistence rows rejects non finite numbers
    #[test]
    fn persist_rows_rej_non_finite_nums() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let g = grid_with_cells(
                &["a", "b"],
                vec![vec![cell(CellValue::number(1.0)), cell(CellValue::number(bad))]],
                0,
                GridMode::Rows,
            );
            assert_eq!(
                persistence_rows(&g),
                Err(PersistenceError::NonFiniteNumber { row: 0, col: 1 })
            );
        }
    }

    #[test]
    fn persistence_meta_captures_grid_shape() {
        let g = grid_with_cells(
            &["x", "y"],
            vec![vec![cell(CellValue::Null), cell(CellValue::Null)]],
            1,
            GridMode::Records,
        );
        let meta = persistence_meta(&g, Some("{\"past\":[]}"));
        assert_eq!(meta.format_version, PERSISTENCE_FORMAT_VERSION);
        assert_eq!(meta.engine_version, PERSISTENCE_ENGINE_VERSION);
        assert_eq!(meta.row_count, 1);
        assert_eq!(meta.columns, vec!["x".to_string(), "y".to_string()]);
        assert_eq!(meta.key_column_index, 1);
        assert_eq!(meta.mode, GridMode::Records);
        assert_eq!(meta.history_json.as_deref(), Some("{\"past\":[]}"));
        // Without a history blob the key is absent from the rows.
        let no_history = persistence_meta(&g, None);
        assert!(!meta_rows(&no_history)
            .iter()
            .any(|(k, _)| k == "history_json"));
    }

    // ----- load-side parsing: round-trips -----

    #[test]
    fn meta_round_trips_through_select_json() {
        let g = grid_with_cells(
            &["x", "y"],
            vec![
                vec![cell(CellValue::string("a")), cell(CellValue::number(1.0))],
                vec![cell(CellValue::Null), cell(CellValue::boolean(false))],
            ],
            1,
            GridMode::Records,
        );
        let meta = persistence_meta(&g, Some("{\"past\":[],\"future\":[]}"));
        let parsed = parse_persistence_meta(&meta_select_json(&meta)).unwrap();
        assert_eq!(parsed, meta);
    }

    #[test]
    fn grid_round_trip_identity() {
        // The host proof: grid → rows/meta → SELECT JSON → parsed →
        // grid, byte-identical including recon, ext data, key column
        // and mode.
        let mut judged = cell(CellValue::string("paris"));
        judged.set_recon(Some(matched_recon()));
        judged.set_ext_data(Some(sample_ext()));
        let g = grid_with_cells(
            &["city", "pop", "note"],
            vec![
                vec![
                    judged,
                    cell(CellValue::number(2_000_000.0)),
                    cell(CellValue::Null),
                ],
                vec![
                    cell(CellValue::string("O'Brien")),
                    cell(CellValue::boolean(true)),
                    cell(CellValue::date("2026-01-02T03:04:05Z").unwrap()),
                ],
                vec![
                    cell(CellValue::error("boom")),
                    cell(CellValue::number(-0.0)),
                    cell(CellValue::string("")),
                ],
            ],
            1,
            GridMode::Records,
        );
        let rows = persistence_rows(&g).unwrap();
        let meta = persistence_meta(&g, Some("{\"past\":[]}"));

        let parsed_meta = parse_persistence_meta(&meta_select_json(&meta)).unwrap();
        let parsed_rows = parse_persistence_rows(&cells_select_json(&rows), &parsed_meta).unwrap();
        let restored = grid_from_persistence(&parsed_rows, &parsed_meta).unwrap();

        assert_eq!(restored, g);
        assert_eq!(restored.mode(), GridMode::Records);
        assert_eq!(restored.column_model().key_column_index(), 1);
        // Spot-check the recon/ext data survived.
        let cell00 = restored.row(0).unwrap().get(0).unwrap();
        assert_eq!(cell00.recon(), g.row(0).unwrap().get(0).unwrap().recon());
        assert_eq!(
            cell00.ext_data(),
            g.row(0).unwrap().get(0).unwrap().ext_data()
        );
    }

    // ----- untrusted-input validation -----

    #[test]
    fn byte_budget_rejects_oversized_input() {
        assert_eq!(
            check_byte_budget(MAX_IMPORT_BYTES + 1),
            Err(PersistenceError::BudgetExceeded {
                what: "bytes",
                limit: MAX_IMPORT_BYTES,
                got: MAX_IMPORT_BYTES + 1,
            })
        );
        assert!(check_byte_budget(MAX_IMPORT_BYTES).is_ok());
    }

    #[test]
    fn parse_meta_rejects_untrusted_input() {
        // Not JSON / not an array.
        assert!(matches!(
            parse_persistence_meta("not json"),
            Err(PersistenceError::InvalidJson(_))
        ));
        assert!(matches!(
            parse_persistence_meta("{}"),
            Err(PersistenceError::InvalidJson(_))
        ));
        // Unsupported format version.
        let bad_version = serde_json::json!([
            {"key": "format_version", "value": "99"},
            {"key": "engine_version", "value": "\"1.4.3\""},
            {"key": "row_count", "value": "0"},
            {"key": "columns", "value": "[\"a\"]"},
            {"key": "key_column_index", "value": "0"},
            {"key": "mode", "value": "\"rows\""}
        ]);
        assert_eq!(
            parse_persistence_meta(&bad_version.to_string()),
            Err(PersistenceError::UnsupportedFormatVersion {
                found: 99,
                supported: PERSISTENCE_FORMAT_VERSION as u64,
            })
        );
        // Missing required key.
        let missing = serde_json::json!([
            {"key": "format_version", "value": "1"},
            {"key": "engine_version", "value": "\"1.4.3\""}
        ]);
        assert_eq!(
            parse_persistence_meta(&missing.to_string()),
            Err(PersistenceError::MissingMetaKey("row_count"))
        );
        // Duplicate key.
        let dup = serde_json::json!([
            {"key": "format_version", "value": "1"},
            {"key": "format_version", "value": "1"}
        ]);
        assert_eq!(
            parse_persistence_meta(&dup.to_string()),
            Err(PersistenceError::DuplicateMetaKey("format_version".to_string()))
        );
        // Row budget.
        let too_many_rows = serde_json::json!([
            {"key": "format_version", "value": "1"},
            {"key": "engine_version", "value": "\"1.4.3\""},
            {"key": "row_count", "value": (MAX_IMPORT_ROWS + 1).to_string()},
            {"key": "columns", "value": "[\"a\"]"},
            {"key": "key_column_index", "value": "0"},
            {"key": "mode", "value": "\"rows\""}
        ]);
        assert_eq!(
            parse_persistence_meta(&too_many_rows.to_string()),
            Err(PersistenceError::BudgetExceeded {
                what: "rows",
                limit: MAX_IMPORT_ROWS,
                got: MAX_IMPORT_ROWS + 1,
            })
        );
        // Column budget.
        let many_columns: Vec<String> = (0..MAX_COLUMNS + 1).map(|i| format!("c{i}")).collect();
        let too_many_cols = serde_json::json!([
            {"key": "format_version", "value": "1"},
            {"key": "engine_version", "value": "\"1.4.3\""},
            {"key": "row_count", "value": "1"},
            {"key": "columns", "value": serde_json::to_string(&many_columns).unwrap()},
            {"key": "key_column_index", "value": "0"},
            {"key": "mode", "value": "\"rows\""}
        ]);
        assert_eq!(
            parse_persistence_meta(&too_many_cols.to_string()),
            Err(PersistenceError::BudgetExceeded {
                what: "columns",
                limit: MAX_COLUMNS,
                got: MAX_COLUMNS + 1,
            })
        );
        // Total-cells budget: rows × columns over the cap.
        let too_many_cells = serde_json::json!([
            {"key": "format_version", "value": "1"},
            {"key": "engine_version", "value": "\"1.4.3\""},
            {"key": "row_count", "value": MAX_IMPORT_ROWS.to_string()},
            {"key": "columns", "value": "[\"a\",\"b\",\"c\",\"d\",\"e\",\"f\",\"g\",\"h\",\"i\",\"j\",\"k\"]"},
            {"key": "key_column_index", "value": "0"},
            {"key": "mode", "value": "\"rows\""}
        ]);
        assert_eq!(
            parse_persistence_meta(&too_many_cells.to_string()),
            Err(PersistenceError::BudgetExceeded {
                what: "cells",
                limit: MAX_TOTAL_CELLS as usize,
                got: MAX_IMPORT_ROWS * 11,
            })
        );
        // Bad mode / key column out of range.
        let bad_mode = serde_json::json!([
            {"key": "format_version", "value": "1"},
            {"key": "engine_version", "value": "\"1.4.3\""},
            {"key": "row_count", "value": "1"},
            {"key": "columns", "value": "[\"a\"]"},
            {"key": "key_column_index", "value": "0"},
            {"key": "mode", "value": "\"sideways\""}
        ]);
        assert!(matches!(
            parse_persistence_meta(&bad_mode.to_string()),
            Err(PersistenceError::BadMetaValue { key: "mode", .. })
        ));
        let bad_key_col = serde_json::json!([
            {"key": "format_version", "value": "1"},
            {"key": "engine_version", "value": "\"1.4.3\""},
            {"key": "row_count", "value": "1"},
            {"key": "columns", "value": "[\"a\"]"},
            {"key": "key_column_index", "value": "5"},
            {"key": "mode", "value": "\"rows\""}
        ]);
        assert!(matches!(
            parse_persistence_meta(&bad_key_col.to_string()),
            Err(PersistenceError::BadMetaValue {
                key: "key_column_index",
                ..
            })
        ));
    }

    fn one_col_meta(row_count: usize) -> PersistenceMeta {
        PersistenceMeta {
            format_version: PERSISTENCE_FORMAT_VERSION,
            engine_version: PERSISTENCE_ENGINE_VERSION.to_string(),
            row_count,
            columns: vec!["a".to_string()],
            key_column_index: 0,
            mode: GridMode::Rows,
            history_json: None,
        }
    }

    #[test]
    fn parse_rows_rejects_untrusted_input() {
        let meta = one_col_meta(2);
        // Out-of-bounds row / column.
        assert_eq!(
            parse_persistence_rows(r#"[{"row_idx":2,"col_idx":0,"value":"null"}]"#, &meta),
            Err(PersistenceError::RowOutOfBounds { row: 2, len: 2 })
        );
        assert_eq!(
            parse_persistence_rows(r#"[{"row_idx":0,"col_idx":1,"value":"null"}]"#, &meta),
            Err(PersistenceError::ColumnOutOfBounds { col: 1, len: 1 })
        );
        // Non-integer index / missing value / wrong type.
        assert_eq!(
            parse_persistence_rows(r#"[{"row_idx":0.5,"col_idx":0,"value":"null"}]"#, &meta),
            Err(PersistenceError::BadIndex {
                index: 0,
                field: "row_idx"
            })
        );
        assert_eq!(
            parse_persistence_rows(r#"[{"row_idx":0,"col_idx":0}]"#, &meta),
            Err(PersistenceError::MissingField {
                index: 0,
                field: "value"
            })
        );
        assert_eq!(
            parse_persistence_rows(r#"[{"row_idx":0,"col_idx":0,"value":42}]"#, &meta),
            Err(PersistenceError::BadFieldType {
                index: 0,
                field: "value"
            })
        );
        // Duplicate cell (non-adjacent in the input).
        assert_eq!(
            parse_persistence_rows(
                r#"[{"row_idx":1,"col_idx":0,"value":"null"},{"row_idx":0,"col_idx":0,"value":"null"},{"row_idx":1,"col_idx":0,"value":"null"}]"#,
                &meta
            ),
            Err(PersistenceError::DuplicateCell { row: 1, col: 0 })
        );
        // Missing recon/ext fields are treated as NULL (optional).
        let rows =
            parse_persistence_rows(r#"[{"row_idx":0,"col_idx":0,"value":"null"}]"#, &meta)
                .unwrap();
        assert_eq!(rows[0].recon_json, None);
        assert_eq!(rows[0].ext_json, None);
    }

    #[test]
    fn grid_from_persistence_rejects_bad_cells() {
        let meta = one_col_meta(1);
        // Incomplete coverage.
        assert_eq!(
            grid_from_persistence(&[], &meta),
            Err(PersistenceError::IncompleteGrid {
                expected: 1,
                got: 0
            })
        );
        // Undecodable value.
        let rows = vec![PersistenceRow {
            row_idx: 0,
            col_idx: 0,
            value_json: "not json".to_string(),
            recon_json: None,
            ext_json: None,
        }];
        assert!(matches!(
            grid_from_persistence(&rows, &meta),
            Err(PersistenceError::BadCellValue { row: 0, col: 0, .. })
        ));
        // Invalid date (strict ISO validation on untrusted input).
        let rows = vec![PersistenceRow {
            row_idx: 0,
            col_idx: 0,
            value_json: "{\"date\":\"not-a-date\"}".to_string(),
            recon_json: None,
            ext_json: None,
        }];
        assert!(matches!(
            grid_from_persistence(&rows, &meta),
            Err(PersistenceError::BadCellValue { row: 0, col: 0, .. })
        ));
        // Bad recon JSON.
        let rows = vec![PersistenceRow {
            row_idx: 0,
            col_idx: 0,
            value_json: "\"null\"".to_string(),
            recon_json: Some("{\"j\":\"bogus\"}".to_string()),
            ext_json: None,
        }];
        assert!(matches!(
            grid_from_persistence(&rows, &meta),
            Err(PersistenceError::BadRecon { row: 0, col: 0, .. })
        ));
        // Bad ext JSON.
        let rows = vec![PersistenceRow {
            row_idx: 0,
            col_idx: 0,
            value_json: "\"null\"".to_string(),
            recon_json: None,
            ext_json: Some("not json".to_string()),
        }];
        assert!(matches!(
            grid_from_persistence(&rows, &meta),
            Err(PersistenceError::BadExtData { row: 0, col: 0, .. })
        ));
        // Duplicate cells (hand-built rows bypassing the parser).
        let rows = vec![
            PersistenceRow {
                row_idx: 0,
                col_idx: 0,
                value_json: "\"null\"".to_string(),
                recon_json: None,
                ext_json: None,
            },
            PersistenceRow {
                row_idx: 0,
                col_idx: 0,
                value_json: "\"null\"".to_string(),
                recon_json: None,
                ext_json: None,
            },
        ];
        let two_col_meta = PersistenceMeta {
            columns: vec!["a".to_string(), "b".to_string()],
            ..one_col_meta(1)
        };
        assert_eq!(
            grid_from_persistence(&rows, &two_col_meta),
            Err(PersistenceError::DuplicateCell { row: 0, col: 0 })
        );
    }

    // ----- SQL generation (DuckDB CLI-validated shapes) -----

    // schema and select sql match cli validated shapes
    #[test]
    fn schema_select_sql_match_cli_validated() {
        assert_eq!(
            persistence_schema_sql(),
            vec![
                "CREATE OR REPLACE TABLE \"cells\" (\"row_idx\" INTEGER, \"col_idx\" INTEGER, \"value\" VARCHAR, \"recon\" VARCHAR, \"ext\" VARCHAR);".to_string(),
                "CREATE OR REPLACE TABLE \"meta\" (\"key\" VARCHAR, \"value\" VARCHAR);".to_string(),
            ]
        );
        assert_eq!(
            persistence_select_sql(),
            "SELECT \"row_idx\", \"col_idx\", \"value\", \"recon\", \"ext\" FROM \"cells\" ORDER BY \"row_idx\", \"col_idx\""
        );
        assert_eq!(
            persistence_meta_select_sql(),
            "SELECT \"key\", \"value\" FROM \"meta\""
        );
    }

    #[test]
    fn insert_sql_escapes_json_text_and_packs() {
        let rows = vec![
            PersistenceRow {
                row_idx: 0,
                col_idx: 0,
                value_json: "{\"string\":\"O'Brien\"}".to_string(),
                recon_json: None,
                ext_json: None,
            },
            PersistenceRow {
                row_idx: 0,
                col_idx: 1,
                value_json: "{\"number\":3.5}".to_string(),
                recon_json: Some("{\"j\":\"none\"}".to_string()),
                ext_json: Some("{\"properties\":[]}".to_string()),
            },
        ];
        let statements = persistence_insert_sql(&rows);
        assert_eq!(statements.len(), 1);
        // Apostrophes doubled (standard-conforming literals), NULLs for
        // absent recon/ext — matching the DuckDB CLI-validated shape.
        assert_eq!(
            statements[0],
            "INSERT INTO \"cells\" (\"row_idx\", \"col_idx\", \"value\", \"recon\", \"ext\") VALUES (0, 0, '{\"string\":\"O''Brien\"}', NULL, NULL),(0, 1, '{\"number\":3.5}', '{\"j\":\"none\"}', '{\"properties\":[]}');"
        );
        // Empty rows produce no INSERT statements.
        assert!(persistence_insert_sql(&[]).is_empty());
    }

    #[test]
    fn save_statements_wrap_one_transaction() {
        let g = grid_with_cells(&["a"], vec![vec![cell(CellValue::string("x"))]], 0, GridMode::Rows);
        let rows = persistence_rows(&g).unwrap();
        let meta = persistence_meta(&g, None);
        let statements = persistence_save_statements(&rows, &meta);
        assert_eq!(statements.first().unwrap(), "BEGIN TRANSACTION;");
        assert_eq!(statements.last().unwrap(), "COMMIT;");
        // Schema DDL sits between the transaction markers.
        assert!(statements[1].starts_with("CREATE OR REPLACE TABLE \"cells\""));
        assert!(statements.iter().any(|s| s.starts_with("INSERT INTO \"cells\"")));
        assert!(statements.iter().any(|s| s.starts_with("INSERT INTO \"meta\"")));
    }

    // generated statements pass the single statement guard
    #[test]
    fn generated_statements_pass_single() {
        let g = grid_with_cells(
            &["a"],
            vec![vec![cell(CellValue::string("x;y"))]],
            0,
            GridMode::Rows,
        );
        let rows = persistence_rows(&g).unwrap();
        let meta = persistence_meta(&g, Some("{\"past\":[]}"));
        for statement in persistence_save_statements(&rows, &meta) {
            assert!(
                !super::super::has_stacked_statements(&statement),
                "statement failed the guard: {statement}"
            );
        }
        for sql in [persistence_select_sql(), persistence_meta_select_sql()] {
            assert!(super::super::validate_query(&sql).is_ok());
        }
    }

    // ----- names and paths -----

    #[test]
    fn project_names_and_paths() {
        assert_eq!(normalize_project_name("  my project  ").unwrap(), "my project");
        assert_eq!(normalize_project_name("foo.duckdb").unwrap(), "foo");
        assert_eq!(normalize_project_name("foo.DUCKDB").unwrap(), "foo");
        assert!(normalize_project_name("").is_err());
        assert!(normalize_project_name("a/b").is_err());
        assert!(normalize_project_name(".hidden").is_err());
        assert!(normalize_project_name(&"x".repeat(65)).is_err());
        assert_eq!(project_file_name("foo"), "foo.duckdb");
        assert_eq!(opfs_db_path("foo"), "opfs://foo.duckdb");
        assert_eq!(vfs_db_path("foo"), "/foo.duckdb");
    }

    #[test]
    fn file_name_parsing_for_project_listing() {
        assert_eq!(
            project_name_from_file_name("foo.duckdb").as_deref(),
            Some("foo")
        );
        assert_eq!(
            project_name_from_file_name("My Project.DUCKDB").as_deref(),
            Some("My Project")
        );
        // Not persistence files.
        assert_eq!(project_name_from_file_name("foo.json"), None);
        assert_eq!(project_name_from_file_name("foo.duckdb.bak"), None);
        assert_eq!(project_name_from_file_name(".duckdb"), None);
        assert_eq!(project_name_from_file_name("duckdb"), None);
        assert_eq!(project_name_from_file_name("a/b.duckdb"), None);
        assert_eq!(project_name_from_file_name(".hidden.duckdb"), None);
        assert_eq!(project_name_from_file_name(""), None);
        // The boolean filter agrees.
        assert!(is_persistence_file_name("foo.duckdb"));
        assert!(!is_persistence_file_name("foo.json"));
        assert!(!is_persistence_file_name("history.json"));
        // Round-trip: file name → project name → file name.
        let name = project_name_from_file_name("my project.duckdb").unwrap();
        assert_eq!(project_file_name(&name), "my project.duckdb");
    }

    #[test]
    fn storage_format_settings_round_trip() {
        assert_eq!(StorageFormat::Json.as_str(), "json");
        assert_eq!(StorageFormat::DuckDb.as_str(), "duckdb");
        assert_eq!(StorageFormat::parse("json"), Some(StorageFormat::Json));
        assert_eq!(StorageFormat::parse("duckdb"), Some(StorageFormat::DuckDb));
        assert_eq!(StorageFormat::parse("JSON"), None);
        assert_eq!(StorageFormat::parse(""), None);
        for format in [StorageFormat::Json, StorageFormat::DuckDb] {
            assert_eq!(StorageFormat::parse(format.as_str()), Some(format));
        }
    }

    /// Simulates the app-side settings store (the panel in app.rs
    /// persists the toggle as a string and reloads it on startup):
    /// serialize with `as_str`, persist, reload and parse with
    /// `parse`, falling back to `Default` for missing/unknown
    /// values.
    #[test]
    fn storage_format_settings_store_round_trip() {
        use std::collections::HashMap;
        const KEY: &str = "persistence.format";

        for format in [StorageFormat::Json, StorageFormat::DuckDb] {
            let mut store: HashMap<String, String> = HashMap::new();
            store.insert(KEY.to_string(), format.as_str().to_string());
            let loaded = store
                .get(KEY)
                .and_then(|s| StorageFormat::parse(s))
                .unwrap_or_default();
            assert_eq!(loaded, format);
        }

        // A missing key falls back to the canonical default (JSON).
        let store: HashMap<String, String> = HashMap::new();
        let loaded = store
            .get(KEY)
            .and_then(|s| StorageFormat::parse(s))
            .unwrap_or_default();
        assert_eq!(loaded, StorageFormat::Json);
        assert_eq!(StorageFormat::default(), StorageFormat::Json);

        // An unknown persisted value (e.g. from a newer version)
        // falls back to the default rather than failing startup.
        let mut store: HashMap<String, String> = HashMap::new();
        store.insert(KEY.to_string(), "parquet".to_string());
        let loaded = store
            .get(KEY)
            .and_then(|s| StorageFormat::parse(s))
            .unwrap_or_default();
        assert_eq!(loaded, StorageFormat::Json);
    }

    #[test]
    fn listing_entry_recognizes_both_formats() {
        // DuckDB arm.
        let entry = listing_entry_from_file("foo.duckdb", 1234, 1_000.0).unwrap();
        assert_eq!(entry.name, "foo");
        assert_eq!(entry.format, StorageFormat::DuckDb);
        assert_eq!(entry.size_bytes, 1234);
        assert_eq!(entry.saved_at_ms, 1_000.0);
        // JSON arm reuses refiners-web's own rules.
        let entry = listing_entry_from_file("bar.json", 56, 2_000.0).unwrap();
        assert_eq!(entry.name, "bar");
        assert_eq!(entry.format, StorageFormat::Json);
        // Sidecars and foreign files are not listable.
        assert!(listing_entry_from_file("history.json", 1, 0.0).is_none());
        assert!(listing_entry_from_file("foo.history.json", 1, 0.0).is_none());
        assert!(listing_entry_from_file("notes.txt", 1, 0.0).is_none());
        assert!(listing_entry_from_file("foo.duckdb.bak", 1, 0.0).is_none());
        // A mixed listing composes from one pass over the OPFS root.
        let files = ["a.json", "b.duckdb", "history.json", "c.history.json", "x.txt"];
        let entries: Vec<ProjectListingEntry> = files
            .iter()
            .filter_map(|f| listing_entry_from_file(f, 1, 0.0))
            .collect();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "a");
        assert_eq!(entries[0].format, StorageFormat::Json);
        assert_eq!(entries[1].name, "b");
        assert_eq!(entries[1].format, StorageFormat::DuckDb);
    }

    #[test]
    fn button_state_truth_table() {
        let base = PersistenceButtonInput {
            project_loaded: true,
            format: StorageFormat::Json,
            duckdb_available: true,
            opfs_available: true,
            busy: false,
        };
        // Happy path: both enabled.
        assert!(save_button_state(&base).enabled);
        assert!(load_button_state(&base).enabled);
        assert_eq!(save_button_state(&base).disabled_reason, None);
        // Busy disables both, with a reason.
        let busy = PersistenceButtonInput { busy: true, ..base };
        let state = save_button_state(&busy);
        assert!(!state.enabled);
        assert_eq!(state.disabled_reason, Some("operation in progress"));
        assert!(!load_button_state(&busy).enabled);
        // Save needs a loaded project; load does not.
        let no_project = PersistenceButtonInput { project_loaded: false, ..base };
        assert!(!save_button_state(&no_project).enabled);
        assert_eq!(
            save_button_state(&no_project).disabled_reason,
            Some("no project loaded")
        );
        assert!(load_button_state(&no_project).enabled);
        // OPFS unavailable disables both.
        let no_opfs = PersistenceButtonInput { opfs_available: false, ..base };
        assert!(!save_button_state(&no_opfs).enabled);
        assert!(!load_button_state(&no_opfs).enabled);
        // DuckDB format without the engine disables both; JSON is unaffected.
        let duckdb_down = PersistenceButtonInput {
            format: StorageFormat::DuckDb,
            duckdb_available: false,
            ..base
        };
        let state = save_button_state(&duckdb_down);
        assert!(!state.enabled);
        assert_eq!(state.disabled_reason, Some("DuckDB engine unavailable"));
        assert!(!load_button_state(&duckdb_down).enabled);
        let json_down = PersistenceButtonInput {
            format: StorageFormat::Json,
            duckdb_available: false,
            ..base
        };
        assert!(save_button_state(&json_down).enabled);
        assert!(load_button_state(&json_down).enabled);
    }

    #[test]
    fn error_display_is_human_readable() {
        assert!(PersistenceError::NonFiniteNumber { row: 1, col: 2 }
            .to_string()
            .contains("non-finite"));
        assert!(PersistenceError::UnsupportedFormatVersion {
            found: 99,
            supported: 1
        }
        .to_string()
        .contains("99"));
        assert!(persist_err(PersistenceError::MissingMetaKey("mode"))
            .to_string()
            .contains("persistence failed"));
    }

    // ----- host stubs -----

    #[cfg(not(target_arch = "wasm32"))]
    // host stubs validate then report unavailable
    #[test]
    fn host_stubs_vld_then_report_unavailable() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let g = grid_with_cells(&["a"], vec![vec![cell(CellValue::string("x"))]], 0, GridMode::Rows);

        let mut f = std::pin::pin!(save_project_db(&g, None, "proj"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(load_project_db("proj"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // Validation errors surface before the unavailable stub.
        let mut bad_name = std::pin::pin!(save_project_db(&g, None, "a/b"));
        match bad_name.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("persistence failed"));
                assert!(message.contains("invalid project name"));
            }
            other => panic!("expected Failed, got {other:?}"),
        }
        let mut bad_load_name = std::pin::pin!(load_project_db(""));
        match bad_load_name.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(_))) => {}
            other => panic!("expected Failed, got {other:?}"),
        }
        let non_finite = grid_with_cells(
            &["a"],
            vec![vec![cell(CellValue::number(f64::NAN))]],
            0,
            GridMode::Rows,
        );
        let mut f = std::pin::pin!(save_project_db(&non_finite, None, "proj"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("non-finite"));
            }
            other => panic!("expected Failed, got {other:?}"),
        }
    }
}

