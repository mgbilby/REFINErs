//! Markdown (`.md`) and Quarto (`.qmd`) table exporters.
//!
//! Renders a grid as a GitHub-Flavored Markdown (GFM) pipe table via
//! [`export_markdown`], or wraps the same table in Quarto YAML front
//! matter via [`export_quarto`].
//!
//! Cell values and headers are escaped by [`escape_markdown_cell`]:
//! backslashes (`\`) and pipes (`|`) are backslash-escaped, angle
//! brackets (`<`, `>`) are entity-escaped (`&lt;`, `&gt;`) to prevent
//! raw HTML injection when the output is rendered, and line breaks
//! (`\r\n`, `\r`, `\n`) become `<br>` so multi-line cells never split
//! a table row. `Null` cells render empty and `Error` cells render as
//! `(error: <message>)`.
//!
//! Quarto YAML front-matter scalars (`title`, `format`) are emitted as
//! double-quoted YAML strings with full backslash/quote/control-char
//! escaping so caller-supplied metadata cannot break out of the YAML
//! header.
//!
//! Both exporters accept an optional subset of row indices, matching
//! the rest of `refiners-export`: invalid indices return
//! [`ExportError::Core`] wrapping
//! [`refiners_core::RefineError::RowIndexOutOfBounds`].

use std::fmt::Write as _;

use refiners_core::{CellValue, Grid, Row};

use crate::error::ExportError;
use crate::selected_rows;

/// Options controlling [`export_quarto`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuartoExportOptions<'a> {
    /// Document title written into the YAML front matter.
    /// Defaults to `"REFINErs export"`.
    pub title: &'a str,
    /// Quarto output format written into the YAML front matter
    /// (e.g. `"html"`, `"pdf"`, `"docx"`). Defaults to `"html"`.
    pub format: &'a str,
    /// Optional subset of row indices to export, in order.
    /// `None` exports every row.
    pub rows: Option<&'a [usize]>,
}

impl Default for QuartoExportOptions<'_> {
    fn default() -> Self {
        Self {
            title: "REFINErs export",
            format: "html",
            rows: None,
        }
    }
}

/// Escapes cell or header text for safe inclusion in a GFM pipe table.
///
/// Replaces `\` → `\\`, `|` → `\|`, `<` → `&lt;`, `>` → `&gt;`, and
/// normalizes `\r\n`, `\r`, and `\n` to `<br>`.
pub fn escape_markdown_cell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            '|' => out.push_str("\\|"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    let _ = chars.next();
                }
                out.push_str("<br>");
            }
            '\n' => out.push_str("<br>"),
            _ => out.push(c),
        }
    }
    out
}

/// Encodes `value` as a safe double-quoted YAML scalar.
fn yaml_double_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_cell(value: &CellValue) -> String {
    match value {
        CellValue::Null => String::new(),
        CellValue::Error(msg) => format!("(error: {})", escape_markdown_cell(msg)),
        other => escape_markdown_cell(&other.to_string()),
    }
}

fn write_row<'a>(out: &mut String, cells: impl IntoIterator<Item = &'a str>) {
    out.push('|');
    for cell in cells {
        out.push(' ');
        out.push_str(cell);
        out.push_str(" |");
    }
    out.push('\n');
}

fn write_markdown_table(out: &mut String, grid: &Grid, rows: &[&Row]) {
    let names = grid.column_model().names();
    if names.is_empty() {
        return;
    }

    let headers: Vec<String> = names.iter().map(|n| escape_markdown_cell(n)).collect();
    write_row(out, headers.iter().map(String::as_str));

    let seps = std::iter::repeat_n("---", names.len());
    write_row(out, seps);

    for row in rows {
        let rendered: Vec<String> = row.cells().iter().map(|c| format_cell(c.value())).collect();
        write_row(out, rendered.iter().map(String::as_str));
    }
}

/// Exports the grid (or the given row subset) as a GFM Markdown table,
/// bounded by [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn export_markdown(grid: &Grid, rows: Option<&[usize]>) -> Result<String, ExportError> {
    let selected = selected_rows(grid, rows)?;
    let bytes = crate::capped::collect_capped(|w| {
        let mut out = String::new();
        write_markdown_table(&mut out, grid, &selected);
        std::io::Write::write_all(w, out.as_bytes())?;
        Ok(())
    })?;
    Ok(String::from_utf8(bytes)?)
}

/// Exports the grid (or the given row subset) as a Quarto (`.qmd`)
/// document containing YAML front matter and a GFM Markdown table,
/// bounded by [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn export_quarto(grid: &Grid, opts: &QuartoExportOptions<'_>) -> Result<String, ExportError> {
    let selected = selected_rows(grid, opts.rows)?;
    let bytes = crate::capped::collect_capped(|w| {
        let mut out = String::new();
        let _ = writeln!(out, "---");
        let _ = writeln!(out, "title: {}", yaml_double_quoted(opts.title));
        let _ = writeln!(out, "format: {}", yaml_double_quoted(opts.format));
        let _ = writeln!(out, "---");
        if !grid.column_model().names().is_empty() {
            out.push('\n');
            write_markdown_table(&mut out, grid, &selected);
        }
        std::io::Write::write_all(w, out.as_bytes())?;
        Ok(())
    })?;
    Ok(String::from_utf8(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::CellValue;

    #[test]
    fn escapes_pipes_backslashes_angle_brackets_and_newlines() {
        assert_eq!(
            escape_markdown_cell("a|b\\c<script>x\r\ny\rz\n"),
            "a\\|b\\\\c&lt;script&gt;x<br>y<br>z<br>"
        );
    }

    #[test]
    fn exports_gfm_table_with_all_cell_types() {
        let g = grid(
            &["name", "count", "ok", "note", "err"],
            vec![vec![
                CellValue::string("Alice | Ops"),
                CellValue::number(42.0),
                CellValue::boolean(true),
                CellValue::Null,
                CellValue::error("bad <val>"),
            ]],
        );
        let md = export_markdown(&g, None).unwrap();
        let expected = concat!(
            "| name | count | ok | note | err |\n",
            "| --- | --- | --- | --- | --- |\n",
            "| Alice \\| Ops | 42 | true |  | (error: bad &lt;val&gt;) |\n",
        );
        assert_eq!(md, expected);
    }

    #[test]
    fn exports_row_subset_and_rejects_out_of_bounds() {
        let g = grid(
            &["name"],
            vec![
                vec![CellValue::string("Alice")],
                vec![CellValue::string("Bob")],
            ],
        );
        let md = export_markdown(&g, Some(&[1])).unwrap();
        assert_eq!(md, "| name |\n| --- |\n| Bob |\n");

        let err = export_markdown(&g, Some(&[99])).unwrap_err();
        assert!(matches!(err, ExportError::Core(_)));
    }

    #[test]
    fn exports_quarto_with_safe_yaml_front_matter() {
        let g = grid(&["col"], vec![vec![CellValue::string("val")]]);
        let qmd = export_quarto(
            &g,
            &QuartoExportOptions {
                title: "Report \"A\"\nformat: pdf",
                format: "html",
                rows: None,
            },
        )
        .unwrap();
        let expected = concat!(
            "---\n",
            "title: \"Report \\\"A\\\"\\nformat: pdf\"\n",
            "format: \"html\"\n",
            "---\n",
            "\n",
            "| col |\n",
            "| --- |\n",
            "| val |\n",
        );
        assert_eq!(qmd, expected);
    }

    #[test]
    fn quarto_defaults_and_row_subset() {
        let g = grid(
            &["a", "b"],
            vec![
                vec![CellValue::string("1"), CellValue::string("x")],
                vec![CellValue::string("2"), CellValue::string("y")],
            ],
        );
        let qmd = export_quarto(
            &g,
            &QuartoExportOptions {
                rows: Some(&[1]),
                ..QuartoExportOptions::default()
            },
        )
        .unwrap();
        assert!(qmd.starts_with("---\ntitle: \"REFINErs export\"\nformat: \"html\"\n---\n\n"));
        assert!(qmd.contains("| 2 | y |\n"));
        assert!(!qmd.contains("| 1 | x |"));
    }

    #[test]
    fn quarto_rejects_out_of_bounds_row() {
        let g = grid(&["a"], vec![vec![CellValue::string("1")]]);
        let err = export_quarto(
            &g,
            &QuartoExportOptions {
                rows: Some(&[5]),
                ..QuartoExportOptions::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, ExportError::Core(_)));
    }

    #[test]
    fn markdown_and_quarto_writers_respect_cap() {
        let g = grid(&["col"], vec![vec![CellValue::string("abcdefghij")]]);
        let md = export_markdown(&g, None).unwrap();
        let err = crate::capped::collect_capped_with_limit(
            |w| {
                std::io::Write::write_all(w, md.as_bytes())?;
                Ok(())
            },
            8,
        )
        .unwrap_err();
        assert!(matches!(err, ExportError::OutputLimit { limit: 8 }));
    }
}
