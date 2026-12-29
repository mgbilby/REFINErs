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
use std::fmt::Write;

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
        match crate::grid::build_regex(&params.search, false) {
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

    // Pre-compute lowercased search pattern once for case-insensitive literal mode.
    let search_lower = if params.mode == ReplaceMode::Literal && params.case_insensitive {
        Some(params.search.to_lowercase())
    } else {
        None
    };
    let regex_has_no_dollar = !params.replace.contains('$');

    let all_cols: Vec<usize>;
    let search_columns: &[usize] = if params.columns.is_empty() {
        all_cols = (0..width).collect();
        &all_cols
    } else {
        &params.columns
    };

    let mut result = grid.clone();
    let mut total_replacements = 0;
    let mut cells_affected = 0;
    let mut num_buf = String::new();

    for (row_idx, row) in grid.rows().iter().enumerate() {
        let mut row_changed = false;

        for &col in search_columns {
            let cell = row.get(col).expect("row width invariant");
            let value = cell.value();

            let text: &str = match value {
                CellValue::Null => continue,
                CellValue::Error(e) => {
                    if params.include_errors {
                        e.as_str()
                    } else {
                        continue;
                    }
                }
                CellValue::String(s) => s.as_str(),
                CellValue::Date(d) => d.as_str(),
                other => {
                    num_buf.clear();
                    let _ = write!(&mut num_buf, "{other}");
                    num_buf.as_str()
                }
            };

            if let Some((new_text, count)) = do_replace(
                text,
                params,
                regex.as_ref(),
                search_lower.as_deref(),
                regex_has_no_dollar,
            ) {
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
/// Returns `Some((new_text, count))` when at least one replacement occurred,
/// or `None` when the text is unchanged (avoiding allocation).
fn do_replace(
    text: &str,
    params: &ReplaceParams,
    regex: Option<&regex::Regex>,
    search_lower: Option<&str>,
    regex_has_no_dollar: bool,
) -> Option<(String, usize)> {
    let search = params.search.as_str();
    let replace = params.replace.as_str();

    match params.mode {
        ReplaceMode::Literal => {
            if params.case_insensitive {
                let needle_lower = search_lower.expect("search_lower computed above");
                replace_literal_case_insensitive(
                    text,
                    search,
                    needle_lower,
                    replace,
                    params.first_only,
                )
            } else if params.first_only {
                let pos = text.find(search)?;
                let mut result = String::with_capacity(
                    text.len()
                        .saturating_sub(search.len())
                        .saturating_add(replace.len()),
                );
                result.push_str(&text[..pos]);
                result.push_str(replace);
                result.push_str(&text[pos + search.len()..]);
                Some((result, 1))
            } else {
                let mut iter = text.match_indices(search);
                let (first_pos, _) = iter.next()?;
                let mut result = String::with_capacity(text.len());
                result.push_str(&text[..first_pos]);
                result.push_str(replace);
                let mut last_end = first_pos + search.len();
                let mut count = 1usize;
                for (pos, _) in iter {
                    result.push_str(&text[last_end..pos]);
                    result.push_str(replace);
                    last_end = pos + search.len();
                    count += 1;
                }
                result.push_str(&text[last_end..]);
                Some((result, count))
            }
        }
        ReplaceMode::Regex => {
            let re = regex.expect("regex validated above");
            if params.first_only {
                if regex_has_no_dollar {
                    let m = re.find(text)?;
                    let mut result = String::with_capacity(
                        text.len()
                            .saturating_sub(m.end() - m.start())
                            .saturating_add(replace.len()),
                    );
                    result.push_str(&text[..m.start()]);
                    result.push_str(replace);
                    result.push_str(&text[m.end()..]);
                    Some((result, 1))
                } else {
                    let caps = re.captures(text)?;
                    let m = caps.get(0).expect("group 0 always present");
                    let mut result = String::with_capacity(text.len());
                    result.push_str(&text[..m.start()]);
                    caps.expand(replace, &mut result);
                    result.push_str(&text[m.end()..]);
                    Some((result, 1))
                }
            } else if regex_has_no_dollar {
                let mut out: Option<String> = None;
                let mut last_end = 0usize;
                let mut count = 0usize;
                for m in re.find_iter(text) {
                    let dst = out.get_or_insert_with(|| String::with_capacity(text.len()));
                    dst.push_str(&text[last_end..m.start()]);
                    dst.push_str(replace);
                    last_end = m.end();
                    count += 1;
                }
                out.map(|mut dst| {
                    dst.push_str(&text[last_end..]);
                    (dst, count)
                })
            } else {
                let mut out: Option<String> = None;
                let mut last_end = 0usize;
                let mut count = 0usize;
                for caps in re.captures_iter(text) {
                    let m = caps.get(0).expect("group 0 always present");
                    let dst = out.get_or_insert_with(|| String::with_capacity(text.len()));
                    dst.push_str(&text[last_end..m.start()]);
                    caps.expand(replace, dst);
                    last_end = m.end();
                    count += 1;
                }
                out.map(|mut dst| {
                    dst.push_str(&text[last_end..]);
                    (dst, count)
                })
            }
        }
    }
}

/// Case-insensitive literal replacement.
///
/// Returns `None` without allocating when there is no match.
fn replace_literal_case_insensitive(
    text: &str,
    search: &str,
    search_lower: &str,
    replace: &str,
    first_only: bool,
) -> Option<(String, usize)> {
    // Zero-allocation scan fast-path when both text and search are pure ASCII.
    if text.is_ascii() && search.is_ascii() {
        let haystack = text.as_bytes();
        let needle = search.as_bytes();
        let nlen = needle.len();
        if nlen > haystack.len() {
            return None;
        }
        let limit = haystack.len() - nlen;
        let mut pos = 0usize;
        let first_match = loop {
            if pos > limit {
                return None;
            }
            if haystack[pos..pos + nlen].eq_ignore_ascii_case(needle) {
                break pos;
            }
            pos += 1;
        };

        let mut result = String::with_capacity(text.len());
        let mut last_end = 0usize;
        let mut count = 0usize;
        let mut cur = first_match;
        loop {
            result.push_str(&text[last_end..cur]);
            result.push_str(replace);
            last_end = cur + nlen;
            count += 1;
            if first_only {
                break;
            }
            cur = last_end;
            let mut found = None;
            while cur <= limit {
                if haystack[cur..cur + nlen].eq_ignore_ascii_case(needle) {
                    found = Some(cur);
                    break;
                }
                cur += 1;
            }
            match found {
                Some(next_pos) => cur = next_pos,
                None => break,
            }
        }
        result.push_str(&text[last_end..]);
        return Some((result, count));
    }

    let text_lower = text.to_lowercase();
    if !text_lower.contains(search_lower) {
        return None;
    }

    let mut result = String::with_capacity(text.len());
    let mut count = 0usize;

    if text_lower.len() == text.len() && search_lower.len() == search.len() {
        let mut remaining = text;
        let mut remaining_lower = text_lower.as_str();
        while let Some(pos) = remaining_lower.find(search_lower) {
            let advance = pos + search.len();
            if !remaining.is_char_boundary(pos) || !remaining.is_char_boundary(advance) {
                break;
            }
            result.push_str(&remaining[..pos]);
            result.push_str(replace);
            remaining = &remaining[advance..];
            remaining_lower = &remaining_lower[advance..];
            count += 1;
            if first_only {
                break;
            }
        }
        if count == 0 {
            return None;
        }
        result.push_str(remaining);
        return Some((result, count));
    }

    // Fallback when Unicode case folding changes UTF-8 byte lengths.
    let mut lower_to_orig: Vec<usize> = Vec::with_capacity(text_lower.len() + 1);
    for (orig_idx, ch) in text.char_indices() {
        for lc in ch.to_lowercase() {
            for _ in 0..lc.len_utf8() {
                lower_to_orig.push(orig_idx);
            }
        }
    }
    lower_to_orig.push(text.len());
    let mut search_from = 0usize;
    let mut orig_last_end = 0usize;
    let s_len = search_lower.len();
    while let Some(rel) = text_lower[search_from..].find(search_lower) {
        let l_start = search_from + rel;
        let l_end = l_start + s_len;
        if l_end >= lower_to_orig.len() {
            break;
        }
        let o_start = lower_to_orig[l_start];
        let o_end = lower_to_orig[l_end];
        if o_start < orig_last_end
            || !text.is_char_boundary(o_start)
            || !text.is_char_boundary(o_end)
        {
            search_from =
                l_start + text_lower[l_start..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        result.push_str(&text[orig_last_end..o_start]);
        result.push_str(replace);
        orig_last_end = o_end;
        search_from = l_end;
        count += 1;
        if first_only {
            break;
        }
    }
    if count == 0 {
        return None;
    }
    result.push_str(&text[orig_last_end..]);
    Some((result, count))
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
