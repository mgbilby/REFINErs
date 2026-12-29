//! Project archive export: a `.tar.gz` containing the grid and the
//! operation history as JSON.
//!
//! The archive holds two entries, plus an optional third:
//!
//! * `grid.json` — the grid (or the given row subset) as pretty-printed
//!   JSON, byte-identical to [`crate::export_json`] output: an array
//!   with one object per row, keyed by column name.
//! * `history.json` — the undo/redo history as
//!   `{"past": [...], "future": [...]}`. Each operation is an object
//!   with an `"op"` discriminator: `set_cell` carries `row`, `col`,
//!   `old` and `new` (cell values use the same JSON mapping as the JSON
//!   exporter); `rename_column` carries `index`, `old` and `new`.
//! * `ext_data.json` — optional, present only when some exported cell
//!   carries extended data (data extension): a matrix matching the
//!   exported rows, where entry (i, j) is the
//!   [`refiners_core::CellExtData::to_json`] shape of the cell at (i, j)
//!   or null. Omitted entirely when no exported cell carries extended
//!   data, so ext-data-free archives stay byte-identical to the
//!   pre-ext-data format.
//!
//! Extended data rides in a sibling entry rather than inside
//! `grid.json` because `grid.json` is a JSON *array* byte-identical to
//! the JSON exporter's output — a parallel matrix (the GridDto pattern
//! used for OPFS saves) cannot be a sibling field of an array, and
//! per-cell wrapper keys would change the public JSON exporter's
//! output shape. The optionality principle is the same either way: no
//! extended data, no trace in the archive. Round-trip limitation
//! (documented, same as the grid JSON format): date values serialize
//! as plain strings — the shape carries no type tag.
//!
//! Unlike OpenRefine's project archive (which also stores metadata,
//! scripts and the full change log in a proprietary format), this is a
//! plain, documented tar.gz meant for backup and inspection. Re-import
//! of archives is deferred.
//!
//! The gzip stream is produced with `flate2` and the tar container with
//! `tar`; both are pure Rust and wasm-compatible.

use std::io::Write;

use refiners_core::{Grid, History, Operation};

use crate::error::ExportError;
use crate::json_exporter::{cell_to_json, value_to_json};

/// Path of the grid JSON entry inside the archive.
pub const GRID_JSON_PATH: &str = "grid.json";
/// Path of the history JSON entry inside the archive.
pub const HISTORY_JSON_PATH: &str = "history.json";
/// Path of the optional extended-data entry inside the archive.
pub const EXT_DATA_JSON_PATH: &str = "ext_data.json";

/// Serializes a grid to the same row-object matrix shape `grid.json`
/// uses (column-name-keyed row objects, [`cell_to_json`] cells), as a
/// JSON value for embedding inside an operation object. Used for the
/// `old_grid` the transpose operations capture for undo.
fn grid_to_json_value(grid: &Grid) -> serde_json::Value {
    let names = grid.column_model().names();
    let mut rows_out = Vec::with_capacity(grid.rows().len());
    for row in grid.rows() {
        let extra = usize::from(row.flagged()) + usize::from(row.starred());
        let mut obj = serde_json::Map::with_capacity(names.len() + extra);
        for (name, cell) in names.iter().zip(row.cells()) {
            let _ = obj.insert(name.clone(), cell_to_json(cell));
        }
        // Flag/star metadata keys, emitted only when true so
        // unflagged grids stay byte-identical (reserved keys on
        // parse; see json_exporter::export_json).
        if row.flagged() {
            let _ = obj.insert("flagged".to_string(), serde_json::Value::Bool(true));
        }
        if row.starred() {
            let _ = obj.insert("starred".to_string(), serde_json::Value::Bool(true));
        }
        rows_out.push(serde_json::Value::Object(obj));
    }
    serde_json::Value::Array(rows_out)
}

/// Converts one operation to its JSON representation (see module docs).
///
/// Public so the app's "show the code" transparency panel can display
/// the exact JSON shape a project archive's history.json records for
/// the most recent operations (the same shape
/// [`history_to_json`] emits per entry).
pub fn operation_to_json(op: &Operation) -> serde_json::Value {
    match op {
        Operation::SetCell { row, col, old, new, old_recon, old_ext_data } => {
            let mut obj = serde_json::json!({
                "op": "set_cell",
                "row": row,
                "col": col,
                "old": value_to_json(old),
                "new": value_to_json(new),
            });
            // Recon-free histories stay byte-identical to the pre-recon
            // format (same principle as GridDto and the JSON exporter).
            if let Some(r) = old_recon {
                obj["old_recon"] = r.to_json();
            }
            if let Some(ext) = old_ext_data {
                obj["old_ext_data"] = serde_json::json!({
                    "entries": ext.iter().map(|(k, v)| {
                        serde_json::json!({"id": k, "value": value_to_json(v)})
                    }).collect::<Vec<_>>(),
                });
            }
            obj
        }
        Operation::RenameColumn { index, old, new } => serde_json::json!({
            "op": "rename_column",
            "index": index,
            "old": old,
            "new": new,
        }),
        Operation::MassEdit { col, changes } => serde_json::json!({
            "op": "mass_edit",
            "col": col,
            "changes": changes.iter().map(|c| {
                let mut obj = serde_json::json!({
                    "row": c.row,
                    "old": value_to_json(&c.old),
                    "new": value_to_json(&c.new),
                });
                if let Some(r) = &c.old_recon {
                    obj["old_recon"] = r.to_json();
                }
                if let Some(ext) = &c.old_ext_data {
                    obj["old_ext_data"] = ext.to_json();
                }
                obj
            }).collect::<Vec<_>>(),
        }),
        Operation::MassSetRecon { col, changes } => serde_json::json!({
            "op": "mass_set_recon",
            "col": col,
            "changes": changes.iter().map(|c| serde_json::json!({
                "row": c.row,
                "old": c.old.as_ref().map(refiners_core::recon::Recon::to_json),
                "new": c.new.as_ref().map(refiners_core::recon::Recon::to_json),
            })).collect::<Vec<_>>(),
        }),
        Operation::MassRenameColumn { changes } => serde_json::json!({
            "op": "mass_rename_column",
            "changes": changes.iter().map(|c| serde_json::json!({
                "index": c.index,
                "old": c.old_name,
                "new": c.new_name,
            })).collect::<Vec<_>>(),
        }),
        Operation::AddColumn { index, name, values, old_key_column_index } => serde_json::json!({
            "op": "add_column",
            "index": index,
            "name": name,
            "values": values.iter().map(value_to_json).collect::<Vec<_>>(),
            "old_key_column_index": old_key_column_index,
        }),
        Operation::RemoveColumn { index, name, values, old_key_column_index } => serde_json::json!({
            "op": "remove_column",
            "index": index,
            "name": name,
            "values": values.iter().map(value_to_json).collect::<Vec<_>>(),
            "old_key_column_index": old_key_column_index,
        }),
        Operation::MoveColumn { from, to, old_key_column_index } => serde_json::json!({
            "op": "move_column",
            "from": from,
            "to": to,
            "old_key_column_index": old_key_column_index,
        }),
        Operation::SetRecon { row, col, old, new } => serde_json::json!({
            "op": "set_recon",
            "row": row,
            "col": col,
            "old": old.as_ref().map(refiners_core::recon::Recon::to_json),
            "new": new.as_ref().map(refiners_core::recon::Recon::to_json),
        }),
        Operation::DataExtend(op) => serde_json::json!({
            "op": "data_extend",
            "col": op.col,
            "service_url": op.service_url,
            "properties": op.properties.iter().map(|p| serde_json::json!({
                "id": p.id,
                "name": p.name,
                "target_column_name": p.target_column_name,
            })).collect::<Vec<_>>(),
            "fetched_rows": op.fetched_rows.iter().map(|row| {
                row.iter().map(value_to_json).collect::<Vec<_>>()
            }).collect::<Vec<_>>(),
            "inserted_at": op.inserted_at,
            "old_column_names": op.old_column_names,
            "old_key_column_index": op.old_key_column_index,
            "old_ext_data": op.old_ext_data.as_ref().map(|rows| {
                rows.iter().map(|row| {
                    row.as_ref().map(|ext| ext.to_json())
                }).collect::<Vec<_>>()
            }),
        }),
        Operation::AppendRows { rows, prior_row_count } => {
            let mut obj = serde_json::json!({
                "op": "append_rows",
                "prior_row_count": prior_row_count,
                "rows": rows.iter().map(|row| {
                    row.cells().iter().map(|cell| {
                        let mut obj = serde_json::json!({
                            "v": value_to_json(cell.value()),
                        });
                        if let Some(r) = cell.recon() {
                            obj["r"] = r.to_json();
                        }
                        obj
                    }).collect::<Vec<_>>()
                }).collect::<Vec<_>>(),
            });
            // REFINErs history-format extension: row flags travel as
            // optional parallel boolean arrays, emitted only when any
            // appended row carries the flag (skip-when-none, so
            // unflagged archives stay byte-identical). Parser side:
            // refiners-core importer.rs parse_optional_flag_array
            // (length- and boolean-validated).
            if rows.iter().any(|r| r.flagged()) {
                obj["flagged"] = serde_json::json!(
                    rows.iter().map(|r| r.flagged()).collect::<Vec<_>>()
                );
            }
            if rows.iter().any(|r| r.starred()) {
                obj["starred"] = serde_json::json!(
                    rows.iter().map(|r| r.starred()).collect::<Vec<_>>()
                );
            }
            obj
        }
        // REFINErs history-format extension: one atomic undo step
        // grouping nested operation objects (see refiners-core's
        // Operation::batch). Not flattened on export.
        Operation::Batch { operations } => serde_json::json!({
            "op": "batch",
            "operations": operations.iter().map(operation_to_json).collect::<Vec<_>>(),
        }),
        // Transpose operations (#173/#337) capture the full prior grid
        // for undo; it serializes in the grid.json matrix shape.
        // Parse arms exist in refiners-core's history parser (importer.rs,
        // batch 25) and round-trip tests cover all four transpose/split
        // ops — re-import of such archives works.
        Operation::TransposeColumnsIntoRows { params, old_grid } => serde_json::json!({
            "op": "transpose_columns_into_rows",
            "start_column": params.start_column,
            "column_count": params.column_count,
            "ignore_blank_cells": params.ignore_blank_cells,
            "fill_down": params.fill_down,
            "key_column_name": params.key_column_name,
            "value_column_name": params.value_column_name,
            "old_grid": grid_to_json_value(old_grid),
        }),
        Operation::TransposeRowsIntoColumns { params, old_grid } => serde_json::json!({
            "op": "transpose_rows_into_columns",
            "column": params.column,
            "row_count": params.row_count,
            "old_grid": grid_to_json_value(old_grid),
        }),
        Operation::TransposeColumnsIntoRowsCombined { params, old_grid } => serde_json::json!({
            "op": "transpose_columns_into_rows_combined",
            "start_column": params.start_column,
            "column_count": params.column_count,
            "ignore_blank_cells": params.ignore_blank_cells,
            "fill_down": params.fill_down,
            "combined_column_name": params.combined_column_name,
            "prepend_column_name": params.prepend_column_name,
            "separator": params.separator,
            "old_grid": grid_to_json_value(old_grid),
        }),
        Operation::SplitMultiValuedCells { params, old_grid } => {
            // Mode shape mirrors the core parser: {"separator": …,
            // "regex": bool} or {"lengths": […]}.
            let mode = match &params.mode {
                refiners_core::grid::SplitMode::Separator { separator, regex } => {
                    serde_json::json!({ "separator": separator, "regex": regex })
                }
                refiners_core::grid::SplitMode::Lengths { field_lengths } => {
                    serde_json::json!({ "lengths": field_lengths })
                }
            };
            serde_json::json!({
                "op": "split_multi_valued_cells",
                "column": params.column,
                "key_column": params.key_column,
                "mode": mode,
                "old_grid": grid_to_json_value(old_grid),
            })
        }
        Operation::BlankDown { column, old_cells } => serde_json::json!({
            "op": "blank_down",
            "column": column,
            "old_cells": old_cells.iter().map(cell_to_json).collect::<Vec<_>>(),
        }),
        Operation::FillDown { column, old_cells } => serde_json::json!({
            "op": "fill_down",
            "column": column,
            "old_cells": old_cells.iter().map(cell_to_json).collect::<Vec<_>>(),
        }),
        Operation::FlagRows { changes } => serde_json::json!({
            "op": "flag_rows",
            "changes": changes.iter().map(|c| serde_json::json!({
                "row": c.row, "old": c.old, "new": c.new,
            })).collect::<Vec<_>>(),
        }),
        Operation::StarRows { changes } => serde_json::json!({
            "op": "star_rows",
            "changes": changes.iter().map(|c| serde_json::json!({
                "row": c.row, "old": c.old, "new": c.new,
            })).collect::<Vec<_>>(),
        }),
        Operation::JoinMultiValuedCells { params, old_grid } => serde_json::json!({
            "op": "join_multi_valued_cells",
            "column": params.column,
            "key_column": params.key_column,
            "separator": params.separator,
            "old_grid": grid_to_json_value(old_grid),
        }),
        Operation::RemoveColumns { cols, removed, old_key_column_index } => serde_json::json!({
            "op": "remove_columns",
            "cols": cols,
            "removed": removed.iter().map(|rc| serde_json::json!({
                "index": rc.index,
                "name": rc.name,
                // AppendRows emitter convention: {"v": value} plus "r"
                // when recon is present (ext-data "e" key gap queued).
                "cells": rc.cells.iter().map(|cell| {
                    let mut obj = serde_json::json!({ "v": value_to_json(cell.value()) });
                    if let Some(r) = cell.recon() {
                        obj["r"] = r.to_json();
                    }
                    obj
                }).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "old_key_column_index": old_key_column_index,
        }),
    }
}

/// Serializes the history (both the undo and the redo branch) as a
/// JSON value.
pub fn history_to_json(history: &History) -> serde_json::Value {
    serde_json::json!({
        "past": history.past().iter().map(operation_to_json).collect::<Vec<_>>(),
        "future": history.future().iter().map(operation_to_json).collect::<Vec<_>>(),
    })
}

const MAX_PREALLOC_BYTES: usize = 64 * 1024 * 1024;

#[inline]
fn capped_prealloc(estimate: usize) -> usize {
    estimate
        .min(MAX_PREALLOC_BYTES)
        .min(crate::MAX_EXPORT_OUTPUT_BYTES)
}

fn collect_capped_with_capacity(
    capacity: usize,
    f: impl FnOnce(&mut dyn Write) -> Result<(), ExportError>,
) -> Result<Vec<u8>, ExportError> {
    let limit = crate::MAX_EXPORT_OUTPUT_BYTES;
    let mut w = crate::capped::CappedWriter::new(Vec::with_capacity(capacity), limit);
    let result = f(&mut w);
    if w.tripped() {
        return Err(ExportError::OutputLimit { limit });
    }
    result?;
    Ok(w.into_inner())
}

fn ext_data_to_json_selected(selected: &[&refiners_core::Row]) -> Option<serde_json::Value> {
    let any_ext = selected
        .iter()
        .any(|row| row.cells().iter().any(|c| c.ext_data().is_some()));
    if !any_ext {
        return None;
    }
    let mut matrix = Vec::with_capacity(selected.len());
    for row in selected {
        let mut row_vals = Vec::with_capacity(row.cells().len());
        for c in row.cells() {
            row_vals.push(match c.ext_data() {
                Some(ext) => ext.to_json(),
                None => serde_json::Value::Null,
            });
        }
        matrix.push(serde_json::Value::Array(row_vals));
    }
    Some(serde_json::Value::Array(matrix))
}

/// Builds the optional `ext_data.json` payload: a matrix matching the
/// exported rows (the same subset `grid.json` uses), where entry
/// (i, j) is the [`refiners_core::CellExtData::to_json`] shape of the
/// cell at (i, j) or null. Returns `Ok(None)` when no exported cell
/// carries extended data, so ext-data-free archives stay byte-identical
/// to the pre-ext-data format (the same principle as the GridDto
/// `ext_data` field in refiners-web and the recon handling in the JSON
/// exporter).
pub fn ext_data_to_json(
    grid: &Grid,
    rows: Option<&[usize]>,
) -> Result<Option<serde_json::Value>, ExportError> {
    let selected = crate::selected_rows(grid, rows)?;
    Ok(ext_data_to_json_selected(&selected))
}

const DIGIT_PAIRS: &[u8; 200] = b"\
0001020304050607080910111213141516171819\
2021222324252627282930313233343536373839\
4041424344454647484950515253545556575859\
6061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";

const EMPTY_HISTORY_JSON: &[u8] = b"{\n  \"past\": [],\n  \"future\": []\n}";
const SAMPLE_ROW_COUNT: usize = 64;
const REPEAT_01: u64 = 0x0101_0101_0101_0101;
const REPEAT_20: u64 = 0x2020_2020_2020_2020;
const REPEAT_80: u64 = 0x8080_8080_8080_8080;

#[inline]
fn has_zero_byte(x: u64) -> u64 {
    x.wrapping_sub(REPEAT_01) & !x & REPEAT_80
}

/// Returns the byte offset of the first byte needing JSON escaping
/// (`< 0x20`, `"`, or `\`), scanning 8 bytes at a time with safe SWAR.
#[inline]
fn first_json_special(bytes: &[u8]) -> Option<usize> {
    let splat_q = REPEAT_01 * u64::from(b'"');
    let splat_bs = REPEAT_01 * u64::from(b'\\');
    let mut offset = 0usize;
    let (chunks, remainder) = bytes.as_chunks::<8>();
    for &chunk in chunks {
        let w = u64::from_le_bytes(chunk);
        let mask = (w.wrapping_sub(REPEAT_20) & !w & REPEAT_80)
            | has_zero_byte(w ^ splat_q)
            | has_zero_byte(w ^ splat_bs);
        if mask != 0 {
            return Some(offset + ((mask.trailing_zeros() as usize) >> 3));
        }
        offset += 8;
    }
    for (i, &b) in remainder.iter().enumerate() {
        if b < 0x20 || b == b'"' || b == b'\\' {
            return Some(offset + i);
        }
    }
    None
}

/// Appends a JSON-escaped double-quoted string directly to `out` using
/// SWAR scanning and slice copies on clean runs.
#[inline]
fn push_json_str(out: &mut Vec<u8>, s: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(b'"');
    let mut rest = s.as_bytes();
    while let Some(pos) = first_json_special(rest) {
        if pos > 0 {
            out.extend_from_slice(&rest[..pos]);
        }
        let b = rest[pos];
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0c => out.extend_from_slice(b"\\f"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            c => {
                out.extend_from_slice(&[
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    HEX[(c >> 4) as usize],
                    HEX[(c & 0x0f) as usize],
                ]);
            }
        }
        rest = &rest[pos + 1..];
    }
    if !rest.is_empty() {
        out.extend_from_slice(rest);
    }
    out.push(b'"');
}

#[inline]
fn fmt_u64_into(mut n: u64, buf: &mut [u8; 20]) -> usize {
    let mut pos = buf.len();
    while n >= 100 {
        let rem = (n % 100) as usize * 2;
        n /= 100;
        pos -= 2;
        buf[pos] = DIGIT_PAIRS[rem];
        buf[pos + 1] = DIGIT_PAIRS[rem + 1];
    }
    if n >= 10 {
        let rem = (n as usize) * 2;
        pos -= 2;
        buf[pos] = DIGIT_PAIRS[rem];
        buf[pos + 1] = DIGIT_PAIRS[rem + 1];
    } else {
        pos -= 1;
        buf[pos] = b'0' + (n as u8);
    }
    pos
}

/// Formats `n` identically to `serde_json::Number::from_f64` Display using a
/// stack buffer for exact integers and exact 2-decimal floats.
#[inline]
fn push_json_f64(out: &mut Vec<u8>, n: f64, num_buf: &mut String) {
    use std::fmt::Write as _;
    if !n.is_finite() {
        out.extend_from_slice(b"null");
        return;
    }
    if n.fract() == 0.0 && n.abs() <= 1e14 {
        let mut buf = [0u8; 20];
        if n.is_sign_negative() {
            out.push(b'-');
            let pos = fmt_u64_into((-n) as u64, &mut buf);
            out.extend_from_slice(&buf[pos..]);
        } else {
            let pos = fmt_u64_into(n as u64, &mut buf);
            out.extend_from_slice(&buf[pos..]);
        }
        out.extend_from_slice(b".0");
        return;
    }
    if n.abs() <= 10_000_000_000.0 {
        let scaled = (n * 100.0).round();
        if (scaled / 100.0).to_bits() == n.to_bits() {
            let neg = n.is_sign_negative();
            let abs_scaled = (if neg { -scaled } else { scaled }) as u64;
            let int_part = abs_scaled / 100;
            let frac_part = (abs_scaled % 100) as usize;
            let mut stack = [0u8; 32];
            let mut end = stack.len();
            let pair = &DIGIT_PAIRS[frac_part * 2..frac_part * 2 + 2];
            if pair[1] == b'0' {
                end -= 1;
                stack[end] = pair[0];
            } else {
                end -= 2;
                stack[end] = pair[0];
                stack[end + 1] = pair[1];
            }
            end -= 1;
            stack[end] = b'.';
            let mut int_n = int_part;
            while int_n >= 100 {
                let rem = (int_n % 100) as usize * 2;
                int_n /= 100;
                end -= 2;
                stack[end] = DIGIT_PAIRS[rem];
                stack[end + 1] = DIGIT_PAIRS[rem + 1];
            }
            if int_n >= 10 {
                let rem = (int_n as usize) * 2;
                end -= 2;
                stack[end] = DIGIT_PAIRS[rem];
                stack[end + 1] = DIGIT_PAIRS[rem + 1];
            } else {
                end -= 1;
                stack[end] = b'0' + (int_n as u8);
            }
            if neg {
                end -= 1;
                stack[end] = b'-';
            }
            out.extend_from_slice(&stack[end..]);
            return;
        }
    }
    num_buf.clear();
    if let Some(num) = serde_json::Number::from_f64(n) {
        let _ = write!(num_buf, "{num}");
        out.extend_from_slice(num_buf.as_bytes());
    } else {
        out.extend_from_slice(b"null");
    }
}

#[inline]
fn push_indented_vec(out: &mut Vec<u8>, formatted: &str, prefix: &[u8]) {
    let bytes = formatted.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            out.extend_from_slice(&bytes[start..=i]);
            out.extend_from_slice(prefix);
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.extend_from_slice(&bytes[start..]);
    }
}

#[inline]
fn estimate_grid_json_bytes(
    grid: &Grid,
    rows: Option<&[usize]>,
    key_prefixes: &[Vec<u8>],
) -> usize {
    let grid_rows = grid.rows();
    let row_count = rows.map_or(grid_rows.len(), <[usize]>::len);
    let sample_n = row_count.min(SAMPLE_ROW_COUNT);
    if sample_n == 0 {
        return 16;
    }
    let keys_bytes: usize = key_prefixes
        .iter()
        .map(|k| k.len().saturating_add(2))
        .sum();
    let mut total = 0usize;
    for i in 0..sample_n {
        let row = match rows {
            None => &grid_rows[i],
            Some(indices) => &grid_rows[indices[i]],
        };
        let mut r = keys_bytes.saturating_add(8);
        for cell in row.cells() {
            r = r.saturating_add(match cell.value() {
                refiners_core::CellValue::Null => 4,
                refiners_core::CellValue::String(s) | refiners_core::CellValue::Date(s) => {
                    s.len().saturating_add(2)
                }
                refiners_core::CellValue::Number(_) => 8,
                refiners_core::CellValue::Boolean(b) => if *b { 4 } else { 5 },
                refiners_core::CellValue::Error(s) => s.len().saturating_add(24),
            });
        }
        total = total.saturating_add(r);
    }
    let avg = total / sample_n;
    // Add 12.5% headroom to avoid reallocations.
    let est = row_count
        .saturating_mul(avg.saturating_add(avg >> 3))
        .saturating_add(16);
    capped_prealloc(est)
}

fn validate_rows(grid: &Grid, rows: Option<&[usize]>) -> Result<(), ExportError> {
    if let Some(indices) = rows {
        for &idx in indices {
            let _ = grid.row(idx)?;
        }
    }
    Ok(())
}

/// Builds `grid.json` directly into a pre-sized `Vec<u8>`, producing output
/// byte-identical to [`crate::json_exporter::export_json_to_writer`] without
/// per-row copy buffers, `Vec<&Row>` allocations, or per-write cap checks.
fn build_grid_json_pretty(
    grid: &Grid,
    rows: Option<&[usize]>,
    limit: usize,
) -> Result<Vec<u8>, ExportError> {
    validate_rows(grid, rows)?;
    let grid_rows = grid.rows();
    let row_count = rows.map_or(grid_rows.len(), <[usize]>::len);
    if row_count == 0 {
        let empty = b"[]";
        if empty.len() > limit {
            return Err(ExportError::OutputLimit { limit });
        }
        return Ok(empty.to_vec());
    }

    let names = grid.column_model().names();
    let key_prefixes: Vec<Vec<u8>> = names
        .iter()
        .map(|name| {
            let mut prefix = Vec::with_capacity(name.len() + 8);
            prefix.extend_from_slice(b"    ");
            push_json_str(&mut prefix, name);
            prefix.extend_from_slice(b": ");
            prefix
        })
        .collect();

    let est = estimate_grid_json_bytes(grid, rows, &key_prefixes).min(limit);
    let mut out = Vec::with_capacity(est);
    let mut num_buf = String::with_capacity(32);

    out.extend_from_slice(b"[\n");
    if out.len() > limit {
        return Err(ExportError::OutputLimit { limit });
    }

    for i in 0..row_count {
        if i > 0 {
            out.extend_from_slice(b",\n");
        }
        let row = match rows {
            None => &grid_rows[i],
            Some(indices) => &grid_rows[indices[i]],
        };
        let has_fields = !names.is_empty() || row.flagged() || row.starred();
        if !has_fields {
            out.extend_from_slice(b"  {}");
            if out.len() > limit {
                return Err(ExportError::OutputLimit { limit });
            }
            continue;
        }
        out.extend_from_slice(b"  {\n");
        let mut field_count = 0usize;
        for (key_prefix, cell) in key_prefixes.iter().zip(row.cells()) {
            if field_count > 0 {
                out.extend_from_slice(b",\n");
            }
            out.extend_from_slice(key_prefix);
            match cell.recon() {
                None => match cell.value() {
                    refiners_core::CellValue::Null => out.extend_from_slice(b"null"),
                    refiners_core::CellValue::String(s) | refiners_core::CellValue::Date(s) => {
                        if s.len() > limit.saturating_sub(out.len()) {
                            return Err(ExportError::OutputLimit { limit });
                        }
                        push_json_str(&mut out, s);
                    }
                    refiners_core::CellValue::Number(n) => {
                        push_json_f64(&mut out, *n, &mut num_buf);
                    }
                    refiners_core::CellValue::Boolean(b) => {
                        out.extend_from_slice(if *b { b"true" } else { b"false" });
                    }
                    refiners_core::CellValue::Error(msg) => {
                        if msg.len() > limit.saturating_sub(out.len()) {
                            return Err(ExportError::OutputLimit { limit });
                        }
                        out.extend_from_slice(b"{\n      \"error\": ");
                        push_json_str(&mut out, msg);
                        out.extend_from_slice(b"\n    }");
                    }
                },
                Some(recon) => {
                    let mut obj = serde_json::Map::new();
                    let _ = obj.insert("v".to_string(), value_to_json(cell.value()));
                    let _ = obj.insert("r".to_string(), recon.to_json());
                    let formatted = serde_json::to_string_pretty(&serde_json::Value::Object(obj))?;
                    if formatted.len() > limit.saturating_sub(out.len()) {
                        return Err(ExportError::OutputLimit { limit });
                    }
                    push_indented_vec(&mut out, &formatted, b"    ");
                }
            }
            field_count += 1;
        }
        if row.flagged() {
            if field_count > 0 {
                out.extend_from_slice(b",\n");
            }
            out.extend_from_slice(b"    \"flagged\": true");
            field_count += 1;
        }
        if row.starred() {
            if field_count > 0 {
                out.extend_from_slice(b",\n");
            }
            out.extend_from_slice(b"    \"starred\": true");
        }
        out.extend_from_slice(b"\n  }");
        if out.len() > limit {
            return Err(ExportError::OutputLimit { limit });
        }
    }
    out.extend_from_slice(b"\n]");
    if out.len() > limit {
        return Err(ExportError::OutputLimit { limit });
    }
    Ok(out)
}

/// Appends one entry directly to `out`, matching `tar::Builder::append`
/// output bytes while avoiding `std::io::copy`'s 8 KiB intermediate chunking.
fn append_entry_direct<W: Write>(out: &mut W, path: &str, data: &[u8]) -> Result<(), ExportError> {
    const ZERO_BLOCK: [u8; 512] = [0u8; 512];
    let mut header = tar::Header::new_gnu();
    header.set_path(path)?;
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    out.write_all(header.as_bytes())?;
    out.write_all(data)?;
    let rem = data.len() & 511;
    if rem != 0 {
        out.write_all(&ZERO_BLOCK[..512 - rem])?;
    }
    Ok(())
}

/// Checks whether any cell in the validated row selection carries extended data,
/// avoiding a `Vec<&Row>` allocation when `rows` is `None`.
fn has_ext_data(grid: &Grid, rows: Option<&[usize]>) -> bool {
    let grid_rows = grid.rows();
    match rows {
        None => grid_rows
            .iter()
            .any(|row| row.cells().iter().any(|c| c.ext_data().is_some())),
        Some(indices) => indices.iter().any(|&idx| {
            grid_rows[idx]
                .cells()
                .iter()
                .any(|c| c.ext_data().is_some())
        }),
    }
}

/// Builds the `ext_data.json` matrix directly into a pre-sized `Vec<u8>`,
/// matching `serde_json::to_writer_pretty` formatting and enforcing `limit`.
fn build_ext_data_json_pretty(
    grid: &Grid,
    rows: Option<&[usize]>,
    limit: usize,
) -> Result<Vec<u8>, ExportError> {
    let grid_rows = grid.rows();
    let row_count = rows.map_or(grid_rows.len(), <[usize]>::len);
    if row_count == 0 {
        if 2 > limit {
            return Err(ExportError::OutputLimit { limit });
        }
        return Ok(b"[]".to_vec());
    }
    let cols = grid.column_model().len();
    let est = capped_prealloc(
        row_count
            .saturating_mul(cols.saturating_mul(8).saturating_add(4))
            .saturating_add(16),
    )
    .min(limit);
    let mut out = Vec::with_capacity(est);
    out.extend_from_slice(b"[\n");
    for i in 0..row_count {
        if i > 0 {
            out.extend_from_slice(b",\n");
        }
        let row = match rows {
            None => &grid_rows[i],
            Some(indices) => &grid_rows[indices[i]],
        };
        let cells = row.cells();
        if cells.is_empty() {
            out.extend_from_slice(b"  []");
            if out.len() > limit {
                return Err(ExportError::OutputLimit { limit });
            }
            continue;
        }
        out.extend_from_slice(b"  [\n");
        for (j, cell) in cells.iter().enumerate() {
            if j > 0 {
                out.extend_from_slice(b",\n");
            }
            match cell.ext_data() {
                None => out.extend_from_slice(b"    null"),
                Some(ext) => {
                    out.extend_from_slice(b"    ");
                    let formatted = serde_json::to_string_pretty(&ext.to_json())?;
                    if formatted.len() > limit.saturating_sub(out.len()) {
                        return Err(ExportError::OutputLimit { limit });
                    }
                    push_indented_vec(&mut out, &formatted, b"    ");
                }
            }
        }
        out.extend_from_slice(b"\n  ]");
        if out.len() > limit {
            return Err(ExportError::OutputLimit { limit });
        }
    }
    out.extend_from_slice(b"\n]");
    if out.len() > limit {
        return Err(ExportError::OutputLimit { limit });
    }
    Ok(out)
}

#[inline]
fn push_usize(out: &mut Vec<u8>, n: usize) {
    let mut buf = [0u8; 20];
    let pos = fmt_u64_into(n as u64, &mut buf);
    out.extend_from_slice(&buf[pos..]);
}

#[inline]
fn push_json_cell_value_indented(
    out: &mut Vec<u8>,
    value: &refiners_core::CellValue,
    indent: &[u8],
    num_buf: &mut String,
) {
    match value {
        refiners_core::CellValue::Null => out.extend_from_slice(b"null"),
        refiners_core::CellValue::String(s) | refiners_core::CellValue::Date(s) => {
            push_json_str(out, s);
        }
        refiners_core::CellValue::Number(n) => push_json_f64(out, *n, num_buf),
        refiners_core::CellValue::Boolean(b) => {
            out.extend_from_slice(if *b { b"true" } else { b"false" });
        }
        refiners_core::CellValue::Error(msg) => {
            out.extend_from_slice(b"{\n");
            out.extend_from_slice(indent);
            out.extend_from_slice(b"  \"error\": ");
            push_json_str(out, msg);
            out.push(b'\n');
            out.extend_from_slice(indent);
            out.push(b'}');
        }
    }
}

fn push_operation_pretty(
    out: &mut Vec<u8>,
    op: &Operation,
    limit: usize,
    num_buf: &mut String,
) -> Result<(), ExportError> {
    match op {
        Operation::MassEdit { col, changes } => {
            out.extend_from_slice(b"    {\n      \"op\": \"mass_edit\",\n      \"col\": ");
            push_usize(out, *col);
            if changes.is_empty() {
                out.extend_from_slice(b",\n      \"changes\": []\n    }");
                return if out.len() > limit {
                    Err(ExportError::OutputLimit { limit })
                } else {
                    Ok(())
                };
            }
            out.extend_from_slice(b",\n      \"changes\": [\n");
            for (i, c) in changes.iter().enumerate() {
                if i > 0 {
                    out.extend_from_slice(b",\n");
                }
                if c.old_recon.is_none() && c.old_ext_data.is_none() {
                    out.extend_from_slice(b"        {\n          \"row\": ");
                    push_usize(out, c.row);
                    out.extend_from_slice(b",\n          \"old\": ");
                    push_json_cell_value_indented(out, &c.old, b"          ", num_buf);
                    out.extend_from_slice(b",\n          \"new\": ");
                    push_json_cell_value_indented(out, &c.new, b"          ", num_buf);
                    out.extend_from_slice(b"\n        }");
                } else {
                    let mut obj = serde_json::json!({
                        "row": c.row,
                        "old": value_to_json(&c.old),
                        "new": value_to_json(&c.new),
                    });
                    if let Some(r) = &c.old_recon {
                        obj["old_recon"] = r.to_json();
                    }
                    if let Some(ext) = &c.old_ext_data {
                        obj["old_ext_data"] = ext.to_json();
                    }
                    let formatted = serde_json::to_string_pretty(&obj)?;
                    out.extend_from_slice(b"        ");
                    push_indented_vec(out, &formatted, b"        ");
                }
                if out.len() > limit {
                    return Err(ExportError::OutputLimit { limit });
                }
            }
            out.extend_from_slice(b"\n      ]\n    }");
        }
        Operation::FlagRows { changes } | Operation::StarRows { changes } => {
            let op_name = if matches!(op, Operation::FlagRows { .. }) {
                b"flag_rows"
            } else {
                b"star_rows"
            };
            out.extend_from_slice(b"    {\n      \"op\": \"");
            out.extend_from_slice(op_name);
            if changes.is_empty() {
                out.extend_from_slice(b"\",\n      \"changes\": []\n    }");
                return if out.len() > limit {
                    Err(ExportError::OutputLimit { limit })
                } else {
                    Ok(())
                };
            }
            out.extend_from_slice(b"\",\n      \"changes\": [\n");
            for (i, c) in changes.iter().enumerate() {
                if i > 0 {
                    out.extend_from_slice(b",\n");
                }
                out.extend_from_slice(b"        {\n          \"row\": ");
                push_usize(out, c.row);
                out.extend_from_slice(b",\n          \"old\": ");
                out.extend_from_slice(if c.old { b"true" } else { b"false" });
                out.extend_from_slice(b",\n          \"new\": ");
                out.extend_from_slice(if c.new { b"true" } else { b"false" });
                out.extend_from_slice(b"\n        }");
                if out.len() > limit {
                    return Err(ExportError::OutputLimit { limit });
                }
            }
            out.extend_from_slice(b"\n      ]\n    }");
        }
        Operation::SetCell {
            row,
            col,
            old,
            new,
            old_recon: None,
            old_ext_data: None,
        } => {
            out.extend_from_slice(b"    {\n      \"op\": \"set_cell\",\n      \"row\": ");
            push_usize(out, *row);
            out.extend_from_slice(b",\n      \"col\": ");
            push_usize(out, *col);
            out.extend_from_slice(b",\n      \"old\": ");
            push_json_cell_value_indented(out, old, b"      ", num_buf);
            out.extend_from_slice(b",\n      \"new\": ");
            push_json_cell_value_indented(out, new, b"      ", num_buf);
            out.extend_from_slice(b"\n    }");
        }
        Operation::RenameColumn { index, old, new } => {
            out.extend_from_slice(b"    {\n      \"op\": \"rename_column\",\n      \"index\": ");
            push_usize(out, *index);
            out.extend_from_slice(b",\n      \"old\": ");
            push_json_str(out, old);
            out.extend_from_slice(b",\n      \"new\": ");
            push_json_str(out, new);
            out.extend_from_slice(b"\n    }");
        }
        other => {
            let formatted = serde_json::to_string_pretty(&operation_to_json(other))?;
            if formatted.len() > limit.saturating_sub(out.len()) {
                return Err(ExportError::OutputLimit { limit });
            }
            out.extend_from_slice(b"    ");
            push_indented_vec(out, &formatted, b"    ");
        }
    }
    if out.len() > limit {
        return Err(ExportError::OutputLimit { limit });
    }
    Ok(())
}

fn estimate_history_bytes(history: &History) -> usize {
    let mut est = 32usize;
    for op in history.past().iter().chain(history.future().iter()) {
        est = est.saturating_add(match op {
            Operation::MassEdit { changes, .. } => changes.len().saturating_mul(84).saturating_add(64),
            Operation::FlagRows { changes } | Operation::StarRows { changes } => {
                changes.len().saturating_mul(64).saturating_add(64)
            }
            _ => 128,
        });
    }
    capped_prealloc(est)
}

/// Builds `history.json` directly into a pre-sized `Vec<u8>`, producing output
/// byte-identical to `serde_json::to_writer_pretty(&history_to_json(history))`
/// while avoiding DOM allocations for common `mass_edit` / `flag_rows` /
/// `star_rows` / `set_cell` / `rename_column` operations.
fn build_history_json_pretty(history: &History, limit: usize) -> Result<Vec<u8>, ExportError> {
    let est = estimate_history_bytes(history).min(limit);
    let mut out = Vec::with_capacity(est);
    let mut num_buf = String::with_capacity(32);

    out.extend_from_slice(b"{\n  \"past\": ");
    let past = history.past();
    if past.is_empty() {
        out.extend_from_slice(b"[]");
    } else {
        out.extend_from_slice(b"[\n");
        for (i, op) in past.iter().enumerate() {
            if i > 0 {
                out.extend_from_slice(b",\n");
            }
            push_operation_pretty(&mut out, op, limit, &mut num_buf)?;
        }
        out.extend_from_slice(b"\n  ]");
    }
    out.extend_from_slice(b",\n  \"future\": ");
    let future = history.future();
    if future.is_empty() {
        out.extend_from_slice(b"[]");
    } else {
        out.extend_from_slice(b"[\n");
        for (i, op) in future.iter().enumerate() {
            if i > 0 {
                out.extend_from_slice(b",\n");
            }
            push_operation_pretty(&mut out, op, limit, &mut num_buf)?;
        }
        out.extend_from_slice(b"\n  ]");
    }
    out.extend_from_slice(b"\n}");
    if out.len() > limit {
        return Err(ExportError::OutputLimit { limit });
    }
    Ok(out)
}

/// Exports the project as a `.tar.gz` archive (returned as raw bytes)
/// containing the grid as `grid.json` and the history as
/// `history.json`, plus `ext_data.json` when some exported cell
/// carries extended data. `rows` selects a subset of grid rows for
/// `grid.json` (and the ext-data matrix), exactly as in
/// [`crate::export_json`]; the history is always included in full.
/// Entry buffers and the compressed archive are bounded by
/// [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn export_project_archive(
    grid: &Grid,
    history: &History,
    rows: Option<&[usize]>,
) -> Result<Vec<u8>, ExportError> {
    let limit = crate::MAX_EXPORT_OUTPUT_BYTES;
    let grid_json = build_grid_json_pretty(grid, rows, limit)?;

    let history_owned = if history.past().is_empty() && history.future().is_empty() {
        None
    } else {
        Some(build_history_json_pretty(history, limit)?)
    };
    let history_len = history_owned
        .as_ref()
        .map_or(EMPTY_HISTORY_JSON.len(), Vec::len);

    let ext_data_json = if has_ext_data(grid, rows) {
        Some(build_ext_data_json_pretty(grid, rows, limit)?)
    } else {
        None
    };

    let est_archive = capped_prealloc(
        grid_json
            .len()
            .saturating_add(history_len)
            .saturating_add(ext_data_json.as_ref().map_or(0, Vec::len))
            .saturating_div(2)
            .saturating_add(1024),
    );
    collect_capped_with_capacity(est_archive, move |out| {
        const TAR_EOF: [u8; 1024] = [0u8; 1024];
        let mut encoder = flate2::write::GzEncoder::new(out, flate2::Compression::fast());
        append_entry_direct(&mut encoder, GRID_JSON_PATH, &grid_json)?;
        drop(grid_json);
        let history_json: &[u8] = history_owned.as_deref().unwrap_or(EMPTY_HISTORY_JSON);
        append_entry_direct(&mut encoder, HISTORY_JSON_PATH, history_json)?;
        drop(history_owned);
        if let Some(ext_json) = ext_data_json {
            append_entry_direct(&mut encoder, EXT_DATA_JSON_PATH, &ext_json)?;
            drop(ext_json);
        }
        encoder.write_all(&TAR_EOF)?;
        encoder.finish()?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json_exporter::export_json;
    use crate::testutil::grid;
    use refiners_core::{CellValue, History, Operation};
    use std::io::{Read, Write};

    /// Decompresses the gzip stream and returns the tar entries as
    /// (path, text) pairs.
    fn untar_entries(bytes: &[u8]) -> Vec<(String, String)> {
        let decoder = flate2::read::GzDecoder::new(bytes);
        let mut archive = tar::Archive::new(decoder);
        let mut entries = Vec::new();
        for entry in archive.entries().expect("readable tar entries") {
            let mut entry = entry.expect("readable tar entry");
            let path = entry.path().expect("entry path").to_string_lossy().into_owned();
            let mut text = String::new();
            entry.read_to_string(&mut text).expect("entry is UTF-8 text");
            entries.push((path, text));
        }
        entries
    }

    fn entry<'a>(entries: &'a [(String, String)], name: &str) -> &'a str {
        entries
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, text)| text.as_str())
            .unwrap_or_else(|| panic!("missing tar entry {name}"))
    }

    fn sample_history(grid: &mut Grid) -> History {
        let mut history = History::new();
        history
            .execute(
                Operation::SetCell {
                    row: 0,
                    col: 0,
                    old: CellValue::string("Alice"),
                    new: CellValue::string("Alicia"),
                    old_recon: None,
                    old_ext_data: None,
                },
                grid,
            )
            .unwrap();
        history
            .execute(
                Operation::RenameColumn {
                    index: 1,
                    old: "age".to_string(),
                    new: "years".to_string(),
                },
                grid,
            )
            .unwrap();
        // One undone operation lands on the redo branch.
        assert!(history.undo(grid));
        history
    }

    // output is a gzip stream with the two json entries
    #[test]
    fn output_gzip_stream_two_json_entries() {
        let mut g = grid(
            &["name", "age"],
            vec![vec![CellValue::string("Alice"), CellValue::number(30.0)]],
        );
        let history = sample_history(&mut g);
        let bytes = export_project_archive(&g, &history, None).unwrap();

        // gzip magic bytes.
        assert_eq!(&bytes[..2], &[0x1f, 0x8b]);

        let entries = untar_entries(&bytes);
        let paths: Vec<&str> = entries.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, vec![GRID_JSON_PATH, HISTORY_JSON_PATH]);
    }

    #[test]
    fn grid_json_matches_the_json_exporter() {
        let mut g = grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(30.0)],
                vec![CellValue::string("Bob"), CellValue::Null],
            ],
        );
        let history = sample_history(&mut g);
        let bytes = export_project_archive(&g, &history, None).unwrap();
        let entries = untar_entries(&bytes);

        let grid_json = entry(&entries, GRID_JSON_PATH);
        assert_eq!(grid_json, export_json(&g, None).unwrap());
        let parsed: serde_json::Value = serde_json::from_str(grid_json).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!([
                {"name": "Alicia", "age": 30.0},
                {"name": "Bob", "age": null}
            ])
        );
    }

    #[test]
    fn history_json_serializes_both_branches() {
        let mut g = grid(
            &["name", "age"],
            vec![vec![CellValue::string("Alice"), CellValue::number(30.0)]],
        );
        let history = sample_history(&mut g);
        let bytes = export_project_archive(&g, &history, None).unwrap();
        let entries = untar_entries(&bytes);

        let parsed: serde_json::Value =
            serde_json::from_str(entry(&entries, HISTORY_JSON_PATH)).unwrap();
        // The rename was undone, so it sits on the redo branch.
        assert_eq!(
            parsed,
            serde_json::json!({
                "past": [{
                    "op": "set_cell",
                    "row": 0,
                    "col": 0,
                    "old": "Alice",
                    "new": "Alicia"
                }],
                "future": [{
                    "op": "rename_column",
                    "index": 1,
                    "old": "age",
                    "new": "years"
                }]
            })
        );
    }

    // empty history serializes as empty branches
    #[test]
    fn emp_hist_serializes_as_emp_branches() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let bytes = export_project_archive(&g, &History::new(), None).unwrap();
        let entries = untar_entries(&bytes);
        let parsed: serde_json::Value =
            serde_json::from_str(entry(&entries, HISTORY_JSON_PATH)).unwrap();
        assert_eq!(parsed, serde_json::json!({"past": [], "future": []}));
    }

    #[test]
    fn row_subset_restricts_grid_json_only() {
        let mut g = grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("r0"), CellValue::number(1.0)],
                vec![CellValue::string("r1"), CellValue::number(2.0)],
            ],
        );
        let history = sample_history(&mut g);
        let bytes = export_project_archive(&g, &history, Some(&[1])).unwrap();
        let entries = untar_entries(&bytes);

        let parsed: serde_json::Value =
            serde_json::from_str(entry(&entries, GRID_JSON_PATH)).unwrap();
        assert_eq!(parsed, serde_json::json!([{"name": "r1", "age": 2.0}]));
        // The history is still complete.
        let history_json: serde_json::Value =
            serde_json::from_str(entry(&entries, HISTORY_JSON_PATH)).unwrap();
        assert_eq!(history_json["past"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn out_of_bounds_row_index_is_an_error() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        assert!(matches!(
            export_project_archive(&g, &History::new(), Some(&[3])),
            Err(ExportError::Core(
                refiners_core::RefineError::RowIndexOutOfBounds { .. }
            ))
        ));
    }

    #[test]
    fn gzip_round_trip_preserves_the_payload() {
        // Decoding the archive and re-encoding the decoded tar bytes
        // must reproduce the same payload (gzip headers aside).
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let bytes = export_project_archive(&g, &History::new(), None).unwrap();

        let mut decoder = flate2::read::GzDecoder::new(&bytes[..]);
        let mut tar_bytes = Vec::new();
        decoder.read_to_end(&mut tar_bytes).unwrap();

        let mut encoder =
            flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&tar_bytes).unwrap();
        let reencoded = encoder.finish().unwrap();

        let mut decoder = flate2::read::GzDecoder::new(&reencoded[..]);
        let mut round_tripped = Vec::new();
        decoder.read_to_end(&mut round_tripped).unwrap();
        assert_eq!(tar_bytes, round_tripped);
    }

    // ---- ext_data entry ----

    /// A grid whose first cell carries extended data (a string value
    /// and a date value — dates serialize as plain strings, the
    /// documented limitation).
    fn ext_data_grid() -> Grid {
        let mut g = grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(30.0)],
                vec![CellValue::string("Bob"), CellValue::Null],
            ],
        );
        let mut ext = refiners_core::CellExtData::new();
        ext.insert("P19", CellValue::string("Cambridge"));
        ext.insert("P569", CellValue::date("1952-03-11T00:00:00Z").unwrap());
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_ext_data(Some(ext));
        g
    }

    // archive with ext data emits the ext data entry
    #[test]
    fn arch_ext_data_emits_ext_data_entry() {
        let g = ext_data_grid();
        let bytes = export_project_archive(&g, &History::new(), None).unwrap();
        let entries = untar_entries(&bytes);
        let paths: Vec<&str> = entries.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            paths,
            vec![GRID_JSON_PATH, HISTORY_JSON_PATH, EXT_DATA_JSON_PATH]
        );

        // grid.json is unchanged: still byte-identical to export_json.
        assert_eq!(
            entry(&entries, GRID_JSON_PATH),
            export_json(&g, None).unwrap()
        );

        let parsed: serde_json::Value =
            serde_json::from_str(entry(&entries, EXT_DATA_JSON_PATH)).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!([
                [
                    {"entries": [
                        {"id": "P19", "value": "Cambridge"},
                        {"id": "P569", "value": "1952-03-11T00:00:00Z"}
                    ]},
                    null
                ],
                [null, null]
            ])
        );
    }

    // ext data free archive has no ext data entry
    #[test]
    fn ext_data_free_arch_has_no_ext_data_entry() {
        // Byte-identical to the pre-ext-data format: two entries only.
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let bytes = export_project_archive(&g, &History::new(), None).unwrap();
        let entries = untar_entries(&bytes);
        let paths: Vec<&str> = entries.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, vec![GRID_JSON_PATH, HISTORY_JSON_PATH]);
    }

    #[test]
    fn ext_data_entry_respects_the_row_subset() {
        let g = ext_data_grid();
        // Selecting only the ext-data row emits a one-row matrix.
        let bytes = export_project_archive(&g, &History::new(), Some(&[0])).unwrap();
        let entries = untar_entries(&bytes);
        let parsed: serde_json::Value =
            serde_json::from_str(entry(&entries, EXT_DATA_JSON_PATH)).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 1);

        // Selecting only ext-data-free rows omits the entry entirely.
        let bytes = export_project_archive(&g, &History::new(), Some(&[1])).unwrap();
        let entries = untar_entries(&bytes);
        let paths: Vec<&str> = entries.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, vec![GRID_JSON_PATH, HISTORY_JSON_PATH]);
    }

    // mass edit serializes old ext data per change
    #[test]
    fn mass_edit_serializes_old_ext_data_per() {
        // Regression test for the mass_edit old_ext_data serialization
        // gap: each change must carry its prior ext data so a
        // re-imported history can revert it (verified end-to-end in
        // refiners-app's archive round-trip test).
        let mut g = grid(
            &["name"],
            vec![
                vec![CellValue::string("Alice")],
                vec![CellValue::string("Bob")],
            ],
        );
        let mut ext = refiners_core::CellExtData::new();
        ext.insert("P19", CellValue::string("Cambridge"));
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_ext_data(Some(ext));

        let mut history = History::new();
        let op = Operation::mass_edit(&g, 0, vec![(0, CellValue::string("Alicia"))]).unwrap();
        history.execute(op, &mut g).unwrap();

        let bytes = export_project_archive(&g, &history, None).unwrap();
        let entries = untar_entries(&bytes);
        let parsed: serde_json::Value =
            serde_json::from_str(entry(&entries, HISTORY_JSON_PATH)).unwrap();
        let changes = parsed["past"][0]["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(
            changes[0]["old_ext_data"]["entries"][0]["id"],
            serde_json::json!("P19")
        );
        assert_eq!(
            changes[0]["old_ext_data"]["entries"][0]["value"],
            serde_json::json!("Cambridge")
        );
    }

    /// Builds the demo-shaped grid (3 columns, 5 rows, blank key cells)
    /// the transpose operations below were validated against.
    fn transpose_demo_grid() -> Grid {
        grid(
            &["name", "dept", "salary"],
            vec![
                vec![
                    CellValue::string("Alice"),
                    CellValue::string("Engineering"),
                    CellValue::number(95000.0),
                ],
                vec![
                    CellValue::Null,
                    CellValue::string("Engineering"),
                    CellValue::number(87000.0),
                ],
                vec![
                    CellValue::string(""),
                    CellValue::string("Sales"),
                    CellValue::number(62000.0),
                ],
                vec![
                    CellValue::string("Bob"),
                    CellValue::string("Sales"),
                    CellValue::number(58000.0),
                ],
                vec![
                    CellValue::string("Carol"),
                    CellValue::string("HR"),
                    CellValue::Null,
                ],
            ],
        )
    }

    /// Asserts the export -> core-parse -> restore -> re-export round
    /// trip is byte-identical for `history` on `grid` (the grid's
    /// final state, which the core parser validates against).
    fn assert_history_round_trip_byte_identical(grid: &Grid, history: &History) {
        let exported = history_to_json(history);
        let exported_str = serde_json::to_string(&exported).unwrap();
        let log = refiners_core::parse_project_history_json(&exported_str, grid)
            .expect("core parser accepts the exporter's history shape");
        let restored = refiners_core::restore_project_history(grid, &log)
            .expect("replay of an exported history is exact");
        let reexported_str = serde_json::to_string(&history_to_json(&restored)).unwrap();
        assert_eq!(
            reexported_str, exported_str,
            "history.json is not byte-identical after the round trip"
        );
    }

    // transpose history round trips byte identically through the core parser
    #[test]
    fn xpose_hist_round_trips_byte_identically() {
        // Ops that capture a full old_grid
        // (transpose/split) must survive export -> parse -> export
        // byte-identically, so a re-imported archive re-exports the
        // same history.json. The op sequence mirrors the refiners-web
        // history parser's transpose tests.
        let mut g = transpose_demo_grid();
        let mut history = History::new();

        let op = Operation::transpose_columns_into_rows(
            &g,
            refiners_core::TransposeColumnsParams {
                start_column: 1,
                column_count: 2,
                ignore_blank_cells: true,
                fill_down: false,
                key_column_name: "key".to_string(),
                value_column_name: "value".to_string(),
            },
        )
        .unwrap();
        history.execute(op, &mut g).unwrap();

        let op = Operation::transpose_rows_into_columns(
            &g,
            refiners_core::TransposeRowsParams {
                column: 0,
                row_count: 2,
            },
        )
        .unwrap();
        history.execute(op, &mut g).unwrap();

        assert_history_round_trip_byte_identical(&g, &history);
    }

    // split history round trips byte identically through the core parser
    #[test]
    fn split_hist_round_trips_byte_identically() {
        // The multi-valued-cell split op also captures a full old_grid.
        let mut g = grid(
            &["tags"],
            vec![
                vec![CellValue::string("a;b")],
                vec![CellValue::string("c")],
            ],
        );
        let mut history = History::new();
        let op = Operation::split_multi_valued_cells(
            &g,
            refiners_core::SplitMultiValuedParams {
                column: 0,
                key_column: 0,
                mode: refiners_core::SplitMode::Separator {
                    separator: ";".to_string(),
                    regex: false,
                },
            },
        )
        .unwrap();
        history.execute(op, &mut g).unwrap();

        assert_history_round_trip_byte_identical(&g, &history);
    }

    // flagged starred rows round trip through the archive grid json
    #[test]
    fn flagged_starred_rows_rt_through_arch() {
        // Reserve-keys parser + emit-when-true:
        // row flag/star state survives export -> parse end to end.
        let mut g = grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(30.0)],
                vec![CellValue::string("Bob"), CellValue::Null],
            ],
        );
        g.row_mut(0).unwrap().set_flagged(true);
        g.row_mut(1).unwrap().set_starred(true);

        let history = History::new();
        let bytes = export_project_archive(&g, &history, None).unwrap();
        let entries = untar_entries(&bytes);
        let grid_json = entry(&entries, GRID_JSON_PATH);

        // The emitter writes the reserved keys only when true.
        assert!(grid_json.contains("\"flagged\""), "unexpected: {grid_json}");
        assert!(grid_json.contains("\"starred\""), "unexpected: {grid_json}");

        let parsed = refiners_core::parse_project_grid_json(grid_json).unwrap();
        assert!(parsed.row(0).unwrap().flagged());
        assert!(!parsed.row(0).unwrap().starred());
        assert!(!parsed.row(1).unwrap().flagged());
        assert!(parsed.row(1).unwrap().starred());
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed.column_model().len(), 2);
    }

    // flagged grid json round trips byte identically
    #[test]
    fn flagged_grid_json_round_trips_byte() {
        // Export -> parse -> re-export is byte-identical for flagged
        // grids (the reserved keys re-emit in the same positions).
        let mut g = grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(30.0)],
                vec![CellValue::string("Bob"), CellValue::Null],
            ],
        );
        g.row_mut(0).unwrap().set_flagged(true);
        g.row_mut(1).unwrap().set_starred(true);

        let history = History::new();
        let bytes = export_project_archive(&g, &history, None).unwrap();
        let entries = untar_entries(&bytes);
        let grid_json = entry(&entries, GRID_JSON_PATH);

        let parsed = refiners_core::parse_project_grid_json(grid_json).unwrap();
        let reexported = export_json(&parsed, None).unwrap();
        assert_eq!(reexported, grid_json);
    }

    // reserved row keys reject non boolean values
    #[test]
    fn reserved_row_keys_rej_non_boolean_vals() {
        // A column literally named "flagged" collides with the reserved
        // metadata key: the parser rejects it loudly (ruling: reserve
        // on parse; rename such columns).
        let json = r#"[{"name": "Alice", "flagged": "yes"}]"#;
        let err = refiners_core::parse_project_grid_json(json).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("flagged"), "unexpected: {message}");

        // Boolean reserved keys parse as metadata, never as columns.
        let json = r#"[{"name": "Alice", "flagged": true, "starred": false}]"#;
        let parsed = refiners_core::parse_project_grid_json(json).unwrap();
        assert_eq!(parsed.column_model().len(), 1);
        assert!(parsed.row(0).unwrap().flagged());
        assert!(!parsed.row(0).unwrap().starred());
    }

    // fast json f64 matches serde_json Display across edge values
    #[test]
    fn arch_fast_f64_matches_serde() {
        let mut num_buf = String::new();
        let vals = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            42.0,
            42.5,
            42.57,
            -0.01,
            -0.5,
            99.99,
            123456.78,
            1234567890.12,
            1e14,
            -1e14,
            1e15,
            1e16,
            1e20,
            1.005,
            1.2300000000000002,
            0.0001,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ];
        for v in vals {
            let mut out = Vec::new();
            push_json_f64(&mut out, v, &mut num_buf);
            let expected = serde_json::Number::from_f64(v)
                .map(|n| n.to_string())
                .unwrap_or_else(|| "null".to_string());
            assert_eq!(String::from_utf8(out).unwrap(), expected, "val={v:?}");
        }
    }

    // swar json scanner and fast grid.json match export_json byte-for-byte
    #[test]
    fn arch_grid_json_match_expt_json() {
        let samples = [
            "",
            "1234567",
            "12345678",
            "1234567\"x",
            "01234567\\y",
            "01234567\x08z",
            "01234567\x1f!",
            "plain ascii and café naïve text",
        ];
        for s in samples {
            let b = s.as_bytes();
            let naive = b.iter().position(|&c| c < 0x20 || c == b'"' || c == b'\\');
            assert_eq!(first_json_special(b), naive, "s={s:?}");
        }
        let mut g = grid(
            &["s", "n", "b", "d", "e", "z"],
            vec![
                vec![
                    CellValue::string("hi \"q\" \\\n\t\x01\x08\x0c café"),
                    CellValue::number(42.57),
                    CellValue::boolean(true),
                    CellValue::date("2026-12-20T15:48:18Z").unwrap(),
                    CellValue::error("boom \"x\""),
                    CellValue::Null,
                ],
                vec![
                    CellValue::string("plain"),
                    CellValue::number(f64::NAN),
                    CellValue::boolean(false),
                    CellValue::date("2020-01-01T00:00:00Z").unwrap(),
                    CellValue::string("ok"),
                    CellValue::number(7.0),
                ],
            ],
        );
        g.row_mut(0).unwrap().set_flagged(true);
        g.row_mut(1).unwrap().set_starred(true);
        let fast = String::from_utf8(build_grid_json_pretty(&g, None, crate::MAX_EXPORT_OUTPUT_BYTES).unwrap()).unwrap();
        let ref_out = export_json(&g, None).unwrap();
        assert_eq!(fast, ref_out);
    }
}
