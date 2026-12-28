//! Find and replace: search and replace text across column cells.
//!
//! Beyond-parity data-cleaning feature complementing OpenRefine's
//! facet-based editing. Where facets filter rows for mass editing,
//! this module provides direct text replacement: find occurrences of a
//! search string (or pattern) in cell values and replace them with a
//! replacement string.
//!
//! # Match modes
//!
//! - **Literal** (default): plain substring match, case-sensitive or
//!   case-insensitive.
//! - **Regex**: regular expression pattern with capture group support
//!   (`$1`, `$2`, etc. in the replacement).
//!
//! # Scope
//!
//! - Specific columns (by index) or all columns.
//! - All rows or only rows matching a filter.
//! - Replace first occurrence only or all occurrences per cell.
//!
//! # Null and error handling
//!
//! Null cells are skipped (nothing to replace). Error cells are
//! skipped by default; `include_errors` opts in to searching error
//! message text.

use crate::cell::Cell;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;

/// The matching mode for find-and-replace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplaceMode {
    /// Plain substring match.
    Literal,
    /// Regular expression pattern.
    Regex,
}

/// Parameters for [`find_replace`].
#[derive(Clone, Debug)]
pub struct ReplaceParams {
    /// The search string or regex pattern.
    pub search: String,
    /// The replacement string. For regex mode, `$1`, `$2`, etc.
    /// reference capture groups.
    pub replace: String,
    /// Column indices to search. Empty means all columns.
    pub columns: Vec<usize>,
    /// Matching mode.
    pub mode: ReplaceMode,
    /// Case-insensitive matching (literal mode only; regex uses
    /// inline flags like `(?i)`).
    pub case_insensitive: bool,
    /// Replace only the first occurrence per cell (default: all).
    pub first_only: bool,
    /// Whether to search error cell message text.
    pub include_errors: bool,
}

/// Result of a find-and-replace operation.
#[derive(Clone, Debug)]
pub struct ReplaceResult {
    /// The new grid with replacements applied.
    pub grid: Grid,
    /// Total number of replacements made across all cells.
    pub replacements: usize,
    /// Number of cells that had at least one replacement.
    pub cells_affected: usize,
}

/// Performs find-and-replace across the specified columns.
///
/// Returns a [`ReplaceResult`] containing the new grid and replacement
/// statistics. The input grid is not modified.
///
/// # Errors
///
/// - [`RefineError::ColumnIndexOutOfBounds`] if any column index is
///   out of range.
/// - [`RefineError::Expression`] if the search string is empty or the
///   regex pattern is invalid.
pub fn find_replace(
    grid: &Grid,
    params: &ReplaceParams,
) -> Result<ReplaceResult, RefineError> {
    let width = grid.column_model().len();

    if params.search.is_empty() {
        return Err(RefineError::Expression(
            "find_replace: search string must not be empty".into(),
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

    // Validate regex pattern up front.
    let regex = if params.mode == ReplaceMode::Regex {
        match regex::Regex::new(&params.search) {
            Ok(re) => Some(re),
            Err(e) => {
                return Err(RefineError::Expression(format!(
                    "invalid regex pattern: {}",
                    e
                )))
            }
        }
    } else {
        None
    };

    let search_columns: Vec<usize> = if params.columns.is_empty() {
        (0..width).collect()
    } else {
        params.columns.clone()
    };

    let mut result = grid.clone();
    let mut total_replacements = 0;
    let mut cells_affected = 0;

    for row_idx in 0..grid.rows().len() {
        let mut row_changed = false;

        for &col in &search_columns {
            let cell = grid.rows()[row_idx]
                .get(col)
                .expect("row width invariant");
            let value = cell.value();

            let text = match value {
                CellValue::Null => continue,
                CellValue::Error(e) => {
                    if params.include_errors {
                        e.clone()
                    } else {
                        continue;
                    }
                }
                CellValue::String(s) => s.clone(),
                other => other.to_string(),
            };

            let (new_text, count) = do_replace(&text, params, regex.as_ref());
            if count > 0 {
                total_replacements += count;
                row_changed = true;

                let new_value = match value {
                    CellValue::String(_) => CellValue::String(new_text),
                    CellValue::Error(_) => CellValue::Error(new_text),
                    // For non-string types, the result stays as a string
                    // since the replacement changed the text representation.
                    _ => CellValue::String(new_text),
                };

                let cell_mut = result
                    .row_mut(row_idx)
                    .expect("row index invariant")
                    .get_mut(col)
                    .expect("row width invariant");
                *cell_mut = Cell::new(new_value);
            }
        }

        if row_changed {
            cells_affected += 1;
        }
    }

    Ok(ReplaceResult {
        grid: result,
        replacements: total_replacements,
        cells_affected,
    })
}

/// Performs the actual replacement on a single text value.
///
/// Returns the new text and the number of replacements made.
fn do_replace(
    text: &str,
    params: &ReplaceParams,
    regex: Option<&regex::Regex>,
) -> (String, usize) {
    match params.mode {
        ReplaceMode::Literal => {
            if params.case_insensitive {
                replace_literal_case_insensitive(text, &params.search, &params.replace, params.first_only)
            } else if params.first_only {
                match text.find(&params.search) {
                    Some(pos) => {
                        let mut result = String::with_capacity(text.len());
                        result.push_str(&text[..pos]);
                        result.push_str(&params.replace);
                        result.push_str(&text[pos + params.search.len()..]);
                        (result, 1)
                    }
                    None => (text.to_string(), 0),
                }
            } else {
                let count = text.matches(&params.search).count();
                if count == 0 {
                    (text.to_string(), 0)
                } else {
                    (text.replace(&params.search, &params.replace), count)
                }
            }
        }
        ReplaceMode::Regex => {
            let re = regex.expect("regex validated above");
            if params.first_only {
                match re.find(text) {
                    Some(m) => {
                        let mut result = String::with_capacity(text.len());
                        result.push_str(&text[..m.start()]);
                        result.push_str(&re.replace(&text[m.start()..m.end()], params.replace.as_str()));
                        result.push_str(&text[m.end()..]);
                        (result, 1)
                    }
                    None => (text.to_string(), 0),
                }
            } else {
                let count = re.find_iter(text).count();
                if count == 0 {
                    (text.to_string(), 0)
                } else {
                    (re.replace_all(text, params.replace.as_str()).to_string(), count)
                }
            }
        }
    }
}

/// Case-insensitive literal replacement.
fn replace_literal_case_insensitive(
    text: &str,
    search: &str,
    replace: &str,
    first_only: bool,
) -> (String, usize) {
    let text_lower = text.to_lowercase();
    let search_lower = search.to_lowercase();
    let mut result = String::with_capacity(text.len());
    let mut remaining = text;
    let mut remaining_lower = text_lower.as_str();
    let mut count = 0;

    loop {
        match remaining_lower.find(&search_lower) {
            Some(pos) => {
                result.push_str(&remaining[..pos]);
                result.push_str(replace);
                let advance = pos + search.len();
                remaining = &remaining[advance..];
                remaining_lower = &remaining_lower[advance..];
                count += 1;
                if first_only {
                    result.push_str(remaining);
                    break;
                }
            }
            None => {
                result.push_str(remaining);
                break;
            }
        }
    }

    (result, count)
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

    fn literal_params(search: &str, replace: &str) -> ReplaceParams {
        ReplaceParams {
            search: search.to_string(),
            replace: replace.to_string(),
            columns: vec![],
            mode: ReplaceMode::Literal,
            case_insensitive: false,
            first_only: false,
            include_errors: false,
        }
    }

    #[test]
    fn literal_replace_all_occurrences() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("foo bar foo baz foo")]],
        );
        let result = find_replace(&grid, &literal_params("foo", "X")).unwrap();
        assert_eq!(result.replacements, 3);
        assert_eq!(result.cells_affected, 1);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("X bar X baz X")
        );
    }

    #[test]
    fn literal_replace_first_only() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("foo bar foo")]],
        );
        let mut params = literal_params("foo", "X");
        params.first_only = true;
        let result = find_replace(&grid, &params).unwrap();
        assert_eq!(result.replacements, 1);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("X bar foo")
        );
    }

    #[test]
    fn literal_case_insensitive() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("Foo BAR foo bar")]],
        );
        let mut params = literal_params("foo", "X");
        params.case_insensitive = true;
        let result = find_replace(&grid, &params).unwrap();
        assert_eq!(result.replacements, 2);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("X BAR X bar")
        );
    }

    #[test]
    fn literal_case_sensitive() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("Foo foo FOO")]],
        );
        let result = find_replace(&grid, &literal_params("foo", "X")).unwrap();
        assert_eq!(result.replacements, 1);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Foo X FOO")
        );
    }

    #[test]
    fn regex_replace_with_capture_groups() {
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("Smith, John")],
                vec![CellValue::string("Jones, Alice")],
            ],
        );
        let mut params = literal_params(r"(\w+), (\w+)", "$2 $1");
        params.mode = ReplaceMode::Regex;
        let result = find_replace(&grid, &params).unwrap();
        assert_eq!(result.replacements, 2);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("John Smith")
        );
        assert_eq!(
            result.grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice Jones")
        );
    }

    #[test]
    fn regex_replace_digits() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("abc123def456")]],
        );
        let mut params = literal_params(r"\d+", "N");
        params.mode = ReplaceMode::Regex;
        let result = find_replace(&grid, &params).unwrap();
        assert_eq!(result.replacements, 2);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("abcNdefN")
        );
    }

    #[test]
    fn replace_specific_columns_only() {
        let grid = make_grid(
            &["a", "b"],
            vec![vec![CellValue::string("foo"), CellValue::string("foo")]],
        );
        let mut params = literal_params("foo", "X");
        params.columns = vec![0];
        let result = find_replace(&grid, &params).unwrap();
        assert_eq!(result.replacements, 1);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("X")
        );
        assert_eq!(
            result.grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("foo")
        );
    }

    #[test]
    fn replace_all_columns_by_default() {
        let grid = make_grid(
            &["a", "b"],
            vec![vec![CellValue::string("foo"), CellValue::string("foo")]],
        );
        let result = find_replace(&grid, &literal_params("foo", "X")).unwrap();
        assert_eq!(result.replacements, 2);
    }

    #[test]
    fn null_cells_skipped() {
        let grid = make_grid(
            &["text"],
            vec![
                vec![CellValue::Null],
                vec![CellValue::string("foo")],
            ],
        );
        let result = find_replace(&grid, &literal_params("foo", "X")).unwrap();
        assert_eq!(result.replacements, 1);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Null
        );
    }

    #[test]
    fn error_cells_skipped_by_default() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::Error("foo bar".into())]],
        );
        let result = find_replace(&grid, &literal_params("foo", "X")).unwrap();
        assert_eq!(result.replacements, 0);
    }

    #[test]
    fn error_cells_included_when_opted_in() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::Error("foo bar".into())]],
        );
        let mut params = literal_params("foo", "X");
        params.include_errors = true;
        let result = find_replace(&grid, &params).unwrap();
        assert_eq!(result.replacements, 1);
        match result.grid.row(0).unwrap().get(0).unwrap().value() {
            CellValue::Error(msg) => assert_eq!(msg, "X bar"),
            other => panic!("expected Error, got {:?}", other),
        }
    }

    #[test]
    fn numeric_values_stringified_for_replace() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::Number(42.0)]],
        );
        let result = find_replace(&grid, &literal_params("4", "X")).unwrap();
        assert_eq!(result.replacements, 1);
        // Result becomes a string since the text was modified
        match result.grid.row(0).unwrap().get(0).unwrap().value() {
            CellValue::String(s) => assert!(s.contains("X")),
            other => panic!("expected String, got {:?}", other),
        }
    }

    #[test]
    fn no_match_no_change() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("hello world")]],
        );
        let result = find_replace(&grid, &literal_params("xyz", "X")).unwrap();
        assert_eq!(result.replacements, 0);
        assert_eq!(result.cells_affected, 0);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("hello world")
        );
    }

    #[test]
    fn empty_search_errors() {
        let grid = make_grid(&["text"], vec![vec![CellValue::string("hello")]]);
        let result = find_replace(&grid, &literal_params("", "X"));
        assert!(result.is_err());
    }

    #[test]
    fn invalid_regex_errors() {
        let grid = make_grid(&["text"], vec![vec![CellValue::string("hello")]]);
        let mut params = literal_params("[invalid", "X");
        params.mode = ReplaceMode::Regex;
        let result = find_replace(&grid, &params);
        assert!(result.is_err());
    }

    #[test]
    fn column_out_of_bounds_errors() {
        let grid = make_grid(&["text"], vec![vec![CellValue::string("hello")]]);
        let mut params = literal_params("hello", "X");
        params.columns = vec![5];
        let result = find_replace(&grid, &params);
        assert!(result.is_err());
    }

    #[test]
    fn replace_preserves_flagged_starred() {
        let mut grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("foo")]],
        );
        grid.row_mut(0).unwrap().set_flagged(true);
        grid.row_mut(0).unwrap().set_starred(true);
        let result = find_replace(&grid, &literal_params("foo", "X")).unwrap();
        assert!(result.grid.row(0).unwrap().flagged());
        assert!(result.grid.row(0).unwrap().starred());
    }

    #[test]
    fn replace_multiple_rows() {
        let grid = make_grid(
            &["text"],
            vec![
                vec![CellValue::string("foo")],
                vec![CellValue::string("bar")],
                vec![CellValue::string("foo bar")],
            ],
        );
        let result = find_replace(&grid, &literal_params("foo", "X")).unwrap();
        assert_eq!(result.replacements, 2);
        assert_eq!(result.cells_affected, 2);
    }

    #[test]
    fn regex_first_only() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("a1b2c3")]],
        );
        let mut params = literal_params(r"\d", "N");
        params.mode = ReplaceMode::Regex;
        params.first_only = true;
        let result = find_replace(&grid, &params).unwrap();
        assert_eq!(result.replacements, 1);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("aNb2c3")
        );
    }

    #[test]
    fn empty_replacement_deletes() {
        let grid = make_grid(
            &["text"],
            vec![vec![CellValue::string("hello world")]],
        );
        let result = find_replace(&grid, &literal_params("world", "")).unwrap();
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("hello ")
        );
    }

    #[test]
    fn empty_grid_no_replacements() {
        let grid = make_grid(&["text"], vec![]);
        let result = find_replace(&grid, &literal_params("foo", "X")).unwrap();
        assert_eq!(result.replacements, 0);
    }
}
