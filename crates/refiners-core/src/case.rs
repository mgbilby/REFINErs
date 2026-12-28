//! Text case conversion for grid columns.
//!
//! Beyond-parity convenience module. OpenRefine handles case conversion
//! through GREL expressions (`value.toUppercase()`, `value.toLowercase()`,
//! `value.toTitlecase()`); this module provides direct grid-level
//! operations that convert every cell in a column in one pass.
//!
//! # Functions
//!
//! - [`to_uppercase`]: all characters to uppercase.
//! - [`to_lowercase`]: all characters to lowercase.
//! - [`to_titlecase`]: first character of each word to uppercase,
//!   rest to lowercase. Words are split on whitespace.
//!
//! # Behavior
//!
//! - Only `CellValue::String` cells are modified; all other types
//!   (number, boolean, date, null, error) pass through unchanged.
//! - Unicode-aware: uses Rust's standard `char::to_uppercase` /
//!   `char::to_lowercase` which handle multi-byte Unicode correctly.
//! - Row flagged/starred metadata is preserved.
//! - Recon and ext data on converted cells are discarded (fresh cells),
//!   matching OpenRefine where value edits invalidate reconciliation.

use crate::cell::Cell;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;

/// Converts all string cells in a column to uppercase.
///
/// Returns a new [`Grid`]; the input is not modified.
/// Non-string cells pass through unchanged.
pub fn to_uppercase(grid: &Grid, column: usize) -> Result<Grid, RefineError> {
    convert_case(grid, column, |s| s.to_uppercase())
}

/// Converts all string cells in a column to lowercase.
///
/// Returns a new [`Grid`]; the input is not modified.
/// Non-string cells pass through unchanged.
pub fn to_lowercase(grid: &Grid, column: usize) -> Result<Grid, RefineError> {
    convert_case(grid, column, |s| s.to_lowercase())
}

/// Converts all string cells in a column to title case.
///
/// The first character of each whitespace-delimited word is uppercased;
/// all remaining characters are lowercased.
///
/// Returns a new [`Grid`]; the input is not modified.
/// Non-string cells pass through unchanged.
pub fn to_titlecase(grid: &Grid, column: usize) -> Result<Grid, RefineError> {
    convert_case(grid, column, |s| {
        s.split_whitespace()
            .map(|word| {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) => {
                        let mut result = first.to_uppercase().collect::<String>();
                        result.push_str(&chars.as_str().to_lowercase());
                        result
                    }
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    })
}

/// Shared implementation for case conversion functions.
fn convert_case(
    grid: &Grid,
    column: usize,
    f: impl Fn(&str) -> String,
) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();
    if column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: column,
            len: width,
        });
    }

    let mut result = grid.clone();
    for row_idx in 0..grid.rows().len() {
        let cell = grid.rows()[row_idx]
            .get(column)
            .expect("row width invariant");
        if let CellValue::String(s) = cell.value() {
            let converted = f(s);
            if converted != *s {
                *result
                    .row_mut(row_idx)
                    .expect("row index invariant")
                    .get_mut(column)
                    .expect("row width invariant") =
                    Cell::new(CellValue::String(converted));
            }
        }
    }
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

    #[test]
    fn uppercase_basic() {
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("hello")],
                vec![CellValue::string("World")],
            ],
        );
        let result = to_uppercase(&grid, 0).unwrap();
        assert_eq!(result.row(0).unwrap().get(0).unwrap().value(), &CellValue::string("HELLO"));
        assert_eq!(result.row(1).unwrap().get(0).unwrap().value(), &CellValue::string("WORLD"));
    }

    #[test]
    fn lowercase_basic() {
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("HELLO")],
                vec![CellValue::string("World")],
            ],
        );
        let result = to_lowercase(&grid, 0).unwrap();
        assert_eq!(result.row(0).unwrap().get(0).unwrap().value(), &CellValue::string("hello"));
        assert_eq!(result.row(1).unwrap().get(0).unwrap().value(), &CellValue::string("world"));
    }

    #[test]
    fn titlecase_basic() {
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("hello world")],
                vec![CellValue::string("FOO BAR")],
                vec![CellValue::string("a")],
            ],
        );
        let result = to_titlecase(&grid, 0).unwrap();
        assert_eq!(result.row(0).unwrap().get(0).unwrap().value(), &CellValue::string("Hello World"));
        assert_eq!(result.row(1).unwrap().get(0).unwrap().value(), &CellValue::string("Foo Bar"));
        assert_eq!(result.row(2).unwrap().get(0).unwrap().value(), &CellValue::string("A"));
    }

    #[test]
    fn non_string_cells_unchanged() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Number(42.0)],
                vec![CellValue::Boolean(true)],
                vec![CellValue::Null],
                vec![CellValue::string("hello")],
            ],
        );
        let result = to_uppercase(&grid, 0).unwrap();
        assert_eq!(result.row(0).unwrap().get(0).unwrap().value(), &CellValue::Number(42.0));
        assert_eq!(result.row(1).unwrap().get(0).unwrap().value(), &CellValue::Boolean(true));
        assert_eq!(result.row(2).unwrap().get(0).unwrap().value(), &CellValue::Null);
        assert_eq!(result.row(3).unwrap().get(0).unwrap().value(), &CellValue::string("HELLO"));
    }

    #[test]
    fn unicode_uppercase() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("café")]],
        );
        let result = to_uppercase(&grid, 0).unwrap();
        assert_eq!(result.row(0).unwrap().get(0).unwrap().value(), &CellValue::string("CAFÉ"));
    }

    #[test]
    fn unicode_lowercase() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("CAFÉ")]],
        );
        let result = to_lowercase(&grid, 0).unwrap();
        assert_eq!(result.row(0).unwrap().get(0).unwrap().value(), &CellValue::string("café"));
    }

    #[test]
    fn column_out_of_bounds() {
        let grid = make_grid(&["a"], vec![vec![CellValue::string("x")]]);
        assert!(to_uppercase(&grid, 5).is_err());
        assert!(to_lowercase(&grid, 5).is_err());
        assert!(to_titlecase(&grid, 5).is_err());
    }

    #[test]
    fn empty_string_unchanged() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::string("")]],
        );
        let result = to_uppercase(&grid, 0).unwrap();
        assert_eq!(result.row(0).unwrap().get(0).unwrap().value(), &CellValue::string(""));
    }

    #[test]
    fn preserves_flagged_starred() {
        let mut grid = make_grid(
            &["val"],
            vec![vec![CellValue::string("hello")]],
        );
        grid.row_mut(0).unwrap().set_flagged(true);
        grid.row_mut(0).unwrap().set_starred(true);
        let result = to_uppercase(&grid, 0).unwrap();
        assert!(result.row(0).unwrap().flagged());
        assert!(result.row(0).unwrap().starred());
    }

    #[test]
    fn preserves_other_columns() {
        let grid = make_grid(
            &["id", "name"],
            vec![vec![CellValue::Number(1.0), CellValue::string("alice")]],
        );
        let result = to_uppercase(&grid, 1).unwrap();
        assert_eq!(result.row(0).unwrap().get(0).unwrap().value(), &CellValue::Number(1.0));
        assert_eq!(result.row(0).unwrap().get(1).unwrap().value(), &CellValue::string("ALICE"));
    }

    #[test]
    fn titlecase_multiple_spaces() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("hello  world")]],
        );
        let result = to_titlecase(&grid, 0).unwrap();
        // split_whitespace collapses multiple spaces
        assert_eq!(result.row(0).unwrap().get(0).unwrap().value(), &CellValue::string("Hello World"));
    }

    #[test]
    fn empty_grid() {
        let grid = make_grid(&["val"], vec![]);
        let result = to_uppercase(&grid, 0).unwrap();
        assert_eq!(result.len(), 0);
    }
}
