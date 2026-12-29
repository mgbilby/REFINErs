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

use std::fmt::Write as _;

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

/// Extracts the searchable text from a cell value without allocating
/// for `String`, `Date`, `Error`, `Boolean`, or exact-integer `Number`
/// cells (formatted into `stack_buf`). Fractional or extreme numbers
/// fall back to the caller's reusable `num_buf`.
///
/// Null cells return `None` (they never match).
fn cell_text<'a>(
    value: &'a CellValue,
    stack_buf: &'a mut [u8; 24],
    num_buf: &'a mut String,
) -> Option<&'a str> {
    match value {
        CellValue::Null => None,
        CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => Some(s.as_str()),
        CellValue::Boolean(b) => Some(if *b { "true" } else { "false" }),
        CellValue::Number(n) => {
            if let Some(s) = crate::facet::fmt_f64_int(*n, stack_buf) {
                Some(s)
            } else {
                num_buf.clear();
                let _ = write!(num_buf, "{n}");
                Some(num_buf.as_str())
            }
        }
    }
}

/// Folds `text` to lowercase into `buf` without allocating per cell.
pub(crate) fn fill_lowercase(text: &str, buf: &mut String) {
    buf.clear();
    buf.reserve(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            buf.push(c.to_ascii_lowercase());
        } else {
            for lc in c.to_lowercase() {
                buf.push(lc);
            }
        }
    }
}

/// Zero-allocation case-insensitive substring search for ASCII haystack
/// and pre-lowercased ASCII needle. Callers must verify both inputs are
/// ASCII when Unicode case-folding parity is required.
#[inline]
pub(crate) fn contains_ascii_ignore_case(haystack: &[u8], needle_lower: &[u8]) -> bool {
    let nlen = needle_lower.len();
    if nlen == 0 {
        return true;
    }
    if haystack.len() < nlen {
        return false;
    }
    let first = needle_lower[0];
    let first_upper = first.to_ascii_uppercase();
    if nlen == 1 {
        return if first == first_upper {
            haystack.contains(&first)
        } else {
            haystack.iter().any(|&b| b == first || b == first_upper)
        };
    }
    let last_start = haystack.len() - nlen;
    let rest = &needle_lower[1..];
    let mut i = 0;
    if first == first_upper {
        while i <= last_start {
            if haystack[i] == first
                && haystack[i + 1..i + nlen]
                    .iter()
                    .zip(rest)
                    .all(|(&h, &n)| h.to_ascii_lowercase() == n)
            {
                return true;
            }
            i += 1;
        }
    } else {
        while i <= last_start {
            let b = haystack[i];
            if (b == first || b == first_upper)
                && haystack[i + 1..i + nlen]
                    .iter()
                    .zip(rest)
                    .all(|(&h, &n)| h.to_ascii_lowercase() == n)
            {
                return true;
            }
            i += 1;
        }
    }
    false
}

/// Pre-dispatched matcher hoisted outside the row loop.
enum Matcher<'a> {
    /// Matches every non-null cell (empty query in case-insensitive modes).
    AnyNonNull,
    ContainsAscii { lower: &'a str, bytes: &'a [u8] },
    ContainsUnicode(&'a str),
    Exact(&'a str),
    StartsWithAscii { lower: &'a str, bytes: &'a [u8] },
    StartsWithUnicode(&'a str),
    EndsWithAscii { lower: &'a str, bytes: &'a [u8] },
    EndsWithUnicode(&'a str),
    Regex(&'a regex::Regex),
}

impl Matcher<'_> {
    #[inline]
    fn matches(&self, text: &str, lower_buf: &mut String) -> bool {
        match self {
            Self::AnyNonNull => true,
            Self::ContainsAscii { lower, bytes } => {
                if text.is_ascii() {
                    contains_ascii_ignore_case(text.as_bytes(), bytes)
                } else {
                    fill_lowercase(text, lower_buf);
                    lower_buf.contains(*lower)
                }
            }
            Self::ContainsUnicode(query_lower) => {
                fill_lowercase(text, lower_buf);
                lower_buf.contains(*query_lower)
            }
            Self::Exact(query) => text == *query,
            Self::StartsWithAscii { lower, bytes } => {
                let b = text.as_bytes();
                if b.len() >= bytes.len() && b[..bytes.len()].is_ascii() {
                    b[..bytes.len()]
                        .iter()
                        .zip(*bytes)
                        .all(|(&h, &n)| h.to_ascii_lowercase() == n)
                } else {
                    fill_lowercase(text, lower_buf);
                    lower_buf.starts_with(*lower)
                }
            }
            Self::StartsWithUnicode(query_lower) => {
                fill_lowercase(text, lower_buf);
                lower_buf.starts_with(*query_lower)
            }
            Self::EndsWithAscii { lower, bytes } => {
                let b = text.as_bytes();
                if b.len() >= bytes.len() && b[b.len() - bytes.len()..].is_ascii() {
                    b[b.len() - bytes.len()..]
                        .iter()
                        .zip(*bytes)
                        .all(|(&h, &n)| h.to_ascii_lowercase() == n)
                } else {
                    fill_lowercase(text, lower_buf);
                    lower_buf.ends_with(*lower)
                }
            }
            Self::EndsWithUnicode(query_lower) => {
                fill_lowercase(text, lower_buf);
                lower_buf.ends_with(*query_lower)
            }
            Self::Regex(re) => re.is_match(text),
        }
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
            crate::grid::build_regex(pattern, true)
                .map_err(|_| RefineError::Expression(format!("invalid regex pattern: {pattern}")))?,
        )
    } else {
        None
    };

    // Lowercase the query once up front for case-insensitive modes.
    let query_lower = match params.mode {
        SearchMode::Contains | SearchMode::StartsWith | SearchMode::EndsWith => {
            if params.query.is_ascii() {
                params.query.to_ascii_lowercase()
            } else {
                params.query.to_lowercase()
            }
        }
        SearchMode::Exact | SearchMode::Regex(_) => String::new(),
    };

    if width == 0 {
        return Ok(SearchResult {
            row_indices: Vec::new(),
            total_matches: 0,
            truncated: false,
        });
    }

    let matcher = match &params.mode {
        SearchMode::Contains => {
            if query_lower.is_empty() {
                Matcher::AnyNonNull
            } else if query_lower.is_ascii() {
                Matcher::ContainsAscii {
                    lower: query_lower.as_str(),
                    bytes: query_lower.as_bytes(),
                }
            } else {
                Matcher::ContainsUnicode(query_lower.as_str())
            }
        }
        SearchMode::Exact => Matcher::Exact(params.query.as_str()),
        SearchMode::StartsWith => {
            if query_lower.is_empty() {
                Matcher::AnyNonNull
            } else if query_lower.is_ascii() {
                Matcher::StartsWithAscii {
                    lower: query_lower.as_str(),
                    bytes: query_lower.as_bytes(),
                }
            } else {
                Matcher::StartsWithUnicode(query_lower.as_str())
            }
        }
        SearchMode::EndsWith => {
            if query_lower.is_empty() {
                Matcher::AnyNonNull
            } else if query_lower.is_ascii() {
                Matcher::EndsWithAscii {
                    lower: query_lower.as_str(),
                    bytes: query_lower.as_bytes(),
                }
            } else {
                Matcher::EndsWithUnicode(query_lower.as_str())
            }
        }
        SearchMode::Regex(_) => {
            Matcher::Regex(compiled_regex.as_ref().expect("regex compiled above"))
        }
    };

    let all_cols = params.columns.is_empty();
    let single_col = if params.columns.len() == 1 {
        Some(params.columns[0])
    } else if all_cols && width == 1 {
        Some(0)
    } else {
        None
    };

    let limit = params.limit.unwrap_or(usize::MAX);
    let initial_cap = params.limit.map_or(0, |l| l.min(grid.len()));
    let mut row_indices: Vec<usize> = Vec::with_capacity(initial_cap);
    let mut total_matches: usize = 0;
    let mut stack_buf = [0u8; 24];
    let mut num_buf = String::new();
    let mut lower_buf = String::new();

    if let Some(col) = single_col {
        for (row_idx, row) in grid.rows().iter().enumerate() {
            let matched = row
                .get(col)
                .and_then(|cell| cell_text(cell.value(), &mut stack_buf, &mut num_buf))
                .is_some_and(|text| matcher.matches(text, &mut lower_buf));
            if matched {
                total_matches += 1;
                if row_indices.len() < limit {
                    row_indices.push(row_idx);
                }
            }
        }
    } else if all_cols {
        for (row_idx, row) in grid.rows().iter().enumerate() {
            let row_matches = match params.scope {
                MatchScope::Any => row.cells().iter().any(|cell| {
                    cell_text(cell.value(), &mut stack_buf, &mut num_buf)
                        .is_some_and(|text| matcher.matches(text, &mut lower_buf))
                }),
                MatchScope::All => row.cells().iter().all(|cell| {
                    cell_text(cell.value(), &mut stack_buf, &mut num_buf)
                        .is_some_and(|text| matcher.matches(text, &mut lower_buf))
                }),
            };
            if row_matches {
                total_matches += 1;
                if row_indices.len() < limit {
                    row_indices.push(row_idx);
                }
            }
        }
    } else {
        let cols = &params.columns;
        for (row_idx, row) in grid.rows().iter().enumerate() {
            let row_matches = match params.scope {
                MatchScope::Any => cols.iter().any(|&col| {
                    row.get(col)
                        .and_then(|cell| cell_text(cell.value(), &mut stack_buf, &mut num_buf))
                        .is_some_and(|text| matcher.matches(text, &mut lower_buf))
                }),
                MatchScope::All => cols.iter().all(|&col| {
                    row.get(col)
                        .and_then(|cell| cell_text(cell.value(), &mut stack_buf, &mut num_buf))
                        .is_some_and(|text| matcher.matches(text, &mut lower_buf))
                }),
            };
            if row_matches {
                total_matches += 1;
                if row_indices.len() < limit {
                    row_indices.push(row_idx);
                }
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

    // ascii and unicode case insensitive parity
    #[test]
    fn ascii_and_unicode_ci_parity() {
        let grid = make_grid(
            &["text"],
            vec![
                vec![CellValue::string("Café")],
                vec![CellValue::string("CAFÉ")],
                vec![CellValue::string("Über")],
                vec![CellValue::string("über")],
                vec![CellValue::string("İstanbul")],
                vec![CellValue::string("kelvin \u{212A}")],
                vec![CellValue::string("Alpha")],
                vec![CellValue::Number(-0.0)],
            ],
        );

        // Non-ASCII query matching non-ASCII text
        assert_eq!(
            search_rows(&grid, &contains_params("café")).unwrap().row_indices,
            vec![0, 1]
        );
        assert_eq!(
            search_rows(&grid, &contains_params("ÜBER")).unwrap().row_indices,
            vec![2, 3]
        );

        // ASCII query matching non-ASCII text (Kelvin sign U+212A -> 'k', Turkish İ -> "i\u{0307}")
        assert_eq!(
            search_rows(&grid, &contains_params("k")).unwrap().row_indices,
            vec![5]
        );
        assert_eq!(
            search_rows(&grid, &contains_params("istanbul")).unwrap().row_indices,
            Vec::<usize>::new()
        );

        // Non-ASCII query (Kelvin sign) folding to ASCII 'k'
        assert_eq!(
            search_rows(&grid, &contains_params("\u{212A}")).unwrap().row_indices,
            vec![5]
        );

        // Single-char ASCII case-insensitive search (including non-alpha)
        assert_eq!(
            search_rows(&grid, &contains_params("a")).unwrap().row_indices,
            vec![0, 1, 4, 6]
        );
        assert_eq!(
            search_rows(&grid, &contains_params("-0")).unwrap().row_indices,
            vec![7]
        );

        // StartsWith & EndsWith across ASCII/Unicode boundaries
        let mut starts = contains_params("i");
        starts.mode = SearchMode::StartsWith;
        assert_eq!(search_rows(&grid, &starts).unwrap().row_indices, vec![4]);

        let mut ends = contains_params("K");
        ends.mode = SearchMode::EndsWith;
        assert_eq!(search_rows(&grid, &ends).unwrap().row_indices, vec![5]);

        let mut ends_ascii_on_unicode = contains_params("BUL");
        ends_ascii_on_unicode.mode = SearchMode::EndsWith;
        assert_eq!(
            search_rows(&grid, &ends_ascii_on_unicode).unwrap().row_indices,
            vec![4]
        );

        let mut starts_empty = contains_params("");
        starts_empty.mode = SearchMode::StartsWith;
        assert_eq!(search_rows(&grid, &starts_empty).unwrap().total_matches, 8);
    }

    // single col and all col match scope parity
    #[test]
    fn single_col_col_match_scope_parity() {
        let grid = make_grid(
            &["a", "b", "c"],
            vec![
                vec![CellValue::string("foo"), CellValue::string("FOO"), CellValue::string("bar")],
                vec![CellValue::string("bar"), CellValue::string("foo"), CellValue::string("baz")],
                vec![CellValue::string("foo"), CellValue::string("foo"), CellValue::string("FoO")],
            ],
        );

        // Single column fast path
        let mut single = contains_params("foo");
        single.columns = vec![0];
        single.scope = MatchScope::All;
        assert_eq!(search_rows(&grid, &single).unwrap().row_indices, vec![0, 2]);

        // Explicit multi-column subset
        let mut subset = contains_params("foo");
        subset.columns = vec![0, 1];
        subset.scope = MatchScope::All;
        assert_eq!(search_rows(&grid, &subset).unwrap().row_indices, vec![0, 2]);

        // All columns
        let mut all = contains_params("foo");
        all.scope = MatchScope::All;
        assert_eq!(search_rows(&grid, &all).unwrap().row_indices, vec![2]);
    }
}
