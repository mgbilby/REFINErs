//! Row sorting: multi-key, type-aware, stable sorting for grids.
//!
//! Provides the sorting primitive that OpenRefine exposes through its
//! column header menus ("Sort..." dialog). Supports:
//!
//! - **Multi-key sorting**: sort by several columns in sequence (like
//!   SQL `ORDER BY a, b DESC`)
//! - **Type-aware comparison**: numbers compare numerically, strings
//!   lexicographically, booleans false<true, dates chronologically
//!   (ISO-8601 strings sort correctly as text)
//! - **Null handling**: nulls sort last in ascending order, first in
//!   descending (matching OpenRefine's default)
//! - **Stable sort**: rows with equal keys preserve their original
//!   relative order
//! - **Mixed types**: when a column contains different value types,
//!   values are grouped by type name (boolean < date < error < number
//!   < string < null), then compared within type
//!
//! The pure functions [`sort_rows`] and [`sort_grid`] return a new
//! [`Grid`] with rows reordered; [`sorted_row_indices`] and
//! [`sorted_grid_row_indices`] return view-only row indices.

use std::cmp::Ordering;

use crate::error::RefineError;
use crate::grid::{Grid, GridMode, Record};
use crate::value::CellValue;

/// Sort direction for a single sort key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDirection {
    /// Ascending: smallest values first, nulls last.
    Ascending,
    /// Descending: largest values first, nulls first.
    Descending,
}

impl SortDirection {
    /// Returns the reversed direction.
    pub fn reversed(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }
}

/// A single sort key: which column to sort by, and in which direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortKey {
    /// 0-based column index.
    pub column: usize,
    /// Sort direction for this key.
    pub direction: SortDirection,
}

impl SortKey {
    /// Creates an ascending sort key for `column`.
    pub fn asc(column: usize) -> Self {
        Self {
            column,
            direction: SortDirection::Ascending,
        }
    }

    /// Creates a descending sort key for `column`.
    pub fn desc(column: usize) -> Self {
        Self {
            column,
            direction: SortDirection::Descending,
        }
    }
}

/// Type rank for mixed-type column sorting. Lower ranks sort first
/// in ascending order. The ordering (boolean < date < error < number
/// < string) groups values by type before comparing within type,
/// matching OpenRefine's behavior of clustering same-typed values
/// together when a column has mixed content.
fn type_rank(value: &CellValue) -> u8 {
    match value {
        CellValue::Boolean(_) => 0,
        CellValue::Date(_) => 1,
        CellValue::Error(_) => 2,
        CellValue::Number(_) => 3,
        CellValue::String(_) => 4,
        CellValue::Null => 5, // null always last in ascending
    }
}

/// Compares two cell values for sorting purposes.
///
/// Values of the same type compare naturally (numbers numerically,
/// strings lexicographically, etc.). Values of different types are
/// ordered by `type_rank`. Null compares as greater than everything
/// (sorts last in ascending); the caller reverses for descending.
pub fn compare_cell_values(a: &CellValue, b: &CellValue) -> Ordering {
    // Fast path: same-type comparison.
    match (a, b) {
        (CellValue::Null, CellValue::Null) => return Ordering::Equal,
        (CellValue::Null, _) => return Ordering::Greater,
        (_, CellValue::Null) => return Ordering::Less,
        (CellValue::Number(x), CellValue::Number(y)) => {
            // Handle NaN: NaN sorts after all other numbers.
            match (x.is_nan(), y.is_nan()) {
                (true, true) => return Ordering::Equal,
                (true, false) => return Ordering::Greater,
                (false, true) => return Ordering::Less,
                (false, false) => {
                    // Normalize -0.0 == 0.0 for comparison.
                    let x_norm = if *x == 0.0 { 0.0 } else { *x };
                    let y_norm = if *y == 0.0 { 0.0 } else { *y };
                    return x_norm.partial_cmp(&y_norm).unwrap_or(Ordering::Equal);
                }
            }
        }
        (CellValue::String(x), CellValue::String(y)) => return x.cmp(y),
        (CellValue::Boolean(x), CellValue::Boolean(y)) => return x.cmp(y),
        (CellValue::Date(x), CellValue::Date(y)) => {
            // ISO-8601 UTC strings sort chronologically as text.
            return x.cmp(y);
        }
        (CellValue::Error(x), CellValue::Error(y)) => return x.cmp(y),
        _ => {}
    }
    // Mixed types: order by type rank.
    type_rank(a).cmp(&type_rank(b))
}

/// Pre-extracted, borrowed sort key value for decorate-sort-undecorate.
/// Preserves the exact ordering of [`compare_cell_values`] (including
/// `type_rank`, `NaN` last among numbers, `-0.0 == 0.0`, and `Missing`
/// before every present cell).
#[derive(Clone, Copy)]
enum ExtractedKey<'a> {
    Missing,
    Boolean(bool),
    Date(&'a str),
    Error(&'a str),
    /// Non-NaN number with `-0.0` normalized to `0.0`.
    Number(f64),
    /// `f64::NAN`, ordered after all non-NaN numbers and before strings.
    Nan,
    String(&'a str),
    Null,
}

impl<'a> ExtractedKey<'a> {
    #[inline]
    fn from_row(row: &'a crate::row::Row, column: usize) -> Self {
        match row.get(column) {
            None => Self::Missing,
            Some(cell) => Self::from_value(cell.value()),
        }
    }

    #[inline]
    fn from_value(value: &'a CellValue) -> Self {
        match value {
            CellValue::Boolean(b) => Self::Boolean(*b),
            CellValue::Date(s) => Self::Date(s.as_str()),
            CellValue::Error(s) => Self::Error(s.as_str()),
            CellValue::Number(n) => {
                if n.is_nan() {
                    Self::Nan
                } else if *n == 0.0 {
                    Self::Number(0.0)
                } else {
                    Self::Number(*n)
                }
            }
            CellValue::String(s) => Self::String(s.as_str()),
            CellValue::Null => Self::Null,
        }
    }

    #[inline]
    fn rank(&self) -> u8 {
        match self {
            Self::Missing => 0,
            Self::Boolean(_) => 1,
            Self::Date(_) => 2,
            Self::Error(_) => 3,
            Self::Number(_) => 4,
            Self::Nan => 5,
            Self::String(_) => 6,
            Self::Null => 7,
        }
    }

    #[inline]
    fn cmp_key(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::String(a), Self::String(b)) => a.cmp(b),
            (Self::Number(a), Self::Number(b)) => a.partial_cmp(b).unwrap_or(Ordering::Equal),
            (Self::Missing, Self::Missing)
            | (Self::Nan, Self::Nan)
            | (Self::Null, Self::Null) => Ordering::Equal,
            (Self::Boolean(a), Self::Boolean(b)) => a.cmp(b),
            (Self::Date(a), Self::Date(b)) | (Self::Error(a), Self::Error(b)) => a.cmp(b),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

/// Borrowed string sort key with an inline 8-byte big-endian prefix so
/// most comparisons resolve in a single integer compare without
/// dereferencing the heap string buffer.
#[derive(Clone, Copy)]
struct StrKey<'a> {
    prefix: u64,
    txt: &'a str,
}

impl<'a> StrKey<'a> {
    #[inline(always)]
    fn new(txt: &'a str) -> Self {
        let bytes = txt.as_bytes();
        let mut buf = [0u8; 8];
        let n = bytes.len().min(8);
        buf[..n].copy_from_slice(&bytes[..n]);
        Self {
            prefix: u64::from_be_bytes(buf),
            txt,
        }
    }

    #[inline(always)]
    fn cmp_fast(&self, other: &Self) -> Ordering {
        match self.prefix.cmp(&other.prefix) {
            Ordering::Equal => {
                let ab = self.txt.as_bytes();
                let bb = other.txt.as_bytes();
                if ab.len() <= 8 && bb.len() <= 8 {
                    ab.len().cmp(&bb.len())
                } else {
                    let ta = ab.get(8..).unwrap_or(&[]);
                    let tb = bb.get(8..).unwrap_or(&[]);
                    ta.cmp(tb)
                }
            }
            ord => ord,
        }
    }
}

#[inline(always)]
fn row_str(row: &crate::row::Row, col: usize) -> Option<&str> {
    match row.get(col)?.value() {
        CellValue::String(s) => Some(s.as_str()),
        _ => None,
    }
}

#[inline(always)]
fn cmp_str_dir(a: &StrKey<'_>, b: &StrKey<'_>, dir: SortDirection) -> Ordering {
    match dir {
        SortDirection::Ascending => a.cmp_fast(b),
        SortDirection::Descending => b.cmp_fast(a),
    }
}

#[inline(always)]
fn cmp_ext_dir(a: &ExtractedKey<'_>, b: &ExtractedKey<'_>, dir: SortDirection) -> Ordering {
    match dir {
        SortDirection::Ascending => a.cmp_key(b),
        SortDirection::Descending => b.cmp_key(a),
    }
}

/// Returns item positions `0..count` in stable sorted order by
/// pre-extracting borrowed keys once (O(N * K)) and running in-place
/// `sort_unstable_by` with an explicit `pos` tie-breaker (zero merge
/// buffer allocation, exact stability). Pure string 1-key and 2-key
/// columns use inline [`StrKey`] tuples with no enum tags or indirection.
fn sorted_positions(
    rows: &[crate::row::Row],
    count: usize,
    row_index_of: impl Fn(usize) -> usize,
    keys: &[SortKey],
) -> Vec<usize> {
    if count <= 1 {
        return (0..count).collect();
    }

    if keys.len() == 1 {
        let key = keys[0];
        let mut str_keys: Vec<(StrKey<'_>, usize)> = Vec::with_capacity(count);
        for pos in 0..count {
            let row = &rows[row_index_of(pos)];
            if let Some(txt) = row_str(row, key.column) {
                str_keys.push((StrKey::new(txt), pos));
            } else {
                let mut mixed: Vec<(ExtractedKey<'_>, usize)> = Vec::with_capacity(count);
                for (sk, p) in str_keys {
                    mixed.push((ExtractedKey::String(sk.txt), p));
                }
                mixed.push((ExtractedKey::from_row(row, key.column), pos));
                for rest_pos in (pos + 1)..count {
                    let r = &rows[row_index_of(rest_pos)];
                    mixed.push((ExtractedKey::from_row(r, key.column), rest_pos));
                }
                mixed.sort_unstable_by(|a, b| {
                    cmp_ext_dir(&a.0, &b.0, key.direction).then_with(|| a.1.cmp(&b.1))
                });
                return mixed.into_iter().map(|(_, p)| p).collect();
            }
        }
        str_keys.sort_unstable_by(|a, b| {
            cmp_str_dir(&a.0, &b.0, key.direction).then_with(|| a.1.cmp(&b.1))
        });
        return str_keys.into_iter().map(|(_, p)| p).collect();
    }

    if keys.len() == 2 {
        let k0 = keys[0];
        let k1 = keys[1];
        let mut str_keys: Vec<(StrKey<'_>, StrKey<'_>, usize)> = Vec::with_capacity(count);
        for pos in 0..count {
            let row = &rows[row_index_of(pos)];
            if let (Some(t0), Some(t1)) = (row_str(row, k0.column), row_str(row, k1.column)) {
                str_keys.push((StrKey::new(t0), StrKey::new(t1), pos));
            } else {
                let mut flat_keys: Vec<ExtractedKey<'_>> = Vec::with_capacity(count * 2);
                for (s0, s1, _) in str_keys {
                    flat_keys.push(ExtractedKey::String(s0.txt));
                    flat_keys.push(ExtractedKey::String(s1.txt));
                }
                flat_keys.push(ExtractedKey::from_row(row, k0.column));
                flat_keys.push(ExtractedKey::from_row(row, k1.column));
                for rest_pos in (pos + 1)..count {
                    let r = &rows[row_index_of(rest_pos)];
                    flat_keys.push(ExtractedKey::from_row(r, k0.column));
                    flat_keys.push(ExtractedKey::from_row(r, k1.column));
                }
                return sort_flat_keys(&flat_keys, count, keys);
            }
        }
        str_keys.sort_unstable_by(|a, b| {
            cmp_str_dir(&a.0, &b.0, k0.direction)
                .then_with(|| cmp_str_dir(&a.1, &b.1, k1.direction))
                .then_with(|| a.2.cmp(&b.2))
        });
        return str_keys.into_iter().map(|(_, _, p)| p).collect();
    }

    let num_keys = keys.len();
    let mut flat_keys: Vec<ExtractedKey<'_>> = Vec::with_capacity(count * num_keys);
    for pos in 0..count {
        let row = &rows[row_index_of(pos)];
        for key in keys {
            flat_keys.push(ExtractedKey::from_row(row, key.column));
        }
    }
    sort_flat_keys(&flat_keys, count, keys)
}

fn sort_flat_keys(flat_keys: &[ExtractedKey<'_>], count: usize, keys: &[SortKey]) -> Vec<usize> {
    let num_keys = keys.len();
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_unstable_by(|&a, &b| {
        let ka = &flat_keys[a * num_keys..(a + 1) * num_keys];
        let kb = &flat_keys[b * num_keys..(b + 1) * num_keys];
        for (k_idx, key) in keys.iter().enumerate() {
            let ord = cmp_ext_dir(&ka[k_idx], &kb[k_idx], key.direction);
            if ord != Ordering::Equal {
                return ord;
            }
        }
        a.cmp(&b)
    });
    order
}

fn validate_sort_keys(grid: &Grid, keys: &[SortKey]) -> Result<(), RefineError> {
    if keys.is_empty() {
        return Err(RefineError::Expression(
            "sort requires at least one sort key".to_string(),
        ));
    }
    let width = grid.column_model().len();
    for key in keys {
        if key.column >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: key.column,
                len: width,
            });
        }
    }
    Ok(())
}

fn with_rows_preserving_mode(grid: &Grid, rows: Vec<crate::row::Row>) -> Result<Grid, RefineError> {
    let mut result = Grid::with_rows(grid.column_model().clone(), rows)?;
    result.set_mode(grid.mode());
    Ok(result)
}

fn sorted_records(grid: &Grid, keys: &[SortKey]) -> Result<Vec<Record>, RefineError> {
    validate_sort_keys(grid, keys)?;
    let records = grid.records();
    if records.len() <= 1 {
        return Ok(records);
    }
    let rows = grid.rows();
    let order = sorted_positions(rows, records.len(), |i| records[i].from_row_index, keys);
    Ok(order.into_iter().map(|i| records[i]).collect())
}

/// Returns a new [`Grid`] with rows sorted independently by the given keys.
///
/// The sort is **stable**: rows that compare equal on all keys
/// preserve their original relative order. The column model, grid
/// mode, and all cell data (including recon, flags, stars) are
/// preserved — only row order changes. This is the explicit flat-row
/// API; use [`sort_grid`] for mode-aware record sorting.
///
/// Returns an error if any sort key references a column index that
/// doesn't exist, or if `keys` is empty.
pub fn sort_rows(grid: &Grid, keys: &[SortKey]) -> Result<Grid, RefineError> {
    let indices = sorted_row_indices(grid, keys)?;
    let rows = grid.rows();
    let sorted: Vec<crate::row::Row> = indices.into_iter().map(|i| rows[i].clone()).collect();
    with_rows_preserving_mode(grid, sorted)
}

/// Returns a new [`Grid`] sorted according to its mode.
///
/// Rows mode delegates to [`sort_rows`]. Records mode stable-sorts
/// whole records by their first row, preserving every record's
/// internal row order and keeping all of its rows contiguous.
pub fn sort_grid(grid: &Grid, keys: &[SortKey]) -> Result<Grid, RefineError> {
    match grid.mode() {
        GridMode::Rows => sort_rows(grid, keys),
        GridMode::Records => {
            let records = sorted_records(grid, keys)?;
            let mut rows = Vec::with_capacity(grid.len());
            for record in records {
                rows.extend(
                    grid.rows()[record.from_row_index..=record.to_row_index]
                        .iter()
                        .cloned(),
                );
            }
            with_rows_preserving_mode(grid, rows)
        }
    }
}

/// Returns the original row indices in flat sorted order without
/// modifying the grid. This is the explicit row-wise counterpart to
/// [`sorted_grid_row_indices`].
pub fn sorted_row_indices(grid: &Grid, keys: &[SortKey]) -> Result<Vec<usize>, RefineError> {
    validate_sort_keys(grid, keys)?;
    let rows = grid.rows();
    if rows.len() <= 1 {
        return Ok((0..rows.len()).collect());
    }
    Ok(sorted_positions(rows, rows.len(), |i| i, keys))
}

/// Returns original row indices in mode-aware sorted order.
///
/// Records mode sorts record heads and then flattens each complete
/// record in its original internal order, so records never interleave.
pub fn sorted_grid_row_indices(grid: &Grid, keys: &[SortKey]) -> Result<Vec<usize>, RefineError> {
    match grid.mode() {
        GridMode::Rows => sorted_row_indices(grid, keys),
        GridMode::Records => Ok(sorted_records(grid, keys)?
            .into_iter()
            .flat_map(|record| record.from_row_index..=record.to_row_index)
            .collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;

    fn make_grid(rows: Vec<Vec<CellValue>>) -> Grid {
        let width = rows.first().map(|r| r.len()).unwrap_or(1);
        let names: Vec<String> = (0..width).map(|i| format!("col{i}")).collect();
        let cm = ColumnModel::new(names).unwrap();
        let grid_rows: Vec<Row> = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, grid_rows).unwrap()
    }

    fn col_values(grid: &Grid, col: usize) -> Vec<CellValue> {
        grid.rows()
            .iter()
            .map(|r| r.get(col).unwrap().value().clone())
            .collect()
    }

    fn make_records(rows: Vec<(&str, &str)>) -> Grid {
        let columns = ColumnModel::new(vec!["key".to_string(), "value".to_string()]).unwrap();
        let rows = rows
            .into_iter()
            .map(|(key, value)| {
                Row::from_values(vec![CellValue::string(key), CellValue::string(value)])
            })
            .collect();
        let mut grid = Grid::with_rows(columns, rows).unwrap();
        grid.set_mode(GridMode::Records);
        grid
    }

    // ---- compare_cell_values ----

    #[test]
    fn compare_numbers_numerically() {
        assert_eq!(
            compare_cell_values(&CellValue::number(2.0), &CellValue::number(10.0)),
            Ordering::Less
        );
        assert_eq!(
            compare_cell_values(&CellValue::number(10.0), &CellValue::number(2.0)),
            Ordering::Greater
        );
        assert_eq!(
            compare_cell_values(&CellValue::number(5.0), &CellValue::number(5.0)),
            Ordering::Equal
        );
    }

    // compare negative zero equals positive zero
    #[test]
    fn compare_negative_zero_equals_positive() {
        assert_eq!(
            compare_cell_values(&CellValue::number(-0.0), &CellValue::number(0.0)),
            Ordering::Equal
        );
    }

    #[test]
    fn compare_nan_sorts_after_numbers() {
        assert_eq!(
            compare_cell_values(&CellValue::number(f64::NAN), &CellValue::number(1.0)),
            Ordering::Greater
        );
        assert_eq!(
            compare_cell_values(&CellValue::number(1.0), &CellValue::number(f64::NAN)),
            Ordering::Less
        );
    }

    #[test]
    fn compare_strings_lexicographically() {
        assert_eq!(
            compare_cell_values(&CellValue::string("apple"), &CellValue::string("banana")),
            Ordering::Less
        );
        assert_eq!(
            compare_cell_values(&CellValue::string("banana"), &CellValue::string("apple")),
            Ordering::Greater
        );
    }

    #[test]
    fn compare_booleans_false_before_true() {
        assert_eq!(
            compare_cell_values(&CellValue::boolean(false), &CellValue::boolean(true)),
            Ordering::Less
        );
    }

    #[test]
    fn compare_dates_chronologically() {
        let d1 = CellValue::date("2026-01-01T00:00:00Z").unwrap();
        let d2 = CellValue::date("2026-06-01T00:00:00Z").unwrap();
        assert_eq!(compare_cell_values(&d1, &d2), Ordering::Less);
    }

    #[test]
    fn compare_null_sorts_last() {
        assert_eq!(
            compare_cell_values(&CellValue::Null, &CellValue::string("a")),
            Ordering::Greater
        );
        assert_eq!(
            compare_cell_values(&CellValue::string("a"), &CellValue::Null),
            Ordering::Less
        );
        assert_eq!(
            compare_cell_values(&CellValue::Null, &CellValue::Null),
            Ordering::Equal
        );
    }

    #[test]
    fn compare_mixed_types_by_rank() {
        // boolean < date < error < number < string < null
        assert_eq!(
            compare_cell_values(&CellValue::boolean(true), &CellValue::number(1.0)),
            Ordering::Less
        );
        assert_eq!(
            compare_cell_values(&CellValue::number(1.0), &CellValue::string("a")),
            Ordering::Less
        );
        assert_eq!(
            compare_cell_values(&CellValue::string("a"), &CellValue::Null),
            Ordering::Less
        );
    }

    // ---- sort_rows ----

    #[test]
    fn sort_ascending_numbers() {
        let g = make_grid(vec![
            vec![CellValue::number(3.0)],
            vec![CellValue::number(1.0)],
            vec![CellValue::number(2.0)],
        ]);
        let sorted = sort_rows(&g, &[SortKey::asc(0)]).unwrap();
        assert_eq!(
            col_values(&sorted, 0),
            vec![
                CellValue::number(1.0),
                CellValue::number(2.0),
                CellValue::number(3.0)
            ]
        );
    }

    #[test]
    fn sort_descending_numbers() {
        let g = make_grid(vec![
            vec![CellValue::number(1.0)],
            vec![CellValue::number(3.0)],
            vec![CellValue::number(2.0)],
        ]);
        let sorted = sort_rows(&g, &[SortKey::desc(0)]).unwrap();
        assert_eq!(
            col_values(&sorted, 0),
            vec![
                CellValue::number(3.0),
                CellValue::number(2.0),
                CellValue::number(1.0)
            ]
        );
    }

    #[test]
    fn sort_descending_nulls_first() {
        let g = make_grid(vec![
            vec![CellValue::number(1.0)],
            vec![CellValue::Null],
            vec![CellValue::number(2.0)],
        ]);
        let sorted = sort_rows(&g, &[SortKey::desc(0)]).unwrap();
        // Descending reverses the comparison: null (which compares
        // Greater) becomes first.
        assert_eq!(col_values(&sorted, 0)[0], CellValue::Null);
    }

    #[test]
    fn sort_ascending_nulls_last() {
        let g = make_grid(vec![
            vec![CellValue::Null],
            vec![CellValue::number(1.0)],
            vec![CellValue::number(2.0)],
        ]);
        let sorted = sort_rows(&g, &[SortKey::asc(0)]).unwrap();
        assert_eq!(col_values(&sorted, 0)[2], CellValue::Null);
    }

    #[test]
    fn sort_strings_alphabetically() {
        let g = make_grid(vec![
            vec![CellValue::string("charlie")],
            vec![CellValue::string("alice")],
            vec![CellValue::string("bob")],
        ]);
        let sorted = sort_rows(&g, &[SortKey::asc(0)]).unwrap();
        assert_eq!(
            col_values(&sorted, 0),
            vec![
                CellValue::string("alice"),
                CellValue::string("bob"),
                CellValue::string("charlie")
            ]
        );
    }

    #[test]
    fn sort_multi_key() {
        // Sort by dept (asc), then salary (desc).
        let g = make_grid(vec![
            vec![CellValue::string("Eng"), CellValue::number(90.0)],
            vec![CellValue::string("Sales"), CellValue::number(70.0)],
            vec![CellValue::string("Eng"), CellValue::number(95.0)],
            vec![CellValue::string("Sales"), CellValue::number(80.0)],
        ]);
        let sorted = sort_rows(&g, &[SortKey::asc(0), SortKey::desc(1)]).unwrap();
        let depts = col_values(&sorted, 0);
        let salaries = col_values(&sorted, 1);
        assert_eq!(
            depts,
            vec![
                CellValue::string("Eng"),
                CellValue::string("Eng"),
                CellValue::string("Sales"),
                CellValue::string("Sales")
            ]
        );
        assert_eq!(
            salaries,
            vec![
                CellValue::number(95.0),
                CellValue::number(90.0),
                CellValue::number(80.0),
                CellValue::number(70.0)
            ]
        );
    }

    #[test]
    fn sort_is_stable() {
        // Rows with equal sort keys preserve original order.
        let g = make_grid(vec![
            vec![CellValue::string("a"), CellValue::number(1.0)],
            vec![CellValue::string("b"), CellValue::number(1.0)],
            vec![CellValue::string("c"), CellValue::number(1.0)],
        ]);
        // Sort by col1 (all equal) — original order preserved.
        let sorted = sort_rows(&g, &[SortKey::asc(1)]).unwrap();
        assert_eq!(
            col_values(&sorted, 0),
            vec![
                CellValue::string("a"),
                CellValue::string("b"),
                CellValue::string("c")
            ]
        );
    }

    #[test]
    fn sort_preserves_flagged_starred() {
        let cm = ColumnModel::new(vec!["v".to_string()]).unwrap();
        let mut r0 = Row::from_values(vec![CellValue::number(2.0)]);
        r0.set_flagged(true);
        let mut r1 = Row::from_values(vec![CellValue::number(1.0)]);
        r1.set_starred(true);
        let g = Grid::with_rows(cm, vec![r0, r1]).unwrap();

        let sorted = sort_rows(&g, &[SortKey::asc(0)]).unwrap();
        // After sorting ascending: r1 (value 1) first, r0 (value 2) second.
        assert!(sorted.rows()[0].starred());
        assert!(!sorted.rows()[0].flagged());
        assert!(sorted.rows()[1].flagged());
        assert!(!sorted.rows()[1].starred());
    }

    #[test]
    fn sort_empty_keys_errors() {
        let g = make_grid(vec![vec![CellValue::number(1.0)]]);
        assert!(sort_rows(&g, &[]).is_err());
    }

    #[test]
    fn sort_out_of_bounds_column_errors() {
        let g = make_grid(vec![vec![CellValue::number(1.0)]]);
        assert!(sort_rows(&g, &[SortKey::asc(5)]).is_err());
    }

    #[test]
    fn sort_empty_grid() {
        let cm = ColumnModel::new(vec!["a".to_string()]).unwrap();
        let g = Grid::new(cm);
        let sorted = sort_rows(&g, &[SortKey::asc(0)]).unwrap();
        assert_eq!(sorted.len(), 0);
    }

    #[test]
    fn sort_mixed_types_groups_by_type() {
        let g = make_grid(vec![
            vec![CellValue::string("hello")],
            vec![CellValue::number(42.0)],
            vec![CellValue::boolean(true)],
            vec![CellValue::string("world")],
            vec![CellValue::number(7.0)],
        ]);
        let sorted = sort_rows(&g, &[SortKey::asc(0)]).unwrap();
        // Type rank: boolean(0) < number(3) < string(4)
        let values = col_values(&sorted, 0);
        assert_eq!(values[0], CellValue::boolean(true));
        assert_eq!(values[1], CellValue::number(7.0));
        assert_eq!(values[2], CellValue::number(42.0));
        assert_eq!(values[3], CellValue::string("hello"));
        assert_eq!(values[4], CellValue::string("world"));
    }

    // sort grid records moves whole records and preserves mode
    #[test]
    fn sort_grid_recs_moves_whole_recs_keep() {
        let grid = make_records(vec![
            ("B", "head-b"),
            ("", "continuation-b"),
            ("A", "head-a"),
            ("", "continuation-a"),
            ("C", "head-c"),
            ("", "continuation-c"),
        ]);
        let keys = [SortKey::asc(0)];
        assert_eq!(
            sorted_grid_row_indices(&grid, &keys).unwrap(),
            vec![2, 3, 0, 1, 4, 5]
        );

        let sorted = sort_grid(&grid, &keys).unwrap();
        assert_eq!(sorted.mode(), GridMode::Records);
        assert_eq!(
            col_values(&sorted, 0),
            vec![
                CellValue::string("A"),
                CellValue::string(""),
                CellValue::string("B"),
                CellValue::string(""),
                CellValue::string("C"),
                CellValue::string(""),
            ]
        );
        assert_eq!(
            col_values(&sorted, 1),
            vec![
                CellValue::string("head-a"),
                CellValue::string("continuation-a"),
                CellValue::string("head-b"),
                CellValue::string("continuation-b"),
                CellValue::string("head-c"),
                CellValue::string("continuation-c"),
            ]
        );
        assert_eq!(
            sorted
                .records()
                .iter()
                .map(|record| (record.from_row_index, record.to_row_index))
                .collect::<Vec<_>>(),
            vec![(0, 1), (2, 3), (4, 5)]
        );

        // The explicit flat API still sorts rows independently, but it
        // no longer resets the grid's mode as a side effect.
        assert_eq!(sort_rows(&grid, &keys).unwrap().mode(), GridMode::Records);
    }

    // sort grid records is stable and supports multiple keys
    #[test]
    fn sort_grid_recs_stable_supp_multi_keys() {
        let grid = make_records(vec![
            ("X", "2"),
            ("", "continuation-x2"),
            ("X", "1"),
            ("", "continuation-x1"),
            ("A", "0"),
            ("", "continuation-a"),
        ]);
        assert_eq!(
            sorted_grid_row_indices(&grid, &[SortKey::asc(0)]).unwrap(),
            vec![4, 5, 0, 1, 2, 3],
            "equal X heads retain their original record order"
        );
        assert_eq!(
            sorted_grid_row_indices(&grid, &[SortKey::asc(0), SortKey::asc(1)]).unwrap(),
            vec![4, 5, 2, 3, 0, 1],
            "the second key compares record heads only"
        );
    }

    // ---- sorted_row_indices ----

    #[test]
    fn sorted_indices_returns_permutation() {
        let g = make_grid(vec![
            vec![CellValue::number(3.0)],
            vec![CellValue::number(1.0)],
            vec![CellValue::number(2.0)],
        ]);
        let indices = sorted_row_indices(&g, &[SortKey::asc(0)]).unwrap();
        assert_eq!(indices, vec![1, 2, 0]); // original rows 1,2,0 in sorted order
    }

    #[test]
    fn sorted_indices_descending() {
        let g = make_grid(vec![
            vec![CellValue::number(1.0)],
            vec![CellValue::number(3.0)],
            vec![CellValue::number(2.0)],
        ]);
        let indices = sorted_row_indices(&g, &[SortKey::desc(0)]).unwrap();
        assert_eq!(indices, vec![1, 2, 0]);
    }

    #[test]
    fn sort_direction_reversed() {
        assert_eq!(
            SortDirection::Ascending.reversed(),
            SortDirection::Descending
        );
        assert_eq!(
            SortDirection::Descending.reversed(),
            SortDirection::Ascending
        );
    }

    // StrKey prefix comparison matches str::cmp across boundary cases
    #[test]
    fn str_key_cmp_matches_str_cmp() {
        let samples = [
            "",
            "\0",
            "\0\0",
            "a",
            "a\0",
            "a\0x",
            "a\0\0\0\0\0\0\0",
            "a\0\0\0\0\0\0\0\0",
            "a\0\0\0\0\0\0\0x",
            "ab",
            "abcdefgh",
            "abcdefghi",
            "abcdefghj",
            "alice",
            "bob",
            "café",
            "straße",
            "東京",
        ];
        for a in samples {
            for b in samples {
                let ka = StrKey::new(a);
                let kb = StrKey::new(b);
                assert_eq!(ka.cmp_fast(&kb), a.cmp(b), "mismatch for {a:?} vs {b:?}");
            }
        }
    }

    // Pure string and mixed 1/2/3-key sorts stay stable in both directions
    #[test]
    fn sort_str_multi_key_stability() {
        let str_grid = make_grid(vec![
            vec![
                CellValue::string("abcdefgh2"),
                CellValue::string("b"),
                CellValue::string("r0"),
            ],
            vec![
                CellValue::string("abcdefgh1"),
                CellValue::string("b"),
                CellValue::string("r1"),
            ],
            vec![
                CellValue::string("abcdefgh1"),
                CellValue::string("a"),
                CellValue::string("r2"),
            ],
            vec![
                CellValue::string("abcdefgh1"),
                CellValue::string("a"),
                CellValue::string("r3"),
            ],
            vec![
                CellValue::string("alpha"),
                CellValue::string("z"),
                CellValue::string("r4"),
            ],
        ]);
        assert_eq!(
            sorted_row_indices(&str_grid, &[SortKey::asc(0)]).unwrap(),
            vec![1, 2, 3, 0, 4]
        );
        assert_eq!(
            sorted_row_indices(&str_grid, &[SortKey::desc(0)]).unwrap(),
            vec![4, 0, 1, 2, 3]
        );
        assert_eq!(
            sorted_row_indices(&str_grid, &[SortKey::asc(0), SortKey::asc(1)]).unwrap(),
            vec![2, 3, 1, 0, 4]
        );
        assert_eq!(
            sorted_row_indices(&str_grid, &[SortKey::asc(0), SortKey::desc(1)]).unwrap(),
            vec![1, 2, 3, 0, 4]
        );
        assert_eq!(
            sorted_row_indices(
                &str_grid,
                &[SortKey::asc(0), SortKey::asc(1), SortKey::desc(2)]
            )
            .unwrap(),
            vec![3, 2, 1, 0, 4]
        );

        // Mixed fallback after initial string prefix preserves stability.
        let mixed = make_grid(vec![
            vec![CellValue::string("b"), CellValue::string("x")],
            vec![CellValue::string("a"), CellValue::string("y")],
            vec![CellValue::string("a"), CellValue::number(1.0)],
            vec![CellValue::Null, CellValue::string("y")],
            vec![CellValue::string("a"), CellValue::number(1.0)],
        ]);
        assert_eq!(
            sorted_row_indices(&mixed, &[SortKey::asc(0)]).unwrap(),
            vec![1, 2, 4, 0, 3]
        );
        assert_eq!(
            sorted_row_indices(&mixed, &[SortKey::asc(0), SortKey::asc(1)]).unwrap(),
            vec![2, 4, 1, 0, 3]
        );
    }
}
