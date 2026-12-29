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
//! headers, string cells and error messages — that start with `\t` or
//! `\r`, or whose first non-whitespace, non-control character is one of
//! those four characters, are prefixed with a single quote (the
//! spreadsheet "treat as text" marker, which spreadsheets do not
//! display) and force-quoted. Genuine numeric cells are never altered, so negative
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

use std::fmt::Write as _;

use refiners_core::{CellValue, Grid, RefineError};

use crate::error::ExportError;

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
/// a formula or control-prefixed cell: the value starts with `\t` or
/// `\r`, or the first character that is neither whitespace nor a
/// control character is one of `=`, `+`, `-`, `@`. Leading whitespace
/// and control characters are skipped before checking those four
/// characters, because spreadsheets trim them before evaluating.
#[cold]
fn is_formula_like_slow(text: &str, bytes: &[u8]) -> bool {
    for (i, &b) in bytes.iter().enumerate() {
        // Printable non-whitespace ASCII bytes are neither whitespace nor control.
        if (0x21..=0x7E).contains(&b) {
            return matches!(b, b'=' | b'+' | b'-' | b'@');
        }
        if b >= 0x80 {
            return text[i..]
                .chars()
                .find(|c| !c.is_whitespace() && !c.is_control())
                .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@'));
        }
        // Bytes in 0x00..=0x20 and 0x7F are all ASCII whitespace or control chars.
    }
    false
}

#[inline]
fn is_formula_like(text: &str) -> bool {
    let bytes = text.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if (0x21..=0x7E).contains(&first) {
        return matches!(first, b'=' | b'+' | b'-' | b'@');
    }
    if matches!(first, b'\t' | b'\r') {
        return true;
    }
    is_formula_like_slow(text, bytes)
}

const DIGIT_PAIRS: &[u8; 200] = b"\
0001020304050607080910111213141516171819\
2021222324252627282930313233343536373839\
4041424344454647484950515253545556575859\
6061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";

const REPEAT_01: u64 = 0x0101_0101_0101_0101;
const REPEAT_80: u64 = 0x8080_8080_8080_8080;

#[inline]
fn has_zero_byte(x: u64) -> u64 {
    x.wrapping_sub(REPEAT_01) & !x & REPEAT_80
}

/// Returns the byte offset of the first byte matching `delimiter`, `"`, `\r`, or `\n`
/// for an ASCII `delimiter`, scanning 8 bytes at a time with safe SWAR for strings
/// of 8+ bytes and skipping splat setup for short strings.
#[inline]
fn first_special_byte_ascii(bytes: &[u8], delimiter: u8) -> Option<usize> {
    if bytes.len() < 8 {
        for (i, &b) in bytes.iter().enumerate() {
            if b == delimiter || b == b'"' || b == b'\r' || b == b'\n' {
                return Some(i);
            }
        }
        return None;
    }
    let splat_d = REPEAT_01 * u64::from(delimiter);
    let splat_q = REPEAT_01 * u64::from(b'"');
    let splat_r = REPEAT_01 * u64::from(b'\r');
    let splat_n = REPEAT_01 * u64::from(b'\n');
    let mut offset = 0usize;
    let (chunks, remainder) = bytes.as_chunks::<8>();
    for &chunk in chunks {
        let w = u64::from_le_bytes(chunk);
        let mask = has_zero_byte(w ^ splat_d)
            | has_zero_byte(w ^ splat_q)
            | has_zero_byte(w ^ splat_r)
            | has_zero_byte(w ^ splat_n);
        if mask != 0 {
            return Some(offset + ((mask.trailing_zeros() as usize) >> 3));
        }
        offset += 8;
    }
    for (i, &b) in remainder.iter().enumerate() {
        if b == delimiter || b == b'"' || b == b'\r' || b == b'\n' {
            return Some(offset + i);
        }
    }
    None
}

/// Returns the byte offset of the first `"` byte using safe 8-byte SWAR.
#[inline]
fn first_quote_byte(bytes: &[u8]) -> Option<usize> {
    let splat_q = REPEAT_01 * u64::from(b'"');
    let mut offset = 0usize;
    let (chunks, remainder) = bytes.as_chunks::<8>();
    for &chunk in chunks {
        let w = u64::from_le_bytes(chunk);
        let mask = has_zero_byte(w ^ splat_q);
        if mask != 0 {
            return Some(offset + ((mask.trailing_zeros() as usize) >> 3));
        }
        offset += 8;
    }
    for (i, &b) in remainder.iter().enumerate() {
        if b == b'"' {
            return Some(offset + i);
        }
    }
    None
}

/// Returns the byte offset of the first byte requiring RFC-4180 quoting for
/// `delimiter`, or `None` when `text` can be written verbatim.
#[inline]
fn first_special_byte(text: &str, delimiter: u8) -> Option<usize> {
    if delimiter.is_ascii() {
        first_special_byte_ascii(text.as_bytes(), delimiter)
    } else {
        text.find([delimiter as char, '"', '\r', '\n'])
    }
}

/// Appends `bytes` to `out`, doubling every `"` byte using slice copies.
#[inline]
fn write_quoted_escaped(out: &mut Vec<u8>, mut rest: &[u8]) {
    while let Some(pos) = first_quote_byte(rest) {
        out.extend_from_slice(&rest[..=pos]);
        out.push(b'"');
        rest = &rest[pos + 1..];
    }
    out.extend_from_slice(rest);
}

/// Writes one field directly into `out` without allocating an intermediate
/// `String`. When `prefix_quote` is true, a leading `'` is emitted inside
/// double quotes for spreadsheet formula neutralization. When minimal quoting
/// is active, a single scan finds the first special byte and copies the clean
/// prefix verbatim without rescanning it for quotes.
#[inline]
fn write_field_direct(
    out: &mut Vec<u8>,
    text: &str,
    prefix_quote: bool,
    force_quote: bool,
    delimiter: u8,
) {
    let bytes = text.as_bytes();
    if force_quote || prefix_quote {
        out.push(b'"');
        if prefix_quote {
            out.push(b'\'');
        }
        write_quoted_escaped(out, bytes);
        out.push(b'"');
    } else if let Some(hit) = first_special_byte(text, delimiter) {
        out.push(b'"');
        out.extend_from_slice(&bytes[..hit]);
        write_quoted_escaped(out, &bytes[hit..]);
        out.push(b'"');
    } else {
        out.extend_from_slice(bytes);
    }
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

/// Formats `n` identically to Rust's `f64::Display` using a stack buffer for
/// exact integers and exact 2-decimal floats, falling back to `num_buf` for
/// everything else.
#[inline]
fn push_csv_f64(out: &mut Vec<u8>, n: f64, num_buf: &mut String) {
    if n.is_finite() {
        if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0 {
            let mut buf = [0u8; 20];
            if n.is_sign_negative() {
                out.push(b'-');
                let pos = fmt_u64_into((-n) as u64, &mut buf);
                out.extend_from_slice(&buf[pos..]);
            } else {
                let pos = fmt_u64_into(n as u64, &mut buf);
                out.extend_from_slice(&buf[pos..]);
            }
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
    }
    num_buf.clear();
    let _ = write!(num_buf, "{n}");
    out.extend_from_slice(num_buf.as_bytes());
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
#[inline]
fn push_padded(out: &mut Vec<u8>, value: u32, count: usize) {
    if count >= 2 && value < 100 {
        let idx = (value as usize) * 2;
        out.extend_from_slice(&DIGIT_PAIRS[idx..idx + 2]);
    } else {
        let mut buf = [0u8; 20];
        let pos = fmt_u64_into(u64::from(value), &mut buf);
        out.extend_from_slice(&buf[pos..]);
    }
}

/// Formats parsed date parts directly into `out` according to compiled pattern segments.
fn format_date_parts_into(out: &mut Vec<u8>, parts: &DateParts, segments: &[DateSegment]) {
    for segment in segments {
        match segment {
            DateSegment::Literal(text) => out.extend_from_slice(text.as_bytes()),
            DateSegment::Year(count) => {
                if *count == 2 {
                    let y = (parts.year % 100) as usize * 2;
                    out.extend_from_slice(&DIGIT_PAIRS[y..y + 2]);
                } else if parts.year < 10_000 {
                    let hi = (parts.year / 100) as usize * 2;
                    let lo = (parts.year % 100) as usize * 2;
                    out.extend_from_slice(&DIGIT_PAIRS[hi..hi + 2]);
                    out.extend_from_slice(&DIGIT_PAIRS[lo..lo + 2]);
                } else {
                    let mut buf = [0u8; 20];
                    let pos = fmt_u64_into(u64::from(parts.year), &mut buf);
                    out.extend_from_slice(&buf[pos..]);
                }
            }
            DateSegment::Month(count) => push_padded(out, parts.month, *count),
            DateSegment::Day(count) => push_padded(out, parts.day, *count),
            DateSegment::Hour(count) => push_padded(out, parts.hour, *count),
            DateSegment::Minute(count) => push_padded(out, parts.minute, *count),
            DateSegment::Second(count) => push_padded(out, parts.second, *count),
        }
    }
}

/// Validates optional column indices against the grid's column model without
/// allocating when `columns` is `None`.
fn validate_columns(grid: &Grid, columns: Option<&[usize]>) -> Result<(), ExportError> {
    if let Some(indices) = columns {
        let len = grid.column_model().len();
        for &index in indices {
            if index >= len {
                return Err(ExportError::Core(RefineError::ColumnIndexOutOfBounds {
                    index,
                    len,
                }));
            }
        }
    }
    Ok(())
}

/// Validates optional row indices against the grid without allocating.
fn validate_rows(grid: &Grid, rows: Option<&[usize]>) -> Result<(), ExportError> {
    if let Some(indices) = rows {
        for &index in indices {
            let _ = grid.row(index)?;
        }
    }
    Ok(())
}

struct TabularSelection<'a> {
    rows: Option<&'a [usize]>,
    columns: Option<&'a [usize]>,
    date_segments: Option<&'a [DateSegment]>,
}

const WRITER_FLUSH_BYTES: usize = 64 * 1024;
const MAX_INITIAL_CSV_CAPACITY: usize = 64 * 1024 * 1024;
const SAMPLE_ROW_COUNT: usize = 64;

#[inline]
fn estimate_cell_csv_bytes(value: &CellValue) -> usize {
    match value {
        CellValue::Null => 0,
        CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => s.len(),
        CellValue::Number(_) => 8,
        CellValue::Boolean(b) => if *b { 4 } else { 5 },
    }
}

fn estimate_csv_capacity(
    grid: &Grid,
    rows: Option<&[usize]>,
    cols: Option<&[usize]>,
    include_header: bool,
) -> usize {
    let grid_rows = grid.rows();
    let row_count = rows.map_or(grid_rows.len(), <[usize]>::len);
    let col_count = cols.map_or(grid.column_model().len(), <[usize]>::len);
    let sample_n = row_count.min(SAMPLE_ROW_COUNT);
    let est_row = if sample_n == 0 {
        col_count.saturating_mul(12).saturating_add(1)
    } else {
        let mut total = 0usize;
        for i in 0..sample_n {
            let row = match rows {
                None => &grid_rows[i],
                Some(indices) => &grid_rows[indices[i]],
            };
            match cols {
                None => {
                    for cell in row.cells().iter().take(col_count) {
                        total = total.saturating_add(estimate_cell_csv_bytes(cell.value()));
                    }
                }
                Some(indices) => {
                    for &c in indices {
                        if let Some(cell) = row.get(c) {
                            total = total.saturating_add(estimate_cell_csv_bytes(cell.value()));
                        }
                    }
                }
            }
            total = total.saturating_add(col_count.saturating_add(1));
        }
        let avg = total / sample_n;
        // Add 12.5% headroom for quoting/length variance to avoid reallocs.
        avg.saturating_add(avg >> 3).max(col_count.saturating_add(1))
    };
    row_count
        .saturating_add(usize::from(include_header))
        .saturating_mul(est_row)
        .min(crate::MAX_EXPORT_OUTPUT_BYTES)
        .min(MAX_INITIAL_CSV_CAPACITY)
}

#[inline]
fn encode_delim(delimiter: u8, buf: &mut [u8; 4]) -> &[u8] {
    if delimiter.is_ascii() {
        buf[0] = delimiter;
        &buf[..1]
    } else {
        (delimiter as char).encode_utf8(buf).as_bytes()
    }
}

#[inline]
fn push_delim(out: &mut Vec<u8>, delimiter: u8, delim_bytes: &[u8]) {
    if delim_bytes.len() == 1 {
        out.push(delimiter);
    } else {
        out.extend_from_slice(delim_bytes);
    }
}

fn write_header_row(
    out: &mut Vec<u8>,
    names: &[String],
    cols: Option<&[usize]>,
    delimiter: u8,
    delim_bytes: &[u8],
    sanitize: bool,
    quote_all: bool,
) {
    let col_count = cols.map_or(names.len(), <[usize]>::len);
    let single_col = col_count == 1;
    for i in 0..col_count {
        if i > 0 {
            push_delim(out, delimiter, delim_bytes);
        }
        let c = match cols {
            None => i,
            Some(indices) => indices[i],
        };
        let name = &names[c];
        let prefix_quote = sanitize && is_formula_like(name);
        let force = quote_all || (single_col && name.is_empty());
        write_field_direct(out, name, prefix_quote, force, delimiter);
    }
    out.push(b'\n');
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn write_cell_value(
    out: &mut Vec<u8>,
    value: &CellValue,
    single_col: bool,
    delimiter: u8,
    fast_delim: bool,
    sanitize: bool,
    date_segments: Option<&[DateSegment]>,
    quote_all: bool,
    num_buf: &mut String,
    date_buf: &mut Vec<u8>,
) -> Result<(), ExportError> {
    match value {
        CellValue::Null => {
            if quote_all || single_col {
                out.extend_from_slice(b"\"\"");
            }
        }
        CellValue::String(s) | CellValue::Error(s) => {
            let prefix_quote = sanitize && is_formula_like(s);
            let force = quote_all || (single_col && s.is_empty());
            write_field_direct(out, s, prefix_quote, force, delimiter);
        }
        CellValue::Number(n) => {
            if fast_delim {
                if quote_all {
                    out.push(b'"');
                    push_csv_f64(out, *n, num_buf);
                    out.push(b'"');
                } else {
                    push_csv_f64(out, *n, num_buf);
                }
            } else {
                num_buf.clear();
                let _ = write!(num_buf, "{n}");
                write_field_direct(out, num_buf, false, quote_all, delimiter);
            }
        }
        CellValue::Boolean(b) => {
            if fast_delim {
                out.extend_from_slice(match (*b, quote_all) {
                    (true, false) => b"true",
                    (false, false) => b"false",
                    (true, true) => b"\"true\"",
                    (false, true) => b"\"false\"",
                });
            } else {
                let s = if *b { "true" } else { "false" };
                write_field_direct(out, s, false, quote_all, delimiter);
            }
        }
        CellValue::Date(iso) => match date_segments {
            // No custom format: keep the exact ISO-8601 output.
            None => {
                let force = quote_all || (single_col && iso.is_empty());
                write_field_direct(out, iso, false, force, delimiter);
            }
            Some(segments) => {
                let parts = parse_iso_parts(iso)?;
                date_buf.clear();
                format_date_parts_into(date_buf, &parts, segments);
                // Pattern literals came from valid UTF-8 and digits are ASCII.
                let date_str = std::str::from_utf8(date_buf).map_err(|_| {
                    ExportError::Options("formatted date is not valid UTF-8".to_string())
                })?;
                // A formatted date is textual output, so formula
                // neutralization applies to it like to any string.
                let prefix_quote = sanitize && is_formula_like(date_str);
                let force = quote_all || (single_col && date_str.is_empty());
                write_field_direct(out, date_str, prefix_quote, force, delimiter);
            }
        },
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_data_row(
    out: &mut Vec<u8>,
    row: &refiners_core::Row,
    col_count: usize,
    cols: Option<&[usize]>,
    delimiter: u8,
    delim_bytes: &[u8],
    fast_delim: bool,
    sanitize: bool,
    date_segments: Option<&[DateSegment]>,
    quote_all: bool,
    num_buf: &mut String,
    date_buf: &mut Vec<u8>,
) -> Result<(), ExportError> {
    let single_col = col_count == 1;
    match cols {
        None => {
            let cells = row.cells();
            if cells.len() >= col_count {
                for (i, cell) in cells[..col_count].iter().enumerate() {
                    if i > 0 {
                        push_delim(out, delimiter, delim_bytes);
                    }
                    write_cell_value(
                        out,
                        cell.value(),
                        single_col,
                        delimiter,
                        fast_delim,
                        sanitize,
                        date_segments,
                        quote_all,
                        num_buf,
                        date_buf,
                    )?;
                }
            } else {
                // Row narrower than the column model: render missing cells as null.
                for i in 0..col_count {
                    if i > 0 {
                        push_delim(out, delimiter, delim_bytes);
                    }
                    let value = match cells.get(i) {
                        Some(cell) => cell.value(),
                        None => &CellValue::Null,
                    };
                    write_cell_value(
                        out,
                        value,
                        single_col,
                        delimiter,
                        fast_delim,
                        sanitize,
                        date_segments,
                        quote_all,
                        num_buf,
                        date_buf,
                    )?;
                }
            }
        }
        Some(indices) => {
            for (i, &c) in indices.iter().enumerate() {
                if i > 0 {
                    push_delim(out, delimiter, delim_bytes);
                }
                let value = match row.get(c) {
                    Some(cell) => cell.value(),
                    None => &CellValue::Null,
                };
                write_cell_value(
                    out,
                    value,
                    single_col,
                    delimiter,
                    fast_delim,
                    sanitize,
                    date_segments,
                    quote_all,
                    num_buf,
                    date_buf,
                )?;
            }
        }
    }
    out.push(b'\n');
    Ok(())
}

/// The shared streaming writer behind [`export_csv_to_writer`] and
/// [`export_custom_tabular_to_writer`].
fn export_tabular_to_writer(
    grid: &Grid,
    delimiter: u8,
    include_header: bool,
    sanitize: bool,
    selection: TabularSelection<'_>,
    quote_all: bool,
    out: &mut (impl std::io::Write + ?Sized),
) -> Result<(), ExportError> {
    validate_rows(grid, selection.rows)?;
    validate_columns(grid, selection.columns)?;
    let names = grid.column_model().names();
    let col_count = selection.columns.map_or(names.len(), <[usize]>::len);
    let mut delim_utf8 = [0u8; 4];
    let delim_bytes = encode_delim(delimiter, &mut delim_utf8);
    // Standard CSV/TSV/semicolon/pipe delimiters can never appear in Rust's
    // f64 Display output (`[0-9.eE+-]`, `NaN`, `inf`, `-inf`) or booleans.
    let fast_delim = matches!(delimiter, b',' | b'\t' | b';' | b'|');
    let mut buf = Vec::with_capacity(
        estimate_csv_capacity(grid, selection.rows, selection.columns, include_header)
            .min(WRITER_FLUSH_BYTES),
    );
    let mut num_buf = String::with_capacity(32);
    let mut date_buf = Vec::new();

    if include_header {
        write_header_row(
            &mut buf,
            names,
            selection.columns,
            delimiter,
            delim_bytes,
            sanitize,
            quote_all,
        );
    }

    let grid_rows = grid.rows();
    match selection.rows {
        None => {
            for row in grid_rows {
                write_data_row(
                    &mut buf,
                    row,
                    col_count,
                    selection.columns,
                    delimiter,
                    delim_bytes,
                    fast_delim,
                    sanitize,
                    selection.date_segments,
                    quote_all,
                    &mut num_buf,
                    &mut date_buf,
                )?;
                if buf.len() >= WRITER_FLUSH_BYTES {
                    out.write_all(&buf)?;
                    buf.clear();
                }
            }
        }
        Some(indices) => {
            for &idx in indices {
                write_data_row(
                    &mut buf,
                    &grid_rows[idx],
                    col_count,
                    selection.columns,
                    delimiter,
                    delim_bytes,
                    fast_delim,
                    sanitize,
                    selection.date_segments,
                    quote_all,
                    &mut num_buf,
                    &mut date_buf,
                )?;
                if buf.len() >= WRITER_FLUSH_BYTES {
                    out.write_all(&buf)?;
                    buf.clear();
                }
            }
        }
    }
    if !buf.is_empty() {
        out.write_all(&buf)?;
    }

    Ok(())
}

#[inline]
fn csv_special_lut_export(delimiter: u8) -> [bool; 256] {
    let mut lut = [false; 256];
    lut[delimiter as usize] = true;
    lut[b'"' as usize] = true;
    lut[b'\r' as usize] = true;
    lut[b'\n' as usize] = true;
    lut
}

#[inline]
fn first_special_byte_fast(bytes: &[u8], delimiter: u8, lut: &[bool; 256]) -> Option<usize> {
    if bytes.len() < 8 {
        for (i, &b) in bytes.iter().enumerate() {
            if lut[b as usize] {
                return Some(i);
            }
        }
        return None;
    }
    first_special_byte_ascii(bytes, delimiter)
}

#[inline]
fn write_field_fast<const SANITIZE: bool>(
    out: &mut Vec<u8>,
    text: &str,
    delimiter: u8,
    lut: &[bool; 256],
) {
    let prefix_quote = SANITIZE && is_formula_like(text);
    let bytes = text.as_bytes();
    if prefix_quote {
        out.push(b'"');
        out.push(b'\'');
        write_quoted_escaped(out, bytes);
        out.push(b'"');
    } else if let Some(hit) = first_special_byte_fast(bytes, delimiter, lut) {
        out.push(b'"');
        out.extend_from_slice(&bytes[..hit]);
        write_quoted_escaped(out, &bytes[hit..]);
        out.push(b'"');
    } else {
        out.extend_from_slice(bytes);
    }
}

/// Branch-minimal fast loop for the common CSV/TSV case: all columns, no
/// custom date format, standard ASCII delimiter, `quote_all == false`, and
/// more than one column. Preserves all CSV formula-injection neutralization
/// guards identically when `SANITIZE == true`.
fn write_rows_fast<const SANITIZE: bool>(
    out: &mut Vec<u8>,
    grid_rows: &[refiners_core::Row],
    rows: Option<&[usize]>,
    col_count: usize,
    delimiter: u8,
    limit: usize,
    num_buf: &mut String,
) -> Result<(), ExportError> {
    let lut = csv_special_lut_export(delimiter);
    let write_one_row = |out: &mut Vec<u8>, row: &refiners_core::Row, num_buf: &mut String| {
        let cells = row.cells();
        if cells.len() >= col_count {
            for (i, cell) in cells[..col_count].iter().enumerate() {
                if i > 0 {
                    out.push(delimiter);
                }
                match cell.value() {
                    CellValue::Null => {}
                    CellValue::String(s) | CellValue::Error(s) => {
                        write_field_fast::<SANITIZE>(out, s, delimiter, &lut);
                    }
                    CellValue::Number(n) => push_csv_f64(out, *n, num_buf),
                    CellValue::Boolean(b) => {
                        out.extend_from_slice(if *b { b"true" } else { b"false" });
                    }
                    CellValue::Date(iso) => {
                        // ISO-8601 UTC dates never start with formula characters.
                        if let Some(hit) = first_special_byte_fast(iso.as_bytes(), delimiter, &lut)
                        {
                            out.push(b'"');
                            out.extend_from_slice(&iso.as_bytes()[..hit]);
                            write_quoted_escaped(out, &iso.as_bytes()[hit..]);
                            out.push(b'"');
                        } else {
                            out.extend_from_slice(iso.as_bytes());
                        }
                    }
                }
            }
        } else {
            for i in 0..col_count {
                if i > 0 {
                    out.push(delimiter);
                }
                if let Some(cell) = cells.get(i) {
                    match cell.value() {
                        CellValue::Null => {}
                        CellValue::String(s) | CellValue::Error(s) => {
                            write_field_fast::<SANITIZE>(out, s, delimiter, &lut);
                        }
                        CellValue::Number(n) => push_csv_f64(out, *n, num_buf),
                        CellValue::Boolean(b) => {
                            out.extend_from_slice(if *b { b"true" } else { b"false" });
                        }
                        CellValue::Date(iso) => {
                            if let Some(hit) =
                                first_special_byte_fast(iso.as_bytes(), delimiter, &lut)
                            {
                                out.push(b'"');
                                out.extend_from_slice(&iso.as_bytes()[..hit]);
                                write_quoted_escaped(out, &iso.as_bytes()[hit..]);
                                out.push(b'"');
                            } else {
                                out.extend_from_slice(iso.as_bytes());
                            }
                        }
                    }
                }
            }
        }
        out.push(b'\n');
    };

    match rows {
        None => {
            for row in grid_rows {
                write_one_row(out, row, num_buf);
                if out.len() > limit {
                    return Err(ExportError::OutputLimit { limit });
                }
            }
        }
        Some(indices) => {
            for &idx in indices {
                write_one_row(out, &grid_rows[idx], num_buf);
                if out.len() > limit {
                    return Err(ExportError::OutputLimit { limit });
                }
            }
        }
    }
    Ok(())
}

/// The shared collecting writer behind [`export_csv`] and
/// [`export_custom_tabular`]: pre-sizes the output buffer from sampled row
/// widths, writes each row directly without a per-row copy buffer, and
/// enforces `limit` after the header and each row to match
/// [`ExportError::OutputLimit`] semantics.
fn export_tabular_to_string(
    grid: &Grid,
    delimiter: u8,
    include_header: bool,
    sanitize: bool,
    selection: TabularSelection<'_>,
    quote_all: bool,
    limit: usize,
) -> Result<String, ExportError> {
    validate_rows(grid, selection.rows)?;
    validate_columns(grid, selection.columns)?;
    let names = grid.column_model().names();
    let col_count = selection.columns.map_or(names.len(), <[usize]>::len);
    let mut delim_utf8 = [0u8; 4];
    let delim_bytes = encode_delim(delimiter, &mut delim_utf8);
    let fast_delim = matches!(delimiter, b',' | b'\t' | b';' | b'|');
    let mut out = Vec::with_capacity(
        estimate_csv_capacity(grid, selection.rows, selection.columns, include_header).min(limit),
    );
    let mut num_buf = String::with_capacity(32);
    let mut date_buf = Vec::new();

    if include_header {
        write_header_row(
            &mut out,
            names,
            selection.columns,
            delimiter,
            delim_bytes,
            sanitize,
            quote_all,
        );
        if out.len() > limit {
            return Err(ExportError::OutputLimit { limit });
        }
    }

    let grid_rows = grid.rows();
    if selection.columns.is_none()
        && selection.date_segments.is_none()
        && fast_delim
        && !quote_all
        && col_count > 1
    {
        if sanitize {
            write_rows_fast::<true>(
                &mut out,
                grid_rows,
                selection.rows,
                col_count,
                delimiter,
                limit,
                &mut num_buf,
            )?;
        } else {
            write_rows_fast::<false>(
                &mut out,
                grid_rows,
                selection.rows,
                col_count,
                delimiter,
                limit,
                &mut num_buf,
            )?;
        }
        return Ok(String::from_utf8(out)?);
    }

    match selection.rows {
        None => {
            for row in grid_rows {
                write_data_row(
                    &mut out,
                    row,
                    col_count,
                    selection.columns,
                    delimiter,
                    delim_bytes,
                    fast_delim,
                    sanitize,
                    selection.date_segments,
                    quote_all,
                    &mut num_buf,
                    &mut date_buf,
                )?;
                if out.len() > limit {
                    return Err(ExportError::OutputLimit { limit });
                }
            }
        }
        Some(indices) => {
            for &idx in indices {
                write_data_row(
                    &mut out,
                    &grid_rows[idx],
                    col_count,
                    selection.columns,
                    delimiter,
                    delim_bytes,
                    fast_delim,
                    sanitize,
                    selection.date_segments,
                    quote_all,
                    &mut num_buf,
                    &mut date_buf,
                )?;
                if out.len() > limit {
                    return Err(ExportError::OutputLimit { limit });
                }
            }
        }
    }

    Ok(String::from_utf8(out)?)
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
    export_tabular_to_string(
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
        crate::MAX_EXPORT_OUTPUT_BYTES,
    )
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
    let date_segments = match opts.date_format {
        Some(pattern) => Some(compile_date_format(pattern)?),
        None => None,
    };
    export_tabular_to_string(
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
        crate::MAX_EXPORT_OUTPUT_BYTES,
    )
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

    // row subset exports only given indices in order
    #[test]
    fn row_subset_expts_given_idxs_order() {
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

    // formula like text is neutralized by default
    #[test]
    fn formula_like_text_is_neutralized_by_dfl() {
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

    // standalone leading tab and cr are neutralized only when sanitizing
    #[test]
    fn leading_tab_cr_neutralized() {
        let g = grid(
            &["cmd"],
            vec![
                vec![CellValue::string("\tfoo")],
                vec![CellValue::string("\rbar")],
                vec![CellValue::string("\t")],
                vec![CellValue::string("\r")],
            ],
        );
        let safe = export_csv(&g, &CsvExportOptions::default()).unwrap();
        assert_eq!(safe, "cmd\n\"'\tfoo\"\n\"'\rbar\"\n\"'\t\"\n\"'\r\"\n");

        let raw_opts = CsvExportOptions {
            sanitize_formulas: false,
            ..Default::default()
        };
        let raw = export_csv(&g, &raw_opts).unwrap();
        assert_eq!(raw, "cmd\n\tfoo\n\"\rbar\"\n\t\n\"\r\"\n");
    }

    #[test]
    fn formula_like_headers_are_neutralized() {
        let g = grid(&["=H2O"], vec![]);
        assert_eq!(
            export_csv(&g, &CsvExportOptions::default()).unwrap(),
            "\"'=H2O\"\n"
        );
    }

    // formula like error messages are neutralized
    #[test]
    fn formula_like_err_msgs_are_neutralized() {
        let g = grid(&["a"], vec![vec![CellValue::error("=cmd")]]);
        assert_eq!(
            export_csv(&g, &CsvExportOptions::default()).unwrap(),
            "a\n\"'=cmd\"\n"
        );
    }

    // genuine numeric negatives are not neutralized
    #[test]
    fn genuine_num_negatives_not_neutralized() {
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

    // text that looks like a number is still neutralized
    #[test]
    fn text_looks_like_num_still_neutralized() {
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

    // sanitized fields are force quoted even without special chars
    #[test]
    fn sanitized_fields_force_quoted_even_wo() {
        // "=x" contains no delimiter, quote or line break, so the
        // csv-crate default quoting would leave it bare; neutralization
        // must still quote it.
        let g = grid(&["a"], vec![vec![CellValue::string("=x")]]);
        let out = export_csv(&g, &CsvExportOptions::default()).unwrap();
        assert_eq!(out, "a\n\"'=x\"\n");
    }

    // ---- custom tabular export: column selection ----

    // column subset exports only given columns in order
    #[test]
    fn col_subset_expts_given_cols_order() {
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

    // repeated column index exports the column twice
    #[test]
    fn repeated_col_idx_expts_the_col_twice() {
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

    // column selection combines with header toggle and row subset
    #[test]
    fn col_sel_combines_hdr_toggle_row_subset() {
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

    // date format pattern reformats date cells only
    #[test]
    fn date_fmt_pattern_reformats_date_cells() {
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

    // date format supports literals quotes and unpadded letters
    #[test]
    fn date_fmt_supp_literals_quotes_unpadded() {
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

    // date format leaves null and non date cells untouched
    #[test]
    fn date_fmt_leaves_null_non_date_cells() {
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

    // quote all combines with formula neutralization
    #[test]
    fn quote_combines_formula_neutralization() {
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

    // formatted dates are formula neutralized like other text
    #[test]
    fn fmt_dates_formula_neutralized_like_other() {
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

    // unsupported date format letter is an error
    #[test]
    fn unsupp_date_fmt_letter_is_an_err() {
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

    // unterminated quote in date format is an error
    #[test]
    fn unterminated_quote_in_date_fmt_is_an_err() {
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

    // malformed date cell is an error only when a format is set
    #[test]
    fn malformed_date_cell_err_fmt_set() {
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

    #[test]
    fn output_limit_enforced_on_header_and_rows() {
        let g = grid(
            &["col"],
            vec![vec![CellValue::string("abc")], vec![CellValue::string("def")]],
        );
        // Header is "col\n" (4 bytes); limit 3 fails on header.
        let err = export_tabular_to_string(
            &g,
            b',',
            true,
            true,
            TabularSelection {
                rows: None,
                columns: None,
                date_segments: None,
            },
            false,
            3,
        );
        assert!(matches!(err, Err(ExportError::OutputLimit { limit: 3 })));

        // Exact fit for full output "col\nabc\ndef\n" (12 bytes) succeeds; 11 fails.
        let ok = export_tabular_to_string(
            &g,
            b',',
            true,
            true,
            TabularSelection {
                rows: None,
                columns: None,
                date_segments: None,
            },
            false,
            12,
        )
        .unwrap();
        assert_eq!(ok, "col\nabc\ndef\n");

        let err2 = export_tabular_to_string(
            &g,
            b',',
            true,
            true,
            TabularSelection {
                rows: None,
                columns: None,
                date_segments: None,
            },
            false,
            11,
        );
        assert!(matches!(err2, Err(ExportError::OutputLimit { limit: 11 })));
    }

    // single pass quoting handles utf8 quotes crlf and custom delimiters
    #[test]
    fn single_pass_quoting_hnd_utf8_quotes_crlf() {
        let g = grid(
            &["text", "num", "flag"],
            vec![
                vec![
                    CellValue::string("café,\"latte\"\r\n\"end\""),
                    CellValue::number(-3.5),
                    CellValue::boolean(true),
                ],
                vec![
                    CellValue::string("\"leading"),
                    CellValue::number(42.0),
                    CellValue::boolean(false),
                ],
                vec![
                    CellValue::string("plain UTF-8 naïve"),
                    CellValue::number(0.0),
                    CellValue::boolean(true),
                ],
            ],
        );
        let csv_out = export_csv(&g, &CsvExportOptions::default()).unwrap();
        assert_eq!(
            csv_out,
            concat!(
                "text,num,flag\n",
                "\"café,\"\"latte\"\"\r\n\"\"end\"\"\",-3.5,true\n",
                "\"\"\"leading\",42,false\n",
                "plain UTF-8 naïve,0,true\n",
            )
        );
        // Non-standard delimiter present inside formatted numbers/booleans must still quote.
        let custom_delim = CsvExportOptions {
            delimiter: b'.',
            ..Default::default()
        };
        let out_dot = export_csv(&g, &custom_delim).unwrap();
        assert_eq!(
            out_dot,
            concat!(
                "text.num.flag\n",
                "\"café,\"\"latte\"\"\r\n\"\"end\"\"\".\"-3.5\".true\n",
                "\"\"\"leading\".42.false\n",
                "plain UTF-8 naïve.0.true\n",
            )
        );
        let out_t = export_csv(
            &g,
            &CsvExportOptions {
                delimiter: b't',
                ..Default::default()
            },
        )
        .unwrap();
        assert!(out_t.contains("\"true\"\n"));
    }

    // fast csv f64 matches rust display across edge values
    #[test]
    fn csv_fast_f64_matches_display() {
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
            1e15,
            -1e15,
            9_007_199_254_740_991.0,
            9_007_199_254_740_992.0,
            1.005,
            1.2300000000000002,
            0.0001,
            1e20,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ];
        for v in vals {
            let mut out = Vec::new();
            push_csv_f64(&mut out, v, &mut num_buf);
            assert_eq!(String::from_utf8(out).unwrap(), format!("{v}"), "val={v:?}");
        }
    }

    // swar csv scanner agrees with naive byte scan on boundaries
    #[test]
    fn csv_swar_scan_matches_naive() {
        let samples = [
            "",
            "a",
            "1234567",
            "12345678",
            "123456789",
            "1234567,tail",
            "12345678\"quote",
            "01234567\r\nend",
            "abcdefghijklmnop,q",
            "café naïve",
        ];
        for s in samples {
            let b = s.as_bytes();
            let naive = b.iter().position(|&c| matches!(c, b',' | b'"' | b'\r' | b'\n'));
            assert_eq!(first_special_byte_ascii(b, b','), naive, "s={s:?}");
            let naive_q = b.iter().position(|&c| c == b'"');
            assert_eq!(first_quote_byte(b), naive_q, "q s={s:?}");
        }
    }
}
