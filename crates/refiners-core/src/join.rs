//! Cross-grid join: combine two grids on a shared key column.
//!
//! OpenRefine has no native cross-project join — its closest analog is
//! the "add columns from reconciled values" data-extension feature
//! ([`crate::data_extend`]), which fetches extra properties for
//! already-reconciled cells from an external service. This module goes
//! beyond parity: it performs a SQL-style join between two in-memory
//! [`Grid`] values on a pair of key columns, producing a new grid that
//! carries columns from both sides.
//!
//! # Join semantics
//!
//! - **Inner**: only rows whose key matches on both sides appear.
//! - **Left**: all left rows appear; unmatched left rows get nulls in
//!   the right-side columns.
//! - **Right**: all right rows appear; unmatched right rows get nulls
//!   in the left-side columns.
//! - **FullOuter**: matched rows plus unmatched rows from both sides.
//!
//! Null and error key values never match anything (SQL semantics) —
//! two nulls do not join to each other.
//!
//! # Key equality
//!
//! Keys are compared by variant and inner value: `String("a")` matches
//! only `String("a")`, `Number(1.0)` matches only `Number(1.0)` (with
//! `-0.0` normalized to `0.0`), etc. No cross-type coercion is
//! performed — `String("1")` does not match `Number(1.0)`. This is
//! stricter than SQL but predictable for data-cleaning workflows.
//!
//! # Column naming
//!
//! The result grid carries all columns from both sides. Right-side
//! column names may collide with left-side names; the caller can
//! supply a `right_column_prefix` (e.g. `"right_"`) to disambiguate.
//! Without a prefix, colliding names are suffixed with ` 2`, ` 3`,
//! etc. (via [`crate::transforms::unique_column_name`]).
//!
//! # Row metadata
//!
//! Flagged/starred state is preserved from the left row for matched
//! and left-only rows, and from the right row for right-only rows.
//! Recon and data-extension data on cells are preserved as-is.
//!
//! # Deviations from SQL
//!
//! - No multi-column join keys (single key column per side).
//! - No cross-type key coercion.
//! - Null keys never match (same as SQL, but stated explicitly).
//! - The right key column is included in the output (unlike some
//!   ORM-style joins that drop it); callers can remove it afterwards
//!   with [`crate::transforms::remove_columns`].

use crate::cell::Cell;
use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::row::Row;
use crate::transforms::unique_column_name;
use crate::value::CellValue;
use std::collections::HashMap;

/// The type of cross-grid join to perform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinType {
    /// Only rows with matching keys on both sides.
    Inner,
    /// All left rows, plus matched right columns (nulls if no match).
    Left,
    /// All right rows, plus matched left columns (nulls if no match).
    Right,
    /// All rows from both sides, matched where possible.
    FullOuter,
}

/// Parameters for [`cross_grid_join`].
#[derive(Clone, Debug)]
pub struct CrossGridJoinParams {
    /// Index of the join key column in the left grid.
    pub left_key_column: usize,
    /// Index of the join key column in the right grid.
    pub right_key_column: usize,
    /// The join type.
    pub join_type: JoinType,
    /// Optional prefix prepended to all right-side column names in the
    /// output (e.g. `"right_"`). When `None`, colliding names are
    /// disambiguated with numeric suffixes.
    pub right_column_prefix: Option<String>,
}

/// A hashable join key derived from a [`CellValue`].
///
/// Null and error values are never indexed — they do not participate
/// in joins (SQL semantics). Number keys use `f64::to_bits()` with
/// `-0.0` normalized to `0.0` so that `-0.0 == 0.0` for join purposes.
#[derive(Hash, PartialEq, Eq, Debug)]
enum JoinKey {
    String(String),
    Number(u64),
    Boolean(bool),
    Date(String),
}

impl JoinKey {
    /// Extracts a join key from a cell value, returning `None` for
    /// null and error values (which never match).
    fn from_value(value: &CellValue) -> Option<Self> {
        match value {
            CellValue::Null | CellValue::Error(_) => None,
            CellValue::String(s) => Some(JoinKey::String(s.clone())),
            CellValue::Number(f) => {
                let normalized = if *f == 0.0 { 0.0f64 } else { *f };
                Some(JoinKey::Number(normalized.to_bits()))
            }
            CellValue::Boolean(b) => Some(JoinKey::Boolean(*b)),
            CellValue::Date(s) => Some(JoinKey::Date(s.clone())),
        }
    }
}

/// Builds a hash index mapping join key values to the row indices in
/// `grid` that carry that key in `key_column`.
fn build_join_index(grid: &Grid, key_column: usize) -> HashMap<JoinKey, Vec<usize>> {
    let mut index: HashMap<JoinKey, Vec<usize>> = HashMap::new();
    for (row_idx, row) in grid.rows().iter().enumerate() {
        if let Some(cell) = row.get(key_column) {
            if let Some(key) = JoinKey::from_value(cell.value()) {
                index.entry(key).or_default().push(row_idx);
            }
        }
    }
    index
}

/// Computes the output column names for the join result.
///
/// Left columns keep their original names. Right columns get the
/// optional prefix, then are disambiguated against all names taken so
/// far using [`unique_column_name`].
fn compute_output_columns(
    left: &ColumnModel,
    right: &ColumnModel,
    prefix: Option<&str>,
) -> Result<Vec<String>, RefineError> {
    let mut names: Vec<String> = left.names().to_vec();
    for right_name in right.names() {
        let base = match prefix {
            Some(p) => format!("{}{}", p, right_name),
            None => right_name.clone(),
        };
        let unique = unique_column_name(&base, &names);
        names.push(unique);
    }
    Ok(names)
}

/// Builds a combined row from a left row and an optional right row.
///
/// When `right_row` is `None`, the right-side cells are all null.
/// Flagged/starred state comes from the left row when present,
/// otherwise from the right row.
fn combine_rows(
    left_row: Option<&Row>,
    right_row: Option<&Row>,
    left_width: usize,
    right_width: usize,
) -> Row {
    let mut cells: Vec<Cell> = Vec::with_capacity(left_width + right_width);

    match left_row {
        Some(lr) => cells.extend(lr.cells().iter().cloned()),
        None => cells.extend((0..left_width).map(|_| Cell::null())),
    }
    match right_row {
        Some(rr) => cells.extend(rr.cells().iter().cloned()),
        None => cells.extend((0..right_width).map(|_| Cell::null())),
    }

    let mut row = Row::new(cells);
    // Preserve flagged/starred from whichever side has a real row.
    // Left takes precedence for matched rows.
    if let Some(lr) = left_row {
        row.set_flagged(lr.flagged());
        row.set_starred(lr.starred());
    } else if let Some(rr) = right_row {
        row.set_flagged(rr.flagged());
        row.set_starred(rr.starred());
    }
    row
}

/// Maximum number of output rows from a cross-grid join. Prevents
/// memory amplification from cross-product explosions (e.g., joining
/// two 10K-row grids on a non-unique key produces 100M rows).
/// Exceeding this returns a clean error, not a panic or OOM.
pub const MAX_JOIN_OUTPUT_ROWS: usize = 1_000_000;

/// Performs a cross-grid join between `left` and `right` on the
/// specified key columns.
///
/// Returns a new [`Grid`] containing the joined rows. The input grids
/// are not modified.
///
/// # Errors
///
/// - [`RefineError::ColumnIndexOutOfBounds`] if either key column
///   index is out of range for its grid.
/// - [`RefineError::EmptyColumnModel`] if either grid has no columns.
/// - [`RefineError::DuplicateColumnName`] if the output column names
///   cannot be made unique (should not happen with the suffix
///   strategy, but checked defensively).
/// - [`RefineError::Expression`] if the output would exceed
///   [`MAX_JOIN_OUTPUT_ROWS`] (cross-product explosion guard).
///
/// # Example
///
/// ```ignore
/// let params = CrossGridJoinParams {
///     left_key_column: 0,
///     right_key_column: 0,
///     join_type: JoinType::Left,
///     right_column_prefix: Some("author_".into()),
/// };
/// let joined = cross_grid_join(&books, &authors, &params)?;
/// ```
pub fn cross_grid_join(
    left: &Grid,
    right: &Grid,
    params: &CrossGridJoinParams,
) -> Result<Grid, RefineError> {
    let left_width = left.column_model().len();
    let right_width = right.column_model().len();

    if left_width == 0 || right_width == 0 {
        return Err(RefineError::EmptyColumnModel);
    }
    if params.left_key_column >= left_width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.left_key_column,
            len: left_width,
        });
    }
    if params.right_key_column >= right_width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.right_key_column,
            len: right_width,
        });
    }

    let out_columns = compute_output_columns(
        left.column_model(),
        right.column_model(),
        params.right_column_prefix.as_deref(),
    )?;
    let out_column_model = ColumnModel::new(out_columns)?;

    let right_index = build_join_index(right, params.right_key_column);
    let left_rows = left.rows();
    let right_rows = right.rows();

    let mut out_rows: Vec<Row> = Vec::new();
    let mut matched_right: Vec<bool> = vec![false; right_rows.len()];

    // Helper: push a row, enforcing the output cap.
    macro_rules! push_capped {
        ($row:expr) => {
            if out_rows.len() >= MAX_JOIN_OUTPUT_ROWS {
                return Err(RefineError::Expression(format!(
                    "cross_grid_join: output exceeds MAX_JOIN_OUTPUT_ROWS ({}) — possible cross-product explosion; filter inputs first",
                    MAX_JOIN_OUTPUT_ROWS
                )));
            }
            out_rows.push($row);
        };
    }

    // Step 1: iterate left rows, emit matched and (depending on type)
    // unmatched left rows.
    for left_row in left_rows {
        let key = left_row
            .get(params.left_key_column)
            .and_then(|c| JoinKey::from_value(c.value()));

        match key {
            Some(k) => {
                if let Some(right_indices) = right_index.get(&k) {
                    for &ri in right_indices {
                        matched_right[ri] = true;
                        push_capped!(combine_rows(
                            Some(left_row),
                            Some(&right_rows[ri]),
                            left_width,
                            right_width,
                        ));
                    }
                } else {
                    // No match on the right side.
                    match params.join_type {
                        JoinType::Left | JoinType::FullOuter => {
                            push_capped!(combine_rows(
                                Some(left_row),
                                None,
                                left_width,
                                right_width,
                            ));
                        }
                        JoinType::Inner | JoinType::Right => {}
                    }
                }
            }
            None => {
                // Null/error key never matches.
                match params.join_type {
                    JoinType::Left | JoinType::FullOuter => {
                        push_capped!(combine_rows(
                            Some(left_row),
                            None,
                            left_width,
                            right_width,
                        ));
                    }
                    JoinType::Inner | JoinType::Right => {}
                }
            }
        }
    }

    // Step 2: for Right and FullOuter, emit unmatched right rows.
    if matches!(params.join_type, JoinType::Right | JoinType::FullOuter) {
        for (ri, right_row) in right_rows.iter().enumerate() {
            if !matched_right[ri] {
                push_capped!(combine_rows(None, Some(right_row), left_width, right_width));
            }
        }
    }

    let mut result = Grid::with_rows(out_column_model, out_rows)?;
    result.set_mode(left.mode());
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::CellValue;

    fn make_grid(names: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap();
        let grid_rows: Vec<Row> = rows
            .into_iter()
            .map(Row::from_values)
            .collect();
        Grid::with_rows(cm, grid_rows).unwrap()
    }

    fn default_params(left_key: usize, right_key: usize, jt: JoinType) -> CrossGridJoinParams {
        CrossGridJoinParams {
            left_key_column: left_key,
            right_key_column: right_key,
            join_type: jt,
            right_column_prefix: None,
        }
    }

    #[test]
    fn inner_join_matches_single_rows() {
        let left = make_grid(
            &["id", "name"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("alice")],
                vec![CellValue::Number(2.0), CellValue::string("bob")],
                vec![CellValue::Number(3.0), CellValue::string("carol")],
            ],
        );
        let right = make_grid(
            &["id", "dept"],
            vec![
                vec![CellValue::Number(2.0), CellValue::string("eng")],
                vec![CellValue::Number(3.0), CellValue::string("sales")],
            ],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result.column_model().len(), 4);
        // Row 0: bob + eng
        assert_eq!(result.row(0).unwrap().get(1).unwrap().value(), &CellValue::string("bob"));
        assert_eq!(result.row(0).unwrap().get(3).unwrap().value(), &CellValue::string("eng"));
        // Row 1: carol + sales
        assert_eq!(result.row(1).unwrap().get(1).unwrap().value(), &CellValue::string("carol"));
        assert_eq!(result.row(1).unwrap().get(3).unwrap().value(), &CellValue::string("sales"));
    }

    #[test]
    fn left_join_keeps_unmatched_left_rows() {
        let left = make_grid(
            &["id", "name"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("alice")],
                vec![CellValue::Number(2.0), CellValue::string("bob")],
            ],
        );
        let right = make_grid(
            &["id", "dept"],
            vec![vec![CellValue::Number(1.0), CellValue::string("hr")]],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Left)).unwrap();
        assert_eq!(result.len(), 2);
        // Row 0: alice + hr (matched)
        assert_eq!(result.row(0).unwrap().get(3).unwrap().value(), &CellValue::string("hr"));
        // Row 1: bob + null (unmatched)
        assert_eq!(result.row(1).unwrap().get(1).unwrap().value(), &CellValue::string("bob"));
        assert_eq!(result.row(1).unwrap().get(3).unwrap().value(), &CellValue::Null);
    }

    #[test]
    fn right_join_keeps_unmatched_right_rows() {
        let left = make_grid(
            &["id", "name"],
            vec![vec![CellValue::Number(1.0), CellValue::string("alice")]],
        );
        let right = make_grid(
            &["id", "dept"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("hr")],
                vec![CellValue::Number(2.0), CellValue::string("eng")],
            ],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Right)).unwrap();
        assert_eq!(result.len(), 2);
        // Row 0: alice + hr (matched)
        assert_eq!(result.row(0).unwrap().get(1).unwrap().value(), &CellValue::string("alice"));
        // Row 1: null + eng (unmatched right)
        assert_eq!(result.row(1).unwrap().get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(result.row(1).unwrap().get(3).unwrap().value(), &CellValue::string("eng"));
    }

    #[test]
    fn full_outer_join_keeps_all_rows() {
        let left = make_grid(
            &["id", "name"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("alice")],
                vec![CellValue::Number(2.0), CellValue::string("bob")],
            ],
        );
        let right = make_grid(
            &["id", "dept"],
            vec![
                vec![CellValue::Number(2.0), CellValue::string("eng")],
                vec![CellValue::Number(3.0), CellValue::string("sales")],
            ],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::FullOuter)).unwrap();
        assert_eq!(result.len(), 3);
        // alice (left only), bob+eng (matched), sales (right only)
        assert_eq!(result.row(0).unwrap().get(1).unwrap().value(), &CellValue::string("alice"));
        assert_eq!(result.row(0).unwrap().get(3).unwrap().value(), &CellValue::Null);
        assert_eq!(result.row(1).unwrap().get(1).unwrap().value(), &CellValue::string("bob"));
        assert_eq!(result.row(1).unwrap().get(3).unwrap().value(), &CellValue::string("eng"));
        assert_eq!(result.row(2).unwrap().get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(result.row(2).unwrap().get(3).unwrap().value(), &CellValue::string("sales"));
    }

    #[test]
    fn one_to_many_join_produces_multiple_rows() {
        let left = make_grid(
            &["id", "name"],
            vec![vec![CellValue::Number(1.0), CellValue::string("alice")]],
        );
        let right = make_grid(
            &["id", "order"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("widget")],
                vec![CellValue::Number(1.0), CellValue::string("gadget")],
                vec![CellValue::Number(1.0), CellValue::string("doohickey")],
            ],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        assert_eq!(result.len(), 3);
        assert_eq!(result.row(0).unwrap().get(3).unwrap().value(), &CellValue::string("widget"));
        assert_eq!(result.row(1).unwrap().get(3).unwrap().value(), &CellValue::string("gadget"));
        assert_eq!(result.row(2).unwrap().get(3).unwrap().value(), &CellValue::string("doohickey"));
    }

    #[test]
    fn null_keys_never_match() {
        let left = make_grid(
            &["id", "name"],
            vec![
                vec![CellValue::Null, CellValue::string("alice")],
                vec![CellValue::Number(1.0), CellValue::string("bob")],
            ],
        );
        let right = make_grid(
            &["id", "dept"],
            vec![
                vec![CellValue::Null, CellValue::string("hr")],
                vec![CellValue::Number(1.0), CellValue::string("eng")],
            ],
        );
        // Inner join: only bob+eng match. Null=null does NOT match.
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result.row(0).unwrap().get(1).unwrap().value(), &CellValue::string("bob"));

        // Full outer: all 4 rows (2 left + 2 right, no matches for nulls)
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::FullOuter)).unwrap();
        assert_eq!(result.len(), 3); // alice(null left), bob+eng(matched), hr(null right)
    }

    #[test]
    fn string_and_number_keys_are_distinct() {
        let left = make_grid(
            &["key", "name"],
            vec![vec![CellValue::string("1"), CellValue::string("alice")]],
        );
        let right = make_grid(
            &["key", "dept"],
            vec![vec![CellValue::Number(1.0), CellValue::string("eng")]],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        assert_eq!(result.len(), 0); // "1" != 1.0
    }

    #[test]
    fn negative_zero_matches_positive_zero() {
        let left = make_grid(
            &["key", "name"],
            vec![vec![CellValue::Number(-0.0), CellValue::string("alice")]],
        );
        let right = make_grid(
            &["key", "dept"],
            vec![vec![CellValue::Number(0.0), CellValue::string("eng")]],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn column_name_collision_gets_suffix() {
        let left = make_grid(
            &["id", "value"],
            vec![vec![CellValue::Number(1.0), CellValue::string("left_val")]],
        );
        let right = make_grid(
            &["id", "value"],
            vec![vec![CellValue::Number(1.0), CellValue::string("right_val")]],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        let names: Vec<&str> = result.column_model().names().iter().map(|s| s.as_str()).collect();
        assert_eq!(names, vec!["id", "value", "id 2", "value 2"]);
    }

    #[test]
    fn column_prefix_avoids_collision() {
        let left = make_grid(
            &["id", "value"],
            vec![vec![CellValue::Number(1.0), CellValue::string("left_val")]],
        );
        let right = make_grid(
            &["id", "value"],
            vec![vec![CellValue::Number(1.0), CellValue::string("right_val")]],
        );
        let mut params = default_params(0, 0, JoinType::Inner);
        params.right_column_prefix = Some("r_".into());
        let result = cross_grid_join(&left, &right, &params).unwrap();
        let names: Vec<&str> = result.column_model().names().iter().map(|s| s.as_str()).collect();
        assert_eq!(names, vec!["id", "value", "r_id", "r_value"]);
    }

    #[test]
    fn flagged_starred_preserved_from_left() {
        let left = make_grid(
            &["id", "name"],
            vec![vec![CellValue::Number(1.0), CellValue::string("alice")]],
        );
        // Manually flag and star the left row
        let mut left = left;
        left.row_mut(0).unwrap().set_flagged(true);
        left.row_mut(0).unwrap().set_starred(true);

        let right = make_grid(
            &["id", "dept"],
            vec![vec![CellValue::Number(1.0), CellValue::string("eng")]],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        assert!(result.row(0).unwrap().flagged());
        assert!(result.row(0).unwrap().starred());
    }

    #[test]
    fn error_key_never_matches() {
        let left = make_grid(
            &["key", "name"],
            vec![vec![CellValue::Error("bad".into()), CellValue::string("alice")]],
        );
        let right = make_grid(
            &["key", "dept"],
            vec![vec![CellValue::Error("bad".into()), CellValue::string("eng")]],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        assert_eq!(result.len(), 0);
    }

    #[test]
    fn empty_right_grid_inner_join_returns_empty() {
        let left = make_grid(
            &["id", "name"],
            vec![vec![CellValue::Number(1.0), CellValue::string("alice")]],
        );
        let right = make_grid(&["id", "dept"], vec![]);
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        assert_eq!(result.len(), 0);
    }

    #[test]
    fn empty_right_grid_left_join_keeps_left_rows() {
        let left = make_grid(
            &["id", "name"],
            vec![vec![CellValue::Number(1.0), CellValue::string("alice")]],
        );
        let right = make_grid(&["id", "dept"], vec![]);
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Left)).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result.row(0).unwrap().get(1).unwrap().value(), &CellValue::string("alice"));
        assert_eq!(result.row(0).unwrap().get(3).unwrap().value(), &CellValue::Null);
    }

    #[test]
    fn key_column_out_of_bounds_errors() {
        let left = make_grid(&["id"], vec![vec![CellValue::Number(1.0)]]);
        let right = make_grid(&["id"], vec![vec![CellValue::Number(1.0)]]);
        let result = cross_grid_join(&left, &right, &default_params(5, 0, JoinType::Inner));
        assert!(result.is_err());
        let result = cross_grid_join(&left, &right, &default_params(0, 5, JoinType::Inner));
        assert!(result.is_err());
    }

    #[test]
    fn boolean_keys_match() {
        let left = make_grid(
            &["active", "name"],
            vec![vec![CellValue::Boolean(true), CellValue::string("alice")]],
        );
        let right = make_grid(
            &["active", "dept"],
            vec![vec![CellValue::Boolean(true), CellValue::string("eng")]],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn date_keys_match() {
        let left = make_grid(
            &["d", "name"],
            vec![vec![CellValue::Date("2024-01-15T00:00:00Z".into()), CellValue::string("alice")]],
        );
        let right = make_grid(
            &["d", "dept"],
            vec![vec![CellValue::Date("2024-01-15T00:00:00Z".into()), CellValue::string("eng")]],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn many_to_many_join() {
        let left = make_grid(
            &["k", "l"],
            vec![
                vec![CellValue::string("a"), CellValue::string("l1")],
                vec![CellValue::string("a"), CellValue::string("l2")],
            ],
        );
        let right = make_grid(
            &["k", "r"],
            vec![
                vec![CellValue::string("a"), CellValue::string("r1")],
                vec![CellValue::string("a"), CellValue::string("r2")],
            ],
        );
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        // 2 left rows x 2 right rows = 4 combined rows
        assert_eq!(result.len(), 4);
    }

    #[test]
    fn max_join_output_rows_constant() {
        // Verify the cap constant is exported and has the expected value
        // (MAX_JOIN_OUTPUT_ROWS = 1_000_000).
        assert_eq!(MAX_JOIN_OUTPUT_ROWS, 1_000_000);
    }
}
