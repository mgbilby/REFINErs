//! Operation history: undoable/redoable edits to a [`Grid`].
//!
//! Mirrors OpenRefine's history model (its `Change` / `HistoryEntry`
//! pair): every data-changing operation is recorded, can be reverted,
//! and — in OpenRefine — can be extracted and re-applied to another
//! project. This module implements the undo/redo core; operation
//! extraction/serialization is a later phase.
//!
//! Unlike OpenRefine's JVM implementation (where a change must
//! implement both `apply()` and `revert()` and bugs in the latter
//! corrupted projects), each [`Operation`] here stores the prior state
//! (`old`) alongside the new state, so `revert` is a plain inverse
//! write rather than a separately-computed transformation.

use crate::cell::Cell;
use crate::cluster::Cluster;
use crate::data_extend::CellExtData;
use crate::error::RefineError;
use crate::grid::{
    Grid, SplitMultiValuedParams, TransposeColumnsParams, TransposeCombinedParams,
    TransposeRowsParams,
};
use crate::grel::{transform_column_with_options, TransformOptions};
use crate::recon::Recon;
use crate::row::Row;
use crate::transforms::JoinMultiValuedParams;
use crate::value::CellValue;
use std::collections::HashSet;

/// One cell change within an [`Operation::MassEdit`]: the row index
/// plus the cell values before and after the edit.
#[derive(Clone, Debug, PartialEq)]
pub struct CellChange {
    /// 0-based row index.
    pub row: usize,
    /// The cell value before the operation.
    pub old: CellValue,
    /// The cell value after the operation.
    pub new: CellValue,
    /// The cell's recon data before the operation. Applying a value
    /// edit clears the cell's recon data (value edits discard
    /// judgments, as OpenRefine's changes do); revert restores this.
    pub old_recon: Option<Recon>,
    /// The cell's data-extension data before the operation. Applying
    /// a value edit clears it too (value edits discard derived data,
    /// as with recon); revert restores this.
    pub old_ext_data: Option<CellExtData>,
}

/// One cell's recon change within an [`Operation::MassSetRecon`]: the
/// row index plus the recon data before and after the judgment.
#[derive(Clone, Debug, PartialEq)]
pub struct ReconChange {
    /// 0-based row index.
    pub row: usize,
    /// The recon data before the operation.
    pub old: Option<Recon>,
    /// The recon data after the operation.
    pub new: Option<Recon>,
}

/// One row's flag change (the flagged flag for [`Operation::FlagRows`],
/// the starred flag for [`Operation::StarRows`]). The prior value is
/// captured for revert, mirroring [`CellChange`]'s prior-state
/// pattern; master's `RowFlagChange` likewise records only the rows
/// whose flag actually differs.
#[derive(Clone, Debug, PartialEq)]
pub struct RowFlagChange {
    /// 0-based row index.
    pub row: usize,
    /// The flag value before the operation.
    pub old: bool,
    /// The flag value after the operation.
    pub new: bool,
}

/// One column rename within an [`Operation::MassRenameColumn`]: the
/// column index plus the names before and after the rename.
#[derive(Clone, Debug, PartialEq)]
pub struct MassRenameChange {
    /// 0-based column index.
    pub index: usize,
    /// The column name before the operation.
    pub old_name: String,
    /// The column name after the operation.
    pub new_name: String,
}

/// One removed column within an [`Operation::RemoveColumns`]: the
/// column's original index, name, and per-row cells captured before
/// the removal, so revert re-inserts it exactly — full cell state
/// (value, recon, extension data) included, unlike the single
/// [`Operation::RemoveColumn`] whose `values` capture rebuilds cells
/// from bare values on revert.
#[derive(Clone, Debug, PartialEq)]
pub struct RemovedColumn {
    /// 0-based index the column occupied before the removal.
    pub index: usize,
    /// The column's name before the removal.
    pub name: String,
    /// The column's per-row cells before the removal, in row order.
    pub cells: Vec<Cell>,
}

/// A single undoable edit to a grid.
#[derive(Clone, Debug, PartialEq)]
pub enum Operation {
    /// Replaces the value of one cell. `old` is the value before the
    /// edit, `new` the value after it. Applying clears the cell's
    /// recon and data-extension data (value edits discard judgments
    /// and derived data, as OpenRefine's changes do); `old_recon` and
    /// `old_ext_data` capture the prior state so revert restores it
    /// exactly. Built with [`Operation::set_cell`] to capture the
    /// prior state from the grid.
    SetCell {
        /// 0-based row index.
        row: usize,
        /// 0-based column index.
        col: usize,
        /// The cell value before the operation.
        old: CellValue,
        /// The cell value after the operation.
        new: CellValue,
        /// The cell's recon data before the operation.
        old_recon: Option<Recon>,
        /// The cell's data-extension data before the operation.
        old_ext_data: Option<CellExtData>,
    },
    /// Mass-edits several cells of one column (a cluster merge,
    /// OpenRefine's "mass edit", or a column transform). Each entry
    /// captures the cell's prior value, recon data and extension data
    /// for revert, mirroring [`Operation::SetCell`]'s prior-state
    /// pattern; applying clears the affected cells' recon and
    /// extension data. Built with [`Operation::merge_cluster`] or
    /// [`Operation::mass_edit`].
    MassEdit {
        /// 0-based column index the changes apply to.
        col: usize,
        /// The per-cell changes, in row order.
        changes: Vec<CellChange>,
    },
    /// Renames a column. `old` is the name before the edit, `new` the
    /// name after it.
    RenameColumn {
        /// 0-based column index.
        index: usize,
        /// The column name before the operation.
        old: String,
        /// The column name after the operation.
        new: String,
    },
    /// Renames several columns at once (OpenRefine's mass rename).
    /// Each entry captures the column's prior name so revert restores
    /// it exactly; renames are applied atomically via the column
    /// model, so swaps and chains work. Built with
    /// [`Operation::mass_rename_columns`].
    MassRenameColumn {
        /// The per-column renames.
        changes: Vec<MassRenameChange>,
    },
    /// Adds a column computed from another column by a GREL expression
    /// (OpenRefine's "Add column based on this column"). `values` holds
    /// the computed cell of every row, captured when the operation was
    /// built, so apply and redo are pure writes. Built with
    /// [`Operation::add_column`].
    AddColumn {
        /// 0-based index the new column is inserted at.
        index: usize,
        /// The new column's name.
        name: String,
        /// The computed cell values, one per row, in row order.
        values: Vec<CellValue>,
        /// The key column index before the operation, restored on revert.
        old_key_column_index: usize,
    },
    /// Removes a column. `name` and `values` capture the removed
    /// column's prior state so revert re-inserts it at its prior index
    /// exactly. Built with [`Operation::remove_column`].
    RemoveColumn {
        /// 0-based index of the removed column.
        index: usize,
        /// The column's name before the removal.
        name: String,
        /// The column's per-row cell values before the removal, in row
        /// order.
        values: Vec<CellValue>,
        /// The key column index before the operation, restored on revert.
        old_key_column_index: usize,
    },
    /// Removes several columns at once (master's
    /// `ColumnMultiRemovalOperation`) as a single undoable entry —
    /// one history entry instead of one `RemoveColumn` per column.
    /// `cols` holds the removed columns' original indices (sorted
    /// ascending, deduplicated); `removed` captures each column's
    /// prior state — index, name, and FULL per-row cells — at those
    /// original indices before the removal, so revert re-inserts
    /// every column exactly.
    ///
    /// Recon/extension-data decision (documented deviation from the
    /// single `RemoveColumn`): this variant captures whole [`Cell`]s
    /// and re-inserts them via [`Grid::insert_column_cells`], so
    /// undo preserves recon and extension data. The single
    /// `RemoveColumn` revert rebuilds cells from bare `values` via
    /// [`Cell::new`] and therefore LOSES recon and extension data on
    /// undo — an existing limitation this variant deliberately does
    /// not repeat; whether the single variant should be upgraded to
    /// match is an open consistency question for the owner.
    /// Built with [`Operation::remove_columns`].
    RemoveColumns {
        /// 0-based original indices of the removed columns, sorted
        /// ascending and deduplicated.
        cols: Vec<usize>,
        /// Per-removed-column prior state, in ascending original-index
        /// order, parallel to `cols` (same length, matching indices).
        removed: Vec<RemovedColumn>,
        /// The key column index before the operation, restored on revert.
        old_key_column_index: usize,
    },
    /// Moves a column from one position to another, in the column model
    /// and every row. Built with [`Operation::move_column`].
    MoveColumn {
        /// 0-based source index.
        from: usize,
        /// 0-based destination index.
        to: usize,
        /// The key column index before the operation, restored on revert.
        old_key_column_index: usize,
    },
    /// Appends rows to the grid (OpenRefine's "append rows from a
    /// file", #715). `rows` holds the appended rows, captured when the
    /// operation was built, so apply and redo are pure writes;
    /// `prior_row_count` is the grid's row count before the append, so
    /// revert truncates back to it exactly. Built with
    /// [`Operation::append_rows`].
    ///
    /// The rows carry their full state — cells (value, recon, ext
    /// data) AND the flagged/starred flags — so flags survive
    /// undo/redo in memory. In the serialized history shape the rows
    /// are cell arrays, which cannot express flags; the wire format
    /// therefore carries them as optional parallel `"flagged"` /
    /// `"starred"` boolean arrays (one entry per row, skip-when-none —
    /// the GridDto convention), parsed back by
    /// [`crate::importer::parse_project_history_json`]. Archives
    /// written before that extension simply parse with all flags
    /// false.
    AppendRows {
        /// The rows to append, in order.
        rows: Vec<Row>,
        /// The grid's row count before the operation.
        prior_row_count: usize,
    },
    /// Sets or clears one cell's reconciliation data (a judgment
    /// operation: match, new, error, or discard). `old` and `new`
    /// capture the prior and new recon state, mirroring
    /// [`Operation::SetCell`]'s prior-state pattern. Built with
    /// [`Operation::set_recon`].
    SetRecon {
        /// 0-based row index.
        row: usize,
        /// 0-based column index.
        col: usize,
        /// The recon data before the operation.
        old: Option<Recon>,
        /// The recon data after the operation.
        new: Option<Recon>,
    },
    /// Mass-sets the recon data of several cells of one column (bulk
    /// judgments: match to best candidate, discard judgments, copy
    /// recon data). Each entry captures the cell's prior recon data
    /// for revert, mirroring [`Operation::MassEdit`]'s prior-state
    /// pattern. Built with [`Operation::mass_set_recon`] and the bulk
    /// action constructors.
    MassSetRecon {
        /// 0-based column index the changes apply to.
        col: usize,
        /// The per-cell recon changes, in row order.
        changes: Vec<ReconChange>,
    },
    /// A batch of value/recon edits applied as ONE atomic history
    /// entry (one undo step). Inner operations apply in order and
    /// revert in REVERSE order (LIFO — inner ops capture prior state,
    /// so forward-order revert would corrupt state when several ops
    /// touch the same cells). v1 restriction: only value/recon edits
    /// ([`Operation::SetCell`], [`Operation::MassEdit`],
    /// [`Operation::SetRecon`], [`Operation::MassSetRecon`]) — no
    /// column-shape or row-count changes — so every inner op
    /// validates against the original grid up front and apply is
    /// all-or-nothing. This is a REFINErs history-format extension
    /// (`"op":"batch"`); OpenRefine compatibility is out of scope for
    /// v1 and the batch is NOT flattened on export. Built with
    /// [`Operation::batch`].
    Batch {
        /// The inner operations, in application order.
        operations: Vec<Operation>,
    },
    /// Adds columns from pre-fetched data extension results (OpenRefine's
    /// "data extension" — adding columns from a reconciliation service
    /// based on reconciled cells). The operation stores the fetched data
    /// (not URLs) so apply, revert, and redo are deterministic pure
    /// writes. Built with [`crate::data_extend::DataExtendOperation::data_extend_with_data`].
    DataExtend(crate::data_extend::DataExtendOperation),
    /// Transposes columns into rows (#173, key/value mode — see
    /// [`crate::grid::transpose_columns_into_rows`]). Stores the full
    /// prior grid so revert restores it exactly and apply/revert can
    /// reject stale state.
    TransposeColumnsIntoRows {
        /// The transpose parameters.
        params: TransposeColumnsParams,
        /// The grid state before the transpose.
        old_grid: Grid,
    },
    /// Transposes rows into columns (#337 — see
    /// [`crate::grid::transpose_rows_into_columns`]). Stores the full
    /// prior grid like [`Operation::TransposeColumnsIntoRows`].
    TransposeRowsIntoColumns {
        /// The transpose parameters.
        params: TransposeRowsParams,
        /// The grid state before the transpose.
        old_grid: Grid,
    },
    /// Transposes columns into rows in combined-column mode (#173 —
    /// see [`crate::grid::transpose_columns_into_rows_combined`]). A
    /// separate variant from [`Operation::TransposeColumnsIntoRows`]
    /// so history serialization stays unambiguous. Stores the full
    /// prior grid like the other transpose operations.
    TransposeColumnsIntoRowsCombined {
        /// The transpose parameters.
        params: TransposeCombinedParams,
        /// The grid state before the transpose.
        old_grid: Grid,
    },
    /// Splits multi-valued cells into multiple rows (#5978 — see
    /// [`crate::grid::split_multi_valued_cells`]). Stores the full
    /// prior grid like the transpose operations.
    SplitMultiValuedCells {
        /// The split parameters.
        params: SplitMultiValuedParams,
        /// The grid state before the split.
        old_grid: Grid,
    },
    /// Blank-down cell transform (OpenRefine's "Edit cells → Blank
    /// down"; see [`crate::transforms::blank_down`]). The column is
    /// identified by NAME, as master's operation takes it; apply
    /// resolves it against the current grid, stale-checks the
    /// column's cells against `old_cells`, re-runs the transform and
    /// installs the result column's whole cells. Revert restores
    /// `old_cells`. Built with [`Operation::blank_down`], which
    /// captures the prior cells up front.
    ///
    /// Like the transform itself, the operation computes over ALL
    /// rows — master's engine-driven visit (facet-filtered rows
    /// only) is not modeled; row selection is the app's
    /// responsibility (the same documented deviation as the
    /// transforms and [`crate::grel::transform_column`]).
    BlankDown {
        /// The column name (resolved against the grid at apply time).
        column: String,
        /// The column's per-row cells before the operation, in row
        /// order — whole cells, so recon and extension data are
        /// captured and restored exactly.
        old_cells: Vec<Cell>,
    },
    /// Fill-down cell transform (OpenRefine's "Edit cells → Fill
    /// down"; see [`crate::transforms::fill_down`]). Same shape and
    /// semantics as [`Operation::BlankDown`]; filling installs a
    /// clone of the previous whole cell, so recon and extension data
    /// travel with the value exactly as upstream's `CellChange`
    /// does. Built with [`Operation::fill_down`].
    FillDown {
        /// The column name (resolved against the grid at apply time).
        column: String,
        /// The column's per-row cells before the operation, in row
        /// order.
        old_cells: Vec<Cell>,
    },
    /// Flags or unflags rows (OpenRefine's `RowFlagOperation`).
    /// Master visits the rows matching the engine config and changes
    /// only rows whose flag differs; our core has no engine config,
    /// so the caller supplies the row selection (the app passes its
    /// facet-filtered row indices — the same split as
    /// [`crate::fetch_url::plan_url_fetches`]). Each change captures
    /// the row's prior flag for revert. Built with
    /// [`Operation::flag_rows`].
    FlagRows {
        /// The per-row flag changes, in row order.
        changes: Vec<RowFlagChange>,
    },
    /// Stars or unstars rows (OpenRefine's `RowStarOperation`) — same
    /// shape and semantics as [`Operation::FlagRows`] for the starred
    /// flag. Built with [`Operation::star_rows`].
    StarRows {
        /// The per-row star changes, in row order.
        changes: Vec<RowFlagChange>,
    },
    /// Joins multi-valued cells (OpenRefine's "Join multi-valued
    /// cells" — master's `MultiValuedCellJoinOperation`; see
    /// [`crate::transforms::join_multi_valued_cells`]). Rows are
    /// grouped by the key column, each group's values in `column`
    /// are joined with the separator into the group's first row, and
    /// rows left entirely blank are dropped — so the ROW COUNT CAN
    /// SHRINK. Like its counterpart
    /// [`Operation::SplitMultiValuedCells`], the operation stores the
    /// full prior grid so revert restores it exactly and
    /// apply/revert can reject stale state; the entire old row list
    /// (cells AND flagged/starred flags) travels inside `old_grid` —
    /// per-cell capture would be insufficient for a row-count-changing
    /// operation (master uses `MassRowChange` for the same reason).
    /// Built with [`Operation::join_multi_valued_cells`].
    JoinMultiValuedCells {
        /// The join parameters.
        params: JoinMultiValuedParams,
        /// The grid state before the join.
        old_grid: Grid,
    },
}

impl Operation {
    /// Builds the mass-edit operation that merges `cluster` to its
    /// representative value in column `col` of `grid`, capturing each
    /// changed cell's prior value so that undo restores it exactly.
    /// The edit list comes from [`crate::cluster::merge_cluster_edits`]
    /// (blank cells and cells already holding the representative text
    /// are skipped); the result has no changes when nothing needs
    /// editing.
    pub fn merge_cluster(grid: &Grid, col: usize, cluster: &Cluster) -> Result<Self, RefineError> {
        let edits = crate::cluster::merge_cluster_edits(grid, col, cluster)?;
        let mut changes = Vec::with_capacity(edits.len());
        for (row, new) in edits {
            // merge_cluster_edits validated the row and column bounds.
            let cell = grid.rows()[row]
                .get(col)
                .expect("row width invariant");
            changes.push(CellChange {
                row,
                old: cell.value().clone(),
                new,
                old_recon: cell.recon().cloned(),
                old_ext_data: cell.ext_data().cloned(),
            });
        }
        Ok(Operation::MassEdit { col, changes })
    }

    /// Builds the operation that replaces cell (`row`, `col`)'s value
    /// with `new`, capturing the prior value, recon data and extension
    /// data so undo restores all of them exactly. Applying clears the
    /// cell's recon and extension data (value edits discard judgments
    /// and derived data, as OpenRefine's changes do). Bad indices are
    /// rejected here.
    pub fn set_cell(grid: &Grid, row: usize, col: usize, new: CellValue) -> Result<Self, RefineError> {
        let width = grid.column_model().len();
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
        }
        let cell = grid
            .row(row)?
            .get(col)
            .ok_or(RefineError::ColumnIndexOutOfBounds { index: col, len: width })?;
        Ok(Operation::SetCell {
            row,
            col,
            old: cell.value().clone(),
            new,
            old_recon: cell.recon().cloned(),
            old_ext_data: cell.ext_data().cloned(),
        })
    }

    /// Builds the mass-edit operation that sets the given rows of
    /// column `col` to the given new values, capturing each cell's
    /// prior value, recon data and extension data for revert. Rows
    /// whose value already equals the new value are skipped; bad
    /// indices are rejected. Applying clears the affected cells' recon
    /// and extension data.
    pub fn mass_edit(
        grid: &Grid,
        col: usize,
        new_values: Vec<(usize, CellValue)>,
    ) -> Result<Self, RefineError> {
        let width = grid.column_model().len();
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
        }
        let mut changes = Vec::with_capacity(new_values.len());
        for (row, new) in new_values {
            let cell = grid
                .row(row)?
                .get(col)
                .ok_or(RefineError::ColumnIndexOutOfBounds { index: col, len: width })?;
            if *cell.value() == new {
                continue;
            }
            changes.push(CellChange {
                row,
                old: cell.value().clone(),
                new,
                old_recon: cell.recon().cloned(),
                old_ext_data: cell.ext_data().cloned(),
            });
        }
        Ok(Operation::MassEdit { col, changes })
    }

    /// Builds the operation that adds a column based on column
    /// `source_col` via the GREL expression `expr` (OpenRefine's "Add
    /// column based on this column"): the expression is evaluated for
    /// every row with [`transform_column_with_options`] and the new
    /// column is inserted immediately after the source column.
    ///
    /// The computed values are captured in the operation, so apply and
    /// redo are pure writes. A bad source column, a duplicate name or
    /// a failing expression is rejected here, before anything is
    /// executed; the on-error policy is the caller's choice via
    /// `options` (the default policy fails fast on the first error).
    pub fn add_column(
        grid: &Grid,
        source_col: usize,
        name: &str,
        expr: &str,
        options: &TransformOptions,
    ) -> Result<Self, RefineError> {
        let values = transform_column_with_options(grid, source_col, expr, options)?;
        if grid.column_model().names().iter().any(|n| n == name) {
            return Err(RefineError::DuplicateColumnName(name.to_string()));
        }
        Ok(Operation::AddColumn {
            index: source_col + 1,
            name: name.to_string(),
            values,
            old_key_column_index: grid.column_model().key_column_index(),
        })
    }

    /// Builds the operation that removes column `index`, capturing its
    /// name and per-row prior values so revert re-inserts it exactly.
    /// A bad index or the last remaining column is rejected here.
    pub fn remove_column(grid: &Grid, index: usize) -> Result<Self, RefineError> {
        let width = grid.column_model().len();
        if index >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index, len: width });
        }
        if width == 1 {
            return Err(RefineError::CannotRemoveLastColumn);
        }
        let name = grid.column_model().name(index)?.to_string();
        let mut values = Vec::with_capacity(grid.len());
        for row in grid.rows() {
            values.push(
                row.get(index)
                    .expect("row width invariant")
                    .value()
                    .clone(),
            );
        }
        Ok(Operation::RemoveColumn {
            index,
            name,
            values,
            old_key_column_index: grid.column_model().key_column_index(),
        })
    }

    /// Builds the operation that removes several columns at once
    /// (master's `ColumnMultiRemovalOperation`), capturing each
    /// removed column's prior state — name and full per-row cells —
    /// at its ORIGINAL index so revert restores everything exactly,
    /// recon and extension data included.
    ///
    /// Indices are validated all up front, mirroring
    /// [`crate::transforms::remove_columns`]: duplicates are ignored
    /// and the order of `columns` does not matter; any out-of-range
    /// index is rejected here, so apply cannot fail on validation.
    /// Unlike the transform helper (where an empty list is a no-op),
    /// an empty `columns` is rejected — a history entry that removes
    /// nothing is pointless (the [`Operation::append_rows`]
    /// constructor's empty-rejection precedent). Removing every
    /// column is rejected with [`RefineError::CannotRemoveLastColumn`].
    pub fn remove_columns(grid: &Grid, columns: &[usize]) -> Result<Self, RefineError> {
        if columns.is_empty() {
            return Err(RefineError::Expression(
                "remove_columns requires at least one column".to_string(),
            ));
        }
        let width = grid.column_model().len();
        let mut cols = columns.to_vec();
        cols.sort_unstable();
        cols.dedup();
        for &index in &cols {
            if index >= width {
                return Err(RefineError::ColumnIndexOutOfBounds { index, len: width });
            }
        }
        if cols.len() >= width {
            return Err(RefineError::CannotRemoveLastColumn);
        }
        let mut removed = Vec::with_capacity(cols.len());
        for &index in &cols {
            let name = grid.column_model().name(index)?.to_string();
            let mut cells = Vec::with_capacity(grid.len());
            for row in grid.rows() {
                cells.push(row.get(index).expect("row width invariant").clone());
            }
            removed.push(RemovedColumn {
                index,
                name,
                cells,
            });
        }
        Ok(Operation::RemoveColumns {
            cols,
            removed,
            old_key_column_index: grid.column_model().key_column_index(),
        })
    }

    /// Builds the operation that moves column `from` to position `to`.
    /// Bad indices are rejected here; `from == to` builds a no-op.
    pub fn move_column(grid: &Grid, from: usize, to: usize) -> Result<Self, RefineError> {
        let width = grid.column_model().len();
        if from >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: from, len: width });
        }
        if to >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: to, len: width });
        }
        Ok(Operation::MoveColumn {
            from,
            to,
            old_key_column_index: grid.column_model().key_column_index(),
        })
    }

    /// Builds the operation that appends `rows` to the grid (#715),
    /// capturing the prior row count so undo truncates back to it
    /// exactly. Every row's width is validated against the grid's
    /// column count here, so apply cannot fail halfway through; an
    /// empty `rows` is rejected.
    pub fn append_rows(grid: &Grid, rows: Vec<Row>) -> Result<Self, RefineError> {
        if rows.is_empty() {
            return Err(RefineError::Expression(
                "append requires at least one row".to_string(),
            ));
        }
        let width = grid.column_model().len();
        for (i, row) in rows.iter().enumerate() {
            if row.len() != width {
                return Err(RefineError::RowWidthMismatch {
                    row: i,
                    expected: width,
                    actual: row.len(),
                });
            }
        }
        Ok(Operation::AppendRows {
            rows,
            prior_row_count: grid.len(),
        })
    }

    /// Builds the operation that renames several columns at once from
    /// `(index, new_name)` pairs, capturing each column's current name
    /// so undo restores it exactly.
    ///
    /// Validates before capturing: at least one rename, indices in
    /// bounds and distinct, and the resulting name set unique (so
    /// apply cannot fail halfway through; swaps and chains are
    /// allowed). Apply re-validates against the current grid
    /// regardless.
    pub fn mass_rename_columns(
        grid: &Grid,
        renames: &[(usize, String)],
    ) -> Result<Self, RefineError> {
        let names = grid.column_model().names();
        if renames.is_empty() {
            return Err(RefineError::Expression(
                "mass rename requires at least one column".to_string(),
            ));
        }
        let mut seen: HashSet<usize> = HashSet::new();
        let mut changes: Vec<MassRenameChange> = Vec::with_capacity(renames.len());
        for (index, new_name) in renames {
            if *index >= names.len() {
                return Err(RefineError::ColumnIndexOutOfBounds {
                    index: *index,
                    len: names.len(),
                });
            }
            if !seen.insert(*index) {
                return Err(RefineError::Expression(format!(
                    "column {index} is renamed twice"
                )));
            }
            changes.push(MassRenameChange {
                index: *index,
                old_name: names[*index].clone(),
                new_name: new_name.clone(),
            });
        }
        // Pre-validate the resulting name set.
        let mut final_names: Vec<String> = names.to_vec();
        for change in &changes {
            final_names[change.index] = change.new_name.clone();
        }
        let mut seen_names: HashSet<&str> = HashSet::with_capacity(final_names.len());
        for name in &final_names {
            if !seen_names.insert(name.as_str()) {
                return Err(RefineError::DuplicateColumnName(name.clone()));
            }
        }
        Ok(Operation::MassRenameColumn { changes })
    }

    /// Builds the operation that sets cell (`row`, `col`)'s recon data
    /// to `new` — a judgment (match, new, error) or a discard when
    /// `new` is `None` — capturing the prior state so undo restores
    /// it exactly. Bad indices are rejected here.
    pub fn set_recon(
        grid: &Grid,
        row: usize,
        col: usize,
        new: Option<Recon>,
    ) -> Result<Self, RefineError> {
        let width = grid.column_model().len();
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
        }
        let cell = grid
            .row(row)?
            .get(col)
            .ok_or(RefineError::ColumnIndexOutOfBounds { index: col, len: width })?;
        Ok(Operation::SetRecon {
            row,
            col,
            old: cell.recon().cloned(),
            new,
        })
    }

    /// Builds the mass judgment operation that sets the recon data of
    /// the given rows of column `col` to the given new states,
    /// capturing each cell's prior recon data for revert. Rows whose
    /// recon already equals the new state are skipped; bad indices
    /// are rejected. The result has no changes when nothing needs
    /// editing.
    pub fn mass_set_recon(
        grid: &Grid,
        col: usize,
        new_states: Vec<(usize, Option<Recon>)>,
    ) -> Result<Self, RefineError> {
        let width = grid.column_model().len();
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
        }
        let mut changes = Vec::with_capacity(new_states.len());
        for (row, new) in new_states {
            let cell = grid
                .row(row)?
                .get(col)
                .ok_or(RefineError::ColumnIndexOutOfBounds { index: col, len: width })?;
            let old = cell.recon().cloned();
            if old == new {
                continue;
            }
            changes.push(ReconChange { row, old, new });
        }
        Ok(Operation::MassSetRecon { col, changes })
    }

    /// Builds the bulk action that matches every reconciled cell of
    /// column `col` to its best (first) candidate: cells whose recon
    /// has candidates get judgment [`crate::recon::ReconJudgment::Matched`]
    /// with `matched` set to the best candidate and any error
    /// cleared; cells without candidates are skipped. Cells already
    /// in exactly that state are skipped.
    pub fn match_to_best_candidate(grid: &Grid, col: usize) -> Result<Self, RefineError> {
        let width = grid.column_model().len();
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
        }
        let mut new_states = Vec::new();
        for (row, grid_row) in grid.rows().iter().enumerate() {
            let cell = grid_row.get(col).expect("row width invariant");
            let Some(recon) = cell.recon() else { continue };
            let Some(best) = recon.best_candidate() else {
                continue;
            };
            let new = Recon {
                judgment: crate::recon::ReconJudgment::Matched,
                matched: Some(best.clone()),
                error: None,
                ..recon.clone()
            };
            new_states.push((row, Some(new)));
        }
        Self::mass_set_recon(grid, col, new_states)
    }

    /// Builds the bulk action that discards the judgments of column
    /// `col`: every cell with recon data gets judgment
    /// [`crate::recon::ReconJudgment::None`] with the candidate list,
    /// matched candidate and error cleared (the service identifier is
    /// kept). Cells without recon data are skipped.
    pub fn discard_judgments(grid: &Grid, col: usize) -> Result<Self, RefineError> {
        let width = grid.column_model().len();
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
        }
        let mut new_states = Vec::new();
        for (row, grid_row) in grid.rows().iter().enumerate() {
            let cell = grid_row.get(col).expect("row width invariant");
            let Some(recon) = cell.recon() else { continue };
            let new = Recon {
                service: recon.service.clone(),
                ..Recon::default()
            };
            new_states.push((row, Some(new)));
        }
        Self::mass_set_recon(grid, col, new_states)
    }

    /// Builds the bulk action that copies the recon data of column
    /// `from_col` onto column `to_col`, row by row. Rows whose source
    /// cell has no recon data are skipped (nothing to copy), as are
    /// rows whose target already holds the source's recon data.
    pub fn copy_recon(grid: &Grid, from_col: usize, to_col: usize) -> Result<Self, RefineError> {
        let width = grid.column_model().len();
        if from_col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: from_col,
                len: width,
            });
        }
        if to_col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: to_col,
                len: width,
            });
        }
        let mut new_states = Vec::new();
        for (row, grid_row) in grid.rows().iter().enumerate() {
            let source = grid_row
                .get(from_col)
                .expect("row width invariant")
                .recon()
                .cloned();
            let Some(source) = source else { continue };
            new_states.push((row, Some(source)));
        }
        Self::mass_set_recon(grid, to_col, new_states)
    }

    /// Builds a batch of value/recon edits applied as one atomic
    /// history entry. Every inner operation is validated against
    /// `grid` up front — the v1 restriction means no inner op changes
    /// the row count or column indices, so index-based validation
    /// against the original grid is exact — and any failure returns
    /// Err with zero writes. Empty batches, nested batches, and
    /// non-value/recon inner operations are rejected.
    pub fn batch(grid: &Grid, operations: Vec<Operation>) -> Result<Self, RefineError> {
        if operations.is_empty() {
            return Err(RefineError::Expression(
                "batch requires at least one operation".to_string(),
            ));
        }
        for op in &operations {
            validate_batch_inner(grid, op)?;
        }
        Ok(Operation::Batch { operations })
    }

    /// Builds an operation that applies one GREL expression to every
    /// column of the grid (#1724) — a REFINErs extension beyond
    /// OpenRefine master parity. Each column is evaluated with
    /// [`transform_column_with_options`] and the per-column mass
    /// edits are wrapped in a single [`Operation::Batch`], so the
    /// whole transform is ONE atomic undo step. Columns whose values
    /// are all unchanged contribute no edits; if no column changes at
    /// all, an error is returned (a batch may not be empty). Expression
    /// failures propagate per `options` (the default policy fails
    /// fast on the first error, before anything is executed).
    pub fn transform_all_columns(
        grid: &Grid,
        expr: &str,
        options: &TransformOptions,
    ) -> Result<Self, RefineError> {
        let mut operations = Vec::new();
        for col in 0..grid.column_model().len() {
            let values = transform_column_with_options(grid, col, expr, options)?;
            let new_values: Vec<(usize, CellValue)> =
                values.into_iter().enumerate().collect();
            let op = Self::mass_edit(grid, col, new_values)?;
            if let Operation::MassEdit { changes, .. } = &op {
                if changes.is_empty() {
                    continue;
                }
            }
            operations.push(op);
        }
        if operations.is_empty() {
            return Err(RefineError::Expression(
                "transform produced no changes in any column".to_string(),
            ));
        }
        Self::batch(grid, operations)
    }

    /// Builds the columns-into-rows transpose operation (#173),
    /// validating `params` against `grid` up front and capturing the
    /// prior grid for undo. Key/value mode only.
    pub fn transpose_columns_into_rows(
        grid: &Grid,
        params: TransposeColumnsParams,
    ) -> Result<Self, RefineError> {
        // Validate by computing the result once; a failed transpose
        // leaves the grid untouched (nothing has been executed).
        crate::grid::transpose_columns_into_rows(grid, &params)?;
        Ok(Operation::TransposeColumnsIntoRows {
            params,
            old_grid: grid.clone(),
        })
    }

    /// Builds the rows-into-columns transpose operation (#337),
    /// validating `params` against `grid` up front and capturing the
    /// prior grid for undo.
    pub fn transpose_rows_into_columns(
        grid: &Grid,
        params: TransposeRowsParams,
    ) -> Result<Self, RefineError> {
        crate::grid::transpose_rows_into_columns(grid, &params)?;
        Ok(Operation::TransposeRowsIntoColumns {
            params,
            old_grid: grid.clone(),
        })
    }

    /// Builds the combined-column-mode columns-into-rows transpose
    /// operation (#173), validating `params` against `grid` up front
    /// and capturing the prior grid for undo.
    pub fn transpose_columns_into_rows_combined(
        grid: &Grid,
        params: TransposeCombinedParams,
    ) -> Result<Self, RefineError> {
        crate::grid::transpose_columns_into_rows_combined(grid, &params)?;
        Ok(Operation::TransposeColumnsIntoRowsCombined {
            params,
            old_grid: grid.clone(),
        })
    }

    /// Builds the multi-valued cell split operation (#5978),
    /// validating `params` against `grid` up front (including regex
    /// compilation) and capturing the prior grid for undo.
    pub fn split_multi_valued_cells(
        grid: &Grid,
        params: SplitMultiValuedParams,
    ) -> Result<Self, RefineError> {
        crate::grid::split_multi_valued_cells(grid, &params)?;
        Ok(Operation::SplitMultiValuedCells {
            params,
            old_grid: grid.clone(),
        })
    }

    /// Builds the blank-down operation for the column named `column`
    /// (OpenRefine's "Blank down"), capturing the column's prior
    /// whole cells so revert restores them exactly. The column must
    /// exist; the transform itself is validated by
    /// [`crate::transforms::blank_down`] at apply time.
    pub fn blank_down(grid: &Grid, column: &str) -> Result<Self, RefineError> {
        Self::down_transform(grid, column, true)
    }

    /// Builds the fill-down operation for the column named `column`
    /// (OpenRefine's "Fill down"), capturing the column's prior whole
    /// cells so revert restores them exactly.
    pub fn fill_down(grid: &Grid, column: &str) -> Result<Self, RefineError> {
        Self::down_transform(grid, column, false)
    }

    /// Shared constructor for [`Operation::BlankDown`] and
    /// [`Operation::FillDown`]: resolves the column name and captures
    /// its prior whole cells (value, recon and extension data).
    fn down_transform(grid: &Grid, column: &str, blank: bool) -> Result<Self, RefineError> {
        let idx = grid.column_model().index_of(column)?;
        let mut old_cells = Vec::with_capacity(grid.len());
        for row in grid.rows() {
            old_cells.push(row.get(idx).expect("row width invariant").clone());
        }
        Ok(if blank {
            Operation::BlankDown {
                column: column.to_string(),
                old_cells,
            }
        } else {
            Operation::FillDown {
                column: column.to_string(),
                old_cells,
            }
        })
    }

    /// Builds the flag/unflag operation for `rows` (OpenRefine's
    /// `RowFlagOperation` with its `flagged` parameter): rows whose
    /// flagged state already equals `flagged` are skipped, mirroring
    /// master's visitor rule, and each remaining row's prior flag is
    /// captured for revert. Duplicate row indices are visited once.
    pub fn flag_rows(grid: &Grid, rows: &[usize], flagged: bool) -> Result<Self, RefineError> {
        Ok(Operation::FlagRows {
            changes: Self::row_flag_changes(grid, rows, flagged, false)?,
        })
    }

    /// Builds the star/unstar operation for `rows` (OpenRefine's
    /// `RowStarOperation`) — same semantics as [`Operation::flag_rows`]
    /// for the starred flag.
    pub fn star_rows(grid: &Grid, rows: &[usize], starred: bool) -> Result<Self, RefineError> {
        Ok(Operation::StarRows {
            changes: Self::row_flag_changes(grid, rows, starred, true)?,
        })
    }

    /// The per-row flag changes for [`Operation::flag_rows`] /
    /// [`Operation::star_rows`]: bounds-checked, deduplicated, and
    /// limited to rows whose current flag differs from `value`.
    fn row_flag_changes(
        grid: &Grid,
        rows: &[usize],
        value: bool,
        star: bool,
    ) -> Result<Vec<RowFlagChange>, RefineError> {
        let len = grid.len();
        let mut seen = HashSet::new();
        let mut changes = Vec::new();
        for &row in rows {
            if row >= len {
                return Err(RefineError::RowIndexOutOfBounds { index: row, len });
            }
            if !seen.insert(row) {
                continue;
            }
            let grid_row = &grid.rows()[row];
            let current = if star {
                grid_row.starred()
            } else {
                grid_row.flagged()
            };
            if current != value {
                changes.push(RowFlagChange {
                    row,
                    old: current,
                    new: value,
                });
            }
        }
        Ok(changes)
    }

    /// Builds the join-multi-valued-cells operation (OpenRefine's
    /// "Join multi-valued cells"), validating the params by running
    /// the transform once and capturing the full prior grid — the
    /// entire old row list with flags — so revert restores it exactly
    /// even though the row count can shrink.
    pub fn join_multi_valued_cells(
        grid: &Grid,
        params: JoinMultiValuedParams,
    ) -> Result<Self, RefineError> {
        crate::transforms::join_multi_valued_cells(grid, &params)?;
        Ok(Operation::JoinMultiValuedCells {
            params,
            old_grid: grid.clone(),
        })
    }

    /// Applies the operation to `grid`, writing the `new` state.
    pub fn apply(&self, grid: &mut Grid) -> Result<(), RefineError> {
        match self {
            // Value edits clear the cell's recon and extension data
            // (OpenRefine's changes discard judgments and derived data
            // on value edits); the prior state is stored in the
            // operation for revert.
            Self::SetCell { row, col, new, .. } => {
                write_cell(grid, *row, *col, new.clone(), None, None)
            }
            Self::MassEdit { col, changes } => {
                // Validate everything before writing so a failed apply
                // leaves the grid untouched (History::execute's
                // contract); write_cell re-checks per cell regardless.
                validate_mass_edit(grid, *col, changes)?;
                for change in changes {
                    write_cell(grid, change.row, *col, change.new.clone(), None, None)?;
                }
                Ok(())
            }
            Self::RenameColumn { index, new, .. } => {
                grid.column_model_mut().rename(*index, new)
            }
            Self::MassRenameColumn { changes } => {
                // Re-validate against the current grid (stale-state
                // check), then rename atomically via the column model
                // so a failure leaves the grid untouched.
                let names = grid.column_model().names();
                let mut renames: Vec<(usize, &str)> = Vec::with_capacity(changes.len());
                for change in changes {
                    if change.index >= names.len() {
                        return Err(RefineError::ColumnIndexOutOfBounds {
                            index: change.index,
                            len: names.len(),
                        });
                    }
                    if names[change.index] != change.old_name {
                        return Err(RefineError::Expression(format!(
                            "column {} is named {:?}, expected {:?} (the grid changed since the operation was built)",
                            change.index, names[change.index], change.old_name
                        )));
                    }
                    renames.push((change.index, change.new_name.as_str()));
                }
                grid.column_model_mut().rename_many(&renames)
            }
            Self::AddColumn { index, name, values, .. } => {
                grid.insert_column(*index, name, values.clone())
            }
            Self::RemoveColumn { index, .. } => grid.remove_column(*index).map(|_| ()),
            Self::RemoveColumns { cols, removed, .. } => {
                // Stale-state check: the columns at the captured
                // original indices must still be the captured ones,
                // so a grid that changed since the operation was
                // built fails loudly instead of removing the wrong
                // columns (the MassRenameColumn apply pattern). The
                // transform helper then re-validates and computes the
                // result grid; the assignment is the only mutation,
                // so a failure leaves the grid untouched.
                let names = grid.column_model().names();
                for removed_col in removed {
                    if removed_col.index >= names.len()
                        || names[removed_col.index] != removed_col.name
                    {
                        return Err(RefineError::Expression(format!(
                            "column {} is named {:?}, expected {:?} (the grid changed since the operation was built)",
                            removed_col.index,
                            names.get(removed_col.index),
                            removed_col.name
                        )));
                    }
                }
                *grid = crate::transforms::remove_columns(grid, cols)?;
                Ok(())
            }
            Self::MoveColumn { from, to, .. } => grid.move_column(*from, *to),
            Self::AppendRows {
                rows,
                prior_row_count,
            } => {
                // Stale-state check plus a width re-validation up
                // front, so a failed apply leaves the grid untouched
                // (History::execute's contract); the pushes
                // themselves cannot fail after this.
                if grid.len() != *prior_row_count {
                    return Err(RefineError::Expression(format!(
                        "grid has {} rows, expected {prior_row_count} (the grid changed since the operation was built)",
                        grid.len()
                    )));
                }
                let width = grid.column_model().len();
                for (i, row) in rows.iter().enumerate() {
                    if row.len() != width {
                        return Err(RefineError::RowWidthMismatch {
                            row: i,
                            expected: width,
                            actual: row.len(),
                        });
                    }
                }
                for row in rows {
                    grid.push_row(row.clone())?;
                }
                Ok(())
            }
            Self::SetRecon { row, col, new, .. } => {
                set_recon_cell(grid, *row, *col, new.clone())
            }
            Self::MassSetRecon { col, changes } => {
                validate_recon_changes(grid, *col, changes)?;
                for change in changes {
                    set_recon_cell(grid, change.row, *col, change.new.clone())?;
                }
                Ok(())
            }
            Self::Batch { operations } => {
                // Re-validate every inner op against the current grid
                // up front (all-or-nothing), then apply in order with
                // a defensive rollback: if an inner apply unexpectedly
                // fails despite pre-validation, revert the
                // applied-so-far in reverse and return the error.
                for op in operations {
                    validate_batch_inner(grid, op)?;
                }
                for (applied, op) in operations.iter().enumerate() {
                    if let Err(e) = op.apply(grid) {
                        for op in operations[..applied].iter().rev() {
                            // Best-effort rollback; the pre-validation
                            // above means inner reverts cannot fail.
                            let _ = op.revert(grid);
                        }
                        return Err(e);
                    }
                }
                Ok(())
            }
            Self::TransposeColumnsIntoRows { params, old_grid } => {
                // Stale-state check: the grid must still be the
                // pre-transpose state this operation captured.
                if *grid != *old_grid {
                    return Err(RefineError::Expression(
                        "grid changed since the transpose operation was built".to_string(),
                    ));
                }
                *grid = crate::grid::transpose_columns_into_rows(grid, params)?;
                Ok(())
            }
            Self::TransposeRowsIntoColumns { params, old_grid } => {
                if *grid != *old_grid {
                    return Err(RefineError::Expression(
                        "grid changed since the transpose operation was built".to_string(),
                    ));
                }
                *grid = crate::grid::transpose_rows_into_columns(grid, params)?;
                Ok(())
            }
            Self::TransposeColumnsIntoRowsCombined { params, old_grid } => {
                if *grid != *old_grid {
                    return Err(RefineError::Expression(
                        "grid changed since the transpose operation was built".to_string(),
                    ));
                }
                *grid = crate::grid::transpose_columns_into_rows_combined(grid, params)?;
                Ok(())
            }
            Self::SplitMultiValuedCells { params, old_grid } => {
                if *grid != *old_grid {
                    return Err(RefineError::Expression(
                        "grid changed since the split operation was built".to_string(),
                    ));
                }
                *grid = crate::grid::split_multi_valued_cells(grid, params)?;
                Ok(())
            }
            Self::BlankDown { column, old_cells } => {
                apply_down_transform(grid, column, old_cells, true)
            }
            Self::FillDown { column, old_cells } => {
                apply_down_transform(grid, column, old_cells, false)
            }
            Self::FlagRows { changes } => write_row_flag_changes(grid, changes, false, false),
            Self::StarRows { changes } => write_row_flag_changes(grid, changes, true, false),
            Self::JoinMultiValuedCells { params, old_grid } => {
                // Stale-state check: the grid must still be the
                // pre-join state this operation captured.
                if *grid != *old_grid {
                    return Err(RefineError::Expression(
                        "grid changed since the join operation was built".to_string(),
                    ));
                }
                *grid = crate::transforms::join_multi_valued_cells(grid, params)?;
                Ok(())
            }
            Self::DataExtend(op) => op.apply(grid),
        }
    }

    /// Reverts the operation on `grid`, restoring the `old` state.
    pub fn revert(&self, grid: &mut Grid) -> Result<(), RefineError> {
        match self {
            Self::SetCell {
                row,
                col,
                old,
                old_recon,
                old_ext_data,
                ..
            } => write_cell(
                grid,
                *row,
                *col,
                old.clone(),
                old_recon.clone(),
                old_ext_data.clone(),
            ),
            Self::MassEdit { col, changes } => {
                validate_mass_edit(grid, *col, changes)?;
                for change in changes {
                    write_cell(
                        grid,
                        change.row,
                        *col,
                        change.old.clone(),
                        change.old_recon.clone(),
                        change.old_ext_data.clone(),
                    )?;
                }
                Ok(())
            }
            Self::RenameColumn { index, old, .. } => {
                grid.column_model_mut().rename(*index, old)
            }
            Self::MassRenameColumn { changes } => {
                // Mirror of apply: re-validate the current names, then
                // rename back to the captured old names atomically.
                let names = grid.column_model().names();
                let mut renames: Vec<(usize, &str)> = Vec::with_capacity(changes.len());
                for change in changes {
                    if change.index >= names.len() {
                        return Err(RefineError::ColumnIndexOutOfBounds {
                            index: change.index,
                            len: names.len(),
                        });
                    }
                    if names[change.index] != change.new_name {
                        return Err(RefineError::Expression(format!(
                            "column {} is named {:?}, expected {:?} (the grid changed since the operation was applied)",
                            change.index, names[change.index], change.new_name
                        )));
                    }
                    renames.push((change.index, change.old_name.as_str()));
                }
                grid.column_model_mut().rename_many(&renames)
            }
            Self::AddColumn {
                index,
                old_key_column_index,
                ..
            } => revert_added_column(grid, *index, *old_key_column_index),
            Self::RemoveColumn {
                index,
                name,
                values,
                old_key_column_index,
            } => revert_removed_column(grid, *index, name, values, *old_key_column_index),
            Self::RemoveColumns {
                removed,
                old_key_column_index,
                ..
            } => revert_removed_columns(grid, removed, *old_key_column_index),
            Self::MoveColumn {
                from,
                to,
                old_key_column_index,
            } => revert_moved_column(grid, *from, *to, *old_key_column_index),
            Self::AppendRows {
                rows,
                prior_row_count,
            } => {
                // Stale-state check: the grid must still show exactly
                // the rows this operation appended, so the truncation
                // cannot remove rows it did not add.
                let expected = *prior_row_count + rows.len();
                if grid.len() != expected {
                    return Err(RefineError::Expression(format!(
                        "grid has {} rows, expected {expected} (the grid changed since the operation was applied)",
                        grid.len()
                    )));
                }
                grid.truncate_rows(*prior_row_count)
            }
            Self::SetRecon { row, col, old, .. } => {
                set_recon_cell(grid, *row, *col, old.clone())
            }
            Self::MassSetRecon { col, changes } => {
                validate_recon_changes(grid, *col, changes)?;
                for change in changes {
                    set_recon_cell(grid, change.row, *col, change.old.clone())?;
                }
                Ok(())
            }
            Self::Batch { operations } => {
                // Re-validate, then revert in REVERSE order (LIFO):
                // inner ops capture prior state, so reverse order
                // restores it exactly even when several ops touch the
                // same cells. After validation the inner reverts
                // (bounds-checked writes) cannot fail.
                for op in operations {
                    validate_batch_inner(grid, op)?;
                }
                for op in operations.iter().rev() {
                    op.revert(grid)?;
                }
                Ok(())
            }
            Self::TransposeColumnsIntoRows { params, old_grid } => {
                // Recompute the expected post-transpose state from the
                // captured prior state (the transform is a pure
                // function) and verify the grid still matches it
                // before restoring the prior state.
                let expected = crate::grid::transpose_columns_into_rows(old_grid, params)?;
                if *grid != expected {
                    return Err(RefineError::Expression(
                        "grid changed since the transpose operation was applied".to_string(),
                    ));
                }
                *grid = old_grid.clone();
                Ok(())
            }
            Self::TransposeRowsIntoColumns { params, old_grid } => {
                let expected = crate::grid::transpose_rows_into_columns(old_grid, params)?;
                if *grid != expected {
                    return Err(RefineError::Expression(
                        "grid changed since the transpose operation was applied".to_string(),
                    ));
                }
                *grid = old_grid.clone();
                Ok(())
            }
            Self::TransposeColumnsIntoRowsCombined { params, old_grid } => {
                let expected =
                    crate::grid::transpose_columns_into_rows_combined(old_grid, params)?;
                if *grid != expected {
                    return Err(RefineError::Expression(
                        "grid changed since the transpose operation was applied".to_string(),
                    ));
                }
                *grid = old_grid.clone();
                Ok(())
            }
            Self::SplitMultiValuedCells { params, old_grid } => {
                let expected = crate::grid::split_multi_valued_cells(old_grid, params)?;
                if *grid != expected {
                    return Err(RefineError::Expression(
                        "grid changed since the split operation was applied".to_string(),
                    ));
                }
                *grid = old_grid.clone();
                Ok(())
            }
            Self::BlankDown { column, old_cells } => {
                revert_down_transform(grid, column, old_cells, true)
            }
            Self::FillDown { column, old_cells } => {
                revert_down_transform(grid, column, old_cells, false)
            }
            Self::FlagRows { changes } => write_row_flag_changes(grid, changes, false, true),
            Self::StarRows { changes } => write_row_flag_changes(grid, changes, true, true),
            Self::JoinMultiValuedCells { params, old_grid } => {
                // Recompute the expected post-join state from the
                // captured prior state (the transform is a pure
                // function) and verify the grid still matches it
                // before restoring the prior state.
                let expected = crate::transforms::join_multi_valued_cells(old_grid, params)?;
                if *grid != expected {
                    return Err(RefineError::Expression(
                        "grid changed since the join operation was applied".to_string(),
                    ));
                }
                *grid = old_grid.clone();
                Ok(())
            }
            Self::DataExtend(op) => op.revert(grid),
        }
    }
}

/// Validates a mass edit's column and row bounds up front so apply and
/// revert are all-or-nothing.
fn validate_mass_edit(grid: &Grid, col: usize, changes: &[CellChange]) -> Result<(), RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    let len = grid.rows().len();
    for change in changes {
        if change.row >= len {
            return Err(RefineError::RowIndexOutOfBounds {
                index: change.row,
                len,
            });
        }
    }
    Ok(())
}

/// Validates a mass recon change's column and row bounds up front so
/// apply and revert are all-or-nothing.
fn validate_recon_changes(
    grid: &Grid,
    col: usize,
    changes: &[ReconChange],
) -> Result<(), RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    let len = grid.rows().len();
    for change in changes {
        if change.row >= len {
            return Err(RefineError::RowIndexOutOfBounds {
                index: change.row,
                len,
            });
        }
    }
    Ok(())
}

/// Bounds-checks one (row, col) cell index against the grid.
fn validate_cell_index(grid: &Grid, row: usize, col: usize) -> Result<(), RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    let len = grid.rows().len();
    if row >= len {
        return Err(RefineError::RowIndexOutOfBounds { index: row, len });
    }
    Ok(())
}

/// Validates one inner operation of an [`Operation::Batch`]: the v1
/// restriction (value/recon edits only — no column-shape, row-count,
/// or nested-batch operations) plus the op's own index bounds against
/// the given grid. `pub(crate)` so the history.json parser in
/// `crate::importer` applies the same restriction at parse time.
pub(crate) fn validate_batch_inner(grid: &Grid, op: &Operation) -> Result<(), RefineError> {
    match op {
        Operation::SetCell { row, col, .. } => validate_cell_index(grid, *row, *col),
        Operation::MassEdit { col, changes } => validate_mass_edit(grid, *col, changes),
        Operation::SetRecon { row, col, .. } => validate_cell_index(grid, *row, *col),
        Operation::MassSetRecon { col, changes } => validate_recon_changes(grid, *col, changes),
        other => Err(RefineError::Expression(format!(
            "batch inner operations must be value/recon edits, got {other:?}"
        ))),
    }
}

/// Applies a blank-down/fill-down operation: resolves the column
/// name, stale-checks the column's cells against the captured prior
/// cells, re-runs the transform (a pure function of the grid) and
/// installs the result column's whole cells.
fn apply_down_transform(
    grid: &mut Grid,
    column: &str,
    old_cells: &[Cell],
    blank: bool,
) -> Result<(), RefineError> {
    let idx = grid.column_model().index_of(column)?;
    validate_column_cells(grid, idx, old_cells)?;
    let transformed = if blank {
        crate::transforms::blank_down(grid, idx)?
    } else {
        crate::transforms::fill_down(grid, idx)?
    };
    install_column_cells(grid, idx, &transformed)
}

/// Stale check for the down transforms: the grid must still have the
/// captured row count and the column must still hold the captured
/// prior cells, so a failed apply leaves the grid untouched
/// (History::execute's contract). Key-column and mode changes are not
/// detected — the same limitation class as MassEdit's bounds-only
/// validation.
fn validate_column_cells(grid: &Grid, col: usize, old_cells: &[Cell]) -> Result<(), RefineError> {
    if grid.len() != old_cells.len() {
        return Err(RefineError::Expression(format!(
            "grid has {} rows, expected {} (the grid changed since the operation was built)",
            grid.len(),
            old_cells.len()
        )));
    }
    for (r, old) in old_cells.iter().enumerate() {
        let cell = grid.rows()[r].get(col).expect("row width invariant");
        if cell != old {
            return Err(RefineError::Expression(format!(
                "row {r} of the column changed since the operation was built"
            )));
        }
    }
    Ok(())
}

/// Installs the target column's whole cells from `source` (a grid the
/// transforms returned) into `grid` — whole-cell writes, so recon and
/// extension data travel with the value exactly as master's
/// `CellChange` installs the previous `Cell` object.
fn install_column_cells(grid: &mut Grid, col: usize, source: &Grid) -> Result<(), RefineError> {
    for (r, row) in source.rows().iter().enumerate() {
        let new_cell = row.get(col).expect("row width invariant").clone();
        *grid.row_mut(r)?.get_mut(col).expect("row width invariant") = new_cell;
    }
    Ok(())
}

/// Reverts a blank-down/fill-down operation. Mirrors the transpose
/// reverts: the transforms are idempotent pure functions, so the
/// post-apply column is a fixed point — recompute the transform on
/// the current grid and verify the column is unchanged before
/// restoring the captured prior cells (a second revert, or a grid
/// edited since apply, fails loudly instead of clobbering).
fn revert_down_transform(
    grid: &mut Grid,
    column: &str,
    old_cells: &[Cell],
    blank: bool,
) -> Result<(), RefineError> {
    let idx = grid.column_model().index_of(column)?;
    if grid.len() != old_cells.len() {
        return Err(RefineError::Expression(format!(
            "grid has {} rows, expected {} (the grid changed since the operation was applied)",
            grid.len(),
            old_cells.len()
        )));
    }
    let expected = if blank {
        crate::transforms::blank_down(grid, idx)?
    } else {
        crate::transforms::fill_down(grid, idx)?
    };
    for (r, row) in expected.rows().iter().enumerate() {
        let current = grid.rows()[r].get(idx).expect("row width invariant");
        if current != row.get(idx).expect("row width invariant") {
            return Err(RefineError::Expression(format!(
                "row {r} of the column changed since the operation was applied"
            )));
        }
    }
    for (r, old) in old_cells.iter().enumerate() {
        *grid.row_mut(r)?.get_mut(idx).expect("row width invariant") = old.clone();
    }
    Ok(())
}

/// Validates and writes per-row flag changes (flagged or starred).
/// Bounds plus a stale check — the row's current flag must equal the
/// value being replaced (`old` on apply, `new` on revert), mirroring
/// MassRenameColumn's name checks — then each row's flag is set, so a
/// failure leaves the grid untouched.
fn write_row_flag_changes(
    grid: &mut Grid,
    changes: &[RowFlagChange],
    star: bool,
    revert: bool,
) -> Result<(), RefineError> {
    let len = grid.len();
    for change in changes {
        if change.row >= len {
            return Err(RefineError::RowIndexOutOfBounds {
                index: change.row,
                len,
            });
        }
        let row = &grid.rows()[change.row];
        let current = if star { row.starred() } else { row.flagged() };
        let expected = if revert { change.new } else { change.old };
        if current != expected {
            return Err(RefineError::Expression(format!(
                "row {} flag changed since the operation was {} (the grid changed)",
                change.row,
                if revert { "applied" } else { "built" }
            )));
        }
    }
    for change in changes {
        let row = grid.row_mut(change.row)?;
        let value = if revert { change.old } else { change.new };
        if star {
            row.set_starred(value);
        } else {
            row.set_flagged(value);
        }
    }
    Ok(())
}

/// Writes one cell's value and recon data, bounds-checked. `recon` is
/// the recon state to store alongside the value: `None` clears it
/// (value edits discard judgments), `Some` restores prior state on
/// revert.
fn write_cell(
    grid: &mut Grid,
    row: usize,
    col: usize,
    value: CellValue,
    recon: Option<Recon>,
    ext_data: Option<CellExtData>,
) -> Result<(), RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    let row_ref = grid.row_mut(row)?;
    let cell = row_ref
        .get_mut(col)
        .ok_or(RefineError::ColumnIndexOutOfBounds { index: col, len: width })?;
    cell.set_value(value);
    cell.set_recon(recon);
    cell.set_ext_data(ext_data);
    Ok(())
}

/// Writes one cell's recon data, bounds-checked like [`write_cell`].
fn set_recon_cell(
    grid: &mut Grid,
    row: usize,
    col: usize,
    recon: Option<Recon>,
) -> Result<(), RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    let row_ref = grid.row_mut(row)?;
    let cell = row_ref
        .get_mut(col)
        .ok_or(RefineError::ColumnIndexOutOfBounds { index: col, len: width })?;
    cell.set_recon(recon);
    Ok(())
}

/// Reverts an [`Operation::AddColumn`]: removes the column at `index`
/// and restores the prior key column index. Everything — including
/// the key-index restore, which happens after the removal — is
/// validated before the first mutation, so a failure leaves the grid
/// untouched.
fn revert_added_column(grid: &mut Grid, index: usize, old_key: usize) -> Result<(), RefineError> {
    let width = grid.column_model().len();
    if index >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index, len: width });
    }
    if width == 1 {
        return Err(RefineError::CannotRemoveLastColumn);
    }
    // After the removal the model has width - 1 columns, so the
    // restored key index must be below that.
    if old_key >= width - 1 {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: old_key,
            len: width - 1,
        });
    }
    grid.remove_column(index)?;
    grid.column_model_mut().set_key_column_index(old_key)
}

/// Reverts an [`Operation::RemoveColumn`]: re-inserts the column at
/// `index` with its prior name and per-row values, then restores the
/// prior key column index. Validated up front so a failure leaves the
/// grid untouched.
fn revert_removed_column(
    grid: &mut Grid,
    index: usize,
    name: &str,
    values: &[CellValue],
    old_key: usize,
) -> Result<(), RefineError> {
    let width = grid.column_model().len();
    if index > width {
        return Err(RefineError::ColumnIndexOutOfBounds { index, len: width });
    }
    if values.len() != grid.len() {
        return Err(RefineError::RowIndexOutOfBounds {
            index: values.len(),
            len: grid.len(),
        });
    }
    if grid.column_model().names().iter().any(|n| n == name) {
        return Err(RefineError::DuplicateColumnName(name.to_string()));
    }
    // After the insert the model has width + 1 columns.
    if old_key > width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: old_key,
            len: width + 1,
        });
    }
    grid.insert_column(index, name, values.to_vec())?;
    grid.column_model_mut().set_key_column_index(old_key)
}

/// Reverts an [`Operation::RemoveColumns`]: re-inserts every removed
/// column at its original index in ASCENDING order — each insert
/// shifts the columns at and after it one position right, so
/// ascending original indices stay valid as the width grows back —
/// then restores the prior key column index. Whole cells are
/// re-inserted via [`Grid::insert_column_cells`], so recon and
/// extension data survive undo (unlike the single `RemoveColumn`
/// revert). Every condition is validated up front so a failure
/// leaves the grid untouched.
fn revert_removed_columns(
    grid: &mut Grid,
    removed: &[RemovedColumn],
    old_key: usize,
) -> Result<(), RefineError> {
    if removed.is_empty() {
        return Err(RefineError::Expression(
            "remove_columns revert requires at least one removed column".to_string(),
        ));
    }
    let width = grid.column_model().len();
    let final_width = width + removed.len();
    for (i, col) in removed.iter().enumerate() {
        // One captured cell per row (the row count cannot have
        // changed between apply and revert in a linear history; a
        // crafted entry or an interleaved row op fails loudly here).
        if col.cells.len() != grid.len() {
            return Err(RefineError::RowIndexOutOfBounds {
                index: col.cells.len(),
                len: grid.len(),
            });
        }
        // Strictly ascending, deduplicated original indices and
        // pairwise-distinct names — the constructor's and the
        // parser's invariants, re-checked defensively against
        // crafted entries.
        if i > 0 && removed[i - 1].index >= col.index {
            return Err(RefineError::Expression(format!(
                "removed columns must be in strictly ascending index order (entry {i})"
            )));
        }
        if removed[..i].iter().any(|c| c.name == col.name) {
            return Err(RefineError::DuplicateColumnName(col.name.clone()));
        }
        // Each name must be free in the current model (a later
        // operation could have reused it; in a linear history the
        // rewind has already undone that operation by now).
        if grid.column_model().names().iter().any(|n| n == &col.name) {
            return Err(RefineError::DuplicateColumnName(col.name.clone()));
        }
        // Inserting in ascending order, the width before inserting
        // entry i is width + i; the original index satisfies
        // col.index <= width + i because the removed indices are
        // distinct and below the original width (final_width).
        if col.index > width + i {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: col.index,
                len: width + i,
            });
        }
    }
    if old_key >= final_width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: old_key,
            len: final_width,
        });
    }
    // Cannot fail now: every condition was validated above.
    for col in removed {
        grid.insert_column_cells(col.index, &col.name, col.cells.clone())?;
    }
    grid.column_model_mut().set_key_column_index(old_key)
}

/// Reverts an [`Operation::MoveColumn`]: moves the column from `to`
/// back to `from` and restores the prior key column index. Validated
/// up front so a failure leaves the grid untouched.
fn revert_moved_column(
    grid: &mut Grid,
    from: usize,
    to: usize,
    old_key: usize,
) -> Result<(), RefineError> {
    let width = grid.column_model().len();
    if to >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: to, len: width });
    }
    if from >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: from, len: width });
    }
    if old_key >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: old_key,
            len: width,
        });
    }
    grid.move_column(to, from)?;
    grid.column_model_mut().set_key_column_index(old_key)
}

/// The undo/redo history of a project.
///
/// `past` holds the applied operations in order; `future` holds the
/// undone operations as a stack (the most recently undone operation is
/// on top, so it is redone first).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    past: Vec<Operation>,
    future: Vec<Operation>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies `op` to `grid`, records it in the past, and clears the
    /// redo branch. If applying fails, the grid and the history are
    /// left unchanged and the error is returned.
    pub fn execute(&mut self, op: Operation, grid: &mut Grid) -> Result<(), RefineError> {
        op.apply(grid)?;
        self.past.push(op);
        self.future.clear();
        Ok(())
    }

    /// Undoes the most recent operation. Returns `false` when there is
    /// nothing to undo, or when reverting fails (in which case the
    /// operation stays in the past and the grid is left as-is).
    pub fn undo(&mut self, grid: &mut Grid) -> bool {
        let Some(op) = self.past.pop() else {
            return false;
        };
        match op.revert(grid) {
            Ok(()) => {
                self.future.push(op);
                true
            }
            Err(_) => {
                self.past.push(op);
                false
            }
        }
    }

    /// Redoes the most recently undone operation. Returns `false` when
    /// there is nothing to redo, or when re-applying fails (in which
    /// case the operation stays in the future branch).
    pub fn redo(&mut self, grid: &mut Grid) -> bool {
        let Some(op) = self.future.pop() else {
            return false;
        };
        match op.apply(grid) {
            Ok(()) => {
                self.past.push(op);
                true
            }
            Err(_) => {
                self.future.push(op);
                false
            }
        }
    }

    pub fn clear(&mut self) {
        self.past.clear();
        self.future.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// The number of applied operations (the length of the undo
    /// branch).
    pub fn len(&self) -> usize {
        self.past.len()
    }

    pub fn is_empty(&self) -> bool {
        self.past.is_empty()
    }

    /// The applied operations, oldest first.
    pub fn past(&self) -> &[Operation] {
        &self.past
    }

    /// The undone operations, most recently undone first.
    pub fn future(&self) -> &[Operation] {
        &self.future
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::grel::OnError;
    use crate::row::Row;

    fn sample_grid() -> Grid {
        let cm = ColumnModel::new(vec!["name".to_string(), "age".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("Alice"), CellValue::number(30.0)]),
            Row::from_values(vec![CellValue::string("Bob"), CellValue::number(25.0)]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    fn set_cell_op(row: usize, col: usize, old: CellValue, new: CellValue) -> Operation {
        Operation::SetCell {
            row,
            col,
            old,
            new,
            old_recon: None,
            old_ext_data: None,
        }
    }

    #[test]
    fn set_cell_apply_and_revert_round_trip() {
        let mut g = sample_grid();
        let original = g.clone();
        let op = set_cell_op(0, 1, CellValue::number(30.0), CellValue::number(31.0));

        op.apply(&mut g).unwrap();
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(31.0)
        );
        assert_ne!(g, original);

        op.revert(&mut g).unwrap();
        assert_eq!(g, original);
    }

    #[test]
    fn clear_discards_both_history_branches_without_changing_the_grid() {
        let mut grid = sample_grid();
        let expected = grid.clone();
        let mut history = History::new();
        history
            .execute(
                set_cell_op(0, 0, CellValue::string("Alice"), CellValue::string("Alicia")),
                &mut grid,
            )
            .unwrap();
        assert!(history.undo(&mut grid));
        assert!(history.can_redo());
        history.clear();
        assert!(history.is_empty());
        assert!(!history.can_undo());
        assert!(!history.can_redo());
        assert_eq!(grid, expected);
    }

    #[test]
    fn execute_undo_redo_round_trip_restores_exact_grid_state() {
        let mut g = sample_grid();
        let original = g.clone();
        let mut h = History::new();

        h.execute(set_cell_op(0, 0, CellValue::string("Alice"), CellValue::string("Alicia")), &mut g)
            .unwrap();
        h.execute(set_cell_op(1, 1, CellValue::number(25.0), CellValue::number(26.0)), &mut g)
            .unwrap();
        h.execute(
            Operation::RenameColumn {
                index: 1,
                old: "age".to_string(),
                new: "years".to_string(),
            },
            &mut g,
        )
        .unwrap();
        let edited = g.clone();
        assert_ne!(edited, original);
        assert_eq!(h.len(), 3);

        // Undo everything: exact original state, in reverse order.
        assert!(h.undo(&mut g));
        assert!(h.undo(&mut g));
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(!h.can_undo());
        assert!(h.can_redo());
        assert!(!h.undo(&mut g)); // nothing left to undo

        // Redo everything: exact edited state, in original order.
        assert!(h.redo(&mut g));
        assert!(h.redo(&mut g));
        assert!(h.redo(&mut g));
        assert_eq!(g, edited);
        assert!(!h.can_redo());
        assert!(!h.redo(&mut g)); // nothing left to redo
    }

    #[test]
    fn new_operation_after_undo_clears_the_redo_branch() {
        let mut g = sample_grid();
        let mut h = History::new();
        h.execute(set_cell_op(0, 0, CellValue::string("Alice"), CellValue::string("Alicia")), &mut g)
            .unwrap();
        h.execute(set_cell_op(1, 1, CellValue::number(25.0), CellValue::number(26.0)), &mut g)
            .unwrap();

        assert!(h.undo(&mut g));
        assert!(h.can_redo());

        h.execute(set_cell_op(0, 1, CellValue::number(30.0), CellValue::number(99.0)), &mut g)
            .unwrap();
        assert!(!h.can_redo());
        assert!(h.future().is_empty());
        assert_eq!(h.len(), 2);
        // The redo branch is gone for good.
        assert!(!h.redo(&mut g));
    }

    #[test]
    fn undo_at_start_and_redo_at_end_return_false() {
        let mut g = sample_grid();
        let mut h = History::new();
        assert!(!h.can_undo());
        assert!(!h.can_redo());
        assert!(!h.undo(&mut g));
        assert!(!h.redo(&mut g));

        h.execute(set_cell_op(0, 0, CellValue::string("Alice"), CellValue::string("Zed")), &mut g)
            .unwrap();
        assert!(!h.can_redo());
        assert!(!h.redo(&mut g));
    }

    #[test]
    fn reverting_rename_column_restores_the_name() {
        let mut g = sample_grid();
        let op = Operation::RenameColumn {
            index: 0,
            old: "name".to_string(),
            new: "full_name".to_string(),
        };
        op.apply(&mut g).unwrap();
        assert_eq!(g.column_model().name(0).unwrap(), "full_name");
        op.revert(&mut g).unwrap();
        assert_eq!(g.column_model().name(0).unwrap(), "name");
    }

    #[test]
    fn rename_column_respects_uniqueness_on_apply_and_revert() {
        let mut g = sample_grid();
        // Renaming "name" to the existing "age" is rejected.
        let op = Operation::RenameColumn {
            index: 0,
            old: "name".to_string(),
            new: "age".to_string(),
        };
        assert_eq!(
            op.apply(&mut g).unwrap_err(),
            RefineError::DuplicateColumnName("age".to_string())
        );
        assert_eq!(g.column_model().name(0).unwrap(), "name");
    }

    #[test]
    fn failed_execute_leaves_grid_and_history_unchanged() {
        let mut g = sample_grid();
        let original = g.clone();
        let mut h = History::new();
        h.execute(set_cell_op(0, 0, CellValue::string("Alice"), CellValue::string("Alicia")), &mut g)
            .unwrap();
        let before = g.clone();

        // Row index out of bounds.
        let err = h
            .execute(set_cell_op(99, 0, CellValue::Null, CellValue::string("x")), &mut g)
            .unwrap_err();
        assert!(matches!(
            err,
            RefineError::RowIndexOutOfBounds { index: 99, len: 2 }
        ));
        // Column index out of bounds.
        let err = h
            .execute(set_cell_op(0, 99, CellValue::Null, CellValue::string("x")), &mut g)
            .unwrap_err();
        assert!(matches!(
            err,
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 2 }
        ));

        assert_eq!(g, before);
        assert_ne!(g, original);
        assert_eq!(h.len(), 1);
        assert!(!h.can_redo());
    }

    #[test]
    fn undo_of_set_cell_restores_the_old_value_exactly() {
        let mut g = sample_grid();
        let mut h = History::new();
        // Null -> value -> undo restores null (not empty string).
        h.execute(set_cell_op(0, 1, CellValue::number(30.0), CellValue::Null), &mut g)
            .unwrap();
        assert!(g.row(0).unwrap().get(1).unwrap().is_blank());
        assert!(h.undo(&mut g));
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(30.0)
        );
    }

    #[test]
    fn history_accessors_expose_both_branches() {
        let mut g = sample_grid();
        let mut h = History::new();
        let op_a = set_cell_op(0, 0, CellValue::string("Alice"), CellValue::string("A"));
        let op_b = set_cell_op(1, 1, CellValue::number(25.0), CellValue::number(26.0));
        h.execute(op_a.clone(), &mut g).unwrap();
        h.execute(op_b.clone(), &mut g).unwrap();
        assert_eq!(h.past(), &[op_a.clone(), op_b.clone()]);
        assert!(h.future().is_empty());
        assert!(!h.is_empty());

        h.undo(&mut g);
        assert_eq!(h.past(), &[op_a]);
        assert_eq!(h.future(), &[op_b]);
    }

    // ----- cluster merge (mass edit) --------------------------------------

    fn names_grid(values: &[&str]) -> Grid {
        let cm = ColumnModel::new(vec!["name".to_string()]).unwrap();
        let rows = values
            .iter()
            .map(|v| Row::from_values(vec![CellValue::string(*v)]))
            .collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    #[test]
    fn merge_cluster_apply_and_revert_round_trip() {
        use crate::cluster::{cluster_column, Keyer};
        let mut g = names_grid(&["Tom Cruise", "Cruise, Tom", "Brad Pitt"]);
        let original = g.clone();
        let clusters = cluster_column(&g, 0, &Keyer::Fingerprint).unwrap();
        let cluster = clusters
            .iter()
            .find(|c| c.key == "cruise tom")
            .expect("cruise cluster");
        let op = Operation::merge_cluster(&g, 0, cluster).unwrap();
        // Only row 1 differs from the representative "Tom Cruise".
        assert_eq!(
            op,
            Operation::MassEdit {
                col: 0,
                changes: vec![CellChange {
                    row: 1,
                    old: CellValue::string("Cruise, Tom"),
                    new: CellValue::string("Tom Cruise"),
                    old_recon: None,
                    old_ext_data: None,
                }],
            }
        );
        op.apply(&mut g).unwrap();
        assert_eq!(
            g.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("Tom Cruise")
        );
        assert_eq!(
            g.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("Brad Pitt")
        );
        op.revert(&mut g).unwrap();
        assert_eq!(g, original);
    }

    #[test]
    fn merge_cluster_execute_undo_redo_restores_exact_state() {
        use crate::cluster::{cluster_column, Keyer};
        let mut g = names_grid(&["Tom Cruise", "Cruise, Tom", "Tom Cruise"]);
        let original = g.clone();
        let clusters = cluster_column(&g, 0, &Keyer::Fingerprint).unwrap();
        let cluster = clusters
            .iter()
            .find(|c| c.key == "cruise tom")
            .expect("cruise cluster");
        let op = Operation::merge_cluster(&g, 0, cluster).unwrap();
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        let merged = g.clone();
        assert_ne!(merged, original);
        assert_eq!(
            g.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("Tom Cruise")
        );
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(g, merged);
    }

    #[test]
    fn merge_cluster_captures_prior_values_with_their_types() {
        use crate::cluster::{cluster_column, Keyer};
        // "1." and Number(1.0) share the fingerprint key "1"; the
        // representative is "1." (earliest row on the count tie), so
        // the Number cell is the one edited — and undo must restore
        // the Number type exactly, not a string.
        let cm = ColumnModel::new(vec!["v".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("1.")]),
            Row::from_values(vec![CellValue::number(1.0)]),
        ];
        let mut g = Grid::with_rows(cm, rows).unwrap();
        let original = g.clone();
        let clusters = cluster_column(&g, 0, &Keyer::Fingerprint).unwrap();
        let cluster = clusters
            .iter()
            .find(|c| c.key == "1")
            .expect("key-1 cluster");
        assert_eq!(cluster.representative, "1.");
        let op = Operation::merge_cluster(&g, 0, cluster).unwrap();
        assert_eq!(
            op,
            Operation::MassEdit {
                col: 0,
                changes: vec![CellChange {
                    row: 1,
                    old: CellValue::number(1.0),
                    new: CellValue::string("1."),
                    old_recon: None,
                    old_ext_data: None,
                }],
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(
            g.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("1.")
        );
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_eq!(
            g.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );
    }

    #[test]
    fn merge_cluster_noop_when_nothing_needs_editing() {
        use crate::cluster::{cluster_column, Keyer};
        let mut g = names_grid(&["Tom Cruise", "Tom Cruise"]);
        let original = g.clone();
        let clusters = cluster_column(&g, 0, &Keyer::Fingerprint).unwrap();
        let cluster = &clusters[0];
        let op = Operation::merge_cluster(&g, 0, cluster).unwrap();
        assert_eq!(
            op,
            Operation::MassEdit {
                col: 0,
                changes: vec![],
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g, original);
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(g, original);
    }

    #[test]
    fn mass_edit_failed_apply_leaves_grid_and_history_unchanged() {
        let mut g = sample_grid();
        let before = g.clone();
        let mut h = History::new();
        // Out-of-range row: rejected before any cell is written.
        let op = Operation::MassEdit {
            col: 0,
            changes: vec![
                CellChange {
                    row: 0,
                    old: CellValue::string("Alice"),
                    new: CellValue::string("Alicia"),
                    old_recon: None,
                    old_ext_data: None,
                },
                CellChange {
                    row: 99,
                    old: CellValue::Null,
                    new: CellValue::string("x"),
                    old_recon: None,
                    old_ext_data: None,
                },
            ],
        };
        let err = h.execute(op, &mut g).unwrap_err();
        assert!(matches!(
            err,
            RefineError::RowIndexOutOfBounds { index: 99, len: 2 }
        ));
        assert_eq!(g, before);
        assert_eq!(h.len(), 0);
        // Out-of-range column.
        let op = Operation::MassEdit {
            col: 99,
            changes: vec![CellChange {
                row: 0,
                old: CellValue::string("Alice"),
                new: CellValue::string("Alicia"),
                old_recon: None,
                old_ext_data: None,
            }],
        };
        let err = h.execute(op, &mut g).unwrap_err();
        assert!(matches!(
            err,
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 2 }
        ));
        assert_eq!(g, before);
        assert_eq!(h.len(), 0);
        // Revert validates too.
        let op = Operation::MassEdit {
            col: 0,
            changes: vec![CellChange {
                row: 99,
                old: CellValue::Null,
                new: CellValue::string("x"),
                old_recon: None,
                old_ext_data: None,
            }],
        };
        assert!(op.revert(&mut g).is_err());
        assert_eq!(g, before);
    }

    // ----- column operations ---------------------------------------------

    /// Every row must have exactly one cell per column.
    fn assert_row_width_invariant(g: &Grid) {
        let width = g.column_model().len();
        for (i, row) in g.rows().iter().enumerate() {
            assert_eq!(row.len(), width, "row {i} width");
        }
    }

    fn three_col_grid() -> Grid {
        let cm = ColumnModel::new(vec![
            "name".to_string(),
            "age".to_string(),
            "city".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("Alice"),
                CellValue::number(30.0),
                CellValue::string("Paris"),
            ]),
            Row::from_values(vec![
                CellValue::string("Bob"),
                CellValue::number(25.0),
                CellValue::string("Rome"),
            ]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    #[test]
    fn add_column_execute_undo_redo_round_trip() {
        let mut g = sample_grid();
        let original = g.clone();
        let op = Operation::add_column(&g, 0, "upper", "value.toUppercase()", &TransformOptions::default())
            .unwrap();
        // Inserted immediately after the source column, values captured.
        assert_eq!(
            op,
            Operation::AddColumn {
                index: 1,
                name: "upper".to_string(),
                values: vec![CellValue::string("ALICE"), CellValue::string("BOB")],
                old_key_column_index: 0,
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.column_model().names(), &["name", "upper", "age"]);
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("ALICE")
        );
        assert_eq!(
            g.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::string("BOB")
        );
        // The shifted column keeps its values.
        assert_eq!(
            g.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::number(30.0)
        );
        assert_row_width_invariant(&g);
        let added = g.clone();

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_row_width_invariant(&g);
        assert!(h.redo(&mut g));
        assert_eq!(g, added);
        assert_row_width_invariant(&g);
    }

    #[test]
    fn add_column_honors_the_on_error_policy() {
        let mut g = sample_grid();
        // substring(10) fails on every name; KeepOriginal stores the
        // source cell's value instead of aborting.
        let options = TransformOptions {
            on_error: OnError::KeepOriginal,
        };
        let op = Operation::add_column(&g, 0, "copy", "value.substring(10)", &options).unwrap();
        assert_eq!(
            op,
            Operation::AddColumn {
                index: 1,
                name: "copy".to_string(),
                values: vec![CellValue::string("Alice"), CellValue::string("Bob")],
                old_key_column_index: 0,
            }
        );
        op.apply(&mut g).unwrap();
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_row_width_invariant(&g);
    }

    #[test]
    fn add_column_rejects_bad_expression_column_and_name() {
        let g = sample_grid();
        let original = g.clone();
        // Failing expression (fail-fast policy).
        assert!(matches!(
            Operation::add_column(&g, 0, "x", "value.substring(10)", &TransformOptions::default())
                .unwrap_err(),
            RefineError::Expression(_)
        ));
        // Bad source column.
        assert!(matches!(
            Operation::add_column(&g, 99, "x", "value", &TransformOptions::default()).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 2 }
        ));
        // Duplicate name.
        assert_eq!(
            Operation::add_column(&g, 0, "age", "value", &TransformOptions::default())
                .unwrap_err(),
            RefineError::DuplicateColumnName("age".to_string())
        );
        assert_eq!(g, original);
    }

    #[test]
    fn add_column_failed_apply_leaves_grid_unchanged() {
        let mut g = sample_grid();
        let op = Operation::add_column(&g, 0, "upper", "value.toUppercase()", &TransformOptions::default())
            .unwrap();
        // A row added after the operation was built makes it stale.
        g.push_row(Row::from_values(vec![
            CellValue::string("Zed"),
            CellValue::number(1.0),
        ]))
        .unwrap();
        let before = g.clone();
        assert!(matches!(
            op.apply(&mut g).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 2, len: 3 }
        ));
        assert_eq!(g, before);

        // Applying twice fails on the duplicate name, atomically.
        let mut g2 = sample_grid();
        op.apply(&mut g2).unwrap();
        let before2 = g2.clone();
        assert_eq!(
            op.apply(&mut g2).unwrap_err(),
            RefineError::DuplicateColumnName("upper".to_string())
        );
        assert_eq!(g2, before2);
        assert_row_width_invariant(&g2);
    }

    #[test]
    fn remove_column_execute_undo_redo_round_trip() {
        let mut g = three_col_grid();
        let original = g.clone();
        let op = Operation::remove_column(&g, 1).unwrap();
        assert_eq!(
            op,
            Operation::RemoveColumn {
                index: 1,
                name: "age".to_string(),
                values: vec![CellValue::number(30.0), CellValue::number(25.0)],
                old_key_column_index: 0,
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.column_model().names(), &["name", "city"]);
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("Paris")
        );
        assert_row_width_invariant(&g);
        let removed = g.clone();

        // Undo restores the column at its prior index with its prior
        // values, types included (Number, not string).
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(30.0)
        );
        assert_row_width_invariant(&g);
        assert!(h.redo(&mut g));
        assert_eq!(g, removed);
        assert_row_width_invariant(&g);
    }

    #[test]
    fn remove_column_revert_restores_the_key_column_index() {
        let mut g = three_col_grid();
        g.column_model_mut().set_key_column_index(2).unwrap(); // key = "city"
        let original = g.clone();

        // Removing the key column itself: the model clamps the key
        // index, and revert must restore the exact prior index.
        let op = Operation::remove_column(&g, 2).unwrap();
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.column_model().names(), &["name", "age"]);
        assert_eq!(g.column_model().key_column_index(), 1);
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_eq!(g.column_model().key_column_index(), 2);
        assert_eq!(
            g.column_model().name(g.column_model().key_column_index()).unwrap(),
            "city"
        );

        // Removing a column before the key shifts it; revert restores.
        let op = Operation::remove_column(&g, 0).unwrap();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.column_model().key_column_index(), 1);
        assert_eq!(
            g.column_model().name(g.column_model().key_column_index()).unwrap(),
            "city"
        );
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
    }

    #[test]
    fn remove_column_rejects_bad_index_and_last_column() {
        let g = three_col_grid();
        assert!(matches!(
            Operation::remove_column(&g, 99).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 3 }
        ));
        let single = Grid::new(ColumnModel::new(vec!["only".to_string()]).unwrap());
        assert_eq!(
            Operation::remove_column(&single, 0).unwrap_err(),
            RefineError::CannotRemoveLastColumn
        );
    }

    #[test]
    fn remove_column_revert_validates_atomically() {
        let mut g = three_col_grid();
        let op = Operation::remove_column(&g, 0).unwrap();
        op.apply(&mut g).unwrap();
        // A column named "name" appeared meanwhile: revert must fail
        // before re-inserting anything.
        g.insert_column(2, "name", vec![CellValue::Null, CellValue::Null])
            .unwrap();
        let before = g.clone();
        assert_eq!(
            op.revert(&mut g).unwrap_err(),
            RefineError::DuplicateColumnName("name".to_string())
        );
        assert_eq!(g, before);
        assert_row_width_invariant(&g);
    }

    #[test]
    fn remove_columns_execute_undo_redo_round_trip() {
        let mut g = three_col_grid();
        let original = g.clone();
        // Unsorted input with the sort/dedup proven: [2, 0] removes
        // the columns originally at indices 0 and 2.
        let op = Operation::remove_columns(&g, &[2, 0]).unwrap();
        assert_eq!(
            op,
            Operation::RemoveColumns {
                cols: vec![0, 2],
                removed: vec![
                    RemovedColumn {
                        index: 0,
                        name: "name".to_string(),
                        cells: vec![
                            Cell::new(CellValue::string("Alice")),
                            Cell::new(CellValue::string("Bob")),
                        ],
                    },
                    RemovedColumn {
                        index: 2,
                        name: "city".to_string(),
                        cells: vec![
                            Cell::new(CellValue::string("Paris")),
                            Cell::new(CellValue::string("Rome")),
                        ],
                    },
                ],
                old_key_column_index: 0,
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.column_model().names(), &["age"]);
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(30.0)
        );
        assert_row_width_invariant(&g);
        let removed = g.clone();

        // Undo re-inserts both columns at their original indices.
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_row_width_invariant(&g);
        assert!(h.redo(&mut g));
        assert_eq!(g, removed);
        assert_row_width_invariant(&g);
    }

    #[test]
    fn remove_columns_undo_preserves_recon_and_ext_data() {
        // Pins the documented decision: unlike the single
        // RemoveColumn (whose revert rebuilds cells from bare
        // values), RemoveColumns captures whole cells, so undo
        // restores recon and extension data exactly.
        let mut g = three_col_grid();
        let recon = Recon {
            judgment: crate::recon::ReconJudgment::Matched,
            matched: Some(crate::recon::ReconCandidate {
                id: "Q42".to_string(),
                name: "Douglas Adams".to_string(),
                types: vec!["Q5".to_string()],
                score: 100.0,
            }),
            candidates: vec![],
            service: "https://example.test/recon".to_string(),
            error: None,
        };
        let mut ext = CellExtData::new();
        ext.insert("P1", CellValue::string("v1"));
        {
            let cell = g.row_mut(0).unwrap().get_mut(1).unwrap();
            cell.set_recon(Some(recon.clone()));
            cell.set_ext_data(Some(ext.clone()));
        }
        let original = g.clone();
        let op = Operation::remove_columns(&g, &[1]).unwrap();
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.column_model().names(), &["name", "city"]);
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        let cell = g.row(0).unwrap().get(1).unwrap();
        assert_eq!(cell.recon(), Some(&recon));
        assert_eq!(
            cell.ext_data().and_then(|e| e.get("P1")),
            Some(&CellValue::string("v1"))
        );
        // Redo removes the column again; undo restores it again.
        assert!(h.redo(&mut g));
        assert_eq!(g.column_model().names(), &["name", "city"]);
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
    }

    #[test]
    fn remove_columns_rejects_bad_input() {
        let g = three_col_grid();
        // Empty list: rejected (unlike the transform helper's no-op,
        // a history entry that removes nothing is pointless).
        assert!(Operation::remove_columns(&g, &[]).is_err());
        // Out-of-range index.
        assert!(matches!(
            Operation::remove_columns(&g, &[99]).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 3 }
        ));
        // Removing every column.
        assert_eq!(
            Operation::remove_columns(&g, &[0, 1, 2]).unwrap_err(),
            RefineError::CannotRemoveLastColumn
        );
        // Duplicates collapse: [1, 1, 2] removes columns 1 and 2.
        let op = Operation::remove_columns(&g, &[1, 1, 2]).unwrap();
        match &op {
            Operation::RemoveColumns { cols, .. } => assert_eq!(cols, &vec![1, 2]),
            other => panic!("unexpected operation: {other:?}"),
        }
    }

    #[test]
    fn remove_columns_revert_restores_the_key_column_index() {
        let mut g = three_col_grid();
        g.column_model_mut().set_key_column_index(2).unwrap(); // key = "city"
        let original = g.clone();

        // Removing the key column itself among others: the model
        // clamps/follows during apply, revert restores the exact
        // prior index.
        let op = Operation::remove_columns(&g, &[0, 2]).unwrap();
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.column_model().names(), &["age"]);
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_eq!(g.column_model().key_column_index(), 2);
        assert_eq!(
            g.column_model().name(g.column_model().key_column_index()).unwrap(),
            "city"
        );

        // Removing a column before the key shifts it; revert restores.
        let op = Operation::remove_columns(&g, &[0]).unwrap();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.column_model().key_column_index(), 1);
        assert_eq!(
            g.column_model().name(g.column_model().key_column_index()).unwrap(),
            "city"
        );
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_eq!(g.column_model().key_column_index(), 2);
    }

    #[test]
    fn remove_columns_apply_stale_check_fails_loudly() {
        let mut g = three_col_grid();
        let op = Operation::remove_columns(&g, &[1]).unwrap();
        // The grid changed since the op was built: the column at the
        // captured index was renamed. Apply must fail before
        // removing anything.
        g.column_model_mut().rename(1, "years").unwrap();
        let before = g.clone();
        assert!(op.apply(&mut g).is_err());
        assert_eq!(g, before);
        assert_row_width_invariant(&g);

        // The captured index fell out of bounds entirely.
        let mut g = three_col_grid();
        let op = Operation::remove_columns(&g, &[2]).unwrap();
        g.remove_column(0).unwrap();
        let before = g.clone();
        assert!(op.apply(&mut g).is_err());
        assert_eq!(g, before);
        assert_row_width_invariant(&g);
    }

    #[test]
    fn remove_columns_revert_validates_atomically() {
        let mut g = three_col_grid();
        let op = Operation::remove_columns(&g, &[0]).unwrap();
        op.apply(&mut g).unwrap();
        // A column named "name" appeared meanwhile: revert must fail
        // before re-inserting anything.
        g.insert_column(2, "name", vec![CellValue::Null, CellValue::Null])
            .unwrap();
        let before = g.clone();
        assert_eq!(
            op.revert(&mut g).unwrap_err(),
            RefineError::DuplicateColumnName("name".to_string())
        );
        assert_eq!(g, before);
        assert_row_width_invariant(&g);

        // Crafted entries violating the constructor's invariants are
        // rejected loudly, before any mutation.
        let mut g = three_col_grid();
        g.remove_column(0).unwrap(); // post-apply state: ["age", "city"]
        let crafted = |removed: Vec<RemovedColumn>| Operation::RemoveColumns {
            cols: removed.iter().map(|c| c.index).collect(),
            removed,
            old_key_column_index: 0,
        };
        let cells = || vec![Cell::new(CellValue::Null), Cell::new(CellValue::Null)];
        // Non-ascending original indices.
        let bad_order = crafted(vec![
            RemovedColumn { index: 1, name: "b".to_string(), cells: cells() },
            RemovedColumn { index: 0, name: "a".to_string(), cells: cells() },
        ]);
        let before = g.clone();
        assert!(bad_order.revert(&mut g).is_err());
        assert_eq!(g, before);
        // Wrong captured row count.
        let bad_rows = crafted(vec![RemovedColumn {
            index: 0,
            name: "a".to_string(),
            cells: vec![Cell::new(CellValue::Null)],
        }]);
        assert!(matches!(
            bad_rows.revert(&mut g).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 1, len: 2 }
        ));
        assert_eq!(g, before);
        // Duplicate names within the captured set.
        let bad_names = crafted(vec![
            RemovedColumn { index: 0, name: "a".to_string(), cells: cells() },
            RemovedColumn { index: 1, name: "a".to_string(), cells: cells() },
        ]);
        assert_eq!(
            bad_names.revert(&mut g).unwrap_err(),
            RefineError::DuplicateColumnName("a".to_string())
        );
        assert_eq!(g, before);
        assert_row_width_invariant(&g);
    }

    #[test]
    fn move_column_execute_undo_redo_round_trip() {
        let mut g = three_col_grid();
        g.column_model_mut().set_key_column_index(1).unwrap(); // key = "age"
        let original = g.clone();
        let op = Operation::move_column(&g, 0, 2).unwrap();
        assert_eq!(
            op,
            Operation::MoveColumn {
                from: 0,
                to: 2,
                old_key_column_index: 1,
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.column_model().names(), &["age", "city", "name"]);
        // The key index is remapped to keep pointing at "age".
        assert_eq!(g.column_model().key_column_index(), 0);
        assert_eq!(
            g.column_model().name(g.column_model().key_column_index()).unwrap(),
            "age"
        );
        // The cells moved with the column.
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(30.0)
        );
        assert_eq!(
            g.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_row_width_invariant(&g);
        let moved = g.clone();

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_eq!(g.column_model().key_column_index(), 1);
        assert!(h.redo(&mut g));
        assert_eq!(g, moved);
        assert_row_width_invariant(&g);
    }

    #[test]
    fn move_column_rejects_bad_indices() {
        let g = three_col_grid();
        assert!(matches!(
            Operation::move_column(&g, 99, 0).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 3 }
        ));
        assert!(matches!(
            Operation::move_column(&g, 0, 99).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 3 }
        ));
    }

    #[test]
    fn column_operations_compose_through_history() {
        let mut g = three_col_grid();
        let original = g.clone();
        let mut h = History::new();

        let add = Operation::add_column(&g, 0, "upper", "value.toUppercase()", &TransformOptions::default())
            .unwrap();
        h.execute(add, &mut g).unwrap();
        let mv = Operation::move_column(&g, 1, 3).unwrap();
        h.execute(mv, &mut g).unwrap();
        let rm = Operation::remove_column(&g, 0).unwrap();
        h.execute(rm, &mut g).unwrap();
        assert_eq!(g.column_model().names(), &["age", "city", "upper"]);
        assert_eq!(
            g.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("ALICE")
        );
        assert_row_width_invariant(&g);
        let edited = g.clone();

        assert!(h.undo(&mut g));
        assert!(h.undo(&mut g));
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_row_width_invariant(&g);

        assert!(h.redo(&mut g));
        assert!(h.redo(&mut g));
        assert!(h.redo(&mut g));
        assert_eq!(g, edited);
        assert_row_width_invariant(&g);
    }

    // ----- judgment operations (recon) ------------------------------------

    fn matched_recon() -> Recon {
        Recon {
            judgment: crate::recon::ReconJudgment::Matched,
            matched: Some(crate::recon::ReconCandidate {
                id: "Q42".to_string(),
                name: "Douglas Adams".to_string(),
                types: vec!["Q5".to_string()],
                score: 100.0,
            }),
            service: "https://wikidata.reconci.link/en/api".to_string(),
            ..Recon::default()
        }
    }

    #[test]
    fn set_recon_execute_undo_redo_round_trip() {
        let mut g = sample_grid();
        let original = g.clone();
        let op = Operation::set_recon(&g, 0, 0, Some(matched_recon())).unwrap();
        // The prior state (no recon) is captured.
        assert_eq!(
            op,
            Operation::SetRecon {
                row: 0,
                col: 0,
                old: None,
                new: Some(matched_recon()),
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.row(0).unwrap().get(0).unwrap().recon(), Some(&matched_recon()));
        // The value is untouched.
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        let judged = g.clone();

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_eq!(g.row(0).unwrap().get(0).unwrap().recon(), None);
        assert!(h.redo(&mut g));
        assert_eq!(g, judged);
    }

    #[test]
    fn set_recon_captures_and_restores_prior_state() {
        let mut g = sample_grid();
        // A cell that already carries recon data.
        g.row_mut(1)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(Recon::new("https://example.com/recon")));
        let prior = g.row(1).unwrap().get(0).unwrap().recon().cloned();

        let op = Operation::set_recon(&g, 1, 0, Some(matched_recon())).unwrap();
        assert_eq!(
            op,
            Operation::SetRecon {
                row: 1,
                col: 0,
                old: prior.clone(),
                new: Some(matched_recon()),
            }
        );
        op.apply(&mut g).unwrap();
        assert_eq!(g.row(1).unwrap().get(0).unwrap().recon(), Some(&matched_recon()));
        op.revert(&mut g).unwrap();
        assert_eq!(g.row(1).unwrap().get(0).unwrap().recon(), prior.as_ref());
    }

    #[test]
    fn set_recon_discard_round_trip() {
        let mut g = sample_grid();
        g.row_mut(0)
            .unwrap()
            .get_mut(1)
            .unwrap()
            .set_recon(Some(matched_recon()));
        let original = g.clone();

        // Discarding (new = None) is undoable like any judgment.
        let op = Operation::set_recon(&g, 0, 1, None).unwrap();
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.row(0).unwrap().get(1).unwrap().recon(), None);
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(g.row(0).unwrap().get(1).unwrap().recon(), None);
    }

    #[test]
    fn set_recon_rejects_bad_indices() {
        let g = sample_grid();
        let original = g.clone();
        assert!(matches!(
            Operation::set_recon(&g, 99, 0, None).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 99, len: 2 }
        ));
        assert!(matches!(
            Operation::set_recon(&g, 0, 99, None).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 2 }
        ));
        assert_eq!(g, original);

        // Apply/revert validate too.
        let mut g2 = sample_grid();
        let op = Operation::SetRecon {
            row: 99,
            col: 0,
            old: None,
            new: Some(matched_recon()),
        };
        assert!(op.apply(&mut g2).is_err());
        assert!(op.revert(&mut g2).is_err());
        assert_eq!(g2, original);
    }

    // ----- clear-recon-on-value-edit ---------------------------------------

    /// An unjudged recon state with candidates (freshly reconciled).
    fn candidate_recon() -> Recon {
        Recon {
            judgment: crate::recon::ReconJudgment::None,
            candidates: vec![crate::recon::ReconCandidate {
                id: "Q42".to_string(),
                name: "Douglas Adams".to_string(),
                types: vec!["Q5".to_string()],
                score: 87.5,
            }],
            service: "https://wikidata.reconci.link/en/api".to_string(),
            ..Recon::default()
        }
    }

    #[test]
    fn set_cell_clears_recon_on_apply_and_restores_it_on_revert() {
        let mut g = sample_grid();
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(candidate_recon()));
        let original = g.clone();

        // The constructor captures the prior value AND recon data.
        let op = Operation::set_cell(&g, 0, 0, CellValue::string("Alicia")).unwrap();
        assert_eq!(
            op,
            Operation::SetCell {
                row: 0,
                col: 0,
                old: CellValue::string("Alice"),
                new: CellValue::string("Alicia"),
                old_recon: Some(candidate_recon()),
                old_ext_data: None,
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        // Value changed and recon cleared.
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alicia")
        );
        assert_eq!(g.row(0).unwrap().get(0).unwrap().recon(), None);
        let edited = g.clone();

        // Undo restores both the value and the recon data exactly.
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().recon(),
            Some(&candidate_recon())
        );
        assert!(h.redo(&mut g));
        assert_eq!(g, edited);
        assert_eq!(g.row(0).unwrap().get(0).unwrap().recon(), None);
    }

    #[test]
    fn mass_edit_clears_recon_and_undo_restores_value_and_recon() {
        let mut g = sample_grid();
        g.row_mut(0)
            .unwrap()
            .get_mut(1)
            .unwrap()
            .set_recon(Some(matched_recon()));
        g.row_mut(1)
            .unwrap()
            .get_mut(1)
            .unwrap()
            .set_recon(Some(candidate_recon()));
        let original = g.clone();

        let op = Operation::mass_edit(
            &g,
            1,
            vec![
                (0, CellValue::number(31.0)),
                (1, CellValue::number(26.0)),
            ],
        )
        .unwrap();
        assert_eq!(
            op,
            Operation::MassEdit {
                col: 1,
                changes: vec![
                    CellChange {
                        row: 0,
                        old: CellValue::number(30.0),
                        new: CellValue::number(31.0),
                        old_recon: Some(matched_recon()),
                        old_ext_data: None,
                    },
                    CellChange {
                        row: 1,
                        old: CellValue::number(25.0),
                        new: CellValue::number(26.0),
                        old_recon: Some(candidate_recon()),
                        old_ext_data: None,
                    },
                ],
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.row(0).unwrap().get(1).unwrap().recon(), None);
        assert_eq!(g.row(1).unwrap().get(1).unwrap().recon(), None);
        let edited = g.clone();

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().recon(),
            Some(&matched_recon())
        );
        assert_eq!(
            g.row(1).unwrap().get(1).unwrap().recon(),
            Some(&candidate_recon())
        );
        assert!(h.redo(&mut g));
        assert_eq!(g, edited);
    }

    #[test]
    fn value_edits_clear_ext_data_and_undo_restores_it() {
        use crate::data_extend::CellExtData;

        fn ext() -> CellExtData {
            let mut ext = CellExtData::new();
            ext.insert("P569", CellValue::string("1952-03-11"));
            ext
        }

        // SetCell: the constructor captures the prior extension data,
        // apply clears it, undo restores value + recon + ext data.
        let mut g = sample_grid();
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_ext_data(Some(ext()));
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(matched_recon()));
        let original = g.clone();

        let op = Operation::set_cell(&g, 0, 0, CellValue::string("Alicia")).unwrap();
        assert_eq!(
            op,
            Operation::SetCell {
                row: 0,
                col: 0,
                old: CellValue::string("Alice"),
                new: CellValue::string("Alicia"),
                old_recon: Some(matched_recon()),
                old_ext_data: Some(ext()),
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        let cell = g.row(0).unwrap().get(0).unwrap();
        assert_eq!(cell.value(), &CellValue::string("Alicia"));
        assert_eq!(cell.recon(), None);
        assert_eq!(cell.ext_data(), None);

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(g.row(0).unwrap().get(0).unwrap().ext_data(), None);
    }

    #[test]
    fn mass_edit_clears_ext_data_and_undo_restores_it() {
        use crate::data_extend::CellExtData;

        let mut ext = CellExtData::new();
        ext.insert("P19", CellValue::string("Cambridge"));

        let mut g = sample_grid();
        g.row_mut(1)
            .unwrap()
            .get_mut(1)
            .unwrap()
            .set_ext_data(Some(ext.clone()));
        let original = g.clone();

        let op = Operation::mass_edit(&g, 1, vec![(1, CellValue::number(26.0))]).unwrap();
        assert_eq!(
            op,
            Operation::MassEdit {
                col: 1,
                changes: vec![CellChange {
                    row: 1,
                    old: CellValue::number(25.0),
                    new: CellValue::number(26.0),
                    old_recon: None,
                    old_ext_data: Some(ext.clone()),
                }],
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.row(1).unwrap().get(1).unwrap().ext_data(), None);

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_eq!(
            g.row(1).unwrap().get(1).unwrap().ext_data(),
            Some(&ext)
        );
    }

    #[test]
    fn mass_edit_constructor_skips_unchanged_values() {
        let g = sample_grid();
        let op = Operation::mass_edit(
            &g,
            0,
            vec![
                (0, CellValue::string("Alice")),
                (1, CellValue::string("Bobby")),
            ],
        )
        .unwrap();
        assert_eq!(
            op,
            Operation::MassEdit {
                col: 0,
                changes: vec![CellChange {
                    row: 1,
                    old: CellValue::string("Bob"),
                    new: CellValue::string("Bobby"),
                    old_recon: None,
                    old_ext_data: None,
                }],
            }
        );
    }

    // ----- bulk judgment operations -----------------------------------------

    #[test]
    fn mass_set_recon_execute_undo_redo_round_trip() {
        let mut g = sample_grid();
        let original = g.clone();
        let op = Operation::mass_set_recon(
            &g,
            0,
            vec![
                (0, Some(matched_recon())),
                (1, Some(candidate_recon())),
            ],
        )
        .unwrap();
        assert_eq!(
            op,
            Operation::MassSetRecon {
                col: 0,
                changes: vec![
                    ReconChange {
                        row: 0,
                        old: None,
                        new: Some(matched_recon()),
                    },
                    ReconChange {
                        row: 1,
                        old: None,
                        new: Some(candidate_recon()),
                    },
                ],
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.row(0).unwrap().get(0).unwrap().recon(), Some(&matched_recon()));
        assert_eq!(
            g.row(1).unwrap().get(0).unwrap().recon(),
            Some(&candidate_recon())
        );
        // Values are untouched by judgment operations.
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        let judged = g.clone();

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(g, judged);
    }

    #[test]
    fn mass_set_recon_skips_noops_and_rejects_bad_indices() {
        let mut g = sample_grid();
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(matched_recon()));
        // Row 0 already holds matched_recon: skipped.
        let op = Operation::mass_set_recon(
            &g,
            0,
            vec![(0, Some(matched_recon())), (1, Some(matched_recon()))],
        )
        .unwrap();
        assert_eq!(
            op,
            Operation::MassSetRecon {
                col: 0,
                changes: vec![ReconChange {
                    row: 1,
                    old: None,
                    new: Some(matched_recon()),
                }],
            }
        );
        assert!(matches!(
            Operation::mass_set_recon(&g, 99, vec![]).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 2 }
        ));
        assert!(matches!(
            Operation::mass_set_recon(&g, 0, vec![(99, None)]).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 99, len: 2 }
        ));

        // A failed apply is atomic.
        let before = g.clone();
        let bad = Operation::MassSetRecon {
            col: 0,
            changes: vec![
                ReconChange {
                    row: 0,
                    old: None,
                    new: Some(matched_recon()),
                },
                ReconChange {
                    row: 99,
                    old: None,
                    new: None,
                },
            ],
        };
        assert!(bad.apply(&mut g).is_err());
        assert_eq!(g, before);
    }

    #[test]
    fn match_to_best_candidate_matches_cells_with_candidates() {
        let mut g = sample_grid();
        // Row 0: reconciled with candidates, unjudged.
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(candidate_recon()));
        // Row 1: no recon data at all.
        let original = g.clone();

        let op = Operation::match_to_best_candidate(&g, 0).unwrap();
        let expected_new = Recon {
            judgment: crate::recon::ReconJudgment::Matched,
            matched: candidate_recon().best_candidate().cloned(),
            ..candidate_recon()
        };
        assert_eq!(
            op,
            Operation::MassSetRecon {
                col: 0,
                changes: vec![ReconChange {
                    row: 0,
                    old: Some(candidate_recon()),
                    new: Some(expected_new.clone()),
                }],
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        let recon = g.row(0).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(recon.judgment, crate::recon::ReconJudgment::Matched);
        assert_eq!(recon.matched.as_ref().unwrap().id, "Q42");
        // The candidate list and service are kept.
        assert_eq!(recon.candidates.len(), 1);
        assert_eq!(recon.service, "https://wikidata.reconci.link/en/api");
        // Row 1 untouched.
        assert_eq!(g.row(1).unwrap().get(0).unwrap().recon(), None);

        // Already matched to the best candidate: no changes.
        let noop = Operation::match_to_best_candidate(&g, 0).unwrap();
        assert_eq!(
            noop,
            Operation::MassSetRecon {
                col: 0,
                changes: vec![],
            }
        );

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
    }

    #[test]
    fn discard_judgments_clears_state_and_keeps_service() {
        let mut g = sample_grid();
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(matched_recon()));
        let original = g.clone();

        let op = Operation::discard_judgments(&g, 0).unwrap();
        let expected_new = Recon {
            service: "https://wikidata.reconci.link/en/api".to_string(),
            ..Recon::default()
        };
        assert_eq!(
            op,
            Operation::MassSetRecon {
                col: 0,
                changes: vec![ReconChange {
                    row: 0,
                    old: Some(matched_recon()),
                    new: Some(expected_new.clone()),
                }],
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        let recon = g.row(0).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(recon.judgment, crate::recon::ReconJudgment::None);
        assert!(recon.candidates.is_empty());
        assert!(recon.matched.is_none());
        assert!(recon.error.is_none());
        assert_eq!(recon.service, "https://wikidata.reconci.link/en/api");

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
    }

    #[test]
    fn copy_recon_copies_between_columns_and_is_undoable() {
        let mut g = sample_grid();
        // Column 0 holds the recon data; column 1 is the target.
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(matched_recon()));
        // Row 1's source cell has no recon: nothing to copy.
        let original = g.clone();

        let op = Operation::copy_recon(&g, 0, 1).unwrap();
        assert_eq!(
            op,
            Operation::MassSetRecon {
                col: 1,
                changes: vec![ReconChange {
                    row: 0,
                    old: None,
                    new: Some(matched_recon()),
                }],
            }
        );
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.row(0).unwrap().get(1).unwrap().recon(), Some(&matched_recon()));
        assert_eq!(g.row(1).unwrap().get(1).unwrap().recon(), None);
        // The source column is untouched.
        assert_eq!(g.row(0).unwrap().get(0).unwrap().recon(), Some(&matched_recon()));

        assert!(h.undo(&mut g));
        assert_eq!(g, original);

        assert!(matches!(
            Operation::copy_recon(&g, 99, 1).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 2 }
        ));
        assert!(matches!(
            Operation::copy_recon(&g, 0, 99).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 2 }
        ));
    }

    #[test]
    fn mass_rename_columns_captures_old_names_and_applies() {
        let g = sample_grid();
        let op = Operation::mass_rename_columns(
            &g,
            &[(0, "n".to_string()), (1, "a".to_string())],
        )
        .unwrap();
        // The constructor captured the prior names.
        match &op {
            Operation::MassRenameColumn { changes } => {
                assert_eq!(changes.len(), 2);
                assert_eq!(changes[0].index, 0);
                assert_eq!(changes[0].old_name, "name");
                assert_eq!(changes[0].new_name, "n");
                assert_eq!(changes[1].index, 1);
                assert_eq!(changes[1].old_name, "age");
                assert_eq!(changes[1].new_name, "a");
            }
            other => panic!("expected MassRenameColumn, got {other:?}"),
        }

        let mut g = g;
        op.apply(&mut g).unwrap();
        assert_eq!(
            g.column_model().names(),
            &["n".to_string(), "a".to_string()]
        );
        // Cell data is untouched by a rename.
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            g.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::number(25.0)
        );
    }

    #[test]
    fn mass_rename_columns_execute_undo_redo_round_trip() {
        let mut g = sample_grid();
        let original = g.clone();
        let mut h = History::new();
        let op = Operation::mass_rename_columns(
            &g,
            &[(0, "n".to_string()), (1, "a".to_string())],
        )
        .unwrap();
        h.execute(op, &mut g).unwrap();
        assert_eq!(
            g.column_model().names(),
            &["n".to_string(), "a".to_string()]
        );
        let applied = g.clone();

        assert!(h.undo(&mut g));
        assert_eq!(g, original);

        assert!(h.redo(&mut g));
        assert_eq!(g, applied);
    }

    #[test]
    fn mass_rename_columns_supports_swaps() {
        let mut g = sample_grid();
        // Swap the two column names: the final name set is unique, so
        // the atomic rename handles the intermediate collision.
        let op = Operation::mass_rename_columns(
            &g,
            &[(0, "age".to_string()), (1, "name".to_string())],
        )
        .unwrap();
        op.apply(&mut g).unwrap();
        assert_eq!(
            g.column_model().names(),
            &["age".to_string(), "name".to_string()]
        );
        op.revert(&mut g).unwrap();
        assert_eq!(
            g.column_model().names(),
            &["name".to_string(), "age".to_string()]
        );
    }

    #[test]
    fn mass_rename_columns_rejects_invalid_input() {
        let g = sample_grid();
        // Empty rename list.
        assert!(matches!(
            Operation::mass_rename_columns(&g, &[]).unwrap_err(),
            RefineError::Expression(_)
        ));
        // Out-of-bounds index.
        assert!(matches!(
            Operation::mass_rename_columns(&g, &[(5, "x".to_string())]).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 2 }
        ));
        // Same column renamed twice.
        assert!(matches!(
            Operation::mass_rename_columns(&g, &[(0, "x".to_string()), (0, "y".to_string())])
                .unwrap_err(),
            RefineError::Expression(_)
        ));
        // Duplicate resulting names.
        assert_eq!(
            Operation::mass_rename_columns(&g, &[(0, "x".to_string()), (1, "x".to_string())])
                .unwrap_err(),
            RefineError::DuplicateColumnName("x".to_string())
        );
        // New name colliding with an unrenamed column.
        assert_eq!(
            Operation::mass_rename_columns(&g, &[(0, "age".to_string())]).unwrap_err(),
            RefineError::DuplicateColumnName("age".to_string())
        );
    }

    #[test]
    fn mass_rename_columns_revalidates_a_stale_grid() {
        let mut g = sample_grid();
        let op = Operation::mass_rename_columns(&g, &[(0, "n".to_string())]).unwrap();
        // The grid changed since the operation was built.
        g.column_model_mut().rename(0, "xyz").unwrap();
        let before = g.clone();
        assert!(matches!(
            op.apply(&mut g).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert_eq!(g, before);

        // Revert re-validates too: apply cleanly, then change the grid.
        let mut g = sample_grid();
        let op = Operation::mass_rename_columns(&g, &[(0, "n".to_string())]).unwrap();
        op.apply(&mut g).unwrap();
        g.column_model_mut().rename(0, "zzz").unwrap();
        let before = g.clone();
        assert!(matches!(
            op.revert(&mut g).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert_eq!(g, before);
    }

    // ----- append rows (#715) ------------------------------------------------

    #[test]
    fn append_rows_captures_prior_count_and_applies() {
        let g = sample_grid();
        let op = Operation::append_rows(
            &g,
            vec![Row::from_values(vec![
                CellValue::string("Carol"),
                CellValue::number(41.0),
            ])],
        )
        .unwrap();
        match &op {
            Operation::AppendRows {
                rows,
                prior_row_count,
            } => {
                assert_eq!(rows.len(), 1);
                assert_eq!(*prior_row_count, 2);
            }
            other => panic!("expected AppendRows, got {other:?}"),
        }

        let mut g = g;
        op.apply(&mut g).unwrap();
        assert_eq!(g.len(), 3);
        assert_eq!(
            g.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("Carol")
        );
        assert_row_width_invariant(&g);
        // Revert truncates back to the prior row count exactly.
        op.revert(&mut g).unwrap();
        assert_eq!(g.len(), 2);
        assert_row_width_invariant(&g);
    }

    #[test]
    fn append_rows_execute_undo_redo_round_trip() {
        let mut g = sample_grid();
        let original = g.clone();
        let mut h = History::new();
        let op = Operation::append_rows(
            &g,
            vec![
                Row::from_values(vec![CellValue::string("Carol"), CellValue::number(41.0)]),
                Row::from_values(vec![CellValue::string("Dan"), CellValue::Null]),
            ],
        )
        .unwrap();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.len(), 4);
        assert_row_width_invariant(&g);
        let applied = g.clone();

        assert!(h.undo(&mut g));
        assert_eq!(g, original);

        assert!(h.redo(&mut g));
        assert_eq!(g, applied);
        assert_row_width_invariant(&g);
    }

    #[test]
    fn append_rows_preserves_whole_cells_incl_recon() {
        // The stored rows are complete cells: recon data rides along
        // through apply, undo and redo.
        let mut g = sample_grid();
        let mut row = Row::from_values(vec![CellValue::string("Eve"), CellValue::number(1.0)]);
        row.get_mut(0).unwrap().set_recon(Some(Recon::default()));
        let op = Operation::append_rows(&g, vec![row]).unwrap();
        op.apply(&mut g).unwrap();
        assert!(g.row(2).unwrap().get(0).unwrap().recon().is_some());
        op.revert(&mut g).unwrap();
        assert_eq!(g.len(), 2);
        op.apply(&mut g).unwrap();
        assert!(g.row(2).unwrap().get(0).unwrap().recon().is_some());
    }

    #[test]
    fn append_rows_rejects_empty_and_wrong_width_rows() {
        let g = sample_grid();
        assert!(matches!(
            Operation::append_rows(&g, vec![]).unwrap_err(),
            RefineError::Expression(_)
        ));
        // One cell instead of the grid's two columns.
        assert!(matches!(
            Operation::append_rows(&g, vec![Row::from_values(vec![CellValue::Null])])
                .unwrap_err(),
            RefineError::RowWidthMismatch { row: 0, expected: 2, actual: 1 }
        ));
        // The grid is untouched by the failed builds.
        assert_eq!(g.len(), 2);
    }

    #[test]
    fn append_rows_revalidates_a_stale_grid() {
        let mut g = sample_grid();
        let op = Operation::append_rows(
            &g,
            vec![Row::from_values(vec![CellValue::Null, CellValue::Null])],
        )
        .unwrap();
        // The grid changed since the operation was built: apply
        // refuses and leaves it untouched.
        g.push_row(Row::from_values(vec![CellValue::Null, CellValue::Null]))
            .unwrap();
        let before = g.clone();
        assert!(matches!(
            op.apply(&mut g).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert_eq!(g, before);

        // Revert re-validates too: apply cleanly, then append another
        // row behind the operation's back.
        let mut g = sample_grid();
        let op = Operation::append_rows(
            &g,
            vec![Row::from_values(vec![CellValue::Null, CellValue::Null])],
        )
        .unwrap();
        op.apply(&mut g).unwrap();
        g.push_row(Row::from_values(vec![CellValue::Null, CellValue::Null]))
            .unwrap();
        let before = g.clone();
        assert!(matches!(
            op.revert(&mut g).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert_eq!(g, before);
    }

    #[test]
    fn append_rows_appends_to_an_empty_grid() {
        let cm = ColumnModel::new(vec!["a".to_string()]).unwrap();
        let mut g = Grid::new(cm);
        let mut h = History::new();
        let op = Operation::append_rows(
            &g,
            vec![Row::from_values(vec![CellValue::string("x")])],
        )
        .unwrap();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.len(), 1);
        assert!(h.undo(&mut g));
        assert!(g.is_empty());
        assert!(h.redo(&mut g));
        assert_eq!(g.len(), 1);
    }

    // ----- batch operations --------------------------------------------------

    #[test]
    fn batch_applies_forward_and_reverts_in_reverse() {
        let g = sample_grid();
        let original = g.clone();
        // op1: age 30 -> 31 (built on the original grid).
        let op1 = Operation::set_cell(&g, 0, 1, CellValue::number(31.0)).unwrap();
        // op2: age 31 -> 32, built on the post-op1 grid so its
        // captured old is 31 — a FORWARD-order revert would leave 31
        // behind; only LIFO revert restores the original exactly.
        let mut mid = g.clone();
        op1.apply(&mut mid).unwrap();
        let op2 = Operation::set_cell(&mid, 0, 1, CellValue::number(32.0)).unwrap();
        // A second cell edit in another row rides along.
        let op3 = Operation::set_cell(&g, 1, 0, CellValue::string("Bobby")).unwrap();

        let batch = Operation::batch(&g, vec![op1, op2, op3]).unwrap();
        let mut g = g;
        batch.apply(&mut g).unwrap();
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(32.0)
        );
        assert_eq!(
            g.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("Bobby")
        );

        batch.revert(&mut g).unwrap();
        assert_eq!(g, original);
    }

    #[test]
    fn batch_supports_mass_edit_and_recon_inner_ops() {
        let mut g = sample_grid();
        let original = g.clone();
        let mass = Operation::mass_edit(
            &g,
            1,
            vec![
                (0, CellValue::number(31.0)),
                (1, CellValue::number(26.0)),
            ],
        )
        .unwrap();
        let recon = Operation::set_recon(&g, 0, 0, Some(Recon::default())).unwrap();
        let batch = Operation::batch(&g, vec![mass, recon]).unwrap();
        batch.apply(&mut g).unwrap();
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(31.0)
        );
        assert_eq!(
            g.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::number(26.0)
        );
        assert!(g.row(0).unwrap().get(0).unwrap().recon().is_some());
        batch.revert(&mut g).unwrap();
        assert_eq!(g, original);
    }

    #[test]
    fn batch_prevalidation_failure_leaves_grid_untouched() {
        let g = sample_grid();
        let before = g.clone();
        // The constructor validates inner ops itself (an inner op
        // built by hand with an out-of-bounds row).
        let inner = Operation::SetCell {
            row: 5,
            col: 0,
            old: CellValue::Null,
            new: CellValue::Null,
            old_recon: None,
            old_ext_data: None,
        };
        assert!(matches!(
            Operation::batch(&g, vec![inner]).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 5, len: 2 }
        ));
        assert_eq!(g, before);

        // Apply-time re-validation: a batch built on a 2-row grid
        // applied to a 1-row grid fails without mutating it.
        let op = Operation::set_cell(&g, 1, 0, CellValue::string("X")).unwrap();
        let batch = Operation::batch(&g, vec![op]).unwrap();
        let mut small = sample_grid();
        small.truncate_rows(1).unwrap();
        let before = small.clone();
        assert!(batch.apply(&mut small).is_err());
        assert_eq!(small, before);
    }

    #[test]
    fn batch_is_one_history_entry() {
        let mut g = sample_grid();
        let original = g.clone();
        let mut h = History::new();
        let op1 = Operation::set_cell(&g, 0, 0, CellValue::string("Alicia")).unwrap();
        let op2 = Operation::set_cell(&g, 1, 1, CellValue::number(26.0)).unwrap();
        let batch = Operation::batch(&g, vec![op1, op2]).unwrap();
        h.execute(batch, &mut g).unwrap();
        assert_eq!(h.len(), 1); // one atomic undo step
        let applied = g.clone();
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(!h.can_undo());
        assert!(h.redo(&mut g));
        assert_eq!(g, applied);
    }

    #[test]
    fn batch_rejects_empty_nested_and_non_value_ops() {
        let g = sample_grid();
        // Empty batch.
        assert!(matches!(
            Operation::batch(&g, vec![]).unwrap_err(),
            RefineError::Expression(_)
        ));
        // Nested batch.
        let inner_batch = Operation::batch(
            &g,
            vec![Operation::set_cell(&g, 0, 0, CellValue::string("X")).unwrap()],
        )
        .unwrap();
        assert!(Operation::batch(&g, vec![inner_batch]).is_err());
        // Column-shape op.
        let rename = Operation::RenameColumn {
            index: 0,
            old: "name".to_string(),
            new: "n".to_string(),
        };
        assert!(Operation::batch(&g, vec![rename]).is_err());
        // Row-count op.
        let append = Operation::append_rows(
            &g,
            vec![Row::from_values(vec![CellValue::Null, CellValue::Null])],
        )
        .unwrap();
        assert!(Operation::batch(&g, vec![append]).is_err());
    }

    #[test]
    fn transform_all_columns_wraps_per_column_edits_in_one_batch() {
        // #1724 (REFINErs extension).
        let cm = ColumnModel::new(vec!["a".to_string(), "b".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("x"), CellValue::string("y")]),
            Row::from_values(vec![CellValue::string("p"), CellValue::string("q")]),
        ];
        let mut g = Grid::with_rows(cm, rows).unwrap();
        let original = g.clone();
        let op = Operation::transform_all_columns(
            &g,
            "value.toUppercase()",
            &TransformOptions::default(),
        )
        .unwrap();
        // One batch with one mass edit per column.
        match &op {
            Operation::Batch { operations } => assert_eq!(operations.len(), 2),
            other => panic!("expected Batch, got {other:?}"),
        }
        let mut h = History::new();
        h.execute(op, &mut g).unwrap();
        assert_eq!(h.len(), 1); // one atomic undo step
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("X")
        );
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("Y")
        );
        assert_eq!(
            g.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("P")
        );
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(
            g.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::string("Q")
        );
    }

    #[test]
    fn transform_all_columns_rejects_no_op_and_propagates_errors() {
        let g = sample_grid();
        // Identity expression: no column changes, and a batch may not
        // be empty.
        assert!(matches!(
            Operation::transform_all_columns(&g, "value", &TransformOptions::default())
                .unwrap_err(),
            RefineError::Expression(_)
        ));
        // A failing expression propagates before anything executes.
        let g2 = sample_grid();
        let before = g2.clone();
        assert!(
            Operation::transform_all_columns(
                &g2,
                "value.noSuchFunction()",
                &TransformOptions::default()
            )
            .is_err()
        );
        assert_eq!(g2, before);
    }

    fn transpose_columns_op(grid: &Grid) -> Operation {
        Operation::transpose_columns_into_rows(
            grid,
            TransposeColumnsParams {
                start_column: 1,
                column_count: 0,
                ignore_blank_cells: true,
                fill_down: false,
                key_column_name: "key".to_string(),
                value_column_name: "value".to_string(),
            },
        )
        .unwrap()
    }

    #[test]
    fn transpose_columns_into_rows_execute_undo_redo_round_trip() {
        let mut g = sample_grid();
        let original = g.clone();
        let mut h = History::new();
        h.execute(transpose_columns_op(&g), &mut g).unwrap();
        let transposed = g.clone();
        assert_eq!(transposed.column_model().names(), &["name", "key", "value"]);
        assert_eq!(transposed.rows().len(), 2);
        assert_eq!(
            transposed.rows()[0].get(1).unwrap().value(),
            &CellValue::string("age")
        );
        assert_eq!(
            transposed.rows()[0].get(2).unwrap().value(),
            &CellValue::number(30.0)
        );
        assert_eq!(h.len(), 1);

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(g, transposed);
    }

    #[test]
    fn transpose_rows_into_columns_execute_undo_redo_round_trip() {
        let mut g = sample_grid();
        let original = g.clone();
        let mut h = History::new();
        let op = Operation::transpose_rows_into_columns(
            &g,
            TransposeRowsParams {
                column: 1,
                row_count: 2,
            },
        )
        .unwrap();
        h.execute(op, &mut g).unwrap();
        let transposed = g.clone();
        assert_eq!(
            transposed.column_model().names(),
            &["name", "age 1", "age 2"]
        );
        assert_eq!(transposed.rows().len(), 2);
        assert_eq!(
            transposed.rows()[0].get(1).unwrap().value(),
            &CellValue::number(30.0)
        );
        assert_eq!(
            transposed.rows()[0].get(2).unwrap().value(),
            &CellValue::number(25.0)
        );
        assert_eq!(
            transposed.rows()[1].get(0).unwrap().value(),
            &CellValue::string("Bob")
        );

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(g, transposed);
    }

    #[test]
    fn transpose_operations_reject_stale_grids() {
        let mut g = sample_grid();
        let op = transpose_columns_op(&g);
        // Change the grid after building the operation: apply must
        // refuse rather than transpose an unexpected state.
        h_execute_set_cell(&mut g);
        let before = g.clone();
        assert!(op.apply(&mut g).is_err());
        assert_eq!(g, before);

        // Revert must likewise refuse when the grid no longer matches
        // the expected post-transpose state.
        let mut g2 = sample_grid();
        let op2 = transpose_columns_op(&g2);
        op2.apply(&mut g2).unwrap();
        h_execute_set_cell(&mut g2);
        let before2 = g2.clone();
        assert!(op2.revert(&mut g2).is_err());
        assert_eq!(g2, before2);
    }

    #[test]
    fn transpose_constructors_validate_before_capturing_state() {
        let g = sample_grid();
        let before = g.clone();
        assert!(Operation::transpose_columns_into_rows(
            &g,
            TransposeColumnsParams {
                start_column: 9,
                column_count: 0,
                ignore_blank_cells: true,
                fill_down: false,
                key_column_name: "key".to_string(),
                value_column_name: "value".to_string(),
            },
        )
        .is_err());
        assert!(Operation::transpose_rows_into_columns(
            &g,
            TransposeRowsParams {
                column: 0,
                row_count: 0
            },
        )
        .is_err());
        assert_eq!(g, before);
    }

    /// Applies a set-cell edit directly (no history) to dirty a grid.
    fn h_execute_set_cell(g: &mut Grid) {
        Operation::SetCell {
            row: 0,
            col: 0,
            old: CellValue::string("Alice"),
            new: CellValue::string("Alicia"),
            old_recon: None,
            old_ext_data: None,
        }
        .apply(g)
        .unwrap();
    }

    #[test]
    fn transpose_combined_execute_undo_redo_round_trip() {
        let mut g = sample_grid();
        let original = g.clone();
        let mut h = History::new();
        let op = Operation::transpose_columns_into_rows_combined(
            &g,
            TransposeCombinedParams {
                start_column: 1,
                column_count: 0,
                ignore_blank_cells: true,
                fill_down: false,
                combined_column_name: "val".to_string(),
                prepend_column_name: true,
                separator: ":".to_string(),
            },
        )
        .unwrap();
        h.execute(op, &mut g).unwrap();
        let transposed = g.clone();
        // Hand-traced: columns ["name", "val"], rows
        // ["Alice", "age:30"] and ["Bob", "age:25"].
        assert_eq!(transposed.column_model().names(), &["name", "val"]);
        assert_eq!(transposed.rows().len(), 2);
        assert_eq!(
            transposed.rows()[0].get(1).unwrap().value(),
            &CellValue::string("age:30")
        );
        assert_eq!(
            transposed.rows()[1].get(1).unwrap().value(),
            &CellValue::string("age:25")
        );

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(g, transposed);
    }

    #[test]
    fn split_multi_valued_cells_execute_undo_redo_round_trip() {
        let cm = ColumnModel::new(vec!["key".to_string(), "val".to_string()]).unwrap();
        let mut g = Grid::with_rows(
            cm,
            vec![
                Row::from_values(vec![CellValue::string("r1"), CellValue::string("a,b")]),
                Row::from_values(vec![CellValue::Null, CellValue::Null]),
            ],
        )
        .unwrap();
        let original = g.clone();
        let mut h = History::new();
        let op = Operation::split_multi_valued_cells(
            &g,
            SplitMultiValuedParams {
                column: 1,
                key_column: 0,
                mode: crate::grid::SplitMode::Separator {
                    separator: ",".to_string(),
                    regex: false,
                },
            },
        )
        .unwrap();
        h.execute(op, &mut g).unwrap();
        let split = g.clone();
        // Hand-traced: the second value reuses the following blank row.
        assert_eq!(split.rows().len(), 2);
        assert_eq!(
            split.rows()[0].get(1).unwrap().value(),
            &CellValue::string("a")
        );
        assert_eq!(
            split.rows()[1].get(1).unwrap().value(),
            &CellValue::string("b")
        );

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(g, split);
    }

    #[test]
    fn append_rows_preserves_row_flags_through_undo_redo() {
        let mut g = sample_grid();
        let mut row = Row::from_values(vec![
            CellValue::string("Carol"),
            CellValue::number(41.0),
        ]);
        row.set_flagged(true);
        row.set_starred(true);
        let mut h = History::new();
        let op = Operation::append_rows(&g, vec![row]).unwrap();
        h.execute(op, &mut g).unwrap();
        assert_eq!(g.len(), 3);
        assert!(g.row(2).unwrap().flagged());
        assert!(g.row(2).unwrap().starred());

        assert!(h.undo(&mut g));
        assert_eq!(g.len(), 2);
        assert!(h.redo(&mut g));
        assert_eq!(g.len(), 3);
        assert!(g.row(2).unwrap().flagged());
        assert!(g.row(2).unwrap().starred());
    }

    // ----- blank down / fill down operations --------------------------

    /// A grid with runs and blanks in the "name" column for the down
    /// transforms: names [A, A, B, null, B].
    fn down_grid() -> Grid {
        let cm = ColumnModel::new(vec!["name".to_string(), "age".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("A"), CellValue::number(1.0)]),
            Row::from_values(vec![CellValue::string("A"), CellValue::number(2.0)]),
            Row::from_values(vec![CellValue::string("B"), CellValue::number(3.0)]),
            Row::from_values(vec![CellValue::Null, CellValue::number(4.0)]),
            Row::from_values(vec![CellValue::string("B"), CellValue::number(5.0)]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    #[test]
    fn blank_down_execute_undo_redo_round_trip() {
        let mut g = down_grid();
        let original = g.clone();
        let mut h = History::new();
        let op = Operation::blank_down(&g, "name").unwrap();
        h.execute(op, &mut g).unwrap();
        // Runs collapse to their first value: row 1's second "A" is
        // blanked; the blank at row 3 resets the run so row 4's "B"
        // survives.
        assert_eq!(g.rows()[0].get(0).unwrap().value(), &CellValue::string("A"));
        assert_eq!(g.rows()[1].get(0).unwrap().value(), &CellValue::Null);
        assert_eq!(g.rows()[2].get(0).unwrap().value(), &CellValue::string("B"));
        assert_eq!(g.rows()[3].get(0).unwrap().value(), &CellValue::Null);
        assert_eq!(g.rows()[4].get(0).unwrap().value(), &CellValue::string("B"));
        // Untouched columns are unchanged.
        assert_eq!(g.rows()[1].get(1).unwrap().value(), &CellValue::number(2.0));
        assert_row_width_invariant(&g);
        let applied = g.clone();

        assert!(h.undo(&mut g));
        assert_eq!(g, original);

        assert!(h.redo(&mut g));
        assert_eq!(g, applied);
    }

    #[test]
    fn blank_down_drops_recon_on_blanked_cells_and_restores_on_undo() {
        let mut g = down_grid();
        let recon = Recon {
            service: "svc".to_string(),
            ..Recon::default()
        };
        g.row_mut(1).unwrap().get_mut(0).unwrap().set_recon(Some(recon));
        let original = g.clone();
        let mut h = History::new();
        let op = Operation::blank_down(&g, "name").unwrap();
        h.execute(op, &mut g).unwrap();
        let blanked = g.rows()[1].get(0).unwrap();
        assert_eq!(blanked.value(), &CellValue::Null);
        // blank_down installs Cell::null(): recon is dropped.
        assert!(blanked.recon().is_none());
        assert!(h.undo(&mut g));
        // Revert restores the captured whole cells, recon included.
        assert_eq!(g, original);
    }

    #[test]
    fn fill_down_installs_whole_cells_and_round_trips() {
        let mut g = down_grid();
        // Row 2's name cell carries recon + ext data: the fill must
        // copy the whole cell, not just the value (master installs
        // the previous Cell object).
        let recon = Recon {
            service: "svc".to_string(),
            ..Recon::default()
        };
        {
            let cell = g.row_mut(2).unwrap().get_mut(0).unwrap();
            cell.set_recon(Some(recon.clone()));
            let mut ext = CellExtData::new();
            ext.insert("P31", CellValue::string("Q5"));
            cell.set_ext_data(Some(ext));
        }
        let original = g.clone();
        let mut h = History::new();
        let op = Operation::fill_down(&g, "name").unwrap();
        h.execute(op, &mut g).unwrap();
        // Row 3's blank name inherits row 2's whole cell.
        let filled = g.rows()[3].get(0).unwrap();
        assert_eq!(filled.value(), &CellValue::string("B"));
        assert_eq!(filled.recon(), Some(&recon));
        assert_eq!(
            filled.ext_data().and_then(|e| e.get("P31")),
            Some(&CellValue::string("Q5"))
        );
        // Other columns of the filled row are untouched.
        assert_eq!(g.rows()[3].get(1).unwrap().value(), &CellValue::number(4.0));
        let applied = g.clone();

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(g, applied);
    }

    #[test]
    fn down_transforms_reject_stale_state_without_mutating() {
        // Column edited between build and apply.
        let mut g = down_grid();
        let op = Operation::blank_down(&g, "name").unwrap();
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_value(CellValue::string("Z"));
        let before = g.clone();
        assert!(op.apply(&mut g).is_err());
        assert_eq!(g, before);

        // Unknown column name at build time.
        let g = down_grid();
        assert!(matches!(
            Operation::blank_down(&g, "nope"),
            Err(RefineError::UnknownColumn(_))
        ));

        // Double revert is rejected: the restored pre-state is not a
        // fixed point of the transform.
        let mut g = down_grid();
        let op = Operation::fill_down(&g, "name").unwrap();
        op.apply(&mut g).unwrap();
        op.revert(&mut g).unwrap();
        let before = g.clone();
        assert!(op.revert(&mut g).is_err());
        assert_eq!(g, before);
    }

    // ----- flag / star row operations ---------------------------------

    #[test]
    fn flag_rows_skips_matching_rows_dedupes_and_round_trips() {
        let mut g = sample_grid();
        // Row 0 is already flagged: the constructor skips it
        // (master's visitor rule) and dedupes the duplicate index.
        g.row_mut(0).unwrap().set_flagged(true);
        let original = g.clone();
        let mut h = History::new();
        let op = Operation::flag_rows(&g, &[0, 1, 1], true).unwrap();
        match &op {
            Operation::FlagRows { changes } => {
                assert_eq!(changes.len(), 1);
                assert_eq!(changes[0].row, 1);
                assert!(!changes[0].old && changes[0].new);
            }
            other => panic!("expected FlagRows, got {other:?}"),
        }
        h.execute(op, &mut g).unwrap();
        assert!(g.rows()[0].flagged());
        assert!(g.rows()[1].flagged());
        let applied = g.clone();

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(!g.rows()[1].flagged());

        assert!(h.redo(&mut g));
        assert_eq!(g, applied);

        // Unflagging captures the prior true value.
        let op = Operation::flag_rows(&g, &[0], false).unwrap();
        match &op {
            Operation::FlagRows { changes } => {
                assert_eq!(changes.len(), 1);
                assert!(changes[0].old && !changes[0].new);
            }
            other => panic!("expected FlagRows, got {other:?}"),
        }
    }

    #[test]
    fn star_rows_round_trip_and_stale_checks() {
        let mut g = sample_grid();
        let original = g.clone();
        let mut h = History::new();
        let op = Operation::star_rows(&g, &[1], true).unwrap();
        h.execute(op, &mut g).unwrap();
        assert!(g.rows()[1].starred());
        assert!(!g.rows()[1].flagged());
        let applied = g.clone();
        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert!(h.redo(&mut g));
        assert_eq!(g, applied);

        // Edit a flag between build and apply: the stale check fires
        // and the grid is untouched.
        let mut g = sample_grid();
        let op = Operation::star_rows(&g, &[0, 1], true).unwrap();
        g.row_mut(0).unwrap().set_starred(true);
        let before = g.clone();
        assert!(op.apply(&mut g).is_err());
        assert_eq!(g, before);

        // Bad row index at build time.
        let g = sample_grid();
        assert!(matches!(
            Operation::flag_rows(&g, &[7], true),
            Err(RefineError::RowIndexOutOfBounds { .. })
        ));
    }

    // ----- join multi-valued cells operation --------------------------

    /// The join test grid: key column "name", joined column "city";
    /// continuation rows and an entirely blank row exercise the row
    /// count shrink.
    fn join_grid() -> Grid {
        let cm = ColumnModel::new(vec!["name".to_string(), "city".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("Alice"), CellValue::string("Paris")]),
            Row::from_values(vec![CellValue::Null, CellValue::string("Lyon")]),
            Row::from_values(vec![CellValue::Null, CellValue::string("Nice")]),
            Row::from_values(vec![CellValue::string("Bob"), CellValue::string("Rome")]),
            Row::from_values(vec![CellValue::Null, CellValue::Null]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    #[test]
    fn join_multi_valued_cells_round_trip_with_row_count_change() {
        let mut g = join_grid();
        // Flag a row that survives the join: flags ride along inside
        // the captured old_grid and the transform's row clones.
        g.row_mut(3).unwrap().set_flagged(true);
        let original = g.clone();

        let mut h = History::new();
        let params = JoinMultiValuedParams {
            column: 1,
            key_column: 0,
            separator: ", ".to_string(),
        };
        let op = Operation::join_multi_valued_cells(&g, params).unwrap();
        h.execute(op, &mut g).unwrap();
        // The grid shrinks 5 -> 2 rows: continuation rows merge into
        // their group's first row and entirely blank rows drop.
        assert_eq!(g.len(), 2);
        assert_eq!(
            g.rows()[0].get(1).unwrap().value(),
            &CellValue::string("Paris, Lyon, Nice")
        );
        assert_eq!(
            g.rows()[1].get(0).unwrap().value(),
            &CellValue::string("Bob")
        );
        assert_eq!(
            g.rows()[1].get(1).unwrap().value(),
            &CellValue::string("Rome")
        );
        assert!(g.rows()[1].flagged());
        assert_row_width_invariant(&g);
        let applied = g.clone();

        assert!(h.undo(&mut g));
        assert_eq!(g, original);
        assert_eq!(g.len(), 5);

        assert!(h.redo(&mut g));
        assert_eq!(g, applied);
    }

    #[test]
    fn join_multi_valued_cells_rejects_stale_state_and_bad_params() {
        let mut g = join_grid();
        let params = JoinMultiValuedParams {
            column: 1,
            key_column: 0,
            separator: "; ".to_string(),
        };
        let op = Operation::join_multi_valued_cells(&g, params).unwrap();
        // Edit between build and apply: the full-grid stale check
        // fires and the grid is untouched.
        g.row_mut(0)
            .unwrap()
            .get_mut(1)
            .unwrap()
            .set_value(CellValue::string("X"));
        let before = g.clone();
        assert!(op.apply(&mut g).is_err());
        assert_eq!(g, before);

        // Bad column index at build time (the constructor runs the
        // transform once for validation).
        let g = join_grid();
        assert!(Operation::join_multi_valued_cells(
            &g,
            JoinMultiValuedParams {
                column: 9,
                key_column: 0,
                separator: "; ".to_string(),
            }
        )
        .is_err());
    }
}
