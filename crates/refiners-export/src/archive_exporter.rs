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
    serde_json::Value::Array(
        grid.rows()
            .iter()
            .map(|row| {
                let mut obj = serde_json::Map::new();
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
                serde_json::Value::Object(obj)
            })
            .collect(),
    )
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
    let any_ext = selected
        .iter()
        .any(|row| row.cells().iter().any(|c| c.ext_data().is_some()));
    if !any_ext {
        return Ok(None);
    }
    let matrix: Vec<serde_json::Value> = selected
        .iter()
        .map(|row| {
            serde_json::Value::Array(
                row.cells()
                    .iter()
                    .map(|c| match c.ext_data() {
                        Some(ext) => ext.to_json(),
                        None => serde_json::Value::Null,
                    })
                    .collect(),
            )
        })
        .collect();
    Ok(Some(serde_json::Value::Array(matrix)))
}

/// Appends one entry to the tar archive being built.
fn append_entry<W: Write>(
    tar: &mut tar::Builder<W>,
    path: &str,
    data: &[u8],
) -> Result<(), ExportError> {
    let mut header = tar::Header::new_gnu();
    header.set_path(path)?;
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append(&header, data)?;
    Ok(())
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
    let grid_json = crate::capped::collect_capped(|w| {
        crate::json_exporter::export_json_to_writer(grid, rows, w)
    })?;
    let history_json = crate::capped::collect_capped(|w| {
        serde_json::to_writer_pretty(w, &history_to_json(history))?;
        Ok(())
    })?;
    let ext_data_json = crate::capped::collect_capped_opt(|w| {
        let Some(v) = ext_data_to_json(grid, rows)? else {
            return Ok(false);
        };
        serde_json::to_writer_pretty(w, &v)?;
        Ok(true)
    })?;

    crate::capped::collect_capped(|out| {
        let encoder = flate2::write::GzEncoder::new(out, flate2::Compression::default());
        let mut tar = tar::Builder::new(encoder);
        append_entry(&mut tar, GRID_JSON_PATH, &grid_json)?;
        append_entry(&mut tar, HISTORY_JSON_PATH, &history_json)?;
        if let Some(ext_json) = &ext_data_json {
            append_entry(&mut tar, EXT_DATA_JSON_PATH, ext_json)?;
        }
        tar.finish()?;
        let encoder = tar.into_inner()?;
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

    #[test]
    fn output_is_a_gzip_stream_with_the_two_json_entries() {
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

    #[test]
    fn empty_history_serializes_as_empty_branches() {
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

    #[test]
    fn archive_with_ext_data_emits_the_ext_data_entry() {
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

    #[test]
    fn ext_data_free_archive_has_no_ext_data_entry() {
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

    #[test]
    fn mass_edit_serializes_old_ext_data_per_change() {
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

    #[test]
    fn transpose_history_round_trips_byte_identically_through_the_core_parser() {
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

    #[test]
    fn split_history_round_trips_byte_identically_through_the_core_parser() {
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

    #[test]
    fn flagged_starred_rows_round_trip_through_the_archive_grid_json() {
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

    #[test]
    fn flagged_grid_json_round_trips_byte_identically() {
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

    #[test]
    fn reserved_row_keys_reject_non_boolean_values() {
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
}
