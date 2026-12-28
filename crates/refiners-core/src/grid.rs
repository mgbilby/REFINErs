//! The grid: a column model plus rows, viewed in rows mode or records mode.
//!
//! This mirrors OpenRefine's core data structure (its `Project` data,
//! before history, reconciliation and metadata are layered on in later
//! phases). The row-width invariant — every row has exactly one cell per
//! column — is enforced here on all mutation paths.

use crate::cell::Cell;
use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::row::Row;
use crate::value::CellValue;

/// Whether the grid is operated on as flat rows or as records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridMode {
    /// Default: every row is independent.
    Rows,
    /// Consecutive rows are grouped into records per [`Grid::records`]
    /// (master's `RecordModel` grouping: see its docs for the exact
    /// opening rule).
    Records,
}

/// A record: a run of consecutive rows grouped under records-mode semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    /// 0-based record index within the grid.
    pub index: usize,
    /// Index of the first row of this record (inclusive).
    pub from_row_index: usize,
    /// Index of the last row of this record (inclusive).
    pub to_row_index: usize,
}

impl Record {
    /// The number of rows in this record.
    pub fn row_count(&self) -> usize {
        self.to_row_index - self.from_row_index + 1
    }
}

/// The core data structure: columns + rows + view mode.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    column_model: ColumnModel,
    rows: Vec<Row>,
    mode: GridMode,
}

impl Grid {
    /// An empty grid in rows mode.
    pub fn new(column_model: ColumnModel) -> Self {
        Self {
            column_model,
            rows: Vec::new(),
            mode: GridMode::Rows,
        }
    }

    /// A grid with initial rows, validating the row-width invariant.
    pub fn with_rows(column_model: ColumnModel, rows: Vec<Row>) -> Result<Self, RefineError> {
        let width = column_model.len();
        for (i, row) in rows.iter().enumerate() {
            if row.len() != width {
                return Err(RefineError::RowWidthMismatch {
                    row: i,
                    expected: width,
                    actual: row.len(),
                });
            }
        }
        Ok(Self {
            column_model,
            rows,
            mode: GridMode::Rows,
        })
    }

    pub fn column_model(&self) -> &ColumnModel {
        &self.column_model
    }

    /// Mutable access to the column model, for operations that do not
    /// change the column count (rename, key-column changes) such as
    /// those driven by [`crate::history::Operation`]. Adding, removing
    /// or moving columns must go through [`Grid::insert_column`],
    /// [`Grid::remove_column`] and [`Grid::move_column`], which update
    /// the model and every row in the same step and so preserve the
    /// row-width invariant; mutating the model alone would violate it.
    pub fn column_model_mut(&mut self) -> &mut ColumnModel {
        &mut self.column_model
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The number of rows (not records) in the grid.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn mode(&self) -> GridMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: GridMode) {
        self.mode = mode;
    }

    pub fn row(&self, index: usize) -> Result<&Row, RefineError> {
        self.rows
            .get(index)
            .ok_or(RefineError::RowIndexOutOfBounds {
                index,
                len: self.rows.len(),
            })
    }

    /// Mutable access to a row, for in-place cell edits. The row's cell
    /// count cannot change through this accessor, preserving the invariant.
    pub fn row_mut(&mut self, index: usize) -> Result<&mut Row, RefineError> {
        let len = self.rows.len();
        self.rows
            .get_mut(index)
            .ok_or(RefineError::RowIndexOutOfBounds { index, len })
    }

    /// Appends a row, validating the row-width invariant.
    pub fn push_row(&mut self, row: Row) -> Result<(), RefineError> {
        let width = self.column_model.len();
        if row.len() != width {
            return Err(RefineError::RowWidthMismatch {
                row: self.rows.len(),
                expected: width,
                actual: row.len(),
            });
        }
        self.rows.push(row);
        Ok(())
    }

    /// Truncates the grid to `len` rows, dropping the tail. Used to
    /// revert row appends ([`crate::history::Operation::AppendRows`]).
    /// `len` must not exceed the current row count. Removing whole
    /// rows cannot violate the row-width invariant.
    pub fn truncate_rows(&mut self, len: usize) -> Result<(), RefineError> {
        if len > self.rows.len() {
            return Err(RefineError::RowIndexOutOfBounds {
                index: len,
                len: self.rows.len(),
            });
        }
        self.rows.truncate(len);
        Ok(())
    }

    /// Inserts a column at `index` (`0..=width`) with one cell value
    /// per row, updating the column model and every row in the same
    /// step so the row-width invariant holds throughout. All bounds
    /// (index, name uniqueness, one value per row) are validated
    /// before anything is mutated, so a failure leaves the grid
    /// untouched.
    ///
    /// `values` must have exactly one entry per row, in row order;
    /// a mismatch returns [`RefineError::RowIndexOutOfBounds`]
    /// (`index` = values supplied, `len` = rows present), which
    /// signals an operation built against a grid with a different
    /// row count.
    ///
    /// Rows are rebuilt from cloned cells via [`crate::row::Row::set_cells`],
    /// which preserves the row's flagged/starred state, so this costs
    /// one clone per existing cell.
    pub fn insert_column(
        &mut self,
        index: usize,
        name: &str,
        values: Vec<CellValue>,
    ) -> Result<(), RefineError> {
        let width = self.column_model.len();
        if index > width {
            return Err(RefineError::ColumnIndexOutOfBounds { index, len: width });
        }
        if values.len() != self.rows.len() {
            return Err(RefineError::RowIndexOutOfBounds {
                index: values.len(),
                len: self.rows.len(),
            });
        }
        if self.column_model.names().iter().any(|n| n == name) {
            return Err(RefineError::DuplicateColumnName(name.to_string()));
        }
        // Cannot fail now: every condition was validated above.
        self.column_model.insert_column(index, name)?;
        for (row, value) in self.rows.iter_mut().zip(values) {
            let mut cells = row.cells().to_vec();
            cells.insert(index, Cell::new(value));
            row.set_cells(cells);
        }
        Ok(())
    }

    /// Inserts a column at `index` (`0..=width`) with whole
    /// pre-built cells — the recon-preserving counterpart of
    /// [`Grid::insert_column`], which rebuilds cells from bare values
    /// via [`Cell::new`] and therefore drops recon and extension
    /// data. Used by [`crate::history::Operation::RemoveColumns`]'s
    /// revert to restore removed columns exactly.
    ///
    /// The same validations as [`Grid::insert_column`] apply (index
    /// bounds, one cell per row, name uniqueness) before anything is
    /// mutated, so a failure leaves the grid untouched. Rows are
    /// rebuilt via [`crate::row::Row::set_cells`], which preserves
    /// the row's flagged/starred state.
    pub fn insert_column_cells(
        &mut self,
        index: usize,
        name: &str,
        cells: Vec<Cell>,
    ) -> Result<(), RefineError> {
        let width = self.column_model.len();
        if index > width {
            return Err(RefineError::ColumnIndexOutOfBounds { index, len: width });
        }
        if cells.len() != self.rows.len() {
            return Err(RefineError::RowIndexOutOfBounds {
                index: cells.len(),
                len: self.rows.len(),
            });
        }
        if self.column_model.names().iter().any(|n| n == name) {
            return Err(RefineError::DuplicateColumnName(name.to_string()));
        }
        // Cannot fail now: every condition was validated above.
        self.column_model.insert_column(index, name)?;
        for (row, cell) in self.rows.iter_mut().zip(cells) {
            let mut row_cells = row.cells().to_vec();
            row_cells.insert(index, cell);
            row.set_cells(row_cells);
        }
        Ok(())
    }

    /// Removes the column at `index` from the column model and every
    /// row in the same step, preserving the row-width invariant.
    /// Validated (bounds, not the last column) before anything is
    /// mutated. Returns the removed column's name; callers that need
    /// the prior per-row values (e.g. for undo) must capture them
    /// before calling this.
    pub fn remove_column(&mut self, index: usize) -> Result<String, RefineError> {
        let width = self.column_model.len();
        if index >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index, len: width });
        }
        if width == 1 {
            return Err(RefineError::CannotRemoveLastColumn);
        }
        // Cannot fail now: bounds and last-column were validated above.
        let name = self.column_model.remove_column(index)?;
        for row in self.rows.iter_mut() {
            let mut cells = row.cells().to_vec();
            cells.remove(index);
            row.set_cells(cells);
        }
        Ok(name)
    }

    /// Moves the column at `from` to position `to` in the column
    /// model and every row in the same step, preserving the
    /// row-width invariant. Validated before anything is mutated.
    /// `from == to` is a no-op.
    pub fn move_column(&mut self, from: usize, to: usize) -> Result<(), RefineError> {
        let width = self.column_model.len();
        if from >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: from, len: width });
        }
        if to >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: to, len: width });
        }
        // Cannot fail now: both bounds were validated above.
        self.column_model.move_column(from, to)?;
        if from == to {
            return Ok(());
        }
        for row in self.rows.iter_mut() {
            let mut cells = row.cells().to_vec();
            let cell = cells.remove(from);
            cells.insert(to, cell);
            row.set_cells(cells);
        }
        Ok(())
    }

    /// Computes the records of this grid under records-mode semantics.
    ///
    /// Follows master's `RecordModel` record-RANGE grouping (the root
    /// keyed group): a new record range opens at row 0 and at every
    /// subsequent row that master's `update()` would give no cell
    /// dependencies — that is, every row whose key-column cell is
    /// non-blank, every fully-blank row (no non-key cell holds data),
    /// and every row that appears before any non-blank key row (no
    /// context row exists to depend on). A row continues the current
    /// record only when its key cell is blank, some non-key cell holds
    /// data, and an earlier row had a non-blank key.
    ///
    /// Blank here is master's `ExpressionUtils.isNonBlankData`
    /// negated: null, an error, or an empty string (whitespace-only
    /// strings are non-blank). Consequences worth knowing: a
    /// single-column grid yields one record per row (the root group
    /// has no dependent cells, so no row can ever depend on another),
    /// and each fully-blank row opens its own record.
    ///
    /// Documented deviations from master: keyed column groups
    /// (`ColumnModel.columnGroups` with a key column) are not
    /// modeled — our [`crate::column::ColumnModel`] has no column-group
    /// storage; and master's dependency-based `getRecordOfRow`
    /// membership (a continuation row belongs to its context row's
    /// record, which can differ from the enclosing range after a
    /// fully-blank row) is not reproduced — our [`Record`] ranges
    /// match master's `Record` list, which is what the UI iterates.
    pub fn records(&self) -> Vec<Record> {
        let key = self.column_model.key_column_index();
        let mut records: Vec<Record> = Vec::new();
        let mut prior_key_row = false;
        for (i, row) in self.rows.iter().enumerate() {
            let key_non_blank = row.get(key).is_some_and(|c| !is_blank_data(c.value()));
            if record_opens_at(i, key_non_blank, prior_key_row, row, key) {
                records.push(Record {
                    index: records.len(),
                    from_row_index: i,
                    to_row_index: i,
                });
            } else if let Some(last) = records.last_mut() {
                last.to_row_index = i;
            }
            if key_non_blank {
                prior_key_row = true;
            }
        }
        records
    }

    /// The index of the record containing the given row, if the row exists.
    pub fn record_index_for_row(&self, row_index: usize) -> Option<usize> {
        if row_index >= self.rows.len() {
            return None;
        }
        self.records()
            .iter()
            .find(|r| row_index >= r.from_row_index && row_index <= r.to_row_index)
            .map(|r| r.index)
    }

    /// The record index of every row, computed in a single O(rows)
    /// pass.
    ///
    /// Entry `i` is the index of the record containing row `i` (the
    /// same grouping as [`Grid::records`] and
    /// [`Grid::record_index_for_row`]). Every row belongs to exactly
    /// one record, so the returned vector always has one entry per row
    /// (empty for an empty grid). Callers that need the record index
    /// of many or all rows should use this instead of calling
    /// [`Grid::record_index_for_row`] in a loop, which recomputes the
    /// full records vector per call (O(rows^2) overall).
    pub fn row_record_indices(&self) -> Vec<usize> {
        let key = self.column_model.key_column_index();
        let mut indices = Vec::with_capacity(self.rows.len());
        let mut current = 0usize;
        let mut prior_key_row = false;
        for (i, row) in self.rows.iter().enumerate() {
            let key_non_blank = row.get(key).is_some_and(|c| !is_blank_data(c.value()));
            // Same opening rule as `records()` (see its docs).
            if i > 0 && record_opens_at(i, key_non_blank, prior_key_row, row, key) {
                current += 1;
            }
            if key_non_blank {
                prior_key_row = true;
            }
            indices.push(current);
        }
        indices
    }
}

/// Parameters for [`transpose_columns_into_rows`] (#173, key/value
/// mode — master's combined-column mode is not implemented).
#[derive(Clone, Debug, PartialEq)]
pub struct TransposeColumnsParams {
    /// Index of the first column to transpose (master uses the column
    /// name; our operations use indices like [`crate::history`] does).
    pub start_column: usize,
    /// Number of columns to transpose; `0` means all columns from
    /// `start_column` to the end (master: columnCount <= 0).
    pub column_count: usize,
    /// Skip blank cells when transposing (master default `true`).
    /// Blank here follows master's `isNonBlankData`: null, an error,
    /// or an empty string (master does not trim — whitespace-only
    /// strings are non-blank).
    pub ignore_blank_cells: bool,
    /// Copy the non-key/value columns of the first new row into the
    /// extra rows created for the same old row (master default
    /// `false`).
    pub fill_down: bool,
    /// Name of the new key column (holds the transposed column names).
    pub key_column_name: String,
    /// Name of the new value column (holds the transposed values).
    pub value_column_name: String,
}

/// Parameters for [`transpose_rows_into_columns`] (#337).
#[derive(Clone, Debug, PartialEq)]
pub struct TransposeRowsParams {
    /// Index of the column whose values spread across new columns.
    pub column: usize,
    /// Number of rows to combine into one (must be >= 1).
    pub row_count: usize,
}

/// Master's `ExpressionUtils.isNonBlankData` negated: a value is
/// blank when it is null, an error, or an empty string. Master does
/// NOT trim — whitespace-only strings are non-blank. Used by the
/// transpose ignore-blank option and the record model's grouping.
fn is_blank_data(value: &CellValue) -> bool {
    match value {
        CellValue::Null | CellValue::Error(_) => true,
        CellValue::String(s) => s.is_empty(),
        _ => false,
    }
}

/// Whether any cell outside the key column holds non-blank data
/// (master's `ExpressionUtils.isNonBlankData`).
fn row_has_non_key_data(row: &Row, key: usize) -> bool {
    row.cells()
        .iter()
        .enumerate()
        .any(|(c, cell)| c != key && !is_blank_data(cell.value()))
}

/// Master's `RecordModel.update()` record-opening rule (root keyed
/// group): row `i` opens a new record range when it would receive no
/// cell dependencies — row 0 always; any row with a non-blank key
/// cell; any row before the first non-blank key row (no context row
/// exists); and any fully-blank row (no non-key cell holds data, so no
/// dependency can be recorded). Only a blank-key row with non-key data
/// and an earlier non-blank key row continues the current record.
fn record_opens_at(
    i: usize,
    key_non_blank: bool,
    prior_key_row: bool,
    row: &Row,
    key: usize,
) -> bool {
    i == 0 || key_non_blank || !prior_key_row || !row_has_non_key_data(row, key)
}

/// Master's `Row.isValueBlank`: null, or a string that trims to
/// empty (whitespace-only strings ARE blank here — unlike
/// [`is_blank_data`], and error values are NOT blank). Used by the
/// multi-valued cell split.
fn is_value_blank(value: &CellValue) -> bool {
    match value {
        CellValue::Null => true,
        CellValue::String(s) => s.trim().is_empty(),
        _ => false,
    }
}

/// How a multi-valued cell is split (master's
/// `MultiValuedCellSplitOperation` modes).
#[derive(Clone, Debug, PartialEq)]
pub enum SplitMode {
    /// Split on a separator. With `regex` the separator is a regex
    /// pattern with Java `Pattern.split` semantics (trailing empty
    /// strings discarded); otherwise a literal whole separator with
    /// all tokens preserved (commons-lang
    /// `splitByWholeSeparatorPreserveAllTokens`). An empty literal
    /// separator does not split (documented deviation: master's
    /// StringUtils behavior for this input is unspecified here).
    Separator { separator: String, regex: bool },
    /// Split into fixed field lengths (master's "lengths" mode),
    /// counted in Unicode scalar values (master counts UTF-16 code
    /// units — documented deviation for non-BMP text). When the list
    /// is empty or its first length is 0 the cell is not split
    /// (master quirk, replicated).
    Lengths { field_lengths: Vec<usize> },
}

/// Parameters for [`split_multi_valued_cells`] (#5978).
#[derive(Clone, Debug, PartialEq)]
pub struct SplitMultiValuedParams {
    /// Index of the column to split (master uses the column name).
    pub column: usize,
    /// Index of the key column used to detect record boundaries when
    /// reusing following blank rows (master uses the key column name).
    pub key_column: usize,
    /// How to split the cell text.
    pub mode: SplitMode,
}

/// Splits the text of one column's cells into multiple rows (#5978),
/// faithful to master's `MultiValuedCellSplitOperation`:
/// blank cells (master's `Row.isValueBlank`) and cells whose split
/// yields fewer than two values are copied unchanged; otherwise the
/// first value stays in the original row (the cell's recon is
/// cleared, like master's `new Cell(value, null)`) and each remaining
/// value reuses the following row when that row is blank in BOTH the
/// split column and the key column (same record), or lands in a newly
/// allocated row otherwise. Consumed rows are skipped as sources.
/// Non-string values split on their Display text (master's
/// `toString`). Returns a NEW grid (column model, key column index and
/// mode preserved); the input is untouched.
///
/// Documented deviations: indices instead of column names; newly
/// allocated rows are full-width (master allocates sparse rows of
/// cellIndex+1 cells — our row-width invariant requires full width);
/// regex patterns use the `regex` crate (no lookaround/backreferences,
/// unlike Java's `Pattern`).
pub fn split_multi_valued_cells(
    grid: &Grid,
    params: &SplitMultiValuedParams,
) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();
    if params.column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.column,
            len: width,
        });
    }
    if params.key_column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.key_column,
            len: width,
        });
    }
    let col = params.column;
    let key = params.key_column;

    let old_rows = grid.rows();
    let mut new_rows: Vec<Row> = Vec::new();
    let mut r = 0usize;
    while r < old_rows.len() {
        let old_row = &old_rows[r];
        let cell = old_row.get(col).expect("row width invariant");
        if is_value_blank(cell.value()) {
            new_rows.push(old_row.clone());
            r += 1;
            continue;
        }
        let s = cell.value().to_string();
        let values = split_values(&s, &params.mode)?;
        if values.len() < 2 {
            new_rows.push(old_row.clone());
            r += 1;
            continue;
        }

        // First value stays in the original row; the cell is replaced
        // (recon cleared), other cells keep their state.
        let mut first = old_row.clone();
        *first.get_mut(col).expect("row width invariant") =
            Cell::new(CellValue::string(values[0].as_str()));
        new_rows.push(first);

        let mut r2 = r + 1;
        for value in values.iter().skip(1) {
            let mut reused = false;
            if r2 < old_rows.len() {
                let candidate = &old_rows[r2];
                // Reuse only when the candidate is blank in both the
                // split column and the key column (a non-blank key
                // means the next record has started).
                if is_value_blank(candidate.get(col).expect("row width invariant").value())
                    && is_value_blank(candidate.get(key).expect("row width invariant").value())
                {
                    let mut new_row = candidate.clone();
                    *new_row.get_mut(col).expect("row width invariant") =
                        Cell::new(CellValue::string(value.as_str()));
                    new_rows.push(new_row);
                    r2 += 1;
                    reused = true;
                }
            }
            if !reused {
                // New full-width row (see the deviation note above).
                let mut cells = vec![Cell::new(CellValue::Null); width];
                cells[col] = Cell::new(CellValue::string(value.as_str()));
                new_rows.push(Row::new(cells));
            }
        }
        r = r2;
    }

    let mut result = Grid::with_rows(grid.column_model().clone(), new_rows)?;
    result.set_mode(grid.mode());
    Ok(result)
}

/// Splits one cell text per [`SplitMode`].
fn split_values(s: &str, mode: &SplitMode) -> Result<Vec<String>, RefineError> {
    match mode {
        SplitMode::Lengths { field_lengths } => {
            if field_lengths.first().is_some_and(|l| *l > 0) {
                let chars: Vec<char> = s.chars().collect();
                let end = chars.len();
                let mut from = 0usize;
                let mut values = Vec::with_capacity(field_lengths.len());
                for len in field_lengths {
                    let to = end.min(from + len);
                    values.push(chars[from..to].iter().collect());
                    from = to;
                }
                Ok(values)
            } else {
                Ok(vec![s.to_string()])
            }
        }
        SplitMode::Separator { separator, regex } => {
            if *regex {
                let re = regex::Regex::new(separator).map_err(|e| {
                    RefineError::Expression(format!("invalid split regex: {e}"))
                })?;
                // Java's Pattern.split discards trailing empty strings.
                let mut parts: Vec<String> = re.split(s).map(|p| p.to_string()).collect();
                while parts.last().is_some_and(|p| p.is_empty()) {
                    parts.pop();
                }
                Ok(parts)
            } else if separator.is_empty() {
                Ok(vec![s.to_string()])
            } else {
                Ok(s.split(separator.as_str())
                    .map(|p| p.to_string())
                    .collect())
            }
        }
    }
}

/// Columns-into-rows transpose (#173), key/value mode, faithful to
/// master's `TransposeColumnsIntoRowsOperation`: the columns from
/// `start_column` for `column_count` (0 = all remaining) are replaced
/// by a key column (holding the transposed column names) and a value
/// column; each non-blank transposed cell spawns a row (the first
/// uses the row that also carries the untouched columns, later ones
/// are appended). Untouched columns before the start keep their
/// positions; columns after the transposed range shift left into the
/// first new row only. `fill_down` copies those untouched cells into
/// the extra rows. Returns a NEW grid (rows mode preserved, key
/// column index clamped); the input is untouched.
///
/// Documented deviations from master: the start column is an index
/// (master: name) and must exist; duplicate new column names are
/// rejected against the FINAL name set (master rejects a new name
/// matching any old column, even transposed-away ones); Java's
/// unset-cell positions map to [`CellValue::Null`].
pub fn transpose_columns_into_rows(
    grid: &Grid,
    params: &TransposeColumnsParams,
) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();
    let names = grid.column_model().names();
    if params.start_column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.start_column,
            len: width,
        });
    }
    let start = params.start_column;
    let column_count = if params.column_count == 0 {
        width - start
    } else {
        params.column_count.min(width - start)
    };

    let mut new_names: Vec<String> = Vec::with_capacity(width - column_count + 2);
    new_names.extend(names[..start].iter().cloned());
    new_names.push(params.key_column_name.clone());
    new_names.push(params.value_column_name.clone());
    new_names.extend(names[start + column_count..].iter().cloned());
    let new_width = new_names.len();
    let column_model = ColumnModel::new(new_names)?;

    let mut new_rows: Vec<Row> = Vec::new();
    for old_row in grid.rows() {
        let mut first_cells: Vec<Cell> = vec![Cell::new(CellValue::Null); new_width];
        for (c, target) in first_cells.iter_mut().enumerate().take(start) {
            *target = old_row.get(c).expect("row width invariant").clone();
        }
        for c in (start + column_count)..width {
            first_cells[c - column_count + 2] =
                old_row.get(c).expect("row width invariant").clone();
        }
        let mut extra_rows: Vec<Vec<Cell>> = Vec::new();
        let mut transposed = 0usize;
        for (offset, name) in names[start..start + column_count].iter().enumerate() {
            let c = start + offset;
            let cell = old_row.get(c).expect("row width invariant");
            if params.ignore_blank_cells && is_blank_data(cell.value()) {
                continue;
            }
            let target: &mut Vec<Cell> = if transposed == 0 {
                &mut first_cells
            } else {
                extra_rows.push(vec![Cell::new(CellValue::Null); new_width]);
                extra_rows.last_mut().expect("just pushed")
            };
            target[start] = Cell::new(CellValue::string(name.as_str()));
            target[start + 1] = cell.clone();
            transposed += 1;
        }
        let first_index = new_rows.len();
        new_rows.push(Row::new(first_cells));
        for extra in extra_rows {
            new_rows.push(Row::new(extra));
        }
        if params.fill_down {
            for r in (first_index + 1)..new_rows.len() {
                for c in 0..new_width {
                    if c < start || c > start + 1 {
                        let source = new_rows[first_index].get(c).expect("invariant").clone();
                        let target = new_rows[r].get_mut(c).expect("invariant");
                        if !source.value().is_null() && target.value().is_null() {
                            *target = source;
                        }
                    }
                }
            }
        }
    }

    finish_transpose(grid, column_model, new_rows)
}

/// Parameters for [`transpose_columns_into_rows_combined`] (#173,
/// combined-column mode — a separate operation variant from
/// [`TransposeColumnsParams`] so history serialization stays
/// unambiguous).
#[derive(Clone, Debug, PartialEq)]
pub struct TransposeCombinedParams {
    /// Index of the first column to transpose.
    pub start_column: usize,
    /// Number of columns to transpose; `0` means all columns from
    /// `start_column` to the end (master: columnCount <= 0).
    pub column_count: usize,
    /// With `prepend_column_name`, skip blank cells (master default
    /// `true`). Without `prepend_column_name`, blank cells are always
    /// skipped and this flag is irrelevant (master semantics).
    pub ignore_blank_cells: bool,
    /// Copy the untouched columns of the first new row into the extra
    /// rows created for the same old row (master default `false`).
    pub fill_down: bool,
    /// Name of the single new column holding the transposed values.
    pub combined_column_name: String,
    /// Prefix each transposed value with the source column name and
    /// `separator` (master default `false`).
    pub prepend_column_name: bool,
    /// Separator between the column name and the value when
    /// `prepend_column_name` is set.
    pub separator: String,
}

/// Columns-into-rows transpose in combined-column mode (#173),
/// faithful to master's `TransposeColumnsIntoRowsOperation` with a
/// non-null `combinedColumnName`: the transposed range is replaced by
/// ONE column; each non-skipped cell lands in it (the first in the row
/// that also carries the untouched columns, later ones in appended
/// rows). With `prepend_column_name` the cell text becomes
/// `"name<separator>value"` (blank cells become `"name<separator>"` when
/// `ignore_blank_cells` is false, and are skipped otherwise); without
/// it the original cell (recon included) is carried over and blank
/// cells are always skipped. Columns after the range shift left by
/// `column_count - 1` into the first new row only; `fill_down` copies
/// the untouched cells (every column except the combined one) into the
/// extra rows. Returns a NEW grid; the input is untouched.
pub fn transpose_columns_into_rows_combined(
    grid: &Grid,
    params: &TransposeCombinedParams,
) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();
    let names = grid.column_model().names();
    if params.start_column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.start_column,
            len: width,
        });
    }
    let start = params.start_column;
    let column_count = if params.column_count == 0 {
        width - start
    } else {
        params.column_count.min(width - start)
    };

    let mut new_names: Vec<String> = Vec::with_capacity(width - column_count + 1);
    new_names.extend(names[..start].iter().cloned());
    new_names.push(params.combined_column_name.clone());
    new_names.extend(names[start + column_count..].iter().cloned());
    let new_width = new_names.len();
    let column_model = ColumnModel::new(new_names)?;

    let mut new_rows: Vec<Row> = Vec::new();
    for old_row in grid.rows() {
        let mut first_cells: Vec<Cell> = vec![Cell::new(CellValue::Null); new_width];
        for (c, target) in first_cells.iter_mut().enumerate().take(start) {
            *target = old_row.get(c).expect("row width invariant").clone();
        }
        for c in (start + column_count)..width {
            first_cells[c - column_count + 1] =
                old_row.get(c).expect("row width invariant").clone();
        }
        let mut extra_rows: Vec<Vec<Cell>> = Vec::new();
        let mut transposed = 0usize;
        for (offset, name) in names[start..start + column_count].iter().enumerate() {
            let c = start + offset;
            let cell = old_row.get(c).expect("row width invariant");
            let new_cell: Cell = if is_blank_data(cell.value()) {
                if params.prepend_column_name && !params.ignore_blank_cells {
                    // Blank cells transpose to the bare
                    // "name<separator>" prefix.
                    Cell::new(CellValue::string(format!(
                        "{}{}",
                        name, params.separator
                    )))
                } else {
                    continue;
                }
            } else if params.prepend_column_name {
                // Master concatenates via Java toString; our Display
                // matches it for the non-blank values reachable here.
                Cell::new(CellValue::string(format!(
                    "{}{}{}",
                    name,
                    params.separator,
                    cell.value()
                )))
            } else {
                cell.clone()
            };
            let target: &mut Vec<Cell> = if transposed == 0 {
                &mut first_cells
            } else {
                extra_rows.push(vec![Cell::new(CellValue::Null); new_width]);
                extra_rows.last_mut().expect("just pushed")
            };
            target[start] = new_cell;
            transposed += 1;
        }
        let first_index = new_rows.len();
        new_rows.push(Row::new(first_cells));
        for extra in extra_rows {
            new_rows.push(Row::new(extra));
        }
        if params.fill_down {
            for r in (first_index + 1)..new_rows.len() {
                for c in 0..new_width {
                    // Combined mode excludes only the single
                    // transposed column from the fill-down.
                    if c != start {
                        let source = new_rows[first_index].get(c).expect("invariant").clone();
                        let target = new_rows[r].get_mut(c).expect("invariant");
                        if !source.value().is_null() && target.value().is_null() {
                            *target = source;
                        }
                    }
                }
            }
        }
    }

    finish_transpose(grid, column_model, new_rows)
}

/// Rows-into-columns transpose (#337), faithful to master's
/// `TransposeRowsIntoColumnsOperation`: every `row_count` consecutive
/// rows combine into one; the values of `column` spread across
/// `row_count` new columns named "{name} 1", "{name} 2", ... (skipping
/// names that collide with any old column name); other columns keep
/// their values in the first row of each group and shift right by
/// `row_count - 1`. Continuation rows are emitted only when they carry
/// a non-key value. Returns a NEW grid; the input is untouched.
pub fn transpose_rows_into_columns(
    grid: &Grid,
    params: &TransposeRowsParams,
) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();
    let names = grid.column_model().names();
    if params.column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.column,
            len: width,
        });
    }
    if params.row_count == 0 {
        return Err(RefineError::Expression(
            "transpose row count must be at least 1".to_string(),
        ));
    }
    let col = params.column;
    let row_count = params.row_count;

    let mut new_names: Vec<String> = Vec::with_capacity(width - 1 + row_count);
    new_names.extend(names[..col].iter().cloned());
    let mut n = 1usize;
    for _ in 0..row_count {
        let mut name = format!("{} {}", names[col], n);
        while names.contains(&name) {
            n += 1;
            name = format!("{} {}", names[col], n);
        }
        new_names.push(name);
        n += 1;
    }
    new_names.extend(names[col + 1..].iter().cloned());
    let new_width = new_names.len();
    let column_model = ColumnModel::new(new_names)?;

    let old_rows = grid.rows();
    let mut new_rows: Vec<Row> = Vec::new();
    let mut r = 0usize;
    while r < old_rows.len() {
        let mut first_cells: Vec<Cell> = vec![Cell::new(CellValue::Null); new_width];
        let mut group_rows: Vec<Vec<Cell>> = Vec::new();
        let mut r2 = 0usize;
        while r2 < row_count && r + r2 < old_rows.len() {
            let old_row = &old_rows[r + r2];
            let mut cells: Vec<Cell> = if r2 == 0 {
                Vec::new()
            } else {
                vec![Cell::new(CellValue::Null); new_width]
            };
            let mut has_data = r2 == 0;
            for c in 0..width {
                let cell = old_row.get(c).expect("row width invariant");
                // Master: cell != null && cell.value != null.
                if cell.value().is_null() {
                    continue;
                }
                if c == col {
                    first_cells[col + r2] = cell.clone();
                } else if c < col {
                    if r2 == 0 {
                        first_cells[c] = cell.clone();
                    } else {
                        cells[c] = cell.clone();
                    }
                    has_data = true;
                } else {
                    let index = c + row_count - 1;
                    if r2 == 0 {
                        first_cells[index] = cell.clone();
                    } else {
                        cells[index] = cell.clone();
                    }
                    has_data = true;
                }
            }
            if r2 > 0 && has_data {
                group_rows.push(cells);
            }
            r2 += 1;
        }
        new_rows.push(Row::new(first_cells));
        for cells in group_rows {
            new_rows.push(Row::new(cells));
        }
        r += row_count;
    }

    finish_transpose(grid, column_model, new_rows)
}

/// Shared tail of the transpose transforms: build the result grid,
/// preserving the view mode and clamping the key column index.
fn finish_transpose(
    grid: &Grid,
    column_model: ColumnModel,
    rows: Vec<Row>,
) -> Result<Grid, RefineError> {
    let new_width = column_model.len();
    let mut result = Grid::with_rows(column_model, rows)?;
    result.set_mode(grid.mode());
    let key = grid.column_model().key_column_index().min(new_width - 1);
    result.column_model_mut().set_key_column_index(key)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::CellValue;

    fn cols(names: &[&str]) -> ColumnModel {
        ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap()
    }

    /// Builds a one-column grid whose cells are the given key values
    /// (`None` = null cell).
    fn key_grid(keys: &[Option<&str>]) -> Grid {
        let rows = keys
            .iter()
            .map(|k| match k {
                Some(v) => Row::from_values(vec![CellValue::string(*v)]),
                None => Row::from_values(vec![CellValue::Null]),
            })
            .collect();
        Grid::with_rows(cols(&["key"]), rows).unwrap()
    }

    #[test]
    fn with_rows_validates_width() {
        let err = Grid::with_rows(
            cols(&["a", "b"]),
            vec![Row::from_values(vec![CellValue::string("x")])],
        )
        .unwrap_err();
        assert_eq!(
            err,
            RefineError::RowWidthMismatch {
                row: 0,
                expected: 2,
                actual: 1
            }
        );
    }

    #[test]
    fn push_row_validates_width_and_appends() {
        let mut g = Grid::new(cols(&["a", "b"]));
        let err = g
            .push_row(Row::from_values(vec![CellValue::Null]))
            .unwrap_err();
        assert!(matches!(err, RefineError::RowWidthMismatch { .. }));
        assert!(g.is_empty());

        g.push_row(Row::from_values(vec![
            CellValue::Null,
            CellValue::Null,
        ]))
        .unwrap();
        assert_eq!(g.len(), 1);
    }

    #[test]
    fn truncate_rows_drops_the_tail_and_validates() {
        let mut g = key_grid(&[Some("a"), Some("b"), Some("c")]);
        // Too large a length is rejected without mutating.
        let before = g.clone();
        assert!(matches!(
            g.truncate_rows(4).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 4, len: 3 }
        ));
        assert_eq!(g, before);
        // Truncating to the current length is a no-op; to 0 empties.
        g.truncate_rows(3).unwrap();
        assert_eq!(g.len(), 3);
        g.truncate_rows(1).unwrap();
        assert_eq!(g.len(), 1);
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("a")
        );
        g.truncate_rows(0).unwrap();
        assert!(g.is_empty());
    }

    #[test]
    fn row_access_is_bounds_checked() {
        let mut g = key_grid(&[Some("a")]);
        assert!(matches!(
            g.row(1).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 1, len: 1 }
        ));
        g.row_mut(0).unwrap().get_mut(0).unwrap().set_value(CellValue::string("b"));
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("b")
        );
    }

    #[test]
    fn mode_defaults_to_rows_and_switches() {
        let mut g = key_grid(&[Some("a")]);
        assert_eq!(g.mode(), GridMode::Rows);
        g.set_mode(GridMode::Records);
        assert_eq!(g.mode(), GridMode::Records);
    }

    #[test]
    fn records_split_on_every_non_blank_key() {
        let g = key_grid(&[Some("a"), Some("b"), Some("c")]);
        let records = g.records();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0], Record { index: 0, from_row_index: 0, to_row_index: 0 });
        assert_eq!(records[2], Record { index: 2, from_row_index: 2, to_row_index: 2 });
        assert_eq!(records[2].row_count(), 1);
    }

    #[test]
    fn blank_key_cells_continue_the_current_record() {
        // Multi-column grid: a blank key row continues the record only
        // because a non-key cell holds data and an earlier row had a
        // non-blank key (master's dependency rule). Null and empty
        // string keys are blank; a whitespace-only key is NOT (master
        // does not trim) and opens a new record.
        let rows = vec![
            Row::from_values(vec![CellValue::string("a"), CellValue::number(1.0)]),
            Row::from_values(vec![CellValue::Null, CellValue::number(2.0)]),
            Row::from_values(vec![CellValue::string(""), CellValue::number(3.0)]),
            Row::from_values(vec![CellValue::string("b"), CellValue::number(4.0)]),
            Row::from_values(vec![CellValue::string(" "), CellValue::number(5.0)]),
        ];
        let g = Grid::with_rows(cols(&["key", "val"]), rows).unwrap();
        let records = g.records();
        assert_eq!(
            records,
            vec![
                Record { index: 0, from_row_index: 0, to_row_index: 2 },
                Record { index: 1, from_row_index: 3, to_row_index: 3 },
                Record { index: 2, from_row_index: 4, to_row_index: 4 },
            ]
        );
        assert_eq!(records[0].row_count(), 3);
    }

    #[test]
    fn leading_blank_key_rows_each_open_a_record() {
        // Master: with no earlier non-blank key row there is no context
        // row to depend on, so each leading blank-key row opens its own
        // record.
        let rows = vec![
            Row::from_values(vec![CellValue::Null, CellValue::number(1.0)]),
            Row::from_values(vec![CellValue::string(""), CellValue::number(2.0)]),
            Row::from_values(vec![CellValue::string("x"), CellValue::number(3.0)]),
        ];
        let g = Grid::with_rows(cols(&["key", "val"]), rows).unwrap();
        assert_eq!(
            g.records(),
            vec![
                Record { index: 0, from_row_index: 0, to_row_index: 0 },
                Record { index: 1, from_row_index: 1, to_row_index: 1 },
                Record { index: 2, from_row_index: 2, to_row_index: 2 },
            ]
        );
    }

    #[test]
    fn fully_blank_rows_each_open_a_record() {
        // Master: a row with no non-blank cell anywhere cannot record a
        // dependency, so it opens a new record — even mid-grid.
        let rows = vec![
            Row::from_values(vec![CellValue::string("a"), CellValue::number(1.0)]),
            Row::from_values(vec![CellValue::Null, CellValue::Null]),
            Row::from_values(vec![CellValue::Null, CellValue::Null]),
        ];
        let g = Grid::with_rows(cols(&["key", "val"]), rows).unwrap();
        assert_eq!(
            g.records(),
            vec![
                Record { index: 0, from_row_index: 0, to_row_index: 0 },
                Record { index: 1, from_row_index: 1, to_row_index: 1 },
                Record { index: 2, from_row_index: 2, to_row_index: 2 },
            ]
        );
    }

    #[test]
    fn single_column_grids_yield_one_record_per_row() {
        // Master's root keyed group has no dependent cells in a
        // single-column grid, so no row can ever depend on another.
        let g = key_grid(&[Some("a"), None, Some("b")]);
        assert_eq!(
            g.records(),
            vec![
                Record { index: 0, from_row_index: 0, to_row_index: 0 },
                Record { index: 1, from_row_index: 1, to_row_index: 1 },
                Record { index: 2, from_row_index: 2, to_row_index: 2 },
            ]
        );
    }

    #[test]
    fn error_cells_count_as_blank_for_grouping() {
        // Master's isNonBlankData rejects EvalError values: an error
        // key cell is blank, so the row continues when another cell
        // holds data.
        let rows = vec![
            Row::from_values(vec![CellValue::string("a"), CellValue::number(1.0)]),
            Row::from_values(vec![
                CellValue::Error("boom".to_string()),
                CellValue::number(2.0),
            ]),
            Row::from_values(vec![CellValue::string("b"), CellValue::number(3.0)]),
        ];
        let g = Grid::with_rows(cols(&["key", "val"]), rows).unwrap();
        assert_eq!(
            g.records(),
            vec![
                Record { index: 0, from_row_index: 0, to_row_index: 1 },
                Record { index: 1, from_row_index: 2, to_row_index: 2 },
            ]
        );
    }

    #[test]
    fn empty_grid_has_no_records() {
        let g = Grid::new(cols(&["key"]));
        assert!(g.records().is_empty());
        assert_eq!(g.record_index_for_row(0), None);
    }

    #[test]
    fn record_index_for_row_maps_rows_to_records() {
        let rows = vec![
            Row::from_values(vec![CellValue::string("a"), CellValue::number(1.0)]),
            Row::from_values(vec![CellValue::Null, CellValue::number(2.0)]),
            Row::from_values(vec![CellValue::string("b"), CellValue::number(3.0)]),
        ];
        let g = Grid::with_rows(cols(&["key", "val"]), rows).unwrap();
        assert_eq!(g.record_index_for_row(0), Some(0));
        assert_eq!(g.record_index_for_row(1), Some(0));
        assert_eq!(g.record_index_for_row(2), Some(1));
        assert_eq!(g.record_index_for_row(3), None);
    }

    #[test]
    fn row_record_indices_matches_records_in_one_pass() {
        // Mixed blank/non-blank keys, leading blanks, and a fully-blank
        // tail row — hand-traced against master's opening rule.
        let rows = vec![
            Row::from_values(vec![CellValue::Null, CellValue::number(1.0)]),
            Row::from_values(vec![CellValue::string(""), CellValue::number(2.0)]),
            Row::from_values(vec![CellValue::string("a"), CellValue::number(3.0)]),
            Row::from_values(vec![CellValue::Null, CellValue::number(4.0)]),
            Row::from_values(vec![CellValue::string("b"), CellValue::number(5.0)]),
            Row::from_values(vec![CellValue::string("c"), CellValue::number(6.0)]),
            Row::from_values(vec![CellValue::Null, CellValue::Null]),
        ];
        let g = Grid::with_rows(cols(&["key", "val"]), rows).unwrap();
        let indices = g.row_record_indices();
        assert_eq!(indices.len(), g.len());
        // Cross-check against the per-row API and the records vector.
        let records = g.records();
        for (row, &index) in indices.iter().enumerate() {
            assert_eq!(g.record_index_for_row(row), Some(index));
            let record = &records[index];
            assert!(row >= record.from_row_index && row <= record.to_row_index);
        }
        assert_eq!(indices, vec![0, 1, 2, 2, 3, 4, 5]);
    }

    #[test]
    fn row_record_indices_handles_empty_and_single_row_grids() {
        let empty = Grid::new(cols(&["key"]));
        assert_eq!(empty.row_record_indices(), Vec::<usize>::new());
        let single = key_grid(&[Some("a")]);
        assert_eq!(single.row_record_indices(), vec![0]);
        // Single-column all-blank grid: no row can depend on another,
        // so each row opens its own record (master semantics).
        let all_blank = key_grid(&[None, None, None]);
        assert_eq!(all_blank.row_record_indices(), vec![0, 1, 2]);
    }

    #[test]
    fn records_use_the_configured_key_column() {
        // Two columns; key column switched to the second one.
        let mut cm = cols(&["first", "second"]);
        cm.set_key_column_index(1).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("x"), CellValue::string("k1")]),
            Row::from_values(vec![CellValue::string("y"), CellValue::Null]),
            Row::from_values(vec![CellValue::string("z"), CellValue::string("k2")]),
        ];
        let g = Grid::with_rows(cm, rows).unwrap();
        let records = g.records();
        assert_eq!(
            records,
            vec![
                Record { index: 0, from_row_index: 0, to_row_index: 1 },
                Record { index: 1, from_row_index: 2, to_row_index: 2 },
            ]
        );
    }

    // ----- column operations (row-width invariant) --------------------

    /// Every row must have exactly one cell per column.
    fn assert_row_width_invariant(g: &Grid) {
        let width = g.column_model().len();
        for (i, row) in g.rows().iter().enumerate() {
            assert_eq!(row.len(), width, "row {i} width");
        }
    }

    fn three_col_grid() -> Grid {
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("a1"),
                CellValue::string("b1"),
                CellValue::string("c1"),
            ]),
            Row::from_values(vec![
                CellValue::string("a2"),
                CellValue::string("b2"),
                CellValue::string("c2"),
            ]),
        ];
        Grid::with_rows(cols(&["a", "b", "c"]), rows).unwrap()
    }

    #[test]
    fn insert_column_updates_model_and_rows_together() {
        let mut g = three_col_grid();
        g.insert_column(
            1,
            "new",
            vec![CellValue::string("n1"), CellValue::string("n2")],
        )
        .unwrap();
        assert_eq!(g.column_model().names(), &["a", "new", "b", "c"]);
        assert_eq!(
            g.row(0).unwrap().cells().iter().map(|c| c.value().clone()).collect::<Vec<_>>(),
            vec![
                CellValue::string("a1"),
                CellValue::string("n1"),
                CellValue::string("b1"),
                CellValue::string("c1"),
            ]
        );
        assert_row_width_invariant(&g);
        // Appending at the end works too.
        g.insert_column(4, "e", vec![CellValue::Null, CellValue::Null])
            .unwrap();
        assert_eq!(g.column_model().names(), &["a", "new", "b", "c", "e"]);
        assert_row_width_invariant(&g);
    }

    #[test]
    fn insert_column_validates_before_mutating() {
        let mut g = three_col_grid();
        let before = g.clone();
        // Bad index.
        assert!(matches!(
            g.insert_column(4, "x", vec![]).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 4, len: 3 }
        ));
        // Wrong number of values.
        assert!(matches!(
            g.insert_column(0, "x", vec![CellValue::Null]).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 1, len: 2 }
        ));
        // Duplicate name.
        assert_eq!(
            g.insert_column(0, "b", vec![CellValue::Null, CellValue::Null])
                .unwrap_err(),
            RefineError::DuplicateColumnName("b".to_string())
        );
        assert_eq!(g, before);
    }

    #[test]
    fn remove_column_updates_model_and_rows_together() {
        let mut g = three_col_grid();
        let name = g.remove_column(1).unwrap();
        assert_eq!(name, "b");
        assert_eq!(g.column_model().names(), &["a", "c"]);
        assert_eq!(
            g.row(1).unwrap().cells().iter().map(|c| c.value().clone()).collect::<Vec<_>>(),
            vec![CellValue::string("a2"), CellValue::string("c2")]
        );
        assert_row_width_invariant(&g);
    }

    #[test]
    fn remove_column_validates_before_mutating() {
        let mut g = three_col_grid();
        let before = g.clone();
        assert!(matches!(
            g.remove_column(3).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 3, len: 3 }
        ));
        let mut single = Grid::new(cols(&["only"]));
        assert_eq!(
            single.remove_column(0).unwrap_err(),
            RefineError::CannotRemoveLastColumn
        );
        assert_eq!(g, before);
    }

    #[test]
    fn move_column_updates_model_and_rows_together() {
        let mut g = three_col_grid();
        g.move_column(0, 2).unwrap();
        assert_eq!(g.column_model().names(), &["b", "c", "a"]);
        assert_eq!(
            g.row(0).unwrap().cells().iter().map(|c| c.value().clone()).collect::<Vec<_>>(),
            vec![
                CellValue::string("b1"),
                CellValue::string("c1"),
                CellValue::string("a1"),
            ]
        );
        assert_row_width_invariant(&g);
        // Moving back restores the original order exactly.
        g.move_column(2, 0).unwrap();
        assert_eq!(g.column_model().names(), &["a", "b", "c"]);
        assert_eq!(
            g.row(0).unwrap().cells().iter().map(|c| c.value().clone()).collect::<Vec<_>>(),
            vec![
                CellValue::string("a1"),
                CellValue::string("b1"),
                CellValue::string("c1"),
            ]
        );
        // from == to is a no-op.
        let before = g.clone();
        g.move_column(1, 1).unwrap();
        assert_eq!(g, before);
    }

    #[test]
    fn move_column_validates_before_mutating() {
        let mut g = three_col_grid();
        let before = g.clone();
        assert!(matches!(
            g.move_column(3, 0).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 3, len: 3 }
        ));
        assert!(matches!(
            g.move_column(0, 3).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 3, len: 3 }
        ));
        assert_eq!(g, before);
    }

    #[test]
    fn column_operations_preserve_row_flags() {
        let mut g = three_col_grid();
        g.row_mut(0).unwrap().set_flagged(true);
        g.row_mut(1).unwrap().set_starred(true);

        g.insert_column(1, "new", vec![CellValue::Null, CellValue::Null])
            .unwrap();
        assert!(g.row(0).unwrap().flagged());
        assert!(g.row(1).unwrap().starred());

        g.move_column(0, 2).unwrap();
        assert!(g.row(0).unwrap().flagged());
        assert!(g.row(1).unwrap().starred());

        g.remove_column(0).unwrap();
        assert!(g.row(0).unwrap().flagged());
        assert!(g.row(1).unwrap().starred());
    }

    /// Builds the transpose test grid: columns id/c1/c2, rows
    /// ("r1","a","b") and ("r2", null, "c").
    fn transpose_grid() -> Grid {
        Grid::with_rows(
            cols(&["id", "c1", "c2"]),
            vec![
                Row::from_values(vec![
                    CellValue::string("r1"),
                    CellValue::string("a"),
                    CellValue::string("b"),
                ]),
                Row::from_values(vec![
                    CellValue::string("r2"),
                    CellValue::Null,
                    CellValue::string("c"),
                ]),
            ],
        )
        .unwrap()
    }

    fn transpose_columns_params(fill_down: bool, ignore_blank_cells: bool) -> TransposeColumnsParams {
        TransposeColumnsParams {
            start_column: 1,
            column_count: 0,
            ignore_blank_cells,
            fill_down,
            key_column_name: "key".to_string(),
            value_column_name: "value".to_string(),
        }
    }

    fn row_values(grid: &Grid, row: usize) -> Vec<CellValue> {
        grid.rows()[row]
            .cells()
            .iter()
            .map(|c| c.value().clone())
            .collect()
    }

    #[test]
    fn transpose_columns_into_rows_key_value_mode() {
        let g = transpose_grid();
        let out = transpose_columns_into_rows(&g, &transpose_columns_params(false, true)).unwrap();
        assert_eq!(out.column_model().names(), &["id", "key", "value"]);
        assert_eq!(out.rows().len(), 3);
        assert_eq!(
            row_values(&out, 0),
            vec![
                CellValue::string("r1"),
                CellValue::string("c1"),
                CellValue::string("a")
            ]
        );
        assert_eq!(
            row_values(&out, 1),
            vec![
                CellValue::Null,
                CellValue::string("c2"),
                CellValue::string("b")
            ]
        );
        assert_eq!(
            row_values(&out, 2),
            vec![
                CellValue::string("r2"),
                CellValue::string("c2"),
                CellValue::string("c")
            ]
        );
        // The input grid is untouched.
        assert_eq!(g.column_model().names(), &["id", "c1", "c2"]);
        assert_eq!(g.rows().len(), 2);
    }

    #[test]
    fn transpose_columns_into_rows_fill_down_copies_untouched_columns() {
        let g = transpose_grid();
        let out = transpose_columns_into_rows(&g, &transpose_columns_params(true, true)).unwrap();
        // The extra row of the first old row inherits the id cell;
        // the key/value columns are never filled down.
        assert_eq!(
            row_values(&out, 1),
            vec![
                CellValue::string("r1"),
                CellValue::string("c2"),
                CellValue::string("b")
            ]
        );
    }

    #[test]
    fn transpose_columns_into_rows_keeps_blank_cells_when_not_ignoring() {
        let g = transpose_grid();
        let out = transpose_columns_into_rows(&g, &transpose_columns_params(false, false)).unwrap();
        assert_eq!(out.rows().len(), 4);
        assert_eq!(
            row_values(&out, 2),
            vec![
                CellValue::string("r2"),
                CellValue::string("c1"),
                CellValue::Null
            ]
        );
        assert_eq!(
            row_values(&out, 3),
            vec![
                CellValue::Null,
                CellValue::string("c2"),
                CellValue::string("c")
            ]
        );
    }

    #[test]
    fn transpose_columns_into_rows_rejects_bad_params() {
        let g = transpose_grid();
        let mut params = transpose_columns_params(false, true);
        params.start_column = 5;
        assert!(matches!(
            transpose_columns_into_rows(&g, &params).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 3 }
        ));
        // A key column name colliding with a surviving column.
        let mut params = transpose_columns_params(false, true);
        params.key_column_name = "id".to_string();
        assert!(matches!(
            transpose_columns_into_rows(&g, &params).unwrap_err(),
            RefineError::DuplicateColumnName(name) if name == "id"
        ));
    }

    /// Builds the rows-into-columns test grid: columns name/val,
    /// rows (a,1), (b,2), (c,3), (d,4).
    fn transpose_rows_grid() -> Grid {
        Grid::with_rows(
            cols(&["name", "val"]),
            vec![
                Row::from_values(vec![CellValue::string("a"), CellValue::Number(1.0)]),
                Row::from_values(vec![CellValue::string("b"), CellValue::Number(2.0)]),
                Row::from_values(vec![CellValue::string("c"), CellValue::Number(3.0)]),
                Row::from_values(vec![CellValue::string("d"), CellValue::Number(4.0)]),
            ],
        )
        .unwrap()
    }

    #[test]
    fn transpose_rows_into_columns_spreads_values() {
        let g = transpose_rows_grid();
        let out = transpose_rows_into_columns(
            &g,
            &TransposeRowsParams {
                column: 1,
                row_count: 2,
            },
        )
        .unwrap();
        assert_eq!(out.column_model().names(), &["name", "val 1", "val 2"]);
        assert_eq!(out.rows().len(), 4);
        assert_eq!(
            row_values(&out, 0),
            vec![
                CellValue::string("a"),
                CellValue::Number(1.0),
                CellValue::Number(2.0)
            ]
        );
        assert_eq!(
            row_values(&out, 1),
            vec![CellValue::string("b"), CellValue::Null, CellValue::Null]
        );
        assert_eq!(
            row_values(&out, 2),
            vec![
                CellValue::string("c"),
                CellValue::Number(3.0),
                CellValue::Number(4.0)
            ]
        );
        assert_eq!(
            row_values(&out, 3),
            vec![CellValue::string("d"), CellValue::Null, CellValue::Null]
        );
    }

    #[test]
    fn transpose_rows_into_columns_skips_colliding_names() {
        let g = Grid::with_rows(
            cols(&["val", "val 1"]),
            vec![Row::from_values(vec![
                CellValue::string("x"),
                CellValue::string("y"),
            ])],
        )
        .unwrap();
        let out = transpose_rows_into_columns(
            &g,
            &TransposeRowsParams {
                column: 0,
                row_count: 2,
            },
        )
        .unwrap();
        assert_eq!(out.column_model().names(), &["val 2", "val 3", "val 1"]);
    }

    #[test]
    fn transpose_rows_into_columns_rejects_bad_params() {
        let g = transpose_rows_grid();
        assert!(matches!(
            transpose_rows_into_columns(
                &g,
                &TransposeRowsParams {
                    column: 7,
                    row_count: 2
                }
            )
            .unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 7, len: 2 }
        ));
        assert!(matches!(
            transpose_rows_into_columns(
                &g,
                &TransposeRowsParams {
                    column: 0,
                    row_count: 0
                }
            )
            .unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    fn combined_params(
        ignore_blank_cells: bool,
        fill_down: bool,
        prepend_column_name: bool,
    ) -> TransposeCombinedParams {
        TransposeCombinedParams {
            start_column: 1,
            column_count: 0,
            ignore_blank_cells,
            fill_down,
            combined_column_name: "val".to_string(),
            prepend_column_name,
            separator: ":".to_string(),
        }
    }

    #[test]
    fn transpose_combined_carries_original_cells() {
        let g = transpose_grid();
        let out =
            transpose_columns_into_rows_combined(&g, &combined_params(true, false, false)).unwrap();
        assert_eq!(out.column_model().names(), &["id", "val"]);
        assert_eq!(out.rows().len(), 3);
        assert_eq!(
            row_values(&out, 0),
            vec![CellValue::string("r1"), CellValue::string("a")]
        );
        assert_eq!(
            row_values(&out, 1),
            vec![CellValue::Null, CellValue::string("b")]
        );
        assert_eq!(
            row_values(&out, 2),
            vec![CellValue::string("r2"), CellValue::string("c")]
        );
    }

    #[test]
    fn transpose_combined_prepends_column_names() {
        let g = transpose_grid();
        let out =
            transpose_columns_into_rows_combined(&g, &combined_params(true, false, true)).unwrap();
        assert_eq!(out.rows().len(), 3);
        assert_eq!(
            row_values(&out, 0),
            vec![CellValue::string("r1"), CellValue::string("c1:a")]
        );
        assert_eq!(
            row_values(&out, 1),
            vec![CellValue::Null, CellValue::string("c2:b")]
        );
        assert_eq!(
            row_values(&out, 2),
            vec![CellValue::string("r2"), CellValue::string("c2:c")]
        );
    }

    #[test]
    fn transpose_combined_blank_cells_get_the_bare_prefix_when_not_ignoring() {
        let g = transpose_grid();
        let out =
            transpose_columns_into_rows_combined(&g, &combined_params(false, false, true)).unwrap();
        assert_eq!(out.rows().len(), 4);
        assert_eq!(
            row_values(&out, 2),
            vec![CellValue::string("r2"), CellValue::string("c1:")]
        );
        assert_eq!(
            row_values(&out, 3),
            vec![CellValue::Null, CellValue::string("c2:c")]
        );
    }

    #[test]
    fn transpose_combined_fill_down_skips_the_combined_column() {
        let g = transpose_grid();
        let out =
            transpose_columns_into_rows_combined(&g, &combined_params(true, true, false)).unwrap();
        // The extra row inherits the untouched id cell but not the
        // combined column.
        assert_eq!(
            row_values(&out, 1),
            vec![CellValue::string("r1"), CellValue::string("b")]
        );
    }

    #[test]
    fn transpose_combined_rejects_bad_params() {
        let g = transpose_grid();
        let mut params = combined_params(true, false, false);
        params.start_column = 5;
        assert!(matches!(
            transpose_columns_into_rows_combined(&g, &params).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 3 }
        ));
        let mut params = combined_params(true, false, false);
        params.combined_column_name = "id".to_string();
        assert!(matches!(
            transpose_columns_into_rows_combined(&g, &params).unwrap_err(),
            RefineError::DuplicateColumnName(name) if name == "id"
        ));
    }

    // ----- multi-valued cell split (#5978) ------------------------------

    fn split_grid(rows: Vec<Vec<CellValue>>) -> Grid {
        Grid::with_rows(
            cols(&["key", "val"]),
            rows.into_iter().map(Row::from_values).collect(),
        )
        .unwrap()
    }

    fn separator_params() -> SplitMultiValuedParams {
        SplitMultiValuedParams {
            column: 1,
            key_column: 0,
            mode: SplitMode::Separator {
                separator: ",".to_string(),
                regex: false,
            },
        }
    }

    #[test]
    fn split_reuses_following_blank_rows() {
        let g = split_grid(vec![
            vec![CellValue::string("r1"), CellValue::string("a,b")],
            vec![CellValue::Null, CellValue::Null],
            vec![CellValue::string("r2"), CellValue::string("c")],
        ]);
        let out = split_multi_valued_cells(&g, &separator_params()).unwrap();
        assert_eq!(out.column_model().names(), &["key", "val"]);
        assert_eq!(out.rows().len(), 3);
        assert_eq!(
            row_values(&out, 0),
            vec![CellValue::string("r1"), CellValue::string("a")]
        );
        assert_eq!(
            row_values(&out, 1),
            vec![CellValue::Null, CellValue::string("b")]
        );
        assert_eq!(
            row_values(&out, 2),
            vec![CellValue::string("r2"), CellValue::string("c")]
        );
        // Input untouched.
        assert_eq!(g.rows().len(), 3);
    }

    #[test]
    fn split_allocates_new_rows_when_no_blank_candidate() {
        let g = split_grid(vec![
            vec![CellValue::string("r1"), CellValue::string("a,b,c")],
            vec![CellValue::string("r2"), CellValue::string("d")],
        ]);
        let out = split_multi_valued_cells(&g, &separator_params()).unwrap();
        assert_eq!(out.rows().len(), 4);
        assert_eq!(
            row_values(&out, 0),
            vec![CellValue::string("r1"), CellValue::string("a")]
        );
        assert_eq!(
            row_values(&out, 1),
            vec![CellValue::Null, CellValue::string("b")]
        );
        assert_eq!(
            row_values(&out, 2),
            vec![CellValue::Null, CellValue::string("c")]
        );
        assert_eq!(
            row_values(&out, 3),
            vec![CellValue::string("r2"), CellValue::string("d")]
        );
    }

    #[test]
    fn split_non_blank_key_cell_blocks_reuse() {
        let g = split_grid(vec![
            vec![CellValue::string("r1"), CellValue::string("a,b")],
            vec![CellValue::string("r2"), CellValue::Null],
        ]);
        let out = split_multi_valued_cells(&g, &separator_params()).unwrap();
        assert_eq!(out.rows().len(), 3);
        assert_eq!(
            row_values(&out, 1),
            vec![CellValue::Null, CellValue::string("b")]
        );
        assert_eq!(
            row_values(&out, 2),
            vec![CellValue::string("r2"), CellValue::Null]
        );
    }

    #[test]
    fn split_lengths_mode_slices_fixed_widths() {
        let g = split_grid(vec![vec![
            CellValue::string("r1"),
            CellValue::string("abcdef"),
        ]]);
        let out = split_multi_valued_cells(
            &g,
            &SplitMultiValuedParams {
                column: 1,
                key_column: 0,
                mode: SplitMode::Lengths {
                    field_lengths: vec![2, 2, 2],
                },
            },
        )
        .unwrap();
        assert_eq!(out.rows().len(), 3);
        assert_eq!(
            row_values(&out, 0),
            vec![CellValue::string("r1"), CellValue::string("ab")]
        );
        assert_eq!(
            row_values(&out, 1),
            vec![CellValue::Null, CellValue::string("cd")]
        );
        assert_eq!(
            row_values(&out, 2),
            vec![CellValue::Null, CellValue::string("ef")]
        );

        // A first length of 0 means no split (master quirk).
        let out = split_multi_valued_cells(
            &g,
            &SplitMultiValuedParams {
                column: 1,
                key_column: 0,
                mode: SplitMode::Lengths {
                    field_lengths: vec![0, 2],
                },
            },
        )
        .unwrap();
        assert_eq!(out.rows().len(), 1);
        assert_eq!(
            row_values(&out, 0),
            vec![CellValue::string("r1"), CellValue::string("abcdef")]
        );
    }

    #[test]
    fn split_regex_discards_trailing_empty_plain_preserves() {
        let g = split_grid(vec![vec![
            CellValue::string("r1"),
            CellValue::string("a,b,"),
        ]]);
        // Plain separator preserves all tokens, including the trailing
        // empty one.
        let out = split_multi_valued_cells(&g, &separator_params()).unwrap();
        assert_eq!(out.rows().len(), 3);
        assert_eq!(
            row_values(&out, 2),
            vec![CellValue::Null, CellValue::string("")]
        );
        // Regex mode follows Java's Pattern.split: trailing empty
        // strings are discarded.
        let out = split_multi_valued_cells(
            &g,
            &SplitMultiValuedParams {
                column: 1,
                key_column: 0,
                mode: SplitMode::Separator {
                    separator: ",".to_string(),
                    regex: true,
                },
            },
        )
        .unwrap();
        assert_eq!(out.rows().len(), 2);
        assert_eq!(
            row_values(&out, 1),
            vec![CellValue::Null, CellValue::string("b")]
        );
    }

    #[test]
    fn split_blank_and_single_value_cells_copy_unchanged() {
        let g = split_grid(vec![
            vec![CellValue::string("r1"), CellValue::string("  ")],
            vec![CellValue::string("r2"), CellValue::string("abc")],
            vec![CellValue::string("r3"), CellValue::Null],
        ]);
        let out = split_multi_valued_cells(&g, &separator_params()).unwrap();
        assert_eq!(out, g);
    }

    #[test]
    fn split_rejects_bad_params() {
        let g = split_grid(vec![vec![
            CellValue::string("r1"),
            CellValue::string("a,b"),
        ]]);
        let mut params = separator_params();
        params.column = 5;
        assert!(matches!(
            split_multi_valued_cells(&g, &params).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 2 }
        ));
        let mut params = separator_params();
        params.key_column = 5;
        assert!(matches!(
            split_multi_valued_cells(&g, &params).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 2 }
        ));
        let params = SplitMultiValuedParams {
            column: 1,
            key_column: 0,
            mode: SplitMode::Separator {
                separator: "(".to_string(),
                regex: true,
            },
        };
        assert!(matches!(
            split_multi_valued_cells(&g, &params).unwrap_err(),
            RefineError::Expression(_)
        ));
    }
}
