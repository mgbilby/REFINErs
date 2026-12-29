//! Columnar copy-on-write storage (`ColumnStore`) and the unified
//! [`DataBackend`] abstraction (Phase 3 architecture scaffold).
//!
//! This module is a pure-Rust, zero-new-dependency counterpart to
//! [`Grid`]'s row-oriented `Vec<Row>` storage. It keeps each column
//! contiguously inside an `Arc<ColumnData>` so that:
//!
//! - **Snapshots and undo/redo states are O(1)** for untouched columns
//!   (cloning only `Arc` pointers rather than deep-cloning every cell).
//! - **Single-column transforms are copy-on-write** via [`Arc::make_mut`],
//!   cloning only the mutated column's value buffer when shared.
//! - **Unreconciled cells pay zero metadata overhead** because [`Recon`]
//!   and [`CellExtData`] live in sparse `BTreeMap<usize, _>` side tables
//!   instead of being embedded inline in every cell.
//! - **Typed fast paths** store homogeneous string columns as
//!   `Vec<String>` and homogeneous numeric columns as `Vec<f64>`,
//!   avoiding per-cell enum discriminant/padding overhead and enabling
//!   borrowed `&str` / contiguous `f64` scans for facets and sorting.
//!
//! See `docs/rfc/columnar_store_rfc.md` for memory layout estimates,
//! Web Worker protocol sketches, `DataBackend` routing rules, and the
//! migration roadmap for replacing [`Grid`] internals.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::cell::Cell;
use crate::column::ColumnModel;
use crate::data_extend::CellExtData;
use crate::error::RefineError;
use crate::facet::NumericFacetStats;
use crate::grid::{Grid, GridMode};
use crate::recon::Recon;
use crate::row::Row;
use crate::sort::{compare_cell_values, SortDirection, SortKey};
use crate::value::CellValue;

/// Bit mask for [`Row::flagged`] stored in `ColumnStore::row_flags`.
pub const ROW_FLAG_FLAGGED: u8 = 0b01;

/// Bit mask for [`Row::starred`] stored in `ColumnStore::row_flags`.
pub const ROW_FLAG_STARRED: u8 = 0b10;

/// Contiguous value buffer for a single column.
///
/// Homogeneous string and numeric columns use compact typed vectors;
/// heterogeneous columns (or columns containing `Null`, `Boolean`,
/// `Date`, or `Error` values) fall back to [`ColumnValues::Mixed`].
#[derive(Clone, Debug, PartialEq)]
pub enum ColumnValues {
    /// All cells in this column are [`CellValue::String`].
    Strings(Vec<String>),
    /// All cells in this column are [`CellValue::Number`].
    Numbers(Vec<f64>),
    /// Heterogeneous column values (also used for 0-row columns).
    Mixed(Vec<CellValue>),
}

impl ColumnValues {
    /// Packs `values` into the most compact matching representation.
    ///
    /// Empty vectors use [`ColumnValues::Mixed`] so no type assumption
    /// is encoded for a 0-row column.
    pub fn from_cell_values(values: Vec<CellValue>) -> Self {
        if values.is_empty() {
            return Self::Mixed(values);
        }

        if values.iter().all(|v| matches!(v, CellValue::String(_))) {
            let mut out = Vec::with_capacity(values.len());
            for v in values {
                if let CellValue::String(s) = v {
                    out.push(s);
                }
            }
            return Self::Strings(out);
        }

        if values.iter().all(|v| matches!(v, CellValue::Number(_))) {
            let mut out = Vec::with_capacity(values.len());
            for v in values {
                if let CellValue::Number(n) = v {
                    out.push(n);
                }
            }
            return Self::Numbers(out);
        }

        Self::Mixed(values)
    }

    /// Number of entries (rows) in this column buffer.
    pub fn len(&self) -> usize {
        match self {
            Self::Strings(v) => v.len(),
            Self::Numbers(v) => v.len(),
            Self::Mixed(v) => v.len(),
        }
    }

    /// Returns `true` if this column has zero rows.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Materializes the [`CellValue`] at `row`, if in bounds.
    pub fn get(&self, row: usize) -> Option<CellValue> {
        match self {
            Self::Strings(v) => v.get(row).map(|s| CellValue::String(s.clone())),
            Self::Numbers(v) => v.get(row).map(|&n| CellValue::Number(n)),
            Self::Mixed(v) => v.get(row).cloned(),
        }
    }

    /// Borrows the string value at `row` without cloning, if this cell
    /// is stored as a string.
    pub fn str_at(&self, row: usize) -> Option<&str> {
        match self {
            Self::Strings(v) => v.get(row).map(String::as_str),
            Self::Numbers(_) => None,
            Self::Mixed(v) => v.get(row).and_then(CellValue::as_str),
        }
    }

    /// Borrows the raw string slice if this column uses [`ColumnValues::Strings`].
    pub fn as_strings(&self) -> Option<&[String]> {
        match self {
            Self::Strings(v) => Some(v),
            _ => None,
        }
    }

    /// Borrows the raw numeric slice if this column uses [`ColumnValues::Numbers`].
    pub fn as_numbers(&self) -> Option<&[f64]> {
        match self {
            Self::Numbers(v) => Some(v),
            _ => None,
        }
    }

    /// Compares two rows in this column without allocating or wrapping
    /// typed fast-path values in [`CellValue`].
    fn compare_rows(&self, a: usize, b: usize) -> Ordering {
        match self {
            Self::Strings(v) => v[a].cmp(&v[b]),
            Self::Numbers(v) => cmp_f64(v[a], v[b]),
            Self::Mixed(v) => compare_cell_values(&v[a], &v[b]),
        }
    }

    /// Counts how many positions differ between `self` and `next`.
    /// Callers validate that `self.len() == next.len()` first.
    fn count_changes(&self, next: &[CellValue]) -> usize {
        match self {
            Self::Strings(old) => old
                .iter()
                .zip(next.iter())
                .filter(|&(a, b)| !matches!(b, CellValue::String(bs) if bs == a))
                .count(),
            Self::Numbers(old) => old
                .iter()
                .zip(next.iter())
                .filter(|&(a, b)| !matches!(b, CellValue::Number(bn) if *bn == *a))
                .count(),
            Self::Mixed(old) => old
                .iter()
                .zip(next.iter())
                .filter(|&(a, b)| a != b)
                .count(),
        }
    }
}

/// Columnar storage for one column: a contiguous [`ColumnValues`] buffer
/// plus sparse side tables for reconciliation and extension metadata.
///
/// Unreconciled cells without extension data occupy zero bytes in
/// `recon` and `ext_data`.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnData {
    values: ColumnValues,
    recon: BTreeMap<usize, Recon>,
    ext_data: BTreeMap<usize, CellExtData>,
}

impl ColumnData {
    /// Creates a column from a [`ColumnValues`] buffer with empty
    /// sparse metadata side tables.
    pub fn new(values: ColumnValues) -> Self {
        Self {
            values,
            recon: BTreeMap::new(),
            ext_data: BTreeMap::new(),
        }
    }

    /// Creates a column from boxed [`CellValue`]s, selecting a typed
    /// fast-path representation when homogeneous.
    pub fn from_cell_values(values: Vec<CellValue>) -> Self {
        Self::new(ColumnValues::from_cell_values(values))
    }

    /// Contiguous values stored in this column.
    pub fn values(&self) -> &ColumnValues {
        &self.values
    }

    /// Number of rows in this column.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Returns `true` if this column has zero rows.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Sparse reconciliation metadata map (keyed by 0-based row index).
    pub fn recon_map(&self) -> &BTreeMap<usize, Recon> {
        &self.recon
    }

    /// Sparse data-extension metadata map (keyed by 0-based row index).
    pub fn ext_data_map(&self) -> &BTreeMap<usize, CellExtData> {
        &self.ext_data
    }

    /// Reconciliation metadata for `row`, if present.
    pub fn recon(&self, row: usize) -> Option<&Recon> {
        self.recon.get(&row)
    }

    /// Data-extension metadata for `row`, if present.
    pub fn ext_data(&self, row: usize) -> Option<&CellExtData> {
        self.ext_data.get(&row)
    }

    /// Borrows the string at `row` without cloning, if stored as a string.
    pub fn str_at(&self, row: usize) -> Option<&str> {
        self.values.str_at(row)
    }

    /// Materializes the [`CellValue`] at `row`, if in bounds.
    pub fn cell_value(&self, row: usize) -> Option<CellValue> {
        self.values.get(row)
    }
}

/// Copy-on-write columnar grid store.
///
/// Each column is wrapped in an [`Arc<ColumnData>`] and `row_flags` is
/// wrapped in an `Arc<Vec<u8>>`. Cloning via [`ColumnStore::snapshot`]
/// or restoring via [`ColumnStore::restore`] copies only `Arc` pointers
/// (O(cols), zero cell or flag buffer copy); untouched columns and
/// flags stay shared across snapshots until mutated via [`Arc::make_mut`].
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnStore {
    column_model: ColumnModel,
    columns: Vec<Arc<ColumnData>>,
    row_flags: Arc<Vec<u8>>,
    mode: GridMode,
    row_count: usize,
}

impl ColumnStore {
    /// Converts a row-oriented [`Grid`] into a [`ColumnStore`].
    ///
    /// Homogeneous columns are packed directly into `Strings(Vec<String>)`
    /// or `Numbers(Vec<f64>)` in a single allocation (no intermediate
    /// `Vec<CellValue>`); only cells with `Some(recon)` or `Some(ext_data)`
    /// are inserted into the sparse side tables.
    pub fn from_grid(grid: &Grid) -> Self {
        let col_cnt = grid.column_model().len();
        let row_cnt = grid.len();
        let rows = grid.rows();

        let mut flags_buf = Vec::with_capacity(row_cnt);
        for row in rows {
            let mut flags = 0u8;
            if row.flagged() {
                flags |= ROW_FLAG_FLAGGED;
            }
            if row.starred() {
                flags |= ROW_FLAG_STARRED;
            }
            flags_buf.push(flags);
        }

        let mut cols = Vec::with_capacity(col_cnt);
        for col_idx in 0..col_cnt {
            let vals = pack_col_vals(rows, col_idx);
            let mut recon = BTreeMap::new();
            let mut ext_data = BTreeMap::new();

            for (row_idx, row) in rows.iter().enumerate() {
                let cell = row.get(col_idx).expect("row width invariant");
                if let Some(rc) = cell.recon() {
                    recon.insert(row_idx, rc.clone());
                }
                if let Some(ext) = cell.ext_data() {
                    ext_data.insert(row_idx, ext.clone());
                }
            }

            cols.push(Arc::new(ColumnData {
                values: vals,
                recon,
                ext_data,
            }));
        }

        Self {
            column_model: grid.column_model().clone(),
            columns: cols,
            row_flags: Arc::new(flags_buf),
            mode: grid.mode(),
            row_count: row_cnt,
        }
    }

    /// Materializes this columnar store back into a row-oriented [`Grid`].
    pub fn to_grid(&self) -> Result<Grid, RefineError> {
        let col_cnt = self.columns.len();
        let mut rows = Vec::with_capacity(self.row_count);
        let flags_slice = self.row_flags.as_slice();

        for (row_idx, &flags) in flags_slice.iter().enumerate().take(self.row_count) {
            let mut cells = Vec::with_capacity(col_cnt);
            for col in &self.columns {
                let val = col.values.get(row_idx).expect("row count invariant");
                cells.push(Cell::new(val));
            }
            let mut row = Row::new(cells);
            if flags & ROW_FLAG_FLAGGED != 0 {
                row.set_flagged(true);
            }
            if flags & ROW_FLAG_STARRED != 0 {
                row.set_starred(true);
            }
            rows.push(row);
        }

        // Apply sparse metadata outside the dense cell-building loop so
        // unreconciled columns incur zero per-cell map lookups.
        for (col_idx, col) in self.columns.iter().enumerate() {
            if !col.recon.is_empty() {
                for (&row_idx, rc) in &col.recon {
                    rows[row_idx]
                        .get_mut(col_idx)
                        .expect("row width invariant")
                        .set_recon(Some(rc.clone()));
                }
            }
            if !col.ext_data.is_empty() {
                for (&row_idx, ext) in &col.ext_data {
                    rows[row_idx]
                        .get_mut(col_idx)
                        .expect("row width invariant")
                        .set_ext_data(Some(ext.clone()));
                }
            }
        }

        let mut grid = Grid::with_rows(self.column_model.clone(), rows)?;
        grid.set_mode(self.mode);
        Ok(grid)
    }

    /// Returns a copy-on-write snapshot sharing every column's
    /// `Arc<ColumnData>` pointer and the `Arc<Vec<u8>>` row-flag buffer
    /// (O(cols), zero cell or flag data copy).
    pub fn snapshot(&self) -> Self {
        Self {
            column_model: self.column_model.clone(),
            columns: self.columns.iter().map(Arc::clone).collect(),
            row_flags: Arc::clone(&self.row_flags),
            mode: self.mode,
            row_count: self.row_count,
        }
    }

    /// Restores this store to match `snapshot` using copy-on-write pointer
    /// copies only (O(cols), zero cell or flag data copy), reusing the
    /// column vector allocation when possible.
    pub fn restore(&mut self, snapshot: &Self) {
        self.column_model = snapshot.column_model.clone();
        self.columns.clear();
        self.columns.extend(snapshot.columns.iter().map(Arc::clone));
        self.row_flags = Arc::clone(&snapshot.row_flags);
        self.mode = snapshot.mode;
        self.row_count = snapshot.row_count;
    }

    /// Replaces the value buffer of column `col` using copy-on-write
    /// semantics (`Arc::make_mut`), leaving every other column's `Arc`
    /// untouched and preserving sparse `recon` / `ext_data` side tables
    /// (matching [`Cell::set_value`]).
    ///
    /// Returns the number of cells whose value changed. If zero cells
    /// changed, `Arc::make_mut` is not called so snapshots continue to
    /// share the exact same allocation.
    pub fn replace_column_values(
        &mut self,
        col: usize,
        values: Vec<CellValue>,
    ) -> Result<usize, RefineError> {
        self.check_column(col)?;
        if values.len() != self.row_count {
            return Err(RefineError::RowIndexOutOfBounds {
                index: values.len(),
                len: self.row_count,
            });
        }

        let changed = self.columns[col].values.count_changes(&values);
        if changed == 0 {
            return Ok(0);
        }

        let next_values = ColumnValues::from_cell_values(values);
        let col_mut = Arc::make_mut(&mut self.columns[col]);
        col_mut.values = next_values;
        Ok(changed)
    }

    /// Trims leading and trailing Unicode whitespace from every string cell
    /// in column `col`, matching GREL `trim()` / `str::trim()` semantics.
    ///
    /// Non-string cells (`Null`, `Number`, `Boolean`, `Date`, `Error`) are
    /// left untouched. Preserves sparse `recon` / `ext_data` side tables.
    ///
    /// Uses an ASCII byte fast path (including vertical tab `0x0B` to match
    /// Unicode `White_Space`) and mutates strings strictly in place. If zero
    /// cells change, [`Arc::make_mut`] is never called so snapshots keep
    /// sharing the exact same `Arc<ColumnData>`.
    ///
    /// Returns the number of cells actually modified.
    pub fn trim_column(&mut self, col: usize) -> Result<usize, RefineError> {
        self.transform_column_strings(col, needs_trim, trim_string_in_place)
    }

    /// Lowercases every string cell in column `col`, matching GREL
    /// `toLowercase()` / `str::to_lowercase()` semantics.
    ///
    /// Non-string cells (`Null`, `Number`, `Boolean`, `Date`, `Error`) are
    /// left untouched. Preserves sparse `recon` / `ext_data` side tables.
    ///
    /// Uses an ASCII byte fast path that skips already-lowercase strings
    /// and mutates ASCII strings in place without heap allocation, falling
    /// back to `str::to_lowercase()` when non-ASCII bytes are present (so
    /// context-sensitive rules like Greek final sigma match GREL exactly).
    /// If zero cells change, [`Arc::make_mut`] is never called.
    ///
    /// Returns the number of cells actually modified.
    pub fn to_lowercase_column(&mut self, col: usize) -> Result<usize, RefineError> {
        self.transform_column_strings(col, needs_lowercase, lowercase_string_in_place)
    }

    /// Uppercases every string cell in column `col`, matching GREL
    /// `toUppercase()` / `str::to_uppercase()` semantics.
    ///
    /// Non-string cells (`Null`, `Number`, `Boolean`, `Date`, `Error`) are
    /// left untouched. Preserves sparse `recon` / `ext_data` side tables.
    ///
    /// Uses an ASCII byte fast path that skips already-uppercase strings
    /// and mutates ASCII strings in place without heap allocation, falling
    /// back to `str::to_uppercase()` when non-ASCII bytes are present (e.g.,
    /// `"straße"` -> `"STRASSE"`). If zero cells change, [`Arc::make_mut`]
    /// is never called.
    ///
    /// Returns the number of cells actually modified.
    pub fn to_uppercase_column(&mut self, col: usize) -> Result<usize, RefineError> {
        self.transform_column_strings(col, needs_uppercase, uppercase_string_in_place)
    }

    /// Collapses every run of Unicode whitespace in string cells of column
    /// `col` to a single ASCII space, matching
    /// [`crate::transforms::collapse_whitespace`] 1:1.
    ///
    /// Non-string cells are left untouched and sparse `recon` / `ext_data`
    /// side tables are preserved. If zero cells change, [`Arc::make_mut`] is
    /// never called so snapshots keep sharing the same `Arc<ColumnData>`.
    pub fn collapse_ws_col(&mut self, col: usize) -> Result<usize, RefineError> {
        self.transform_column_strings(col, needs_collapse_ws, collapse_ws_in_place)
    }

    /// Converts every string cell in column `col` to title case, reusing
    /// [`crate::case::to_titlecase`] for exact 1:1 parity on ASCII and Unicode.
    ///
    /// Non-string cells are left untouched and sparse `recon` / `ext_data`
    /// side tables are preserved. Only candidate dirty string cells are
    /// passed through `case::to_titlecase`; if zero cells actually change,
    /// [`Arc::make_mut`] is never called.
    pub fn to_titlecase_col(&mut self, col: usize) -> Result<usize, RefineError> {
        self.check_column(col)?;
        let cand_idxs: Vec<usize> = match &self.columns[col].values {
            ColumnValues::Strings(ss) => ss
                .iter()
                .enumerate()
                .filter_map(|(idx, s)| needs_titlecase(s).then_some(idx))
                .collect(),
            ColumnValues::Numbers(_) => return Ok(0),
            ColumnValues::Mixed(vs) => vs
                .iter()
                .enumerate()
                .filter_map(|(idx, v)| match v {
                    CellValue::String(s) if needs_titlecase(s) => Some(idx),
                    _ => None,
                })
                .collect(),
        };
        if cand_idxs.is_empty() {
            return Ok(0);
        }

        let tmp_cm = ColumnModel::new(vec!["_".to_string()])?;
        let tmp_rows: Vec<Row> = cand_idxs
            .iter()
            .map(|&idx| {
                let s = self.columns[col].values.str_at(idx).expect("string cell");
                Row::from_values(vec![CellValue::string(s)])
            })
            .collect();
        let tmp_grid = Grid::with_rows(tmp_cm, tmp_rows)?;
        let out_grid = crate::case::to_titlecase(&tmp_grid, 0)?;

        let mut updates: Vec<(usize, String)> = Vec::new();
        for (&row_idx, row) in cand_idxs.iter().zip(out_grid.rows().iter()) {
            let orig = self.columns[col].values.str_at(row_idx).expect("string cell");
            if let CellValue::String(next) = row.get(0).expect("width 1").value() {
                if next != orig {
                    updates.push((row_idx, next.clone()));
                }
            }
        }
        if updates.is_empty() {
            return Ok(0);
        }

        let changed = updates.len();
        let col_mut = Arc::make_mut(&mut self.columns[col]);
        match &mut col_mut.values {
            ColumnValues::Strings(ss) => {
                for (row_idx, next) in updates {
                    ss[row_idx] = next;
                }
            }
            ColumnValues::Numbers(_) => unreachable!("early return above"),
            ColumnValues::Mixed(vs) => {
                for (row_idx, next) in updates {
                    vs[row_idx] = CellValue::String(next);
                }
            }
        }
        Ok(changed)
    }

    /// Replaces all literal occurrences of `from` with `to` in every string
    /// cell of column `col` (case-sensitive or Unicode case-insensitive,
    /// matching [`crate::replace::find_replace`] literal mode semantics).
    ///
    /// Rejects an empty `from` string with [`RefineError::Expression`].
    /// Non-string cells are left untouched and sparse `recon` / `ext_data`
    /// side tables are preserved. If zero cells change, [`Arc::make_mut`] is
    /// never called so snapshots keep sharing the same `Arc<ColumnData>`.
    pub fn replace_literal_col(
        &mut self,
        col: usize,
        from: &str,
        to: &str,
        case_sensitive: bool,
    ) -> Result<usize, RefineError> {
        self.check_column(col)?;
        if from.is_empty() {
            return Err(RefineError::Expression(
                "replace_literal_col: search string must not be empty".to_string(),
            ));
        }
        if case_sensitive && from == to {
            return Ok(0);
        }
        let from_lower = (!case_sensitive).then(|| from.to_lowercase());
        let first_hit: Option<(usize, String)> = match &self.columns[col].values {
            ColumnValues::Strings(ss) => ss.iter().enumerate().find_map(|(idx, s)| {
                replace_lit_if_chg(s, from, from_lower.as_deref(), to, case_sensitive)
                    .map(|next| (idx, next))
            }),
            ColumnValues::Numbers(_) => return Ok(0),
            ColumnValues::Mixed(vs) => vs.iter().enumerate().find_map(|(idx, v)| match v {
                CellValue::String(s) => {
                    replace_lit_if_chg(s, from, from_lower.as_deref(), to, case_sensitive)
                        .map(|next| (idx, next))
                }
                _ => None,
            }),
        };
        let Some((first_idx, first_val)) = first_hit else {
            return Ok(0);
        };

        let mut changed = 1usize;
        let col_mut = Arc::make_mut(&mut self.columns[col]);
        match &mut col_mut.values {
            ColumnValues::Strings(ss) => {
                ss[first_idx] = first_val;
                for s in &mut ss[first_idx + 1..] {
                    if let Some(next) =
                        replace_lit_if_chg(s, from, from_lower.as_deref(), to, case_sensitive)
                    {
                        *s = next;
                        changed += 1;
                    }
                }
            }
            ColumnValues::Numbers(_) => unreachable!("early return above"),
            ColumnValues::Mixed(vs) => {
                vs[first_idx] = CellValue::String(first_val);
                for v in &mut vs[first_idx + 1..] {
                    if let CellValue::String(s) = v {
                        if let Some(next) =
                            replace_lit_if_chg(s, from, from_lower.as_deref(), to, case_sensitive)
                        {
                            *s = next;
                            changed += 1;
                        }
                    }
                }
            }
        }
        Ok(changed)
    }

    /// Reorders all columns, sparse `recon`/`ext_data` side tables, and
    /// `row_flags` according to gather permutation `perm` (`new_row[i] =
    /// old_row[perm[i]]`). Validates that `perm` is a full bijection over
    /// `0..self.row_count()` before mutating; identity permutations are a
    /// zero-cost no-op keeping every `Arc` shared.
    pub fn reorder_rows(&mut self, perm: &[usize]) -> Result<(), RefineError> {
        if crate::grid::vld_row_perm(perm, self.row_count)? {
            return Ok(());
        }

        let need_inv = self
            .columns
            .iter()
            .any(|col| !col.recon.is_empty() || !col.ext_data.is_empty());
        let inv_perm: Option<Vec<usize>> = need_inv.then(|| {
            let mut inv = vec![0usize; self.row_count];
            for (dst, &src) in perm.iter().enumerate() {
                inv[src] = dst;
            }
            inv
        });

        for col_arc in &mut self.columns {
            permute_col_data(col_arc, perm, inv_perm.as_deref());
        }

        let mut next_flags = Vec::with_capacity(self.row_count);
        for &src in perm {
            next_flags.push(self.row_flags[src]);
        }
        self.row_flags = Arc::new(next_flags);
        Ok(())
    }

    /// Returns a per-row blank mask for column `col`, matching GREL
    /// `isBlank()` semantics in `crate::grel` (OpenRefine master parity:
    /// `!ExpressionUtils.isNonBlankData`):
    ///
    /// - `Null`, `Error(_)`, and `String("")` return `true`.
    /// - Whitespace-only strings (e.g. `" "`, `"\t"`), `Number`, `Boolean`,
    ///   `Date`, and non-empty strings return `false`.
    ///
    /// Note: this differs from `crate::grid`'s `is_value_blank` (OpenRefine's
    /// `Row.isValueBlank`, used for record grouping / splitting), which trims
    /// whitespace and treats `Error(_)` as non-blank.
    pub fn is_blank_column(&self, col: usize) -> Result<Vec<bool>, RefineError> {
        self.check_column(col)?;
        let out = match &self.columns[col].values {
            ColumnValues::Strings(ss) => ss.iter().map(String::is_empty).collect(),
            ColumnValues::Numbers(ns) => vec![false; ns.len()],
            ColumnValues::Mixed(vs) => vs
                .iter()
                .map(|v| match v {
                    CellValue::Null | CellValue::Error(_) => true,
                    CellValue::String(s) => s.is_empty(),
                    _ => false,
                })
                .collect(),
        };
        Ok(out)
    }

    /// Shared copy-on-write string transform runner.
    ///
    /// Performs a read-only scan first; if no cell needs modification,
    /// returns `Ok(0)` without calling [`Arc::make_mut`]. Otherwise detaches
    /// only `self.columns[col]` and mutates strings starting at the first
    /// dirty index.
    fn transform_column_strings<P, F>(
        &mut self,
        col: usize,
        needs_change: P,
        mut apply_in_place: F,
    ) -> Result<usize, RefineError>
    where
        P: Fn(&str) -> bool,
        F: FnMut(&mut String) -> bool,
    {
        self.check_column(col)?;
        let first_dirty = match &self.columns[col].values {
            ColumnValues::Strings(ss) => ss.iter().position(|s| needs_change(s)),
            ColumnValues::Numbers(_) => return Ok(0),
            ColumnValues::Mixed(vs) => vs.iter().position(|v| match v {
                CellValue::String(s) => needs_change(s),
                _ => false,
            }),
        };

        let Some(first) = first_dirty else {
            return Ok(0);
        };

        let mut changed = 0usize;
        let col_mut = Arc::make_mut(&mut self.columns[col]);
        match &mut col_mut.values {
            ColumnValues::Strings(ss) => {
                for s in &mut ss[first..] {
                    if apply_in_place(s) {
                        changed += 1;
                    }
                }
            }
            ColumnValues::Numbers(_) => unreachable!("early return above"),
            ColumnValues::Mixed(vs) => {
                for v in &mut vs[first..] {
                    if let CellValue::String(s) = v {
                        if apply_in_place(s) {
                            changed += 1;
                        }
                    }
                }
            }
        }
        Ok(changed)
    }

    /// Sets or clears sparse reconciliation metadata for `(row, col)`
    /// with copy-on-write semantics.
    pub fn set_recon(
        &mut self,
        row: usize,
        col: usize,
        recon: Option<Recon>,
    ) -> Result<(), RefineError> {
        self.check_row(row)?;
        self.check_column(col)?;
        match recon {
            Some(rc) => {
                if self.columns[col].recon.get(&row) == Some(&rc) {
                    return Ok(());
                }
                Arc::make_mut(&mut self.columns[col]).recon.insert(row, rc);
            }
            None => {
                if !self.columns[col].recon.contains_key(&row) {
                    return Ok(());
                }
                Arc::make_mut(&mut self.columns[col]).recon.remove(&row);
            }
        }
        Ok(())
    }

    /// Sets or clears sparse data-extension metadata for `(row, col)`
    /// with copy-on-write semantics.
    pub fn set_ext_data(
        &mut self,
        row: usize,
        col: usize,
        ext_data: Option<CellExtData>,
    ) -> Result<(), RefineError> {
        self.check_row(row)?;
        self.check_column(col)?;
        match ext_data {
            Some(ext) => {
                if self.columns[col].ext_data.get(&row) == Some(&ext) {
                    return Ok(());
                }
                Arc::make_mut(&mut self.columns[col])
                    .ext_data
                    .insert(row, ext);
            }
            None => {
                if !self.columns[col].ext_data.contains_key(&row) {
                    return Ok(());
                }
                Arc::make_mut(&mut self.columns[col]).ext_data.remove(&row);
            }
        }
        Ok(())
    }

    /// Number of rows in the store.
    pub fn row_count(&self) -> usize {
        self.row_count
    }

    /// Number of columns in the store.
    pub fn col_count(&self) -> usize {
        self.columns.len()
    }

    /// The store's [`ColumnModel`].
    pub fn column_model(&self) -> &ColumnModel {
        &self.column_model
    }

    /// Ordered column names.
    pub fn column_names(&self) -> &[String] {
        self.column_model.names()
    }

    /// View mode (rows vs records).
    pub fn mode(&self) -> GridMode {
        self.mode
    }

    /// Updates the view mode (rows vs records).
    pub fn set_mode(&mut self, mode: GridMode) {
        self.mode = mode;
    }

    /// Returns the shared `Arc<ColumnData>` handle for `col`.
    ///
    /// Useful for inspection, zero-copy sharing, and `Arc::ptr_eq`
    /// verification in tests.
    pub fn column_data(&self, col: usize) -> Result<&Arc<ColumnData>, RefineError> {
        self.check_column(col)?;
        Ok(&self.columns[col])
    }

    /// Materializes the [`CellValue`] at `(row, col)`.
    pub fn cell_value(&self, row: usize, col: usize) -> Option<CellValue> {
        self.columns.get(col)?.values.get(row)
    }

    /// Reconciliation metadata at `(row, col)`, if present.
    pub fn recon(&self, row: usize, col: usize) -> Option<&Recon> {
        self.columns.get(col)?.recon(row)
    }

    /// Data-extension metadata at `(row, col)`, if present.
    pub fn ext_data(&self, row: usize, col: usize) -> Option<&CellExtData> {
        self.columns.get(col)?.ext_data(row)
    }

    /// Number of sparse reconciliation entries stored for column `col`.
    pub fn recon_entry_count(&self, col: usize) -> Result<usize, RefineError> {
        self.check_column(col)?;
        Ok(self.columns[col].recon.len())
    }

    /// Number of sparse extension-data entries stored for column `col`.
    pub fn ext_data_entry_count(&self, col: usize) -> Result<usize, RefineError> {
        self.check_column(col)?;
        Ok(self.columns[col].ext_data.len())
    }

    /// Whether `row` is flagged.
    pub fn row_flagged(&self, row: usize) -> Result<bool, RefineError> {
        self.check_row(row)?;
        Ok(self.row_flags[row] & ROW_FLAG_FLAGGED != 0)
    }

    /// Whether `row` is starred.
    pub fn row_starred(&self, row: usize) -> Result<bool, RefineError> {
        self.check_row(row)?;
        Ok(self.row_flags[row] & ROW_FLAG_STARRED != 0)
    }

    /// Reorders column `from` to index `to` by moving only its
    /// `Arc<ColumnData>` pointer and updating schema metadata (O(cols),
    /// zero cell touches). Validated before mutating; `from == to` is a
    /// no-op.
    pub fn move_column(&mut self, from: usize, to: usize) -> Result<(), RefineError> {
        self.check_column(from)?;
        self.check_column(to)?;
        if from == to {
            return Ok(());
        }
        self.column_model.move_column(from, to)?;
        if from < to {
            if from + 1 == to {
                self.columns.swap(from, to);
            } else {
                self.columns[from..=to].rotate_left(1);
            }
        } else if to + 1 == from {
            self.columns.swap(to, from);
        } else {
            self.columns[to..=from].rotate_right(1);
        }
        Ok(())
    }

    /// Renames column `index` in place (metadata-only, zero cell touches).
    pub fn rename_column(&mut self, index: usize, new_name: &str) -> Result<(), RefineError> {
        self.column_model.rename(index, new_name)
    }

    /// Updates the records-mode key column index (metadata-only).
    pub fn set_key_column_index(&mut self, index: usize) -> Result<(), RefineError> {
        self.column_model.set_key_column_index(index)
    }

    /// Inserts a new column at `index` (`0..=col_count`) with one value per
    /// row, packing homogeneous values directly and leaving all existing
    /// columns' `Arc<ColumnData>` pointers shared. Validated before mutating.
    pub fn insert_column(
        &mut self,
        index: usize,
        name: &str,
        values: Vec<CellValue>,
    ) -> Result<(), RefineError> {
        self.vld_insert_col(index, name, values.len())?;
        self.column_model.insert_column(index, name)?;
        let col_arc = Arc::new(ColumnData::from_cell_values(values));
        if index == self.columns.len() {
            self.columns.push(col_arc);
        } else {
            self.columns.insert(index, col_arc);
        }
        Ok(())
    }

    /// Inserts a pre-built `Arc<ColumnData>` at `index` (`0..=col_count`)
    /// with zero cell cloning (O(cols), preserves `recon`/`ext_data` for
    /// instant undo/redo of column removals). Validated before mutating.
    pub fn insert_column_data(
        &mut self,
        index: usize,
        name: &str,
        data: Arc<ColumnData>,
    ) -> Result<(), RefineError> {
        self.vld_insert_col(index, name, data.len())?;
        self.column_model.insert_column(index, name)?;
        if index == self.columns.len() {
            self.columns.push(data);
        } else {
            self.columns.insert(index, data);
        }
        Ok(())
    }

    /// Removes column `index` and returns its name (exact [`Grid::remove_column`]
    /// parity; O(cols), untouched columns keep `Arc::ptr_eq`).
    pub fn remove_column(&mut self, index: usize) -> Result<String, RefineError> {
        self.remove_column_data(index).map(|(name, _)| name)
    }

    /// Removes column `index` and returns both its name and shared
    /// `Arc<ColumnData>` handle for O(1) undo restore via
    /// [`ColumnStore::insert_column_data`].
    pub fn remove_column_data(
        &mut self,
        index: usize,
    ) -> Result<(String, Arc<ColumnData>), RefineError> {
        self.check_column(index)?;
        if self.columns.len() == 1 {
            return Err(RefineError::CannotRemoveLastColumn);
        }
        let name = self.column_model.remove_column(index)?;
        let col_arc = self.columns.remove(index);
        Ok((name, col_arc))
    }

    /// Updates the flagged bit for `row` using copy-on-write semantics.
    /// No-op calls leave the shared `row_flags` buffer untouched.
    pub fn set_row_flagged(&mut self, row: usize, flagged: bool) -> Result<(), RefineError> {
        self.check_row(row)?;
        let cur = self.row_flags[row];
        let next = if flagged {
            cur | ROW_FLAG_FLAGGED
        } else {
            cur & !ROW_FLAG_FLAGGED
        };
        if next != cur {
            Arc::make_mut(&mut self.row_flags)[row] = next;
        }
        Ok(())
    }

    /// Updates the starred bit for `row` using copy-on-write semantics.
    /// No-op calls leave the shared `row_flags` buffer untouched.
    pub fn set_row_starred(&mut self, row: usize, starred: bool) -> Result<(), RefineError> {
        self.check_row(row)?;
        let cur = self.row_flags[row];
        let next = if starred {
            cur | ROW_FLAG_STARRED
        } else {
            cur & !ROW_FLAG_STARRED
        };
        if next != cur {
            Arc::make_mut(&mut self.row_flags)[row] = next;
        }
        Ok(())
    }

    /// Computes the text facet directly over column `col`'s contiguous
    /// value buffer, matching [`crate::facet::text_facet`] semantics:
    /// skips `Null`, formats non-string values via `Display`, and sorts
    /// by count descending then value ascending.
    ///
    /// Uses borrowed `&str` keys for [`ColumnValues::Strings`] (and
    /// `Cow<'_, str>` for [`ColumnValues::Mixed`]) so string cells incur
    /// zero allocations during counting; only distinct keys are owned in
    /// the returned vector.
    pub fn text_facet(&self, col: usize) -> Result<Vec<(String, usize)>, RefineError> {
        self.check_column(col)?;
        let items = match &self.columns[col].values {
            ColumnValues::Strings(ss) => {
                let mut counts: HashMap<&str, usize> = HashMap::new();
                for s in ss {
                    *counts.entry(s.as_str()).or_insert(0) += 1;
                }
                counts
                    .into_iter()
                    .map(|(s, count)| (s.to_owned(), count))
                    .collect()
            }
            ColumnValues::Numbers(ns) => {
                // Canonicalize NaN payloads so all NaNs fold into "NaN"
                // while preserving `-0.0` ("-0") vs `+0.0` ("0") Display parity.
                let mut counts: HashMap<u64, usize> = HashMap::new();
                for &n in ns {
                    let bits = if n.is_nan() {
                        f64::NAN.to_bits()
                    } else {
                        n.to_bits()
                    };
                    *counts.entry(bits).or_insert(0) += 1;
                }
                counts
                    .into_iter()
                    .map(|(bits, count)| (f64::from_bits(bits).to_string(), count))
                    .collect()
            }
            ColumnValues::Mixed(vs) => {
                let mut counts: HashMap<Cow<'_, str>, usize> = HashMap::new();
                for value in vs {
                    let key: Cow<'_, str> = match value {
                        CellValue::Null => continue,
                        CellValue::String(s) => Cow::Borrowed(s.as_str()),
                        CellValue::Date(s) => Cow::Borrowed(s.as_str()),
                        CellValue::Error(s) => Cow::Borrowed(s.as_str()),
                        CellValue::Boolean(true) => Cow::Borrowed("true"),
                        CellValue::Boolean(false) => Cow::Borrowed("false"),
                        CellValue::Number(n) => Cow::Owned(n.to_string()),
                    };
                    *counts.entry(key).or_insert(0) += 1;
                }
                counts
                    .into_iter()
                    .map(|(s, count)| (s.into_owned(), count))
                    .collect()
            }
        };

        let mut items: Vec<(String, usize)> = items;
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(items)
    }

    /// Computes the numeric facet directly over column `col`'s
    /// contiguous value buffer, matching
    /// [`crate::facet::numeric_facet_with_buckets`] semantics.
    ///
    /// Fast paths:
    /// - [`ColumnValues::Numbers`] scans the contiguous `&[f64]` slice
    ///   with zero intermediate allocation.
    /// - [`ColumnValues::Strings`] returns in O(1) with
    ///   `non_numeric_count = row_count`.
    pub fn numeric_facet(
        &self,
        col: usize,
        buckets: usize,
    ) -> Result<NumericFacetStats, RefineError> {
        self.check_column(col)?;
        let bucket_count = buckets.max(1);

        match &self.columns[col].values {
            ColumnValues::Strings(ss) => Ok(NumericFacetStats {
                count: 0,
                null_count: 0,
                non_numeric_count: ss.len(),
                min: f64::NAN,
                max: f64::NAN,
                mean: f64::NAN,
                buckets: Vec::new(),
            }),
            ColumnValues::Numbers(ns) => {
                let mut count = 0usize;
                let mut non_numeric_count = 0usize;
                let mut min = f64::INFINITY;
                let mut max = f64::NEG_INFINITY;
                let mut sum = 0.0f64;

                for &n in ns {
                    if n.is_finite() {
                        count += 1;
                        min = min.min(n);
                        max = max.max(n);
                        sum += n;
                    } else {
                        non_numeric_count += 1;
                    }
                }

                if count == 0 {
                    return Ok(NumericFacetStats {
                        count: 0,
                        null_count: 0,
                        non_numeric_count,
                        min: f64::NAN,
                        max: f64::NAN,
                        mean: f64::NAN,
                        buckets: Vec::new(),
                    });
                }

                let mean = sum / count as f64;
                let hist = build_buckets_iter(
                    ns.iter().copied().filter(|n| n.is_finite()),
                    count,
                    min,
                    max,
                    bucket_count,
                );
                Ok(NumericFacetStats {
                    count,
                    null_count: 0,
                    non_numeric_count,
                    min,
                    max,
                    mean,
                    buckets: hist,
                })
            }
            ColumnValues::Mixed(vs) => {
                let mut count = 0usize;
                let mut null_count = 0usize;
                let mut non_numeric_count = 0usize;
                let mut min = f64::INFINITY;
                let mut max = f64::NEG_INFINITY;
                let mut sum = 0.0f64;

                for value in vs {
                    match value {
                        CellValue::Null => null_count += 1,
                        CellValue::Number(n) if n.is_finite() => {
                            count += 1;
                            min = min.min(*n);
                            max = max.max(*n);
                            sum += *n;
                        }
                        _ => non_numeric_count += 1,
                    }
                }

                if count == 0 {
                    return Ok(NumericFacetStats {
                        count: 0,
                        null_count,
                        non_numeric_count,
                        min: f64::NAN,
                        max: f64::NAN,
                        mean: f64::NAN,
                        buckets: Vec::new(),
                    });
                }

                let mean = sum / count as f64;
                let hist = build_buckets_iter(
                    vs.iter().filter_map(|v| match v {
                        CellValue::Number(n) if n.is_finite() => Some(*n),
                        _ => None,
                    }),
                    count,
                    min,
                    max,
                    bucket_count,
                );
                Ok(NumericFacetStats {
                    count,
                    null_count,
                    non_numeric_count,
                    min,
                    max,
                    mean,
                    buckets: hist,
                })
            }
        }
    }

    /// Returns original 0-based row indices in stable multi-key sorted
    /// order, matching [`crate::sort::sorted_row_indices`] semantics.
    ///
    /// Single-key sorts dispatch directly onto the typed column slice
    /// (`&[String]`, `&[f64]`, or `&[CellValue]`) with zero row
    /// indirection.
    pub fn sorted_row_indices(&self, keys: &[SortKey]) -> Result<Vec<usize>, RefineError> {
        self.validate_sort_keys(keys)?;
        let mut indices: Vec<usize> = (0..self.row_count).collect();

        if keys.len() == 1 {
            let key = keys[0];
            let values = &self.columns[key.column].values;
            let descending = key.direction == SortDirection::Descending;
            match values {
                ColumnValues::Strings(ss) => {
                    indices.sort_by(|&a, &b| {
                        let ord = ss[a].cmp(&ss[b]);
                        if descending { ord.reverse() } else { ord }
                    });
                }
                ColumnValues::Numbers(ns) => {
                    indices.sort_by(|&a, &b| {
                        let ord = cmp_f64(ns[a], ns[b]);
                        if descending { ord.reverse() } else { ord }
                    });
                }
                ColumnValues::Mixed(vs) => {
                    indices.sort_by(|&a, &b| {
                        let ord = compare_cell_values(&vs[a], &vs[b]);
                        if descending { ord.reverse() } else { ord }
                    });
                }
            }
            return Ok(indices);
        }

        indices.sort_by(|&a, &b| {
            for key in keys {
                let ord = self.columns[key.column].values.compare_rows(a, b);
                let directed = match key.direction {
                    SortDirection::Ascending => ord,
                    SortDirection::Descending => ord.reverse(),
                };
                if directed != Ordering::Equal {
                    return directed;
                }
            }
            Ordering::Equal
        });

        Ok(indices)
    }

    fn check_column(&self, col: usize) -> Result<(), RefineError> {
        let len = self.columns.len();
        if col >= len {
            return Err(RefineError::ColumnIndexOutOfBounds { index: col, len });
        }
        Ok(())
    }

    fn check_row(&self, row: usize) -> Result<(), RefineError> {
        if row >= self.row_count {
            return Err(RefineError::RowIndexOutOfBounds {
                index: row,
                len: self.row_count,
            });
        }
        Ok(())
    }

    fn validate_sort_keys(&self, keys: &[SortKey]) -> Result<(), RefineError> {
        if keys.is_empty() {
            return Err(RefineError::Expression(
                "sort requires at least one sort key".to_string(),
            ));
        }
        for key in keys {
            self.check_column(key.column)?;
        }
        Ok(())
    }

    fn vld_insert_col(
        &self,
        idx: usize,
        name: &str,
        val_len: usize,
    ) -> Result<(), RefineError> {
        let width = self.columns.len();
        if idx > width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: idx, len: width });
        }
        if val_len != self.row_count {
            return Err(RefineError::RowIndexOutOfBounds {
                index: val_len,
                len: self.row_count,
            });
        }
        if self.column_model.names().iter().any(|n| n == name) {
            return Err(RefineError::DuplicateColumnName(name.to_string()));
        }
        Ok(())
    }
}

/// Packs column `col_idx` directly from `rows` into the tightest matching
/// [`ColumnValues`] buffer in a single pass, avoiding an intermediate
/// `Vec<CellValue>` allocation for homogeneous string or numeric columns.
fn pack_col_vals(rows: &[Row], col_idx: usize) -> ColumnValues {
    let row_cnt = rows.len();
    if row_cnt == 0 {
        return ColumnValues::Mixed(Vec::new());
    }
    match rows[0].get(col_idx).expect("row width invariant").value() {
        CellValue::String(_) => {
            let mut out = Vec::with_capacity(row_cnt);
            for (row_idx, row) in rows.iter().enumerate() {
                let val = row.get(col_idx).expect("row width invariant").value();
                match val {
                    CellValue::String(s) => out.push(s.clone()),
                    other => {
                        let mut mixed = Vec::with_capacity(row_cnt);
                        mixed.extend(out.into_iter().map(CellValue::String));
                        mixed.push(other.clone());
                        for rem in &rows[row_idx + 1..] {
                            mixed.push(
                                rem.get(col_idx).expect("row width invariant").value().clone(),
                            );
                        }
                        return ColumnValues::Mixed(mixed);
                    }
                }
            }
            ColumnValues::Strings(out)
        }
        CellValue::Number(_) => {
            let mut out = Vec::with_capacity(row_cnt);
            for (row_idx, row) in rows.iter().enumerate() {
                let val = row.get(col_idx).expect("row width invariant").value();
                match val {
                    CellValue::Number(n) => out.push(*n),
                    other => {
                        let mut mixed = Vec::with_capacity(row_cnt);
                        mixed.extend(out.into_iter().map(CellValue::Number));
                        mixed.push(other.clone());
                        for rem in &rows[row_idx + 1..] {
                            mixed.push(
                                rem.get(col_idx).expect("row width invariant").value().clone(),
                            );
                        }
                        return ColumnValues::Mixed(mixed);
                    }
                }
            }
            ColumnValues::Numbers(out)
        }
        _ => {
            let mut mixed = Vec::with_capacity(row_cnt);
            for row in rows {
                mixed.push(
                    row.get(col_idx).expect("row width invariant").value().clone(),
                );
            }
            ColumnValues::Mixed(mixed)
        }
    }
}

/// Identifies which execution engine backs a [`DataBackend`] instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    /// Default in-memory / Web Worker pure-Rust [`ColumnStore`] backend
    /// (targeted at 10K–1M rows with full GREL, recon, and CoW history).
    ColumnarRust,
    /// Native DuckDB-WASM (or server DuckDB) analytical backend for
    /// Parquet / DuckDB files and >500K-row CSV datasets kept inside
    /// DuckDB (`GROUP BY`, `ORDER BY ... LIMIT 50`, `COPY TO`).
    DuckDb,
}

/// Export format tag for [`DataBackend::export_bytes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendExportFormat {
    Csv,
    Tsv,
    Json,
    Ndjson,
    Parquet,
}

/// A paged slice of rows returned to the UI thread without cloning or
/// transferring the full dataset.
#[derive(Clone, Debug, PartialEq)]
pub struct RowPage {
    /// Starting 0-based index within the active (possibly sorted) view.
    pub offset: usize,
    /// Total rows available in the dataset/view before paging.
    pub total_rows: usize,
    /// Materialized cell values for the requested page only.
    pub rows: Vec<Vec<CellValue>>,
    /// Compact row-flag bytes (`ROW_FLAG_FLAGGED` / `ROW_FLAG_STARRED`)
    /// aligned 1:1 with `rows`.
    pub row_flags: Vec<u8>,
}

/// Unified read/analytics contract shared by the pure-Rust
/// [`ColumnStore`] backend ([`BackendKind::ColumnarRust`]) and the
/// DuckDB pushdown backend ([`BackendKind::DuckDb`]).
///
/// Design goal: eliminate full-grid Rust↔JS↔Worker copies by returning
/// only paged rows (`fetch_page`) and compact aggregates (`text_facet`,
/// `numeric_facet`), or streaming export bytes (`export_bytes`).
///
/// - **`ColumnarRust`** runs over contiguous `Arc<ColumnData>` buffers
///   (typically inside a dedicated Web Worker).
/// - **`DuckDb`** keeps the table inside DuckDB without materializing a
///   full [`Grid`] in Rust, pushing down `GROUP BY` for facets,
///   `MIN/MAX/AVG` + histogram queries for numeric facets,
///   `ORDER BY ... LIMIT` for paged views, and `COPY TO` for exports.
pub trait DataBackend {
    /// Which engine implements this backend.
    fn kind(&self) -> BackendKind;

    /// Total row count in the backing dataset.
    fn row_count(&self) -> usize;

    /// Total column count in the backing dataset.
    fn col_count(&self) -> usize;

    /// Ordered column names.
    fn column_names(&self) -> &[String];

    /// Active view mode (rows vs records).
    fn mode(&self) -> GridMode;

    /// Fetches a bounded page of rows (`offset`, `limit`), optionally
    /// ordered by `sort` (e.g. DuckDB `ORDER BY ... LIMIT limit OFFSET offset`).
    fn fetch_page(
        &self,
        offset: usize,
        limit: usize,
        sort: &[SortKey],
    ) -> Result<RowPage, RefineError>;

    /// Computes a text facet for column `col`, optionally truncated to
    /// the top `limit` entries (e.g. DuckDB `GROUP BY ... ORDER BY count DESC LIMIT`).
    fn text_facet(
        &self,
        col: usize,
        limit: Option<usize>,
    ) -> Result<Vec<(String, usize)>, RefineError>;

    /// Computes numeric summary statistics and equal-width histogram
    /// buckets for column `col`.
    fn numeric_facet(
        &self,
        col: usize,
        buckets: usize,
    ) -> Result<NumericFacetStats, RefineError>;

    /// Exports the dataset directly in `format` (e.g. DuckDB `COPY TO`).
    fn export_bytes(&self, format: BackendExportFormat) -> Result<Vec<u8>, RefineError>;
}

impl DataBackend for ColumnStore {
    fn kind(&self) -> BackendKind {
        BackendKind::ColumnarRust
    }

    fn row_count(&self) -> usize {
        self.row_count
    }

    fn col_count(&self) -> usize {
        self.columns.len()
    }

    fn column_names(&self) -> &[String] {
        self.column_model.names()
    }

    fn mode(&self) -> GridMode {
        self.mode
    }

    fn fetch_page(
        &self,
        offset: usize,
        limit: usize,
        sort: &[SortKey],
    ) -> Result<RowPage, RefineError> {
        if !sort.is_empty() {
            self.validate_sort_keys(sort)?;
        }

        if offset >= self.row_count || limit == 0 {
            return Ok(RowPage {
                offset,
                total_rows: self.row_count,
                rows: Vec::new(),
                row_flags: Vec::new(),
            });
        }

        let end = offset.saturating_add(limit).min(self.row_count);
        let col_count = self.columns.len();
        let page_len = end - offset;

        let mut rows = Vec::with_capacity(page_len);
        let mut row_flags = Vec::with_capacity(page_len);

        if sort.is_empty() {
            for r in offset..end {
                let mut row = Vec::with_capacity(col_count);
                for col in &self.columns {
                    row.push(col.values.get(r).expect("row count invariant"));
                }
                rows.push(row);
                row_flags.push(self.row_flags[r]);
            }
        } else {
            let order = self.sorted_row_indices(sort)?;
            for &r in &order[offset..end] {
                let mut row = Vec::with_capacity(col_count);
                for col in &self.columns {
                    row.push(col.values.get(r).expect("row count invariant"));
                }
                rows.push(row);
                row_flags.push(self.row_flags[r]);
            }
        }

        Ok(RowPage {
            offset,
            total_rows: self.row_count,
            rows,
            row_flags,
        })
    }

    fn text_facet(
        &self,
        col: usize,
        limit: Option<usize>,
    ) -> Result<Vec<(String, usize)>, RefineError> {
        let mut items = ColumnStore::text_facet(self, col)?;
        if let Some(max_items) = limit {
            items.truncate(max_items);
        }
        Ok(items)
    }

    fn numeric_facet(
        &self,
        col: usize,
        buckets: usize,
    ) -> Result<NumericFacetStats, RefineError> {
        ColumnStore::numeric_facet(self, col, buckets)
    }

    fn export_bytes(&self, format: BackendExportFormat) -> Result<Vec<u8>, RefineError> {
        Err(RefineError::Expression(format!(
            "ColumnStore::export_bytes({format:?}) is delegated to refiners-export \
             or the DuckDb backend's COPY TO path"
        )))
    }
}

/// Numeric comparison matching [`crate::sort::compare_cell_values`]:
/// `NaN` sorts after all finite/infinite numbers and `-0.0 == 0.0`.
fn cmp_f64(x: f64, y: f64) -> Ordering {
    match (x.is_nan(), y.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            let x_norm = if x == 0.0 { 0.0 } else { x };
            let y_norm = if y == 0.0 { 0.0 } else { y };
            x_norm.partial_cmp(&y_norm).unwrap_or(Ordering::Equal)
        }
    }
}

/// Equal-width histogram builder matching [`crate::facet::numeric_facet_with_buckets`]
/// without requiring an intermediate `Vec<f64>`.
fn build_buckets_iter<I>(
    values: I,
    count: usize,
    min: f64,
    max: f64,
    n: usize,
) -> Vec<(f64, f64, usize)>
where
    I: Iterator<Item = f64>,
{
    if min == max {
        return vec![(min, max, count)];
    }

    let width = (max - min) / n as f64;
    let mut counts = vec![0usize; n];
    for v in values {
        let idx = ((v - min) / width).floor() as isize;
        let idx = idx.clamp(0, n as isize - 1) as usize;
        counts[idx] += 1;
    }

    (0..n)
        .map(|i| {
            let lo = min + i as f64 * width;
            let hi = if i == n - 1 {
                max
            } else {
                min + (i + 1) as f64 * width
            };
            (lo, hi, counts[i])
        })
        .collect()
}

/// Matches `char::is_whitespace()` on ASCII bytes (includes vertical tab `0x0B`).
#[inline]
fn is_ascii_unicode_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t'..=b'\r')
}

/// Returns `true` if `s.trim()` would shorten `s`.
///
/// Uses O(1) ASCII byte checks on the first and last bytes before falling
/// back to Unicode `str::trim` / `str::trim_end`.
#[inline]
fn needs_trim(s: &str) -> bool {
    let bytes = s.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if first >= 0x80 {
        return s.trim().len() != s.len();
    }
    if is_ascii_unicode_ws(first) {
        return true;
    }
    let last = bytes[bytes.len() - 1];
    if last >= 0x80 {
        return s.trim_end().len() != s.len();
    }
    is_ascii_unicode_ws(last)
}

/// Returns the `(start, end)` byte bounds of `s.trim()` with an ASCII fast path.
#[inline]
fn trim_bounds_fast(s: &str) -> (usize, usize) {
    let bytes = s.as_bytes();
    let mut start = 0;
    let mut end = bytes.len();

    while start < end {
        let b = bytes[start];
        if b >= 0x80 {
            let inner = &s[start..end];
            let lead = inner.len() - inner.trim_start().len();
            if lead == inner.len() {
                return (start, start);
            }
            let trail = inner.len() - inner.trim_end().len();
            return (start + lead, end - trail);
        }
        if is_ascii_unicode_ws(b) {
            start += 1;
        } else {
            break;
        }
    }

    while end > start {
        let b = bytes[end - 1];
        if b >= 0x80 {
            let inner = &s[start..end];
            let trail = inner.len() - inner.trim_end().len();
            return (start, end - trail);
        }
        if is_ascii_unicode_ws(b) {
            end -= 1;
        } else {
            break;
        }
    }

    (start, end)
}

/// Trims `s` strictly in place (zero heap allocation). Returns `true` if `s` changed.
#[inline]
fn trim_string_in_place(s: &mut String) -> bool {
    let (start, end) = trim_bounds_fast(s);
    if start == 0 && end == s.len() {
        return false;
    }
    if start == end {
        s.clear();
        return true;
    }
    if end < s.len() {
        s.truncate(end);
    }
    if start > 0 {
        s.drain(..start);
    }
    true
}

/// Returns `true` if `s.to_lowercase()` would modify `s`.
///
/// Scans ASCII bytes directly and falls back to Unicode iterator comparison
/// starting at the first non-ASCII byte without allocating.
#[inline]
fn needs_lowercase(s: &str) -> bool {
    for (i, &b) in s.as_bytes().iter().enumerate() {
        if b.is_ascii_uppercase() {
            return true;
        }
        if b >= 0x80 {
            return s[i..]
                .chars()
                .any(|c| c.to_lowercase().ne(std::iter::once(c)));
        }
    }
    false
}

/// Lowercases `s` in place for ASCII strings and falls back to
/// `str::to_lowercase()` for non-ASCII strings. Returns `true` if `s` changed.
fn lowercase_string_in_place(s: &mut String) -> bool {
    let mut first_upper: Option<usize> = None;
    let mut unicode_at: Option<usize> = None;

    for (i, &b) in s.as_bytes().iter().enumerate() {
        if b.is_ascii_uppercase() {
            if first_upper.is_none() {
                first_upper = Some(i);
            }
        } else if b >= 0x80 {
            unicode_at = Some(i);
            break;
        }
    }

    if let Some(i) = unicode_at {
        if first_upper.is_none()
            && !s[i..]
                .chars()
                .any(|c| c.to_lowercase().ne(std::iter::once(c)))
        {
            return false;
        }
        // Full-string fallback preserves context-sensitive Unicode rules (e.g. Greek final sigma).
        let lowered = s.to_lowercase();
        if lowered == *s {
            return false;
        }
        *s = lowered;
        return true;
    }

    if let Some(start) = first_upper {
        s[start..].make_ascii_lowercase();
        true
    } else {
        false
    }
}

/// Returns `true` if `s.to_uppercase()` would modify `s`.
///
/// Scans ASCII bytes directly and falls back to Unicode iterator comparison
/// starting at the first non-ASCII byte without allocating.
#[inline]
fn needs_uppercase(s: &str) -> bool {
    for (i, &b) in s.as_bytes().iter().enumerate() {
        if b.is_ascii_lowercase() {
            return true;
        }
        if b >= 0x80 {
            return s[i..]
                .chars()
                .any(|c| c.to_uppercase().ne(std::iter::once(c)));
        }
    }
    false
}

/// Uppercases `s` in place for ASCII strings and falls back to
/// `str::to_uppercase()` for non-ASCII strings. Returns `true` if `s` changed.
fn uppercase_string_in_place(s: &mut String) -> bool {
    let mut first_lower: Option<usize> = None;
    let mut unicode_at: Option<usize> = None;

    for (i, &b) in s.as_bytes().iter().enumerate() {
        if b.is_ascii_lowercase() {
            if first_lower.is_none() {
                first_lower = Some(i);
            }
        } else if b >= 0x80 {
            unicode_at = Some(i);
            break;
        }
    }

    if let Some(i) = unicode_at {
        if first_lower.is_none()
            && !s[i..]
                .chars()
                .any(|c| c.to_uppercase().ne(std::iter::once(c)))
        {
            return false;
        }
        let upper = s.to_uppercase();
        if upper == *s {
            return false;
        }
        *s = upper;
        return true;
    }

    if let Some(start) = first_lower {
        s[start..].make_ascii_uppercase();
        true
    } else {
        false
    }
}

/// Returns `true` if `collapse_whitespace(s)` would modify `s`.
fn needs_collapse_ws(s: &str) -> bool {
    let mut in_ws = false;
    let mut or_all = 0u8;
    for &b in s.as_bytes() {
        or_all |= b;
        if b == b' ' {
            if in_ws {
                return true;
            }
            in_ws = true;
        } else if (0x09..=0x0D).contains(&b) {
            return true;
        } else {
            in_ws = false;
        }
    }
    if or_all < 0x80 {
        return false;
    }
    let mut prev_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if ch != ' ' || prev_ws {
                return true;
            }
            prev_ws = true;
        } else {
            prev_ws = false;
        }
    }
    false
}

/// Collapses runs of Unicode whitespace in `s` via [`crate::transforms::collapse_whitespace`].
fn collapse_ws_in_place(s: &mut String) -> bool {
    if !needs_collapse_ws(s) {
        return false;
    }
    *s = crate::transforms::collapse_whitespace(s);
    true
}

/// Returns `true` if `crate::case::to_titlecase` may modify `s`.
/// Exact for ASCII and safely conservative for Unicode edge cases.
fn needs_titlecase(s: &str) -> bool {
    if s.is_ascii() {
        let mut prev_ws = true;
        let mut saw_word = false;
        let mut pending_space = false;
        for &b in s.as_bytes() {
            if is_ascii_unicode_ws(b) {
                if !saw_word || b != b' ' || prev_ws {
                    return true;
                }
                pending_space = true;
                prev_ws = true;
            } else {
                saw_word = true;
                pending_space = false;
                let expected = if prev_ws {
                    b.to_ascii_uppercase()
                } else {
                    b.to_ascii_lowercase()
                };
                if b != expected {
                    return true;
                }
                prev_ws = false;
            }
        }
        return pending_space;
    }

    let mut prev_ws = true;
    let mut saw_word = false;
    let mut pending_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !saw_word || ch != ' ' || prev_ws {
                return true;
            }
            pending_space = true;
            prev_ws = true;
        } else {
            saw_word = true;
            pending_space = false;
            if prev_ws {
                if ch.to_uppercase().ne(std::iter::once(ch)) {
                    return true;
                }
            } else if ch.to_lowercase().ne(std::iter::once(ch)) {
                return true;
            }
            prev_ws = false;
        }
    }
    pending_space
}

/// Replaces all literal occurrences of `from` with `to`, returning `Some(next)`
/// only when the resulting text differs from `txt`.
fn replace_lit_if_chg(
    txt: &str,
    from: &str,
    from_lower: Option<&str>,
    to: &str,
    case_sensitive: bool,
) -> Option<String> {
    if case_sensitive {
        if !txt.contains(from) {
            return None;
        }
        let next = txt.replace(from, to);
        (next != txt).then_some(next)
    } else {
        let needle_lower = from_lower.expect("from_lower computed when case-insensitive");
        replace_lit_ci(txt, from, needle_lower, to)
    }
}

/// Case-insensitive literal replacement matching `crate::replace::find_replace`.
fn replace_lit_ci(txt: &str, from: &str, from_lower: &str, to: &str) -> Option<String> {
    if txt.is_ascii() && from.is_ascii() {
        let hay = txt.as_bytes();
        let needle = from.as_bytes();
        let nlen = needle.len();
        if nlen > hay.len() {
            return None;
        }
        let limit = hay.len() - nlen;
        let mut pos = 0usize;
        let first = loop {
            if pos > limit {
                return None;
            }
            if hay[pos..pos + nlen].eq_ignore_ascii_case(needle) {
                break pos;
            }
            pos += 1;
        };
        let mut out = String::with_capacity(txt.len());
        let mut last_end = 0usize;
        let mut cur = first;
        loop {
            out.push_str(&txt[last_end..cur]);
            out.push_str(to);
            last_end = cur + nlen;
            cur = last_end;
            let mut next = None;
            while cur <= limit {
                if hay[cur..cur + nlen].eq_ignore_ascii_case(needle) {
                    next = Some(cur);
                    break;
                }
                cur += 1;
            }
            match next {
                Some(idx) => cur = idx,
                None => break,
            }
        }
        out.push_str(&txt[last_end..]);
        return (out != txt).then_some(out);
    }

    let txt_lower = txt.to_lowercase();
    if !txt_lower.contains(from_lower) {
        return None;
    }

    let mut out = String::with_capacity(txt.len());
    let mut matched = false;
    if txt_lower.len() == txt.len() && from_lower.len() == from.len() {
        let mut rem = txt;
        let mut rem_lower = txt_lower.as_str();
        while let Some(pos) = rem_lower.find(from_lower) {
            let adv = pos + from.len();
            if !rem.is_char_boundary(pos) || !rem.is_char_boundary(adv) {
                break;
            }
            out.push_str(&rem[..pos]);
            out.push_str(to);
            rem = &rem[adv..];
            rem_lower = &rem_lower[adv..];
            matched = true;
        }
        if !matched {
            return None;
        }
        out.push_str(rem);
        return (out != txt).then_some(out);
    }

    let mut lower_to_orig: Vec<usize> = Vec::with_capacity(txt_lower.len() + 1);
    for (orig_idx, ch) in txt.char_indices() {
        for lc in ch.to_lowercase() {
            for _ in 0..lc.len_utf8() {
                lower_to_orig.push(orig_idx);
            }
        }
    }
    lower_to_orig.push(txt.len());
    let mut search_from = 0usize;
    let mut orig_last_end = 0usize;
    let s_len = from_lower.len();
    while let Some(rel) = txt_lower[search_from..].find(from_lower) {
        let l_start = search_from + rel;
        let l_end = l_start + s_len;
        if l_end >= lower_to_orig.len() {
            break;
        }
        let o_start = lower_to_orig[l_start];
        let o_end = lower_to_orig[l_end];
        if o_start < orig_last_end
            || !txt.is_char_boundary(o_start)
            || !txt.is_char_boundary(o_end)
        {
            search_from =
                l_start + txt_lower[l_start..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        out.push_str(&txt[orig_last_end..o_start]);
        out.push_str(to);
        orig_last_end = o_end;
        search_from = l_end;
        matched = true;
    }
    if !matched {
        return None;
    }
    out.push_str(&txt[orig_last_end..]);
    (out != txt).then_some(out)
}

/// Permutes a single `Arc<ColumnData>` buffer and its sparse side tables.
/// Moves elements in place when uniquely owned; allocates a fresh `Arc`
/// directly when shared with snapshots so snapshots remain untouched.
fn permute_col_data(
    col_arc: &mut Arc<ColumnData>,
    perm: &[usize],
    inv_perm: Option<&[usize]>,
) {
    if Arc::strong_count(col_arc) == 1 {
        let col_mut = Arc::make_mut(col_arc);
        match &mut col_mut.values {
            ColumnValues::Strings(ss) => {
                let mut slots: Vec<Option<String>> = ss.drain(..).map(Some).collect();
                for &src in perm {
                    ss.push(slots[src].take().expect("bijection validated"));
                }
            }
            ColumnValues::Numbers(ns) => {
                *ns = perm.iter().map(|&src| ns[src]).collect();
            }
            ColumnValues::Mixed(vs) => {
                let mut slots: Vec<Option<CellValue>> = vs.drain(..).map(Some).collect();
                for &src in perm {
                    vs.push(slots[src].take().expect("bijection validated"));
                }
            }
        }
        if let Some(inv) = inv_perm {
            if !col_mut.recon.is_empty() {
                let old = std::mem::take(&mut col_mut.recon);
                col_mut.recon = old.into_iter().map(|(r, v)| (inv[r], v)).collect();
            }
            if !col_mut.ext_data.is_empty() {
                let old = std::mem::take(&mut col_mut.ext_data);
                col_mut.ext_data = old.into_iter().map(|(r, v)| (inv[r], v)).collect();
            }
        }
    } else {
        let src_col = col_arc.as_ref();
        let next_vals = match &src_col.values {
            ColumnValues::Strings(ss) => {
                ColumnValues::Strings(perm.iter().map(|&src| ss[src].clone()).collect())
            }
            ColumnValues::Numbers(ns) => {
                ColumnValues::Numbers(perm.iter().map(|&src| ns[src]).collect())
            }
            ColumnValues::Mixed(vs) => {
                ColumnValues::Mixed(perm.iter().map(|&src| vs[src].clone()).collect())
            }
        };
        let next_recon = if let (Some(inv), false) = (inv_perm, src_col.recon.is_empty()) {
            src_col
                .recon
                .iter()
                .map(|(&r, v)| (inv[r], v.clone()))
                .collect()
        } else {
            BTreeMap::new()
        };
        let next_ext = if let (Some(inv), false) = (inv_perm, src_col.ext_data.is_empty()) {
            src_col
                .ext_data
                .iter()
                .map(|(&r, v)| (inv[r], v.clone()))
                .collect()
        } else {
            BTreeMap::new()
        };
        *col_arc = Arc::new(ColumnData {
            values: next_vals,
            recon: next_recon,
            ext_data: next_ext,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facet::{numeric_facet_with_buckets, text_facet};
    use crate::recon::ReconJudgment;
    use crate::sort::sorted_row_indices;

    fn sample_grid() -> Grid {
        let cm = ColumnModel::new(vec![
            "city".to_string(),
            "age".to_string(),
            "mixed".to_string(),
        ])
        .unwrap();

        let mut r0 = Row::from_values(vec![
            CellValue::string("Paris"),
            CellValue::number(30.0),
            CellValue::boolean(true),
        ]);
        r0.set_starred(true);
        r0.get_mut(0).unwrap().set_recon(Some(Recon {
            judgment: ReconJudgment::Matched,
            service: "https://wikidata.org/recon".to_string(),
            ..Recon::default()
        }));

        let mut r1 = Row::from_values(vec![
            CellValue::string("Lyon"),
            CellValue::number(25.0),
            CellValue::Null,
        ]);
        r1.set_flagged(true);

        let mut ext = CellExtData::new();
        ext.insert("P569", CellValue::string("1952-03-11"));
        r1.get_mut(0).unwrap().set_ext_data(Some(ext));

        let r2 = Row::from_values(vec![
            CellValue::string("Paris"),
            CellValue::number(40.0),
            CellValue::string("hello"),
        ]);

        let r3 = Row::from_values(vec![
            CellValue::string("Nice"),
            CellValue::number(25.0),
            CellValue::date("2026-12-20T15:48:18Z").unwrap(),
        ]);

        let mut grid = Grid::with_rows(cm, vec![r0, r1, r2, r3]).unwrap();
        grid.set_mode(GridMode::Records);
        grid
    }

    #[test]
    fn round_trip_grid_preserves_values_types_flags_recon_and_mode() {
        let grid = sample_grid();
        let store = ColumnStore::from_grid(&grid);

        assert_eq!(store.row_count(), 4);
        assert_eq!(store.col_count(), 3);
        assert_eq!(store.column_names(), &["city", "age", "mixed"]);
        assert_eq!(store.mode(), GridMode::Records);

        // Verify compact typed storage selection.
        assert!(matches!(
            store.column_data(0).unwrap().values(),
            ColumnValues::Strings(_)
        ));
        assert!(matches!(
            store.column_data(1).unwrap().values(),
            ColumnValues::Numbers(_)
        ));
        assert!(matches!(
            store.column_data(2).unwrap().values(),
            ColumnValues::Mixed(_)
        ));

        // Verify sparse side tables hold only populated metadata cells.
        assert_eq!(store.recon_entry_count(0).unwrap(), 1);
        assert_eq!(store.recon_entry_count(1).unwrap(), 0);
        assert_eq!(store.recon_entry_count(2).unwrap(), 0);
        assert_eq!(store.ext_data_entry_count(0).unwrap(), 1);
        assert_eq!(store.ext_data_entry_count(1).unwrap(), 0);

        let rebuilt = store.to_grid().unwrap();
        assert_eq!(rebuilt, grid);
    }

    #[test]
    fn empty_grid_round_trips_cleanly() {
        let cm = ColumnModel::new(vec!["a".to_string(), "b".to_string()]).unwrap();
        let grid = Grid::new(cm);
        let store = ColumnStore::from_grid(&grid);

        assert_eq!(store.row_count(), 0);
        assert_eq!(store.col_count(), 2);
        assert!(matches!(
            store.column_data(0).unwrap().values(),
            ColumnValues::Mixed(_)
        ));
        assert_eq!(store.to_grid().unwrap(), grid);
    }

    #[test]
    fn snapshot_shares_all_column_arcs_and_cow_replaces_only_target_column() {
        let grid = sample_grid();
        let mut store = ColumnStore::from_grid(&grid);
        let snap = store.snapshot();

        // O(1) snapshot shares every single column allocation.
        for col in 0..store.col_count() {
            assert!(Arc::ptr_eq(
                store.column_data(col).unwrap(),
                snap.column_data(col).unwrap()
            ));
        }

        // No-op replacement must not clone or break Arc sharing.
        let unchanged = vec![
            CellValue::string("Paris"),
            CellValue::string("Lyon"),
            CellValue::string("Paris"),
            CellValue::string("Nice"),
        ];
        assert_eq!(store.replace_column_values(0, unchanged).unwrap(), 0);
        assert!(Arc::ptr_eq(
            store.column_data(0).unwrap(),
            snap.column_data(0).unwrap()
        ));

        // Mutating column 0 detaches only column 0; columns 1 and 2 stay shared.
        let updated = vec![
            CellValue::string("PARIS"),
            CellValue::string("Lyon"),
            CellValue::string("PARIS"),
            CellValue::string("Nice"),
        ];
        assert_eq!(store.replace_column_values(0, updated).unwrap(), 2);
        assert!(!Arc::ptr_eq(
            store.column_data(0).unwrap(),
            snap.column_data(0).unwrap()
        ));
        assert!(Arc::ptr_eq(
            store.column_data(1).unwrap(),
            snap.column_data(1).unwrap()
        ));
        assert!(Arc::ptr_eq(
            store.column_data(2).unwrap(),
            snap.column_data(2).unwrap()
        ));

        // Snapshot still observes the original value; updated store preserves recon.
        assert_eq!(snap.cell_value(0, 0), Some(CellValue::string("Paris")));
        assert_eq!(store.cell_value(0, 0), Some(CellValue::string("PARIS")));
        assert!(store.recon(0, 0).is_some());
        assert_eq!(
            store.recon(0, 0).unwrap().judgment,
            ReconJudgment::Matched
        );
    }

    #[test]
    fn sparse_recon_and_ext_data_side_table_behavior() {
        let grid = sample_grid();
        let mut store = ColumnStore::from_grid(&grid);
        let snap = store.snapshot();

        assert!(store.recon(1, 0).is_none());
        assert_eq!(store.recon_entry_count(0).unwrap(), 1);

        // Clearing an absent entry is a no-op and preserves Arc sharing.
        store.set_recon(2, 0, None).unwrap();
        assert!(Arc::ptr_eq(
            store.column_data(0).unwrap(),
            snap.column_data(0).unwrap()
        ));

        // Adding recon to row 1 detaches only column 0.
        let new_recon = Recon {
            judgment: ReconJudgment::New,
            ..Recon::default()
        };
        store.set_recon(1, 0, Some(new_recon.clone())).unwrap();
        assert_eq!(store.recon_entry_count(0).unwrap(), 2);
        assert_eq!(snap.recon_entry_count(0).unwrap(), 1);
        assert_eq!(store.recon(1, 0), Some(&new_recon));
        assert!(Arc::ptr_eq(
            store.column_data(1).unwrap(),
            snap.column_data(1).unwrap()
        ));

        // Clearing removes the entry from the sparse map completely.
        store.set_recon(1, 0, None).unwrap();
        assert_eq!(store.recon_entry_count(0).unwrap(), 1);
        assert!(store.recon(1, 0).is_none());

        // Ext data updates follow the same sparse CoW contract.
        store.set_ext_data(1, 0, None).unwrap();
        assert_eq!(store.ext_data_entry_count(0).unwrap(), 0);
        assert_eq!(snap.ext_data_entry_count(0).unwrap(), 1);
    }

    #[test]
    fn row_flags_update_independently_of_columns() {
        let grid = sample_grid();
        let mut store = ColumnStore::from_grid(&grid);

        assert!(store.row_starred(0).unwrap());
        assert!(!store.row_flagged(0).unwrap());
        assert!(store.row_flagged(1).unwrap());
        assert!(!store.row_starred(1).unwrap());

        store.set_row_flagged(0, true).unwrap();
        store.set_row_starred(1, true).unwrap();
        assert!(store.row_flagged(0).unwrap());
        assert!(store.row_starred(0).unwrap());
        assert!(store.row_flagged(1).unwrap());
        assert!(store.row_starred(1).unwrap());

        store.set_row_flagged(0, false).unwrap();
        assert!(!store.row_flagged(0).unwrap());
        assert!(store.row_starred(0).unwrap());
    }

    #[test]
    fn text_facet_matches_grid_across_all_column_variants() {
        let cm = ColumnModel::new(vec![
            "strings".to_string(),
            "numbers".to_string(),
            "mixed".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("Paris"),
                CellValue::number(10.0),
                CellValue::Null,
            ]),
            Row::from_values(vec![
                CellValue::string("Lyon"),
                CellValue::number(-0.0),
                CellValue::boolean(true),
            ]),
            Row::from_values(vec![
                CellValue::string("Paris"),
                CellValue::number(0.0),
                CellValue::error("true"),
            ]),
            Row::from_values(vec![
                CellValue::string(""),
                CellValue::number(f64::NAN),
                CellValue::string("x"),
            ]),
            Row::from_values(vec![
                CellValue::string("Lyon"),
                CellValue::number(-f64::NAN),
                CellValue::number(3.5),
            ]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();
        let store = ColumnStore::from_grid(&grid);

        for col in 0..3 {
            assert_eq!(
                store.text_facet(col).unwrap(),
                text_facet(&grid, col).unwrap(),
                "text_facet mismatch for col {col}"
            );
        }
    }

    #[test]
    fn numeric_facet_matches_grid_across_all_column_variants() {
        let cm = ColumnModel::new(vec![
            "strings".to_string(),
            "numbers".to_string(),
            "mixed".to_string(),
            "constant".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("a"),
                CellValue::number(10.0),
                CellValue::Null,
                CellValue::number(7.0),
            ]),
            Row::from_values(vec![
                CellValue::string("b"),
                CellValue::number(20.0),
                CellValue::number(1.0),
                CellValue::number(7.0),
            ]),
            Row::from_values(vec![
                CellValue::string("c"),
                CellValue::number(f64::NAN),
                CellValue::string("bad"),
                CellValue::number(7.0),
            ]),
            Row::from_values(vec![
                CellValue::string("d"),
                CellValue::number(30.0),
                CellValue::number(5.0),
                CellValue::number(7.0),
            ]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();
        let store = ColumnStore::from_grid(&grid);

        for col in 0..4 {
            let expected = numeric_facet_with_buckets(&grid, col, 4).unwrap();
            let actual = store.numeric_facet(col, 4).unwrap();
            assert_eq!(actual.count, expected.count, "col {col} count");
            assert_eq!(actual.null_count, expected.null_count, "col {col} null_count");
            assert_eq!(
                actual.non_numeric_count, expected.non_numeric_count,
                "col {col} non_numeric_count"
            );
            if expected.count == 0 {
                assert!(actual.min.is_nan());
                assert!(actual.max.is_nan());
                assert!(actual.mean.is_nan());
                assert!(actual.buckets.is_empty());
            } else {
                assert_eq!(actual.min, expected.min);
                assert_eq!(actual.max, expected.max);
                assert_eq!(actual.mean, expected.mean);
                assert_eq!(actual.buckets, expected.buckets);
            }
        }
    }

    #[test]
    fn sorted_row_indices_matches_grid_single_and_multi_key() {
        let grid = sample_grid();
        let store = ColumnStore::from_grid(&grid);

        let key_sets: &[&[SortKey]] = &[
            &[SortKey::asc(0)],
            &[SortKey::desc(0)],
            &[SortKey::asc(1)],
            &[SortKey::desc(1)],
            &[SortKey::asc(2)],
            &[SortKey::desc(2)],
            &[SortKey::asc(0), SortKey::desc(1)],
            &[SortKey::asc(1), SortKey::asc(0)],
        ];

        for keys in key_sets {
            assert_eq!(
                store.sorted_row_indices(keys).unwrap(),
                sorted_row_indices(&grid, keys).unwrap(),
                "sorted_row_indices mismatch for keys {keys:?}"
            );
        }

        assert!(store.sorted_row_indices(&[]).is_err());
        assert!(store.sorted_row_indices(&[SortKey::asc(99)]).is_err());
    }

    #[test]
    fn data_backend_trait_pages_and_limits_facets() {
        let store = ColumnStore::from_grid(&sample_grid());
        let backend: &dyn DataBackend = &store;

        assert_eq!(backend.kind(), BackendKind::ColumnarRust);
        assert_eq!(backend.row_count(), 4);
        assert_eq!(backend.col_count(), 3);
        assert_eq!(backend.mode(), GridMode::Records);

        let page = backend
            .fetch_page(1, 2, &[SortKey::asc(1)])
            .unwrap();
        assert_eq!(page.offset, 1);
        assert_eq!(page.total_rows, 4);
        assert_eq!(page.rows.len(), 2);
        // Sorted by age ascending: rows [1 (25), 3 (25), 0 (30), 2 (40)].
        assert_eq!(page.rows[0][0], CellValue::string("Nice"));
        assert_eq!(page.rows[1][0], CellValue::string("Paris"));
        assert_eq!(page.row_flags[1], ROW_FLAG_STARRED);

        let top_one = backend.text_facet(0, Some(1)).unwrap();
        assert_eq!(top_one, vec![("Paris".to_string(), 2)]);

        assert!(backend.export_bytes(BackendExportFormat::Csv).is_err());
    }

    #[test]
    fn replace_column_values_validates_bounds_and_row_count() {
        let mut store = ColumnStore::from_grid(&sample_grid());
        assert_eq!(
            store.replace_column_values(99, vec![]).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 3 }
        );
        assert_eq!(
            store
                .replace_column_values(0, vec![CellValue::Null])
                .unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 1, len: 4 }
        );
    }

    #[test]
    fn trim_column_matches_grel_across_variants_and_preserves_cow() {
        let cm = ColumnModel::new(vec![
            "strings".to_string(),
            "numbers".to_string(),
            "mixed".to_string(),
        ])
        .unwrap();
        let mut r0 = Row::from_values(vec![
            CellValue::string("  Paris  "),
            CellValue::number(1.0),
            CellValue::Null,
        ]);
        r0.get_mut(0).unwrap().set_recon(Some(Recon {
            judgment: ReconJudgment::Matched,
            service: "https://wikidata.org/recon".to_string(),
            ..Recon::default()
        }));
        let rows = vec![
            r0,
            Row::from_values(vec![
                CellValue::string("\tLyon\r\n"),
                CellValue::number(2.0),
                CellValue::error("  err  "),
            ]),
            Row::from_values(vec![
                CellValue::string("\x0bVT\x0b"),
                CellValue::number(3.0),
                CellValue::boolean(true),
            ]),
            Row::from_values(vec![
                CellValue::string("   "),
                CellValue::number(4.0),
                CellValue::number(42.0),
            ]),
            Row::from_values(vec![
                CellValue::string(""),
                CellValue::number(5.0),
                CellValue::date("2026-12-20T15:48:18Z").unwrap(),
            ]),
            Row::from_values(vec![
                CellValue::string("\u{00A0}NBSP\u{2003}"),
                CellValue::number(6.0),
                CellValue::string("  abc  "),
            ]),
            Row::from_values(vec![
                CellValue::string("  \u{00A0}hi  "),
                CellValue::number(7.0),
                CellValue::string("   "),
            ]),
            Row::from_values(vec![
                CellValue::string("  hi\u{00A0}  "),
                CellValue::number(8.0),
                CellValue::string(""),
            ]),
            Row::from_values(vec![
                CellValue::string("\u{00A0}\u{00A0}"),
                CellValue::number(9.0),
                CellValue::string("\t\x0b\u{00A0}"),
            ]),
            Row::from_values(vec![
                CellValue::string("ok"),
                CellValue::number(10.0),
                CellValue::string("clean"),
            ]),
            Row::from_values(vec![
                CellValue::string("CAFÉ"),
                CellValue::number(11.0),
                CellValue::string("CAFÉ"),
            ]),
            Row::from_values(vec![
                CellValue::string("lead"),
                CellValue::number(12.0),
                CellValue::string("  lead"),
            ]),
            Row::from_values(vec![
                CellValue::string("trail  "),
                CellValue::number(13.0),
                CellValue::string("trail\t"),
            ]),
            Row::from_values(vec![
                CellValue::string("  left"),
                CellValue::number(14.0),
                CellValue::string("\u{00A0}x"),
            ]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();
        let mut store = ColumnStore::from_grid(&grid);
        let snap = store.snapshot();

        assert!(matches!(
            store.column_data(0).unwrap().values(),
            ColumnValues::Strings(_)
        ));
        assert!(matches!(
            store.column_data(1).unwrap().values(),
            ColumnValues::Numbers(_)
        ));
        assert!(matches!(
            store.column_data(2).unwrap().values(),
            ColumnValues::Mixed(_)
        ));

        // Trim Strings column: detaches only col 0 and preserves sparse recon.
        assert_eq!(store.trim_column(0).unwrap(), 10);
        assert!(!Arc::ptr_eq(
            store.column_data(0).unwrap(),
            snap.column_data(0).unwrap()
        ));
        assert!(Arc::ptr_eq(
            store.column_data(1).unwrap(),
            snap.column_data(1).unwrap()
        ));
        assert!(Arc::ptr_eq(
            store.column_data(2).unwrap(),
            snap.column_data(2).unwrap()
        ));
        assert_eq!(
            snap.cell_value(0, 0),
            Some(CellValue::string("  Paris  "))
        );
        assert_eq!(store.cell_value(0, 0), Some(CellValue::string("Paris")));
        assert_eq!(
            store.recon(0, 0).unwrap().judgment,
            ReconJudgment::Matched
        );

        // No-op re-trim preserves Arc::ptr_eq on col 0 itself.
        let snap_after_c0 = store.snapshot();
        assert_eq!(store.trim_column(0).unwrap(), 0);
        assert!(Arc::ptr_eq(
            store.column_data(0).unwrap(),
            snap_after_c0.column_data(0).unwrap()
        ));

        // Numbers column is a zero-cost no-op preserving Arc::ptr_eq.
        assert_eq!(store.trim_column(1).unwrap(), 0);
        assert!(Arc::ptr_eq(
            store.column_data(1).unwrap(),
            snap.column_data(1).unwrap()
        ));

        // Trim Mixed column: leaves non-string values untouched.
        assert_eq!(store.trim_column(2).unwrap(), 6);
        assert!(!Arc::ptr_eq(
            store.column_data(2).unwrap(),
            snap.column_data(2).unwrap()
        ));
        assert_eq!(
            snap.cell_value(5, 2),
            Some(CellValue::string("  abc  "))
        );
        let snap_after_c2 = store.snapshot();
        assert_eq!(store.trim_column(2).unwrap(), 0);
        assert!(Arc::ptr_eq(
            store.column_data(2).unwrap(),
            snap_after_c2.column_data(2).unwrap()
        ));

        // Cell-for-cell equivalence with GREL value.trim() across all rows.
        for col in [0usize, 2usize] {
            for r in 0..grid.len() {
                let orig = grid.rows()[r].get(col).unwrap().value();
                let expected = match orig {
                    CellValue::String(_) | CellValue::Null | CellValue::Error(_) => {
                        crate::grel::eval("value.trim()", &grid, r, col).unwrap()
                    }
                    other => other.clone(),
                };
                assert_eq!(
                    store.cell_value(r, col).unwrap(),
                    expected,
                    "trim mismatch at ({r}, {col})"
                );
            }
        }
    }

    #[test]
    fn to_lowercase_and_to_uppercase_column_match_grel_and_preserve_cow() {
        let cm = ColumnModel::new(vec![
            "strings".to_string(),
            "numbers".to_string(),
            "mixed".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string(""),
                CellValue::number(1.0),
                CellValue::Null,
            ]),
            Row::from_values(vec![
                CellValue::string("already"),
                CellValue::number(2.0),
                CellValue::error("Boom"),
            ]),
            Row::from_values(vec![
                CellValue::string("Hello World"),
                CellValue::number(3.0),
                CellValue::boolean(false),
            ]),
            Row::from_values(vec![
                CellValue::string("hello World"),
                CellValue::number(4.0),
                CellValue::number(3.5),
            ]),
            Row::from_values(vec![
                CellValue::string("CAFÉ"),
                CellValue::number(5.0),
                CellValue::date("2026-12-20T15:48:18Z").unwrap(),
            ]),
            Row::from_values(vec![
                CellValue::string("café"),
                CellValue::number(6.0),
                CellValue::string("CAFÉ"),
            ]),
            Row::from_values(vec![
                CellValue::string("cafÉ"),
                CellValue::number(7.0),
                CellValue::string("straße"),
            ]),
            Row::from_values(vec![
                CellValue::string("Straße"),
                CellValue::number(8.0),
                CellValue::string(""),
            ]),
            Row::from_values(vec![
                CellValue::string("straße"),
                CellValue::number(9.0),
                CellValue::string("AbC"),
            ]),
            Row::from_values(vec![
                CellValue::string("ΑΣ"),
                CellValue::number(10.0),
                CellValue::string("café"),
            ]),
            Row::from_values(vec![
                CellValue::string("éA"),
                CellValue::number(11.0),
                CellValue::string("STRASSE"),
            ]),
            Row::from_values(vec![
                CellValue::string("STRASSE"),
                CellValue::number(12.0),
                CellValue::string("Éa"),
            ]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();

        // --- to_lowercase_column ---
        let mut lower = ColumnStore::from_grid(&grid);
        let lower_snap = lower.snapshot();

        assert_eq!(lower.to_lowercase_column(0).unwrap(), 8);
        assert!(!Arc::ptr_eq(
            lower.column_data(0).unwrap(),
            lower_snap.column_data(0).unwrap()
        ));
        assert!(Arc::ptr_eq(
            lower.column_data(1).unwrap(),
            lower_snap.column_data(1).unwrap()
        ));
        assert!(Arc::ptr_eq(
            lower.column_data(2).unwrap(),
            lower_snap.column_data(2).unwrap()
        ));
        assert_eq!(lower_snap.cell_value(4, 0), Some(CellValue::string("CAFÉ")));
        assert_eq!(lower.cell_value(4, 0), Some(CellValue::string("café")));
        assert_eq!(lower.cell_value(9, 0), Some(CellValue::string("ας")));

        assert_eq!(lower.to_lowercase_column(1).unwrap(), 0);
        assert!(Arc::ptr_eq(
            lower.column_data(1).unwrap(),
            lower_snap.column_data(1).unwrap()
        ));

        assert_eq!(lower.to_lowercase_column(2).unwrap(), 4);
        assert!(!Arc::ptr_eq(
            lower.column_data(2).unwrap(),
            lower_snap.column_data(2).unwrap()
        ));

        // Re-running on already-lowercase Unicode columns is a no-op keeping Arc::ptr_eq.
        let lower_done = lower.snapshot();
        assert_eq!(lower.to_lowercase_column(0).unwrap(), 0);
        assert_eq!(lower.to_lowercase_column(2).unwrap(), 0);
        assert!(Arc::ptr_eq(
            lower.column_data(0).unwrap(),
            lower_done.column_data(0).unwrap()
        ));
        assert!(Arc::ptr_eq(
            lower.column_data(2).unwrap(),
            lower_done.column_data(2).unwrap()
        ));

        for col in [0usize, 2usize] {
            for r in 0..grid.len() {
                let orig = grid.rows()[r].get(col).unwrap().value();
                let expected = match orig {
                    CellValue::String(_) | CellValue::Null | CellValue::Error(_) => {
                        crate::grel::eval("value.toLowercase()", &grid, r, col).unwrap()
                    }
                    other => other.clone(),
                };
                assert_eq!(
                    lower.cell_value(r, col).unwrap(),
                    expected,
                    "to_lowercase mismatch at ({r}, {col})"
                );
            }
        }

        // --- to_uppercase_column ---
        let mut upper = ColumnStore::from_grid(&grid);
        let upper_snap = upper.snapshot();

        assert_eq!(upper.to_uppercase_column(0).unwrap(), 8);
        assert!(!Arc::ptr_eq(
            upper.column_data(0).unwrap(),
            upper_snap.column_data(0).unwrap()
        ));
        assert!(Arc::ptr_eq(
            upper.column_data(1).unwrap(),
            upper_snap.column_data(1).unwrap()
        ));
        assert!(Arc::ptr_eq(
            upper.column_data(2).unwrap(),
            upper_snap.column_data(2).unwrap()
        ));
        assert_eq!(
            upper_snap.cell_value(8, 0),
            Some(CellValue::string("straße"))
        );
        assert_eq!(upper.cell_value(8, 0), Some(CellValue::string("STRASSE")));

        assert_eq!(upper.to_uppercase_column(1).unwrap(), 0);
        assert!(Arc::ptr_eq(
            upper.column_data(1).unwrap(),
            upper_snap.column_data(1).unwrap()
        ));

        assert_eq!(upper.to_uppercase_column(2).unwrap(), 4);
        assert!(!Arc::ptr_eq(
            upper.column_data(2).unwrap(),
            upper_snap.column_data(2).unwrap()
        ));

        // Re-running on already-uppercase Unicode columns is a no-op keeping Arc::ptr_eq.
        let upper_done = upper.snapshot();
        assert_eq!(upper.to_uppercase_column(0).unwrap(), 0);
        assert_eq!(upper.to_uppercase_column(2).unwrap(), 0);
        assert!(Arc::ptr_eq(
            upper.column_data(0).unwrap(),
            upper_done.column_data(0).unwrap()
        ));
        assert!(Arc::ptr_eq(
            upper.column_data(2).unwrap(),
            upper_done.column_data(2).unwrap()
        ));

        for col in [0usize, 2usize] {
            for r in 0..grid.len() {
                let orig = grid.rows()[r].get(col).unwrap().value();
                let expected = match orig {
                    CellValue::String(_) | CellValue::Null | CellValue::Error(_) => {
                        crate::grel::eval("value.toUppercase()", &grid, r, col).unwrap()
                    }
                    other => other.clone(),
                };
                assert_eq!(
                    upper.cell_value(r, col).unwrap(),
                    expected,
                    "to_uppercase mismatch at ({r}, {col})"
                );
            }
        }
    }

    #[test]
    fn is_blank_column_matches_grel_across_all_variants() {
        let cm = ColumnModel::new(vec![
            "strings".to_string(),
            "numbers".to_string(),
            "mixed".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string(""),
                CellValue::number(0.0),
                CellValue::Null,
            ]),
            Row::from_values(vec![
                CellValue::string(" "),
                CellValue::number(f64::NAN),
                CellValue::error("boom"),
            ]),
            Row::from_values(vec![
                CellValue::string("\t"),
                CellValue::number(-1.5),
                CellValue::string(""),
            ]),
            Row::from_values(vec![
                CellValue::string("\u{00A0}"),
                CellValue::number(2.0),
                CellValue::string(" "),
            ]),
            Row::from_values(vec![
                CellValue::string("abc"),
                CellValue::number(3.0),
                CellValue::string("\t"),
            ]),
            Row::from_values(vec![
                CellValue::string("x"),
                CellValue::number(4.0),
                CellValue::string("\u{00A0}"),
            ]),
            Row::from_values(vec![
                CellValue::string("y"),
                CellValue::number(5.0),
                CellValue::string("abc"),
            ]),
            Row::from_values(vec![
                CellValue::string("z"),
                CellValue::number(6.0),
                CellValue::number(0.0),
            ]),
            Row::from_values(vec![
                CellValue::string("w"),
                CellValue::number(7.0),
                CellValue::boolean(false),
            ]),
            Row::from_values(vec![
                CellValue::string("v"),
                CellValue::number(8.0),
                CellValue::date("2026-12-20T15:48:18Z").unwrap(),
            ]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();
        let store = ColumnStore::from_grid(&grid);

        assert_eq!(
            store.is_blank_column(0).unwrap(),
            vec![true, false, false, false, false, false, false, false, false, false]
        );
        assert_eq!(store.is_blank_column(1).unwrap(), vec![false; 10]);
        assert_eq!(
            store.is_blank_column(2).unwrap(),
            vec![true, true, true, false, false, false, false, false, false, false]
        );

        for col in 0..3 {
            let actual = store.is_blank_column(col).unwrap();
            for (r, &is_blank) in actual.iter().enumerate().take(grid.len()) {
                let expected = crate::grel::eval("isBlank(value)", &grid, r, col).unwrap();
                assert_eq!(
                    CellValue::Boolean(is_blank),
                    expected,
                    "is_blank_column mismatch at ({r}, {col})"
                );
            }
        }

        let empty_cm = ColumnModel::new(vec!["empty".to_string()]).unwrap();
        let empty_store = ColumnStore::from_grid(&Grid::new(empty_cm));
        assert_eq!(empty_store.is_blank_column(0).unwrap(), Vec::<bool>::new());
    }

    #[test]
    fn column_transforms_and_is_blank_validate_bounds() {
        let mut store = ColumnStore::from_grid(&sample_grid());
        let expected = RefineError::ColumnIndexOutOfBounds { index: 99, len: 3 };

        assert_eq!(store.trim_column(99).unwrap_err(), expected);
        assert_eq!(store.to_lowercase_column(99).unwrap_err(), expected);
        assert_eq!(store.to_uppercase_column(99).unwrap_err(), expected);
        assert_eq!(store.is_blank_column(99).unwrap_err(), expected);
    }

    // Move, rename, insert, remove match Grid and preserve Arc identity.
    #[test]
    fn col_ops_match_grid_and_keep_arcs() {
        let mut grid = sample_grid();
        let mut store = ColumnStore::from_grid(&grid);
        let init_city = Arc::clone(store.column_data(0).unwrap());
        let init_age = Arc::clone(store.column_data(1).unwrap());
        let init_mixed = Arc::clone(store.column_data(2).unwrap());

        // Validation errors leave store untouched.
        assert_eq!(
            store.move_column(99, 0).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 3 }
        );
        assert_eq!(
            store.rename_column(0, "age").unwrap_err(),
            RefineError::DuplicateColumnName("age".to_string())
        );
        assert_eq!(
            store.insert_column(4, "x", vec![]).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 4, len: 3 }
        );
        assert_eq!(
            store.insert_column(0, "x", vec![CellValue::Null]).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 1, len: 4 }
        );
        assert_eq!(
            store.insert_column(0, "city", vec![CellValue::Null; 4]).unwrap_err(),
            RefineError::DuplicateColumnName("city".to_string())
        );

        // No-op move/rename keep Arcs and schema exact.
        store.move_column(1, 1).unwrap();
        store.rename_column(0, "city").unwrap();
        assert_eq!(store.to_grid().unwrap(), grid);

        // Forward, adjacent, and backward moves match Grid with zero clones.
        grid.move_column(0, 2).unwrap();
        store.move_column(0, 2).unwrap();
        assert_eq!(store.to_grid().unwrap(), grid);
        assert!(Arc::ptr_eq(store.column_data(0).unwrap(), &init_age));
        assert!(Arc::ptr_eq(store.column_data(1).unwrap(), &init_mixed));
        assert!(Arc::ptr_eq(store.column_data(2).unwrap(), &init_city));

        grid.move_column(2, 1).unwrap();
        store.move_column(2, 1).unwrap();
        assert_eq!(store.to_grid().unwrap(), grid);

        // After [age, city, mixed] -> move(2, 0) gives [mixed, age, city].
        grid.move_column(2, 0).unwrap();
        store.move_column(2, 0).unwrap();
        assert_eq!(store.to_grid().unwrap(), grid);

        // Rename and key column updates are metadata-only.
        grid.column_model_mut().rename(2, "city_name").unwrap();
        store.rename_column(2, "city_name").unwrap();
        grid.column_model_mut().set_key_column_index(2).unwrap();
        store.set_key_column_index(2).unwrap();
        assert_eq!(store.to_grid().unwrap(), grid);
        assert!(Arc::ptr_eq(store.column_data(2).unwrap(), &init_city));

        // Insert at middle and end matches Grid and leaves existing Arcs intact.
        let new_vals = vec![
            CellValue::string("a"),
            CellValue::string("b"),
            CellValue::string("c"),
            CellValue::string("d"),
        ];
        grid.insert_column(1, "tag", new_vals.clone()).unwrap();
        store.insert_column(1, "tag", new_vals).unwrap();
        assert_eq!(store.to_grid().unwrap(), grid);
        assert!(Arc::ptr_eq(store.column_data(3).unwrap(), &init_city));

        let tail_vals = vec![CellValue::number(1.0); 4];
        grid.insert_column(4, "score", tail_vals.clone()).unwrap();
        store.insert_column(4, "score", tail_vals).unwrap();
        assert_eq!(store.to_grid().unwrap(), grid);

        // Remove and O(1) restore via remove_column_data + insert_column_data.
        // Removing the key column itself shifts the logical key to "score",
        // so undo restores key_column_index explicitly.
        let saved_key_idx = store.column_model().key_column_index();
        let (removed_name, removed_arc) = store.remove_column_data(3).unwrap();
        assert_eq!(removed_name, "city_name");
        assert!(Arc::ptr_eq(&removed_arc, &init_city));
        store
            .insert_column_data(3, &removed_name, removed_arc)
            .unwrap();
        store.set_key_column_index(saved_key_idx).unwrap();
        assert_eq!(store.to_grid().unwrap(), grid);
        assert!(Arc::ptr_eq(store.column_data(3).unwrap(), &init_city));

        // Remove down to one column; removing the last returns error.
        for _ in 0..4 {
            grid.remove_column(0).unwrap();
            store.remove_column(0).unwrap();
            assert_eq!(store.to_grid().unwrap(), grid);
        }
        assert_eq!(
            store.remove_column(0).unwrap_err(),
            RefineError::CannotRemoveLastColumn
        );
    }

    // Snapshot and restore share column Arcs and row_flags Arc until mutated.
    #[test]
    fn snap_restore_share_cols_and_flags() {
        let mut store = ColumnStore::from_grid(&sample_grid());
        let snap = store.snapshot();

        assert!(Arc::ptr_eq(&store.row_flags, &snap.row_flags));
        for col_idx in 0..store.col_count() {
            assert!(Arc::ptr_eq(
                store.column_data(col_idx).unwrap(),
                snap.column_data(col_idx).unwrap()
            ));
        }

        // No-op flag updates keep row_flags Arc shared.
        store.set_row_flagged(1, true).unwrap();
        store.set_row_starred(0, true).unwrap();
        assert!(Arc::ptr_eq(&store.row_flags, &snap.row_flags));

        // Mutating a flag detaches only row_flags, never any column Arc.
        store.set_row_flagged(0, true).unwrap();
        assert!(!Arc::ptr_eq(&store.row_flags, &snap.row_flags));
        assert!(!snap.row_flagged(0).unwrap());
        assert!(store.row_flagged(0).unwrap());
        assert!(Arc::ptr_eq(
            store.column_data(0).unwrap(),
            snap.column_data(0).unwrap()
        ));

        // Restore re-shares both columns and row_flags with zero data copy.
        store.move_column(0, 2).unwrap();
        store.rename_column(0, "moved").unwrap();
        store.restore(&snap);
        assert_eq!(store, snap);
        assert!(Arc::ptr_eq(&store.row_flags, &snap.row_flags));
        for col_idx in 0..store.col_count() {
            assert!(Arc::ptr_eq(
                store.column_data(col_idx).unwrap(),
                snap.column_data(col_idx).unwrap()
            ));
        }
    }

    // from_grid spills cleanly to Mixed when homogeneity breaks mid-column.
    #[test]
    fn from_grid_spills_after_homog_prefix() {
        let cm = ColumnModel::new(vec!["str_then_num".into(), "num_then_null".into()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("a"), CellValue::number(1.0)]),
            Row::from_values(vec![CellValue::string("b"), CellValue::number(2.0)]),
            Row::from_values(vec![CellValue::number(3.0), CellValue::Null]),
            Row::from_values(vec![CellValue::string("d"), CellValue::number(4.0)]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();
        let store = ColumnStore::from_grid(&grid);

        assert!(matches!(
            store.column_data(0).unwrap().values(),
            ColumnValues::Mixed(_)
        ));
        assert!(matches!(
            store.column_data(1).unwrap().values(),
            ColumnValues::Mixed(_)
        ));
        assert_eq!(store.to_grid().unwrap(), grid);
    }

    // 100K-row sanity: snapshot, restore, move, rename, flag stay O(1)-class.
    #[test]
    fn hundred_k_rows_o1_ops_sanity() {
        const ROW_CNT: usize = 100_000;
        let cm = ColumnModel::new(vec!["name".into(), "num".into(), "tag".into()]).unwrap();
        let name_col = Arc::new(ColumnData::new(ColumnValues::Strings(vec![
            "Paris".to_string();
            ROW_CNT
        ])));
        let num_col = Arc::new(ColumnData::new(ColumnValues::Numbers(vec![42.0; ROW_CNT])));
        let tag_col = Arc::new(ColumnData::new(ColumnValues::Strings(vec![
            "eu".to_string();
            ROW_CNT
        ])));
        let mut store = ColumnStore {
            column_model: cm,
            columns: vec![name_col, num_col, tag_col],
            row_flags: Arc::new(vec![0u8; ROW_CNT]),
            mode: GridMode::Rows,
            row_count: ROW_CNT,
        };

        let t_flag = std::time::Instant::now();
        store.set_row_flagged(ROW_CNT - 1, true).unwrap();
        store.set_row_starred(ROW_CNT / 2, true).unwrap();
        let flag_us = t_flag.elapsed().as_micros();

        let t_snap = std::time::Instant::now();
        let snap = store.snapshot();
        let snap_us = t_snap.elapsed().as_micros();

        let t_move = std::time::Instant::now();
        store.move_column(0, 2).unwrap();
        let move_us = t_move.elapsed().as_micros();

        let t_ren = std::time::Instant::now();
        store.rename_column(2, "city").unwrap();
        let ren_us = t_ren.elapsed().as_micros();

        // Restore re-shares all 3 100K-row column Arcs and row_flags Arc.
        let t_rest = std::time::Instant::now();
        store.restore(&snap);
        let rest_us = t_rest.elapsed().as_micros();

        for col_idx in 0..3 {
            assert!(Arc::ptr_eq(
                store.column_data(col_idx).unwrap(),
                snap.column_data(col_idx).unwrap()
            ));
        }
        assert!(Arc::ptr_eq(&store.row_flags, &snap.row_flags));
        assert!(store.row_flagged(ROW_CNT - 1).unwrap());
        assert!(store.row_starred(ROW_CNT / 2).unwrap());
        assert_eq!(store.column_names(), &["name", "num", "tag"]);

        eprintln!(
            "ColumnStore 100K O(1) ops (debug): snap={snap_us}us move={move_us}us \
             rename={ren_us}us flag={flag_us}us restore={rest_us}us"
        );
        // Generous ceiling so debug builds never flake while catching O(N) regressions.
        assert!(snap_us < 10_000, "snapshot took {snap_us}us");
        assert!(move_us < 10_000, "move_column took {move_us}us");
        assert!(ren_us < 10_000, "rename_column took {ren_us}us");
        assert!(flag_us < 10_000, "set_row_flagged/starred took {flag_us}us");
        assert!(rest_us < 10_000, "restore took {rest_us}us");
    }

    // collapse_ws_col matches transforms::collapse_whitespace and keeps CoW Arcs.
    #[test]
    fn collapse_ws_col_matches_grid_and_cow() {
        let cm = ColumnModel::new(vec!["txt".into(), "num".into(), "mix".into()]).unwrap();
        let mut r0 = Row::from_values(vec![
            CellValue::string("  a\t\tb  "),
            CellValue::number(1.0),
            CellValue::Null,
        ]);
        r0.get_mut(0).unwrap().set_recon(Some(Recon {
            judgment: ReconJudgment::Matched,
            ..Recon::default()
        }));
        let rows = vec![
            r0,
            Row::from_values(vec![
                CellValue::string("clean ok"),
                CellValue::number(2.0),
                CellValue::string("x\u{00A0}\u{2003}y"),
            ]),
            Row::from_values(vec![
                CellValue::string("p\n\nq"),
                CellValue::number(3.0),
                CellValue::error("  keep  "),
            ]),
            Row::from_values(vec![
                CellValue::string(""),
                CellValue::number(4.0),
                CellValue::boolean(true),
            ]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();
        let mut store = ColumnStore::from_grid(&grid);
        let snap = store.snapshot();

        assert_eq!(store.collapse_ws_col(0).unwrap(), 2);
        assert!(!Arc::ptr_eq(
            store.column_data(0).unwrap(),
            snap.column_data(0).unwrap()
        ));
        assert!(Arc::ptr_eq(
            store.column_data(1).unwrap(),
            snap.column_data(1).unwrap()
        ));
        assert!(Arc::ptr_eq(
            store.column_data(2).unwrap(),
            snap.column_data(2).unwrap()
        ));
        assert_eq!(store.recon(0, 0).unwrap().judgment, ReconJudgment::Matched);
        assert_eq!(snap.cell_value(0, 0), Some(CellValue::string("  a\t\tb  ")));

        assert_eq!(store.collapse_ws_col(1).unwrap(), 0);
        assert!(Arc::ptr_eq(
            store.column_data(1).unwrap(),
            snap.column_data(1).unwrap()
        ));
        assert_eq!(store.collapse_ws_col(2).unwrap(), 1);

        let snap_clean = store.snapshot();
        assert_eq!(store.collapse_ws_col(0).unwrap(), 0);
        assert_eq!(store.collapse_ws_col(2).unwrap(), 0);
        assert!(Arc::ptr_eq(
            store.column_data(0).unwrap(),
            snap_clean.column_data(0).unwrap()
        ));
        assert!(Arc::ptr_eq(
            store.column_data(2).unwrap(),
            snap_clean.column_data(2).unwrap()
        ));

        for col in [0usize, 2usize] {
            for r in 0..grid.len() {
                let expected = crate::transforms::collapse_whitespace_cell(
                    grid.rows()[r].get(col).unwrap().value(),
                );
                assert_eq!(store.cell_value(r, col).unwrap(), expected);
            }
        }
    }

    // to_titlecase_col matches case::to_titlecase and preserves untouched Arcs.
    #[test]
    fn titlecase_col_matches_grid_and_cow() {
        let cm = ColumnModel::new(vec!["txt".into(), "num".into(), "mix".into()]).unwrap();
        let mut r0 = Row::from_values(vec![
            CellValue::string("hello  world"),
            CellValue::number(1.0),
            CellValue::Null,
        ]);
        r0.get_mut(0).unwrap().set_recon(Some(Recon {
            judgment: ReconJudgment::Matched,
            ..Recon::default()
        }));
        let rows = vec![
            r0,
            Row::from_values(vec![
                CellValue::string("Already Title"),
                CellValue::number(2.0),
                CellValue::string("  cafÉ  de\tla"),
            ]),
            Row::from_values(vec![
                CellValue::string("   "),
                CellValue::number(3.0),
                CellValue::error("raw err"),
            ]),
            Row::from_values(vec![
                CellValue::string("ΟΣ"),
                CellValue::number(4.0),
                CellValue::string("Οσ"),
            ]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();
        let mut store = ColumnStore::from_grid(&grid);
        let snap = store.snapshot();

        assert_eq!(store.to_titlecase_col(0).unwrap(), 3);
        assert!(!Arc::ptr_eq(
            store.column_data(0).unwrap(),
            snap.column_data(0).unwrap()
        ));
        assert!(Arc::ptr_eq(
            store.column_data(1).unwrap(),
            snap.column_data(1).unwrap()
        ));
        assert!(Arc::ptr_eq(
            store.column_data(2).unwrap(),
            snap.column_data(2).unwrap()
        ));
        assert_eq!(store.recon(0, 0).unwrap().judgment, ReconJudgment::Matched);
        assert_eq!(store.to_titlecase_col(1).unwrap(), 0);
        assert_eq!(store.to_titlecase_col(2).unwrap(), 1);

        let snap_clean = store.snapshot();
        assert_eq!(store.to_titlecase_col(0).unwrap(), 0);
        assert_eq!(store.to_titlecase_col(2).unwrap(), 0);
        assert!(Arc::ptr_eq(
            store.column_data(0).unwrap(),
            snap_clean.column_data(0).unwrap()
        ));
        assert!(Arc::ptr_eq(
            store.column_data(2).unwrap(),
            snap_clean.column_data(2).unwrap()
        ));

        let g0 = crate::case::to_titlecase(&grid, 0).unwrap();
        let g2 = crate::case::to_titlecase(&grid, 2).unwrap();
        for r in 0..grid.len() {
            assert_eq!(
                store.cell_value(r, 0).unwrap(),
                *g0.row(r).unwrap().get(0).unwrap().value()
            );
            assert_eq!(
                store.cell_value(r, 2).unwrap(),
                *g2.row(r).unwrap().get(2).unwrap().value()
            );
        }
    }

    // replace_literal_col matches Grid case-sensitive and Unicode CI behavior.
    #[test]
    fn replace_lit_col_matches_grid_and_cow() {
        let cm = ColumnModel::new(vec!["txt".into(), "num".into(), "mix".into()]).unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("foo Bar FOO"),
                CellValue::number(1.0),
                CellValue::Null,
            ]),
            Row::from_values(vec![
                CellValue::string("CAFÉ café"),
                CellValue::number(2.0),
                CellValue::string("Strasse straße"),
            ]),
            Row::from_values(vec![
                CellValue::string("no match"),
                CellValue::number(3.0),
                CellValue::error("foo"),
            ]),
            Row::from_values(vec![
                CellValue::string("abc"),
                CellValue::number(4.0),
                CellValue::string("İx"),
            ]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();

        // Case-sensitive parity + CoW sharing.
        let mut cs_store = ColumnStore::from_grid(&grid);
        let cs_snap = cs_store.snapshot();
        assert_eq!(cs_store.replace_literal_col(0, "foo", "baz", true).unwrap(), 1);
        assert!(!Arc::ptr_eq(
            cs_store.column_data(0).unwrap(),
            cs_snap.column_data(0).unwrap()
        ));
        assert!(Arc::ptr_eq(
            cs_store.column_data(1).unwrap(),
            cs_snap.column_data(1).unwrap()
        ));
        assert!(Arc::ptr_eq(
            cs_store.column_data(2).unwrap(),
            cs_snap.column_data(2).unwrap()
        ));
        assert_eq!(cs_store.replace_literal_col(0, "x", "x", true).unwrap(), 0);
        assert_eq!(
            cs_store.cell_value(0, 0),
            Some(CellValue::string("baz Bar FOO"))
        );

        // Case-insensitive parity on ASCII and Unicode (incl. UTF-8 length shift).
        let mut ci_store = ColumnStore::from_grid(&grid);
        let ci_snap = ci_store.snapshot();
        assert_eq!(ci_store.replace_literal_col(0, "foo", "Z", false).unwrap(), 1);
        assert_eq!(ci_store.replace_literal_col(0, "café", "tea", false).unwrap(), 1);
        assert_eq!(ci_store.replace_literal_col(0, "abc", "abc", false).unwrap(), 0);
        assert_eq!(ci_store.replace_literal_col(1, "1", "9", false).unwrap(), 0);
        assert!(Arc::ptr_eq(
            ci_store.column_data(1).unwrap(),
            ci_snap.column_data(1).unwrap()
        ));
        assert_eq!(
            ci_store.cell_value(0, 0),
            Some(CellValue::string("Z Bar Z"))
        );
        assert_eq!(
            ci_store.cell_value(1, 0),
            Some(CellValue::string("tea tea"))
        );
        assert_eq!(ci_store.replace_literal_col(2, "i\u{0307}", "I", false).unwrap(), 1);
        assert_eq!(ci_store.cell_value(3, 2), Some(CellValue::string("Ix")));
        // Non-string Error cell in Mixed column stays untouched.
        assert_eq!(ci_store.cell_value(2, 2), Some(CellValue::error("foo")));
        // Verify exact parity with crate::replace::find_replace on string col 0.
        let p = crate::replace::ReplaceParams {
            search: "foo".into(),
            replace: "Z".into(),
            columns: vec![0],
            mode: crate::replace::ReplaceMode::Literal,
            case_insensitive: true,
            first_only: false,
            include_errors: false,
        };
        let r0 = crate::replace::find_replace(&grid, &p).unwrap().grid;
        assert_eq!(
            ci_store.cell_value(0, 0).unwrap(),
            *r0.row(0).unwrap().get(0).unwrap().value()
        );
    }

    // reorder_rows permutes columns, flags, sparse metadata, and keeps snaps.
    #[test]
    fn reorder_rows_matches_grid_and_cow() {
        let mut grid = sample_grid();
        let mut store = ColumnStore::from_grid(&grid);
        let snap = store.snapshot();

        // Identity permutation preserves every Arc pointer.
        store.reorder_rows(&[0, 1, 2, 3]).unwrap();
        assert!(Arc::ptr_eq(&store.row_flags, &snap.row_flags));
        for col in 0..store.col_count() {
            assert!(Arc::ptr_eq(
                store.column_data(col).unwrap(),
                snap.column_data(col).unwrap()
            ));
        }

        // Non-identity permutation matches Grid and leaves snapshot intact.
        let perm = [3, 1, 0, 2];
        grid.reorder_rows(&perm).unwrap();
        store.reorder_rows(&perm).unwrap();
        assert_eq!(store.to_grid().unwrap(), grid);
        assert_eq!(snap.to_grid().unwrap(), sample_grid());
        assert_eq!(store.recon(2, 0).unwrap().judgment, ReconJudgment::Matched);
        assert!(store.ext_data(1, 0).is_some());
        assert!(store.row_flagged(1).unwrap());
        assert!(store.row_starred(2).unwrap());

        // Unique-owner reorder path (no snapshot) also matches Grid.
        let mut solo = ColumnStore::from_grid(&sample_grid());
        solo.reorder_rows(&perm).unwrap();
        assert_eq!(solo.to_grid().unwrap(), grid);
    }

    // New ColumnStore transforms and reorder validate bounds and bad inputs.
    #[test]
    fn new_col_xforms_validate_bad_inputs() {
        let mut store = ColumnStore::from_grid(&sample_grid());
        let oob = RefineError::ColumnIndexOutOfBounds { index: 99, len: 3 };
        assert_eq!(store.collapse_ws_col(99).unwrap_err(), oob);
        assert_eq!(store.to_titlecase_col(99).unwrap_err(), oob);
        assert_eq!(
            store.replace_literal_col(99, "a", "b", true).unwrap_err(),
            oob
        );
        assert!(matches!(
            store.replace_literal_col(0, "", "b", true).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert_eq!(
            store.reorder_rows(&[0, 1]).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 2, len: 4 }
        );
        assert!(matches!(
            store.reorder_rows(&[0, 1, 1, 2]).unwrap_err(),
            RefineError::Expression(_)
        ));
    }
}
