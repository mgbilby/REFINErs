//! CSV/TSV export.
//!
//! Values are rendered with [`refiners_core::CellValue`]'s `Display`
//! implementation: null cells become empty fields and error cells
//! become their message. Quoting follows the `csv` crate defaults: a
//! field is quoted when it contains the delimiter, a double quote or a
//! line break, and inner double quotes are doubled. Records are
//! terminated with `\n` (the `csv` crate default).
//!
//! # Spreadsheet formula neutralization (CSV injection)
//!
//! Spreadsheet applications (Excel, LibreOffice, Google Sheets)
//! interpret cell text whose first significant character is `=`, `+`,
//! `-` or `@` as a *formula* when a CSV file is opened, so an exported
//! grid can become a code-execution vector (CSV injection). By default
//! ([`CsvExportOptions::sanitize_formulas`]) textual values — column
//! headers, string cells and error messages — whose first
//! non-whitespace, non-control character is one of those four
//! characters are prefixed with a single quote (the spreadsheet
//! "treat as text" marker, which spreadsheets do not display) and
//! force-quoted. Genuine numeric cells are never altered, so negative
//! numbers still export as bare numbers. Callers whose consumer is not
//! a spreadsheet can opt out with `sanitize_formulas: false` to get
//! the exact original bytes.
//!
//! # Custom tabular export
//!
//! [`export_custom_tabular`] adds the library-level semantics of
//! OpenRefine's *custom tabular exporter* on top of the same writer: a
//! subset of columns in a chosen order
//! ([`CustomTabularExportOptions::columns`]) and a date-format pattern
//! applied to `Date` cells
//! ([`CustomTabularExportOptions::date_format`]), alongside the
//! delimiter / header / row-subset options [`export_csv`] already
//! has. With `columns: None` and `date_format: None` it produces
//! byte-identical output to [`export_csv`] with the same base options.

use refiners_core::{CellValue, Grid, RefineError};

use crate::error::ExportError;
use crate::selected_rows;

/// Options for [`export_csv`].
#[derive(Clone, Debug)]
pub struct CsvExportOptions<'a> {
    /// Field delimiter. Defaults to `b','`; use `b'\t'` for TSV.
    pub delimiter: u8,
    /// Whether to write a header row of column names. Defaults to `true`.
    pub include_header: bool,
    /// Neutralize spreadsheet formulas in textual values (see the module
    /// docs). Defaults to `true`. Set to `false` only when the consumer
    /// is not a spreadsheet and needs the exact original bytes.
    pub sanitize_formulas: bool,
    /// Subset of row indices to export, in the given order.
    /// `None` exports all rows.
    pub rows: Option<&'a [usize]>,
}

impl<'a> Default for CsvExportOptions<'a> {
    fn default() -> Self {
        Self {
            delimiter: b',',
            include_header: true,
            sanitize_formulas: true,
            rows: None,
        }
    }
}

/// Options for [`export_custom_tabular`]: the library-level semantics
/// of OpenRefine's custom tabular exporter.
///
/// This is a separate struct from [`CsvExportOptions`] rather than
/// extra fields on it, so that existing struct-literal construction
/// sites of `CsvExportOptions` keep compiling unchanged. With
/// `columns: None` and `date_format: None` it behaves exactly like
/// [`export_csv`] with the same delimiter / header / sanitization /
/// row subset.
#[derive(Clone, Debug)]
pub struct CustomTabularExportOptions<'a> {
    /// Field delimiter. Defaults to `b','`; use `b'\t'` for TSV.
    pub delimiter: u8,
    /// Whether to write a header row of the selected column names.
    /// Defaults to `true`.
    pub include_header: bool,
    /// Neutralize spreadsheet formulas in textual values (see the
    /// module docs). Defaults to `true`.
    pub sanitize_formulas: bool,
    /// Subset of row indices to export, in the given order.
    /// `None` exports all rows.
    pub rows: Option<&'a [usize]>,
    /// Subset of column indices to export, in the given order; the
    /// header row follows the same order. `None` exports all columns
    /// in grid order. An index outside the grid's columns is an error
    /// ([`RefineError::ColumnIndexOutOfBounds`]); repeating an index
    /// exports that column twice, and an empty selection writes one
    /// empty record per row.
    pub columns: Option<&'a [usize]>,
    /// Date-format pattern applied to [`CellValue::Date`] cells: a
    /// subset of the Java `SimpleDateFormat` letters that OpenRefine's
    /// custom tabular exporter accepts — `y` (year), `M` (month), `d`
    /// (day), `H` (hour 0-23), `m` (minute), `s` (second). A repeated
    /// letter zero-pads to two digits (`MM` renders `03`, `M` renders
    /// `3`); `yy` renders the two-digit year; single quotes delimit
    /// literal text (`''` is a literal single quote) and any other
    /// non-letter character is emitted as-is. Any other letter, or an
    /// unterminated quote, is an error ([`ExportError::Options`]).
    /// `None` (the default) keeps the stored ISO-8601 UTC output
    /// (`YYYY-MM-DDTHH:MM:SSZ`).
    pub date_format: Option<&'a str>,
    /// Quote every field, not just those containing the delimiter,
    /// quotes or newlines (#1494) — OpenRefine master's `quoteAll`
    /// option ("Always quote text" in the custom tabular exporter UI,
    /// `CsvWriter.setQuoteAllFields`). Nulls render as `""`. Defaults
    /// to `false`, which keeps the minimal-quoting output.
    pub quote_all: bool,
}

impl<'a> Default for CustomTabularExportOptions<'a> {
    fn default() -> Self {
        Self {
            delimiter: b',',
            include_header: true,
            sanitize_formulas: true,
            rows: None,
            columns: None,
            date_format: None,
            quote_all: false,
        }
    }
}

/// Returns true when spreadsheet applications would interpret `text` as
/// a formula: the first character that is neither whitespace nor a
/// control character is one of `=`, `+`, `-`, `@`. Leading whitespace
/// and control characters (including tab and carriage return) are
/// skipped, because spreadsheets trim them before evaluating.
fn is_formula_like(text: &str) -> bool {
    text.chars()
        .find(|c| !c.is_whitespace() && !c.is_control())
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@'))
}

/// Renders a textual value (header, string cell, error message) as a
/// CSV field. Returns the field text and whether the field must be
/// force-quoted: formula-like values get a single-quote prefix (the
/// spreadsheet "treat as text" marker) and forced quoting.
///
/// `pub(crate)` so the facet exporter reuses the same formula
/// neutralization for text facet values instead of hand-rolling its
/// own.
pub(crate) fn textual_field(text: &str, sanitize: bool) -> (String, bool) {
    if sanitize && is_formula_like(text) {
        (format!("'{text}"), true)
    } else {
        (text.to_string(), false)
    }
}

/// Renders one cell as a CSV field. Only textual values (strings,
/// error messages and custom-formatted dates) are formula-neutralized;
/// nulls, numbers, booleans and unformatted dates render exactly as
/// their `Display` implementation, so genuine numeric negatives keep
/// their minus sign.
fn cell_field(
    value: &CellValue,
    sanitize: bool,
    date_segments: Option<&[DateSegment]>,
) -> Result<(String, bool), ExportError> {
    match value {
        CellValue::String(s) => Ok(textual_field(s, sanitize)),
        CellValue::Error(msg) => Ok(textual_field(msg, sanitize)),
        CellValue::Date(iso) => match date_segments {
            // No custom format: keep the exact ISO-8601 output.
            None => Ok((iso.to_string(), false)),
            Some(segments) => {
                let parts = parse_iso_parts(iso)?;
                // A formatted date is textual output, so formula
                // neutralization applies to it like to any string.
                Ok(textual_field(&format_date_parts(&parts, segments), sanitize))
            }
        },
        other => Ok((other.to_string(), false)),
    }
}

/// Writes one record to `out`.
///
/// Hand-rolled rather than using the `csv` crate's `Writer` for one
/// specific reason: the crate applies a single `QuoteStyle` to the
/// whole writer, while formula neutralization must force quoting on
/// *individual* fields. The rules implemented here mirror the `csv`
/// crate defaults exactly (verified against csv 1.4 / csv-core 0.1.13
/// sources): a field is quoted when it contains the delimiter, a double
/// quote, `\r` or `\n`, when it is the single empty field of a record,
/// or when `force_quote[i]` is set; inner double quotes are doubled;
/// fields are joined with the delimiter and the record is terminated
/// with `\n`.
///
/// `pub(crate)` so the facet exporter writes its records with the exact
/// same quoting rules.
pub(crate) fn write_record(out: &mut String, fields: &[String], force_quote: &[bool], delimiter: u8) {
    let delimiter = delimiter as char;
    let single_empty_field = fields.len() == 1 && fields[0].is_empty();
    for (i, field) in fields.iter().enumerate() {
        if i > 0 {
            out.push(delimiter);
        }
        let quoted = force_quote[i]
            || single_empty_field
            || field.contains(delimiter)
            || field.contains('"')
            || field.contains('\r')
            || field.contains('\n');
        if quoted {
            out.push('"');
            for c in field.chars() {
                if c == '"' {
                    out.push('"');
                }
                out.push(c);
            }
            out.push('"');
        } else {
            out.push_str(field);
        }
    }
    out.push('\n');
}

/// A compiled segment of a date-format pattern (see
/// [`CustomTabularExportOptions::date_format`]).
#[derive(Clone, Debug, PartialEq, Eq)]
enum DateSegment {
    /// Literal text, emitted as-is.
    Literal(String),
    /// Year; the count is the number of `y` letters (`yy` = two digits).
    Year(usize),
    /// Month; the count controls padding (`M` unpadded, `MM` two digits).
    Month(usize),
    /// Day of month; the count controls padding.
    Day(usize),
    /// Hour (0-23); the count controls padding.
    Hour(usize),
    /// Minute; the count controls padding.
    Minute(usize),
    /// Second; the count controls padding.
    Second(usize),
}

/// Compiles a date-format pattern into segments. Hand-rolled rather
/// than pulled from a crate: the pattern language is a small, fixed
/// subset of Java `SimpleDateFormat` letters (the same language
/// OpenRefine's custom tabular exporter accepts), and no maintained
/// crate targets that exact subset.
fn compile_date_format(pattern: &str) -> Result<Vec<DateSegment>, ExportError> {
    fn invalid(message: String) -> ExportError {
        ExportError::Options(message)
    }

    let chars: Vec<char> = pattern.chars().collect();
    let mut segments: Vec<DateSegment> = Vec::new();
    let mut literal = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\'' => {
                if i + 1 < chars.len() && chars[i + 1] == '\'' {
                    // '' is an escaped literal single quote.
                    literal.push('\'');
                    i += 2;
                } else {
                    // Quoted literal: runs to the next single quote.
                    i += 1;
                    let start = i;
                    while i < chars.len() && chars[i] != '\'' {
                        i += 1;
                    }
                    if i == chars.len() {
                        return Err(invalid(format!(
                            "unterminated quote in date format pattern {pattern:?}"
                        )));
                    }
                    literal.extend(chars[start..i].iter());
                    i += 1;
                }
            }
            c if c.is_ascii_alphabetic() => {
                if !literal.is_empty() {
                    segments.push(DateSegment::Literal(std::mem::take(&mut literal)));
                }
                // A run of the same letter is one segment; the run
                // length controls padding.
                let mut count = 1;
                while i + 1 < chars.len() && chars[i + 1] == c {
                    count += 1;
                    i += 1;
                }
                i += 1;
                segments.push(match c {
                    'y' => DateSegment::Year(count),
                    'M' => DateSegment::Month(count),
                    'd' => DateSegment::Day(count),
                    'H' => DateSegment::Hour(count),
                    'm' => DateSegment::Minute(count),
                    's' => DateSegment::Second(count),
                    other => {
                        return Err(invalid(format!(
                            "unsupported date format letter '{other}' in pattern {pattern:?}; \
                             supported letters: y M d H m s"
                        )))
                    }
                });
            }
            c => {
                literal.push(c);
                i += 1;
            }
        }
    }
    if !literal.is_empty() {
        segments.push(DateSegment::Literal(literal));
    }
    Ok(segments)
}

/// The numeric fields of a stored ISO-8601 UTC date.
#[derive(Clone, Copy, Debug)]
struct DateParts {
    year: u32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

/// Parses the strict ISO-8601 UTC form `YYYY-MM-DDTHH:MM:SSZ` that
/// [`CellValue::Date`] stores. [`CellValue::date`] validates on
/// construction, but the enum variant is public, so the parse is
/// defensive and reports [`RefineError::InvalidDate`] on malformed
/// input.
fn parse_iso_parts(iso: &str) -> Result<DateParts, ExportError> {
    fn invalid(iso: &str) -> ExportError {
        ExportError::Core(RefineError::InvalidDate(iso.to_string()))
    }
    fn digits(b: &[u8]) -> Option<u32> {
        let mut n = 0u32;
        for &c in b {
            if !c.is_ascii_digit() {
                return None;
            }
            n = n * 10 + u32::from(c - b'0');
        }
        Some(n)
    }

    let b = iso.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return Err(invalid(iso));
    }
    let year = digits(&b[0..4]).ok_or_else(|| invalid(iso))?;
    let month = digits(&b[5..7]).ok_or_else(|| invalid(iso))?;
    let day = digits(&b[8..10]).ok_or_else(|| invalid(iso))?;
    let hour = digits(&b[11..13]).ok_or_else(|| invalid(iso))?;
    let minute = digits(&b[14..16]).ok_or_else(|| invalid(iso))?;
    let second = digits(&b[17..19]).ok_or_else(|| invalid(iso))?;
    let parts = DateParts {
        year,
        month,
        day,
        hour,
        minute,
        second,
    };
    if !(1..=12).contains(&parts.month)
        || !(1..=31).contains(&parts.day)
        || parts.hour > 23
        || parts.minute > 59
        || parts.second > 59
    {
        return Err(invalid(iso));
    }
    Ok(parts)
}

/// Appends `value` to `out`, zero-padded to two digits when the
/// pattern letter was repeated (`count` >= 2) and unpadded otherwise
/// (the Java `SimpleDateFormat` numeric padding rule).
fn push_padded(out: &mut String, value: u32, count: usize) {
    if count >= 2 {
        out.push_str(&format!("{value:02}"));
    } else {
        out.push_str(&value.to_string());
    }
}

/// Formats parsed date parts according to compiled pattern segments.
fn format_date_parts(parts: &DateParts, segments: &[DateSegment]) -> String {
    let mut out = String::new();
    for segment in segments {
        match segment {
            DateSegment::Literal(text) => out.push_str(text),
            DateSegment::Year(count) => {
                if *count == 2 {
                    out.push_str(&format!("{:02}", parts.year % 100));
                } else {
                    out.push_str(&format!("{:04}", parts.year));
                }
            }
            DateSegment::Month(count) => push_padded(&mut out, parts.month, *count),
            DateSegment::Day(count) => push_padded(&mut out, parts.day, *count),
            DateSegment::Hour(count) => push_padded(&mut out, parts.hour, *count),
            DateSegment::Minute(count) => push_padded(&mut out, parts.minute, *count),
            DateSegment::Second(count) => push_padded(&mut out, parts.second, *count),
        }
    }
    out
}

/// Resolves the optional column-index subset against the grid's column
/// model. `None` selects every column in grid order; `Some(indices)`
/// selects those columns in the given order; an index outside the
/// column model is an error ([`RefineError::ColumnIndexOutOfBounds`]).
fn resolve_columns(grid: &Grid, columns: Option<&[usize]>) -> Result<Vec<usize>, ExportError> {
    let len = grid.column_model().len();
    match columns {
        None => Ok((0..len).collect()),
        Some(indices) => {
            for &index in indices {
                if index >= len {
                    return Err(ExportError::Core(RefineError::ColumnIndexOutOfBounds {
                        index,
                        len,
                    }));
                }
            }
            Ok(indices.to_vec())
        }
    }
}

struct TabularSelection<'a> {
    rows: Option<&'a [usize]>,
    columns: Option<&'a [usize]>,
    date_segments: Option<&'a [DateSegment]>,
}

/// The shared writer behind [`export_csv`], [`export_csv_to_writer`],
/// [`export_custom_tabular`], and [`export_custom_tabular_to_writer`].
fn export_tabular_to_writer(
    grid: &Grid,
    delimiter: u8,
    include_header: bool,
    sanitize: bool,
    selection: TabularSelection<'_>,
    quote_all: bool,
    out: &mut (impl std::io::Write + ?Sized),
) -> Result<(), ExportError> {
    let rows = selected_rows(grid, selection.rows)?;
    let cols = resolve_columns(grid, selection.columns)?;
    let names = grid.column_model().names();
    let mut line = String::new();

    if include_header {
        let (fields, force_quote): (Vec<String>, Vec<bool>) = cols
            .iter()
            .map(|&c| {
                let (field, quote) = textual_field(&names[c], sanitize);
                (field, quote || quote_all)
            })
            .unzip();
        line.clear();
        write_record(&mut line, &fields, &force_quote, delimiter);
        out.write_all(line.as_bytes())?;
    }

    // A row narrower than the column model can only arise from misuse
    // of `Grid::column_model_mut` (the row-width invariant is enforced
    // on every other mutation path); render a missing cell as null
    // rather than panicking.
    let null = CellValue::Null;
    for row in rows {
        let mut fields = Vec::with_capacity(cols.len());
        let mut force_quote = Vec::with_capacity(cols.len());
        for &c in &cols {
            let value = row.get(c).map(|cell| cell.value()).unwrap_or(&null);
            let (field, quote) = cell_field(value, sanitize, selection.date_segments)?;
            fields.push(field);
            force_quote.push(quote || quote_all);
        }
        line.clear();
        write_record(&mut line, &fields, &force_quote, delimiter);
        out.write_all(line.as_bytes())?;
    }

    Ok(())
}

/// Streams the grid (or the given row subset) as CSV text to `out`.
pub fn export_csv_to_writer(
    grid: &Grid,
    opts: &CsvExportOptions,
    out: &mut (impl std::io::Write + ?Sized),
) -> Result<(), ExportError> {
    export_tabular_to_writer(
        grid,
        opts.delimiter,
        opts.include_header,
        opts.sanitize_formulas,
        TabularSelection {
            rows: opts.rows,
            columns: None,
            date_segments: None,
        },
        false,
        out,
    )
}

/// Exports the grid (or the given row subset) as CSV text, bounded by
/// [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn export_csv(grid: &Grid, opts: &CsvExportOptions) -> Result<String, ExportError> {
    let bytes = crate::capped::collect_capped(|w| export_csv_to_writer(grid, opts, w))?;
    Ok(String::from_utf8(bytes)?)
}

/// Streams the grid as custom tabular text (CSV/TSV) to `out`.
pub fn export_custom_tabular_to_writer(
    grid: &Grid,
    opts: &CustomTabularExportOptions,
    out: &mut (impl std::io::Write + ?Sized),
) -> Result<(), ExportError> {
    let date_segments = match opts.date_format {
        Some(pattern) => Some(compile_date_format(pattern)?),
        None => None,
    };
    export_tabular_to_writer(
        grid,
        opts.delimiter,
        opts.include_header,
        opts.sanitize_formulas,
        TabularSelection {
            rows: opts.rows,
            columns: opts.columns,
            date_segments: date_segments.as_deref(),
        },
        opts.quote_all,
        out,
    )
}

/// Exports the grid as custom tabular text (CSV/TSV): a chosen subset
/// of columns in a chosen order, an optional header row, an optional
/// date-format pattern applied to `Date` cells, and optional
/// quote-everything output (#1494) — the library-level semantics of
/// OpenRefine's custom tabular exporter. Bounded by
/// [`crate::MAX_EXPORT_OUTPUT_BYTES`]. With `columns: None`,
/// `date_format: None` and `quote_all: false` the output is
/// byte-identical to [`export_csv`] with the same base options.
pub fn export_custom_tabular(
    grid: &Grid,
    opts: &CustomTabularExportOptions,
) -> Result<String, ExportError> {
    let bytes = crate::capped::collect_capped(|w| export_custom_tabular_to_writer(grid, opts, w))?;
    Ok(String::from_utf8(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::CellValue;

    #[test]
    fn quotes_commas_quotes_and_newlines() {
        let g = grid(
            &["text"],
            vec![
                vec![CellValue::string("a,b")],
                vec![CellValue::string("say \"hi\"")],
                vec![CellValue::string("line1\nline2")],
            ],
        );
        let out = export_csv(&g, &CsvExportOptions::default()).unwrap();
        assert_eq!(
            out,
            "text\n\"a,b\"\n\"say \"\"hi\"\"\"\n\"line1\nline2\"\n"
        );
    }

    #[test]
    fn delimiter_option_switches_to_tsv() {
        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::string("x\ty"), CellValue::string("z")]],
        );
        let opts = CsvExportOptions {
            delimiter: b'\t',
            ..Default::default()
        };
        let out = export_csv(&g, &opts).unwrap();
        assert_eq!(out, "a\tb\n\"x\ty\"\tz\n");
    }

    #[test]
    fn header_can_be_disabled() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let opts = CsvExportOptions {
            include_header: false,
            ..Default::default()
        };
        assert_eq!(export_csv(&g, &opts).unwrap(), "x\n");
    }

    #[test]
    fn row_subset_exports_only_given_indices_in_order() {
        let g = grid(
            &["a"],
            vec![
                vec![CellValue::string("r0")],
                vec![CellValue::string("r1")],
                vec![CellValue::string("r2")],
            ],
        );
        let opts = CsvExportOptions {
            rows: Some(&[2, 0]),
            ..Default::default()
        };
        assert_eq!(export_csv(&g, &opts).unwrap(), "a\nr2\nr0\n");
    }

    #[test]
    fn empty_grid_writes_header_only() {
        let g = grid(&["a", "b"], vec![]);
        assert_eq!(
            export_csv(&g, &CsvExportOptions::default()).unwrap(),
            "a,b\n"
        );
        let opts = CsvExportOptions {
            include_header: false,
            ..Default::default()
        };
        assert_eq!(export_csv(&g, &opts).unwrap(), "");
    }

    #[test]
    fn null_cells_become_empty_fields() {
        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::Null, CellValue::string("x")]],
        );
        assert_eq!(
            export_csv(&g, &CsvExportOptions::default()).unwrap(),
            "a,b\n,x\n"
        );
    }

    #[test]
    fn error_cells_export_their_message() {
        let g = grid(&["a"], vec![vec![CellValue::error("boom")]]);
        assert_eq!(
            export_csv(&g, &CsvExportOptions::default()).unwrap(),
            "a\nboom\n"
        );
    }

    #[test]
    fn out_of_bounds_row_index_is_an_error() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let opts = CsvExportOptions {
            rows: Some(&[1]),
            ..Default::default()
        };
        assert!(matches!(
            export_csv(&g, &opts),
            Err(ExportError::Core(
                refiners_core::RefineError::RowIndexOutOfBounds { index: 1, len: 1 }
            ))
        ));
    }

    // ---- formula neutralization (CSV injection) ----

    #[test]
    fn formula_like_text_is_neutralized_by_default() {
        let g = grid(
            &["cmd"],
            vec![
                vec![CellValue::string("=1+1")],
                vec![CellValue::string("+cmd")],
                vec![CellValue::string("-2+3")],
                vec![CellValue::string("@SUM(A1)")],
                vec![CellValue::string("  =1+1")],
                vec![CellValue::string("\t=1+1")],
                vec![CellValue::string("\r=1+1")],
            ],
        );
        let out = export_csv(&g, &CsvExportOptions::default()).unwrap();
        let expected = concat!(
            "cmd\n",
            "\"'=1+1\"\n",
            "\"'+cmd\"\n",
            "\"'-2+3\"\n",
            "\"'@SUM(A1)\"\n",
            "\"'  =1+1\"\n",
            "\"'\t=1+1\"\n",
            "\"'\r=1+1\"\n",
        );
        assert_eq!(out, expected);
    }

    #[test]
    fn formula_like_headers_are_neutralized() {
        let g = grid(&["=H2O"], vec![]);
        assert_eq!(
            export_csv(&g, &CsvExportOptions::default()).unwrap(),
            "\"'=H2O\"\n"
        );
    }

    #[test]
    fn formula_like_error_messages_are_neutralized() {
        let g = grid(&["a"], vec![vec![CellValue::error("=cmd")]]);
        assert_eq!(
            export_csv(&g, &CsvExportOptions::default()).unwrap(),
            "a\n\"'=cmd\"\n"
        );
    }

    #[test]
    fn genuine_numeric_negatives_are_not_neutralized() {
        let g = grid(
            &["n"],
            vec![
                vec![CellValue::number(-5.0)],
                vec![CellValue::number(-0.5)],
            ],
        );
        assert_eq!(
            export_csv(&g, &CsvExportOptions::default()).unwrap(),
            "n\n-5\n-0.5\n"
        );
    }

    #[test]
    fn text_that_looks_like_a_number_is_still_neutralized() {
        // A *string* cell "-5" is textual, so the safe default
        // neutralizes it; only genuine Number cells keep their sign.
        let g = grid(&["a"], vec![vec![CellValue::string("-5")]]);
        assert_eq!(
            export_csv(&g, &CsvExportOptions::default()).unwrap(),
            "a\n\"'-5\"\n"
        );
    }

    #[test]
    fn ordinary_text_is_not_modified() {
        let g = grid(
            &["a"],
            vec![
                vec![CellValue::string("hello world")],
                vec![CellValue::string("")],
                vec![CellValue::string("   ")],
            ],
        );
        // The empty string is the single field of its record, so it is
        // quoted (""); this matches the csv crate default.
        assert_eq!(
            export_csv(&g, &CsvExportOptions::default()).unwrap(),
            "a\nhello world\n\"\"\n   \n"
        );
    }

    #[test]
    fn sanitize_can_be_disabled_for_raw_output() {
        let g = grid(
            &["cmd"],
            vec![vec![CellValue::string("=1+1")]],
        );
        let opts = CsvExportOptions {
            sanitize_formulas: false,
            ..Default::default()
        };
        assert_eq!(export_csv(&g, &opts).unwrap(), "cmd\n=1+1\n");
    }

    #[test]
    fn sanitized_fields_are_force_quoted_even_without_special_chars() {
        // "=x" contains no delimiter, quote or line break, so the
        // csv-crate default quoting would leave it bare; neutralization
        // must still quote it.
        let g = grid(&["a"], vec![vec![CellValue::string("=x")]]);
        let out = export_csv(&g, &CsvExportOptions::default()).unwrap();
        assert_eq!(out, "a\n\"'=x\"\n");
    }

    // ---- custom tabular export: column selection ----

    #[test]
    fn column_subset_exports_only_given_columns_in_order() {
        let g = grid(
            &["a", "b", "c"],
            vec![
                vec![
                    CellValue::string("a1"),
                    CellValue::string("b1"),
                    CellValue::string("c1"),
                ],
                vec![
                    CellValue::string("a2"),
                    CellValue::string("b2"),
                    CellValue::string("c2"),
                ],
            ],
        );
        let opts = CustomTabularExportOptions {
            columns: Some(&[2, 0]),
            ..Default::default()
        };
        assert_eq!(
            export_custom_tabular(&g, &opts).unwrap(),
            "c,a\nc1,a1\nc2,a2\n"
        );
    }

    #[test]
    fn repeated_column_index_exports_the_column_twice() {
        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::string("y")]],
        );
        let opts = CustomTabularExportOptions {
            columns: Some(&[1, 1]),
            ..Default::default()
        };
        assert_eq!(export_custom_tabular(&g, &opts).unwrap(), "b,b\ny,y\n");
    }

    #[test]
    fn out_of_bounds_column_index_is_an_error() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let opts = CustomTabularExportOptions {
            columns: Some(&[1]),
            ..Default::default()
        };
        assert!(matches!(
            export_custom_tabular(&g, &opts),
            Err(ExportError::Core(
                refiners_core::RefineError::ColumnIndexOutOfBounds { index: 1, len: 1 }
            ))
        ));
    }

    #[test]
    fn column_selection_combines_with_header_toggle_and_row_subset() {
        let g = grid(
            &["a", "b", "c"],
            vec![
                vec![
                    CellValue::string("a1"),
                    CellValue::string("b1"),
                    CellValue::string("c1"),
                ],
                vec![
                    CellValue::string("a2"),
                    CellValue::string("b2"),
                    CellValue::string("c2"),
                ],
            ],
        );
        let opts = CustomTabularExportOptions {
            include_header: false,
            rows: Some(&[1]),
            columns: Some(&[1]),
            ..Default::default()
        };
        assert_eq!(export_custom_tabular(&g, &opts).unwrap(), "b2\n");
    }

    #[test]
    fn custom_tabular_defaults_match_export_csv() {
        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::number(1.5)]],
        );
        assert_eq!(
            export_custom_tabular(&g, &CustomTabularExportOptions::default()).unwrap(),
            export_csv(&g, &CsvExportOptions::default()).unwrap()
        );
    }

    // ---- custom tabular export: date formatting ----

    #[test]
    fn date_format_pattern_reformats_date_cells_only() {
        let g = grid(
            &["when", "label"],
            vec![vec![
                CellValue::date("2024-03-05T14:30:07Z").unwrap(),
                CellValue::string("keep"),
            ]],
        );
        let opts = CustomTabularExportOptions {
            date_format: Some("yyyy-MM-dd"),
            ..Default::default()
        };
        assert_eq!(
            export_custom_tabular(&g, &opts).unwrap(),
            "when,label\n2024-03-05,keep\n"
        );
    }

    #[test]
    fn date_format_supports_literals_quotes_and_unpadded_letters() {
        let g = grid(
            &["when"],
            vec![vec![CellValue::date("2024-03-05T14:30:07Z").unwrap()]],
        );
        let opts = CustomTabularExportOptions {
            date_format: Some("d/M/yy 'at' H:m"),
            ..Default::default()
        };
        assert_eq!(
            export_custom_tabular(&g, &opts).unwrap(),
            "when\n5/3/24 at 14:30\n"
        );
    }

    #[test]
    fn date_format_default_keeps_iso_output() {
        let g = grid(
            &["when"],
            vec![vec![CellValue::date("2024-03-05T14:30:07Z").unwrap()]],
        );
        assert_eq!(
            export_custom_tabular(&g, &CustomTabularExportOptions::default()).unwrap(),
            "when\n2024-03-05T14:30:07Z\n"
        );
    }

    #[test]
    fn date_format_leaves_null_and_non_date_cells_untouched() {
        // #3368: with a format set, only Date cells are reformatted —
        // nulls still render empty and other values keep their plain
        // Display output.
        let g = grid(
            &["when", "note", "count"],
            vec![
                vec![
                    CellValue::date("2024-03-05T14:30:07Z").unwrap(),
                    CellValue::Null,
                    CellValue::number(3.5),
                ],
                vec![
                    CellValue::Null,
                    CellValue::string("plain"),
                    CellValue::Null,
                ],
            ],
        );
        let opts = CustomTabularExportOptions {
            date_format: Some("yyyy-MM-dd"),
            ..Default::default()
        };
        assert_eq!(
            export_custom_tabular(&g, &opts).unwrap(),
            "when,note,count\n2024-03-05,,3.5\n,plain,\n"
        );
    }

    #[test]
    fn quote_all_quotes_every_field() {
        // #1494: master's quoteAll option ("Always quote text") forces
        // quoting on every field — header, strings, numbers, nulls.
        let g = grid(
            &["name", "count"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(3.5)],
                vec![CellValue::Null, CellValue::string("plain")],
            ],
        );
        let opts = CustomTabularExportOptions {
            quote_all: true,
            ..Default::default()
        };
        assert_eq!(
            export_custom_tabular(&g, &opts).unwrap(),
            "\"name\",\"count\"\n\"Alice\",\"3.5\"\n\"\",\"plain\"\n"
        );
        // Default off: minimal quoting, byte-identical to before.
        let plain = export_custom_tabular(&g, &CustomTabularExportOptions::default()).unwrap();
        assert_eq!(plain, "name,count\nAlice,3.5\n,plain\n");
    }

    #[test]
    fn quote_all_combines_with_formula_neutralization() {
        // A formula-like value keeps its single-quote prefix and is
        // quoted like every other field under quote_all.
        let g = grid(&["cmd"], vec![vec![CellValue::string("=1+1")]]);
        let opts = CustomTabularExportOptions {
            quote_all: true,
            ..Default::default()
        };
        assert_eq!(
            export_custom_tabular(&g, &opts).unwrap(),
            "\"cmd\"\n\"'=1+1\"\n"
        );
    }

    #[test]
    fn formatted_dates_are_formula_neutralized_like_other_text() {
        let g = grid(
            &["when"],
            vec![vec![CellValue::date("2024-03-05T14:30:07Z").unwrap()]],
        );
        let opts = CustomTabularExportOptions {
            date_format: Some("'='yyyy"),
            ..Default::default()
        };
        assert_eq!(
            export_custom_tabular(&g, &opts).unwrap(),
            "when\n\"'=2024\"\n"
        );
    }

    #[test]
    fn unsupported_date_format_letter_is_an_error() {
        let g = grid(
            &["when"],
            vec![vec![CellValue::date("2024-03-05T14:30:07Z").unwrap()]],
        );
        let opts = CustomTabularExportOptions {
            date_format: Some("yyyy-QQ"),
            ..Default::default()
        };
        assert!(matches!(
            export_custom_tabular(&g, &opts),
            Err(ExportError::Options(_))
        ));
    }

    #[test]
    fn unterminated_quote_in_date_format_is_an_error() {
        let g = grid(
            &["when"],
            vec![vec![CellValue::date("2024-03-05T14:30:07Z").unwrap()]],
        );
        let opts = CustomTabularExportOptions {
            date_format: Some("yyyy-'oops"),
            ..Default::default()
        };
        assert!(matches!(
            export_custom_tabular(&g, &opts),
            Err(ExportError::Options(_))
        ));
    }

    #[test]
    fn malformed_date_cell_is_an_error_only_when_a_format_is_set() {
        // CellValue::Date is a public variant, so a malformed string
        // can bypass CellValue::date's validation; formatting must
        // fail cleanly rather than panic.
        let g = grid(
            &["when"],
            vec![vec![CellValue::Date("not-a-date".to_string())]],
        );
        let opts = CustomTabularExportOptions {
            date_format: Some("yyyy-MM-dd"),
            ..Default::default()
        };
        assert!(matches!(
            export_custom_tabular(&g, &opts),
            Err(ExportError::Core(refiners_core::RefineError::InvalidDate(_)))
        ));
        // Without a format the raw string is exported as-is (Display).
        assert_eq!(
            export_custom_tabular(&g, &CustomTabularExportOptions::default()).unwrap(),
            "when\nnot-a-date\n"
        );
    }
}
