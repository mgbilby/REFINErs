//! Excel `.xlsx` export via a direct streaming OOXML [`zip::ZipWriter`].
//!
//! Writes a minimal, valid ECMA-376 package (`[Content_Types].xml`,
//! `_rels/.rels`, `xl/workbook.xml`, `xl/_rels/workbook.xml.rels`,
//! `xl/styles.xml`, and `xl/worksheets/sheet1.xml`) with deflate level 3,
//! streaming rows through a reusable 64 KiB chunk buffer and inline
//! strings (`t="inlineStr"`) so no shared-string table or full-workbook
//! DOM is buffered in memory.
//!
//! The grid is written to a single worksheet. Cell mapping: null → an
//! empty (unwritten) cell; string → an inline string cell; number → a
//! number cell (non-finite numbers such as NaN or infinity are left
//! blank, since Excel has no NaN/Inf literal); boolean → a boolean cell
//! (`t="b"` with `0`/`1`); date → the ISO-8601 UTC string as an inline
//! string cell; error → the message as an inline string cell.
//!
//! Characters invalid in XML 1.0 (C0 controls other than tab/LF/CR,
//! U+FFFE, U+FFFF) are replaced with U+FFFD on write, matching
//! [`crate::ods_exporter`]. Inline string `<t>` elements carry
//! `xml:space="preserve"` when the text has leading/trailing ASCII
//! whitespace or contains tab/CR/LF.
//!
//! Because `zip` is built with default features disabled (no `time`
//! crate), entry timestamps stay fixed at the DOS epoch: exports are
//! wasm32-clean and byte-identical across repeated calls.
//!
//! Deferred behavior (not implemented here): real Excel date cells with
//! serial conversion, per-column widths, cell styles, multiple sheets,
//! and formula injection protection (values are written as plain inline
//! strings, so a string starting with `=` stays text, matching
//! OpenRefine's exporter, which also does not evaluate formulas on
//! export).

use std::fmt::Write as _;
use std::io::{self, Seek, Write};

use refiners_core::{CellValue, Grid, Row};
use rust_xlsxwriter::XlsxError;

use crate::error::ExportError;
use crate::selected_rows;

/// Excel OOXML worksheet hard limits (ECMA-376 / Excel 2007+).
const MAX_XLSX_ROWS: usize = 1_048_576;
const MAX_XLSX_COLS: usize = 16_384;

/// Target flush size for the reusable `sheet1.xml` chunk buffer.
const CHUNK_FLUSH_BYTES: usize = 64 * 1024;

/// Deflate level matching the previous `set_zip_compression_level(3)` setting:
/// trades negligible size for substantially faster deflate than level 6.
const ZIP_DEFLATE_LEVEL: i64 = 3;

const CONTENT_TYPES_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">",
    "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>",
    "<Default Extension=\"xml\" ContentType=\"application/xml\"/>",
    "<Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>",
    "<Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>",
    "<Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>",
    "</Types>",
);

const ROOT_RELS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>",
    "</Relationships>",
);

const WORKBOOK_RELS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/>",
    "<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>",
    "</Relationships>",
);

const WORKBOOK_PREFIX: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" ",
    "xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">",
    "<sheets><sheet name=\"",
);
const WORKBOOK_SUFFIX: &str = "\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>";

// Minimal valid ECMA-376 stylesheet: General (xf 0), bold font definition
// (font 1), and a built-in date number format (`numFmtId="14"`, xf 1).
// Excel requires both `none` and `gray125` fills in `<fills>` to avoid a
// repair warning on open.
const STYLES_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
    "<fonts count=\"2\">",
    "<font><sz val=\"11\"/><name val=\"Calibri\"/></font>",
    "<font><b/><sz val=\"11\"/><name val=\"Calibri\"/></font>",
    "</fonts>",
    "<fills count=\"2\">",
    "<fill><patternFill patternType=\"none\"/></fill>",
    "<fill><patternFill patternType=\"gray125\"/></fill>",
    "</fills>",
    "<borders count=\"1\">",
    "<border><left/><right/><top/><bottom/><diagonal/></border>",
    "</borders>",
    "<cellStyleXfs count=\"1\">",
    "<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/>",
    "</cellStyleXfs>",
    "<cellXfs count=\"2\">",
    "<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>",
    "<xf numFmtId=\"14\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/>",
    "</cellXfs>",
    "<cellStyles count=\"1\">",
    "<cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/>",
    "</cellStyles>",
    "</styleSheet>",
);

const SHEET_PREFIX: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
    "<sheetData>",
);
const SHEET_SUFFIX: &str = "</sheetData></worksheet>";

/// Seekable byte-capped sink wrapping `Cursor<Vec<u8>>` so `ZipWriter::new`
/// can patch local file headers in place while enforcing `limit` before the
/// buffer grows past it.
struct CappedCursor {
    inner: io::Cursor<Vec<u8>>,
    limit: usize,
    tripped: bool,
}

impl CappedCursor {
    fn new(capacity: usize, limit: usize) -> Self {
        Self {
            inner: io::Cursor::new(Vec::with_capacity(capacity)),
            limit,
            tripped: false,
        }
    }

    fn into_inner(self) -> Vec<u8> {
        self.inner.into_inner()
    }
}

impl Write for CappedCursor {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let end = self.inner.position().saturating_add(buf.len() as u64);
        if self.tripped || end > self.limit as u64 {
            self.tripped = true;
            return Err(io::Error::other(format!(
                "export output exceeds the {}-byte limit",
                self.limit
            )));
        }
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl Seek for CappedCursor {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Options for [`export_xlsx`].
#[derive(Clone, Debug)]
pub struct XlsxExportOptions<'a> {
    /// Whether to write a header row of column names. Defaults to `true`.
    pub include_header: bool,
    /// Name of the single worksheet. Defaults to `"Sheet1"`. Must be a
    /// valid Excel sheet name (≤ 31 chars, no `[ ] : * ? / \\`);
    /// invalid names surface as [`ExportError::Xlsx`].
    pub sheet_name: String,
    /// Subset of row indices to export, in the given order.
    /// `None` exports all rows.
    pub rows: Option<&'a [usize]>,
}

impl<'a> Default for XlsxExportOptions<'a> {
    fn default() -> Self {
        Self {
            include_header: true,
            sheet_name: "Sheet1".to_string(),
            rows: None,
        }
    }
}

/// Exports the grid (or the given row subset) as an `.xlsx` workbook,
/// returned as the raw file bytes, bounded by
/// [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn export_xlsx(grid: &Grid, opts: &XlsxExportOptions) -> Result<Vec<u8>, ExportError> {
    export_xlsx_with_limit(grid, opts, crate::MAX_EXPORT_OUTPUT_BYTES)
}

fn export_xlsx_with_limit(
    grid: &Grid,
    opts: &XlsxExportOptions,
    limit: usize,
) -> Result<Vec<u8>, ExportError> {
    let rows = selected_rows(grid, opts.rows)?;
    let names = grid.column_model().names();

    validate_sheet_name(&opts.sheet_name)?;

    let total_rows = rows
        .len()
        .checked_add(usize::from(opts.include_header))
        .ok_or(ExportError::Xlsx(XlsxError::RowColumnLimitError))?;
    if total_rows > MAX_XLSX_ROWS || names.len() > MAX_XLSX_COLS {
        return Err(ExportError::Xlsx(XlsxError::RowColumnLimitError));
    }

    let est_bytes = total_rows
        .saturating_mul(names.len())
        .saturating_mul(8)
        .saturating_add(4096)
        .min(limit)
        .min(16 * 1024 * 1024);

    let mut sink = CappedCursor::new(est_bytes, limit);
    let result = write_xlsx_archive(&mut sink, names, &rows, opts);
    if sink.tripped {
        return Err(ExportError::OutputLimit { limit });
    }
    result?;
    Ok(sink.into_inner())
}

fn write_xlsx_archive(
    sink: &mut CappedCursor,
    names: &[String],
    rows: &[&Row],
    opts: &XlsxExportOptions,
) -> Result<(), ExportError> {
    let mut zip = zip::ZipWriter::new(sink);
    let file_options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(ZIP_DEFLATE_LEVEL));

    zip.start_file("[Content_Types].xml", file_options)?;
    zip.write_all(CONTENT_TYPES_XML.as_bytes())?;

    zip.start_file("_rels/.rels", file_options)?;
    zip.write_all(ROOT_RELS_XML.as_bytes())?;

    let mut workbook_xml = String::with_capacity(
        WORKBOOK_PREFIX.len() + opts.sheet_name.len() + WORKBOOK_SUFFIX.len() + 16,
    );
    workbook_xml.push_str(WORKBOOK_PREFIX);
    push_xml_escaped(&mut workbook_xml, &opts.sheet_name);
    workbook_xml.push_str(WORKBOOK_SUFFIX);
    zip.start_file("xl/workbook.xml", file_options)?;
    zip.write_all(workbook_xml.as_bytes())?;

    zip.start_file("xl/_rels/workbook.xml.rels", file_options)?;
    zip.write_all(WORKBOOK_RELS_XML.as_bytes())?;

    zip.start_file("xl/styles.xml", file_options)?;
    zip.write_all(STYLES_XML.as_bytes())?;

    zip.start_file("xl/worksheets/sheet1.xml", file_options)?;
    stream_sheet_xml(&mut zip, names, rows, opts.include_header)?;

    zip.finish()?;
    Ok(())
}

fn stream_sheet_xml(
    out: &mut impl Write,
    names: &[String],
    rows: &[&Row],
    include_header: bool,
) -> Result<(), ExportError> {
    let mut col_letters: Vec<String> = (0..names.len()).map(col_index_to_letters).collect();
    let mut buf = String::with_capacity(CHUNK_FLUSH_BYTES + 1024);
    let mut row_num_buf = String::with_capacity(10);
    let mut num_buf = String::with_capacity(32);

    buf.push_str(SHEET_PREFIX);

    let mut out_row = 1u32;
    if include_header {
        let mut row_open = false;
        row_num_buf.clear();
        push_u32(&mut row_num_buf, out_row);
        for (col, name) in names.iter().enumerate() {
            if !name.is_empty() {
                if !row_open {
                    open_row(&mut buf, &row_num_buf);
                    row_open = true;
                }
                push_inline_str_cell(&mut buf, &col_letters[col], &row_num_buf, name);
            }
        }
        if row_open {
            buf.push_str("</row>");
        }
        out_row += 1;
    }

    for row in rows {
        let mut row_open = false;
        row_num_buf.clear();
        push_u32(&mut row_num_buf, out_row);

        let cells = row.cells();
        if cells.len() > col_letters.len() {
            if cells.len() > MAX_XLSX_COLS {
                return Err(ExportError::Xlsx(XlsxError::RowColumnLimitError));
            }
            for col in col_letters.len()..cells.len() {
                col_letters.push(col_index_to_letters(col));
            }
        }

        for (col, cell) in cells.iter().enumerate() {
            let col_label = &col_letters[col];
            match cell.value() {
                // Null and non-finite numbers stay unwritten (blank cell).
                CellValue::Null => {}
                CellValue::Number(n) if !n.is_finite() => {}
                CellValue::Number(n) => {
                    if !row_open {
                        open_row(&mut buf, &row_num_buf);
                        row_open = true;
                    }
                    num_buf.clear();
                    let _ = write!(num_buf, "{n}");
                    buf.push_str("<c r=\"");
                    buf.push_str(col_label);
                    buf.push_str(&row_num_buf);
                    buf.push_str("\"><v>");
                    buf.push_str(&num_buf);
                    buf.push_str("</v></c>");
                }
                CellValue::Boolean(b) => {
                    if !row_open {
                        open_row(&mut buf, &row_num_buf);
                        row_open = true;
                    }
                    buf.push_str("<c r=\"");
                    buf.push_str(col_label);
                    buf.push_str(&row_num_buf);
                    buf.push_str(if *b {
                        "\" t=\"b\"><v>1</v></c>"
                    } else {
                        "\" t=\"b\"><v>0</v></c>"
                    });
                }
                CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => {
                    if !s.is_empty() {
                        if !row_open {
                            open_row(&mut buf, &row_num_buf);
                            row_open = true;
                        }
                        push_inline_str_cell(&mut buf, col_label, &row_num_buf, s);
                    }
                }
            }
        }
        if row_open {
            buf.push_str("</row>");
        }
        if buf.len() >= CHUNK_FLUSH_BYTES {
            out.write_all(buf.as_bytes())?;
            buf.clear();
        }
        out_row += 1;
    }

    buf.push_str(SHEET_SUFFIX);
    out.write_all(buf.as_bytes())?;
    Ok(())
}

#[inline]
fn open_row(out: &mut String, row_num: &str) {
    out.push_str("<row r=\"");
    out.push_str(row_num);
    out.push_str("\">");
}

#[inline]
fn push_inline_str_cell(out: &mut String, col_label: &str, row_num: &str, text: &str) {
    out.push_str("<c r=\"");
    out.push_str(col_label);
    out.push_str(row_num);
    if needs_xml_space_preserve(text) {
        out.push_str("\" t=\"inlineStr\"><is><t xml:space=\"preserve\">");
    } else {
        out.push_str("\" t=\"inlineStr\"><is><t>");
    }
    push_xml_escaped(out, text);
    out.push_str("</t></is></c>");
}

/// Validates an Excel worksheet name against Excel's naming rules and
/// reports violations using [`rust_xlsxwriter::XlsxError`] variants so
/// [`ExportError::Xlsx`] remains unchanged.
fn validate_sheet_name(name: &str) -> Result<(), ExportError> {
    if name.is_empty() {
        return Err(ExportError::Xlsx(XlsxError::SheetnameCannotBeBlank(
            name.to_string(),
        )));
    }
    // Excel enforces the 31-character limit in UTF-16 code units.
    if name.encode_utf16().count() > 31 {
        return Err(ExportError::Xlsx(XlsxError::SheetnameLengthExceeded(
            name.to_string(),
        )));
    }
    if name
        .chars()
        .any(|c| matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\'))
    {
        return Err(ExportError::Xlsx(
            XlsxError::SheetnameContainsInvalidCharacter(name.to_string()),
        ));
    }
    if name.starts_with('\'') || name.ends_with('\'') {
        return Err(ExportError::Xlsx(
            XlsxError::SheetnameStartsOrEndsWithApostrophe(name.to_string()),
        ));
    }
    Ok(())
}

/// Formats a 0-based column index as Excel base-26 column letters
/// (`0` → `"A"`, `25` → `"Z"`, `26` → `"AA"`, `16_383` → `"XFD"`).
fn col_index_to_letters(mut col: usize) -> String {
    let mut digits = [0u8; 8];
    let mut len = 0usize;
    loop {
        digits[len] = b'A' + (col % 26) as u8;
        len += 1;
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    let mut out = String::with_capacity(len);
    for &b in digits[..len].iter().rev() {
        out.push(b as char);
    }
    out
}

#[inline]
fn push_u32(out: &mut String, mut n: u32) {
    let mut digits = [0u8; 10];
    let mut i = digits.len();
    loop {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    for &b in &digits[i..] {
        out.push(b as char);
    }
}

/// Whether an inline string `<t>` element needs `xml:space="preserve"` so
/// readers (Excel, calamine 0.36+) keep leading/trailing ASCII whitespace
/// and embedded tab/CR/LF bytes verbatim.
#[inline]
fn needs_xml_space_preserve(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    matches!(bytes[0], b' ' | b'\t' | b'\n' | b'\r')
        || matches!(bytes[bytes.len() - 1], b' ' | b'\t' | b'\n' | b'\r')
        || bytes.iter().any(|&b| matches!(b, b'\t' | b'\n' | b'\r'))
}

/// Single-pass slice-chunked XML escaping for both element text and
/// double-quoted attributes, replacing characters invalid in XML 1.0 with
/// U+FFFD and allocating nothing per cell.
#[inline]
fn push_xml_escaped(out: &mut String, text: &str) {
    // U+FFFE and U+FFFF both start with UTF-8 lead byte 0xEF; all invalid
    // C0 controls and XML specials are single ASCII bytes.
    let needs_escape = text.as_bytes().iter().any(|&b| {
        matches!(
            b,
            b'&' | b'<' | b'>' | b'"' | b'\'' | 0x00..=0x08 | 0x0B | 0x0C | 0x0E..=0x1F | 0xEF
        )
    });
    if !needs_escape {
        out.push_str(text);
        return;
    }
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        let replacement = match ch {
            '&' => Some("&amp;"),
            '<' => Some("&lt;"),
            '>' => Some("&gt;"),
            '"' => Some("&quot;"),
            '\'' => Some("&apos;"),
            c if is_invalid_xml_char(c) => Some("\u{FFFD}"),
            _ => None,
        };
        if let Some(esc) = replacement {
            if start < idx {
                out.push_str(&text[start..idx]);
            }
            out.push_str(esc);
            start = idx + ch.len_utf8();
        }
    }
    if start < text.len() {
        out.push_str(&text[start..]);
    }
}

/// Whether `c` cannot appear in an XML 1.0 document: C0 controls other than
/// tab, line feed and carriage return, and the non-characters U+FFFE/U+FFFF.
#[inline]
fn is_invalid_xml_char(c: char) -> bool {
    matches!(
        c,
        '\u{0}'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::CellValue;
    use std::io::Read;

    /// Opens the `.xlsx` output as a zip container and returns every
    /// entry as (name, text) pairs. All entries of an xlsx workbook are
    /// XML text; anything non-UTF-8 is lossy-decoded so a surprising
    /// binary entry fails loudly in the assertions rather than here.
    ///
    /// API verified against zip 9.10.0: `ZipFile::name()` returns
    /// `ZipResult<Cow<str>>` and `ZipFile` implements `Read`.
    fn unzip_entries(bytes: &[u8]) -> Vec<(String, String)> {
        let cursor = std::io::Cursor::new(bytes);
        let mut archive = zip::ZipArchive::new(cursor).expect("valid zip container");
        let mut entries = Vec::with_capacity(archive.len());
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).expect("readable zip entry");
            let name = entry.name().expect("entry name").into_owned();
            let mut raw = Vec::new();
            entry.read_to_end(&mut raw).expect("read entry bytes");
            entries.push((name, String::from_utf8_lossy(&raw).into_owned()));
        }
        entries
    }

    /// Concatenates all entry texts: strings may live in the shared
    /// string table or inline in the sheet XML depending on the
    /// writer's settings, so content assertions search everywhere.
    fn all_text(entries: &[(String, String)]) -> String {
        entries
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<String>()
    }

    fn entry<'a>(entries: &'a [(String, String)], name: &str) -> &'a str {
        entries
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, text)| text.as_str())
            .unwrap_or_else(|| panic!("missing zip entry {name}"))
    }

    // output is a zip container with workbook entries
    #[test]
    fn output_zip_container_workbook_entries() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let bytes = export_xlsx(&g, &XlsxExportOptions::default()).unwrap();
        // Every zip file starts with the local file header signature.
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let entries = unzip_entries(&bytes);
        for required in [
            "[Content_Types].xml",
            "xl/workbook.xml",
            "xl/worksheets/sheet1.xml",
        ] {
            entry(&entries, required);
        }
    }

    // cell values and header appear in the workbook
    #[test]
    fn cell_vals_and_hdr_appear_in_the_workbook() {
        let g = grid(
            &["name", "age", "flag", "when", "note"],
            vec![vec![
                CellValue::string("Alice"),
                CellValue::number(12345.6),
                CellValue::boolean(true),
                CellValue::date("2026-12-20T15:48:18Z").unwrap(),
                CellValue::error("boom"),
            ]],
        );
        let bytes = export_xlsx(&g, &XlsxExportOptions::default()).unwrap();
        let entries = unzip_entries(&bytes);
        let text = all_text(&entries);
        for expected in [
            "name",
            "age",
            "Alice",
            "12345.6",
            "2026-12-20T15:48:18Z",
            "boom",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in {text}");
        }
        // Booleans are stored as `t="b"` cells with a 0/1 value.
        let sheet = entry(&entries, "xl/worksheets/sheet1.xml");
        assert!(sheet.contains("t=\"b\""), "no boolean cell in {sheet}");
    }

    // null and non finite cells are left blank without erroring
    #[test]
    fn null_non_finite_cells_left_blank_wo() {
        let g = grid(
            &["a", "b", "c"],
            vec![vec![
                CellValue::Null,
                CellValue::number(f64::NAN),
                CellValue::string("keep"),
            ]],
        );
        let bytes = export_xlsx(&g, &XlsxExportOptions::default()).unwrap();
        let text = all_text(&unzip_entries(&bytes));
        assert!(text.contains("keep"));
        assert!(!text.contains("NaN"));
    }

    #[test]
    fn header_can_be_disabled() {
        let g = grid(
            &["hdr_sentinel_col"],
            vec![vec![CellValue::string("body_sentinel")]],
        );
        let opts = XlsxExportOptions {
            include_header: false,
            ..Default::default()
        };
        let text = all_text(&unzip_entries(&export_xlsx(&g, &opts).unwrap()));
        assert!(!text.contains("hdr_sentinel_col"));
        assert!(text.contains("body_sentinel"));
    }

    // row subset exports only given indices in order
    #[test]
    fn row_subset_expts_given_idxs_order() {
        let g = grid(
            &["a"],
            vec![
                vec![CellValue::string("row_sentinel_0")],
                vec![CellValue::string("row_sentinel_1")],
            ],
        );
        let opts = XlsxExportOptions {
            rows: Some(&[1]),
            ..Default::default()
        };
        let text = all_text(&unzip_entries(&export_xlsx(&g, &opts).unwrap()));
        assert!(text.contains("row_sentinel_1"));
        assert!(!text.contains("row_sentinel_0"));
    }

    #[test]
    fn sheet_name_option_names_the_worksheet() {
        let g = grid(&["a"], vec![]);
        let opts = XlsxExportOptions {
            sheet_name: "My Data".to_string(),
            ..Default::default()
        };
        let entries = unzip_entries(&export_xlsx(&g, &opts).unwrap());
        let workbook_xml = entry(&entries, "xl/workbook.xml");
        assert!(
            workbook_xml.contains("name=\"My Data\""),
            "sheet name missing in {workbook_xml}"
        );
    }

    #[test]
    fn invalid_sheet_name_is_an_error() {
        let g = grid(&["a"], vec![]);
        let opts = XlsxExportOptions {
            // Excel limits sheet names to 31 characters.
            sheet_name: "x".repeat(40),
            ..Default::default()
        };
        assert!(matches!(
            export_xlsx(&g, &opts),
            Err(ExportError::Xlsx(_))
        ));
    }

    #[test]
    fn empty_grid_exports_header_only() {
        let g = grid(&["empty_hdr_a", "empty_hdr_b"], vec![]);
        let bytes = export_xlsx(&g, &XlsxExportOptions::default()).unwrap();
        let text = all_text(&unzip_entries(&bytes));
        assert!(text.contains("empty_hdr_a"));
        assert!(text.contains("empty_hdr_b"));
    }

    #[test]
    fn out_of_bounds_row_index_is_an_error() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let opts = XlsxExportOptions {
            rows: Some(&[1]),
            ..Default::default()
        };
        assert!(matches!(
            export_xlsx(&g, &opts),
            Err(ExportError::Core(
                refiners_core::RefineError::RowIndexOutOfBounds { index: 1, len: 1 }
            ))
        ));
    }

    // package contains all ooxml parts and is deterministic
    #[test]
    fn package_contains_ooxml_parts() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let opts = XlsxExportOptions::default();
        let first = export_xlsx(&g, &opts).unwrap();
        let second = export_xlsx(&g, &opts).unwrap();
        assert_eq!(first, second);
        let entries = unzip_entries(&first);
        for required in [
            "[Content_Types].xml",
            "_rels/.rels",
            "xl/workbook.xml",
            "xl/_rels/workbook.xml.rels",
            "xl/styles.xml",
            "xl/worksheets/sheet1.xml",
        ] {
            entry(&entries, required);
        }
    }

    // round trip through calamine preserves values and escaping
    #[test]
    fn rt_through_calamine_keep_vals_and_esc() {
        use refiners_core::{import_xls, XlsOptions};

        let g = grid(
            &["text", "num", "flag", "when", "err"],
            vec![
                vec![
                    CellValue::string("Alice & <Co> \"Hi\" 'yo'"),
                    CellValue::number(12345.6),
                    CellValue::boolean(true),
                    CellValue::date("2026-12-20T15:48:18Z").unwrap(),
                    CellValue::error("boom"),
                ],
                vec![
                    CellValue::string("  padded\nline  "),
                    CellValue::number(f64::NAN),
                    CellValue::boolean(false),
                    CellValue::Null,
                    CellValue::string("bad\u{1}ctrl"),
                ],
            ],
        );
        let bytes = export_xlsx(&g, &XlsxExportOptions::default()).unwrap();
        let entries = unzip_entries(&bytes);
        let sheet = entry(&entries, "xl/worksheets/sheet1.xml");
        assert!(sheet.contains("t=\"inlineStr\""));
        assert!(sheet.contains("xml:space=\"preserve\""));
        assert!(sheet.contains("&amp; &lt;Co&gt; &quot;Hi&quot; &apos;yo&apos;"));
        assert!(!sheet.contains('\u{1}'));
        assert!(sheet.contains('\u{FFFD}'));

        let back = import_xls(
            &bytes,
            &XlsOptions {
                skip_empty_rows: false,
                ..Default::default()
            },
        )
        .expect("exported XLSX re-imports via calamine");
        assert_eq!(back.column_model().names(), g.column_model().names());
        assert_eq!(back.len(), 2);
        assert_eq!(
            back.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice & <Co> \"Hi\" 'yo'")
        );
        assert_eq!(
            back.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(12345.6)
        );
        assert_eq!(
            back.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::boolean(true)
        );
        assert_eq!(
            back.row(0).unwrap().get(3).unwrap().value(),
            &CellValue::string("2026-12-20T15:48:18Z")
        );
        assert_eq!(
            back.row(0).unwrap().get(4).unwrap().value(),
            &CellValue::string("boom")
        );
        assert_eq!(
            back.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("  padded\nline  ")
        );
        assert_eq!(back.row(1).unwrap().get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(
            back.row(1).unwrap().get(2).unwrap().value(),
            &CellValue::boolean(false)
        );
        assert_eq!(back.row(1).unwrap().get(3).unwrap().value(), &CellValue::Null);
        assert_eq!(
            back.row(1).unwrap().get(4).unwrap().value(),
            &CellValue::string("bad\u{FFFD}ctrl")
        );
    }

    #[test]
    fn column_letters_cover_excel_boundaries() {
        assert_eq!(col_index_to_letters(0), "A");
        assert_eq!(col_index_to_letters(25), "Z");
        assert_eq!(col_index_to_letters(26), "AA");
        assert_eq!(col_index_to_letters(27), "AB");
        assert_eq!(col_index_to_letters(701), "ZZ");
        assert_eq!(col_index_to_letters(702), "AAA");
        assert_eq!(col_index_to_letters(16_383), "XFD");
    }

    // sheet name validation matches excel rules
    #[test]
    fn sheet_name_vld_match_excel_rules() {
        let g = grid(&["a"], vec![]);
        for bad in ["", "a[b", "a]b", "a:b", "a*b", "a?b", "a/b", "a\\b", "'lead", "trail'"] {
            let opts = XlsxExportOptions {
                sheet_name: bad.to_string(),
                ..Default::default()
            };
            assert!(
                matches!(export_xlsx(&g, &opts), Err(ExportError::Xlsx(_))),
                "expected error for sheet name {bad:?}"
            );
        }
        // Ampersand is legal and must be escaped in xl/workbook.xml.
        let opts = XlsxExportOptions {
            sheet_name: "A & B".to_string(),
            ..Default::default()
        };
        let entries = unzip_entries(&export_xlsx(&g, &opts).unwrap());
        let wb = entry(&entries, "xl/workbook.xml");
        assert!(wb.contains("name=\"A &amp; B\""), "unexpected {wb}");
    }

    #[test]
    fn output_limit_returns_output_limit_error() {
        let g = grid(&["a"], vec![vec![CellValue::string("hello world")]]);
        let err = export_xlsx_with_limit(&g, &XlsxExportOptions::default(), 64).unwrap_err();
        assert!(matches!(err, ExportError::OutputLimit { limit: 64 }));
    }
}

#[cfg(all(test, target_arch = "wasm32"))]
mod wasm_tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::CellValue;
    use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn browser_export_returns_a_workbook_without_trapping() {
        let grid = grid(&["name"], vec![vec![CellValue::string("Alice")]]);
        let bytes = export_xlsx(&grid, &XlsxExportOptions::default())
            .expect("browser XLSX export should use the JavaScript clock");
        assert_eq!(&bytes[..4], b"PK\x03\x04");
    }
}
