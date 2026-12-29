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
#[derive(Clone, Hash, PartialEq, Eq, Debug)]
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

/// Maximum number of matching rows returned by a single
/// [`CrossLookupIndex`] or [`cross_lookup`] query. Prevents runaway
/// allocations on highly non-unique join keys (mirrors
/// [`MAX_JOIN_OUTPUT_ROWS`]).
pub const MAX_CROSS_LOOKUP_MATCHES: usize = 10_000;

/// Reusable hash-lookup index over a single key column of another
/// [`Grid`], reusing `JoinKey` semantics (no cross-type coercion,
/// `-0.0 == 0.0`, null/error keys never match).
///
/// Designed so future GREL `cross(other_project, other_col, key)`
/// evaluation can build the index once per target grid and answer
/// per-row lookups in O(1) average time.
#[derive(Clone, Debug)]
pub struct CrossLookupIndex {
    key_column: usize,
    index: HashMap<JoinKey, Vec<usize>>,
}

impl CrossLookupIndex {
    /// Builds a lookup index over `key_column` in `grid`.
    pub fn build(grid: &Grid, key_column: usize) -> Result<Self, RefineError> {
        let width = grid.column_model().len();
        if width == 0 {
            return Err(RefineError::EmptyColumnModel);
        }
        if key_column >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: key_column,
                len: width,
            });
        }
        Ok(Self {
            key_column,
            index: build_join_index(grid, key_column),
        })
    }

    /// Returns the indexed key column index.
    pub fn key_column(&self) -> usize {
        self.key_column
    }

    /// Returns matching row indices for `key`, bounded by
    /// [`MAX_CROSS_LOOKUP_MATCHES`]. Null, error, and missing keys
    /// return an empty slice.
    pub fn lookup_row_indices(&self, key: &CellValue) -> Result<&[usize], RefineError> {
        self.lookup_row_indices_bounded(key, MAX_CROSS_LOOKUP_MATCHES)
    }

    /// Returns matching row indices for `key`, bounded by
    /// `max_matches.min(MAX_CROSS_LOOKUP_MATCHES)`. Returns an error
    /// when more rows match than the cap allows instead of silently
    /// truncating.
    pub fn lookup_row_indices_bounded(
        &self,
        key: &CellValue,
        max_matches: usize,
    ) -> Result<&[usize], RefineError> {
        let cap = max_matches.min(MAX_CROSS_LOOKUP_MATCHES);
        let Some(join_key) = JoinKey::from_value(key) else {
            return Ok(&[]);
        };
        let Some(indices) = self.index.get(&join_key) else {
            return Ok(&[]);
        };
        if indices.len() > cap {
            return Err(RefineError::Expression(format!(
                "cross_lookup: key matched {} rows, exceeding cap of {cap}",
                indices.len()
            )));
        }
        Ok(indices.as_slice())
    }

    /// Returns the cell values from `value_column` in `other` for all
    /// rows matching `key`, bounded by [`MAX_CROSS_LOOKUP_MATCHES`].
    pub fn lookup_values(
        &self,
        other: &Grid,
        key: &CellValue,
        value_column: usize,
    ) -> Result<Vec<CellValue>, RefineError> {
        let width = other.column_model().len();
        if width == 0 {
            return Err(RefineError::EmptyColumnModel);
        }
        if value_column >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: value_column,
                len: width,
            });
        }
        let indices = self.lookup_row_indices(key)?;
        let rows = other.rows();
        let mut out = Vec::with_capacity(indices.len());
        for &row_idx in indices {
            if let Some(cell) = rows.get(row_idx).and_then(|r| r.get(value_column)) {
                out.push(cell.value().clone());
            }
        }
        Ok(out)
    }
}

/// One-shot bounded cross-project hash lookup returning all values in
/// `value_column` of `other` whose `key_column` matches `key`.
///
/// For repeated lookups against the same grid, prefer building a
/// [`CrossLookupIndex`] once and calling
/// [`CrossLookupIndex::lookup_values`].
pub fn cross_lookup(
    other: &Grid,
    key_column: usize,
    value_column: usize,
    key: &CellValue,
) -> Result<Vec<CellValue>, RefineError> {
    let index = CrossLookupIndex::build(other, key_column)?;
    index.lookup_values(other, key, value_column)
}

/// Cached lookup indices and record model for one registered project.
type RecCache = (
    std::sync::Arc<[crate::grid::Record]>,
    std::sync::Arc<[usize]>,
);

#[derive(Debug, Default)]
struct CrossRegCache {
    idxs: HashMap<(String, usize), std::sync::Arc<CrossLookupIndex>>,
    recs: HashMap<String, RecCache>,
}

/// Shared registry of named project grids for GREL `cross()` lookups.
///
/// Reuses [`CrossLookupIndex`] and caches both column hash indices and
/// record models lazily so repeated lookups across 100K rows stay O(1)
/// average time per row with zero cross-type coercion (`-0.0 == 0.0`,
/// null/error keys never match).
#[derive(Clone, Debug, Default)]
pub struct CrossLookupRegistry {
    projs: HashMap<String, std::sync::Arc<Grid>>,
    cache: std::sync::Arc<std::sync::Mutex<CrossRegCache>>,
}

fn err_proj_missing(proj_name: &str) -> RefineError {
    if proj_name.is_empty() {
        RefineError::Expression("cross: target project name is required".to_string())
    } else {
        RefineError::Expression(format!(
            "cross: project {proj_name:?} not found in registry"
        ))
    }
}

impl CrossLookupRegistry {
    /// Creates an empty project lookup registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or replaces a project grid under `proj_name`, clearing
    /// any cached indices/records for that project name.
    pub fn register(
        &mut self,
        proj_name: impl Into<String>,
        grid: impl Into<std::sync::Arc<Grid>>,
    ) {
        let name = proj_name.into();
        let grid = grid.into();
        if let Ok(mut guard) = self.cache.lock() {
            guard.idxs.retain(|(p, _), _| p != &name);
            guard.recs.remove(&name);
        }
        self.projs.insert(name, grid);
    }

    /// Registers the current grid under the internal empty-name self-join slot.
    pub(crate) fn register_self(&mut self, grid: std::sync::Arc<Grid>) {
        if let Ok(mut guard) = self.cache.lock() {
            guard.idxs.retain(|(p, _), _| !p.is_empty());
            guard.recs.remove("");
        }
        self.projs.insert(String::new(), grid);
    }

    /// Removes `proj_name` from the registry and clears its cached indices/records.
    pub fn unregister(&mut self, proj_name: &str) -> bool {
        if let Ok(mut guard) = self.cache.lock() {
            guard.idxs.retain(|(p, _), _| p != proj_name);
            guard.recs.remove(proj_name);
        }
        self.projs.remove(proj_name).is_some()
    }

    /// Returns a sorted list of registered project names (excluding internal self slot).
    pub fn project_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .projs
            .keys()
            .filter(|k| !k.is_empty())
            .map(String::as_str)
            .collect();
        names.sort_unstable();
        names
    }

    /// Returns the column names of `proj_name`, if registered.
    pub fn column_names(&self, proj_name: &str) -> Option<&[String]> {
        self.projs
            .get(proj_name)
            .map(|g| g.column_model().names())
    }

    /// Returns whether `proj_name` is registered.
    pub fn contains(&self, proj_name: &str) -> bool {
        self.projs.contains_key(proj_name)
    }

    /// Returns the number of registered projects.
    pub fn len(&self) -> usize {
        self.projs.len()
    }

    /// Returns `true` if no projects are registered.
    pub fn is_empty(&self) -> bool {
        self.projs.is_empty()
    }

    /// Returns the registered grid for `proj_name`, if present.
    pub fn grid(&self, proj_name: &str) -> Option<&std::sync::Arc<Grid>> {
        self.projs.get(proj_name)
    }

    /// Resolves `col_name` (or the key column when empty) and returns a
    /// cached [`CrossLookupIndex`] for `(proj_name, col_idx)`.
    fn get_or_build_idx(
        &self,
        proj_name: &str,
        col_name: &str,
    ) -> Result<(std::sync::Arc<Grid>, std::sync::Arc<CrossLookupIndex>), RefineError> {
        let grid = self
            .projs
            .get(proj_name)
            .ok_or_else(|| err_proj_missing(proj_name))?;
        let col_idx = if col_name.is_empty() {
            grid.column_model().key_column_index()
        } else {
            grid.column_model().index_of(col_name).map_err(|_| {
                RefineError::Expression(format!(
                    "cross: column {col_name:?} not found in project {proj_name:?}"
                ))
            })?
        };
        let key = (proj_name.to_string(), col_idx);
        if let Ok(guard) = self.cache.lock() {
            if let Some(idx) = guard.idxs.get(&key) {
                return Ok((std::sync::Arc::clone(grid), std::sync::Arc::clone(idx)));
            }
        }
        let built = std::sync::Arc::new(CrossLookupIndex::build(grid, col_idx)?);
        if let Ok(mut guard) = self.cache.lock() {
            let entry = guard
                .idxs
                .entry(key)
                .or_insert_with(|| std::sync::Arc::clone(&built));
            return Ok((std::sync::Arc::clone(grid), std::sync::Arc::clone(entry)));
        }
        Ok((std::sync::Arc::clone(grid), built))
    }

    /// Looks up matching row indices for `key` in `col_name` of
    /// `proj_name` (using the project's key column when `col_name` is
    /// empty).
    pub fn lookup_row_indices(
        &self,
        proj_name: &str,
        col_name: &str,
        key: &CellValue,
    ) -> Result<(std::sync::Arc<Grid>, Vec<usize>), RefineError> {
        let (grid, idx) = self.get_or_build_idx(proj_name, col_name)?;
        let idxs = idx.lookup_row_indices(key)?.to_vec();
        Ok((grid, idxs))
    }

    /// Looks up matching row indices together with the target project's
    /// lazily cached record model for building GREL `row` maps.
    pub fn lookup_with_records(
        &self,
        proj_name: &str,
        col_name: &str,
        key: &CellValue,
    ) -> Result<(std::sync::Arc<Grid>, Vec<usize>, RecCache), RefineError> {
        let (grid, idxs) = self.lookup_row_indices(proj_name, col_name, key)?;
        if idxs.is_empty() {
            return Ok((
                grid,
                idxs,
                (std::sync::Arc::from([]), std::sync::Arc::from([])),
            ));
        }
        if let Ok(guard) = self.cache.lock() {
            if let Some((recs, row_rec_idxs)) = guard.recs.get(proj_name) {
                return Ok((
                    grid,
                    idxs,
                    (std::sync::Arc::clone(recs), std::sync::Arc::clone(row_rec_idxs)),
                ));
            }
        }
        let recs: std::sync::Arc<[crate::grid::Record]> = grid.records().into();
        let row_rec_idxs: std::sync::Arc<[usize]> = grid.row_record_indices().into();
        if let Ok(mut guard) = self.cache.lock() {
            let entry = guard
                .recs
                .entry(proj_name.to_string())
                .or_insert_with(|| (std::sync::Arc::clone(&recs), std::sync::Arc::clone(&row_rec_idxs)));
            return Ok((
                grid,
                idxs,
                (std::sync::Arc::clone(&entry.0), std::sync::Arc::clone(&entry.1)),
            ));
        }
        Ok((grid, idxs, (recs, row_rec_idxs)))
    }

    /// Looks up values from `val_col_name` in rows of `proj_name` where
    /// `key_col_name` matches `key`.
    pub fn lookup_values(
        &self,
        proj_name: &str,
        key_col_name: &str,
        val_col_name: &str,
        key: &CellValue,
    ) -> Result<Vec<CellValue>, RefineError> {
        let (grid, idx) = self.get_or_build_idx(proj_name, key_col_name)?;
        let val_col = grid.column_model().index_of(val_col_name).map_err(|_| {
            RefineError::Expression(format!(
                "cross: column {val_col_name:?} not found in project {proj_name:?}"
            ))
        })?;
        idx.lookup_values(&grid, key, val_col)
    }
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

    // empty right grid inner join returns empty
    #[test]
    fn emp_right_grid_inner_join_ret_emp() {
        let left = make_grid(
            &["id", "name"],
            vec![vec![CellValue::Number(1.0), CellValue::string("alice")]],
        );
        let right = make_grid(&["id", "dept"], vec![]);
        let result = cross_grid_join(&left, &right, &default_params(0, 0, JoinType::Inner)).unwrap();
        assert_eq!(result.len(), 0);
    }

    // empty right grid left join keeps left rows
    #[test]
    fn emp_right_grid_left_join_keeps_left_rows() {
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

    // cross lookup matches single and multiple rows
    #[test]
    fn cross_lookup_match_single_and_multi_rows() {
        let other = make_grid(
            &["id", "label"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("alpha")],
                vec![CellValue::Number(2.0), CellValue::string("beta")],
                vec![CellValue::Number(1.0), CellValue::string("gamma")],
            ],
        );
        let vals = cross_lookup(&other, 0, 1, &CellValue::Number(1.0)).unwrap();
        assert_eq!(
            vals,
            vec![CellValue::string("alpha"), CellValue::string("gamma")]
        );
        let single = cross_lookup(&other, 0, 1, &CellValue::Number(2.0)).unwrap();
        assert_eq!(single, vec![CellValue::string("beta")]);
        let miss = cross_lookup(&other, 0, 1, &CellValue::Number(99.0)).unwrap();
        assert!(miss.is_empty());
    }

    #[test]
    fn cross_lookup_reuses_join_key_semantics() {
        let other = make_grid(
            &["key", "val"],
            vec![
                vec![CellValue::Number(0.0), CellValue::string("zero")],
                vec![CellValue::Number(1.0), CellValue::string("num_one")],
                vec![CellValue::Null, CellValue::string("null_row")],
                vec![CellValue::Error("e".into()), CellValue::string("err_row")],
                vec![CellValue::Boolean(true), CellValue::string("yes")],
                vec![
                    CellValue::Date("2025-05-01T00:00:00Z".into()),
                    CellValue::string("may"),
                ],
            ],
        );
        let idx = CrossLookupIndex::build(&other, 0).unwrap();
        assert_eq!(idx.key_column(), 0);
        // -0.0 matches 0.0
        assert_eq!(
            idx.lookup_values(&other, &CellValue::Number(-0.0), 1)
                .unwrap(),
            vec![CellValue::string("zero")]
        );
        // No cross-type coercion ("1" != 1.0)
        assert!(idx
            .lookup_values(&other, &CellValue::string("1"), 1)
            .unwrap()
            .is_empty());
        // Null and error keys never match
        assert!(idx
            .lookup_values(&other, &CellValue::Null, 1)
            .unwrap()
            .is_empty());
        assert!(idx
            .lookup_values(&other, &CellValue::Error("e".into()), 1)
            .unwrap()
            .is_empty());
        // Boolean and date match
        assert_eq!(
            idx.lookup_values(&other, &CellValue::Boolean(true), 1)
                .unwrap(),
            vec![CellValue::string("yes")]
        );
        assert_eq!(
            idx.lookup_values(
                &other,
                &CellValue::Date("2025-05-01T00:00:00Z".into()),
                1
            )
            .unwrap(),
            vec![CellValue::string("may")]
        );
    }

    // cross lookup enforces match cap and column bounds
    #[test]
    fn cross_lookup_enforces_match_cap_col() {
        let other = make_grid(
            &["k", "v"],
            vec![
                vec![CellValue::string("dup"), CellValue::string("a")],
                vec![CellValue::string("dup"), CellValue::string("b")],
                vec![CellValue::string("dup"), CellValue::string("c")],
            ],
        );
        assert_eq!(MAX_CROSS_LOOKUP_MATCHES, 10_000);
        let idx = CrossLookupIndex::build(&other, 0).unwrap();
        let ok = idx
            .lookup_row_indices_bounded(&CellValue::string("dup"), 3)
            .unwrap();
        assert_eq!(ok, &[0, 1, 2]);
        let err = idx
            .lookup_row_indices_bounded(&CellValue::string("dup"), 2)
            .unwrap_err();
        assert!(
            matches!(&err, RefineError::Expression(m) if m.contains("exceeding cap of 2")),
            "unexpected: {err:?}"
        );
        assert!(matches!(
            CrossLookupIndex::build(&other, 5),
            Err(RefineError::ColumnIndexOutOfBounds { index: 5, len: 2 })
        ));
        assert!(matches!(
            idx.lookup_values(&other, &CellValue::string("dup"), 5),
            Err(RefineError::ColumnIndexOutOfBounds { index: 5, len: 2 })
        ));
    }

    // cross registry hits multi-matches misses and errors
    #[test]
    fn cross_reg_hit_multi_miss_and_err() {
        let authors = make_grid(
            &["id", "name"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("Ada")],
                vec![CellValue::Number(2.0), CellValue::string("Grace")],
                vec![CellValue::Number(1.0), CellValue::string("Alan")],
            ],
        );
        let mut reg = CrossLookupRegistry::new();
        assert!(reg.is_empty());
        reg.register("Authors", authors);
        assert_eq!(reg.len(), 1);
        assert!(reg.contains("Authors"));
        assert!(reg.grid("Authors").is_some());

        // Multi-match and single-match hits.
        assert_eq!(
            reg.lookup_values("Authors", "id", "name", &CellValue::Number(1.0))
                .unwrap(),
            vec![CellValue::string("Ada"), CellValue::string("Alan")]
        );
        // Empty key column defaults to project's key column (id).
        assert_eq!(
            reg.lookup_values("Authors", "", "name", &CellValue::Number(2.0))
                .unwrap(),
            vec![CellValue::string("Grace")]
        );
        // Miss returns empty.
        assert!(reg
            .lookup_values("Authors", "id", "name", &CellValue::Number(99.0))
            .unwrap()
            .is_empty());
        // Missing project and missing column return clear errors.
        let err = reg
            .lookup_row_indices("Unknown", "id", &CellValue::Number(1.0))
            .unwrap_err();
        assert!(matches!(err, RefineError::Expression(m) if m.contains("Unknown")));
        let err = reg
            .lookup_row_indices("", "id", &CellValue::Number(1.0))
            .unwrap_err();
        assert!(matches!(err, RefineError::Expression(m) if m.contains("required")));
        let err = reg
            .lookup_row_indices("Authors", "missing", &CellValue::Number(1.0))
            .unwrap_err();
        assert!(matches!(err, RefineError::Expression(m) if m.contains("missing")));
    }

    // cross registry invalidates cache on replace
    #[test]
    fn cross_reg_replaces_and_clears_cache() {
        let g1 = make_grid(
            &["id", "val"],
            vec![vec![CellValue::string("a"), CellValue::string("old")]],
        );
        let g2 = make_grid(
            &["id", "val"],
            vec![vec![CellValue::string("a"), CellValue::string("new")]],
        );
        let mut reg = CrossLookupRegistry::new();
        reg.register("P", g1);
        assert_eq!(
            reg.lookup_values("P", "id", "val", &CellValue::string("a"))
                .unwrap(),
            vec![CellValue::string("old")]
        );
        let (_, idxs, (recs, _)) = reg
            .lookup_with_records("P", "id", &CellValue::string("a"))
            .unwrap();
        assert_eq!(idxs, vec![0]);
        assert_eq!(recs.len(), 1);

        reg.register("P", g2);
        assert_eq!(
            reg.lookup_values("P", "id", "val", &CellValue::string("a"))
                .unwrap(),
            vec![CellValue::string("new")]
        );
    }

    // Tests registry listing, column introspection, and unregister cleanup.
    #[test]
    fn reg_helpers_and_unregister() {
        let mut reg = CrossLookupRegistry::new();
        reg.register("Beta", make_grid(&["id", "name"], vec![]));
        reg.register("Alpha", make_grid(&["k"], vec![]));
        assert_eq!(reg.project_names(), vec!["Alpha", "Beta"]);
        assert_eq!(
            reg.column_names("Beta"),
            Some(["id".to_string(), "name".to_string()].as_slice())
        );
        assert_eq!(reg.column_names("Missing"), None);
        assert!(reg.unregister("Alpha"));
        assert!(!reg.unregister("Alpha"));
        assert_eq!(reg.project_names(), vec!["Beta"]);
    }
}
