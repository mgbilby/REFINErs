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
    convert_case(grid, column, uppercase_if_changed)
}

/// Converts all string cells in a column to lowercase.
///
/// Returns a new [`Grid`]; the input is not modified.
/// Non-string cells pass through unchanged.
pub fn to_lowercase(grid: &Grid, column: usize) -> Result<Grid, RefineError> {
    convert_case(grid, column, lowercase_if_changed)
}

/// Converts all string cells in a column to title case.
///
/// The first character of each whitespace-delimited word is uppercased;
/// all remaining characters are lowercased.
///
/// Returns a new [`Grid`]; the input is not modified.
/// Non-string cells pass through unchanged.
pub fn to_titlecase(grid: &Grid, column: usize) -> Result<Grid, RefineError> {
    convert_case(grid, column, titlecase_if_changed)
}

/// Matches `char::is_whitespace()` on ASCII bytes (includes vertical tab 0x0B).
#[inline]
fn is_ascii_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t'..=b'\r')
}

/// Returns `Some(uppercased)` only when the string changes.
fn uppercase_if_changed(s: &str) -> Option<String> {
    if s.is_ascii() {
        if !s.bytes().any(|b| b.is_ascii_lowercase()) {
            return None;
        }
        let mut out = s.to_owned();
        out.make_ascii_uppercase();
        return Some(out);
    }
    let converted = s.to_uppercase();
    (converted != s).then_some(converted)
}

/// Returns `Some(lowercased)` only when the string changes.
fn lowercase_if_changed(s: &str) -> Option<String> {
    if s.is_ascii() {
        if !s.bytes().any(|b| b.is_ascii_uppercase()) {
            return None;
        }
        let mut out = s.to_owned();
        out.make_ascii_lowercase();
        return Some(out);
    }
    let converted = s.to_lowercase();
    (converted != s).then_some(converted)
}

/// Returns `Some(titlecased)` only when the string changes.
fn titlecase_if_changed(s: &str) -> Option<String> {
    if s.is_ascii() {
        let bytes = s.as_bytes();
        let mut already_title = true;
        let mut prev_ws = true;
        let mut saw_word = false;
        let mut pending_space = false;

        for &b in bytes {
            if is_ascii_ws(b) {
                if saw_word {
                    pending_space = true;
                } else {
                    already_title = false;
                    break;
                }
                if b != b' ' || prev_ws {
                    already_title = false;
                    break;
                }
                prev_ws = true;
            } else {
                saw_word = true;
                pending_space = false;
                let expected = if prev_ws {
                    b.to_ascii_uppercase()
                } else {
                    b.to_ascii_lowercase()
                };
                if b != expected {
                    already_title = false;
                    break;
                }
                prev_ws = false;
            }
        }
        if pending_space {
            already_title = false;
        }
        if already_title {
            return None;
        }

        let mut out = String::with_capacity(s.len());
        let mut in_word = false;
        let mut need_space = false;
        for &b in bytes {
            if is_ascii_ws(b) {
                if in_word {
                    need_space = true;
                    in_word = false;
                }
            } else {
                if need_space {
                    out.push(' ');
                    need_space = false;
                }
                if !in_word {
                    out.push(b.to_ascii_uppercase() as char);
                    in_word = true;
                } else {
                    out.push(b.to_ascii_lowercase() as char);
                }
            }
        }
        return Some(out);
    }

    let mut out = String::with_capacity(s.len());
    for (i, word) in s.split_whitespace().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            for c in first.to_uppercase() {
                out.push(c);
            }
            let tail = chars.as_str();
            if tail.is_ascii() {
                for &b in tail.as_bytes() {
                    out.push(b.to_ascii_lowercase() as char);
                }
            } else {
                out.push_str(&tail.to_lowercase());
            }
        }
    }
    (out != s).then_some(out)
}

/// Shared implementation for case conversion functions.
fn convert_case(
    grid: &Grid,
    column: usize,
    f: impl Fn(&str) -> Option<String>,
) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();
    if column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: column,
            len: width,
        });
    }

    let mut result = grid.clone();
    for (row_idx, row) in grid.rows().iter().enumerate() {
        let cell = row.get(column).expect("row width invariant");
        if let CellValue::String(s) = cell.value() {
            if let Some(converted) = f(s) {
                *result
                    .row_mut(row_idx)
                    .expect("row index invariant")
                    .get_mut(column)
                    .expect("row width invariant") = Cell::new(CellValue::String(converted));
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
