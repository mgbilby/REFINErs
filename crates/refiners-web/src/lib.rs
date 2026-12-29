//! Wasm harness for `refiners-core` in the browser, plus an OPFS persistence
//! round-trip proof (grid <-> JSON <-> grid <-> OPFS).
//!
//! Built on well-maintained crates (see `CONTRIBUTING.md`): `wasm-bindgen` for the
//! JS<->Rust boundary (no hand-written memory views or instantiation
//! glue), and `opfs` (anchpop) for Origin Private File System access.
//!
//! Structure:
//! - Plain `pub fn` domain logic (DTO conversions, serialize/deserialize,
//!   round-trip check, summary) — native-testable, no wasm types.
//! - `history_json` — parsing and restoration of the operation history
//!   from its JSON wire format (native-testable, no wasm types).
//! - `recon_transport` — the browser `fetch` implementation of
//!   `refiners_core::ReconTransport` (wasm32) plus a host stub, and the
//!   default recon service URL.
//! - `quota` — OPFS quota estimation and pre-write space checks
//!   (wasm32 `StorageManager.estimate()` plus host stubs; the pure
//!   percent/formatting logic is host-tested).
//! - `fs_access` — File System Access API project save/open pickers
//!   (wasm32, Chromium-only) plus host stubs and host-tested filename
//!   sanitization/extension validation.
//! - `projects` — named-project management over OPFS (list / load /
//!   save-as / rename / delete, wasm32 via stable web-sys bindings over
//!   the same OPFS root as the `opfs`-crate wrappers) plus host stubs
//!   and host-tested name validation and timestamp formatting.
//! - `clipboard` — async Clipboard API write access (wasm32, secure
//!   contexts only) plus a host stub, for the Export panel's
//!   copy-to-clipboard button.
//! - Thin `#[wasm_bindgen]` wrapper exports delegating to that logic.
//! - OPFS wrappers (`opfs_available`, `save_project_opfs`,
//!   `load_project_opfs`, `save_history_opfs`, `load_history_opfs`) are
//!   `cfg(target_arch = "wasm32")`-gated and use the `opfs` crate; they
//!   are only exercised in the browser.
//!
//! JS exports (via `wasm-bindgen --target web`):
//! - `add(a, b) -> number`
//! - `demo_summary() -> string`             — records-mode demo JSON
//! - `grid_to_json() -> string`             — demo grid as GridDto JSON
//! - `json_roundtrip_check(json) -> number` — 1 byte-identical / 0 differs /
//!   -1 parse or validation error
//! - `json_summary(json) -> string` — summary of the grid in `json`
//!   (or an `{"error": ...}` object)
//! - `opfs_available() -> boolean`
//! - `save_project_opfs(json) -> Promise<number>`  — bytes written
//! - `load_project_opfs() -> Promise<string>`
//! - `save_history_opfs(json) -> Promise<number>`  — bytes written
//! - `load_history_opfs() -> Promise<string|undefined>` — undefined when
//!   no history file exists

use refiners_core::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use refiners_core::{Cell, CellExtData, CellValue, ColumnModel, Grid, GridMode, Recon, Row};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use wasm_bindgen::prelude::*;

pub mod ai_transport;
pub mod history_json;
pub mod recon_transport;
pub mod fetch_transport;
pub mod quota;
pub mod fs_access;
pub mod projects;
pub mod clipboard;

/// The DuckDB browser glue (`static/duckdb-glue.js`), embedded so host
/// tests and downstream crates (`refiners-app`) can guard its persistent
/// open modes, native-only save path, and load fallback. Defined in this
/// crate because the file lives here; a cross-crate `include_str!` would
/// break the downstream crate's isolated package verification.
pub const DUCKDB_GLUE_JS: &str = include_str!("../static/duckdb-glue.js");

// ---------------------------------------------------------------------------
// Wire-format DTOs (serde) mirroring the refiners-core data model.
// ---------------------------------------------------------------------------

/// Wire format of a cell value, mirroring `refiners_core::CellValue`.
///
/// Serde's externally-tagged enum representation is used, e.g.
/// `CellDto::String("x")` <=> `{"string":"x"}` and `CellDto::Null` <=> `"null"`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CellDto {
    Null,
    String(String),
    Number(f64),
    Boolean(bool),
    Date(String),
    Error(String),
}

/// Wire format of a grid, mirroring `refiners_core::Grid`.
///
/// Reconciliation data rides in the optional `recon` matrix rather than
/// on `CellDto` itself: `CellDto` is an enum (it cannot carry a field),
/// and a parallel matrix keeps the wire format of recon-free grids
/// byte-identical to the pre-recon format — the field is skipped when
/// no cell carries recon, and older saved files without it still load
/// (`serde(default)`). Extended data (data extension) rides in the
/// optional `ext_data` matrix on exactly the same principle. Per-row
/// flagged/starred state rides in the optional `flagged`/`starred`
/// vectors on the same principle again: omitted when no row carries
/// the state, so unflagged grids serialize without the `flagged` or
/// `starred` keys.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GridDto {
    pub columns: Vec<String>,
    pub key_column_index: usize,
    /// `"rows"` or `"records"`.
    pub mode: String,
    pub rows: Vec<Vec<CellDto>>,
    /// Per-cell reconciliation data as a matrix matching `rows`:
    /// `recon[i][j]` is the recon JSON (the [`Recon::to_json`] shape)
    /// of the cell at (i, j), or null. Omitted when no cell carries
    /// recon. Validated on load: the matrix shape must match `rows`
    /// and every entry must parse via [`Recon::from_json`].
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub recon: Option<Vec<Vec<Option<serde_json::Value>>>>,
    /// Per-cell extended data as a matrix matching `rows`:
    /// `ext_data[i][j]` is the extended-data JSON (the
    /// [`CellExtData::to_json`] shape) of the cell at (i, j), or null.
    /// Omitted when no cell carries extended data. Validated on load
    /// like the `recon` matrix: the shape must match `rows` and every
    /// entry must parse via [`CellExtData::from_json`].
    ///
    /// Round-trip limitation (documented, same as the grid JSON
    /// format): date values come back as plain strings — the shape
    /// carries no type tag.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ext_data: Option<Vec<Vec<Option<serde_json::Value>>>>,
    /// Per-row flagged state: `flagged[i]` is row `i`'s flag (master's
    /// `Row.flagged` / the `flagged` row JSON property). Omitted when
    /// no row is flagged, so unflagged grids serialize without the
    /// `flagged` key; older saves without the field still load
    /// (`serde(default)`). Validated on load: the vector length must
    /// match `rows`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub flagged: Option<Vec<bool>>,
    /// Per-row starred state (master's `Row.starred`), same principle
    /// as [`GridDto::flagged`].
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub starred: Option<Vec<bool>>,
}

fn mode_str(mode: GridMode) -> &'static str {
    match mode {
        GridMode::Rows => "rows",
        GridMode::Records => "records",
    }
}

fn cell_to_dto(value: &CellValue) -> CellDto {
    match value {
        CellValue::Null => CellDto::Null,
        CellValue::String(s) => CellDto::String(s.clone()),
        CellValue::Number(n) => CellDto::Number(*n),
        CellValue::Boolean(b) => CellDto::Boolean(*b),
        CellValue::Date(d) => CellDto::Date(d.clone()),
        CellValue::Error(e) => CellDto::Error(e.clone()),
    }
}

/// Per-cell text budget for DTO loading: a single string, error, or
/// date value may not exceed this many bytes. Judgment-call limit;
/// the grid-wide budgets (columns, rows, total cells, input bytes)
/// bound the aggregate. Shared with the history parser.
pub(crate) const MAX_CELL_TEXT_BYTES: usize = 16 * 1024 * 1024;

/// Converts a wire-format cell back into a `CellValue`, validating
/// untrusted input: dates go through `CellValue::date` (so malformed
/// ISO-8601 strings are rejected instead of violating the core type
/// invariant) and text values are size-capped.
fn cell_from_dto(dto: &CellDto) -> Result<CellValue, String> {
    match dto {
        CellDto::Null => Ok(CellValue::Null),
        CellDto::String(s) => {
            if s.len() > MAX_CELL_TEXT_BYTES {
                return Err(format!(
                    "string cell of {} bytes exceeds the {MAX_CELL_TEXT_BYTES}-byte cell text budget",
                    s.len()
                ));
            }
            Ok(CellValue::String(s.clone()))
        }
        CellDto::Number(n) => Ok(CellValue::Number(*n)),
        CellDto::Boolean(b) => Ok(CellValue::Boolean(*b)),
        CellDto::Date(d) => {
            if d.len() > MAX_CELL_TEXT_BYTES {
                return Err(format!(
                    "date cell of {} bytes exceeds the {MAX_CELL_TEXT_BYTES}-byte cell text budget",
                    d.len()
                ));
            }
            CellValue::date(d).map_err(|e| format!("invalid date cell: {e}"))
        }
        CellDto::Error(e) => {
            if e.len() > MAX_CELL_TEXT_BYTES {
                return Err(format!(
                    "error cell of {} bytes exceeds the {MAX_CELL_TEXT_BYTES}-byte cell text budget",
                    e.len()
                ));
            }
            Ok(CellValue::Error(e.clone()))
        }
    }
}

fn scan_grid_extras(grid: &Grid) -> (bool, bool, bool, bool) {
    let mut any_recon = false;
    let mut any_ext_data = false;
    let mut any_flagged = false;
    let mut any_starred = false;
    for row in grid.rows() {
        if row.flagged() {
            any_flagged = true;
        }
        if row.starred() {
            any_starred = true;
        }
        if !any_recon || !any_ext_data {
            for cell in row.cells() {
                if !any_recon && cell.recon().is_some() {
                    any_recon = true;
                }
                if !any_ext_data && cell.ext_data().is_some() {
                    any_ext_data = true;
                }
                if any_recon && any_ext_data {
                    break;
                }
            }
        }
        if any_recon && any_ext_data && any_flagged && any_starred {
            break;
        }
    }
    (any_recon, any_ext_data, any_flagged, any_starred)
}

/// Converts a `Grid` into its wire-format DTO using only refiners-core's
/// public accessors. The recon and ext_data matrices are collected only
/// when some cell carries the respective data, so grids without it
/// omit those matrices from the serialized JSON.
pub fn grid_to_dto(grid: &Grid) -> GridDto {
    let (any_recon, any_ext_data, any_flagged, any_starred) = scan_grid_extras(grid);
    let recon = if any_recon {
        Some(
            grid.rows()
                .iter()
                .map(|row| {
                    row.cells()
                        .iter()
                        .map(|c| c.recon().map(Recon::to_json))
                        .collect()
                })
                .collect(),
        )
    } else {
        None
    };
    let ext_data = if any_ext_data {
        Some(
            grid.rows()
                .iter()
                .map(|row| {
                    row.cells()
                        .iter()
                        .map(|c| c.ext_data().map(CellExtData::to_json))
                        .collect()
                })
                .collect(),
        )
    } else {
        None
    };
    // Per-row flagged/starred state: collected only when some row
    // carries it, so unflagged grids omit the `flagged`/`starred`
    // vectors (same principle as the recon/ext_data matrices).
    let flagged = any_flagged.then(|| grid.rows().iter().map(|row| row.flagged()).collect());
    let starred = any_starred.then(|| grid.rows().iter().map(|row| row.starred()).collect());
    GridDto {
        columns: grid.column_model().names().to_vec(),
        key_column_index: grid.column_model().key_column_index(),
        mode: mode_str(grid.mode()).to_string(),
        rows: grid
            .rows()
            .iter()
            .map(|row| row.cells().iter().map(|c| cell_to_dto(c.value())).collect())
            .collect(),
        recon,
        ext_data,
        flagged,
        starred,
    }
}

fn validate_grid_dto(dto: &GridDto) -> Result<(), String> {
    if dto.columns.len() > MAX_COLUMNS {
        return Err(format!(
            "{} columns exceed the {MAX_COLUMNS}-column budget",
            dto.columns.len()
        ));
    }
    if dto.rows.len() > MAX_IMPORT_ROWS {
        return Err(format!(
            "{} rows exceed the {MAX_IMPORT_ROWS}-row budget",
            dto.rows.len()
        ));
    }
    let mut total_cells: u64 = 0;
    for (i, r) in dto.rows.iter().enumerate() {
        if r.len() > MAX_COLUMNS {
            return Err(format!(
                "row {i} has {} cells, exceeding the {MAX_COLUMNS}-column budget",
                r.len()
            ));
        }
        total_cells += r.len() as u64;
    }
    if total_cells > MAX_TOTAL_CELLS {
        return Err(format!(
            "{total_cells} total cells exceed the {MAX_TOTAL_CELLS}-cell budget"
        ));
    }
    // The recon matrix must match the row shape exactly; entries are
    // parsed per cell below (untrusted input).
    if let Some(matrix) = &dto.recon {
        if matrix.len() != dto.rows.len() {
            return Err(format!(
                "recon matrix has {} rows, expected {}",
                matrix.len(),
                dto.rows.len()
            ));
        }
        for (i, r) in matrix.iter().enumerate() {
            if r.len() != dto.rows[i].len() {
                return Err(format!(
                    "recon row {i} has {} entries, expected {}",
                    r.len(),
                    dto.rows[i].len()
                ));
            }
        }
    }
    // The ext_data matrix must match the row shape exactly, same as
    // recon; entries are parsed per cell below (untrusted input).
    if let Some(matrix) = &dto.ext_data {
        if matrix.len() != dto.rows.len() {
            return Err(format!(
                "ext_data matrix has {} rows, expected {}",
                matrix.len(),
                dto.rows.len()
            ));
        }
        for (i, r) in matrix.iter().enumerate() {
            if r.len() != dto.rows[i].len() {
                return Err(format!(
                    "ext_data row {i} has {} entries, expected {}",
                    r.len(),
                    dto.rows[i].len()
                ));
            }
        }
    }
    // The flagged/starred vectors must match the row count exactly
    // (untrusted input; booleans themselves need no parsing).
    if let Some(flags) = &dto.flagged {
        if flags.len() != dto.rows.len() {
            return Err(format!(
                "flagged vector has {} entries, expected {}",
                flags.len(),
                dto.rows.len()
            ));
        }
    }
    if let Some(flags) = &dto.starred {
        if flags.len() != dto.rows.len() {
            return Err(format!(
                "starred vector has {} entries, expected {}",
                flags.len(),
                dto.rows.len()
            ));
        }
    }
    Ok(())
}

fn cell_from_dto_owned(dto: CellDto) -> Result<CellValue, String> {
    match dto {
        CellDto::Null => Ok(CellValue::Null),
        CellDto::String(s) => {
            if s.len() > MAX_CELL_TEXT_BYTES {
                return Err(format!(
                    "string cell of {} bytes exceeds the {MAX_CELL_TEXT_BYTES}-byte cell text budget",
                    s.len()
                ));
            }
            Ok(CellValue::String(s))
        }
        CellDto::Number(n) => Ok(CellValue::Number(n)),
        CellDto::Boolean(b) => Ok(CellValue::Boolean(b)),
        CellDto::Date(d) => {
            if d.len() > MAX_CELL_TEXT_BYTES {
                return Err(format!(
                    "date cell of {} bytes exceeds the {MAX_CELL_TEXT_BYTES}-byte cell text budget",
                    d.len()
                ));
            }
            CellValue::date(&d).map_err(|e| format!("invalid date cell: {e}"))
        }
        CellDto::Error(e) => {
            if e.len() > MAX_CELL_TEXT_BYTES {
                return Err(format!(
                    "error cell of {} bytes exceeds the {MAX_CELL_TEXT_BYTES}-byte cell text budget",
                    e.len()
                ));
            }
            Ok(CellValue::Error(e))
        }
    }
}

/// Rebuilds a `Grid` from its wire-format DTO using only refiners-core's
/// public constructors (`ColumnModel::new`, `Grid::with_rows`,
/// `Row::new`, `Cell::new`, `CellValue` variants). Returns a
/// human-readable error string on invalid input (bad mode, duplicate
/// columns, row-width mismatch, out-of-range key column, invalid date
/// cell, malformed recon or ext-data JSON, ...).
///
/// Untrusted input (e.g. OPFS-loaded JSON) is budget-checked before any
/// grid is built: column count, row count, per-row width, and total
/// cells reuse the importer's limits, every cell is validated, and the
/// optional recon and ext_data matrices must match the row shape with
/// every entry parsing via [`Recon::from_json`] /
/// [`CellExtData::from_json`] (malicious JSON surfaces as a load error).
/// The optional `flagged`/`starred` vectors must match the row count.
pub fn grid_from_dto(dto: &GridDto) -> Result<Grid, String> {
    validate_grid_dto(dto)?;
    let mut column_model = ColumnModel::new(dto.columns.clone()).map_err(|e| e.to_string())?;
    column_model
        .set_key_column_index(dto.key_column_index)
        .map_err(|e| e.to_string())?;
    let recon_matrix = dto.recon.as_deref();
    let ext_matrix = dto.ext_data.as_deref();
    let mut rows = Vec::with_capacity(dto.rows.len());
    for (i, r) in dto.rows.iter().enumerate() {
        let recon_row = recon_matrix.map(|m| &m[i]);
        let ext_row = ext_matrix.map(|m| &m[i]);
        let mut cells = Vec::with_capacity(r.len());
        for (j, cell_dto) in r.iter().enumerate() {
            let value = cell_from_dto(cell_dto).map_err(|e| format!("row {i}: {e}"))?;
            let mut cell = Cell::new(value);
            if let Some(recon_value) = recon_row.and_then(|rr| rr[j].as_ref()) {
                let recon = Recon::from_json(recon_value)
                    .map_err(|e| format!("row {i} column {j}: invalid recon JSON: {e}"))?;
                cell.set_recon(Some(recon));
            }
            if let Some(ext_value) = ext_row.and_then(|er| er[j].as_ref()) {
                let ext = CellExtData::from_json(ext_value)
                    .map_err(|e| format!("row {i} column {j}: invalid ext data JSON: {e}"))?;
                cell.set_ext_data(Some(ext));
            }
            cells.push(cell);
        }
        rows.push(Row::new(cells));
    }
    // Apply the per-row flagged/starred state (lengths validated
    // above against dto.rows).
    if let Some(flags) = &dto.flagged {
        for (row, flagged) in rows.iter_mut().zip(flags.iter()) {
            row.set_flagged(*flagged);
        }
    }
    if let Some(flags) = &dto.starred {
        for (row, starred) in rows.iter_mut().zip(flags.iter()) {
            row.set_starred(*starred);
        }
    }
    let mut grid = Grid::with_rows(column_model, rows).map_err(|e| e.to_string())?;
    match dto.mode.as_str() {
        "rows" => grid.set_mode(GridMode::Rows),
        "records" => grid.set_mode(GridMode::Records),
        other => return Err(format!("unknown grid mode: {other:?}")),
    }
    Ok(grid)
}

fn grid_from_dto_owned(dto: GridDto) -> Result<Grid, String> {
    validate_grid_dto(&dto)?;
    let GridDto {
        columns,
        key_column_index,
        mode,
        rows: dto_rows,
        recon,
        ext_data,
        flagged,
        starred,
    } = dto;
    let mut column_model = ColumnModel::new(columns).map_err(|e| e.to_string())?;
    column_model
        .set_key_column_index(key_column_index)
        .map_err(|e| e.to_string())?;
    let recon_matrix = recon.as_deref();
    let ext_matrix = ext_data.as_deref();
    let mut rows = Vec::with_capacity(dto_rows.len());
    for (i, r) in dto_rows.into_iter().enumerate() {
        let recon_row = recon_matrix.map(|m| &m[i]);
        let ext_row = ext_matrix.map(|m| &m[i]);
        let mut cells = Vec::with_capacity(r.len());
        for (j, cell_dto) in r.into_iter().enumerate() {
            let value = cell_from_dto_owned(cell_dto).map_err(|e| format!("row {i}: {e}"))?;
            let mut cell = Cell::new(value);
            if let Some(recon_value) = recon_row.and_then(|rr| rr[j].as_ref()) {
                let recon = Recon::from_json(recon_value)
                    .map_err(|e| format!("row {i} column {j}: invalid recon JSON: {e}"))?;
                cell.set_recon(Some(recon));
            }
            if let Some(ext_value) = ext_row.and_then(|er| er[j].as_ref()) {
                let ext = CellExtData::from_json(ext_value)
                    .map_err(|e| format!("row {i} column {j}: invalid ext data JSON: {e}"))?;
                cell.set_ext_data(Some(ext));
            }
            cells.push(cell);
        }
        rows.push(Row::new(cells));
    }
    if let Some(flags) = &flagged {
        for (row, &is_flagged) in rows.iter_mut().zip(flags.iter()) {
            row.set_flagged(is_flagged);
        }
    }
    if let Some(flags) = &starred {
        for (row, &is_starred) in rows.iter_mut().zip(flags.iter()) {
            row.set_starred(is_starred);
        }
    }
    let mut grid = Grid::with_rows(column_model, rows).map_err(|e| e.to_string())?;
    match mode.as_str() {
        "rows" => grid.set_mode(GridMode::Rows),
        "records" => grid.set_mode(GridMode::Records),
        other => return Err(format!("unknown grid mode: {other:?}")),
    }
    Ok(grid)
}

/// Parses a GridDto JSON string into a `Grid`. The input size is
/// checked before deserializing so an oversized payload is rejected
/// without allocating for it.
pub fn parse_grid(json: &str) -> Result<Grid, String> {
    if json.len() > MAX_IMPORT_BYTES {
        return Err(format!(
            "input of {} bytes exceeds the {MAX_IMPORT_BYTES}-byte budget",
            json.len()
        ));
    }
    let dto: GridDto =
        serde_json::from_str(json).map_err(|e| format!("JSON parse error: {e}"))?;
    grid_from_dto_owned(dto)
}

const MAX_PREALLOC_BYTES: usize = 64 * 1024 * 1024;

/// Single-pass JSON string escaping matching `serde_json` compact output
/// byte-for-byte (`\b`, `\f`, `\n`, `\r`, `\t`, `\"`, `\\`, and `\u00xx`
/// for remaining control bytes `< 0x20`).
fn push_serde_json_str(out: &mut Vec<u8>, s: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = s.as_bytes();
    let mut start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let esc: &[u8] = match b {
            b'"' => b"\\\"",
            b'\\' => b"\\\\",
            0x08 => b"\\b",
            b'\t' => b"\\t",
            b'\n' => b"\\n",
            0x0c => b"\\f",
            b'\r' => b"\\r",
            0x00..=0x1f => {
                out.extend_from_slice(&bytes[start..i]);
                out.extend_from_slice(&[
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    HEX[(b >> 4) as usize],
                    HEX[(b & 0x0f) as usize],
                ]);
                start = i + 1;
                continue;
            }
            _ => continue,
        };
        out.extend_from_slice(&bytes[start..i]);
        out.extend_from_slice(esc);
        start = i + 1;
    }
    if start < bytes.len() {
        out.extend_from_slice(&bytes[start..]);
    }
}

#[inline]
fn push_usize(out: &mut Vec<u8>, mut n: usize) {
    if n == 0 {
        out.push(b'0');
        return;
    }
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    out.extend_from_slice(&buf[i..]);
}

#[inline]
fn push_cell_dto_json(out: &mut Vec<u8>, value: &CellValue) {
    match value {
        CellValue::Null => out.extend_from_slice(br#""null""#),
        CellValue::String(s) => {
            out.extend_from_slice(br#"{"string":""#);
            push_serde_json_str(out, s);
            out.extend_from_slice(br#""}"#);
        }
        CellValue::Number(n) => {
            out.extend_from_slice(br#"{"number":"#);
            // Delegate float formatting to serde_json so non-finite values
            // become `null` and finite floats match byte-for-byte.
            serde_json::to_writer(&mut *out, n).expect("f64 JSON serialization cannot fail");
            out.push(b'}');
        }
        CellValue::Boolean(true) => out.extend_from_slice(br#"{"boolean":true}"#),
        CellValue::Boolean(false) => out.extend_from_slice(br#"{"boolean":false}"#),
        CellValue::Date(d) => {
            out.extend_from_slice(br#"{"date":""#);
            push_serde_json_str(out, d);
            out.extend_from_slice(br#""}"#);
        }
        CellValue::Error(e) => {
            out.extend_from_slice(br#"{"error":""#);
            push_serde_json_str(out, e);
            out.extend_from_slice(br#""}"#);
        }
    }
}

/// Serializes a `Grid` to its GridDto JSON string (compact).
pub fn grid_json(grid: &Grid) -> String {
    let names = grid.column_model().names();
    let rows = grid.rows();
    let (any_recon, any_ext_data, any_flagged, any_starred) = scan_grid_extras(grid);

    let col_bytes: usize = names.iter().map(|n| n.len().saturating_add(3)).sum();
    let est = 64usize
        .saturating_add(col_bytes)
        .saturating_add(rows.len().saturating_mul(names.len().saturating_mul(16).saturating_add(3)))
        .min(MAX_PREALLOC_BYTES);
    let mut out = Vec::with_capacity(est);

    out.extend_from_slice(br#"{"columns":["#);
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        out.push(b'"');
        push_serde_json_str(&mut out, name);
        out.push(b'"');
    }
    out.extend_from_slice(br#"],"key_column_index":"#);
    push_usize(&mut out, grid.column_model().key_column_index());
    out.extend_from_slice(br#","mode":""#);
    out.extend_from_slice(mode_str(grid.mode()).as_bytes());
    out.extend_from_slice(br#"","rows":["#);
    for (ri, row) in rows.iter().enumerate() {
        if ri > 0 {
            out.push(b',');
        }
        out.push(b'[');
        for (ci, cell) in row.cells().iter().enumerate() {
            if ci > 0 {
                out.push(b',');
            }
            push_cell_dto_json(&mut out, cell.value());
        }
        out.push(b']');
    }
    out.push(b']');

    if any_recon {
        out.extend_from_slice(br#","recon":["#);
        for (ri, row) in rows.iter().enumerate() {
            if ri > 0 {
                out.push(b',');
            }
            out.push(b'[');
            for (ci, cell) in row.cells().iter().enumerate() {
                if ci > 0 {
                    out.push(b',');
                }
                match cell.recon() {
                    Some(r) => serde_json::to_writer(&mut out, &r.to_json())
                        .expect("Recon JSON serialization cannot fail"),
                    None => out.extend_from_slice(b"null"),
                }
            }
            out.push(b']');
        }
        out.push(b']');
    }

    if any_ext_data {
        out.extend_from_slice(br#","ext_data":["#);
        for (ri, row) in rows.iter().enumerate() {
            if ri > 0 {
                out.push(b',');
            }
            out.push(b'[');
            for (ci, cell) in row.cells().iter().enumerate() {
                if ci > 0 {
                    out.push(b',');
                }
                match cell.ext_data() {
                    Some(ext) => serde_json::to_writer(&mut out, &ext.to_json())
                        .expect("CellExtData JSON serialization cannot fail"),
                    None => out.extend_from_slice(b"null"),
                }
            }
            out.push(b']');
        }
        out.push(b']');
    }

    if any_flagged {
        out.extend_from_slice(br#","flagged":["#);
        for (ri, row) in rows.iter().enumerate() {
            if ri > 0 {
                out.push(b',');
            }
            out.extend_from_slice(if row.flagged() { b"true" } else { b"false" });
        }
        out.push(b']');
    }

    if any_starred {
        out.extend_from_slice(br#","starred":["#);
        for (ri, row) in rows.iter().enumerate() {
            if ri > 0 {
                out.push(b',');
            }
            out.extend_from_slice(if row.starred() { b"true" } else { b"false" });
        }
        out.push(b']');
    }

    out.push(b'}');
    String::from_utf8(out).expect("GridDto serialization cannot fail")
}

// ---------------------------------------------------------------------------
// Demo grid (shared by the demo summary and the GridDto JSON export).
// ---------------------------------------------------------------------------

/// Builds the demo grid: 3 columns, 5 rows, key column `name` with some
/// blank cells (null and empty string) so records mode groups rows.
pub fn demo_grid() -> Grid {
    let columns =
        ColumnModel::new(vec!["name".to_string(), "dept".to_string(), "salary".to_string()])
            .expect("unique column names");
    let rows = vec![
        Row::from_values(vec![
            CellValue::string("Alice"),
            CellValue::string("Engineering"),
            CellValue::number(95000.0),
        ]),
        // blank (null) key cell: continues the record started by Alice
        Row::from_values(vec![
            CellValue::Null,
            CellValue::string("Engineering"),
            CellValue::number(87000.0),
        ]),
        // blank (empty string) key cell: also continues that record
        Row::from_values(vec![
            CellValue::string(""),
            CellValue::string("Sales"),
            CellValue::number(62000.0),
        ]),
        Row::from_values(vec![
            CellValue::string("Bob"),
            CellValue::string("Sales"),
            CellValue::number(58000.0),
        ]),
        Row::from_values(vec![
            CellValue::string("Carol"),
            CellValue::string("HR"),
            CellValue::Null,
        ]),
    ];
    Grid::with_rows(columns, rows).expect("row width matches column count")
}

// ---------------------------------------------------------------------------
// Domain logic: demo summary, round-trip check, summary (plain fns).
// ---------------------------------------------------------------------------

/// Minimal JSON string escaping (sufficient for the demo data).
fn escape_json_into(out: &mut String, s: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = s.as_bytes();
    let mut start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0x00..=0x1f => {
                out.push_str(&s[start..i]);
                let buf = [
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    HEX[(b >> 4) as usize],
                    HEX[(b & 0x0f) as usize],
                ];
                out.push_str(std::str::from_utf8(&buf).expect("ASCII escape sequence"));
                start = i + 1;
                continue;
            }
            _ => continue,
        };
        out.push_str(&s[start..i]);
        out.push_str(esc);
        start = i + 1;
    }
    if start < bytes.len() {
        out.push_str(&s[start..]);
    }
}

/// Builds the demo grid, computes records, and serializes a small JSON
/// summary (the records-mode demo JSON shown in the browser).
pub fn demo_summary_json() -> String {
    let grid = demo_grid();
    let records = grid.records();
    let key_idx = grid.column_model().key_column_index();

    let mut s = String::with_capacity(512);
    s.push_str("{\"grid\":\"refiners-core wasm demo\"");
    write!(s, ",\"mode\":\"{}\"", mode_str(grid.mode()))
        .expect("writing to String cannot fail");
    write!(s, ",\"row_count\":{}", grid.len()).expect("writing to String cannot fail");
    write!(s, ",\"column_count\":{}", grid.column_model().len())
        .expect("writing to String cannot fail");

    s.push_str(",\"columns\":[");
    for (i, name) in grid.column_model().names().iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push('"');
        escape_json_into(&mut s, name);
        s.push('"');
    }
    s.push(']');

    write!(
        s,
        ",\"key_column\":\"{}\"",
        grid.column_model().name(key_idx).unwrap_or("?")
    )
    .expect("writing to String cannot fail");
    write!(s, ",\"record_count\":{}", records.len()).expect("writing to String cannot fail");

    s.push_str(",\"records\":[");
    for (i, rec) in records.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let key_cell = grid
            .row(rec.from_row_index)
            .ok()
            .and_then(|r| r.get(key_idx))
            .map(|c| c.value().to_string())
            .unwrap_or_default();
        s.push_str("{\"index\":");
        write!(s, "{}", rec.index).expect("writing to String cannot fail");
        write!(s, ",\"from_row\":{}", rec.from_row_index).expect("writing to String cannot fail");
        write!(s, ",\"to_row\":{}", rec.to_row_index).expect("writing to String cannot fail");
        write!(s, ",\"row_count\":{}", rec.row_count()).expect("writing to String cannot fail");
        s.push_str(",\"key\":\"");
        escape_json_into(&mut s, &key_cell);
        s.push_str("\"}");
    }
    s.push_str("]}");

    s
}

/// Round-trip check: parse `json` into GridDto -> Grid, re-serialize, and
/// compare with the input string. Returns 1 if byte-identical, 0 if it
/// parses/validates but serializes differently, -1 on a parse or grid
/// validation error.
pub fn roundtrip_check(json: &str) -> i32 {
    let grid = match parse_grid(json) {
        Ok(g) => g,
        Err(_) => return -1,
    };
    if grid_json(&grid) == json {
        1
    } else {
        0
    }
}

fn error_json(msg: &str) -> String {
    let mut out = Vec::with_capacity(msg.len().saturating_add(14));
    out.extend_from_slice(br#"{"error":""#);
    push_serde_json_str(&mut out, msg);
    out.extend_from_slice(br#""}"#);
    String::from_utf8(out).expect("error JSON is valid UTF-8")
}

/// Builds the small JSON summary of a grid: row/column/record counts,
/// column names, mode, key column, and the first row's first cell.
fn build_summary_json(grid: &Grid) -> String {
    let names = grid.column_model().names();
    let col_bytes: usize = names.iter().map(|n| n.len().saturating_add(3)).sum();
    let mut out = Vec::with_capacity(160usize.saturating_add(col_bytes));

    // Keys emitted in alphabetical order to match `serde_json::json!`
    // (BTreeMap-backed without `preserve_order`).
    out.extend_from_slice(br#"{"column_count":"#);
    push_usize(&mut out, grid.column_model().len());
    out.extend_from_slice(br#","columns":["#);
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        out.push(b'"');
        push_serde_json_str(&mut out, name);
        out.push(b'"');
    }
    out.extend_from_slice(br#"],"first_row_first_cell":"#);
    match grid.rows().first().and_then(|r| r.get(0)) {
        Some(cell) => push_cell_dto_json(&mut out, cell.value()),
        None => out.extend_from_slice(b"null"),
    }
    out.extend_from_slice(br#","key_column_index":"#);
    push_usize(&mut out, grid.column_model().key_column_index());
    out.extend_from_slice(br#","mode":""#);
    out.extend_from_slice(mode_str(grid.mode()).as_bytes());
    out.extend_from_slice(br#"","record_count":"#);
    push_usize(&mut out, grid.records().len());
    out.extend_from_slice(br#","row_count":"#);
    push_usize(&mut out, grid.len());
    out.push(b'}');

    String::from_utf8(out).expect("summary JSON is valid UTF-8")
}

/// Returns the JSON summary of the grid described by `json`, or an
/// `{"error": ...}` object if it cannot be parsed/validated.
pub fn summary_json(json: &str) -> String {
    match parse_grid(json) {
        Ok(grid) => build_summary_json(&grid),
        Err(e) => error_json(&e),
    }
}

// ---------------------------------------------------------------------------
// wasm-bindgen wrapper exports (thin; all logic above).
// ---------------------------------------------------------------------------

/// Trivial export proving JS -> wasm calls work.
#[wasm_bindgen]
pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

/// The records-mode demo JSON (demo grid + `grid.records()` summary).
#[wasm_bindgen]
pub fn demo_summary() -> String {
    demo_summary_json()
}

/// The demo grid serialized as GridDto JSON (what gets saved to OPFS).
#[wasm_bindgen]
pub fn grid_to_json() -> String {
    grid_json(&demo_grid())
}

/// 1 = re-serialization byte-identical to `json`, 0 = differs,
/// -1 = parse or grid validation error.
#[wasm_bindgen]
pub fn json_roundtrip_check(json: &str) -> i32 {
    roundtrip_check(json)
}

/// Summary of the grid in `json`, or an `{"error": ...}` object.
#[wasm_bindgen]
pub fn json_summary(json: &str) -> String {
    summary_json(json)
}

// ---------------------------------------------------------------------------
// OPFS persistence (wasm only, via the `opfs` crate).
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
mod opfs_io {
    use opfs::persistent::app_specific_dir;
    use opfs::{CreateWritableOptions, GetFileHandleOptions};
    // Import the traits so their methods are callable on the handle types.
    use opfs::{DirectoryHandle as _, FileHandle as _, WritableFileStream as _};
    use refiners_core::importer::MAX_IMPORT_BYTES;
    use wasm_bindgen::JsValue;

    pub const PROJECT_FILE: &str = "project.json";
    /// OPFS file holding the operation history (the
    /// `refiners_export::archive_exporter::history_to_json` shape), saved
    /// alongside the grid so a load can restore the undo/redo branches.
    pub const HISTORY_FILE: &str = "history.json";
    /// OPFS file holding the custom facet value labels (#1011) for the
    /// default current-session project (`project`). For other projects
    /// this file name is produced by
    /// [`crate::projects::facet_labels_file_name`] for `project`; it
    /// also serves as the backward-compatibility fallback when loading
    /// any other project whose own sidecar is absent (older saves
    /// kept every project's labels here). The shape is the app layer's
    /// `facet_labels_to_json` output.
    pub const FACET_LABELS_FILE: &str = "facet_labels.json";

    /// Writes `json` to `name` in the OPFS root, returning the number
    /// of bytes written. Inputs over the import byte budget are
    /// rejected so OPFS usage stays bounded, and the browser storage
    /// quota is checked first (a failed estimate never blocks the
    /// write — see [`crate::quota::ensure_space`]).
    async fn write_file(name: &str, json: &str) -> Result<usize, JsValue> {
        if json.len() > MAX_IMPORT_BYTES {
            return Err(JsValue::from_str(&format!(
                "refusing to save {} bytes: exceeds the {MAX_IMPORT_BYTES}-byte budget",
                json.len()
            )));
        }
        crate::quota::ensure_space(json.len())
            .await
            .map_err(|e| JsValue::from_str(&e))?;
        let dir = app_specific_dir().await?;
        let mut file = dir
            .get_file_handle_with_options(name, &GetFileHandleOptions { create: true })
            .await?;
        let mut writer = file
            .create_writable_with_options(&CreateWritableOptions {
                keep_existing_data: false,
            })
            .await?;
        let bytes = json.as_bytes();
        writer.write_at_cursor_pos(bytes).await?;
        writer.close().await?;
        Ok(bytes.len())
    }

    /// Reads `name` from the OPFS root back as a string. The file size
    /// is checked before reading so an oversized file is rejected
    /// without allocating for its contents.
    async fn read_file(name: &str) -> Result<String, JsValue> {
        let dir = app_specific_dir().await?;
        let file = dir
            .get_file_handle_with_options(name, &GetFileHandleOptions { create: false })
            .await?;
        let size = file.size().await?;
        if size > MAX_IMPORT_BYTES {
            return Err(JsValue::from_str(&format!(
                "{name} is {size} bytes, exceeding the {MAX_IMPORT_BYTES}-byte load budget"
            )));
        }
        let bytes = file.read().await?;
        String::from_utf8(bytes)
            .map_err(|e| JsValue::from_str(&format!("{name} is not valid UTF-8: {e}")))
    }

    /// True when `err` is the DOMException raised for a missing file
    /// (`NotFoundError`), so older saves without the file can fall back.
    fn is_not_found(err: &JsValue) -> bool {
        js_sys::Reflect::get(err, &JsValue::from_str("name"))
            .ok()
            .and_then(|v| v.as_string())
            .map(|name| name == "NotFoundError")
            .unwrap_or(false)
    }

    /// Writes `json` to `project.json` in the OPFS root, returning the
    /// number of bytes written.
    pub async fn save(json: &str) -> Result<usize, JsValue> {
        write_file(PROJECT_FILE, json).await
    }

    /// Writes the history JSON to `history.json` in the OPFS root,
    /// returning the number of bytes written.
    pub async fn save_history(json: &str) -> Result<usize, JsValue> {
        write_file(HISTORY_FILE, json).await
    }

    /// Writes the facet labels JSON to the project's sidecar file (see
    /// [`crate::projects::facet_labels_file_name`]), returning the
    /// number of bytes written. The project name is validated with the
    /// shared project-name rules first.
    pub async fn save_facet_labels(project: &str, json: &str) -> Result<usize, JsValue> {
        let name = crate::projects::validate_project_name(project)
            .map_err(|e| JsValue::from_str(&e))?;
        let file = crate::projects::facet_labels_file_name(&name);
        write_file(&file, json).await
    }

    /// Reads `project.json` from the OPFS root back as a string.
    pub async fn load() -> Result<String, JsValue> {
        read_file(PROJECT_FILE).await
    }

    /// Reads `history.json` from the OPFS root back as a string.
    /// Returns `Ok(None)` when the file does not exist (older saves
    /// without a history), so the caller can fall back to a grid-only
    /// load; other errors (oversized file, invalid UTF-8) propagate.
    pub async fn load_history() -> Result<Option<String>, JsValue> {
        let dir = app_specific_dir().await?;
        let file = match dir
            .get_file_handle_with_options(HISTORY_FILE, &GetFileHandleOptions { create: false })
            .await
        {
            Ok(file) => file,
            Err(e) => {
                if is_not_found(&e) {
                    return Ok(None);
                }
                return Err(e);
            }
        };
        let size = file.size().await?;
        if size > MAX_IMPORT_BYTES {
            return Err(JsValue::from_str(&format!(
                "{HISTORY_FILE} is {size} bytes, exceeding the {MAX_IMPORT_BYTES}-byte load budget"
            )));
        }
        let bytes = file.read().await?;
        let text = String::from_utf8(bytes).map_err(|e| {
            JsValue::from_str(&format!("{HISTORY_FILE} is not valid UTF-8: {e}"))
        })?;
        Ok(Some(text))
    }

    /// Reads `name` from the OPFS root back as a string, returning
    /// `Ok(None)` when the file does not exist (`NotFoundError`) so
    /// callers can fall back; other errors (oversized file, invalid
    /// UTF-8) propagate. Same budgets as [`read_file`].
    async fn read_file_optional(name: &str) -> Result<Option<String>, JsValue> {
        let dir = app_specific_dir().await?;
        let file = match dir
            .get_file_handle_with_options(name, &GetFileHandleOptions { create: false })
            .await
        {
            Ok(file) => file,
            Err(e) => {
                if is_not_found(&e) {
                    return Ok(None);
                }
                return Err(e);
            }
        };
        let size = file.size().await?;
        if size > MAX_IMPORT_BYTES {
            return Err(JsValue::from_str(&format!(
                "{name} is {size} bytes, exceeding the {MAX_IMPORT_BYTES}-byte load budget"
            )));
        }
        let bytes = file.read().await?;
        let text = String::from_utf8(bytes)
            .map_err(|e| JsValue::from_str(&format!("{name} is not valid UTF-8: {e}")))?;
        Ok(Some(text))
    }

    /// Reads a project's facet-labels sidecar back as a string.
    /// Returns `Ok(None)` when neither the project's own sidecar nor
    /// the global `facet_labels.json` fallback exists, so the caller
    /// can fall back to no labels. When the project's own sidecar is
    /// absent but the global `facet_labels.json` exists (an older save
    /// were keyed per project), the global file's contents are returned
    /// — the next save migrates the labels to the per-project file.
    /// Other errors (oversized file, invalid UTF-8) propagate.
    pub async fn load_facet_labels(project: &str) -> Result<Option<String>, JsValue> {
        let name = crate::projects::validate_project_name(project)
            .map_err(|e| JsValue::from_str(&e))?;
        let file = crate::projects::facet_labels_file_name(&name);
        if let Some(text) = read_file_optional(&file).await? {
            return Ok(Some(text));
        }
        // Backward compatibility with the global `facet_labels.json` file. For
        // the `project` session pair the sidecar IS the global file, so
        // there is nothing left to fall back to.
        if file != FACET_LABELS_FILE {
            read_file_optional(FACET_LABELS_FILE).await
        } else {
            Ok(None)
        }
    }
}

/// True when the browser exposes OPFS (`navigator.storage.getDirectory`).
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn opfs_available() -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let storage = window.navigator().storage();
    js_sys::Reflect::get(storage.as_ref(), &JsValue::from_str("getDirectory"))
        .map(|v| v.is_function())
        .unwrap_or(false)
}

/// Saves `json` to `project.json` in the OPFS root; resolves to the number
/// of bytes written.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub async fn save_project_opfs(json: &str) -> Result<usize, JsValue> {
    opfs_io::save(json).await
}

/// Loads `project.json` from the OPFS root; resolves to its contents.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub async fn load_project_opfs() -> Result<String, JsValue> {
    opfs_io::load().await
}

/// Saves the history JSON to `history.json` in the OPFS root; resolves
/// to the number of bytes written.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub async fn save_history_opfs(json: &str) -> Result<usize, JsValue> {
    opfs_io::save_history(json).await
}

/// Loads `history.json` from the OPFS root; resolves to its contents,
/// or to `undefined` when no history file exists (older saves without
/// a history), so the caller can fall back to a grid-only load.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub async fn load_history_opfs() -> Result<Option<String>, JsValue> {
    opfs_io::load_history().await
}

/// Saves the facet labels JSON to the project's sidecar file in the
/// OPFS root (see `projects::facet_labels_file_name`); resolves to the
/// number of bytes written (#1011).
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub async fn save_facet_labels_opfs(project: &str, json: &str) -> Result<usize, JsValue> {
    opfs_io::save_facet_labels(project, json).await
}

/// Loads a project's facet-labels sidecar from the OPFS root; resolves
/// to its contents, or to `undefined` when neither the project's own
/// sidecar nor the global `facet_labels.json` fallback exists (older
/// saves without labels), so the caller can fall back to no labels
/// (#1011). When the own sidecar is absent the global file is used as
/// a fallback and the next save migrates the labels to the per-project
/// file.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub async fn load_facet_labels_opfs(project: &str) -> Result<Option<String>, JsValue> {
    opfs_io::load_facet_labels(project).await
}

// ---------------------------------------------------------------------------
// Native tests (the wasm/OPFS wrappers are exercised in the browser).
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dto_roundtrip_preserves_grid_equality() {
        let grid = demo_grid();
        let json = grid_json(&grid);
        let grid2 = parse_grid(&json).unwrap();
        // Grid derives PartialEq: the round-trip must preserve everything.
        assert_eq!(grid, grid2);
        // ...and re-serialization is byte-identical.
        assert_eq!(json, grid_json(&grid2));
    }

    // dto roundtrip preserves mode and key column
    #[test]
    fn dto_rt_keep_mode_and_key_col() {
        let mut grid = demo_grid();
        grid.set_mode(GridMode::Records);
        grid.column_model_mut().set_key_column_index(1).unwrap();
        let json = grid_json(&grid);
        let dto: GridDto = serde_json::from_str(&json).unwrap();
        assert_eq!(dto.mode, "records");
        assert_eq!(dto.key_column_index, 1);
        let grid2 = parse_grid(&json).unwrap();
        assert_eq!(grid, grid2);
        assert_eq!(grid2.mode(), GridMode::Records);
        assert_eq!(grid2.column_model().key_column_index(), 1);
        // records() reflects the restored key column: grouping by "dept".
        assert_eq!(grid2.records().len(), grid.records().len());
    }

    #[test]
    fn grid_from_dto_rejects_invalid_input() {
        // unknown mode
        let mut dto = grid_to_dto(&demo_grid());
        dto.mode = "sideways".to_string();
        assert!(grid_from_dto(&dto).is_err());
        // row-width mismatch
        let mut dto = grid_to_dto(&demo_grid());
        dto.rows[0].pop();
        assert!(grid_from_dto(&dto).is_err());
        // out-of-range key column
        let mut dto = grid_to_dto(&demo_grid());
        dto.key_column_index = 99;
        assert!(grid_from_dto(&dto).is_err());
    }

    // parse grid reports parse and validation errors
    #[test]
    fn parse_grid_reports_parse_and_vld_errs() {
        let err = parse_grid("this is not json {").unwrap_err();
        assert!(err.contains("JSON parse error"));
        // valid JSON, but not a valid GridDto
        assert!(parse_grid("{\"hello\":\"world\"}").is_err());
    }

    #[test]
    fn grid_from_dto_rejects_invalid_date_cells() {
        let mut dto = grid_to_dto(&demo_grid());
        dto.rows[0][0] = CellDto::Date("not-a-date".to_string());
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("invalid date cell"), "unexpected error: {err}");
        // a valid ISO-8601 UTC date still loads
        let mut dto = grid_to_dto(&demo_grid());
        dto.rows[0][0] = CellDto::Date("2026-01-02T03:04:05Z".to_string());
        assert!(grid_from_dto(&dto).is_ok());
    }

    #[test]
    fn grid_from_dto_enforces_column_budget() {
        let mut dto = grid_to_dto(&demo_grid());
        dto.columns = (0..MAX_COLUMNS + 1).map(|i| format!("c{i}")).collect();
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("column budget"), "unexpected error: {err}");
    }

    #[test]
    fn grid_from_dto_enforces_row_width_budget() {
        let mut dto = grid_to_dto(&demo_grid());
        dto.rows[0] = vec![CellDto::Null; MAX_COLUMNS + 1];
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("column budget"), "unexpected error: {err}");
    }

    #[test]
    fn grid_from_dto_enforces_row_count_budget() {
        let mut dto = grid_to_dto(&demo_grid());
        dto.rows = vec![Vec::new(); MAX_IMPORT_ROWS + 1];
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("row budget"), "unexpected error: {err}");
    }

    #[test]
    fn grid_from_dto_enforces_cell_text_budget() {
        let mut dto = grid_to_dto(&demo_grid());
        dto.rows[0][0] = CellDto::String("x".repeat(MAX_CELL_TEXT_BYTES + 1));
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("cell text budget"), "unexpected error: {err}");
    }

    // roundtrip check returns 1 for valid input
    #[test]
    fn rt_check_ret_1_for_valid_input() {
        let json = grid_json(&demo_grid());
        assert_eq!(roundtrip_check(&json), 1);
    }

    // roundtrip check returns 0 for reformatted but equal json
    #[test]
    fn rt_check_ret_0_reformatted_but_equal() {
        // Same data, pretty-printed: parses and validates fine, but the
        // compact re-serialization differs byte-wise.
        let pretty = serde_json::to_string_pretty(&grid_to_dto(&demo_grid())).unwrap();
        assert_eq!(roundtrip_check(&pretty), 0);
    }

    // roundtrip check returns minus 1 for garbage
    #[test]
    fn rt_check_ret_minus_1_for_garbage() {
        assert_eq!(roundtrip_check("this is not json {"), -1);
        assert_eq!(roundtrip_check("{\"hello\":\"world\"}"), -1);
        assert_eq!(roundtrip_check(""), -1);
    }

    #[test]
    fn summary_reports_expected_counts() {
        let json = grid_json(&demo_grid());
        let summary: serde_json::Value = serde_json::from_str(&summary_json(&json)).unwrap();
        assert_eq!(summary["row_count"], serde_json::json!(5));
        assert_eq!(summary["column_count"], serde_json::json!(3));
        assert_eq!(summary["record_count"], serde_json::json!(3));
        assert_eq!(summary["mode"], serde_json::json!("rows"));
        assert_eq!(summary["key_column_index"], serde_json::json!(0));
        let columns = summary["columns"].as_array().unwrap();
        assert_eq!(columns.len(), 3);
        assert_eq!(columns[0], serde_json::json!("name"));
        // first row, first cell: the string "Alice"
        assert_eq!(
            summary["first_row_first_cell"],
            serde_json::json!({ "string": "Alice" })
        );
    }

    #[test]
    fn summary_reports_error_for_invalid_input() {
        let summary: serde_json::Value = serde_json::from_str(&summary_json("nope")).unwrap();
        assert!(summary["error"].is_string());
        assert!(summary["error"]
            .as_str()
            .unwrap()
            .contains("JSON parse error"));
    }

    #[test]
    fn grid_json_is_deterministic() {
        assert_eq!(grid_json(&demo_grid()), grid_json(&demo_grid()));
    }

    #[test]
    fn demo_summary_and_add_still_work() {
        // The sync wasm-bindgen wrappers are plain fns on native targets.
        assert_eq!(add(2, 40), 42);
        let v: serde_json::Value = serde_json::from_str(&demo_summary()).unwrap();
        assert_eq!(v["row_count"], serde_json::json!(5));
        assert_eq!(v["record_count"], serde_json::json!(3));
        let records = v["records"].as_array().unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0]["key"], serde_json::json!("Alice"));
        // grid_to_json exports the same demo grid via the DTO
        let dto: GridDto = serde_json::from_str(&grid_to_json()).unwrap();
        assert_eq!(dto.columns, vec!["name", "dept", "salary"]);
        assert_eq!(dto.rows.len(), 5);
    }

    // ---- recon round-trip ----

    /// A recon state for the round-trip tests (matched judgment with
    /// one candidate).
    fn sample_recon() -> Recon {
        let candidate = refiners_core::ReconCandidate {
            id: "Q42".to_string(),
            name: "Douglas Adams".to_string(),
            types: vec!["Q5".to_string()],
            score: 87.5,
        };
        Recon {
            judgment: refiners_core::ReconJudgment::Matched,
            matched: Some(candidate.clone()),
            candidates: vec![candidate],
            service: "https://recon.example/api".to_string(),
            error: None,
        }
    }

    /// A demo grid whose first cell carries recon data.
    fn recon_grid() -> Grid {
        let mut grid = demo_grid();
        grid.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(sample_recon()));
        grid
    }

    /// A recon matrix matching the demo grid's shape (5x3), all null.
    fn empty_recon_matrix() -> Vec<Vec<Option<serde_json::Value>>> {
        vec![vec![None; 3]; 5]
    }

    #[test]
    fn dto_roundtrip_preserves_recon() {
        let grid = recon_grid();
        let json = grid_json(&grid);
        assert!(json.contains("\"recon\""), "recon missing from DTO: {json}");
        let grid2 = parse_grid(&json).unwrap();
        // Grid/Cell derive PartialEq over recon too.
        assert_eq!(grid, grid2);
        assert_eq!(
            grid2.row(0).unwrap().get(0).unwrap().recon(),
            Some(&sample_recon())
        );
        // Re-serialization is byte-identical.
        assert_eq!(json, grid_json(&grid2));
    }

    // grid json omits recon when no cell has it
    #[test]
    fn grid_json_omits_recon_no_cell_has() {
        // Recon-free grids omit the recon matrix.
        let json = grid_json(&demo_grid());
        assert!(!json.contains("\"recon\""), "unexpected recon key: {json}");
        let dto: GridDto = serde_json::from_str(&json).unwrap();
        assert!(dto.recon.is_none());
    }

    // older files without recon field still load
    #[test]
    fn older_files_wo_recon_field_still_load() {
        // A pre-recon saved file (no "recon" key) deserializes with the
        // field defaulting to None and loads fine.
        let json = grid_json(&demo_grid());
        let dto: GridDto = serde_json::from_str(&json).unwrap();
        assert!(dto.recon.is_none());
        assert!(grid_from_dto(&dto).is_ok());
    }

    // grid json round trips flagged and starred rows
    #[test]
    fn grid_json_round_trips_flagged_starred() {
        let mut grid = demo_grid();
        grid.row_mut(0).unwrap().set_flagged(true);
        grid.row_mut(2).unwrap().set_starred(true);
        grid.row_mut(4).unwrap().set_flagged(true);
        grid.row_mut(4).unwrap().set_starred(true);
        let json = grid_json(&grid);
        assert!(json.contains("\"flagged\""), "missing flagged: {json}");
        assert!(json.contains("\"starred\""), "missing starred: {json}");
        let loaded = parse_grid(&json).unwrap();
        assert!(loaded.row(0).unwrap().flagged());
        assert!(!loaded.row(0).unwrap().starred());
        assert!(!loaded.row(1).unwrap().flagged());
        assert!(!loaded.row(1).unwrap().starred());
        assert!(!loaded.row(2).unwrap().flagged());
        assert!(loaded.row(2).unwrap().starred());
        assert!(loaded.row(4).unwrap().flagged());
        assert!(loaded.row(4).unwrap().starred());
        // Cell values and shape are untouched by the round-trip.
        assert_eq!(loaded.len(), grid.len());
        assert_eq!(
            loaded.column_model().names(),
            grid.column_model().names()
        );
    }

    // grid json omits flagged and starred when no row has them
    #[test]
    fn grid_json_omits_flagged_starred_no_row() {
        // Unflagged grids omit the flagged/starred vectors.
        let json = grid_json(&demo_grid());
        assert!(!json.contains("\"flagged\""), "unexpected flagged: {json}");
        assert!(!json.contains("\"starred\""), "unexpected starred: {json}");
        let dto: GridDto = serde_json::from_str(&json).unwrap();
        assert!(dto.flagged.is_none());
        assert!(dto.starred.is_none());
        // Older files without the fields still load.
        assert!(grid_from_dto(&dto).is_ok());
    }

    // grid from dto rejects flag vector shape mismatch
    #[test]
    fn grid_dto_rej_flag_vector_shape_mismatch() {
        let mut dto = grid_to_dto(&demo_grid());
        dto.flagged = Some(vec![true, false]); // 2 entries, expected 5
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("flagged vector"), "unexpected error: {err}");

        let mut dto = grid_to_dto(&demo_grid());
        dto.starred = Some(vec![false; 6]); // 6 entries, expected 5
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("starred vector"), "unexpected error: {err}");
    }

    // grid from dto rejects malicious recon json
    #[test]
    fn grid_from_dto_rej_malicious_recon_json() {
        // Error message together with a non-empty candidate list
        // violates OpenRefine's invariant.
        let mut dto = grid_to_dto(&demo_grid());
        let mut matrix = empty_recon_matrix();
        matrix[0][0] = Some(serde_json::json!({
            "j": "error",
            "e": "boom",
            "c": [{"id": "Q1", "name": "x", "types": [], "score": 1.0}]
        }));
        dto.recon = Some(matrix);
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("recon"), "unexpected error: {err}");

        // Unknown judgment string.
        let mut dto = grid_to_dto(&demo_grid());
        let mut matrix = empty_recon_matrix();
        matrix[0][0] = Some(serde_json::json!({"j": "supermatched"}));
        dto.recon = Some(matrix);
        assert!(grid_from_dto(&dto).unwrap_err().contains("recon"));

        // Recon value that is not an object at all.
        let mut dto = grid_to_dto(&demo_grid());
        let mut matrix = empty_recon_matrix();
        matrix[0][0] = Some(serde_json::json!("not an object"));
        dto.recon = Some(matrix);
        assert!(grid_from_dto(&dto).unwrap_err().contains("recon"));
    }

    // grid from dto rejects recon matrix shape mismatch
    #[test]
    fn grid_dto_rej_recon_matrix_shape_mismatch() {
        let mut dto = grid_to_dto(&demo_grid());
        dto.recon = Some(vec![vec![None; 3]]); // 1 row, expected 5
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("recon matrix"), "unexpected error: {err}");

        let mut dto = grid_to_dto(&demo_grid());
        let mut matrix = empty_recon_matrix();
        matrix[0] = vec![None; 2]; // wrong width
        dto.recon = Some(matrix);
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("recon row 0"), "unexpected error: {err}");
    }

    // parse grid surfaces recon errors end to end
    #[test]
    fn parse_grid_surfaces_recon_errs_end_end() {
        // Through the full JSON path (serde -> grid_from_dto), as an
        // OPFS-loaded file would arrive.
        let mut dto = grid_to_dto(&demo_grid());
        let mut matrix = empty_recon_matrix();
        matrix[0][0] = Some(serde_json::json!({
            "j": "error",
            "e": "boom",
            "c": [{"id": "Q1", "name": "x", "types": [], "score": 1.0}]
        }));
        dto.recon = Some(matrix);
        let json = serde_json::to_string(&dto).unwrap();
        let err = parse_grid(&json).unwrap_err();
        assert!(err.contains("recon"), "unexpected error: {err}");
    }

    // ---- ext_data round-trip ----

    /// Extended data for the round-trip tests (string + number values,
    /// which round-trip exactly; the date limitation has its own test).
    fn sample_ext_data() -> CellExtData {
        let mut ext = CellExtData::new();
        ext.insert("P19", CellValue::string("Cambridge"));
        ext.insert("P569", CellValue::number(1952.0));
        ext
    }

    /// A demo grid whose first cell carries extended data.
    fn ext_data_grid() -> Grid {
        let mut grid = demo_grid();
        grid.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_ext_data(Some(sample_ext_data()));
        grid
    }

    /// An ext_data matrix matching the demo grid's shape (5x3), all null.
    fn empty_ext_data_matrix() -> Vec<Vec<Option<serde_json::Value>>> {
        vec![vec![None; 3]; 5]
    }

    #[test]
    fn dto_roundtrip_preserves_ext_data() {
        let grid = ext_data_grid();
        let json = grid_json(&grid);
        assert!(
            json.contains("\"ext_data\""),
            "ext_data missing from DTO: {json}"
        );
        let grid2 = parse_grid(&json).unwrap();
        // Grid/Cell derive PartialEq over ext_data too.
        assert_eq!(grid, grid2);
        let ext = grid2.row(0).unwrap().get(0).unwrap().ext_data().unwrap();
        assert_eq!(ext.get("P19"), Some(&CellValue::string("Cambridge")));
        // Re-serialization is byte-identical.
        assert_eq!(json, grid_json(&grid2));
    }

    // dto roundtrip preserves recon and ext data together
    #[test]
    fn dto_rt_keep_recon_and_ext_data_together() {
        let mut grid = ext_data_grid();
        grid.row_mut(1)
            .unwrap()
            .get_mut(1)
            .unwrap()
            .set_recon(Some(sample_recon()));
        let json = grid_json(&grid);
        let grid2 = parse_grid(&json).unwrap();
        assert_eq!(grid, grid2);
        assert!(grid2.row(0).unwrap().get(0).unwrap().ext_data().is_some());
        assert!(grid2.row(1).unwrap().get(1).unwrap().recon().is_some());
    }

    // grid json omits ext data when no cell has it
    #[test]
    fn grid_json_omits_ext_data_no_cell_has() {
        // Ext-data-free grids omit the ext_data matrix.
        let json = grid_json(&demo_grid());
        assert!(
            !json.contains("\"ext_data\""),
            "unexpected ext_data key: {json}"
        );
        let dto: GridDto = serde_json::from_str(&json).unwrap();
        assert!(dto.ext_data.is_none());
    }

    // older files without ext data field still load
    #[test]
    fn older_files_wo_ext_data_field_still_load() {
        // A pre-ext-data saved file (no "ext_data" key) deserializes
        // with the field defaulting to None and loads fine.
        let json = grid_json(&demo_grid());
        let dto: GridDto = serde_json::from_str(&json).unwrap();
        assert!(dto.ext_data.is_none());
        assert!(grid_from_dto(&dto).is_ok());
    }

    // ext data date values round trip as plain strings
    #[test]
    fn ext_data_date_values_rt_as_plain_strings() {
        // Documented limitation: the ext-data JSON shape carries no
        // type tag, so a date value comes back as a plain string (the
        // re-serialized bytes are still identical).
        let mut grid = demo_grid();
        let mut ext = CellExtData::new();
        ext.insert(
            "P569",
            CellValue::date("1952-03-11T00:00:00Z").unwrap(),
        );
        grid.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_ext_data(Some(ext));
        let json = grid_json(&grid);
        let grid2 = parse_grid(&json).unwrap();
        let loaded = grid2.row(0).unwrap().get(0).unwrap().ext_data().unwrap();
        assert_eq!(
            loaded.get("P569"),
            Some(&CellValue::string("1952-03-11T00:00:00Z"))
        );
        assert_eq!(json, grid_json(&grid2));
    }

    // grid from dto rejects malicious ext data json
    #[test]
    fn grid_dto_rej_malicious_ext_data_json() {
        // Not an object at all.
        let mut dto = grid_to_dto(&demo_grid());
        let mut matrix = empty_ext_data_matrix();
        matrix[0][0] = Some(serde_json::json!("not an object"));
        dto.ext_data = Some(matrix);
        assert!(grid_from_dto(&dto).unwrap_err().contains("ext data"));

        // Missing the "entries" array.
        let mut dto = grid_to_dto(&demo_grid());
        let mut matrix = empty_ext_data_matrix();
        matrix[0][0] = Some(serde_json::json!({"foo": 1}));
        dto.ext_data = Some(matrix);
        assert!(grid_from_dto(&dto).unwrap_err().contains("ext data"));

        // Entry value that cannot be stored in a cell (an array).
        let mut dto = grid_to_dto(&demo_grid());
        let mut matrix = empty_ext_data_matrix();
        matrix[0][0] = Some(serde_json::json!({
            "entries": [{"id": "P1", "value": [1, 2]}]
        }));
        dto.ext_data = Some(matrix);
        assert!(grid_from_dto(&dto).unwrap_err().contains("ext data"));
    }

    // grid from dto rejects ext data matrix shape mismatch
    #[test]
    fn grid_dto_rej_ext_data_matrix_shape() {
        let mut dto = grid_to_dto(&demo_grid());
        dto.ext_data = Some(vec![vec![None; 3]]); // 1 row, expected 5
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("ext_data matrix"), "unexpected error: {err}");

        let mut dto = grid_to_dto(&demo_grid());
        let mut matrix = empty_ext_data_matrix();
        matrix[0] = vec![None; 2]; // wrong width
        dto.ext_data = Some(matrix);
        let err = grid_from_dto(&dto).unwrap_err();
        assert!(err.contains("ext_data row 0"), "unexpected error: {err}");
    }

    // parse grid surfaces ext data errors end to end
    #[test]
    fn parse_grid_surfaces_ext_data_errs_end() {
        // Through the full JSON path (serde -> grid_from_dto), as an
        // OPFS-loaded file would arrive.
        let mut dto = grid_to_dto(&demo_grid());
        let mut matrix = empty_ext_data_matrix();
        matrix[0][0] = Some(serde_json::json!("not an object"));
        dto.ext_data = Some(matrix);
        let json = serde_json::to_string(&dto).unwrap();
        let err = parse_grid(&json).unwrap_err();
        assert!(err.contains("ext data"), "unexpected error: {err}");
    }
}
