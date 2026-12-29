//! HTML table export.
//!
//! Produces a complete, minimal HTML document with a single `<table>`.
//! Cell text is HTML-escaped with [`escape_html`]; null cells render as
//! `<td class="null"></td>` and error cells as
//! `<td class="error">…</td>` (the document carries a small `<style>`
//! block giving those classes a visible meaning).
//!
//! Unlike the other exporters this function returns a plain `String`:
//! it is meant for quick previews, so row indices outside the grid are
//! skipped rather than reported as errors.

use std::fmt::Write as _;
use std::io;

use refiners_core::{CellValue, Grid};

use crate::error::ExportError;

/// Escapes the HTML-significant characters in text content: `&`, `<`,
/// `>`, `"` and `'`.
///
/// Hand-rolled rather than taken from a crate on purpose: it is a
/// single pass replacing five characters, and the project prefers
/// minimal dependency trees for trivially-specified transformations.
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Writes `text` with HTML-significant characters escaped directly to
/// `out` in a single pass, copying contiguous safe byte slices without
/// allocating an intermediate `String`.
///
/// Safe on UTF-8 because all five escaped bytes are ASCII (`< 0x80`).
fn write_html_escaped(
    text: &str,
    out: &mut (impl io::Write + ?Sized),
) -> Result<(), io::Error> {
    let bytes = text.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        let replacement: Option<&[u8]> = match b {
            b'&' => Some(b"&amp;"),
            b'<' => Some(b"&lt;"),
            b'>' => Some(b"&gt;"),
            b'"' => Some(b"&quot;"),
            b'\'' => Some(b"&#39;"),
            _ => None,
        };
        if let Some(esc) = replacement {
            if start < i {
                out.write_all(&bytes[start..i])?;
            }
            out.write_all(esc)?;
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.write_all(&bytes[start..])?;
    }
    Ok(())
}

/// Writes one grid row as `<tr>...</tr>\n` using a reusable `num_buf`
/// so numeric and string cells never allocate per cell.
fn write_html_row(
    row: &refiners_core::Row,
    num_buf: &mut String,
    out: &mut (impl io::Write + ?Sized),
) -> Result<(), io::Error> {
    out.write_all(b"<tr>")?;
    for cell in row.cells() {
        match cell.value() {
            CellValue::Null => out.write_all(b"<td class=\"null\"></td>")?,
            CellValue::Error(msg) => {
                out.write_all(b"<td class=\"error\">")?;
                write_html_escaped(msg, out)?;
                out.write_all(b"</td>")?;
            }
            CellValue::String(s) | CellValue::Date(s) => {
                out.write_all(b"<td>")?;
                write_html_escaped(s, out)?;
                out.write_all(b"</td>")?;
            }
            CellValue::Boolean(b) => {
                out.write_all(if *b {
                    b"<td>true</td>"
                } else {
                    b"<td>false</td>"
                })?;
            }
            CellValue::Number(n) => {
                num_buf.clear();
                let _ = write!(num_buf, "{n}");
                out.write_all(b"<td>")?;
                out.write_all(num_buf.as_bytes())?;
                out.write_all(b"</td>")?;
            }
        }
    }
    out.write_all(b"</tr>\n")
}

/// Streams the grid (or the given row subset) as a complete HTML
/// document to `out`. Row indices outside the grid are skipped.
pub fn export_html_to_writer(
    grid: &Grid,
    rows: Option<&[usize]>,
    out: &mut (impl io::Write + ?Sized),
) -> Result<(), ExportError> {
    let names = grid.column_model().names();

    out.write_all(b"<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n")?;
    out.write_all(b"<title>REFINErs export</title>\n<style>\n")?;
    out.write_all(b"table.refiners-export{border-collapse:collapse;font-family:sans-serif;font-size:14px;}\n")?;
    out.write_all(
        b"table.refiners-export th,table.refiners-export td{border:1px solid #ccc;padding:4px 8px;text-align:left;vertical-align:top;}\n",
    )?;
    out.write_all(b"table.refiners-export td.null{background:#f4f4f4;}\n")?;
    out.write_all(b"table.refiners-export td.error{color:#a00;}\n")?;
    out.write_all(b"</style>\n</head>\n<body>\n<table class=\"refiners-export\">\n<thead>\n<tr>")?;
    for name in names {
        out.write_all(b"<th>")?;
        write_html_escaped(name, out)?;
        out.write_all(b"</th>")?;
    }
    out.write_all(b"</tr>\n</thead>\n<tbody>\n")?;

    let mut num_buf = String::with_capacity(32);
    match rows {
        None => {
            for row in grid.rows() {
                write_html_row(row, &mut num_buf, out)?;
            }
        }
        Some(indices) => {
            for &i in indices {
                if let Some(row) = grid.rows().get(i) {
                    write_html_row(row, &mut num_buf, out)?;
                }
            }
        }
    }
    out.write_all(b"</tbody>\n</table>\n</body>\n</html>\n")?;
    Ok(())
}

/// Fallible HTML export bounded by [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn try_export_html(grid: &Grid, rows: Option<&[usize]>) -> Result<String, ExportError> {
    let bytes = crate::capped::collect_capped(|w| export_html_to_writer(grid, rows, w))?;
    Ok(String::from_utf8(bytes)?)
}

/// Renders the grid (or the given row subset) as a complete HTML
/// document. Row indices outside the grid are skipped.
///
/// Retained for compatibility with infallible callers; prefer
/// [`try_export_html`] or [`export_html_to_writer`] for capped exports.
pub fn export_html(grid: &Grid, rows: Option<&[usize]>) -> String {
    let row_count = rows.map_or(grid.len(), |r| r.len());
    let est = row_count
        .saturating_mul(grid.column_model().len())
        .saturating_mul(24)
        .saturating_add(512)
        .min(crate::MAX_EXPORT_OUTPUT_BYTES);
    let mut out = Vec::with_capacity(est);
    let _ = export_html_to_writer(grid, rows, &mut out);
    String::from_utf8(out).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::CellValue;

    #[test]
    fn escapes_html_significant_characters() {
        assert_eq!(
            escape_html("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }

    // renders complete document with header and cells
    #[test]
    fn renders_complete_doc_with_hdr_and_cells() {
        let g = grid(
            &["name", "note"],
            vec![vec![
                CellValue::string("Alice"),
                CellValue::string("<b>hi</b>"),
            ]],
        );
        let out = export_html(&g, None);
        assert!(out.starts_with("<!DOCTYPE html>"));
        assert!(out.ends_with("</html>\n"));
        assert!(out.contains("<th>name</th><th>note</th>"));
        assert!(out.contains("<td>Alice</td>"));
        assert!(out.contains("<td>&lt;b&gt;hi&lt;/b&gt;</td>"));
    }

    #[test]
    fn null_cells_get_a_css_class() {
        let g = grid(&["a"], vec![vec![CellValue::Null]]);
        let out = export_html(&g, None);
        assert!(out.contains("<td class=\"null\"></td>"));
    }

    // error cells get a css class and escaped message
    #[test]
    fn err_cells_get_a_css_class_and_esc_msg() {
        let g = grid(&["a"], vec![vec![CellValue::error("boom <x>")]]);
        let out = export_html(&g, None);
        assert!(out.contains("<td class=\"error\">boom &lt;x&gt;</td>"));
    }

    #[test]
    fn column_names_are_escaped_in_the_header() {
        let g = grid(&["a<b"], vec![]);
        let out = export_html(&g, None);
        assert!(out.contains("<th>a&lt;b</th>"));
    }

    // row subset is honored and unknown indices are skipped
    #[test]
    fn row_subset_honored_unk_idxs_skipped() {
        let g = grid(
            &["a"],
            vec![
                vec![CellValue::string("r0")],
                vec![CellValue::string("r1")],
            ],
        );
        let out = export_html(&g, Some(&[1, 99]));
        assert!(out.contains("<td>r1</td>"));
        assert!(!out.contains("<td>r0</td>"));
    }

    #[test]
    fn non_string_values_render_via_display() {
        let g = grid(
            &["n", "b", "d"],
            vec![vec![
                CellValue::number(3.5),
                CellValue::boolean(true),
                CellValue::date("2026-12-20T15:48:18Z").unwrap(),
            ]],
        );
        let out = export_html(&g, None);
        assert!(out.contains("<td>3.5</td>"));
        assert!(out.contains("<td>true</td>"));
        assert!(out.contains("<td>2026-12-20T15:48:18Z</td>"));
    }

    // try export html matches export html and caps output
    #[test]
    fn try_expt_html_match_expt_html_caps() {
        let g = grid(&["name"], vec![vec![CellValue::string("Alice")]]);
        assert_eq!(try_export_html(&g, None).unwrap(), export_html(&g, None));
        let err = crate::capped::collect_capped_with_limit(
            |w| export_html_to_writer(&g, None, w),
            16,
        )
        .unwrap_err();
        assert!(matches!(err, ExportError::OutputLimit { limit: 16 }));
    }
}
