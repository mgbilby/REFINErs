//! Excel `.xlsx` export via [rust_xlsxwriter](https://crates.io/crates/rust_xlsxwriter).
//!
//! The grid is written to a single worksheet. Cell mapping: null → an
//! empty (unwritten) cell; string → a string cell; number → a number
//! cell (non-finite numbers such as NaN or infinity are left blank,
//! since Excel has no NaN/Inf literal); boolean → a boolean cell;
//! date → the ISO-8601 UTC string as a text cell; error → the message
//! as a text cell.
//!
//! Deferred behavior (not implemented here): real Excel date cells with
//! number formatting, per-column widths, styles, multiple sheets, and
//! formula injection protection (values are written as plain cells, so
//! a string starting with `=` stays text, matching OpenRefine's
//! exporter, which also does not evaluate formulas on export).

use refiners_core::{CellValue, Grid};
use rust_xlsxwriter::Workbook;

use crate::error::ExportError;
use crate::selected_rows;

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
/// returned as the raw file bytes.
pub fn export_xlsx(grid: &Grid, opts: &XlsxExportOptions) -> Result<Vec<u8>, ExportError> {
    let rows = selected_rows(grid, opts.rows)?;
    let names = grid.column_model().names();

    let mut workbook = Workbook::new();
    let worksheet = workbook.add_worksheet();
    worksheet.set_name(opts.sheet_name.as_str())?;

    let mut out_row = 0u32;
    if opts.include_header {
        for (col, name) in names.iter().enumerate() {
            worksheet.write_string(out_row, col as u16, name.as_str())?;
        }
        out_row += 1;
    }

    for row in rows {
        for (col, cell) in row.cells().iter().enumerate() {
            // rust_xlsxwriter types: RowNum = u32, ColNum = u16.
            let (r, c) = (out_row, col as u16);
            match cell.value() {
                // Null and non-finite numbers stay unwritten (blank cell).
                CellValue::Null => {}
                CellValue::Number(n) if !n.is_finite() => {}
                CellValue::String(s) => {
                    worksheet.write_string(r, c, s.as_str())?;
                }
                CellValue::Number(n) => {
                    worksheet.write_number(r, c, *n)?;
                }
                CellValue::Boolean(b) => {
                    worksheet.write_boolean(r, c, *b)?;
                }
                CellValue::Date(iso) => {
                    worksheet.write_string(r, c, iso.as_str())?;
                }
                CellValue::Error(msg) => {
                    worksheet.write_string(r, c, msg.as_str())?;
                }
            }
        }
        out_row += 1;
    }

    let bytes = workbook.save_to_buffer()?;
    if bytes.len() > crate::MAX_EXPORT_OUTPUT_BYTES {
        return Err(ExportError::OutputLimit {
            limit: crate::MAX_EXPORT_OUTPUT_BYTES,
        });
    }
    Ok(bytes)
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

    #[test]
    fn output_is_a_zip_container_with_workbook_entries() {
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

    #[test]
    fn cell_values_and_header_appear_in_the_workbook() {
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

    #[test]
    fn null_and_non_finite_cells_are_left_blank_without_erroring() {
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

    #[test]
    fn row_subset_exports_only_given_indices_in_order() {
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
