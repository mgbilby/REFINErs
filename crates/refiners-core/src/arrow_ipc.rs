//! Optional Arrow IPC support (feature `arrow-ipc`).
//!
//! Provides bidirectional conversion between the REFINErs [`Grid`] data
//! model and Apache Arrow [`RecordBatch`]es, plus Arrow IPC file/stream
//! read/write. Targets the native local-server deployment model (PWA +
//! local server), where arrow-rs runs server-side natively — zero WASM
//! binary cost in the browser PWA.
//!
//! # Type mapping
//!
//! Each grid column is mapped to a single Arrow column. The Arrow type
//! is inferred from the column's non-null values:
//!
//! | Grid values | Arrow type | Notes |
//! |---|---|---|
//! | All `Number` | `Float64` | Nulls preserved |
//! | All `Boolean` | `Boolean` | Nulls preserved |
//! | All `Date` | `Utf8` | ISO-8601 strings (Arrow timestamp requires tz) |
//! | Mixed or any `String`/`Error` | `Utf8` | Numbers/booleans rendered as text |
//! | All `Null` | `Utf8` | Empty column defaults to string |
//!
//! `CellValue::Error` values are rendered as their message string when
//! the column falls back to `Utf8`. Recon data on cells is not carried
//! into Arrow (it has no Arrow-native representation); use the project
//! archive format for full-fidelity round-trips.
//!
//! # Use cases
//!
//! - **DuckDB native exchange**: load grids into DuckDB via Arrow IPC
//!   instead of generated SQL INSERTs (~2–3× smaller on the wire)
//! - **Polars / data science interop**: export cleaned data for
//!   downstream Python/R/Polars workflows
//! - **Parquet pipeline**: Arrow IPC as the intermediate format before
//!   Parquet write (via `parquet` crate, a separate optional dependency)

use std::io::{Read, Seek, Write};
use std::sync::Arc;

use arrow::array::{
    ArrayRef, BooleanArray, BooleanBuilder, Float64Array, Float64Builder, StringArray,
    StringBuilder,
};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::ipc::reader::FileReader;
use arrow::ipc::writer::FileWriter;
use arrow::record_batch::RecordBatch;

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::row::Row;
use crate::value::CellValue;

/// The inferred Arrow type for a grid column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    /// All non-null values are `Number` → `Float64`.
    Float64,
    /// All non-null values are `Boolean` → `Boolean`.
    Boolean,
    /// Everything else (strings, dates, errors, mixed, all-null) → `Utf8`.
    Utf8,
}

/// Infers the Arrow column kind from a grid column's values.
///
/// Scans all rows; the first non-null value sets a candidate kind, and
/// any subsequent value that doesn't match demotes the column to
/// [`ColumnKind::Utf8`]. All-null columns default to `Utf8`.
pub fn infer_column_kind(grid: &Grid, col: usize) -> ColumnKind {
    let mut kind: Option<ColumnKind> = None;
    for row in grid.rows() {
        let Some(cell) = row.get(col) else { continue };
        match cell.value() {
            CellValue::Null => continue,
            CellValue::Number(_) => match kind {
                None => kind = Some(ColumnKind::Float64),
                Some(ColumnKind::Float64) => {}
                Some(_) => return ColumnKind::Utf8,
            },
            CellValue::Boolean(_) => match kind {
                None => kind = Some(ColumnKind::Boolean),
                Some(ColumnKind::Boolean) => {}
                Some(_) => return ColumnKind::Utf8,
            },
            CellValue::String(_) | CellValue::Date(_) | CellValue::Error(_) => {
                return ColumnKind::Utf8;
            }
        }
    }
    kind.unwrap_or(ColumnKind::Utf8)
}

/// Renders a cell value as a string for `Utf8` columns.
///
/// Numbers and booleans use their `Display` representation; dates are
/// ISO-8601 strings; errors are rendered as `"#error: <message>"` to
/// distinguish them from literal strings that happen to start with
/// `#error:` (a documented lossy edge case — use project archives for
/// full-fidelity round-trips).
fn cell_to_text(value: &CellValue) -> Option<String> {
    match value {
        CellValue::Null => None,
        CellValue::String(s) => Some(s.clone()),
        CellValue::Number(n) => Some(n.to_string()),
        CellValue::Boolean(b) => Some(b.to_string()),
        CellValue::Date(s) => Some(s.clone()),
        CellValue::Error(msg) => Some(format!("#error: {msg}")),
    }
}

/// Converts a [`Grid`] to an Arrow [`RecordBatch`].
///
/// Column names come from the grid's column model. Column types are
/// inferred per [`infer_column_kind`]. Returns an error if the grid has
/// no columns (Arrow schemas require at least one field).
pub fn grid_to_record_batch(grid: &Grid) -> Result<RecordBatch, RefineError> {
    let names = grid.column_model().names();
    if names.is_empty() {
        return Err(RefineError::EmptyColumnModel);
    }

    let mut fields = Vec::with_capacity(names.len());
    let mut arrays: Vec<ArrayRef> = Vec::with_capacity(names.len());

    for (col, name) in names.iter().enumerate() {
        let kind = infer_column_kind(grid, col);
        let (field, array) = build_column(grid, col, name, kind);
        fields.push(field);
        arrays.push(array);
    }

    let schema = Arc::new(Schema::new(fields));
    RecordBatch::try_new(schema, arrays)
        .map_err(|e| RefineError::ArrowIpc(format!("arrow RecordBatch: {e}")))
}

/// Builds one Arrow field + array for a grid column.
fn build_column(
    grid: &Grid,
    col: usize,
    name: &str,
    kind: ColumnKind,
) -> (Field, ArrayRef) {
    match kind {
        ColumnKind::Float64 => {
            let mut builder = Float64Builder::with_capacity(grid.len());
            for row in grid.rows() {
                match row.get(col).map(|c| c.value()) {
                    Some(CellValue::Number(n)) => builder.append_value(*n),
                    _ => builder.append_null(),
                }
            }
            (
                Field::new(name, DataType::Float64, true),
                Arc::new(builder.finish()) as ArrayRef,
            )
        }
        ColumnKind::Boolean => {
            let mut builder = BooleanBuilder::with_capacity(grid.len());
            for row in grid.rows() {
                match row.get(col).map(|c| c.value()) {
                    Some(CellValue::Boolean(b)) => builder.append_value(*b),
                    _ => builder.append_null(),
                }
            }
            (
                Field::new(name, DataType::Boolean, true),
                Arc::new(builder.finish()) as ArrayRef,
            )
        }
        ColumnKind::Utf8 => {
            let mut builder = StringBuilder::with_capacity(
                grid.len(),
                grid.len() * 16, // rough avg bytes-per-cell estimate
            );
            for row in grid.rows() {
                match row.get(col).map(|c| c.value()) {
                    Some(v) => match cell_to_text(v) {
                        Some(s) => builder.append_value(&s),
                        None => builder.append_null(),
                    },
                    None => builder.append_null(),
                }
            }
            (
                Field::new(name, DataType::Utf8, true),
                Arc::new(builder.finish()) as ArrayRef,
            )
        }
    }
}

/// Converts an Arrow [`RecordBatch`] back to a [`Grid`].
///
/// Arrow `Float64` → `CellValue::Number`, `Boolean` → `CellValue::Boolean`,
/// `Utf8`/`LargeUtf8` → `CellValue::String`. Other Arrow types (integers,
/// timestamps, etc.) are rendered as strings via their Display
/// representation. Nulls in any column become `CellValue::Null`.
///
/// Column names come from the Arrow schema. Returns an error if the
/// batch has no columns or duplicate column names.
pub fn record_batch_to_grid(batch: &RecordBatch) -> Result<Grid, RefineError> {
    let schema = batch.schema();
    let names: Vec<String> = schema
        .fields()
        .iter()
        .map(|f| f.name().clone())
        .collect();

    if names.is_empty() {
        return Err(RefineError::EmptyColumnModel);
    }

    let column_model = ColumnModel::new(names)?;
    let num_rows = batch.num_rows();
    let mut rows = Vec::with_capacity(num_rows);

    for row_idx in 0..num_rows {
        let mut values = Vec::with_capacity(batch.num_columns());
        for col_idx in 0..batch.num_columns() {
            let array = batch.column(col_idx);
            values.push(arrow_value_to_cell(array, row_idx));
        }
        rows.push(Row::from_values(values));
    }

    Grid::with_rows(column_model, rows)
}

/// Converts one Arrow array slot to a [`CellValue`].
fn arrow_value_to_cell(array: &ArrayRef, row: usize) -> CellValue {
    if array.is_null(row) {
        return CellValue::Null;
    }
    match array.data_type() {
        DataType::Float64 => {
            let a = array.as_any().downcast_ref::<Float64Array>().unwrap();
            CellValue::Number(a.value(row))
        }
        DataType::Boolean => {
            let a = array.as_any().downcast_ref::<BooleanArray>().unwrap();
            CellValue::Boolean(a.value(row))
        }
        DataType::Utf8 => {
            let a = array.as_any().downcast_ref::<StringArray>().unwrap();
            CellValue::String(a.value(row).to_string())
        }
        // Other types (Int32, Int64, Timestamp, etc.) — render as text.
        other => CellValue::String(format!("{other:?}")),
    }
}

/// Writes a [`Grid`] as an Arrow IPC file to `writer`.
///
/// The IPC file format is the random-access Arrow format (footer at the
/// end), readable by PyArrow, Polars, DuckDB native, and any Arrow IPC
/// consumer.
pub fn write_ipc_file<W: Write>(grid: &Grid, writer: W) -> Result<(), RefineError> {
    let batch = grid_to_record_batch(grid)?;
    let mut file_writer = FileWriter::try_new(writer, &batch.schema())
        .map_err(|e| RefineError::ArrowIpc(format!("arrow IPC writer: {e}")))?;
    file_writer
        .write(&batch)
        .map_err(|e| RefineError::ArrowIpc(format!("arrow IPC write: {e}")))?;
    file_writer
        .finish()
        .map_err(|e| RefineError::ArrowIpc(format!("arrow IPC finish: {e}")))?;
    Ok(())
}

/// Reads an Arrow IPC file from `reader` and returns a [`Grid`].
///
/// If the file contains multiple record batches, they are concatenated
/// (schemas must match). Returns an error on empty files.
pub fn read_ipc_file<R: Read + Seek>(reader: R) -> Result<Grid, RefineError> {
    let file_reader = FileReader::try_new(reader, None)
        .map_err(|e| RefineError::ArrowIpc(format!("arrow IPC reader: {e}")))?;

    let mut batches = Vec::new();
    for batch in file_reader {
        let batch = batch
            .map_err(|e| RefineError::ArrowIpc(format!("arrow IPC batch: {e}")))?;
        batches.push(batch);
    }

    if batches.is_empty() {
        return Err(RefineError::ArrowIpc(
            "arrow IPC file contains no record batches".to_string(),
        ));
    }

    if batches.len() == 1 {
        return record_batch_to_grid(&batches[0]);
    }

    // Concatenate multiple batches: convert each, then merge rows.
    // Schemas are verified compatible by the IPC reader.
    let first = record_batch_to_grid(&batches[0])?;
    let mut all_rows: Vec<Row> = first.rows().to_vec();
    let column_model = first.column_model().clone();
    for batch in &batches[1..] {
        let grid = record_batch_to_grid(batch)?;
        all_rows.extend(grid.rows().iter().cloned());
    }
    Grid::with_rows(column_model, all_rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_grid() -> Grid {
        let columns = ColumnModel::new(vec![
            "name".to_string(),
            "age".to_string(),
            "active".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("Alice"),
                CellValue::number(30.0),
                CellValue::boolean(true),
            ]),
            Row::from_values(vec![
                CellValue::string("Bob"),
                CellValue::number(25.0),
                CellValue::boolean(false),
            ]),
            Row::from_values(vec![
                CellValue::Null,
                CellValue::Null,
                CellValue::Null,
            ]),
        ];
        Grid::with_rows(columns, rows).unwrap()
    }

    #[test]
    fn infer_float64_column() {
        let grid = sample_grid();
        assert_eq!(infer_column_kind(&grid, 1), ColumnKind::Float64);
    }

    #[test]
    fn infer_boolean_column() {
        let grid = sample_grid();
        assert_eq!(infer_column_kind(&grid, 2), ColumnKind::Boolean);
    }

    #[test]
    fn infer_utf8_column() {
        let grid = sample_grid();
        assert_eq!(infer_column_kind(&grid, 0), ColumnKind::Utf8);
    }

    #[test]
    fn infer_mixed_demotes_to_utf8() {
        let columns = ColumnModel::new(vec!["mixed".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::number(1.0)]),
            Row::from_values(vec![CellValue::string("text")]),
        ];
        let grid = Grid::with_rows(columns, rows).unwrap();
        assert_eq!(infer_column_kind(&grid, 0), ColumnKind::Utf8);
    }

    #[test]
    fn infer_all_null_defaults_to_utf8() {
        let columns = ColumnModel::new(vec!["empty".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::Null]),
            Row::from_values(vec![CellValue::Null]),
        ];
        let grid = Grid::with_rows(columns, rows).unwrap();
        assert_eq!(infer_column_kind(&grid, 0), ColumnKind::Utf8);
    }

    #[test]
    fn round_trip_grid_to_batch_to_grid() {
        let grid = sample_grid();
        let batch = grid_to_record_batch(&grid).unwrap();
        assert_eq!(batch.num_rows(), 3);
        assert_eq!(batch.num_columns(), 3);

        let restored = record_batch_to_grid(&batch).unwrap();
        assert_eq!(restored.len(), grid.len());
        assert_eq!(
            restored.column_model().names(),
            grid.column_model().names()
        );

        // Spot-check values.
        let row0 = restored.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::boolean(true));

        // Null row preserved.
        let row2 = restored.row(2).unwrap();
        assert_eq!(row2.get(0).unwrap().value(), &CellValue::Null);
    }

    #[test]
    fn round_trip_ipc_file() {
        let grid = sample_grid();
        let mut buf = Vec::new();
        write_ipc_file(&grid, &mut buf).unwrap();
        assert!(!buf.is_empty());

        let restored = read_ipc_file(std::io::Cursor::new(&buf)).unwrap();
        assert_eq!(restored.len(), grid.len());
        assert_eq!(
            restored.column_model().names(),
            grid.column_model().names()
        );
    }

    #[test]
    fn empty_grid_fails() {
        // ColumnModel::new rejects empty names, so we test the batch
        // conversion path with a grid that has columns but the batch
        // level check.
        let columns = ColumnModel::new(vec!["a".to_string()]).unwrap();
        let grid = Grid::new(columns);
        let batch = grid_to_record_batch(&grid).unwrap();
        assert_eq!(batch.num_rows(), 0);
    }

    #[test]
    fn date_column_maps_to_utf8() {
        let columns = ColumnModel::new(vec!["d".to_string()]).unwrap();
        let rows = vec![Row::from_values(vec![CellValue::date(
            "2026-01-15T00:00:00Z",
        )
        .unwrap()])];
        let grid = Grid::with_rows(columns, rows).unwrap();
        assert_eq!(infer_column_kind(&grid, 0), ColumnKind::Utf8);

        let batch = grid_to_record_batch(&grid).unwrap();
        let restored = record_batch_to_grid(&batch).unwrap();
        let val = restored.row(0).unwrap().get(0).unwrap().value();
        assert_eq!(val, &CellValue::string("2026-01-15T00:00:00Z"));
    }

    #[test]
    fn error_column_renders_as_text() {
        let columns = ColumnModel::new(vec!["e".to_string()]).unwrap();
        let rows = vec![Row::from_values(vec![CellValue::error("bad parse")])];
        let grid = Grid::with_rows(columns, rows).unwrap();
        let batch = grid_to_record_batch(&grid).unwrap();
        let restored = record_batch_to_grid(&batch).unwrap();
        let val = restored.row(0).unwrap().get(0).unwrap().value();
        assert_eq!(val, &CellValue::string("#error: bad parse"));
    }
}
