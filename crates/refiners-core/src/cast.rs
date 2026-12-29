//! Column type casting: convert all cells in a column to a target type.
//!
//! Beyond-parity data-cleaning feature. OpenRefine handles type
//! conversion through GREL expressions (`toNumber()`, `toDate()`,
//! `toString()`); this module provides a direct grid-level operation
//! that converts every cell in a column to a target type in one pass,
//! with configurable error handling for unconvertible values.
//!
//! # Supported conversions
//!
//! | Target type | Source types | Behavior |
//! ||---|---|---|
//! | `String` | all | `to_string()` on the value |
//! | `Number` | String, Boolean | Parse f64; `true`→1.0, `false`→0.0 |
//! | `Boolean` | String, Number | `"true"`/`"false"` (case-insensitive); 0.0→false, non-zero→true |
//! | `Date` | String | Parse ISO-8601 UTC `YYYY-MM-DDTHH:MM:SSZ` |
//!
//! # Error handling
//!
//! - `OnCastError::Error` (default): unconvertible values become
//!   `CellValue::Error` with a descriptive message.
//! - `OnCastError::Null`: unconvertible values become `CellValue::Null`.
//! - `OnCastError::KeepOriginal`: unconvertible values retain their
//!   original value unchanged.
//!
//! Null cells always remain null regardless of target type or error
//! mode. Recon and ext data on converted cells are discarded (fresh
//! cells), matching OpenRefine's behavior where type changes invalidate
//! reconciliation judgment.

use crate::cell::Cell;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;

/// The target type for a cast operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastTarget {
    String,
    Number,
    Boolean,
    Date,
}

/// How to handle values that cannot be converted to the target type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnCastError {
    /// Replace with `CellValue::Error` containing a message.
    Error,
    /// Replace with `CellValue::Null`.
    Null,
    /// Keep the original value unchanged.
    KeepOriginal,
}

/// Parameters for [`cast_column`].
#[derive(Clone, Debug)]
pub struct CastParams {
    /// Index of the column to cast.
    pub column: usize,
    /// The target type.
    pub target: CastTarget,
    /// How to handle unconvertible values.
    pub on_error: OnCastError,
}

/// Result of a cast operation.
#[derive(Clone, Debug)]
pub struct CastResult {
    /// The new grid with the cast column.
    pub grid: Grid,
    /// Number of cells successfully converted.
    pub converted: usize,
    /// Number of cells that failed conversion (and were handled
    /// according to `on_error`).
    pub failed: usize,
    /// Number of null cells (always skipped).
    pub nulls: usize,
}

/// O(1) pre-filter before calling `str::parse::<f64>()` on a trimmed string.
///
/// Accepts every string valid under Rust's `f64::from_str` grammar (decimal
/// numbers with optional sign/dot/exponent, plus case-insensitive `inf`,
/// `infinity`, and `nan` with optional sign) so non-numeric strings fail fast.
#[inline]
fn could_be_f64(t: &str) -> bool {
    let bytes = t.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    let last = bytes[bytes.len() - 1];
    if (first.is_ascii_digit() || matches!(first, b'-' | b'+' | b'.'))
        && (last.is_ascii_digit() || last == b'.')
    {
        return true;
    }
    bytes.len() <= 9
        && matches!(first, b'i' | b'I' | b'n' | b'N' | b'-' | b'+')
        && matches!(last, b'f' | b'F' | b'y' | b'Y' | b'n' | b'N')
}

/// Attempts to convert a single cell value to the target type.
///
/// Returns `Ok(new_value)` on success, `Err(message)` on failure.
/// Null input always returns `Ok(CellValue::Null)`.
fn cast_value(value: &CellValue, target: CastTarget) -> Result<CellValue, String> {
    match value {
        CellValue::Null => Ok(CellValue::Null),
        CellValue::Error(e) => Err(format!("cannot cast error cell: {}", e)),
        other => match target {
            CastTarget::String => Ok(CellValue::String(match other {
                CellValue::String(s) => s.clone(),
                CellValue::Date(d) => d.clone(),
                _ => other.to_string(),
            })),
            CastTarget::Number => match other {
                CellValue::Number(f) => Ok(CellValue::Number(*f)),
                CellValue::String(s) => {
                    let t = s.trim();
                    if could_be_f64(t) {
                        t.parse::<f64>()
                            .map(CellValue::Number)
                            .map_err(|_| format!("cannot parse '{}' as number", s))
                    } else {
                        Err(format!("cannot parse '{}' as number", s))
                    }
                }
                CellValue::Boolean(b) => Ok(CellValue::Number(if *b { 1.0 } else { 0.0 })),
                CellValue::Date(s) => Err(format!("cannot cast date '{}' to number", s)),
                CellValue::Null | CellValue::Error(_) => unreachable!(),
            },
            CastTarget::Boolean => match other {
                CellValue::Boolean(b) => Ok(CellValue::Boolean(*b)),
                CellValue::String(s) => {
                    let t = s.trim();
                    if t.eq_ignore_ascii_case("true") {
                        Ok(CellValue::Boolean(true))
                    } else if t.eq_ignore_ascii_case("false") {
                        Ok(CellValue::Boolean(false))
                    } else {
                        Err(format!("cannot parse '{}' as boolean", s))
                    }
                }
                CellValue::Number(f) => Ok(CellValue::Boolean(*f != 0.0)),
                CellValue::Date(s) => Err(format!("cannot cast date '{}' to boolean", s)),
                CellValue::Null | CellValue::Error(_) => unreachable!(),
            },
            CastTarget::Date => match other {
                CellValue::Date(s) => Ok(CellValue::Date(s.clone())),
                CellValue::String(s) => {
                    let t = s.trim();
                    if is_iso8601_utc(t) {
                        Ok(CellValue::Date(t.to_string()))
                    } else {
                        Err(format!("cannot parse '{}' as ISO-8601 UTC date", s))
                    }
                }
                CellValue::Number(f) => Err(format!("cannot cast number {} to date", f)),
                CellValue::Boolean(b) => Err(format!("cannot cast boolean {} to date", b)),
                CellValue::Null | CellValue::Error(_) => unreachable!(),
            },
        },
    }
}

/// Checks whether a string matches the ISO-8601 UTC format
/// `YYYY-MM-DDTHH:MM:SSZ` used by [`CellValue::Date`].
fn is_iso8601_utc(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 20 {
        return false;
    }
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

/// Casts all cells in a column to the target type.
///
/// Returns a [`CastResult`] containing the new grid and conversion
/// statistics. The input grid is not modified.
///
/// # Errors
///
/// - [`RefineError::ColumnIndexOutOfBounds`] if `params.column` is out
///   of range.
pub fn cast_column(grid: &Grid, params: &CastParams) -> Result<CastResult, RefineError> {
    let width = grid.column_model().len();
    if params.column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.column,
            len: width,
        });
    }

    let mut result = grid.clone();
    let mut converted = 0;
    let mut failed = 0;
    let mut nulls = 0;

    for (row_idx, row) in grid.rows().iter().enumerate() {
        let original = row
            .get(params.column)
            .expect("row width invariant")
            .value();

        if matches!(original, CellValue::Null) {
            nulls += 1;
            continue;
        }

        match cast_value(original, params.target) {
            Ok(new_value) => {
                if new_value != *original {
                    converted += 1;
                }
                let cell = result
                    .row_mut(row_idx)
                    .expect("row index invariant")
                    .get_mut(params.column)
                    .expect("row width invariant");
                *cell = Cell::new(new_value);
            }
            Err(msg) => {
                failed += 1;
                let new_value = match params.on_error {
                    OnCastError::Error => CellValue::Error(msg),
                    OnCastError::Null => CellValue::Null,
                    OnCastError::KeepOriginal => original.clone(),
                };
                let cell = result
                    .row_mut(row_idx)
                    .expect("row index invariant")
                    .get_mut(params.column)
                    .expect("row width invariant");
                *cell = Cell::new(new_value);
            }
        }
    }

    Ok(CastResult {
        grid: result,
        converted,
        failed,
        nulls,
    })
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

    fn cast_params(column: usize, target: CastTarget) -> CastParams {
        CastParams {
            column,
            target,
            on_error: OnCastError::Error,
        }
    }

    #[test]
    fn cast_string_to_number() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::string("42")],
                vec![CellValue::string("2.75")],
                vec![CellValue::string("-17.5")],
            ],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::Number)).unwrap();
        assert_eq!(result.converted, 3);
        assert_eq!(result.failed, 0);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Number(42.0)
        );
        assert_eq!(
            result.grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::Number(2.75)
        );
    }

    #[test]
    fn cast_string_to_number_with_errors() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::string("42")],
                vec![CellValue::string("not a number")],
                vec![CellValue::string("2.75")],
            ],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::Number)).unwrap();
        assert_eq!(result.converted, 2);
        assert_eq!(result.failed, 1);
        match result.grid.row(1).unwrap().get(0).unwrap().value() {
            CellValue::Error(msg) => assert!(msg.contains("not a number")),
            other => panic!("expected Error, got {:?}", other),
        }
    }

    #[test]
    fn cast_string_to_number_on_error_null() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::string("bad")]],
        );
        let mut params = cast_params(0, CastTarget::Number);
        params.on_error = OnCastError::Null;
        let result = cast_column(&grid, &params).unwrap();
        assert_eq!(result.failed, 1);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Null
        );
    }

    #[test]
    fn cast_string_to_number_on_error_keep() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::string("bad")]],
        );
        let mut params = cast_params(0, CastTarget::Number);
        params.on_error = OnCastError::KeepOriginal;
        let result = cast_column(&grid, &params).unwrap();
        assert_eq!(result.failed, 1);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("bad")
        );
    }

    #[test]
    fn cast_number_to_string() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Number(42.0)],
                vec![CellValue::Number(2.75)],
            ],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::String)).unwrap();
        assert_eq!(result.converted, 2);
        match result.grid.row(0).unwrap().get(0).unwrap().value() {
            CellValue::String(s) => assert!(s.contains("42")),
            other => panic!("expected String, got {:?}", other),
        }
    }

    #[test]
    fn cast_boolean_to_number() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Boolean(true)],
                vec![CellValue::Boolean(false)],
            ],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::Number)).unwrap();
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Number(1.0)
        );
        assert_eq!(
            result.grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::Number(0.0)
        );
    }

    #[test]
    fn cast_number_to_boolean() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Number(0.0)],
                vec![CellValue::Number(1.0)],
                vec![CellValue::Number(-5.0)],
            ],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::Boolean)).unwrap();
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Boolean(false)
        );
        assert_eq!(
            result.grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::Boolean(true)
        );
        assert_eq!(
            result.grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::Boolean(true)
        );
    }

    #[test]
    fn cast_string_to_boolean() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::string("true")],
                vec![CellValue::string("FALSE")],
                vec![CellValue::string("True")],
            ],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::Boolean)).unwrap();
        assert_eq!(result.converted, 3);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Boolean(true)
        );
        assert_eq!(
            result.grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::Boolean(false)
        );
    }

    #[test]
    fn cast_string_to_date() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::string("2024-01-15T00:00:00Z")],
                vec![CellValue::string("2023-12-31T23:59:59Z")],
            ],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::Date)).unwrap();
        assert_eq!(result.converted, 2);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Date("2024-01-15T00:00:00Z".into())
        );
    }

    #[test]
    fn cast_string_to_date_invalid() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::string("not-a-date")]],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::Date)).unwrap();
        assert_eq!(result.failed, 1);
    }

    #[test]
    fn cast_null_cells_stay_null() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Null],
                vec![CellValue::string("42")],
                vec![CellValue::Null],
            ],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::Number)).unwrap();
        assert_eq!(result.nulls, 2);
        assert_eq!(result.converted, 1);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Null
        );
        assert_eq!(
            result.grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::Null
        );
    }

    #[test]
    fn cast_same_type_is_noop() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::Number(42.0)]],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::Number)).unwrap();
        assert_eq!(result.converted, 0); // already a number, no change
        assert_eq!(result.failed, 0);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Number(42.0)
        );
    }

    #[test]
    fn cast_error_cells_fail() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::Error("original error".into())]],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::Number)).unwrap();
        assert_eq!(result.failed, 1);
    }

    #[test]
    fn cast_column_out_of_bounds() {
        let grid = make_grid(&["val"], vec![vec![CellValue::string("42")]]);
        let result = cast_column(&grid, &cast_params(5, CastTarget::Number));
        assert!(result.is_err());
    }

    #[test]
    fn cast_date_to_string() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::Date("2024-01-15T00:00:00Z".into())]],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::String)).unwrap();
        match result.grid.row(0).unwrap().get(0).unwrap().value() {
            CellValue::String(s) => assert!(s.contains("2024-01-15")),
            other => panic!("expected String, got {:?}", other),
        }
    }

    #[test]
    fn cast_preserves_other_columns() {
        let grid = make_grid(
            &["id", "val"],
            vec![vec![CellValue::Number(1.0), CellValue::string("42")]],
        );
        let result = cast_column(&grid, &cast_params(1, CastTarget::Number)).unwrap();
        // Column 0 (id) unchanged
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Number(1.0)
        );
        // Column 1 (val) cast
        assert_eq!(
            result.grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::Number(42.0)
        );
    }

    #[test]
    fn cast_preserves_flagged_starred() {
        let mut grid = make_grid(
            &["val"],
            vec![vec![CellValue::string("42")]],
        );
        grid.row_mut(0).unwrap().set_flagged(true);
        grid.row_mut(0).unwrap().set_starred(true);
        let result = cast_column(&grid, &cast_params(0, CastTarget::Number)).unwrap();
        assert!(result.grid.row(0).unwrap().flagged());
        assert!(result.grid.row(0).unwrap().starred());
    }

    #[test]
    fn cast_whitespace_trimmed_for_number() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::string("  42  ")]],
        );
        let result = cast_column(&grid, &cast_params(0, CastTarget::Number)).unwrap();
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Number(42.0)
        );
    }

    #[test]
    fn cast_empty_grid() {
        let grid = make_grid(&["val"], vec![]);
        let result = cast_column(&grid, &cast_params(0, CastTarget::Number)).unwrap();
        assert_eq!(result.converted, 0);
        assert_eq!(result.failed, 0);
        assert_eq!(result.nulls, 0);
    }
}
