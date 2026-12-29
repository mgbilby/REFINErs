//! JSON export.
//!
//! The output is a JSON array with one object per exported row, keyed
//! by column name in grid column order (the `preserve_order` feature of
//! `serde_json` keeps insertion order). Cell values map to native JSON
//! types: null → `null`, string → string, number → number
//! (non-finite numbers such as NaN or infinity become `null`), boolean
//! → boolean, date → the ISO-8601 UTC string, and error → an object
//! `{"error": "<message>"}`.
//!
//! # Reconciliation data
//!
//! Cells carrying reconciliation data serialize as
//! `{"v": <value>, "r": <recon JSON>}` — OpenRefine's own cell keys
//! ("v" for the value, "r" for recon; both `NON_NULL` in OpenRefine's
//! `Cell` Jackson serialization, so "r" appears only when present),
//! with the recon JSON in [`refiners_core::Recon::to_json`] shape. Cells
//! without recon keep the bare-value mapping above, so a grid in which
//! no exported cell carries recon produces **byte-identical output to
//! the pre-recon format** (existing consumers and benchmarks are
//! unaffected). The wrapper appears only on the cells that carry recon;
//! a grid-level all-or-nothing switch was considered and rejected in
//! favor of this cell-level rule, which keeps recon-free cells
//! byte-identical even in mixed grids.

use std::fmt::Write as _;
use std::io;

use refiners_core::{Cell, CellValue, Grid};

use crate::capped::collect_capped;
use crate::error::ExportError;
use crate::selected_rows;

/// Converts a cell value to its JSON representation (see module docs).
///
/// `pub(crate)` so the project-archive exporter can serialize operation
/// cell values with the same mapping.
pub(crate) fn value_to_json(value: &CellValue) -> serde_json::Value {
    match value {
        CellValue::Null => serde_json::Value::Null,
        CellValue::String(s) => serde_json::Value::String(s.clone()),
        CellValue::Number(n) => serde_json::Number::from_f64(*n)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        CellValue::Boolean(b) => serde_json::Value::Bool(*b),
        CellValue::Date(iso) => serde_json::Value::String(iso.clone()),
        CellValue::Error(msg) => {
            let mut obj = serde_json::Map::new();
            let _ = obj.insert(
                "error".to_string(),
                serde_json::Value::String(msg.clone()),
            );
            serde_json::Value::Object(obj)
        }
    }
}

/// Converts a cell to its JSON representation, emitting reconciliation
/// data alongside the value when the cell carries any (see the module
/// docs for the shape decision). A cell without recon serializes as the
/// bare value.
pub fn cell_to_json(cell: &Cell) -> serde_json::Value {
    let value = value_to_json(cell.value());
    match cell.recon() {
        None => value,
        Some(recon) => {
            let mut obj = serde_json::Map::new();
            let _ = obj.insert("v".to_string(), value);
            let _ = obj.insert("r".to_string(), recon.to_json());
            serde_json::Value::Object(obj)
        }
    }
}

/// Appends a JSON-escaped double-quoted string directly to `out` in a
/// single pass (matching `serde_json`'s escaping for quotes, backslashes,
/// and ASCII control characters `0x00..=0x1f`).
fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    let bytes = s.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        let escaped: Option<&str> = match b {
            b'"' => Some("\\\""),
            b'\\' => Some("\\\\"),
            0x08 => Some("\\b"),
            0x0c => Some("\\f"),
            b'\n' => Some("\\n"),
            b'\r' => Some("\\r"),
            b'\t' => Some("\\t"),
            c if c < 0x20 => {
                if start < i {
                    out.push_str(&s[start..i]);
                }
                let _ = write!(out, "\\u{c:04x}");
                start = i + 1;
                None
            }
            _ => None,
        };
        if let Some(esc) = escaped {
            if start < i {
                out.push_str(&s[start..i]);
            }
            out.push_str(esc);
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.push_str(&s[start..]);
    }
    out.push('"');
}

/// Appends a cell value formatted identically to
/// `serde_json::to_string_pretty` at 4-space inner indentation without
/// building an intermediate `serde_json::Value` DOM.
fn push_json_value(out: &mut String, value: &CellValue, num_buf: &mut String) {
    match value {
        CellValue::Null => out.push_str("null"),
        CellValue::String(s) | CellValue::Date(s) => push_json_str(out, s),
        CellValue::Number(n) => {
            if let Some(num) = serde_json::Number::from_f64(*n) {
                num_buf.clear();
                let _ = write!(num_buf, "{num}");
                out.push_str(num_buf);
            } else {
                out.push_str("null");
            }
        }
        CellValue::Boolean(b) => out.push_str(if *b { "true" } else { "false" }),
        CellValue::Error(msg) => {
            out.push_str("{\n      \"error\": ");
            push_json_str(out, msg);
            out.push_str("\n    }");
        }
    }
}

/// Appends a string indented by `prefix` after every embedded newline
/// (used only for rare reconciled cells carrying `Recon` payloads).
fn push_indented(out: &mut String, formatted: &str, prefix: &str) {
    for (line_idx, line) in formatted.split('\n').enumerate() {
        if line_idx > 0 {
            out.push('\n');
            out.push_str(prefix);
        }
        out.push_str(line);
    }
}

/// Streams the grid (or the given row subset) as pretty-printed JSON
/// directly to `out`, avoiding a full in-memory DOM allocation.
pub fn export_json_to_writer(
    grid: &Grid,
    rows: Option<&[usize]>,
    out: &mut (impl io::Write + ?Sized),
) -> Result<(), ExportError> {
    let selected = selected_rows(grid, rows)?;
    let names = grid.column_model().names();

    if selected.is_empty() {
        out.write_all(b"[]")?;
        return Ok(());
    }

    // Pre-escape `"<col>": ` prefixes once across all rows.
    let key_prefixes: Vec<String> = names
        .iter()
        .map(|name| {
            let mut prefix = String::with_capacity(name.len() + 8);
            prefix.push_str("    ");
            push_json_str(&mut prefix, name);
            prefix.push_str(": ");
            prefix
        })
        .collect();

    let mut row_buf = String::with_capacity(
        names
            .len()
            .saturating_mul(32)
            .saturating_add(32),
    );
    let mut num_buf = String::with_capacity(32);

    out.write_all(b"[\n")?;
    for (row_idx, row) in selected.iter().enumerate() {
        if row_idx > 0 {
            out.write_all(b",\n")?;
        }
        row_buf.clear();
        let has_fields = !names.is_empty() || row.flagged() || row.starred();
        if !has_fields {
            row_buf.push_str("  {}");
            out.write_all(row_buf.as_bytes())?;
            continue;
        }
        row_buf.push_str("  {\n");
        let mut field_count = 0usize;
        for (key_prefix, cell) in key_prefixes.iter().zip(row.cells()) {
            if field_count > 0 {
                row_buf.push_str(",\n");
            }
            row_buf.push_str(key_prefix);
            match cell.recon() {
                None => push_json_value(&mut row_buf, cell.value(), &mut num_buf),
                Some(recon) => {
                    let mut obj = serde_json::Map::new();
                    let _ = obj.insert("v".to_string(), value_to_json(cell.value()));
                    let _ = obj.insert("r".to_string(), recon.to_json());
                    let formatted = serde_json::to_string_pretty(&serde_json::Value::Object(obj))?;
                    push_indented(&mut row_buf, &formatted, "    ");
                }
            }
            field_count += 1;
        }
        // Row flag/star state (#row-flagged serialization): emitted as
        // extra row-object keys ONLY when true, so unflagged archives
        // stay byte-identical (same principle as old_recon). The keys
        // are reserved metadata on parse — a column literally named
        // "flagged"/"starred" does not round-trip in this shape
        // (documented; parse side reserves them, core parser follow-up).
        if row.flagged() {
            if field_count > 0 {
                row_buf.push_str(",\n");
            }
            row_buf.push_str("    \"flagged\": true");
            field_count += 1;
        }
        if row.starred() {
            if field_count > 0 {
                row_buf.push_str(",\n");
            }
            row_buf.push_str("    \"starred\": true");
        }
        row_buf.push_str("\n  }");
        out.write_all(row_buf.as_bytes())?;
    }
    out.write_all(b"\n]")?;
    Ok(())
}

/// Exports the grid (or the given row subset) as pretty-printed JSON,
/// bounded by [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn export_json(grid: &Grid, rows: Option<&[usize]>) -> Result<String, ExportError> {
    let bytes = collect_capped(|w| export_json_to_writer(grid, rows, w))?;
    Ok(String::from_utf8(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::CellValue;

    fn parse(out: &str) -> serde_json::Value {
        serde_json::from_str(out).unwrap()
    }

    #[test]
    fn exports_native_json_types() {
        let g = grid(
            &["s", "n", "b", "z"],
            vec![vec![
                CellValue::string("hi"),
                CellValue::number(1.5),
                CellValue::boolean(true),
                CellValue::Null,
            ]],
        );
        let v = parse(&export_json(&g, None).unwrap());
        assert_eq!(
            v,
            serde_json::json!([{"s": "hi", "n": 1.5, "b": true, "z": null}])
        );
    }

    // dates are iso strings and errors are objects
    #[test]
    fn dates_are_iso_txts_and_errs_are_objects() {
        let g = grid(
            &["d", "e"],
            vec![vec![
                CellValue::date("2026-12-20T15:48:18Z").unwrap(),
                CellValue::error("boom"),
            ]],
        );
        let v = parse(&export_json(&g, None).unwrap());
        assert_eq!(
            v,
            serde_json::json!([{"d": "2026-12-20T15:48:18Z", "e": {"error": "boom"}}])
        );
    }

    #[test]
    fn non_finite_numbers_become_null() {
        let g = grid(&["n"], vec![vec![CellValue::number(f64::INFINITY)]]);
        let v = parse(&export_json(&g, None).unwrap());
        assert_eq!(v, serde_json::json!([{"n": null}]));
    }

    #[test]
    fn column_order_is_preserved() {
        let g = grid(
            &["b", "a"],
            vec![vec![CellValue::number(1.0), CellValue::number(2.0)]],
        );
        let out = export_json(&g, None).unwrap();
        let b_pos = out.find("\"b\"").unwrap();
        let a_pos = out.find("\"a\"").unwrap();
        assert!(b_pos < a_pos, "column order not preserved: {out}");
    }

    #[test]
    fn row_subset_is_honored() {
        let g = grid(
            &["a"],
            vec![
                vec![CellValue::string("r0")],
                vec![CellValue::string("r1")],
            ],
        );
        let v = parse(&export_json(&g, Some(&[1])).unwrap());
        assert_eq!(v, serde_json::json!([{"a": "r1"}]));
    }

    #[test]
    fn empty_grid_exports_an_empty_array() {
        let g = grid(&["a"], vec![]);
        let v = parse(&export_json(&g, None).unwrap());
        assert_eq!(v, serde_json::json!([]));
    }

    #[test]
    fn out_of_bounds_row_index_is_an_error() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        assert!(matches!(
            export_json(&g, Some(&[3])),
            Err(ExportError::Core(
                refiners_core::RefineError::RowIndexOutOfBounds { .. }
            ))
        ));
    }

    /// A grid whose first cell carries recon data (matched judgment).
    fn recon_grid() -> Grid {
        let mut g = grid(
            &["name", "dept"],
            vec![
                vec![CellValue::string("Alice"), CellValue::string("Engineering")],
                vec![CellValue::string("Bob"), CellValue::string("Sales")],
            ],
        );
        let candidate = refiners_core::ReconCandidate {
            id: "Q42".to_string(),
            name: "Douglas Adams".to_string(),
            types: vec!["Q5".to_string()],
            score: 87.5,
        };
        let recon = refiners_core::Recon {
            judgment: refiners_core::ReconJudgment::Matched,
            matched: Some(candidate.clone()),
            candidates: vec![candidate],
            service: "https://recon.example/api".to_string(),
            error: None,
        };
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(recon));
        g
    }

    #[test]
    fn recon_cells_emit_the_v_r_wrapper() {
        let g = recon_grid();
        let v = parse(&export_json(&g, None).unwrap());
        // The recon cell is wrapped: {"v": <value>, "r": <recon>}.
        let cell = &v[0]["name"];
        assert_eq!(cell["v"], serde_json::json!("Alice"));
        assert_eq!(cell["r"]["j"], serde_json::json!("matched"));
        assert_eq!(cell["r"]["m"]["id"], serde_json::json!("Q42"));
        assert_eq!(
            cell["r"]["service"],
            serde_json::json!("https://recon.example/api")
        );
        // The recon-free cell in the same grid keeps the bare value.
        assert_eq!(v[0]["dept"], serde_json::json!("Engineering"));
        assert_eq!(v[1]["name"], serde_json::json!("Bob"));
    }

    #[test]
    fn recon_free_grids_keep_the_legacy_shape() {
        // No cell carries recon: no {"v": ...} wrapper anywhere, so the
        // output stays byte-identical to the pre-recon format.
        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::number(1.0)]],
        );
        let out = export_json(&g, None).unwrap();
        assert!(!out.contains("\"v\":"), "unexpected wrapper: {out}");
        assert!(!out.contains("\"r\":"), "unexpected recon key: {out}");
        assert_eq!(
            parse(&out),
            serde_json::json!([{"a": "x", "b": 1.0}])
        );
    }

    // cell to json helper matches export output
    #[test]
    fn cell_to_json_helper_match_expt_output() {
        // The pub cell-level helper agrees with what export_json emits.
        let g = recon_grid();
        let cell = g.row(0).unwrap().get(0).unwrap();
        let direct = cell_to_json(cell);
        let exported = parse(&export_json(&g, None).unwrap());
        assert_eq!(direct, exported[0]["name"].clone());
        // ...and a recon-free cell maps to the bare value.
        let plain = g.row(1).unwrap().get(0).unwrap();
        assert_eq!(cell_to_json(plain), serde_json::json!("Bob"));
    }

    #[test]
    fn json_writer_enforces_output_cap() {
        let g = grid(
            &["a"],
            vec![vec![CellValue::string("abcdefghij")]],
        );
        let err = crate::capped::collect_capped_with_limit(
            |w| export_json_to_writer(&g, None, w),
            8,
        )
        .unwrap_err();
        assert!(matches!(err, ExportError::OutputLimit { limit: 8 }));
    }
}
