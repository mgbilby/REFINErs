//! Legacy Excel `.xls` (BIFF8 / Excel 97–2003) export.
//!
//! Pure-Rust writer assembling a minimal, standards-compliant BIFF8
//! `"Workbook"` stream inside an OLE2 Compound File Binary (CFB Version 3,
//! 512-byte sectors) container via the `cfb` crate (pure Rust, zero
//! `unsafe`, `wasm32`-clean).
//!
//! BIFF8 record set:
//! - Workbook globals substream: `BOF` (`0x0809`, type `0x0005`),
//!   `CODEPAGE` (`0x0042`, `1200` UTF-16LE), two `XF` (`0x00E0`) records
//!   (`0` = General, `1` = built-in datetime format `22`), `BOUNDSHEET`
//!   (`0x0085`, patched with exact byte offset to worksheet `BOF`),
//!   optional `SST` (`0x00FC`) + `CONTINUE` (`0x003C`) chunks capped at
//!   8,224 bytes per record, and `EOF` (`0x000A`).
//! - Worksheet substream: `BOF` (`0x0809`, type `0x0010`), `DIMENSION`
//!   (`0x0200`), cell records, and `EOF` (`0x000A`).
//!
//! Cell mapping:
//! - `Null` and empty string `""` → omitted (blank cell).
//! - Header names and `String` → `LABELSST` (`0x00FD`) indexing the
//!   deduplicated `SST` table (BIFF8 Unicode: compressed 8-bit Latin-1
//!   when all chars fit in `U+0000..=U+00FF`, else UTF-16LE), capped at
//!   the BIFF8 32,767 UTF-16 code-unit cell limit without splitting
//!   surrogate pairs.
//! - `Number` (finite) → `NUMBER` (`0x0203`, IEEE 754 `f64` LE, `xf=0`).
//! - `Number` (NaN/±inf) → omitted (blank cell), matching
//!   [`crate::xlsx_exporter`] and [`crate::ods_exporter`].
//! - `Boolean` → `BOOLERR` (`0x0205`, `f_err=0`, `val=0/1`).
//! - `Date` → Excel serial `NUMBER` (`0x0203`, `xf=1`, 1900 date system
//!   matching Excel's leap-year bug and `calamine`) for UTC dates in
//!   `1900-01-01..=9999-12-31`; pre-1900, out-of-range, or non-UTC ISO
//!   strings fall back to `LABELSST`.
//! - `Error` → `BOOLERR` (`0x0205`, `f_err=1`) for the eight standard
//!   Excel error literals (`#NULL!`, `#DIV/0!`, `#VALUE!`, `#REF!`,
//!   `#NAME?`, `#NUM!`, `#N/A`, `#GETTING_DATA`); arbitrary error messages
//!   fall back to `LABELSST`, matching sibling exporters.

use std::collections::HashMap;
use std::io::{self, Read, Seek, Write};

use refiners_core::{CellValue, Grid, Row};

use crate::error::ExportError;

/// BIFF8 worksheet hard limits (Excel 97–2003).
const MAX_XLS_ROWS: usize = 65_536;
const MAX_XLS_COLS: usize = 256;
/// Maximum UTF-16 code units allowed in a single BIFF8 text cell.
const MAX_XLS_CELL_CHARS: usize = 32_767;
/// Maximum UTF-16 code units allowed in an Excel sheet name.
const MAX_SHEET_NAME_UNITS: usize = 31;
/// Maximum BIFF8 record payload length (MS-XLS 2.1.4).
const MAX_BIFF8_REC_LEN: usize = 8_224;

// BIFF8 record opcodes.
const REC_EOF: u16 = 0x000A;
const REC_CONTINUE: u16 = 0x003C;
const REC_CODEPAGE: u16 = 0x0042;
const REC_BOUNDSHEET: u16 = 0x0085;
const REC_XF: u16 = 0x00E0;
const REC_SST: u16 = 0x00FC;
const REC_LABELSST: u16 = 0x00FD;
const REC_DIMENSION: u16 = 0x0200;
const REC_NUMBER: u16 = 0x0203;
const REC_BOOLERR: u16 = 0x0205;
const REC_BOF: u16 = 0x0809;

// BIFF8 BOF constants.
const BIFF8_VERSION: u16 = 0x0600;
const SUBSTREAM_GLOBALS: u16 = 0x0005;
const SUBSTREAM_WORKSHEET: u16 = 0x0010;
const CODEPAGE_UTF16LE: u16 = 1200;

// Built-in Excel XF indices emitted in workbook globals.
const XF_GENERAL: u16 = 0;
const XF_DATETIME: u16 = 1;
const NUMFMT_GENERAL: u16 = 0;
const NUMFMT_DATETIME: u16 = 22;

// Days between 1899-12-30 and 1970-01-01 (Excel 1900 epoch offset).
const EXCEL_EPOCH_OFFSET_DAYS: i64 = 25_569;

/// Options for [`export_xls`] and [`export_xls_capped`].
#[derive(Clone, Debug)]
pub struct XlsExportOptions {
    /// Name of the single worksheet. Sanitized to ≤ 31 UTF-16 code units
    /// with `[ ] : * ? / \` and NUL stripped; falls back to `"Sheet1"`
    /// if empty after sanitization.
    pub sheet_name: String,
    /// Whether to write a header row of column names. Defaults to `true`.
    pub include_header: bool,
}

impl Default for XlsExportOptions {
    fn default() -> Self {
        Self {
            sheet_name: "Sheet1".to_string(),
            include_header: true,
        }
    }
}

/// Seekable, readable, byte-capped sink wrapping `Cursor<Vec<u8>>` so
/// `cfb::CompoundFile` can patch headers/FAT sectors in place without
/// growing past `limit`.
struct CappedCursor {
    inner: io::Cursor<Vec<u8>>,
    limit: usize,
    tripped: bool,
}

impl CappedCursor {
    fn new(cap: usize, limit: usize) -> Self {
        Self {
            inner: io::Cursor::new(Vec::with_capacity(cap)),
            limit,
            tripped: false,
        }
    }

    fn into_inner(self) -> Vec<u8> {
        self.inner.into_inner()
    }
}

impl Read for CappedCursor {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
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

/// Exports the grid as a legacy Excel `.xls` (BIFF8) workbook bounded by
/// [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn export_xls(grid: &Grid, opts: &XlsExportOptions) -> Result<Vec<u8>, ExportError> {
    export_xls_capped(grid, opts, crate::MAX_EXPORT_OUTPUT_BYTES)
}

/// Exports the grid as a legacy Excel `.xls` (BIFF8) workbook, failing
/// with [`ExportError::OutputLimit`] before exceeding `max_bytes`.
pub fn export_xls_capped(
    grid: &Grid,
    opts: &XlsExportOptions,
    max_bytes: usize,
) -> Result<Vec<u8>, ExportError> {
    let col_names = grid.column_model().names();
    let rows = grid.rows();
    let max_cols = vld_biff8_limits(col_names, rows, opts.include_header)?;
    let total_rows = rows.len() + usize::from(opts.include_header);
    let sheet_name = sanitize_sheet_name(&opts.sheet_name);

    let stream = build_workbook_stream(col_names, rows, opts.include_header, total_rows, max_cols, &sheet_name, max_bytes)?;

    let est_cap = stream
        .len()
        .saturating_add(2048)
        .min(max_bytes)
        .min(16 * 1024 * 1024);
    let mut sink = CappedCursor::new(est_cap, max_bytes);
    let cfb_res = write_cfb_workbook(&mut sink, &stream);
    if sink.tripped {
        return Err(ExportError::OutputLimit { limit: max_bytes });
    }
    cfb_res?;
    Ok(sink.into_inner())
}

fn write_cfb_workbook(sink: &mut CappedCursor, workbook_bytes: &[u8]) -> Result<(), ExportError> {
    let mut comp = cfb::CompoundFile::create_with_version(cfb::Version::V3, sink)?;
    {
        let mut strm = comp.create_stream("Workbook")?;
        strm.write_all(workbook_bytes)?;
    }
    comp.flush()?;
    Ok(())
}

/// Validates BIFF8 row and column limits and returns the max column width
/// across the header model and all rows.
fn vld_biff8_limits(
    col_names: &[String],
    rows: &[Row],
    include_header: bool,
) -> Result<usize, ExportError> {
    let total_rows = rows
        .len()
        .checked_add(usize::from(include_header))
        .ok_or_else(|| ExportError::Options("row count overflows usize".to_string()))?;
    if total_rows > MAX_XLS_ROWS {
        return Err(ExportError::Options(format!(
            "BIFF8 .xls limit exceeded: {total_rows} rows (max {MAX_XLS_ROWS})"
        )));
    }
    let mut max_cols = col_names.len();
    for row in rows {
        let len = row.cells().len();
        if len > max_cols {
            max_cols = len;
        }
    }
    if max_cols > MAX_XLS_COLS {
        return Err(ExportError::Options(format!(
            "BIFF8 .xls limit exceeded: {max_cols} columns (max {MAX_XLS_COLS})"
        )));
    }
    Ok(max_cols)
}

/// Strips forbidden Excel sheet-name characters (`[]:*?/\` and NUL),
/// trims outer single quotes, truncates to 31 UTF-16 code units, and
/// falls back to `"Sheet1"` if empty.
fn sanitize_sheet_name(raw: &str) -> String {
    let mut out = String::new();
    let mut units = 0usize;
    for ch in raw.chars() {
        if matches!(ch, '[' | ']' | ':' | '*' | '?' | '/' | '\\' | '\0') {
            continue;
        }
        let ch_units = ch.len_utf16();
        if units + ch_units > MAX_SHEET_NAME_UNITS {
            break;
        }
        out.push(ch);
        units += ch_units;
    }
    let trimmed = out.trim_matches('\'');
    if trimmed.is_empty() {
        "Sheet1".to_string()
    } else if trimmed.len() == out.len() {
        out
    } else {
        trimmed.to_string()
    }
}

/// Interned BIFF8 shared-string table tracking byte budget up front.
struct SstTable {
    map: HashMap<String, u32>,
    items: Vec<EncodedStr>,
    total_refs: u32,
    est_bytes: usize,
    max_bytes: usize,
}

struct EncodedStr {
    char_cnt: u16,
    high_byte: bool,
    txt: String,
}

impl SstTable {
    fn new(max_bytes: usize) -> Self {
        Self {
            map: HashMap::new(),
            items: Vec::new(),
            total_refs: 0,
            est_bytes: 12, // SST record header (4) + cstTotal/cstUnique (8)
            max_bytes,
        }
    }

    fn intern(&mut self, raw: &str) -> Result<u32, ExportError> {
        let capped = cap_utf16_chars(raw, MAX_XLS_CELL_CHARS);
        self.total_refs = self
            .total_refs
            .checked_add(1)
            .ok_or_else(|| ExportError::OutputLimit {
                limit: self.max_bytes,
            })?;
        if let Some(&idx) = self.map.get(capped) {
            return Ok(idx);
        }
        let idx = u32::try_from(self.items.len()).map_err(|_| ExportError::OutputLimit {
            limit: self.max_bytes,
        })?;
        let (char_cnt, high_byte) = measure_biff8_str(capped);
        let data_bytes = if high_byte {
            usize::from(char_cnt) * 2
        } else {
            usize::from(char_cnt)
        };
        // Account for 3-byte string header plus potential CONTINUE overhead.
        let cont_overhead = (data_bytes / MAX_BIFF8_REC_LEN) * 5;
        let next_bytes = self
            .est_bytes
            .saturating_add(3 + data_bytes + cont_overhead);
        if next_bytes > self.max_bytes {
            return Err(ExportError::OutputLimit {
                limit: self.max_bytes,
            });
        }
        self.est_bytes = next_bytes;
        let owned = capped.to_string();
        self.map.insert(owned.clone(), idx);
        self.items.push(EncodedStr {
            char_cnt,
            high_byte,
            txt: owned,
        });
        Ok(idx)
    }

    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Prepared worksheet cell record stored compactly between SST interning
/// and binary emission.
enum CellRec {
    Str { row: u16, col: u16, sst_idx: u32 },
    Num { row: u16, col: u16, xf: u16, val: f64 },
    Bool { row: u16, col: u16, val: bool },
    Err { row: u16, col: u16, code: u8 },
}

fn build_workbook_stream(
    col_names: &[String],
    rows: &[Row],
    include_header: bool,
    total_rows: usize,
    max_cols: usize,
    sheet_name: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ExportError> {
    let mut sst = SstTable::new(max_bytes);
    let mut recs: Vec<CellRec> = Vec::new();
    let mut cell_bytes = 0usize;

    let mut out_row = 0usize;
    if include_header {
        let r16 = out_row as u16;
        for (col, name) in col_names.iter().enumerate() {
            if !name.is_empty() {
                let sst_idx = sst.intern(name)?;
                recs.push(CellRec::Str {
                    row: r16,
                    col: col as u16,
                    sst_idx,
                });
                cell_bytes = cell_bytes.saturating_add(14);
                check_budget(cell_bytes, sst.est_bytes, max_bytes)?;
            }
        }
        out_row += 1;
    }

    for row in rows {
        let r16 = out_row as u16;
        for (col, cell) in row.cells().iter().enumerate() {
            let c16 = col as u16;
            let added = match cell.value() {
                CellValue::Null => 0,
                CellValue::Number(n) if !n.is_finite() => 0,
                CellValue::Number(n) => {
                    recs.push(CellRec::Num {
                        row: r16,
                        col: c16,
                        xf: XF_GENERAL,
                        val: *n,
                    });
                    18
                }
                CellValue::Boolean(b) => {
                    recs.push(CellRec::Bool {
                        row: r16,
                        col: c16,
                        val: *b,
                    });
                    12
                }
                CellValue::String(s) => {
                    if s.is_empty() {
                        0
                    } else {
                        let sst_idx = sst.intern(s)?;
                        recs.push(CellRec::Str {
                            row: r16,
                            col: c16,
                            sst_idx,
                        });
                        14
                    }
                }
                CellValue::Date(s) => {
                    if let Some(serial) = iso_to_excel_serial(s) {
                        recs.push(CellRec::Num {
                            row: r16,
                            col: c16,
                            xf: XF_DATETIME,
                            val: serial,
                        });
                        18
                    } else if s.is_empty() {
                        0
                    } else {
                        let sst_idx = sst.intern(s)?;
                        recs.push(CellRec::Str {
                            row: r16,
                            col: c16,
                            sst_idx,
                        });
                        14
                    }
                }
                CellValue::Error(msg) => {
                    if let Some(code) = excel_err_code(msg) {
                        recs.push(CellRec::Err {
                            row: r16,
                            col: c16,
                            code,
                        });
                        12
                    } else if msg.is_empty() {
                        0
                    } else {
                        let sst_idx = sst.intern(msg)?;
                        recs.push(CellRec::Str {
                            row: r16,
                            col: c16,
                            sst_idx,
                        });
                        14
                    }
                }
            };
            if added > 0 {
                cell_bytes = cell_bytes.saturating_add(added);
                check_budget(cell_bytes, sst.est_bytes, max_bytes)?;
            }
        }
        out_row += 1;
    }

    let mut out = Vec::with_capacity(
        cell_bytes
            .saturating_add(sst.est_bytes)
            .saturating_add(160)
            .min(max_bytes)
            .min(16 * 1024 * 1024),
    );

    // --- Workbook globals substream ---
    push_bof(&mut out, SUBSTREAM_GLOBALS, max_bytes)?;
    push_rec(&mut out, REC_CODEPAGE, &CODEPAGE_UTF16LE.to_le_bytes(), max_bytes)?;
    push_xf(&mut out, NUMFMT_GENERAL, max_bytes)?;
    push_xf(&mut out, NUMFMT_DATETIME, max_bytes)?;
    let bo_patch_pos = push_boundsheet(&mut out, sheet_name, max_bytes)?;
    if !sst.is_empty() {
        push_sst(&mut out, &sst, max_bytes)?;
    }
    push_rec(&mut out, REC_EOF, &[], max_bytes)?;

    // Patch BOUNDSHEET.lbPlyPos with the exact byte offset of the sheet BOF.
    let sheet_off = u32::try_from(out.len()).map_err(|_| ExportError::OutputLimit {
        limit: max_bytes,
    })?;
    out[bo_patch_pos..bo_patch_pos + 4].copy_from_slice(&sheet_off.to_le_bytes());

    // --- Worksheet substream ---
    push_bof(&mut out, SUBSTREAM_WORKSHEET, max_bytes)?;
    push_dimension(&mut out, total_rows, max_cols, max_bytes)?;
    for rec in &recs {
        match *rec {
            CellRec::Str { row, col, sst_idx } => {
                let mut payload = [0u8; 10];
                payload[0..2].copy_from_slice(&row.to_le_bytes());
                payload[2..4].copy_from_slice(&col.to_le_bytes());
                payload[4..6].copy_from_slice(&XF_GENERAL.to_le_bytes());
                payload[6..10].copy_from_slice(&sst_idx.to_le_bytes());
                push_rec(&mut out, REC_LABELSST, &payload, max_bytes)?;
            }
            CellRec::Num { row, col, xf, val } => {
                let mut payload = [0u8; 14];
                payload[0..2].copy_from_slice(&row.to_le_bytes());
                payload[2..4].copy_from_slice(&col.to_le_bytes());
                payload[4..6].copy_from_slice(&xf.to_le_bytes());
                payload[6..14].copy_from_slice(&val.to_le_bytes());
                push_rec(&mut out, REC_NUMBER, &payload, max_bytes)?;
            }
            CellRec::Bool { row, col, val } => {
                let payload = [
                    row.to_le_bytes()[0],
                    row.to_le_bytes()[1],
                    col.to_le_bytes()[0],
                    col.to_le_bytes()[1],
                    0,
                    0,
                    u8::from(val),
                    0, // fError = 0 (boolean)
                ];
                push_rec(&mut out, REC_BOOLERR, &payload, max_bytes)?;
            }
            CellRec::Err { row, col, code } => {
                let payload = [
                    row.to_le_bytes()[0],
                    row.to_le_bytes()[1],
                    col.to_le_bytes()[0],
                    col.to_le_bytes()[1],
                    0,
                    0,
                    code,
                    1, // fError = 1 (error)
                ];
                push_rec(&mut out, REC_BOOLERR, &payload, max_bytes)?;
            }
        }
    }
    push_rec(&mut out, REC_EOF, &[], max_bytes)?;

    Ok(out)
}

#[inline]
fn check_budget(a: usize, b: usize, max_bytes: usize) -> Result<(), ExportError> {
    if a.saturating_add(b) > max_bytes {
        return Err(ExportError::OutputLimit { limit: max_bytes });
    }
    Ok(())
}

fn push_rec(
    out: &mut Vec<u8>,
    opcode: u16,
    payload: &[u8],
    max_bytes: usize,
) -> Result<(), ExportError> {
    let needed = 4usize.saturating_add(payload.len());
    if out.len().saturating_add(needed) > max_bytes {
        return Err(ExportError::OutputLimit { limit: max_bytes });
    }
    let len = u16::try_from(payload.len())
        .map_err(|_| ExportError::Options("BIFF8 record exceeds 65535 bytes".to_string()))?;
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(payload);
    Ok(())
}

fn push_bof(out: &mut Vec<u8>, substream: u16, max_bytes: usize) -> Result<(), ExportError> {
    let mut payload = [0u8; 16];
    payload[0..2].copy_from_slice(&BIFF8_VERSION.to_le_bytes());
    payload[2..4].copy_from_slice(&substream.to_le_bytes());
    payload[4..6].copy_from_slice(&0x0DBBu16.to_le_bytes()); // rupBuild (Excel 97)
    payload[6..8].copy_from_slice(&0x07CCu16.to_le_bytes()); // rupYear (1996)
    payload[12..16].copy_from_slice(&0x0000_0006u32.to_le_bytes()); // lowest BIFF8
    push_rec(out, REC_BOF, &payload, max_bytes)
}

fn push_xf(out: &mut Vec<u8>, numfmt: u16, max_bytes: usize) -> Result<(), ExportError> {
    let mut payload = [0u8; 20];
    payload[2..4].copy_from_slice(&numfmt.to_le_bytes());
    push_rec(out, REC_XF, &payload, max_bytes)
}

/// Emits a `BOUNDSHEET` (`0x0085`) record and returns the byte offset of
/// its `lbPlyPos` field for later patching.
fn push_boundsheet(
    out: &mut Vec<u8>,
    sheet_name: &str,
    max_bytes: usize,
) -> Result<usize, ExportError> {
    let (char_cnt, high_byte) = measure_biff8_str(sheet_name);
    let mut payload = Vec::with_capacity(8 + sheet_name.len() * 2);
    payload.extend_from_slice(&0u32.to_le_bytes()); // lbPlyPos placeholder
    payload.push(0x00); // hsState = visible
    payload.push(0x00); // dt = worksheet
    payload.push(char_cnt as u8);
    payload.push(u8::from(high_byte));
    if high_byte {
        for unit in sheet_name.encode_utf16() {
            payload.extend_from_slice(&unit.to_le_bytes());
        }
    } else {
        for ch in sheet_name.chars() {
            payload.push(ch as u8);
        }
    }
    let patch_pos = out.len() + 4;
    push_rec(out, REC_BOUNDSHEET, &payload, max_bytes)?;
    Ok(patch_pos)
}

fn push_dimension(
    out: &mut Vec<u8>,
    total_rows: usize,
    max_cols: usize,
    max_bytes: usize,
) -> Result<(), ExportError> {
    let mut payload = [0u8; 14];
    payload[4..8].copy_from_slice(&(total_rows as u32).to_le_bytes());
    payload[10..12].copy_from_slice(&(max_cols as u16).to_le_bytes());
    push_rec(out, REC_DIMENSION, &payload, max_bytes)
}

/// Writes `SST` (`0x00FC`) plus any needed `CONTINUE` (`0x003C`) records,
/// keeping every record payload `<= 8,224` bytes and never splitting a
/// string header or UTF-16 surrogate pair across a record boundary.
fn push_sst(out: &mut Vec<u8>, sst: &SstTable, max_bytes: usize) -> Result<(), ExportError> {
    let mut opcode = REC_SST;
    let mut chunk: Vec<u8> = Vec::with_capacity(MAX_BIFF8_REC_LEN);
    chunk.extend_from_slice(&sst.total_refs.to_le_bytes());
    chunk.extend_from_slice(&(sst.items.len() as u32).to_le_bytes());

    let flush = |out: &mut Vec<u8>, op: &mut u16, buf: &mut Vec<u8>| -> Result<(), ExportError> {
        push_rec(out, *op, buf, max_bytes)?;
        buf.clear();
        *op = REC_CONTINUE;
        Ok(())
    };

    for item in &sst.items {
        let mut chars = item.txt.chars().peekable();
        let first_bytes = chars
            .peek()
            .map(|ch| {
                if item.high_byte {
                    ch.len_utf16() * 2
                } else {
                    1
                }
            })
            .unwrap_or(0);
        if chunk.len() + 3 + first_bytes > MAX_BIFF8_REC_LEN {
            flush(out, &mut opcode, &mut chunk)?;
        }
        chunk.extend_from_slice(&item.char_cnt.to_le_bytes());
        chunk.push(u8::from(item.high_byte));

        for ch in chars {
            let need = if item.high_byte {
                ch.len_utf16() * 2
            } else {
                1
            };
            if chunk.len() + need > MAX_BIFF8_REC_LEN {
                flush(out, &mut opcode, &mut chunk)?;
                chunk.push(u8::from(item.high_byte));
            }
            if item.high_byte {
                let mut units = [0u16; 2];
                for unit in ch.encode_utf16(&mut units) {
                    chunk.extend_from_slice(&unit.to_le_bytes());
                }
            } else {
                chunk.push(ch as u8);
            }
        }
    }

    if !chunk.is_empty() {
        flush(out, &mut opcode, &mut chunk)?;
    }
    Ok(())
}

/// Truncates `s` to at most `max_units` UTF-16 code units on a `char`
/// boundary so surrogate pairs are never split.
fn cap_utf16_chars(s: &str, max_units: usize) -> &str {
    let mut units = 0usize;
    for (idx, ch) in s.char_indices() {
        let ch_units = ch.len_utf16();
        if units + ch_units > max_units {
            return &s[..idx];
        }
        units += ch_units;
    }
    s
}

/// Returns `(utf16_unit_count, needs_utf16le)` for a BIFF8 string already
/// capped at `<= 32,767` UTF-16 code units.
fn measure_biff8_str(s: &str) -> (u16, bool) {
    let mut units = 0usize;
    let mut high_byte = false;
    for ch in s.chars() {
        if (ch as u32) > 0xFF {
            high_byte = true;
        }
        units += ch.len_utf16();
    }
    (units as u16, high_byte)
}

/// Maps the eight standard Excel error literals to their BIFF8 `BOOLERR`
/// error code byte.
fn excel_err_code(msg: &str) -> Option<u8> {
    match msg {
        "#NULL!" => Some(0x00),
        "#DIV/0!" => Some(0x07),
        "#VALUE!" => Some(0x0F),
        "#REF!" => Some(0x17),
        "#NAME?" => Some(0x1D),
        "#NUM!" => Some(0x24),
        "#N/A" => Some(0x2A),
        "#GETTING_DATA" => Some(0x2B),
        _ => None,
    }
}

/// Converts an ISO-8601 UTC date/datetime string into an Excel 1900-system
/// serial number matching `calamine::ExcelDateTime`. Returns `None` for
/// pre-1900, post-9999, non-UTC, or unparseable strings.
fn iso_to_excel_serial(s: &str) -> Option<f64> {
    let bytes = s.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = parse_digits(&bytes[0..4])? as i32;
    let month = parse_digits(&bytes[5..7])?;
    let day = parse_digits(&bytes[8..10])?;
    if !(1900..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }

    let (hour, min, sec, millis) = if bytes.len() == 10 {
        (0u32, 0u32, 0u32, 0u32)
    } else {
        if bytes[10] != b'T' && bytes[10] != b't' && bytes[10] != b' ' {
            return None;
        }
        let rest = &bytes[11..];
        if rest.len() < 8 || rest[2] != b':' || rest[5] != b':' {
            return None;
        }
        let h = parse_digits(&rest[0..2])?;
        let m = parse_digits(&rest[3..5])?;
        let sec = parse_digits(&rest[6..8])?;
        if h > 23 || m > 59 || sec > 59 {
            return None;
        }
        let mut tail = &rest[8..];
        let mut ms = 0u32;
        if let Some(after_dot) = tail.strip_prefix(b".") {
            let frac_len = after_dot.iter().take_while(|b| b.is_ascii_digit()).count();
            if frac_len == 0 {
                return None;
            }
            let mut scale = 100u32;
            for &b in &after_dot[..frac_len.min(3)] {
                ms += u32::from(b - b'0') * scale;
                scale /= 10;
            }
            tail = &after_dot[frac_len..];
        }
        if !matches!(tail, b"" | b"Z" | b"z" | b"+00:00" | b"-00:00") {
            return None;
        }
        (h, m, sec, ms)
    };

    let mut serial = (days_from_civil(year, month, day) + EXCEL_EPOCH_OFFSET_DAYS) as f64;
    // Account for Excel's fictional 1900-02-29 leap day.
    if year == 1900 && (month < 3) {
        serial -= 1.0;
    }
    let day_ms = (hour * 3_600 + min * 60 + sec) * 1_000 + millis;
    Some(serial + f64::from(day_ms) / 86_400_000.0)
}

fn parse_digits(slice: &[u8]) -> Option<u32> {
    let mut val = 0u32;
    for &b in slice {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val * 10 + u32::from(b - b'0');
    }
    Some(val)
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since Unix epoch `1970-01-01` (Howard Hinnant's civil-to-days).
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{column_model, grid};
    use refiners_core::{import_xls, ColumnModel, XlsOptions};

    // round-trips ASCII and Unicode strings via import_xls
    #[test]
    fn xls_roundtrip_ascii_and_unicode() {
        let g = grid(
            &["ascii", "unicode"],
            vec![
                vec![CellValue::string("hello"), CellValue::string("café naïve")],
                vec![CellValue::string("world"), CellValue::string("東京 🎉")],
            ],
        );
        let bytes = export_xls(&g, &XlsExportOptions::default()).unwrap();
        let back = import_xls(&bytes, &XlsOptions::default()).unwrap();
        assert_eq!(back.column_model().names(), &["ascii", "unicode"]);
        assert_eq!(back.rows().len(), 2);
        assert_eq!(back.row(0).unwrap().cells()[0].value(), &CellValue::string("hello"));
        assert_eq!(back.row(0).unwrap().cells()[1].value(), &CellValue::string("café naïve"));
        assert_eq!(back.row(1).unwrap().cells()[0].value(), &CellValue::string("world"));
        assert_eq!(back.row(1).unwrap().cells()[1].value(), &CellValue::string("東京 🎉"));
    }

    // round-trips ints, floats, negatives, and non-finite blanks
    #[test]
    fn xls_roundtrip_numbers() {
        let g = grid(
            &["int", "flt", "neg", "nan"],
            vec![vec![
                CellValue::Number(42.0),
                CellValue::Number(3.125),
                CellValue::Number(-99.5),
                CellValue::Number(f64::NAN),
            ]],
        );
        let bytes = export_xls(&g, &XlsExportOptions::default()).unwrap();
        let back = import_xls(&bytes, &XlsOptions::default()).unwrap();
        let cells = back.row(0).unwrap().cells();
        assert_eq!(cells[0].value(), &CellValue::Number(42.0));
        assert_eq!(cells[1].value(), &CellValue::Number(3.125));
        assert_eq!(cells[2].value(), &CellValue::Number(-99.5));
        assert_eq!(cells[3].value(), &CellValue::Null);
    }

    // round-trips booleans, nulls, and Excel/custom errors
    #[test]
    fn xls_roundtrip_bools_nulls_errs() {
        let g = grid(
            &["t", "f", "n", "e1", "e2"],
            vec![vec![
                CellValue::Boolean(true),
                CellValue::Boolean(false),
                CellValue::Null,
                CellValue::error("#DIV/0!"),
                CellValue::error("custom err"),
            ]],
        );
        let bytes = export_xls(&g, &XlsExportOptions::default()).unwrap();
        let back = import_xls(&bytes, &XlsOptions::default()).unwrap();
        let cells = back.row(0).unwrap().cells();
        assert_eq!(cells[0].value(), &CellValue::Boolean(true));
        assert_eq!(cells[1].value(), &CellValue::Boolean(false));
        assert_eq!(cells[2].value(), &CellValue::Null);
        assert_eq!(cells[3].value(), &CellValue::error("#DIV/0!"));
        assert_eq!(cells[4].value(), &CellValue::string("custom err"));
    }

    // round-trips dates via Excel serial and pre-1900 as string
    #[test]
    fn xls_roundtrip_dates() {
        let g = grid(
            &["modern", "early_1900", "pre_1900"],
            vec![vec![
                CellValue::date("2024-01-15T12:30:45Z").unwrap(),
                CellValue::date("1900-01-01T00:00:00Z").unwrap(),
                CellValue::date("1850-06-01T00:00:00Z").unwrap(),
            ]],
        );
        let bytes = export_xls(&g, &XlsExportOptions::default()).unwrap();
        let back = import_xls(&bytes, &XlsOptions::default()).unwrap();
        let cells = back.row(0).unwrap().cells();
        assert_eq!(cells[0].value(), &CellValue::Date("2024-01-15T12:30:45Z".to_string()));
        assert_eq!(cells[1].value(), &CellValue::Date("1900-01-01T00:00:00Z".to_string()));
        assert_eq!(cells[2].value(), &CellValue::string("1850-06-01T00:00:00Z"));
    }

    // omits header row when include_header is false
    #[test]
    fn xls_header_toggle_false() {
        let g = grid(
            &["col_a", "col_b"],
            vec![vec![CellValue::string("v1"), CellValue::Number(2.0)]],
        );
        let opts = XlsExportOptions {
            sheet_name: "Data".to_string(),
            include_header: false,
        };
        let bytes = export_xls(&g, &opts).unwrap();
        let imp_opts = XlsOptions {
            header_rows: 0,
            ..XlsOptions::default()
        };
        let back = import_xls(&bytes, &imp_opts).unwrap();
        assert_eq!(back.column_model().names(), &["Column 1", "Column 2"]);
        assert_eq!(back.rows().len(), 1);
        assert_eq!(back.row(0).unwrap().cells()[0].value(), &CellValue::string("v1"));
        assert_eq!(back.row(0).unwrap().cells()[1].value(), &CellValue::Number(2.0));
    }

    // sanitizes >31-char sheet names with forbidden chars
    #[test]
    fn xls_sanitizes_long_sheet_name() {
        let g = grid(&["x"], vec![vec![CellValue::Number(1.0)]]);
        let opts = XlsExportOptions {
            sheet_name: "Bad[]:*?/\\NameWithMoreThanThirtyOneCharacters".to_string(),
            include_header: true,
        };
        let bytes = export_xls(&g, &opts).unwrap();
        let expected = "BadNameWithMoreThanThirtyOneCha";
        assert_eq!(expected.len(), 31);
        let imp_opts = XlsOptions {
            sheet_name: Some(expected.to_string()),
            ..XlsOptions::default()
        };
        let back = import_xls(&bytes, &imp_opts).unwrap();
        assert_eq!(back.row(0).unwrap().cells()[0].value(), &CellValue::Number(1.0));
        assert_eq!(sanitize_sheet_name("[]:*?/\\"), "Sheet1");
    }

    // rejects grids exceeding BIFF8 column or row limits
    #[test]
    fn xls_rejects_biff8_limits() {
        let names: Vec<String> = (0..=MAX_XLS_COLS).map(|i| format!("c{i}")).collect();
        let wide = Grid::new(ColumnModel::new(names).unwrap());
        let err = export_xls(&wide, &XlsExportOptions::default()).unwrap_err();
        assert!(matches!(err, ExportError::Options(_)));

        let rows: Vec<Row> = (0..MAX_XLS_ROWS)
            .map(|_| Row::from_values(vec![CellValue::Null]))
            .collect();
        let tall = Grid::with_rows(column_model(&["a"]), rows).unwrap();
        // Header pushes 65_536 data rows to 65_537, exceeding BIFF8 limit.
        let err = export_xls(&tall, &XlsExportOptions::default()).unwrap_err();
        assert!(matches!(err, ExportError::Options(_)));
    }

    // splits >8224-byte SST strings via CONTINUE and caps at 32767
    #[test]
    fn xls_sst_continue_and_cell_cap() {
        let long_ascii: String = "a".repeat(40_000);
        let long_uni: String = "é🎉".repeat(5_000); // 15_000 UTF-16 units
        let g = grid(
            &["long_ascii", "long_uni"],
            vec![vec![
                CellValue::string(long_ascii),
                CellValue::string(long_uni.clone()),
            ]],
        );
        let bytes = export_xls(&g, &XlsExportOptions::default()).unwrap();
        let back = import_xls(&bytes, &XlsOptions::default()).unwrap();
        let cells = back.row(0).unwrap().cells();
        let CellValue::String(got_ascii) = cells[0].value() else {
            panic!("expected string");
        };
        assert_eq!(got_ascii.len(), MAX_XLS_CELL_CHARS);
        let CellValue::String(got_uni) = cells[1].value() else {
            panic!("expected string");
        };
        assert_eq!(got_uni, &long_uni);
    }

    // enforces max_bytes cap cleanly with OutputLimit
    #[test]
    fn xls_capped_trips_output_limit() {
        let g = grid(&["a"], vec![vec![CellValue::string("x".repeat(500))]]);
        let err = export_xls_capped(&g, &XlsExportOptions::default(), 256).unwrap_err();
        assert!(matches!(err, ExportError::OutputLimit { limit: 256 }));
    }
}
