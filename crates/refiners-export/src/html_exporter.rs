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

use std::io;

use refiners_core::{CellValue, Grid, Row};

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

/// Streams the grid (or the given row subset) as a complete HTML
/// document to `out`. Row indices outside the grid are skipped.
pub fn export_html_to_writer(
    grid: &Grid,
    rows: Option<&[usize]>,
    out: &mut (impl io::Write + ?Sized),
) -> Result<(), ExportError> {
    let names = grid.column_model().names();
    let selected: Vec<&Row> = match rows {
        None => grid.rows().iter().collect(),
        Some(indices) => indices
            .iter()
            .filter_map(|&i| grid.rows().get(i))
            .collect(),
    };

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
        write!(out, "<th>{}</th>", escape_html(name))?;
    }
    out.write_all(b"</tr>\n</thead>\n<tbody>\n")?;
    for row in selected {
        out.write_all(b"<tr>")?;
        for cell in row.cells() {
            match cell.value() {
                CellValue::Null => out.write_all(b"<td class=\"null\"></td>")?,
                CellValue::Error(msg) => {
                    write!(out, "<td class=\"error\">{}</td>", escape_html(msg))?;
                }
                value => {
                    write!(out, "<td>{}</td>", escape_html(&value.to_string()))?;
                }
            }
        }
        out.write_all(b"</tr>\n")?;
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
    let mut out = Vec::new();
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

    #[test]
    fn renders_complete_document_with_header_and_cells() {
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

    #[test]
    fn error_cells_get_a_css_class_and_escaped_message() {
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

    #[test]
    fn row_subset_is_honored_and_unknown_indices_are_skipped() {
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

    #[test]
    fn try_export_html_matches_export_html_and_caps_output() {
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
