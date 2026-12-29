//! Column split: divide one column into multiple columns by delimiter.
//!
//! Mirrors OpenRefine's "Edit cells → Split column into several
//! columns" operation (master's `ColumnSplitOperation`). Each cell in
//! the target column is split on a delimiter string; the resulting
//! parts populate new columns inserted immediately after the source
//! column. The source column may be retained or removed.
//!
//! # Behavior
//!
//! - The number of output columns equals the maximum part count across
//!   all rows (capped by `max_columns` if set, default 64, hard clamp
//!   1024). Rows with fewer parts get nulls in the trailing columns.
//! - Non-string cell values (number, boolean, date, null, error) are
//!   stringified before splitting, matching OpenRefine's behavior of
//!   operating on the cell's text representation. Null cells produce
//!   all-null output rows.
//! - When `guess_cell_type` is set, each part is parsed back: strings
//!   that look like numbers become `Number`, ISO-8601 UTC dates become
//!   `Date`, and `"true"`/`"false"` become `Boolean`. Unparseable
//!   strings stay as `String`.
//! - New column names default to `"{source}_1"`, `"{source}_2"`, etc.,
//!   disambiguated via [`unique_column_name`] if they collide. A
//!   caller-supplied `column_name_prefix` overrides the naming scheme.
//! - Row flagged/starred metadata is preserved. Recon and ext data on
//!   the source cell are NOT copied to the split columns (each part is
//!   a fresh `Cell`), matching OpenRefine where splitting discards
//!   reconciliation judgment on the derived cells.
//!
//! # Deviations from OpenRefine
//!
//! - OpenRefine supports regex delimiters and fixed-width splitting;
//!   this port supports plain-string delimiters only. Regex and
//!   fixed-width modes can be added as separate params.
//! - OpenRefine's "guess cell type" uses the same type-guessing as the
//!   importer; this port uses a simpler heuristic (f64 parse, ISO-8601
//!   date parse, boolean literals). Edge cases may differ.
//! - OpenRefine operates in records mode with awareness of record
//!   boundaries; this port treats all rows uniformly regardless of
//!   grid mode.

use crate::cell::Cell;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::row::Row;
use crate::transforms::unique_column_name;
use crate::value::CellValue;
use std::fmt::Write;

/// Parameters for [`split_column`].
#[derive(Clone, Debug)]
pub struct SplitColumnParams {
    /// Index of the column to split.
    pub column: usize,
    /// The delimiter string to split on. Must not be empty.
    pub delimiter: String,
    /// Whether to remove the source column after splitting.
    pub remove_original: bool,
    /// Whether to attempt type inference on each split part.
    pub guess_cell_type: bool,
    /// Maximum number of output columns. `None` means the default cap
    /// of 64. Values above 1024 are hard-clamped to 1024. The cap is
    /// enforced during part collection (cumulative in-loop check), so
    /// pathological inputs never materialize unbounded part vectors.
    pub max_columns: Option<usize>,
    /// Optional prefix for the new column names. When `None`, names
    /// are `"{source_name}_1"`, `"{source_name}_2"`, etc.
    pub column_name_prefix: Option<String>,
}

/// Attempts to parse a string as a typed cell value.
///
/// Order of attempts: boolean literals, f64, ISO-8601 UTC date.
/// Returns `CellValue::String` if none match.
fn guess_type(s: &str) -> CellValue {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return CellValue::String(s.to_string());
    }
    // Boolean literals (case-insensitive, matching OpenRefine's importer).
    if trimmed.eq_ignore_ascii_case("true") {
        return CellValue::Boolean(true);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return CellValue::Boolean(false);
    }
    // Numeric parse.
    if let Ok(f) = trimmed.parse::<f64>() {
        return CellValue::Number(f);
    }
    // ISO-8601 UTC date: YYYY-MM-DDTHH:MM:SSZ
    if is_iso8601_utc(trimmed) {
        return CellValue::Date(trimmed.to_string());
    }
    CellValue::String(s.to_string())
}

/// Checks whether a string matches the ISO-8601 UTC format
/// `YYYY-MM-DDTHH:MM:SSZ` used by [`CellValue::Date`].
fn is_iso8601_utc(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 20 {
        return false;
    }
    // YYYY-MM-DDTHH:MM:SSZ
    // 0123456789012345678901
    bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
        && bytes[19] == b'Z'
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
        && bytes[11..13].iter().all(|b| b.is_ascii_digit())
        && bytes[14..16].iter().all(|b| b.is_ascii_digit())
        && bytes[17..19].iter().all(|b| b.is_ascii_digit())
}

/// Splits a column into multiple columns by a delimiter string.
///
/// Returns a new [`Grid`]; the input is not modified. New columns are
/// inserted immediately after the source column. If `remove_original`
/// is set, the source column is removed after the new columns are
/// inserted.
///
/// # Errors
///
/// - [`RefineError::ColumnIndexOutOfBounds`] if `params.column` is out
///   of range.
/// - [`RefineError::Expression`] if `params.delimiter` is empty.
pub fn split_column(
    grid: &Grid,
    params: &SplitColumnParams,
) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();
    if params.column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.column,
            len: width,
        });
    }
    if params.delimiter.is_empty() {
        return Err(RefineError::Expression(
            "split_column: delimiter must not be empty".into(),
        ));
    }

    let source_name = grid.column_model().name(params.column)?;
    let rows = grid.rows();

    // Effective cap: caller-specified or default 64, hard-clamped to 1024.
    // This prevents memory amplification from pathological delimiters
    // (e.g., splitting a 1 MB string on "" would produce 1M parts).
    const DEFAULT_MAX_COLUMNS: usize = 64;
    const HARD_MAX_COLUMNS: usize = 1024;
    let cap = params
        .max_columns
        .unwrap_or(DEFAULT_MAX_COLUMNS)
        .min(HARD_MAX_COLUMNS);

    let delim = params.delimiter.as_str();
    let delim_len = delim.len();
    let mut scratch = String::new();

    // Step 1: count the maximum number of split parts across all rows (capped
    // at `cap`) without allocating any intermediate part vectors or strings.
    let mut max_parts: usize = 0;
    if cap > 0 {
        for row in rows {
            if max_parts >= cap {
                break;
            }
            let cell = row.get(params.column).expect("row width invariant");
            let text: &str = match cell.value() {
                CellValue::Null => continue,
                CellValue::Error(_) => {
                    max_parts = max_parts.max(1);
                    continue;
                }
                CellValue::String(s) => s.as_str(),
                CellValue::Date(d) => d.as_str(),
                other => {
                    scratch.clear();
                    let _ = write!(&mut scratch, "{other}");
                    scratch.as_str()
                }
            };

            let mut count = 1usize;
            let mut remainder = text;
            while count < cap {
                match remainder.find(delim) {
                    Some(pos) => {
                        count += 1;
                        remainder = &remainder[pos + delim_len..];
                    }
                    None => break,
                }
            }
            max_parts = max_parts.max(count);
        }
    }

    // Cap at the effective maximum.
    let out_count = max_parts.min(cap);

    if out_count == 0 {
        // Nothing to split — all cells were null (or cap was 0). Return the
        // grid as-is (or with the source column removed if requested).
        if params.remove_original {
            let mut result = grid.clone();
            result.remove_column(params.column)?;
            return Ok(result);
        }
        return Ok(grid.clone());
    }

    // Step 2: compute the output column model (preserving key_column_index).
    let mut out_cm = grid.column_model().clone();
    for i in 0..out_count {
        let base = match &params.column_name_prefix {
            Some(prefix) => format!("{}{}", prefix, i + 1),
            None => format!("{}_{}", source_name, i + 1),
        };
        let name = unique_column_name(&base, out_cm.names());
        out_cm.insert_column(params.column + 1 + i, &name)?;
    }
    if params.remove_original {
        out_cm.remove_column(params.column)?;
    }

    // Step 3: build output rows directly into pre-sized cell buffers in a
    // single pass (avoids O(out_count^2 * rows) repeated insert_column_cells).
    let keep_original = usize::from(!params.remove_original);
    let new_width = width + out_count - usize::from(params.remove_original);
    let prefix_end = params.column + keep_original;
    let mut out_rows: Vec<Row> = Vec::with_capacity(rows.len());

    for row in rows {
        let src_cells = row.cells();
        let mut new_cells: Vec<Cell> = Vec::with_capacity(new_width);

        // Columns before the source column (and the source column itself if kept).
        new_cells.extend(src_cells[..prefix_end].iter().cloned());

        // Split parts written directly into destination slots.
        let mut written = 0usize;
        match src_cells[params.column].value() {
            CellValue::Null => {}
            CellValue::Error(e) => {
                // Error cells produce a single part containing the error
                // message, so the error remains visible after splitting.
                let val = if params.guess_cell_type {
                    guess_type(e)
                } else {
                    CellValue::String(e.clone())
                };
                new_cells.push(Cell::new(val));
                written = 1;
            }
            other => {
                let text: &str = match other {
                    CellValue::String(s) => s.as_str(),
                    CellValue::Date(d) => d.as_str(),
                    _ => {
                        scratch.clear();
                        let _ = write!(&mut scratch, "{other}");
                        scratch.as_str()
                    }
                };
                let mut remainder = text;
                while written < out_count {
                    let (part, next) = match remainder.find(delim) {
                        Some(pos) => (&remainder[..pos], Some(&remainder[pos + delim_len..])),
                        None => (remainder, None),
                    };
                    let val = if params.guess_cell_type {
                        guess_type(part)
                    } else {
                        CellValue::String(part.to_string())
                    };
                    new_cells.push(Cell::new(val));
                    written += 1;
                    match next {
                        Some(rest) => remainder = rest,
                        None => break,
                    }
                }
            }
        }
        // Pad remaining split slots with null cells.
        for _ in written..out_count {
            new_cells.push(Cell::null());
        }

        // Columns after the source column.
        new_cells.extend(src_cells[params.column + 1..].iter().cloned());

        let mut new_row = Row::new(new_cells);
        new_row.set_flagged(row.flagged());
        new_row.set_starred(row.starred());
        out_rows.push(new_row);
    }

    let mut result = Grid::with_rows(out_cm, out_rows)?;
    result.set_mode(grid.mode());
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;
    use crate::value::CellValue;

    fn make_grid(names: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap();
        let grid_rows: Vec<Row> = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, grid_rows).unwrap()
    }

    fn default_params(column: usize, delimiter: &str) -> SplitColumnParams {
        SplitColumnParams {
            column,
            delimiter: delimiter.to_string(),
            remove_original: false,
            guess_cell_type: false,
            max_columns: None,
            column_name_prefix: None,
        }
    }

    #[test]
    fn split_simple_csv_column() {
        let grid = make_grid(
            &["name", "tags"],
            vec![
                vec![CellValue::string("alice"), CellValue::string("a,b,c")],
                vec![CellValue::string("bob"), CellValue::string("x,y")],
            ],
        );
        let result = split_column(&grid, &default_params(1, ",")).unwrap();
        assert_eq!(result.column_model().len(), 5); // name, tags, tags_1, tags_2, tags_3
        assert_eq!(result.column_model().name(2).unwrap(), "tags_1");
        assert_eq!(result.column_model().name(3).unwrap(), "tags_2");
        assert_eq!(result.column_model().name(4).unwrap(), "tags_3");
        // Row 0: a, b, c
        assert_eq!(result.row(0).unwrap().get(2).unwrap().value(), &CellValue::string("a"));
        assert_eq!(result.row(0).unwrap().get(3).unwrap().value(), &CellValue::string("b"));
        assert_eq!(result.row(0).unwrap().get(4).unwrap().value(), &CellValue::string("c"));
        // Row 1: x, y, null (only 2 parts)
        assert_eq!(result.row(1).unwrap().get(2).unwrap().value(), &CellValue::string("x"));
        assert_eq!(result.row(1).unwrap().get(3).unwrap().value(), &CellValue::string("y"));
        assert_eq!(result.row(1).unwrap().get(4).unwrap().value(), &CellValue::Null);
    }

    #[test]
    fn split_with_remove_original() {
        let grid = make_grid(
            &["name", "tags"],
            vec![vec![CellValue::string("alice"), CellValue::string("a,b")]],
        );
        let mut params = default_params(1, ",");
        params.remove_original = true;
        let result = split_column(&grid, &params).unwrap();
        assert_eq!(result.column_model().len(), 3); // name, tags_1, tags_2
        assert_eq!(result.column_model().name(0).unwrap(), "name");
        assert_eq!(result.column_model().name(1).unwrap(), "tags_1");
        assert_eq!(result.column_model().name(2).unwrap(), "tags_2");
    }

    #[test]
    fn split_with_guess_cell_type() {
        let grid = make_grid(
            &["data"],
            vec![vec![CellValue::string("42,true,2024-01-15T00:00:00Z,hello")]],
        );
        let mut params = default_params(0, ",");
        params.guess_cell_type = true;
        let result = split_column(&grid, &params).unwrap();
        assert_eq!(result.row(0).unwrap().get(1).unwrap().value(), &CellValue::Number(42.0));
        assert_eq!(result.row(0).unwrap().get(2).unwrap().value(), &CellValue::Boolean(true));
        assert_eq!(
            result.row(0).unwrap().get(3).unwrap().value(),
            &CellValue::Date("2024-01-15T00:00:00Z".into())
        );
        assert_eq!(result.row(0).unwrap().get(4).unwrap().value(), &CellValue::string("hello"));
    }

    #[test]
    fn split_null_cells_produce_nulls() {
        let grid = make_grid(
            &["data"],
            vec![
                vec![CellValue::Null],
                vec![CellValue::string("a,b")],
            ],
        );
        let result = split_column(&grid, &default_params(0, ",")).unwrap();
        // Row 0 (null): all output cells null
        assert_eq!(result.row(0).unwrap().get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(result.row(0).unwrap().get(2).unwrap().value(), &CellValue::Null);
        // Row 1: a, b
        assert_eq!(result.row(1).unwrap().get(1).unwrap().value(), &CellValue::string("a"));
        assert_eq!(result.row(1).unwrap().get(2).unwrap().value(), &CellValue::string("b"));
    }

    #[test]
    fn split_non_string_values_stringified() {
        let grid = make_grid(
            &["data"],
            vec![vec![CellValue::Number(42.0)]],
        );
        let result = split_column(&grid, &default_params(0, ",")).unwrap();
        // Number 42.0 stringifies to "42" (or "42.0" depending on Display impl)
        // Either way, it should produce exactly 1 part (no delimiter present)
        assert_eq!(result.column_model().len(), 2); // data, data_1
    }

    #[test]
    fn split_with_max_columns_cap() {
        let grid = make_grid(
            &["data"],
            vec![vec![CellValue::string("a,b,c,d,e")]],
        );
        let mut params = default_params(0, ",");
        params.max_columns = Some(3);
        let result = split_column(&grid, &params).unwrap();
        assert_eq!(result.column_model().len(), 4); // data, data_1, data_2, data_3
        assert_eq!(result.row(0).unwrap().get(1).unwrap().value(), &CellValue::string("a"));
        assert_eq!(result.row(0).unwrap().get(2).unwrap().value(), &CellValue::string("b"));
        assert_eq!(result.row(0).unwrap().get(3).unwrap().value(), &CellValue::string("c"));
        // d and e are dropped due to the cap
    }

    #[test]
    fn split_default_cap_is_64() {
        // Regression test: default cap is 64 columns when max_columns is
        // None.
        let many_parts: String = (0..200).map(|i| format!("v{}", i)).collect::<Vec<_>>().join(",");
        let grid = make_grid(
            &["data"],
            vec![vec![CellValue::string(&many_parts)]],
        );
        let result = split_column(&grid, &default_params(0, ",")).unwrap();
        // 1 original + 64 split columns = 65 total
        assert_eq!(result.column_model().len(), 65);
    }

    #[test]
    fn split_hard_clamp_is_1024() {
        // Regression test: hard clamp at 1024 even when the caller
        // specifies a larger cap.
        let many_parts: String = (0..2000).map(|i| format!("v{}", i)).collect::<Vec<_>>().join(",");
        let grid = make_grid(
            &["data"],
            vec![vec![CellValue::string(&many_parts)]],
        );
        let mut params = default_params(0, ",");
        params.max_columns = Some(5000); // exceeds hard clamp
        let result = split_column(&grid, &params).unwrap();
        // 1 original + 1024 split columns = 1025 total
        assert_eq!(result.column_model().len(), 1025);
    }

    #[test]
    fn split_with_custom_prefix() {
        let grid = make_grid(
            &["data"],
            vec![vec![CellValue::string("a,b")]],
        );
        let mut params = default_params(0, ",");
        params.column_name_prefix = Some("part_".into());
        let result = split_column(&grid, &params).unwrap();
        assert_eq!(result.column_model().name(1).unwrap(), "part_1");
        assert_eq!(result.column_model().name(2).unwrap(), "part_2");
    }

    #[test]
    fn split_empty_delimiter_errors() {
        let grid = make_grid(&["data"], vec![vec![CellValue::string("a,b")]]);
        let result = split_column(&grid, &default_params(0, ""));
        assert!(result.is_err());
    }

    #[test]
    fn split_column_out_of_bounds_errors() {
        let grid = make_grid(&["data"], vec![vec![CellValue::string("a,b")]]);
        let result = split_column(&grid, &default_params(5, ","));
        assert!(result.is_err());
    }

    // split no delimiter in value produces one column
    #[test]
    fn split_no_delim_in_val_out_one_col() {
        let grid = make_grid(
            &["data"],
            vec![vec![CellValue::string("hello")]],
        );
        let result = split_column(&grid, &default_params(0, ",")).unwrap();
        assert_eq!(result.column_model().len(), 2); // data, data_1
        assert_eq!(result.row(0).unwrap().get(1).unwrap().value(), &CellValue::string("hello"));
    }

    #[test]
    fn split_preserves_flagged_starred() {
        let mut grid = make_grid(
            &["data"],
            vec![vec![CellValue::string("a,b")]],
        );
        grid.row_mut(0).unwrap().set_flagged(true);
        grid.row_mut(0).unwrap().set_starred(true);
        let result = split_column(&grid, &default_params(0, ",")).unwrap();
        assert!(result.row(0).unwrap().flagged());
        assert!(result.row(0).unwrap().starred());
    }

    #[test]
    fn split_column_name_collision_uses_suffix() {
        let grid = make_grid(
            &["data", "data_1"],
            vec![vec![CellValue::string("a,b"), CellValue::string("existing")]],
        );
        let result = split_column(&grid, &default_params(0, ",")).unwrap();
        // data_1 already exists, so the first split column gets suffixed
        let names: Vec<&str> = result.column_model().names().iter().map(|s| s.as_str()).collect();
        assert!(names.contains(&"data_1")); // original
        // The split columns should have unique names
        assert_eq!(result.column_model().len(), 4); // data, data_1, data_1 2, data_2
    }

    // split all null column with remove original
    #[test]
    fn split_all_null_col_with_remove_orig() {
        let grid = make_grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::Null]],
        );
        let mut params = default_params(1, ",");
        params.remove_original = true;
        let result = split_column(&grid, &params).unwrap();
        // All nulls → no split columns → just remove the original
        assert_eq!(result.column_model().len(), 1);
        assert_eq!(result.column_model().name(0).unwrap(), "a");
    }

    #[test]
    fn split_error_cell_preserves_error_message() {
        let grid = make_grid(
            &["data"],
            vec![vec![CellValue::Error("something broke".into())]],
        );
        let result = split_column(&grid, &default_params(0, ",")).unwrap();
        assert_eq!(result.column_model().len(), 2); // data, data_1
        assert_eq!(
            result.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("something broke")
        );
    }

    #[test]
    fn guess_type_boolean_case_insensitive() {
        assert_eq!(guess_type("TRUE"), CellValue::Boolean(true));
        assert_eq!(guess_type("False"), CellValue::Boolean(false));
        assert_eq!(guess_type("true"), CellValue::Boolean(true));
    }

    #[test]
    fn guess_type_numeric() {
        assert_eq!(guess_type("42"), CellValue::Number(42.0));
        assert_eq!(guess_type("2.75"), CellValue::Number(2.75));
        assert_eq!(guess_type("-17.5"), CellValue::Number(-17.5));
        assert_eq!(guess_type("1e10"), CellValue::Number(1e10));
    }

    #[test]
    fn guess_type_date() {
        assert_eq!(
            guess_type("2024-01-15T00:00:00Z"),
            CellValue::Date("2024-01-15T00:00:00Z".into())
        );
        // Not a valid date format
        assert_eq!(
            guess_type("2024-01-15"),
            CellValue::string("2024-01-15")
        );
    }

    #[test]
    fn guess_type_plain_string() {
        assert_eq!(guess_type("hello"), CellValue::string("hello"));
        assert_eq!(guess_type(""), CellValue::string(""));
        assert_eq!(guess_type("  "), CellValue::string("  "));
    }

    #[test]
    fn is_iso8601_utc_valid() {
        assert!(is_iso8601_utc("2024-01-15T00:00:00Z"));
        assert!(is_iso8601_utc("2023-12-31T23:59:59Z"));
        assert!(!is_iso8601_utc("2024-01-15")); // missing time
        assert!(!is_iso8601_utc("2024-01-15T00:00:00")); // missing Z
        assert!(!is_iso8601_utc("not-a-date"));
        assert!(!is_iso8601_utc(""));
    }
}
