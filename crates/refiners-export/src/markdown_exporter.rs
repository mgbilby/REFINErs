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

const MAX_PREALLOC_BYTES: usize = 64 * 1024 * 1024;

#[inline]
fn estimate_markdown_capacity(row_count: usize, col_count: usize, extra: usize) -> usize {
    row_count
        .saturating_add(2)
        .saturating_mul(col_count)
        .saturating_mul(16)
        .saturating_add(extra)
        .min(MAX_PREALLOC_BYTES)
        .min(crate::MAX_EXPORT_OUTPUT_BYTES)
}

/// Single-pass GFM cell escaping directly into `out`, copying clean runs
/// by slice. All escaped bytes are ASCII (`< 0x80`), so byte offsets are
/// always valid UTF-8 boundaries.
fn escape_markdown_into(out: &mut String, text: &str) {
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        let repl = match bytes[i] {
            b'\\' => "\\\\",
            b'|' => "\\|",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'\r' => {
                out.push_str(&text[start..i]);
                out.push_str("<br>");
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else {
                    i += 1;
                }
                start = i;
                continue;
            }
            b'\n' => "<br>",
            _ => {
                i += 1;
                continue;
            }
        };
        out.push_str(&text[start..i]);
        out.push_str(repl);
        i += 1;
        start = i;
    }
    if start < bytes.len() {
        out.push_str(&text[start..]);
    }
}

/// Escapes cell or header text for safe inclusion in a GFM pipe table.
///
/// Replaces `\` → `\\`, `|` → `\|`, `<` → `&lt;`, `>` → `&gt;`, and
/// normalizes `\r\n`, `\r`, and `\n` to `<br>`.
pub fn escape_markdown_cell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    escape_markdown_into(&mut out, text);
    out
}

/// Writes `value` as a safe double-quoted YAML scalar directly into `out`.
fn write_yaml_double_quoted(out: &mut String, value: &str) {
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
}

#[inline]
fn write_cell_markdown(out: &mut String, value: &CellValue, num_buf: &mut String) {
    match value {
        CellValue::Null => {}
        CellValue::String(s) => escape_markdown_into(out, s),
        CellValue::Number(n) => {
            num_buf.clear();
            let _ = write!(num_buf, "{n}");
            // f64 Display output never contains \, |, <, >, \r, or \n.
            out.push_str(num_buf);
        }
        CellValue::Boolean(b) => out.push_str(if *b { "true" } else { "false" }),
        // Validated ISO-8601 UTC strings never contain markdown-escaped chars.
        CellValue::Date(iso) => out.push_str(iso),
        CellValue::Error(msg) => {
            out.push_str("(error: ");
            escape_markdown_into(out, msg);
            out.push(')');
        }
    }
}

fn write_markdown_table_capped(
    writer: &mut crate::capped::CappedWriter<Vec<u8>>,
    grid: &Grid,
    rows: &[&Row],
    row_buf: &mut String,
    num_buf: &mut String,
) -> std::io::Result<()> {
    let names = grid.column_model().names();
    if names.is_empty() {
        return Ok(());
    }

    row_buf.clear();
    row_buf.push('|');
    for name in names {
        row_buf.push(' ');
        escape_markdown_into(row_buf, name);
        row_buf.push_str(" |");
    }
    row_buf.push('\n');
    std::io::Write::write_all(writer, row_buf.as_bytes())?;

    row_buf.clear();
    row_buf.push('|');
    for _ in 0..names.len() {
        row_buf.push_str(" --- |");
    }
    row_buf.push('\n');
    std::io::Write::write_all(writer, row_buf.as_bytes())?;

    for row in rows {
        row_buf.clear();
        row_buf.push('|');
        for cell in row.cells() {
            row_buf.push(' ');
            write_cell_markdown(row_buf, cell.value(), num_buf);
            row_buf.push_str(" |");
        }
        row_buf.push('\n');
        std::io::Write::write_all(writer, row_buf.as_bytes())?;
    }
    Ok(())
}

/// Exports the grid (or the given row subset) as a GFM Markdown table,
/// bounded by [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn export_markdown(grid: &Grid, rows: Option<&[usize]>) -> Result<String, ExportError> {
    let selected = selected_rows(grid, rows)?;
    let cols = grid.column_model().len();
    let limit = crate::MAX_EXPORT_OUTPUT_BYTES;
    let est = estimate_markdown_capacity(selected.len(), cols, 0);
    let mut writer = crate::capped::CappedWriter::new(Vec::with_capacity(est), limit);
    let mut row_buf = String::with_capacity(cols.saturating_mul(16).min(MAX_PREALLOC_BYTES));
    let mut num_buf = String::with_capacity(32);

    let res = write_markdown_table_capped(&mut writer, grid, &selected, &mut row_buf, &mut num_buf);
    if writer.tripped() {
        return Err(ExportError::OutputLimit { limit });
    }
    res?;
    Ok(String::from_utf8(writer.into_inner())?)
}

/// Exports the grid (or the given row subset) as a Quarto (`.qmd`)
/// document containing YAML front matter and a GFM Markdown table,
/// bounded by [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn export_quarto(grid: &Grid, opts: &QuartoExportOptions<'_>) -> Result<String, ExportError> {
    let selected = selected_rows(grid, opts.rows)?;
    let cols = grid.column_model().len();
    let front_matter_est = opts.title.len().saturating_add(opts.format.len()).saturating_add(32);
    let limit = crate::MAX_EXPORT_OUTPUT_BYTES;
    let est = estimate_markdown_capacity(selected.len(), cols, front_matter_est);
    let mut writer = crate::capped::CappedWriter::new(Vec::with_capacity(est), limit);
    let mut row_buf = String::with_capacity(
        cols.saturating_mul(16)
            .max(front_matter_est)
            .min(MAX_PREALLOC_BYTES),
    );
    let mut num_buf = String::with_capacity(32);

    row_buf.push_str("---\ntitle: ");
    write_yaml_double_quoted(&mut row_buf, opts.title);
    row_buf.push_str("\nformat: ");
    write_yaml_double_quoted(&mut row_buf, opts.format);
    row_buf.push_str("\n---\n");
    if cols > 0 {
        row_buf.push('\n');
    }

    let res = std::io::Write::write_all(&mut writer, row_buf.as_bytes()).and_then(|()| {
        write_markdown_table_capped(&mut writer, grid, &selected, &mut row_buf, &mut num_buf)
    });
    if writer.tripped() {
        return Err(ExportError::OutputLimit { limit });
    }
    res?;
    Ok(String::from_utf8(writer.into_inner())?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::CellValue;

    // escapes pipes backslashes angle brackets and newlines
    #[test]
    fn escapes_pipes_backslashes_angle_brackets() {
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

    // exports row subset and rejects out of bounds
    #[test]
    fn exports_row_subset_and_rejects_oob() {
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

    // exports quarto with safe yaml front matter
    #[test]
    fn expts_quarto_with_safe_yaml_front_matter() {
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
