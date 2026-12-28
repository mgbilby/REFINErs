//! OpenDocument `.ods` export.
//!
//! Fills the parity §1.10 export gap for ODS. Upstream OpenRefine
//! issue #8162 (ODS export) is still planned — there is no master
//! implementation to mirror — so this is a beyond-parity addition that
//! follows the cell-mapping conventions of [`crate::xlsx_exporter`].
//!
//! The package is assembled directly rather than through an ODS writer
//! crate: the `spreadsheet-ods` crate was audited and rejected because
//! its dependency tree does not compile for `wasm32-unknown-unknown`
//! (see the crate docs in [`crate`]), and refiners-export must build for
//! wasm. The container is a stored (uncompressed) zip written with the
//! `zip` crate (default features off — no `time` crate, so the build
//! stays wasm-clean and entry timestamps stay fixed at the DOS epoch,
//! making repeated exports of the same grid byte-identical), plus a
//! hand-generated `content.xml`. Per the ODF spec the `mimetype` part
//! is the first entry and is stored; calamine's ODS reader additionally
//! requires that entry to exist with exactly the spreadsheet mimetype
//! (calamine 0.40 `ods.rs`, `Ods::new`).
//!
//! Cell mapping (verified against calamine 0.40's ODS reader,
//! `get_datatype`/`read_row`, and refiners-core's `xls_cell_value`):
//!
//! | `CellValue` | ODS cell | Re-import result |
//! |---|---|---|
//! | Null | `<table:table-cell/>` | Null (exact) |
//! | Number (finite) | `office:value-type="float" office:value="{n}"` + `text:p` | Number (exact: Rust's shortest Display round-trips through calamine's correctly-rounded float parse) |
//! | Number (NaN/±inf) | empty cell | Null — lossy, same precedent as the xlsx exporter (no NaN/Inf literal) |
//! | Boolean | `office:value-type="boolean" office:boolean-value="true/false"` + `text:p` | Boolean (exact). The value MUST go in `office:boolean-value`: calamine parses an `office:value` attribute as a float regardless of the value type |
//! | String | `office:value-type="string"` + `<text:p>text</text:p>` (element content, no `office:string-value` attribute) | String (exact), except `""` which the importer maps to Null |
//! | Date | `office:value-type="date" office:date-value="{iso}"` + `text:p` | String — lossy: calamine's ODS reader yields `Data::DateTimeIso`, which the importer maps to a plain string (it never yields the serial `Data::DateTime` that would map back to a Date). Real date cells are kept so spreadsheet applications show a date |
//! | Error | string cell with the message | String — lossy, same precedent as the xlsx exporter |
//!
//! Further documented re-import edges (calamine / importer behavior,
//! not writer bugs):
//! - calamine computes the sheet range as the bounding box of
//!   non-empty cells, so data rows after the last non-empty row (e.g.
//!   trailing all-null rows) do not exist on re-import. Interior
//!   all-null rows survive when importing with
//!   `XlsOptions::skip_empty_rows: false`.
//! - Header names are trimmed on re-import and blank ones become
//!   generated `Column {n}` names (the importer's `xls_header_name`).
//! - A `\r` in a string may come back as `\n` (XML end-of-line
//!   handling on the parse side).
//! - Characters that are invalid in XML 1.0 (C0 controls other than
//!   tab/line feed/carriage return, U+FFFE, U+FFFF) are replaced with
//!   U+FFFD on write; emitting them raw would make `content.xml`
//!   unparseable.

use std::io::Write;

use refiners_core::{CellValue, Grid, Row};

use crate::error::ExportError;
use crate::selected_rows;

/// The ODS mimetype part content. Required by the ODF spec to be the
/// first, stored zip entry, and required verbatim by calamine's ODS
/// reader (the first 46 bytes of the `mimetype` entry must equal this
/// string).
const ODS_MIMETYPE: &str = "application/vnd.oasis.opendocument.spreadsheet";

/// Options for [`export_ods`].
#[derive(Clone, Debug)]
pub struct OdsExportOptions<'a> {
    /// Whether to write a header row of column names. Defaults to `true`.
    pub include_header: bool,
    /// Name of the single sheet. Defaults to `"Sheet1"`.
    pub sheet_name: String,
    /// Subset of row indices to export, in the given order.
    /// `None` exports all rows.
    pub rows: Option<&'a [usize]>,
}

impl<'a> Default for OdsExportOptions<'a> {
    fn default() -> Self {
        Self {
            include_header: true,
            sheet_name: "Sheet1".to_string(),
            rows: None,
        }
    }
}

/// Exports the grid (or the given row subset) as an `.ods`
/// spreadsheet, returned as the raw file bytes, bounded by
/// [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn export_ods(grid: &Grid, opts: &OdsExportOptions) -> Result<Vec<u8>, ExportError> {
    let rows = selected_rows(grid, opts.rows)?;
    let content = build_content_xml(grid, &rows, opts)?;
    let manifest = build_manifest_xml();

    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::<u8>::new()));
    // Stored (uncompressed) entries: the ODF spec requires the
    // mimetype part first and stored; storing every entry keeps the
    // output deterministic and matches the fixtures calamine is
    // verified against. The entry order below is the package order.
    let mut total = 0usize;
    for (name, data) in [
        ("mimetype", ODS_MIMETYPE.as_bytes()),
        ("content.xml", content.as_bytes()),
        ("META-INF/manifest.xml", manifest.as_bytes()),
    ] {
        total = total.saturating_add(data.len());
        if total > crate::MAX_EXPORT_OUTPUT_BYTES {
            return Err(ExportError::OutputLimit {
                limit: crate::MAX_EXPORT_OUTPUT_BYTES,
            });
        }
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file(name, options)?;
        writer.write_all(data)?;
    }
    let bytes = writer.finish()?.into_inner();
    if bytes.len() > crate::MAX_EXPORT_OUTPUT_BYTES {
        return Err(ExportError::OutputLimit {
            limit: crate::MAX_EXPORT_OUTPUT_BYTES,
        });
    }
    Ok(bytes)
}

/// Builds the `content.xml` document: one table whose first row is
/// the optional header and whose remaining rows mirror `rows`.
fn build_content_xml(grid: &Grid, rows: &[&Row], opts: &OdsExportOptions) -> Result<String, ExportError> {
    let mut out = String::with_capacity(rows.len().saturating_mul(256).saturating_add(1024).min(crate::MAX_EXPORT_OUTPUT_BYTES));
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" office:version=\"1.2\"><office:body><office:spreadsheet><table:table table:name=\"");
    push_xml_escaped_attr(&mut out, &opts.sheet_name);
    out.push_str("\">");
    if opts.include_header {
        out.push_str("<table:table-row>");
        for name in grid.column_model().names() {
            push_string_cell(&mut out, name);
        }
        out.push_str("</table:table-row>");
    }
    for row in rows {
        out.push_str("<table:table-row>");
        for cell in row.cells() {
            push_cell(&mut out, cell.value());
        }
        out.push_str("</table:table-row>");
        if out.len() > crate::MAX_EXPORT_OUTPUT_BYTES {
            return Err(ExportError::OutputLimit {
                limit: crate::MAX_EXPORT_OUTPUT_BYTES,
            });
        }
    }
    out.push_str("</table:table></office:spreadsheet></office:body></office:document-content>");
    if out.len() > crate::MAX_EXPORT_OUTPUT_BYTES {
        return Err(ExportError::OutputLimit {
            limit: crate::MAX_EXPORT_OUTPUT_BYTES,
        });
    }
    Ok(out)
}

/// Builds the minimal `META-INF/manifest.xml` listing the package
/// parts.
fn build_manifest_xml() -> String {
    let mut out = String::with_capacity(512);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.2\">");
    out.push_str("<manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"");
    out.push_str(ODS_MIMETYPE);
    out.push_str("\"/>");
    out.push_str("<manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/>");
    out.push_str("</manifest:manifest>");
    out
}

/// Appends one table cell for `value`, following the mapping table in
/// the module docs.
fn push_cell(out: &mut String, value: &CellValue) {
    match value {
        // Null and non-finite numbers stay empty cells (blank).
        CellValue::Null => out.push_str("<table:table-cell/>"),
        CellValue::Number(n) if !n.is_finite() => out.push_str("<table:table-cell/>"),
        CellValue::Number(n) => {
            let text = n.to_string();
            out.push_str("<table:table-cell office:value-type=\"float\" office:value=\"");
            out.push_str(&text);
            out.push_str("\"><text:p>");
            out.push_str(&text);
            out.push_str("</text:p></table:table-cell>");
        }
        CellValue::Boolean(b) => {
            let text = if *b { "true" } else { "false" };
            // calamine reads booleans from office:boolean-value; an
            // office:value attribute would be parsed as a float.
            out.push_str("<table:table-cell office:value-type=\"boolean\" office:boolean-value=\"");
            out.push_str(text);
            out.push_str("\"><text:p>");
            out.push_str(text);
            out.push_str("</text:p></table:table-cell>");
        }
        CellValue::String(s) => push_string_cell(out, s),
        CellValue::Date(iso) => {
            out.push_str("<table:table-cell office:value-type=\"date\" office:date-value=\"");
            push_xml_escaped_attr(out, iso);
            out.push_str("\"><text:p>");
            push_xml_escaped_text(out, iso);
            out.push_str("</text:p></table:table-cell>");
        }
        // Error cells degrade to their message as a plain string cell
        // (same lossy edge as the xlsx exporter).
        CellValue::Error(msg) => push_string_cell(out, msg),
    }
}

/// Appends a string cell: `office:value-type="string"` with the text
/// as element content. calamine's content path is taken only when no
/// `office:string-value` attribute is present, so none is emitted.
fn push_string_cell(out: &mut String, text: &str) {
    out.push_str("<table:table-cell office:value-type=\"string\"><text:p>");
    push_xml_escaped_text(out, text);
    out.push_str("</text:p></table:table-cell>");
}

/// Appends `text` with the XML text-content specials escaped and
/// characters that are invalid in XML 1.0 replaced by U+FFFD.
fn push_xml_escaped_text(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if is_invalid_xml_char(c) => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
}

/// Attribute-value variant of [`push_xml_escaped_text`]: additionally
/// escapes double quotes.
fn push_xml_escaped_attr(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if is_invalid_xml_char(c) => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
}

/// Whether `c` cannot appear in an XML 1.0 document: C0 controls
/// other than tab, line feed and carriage return, and the
/// non-characters U+FFFE/U+FFFF. Emitting them raw would make the
/// generated `content.xml` invalid for every XML parser.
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
    use refiners_core::{import_xls, XlsOptions};

    /// Re-imports exported bytes through refiners-core's calamine path.
    /// `skip_empty_rows: false` so all-null rows are kept (calamine
    /// itself still drops trailing all-null rows — pinned below).
    fn round_trip(bytes: &[u8]) -> Grid {
        import_xls(
            bytes,
            &XlsOptions {
                skip_empty_rows: false,
                ..Default::default()
            },
        )
        .expect("exported ODS re-imports")
    }

    #[test]
    fn round_trip_mixed_grid_preserves_values() {
        let g = grid(
            &["name", "age", "flag", "note"],
            vec![
                vec![
                    CellValue::string("Alice"),
                    CellValue::number(30.0),
                    CellValue::boolean(true),
                    CellValue::Null,
                ],
                vec![
                    CellValue::string("Bob & <Co>"),
                    CellValue::number(25.5),
                    CellValue::boolean(false),
                    CellValue::string("x"),
                ],
            ],
        );
        let back = round_trip(&export_ods(&g, &OdsExportOptions::default()).unwrap());
        assert_eq!(back.column_model().names(), g.column_model().names());
        assert_eq!(back.len(), 2);
        for r in 0..2 {
            for c in 0..4 {
                assert_eq!(
                    back.row(r).unwrap().get(c).unwrap().value(),
                    g.row(r).unwrap().get(c).unwrap().value(),
                    "cell ({r}, {c})"
                );
            }
        }
    }

    #[test]
    fn numbers_round_trip_exactly() {
        let g = grid(
            &["n"],
            vec![
                vec![CellValue::number(30.0)],
                vec![CellValue::number(25.5)],
                vec![CellValue::number(12345.6)],
                vec![CellValue::number(-7.25)],
                vec![CellValue::number(0.1)],
            ],
        );
        let back = round_trip(&export_ods(&g, &OdsExportOptions::default()).unwrap());
        for (r, expected) in [30.0, 25.5, 12345.6, -7.25, 0.1].iter().enumerate() {
            assert_eq!(
                back.row(r).unwrap().get(0).unwrap().value(),
                &CellValue::number(*expected),
                "row {r}"
            );
        }
    }

    #[test]
    fn booleans_round_trip_via_boolean_value_attribute() {
        let g = grid(
            &["t", "f"],
            vec![vec![CellValue::boolean(true), CellValue::boolean(false)]],
        );
        let bytes = export_ods(&g, &OdsExportOptions::default()).unwrap();
        let content = String::from_utf8_lossy(&bytes);
        // calamine reads booleans from office:boolean-value; writing
        // office:value instead would be parsed as a float and fail.
        assert!(content.contains("office:boolean-value=\"true\""));
        assert!(content.contains("office:boolean-value=\"false\""));
        let back = round_trip(&bytes);
        assert_eq!(
            back.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::boolean(true)
        );
        assert_eq!(
            back.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::boolean(false)
        );
    }

    #[test]
    fn date_and_error_cells_degrade_to_strings() {
        // Documented lossy edges (same class as the xlsx exporter):
        // calamine's ODS reader yields DateTimeIso, which the importer
        // maps to a plain string; error cells are written as strings.
        let g = grid(
            &["when", "note"],
            vec![vec![
                CellValue::date("2026-12-20T15:48:18Z").unwrap(),
                CellValue::error("boom"),
            ]],
        );
        let back = round_trip(&export_ods(&g, &OdsExportOptions::default()).unwrap());
        assert_eq!(
            back.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("2026-12-20T15:48:18Z")
        );
        assert_eq!(
            back.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("boom")
        );
    }

    #[test]
    fn empty_string_cells_import_as_null() {
        // The importer maps empty strings to null (xls_cell_value).
        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::string(""), CellValue::string("x")]],
        );
        let back = round_trip(&export_ods(&g, &OdsExportOptions::default()).unwrap());
        assert_eq!(back.row(0).unwrap().get(0).unwrap().value(), &CellValue::Null);
        assert_eq!(
            back.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("x")
        );
    }

    #[test]
    fn null_cells_and_interior_blank_rows_round_trip() {
        let g = grid(
            &["a", "b"],
            vec![
                vec![CellValue::string("r0"), CellValue::Null],
                vec![CellValue::Null, CellValue::Null],
                vec![CellValue::string("r2"), CellValue::string("v")],
            ],
        );
        let back = round_trip(&export_ods(&g, &OdsExportOptions::default()).unwrap());
        assert_eq!(back.len(), 3);
        assert_eq!(back.row(0).unwrap().get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(back.row(1).unwrap().get(0).unwrap().value(), &CellValue::Null);
        assert_eq!(back.row(1).unwrap().get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(
            back.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("r2")
        );
    }

    #[test]
    fn trailing_all_null_rows_are_dropped_on_reimport() {
        // Documented lossy edge: calamine's ODS reader computes the
        // sheet range as the bounding box of non-empty cells, so rows
        // after the last non-empty row do not exist on re-import.
        let g = grid(
            &["a"],
            vec![
                vec![CellValue::string("r0")],
                vec![CellValue::Null],
                vec![CellValue::Null],
            ],
        );
        let back = round_trip(&export_ods(&g, &OdsExportOptions::default()).unwrap());
        assert_eq!(back.len(), 1);
        assert_eq!(
            back.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("r0")
        );
    }

    #[test]
    fn non_finite_numbers_are_left_blank() {
        let g = grid(
            &["a", "b", "c"],
            vec![vec![
                CellValue::number(f64::NAN),
                CellValue::number(f64::INFINITY),
                CellValue::string("keep"),
            ]],
        );
        let bytes = export_ods(&g, &OdsExportOptions::default()).unwrap();
        let content = String::from_utf8_lossy(&bytes);
        assert!(!content.contains("NaN"));
        assert!(!content.contains("inf"));
        let back = round_trip(&bytes);
        assert_eq!(back.row(0).unwrap().get(0).unwrap().value(), &CellValue::Null);
        assert_eq!(back.row(0).unwrap().get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(
            back.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("keep")
        );
    }

    #[test]
    fn strings_are_escaped_and_invalid_xml_chars_replaced() {
        let g = grid(
            &["col"],
            vec![vec![CellValue::string("a & <b> \"c\" \u{1} end")]],
        );
        let bytes = export_ods(&g, &OdsExportOptions::default()).unwrap();
        // Search the extracted content.xml, not the raw zip bytes: binary
        // zip headers can legitimately contain 0x01 bytes.
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        let mut content = String::new();
        {
            let mut entry = archive.by_name("content.xml").unwrap();
            std::io::Read::read_to_string(&mut entry, &mut content).unwrap();
        }
        // Escaped in the XML source (quotes stay raw in text content).
        assert!(content.contains("a &amp; &lt;b&gt; \"c\""));
        // The C0 control char is invalid in XML 1.0, so it is replaced
        // by U+FFFD rather than emitted raw.
        assert!(!content.contains('\u{1}'));
        assert!(content.contains('\u{FFFD}'));
        // Round-trip preserves everything except the sanitized char.
        let back = round_trip(&bytes);
        assert_eq!(
            back.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("a & <b> \"c\" \u{FFFD} end")
        );
    }

    #[test]
    fn mimetype_is_the_first_stored_entry() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let bytes = export_ods(&g, &OdsExportOptions::default()).unwrap();
        // Local file header signature.
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        // Compression method (offset 8, u16 LE) must be 0 (stored).
        assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 0);
        // File name length (offset 26), extra length (offset 28) and
        // name (offset 30) of the first local header.
        let name_len = u16::from_le_bytes([bytes[26], bytes[27]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[28], bytes[29]]) as usize;
        assert_eq!(&bytes[30..30 + name_len], b"mimetype");
        // The mimetype content follows the name and any extra field.
        let data_start = 30 + name_len + extra_len;
        assert_eq!(
            &bytes[data_start..data_start + ODS_MIMETYPE.len()],
            ODS_MIMETYPE.as_bytes()
        );
    }

    #[test]
    fn repeated_exports_are_byte_identical() {
        // Pins the deterministic-output property: without zip's `time`
        // feature the entry timestamps stay fixed at the DOS epoch.
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let opts = OdsExportOptions::default();
        assert_eq!(
            export_ods(&g, &opts).unwrap(),
            export_ods(&g, &opts).unwrap()
        );
    }

    #[test]
    fn empty_grid_exports_header_only() {
        let g = grid(&["ha", "hb"], vec![]);
        let back = round_trip(&export_ods(&g, &OdsExportOptions::default()).unwrap());
        assert_eq!(back.column_model().names(), g.column_model().names());
        assert_eq!(back.len(), 0);
    }

    #[test]
    fn row_subset_exports_only_given_indices_in_order() {
        let g = grid(
            &["a"],
            vec![
                vec![CellValue::string("row_sentinel_0")],
                vec![CellValue::string("row_sentinel_1")],
            ],
        );
        let opts = OdsExportOptions {
            rows: Some(&[1]),
            ..Default::default()
        };
        let back = round_trip(&export_ods(&g, &opts).unwrap());
        assert_eq!(back.len(), 1);
        assert_eq!(
            back.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("row_sentinel_1")
        );
    }

    #[test]
    fn header_can_be_disabled() {
        let g = grid(
            &["hdr_sentinel"],
            vec![vec![CellValue::string("body_sentinel")]],
        );
        let opts = OdsExportOptions {
            include_header: false,
            ..Default::default()
        };
        let bytes = export_ods(&g, &opts).unwrap();
        let content = String::from_utf8_lossy(&bytes);
        assert!(!content.contains("hdr_sentinel"));
        assert!(content.contains("body_sentinel"));
        // Re-import without a header row: columns get generated names.
        let back = import_xls(
            &bytes,
            &XlsOptions {
                header_rows: 0,
                skip_empty_rows: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(back.column_model().names(), &["Column 1".to_string()]);
        assert_eq!(back.len(), 1);
    }

    #[test]
    fn sheet_name_option_names_the_table() {
        let g = grid(&["a"], vec![]);
        let opts = OdsExportOptions {
            sheet_name: "My Data".to_string(),
            ..Default::default()
        };
        let bytes = export_ods(&g, &opts).unwrap();
        let content = String::from_utf8_lossy(&bytes);
        assert!(content.contains("table:name=\"My Data\""));
        // The re-import sees the sheet under that name.
        let back = import_xls(
            &bytes,
            &XlsOptions {
                sheet_name: Some("My Data".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(back.column_model().names(), &["a".to_string()]);
    }

    #[test]
    fn out_of_bounds_row_index_is_an_error() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let opts = OdsExportOptions {
            rows: Some(&[1]),
            ..Default::default()
        };
        assert!(matches!(
            export_ods(&g, &opts),
            Err(ExportError::Core(
                refiners_core::RefineError::RowIndexOutOfBounds { index: 1, len: 1 }
            ))
        ));
    }
}
