//! Merge columns: combine multiple columns into one with a delimiter.
//!
//! The inverse of [`crate::split::split_column`]. Mirrors OpenRefine's
//! "Edit columns → Merge columns" operation: takes two or more columns,
//! concatenates their values per row with a delimiter string, and
//! produces a single output column. The source columns may be retained
//! or removed.
//!
//! # Behavior
//!
//! - Values are stringified before concatenation (numbers, booleans,
//!   dates all convert to their text representation).
//! - Null cells contribute an empty string to the merge (they do not
//!   cause the entire row's merge to be null).
//! - Error cells contribute their error message text.
//! - The output column is inserted immediately after the last source
//!   column. Source columns are removed only if `remove_sources` is set.
//! - Row flagged/starred metadata is preserved. Recon and ext data on
//!   source cells are NOT copied to the merged column (fresh cell).
//!
//! # Deviations from OpenRefine
//!
//! - OpenRefine operates on column names; this port uses indices
//!   (consistent with the rest of refiners-core).
//! - OpenRefine's merge always removes source columns; this port makes
//!   removal optional via `remove_sources`.

use crate::cell::Cell;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::row::Row;
use crate::transforms::unique_column_name;
use crate::value::CellValue;
use std::fmt::Write;

/// Parameters for [`merge_columns`].
#[derive(Clone, Debug)]
pub struct MergeColumnsParams {
    /// Indices of the columns to merge, in order. Must have at least
    /// two entries.
    pub columns: Vec<usize>,
    /// The delimiter string inserted between values.
    pub delimiter: String,
    /// Name for the output column.
    pub output_column_name: String,
    /// Whether to remove the source columns after merging.
    pub remove_sources: bool,
}

/// Merges multiple columns into a single column by concatenating their
/// per-row values with a delimiter.
///
/// Returns a new [`Grid`]; the input is not modified. The merged column
/// is inserted immediately after the last (highest-index) source
/// column. If `remove_sources` is set, the source columns are removed
/// after the merged column is inserted.
///
/// # Errors
///
/// - [`RefineError::ColumnIndexOutOfBounds`] if any column index is
///   out of range.
/// - [`RefineError::Expression`] if fewer than two columns are
///   specified, or if the output column name is empty.
///
/// The output column name is always disambiguated via
/// [`unique_column_name`] if it collides with an existing column, so
/// [`RefineError::DuplicateColumnName`] cannot occur.
pub fn merge_columns(
    grid: &Grid,
    params: &MergeColumnsParams,
) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();

    if params.columns.len() < 2 {
        return Err(RefineError::Expression(
            "merge_columns: at least two columns required".into(),
        ));
    }
    if params.output_column_name.is_empty() {
        return Err(RefineError::Expression(
            "merge_columns: output column name must not be empty".into(),
        ));
    }
    for &col in &params.columns {
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: col,
                len: width,
            });
        }
    }

    // Insert after the last (highest-index) source column so original columns stay in place.
    let insert_at = params
        .columns
        .iter()
        .copied()
        .max()
        .expect("at least two columns checked above")
        + 1;

    // Build the output column model. Since insertion happens before
    // source removal, the name must not collide with ANY existing
    // column (including sources that will later be removed).
    let mut out_cm = grid.column_model().clone();
    let output_name = unique_column_name(&params.output_column_name, out_cm.names());
    out_cm.insert_column(insert_at, &output_name)?;

    let mut removed_mask: Vec<bool> = Vec::new();
    let new_width = if params.remove_sources {
        let mut remove_indices: Vec<usize> = params.columns.clone();
        remove_indices.sort_unstable_by(|a, b| b.cmp(a));
        remove_indices.dedup();
        removed_mask = vec![false; insert_at];
        for &idx in &remove_indices {
            removed_mask[idx] = true;
            out_cm.remove_column(idx)?;
        }
        width + 1 - remove_indices.len()
    } else {
        width + 1
    };

    let delim = params.delimiter.as_str();
    let delim_total_len = delim.len() * (params.columns.len() - 1);
    let rows = grid.rows();
    let mut out_rows: Vec<Row> = Vec::with_capacity(rows.len());

    for row in rows {
        let src_cells = row.cells();

        // Pre-compute total byte capacity across merged columns and delimiters
        // to allocate once per row without repeated reallocations.
        let mut cap = delim_total_len;
        for &col in &params.columns {
            if let Some(cell) = row.get(col) {
                cap += match cell.value() {
                    CellValue::Null => 0,
                    CellValue::String(s) => s.len(),
                    CellValue::Date(d) => d.len(),
                    CellValue::Error(e) => e.len(),
                    CellValue::Boolean(b) => if *b { 4 } else { 5 },
                    CellValue::Number(_) => 24,
                };
            }
        }

        let mut merged = String::with_capacity(cap);
        for (i, &col) in params.columns.iter().enumerate() {
            if i > 0 {
                merged.push_str(delim);
            }
            if let Some(cell) = row.get(col) {
                match cell.value() {
                    CellValue::Null => {}
                    CellValue::String(s) => merged.push_str(s),
                    CellValue::Date(d) => merged.push_str(d),
                    CellValue::Error(e) => merged.push_str(e),
                    CellValue::Boolean(b) => merged.push_str(if *b { "true" } else { "false" }),
                    CellValue::Number(n) => {
                        let _ = write!(&mut merged, "{n}");
                    }
                }
            }
        }

        let mut new_cells: Vec<Cell> = Vec::with_capacity(new_width);
        if params.remove_sources {
            for (idx, cell) in src_cells[..insert_at].iter().enumerate() {
                if !removed_mask[idx] {
                    new_cells.push(cell.clone());
                }
            }
        } else {
            new_cells.extend(src_cells[..insert_at].iter().cloned());
        }
        new_cells.push(Cell::new(CellValue::String(merged)));
        new_cells.extend(src_cells[insert_at..].iter().cloned());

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

    fn make_grid(names: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap();
        let grid_rows: Vec<Row> = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, grid_rows).unwrap()
    }

    fn default_params(columns: Vec<usize>, delimiter: &str, name: &str) -> MergeColumnsParams {
        MergeColumnsParams {
            columns,
            delimiter: delimiter.to_string(),
            output_column_name: name.to_string(),
            remove_sources: false,
        }
    }

    #[test]
    fn merge_two_string_columns() {
        let grid = make_grid(
            &["first", "last"],
            vec![
                vec![CellValue::string("Alice"), CellValue::string("Smith")],
                vec![CellValue::string("Bob"), CellValue::string("Jones")],
            ],
        );
        let result = merge_columns(&grid, &default_params(vec![0, 1], " ", "full_name")).unwrap();
        assert_eq!(result.column_model().len(), 3); // first, last, full_name
        assert_eq!(
            result.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("Alice Smith")
        );
        assert_eq!(
            result.row(1).unwrap().get(2).unwrap().value(),
            &CellValue::string("Bob Jones")
        );
    }

    #[test]
    fn merge_with_remove_sources() {
        let grid = make_grid(
            &["first", "last"],
            vec![vec![CellValue::string("Alice"), CellValue::string("Smith")]],
        );
        let mut params = default_params(vec![0, 1], " ", "full_name");
        params.remove_sources = true;
        let result = merge_columns(&grid, &params).unwrap();
        assert_eq!(result.column_model().len(), 1);
        assert_eq!(result.column_model().name(0).unwrap(), "full_name");
        assert_eq!(
            result.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice Smith")
        );
    }

    #[test]
    fn merge_three_columns() {
        let grid = make_grid(
            &["a", "b", "c"],
            vec![vec![
                CellValue::string("x"),
                CellValue::string("y"),
                CellValue::string("z"),
            ]],
        );
        let result = merge_columns(&grid, &default_params(vec![0, 1, 2], "-", "merged")).unwrap();
        assert_eq!(
            result.row(0).unwrap().get(3).unwrap().value(),
            &CellValue::string("x-y-z")
        );
    }

    #[test]
    fn merge_with_null_values() {
        let grid = make_grid(
            &["a", "b"],
            vec![
                vec![CellValue::string("hello"), CellValue::Null],
                vec![CellValue::Null, CellValue::string("world")],
                vec![CellValue::Null, CellValue::Null],
            ],
        );
        let result = merge_columns(&grid, &default_params(vec![0, 1], ",", "merged")).unwrap();
        assert_eq!(
            result.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("hello,")
        );
        assert_eq!(
            result.row(1).unwrap().get(2).unwrap().value(),
            &CellValue::string(",world")
        );
        assert_eq!(
            result.row(2).unwrap().get(2).unwrap().value(),
            &CellValue::string(",")
        );
    }

    #[test]
    fn merge_numeric_values() {
        let grid = make_grid(
            &["lat", "lon"],
            vec![vec![CellValue::Number(37.7749), CellValue::Number(-122.4194)]],
        );
        let result = merge_columns(&grid, &default_params(vec![0, 1], ",", "coords")).unwrap();
        let val = result.row(0).unwrap().get(2).unwrap().value();
        // Values are stringified; exact format depends on Display impl
        match val {
            CellValue::String(s) => {
                assert!(s.contains("37.7749"));
                assert!(s.contains("-122.4194"));
                assert!(s.contains(","));
            }
            other => panic!("expected String, got {:?}", other),
        }
    }

    #[test]
    fn merge_boolean_values() {
        let grid = make_grid(
            &["a", "b"],
            vec![vec![CellValue::Boolean(true), CellValue::Boolean(false)]],
        );
        let result = merge_columns(&grid, &default_params(vec![0, 1], " ", "merged")).unwrap();
        let val = result.row(0).unwrap().get(2).unwrap().value();
        match val {
            CellValue::String(s) => {
                assert!(s.contains("true"));
                assert!(s.contains("false"));
            }
            other => panic!("expected String, got {:?}", other),
        }
    }

    #[test]
    fn merge_non_adjacent_columns() {
        let grid = make_grid(
            &["a", "b", "c"],
            vec![vec![
                CellValue::string("x"),
                CellValue::string("SKIP"),
                CellValue::string("z"),
            ]],
        );
        // Merge columns 0 and 2, skipping column 1
        let result = merge_columns(&grid, &default_params(vec![0, 2], "+", "merged")).unwrap();
        assert_eq!(
            result.row(0).unwrap().get(3).unwrap().value(),
            &CellValue::string("x+z")
        );
    }

    // merge output name collision disambiguated
    #[test]
    fn merge_output_name_collision() {
        let grid = make_grid(
            &["a", "b", "merged"],
            vec![vec![
                CellValue::string("x"),
                CellValue::string("y"),
                CellValue::string("existing"),
            ]],
        );
        let result = merge_columns(&grid, &default_params(vec![0, 1], " ", "merged")).unwrap();
        let names: Vec<&str> = result.column_model().names().iter().map(|s| s.as_str()).collect();
        // Should have: a, b, merged (original), merged 2 (new)
        assert_eq!(names.len(), 4);
        assert!(names.contains(&"merged"));
        assert!(names.contains(&"merged 2"));
    }

    #[test]
    fn merge_fewer_than_two_columns_errors() {
        let grid = make_grid(&["a"], vec![vec![CellValue::string("x")]]);
        let result = merge_columns(&grid, &default_params(vec![0], " ", "merged"));
        assert!(result.is_err());
    }

    #[test]
    fn merge_empty_output_name_errors() {
        let grid = make_grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::string("y")]],
        );
        let result = merge_columns(&grid, &default_params(vec![0, 1], " ", ""));
        assert!(result.is_err());
    }

    #[test]
    fn merge_column_out_of_bounds_errors() {
        let grid = make_grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::string("y")]],
        );
        let result = merge_columns(&grid, &default_params(vec![0, 5], " ", "merged"));
        assert!(result.is_err());
    }

    #[test]
    fn merge_preserves_flagged_starred() {
        let mut grid = make_grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::string("y")]],
        );
        grid.row_mut(0).unwrap().set_flagged(true);
        grid.row_mut(0).unwrap().set_starred(true);
        let result = merge_columns(&grid, &default_params(vec![0, 1], " ", "merged")).unwrap();
        assert!(result.row(0).unwrap().flagged());
        assert!(result.row(0).unwrap().starred());
    }

    #[test]
    fn merge_with_empty_delimiter() {
        let grid = make_grid(
            &["a", "b"],
            vec![vec![CellValue::string("hello"), CellValue::string("world")]],
        );
        let result = merge_columns(&grid, &default_params(vec![0, 1], "", "merged")).unwrap();
        assert_eq!(
            result.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("helloworld")
        );
    }

    #[test]
    fn merge_error_cells_include_message() {
        let grid = make_grid(
            &["a", "b"],
            vec![vec![CellValue::Error("err1".into()), CellValue::string("ok")]],
        );
        let result = merge_columns(&grid, &default_params(vec![0, 1], "|", "merged")).unwrap();
        let val = result.row(0).unwrap().get(2).unwrap().value();
        match val {
            CellValue::String(s) => {
                assert!(s.contains("err1"));
                assert!(s.contains("ok"));
            }
            other => panic!("expected String, got {:?}", other),
        }
    }

    // merge remove sources output name disambiguated
    #[test]
    fn merge_remove_sources_output_name() {
        let grid = make_grid(
            &["first", "last"],
            vec![vec![CellValue::string("Alice"), CellValue::string("Smith")]],
        );
        let mut params = default_params(vec![0, 1], " ", "first");
        params.remove_sources = true;
        // Output name "first" collides with a source column. Since insertion
        // happens before removal, the name is disambiguated to "first 2".
        let result = merge_columns(&grid, &params).unwrap();
        assert_eq!(result.column_model().len(), 1);
        assert_eq!(result.column_model().name(0).unwrap(), "first 2");
        assert_eq!(
            result.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice Smith")
        );
    }

    #[test]
    fn merge_empty_grid() {
        let grid = make_grid(&["a", "b"], vec![]);
        let result = merge_columns(&grid, &default_params(vec![0, 1], " ", "merged")).unwrap();
        assert_eq!(result.len(), 0);
        assert_eq!(result.column_model().len(), 3); // a, b, merged
    }

    #[test]
    fn merge_date_values() {
        let grid = make_grid(
            &["start", "end"],
            vec![vec![
                CellValue::Date("2024-01-01T00:00:00Z".into()),
                CellValue::Date("2024-12-31T00:00:00Z".into()),
            ]],
        );
        let result = merge_columns(&grid, &default_params(vec![0, 1], " to ", "period")).unwrap();
        let val = result.row(0).unwrap().get(2).unwrap().value();
        match val {
            CellValue::String(s) => {
                assert!(s.contains("2024-01-01"));
                assert!(s.contains("2024-12-31"));
                assert!(s.contains(" to "));
            }
            other => panic!("expected String, got {:?}", other),
        }
    }
}
