//! Fill empty cells: populate null/blank cells with values.
//!
//! Beyond-parity data-cleaning feature. OpenRefine has "fill down"
//! (propagate the nearest non-blank value from above, already ported
//! as [`crate::transforms::fill_down`]); this module generalizes the
//! concept with multiple fill strategies.
//!
//! # Fill strategies
//!
//! - **Constant**: replace all empty cells with a fixed value.
//! - **FillDown**: propagate the nearest non-empty value from above
//!   (alias for the existing `fill_down` with additional options).
//! - **FillUp**: propagate the nearest non-empty value from below.
//! - **Interpolate**: for numeric columns, linearly interpolate between
//!   the nearest non-empty values above and below.
//! - **ColumnMean/Median/Mode**: for numeric columns, fill with the
//!   column's mean, median, or mode.
//!
//! # What counts as "empty"
//!
//! - `CellValue::Null` — always empty.
//! - `CellValue::String(s)` where `s.trim().is_empty()` — empty when
//!   `treat_blank_strings_as_empty` is set (default: true).
//! - Error cells are never treated as empty.
//!
//! # Behavior
//!
//! - Only empty cells are modified; non-empty cells are never changed.
//! - Row flagged/starred metadata is preserved.
//! - Recon and ext data on filled cells are discarded (fresh cells).

use crate::cell::Cell;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;

/// The strategy for filling empty cells.
#[derive(Clone, Debug, PartialEq)]
pub enum FillStrategy {
    /// Replace all empty cells with a constant value.
    Constant(CellValue),
    /// Propagate the nearest non-empty value from above.
    FillDown,
    /// Propagate the nearest non-empty value from below.
    FillUp,
    /// Linear interpolation between nearest non-empty numeric values.
    Interpolate,
    /// Fill with the column's numeric mean.
    ColumnMean,
    /// Fill with the column's numeric median.
    ColumnMedian,
}

/// Parameters for [`fill_empty`].
#[derive(Clone, Debug)]
pub struct FillParams {
    /// Index of the column to fill.
    pub column: usize,
    /// The fill strategy.
    pub strategy: FillStrategy,
    /// Whether whitespace-only strings count as empty.
    pub treat_blank_strings_as_empty: bool,
}

/// Result of a fill operation.
#[derive(Clone, Debug)]
pub struct FillResult {
    /// The new grid with empty cells filled.
    pub grid: Grid,
    /// Number of cells that were filled.
    pub filled: usize,
    /// Number of empty cells that could not be filled (e.g.,
    /// interpolate with no bounding values).
    pub unfilled: usize,
}

/// Checks whether a cell value counts as "empty" for filling purposes.
fn is_empty(value: &CellValue, blank_strings_empty: bool) -> bool {
    match value {
        CellValue::Null => true,
        CellValue::String(s) => blank_strings_empty && s.trim().is_empty(),
        _ => false,
    }
}

/// Fills empty cells in a column according to the specified strategy.
///
/// Returns a [`FillResult`] containing the new grid and fill
/// statistics. The input grid is not modified.
///
/// # Errors
///
/// - [`RefineError::ColumnIndexOutOfBounds`] if `params.column` is out
///   of range.
/// - [`RefineError::Expression`] if the strategy requires numeric
///   values (Interpolate, ColumnMean, ColumnMedian) but the column
///   contains no numeric values.
pub fn fill_empty(grid: &Grid, params: &FillParams) -> Result<FillResult, RefineError> {
    let width = grid.column_model().len();
    if params.column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.column,
            len: width,
        });
    }

    let blank_empty = params.treat_blank_strings_as_empty;
    let rows = grid.rows();

    let mut filled = 0;
    let mut unfilled = 0;

    let result = match &params.strategy {
        FillStrategy::Constant(value) => {
            let mut result = grid.clone();
            for (row_idx, row) in rows.iter().enumerate() {
                let cell_val = row
                    .get(params.column)
                    .expect("row width invariant")
                    .value();
                if is_empty(cell_val, blank_empty) {
                    let cell = result
                        .row_mut(row_idx)
                        .expect("row index invariant")
                        .get_mut(params.column)
                        .expect("row width invariant");
                    *cell = Cell::new(value.clone());
                    filled += 1;
                }
            }
            result
        }

        FillStrategy::FillDown => {
            let mut result = grid.clone();
            let mut last_valid: Option<&CellValue> = None;
            for (row_idx, row) in rows.iter().enumerate() {
                let cell_val = row
                    .get(params.column)
                    .expect("row width invariant")
                    .value();
                if is_empty(cell_val, blank_empty) {
                    if let Some(v) = last_valid {
                        let cell = result
                            .row_mut(row_idx)
                            .expect("row index invariant")
                            .get_mut(params.column)
                            .expect("row width invariant");
                        *cell = Cell::new(v.clone());
                        filled += 1;
                    } else {
                        unfilled += 1;
                    }
                } else {
                    last_valid = Some(cell_val);
                }
            }
            result
        }

        FillStrategy::FillUp => {
            let mut result = grid.clone();
            let mut next_valid: Option<&CellValue> = None;
            for (row_idx, row) in rows.iter().enumerate().rev() {
                let cell_val = row
                    .get(params.column)
                    .expect("row width invariant")
                    .value();
                if is_empty(cell_val, blank_empty) {
                    if let Some(v) = next_valid {
                        let cell = result
                            .row_mut(row_idx)
                            .expect("row index invariant")
                            .get_mut(params.column)
                            .expect("row width invariant");
                        *cell = Cell::new(v.clone());
                        filled += 1;
                    } else {
                        unfilled += 1;
                    }
                } else {
                    next_valid = Some(cell_val);
                }
            }
            result
        }

        FillStrategy::Interpolate => {
            // Collect numeric values and their row indices (pre-sized).
            let mut numeric: Vec<(usize, f64)> = Vec::with_capacity(rows.len());
            for (row_idx, row) in rows.iter().enumerate() {
                let cell_val = row.get(params.column).expect("row width invariant").value();
                if let CellValue::Number(f) = cell_val {
                    numeric.push((row_idx, *f));
                }
            }

            if numeric.is_empty() {
                return Err(RefineError::Expression(
                    "fill_empty: Interpolate requires at least one numeric value in the column".into(),
                ));
            }

            let mut result = grid.clone();
            let mut pos = 0usize;
            for (row_idx, row) in rows.iter().enumerate() {
                let cell_val = row
                    .get(params.column)
                    .expect("row width invariant")
                    .value();
                if !is_empty(cell_val, blank_empty) {
                    continue;
                }

                // Advance cursor through sorted numeric indices in O(N) total.
                while pos < numeric.len() && numeric[pos].0 < row_idx {
                    pos += 1;
                }
                let before = if pos > 0 { Some(&numeric[pos - 1]) } else { None };
                let after = if pos < numeric.len() {
                    Some(&numeric[pos])
                } else {
                    None
                };

                let fill_value = match (before, after) {
                    (Some((bi, bv)), Some((ai, av))) => {
                        let t = (row_idx - bi) as f64 / (ai - bi) as f64;
                        Some(bv + t * (av - bv))
                    }
                    (Some((_, bv)), None) => Some(*bv),
                    (None, Some((_, av))) => Some(*av),
                    (None, None) => None,
                };

                match fill_value {
                    Some(f) => {
                        let cell = result
                            .row_mut(row_idx)
                            .expect("row index invariant")
                            .get_mut(params.column)
                            .expect("row width invariant");
                        *cell = Cell::new(CellValue::Number(f));
                        filled += 1;
                    }
                    None => unfilled += 1,
                }
            }
            result
        }

        FillStrategy::ColumnMean | FillStrategy::ColumnMedian => {
            let mut numbers: Vec<f64> = Vec::with_capacity(rows.len());
            for row in rows {
                let cell_val = row.get(params.column).expect("row width invariant").value();
                if let CellValue::Number(f) = cell_val {
                    numbers.push(*f);
                }
            }

            if numbers.is_empty() {
                return Err(RefineError::Expression(
                    "fill_empty: ColumnMean/ColumnMedian requires at least one numeric value in the column".into(),
                ));
            }

            let fill_num = match params.strategy {
                FillStrategy::ColumnMean => numbers.iter().sum::<f64>() / numbers.len() as f64,
                FillStrategy::ColumnMedian => {
                    numbers.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    let mid = numbers.len() / 2;
                    if numbers.len().is_multiple_of(2) {
                        (numbers[mid - 1] + numbers[mid]) / 2.0
                    } else {
                        numbers[mid]
                    }
                }
                _ => unreachable!(),
            };

            let mut result = grid.clone();
            for (row_idx, row) in rows.iter().enumerate() {
                let cell_val = row
                    .get(params.column)
                    .expect("row width invariant")
                    .value();
                if is_empty(cell_val, blank_empty) {
                    let cell = result
                        .row_mut(row_idx)
                        .expect("row index invariant")
                        .get_mut(params.column)
                        .expect("row width invariant");
                    *cell = Cell::new(CellValue::Number(fill_num));
                    filled += 1;
                }
            }
            result
        }
    };

    Ok(FillResult {
        grid: result,
        filled,
        unfilled,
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

    fn fill_params(column: usize, strategy: FillStrategy) -> FillParams {
        FillParams {
            column,
            strategy,
            treat_blank_strings_as_empty: true,
        }
    }

    #[test]
    fn fill_constant() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Null],
                vec![CellValue::string("hello")],
                vec![CellValue::Null],
            ],
        );
        let result = fill_empty(
            &grid,
            &fill_params(0, FillStrategy::Constant(CellValue::string("N/A"))),
        )
        .unwrap();
        assert_eq!(result.filled, 2);
        assert_eq!(result.unfilled, 0);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("N/A")
        );
        assert_eq!(
            result.grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("hello")
        );
        assert_eq!(
            result.grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("N/A")
        );
    }

    #[test]
    fn fill_constant_numeric() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::Null], vec![CellValue::Number(42.0)]],
        );
        let result = fill_empty(
            &grid,
            &fill_params(0, FillStrategy::Constant(CellValue::Number(0.0))),
        )
        .unwrap();
        assert_eq!(result.filled, 1);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Number(0.0)
        );
    }

    #[test]
    fn fill_down() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::string("A")],
                vec![CellValue::Null],
                vec![CellValue::Null],
                vec![CellValue::string("B")],
                vec![CellValue::Null],
            ],
        );
        let result = fill_empty(&grid, &fill_params(0, FillStrategy::FillDown)).unwrap();
        assert_eq!(result.filled, 3);
        assert_eq!(result.unfilled, 0);
        assert_eq!(
            result.grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("A")
        );
        assert_eq!(
            result.grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("A")
        );
        assert_eq!(
            result.grid.row(4).unwrap().get(0).unwrap().value(),
            &CellValue::string("B")
        );
    }

    #[test]
    fn fill_down_leading_nulls_unfilled() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Null],
                vec![CellValue::Null],
                vec![CellValue::string("A")],
            ],
        );
        let result = fill_empty(&grid, &fill_params(0, FillStrategy::FillDown)).unwrap();
        assert_eq!(result.filled, 0);
        assert_eq!(result.unfilled, 2);
    }

    #[test]
    fn fill_up() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Null],
                vec![CellValue::string("A")],
                vec![CellValue::Null],
                vec![CellValue::Null],
                vec![CellValue::string("B")],
            ],
        );
        let result = fill_empty(&grid, &fill_params(0, FillStrategy::FillUp)).unwrap();
        assert_eq!(result.filled, 3);
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("A")
        );
        assert_eq!(
            result.grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("B")
        );
        assert_eq!(
            result.grid.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::string("B")
        );
    }

    #[test]
    fn fill_up_trailing_nulls_unfilled() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::string("A")],
                vec![CellValue::Null],
                vec![CellValue::Null],
            ],
        );
        let result = fill_empty(&grid, &fill_params(0, FillStrategy::FillUp)).unwrap();
        assert_eq!(result.filled, 0);
        assert_eq!(result.unfilled, 2);
    }

    #[test]
    fn fill_interpolate() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Number(0.0)],
                vec![CellValue::Null],
                vec![CellValue::Null],
                vec![CellValue::Number(30.0)],
            ],
        );
        let result = fill_empty(&grid, &fill_params(0, FillStrategy::Interpolate)).unwrap();
        assert_eq!(result.filled, 2);
        // Row 1: 0 + (1/3) * 30 = 10
        assert_eq!(
            result.grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::Number(10.0)
        );
        // Row 2: 0 + (2/3) * 30 = 20
        assert_eq!(
            result.grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::Number(20.0)
        );
    }

    #[test]
    fn fill_interpolate_edge_extrapolation() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Null],
                vec![CellValue::Number(10.0)],
                vec![CellValue::Null],
                vec![CellValue::Number(20.0)],
                vec![CellValue::Null],
            ],
        );
        let result = fill_empty(&grid, &fill_params(0, FillStrategy::Interpolate)).unwrap();
        assert_eq!(result.filled, 3);
        // Row 0: no value before, use next value (10)
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Number(10.0)
        );
        // Row 2: midpoint of 10 and 20 = 15
        assert_eq!(
            result.grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::Number(15.0)
        );
        // Row 4: no value after, use previous value (20)
        assert_eq!(
            result.grid.row(4).unwrap().get(0).unwrap().value(),
            &CellValue::Number(20.0)
        );
    }

    #[test]
    fn fill_interpolate_no_numeric_errors() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::string("hello")], vec![CellValue::Null]],
        );
        let result = fill_empty(&grid, &fill_params(0, FillStrategy::Interpolate));
        assert!(result.is_err());
    }

    #[test]
    fn fill_column_mean() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Number(10.0)],
                vec![CellValue::Null],
                vec![CellValue::Number(20.0)],
                vec![CellValue::Null],
                vec![CellValue::Number(30.0)],
            ],
        );
        let result = fill_empty(&grid, &fill_params(0, FillStrategy::ColumnMean)).unwrap();
        assert_eq!(result.filled, 2);
        // Mean of 10, 20, 30 = 20
        assert_eq!(
            result.grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::Number(20.0)
        );
        assert_eq!(
            result.grid.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::Number(20.0)
        );
    }

    #[test]
    fn fill_column_median_odd() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Number(10.0)],
                vec![CellValue::Null],
                vec![CellValue::Number(20.0)],
                vec![CellValue::Number(30.0)],
            ],
        );
        let result = fill_empty(&grid, &fill_params(0, FillStrategy::ColumnMedian)).unwrap();
        assert_eq!(result.filled, 1);
        // Median of 10, 20, 30 = 20
        assert_eq!(
            result.grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::Number(20.0)
        );
    }

    #[test]
    fn fill_column_median_even() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Number(10.0)],
                vec![CellValue::Null],
                vec![CellValue::Number(20.0)],
                vec![CellValue::Number(30.0)],
                vec![CellValue::Number(40.0)],
            ],
        );
        let result = fill_empty(&grid, &fill_params(0, FillStrategy::ColumnMedian)).unwrap();
        assert_eq!(result.filled, 1);
        // Median of 10, 20, 30, 40 = (20+30)/2 = 25
        assert_eq!(
            result.grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::Number(25.0)
        );
    }

    #[test]
    fn fill_column_mean_no_numeric_errors() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::string("hello")], vec![CellValue::Null]],
        );
        let result = fill_empty(&grid, &fill_params(0, FillStrategy::ColumnMean));
        assert!(result.is_err());
    }

    #[test]
    fn fill_blank_strings_as_empty() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::string("  ")],
                vec![CellValue::string("hello")],
                vec![CellValue::string("")],
            ],
        );
        let result = fill_empty(
            &grid,
            &fill_params(0, FillStrategy::Constant(CellValue::string("X"))),
        )
        .unwrap();
        assert_eq!(result.filled, 2);
    }

    // fill blank strings not empty when disabled
    #[test]
    fn fill_blank_txts_not_emp_when_disabled() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::string("  ")], vec![CellValue::Null]],
        );
        let mut params = fill_params(0, FillStrategy::Constant(CellValue::string("X")));
        params.treat_blank_strings_as_empty = false;
        let result = fill_empty(&grid, &params).unwrap();
        assert_eq!(result.filled, 1); // only the null, not the whitespace string
    }

    #[test]
    fn fill_error_cells_not_empty() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Error("err".into())],
                vec![CellValue::Null],
            ],
        );
        let result = fill_empty(
            &grid,
            &fill_params(0, FillStrategy::Constant(CellValue::string("X"))),
        )
        .unwrap();
        assert_eq!(result.filled, 1); // only the null
        // Error cell unchanged
        match result.grid.row(0).unwrap().get(0).unwrap().value() {
            CellValue::Error(_) => {}
            other => panic!("expected Error, got {:?}", other),
        }
    }

    #[test]
    fn fill_column_out_of_bounds() {
        let grid = make_grid(&["val"], vec![vec![CellValue::Null]]);
        let result = fill_empty(
            &grid,
            &fill_params(5, FillStrategy::Constant(CellValue::string("X"))),
        );
        assert!(result.is_err());
    }

    #[test]
    fn fill_preserves_flagged_starred() {
        let mut grid = make_grid(
            &["val"],
            vec![vec![CellValue::Null]],
        );
        grid.row_mut(0).unwrap().set_flagged(true);
        grid.row_mut(0).unwrap().set_starred(true);
        let result = fill_empty(
            &grid,
            &fill_params(0, FillStrategy::Constant(CellValue::string("X"))),
        )
        .unwrap();
        assert!(result.grid.row(0).unwrap().flagged());
        assert!(result.grid.row(0).unwrap().starred());
    }

    #[test]
    fn fill_no_empty_cells() {
        let grid = make_grid(
            &["val"],
            vec![vec![CellValue::string("a")], vec![CellValue::string("b")]],
        );
        let result = fill_empty(
            &grid,
            &fill_params(0, FillStrategy::Constant(CellValue::string("X"))),
        )
        .unwrap();
        assert_eq!(result.filled, 0);
        assert_eq!(result.unfilled, 0);
    }

    #[test]
    fn fill_empty_grid() {
        let grid = make_grid(&["val"], vec![]);
        let result = fill_empty(
            &grid,
            &fill_params(0, FillStrategy::Constant(CellValue::string("X"))),
        )
        .unwrap();
        assert_eq!(result.filled, 0);
    }

    #[test]
    fn fill_preserves_other_columns() {
        let grid = make_grid(
            &["id", "val"],
            vec![vec![CellValue::Number(1.0), CellValue::Null]],
        );
        let result = fill_empty(
            &grid,
            &fill_params(1, FillStrategy::Constant(CellValue::string("X"))),
        )
        .unwrap();
        assert_eq!(
            result.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Number(1.0)
        );
        assert_eq!(
            result.grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("X")
        );
    }
}
