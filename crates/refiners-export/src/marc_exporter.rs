//! MARC export: ISO 2709, UNIMARC and Aleph sequential, via the `marcrs`
//! crate (0.1.1, pure Rust, MIT — the same crate the MARC importer reads
//! with, so import and export share one record model).
//!
//! # Grid → record reconstruction
//!
//! The MARC importer flattens one record into one grid row: one column per
//! control-field tag (`001`, `008`, … — tags ordering before `010`) and one
//! column per data-field tag-and-subfield pair (`245$a`, `650$a`, …), with
//! repeated values joined by the importer's `join_separator`. These
//! exporters invert that mapping:
//!
//! - a column named with exactly three digits ordering before `010` is a
//!   control field (the same tag rule `marcrs`'s own `Field::is_control`
//!   applies);
//! - a column named `NNN$x` — three digits, `$`, one character — whose tag
//!   orders at or after `010` is a data-field subfield;
//! - consecutive data columns sharing a tag are gathered into one field,
//!   subfields in column order; the same tag appearing again after any
//!   other column becomes a repeated field;
//! - every other column name is skipped.
//!
//! # Documented lossy edges (grid flattening vs record hierarchy)
//!
//! - The leader and the two indicators are not projected by the importer,
//!   so every exported record gets [`marcrs::record::DEFAULT_LEADER`] and
//!   blank indicators; the ISO 2709 writer recomputes the leader's length,
//!   encoding and base-address positions from the bytes actually written.
//! - Repeated fields and subfields arrive joined into one cell. By default
//!   the joined text is written back as a single value, which reproduces
//!   the same grid on re-import but not the original record hierarchy;
//!   [`MarcExportOptions::repeat_separator`] splits the text back into
//!   repeated subfields when the separator is known not to occur inside
//!   the data itself (the original hierarchy is unrecoverable in general:
//!   a repeated field and a repeated subfield flatten identically).
//! - Null cells produce no field or subfield; every other cell renders
//!   with [`CellValue`]'s `Display` (error cells become their message, as
//!   in the CSV exporter).
//! - [`export_marc_alephseq`] fails unless each row's `001` cell carries
//!   one to nine digits (the format's nine-column record number).
//! - UNIMARC is always written UTF-8 with NFC normalization — the format
//!   declares its character set in `100$a`, which the writer rewrites — so
//!   [`MarcExportOptions::encoding`] applies only to
//!   [`export_marc_iso2709`], and `MarcEncoding::Marc8` is refused for
//!   UNIMARC, mirroring the marcrs writer's own refusal.

use std::fmt::Write as _;

use refiners_core::importer::MarcEncoding;
use refiners_core::{Cell, CellValue, Grid};

use crate::error::ExportError;
use crate::selected_rows;

/// Options for the MARC exporters.
#[derive(Clone, Debug)]
pub struct MarcExportOptions<'a> {
    /// ISO 2709 output encoding for [`export_marc_iso2709`], mapped to
    /// `marcrs::Encoding` exactly as the importer maps its input option.
    /// Default `Auto` (follows the synthesized leader, which declares
    /// UTF-8). Ignored by [`export_marc_unimarc`] (always UTF-8) and
    /// [`export_marc_alephseq`] (text output); `MarcEncoding::Marc8` is
    /// refused for UNIMARC.
    pub encoding: MarcEncoding,
    /// Separator that splits a data cell's text back into repeated
    /// subfields of the same code (see the module docs). `None` (the
    /// default) writes the cell text as a single value; `Some("")` is
    /// treated as `None`. Applies to data columns only.
    pub repeat_separator: Option<&'a str>,
    /// Subset of row indices to export, in the given order.
    /// `None` exports all rows.
    pub rows: Option<&'a [usize]>,
}

impl<'a> Default for MarcExportOptions<'a> {
    fn default() -> Self {
        Self {
            encoding: MarcEncoding::Auto,
            repeat_separator: None,
            rows: None,
        }
    }
}

/// How one grid column maps into a reconstructed record.
enum ColumnKind {
    /// Control field with this three-digit tag (ordering before `010`).
    Control(String),
    /// Data-field subfield: tag and subfield code.
    Data(String, char),
    /// Not a MARC column name; skipped on export.
    Skip,
}

/// Classifies a column name the way the importer produces them. The
/// byte-level checks are boundary-safe: the tag slice is only taken when
/// the first three bytes are ASCII digits, and at five bytes the fifth
/// byte is a complete one-byte character (a multi-byte character would
/// need more bytes), so it is ASCII.
fn classify_column(name: &str) -> ColumnKind {
    let bytes = name.as_bytes();
    if bytes.len() >= 3 && bytes[..3].iter().all(|b| b.is_ascii_digit()) {
        let tag = &name[..3];
        if bytes.len() == 3 {
            return if tag < "010" {
                ColumnKind::Control(tag.to_string())
            } else {
                ColumnKind::Skip
            };
        }
        if bytes.len() == 5 && bytes[3] == b'$' && tag >= "010" {
            return ColumnKind::Data(tag.to_string(), bytes[4] as char);
        }
    }
    ColumnKind::Skip
}

/// Borrows a cell's rendered text without allocating for `String`,
/// `Date`, `Error`, or `Boolean`; numbers format into `num_buf`.
/// Null cells yield `None`.
fn cell_str<'a>(cell: &'a Cell, num_buf: &'a mut String) -> Option<&'a str> {
    match cell.value() {
        CellValue::Null => None,
        CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => Some(s.as_str()),
        CellValue::Boolean(b) => Some(if *b { "true" } else { "false" }),
        CellValue::Number(n) => {
            num_buf.clear();
            let _ = write!(num_buf, "{n}");
            Some(num_buf.as_str())
        }
    }
}

/// Rebuilds one `marcrs::Record` per selected row (see the module docs).
fn grid_to_records(
    grid: &Grid,
    opts: &MarcExportOptions,
) -> Result<Vec<marcrs::Record>, ExportError> {
    let kinds: Vec<ColumnKind> = grid
        .column_model()
        .names()
        .iter()
        .map(|name| classify_column(name))
        .collect();
    let rows = selected_rows(grid, opts.rows)?;
    let mut records = Vec::with_capacity(rows.len());
    let mut num_buf = String::with_capacity(32);
    for row in rows {
        let mut record = marcrs::Record::new(marcrs::record::DEFAULT_LEADER);
        // Index of the currently open data field in `record.fields`, and
        // the tag of the immediately preceding data column. A control or
        // skipped column closes the run, so non-contiguous same-tag
        // columns become repeated fields (module docs).
        let mut open: Option<usize> = None;
        let mut prev_tag: Option<&str> = None;
        for (idx, kind) in kinds.iter().enumerate() {
            let Some(cell) = row.cells().get(idx) else {
                continue;
            };
            match kind {
                ColumnKind::Skip => {
                    open = None;
                    prev_tag = None;
                }
                ColumnKind::Control(tag) => {
                    open = None;
                    prev_tag = None;
                    if let Some(text) = cell_str(cell, &mut num_buf) {
                        record
                            .fields
                            .push(marcrs::Field::control(tag.as_str(), text));
                    }
                }
                ColumnKind::Data(tag, code) => {
                    let continues = prev_tag == Some(tag.as_str())
                        && open.is_some_and(|i| record.fields[i].tag == *tag);
                    prev_tag = Some(tag.as_str());
                    let Some(text) = cell_str(cell, &mut num_buf) else {
                        continue;
                    };
                    if !continues {
                        record
                            .fields
                            .push(marcrs::Field::data(tag.as_str(), ' ', ' '));
                        open = Some(record.fields.len() - 1);
                    }
                    let field = &mut record.fields[open.expect("open is set above")];
                    match opts.repeat_separator {
                        Some(sep) if !sep.is_empty() => {
                            for piece in text.split(sep) {
                                field.subfields.push(marcrs::Subfield::new(*code, piece));
                            }
                        }
                        _ => {
                            field.subfields.push(marcrs::Subfield::new(*code, text));
                        }
                    }
                }
            }
        }
        records.push(record);
    }
    Ok(records)
}

/// Exports the grid (or the row subset) as ISO 2709 bytes, one record per
/// row, via `marcrs::write_record` (`iso2709::write_record`). Field and
/// record sizes that exceed the format's directory limits surface as
/// [`ExportError::Marc`].
pub fn export_marc_iso2709(
    grid: &Grid,
    opts: &MarcExportOptions,
) -> Result<Vec<u8>, ExportError> {
    let records = grid_to_records(grid, opts)?;
    let encoding = match opts.encoding {
        MarcEncoding::Auto => marcrs::Encoding::Auto,
        MarcEncoding::Marc8 => marcrs::Encoding::Marc8,
        MarcEncoding::Utf8 => marcrs::Encoding::Utf8,
    };
    crate::capped::collect_capped(|out| {
        for record in &records {
            let bytes = marcrs::write_record(record, encoding)?;
            std::io::Write::write_all(out, &bytes)?;
        }
        Ok(())
    })
}

/// Exports the grid (or the row subset) as UNIMARC ISO 2709 bytes via
/// `marcrs::unimarc::write_record` (new in marcrs 0.1.1), streamed
/// through `CappedWriter` so the export aborts as soon as
/// [`crate::MAX_EXPORT_OUTPUT_BYTES`] would be exceeded. Always UTF-8
/// with NFC normalization: the writer rewrites the leader (position 09
/// blank, `22` indicators, `4500` entry map) and declares the character
/// set in `100$a` when present. `MarcEncoding::Marc8` is refused with
/// [`ExportError::Options`], mirroring the marcrs writer's own refusal.
pub fn export_marc_unimarc(
    grid: &Grid,
    opts: &MarcExportOptions,
) -> Result<Vec<u8>, ExportError> {
    if opts.encoding == MarcEncoding::Marc8 {
        return Err(ExportError::Options(
            "UNIMARC export writes UTF-8; MARC-8 is not a UNIMARC encoding".to_string(),
        ));
    }
    let records = grid_to_records(grid, opts)?;
    crate::capped::collect_capped(|out| {
        for record in &records {
            let bytes = marcrs::unimarc::write_record(record)?;
            std::io::Write::write_all(out, &bytes)?;
        }
        Ok(())
    })
}

/// Exports the grid (or the row subset) as Aleph sequential text via
/// `marcrs::alephseq::write_record` (new in marcrs 0.1.1), streamed
/// through `CappedWriter` so the export aborts as soon as
/// [`crate::MAX_EXPORT_OUTPUT_BYTES`] would be exceeded. Each record
/// needs a `001` control field whose digits — one to nine of them,
/// non-digits ignored — form the nine-column record number; a row
/// without one fails the whole export with [`ExportError::Marc`].
pub fn export_marc_alephseq(
    grid: &Grid,
    opts: &MarcExportOptions,
) -> Result<String, ExportError> {
    let records = grid_to_records(grid, opts)?;
    let bytes = crate::capped::collect_capped(|out| {
        for record in &records {
            let text = marcrs::alephseq::write_record(record)?;
            std::io::Write::write_all(out, text.as_bytes())?;
        }
        Ok(())
    })?;
    Ok(String::from_utf8(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::importer::{import_marc, MarcOptions};

    /// Builds a MARC record with the crate's own model, the same pattern
    /// as the importer's tests.
    fn record(fields: Vec<marcrs::Field>) -> marcrs::Record {
        let mut record = marcrs::Record::new(marcrs::record::DEFAULT_LEADER);
        for field in fields {
            record.fields.push(field);
        }
        record
    }

    fn iso_bytes(records: &[marcrs::Record]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for record in records {
            bytes.extend(marcrs::write_record(record, marcrs::Encoding::Utf8).unwrap());
        }
        bytes
    }

    fn read_iso(bytes: &[u8]) -> Vec<marcrs::Record> {
        marcrs::read_records(bytes, marcrs::Encoding::Utf8)
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    #[test]
    fn iso2709_round_trip_preserves_the_grid() {
        // The second record repeats the 650 field, which the importer
        // joins into one cell; the grid must survive the round trip even
        // though the record hierarchy does not (documented lossy edge).
        let records = vec![
            record(vec![
                marcrs::Field::control("001", "000000001"),
                marcrs::Field::data("245", ' ', ' ')
                    .with('a', "A title")
                    .with('b', "subtitle"),
                marcrs::Field::data("650", ' ', ' ').with('a', "Topic"),
            ]),
            record(vec![
                marcrs::Field::control("001", "000000002"),
                marcrs::Field::data("245", ' ', ' ').with('a', "Another title"),
                marcrs::Field::data("650", ' ', ' ').with('a', "First"),
                marcrs::Field::data("650", ' ', ' ').with('a', "Second"),
            ]),
        ];
        let bytes = iso_bytes(&records);
        let grid1 = import_marc(&bytes, &MarcOptions::default()).unwrap();
        // The joined repeat is visible in the grid (column order:
        // 001, 245$a, 245$b, 650$a — first-seen across records).
        assert_eq!(
            grid1.row(1).unwrap().get(3).unwrap().value(),
            &CellValue::string("First; Second")
        );
        let exported = export_marc_iso2709(&grid1, &MarcExportOptions::default()).unwrap();
        let grid2 = import_marc(&exported, &MarcOptions::default()).unwrap();
        assert_eq!(grid1, grid2);
    }

    // iso2709 round trip preserves flat records
    #[test]
    fn iso2709_rt_preserves_flat_records() {
        // Records built to survive flattening: default leader, blank
        // indicators, single values, fields in first-seen column order.
        // Both byte streams go through the same writer logic, so the
        // re-parsed records — leaders included — must be identical.
        let records = vec![
            record(vec![
                marcrs::Field::control("001", "000000001"),
                marcrs::Field::data("245", ' ', ' ').with('a', "A title"),
            ]),
            record(vec![
                marcrs::Field::control("001", "000000002"),
                marcrs::Field::data("245", ' ', ' ').with('a', "Another"),
                marcrs::Field::data("650", ' ', ' ').with('a', "Topic"),
            ]),
        ];
        let bytes = iso_bytes(&records);
        let before = read_iso(&bytes);
        let grid = import_marc(&bytes, &MarcOptions::default()).unwrap();
        let exported = export_marc_iso2709(&grid, &MarcExportOptions::default()).unwrap();
        let after = read_iso(&exported);
        assert_eq!(before, after);
    }

    // unimarc round trip preserves fields and rewrites the leader
    #[test]
    fn unimarc_rt_keep_fields_rewrites_leader() {
        let records = vec![record(vec![
            marcrs::Field::control("001", "000000001"),
            marcrs::Field::data("245", ' ', ' ').with('a', "A title"),
        ])];
        let bytes = iso_bytes(&records);
        let before = read_iso(&bytes);
        let grid = import_marc(&bytes, &MarcOptions::default()).unwrap();
        let exported = export_marc_unimarc(&grid, &MarcExportOptions::default()).unwrap();
        let after: Vec<marcrs::Record> = marcrs::unimarc::read_records(&exported)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(after.len(), 1);
        // The UNIMARC writer rewrites the leader (09 blank, 22
        // indicators, 4500 entry map) — pinning that this really went
        // through the UNIMARC writer…
        assert_eq!(after[0].leader_pos(9), Some(' '));
        assert_eq!(&after[0].leader[10..12], "22");
        assert_eq!(&after[0].leader[20..24], "4500");
        // …while the fields survive untouched (no 100$a to declare).
        assert_eq!(after[0].fields, before[0].fields);
        assert_eq!(after[0].subfield("245", 'a'), Some("A title"));
    }

    #[test]
    fn unimarc_refuses_marc8() {
        let g = grid(
            &["001", "245$a"],
            vec![vec![CellValue::string("000000001"), CellValue::string("t")]],
        );
        let opts = MarcExportOptions {
            encoding: MarcEncoding::Marc8,
            ..Default::default()
        };
        assert!(matches!(
            export_marc_unimarc(&g, &opts),
            Err(ExportError::Options(_))
        ));
    }

    #[test]
    fn alephseq_round_trip_preserves_fields() {
        let records = vec![
            record(vec![
                marcrs::Field::control("001", "000000001"),
                marcrs::Field::data("245", ' ', ' ').with('a', "A title"),
            ]),
            record(vec![
                marcrs::Field::control("001", "000000002"),
                marcrs::Field::data("245", ' ', ' ').with('a', "Another"),
            ]),
        ];
        let bytes = iso_bytes(&records);
        let before = read_iso(&bytes);
        let grid = import_marc(&bytes, &MarcOptions::default()).unwrap();
        let text = export_marc_alephseq(&grid, &MarcExportOptions::default()).unwrap();
        let after = marcrs::alephseq::parse(&text).unwrap();
        assert_eq!(after.len(), 2);
        // Leaders differ (the ISO writer recomputes positions; Aleph
        // sequential carries the synthesized leader verbatim), but the
        // fields — indicators included — must survive.
        for (a, b) in after.iter().zip(before.iter()) {
            assert_eq!(a.fields, b.fields);
        }
        assert_eq!(after[0].control_number(), Some("000000001"));
        assert_eq!(after[0].leader, marcrs::record::DEFAULT_LEADER);
    }

    #[test]
    fn alephseq_requires_a_short_numeric_001() {
        // No 001 column at all.
        let g = grid(&["245$a"], vec![vec![CellValue::string("t")]]);
        assert!(matches!(
            export_marc_alephseq(&g, &MarcExportOptions::default()),
            Err(ExportError::Marc(_))
        ));
        // 001 without any digits.
        let g = grid(&["001"], vec![vec![CellValue::string("ocm")]]);
        assert!(matches!(
            export_marc_alephseq(&g, &MarcExportOptions::default()),
            Err(ExportError::Marc(_))
        ));
        // More than nine digits.
        let g = grid(&["001"], vec![vec![CellValue::string("1234567890")]]);
        assert!(matches!(
            export_marc_alephseq(&g, &MarcExportOptions::default()),
            Err(ExportError::Marc(_))
        ));
        // Digits embedded in a longer string are used (marcrs filters
        // them) and zero-padded to nine columns.
        let g = grid(
            &["001", "245$a"],
            vec![vec![CellValue::string("ocm00000001"), CellValue::string("t")]],
        );
        let text = export_marc_alephseq(&g, &MarcExportOptions::default()).unwrap();
        assert!(text.starts_with("000000001 "));
    }

    // column classification mirrors the importer
    #[test]
    fn col_classification_mirrors_the_imp() {
        assert!(matches!(classify_column("001"), ColumnKind::Control(_)));
        assert!(matches!(classify_column("009"), ColumnKind::Control(_)));
        // Three digits at or after 010 with no subfield: the importer
        // never produces these.
        assert!(matches!(classify_column("010"), ColumnKind::Skip));
        assert!(matches!(classify_column("245"), ColumnKind::Skip));
        match classify_column("245$a") {
            ColumnKind::Data(tag, code) => {
                assert_eq!(tag, "245");
                assert_eq!(code, 'a');
            }
            _ => panic!("245$a must classify as a data column"),
        }
        match classify_column("650$9") {
            ColumnKind::Data(tag, code) => {
                assert_eq!(tag, "650");
                assert_eq!(code, '9');
            }
            _ => panic!("650$9 must classify as a data column"),
        }
        // A control tag carrying a subfield code is not an importer shape.
        assert!(matches!(classify_column("005$a"), ColumnKind::Skip));
        assert!(matches!(classify_column("abc"), ColumnKind::Skip));
        assert!(matches!(classify_column("1234"), ColumnKind::Skip));
        assert!(matches!(classify_column("24$a"), ColumnKind::Skip));
        assert!(matches!(classify_column("245$ab"), ColumnKind::Skip));
        assert!(matches!(classify_column("245$"), ColumnKind::Skip));
        assert!(matches!(classify_column(""), ColumnKind::Skip));
    }

    // reconstruction skips nulls and non marc columns
    #[test]
    fn reconstruction_skips_nulls_non_marc_cols() {
        let g = grid(
            &["001", "junk", "245$a", "245$b", "650$a"],
            vec![vec![
                CellValue::string("000000001"),
                CellValue::string("dropped"),
                CellValue::Null,
                CellValue::string("subtitle"),
                CellValue::Null,
            ]],
        );
        let records = grid_to_records(&g, &MarcExportOptions::default()).unwrap();
        assert_eq!(records.len(), 1);
        let r = &records[0];
        // 001 control + one 245 field; the null 245$a and 650$a cells
        // produce no subfield and no empty field.
        assert_eq!(r.fields.len(), 2);
        assert_eq!(r.control_number(), Some("000000001"));
        let f245 = &r.fields[1];
        assert_eq!(f245.tag, "245");
        assert_eq!(f245.subfields.len(), 1);
        assert_eq!(f245.subfield('b'), Some("subtitle"));
        assert_eq!(f245.subfield('a'), None);
        // Indicators are synthesized blank (not projected by the importer).
        assert_eq!(f245.ind1, ' ');
        assert_eq!(f245.ind2, ' ');
        assert_eq!(r.leader, marcrs::record::DEFAULT_LEADER);
    }

    // repeat separator splits joined values back into subfields
    #[test]
    fn repeat_sep_splits_joined_vals_back() {
        let g = grid(
            &["001", "650$a"],
            vec![vec![
                CellValue::string("000000001"),
                CellValue::string("First; Second"),
            ]],
        );
        // Default: the joined text is one value (grid-faithful).
        let records = grid_to_records(&g, &MarcExportOptions::default()).unwrap();
        assert_eq!(records[0].fields[1].subfield_values('a').count(), 1);
        assert_eq!(
            records[0].fields[1].subfield('a'),
            Some("First; Second")
        );
        // With the separator: two repeated subfields of the same code.
        let opts = MarcExportOptions {
            repeat_separator: Some("; "),
            ..Default::default()
        };
        let records = grid_to_records(&g, &opts).unwrap();
        let values: Vec<&str> = records[0].fields[1].subfield_values('a').collect();
        assert_eq!(values, vec!["First", "Second"]);
        // An empty separator is treated as none.
        let opts = MarcExportOptions {
            repeat_separator: Some(""),
            ..Default::default()
        };
        let records = grid_to_records(&g, &opts).unwrap();
        assert_eq!(records[0].fields[1].subfield_values('a').count(), 1);
    }

    // non contiguous same tag columns become repeated fields
    #[test]
    fn non_contiguous_same_tag_cols_become() {
        let g = grid(
            &["245$a", "001", "245$b"],
            vec![vec![
                CellValue::string("t1"),
                CellValue::string("000000001"),
                CellValue::string("t2"),
            ]],
        );
        let records = grid_to_records(&g, &MarcExportOptions::default()).unwrap();
        let tags: Vec<&str> = records[0]
            .fields
            .iter()
            .map(|f| f.tag.as_str())
            .collect();
        assert_eq!(tags, vec!["245", "001", "245"]);
    }

    // row subset selects rows and rejects bad indices
    #[test]
    fn row_subset_selects_rows_and_rej_bad_idxs() {
        let g = grid(
            &["001"],
            vec![
                vec![CellValue::string("000000001")],
                vec![CellValue::string("000000002")],
                vec![CellValue::string("000000003")],
            ],
        );
        let indices = [2usize, 0];
        let opts = MarcExportOptions {
            rows: Some(&indices),
            ..Default::default()
        };
        let records = grid_to_records(&g, &opts).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].control_number(), Some("000000003"));
        assert_eq!(records[1].control_number(), Some("000000001"));

        let bad = [9usize];
        let opts = MarcExportOptions {
            rows: Some(&bad),
            ..Default::default()
        };
        assert!(matches!(
            grid_to_records(&g, &opts),
            Err(ExportError::Core(_))
        ));
    }

    #[test]
    fn iso2709_surfaces_marcrs_errors() {
        // A field longer than the ISO 2709 directory allows (9999 bytes).
        let g = grid(
            &["245$a"],
            vec![vec![CellValue::string("x".repeat(10_000))]],
        );
        assert!(matches!(
            export_marc_iso2709(&g, &MarcExportOptions::default()),
            Err(ExportError::Marc(_))
        ));
    }
}
