//! DuckDB result write-back: query results become undoable project
//! state.
//!
//! The read-only pushdown half of the DuckDB module proves that SQL
//! results match `refiners-core`; this half closes the loop: a
//! module-generated write-back query runs in DuckDB, its result rows
//! are parsed into cell changes, and the changes are built into a
//! `refiners-core` [`Operation`] that the caller applies through
//! [`History::execute`] — making the edit a normal, exactly-undoable
//! part of project history.
//!
//! # Design
//!
//! - **Undo granularity**: single-column write-back builds
//!   [`Operation::MassEdit`] (via [`Operation::mass_edit`], which
//!   captures each cell's prior value, recon data and extension data so
//!   undo restores them exactly) and [`Operation::AddColumn`] (variant
//!   fields are public, so a DuckDB-computed column is constructed
//!   directly with its values captured at build time — the same
//!   pattern as [`Operation::add_column`]). Multi-column mass-edit
//!   write-back uses [`mass_edit_batch_query`] to produce a single
//!   atomic [`Operation::Batch`] undo step.
//! - **Freshness**: the DuckDB table is a snapshot, so the wasm32
//!   executors **re-load the grid first** ([`super::load_grid_batched`])
//!   inside the same call — the query never runs over stale data.
//!   Contract: between the query and the caller's `History::execute`,
//!   the grid must not change (natural in a single-threaded UI event
//!   flow). Grid row indices are stable under all current `refiners-core`
//!   mutations (only `push_row` appends; no mid-row insert/remove), so
//!   DuckDB's 0-based `rowid` — the load order — maps 1:1 to grid row
//!   indices for a freshly loaded table.
//! - **Type fidelity**: new values are mapped from JSON types
//!   ([`json_to_cell`]): null/bool/number/string are preserved.
//!   Same-column text round-trips through the rendered-text `"c{i}"`
//!   column are **allowed but lossy** (a `Number(3.5)` cell read as
//!   text comes back as `String("3.5")`) — documented rather than
//!   forbidden. Numeric write-back reads the
//!   `"c{i}__num"` shadow columns. Dates and errors always come back
//!   as strings; integers beyond 2^53 arrive as decimal strings (the
//!   glue's `jsonReplacer`) and become `String` cells.
//! - **SQL surface**: module-generated statement shapes only. The
//!   executors take structured [`WritebackShape`] / [`AddColumnShape`]
//!   values, not SQL strings, so arbitrary SQL cannot be smuggled
//!   through this path.
//! - **Change-count cap**: [`MAX_WRITEBACK_CHANGES`] (100k) bounds one
//!   operation; [`parse_writeback_rows`] fails fast beyond it. This
//!   also limits `AddColumn` write-back to grids within the cap.
//!
//! # Statement shapes (validated against DuckDB CLI v1.4.3, the engine
//! bundled in duckdb-wasm 1.32.0)
//!
//! Every write-back query returns exactly two columns — `rowid AS
//! "__row"` (the grid row index) and the new value `AS "value"` —
//! ordered by `"__row"`:
//!
//! - [`WritebackShape::ReplaceLiteral`]: `SELECT rowid AS "__row",
//!   '<to>' AS "value" FROM "t" WHERE "c{i}" = '<from>' ORDER BY
//!   "__row"` (equality is case-sensitive, matching Rust string
//!   equality); `from: None` fills NULL cells (`IS NULL`).
//! - [`WritebackShape::TextTransform`]: `SELECT rowid AS "__row",
//!   <fn>("c{i}") AS "value" FROM "t" WHERE "c{i}" IS NOT NULL ORDER
//!   BY "__row"` with a whitelisted function (`trim`/`lower`/`upper`).
//! - [`AddColumnShape`]: the same two-column shape without a WHERE
//!   (every row must be covered): `rowid + 1` (1-based row numbers),
//!   `"c{i}"` (text copy), `"c{i}__num"` (number-shadow copy).
//!
//! # Semantic deviations (CLI-verified)
//!
//! - DuckDB `trim` strips **space characters only** — tabs, newlines
//!   and other Unicode whitespace are preserved (verified). It is not
//!   equivalent to Rust's `str::trim`.
//! - DuckDB `upper` maps `ß` to `ẞ` (U+1E9E, one character); Rust's
//!   `to_uppercase` maps it to `SS` (verified). `lower` matched Rust's
//!   `to_lowercase` on all validated cases (accented Latin, Greek,
//!   `ß` unchanged), but edge-case special casing may still differ.
//!   No Rust reference implementation is provided for the transforms:
//!   write-back correctness is covered by the apply/revert round-trip
//!   tests below and in-browser verification, not by reference
//!   comparison.
//!
//! # Errors
//!
//! [`WritebackError`] covers planning/parsing failures. The executors
//! map it into [`DuckDbError::Failed`] (message prefixed "write-back
//! planning failed: …") rather than adding a `DuckDbError` variant —
//! the same pattern as `parquet.rs`, and it avoids breaking
//! exhaustive matches on `DuckDbError` in integrating code.
//!
//! # Security
//!
//! Write-back mutates project state, so it is held to a stricter bar
//! than read-only pushdown: SQL comes only from this module's
//! generators (structured shapes, escaped literals via
//! [`super::escape_literal`], quoted identifiers via
//! `escape_identifier`, NUL bytes rejected fail-fast); all parsing and
//! validation (row indices unique and in-bounds, coverage for
//! AddColumn, name/index validation, the change-count cap) completes
//! **before** any grid mutation; and the built [`Operation`] captures
//! prior state from the grid so undo is exact. `History::execute` is
//! all-or-nothing per operation.

use std::fmt;

use refiners_core::{Cell, CellValue, Grid, Operation, RefineError};
#[cfg(target_arch = "wasm32")]
use refiners_core::History;
use refiners_export::sql_exporter::escape_identifier;
use serde_json::Value;

use super::compare::PushdownError;
use super::{number_column, text_column, DuckDbError};
#[cfg(target_arch = "wasm32")]
use super::bindings;

/// Maximum cell changes in one write-back operation. Bounds the
/// parse/plan/apply cost of a single undo step; beyond it
/// [`parse_writeback_rows`] fails fast with
/// [`WritebackError::TooManyChanges`].
pub const MAX_WRITEBACK_CHANGES: usize = 100_000;

/// The JSON field holding the grid row index in write-back results.
pub const ROW_FIELD: &str = "__row";
/// The JSON field holding the new cell value in write-back results.
pub const VALUE_FIELD: &str = "value";

/// Why a write-back could not be planned or parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WritebackError {
    /// The result JSON did not parse or was not an array of row objects.
    InvalidJson(String),
    /// A result row was not a JSON object.
    InvalidRow { index: usize },
    /// A result row is missing the `"__row"` or `"value"` field.
    MissingField { index: usize, field: &'static str },
    /// The `"__row"` field is not a non-negative integer.
    BadRowIndex { index: usize },
    /// A row index is outside the grid.
    RowOutOfBounds { row: usize, len: usize },
    /// Two result rows claim the same grid row.
    DuplicateRow { row: usize },
    /// The result exceeds [`MAX_WRITEBACK_CHANGES`].
    TooManyChanges { limit: usize, got: usize },
    /// A value is a JSON array or object, which cannot be a cell.
    InvalidValueType { found: &'static str },
    /// A JSON number could not be represented as an f64.
    InvalidNumber,
    /// An AddColumn result did not cover every grid row.
    IncompleteColumn { expected: usize, got: usize },
    /// The table name is empty.
    EmptyTableName,
    /// A literal contains a NUL byte, which SQL literals cannot
    /// represent (rejected fail-fast, mirroring `plan_grid_load`).
    NulByteInLiteral,
    /// The new column name is empty.
    EmptyColumnName,
    /// The new column name already exists.
    DuplicateColumnName(String),
    /// A column index is outside the grid's column model.
    ColumnIndexOutOfBounds { index: usize, len: usize },
    /// A batch write-back was requested with no shapes.
    EmptyBatch,
    /// A `refiners-core` error (e.g. from [`Operation::mass_edit`]).
    Core(RefineError),
}

impl fmt::Display for WritebackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WritebackError::InvalidJson(msg) => write!(f, "invalid write-back result JSON: {msg}"),
            WritebackError::InvalidRow { index } => {
                write!(f, "result row {index} is not a JSON object")
            }
            WritebackError::MissingField { index, field } => {
                write!(f, "result row {index} is missing field \"{field}\"")
            }
            WritebackError::BadRowIndex { index } => {
                write!(f, "result row {index} has a non-integer \"{ROW_FIELD}\" field")
            }
            WritebackError::RowOutOfBounds { row, len } => {
                write!(f, "result row index {row} is outside the grid (len {len})")
            }
            WritebackError::DuplicateRow { row } => {
                write!(f, "duplicate result rows for grid row {row}")
            }
            WritebackError::TooManyChanges { limit, got } => {
                write!(f, "write-back result has {got} rows, exceeding the {limit} change cap")
            }
            WritebackError::InvalidValueType { found } => {
                write!(f, "a JSON {found} cannot be a cell value")
            }
            WritebackError::InvalidNumber => write!(f, "a JSON number is not representable as f64"),
            WritebackError::IncompleteColumn { expected, got } => write!(
                f,
                "add-column result covers {got} rows, expected all {expected}"
            ),
            WritebackError::EmptyTableName => write!(f, "table name is empty"),
            WritebackError::NulByteInLiteral => write!(
                f,
                "literal contains a NUL byte, which SQL literals cannot represent"
            ),
            WritebackError::EmptyColumnName => write!(f, "column name is empty"),
            WritebackError::DuplicateColumnName(name) => {
                write!(f, "column name \"{name}\" already exists")
            }
            WritebackError::ColumnIndexOutOfBounds { index, len } => {
                write!(f, "column index {index} is outside the grid (len {len})")
            }
            WritebackError::EmptyBatch => write!(f, "batch has no shapes"),
            WritebackError::Core(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for WritebackError {}

/// Maps a planning/parsing error into the module's error type (see the
/// module docs: same pattern as `parquet.rs`, no new `DuckDbError`
/// variant).
fn plan_err(err: WritebackError) -> DuckDbError {
    DuckDbError::Failed(format!("write-back planning failed: {err}"))
}

// ----- JSON -> cell mapping -----

/// Maps one JSON value from a write-back result to a [`CellValue`]:
/// null → [`CellValue::Null`], boolean → [`CellValue::Boolean`],
/// number → [`CellValue::Number`], string → [`CellValue::String`].
///
/// Arrays and objects are rejected (module-generated shapes never
/// produce them). Dates and errors arrive as strings and become
/// `String` cells; integers beyond 2^53 arrive as decimal strings (the
/// glue's `jsonReplacer`) and also become `String` cells — both
/// documented type-fidelity limitations.
pub fn json_to_cell(value: &Value) -> Result<CellValue, WritebackError> {
    match value {
        Value::Null => Ok(CellValue::Null),
        Value::Bool(b) => Ok(CellValue::boolean(*b)),
        Value::Number(n) => n
            .as_f64()
            .map(CellValue::number)
            .ok_or(WritebackError::InvalidNumber),
        Value::String(s) => Ok(CellValue::string(s.clone())),
        Value::Array(_) => Err(WritebackError::InvalidValueType { found: "array" }),
        Value::Object(_) => Err(WritebackError::InvalidValueType { found: "object" }),
    }
}

// ----- result parsing -----

/// Parses a write-back result (`[{"__row": N, "value": V}, …]`) into
/// `(row index, new cell)` pairs, **sorted by row index**.
///
/// Fail-fast validation, all before any grid mutation: the JSON must
/// be an array of at most [`MAX_WRITEBACK_CHANGES`] objects, each with
/// an integer `"__row"` in `0..row_count` and a `"value"` mappable by
/// [`json_to_cell`]; row indices must be unique. Because the output is
/// sorted, unique and in-bounds, a result with exactly `row_count`
/// rows covers every row exactly once, in row order — the contract
/// [`plan_add_column_writeback`] relies on.
pub fn parse_writeback_rows(
    json: &str,
    row_count: usize,
) -> Result<Vec<(usize, CellValue)>, WritebackError> {
    let value: Value =
        serde_json::from_str(json).map_err(|e| WritebackError::InvalidJson(e.to_string()))?;
    let rows = value.as_array().ok_or_else(|| {
        WritebackError::InvalidJson("expected a JSON array of rows".to_string())
    })?;
    if rows.len() > MAX_WRITEBACK_CHANGES {
        return Err(WritebackError::TooManyChanges {
            limit: MAX_WRITEBACK_CHANGES,
            got: rows.len(),
        });
    }
    let mut changes: Vec<(usize, CellValue)> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let obj = row
            .as_object()
            .ok_or(WritebackError::InvalidRow { index })?;
        let row_value = obj
            .get(ROW_FIELD)
            .ok_or(WritebackError::MissingField {
                index,
                field: ROW_FIELD,
            })?;
        let row_index = row_value
            .as_u64()
            .map(|v| v as usize)
            .ok_or(WritebackError::BadRowIndex { index })?;
        if row_index >= row_count {
            return Err(WritebackError::RowOutOfBounds {
                row: row_index,
                len: row_count,
            });
        }
        let cell_json = obj
            .get(VALUE_FIELD)
            .ok_or(WritebackError::MissingField {
                index,
                field: VALUE_FIELD,
            })?;
        let cell = json_to_cell(cell_json)?;
        changes.push((row_index, cell));
    }
    changes.sort_by_key(|(row, _)| *row);
    for pair in changes.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(WritebackError::DuplicateRow { row: pair[0].0 });
        }
    }
    Ok(changes)
}

// ----- operation planning (pure, host-tested) -----

/// Builds the [`Operation::MassEdit`] that applies a write-back result
/// to column `col` of `grid`. Prior cell state (value, recon data,
/// extension data) is captured by [`Operation::mass_edit`] so undo
/// restores it exactly; cells already holding the new value are
/// skipped as no-ops.
pub fn plan_column_writeback(
    grid: &Grid,
    col: usize,
    json: &str,
) -> Result<Operation, WritebackError> {
    let changes = parse_writeback_rows(json, grid.len())?;
    Operation::mass_edit(grid, col, changes).map_err(WritebackError::Core)
}

/// Validates an add-column request against the grid: insert index
/// (`0..=column count`, matching [`Grid::insert_column`]), non-empty
/// unique name.
fn validate_add_column_name(
    grid: &Grid,
    index: usize,
    name: &str,
) -> Result<(), WritebackError> {
    let width = grid.column_model().len();
    if index > width {
        return Err(WritebackError::ColumnIndexOutOfBounds { index, len: width });
    }
    if name.is_empty() {
        return Err(WritebackError::EmptyColumnName);
    }
    if grid.column_model().names().iter().any(|n| n == name) {
        return Err(WritebackError::DuplicateColumnName(name.to_string()));
    }
    Ok(())
}

/// Builds the [`Operation::AddColumn`] that adds a DuckDB-computed
/// column to `grid` at `index` with the given `name`. The result must
/// cover **every** row exactly once (enforced via
/// [`parse_writeback_rows`]'s sorted/unique/in-bounds guarantees plus
/// the count check); values are captured in the operation in row
/// order, so apply and redo are pure writes.
pub fn plan_add_column_writeback(
    grid: &Grid,
    index: usize,
    name: &str,
    json: &str,
) -> Result<Operation, WritebackError> {
    validate_add_column_name(grid, index, name)?;
    let changes = parse_writeback_rows(json, grid.len())?;
    if changes.len() != grid.len() {
        return Err(WritebackError::IncompleteColumn {
            expected: grid.len(),
            got: changes.len(),
        });
    }
    let values: Vec<CellValue> = changes.into_iter().map(|(_, cell)| cell).collect();
    Ok(Operation::AddColumn {
        index,
        name: name.to_string(),
        values,
        old_key_column_index: grid.column_model().key_column_index(),
    })
}

// ----- module-generated SQL shapes (v1 whitelist) -----

/// A whitelisted text transform for [`WritebackShape::TextTransform`].
///
/// Semantics are DuckDB's, with CLI-verified deviations from Rust
/// documented in the module docs (`trim` strips spaces only; `upper`
/// maps `ß` to `ẞ`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTransform {
    /// DuckDB `trim` (space characters only).
    Trim,
    /// DuckDB `lower`.
    Lower,
    /// DuckDB `upper`.
    Upper,
}

impl TextTransform {
    fn as_sql(&self, col_sql: &str) -> String {
        match self {
            TextTransform::Trim => format!("trim({col_sql})"),
            TextTransform::Lower => format!("lower({col_sql})"),
            TextTransform::Upper => format!("upper({col_sql})"),
        }
    }
}

/// A module-generated mass-edit statement shape (v1 whitelist). The
/// executors take these structured values — never SQL strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WritebackShape {
    /// Replace every cell of `col` equal to `from` with the literal
    /// `to` (case-sensitive equality, matching Rust string equality).
    /// `from: None` fills NULL cells instead (a fill-null edit).
    ReplaceLiteral {
        /// Target column index.
        col: usize,
        /// The text to match, or `None` to match NULL cells.
        from: Option<String>,
        /// The replacement literal.
        to: String,
    },
    /// Apply a whitelisted text transform to every non-null cell of
    /// `col`.
    TextTransform {
        /// Target column index.
        col: usize,
        /// The transform to apply.
        transform: TextTransform,
    },
}

impl WritebackShape {
    /// The grid column the shape edits.
    pub fn target_col(&self) -> usize {
        match self {
            WritebackShape::ReplaceLiteral { col, .. } => *col,
            WritebackShape::TextTransform { col, .. } => *col,
        }
    }
}

/// The SQL for a mass-edit shape: `SELECT rowid AS "__row", <expr> AS
/// "value" FROM <table> WHERE <predicate> ORDER BY "__row"`. Literals
/// go through [`super::escape_literal`]; NUL bytes are rejected
/// fail-fast. Shape validated against the DuckDB CLI.
pub fn mass_edit_sql(table: &str, shape: &WritebackShape) -> Result<String, WritebackError> {
    if table.is_empty() {
        return Err(WritebackError::EmptyTableName);
    }
    let table_sql = escape_identifier(table);
    match shape {
        WritebackShape::ReplaceLiteral { col, from, to } => {
            if to.contains('\0') {
                return Err(WritebackError::NulByteInLiteral);
            }
            let col_sql = text_column(*col);
            let predicate = match from {
                Some(from) => {
                    if from.contains('\0') {
                        return Err(WritebackError::NulByteInLiteral);
                    }
                    format!("{col_sql} = {}", super::escape_literal(from))
                }
                None => format!("{col_sql} IS NULL"),
            };
            Ok(format!(
                "SELECT rowid AS \"{ROW_FIELD}\", {} AS \"{VALUE_FIELD}\" FROM {table_sql} WHERE {predicate} ORDER BY \"{ROW_FIELD}\"",
                super::escape_literal(to)
            ))
        }
        WritebackShape::TextTransform { col, transform } => {
            let col_sql = text_column(*col);
            let expr = transform.as_sql(&col_sql);
            Ok(format!(
                "SELECT rowid AS \"{ROW_FIELD}\", {expr} AS \"{VALUE_FIELD}\" FROM {table_sql} WHERE {col_sql} IS NOT NULL ORDER BY \"{ROW_FIELD}\""
            ))
        }
    }
}

/// A module-generated add-column statement shape (v1 whitelist).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddColumnShape {
    /// 1-based row numbers (`rowid + 1`; BIGINT, arrives as a JSON
    /// number and becomes a [`CellValue::Number`]).
    RowNumber,
    /// A copy of another column's rendered text — a **lossy text
    /// round-trip** (numbers/booleans/dates become strings); allowed
    /// and documented for type fidelity.
    CopyText {
        /// Source column index.
        from_col: usize,
    },
    /// A copy of another column's finite-number shadow (NULL for
    /// non-numeric cells).
    CopyNumber {
        /// Source column index.
        from_col: usize,
    },
}

/// The SQL for an add-column shape: `SELECT rowid AS "__row", <expr>
/// AS "value" FROM <table> ORDER BY "__row"` — no WHERE, so every row
/// is covered. Shape validated against the DuckDB CLI.
pub fn add_column_sql(
    table: &str,
    shape: &AddColumnShape,
) -> Result<String, WritebackError> {
    if table.is_empty() {
        return Err(WritebackError::EmptyTableName);
    }
    let table_sql = escape_identifier(table);
    let expr = match shape {
        AddColumnShape::RowNumber => "rowid + 1".to_string(),
        AddColumnShape::CopyText { from_col } => text_column(*from_col),
        AddColumnShape::CopyNumber { from_col } => number_column(*from_col),
    };
    Ok(format!(
        "SELECT rowid AS \"{ROW_FIELD}\", {expr} AS \"{VALUE_FIELD}\" FROM {table_sql} ORDER BY \"{ROW_FIELD}\""
    ))
}

// ----- request validation (shared by the executors) -----

fn validate_mass_edit_request(
    grid: &Grid,
    shape: &WritebackShape,
) -> Result<(), WritebackError> {
    let width = grid.column_model().len();
    let col = shape.target_col();
    if col >= width {
        return Err(WritebackError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    Ok(())
}

fn validate_add_column_request(
    grid: &Grid,
    index: usize,
    name: &str,
    shape: &AddColumnShape,
) -> Result<(), WritebackError> {
    validate_add_column_name(grid, index, name)?;
    let from_col = match shape {
        AddColumnShape::RowNumber => return Ok(()),
        AddColumnShape::CopyText { from_col } | AddColumnShape::CopyNumber { from_col } => *from_col,
    };
    let width = grid.column_model().len();
    if from_col >= width {
        return Err(WritebackError::ColumnIndexOutOfBounds {
            index: from_col,
            len: width,
        });
    }
    Ok(())
}

// ----- wasm32 executors + host stubs -----

/// Runs one generated statement (wasm32).
#[cfg(target_arch = "wasm32")]
async fn run_sql(sql: &str) -> Result<String, DuckDbError> {
    super::validate_query(sql).map_err(DuckDbError::InvalidSql)?;
    bindings::query(sql).await.map_err(DuckDbError::Failed)
}

/// Runs a module-generated mass-edit query and builds the undoable
/// [`Operation::MassEdit`] for it.
///
/// Freshness: the grid is **re-loaded first** inside this
/// call, so the query never runs over a stale snapshot. Contract: the
/// caller must not mutate the grid between this call and applying the
/// returned operation via `History::execute`.
///
/// Host targets: planning, request validation and SQL validation still
/// run (all pure and unit-tested), then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn mass_edit_query(
    grid: &Grid,
    table: &str,
    shape: &WritebackShape,
) -> Result<Operation, DuckDbError> {
    validate_mass_edit_request(grid, shape).map_err(plan_err)?;
    super::load_grid_batched(grid, table).await?;
    let sql = mass_edit_sql(table, shape).map_err(plan_err)?;
    let json = run_sql(&sql).await?;
    plan_column_writeback(grid, shape.target_col(), &json).map_err(plan_err)
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn mass_edit_query(
    grid: &Grid,
    table: &str,
    shape: &WritebackShape,
) -> Result<Operation, DuckDbError> {
    let _ = super::plan_grid_load(grid, table).map_err(DuckDbError::Load)?;
    validate_mass_edit_request(grid, shape).map_err(plan_err)?;
    let sql = mass_edit_sql(table, shape).map_err(plan_err)?;
    super::validate_query(&sql).map_err(DuckDbError::InvalidSql)?;
    Err(DuckDbError::Unavailable)
}

// ----- batch write-back (Batch-gated) -----

/// Validates a batch of shapes and returns the per-shape SQL
/// (module-generated shapes only, via [`mass_edit_sql`]). Pure,
/// host-tested. An empty batch is rejected fail-fast.
fn batch_statements(
    shapes: &[WritebackShape],
    table: &str,
) -> Result<Vec<String>, WritebackError> {
    if shapes.is_empty() {
        return Err(WritebackError::EmptyBatch);
    }
    shapes
        .iter()
        .map(|shape| mass_edit_sql(table, shape))
        .collect()
}

/// Adds `additional` to the running change total, enforcing
/// [`MAX_WRITEBACK_CHANGES`] on the **sum across the whole batch**
/// (not per column). Returns the new running total. Pure, host-tested.
pub fn check_batch_change_cap(
    total: usize,
    additional: usize,
) -> Result<usize, WritebackError> {
    let new_total = total
        .checked_add(additional)
        .ok_or(WritebackError::TooManyChanges {
            limit: MAX_WRITEBACK_CHANGES,
            got: usize::MAX,
        })?;
    if new_total > MAX_WRITEBACK_CHANGES {
        return Err(WritebackError::TooManyChanges {
            limit: MAX_WRITEBACK_CHANGES,
            got: new_total,
        });
    }
    Ok(new_total)
}

/// Executes a batch of mass-edit write-backs against ONE grid snapshot
/// and returns them as a single atomic [`Operation::Batch`] (one
/// undoable history entry, reverted in reverse order).
///
/// - **One grid load**: all per-column SELECTs run
///   against the same snapshot — unlike N calls to [`mass_edit_query`],
///   which would reload per column. The same between-query-and-execute
///   contract applies: the caller must not mutate the grid between this
///   call and applying the returned operations.
/// - **Module-generated shapes only** ([`mass_edit_sql`]); every
///   column is validated up front, fail-fast before any load.
/// - [`MAX_WRITEBACK_CHANGES`] is enforced on the **sum** of changes
///   across the whole batch via [`check_batch_change_cap`] (each
///   individual result is additionally bounded by
///   [`parse_writeback_rows`]'s own per-result cap).
///
/// Host targets: validation, planning and SQL validation still run
/// (all pure and unit-tested), then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn mass_edit_batch_query(
    grid: &Grid,
    table: &str,
    shapes: &[WritebackShape],
) -> Result<Operation, DuckDbError> {
    for shape in shapes {
        validate_mass_edit_request(grid, shape).map_err(plan_err)?;
    }
    let statements = batch_statements(shapes, table).map_err(plan_err)?;
    // ONE load for the whole batch: every SELECT below sees the same
    // snapshot.
    super::load_grid_batched(grid, table).await?;
    let mut operations = Vec::with_capacity(shapes.len());
    let mut total_changes = 0usize;
    for (shape, sql) in shapes.iter().zip(statements.iter()) {
        let json = run_sql(sql).await?;
        let changes = parse_writeback_rows(&json, grid.len()).map_err(plan_err)?;
        total_changes =
            check_batch_change_cap(total_changes, changes.len()).map_err(plan_err)?;
        // Build the operation from the already-parsed changes (avoids
        // the double parse plan_column_writeback would do).
        let op = Operation::mass_edit(grid, shape.target_col(), changes)
            .map_err(|err| plan_err(WritebackError::Core(err)))?;
        operations.push(op);
    }
    // One atomic history entry: Operation::batch re-validates every
    // inner op against the original grid up front (all-or-nothing).
    Operation::batch(grid, operations).map_err(|err| plan_err(WritebackError::Core(err)))
}

/// Host stub: validates and plans, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn mass_edit_batch_query(
    grid: &Grid,
    table: &str,
    shapes: &[WritebackShape],
) -> Result<Operation, DuckDbError> {
    for shape in shapes {
        validate_mass_edit_request(grid, shape).map_err(plan_err)?;
    }
    let statements = batch_statements(shapes, table).map_err(plan_err)?;
    let _ = super::plan_grid_load(grid, table).map_err(DuckDbError::Load)?;
    for sql in &statements {
        super::validate_query(sql).map_err(DuckDbError::InvalidSql)?;
    }
    Err(DuckDbError::Unavailable)
}

/// Runs a module-generated add-column query and builds the undoable
/// [`Operation::AddColumn`] for it.
///
/// Freshness: the grid is **re-loaded first** inside this
/// call; the same between-query-and-execute contract as
/// [`mass_edit_query`] applies. The result must cover every grid row
/// (enforced by [`plan_add_column_writeback`]).
///
/// Host targets: planning, request validation and SQL validation still
/// run, then reports [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn add_column_query(
    grid: &Grid,
    table: &str,
    index: usize,
    name: &str,
    shape: &AddColumnShape,
) -> Result<Operation, DuckDbError> {
    validate_add_column_request(grid, index, name, shape).map_err(plan_err)?;
    super::load_grid_batched(grid, table).await?;
    let sql = add_column_sql(table, shape).map_err(plan_err)?;
    let json = run_sql(&sql).await?;
    plan_add_column_writeback(grid, index, name, &json).map_err(plan_err)
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn add_column_query(
    grid: &Grid,
    table: &str,
    index: usize,
    name: &str,
    shape: &AddColumnShape,
) -> Result<Operation, DuckDbError> {
    let _ = super::plan_grid_load(grid, table).map_err(DuckDbError::Load)?;
    validate_add_column_request(grid, index, name, shape).map_err(plan_err)?;
    let sql = add_column_sql(table, shape).map_err(plan_err)?;
    super::validate_query(&sql).map_err(DuckDbError::InvalidSql)?;
    Err(DuckDbError::Unavailable)
}

// ----- write-back round-trip proofs (P3) -----

/// Base for the sentinel value used by the mass-edit proof; suffixed
/// with `_` until it is unique among column 0's rendered texts.
pub const PROOF_SENTINEL_BASE: &str = "__proof_sentinel";
/// Base for the column name used by the add-column proof; suffixed
/// with `_` until unique among the grid's column names.
pub const PROOF_ADD_COLUMN_BASE: &str = "__proof_add";

/// Picks the mass-edit shape for the write-back proof: a
/// `ReplaceLiteral` edit on column 0 that is guaranteed to change at
/// least one row of any non-empty grid — replacing the first non-null
/// cell's rendered text with a unique sentinel, or filling NULL cells
/// when column 0 is all-null. Returns `None` for empty grids (the
/// proof is vacuous there and passes without running).
///
/// Only `ReplaceLiteral` shapes are used: their semantics (rendered-
/// text equality, NULL matching) have exact pure-Rust equivalents,
/// unlike the text transforms whose DuckDB semantics deviate from
/// Rust's (see the module docs).
pub fn pick_mass_edit_proof_shape(grid: &Grid) -> Option<WritebackShape> {
    if grid.is_empty() || grid.column_model().is_empty() {
        return None;
    }
    let mut sentinel = PROOF_SENTINEL_BASE.to_string();
    let texts: std::collections::HashSet<String> = grid
        .rows()
        .iter()
        .filter_map(|row| {
            let value = row.get(0).expect("row width invariant").value();
            if matches!(value, CellValue::Null) {
                None
            } else {
                Some(value.to_string())
            }
        })
        .collect();
    while texts.contains(&sentinel) {
        sentinel.push('_');
    }
    for row in grid.rows() {
        let value = row.get(0).expect("row width invariant").value();
        if !matches!(value, CellValue::Null) {
            return Some(WritebackShape::ReplaceLiteral {
                col: 0,
                from: Some(value.to_string()),
                to: sentinel,
            });
        }
    }
    // Column 0 is all NULL: fill-null changes every row.
    Some(WritebackShape::ReplaceLiteral {
        col: 0,
        from: None,
        to: sentinel,
    })
}

/// The pure-Rust reference for a `ReplaceLiteral` mass edit: a clone
/// of `grid` where every column-`col` cell whose rendered text equals
/// `from` (NULL cells never match a `Some` text — the loaded text
/// column holds NULL for them) — or every NULL cell when `from` is
/// `None` — is replaced by a fresh `String(to)` cell (a fresh cell
/// mirrors apply's semantics: value edits clear recon and extension
/// data).
pub fn expected_mass_edit_grid(
    grid: &Grid,
    col: usize,
    from: Option<&str>,
    to: &str,
) -> Result<Grid, RefineError> {
    if col >= grid.column_model().len() {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: grid.column_model().len(),
        });
    }
    let mut expected = grid.clone();
    for i in 0..expected.len() {
        let cell = expected
            .row_mut(i)?
            .get_mut(col)
            .expect("row width invariant");
        let matches = match from {
            Some(from) => {
                !matches!(cell.value(), CellValue::Null) && cell.value().to_string() == from
            }
            None => matches!(cell.value(), CellValue::Null),
        };
        if matches {
            *cell = Cell::new(CellValue::String(to.to_string()));
        }
    }
    Ok(expected)
}

/// A column name for the add-column proof, unique among the grid's
/// column names.
pub fn proof_add_column_name(grid: &Grid) -> String {
    let mut name = PROOF_ADD_COLUMN_BASE.to_string();
    while grid.column_model().names().iter().any(|n| n == &name) {
        name.push('_');
    }
    name
}

/// The pure-Rust reference for a `RowNumber` add-column write-back: a
/// clone of `grid` with a new column at `index` holding 1-based row
/// numbers as `Number` cells (built through [`Grid::insert_column`],
/// independent of the `Operation` machinery).
pub fn expected_add_column_grid(
    grid: &Grid,
    index: usize,
    name: &str,
) -> Result<Grid, RefineError> {
    let mut expected = grid.clone();
    let values: Vec<CellValue> = (0..grid.len())
        .map(|i| CellValue::Number((i + 1) as f64))
        .collect();
    expected.insert_column(index, name, values)?;
    Ok(expected)
}

/// Proves the mass-edit write-back round-trip on a clone of `grid`:
/// run the module-generated query, build the operation, apply it, and
/// verify the result equals the pure-Rust reference
/// ([`expected_mass_edit_grid`]); then undo and verify the clone is
/// byte-identical to the original grid. Empty grids pass vacuously
/// (no shape to prove).
///
/// Subject to [`MAX_WRITEBACK_CHANGES`]: grids larger than the cap
/// record a failure at this step (v1 limitation).
///
/// Host targets: the pure reference still runs (shape picking +
/// expected grid), then reports unavailable like the other `prove_*`
/// stubs.
#[cfg(target_arch = "wasm32")]
pub async fn prove_writeback_mass_edit(grid: &Grid, table: &str) -> Result<(), PushdownError> {
    let Some(shape) = pick_mass_edit_proof_shape(grid) else {
        return Ok(());
    };
    let (col, from, to) = match &shape {
        WritebackShape::ReplaceLiteral { col, from, to } => (col, from.as_deref(), to.as_str()),
        WritebackShape::TextTransform { .. } => {
            return Err(PushdownError::ProofMismatch(
                "unexpected transform shape in mass-edit proof".to_string(),
            ))
        }
    };
    let op = mass_edit_query(grid, table, &shape).await?;
    let expected = expected_mass_edit_grid(grid, *col, from, to)?;
    let mut clone = grid.clone();
    let mut history = History::new();
    history.execute(op, &mut clone)?;
    if clone != expected {
        return Err(PushdownError::ProofMismatch(
            "mass-edit write-back: applied grid differs from the pure-Rust reference".to_string(),
        ));
    }
    if !history.undo(&mut clone) || clone != *grid {
        return Err(PushdownError::ProofMismatch(
            "mass-edit write-back: undo did not restore the original grid".to_string(),
        ));
    }
    Ok(())
}

/// Host stub: runs the pure reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_writeback_mass_edit(grid: &Grid, _table: &str) -> Result<(), PushdownError> {
    if let Some(WritebackShape::ReplaceLiteral { col, from, to }) = pick_mass_edit_proof_shape(grid)
    {
        let _ = expected_mass_edit_grid(grid, col, from.as_deref(), &to)?;
    }
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

/// Proves the add-column write-back round-trip on a clone of `grid`:
/// run the `RowNumber` query, build the operation, apply it, verify
/// against the pure-Rust reference ([`expected_add_column_grid`]),
/// then undo and verify the original grid is restored.
///
/// Subject to [`MAX_WRITEBACK_CHANGES`] (v1 limitation, as above).
///
/// Host targets: the pure reference still runs, then reports
/// unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn prove_writeback_add_column(grid: &Grid, table: &str) -> Result<(), PushdownError> {
    let name = proof_add_column_name(grid);
    let index = grid.column_model().len();
    let op = add_column_query(grid, table, index, &name, &AddColumnShape::RowNumber).await?;
    let expected = expected_add_column_grid(grid, index, &name)?;
    let mut clone = grid.clone();
    let mut history = History::new();
    history.execute(op, &mut clone)?;
    if clone != expected {
        return Err(PushdownError::ProofMismatch(
            "add-column write-back: applied grid differs from the pure-Rust reference".to_string(),
        ));
    }
    if !history.undo(&mut clone) || clone != *grid {
        return Err(PushdownError::ProofMismatch(
            "add-column write-back: undo did not restore the original grid".to_string(),
        ));
    }
    Ok(())
}

/// Host stub: runs the pure reference, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn prove_writeback_add_column(grid: &Grid, _table: &str) -> Result<(), PushdownError> {
    let name = proof_add_column_name(grid);
    let _ = expected_add_column_grid(grid, grid.column_model().len(), &name)?;
    Err(PushdownError::DuckDb(DuckDbError::Unavailable))
}

#[cfg(test)]
mod tests {
    use super::*;
    use refiners_core::{ColumnModel, History, Recon, ReconJudgment, Row};

    fn grid(names: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap();
        let rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    // ----- json_to_cell -----

    #[test]
    fn json_to_cell_maps_each_json_type() {
        assert_eq!(json_to_cell(&Value::Null).unwrap(), CellValue::Null);
        assert_eq!(
            json_to_cell(&Value::Bool(true)).unwrap(),
            CellValue::boolean(true)
        );
        assert_eq!(
            json_to_cell(&serde_json::json!(3.5)).unwrap(),
            CellValue::number(3.5)
        );
        assert_eq!(
            json_to_cell(&serde_json::json!("text")).unwrap(),
            CellValue::string("text")
        );
        // Integers arrive as JSON numbers and become Number cells.
        assert_eq!(
            json_to_cell(&serde_json::json!(42)).unwrap(),
            CellValue::number(42.0)
        );
    }

    #[test]
    fn json_to_cell_rejects_arrays_and_objects() {
        assert_eq!(
            json_to_cell(&serde_json::json!([1, 2])),
            Err(WritebackError::InvalidValueType { found: "array" })
        );
        assert_eq!(
            json_to_cell(&serde_json::json!({"a": 1})),
            Err(WritebackError::InvalidValueType { found: "object" })
        );
    }

    // ----- parse_writeback_rows -----

    #[test]
    fn parse_reads_rows_and_sorts_by_row_index() {
        // Deliberately out of order: the output must be sorted.
        let json = r#"[{"__row":2,"value":"c"},{"__row":0,"value":null},{"__row":1,"value":7}]"#;
        let changes = parse_writeback_rows(json, 3).unwrap();
        assert_eq!(
            changes,
            vec![
                (0, CellValue::Null),
                (1, CellValue::number(7.0)),
                (2, CellValue::string("c")),
            ]
        );
        assert!(parse_writeback_rows("[]", 0).unwrap().is_empty());
    }

    #[test]
    fn parse_rejects_malformed_results() {
        // Not JSON / not an array.
        assert!(matches!(
            parse_writeback_rows("not json", 1),
            Err(WritebackError::InvalidJson(_))
        ));
        assert!(matches!(
            parse_writeback_rows("{}", 1),
            Err(WritebackError::InvalidJson(_))
        ));
        // Row not an object.
        assert_eq!(
            parse_writeback_rows(r#"[42]"#, 1),
            Err(WritebackError::InvalidRow { index: 0 })
        );
        // Missing fields.
        assert_eq!(
            parse_writeback_rows(r#"[{"value":1}]"#, 1),
            Err(WritebackError::MissingField {
                index: 0,
                field: ROW_FIELD
            })
        );
        assert_eq!(
            parse_writeback_rows(r#"[{"__row":0}]"#, 1),
            Err(WritebackError::MissingField {
                index: 0,
                field: VALUE_FIELD
            })
        );
        // Non-integer / negative row index.
        assert_eq!(
            parse_writeback_rows(r#"[{"__row":1.5,"value":null}]"#, 2),
            Err(WritebackError::BadRowIndex { index: 0 })
        );
        assert_eq!(
            parse_writeback_rows(r#"[{"__row":-1,"value":null}]"#, 2),
            Err(WritebackError::BadRowIndex { index: 0 })
        );
        // Out of bounds.
        assert_eq!(
            parse_writeback_rows(r#"[{"__row":3,"value":null}]"#, 3),
            Err(WritebackError::RowOutOfBounds { row: 3, len: 3 })
        );
        // Duplicate row indices (even non-adjacent in the input).
        assert_eq!(
            parse_writeback_rows(
                r#"[{"__row":1,"value":"a"},{"__row":0,"value":"b"},{"__row":1,"value":"c"}]"#,
                3
            ),
            Err(WritebackError::DuplicateRow { row: 1 })
        );
        // Unmappable value.
        assert_eq!(
            parse_writeback_rows(r#"[{"__row":0,"value":[1]}]"#, 1),
            Err(WritebackError::InvalidValueType { found: "array" })
        );
    }

    #[test]
    fn parse_enforces_the_change_count_cap() {
        let build = |n: usize| {
            let mut json = String::from("[");
            for i in 0..n {
                if i > 0 {
                    json.push(',');
                }
                json.push_str(&format!("{{\"__row\":{i},\"value\":null}}"));
            }
            json.push(']');
            json
        };
        // At the cap: accepted.
        let at_cap = build(MAX_WRITEBACK_CHANGES);
        let changes = parse_writeback_rows(&at_cap, MAX_WRITEBACK_CHANGES).unwrap();
        assert_eq!(changes.len(), MAX_WRITEBACK_CHANGES);
        // One over: rejected fail-fast.
        let over = build(MAX_WRITEBACK_CHANGES + 1);
        assert_eq!(
            parse_writeback_rows(&over, MAX_WRITEBACK_CHANGES + 1),
            Err(WritebackError::TooManyChanges {
                limit: MAX_WRITEBACK_CHANGES,
                got: MAX_WRITEBACK_CHANGES + 1
            })
        );
    }

    // ----- SQL generation (shapes validated against the DuckDB CLI) -----

    #[test]
    fn mass_edit_sql_matches_cli_validated_shapes() {
        // ReplaceLiteral with a match value.
        assert_eq!(
            mass_edit_sql(
                "t",
                &WritebackShape::ReplaceLiteral {
                    col: 0,
                    from: Some("old".to_string()),
                    to: "new".to_string()
                }
            )
            .unwrap(),
            "SELECT rowid AS \"__row\", 'new' AS \"value\" FROM \"t\" WHERE \"c0\" = 'old' ORDER BY \"__row\""
        );
        // Fill-null variant.
        assert_eq!(
            mass_edit_sql(
                "t",
                &WritebackShape::ReplaceLiteral {
                    col: 0,
                    from: None,
                    to: "filled".to_string()
                }
            )
            .unwrap(),
            "SELECT rowid AS \"__row\", 'filled' AS \"value\" FROM \"t\" WHERE \"c0\" IS NULL ORDER BY \"__row\""
        );
        // Text transforms.
        assert_eq!(
            mass_edit_sql(
                "t",
                &WritebackShape::TextTransform {
                    col: 0,
                    transform: TextTransform::Lower
                }
            )
            .unwrap(),
            "SELECT rowid AS \"__row\", lower(\"c0\") AS \"value\" FROM \"t\" WHERE \"c0\" IS NOT NULL ORDER BY \"__row\""
        );
        assert!(mass_edit_sql(
            "t",
            &WritebackShape::TextTransform {
                col: 1,
                transform: TextTransform::Upper
            }
        )
        .unwrap()
        .contains("upper(\"c1\")"));
        assert!(mass_edit_sql(
            "t",
            &WritebackShape::TextTransform {
                col: 1,
                transform: TextTransform::Trim
            }
        )
        .unwrap()
        .contains("trim(\"c1\")"));
    }

    #[test]
    fn mass_edit_sql_escapes_literals_and_rejects_nul() {
        // Quotes are doubled (standard-conforming literals).
        let sql = mass_edit_sql(
            "t",
            &WritebackShape::ReplaceLiteral {
                col: 0,
                from: Some("O'Brien".to_string()),
                to: "it's".to_string(),
            },
        )
        .unwrap();
        assert!(sql.contains("\"c0\" = 'O''Brien'"));
        assert!(sql.contains("'it''s' AS \"value\""));
        // Table names are quoted identifiers.
        assert!(mass_edit_sql(
            "my\"table",
            &WritebackShape::ReplaceLiteral {
                col: 0,
                from: None,
                to: "x".to_string()
            }
        )
        .unwrap()
        .contains("FROM \"my\"\"table\""));
        // NUL bytes rejected fail-fast; empty table rejected.
        assert_eq!(
            mass_edit_sql(
                "t",
                &WritebackShape::ReplaceLiteral {
                    col: 0,
                    from: Some("bad\0news".to_string()),
                    to: "x".to_string()
                }
            ),
            Err(WritebackError::NulByteInLiteral)
        );
        assert_eq!(
            mass_edit_sql(
                "t",
                &WritebackShape::ReplaceLiteral {
                    col: 0,
                    from: None,
                    to: "bad\0news".to_string()
                }
            ),
            Err(WritebackError::NulByteInLiteral)
        );
        assert_eq!(
            mass_edit_sql(
                "",
                &WritebackShape::ReplaceLiteral {
                    col: 0,
                    from: None,
                    to: "x".to_string()
                }
            ),
            Err(WritebackError::EmptyTableName)
        );
    }

    #[test]
    fn add_column_sql_matches_cli_validated_shapes() {
        // Row numbers.
        assert_eq!(
            add_column_sql("t", &AddColumnShape::RowNumber).unwrap(),
            "SELECT rowid AS \"__row\", rowid + 1 AS \"value\" FROM \"t\" ORDER BY \"__row\""
        );
        // Text copy and number-shadow copy.
        assert_eq!(
            add_column_sql("t", &AddColumnShape::CopyText { from_col: 1 }).unwrap(),
            "SELECT rowid AS \"__row\", \"c1\" AS \"value\" FROM \"t\" ORDER BY \"__row\""
        );
        assert_eq!(
            add_column_sql("t", &AddColumnShape::CopyNumber { from_col: 1 }).unwrap(),
            "SELECT rowid AS \"__row\", \"c1__num\" AS \"value\" FROM \"t\" ORDER BY \"__row\""
        );
        assert_eq!(
            add_column_sql("", &AddColumnShape::RowNumber),
            Err(WritebackError::EmptyTableName)
        );
    }

    #[test]
    fn generated_sql_passes_the_query_validator() {
        for sql in [
            mass_edit_sql(
                "t",
                &WritebackShape::ReplaceLiteral {
                    col: 0,
                    from: Some("old".to_string()),
                    to: "new".to_string(),
                },
            )
            .unwrap(),
            mass_edit_sql(
                "t",
                &WritebackShape::ReplaceLiteral {
                    col: 0,
                    from: None,
                    to: "x".to_string(),
                },
            )
            .unwrap(),
            mass_edit_sql(
                "t",
                &WritebackShape::TextTransform {
                    col: 0,
                    transform: TextTransform::Lower,
                },
            )
            .unwrap(),
            // A semicolon inside a literal must not confuse the
            // single-statement heuristic.
            mass_edit_sql(
                "t",
                &WritebackShape::ReplaceLiteral {
                    col: 0,
                    from: Some("a;b".to_string()),
                    to: "c;d".to_string(),
                },
            )
            .unwrap(),
            add_column_sql("t", &AddColumnShape::RowNumber).unwrap(),
            add_column_sql("t", &AddColumnShape::CopyNumber { from_col: 2 }).unwrap(),
        ] {
            assert!(
                super::super::validate_query(&sql).is_ok(),
                "SQL failed validation: {sql}"
            );
            assert!(!super::super::has_stacked_statements(&sql));
        }
    }

    // ----- operation planning -----

    #[test]
    fn plan_column_writeback_builds_a_mass_edit() {
        let g = grid(
            &["city"],
            vec![
                vec![CellValue::string("old")],
                vec![CellValue::string("new")],
                vec![CellValue::Null],
            ],
        );
        let json = r#"[{"__row":0,"value":"new"},{"__row":2,"value":"filled"}]"#;
        let op = plan_column_writeback(&g, 0, json).unwrap();
        match op {
            Operation::MassEdit { col, changes } => {
                assert_eq!(col, 0);
                // Row 1 already holds "new" and is not in the result;
                // both result rows produce changes.
                assert_eq!(changes.len(), 2);
                assert_eq!(changes[0].row, 0);
                assert_eq!(changes[0].old, CellValue::string("old"));
                assert_eq!(changes[0].new, CellValue::string("new"));
                assert_eq!(changes[1].row, 2);
                assert_eq!(changes[1].old, CellValue::Null);
            }
            other => panic!("expected MassEdit, got {other:?}"),
        }
        // Bad column surfaces as a Core error.
        assert!(matches!(
            plan_column_writeback(&g, 5, json),
            Err(WritebackError::Core(
                RefineError::ColumnIndexOutOfBounds { index: 5, len: 1 }
            ))
        ));
    }

    #[test]
    fn plan_add_column_writeback_builds_an_add_column() {
        let g = grid(
            &["a"],
            vec![vec![CellValue::string("x")], vec![CellValue::string("y")]],
        );
        // CLI-validated shape: 1-based row numbers.
        let json = r#"[{"__row":0,"value":1},{"__row":1,"value":2}]"#;
        let op = plan_add_column_writeback(&g, 1, "row_number", json).unwrap();
        match op {
            Operation::AddColumn {
                index,
                name,
                values,
                old_key_column_index,
            } => {
                assert_eq!(index, 1);
                assert_eq!(name, "row_number");
                assert_eq!(
                    values,
                    vec![CellValue::number(1.0), CellValue::number(2.0)]
                );
                assert_eq!(old_key_column_index, g.column_model().key_column_index());
            }
            other => panic!("expected AddColumn, got {other:?}"),
        }
    }

    #[test]
    fn plan_add_column_writeback_validates_request_and_coverage() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let full = r#"[{"__row":0,"value":1}]"#;
        // Incomplete coverage.
        assert_eq!(
            plan_add_column_writeback(&g, 1, "b", "[]"),
            Err(WritebackError::IncompleteColumn {
                expected: 1,
                got: 0
            })
        );
        // Empty name / duplicate name / bad index.
        assert_eq!(
            plan_add_column_writeback(&g, 1, "", full),
            Err(WritebackError::EmptyColumnName)
        );
        assert_eq!(
            plan_add_column_writeback(&g, 1, "a", full),
            Err(WritebackError::DuplicateColumnName("a".to_string()))
        );
        assert_eq!(
            plan_add_column_writeback(&g, 2, "b", full),
            Err(WritebackError::ColumnIndexOutOfBounds { index: 2, len: 1 })
        );
        // Index == width (append) is valid.
        assert!(plan_add_column_writeback(&g, 1, "b", full).is_ok());
    }

    // ----- host proof: apply/revert round-trips -----

    #[test]
    fn mass_edit_apply_then_undo_restores_the_grid_exactly() {
        let mut g = grid(
            &["city"],
            vec![
                vec![CellValue::string("old")],
                vec![CellValue::string("new")],
                vec![CellValue::Null],
                vec![CellValue::string("old")],
            ],
        );
        let original = g.clone();
        // CLI-validated shape: replacing 'old' with 'new'
        // matches rows 0 and 3 (equality is case-sensitive).
        let json = r#"[{"__row":0,"value":"new"},{"__row":3,"value":"new"}]"#;
        let op = plan_column_writeback(&g, 0, json).unwrap();
        let mut history = History::new();
        history.execute(op, &mut g).unwrap();
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("new")
        );
        assert_eq!(
            g.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::string("new")
        );
        // Untouched rows keep their values.
        assert_eq!(g.row(2).unwrap().get(0).unwrap().value(), &CellValue::Null);
        // Undo restores the grid byte-for-byte.
        assert!(history.undo(&mut g));
        assert_eq!(g, original);
        // Redo re-applies.
        assert!(history.redo(&mut g));
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("new")
        );
    }

    #[test]
    fn mass_edit_clears_recon_and_undo_restores_it() {
        let mut g = grid(
            &["city"],
            vec![vec![CellValue::string("old")], vec![CellValue::string("x")]],
        );
        let mut history = History::new();
        // Judge row 0 as matched to a recon candidate.
        let recon = Recon {
            judgment: ReconJudgment::Matched,
            ..Recon::new("test-service")
        };
        let op = Operation::set_recon(&g, 0, 0, Some(recon.clone())).unwrap();
        history.execute(op, &mut g).unwrap();
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().recon(),
            Some(&recon)
        );
        let before_edit = g.clone();
        // A write-back value edit clears the cell's recon data…
        let json = r#"[{"__row":0,"value":"new"}]"#;
        let op = plan_column_writeback(&g, 0, json).unwrap();
        history.execute(op, &mut g).unwrap();
        assert_eq!(g.row(0).unwrap().get(0).unwrap().recon(), None);
        // …and undo restores value AND recon exactly.
        assert!(history.undo(&mut g));
        assert_eq!(g, before_edit);
        assert_eq!(g.row(0).unwrap().get(0).unwrap().recon(), Some(&recon));
    }

    #[test]
    fn add_column_apply_then_undo_restores_the_grid_exactly() {
        let mut g = grid(
            &["a"],
            vec![vec![CellValue::string("x")], vec![CellValue::string("y")]],
        );
        let original = g.clone();
        // CLI-validated shape: 1-based row numbers.
        let json = r#"[{"__row":0,"value":1},{"__row":1,"value":2}]"#;
        let op = plan_add_column_writeback(&g, 1, "row_number", json).unwrap();
        let mut history = History::new();
        history.execute(op, &mut g).unwrap();
        assert_eq!(g.column_model().len(), 2);
        assert_eq!(g.column_model().names()[0], "a");
        assert_eq!(g.column_model().names()[1], "row_number");
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(1.0)
        );
        assert_eq!(
            g.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::number(2.0)
        );
        // Undo removes the column and restores the grid exactly.
        assert!(history.undo(&mut g));
        assert_eq!(g, original);
    }

    #[test]
    fn error_display_is_human_readable() {
        assert!(WritebackError::DuplicateRow { row: 3 }
            .to_string()
            .contains("duplicate"));
        assert!(WritebackError::TooManyChanges {
            limit: MAX_WRITEBACK_CHANGES,
            got: MAX_WRITEBACK_CHANGES + 1
        }
        .to_string()
        .contains("cap"));
        assert_eq!(
            WritebackError::EmptyColumnName.to_string(),
            "column name is empty"
        );
        assert!(plan_err(WritebackError::NulByteInLiteral)
            .to_string()
            .contains("write-back planning failed"));
    }

    // ----- write-back round-trip proofs (P3) -----

    #[test]
    fn pick_mass_edit_proof_shape_guarantees_a_change() {
        // Mixed column: replaces the first non-null cell's text.
        let g = grid(
            &["a"],
            vec![
                vec![CellValue::string("old")],
                vec![CellValue::Null],
                vec![CellValue::number(1.0)],
            ],
        );
        match pick_mass_edit_proof_shape(&g).unwrap() {
            WritebackShape::ReplaceLiteral { col, from, to } => {
                assert_eq!(col, 0);
                assert_eq!(from.as_deref(), Some("old"));
                assert_eq!(to, PROOF_SENTINEL_BASE);
            }
            other => panic!("expected ReplaceLiteral, got {other:?}"),
        }
        // All-null column: fill-null shape.
        let g = grid(&["a"], vec![vec![CellValue::Null], vec![CellValue::Null]]);
        match pick_mass_edit_proof_shape(&g).unwrap() {
            WritebackShape::ReplaceLiteral { from, .. } => assert_eq!(from, None),
            other => panic!("expected ReplaceLiteral, got {other:?}"),
        }
        // Empty grid: vacuous.
        let g = grid(&["a"], vec![]);
        assert!(pick_mass_edit_proof_shape(&g).is_none());
        // Sentinel is unique among the column's rendered texts.
        let g = grid(
            &["a"],
            vec![
                vec![CellValue::string(PROOF_SENTINEL_BASE)],
                vec![CellValue::string("x")],
            ],
        );
        match pick_mass_edit_proof_shape(&g).unwrap() {
            WritebackShape::ReplaceLiteral { to, .. } => {
                assert_eq!(to, format!("{PROOF_SENTINEL_BASE}_"))
            }
            other => panic!("expected ReplaceLiteral, got {other:?}"),
        }
    }

    #[test]
    fn expected_mass_edit_grid_matches_the_operation_path() {
        // Host proxy for the wasm proof: the pure reference must agree
        // with an operation built from a (hand-written, CLI-shaped)
        // query result and applied through History.
        let g = grid(
            &["a"],
            vec![
                vec![CellValue::string("old")],
                vec![CellValue::string("new")],
                vec![CellValue::Null],
                vec![CellValue::string("old")],
            ],
        );
        let shape = pick_mass_edit_proof_shape(&g).unwrap();
        let WritebackShape::ReplaceLiteral { col, from, to } = &shape else {
            panic!("expected ReplaceLiteral")
        };
        assert_eq!(from.as_deref(), Some("old"));
        // Simulated query result (CLI shape): rows 0 and 3 match 'old'.
        let json = format!(
            "[{{\"__row\":0,\"value\":\"{to}\"}},{{\"__row\":3,\"value\":\"{to}\"}}]"
        );
        let op = plan_column_writeback(&g, *col, &json).unwrap();
        let mut applied = g.clone();
        History::new().execute(op, &mut applied).unwrap();
        let expected = expected_mass_edit_grid(&g, *col, from.as_deref(), to).unwrap();
        assert_eq!(applied, expected);
        // The reference replaced exactly the matching rows with fresh
        // String cells; row 1 ('new') and row 2 (NULL) are untouched.
        assert_eq!(
            expected.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("new")
        );
        assert_eq!(expected.row(2).unwrap().get(0).unwrap().value(), &CellValue::Null);
    }

    #[test]
    fn expected_mass_edit_grid_fill_null_matches_operation_path() {
        // An all-null column makes the picker choose the fill-null
        // shape (from = None); every NULL row then appears in the
        // simulated result, matching the reference's replace-all-NULLs
        // semantics.
        let g = grid(
            &["a"],
            vec![vec![CellValue::Null], vec![CellValue::Null]],
        );
        let shape = pick_mass_edit_proof_shape(&g).unwrap();
        let WritebackShape::ReplaceLiteral { col, from, to } = &shape else {
            panic!("expected ReplaceLiteral")
        };
        assert_eq!(from, &None);
        let json = format!(
            "[{{\"__row\":0,\"value\":\"{to}\"}},{{\"__row\":1,\"value\":\"{to}\"}}]"
        );
        let op = plan_column_writeback(&g, *col, &json).unwrap();
        let mut applied = g.clone();
        History::new().execute(op, &mut applied).unwrap();
        let expected = expected_mass_edit_grid(&g, *col, from.as_deref(), to).unwrap();
        assert_eq!(applied, expected);
    }

    #[test]
    fn expected_add_column_grid_matches_the_operation_path() {
        let g = grid(
            &["a"],
            vec![vec![CellValue::string("x")], vec![CellValue::string("y")]],
        );
        let name = proof_add_column_name(&g);
        assert_eq!(name, PROOF_ADD_COLUMN_BASE);
        let index = g.column_model().len();
        // Simulated RowNumber query result (CLI shape).
        let json = r#"[{"__row":0,"value":1},{"__row":1,"value":2}]"#;
        let op = plan_add_column_writeback(&g, index, &name, json).unwrap();
        let mut applied = g.clone();
        History::new().execute(op, &mut applied).unwrap();
        let expected = expected_add_column_grid(&g, index, &name).unwrap();
        assert_eq!(applied, expected);
    }

    #[test]
    fn proof_add_column_name_is_unique() {
        let g = grid(
            &["a", PROOF_ADD_COLUMN_BASE],
            vec![vec![CellValue::Null, CellValue::Null]],
        );
        assert_eq!(proof_add_column_name(&g), format!("{PROOF_ADD_COLUMN_BASE}_"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn host_writeback_proof_stubs_run_references_then_report_unavailable() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::number(1.0)]],
        );
        let mut f = std::pin::pin!(prove_writeback_mass_edit(&g, "t"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::DuckDb(DuckDbError::Unavailable))) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(prove_writeback_add_column(&g, "t"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::DuckDb(DuckDbError::Unavailable))) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        // Empty grid: the host stub still reports unavailable (the
        // vacuous pass is wasm32-only, like the other prove_* stubs).
        let empty = grid(&["a"], vec![]);
        let mut f = std::pin::pin!(prove_writeback_mass_edit(&empty, "t"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::DuckDb(DuckDbError::Unavailable))) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }

    // ----- host stubs -----

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn host_stubs_validate_then_report_unavailable() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::number(1.0)]],
        );
        let replace = WritebackShape::ReplaceLiteral {
            col: 0,
            from: Some("x".to_string()),
            to: "y".to_string(),
        };

        // Valid requests report unavailable.
        let mut f = std::pin::pin!(mass_edit_query(&g, "t", &replace));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(add_column_query(&g, "t", 2, "c", &AddColumnShape::RowNumber));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // Validation errors surface before the unavailable stub.
        let bad_col = WritebackShape::ReplaceLiteral {
            col: 5,
            from: None,
            to: "y".to_string(),
        };
        let mut f = std::pin::pin!(mass_edit_query(&g, "t", &bad_col));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("write-back planning failed"));
                assert!(message.contains("column index 5"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
        let nul = WritebackShape::ReplaceLiteral {
            col: 0,
            from: None,
            to: "bad\0news".to_string(),
        };
        let mut f = std::pin::pin!(mass_edit_query(&g, "t", &nul));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("NUL byte"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
        // Duplicate column name / bad source column for add-column.
        let mut f = std::pin::pin!(add_column_query(&g, "t", 2, "a", &AddColumnShape::RowNumber));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("already exists"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
        let mut f = std::pin::pin!(add_column_query(
            &g,
            "t",
            2,
            "c",
            &AddColumnShape::CopyNumber { from_col: 9 },
        ));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("column index 9"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
        // Unloadable grids (NUL bytes) surface the load error first.
        let bad = grid(&["a"], vec![vec![CellValue::string("bad\0news")]]);
        let mut f = std::pin::pin!(mass_edit_query(&bad, "t", &replace));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Load(_))) => {}
            other => panic!("expected Load error, got {other:?}"),
        }
    }

    // ----- batch write-back (Batch-gated) -----

    fn batch_shapes() -> Vec<WritebackShape> {
        vec![
            WritebackShape::ReplaceLiteral {
                col: 0,
                from: Some("x".to_string()),
                to: "y".to_string(),
            },
            WritebackShape::TextTransform {
                col: 1,
                transform: TextTransform::Upper,
            },
        ]
    }

    #[test]
    fn batch_statements_rejects_empty_and_matches_per_shape_sql() {
        assert_eq!(
            batch_statements(&[], "t"),
            Err(WritebackError::EmptyBatch)
        );
        let shapes = batch_shapes();
        let statements = batch_statements(&shapes, "t").unwrap();
        assert_eq!(statements.len(), 2);
        for (shape, sql) in shapes.iter().zip(statements.iter()) {
            assert_eq!(*sql, mass_edit_sql("t", shape).unwrap());
        }
        // A NUL byte in any shape fails the whole batch fail-fast.
        let mut bad = batch_shapes();
        bad[1] = WritebackShape::ReplaceLiteral {
            col: 1,
            from: None,
            to: "bad\0news".to_string(),
        };
        assert!(matches!(
            batch_statements(&bad, "t"),
            Err(WritebackError::NulByteInLiteral)
        ));
    }

    #[test]
    fn batch_change_cap_applies_to_the_sum() {
        // Under the cap: accumulates.
        assert_eq!(check_batch_change_cap(0, 10).unwrap(), 10);
        assert_eq!(check_batch_change_cap(10, 20).unwrap(), 30);
        // Exactly at the cap: allowed.
        assert_eq!(
            check_batch_change_cap(MAX_WRITEBACK_CHANGES - 5, 5).unwrap(),
            MAX_WRITEBACK_CHANGES
        );
        // Over the cap: rejected with the summed total.
        assert_eq!(
            check_batch_change_cap(MAX_WRITEBACK_CHANGES - 5, 6),
            Err(WritebackError::TooManyChanges {
                limit: MAX_WRITEBACK_CHANGES,
                got: MAX_WRITEBACK_CHANGES + 1,
            })
        );
        // Two individually-legal results can exceed the cap together.
        assert!(check_batch_change_cap(MAX_WRITEBACK_CHANGES, 1).is_err());
        // Overflow is rejected, not wrapped.
        assert!(matches!(
            check_batch_change_cap(usize::MAX, 1),
            Err(WritebackError::TooManyChanges { .. })
        ));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn mass_edit_batch_query_host_stub_validates_then_reports_unavailable() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::number(1.0)]],
        );

        // Valid batch reports unavailable.
        let shapes = batch_shapes();
        let mut f = std::pin::pin!(mass_edit_batch_query(&g, "t", &shapes));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // An empty batch fails fast with the planning error.
        let mut f = std::pin::pin!(mass_edit_batch_query(&g, "t", &[]));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("write-back planning failed"));
                assert!(message.contains("batch has no shapes"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }

        // A bad column in any shape fails fast before the stub.
        let mut bad = batch_shapes();
        bad[1] = WritebackShape::ReplaceLiteral {
            col: 9,
            from: None,
            to: "y".to_string(),
        };
        let mut f = std::pin::pin!(mass_edit_batch_query(&g, "t", &bad));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("column index 9"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }
}
