//! Duplicate row detection: find rows with identical key column values.
//!
//! Beyond-parity data-cleaning feature. OpenRefine handles duplicates
//! through facets and manual star/flag workflows; this module provides
//! direct duplicate detection: given a set of key columns, find groups
//! of rows whose key values are identical across all key columns.
//!
//! # Behavior
//!
//! - Rows are grouped by their combined key values across all specified
//!   key columns. Two rows are duplicates if every key column matches.
//! - Null key values: rows where ALL key columns are null are grouped
//!   together (unlike join semantics where nulls never match). This is
//!   intentional — entirely-null rows are often accidental duplicates.
//!   Rows where SOME key columns are null are grouped by their non-null
//!   values plus the null pattern.
//! - Error cells are compared by their error message text.
//! - The first row in each duplicate group is designated the "original";
//!   subsequent rows are "duplicates".
//!
//! # Use cases
//!
//! - Find exact duplicate rows before deduplication
//! - Identify near-duplicate records sharing key identifiers
//! - Audit data entry errors (same ID, different other fields)

use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;
use std::collections::HashMap;

/// A group of rows sharing identical key column values.
#[derive(Clone, Debug)]
pub struct DuplicateGroup {
    /// The key values shared by all rows in this group, one per key
    /// column (in the order specified in [`DuplicateParams::key_columns`]).
    pub key_values: Vec<CellValue>,
    /// Indices of all rows in this group, in ascending order. The first
    /// index is the "original"; the rest are "duplicates".
    pub row_indices: Vec<usize>,
}

impl DuplicateGroup {
    /// Returns the index of the original (first) row in this group.
    pub fn original_index(&self) -> usize {
        self.row_indices[0]
    }

    /// Returns the indices of duplicate (non-original) rows.
    pub fn duplicate_indices(&self) -> &[usize] {
        &self.row_indices[1..]
    }

    /// Returns the number of duplicates (group size minus one).
    pub fn duplicate_count(&self) -> usize {
        self.row_indices.len() - 1
    }
}

/// The result of duplicate detection.
#[derive(Clone, Debug)]
pub struct DuplicateResult {
    /// Groups of duplicate rows. Only groups with 2+ rows are included.
    pub groups: Vec<DuplicateGroup>,
    /// Total number of rows that are duplicates (sum of duplicate_count
    /// across all groups).
    pub total_duplicates: usize,
    /// Total number of rows that belong to any duplicate group
    /// (including originals).
    pub total_rows_in_groups: usize,
}

/// Parameters for [`find_duplicates`].
#[derive(Clone, Debug)]
pub struct DuplicateParams {
    /// Column indices that define row identity. Rows matching on all
    /// these columns are considered duplicates. Empty means all columns
    /// are used as keys (full-row comparison).
    pub key_columns: Vec<usize>,
}

/// A hashable borrowed key derived from a cell value for duplicate
/// grouping, avoiding per-cell string allocations while scanning rows.
///
/// Unlike join keys, null IS a valid key component here — rows with
/// nulls in the same key columns are grouped together.
#[derive(Hash, PartialEq, Eq, Debug, Clone, Copy)]
enum DedupKey<'a> {
    Null,
    String(&'a str),
    Number(u64),
    Boolean(bool),
    Date(&'a str),
    Error(&'a str),
}

impl<'a> DedupKey<'a> {
    fn from_value(value: &'a CellValue) -> Self {
        match value {
            CellValue::Null => DedupKey::Null,
            CellValue::String(s) => DedupKey::String(s.as_str()),
            CellValue::Number(f) => {
                let normalized = if *f == 0.0 { 0.0f64 } else { *f };
                DedupKey::Number(normalized.to_bits())
            }
            CellValue::Boolean(b) => DedupKey::Boolean(*b),
            CellValue::Date(s) => DedupKey::Date(s.as_str()),
            CellValue::Error(e) => DedupKey::Error(e.as_str()),
        }
    }
}

/// Finds groups of duplicate rows based on key column values.
///
/// Returns a [`DuplicateResult`] containing all groups of 2+ rows that
/// share identical key values. The input grid is not modified.
///
/// # Errors
///
/// - [`RefineError::ColumnIndexOutOfBounds`] if any key column index
///   is out of range.
pub fn find_duplicates(
    grid: &Grid,
    params: &DuplicateParams,
) -> Result<DuplicateResult, RefineError> {
    let width = grid.column_model().len();

    // Validate column indices.
    for &col in &params.key_columns {
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: col,
                len: width,
            });
        }
    }

    // Determine which columns to use as keys.
    let key_columns: Vec<usize> = if params.key_columns.is_empty() {
        (0..width).collect()
    } else {
        params.key_columns.clone()
    };

    if key_columns.is_empty() {
        return Ok(DuplicateResult {
            groups: Vec::new(),
            total_duplicates: 0,
            total_rows_in_groups: 0,
        });
    }

    // Group rows by borrowed key slices; only materialize owned
    // CellValues for actual duplicate groups (2+ rows).
    let mut groups: HashMap<Vec<DedupKey<'_>>, Vec<usize>> =
        HashMap::with_capacity(grid.len());

    for (row_idx, row) in grid.rows().iter().enumerate() {
        let mut hash_key: Vec<DedupKey<'_>> = Vec::with_capacity(key_columns.len());
        for &col in &key_columns {
            let value = row.get(col).map(|c| c.value()).unwrap_or(&CellValue::Null);
            hash_key.push(DedupKey::from_value(value));
        }
        groups.entry(hash_key).or_default().push(row_idx);
    }

    // Filter to groups with 2+ rows and build the result.
    let mut result_groups: Vec<DuplicateGroup> = Vec::new();
    let mut total_duplicates = 0;
    let mut total_rows_in_groups = 0;

    for (_hash_key, mut row_indices) in groups {
        if row_indices.len() < 2 {
            continue;
        }
        row_indices.sort_unstable();
        let first_row = &grid.rows()[row_indices[0]];
        let key_values: Vec<CellValue> = key_columns
            .iter()
            .map(|&col| {
                first_row
                    .get(col)
                    .map(|c| c.value().clone())
                    .unwrap_or(CellValue::Null)
            })
            .collect();
        total_duplicates += row_indices.len() - 1;
        total_rows_in_groups += row_indices.len();
        result_groups.push(DuplicateGroup {
            key_values,
            row_indices,
        });
    }

    // Sort groups by the first row index for deterministic output.
    result_groups.sort_by_key(|g| g.row_indices[0]);

    Ok(DuplicateResult {
        groups: result_groups,
        total_duplicates,
        total_rows_in_groups,
    })
}

/// Removes duplicate rows, keeping only the first occurrence of each
/// group. Returns a new [`Grid`] with duplicates removed.
///
/// Row metadata (flagged/starred) of kept rows is preserved. The
/// column model and grid mode are carried over.
///
/// # Errors
///
/// Same as [`find_duplicates`].
pub fn deduplicate(
    grid: &Grid,
    params: &DuplicateParams,
) -> Result<Grid, RefineError> {
    let result = find_duplicates(grid, params)?;

    if result.total_duplicates == 0 {
        return Ok(grid.clone());
    }

    // Build a pre-sized set of duplicate row indices for O(1) lookup.
    let mut remove_set: std::collections::HashSet<usize> =
        std::collections::HashSet::with_capacity(result.total_duplicates);
    for group in &result.groups {
        remove_set.extend(group.duplicate_indices().iter().copied());
    }

    let mut new_rows: Vec<crate::row::Row> =
        Vec::with_capacity(grid.len().saturating_sub(result.total_duplicates));
    for (idx, row) in grid.rows().iter().enumerate() {
        if !remove_set.contains(&idx) {
            new_rows.push(row.clone());
        }
    }

    let mut deduped = Grid::with_rows(grid.column_model().clone(), new_rows)?;
    deduped.set_mode(grid.mode());
    Ok(deduped)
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

    fn key_params(columns: Vec<usize>) -> DuplicateParams {
        DuplicateParams {
            key_columns: columns,
        }
    }

    #[test]
    fn no_duplicates() {
        let grid = make_grid(
            &["id", "name"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("alice")],
                vec![CellValue::Number(2.0), CellValue::string("bob")],
                vec![CellValue::Number(3.0), CellValue::string("carol")],
            ],
        );
        let result = find_duplicates(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(result.groups.len(), 0);
        assert_eq!(result.total_duplicates, 0);
    }

    #[test]
    fn exact_duplicates_single_key() {
        let grid = make_grid(
            &["id", "name"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("alice")],
                vec![CellValue::Number(2.0), CellValue::string("bob")],
                vec![CellValue::Number(1.0), CellValue::string("alice dup")],
                vec![CellValue::Number(2.0), CellValue::string("bob dup")],
            ],
        );
        let result = find_duplicates(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(result.groups.len(), 2);
        assert_eq!(result.total_duplicates, 2);
        assert_eq!(result.total_rows_in_groups, 4);

        // Group 0: id=1.0, rows [0, 2]
        assert_eq!(result.groups[0].row_indices, vec![0, 2]);
        assert_eq!(result.groups[0].original_index(), 0);
        assert_eq!(result.groups[0].duplicate_indices(), &[2]);

        // Group 1: id=2.0, rows [1, 3]
        assert_eq!(result.groups[1].row_indices, vec![1, 3]);
    }

    #[test]
    fn duplicates_multi_key() {
        let grid = make_grid(
            &["first", "last", "age"],
            vec![
                vec![CellValue::string("Alice"), CellValue::string("Smith"), CellValue::Number(30.0)],
                vec![CellValue::string("Bob"), CellValue::string("Jones"), CellValue::Number(25.0)],
                vec![CellValue::string("Alice"), CellValue::string("Smith"), CellValue::Number(30.0)],
                vec![CellValue::string("Alice"), CellValue::string("Smith"), CellValue::Number(35.0)],
            ],
        );
        // Key on first+last only: rows 0, 2, 3 are duplicates
        let result = find_duplicates(&grid, &key_params(vec![0, 1])).unwrap();
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].row_indices, vec![0, 2, 3]);
        assert_eq!(result.groups[0].duplicate_count(), 2);

        // Key on first+last+age: only rows 0, 2 are duplicates
        let result = find_duplicates(&grid, &key_params(vec![0, 1, 2])).unwrap();
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].row_indices, vec![0, 2]);
    }

    #[test]
    fn all_columns_as_key_by_default() {
        let grid = make_grid(
            &["a", "b"],
            vec![
                vec![CellValue::string("x"), CellValue::string("y")],
                vec![CellValue::string("x"), CellValue::string("y")],
                vec![CellValue::string("x"), CellValue::string("z")],
            ],
        );
        // Empty key_columns means all columns
        let result = find_duplicates(&grid, &key_params(vec![])).unwrap();
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].row_indices, vec![0, 1]);
    }

    #[test]
    fn null_keys_group_together() {
        let grid = make_grid(
            &["id", "name"],
            vec![
                vec![CellValue::Null, CellValue::string("alice")],
                vec![CellValue::Null, CellValue::string("bob")],
                vec![CellValue::Number(1.0), CellValue::string("carol")],
            ],
        );
        // Rows 0 and 1 both have null id → grouped together
        let result = find_duplicates(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].row_indices, vec![0, 1]);
        assert_eq!(result.groups[0].key_values, vec![CellValue::Null]);
    }

    #[test]
    fn partial_null_keys() {
        let grid = make_grid(
            &["a", "b"],
            vec![
                vec![CellValue::string("x"), CellValue::Null],
                vec![CellValue::string("x"), CellValue::Null],
                vec![CellValue::string("x"), CellValue::string("y")],
            ],
        );
        // Rows 0 and 1 have identical (x, null) keys
        let result = find_duplicates(&grid, &key_params(vec![0, 1])).unwrap();
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].row_indices, vec![0, 1]);
    }

    #[test]
    fn numeric_key_normalization() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Number(0.0)],
                vec![CellValue::Number(-0.0)],
                vec![CellValue::Number(1.0)],
            ],
        );
        // -0.0 and 0.0 are the same key
        let result = find_duplicates(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].row_indices, vec![0, 1]);
    }

    #[test]
    fn string_and_number_are_distinct_keys() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::string("1")],
                vec![CellValue::Number(1.0)],
                vec![CellValue::string("1")],
            ],
        );
        let result = find_duplicates(&grid, &key_params(vec![0])).unwrap();
        // Only the two string "1" rows are duplicates
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].row_indices, vec![0, 2]);
    }

    #[test]
    fn error_cells_compared_by_message() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Error("timeout".into())],
                vec![CellValue::Error("timeout".into())],
                vec![CellValue::Error("disk full".into())],
            ],
        );
        let result = find_duplicates(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].row_indices, vec![0, 1]);
    }

    #[test]
    fn boolean_keys() {
        let grid = make_grid(
            &["flag"],
            vec![
                vec![CellValue::Boolean(true)],
                vec![CellValue::Boolean(true)],
                vec![CellValue::Boolean(false)],
                vec![CellValue::Boolean(false)],
                vec![CellValue::Boolean(false)],
            ],
        );
        let result = find_duplicates(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(result.groups.len(), 2);
        assert_eq!(result.groups[0].row_indices, vec![0, 1]); // true group
        assert_eq!(result.groups[1].row_indices, vec![2, 3, 4]); // false group
        assert_eq!(result.total_duplicates, 3); // 1 + 2
    }

    #[test]
    fn date_keys() {
        let grid = make_grid(
            &["d"],
            vec![
                vec![CellValue::Date("2024-01-01T00:00:00Z".into())],
                vec![CellValue::Date("2024-01-01T00:00:00Z".into())],
                vec![CellValue::Date("2024-06-01T00:00:00Z".into())],
            ],
        );
        let result = find_duplicates(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].row_indices, vec![0, 1]);
    }

    #[test]
    fn column_out_of_bounds_errors() {
        let grid = make_grid(&["a"], vec![vec![CellValue::string("x")]]);
        let result = find_duplicates(&grid, &key_params(vec![5]));
        assert!(result.is_err());
    }

    #[test]
    fn empty_grid_no_duplicates() {
        let grid = make_grid(&["a"], vec![]);
        let result = find_duplicates(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(result.groups.len(), 0);
    }

    #[test]
    fn deduplicate_removes_duplicate_rows() {
        let grid = make_grid(
            &["id", "name"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("alice")],
                vec![CellValue::Number(2.0), CellValue::string("bob")],
                vec![CellValue::Number(1.0), CellValue::string("alice dup")],
                vec![CellValue::Number(3.0), CellValue::string("carol")],
            ],
        );
        let deduped = deduplicate(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(deduped.len(), 3); // removed row 2 (duplicate of row 0)
        assert_eq!(
            deduped.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("alice")
        );
        assert_eq!(
            deduped.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::string("bob")
        );
        assert_eq!(
            deduped.row(2).unwrap().get(1).unwrap().value(),
            &CellValue::string("carol")
        );
    }

    #[test]
    fn deduplicate_no_duplicates_returns_clone() {
        let grid = make_grid(
            &["id"],
            vec![
                vec![CellValue::Number(1.0)],
                vec![CellValue::Number(2.0)],
            ],
        );
        let deduped = deduplicate(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(deduped.len(), 2);
    }

    #[test]
    fn deduplicate_preserves_metadata() {
        let mut grid = make_grid(
            &["id", "name"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("alice")],
                vec![CellValue::Number(1.0), CellValue::string("alice dup")],
            ],
        );
        grid.row_mut(0).unwrap().set_flagged(true);
        grid.row_mut(0).unwrap().set_starred(true);

        let deduped = deduplicate(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(deduped.len(), 1);
        assert!(deduped.row(0).unwrap().flagged());
        assert!(deduped.row(0).unwrap().starred());
    }

    #[test]
    fn deduplicate_all_same_key() {
        let grid = make_grid(
            &["id", "val"],
            vec![
                vec![CellValue::Number(1.0), CellValue::string("a")],
                vec![CellValue::Number(1.0), CellValue::string("b")],
                vec![CellValue::Number(1.0), CellValue::string("c")],
            ],
        );
        let deduped = deduplicate(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(deduped.len(), 1); // only the first row kept
        assert_eq!(
            deduped.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("a")
        );
    }

    #[test]
    fn groups_sorted_by_first_row_index() {
        let grid = make_grid(
            &["id"],
            vec![
                vec![CellValue::Number(3.0)],
                vec![CellValue::Number(1.0)],
                vec![CellValue::Number(3.0)],
                vec![CellValue::Number(1.0)],
                vec![CellValue::Number(2.0)],
                vec![CellValue::Number(2.0)],
            ],
        );
        let result = find_duplicates(&grid, &key_params(vec![0])).unwrap();
        assert_eq!(result.groups.len(), 3);
        // Groups should be sorted by first row index: [0,2], [1,3], [4,5]
        assert_eq!(result.groups[0].row_indices, vec![0, 2]);
        assert_eq!(result.groups[1].row_indices, vec![1, 3]);
        assert_eq!(result.groups[2].row_indices, vec![4, 5]);
    }
}
