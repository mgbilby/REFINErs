//! Row search and filter: find rows matching a text query across columns.
//!
//! Beyond-parity feature complementing OpenRefine's facet-based filtering.
//! Where facets aggregate column values into browsable bins, this module
//! provides direct row-level search: given a query string and a set of
//! columns, return the indices of rows where any (or all) of the specified
//! columns contain a match.
//!
//! # Search modes
//!
//! - **Contains** (default): case-insensitive substring match.
//! - **Exact**: case-sensitive full-cell match.
//! - **Starts with**: case-insensitive prefix match.
//! - **Ends with**: case-insensitive suffix match.
//! - **Regex**: regular expression match (case-insensitive by default).
//!
//! # Match scope
//!
//! - **Any**: row matches if ANY searched column matches (OR semantics).
//! - **All**: row matches only if ALL searched columns match (AND semantics).
//!
//! # Null and error handling
//!
//! Null cells never match (consistent with join semantics). Error cells
//! are searched by their error message text.

use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;

/// The type of text matching to perform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchMode {
    /// Case-insensitive substring match.
    Contains,
    /// Case-sensitive full-cell equality.
    Exact,
    /// Case-insensitive prefix match.
    StartsWith,
    /// Case-insensitive suffix match.
    EndsWith,
    /// Regular expression match (case-insensitive by default, matching
    /// the module-level doc; use inline `(?-i)` to opt out).
    Regex(String),
}

/// Whether a row must match in any or all searched columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchScope {
    /// Row matches if ANY searched column matches.
    Any,
    /// Row matches only if ALL searched columns match.
    All,
}

/// Parameters for [`search_rows`].
#[derive(Clone, Debug)]
pub struct SearchParams {
    /// The query string (or regex pattern for [`SearchMode::Regex`]).
    pub query: String,
    /// Column indices to search. Empty means all columns.
    pub columns: Vec<usize>,
    /// The matching mode.
    pub mode: SearchMode,
    /// Whether any or all columns must match.
    pub scope: MatchScope,
    /// Maximum number of results to return. `None` means unbounded.
    pub limit: Option<usize>,
}

/// The result of a row search.
#[derive(Clone, Debug)]
pub struct SearchResult {
    /// Indices of matching rows, in ascending order.
    pub row_indices: Vec<usize>,
    /// Total number of matches found (may exceed `row_indices.len()`
    /// if a limit was applied).
    pub total_matches: usize,
    /// Whether the result was truncated by `limit`.
    pub truncated: bool,
}

/// Extracts the searchable text from a cell value.
///
/// Null cells return `None` (they never match). All other values are
/// converted to their string representation.
fn cell_text(value: &CellValue) -> Option<String> {
    match value {
        CellValue::Null => None,
        other => Some(other.to_string()),
    }
}

/// Tests whether a single cell's text matches the query under the
/// given search mode.
fn text_matches(
    text: &str,
    query: &str,
    mode: &SearchMode,
    compiled_regex: Option<&regex::Regex>,
) -> bool {
    match mode {
        SearchMode::Contains => text.to_lowercase().contains(&query.to_lowercase()),
        SearchMode::Exact => text == query,
        SearchMode::StartsWith => text.to_lowercase().starts_with(&query.to_lowercase()),
        SearchMode::EndsWith => text.to_lowercase().ends_with(&query.to_lowercase()),
        SearchMode::Regex(_) => compiled_regex.is_some_and(|re| re.is_match(text)),
    }
}

/// Searches grid rows for cells matching the query.
///
/// Returns a [`SearchResult`] containing the indices of matching rows.
/// The input grid is not modified.
///
/// # Errors
///
/// - [`RefineError::ColumnIndexOutOfBounds`] if any column index in
///   `params.columns` is out of range.
/// - [`RefineError::Expression`] if the regex pattern is invalid.
pub fn search_rows(grid: &Grid, params: &SearchParams) -> Result<SearchResult, RefineError> {
    let width = grid.column_model().len();

    // Validate column indices.
    for &col in &params.columns {
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: col,
                len: width,
            });
        }
    }

    // Compile regex pattern once up front instead of per cell.
    let compiled_regex = if let SearchMode::Regex(pattern) = &params.mode {
        Some(
            regex::RegexBuilder::new(pattern)
                .case_insensitive(true)
                .build()
                .map_err(|_| RefineError::Expression(format!("invalid regex pattern: {pattern}")))?,
        )
    } else {
        None
    };

    // Determine which columns to search.
    let search_columns: Vec<usize> = if params.columns.is_empty() {
        (0..width).collect()
    } else {
        params.columns.clone()
    };

    if search_columns.is_empty() {
        return Ok(SearchResult {
            row_indices: Vec::new(),
            total_matches: 0,
            truncated: false,
        });
    }

    let mut row_indices: Vec<usize> = Vec::new();
    let mut total_matches: usize = 0;
    let limit = params.limit.unwrap_or(usize::MAX);

    for (row_idx, row) in grid.rows().iter().enumerate() {
        let mut match_count = 0;

        for &col in &search_columns {
            if let Some(cell) = row.get(col) {
                if let Some(text) = cell_text(cell.value()) {
                    if text_matches(&text, &params.query, &params.mode, compiled_regex.as_ref()) {
                        match_count += 1;
                    }
                }
            }
        }

        let row_matches = match params.scope {
            MatchScope::Any => match_count > 0,
            MatchScope::All => match_count == search_columns.len(),
        };

        if row_matches {
            total_matches += 1;
            if row_indices.len() < limit {
                row_indices.push(row_idx);
            }
        }
    }

    let truncated = total_matches > row_indices.len();

    Ok(SearchResult {
        row_indices,
        total_matches,
        truncated,
    })
}

/// Filters a grid to only the rows matching the search query.
///
/// Returns a new [`Grid`] containing only the matching rows. Column
/// model, grid mode, and row metadata (flagged/starred) are preserved.
///
/// # Errors
///
/// Same as [`search_rows`].
pub fn filter_rows(grid: &Grid, params: &SearchParams) -> Result<Grid, RefineError> {
    let result = search_rows(grid, params)?;
    let mut new_rows: Vec<crate::row::Row> = Vec::with_capacity(result.row_indices.len());
    for &idx in &result.row_indices {
        new_rows.push(grid.rows()[idx].clone());
    }
    let mut filtered = Grid::with_rows(grid.column_model().clone(), new_rows)?;
    filtered.set_mode(grid.mode());
    Ok(filtered)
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

    fn contains_params(query: &str) -> SearchParams {
        SearchParams {
            query: query.to_string(),
            columns: vec![],
            mode: SearchMode::Contains,
            scope: MatchScope::Any,
            limit: None,
        }
    }

    #[test]
    fn contains_case_insensitive() {
        let grid = make_grid(
            &["name", "city"],
            vec![
                vec![CellValue::string("Alice"), CellValue::string("New York")],
                vec![CellValue::string("Bob"), CellValue::string("London")],
                vec![CellValue::string("Carol"), CellValue::string("Paris")],
            ],
        );
        let result = search_rows(&grid, &contains_params("alice")).unwrap();
        assert_eq!(result.row_indices, vec![0]);
        assert_eq!(result.total_matches, 1);

        let result = search_rows(&grid, &contains_params("LONDON")).unwrap();
        assert_eq!(result.row_indices, vec![1]);
    }

    #[test]
    fn contains_substring_match() {
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("alice")],
                vec![CellValue::string("malice")],
                vec![CellValue::string("bob")],
            ],
        );
        let result = search_rows(&grid, &contains_params("lice")).unwrap();
        assert_eq!(result.row_indices, vec![0, 1]);
        assert_eq!(result.total_matches, 2);
    }

    #[test]
    fn exact_case_sensitive() {
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("Alice")],
                vec![CellValue::string("alice")],
                vec![CellValue::string("ALICE")],
            ],
        );
        let mut params = contains_params("Alice");
        params.mode = SearchMode::Exact;
        let result = search_rows(&grid, &params).unwrap();
        assert_eq!(result.row_indices, vec![0]);
    }

    #[test]
    fn starts_with_match() {
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("alice")],
                vec![CellValue::string("bob")],
                vec![CellValue::string("albert")],
            ],
        );
        let mut params = contains_params("al");
        params.mode = SearchMode::StartsWith;
        let result = search_rows(&grid, &params).unwrap();
        assert_eq!(result.row_indices, vec![0, 2]);
    }

    #[test]
    fn ends_with_match() {
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("alice")],
                vec![CellValue::string("bob")],
                vec![CellValue::string("malice")],
            ],
        );
        let mut params = contains_params("ice");
        params.mode = SearchMode::EndsWith;
        let result = search_rows(&grid, &params).unwrap();
        assert_eq!(result.row_indices, vec![0, 2]);
    }

    #[test]
    fn regex_match() {
        let grid = make_grid(
            &["email"],
            vec![
                vec![CellValue::string("alice@example.com")],
                vec![CellValue::string("bob@test.org")],
                vec![CellValue::string("carol@example.com")],
            ],
        );
        let mut params = contains_params(r"@example\.com$");
        params.mode = SearchMode::Regex(r"@example\.com$".into());
        let result = search_rows(&grid, &params).unwrap();
        assert_eq!(result.row_indices, vec![0, 2]);
    }

    #[test]
    fn regex_case_insensitive_by_default() {
        // Pinning test: regex mode must be case-insensitive by default,
        // matching the module doc.
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("Alice")],
                vec![CellValue::string("ALICE")],
                vec![CellValue::string("bob")],
            ],
        );
        let mut params = contains_params("alice");
        params.mode = SearchMode::Regex("alice".into());
        let result = search_rows(&grid, &params).unwrap();
        assert_eq!(result.row_indices, vec![0, 1]); // both Alice and ALICE match
    }

    #[test]
    fn invalid_regex_errors() {
        let grid = make_grid(&["name"], vec![vec![CellValue::string("alice")]]);
        let mut params = contains_params("[invalid");
        params.mode = SearchMode::Regex("[invalid".into());
        let result = search_rows(&grid, &params);
        assert!(result.is_err());
    }

    #[test]
    fn search_specific_columns() {
        let grid = make_grid(
            &["name", "city", "country"],
            vec![
                vec![CellValue::string("alice"), CellValue::string("Paris"), CellValue::string("France")],
                vec![CellValue::string("bob"), CellValue::string("London"), CellValue::string("UK")],
                vec![CellValue::string("paris"), CellValue::string("Texas"), CellValue::string("USA")],
            ],
        );
        // Search only the name column for "paris"
        let mut params = contains_params("paris");
        params.columns = vec![0];
        let result = search_rows(&grid, &params).unwrap();
        assert_eq!(result.row_indices, vec![2]); // only row 2 has "paris" in name

        // Search only the city column for "paris"
        params.columns = vec![1];
        let result = search_rows(&grid, &params).unwrap();
        assert_eq!(result.row_indices, vec![0]); // only row 0 has "Paris" in city
    }

    #[test]
    fn match_scope_any() {
        let grid = make_grid(
            &["a", "b"],
            vec![
                vec![CellValue::string("foo"), CellValue::string("bar")],
                vec![CellValue::string("foo"), CellValue::string("baz")],
                vec![CellValue::string("qux"), CellValue::string("bar")],
            ],
        );
        let mut params = contains_params("foo");
        params.scope = MatchScope::Any;
        let result = search_rows(&grid, &params).unwrap();
        assert_eq!(result.row_indices, vec![0, 1]);
    }

    #[test]
    fn match_scope_all() {
        let grid = make_grid(
            &["a", "b"],
            vec![
                vec![CellValue::string("foo"), CellValue::string("foo")],
                vec![CellValue::string("foo"), CellValue::string("bar")],
                vec![CellValue::string("bar"), CellValue::string("foo")],
            ],
        );
        let mut params = contains_params("foo");
        params.scope = MatchScope::All;
        let result = search_rows(&grid, &params).unwrap();
        assert_eq!(result.row_indices, vec![0]); // only row 0 has "foo" in ALL columns
    }

    #[test]
    fn null_cells_never_match() {
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::Null],
                vec![CellValue::string("alice")],
                vec![CellValue::Null],
            ],
        );
        let result = search_rows(&grid, &contains_params("")).unwrap();
        // Empty query matches everything except nulls
        assert_eq!(result.row_indices, vec![1]);
    }

    #[test]
    fn numeric_values_searchable() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Number(42.0)],
                vec![CellValue::Number(100.0)],
                vec![CellValue::Number(42.5)],
            ],
        );
        let result = search_rows(&grid, &contains_params("42")).unwrap();
        assert_eq!(result.row_indices, vec![0, 2]);
    }

    #[test]
    fn boolean_values_searchable() {
        let grid = make_grid(
            &["flag"],
            vec![
                vec![CellValue::Boolean(true)],
                vec![CellValue::Boolean(false)],
                vec![CellValue::Boolean(true)],
            ],
        );
        let result = search_rows(&grid, &contains_params("true")).unwrap();
        assert_eq!(result.row_indices, vec![0, 2]);
    }

    #[test]
    fn error_cells_searchable_by_message() {
        let grid = make_grid(
            &["val"],
            vec![
                vec![CellValue::Error("disk full".into())],
                vec![CellValue::string("ok")],
                vec![CellValue::Error("timeout".into())],
            ],
        );
        let result = search_rows(&grid, &contains_params("disk")).unwrap();
        assert_eq!(result.row_indices, vec![0]);
    }

    #[test]
    fn limit_truncates_results() {
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("alice")],
                vec![CellValue::string("albert")],
                vec![CellValue::string("alex")],
                vec![CellValue::string("bob")],
            ],
        );
        let mut params = contains_params("al");
        params.limit = Some(2);
        let result = search_rows(&grid, &params).unwrap();
        assert_eq!(result.row_indices.len(), 2);
        assert_eq!(result.total_matches, 3);
        assert!(result.truncated);
    }

    #[test]
    fn no_limit_returns_all() {
        let grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("alice")],
                vec![CellValue::string("albert")],
                vec![CellValue::string("alex")],
            ],
        );
        let result = search_rows(&grid, &contains_params("al")).unwrap();
        assert_eq!(result.row_indices.len(), 3);
        assert_eq!(result.total_matches, 3);
        assert!(!result.truncated);
    }

    #[test]
    fn column_out_of_bounds_errors() {
        let grid = make_grid(&["name"], vec![vec![CellValue::string("alice")]]);
        let mut params = contains_params("alice");
        params.columns = vec![5];
        let result = search_rows(&grid, &params);
        assert!(result.is_err());
    }

    #[test]
    fn empty_grid_returns_empty() {
        let grid = make_grid(&["name"], vec![]);
        let result = search_rows(&grid, &contains_params("alice")).unwrap();
        assert_eq!(result.row_indices.len(), 0);
        assert_eq!(result.total_matches, 0);
    }

    #[test]
    fn filter_rows_returns_matching_subset() {
        let grid = make_grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("alice"), CellValue::Number(30.0)],
                vec![CellValue::string("bob"), CellValue::Number(25.0)],
                vec![CellValue::string("carol"), CellValue::Number(35.0)],
            ],
        );
        let filtered = filter_rows(&grid, &contains_params("alice")).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered.column_model().len(), 2);
        assert_eq!(
            filtered.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("alice")
        );
    }

    #[test]
    fn filter_rows_preserves_metadata() {
        let mut grid = make_grid(
            &["name"],
            vec![
                vec![CellValue::string("alice")],
                vec![CellValue::string("bob")],
            ],
        );
        grid.row_mut(0).unwrap().set_flagged(true);
        grid.row_mut(0).unwrap().set_starred(true);

        let filtered = filter_rows(&grid, &contains_params("alice")).unwrap();
        assert_eq!(filtered.len(), 1);
        assert!(filtered.row(0).unwrap().flagged());
        assert!(filtered.row(0).unwrap().starred());
    }

    #[test]
    fn filter_rows_empty_result() {
        let grid = make_grid(
            &["name"],
            vec![vec![CellValue::string("alice")]],
        );
        let filtered = filter_rows(&grid, &contains_params("zzzzz")).unwrap();
        assert_eq!(filtered.len(), 0);
        assert_eq!(filtered.column_model().len(), 1); // columns preserved
    }

    #[test]
    fn date_values_searchable() {
        let grid = make_grid(
            &["d"],
            vec![
                vec![CellValue::Date("2024-01-15T00:00:00Z".into())],
                vec![CellValue::Date("2023-06-20T00:00:00Z".into())],
                vec![CellValue::Date("2024-03-10T00:00:00Z".into())],
            ],
        );
        let result = search_rows(&grid, &contains_params("2024")).unwrap();
        assert_eq!(result.row_indices, vec![0, 2]);
    }

    #[test]
    fn all_columns_searched_by_default() {
        let grid = make_grid(
            &["a", "b", "c"],
            vec![
                vec![CellValue::string("x"), CellValue::string("y"), CellValue::string("target")],
                vec![CellValue::string("x"), CellValue::string("y"), CellValue::string("z")],
            ],
        );
        // Empty columns vec means search all columns
        let result = search_rows(&grid, &contains_params("target")).unwrap();
        assert_eq!(result.row_indices, vec![0]);
    }
}
