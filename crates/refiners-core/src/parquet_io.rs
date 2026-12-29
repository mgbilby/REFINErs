//! Optional Parquet read/write support (feature `parquet`).
//!
//! Requires the `arrow-ipc` feature. Provides Grid ↔ Parquet file
//! conversion via the Arrow RecordBatch interchange produced by
//! [`crate::arrow_ipc`].
//!
//! # Use cases
//!
//! - **Data science interop**: export cleaned data as Parquet for
//!   Python (pandas/pyarrow), R (arrow), Polars, and Spark workflows
//! - **Efficient storage**: Parquet's columnar compression typically
//!   achieves 5–10× smaller files than CSV for analytical data
//! - **Data lake integration**: Parquet is the standard format for
//!   lakehouse architectures (Delta Lake, Iceberg, Hudi)
//!
//! # Relationship to arrow-ipc
//!
//! ```text
//! Grid → RecordBatch (arrow_ipc::grid_to_record_batch)
//!      → Parquet file (this module)
//!
//! Parquet file → RecordBatch (this module)
//!             → Grid (arrow_ipc::record_batch_to_grid)
//! ```

use std::fs::File;
use std::path::Path;

use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::arrow::ArrowWriter;

use crate::arrow_ipc::{grid_to_record_batch, record_batch_to_grid};
use crate::error::RefineError;
use crate::grid::Grid;

/// Writes a [`Grid`] as a Parquet file to `path`.
///
/// The grid is first converted to an Arrow RecordBatch via
/// [`grid_to_record_batch`], then written using Parquet's Arrow
/// integration. Column types follow the arrow-ipc type inference
/// (Float64 for numeric columns, Boolean for boolean columns, Utf8
/// for everything else). Uses snappy compression by default.
pub fn write_parquet(grid: &Grid, path: &Path) -> Result<(), RefineError> {
    let batch = grid_to_record_batch(grid)?;
    let schema = batch.schema();

    let file = File::create(path)
        .map_err(|e| RefineError::ArrowIpc(format!("parquet create: {e}")))?;

    let mut writer = ArrowWriter::try_new(file, schema, None)
        .map_err(|e| RefineError::ArrowIpc(format!("parquet writer: {e}")))?;

    writer
        .write(&batch)
        .map_err(|e| RefineError::ArrowIpc(format!("parquet write: {e}")))?;

    writer
        .close()
        .map_err(|e| RefineError::ArrowIpc(format!("parquet close: {e}")))?;

    Ok(())
}

/// Reads a Parquet file from `path` and returns a [`Grid`].
///
/// Reads all record batches from the file and concatenates them into
/// a single grid. Column types are converted back via
/// [`record_batch_to_grid`] (Float64 → Number, Boolean → Boolean,
/// Utf8 → String, other Arrow types → String).
pub fn read_parquet(path: &Path) -> Result<Grid, RefineError> {
    let file = File::open(path)
        .map_err(|e| RefineError::ArrowIpc(format!("parquet open: {e}")))?;

    let builder = ParquetRecordBatchReaderBuilder::try_new(file)
        .map_err(|e| RefineError::ArrowIpc(format!("parquet reader: {e}")))?;

    let reader = builder
        .build()
        .map_err(|e| RefineError::ArrowIpc(format!("parquet build: {e}")))?;

    let mut batches = Vec::new();
    for batch in reader {
        let batch =
            batch.map_err(|e| RefineError::ArrowIpc(format!("parquet batch: {e}")))?;
        batches.push(batch);
    }

    if batches.is_empty() {
        return Err(RefineError::ArrowIpc(
            "parquet file contains no record batches".to_string(),
        ));
    }

    if batches.len() == 1 {
        return record_batch_to_grid(&batches[0]);
    }

    // Concatenate multiple record batches with exact pre-sized capacity.
    let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
    let first = record_batch_to_grid(&batches[0])?;
    let mut all_rows = Vec::with_capacity(total_rows);
    all_rows.extend_from_slice(first.rows());
    let column_model = first.column_model().clone();

    for batch in &batches[1..] {
        let grid = record_batch_to_grid(batch)?;
        all_rows.extend_from_slice(grid.rows());
    }

    Grid::with_rows(column_model, all_rows)
}

/// Returns the row count and schema of a Parquet file without loading
/// all data — useful for previewing before import.
pub fn parquet_metadata(path: &Path) -> Result<ParquetInfo, RefineError> {
    let file = File::open(path)
        .map_err(|e| RefineError::ArrowIpc(format!("parquet open: {e}")))?;

    let builder = ParquetRecordBatchReaderBuilder::try_new(file)
        .map_err(|e| RefineError::ArrowIpc(format!("parquet metadata: {e}")))?;

    let schema = builder.schema();
    let metadata = builder.metadata();

    Ok(ParquetInfo {
        num_rows: metadata.file_metadata().num_rows() as usize,
        num_columns: schema.fields().len(),
        column_names: schema.fields().iter().map(|f| f.name().clone()).collect(),
    })
}

/// Summary metadata about a Parquet file.
#[derive(Clone, Debug, PartialEq)]
pub struct ParquetInfo {
    /// Total number of rows in the file.
    pub num_rows: usize,
    /// Number of columns.
    pub num_columns: usize,
    /// Column names from the schema.
    pub column_names: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;
    use crate::value::CellValue;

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
    fn round_trip_parquet_file() {
        let grid = sample_grid();
        let dir = std::env::temp_dir();
        let path = dir.join("refiners_test_parquet_roundtrip.parquet");

        write_parquet(&grid, &path).unwrap();
        let restored = read_parquet(&path).unwrap();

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

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn parquet_metadata_reads_schema() {
        let grid = sample_grid();
        let dir = std::env::temp_dir();
        let path = dir.join("refiners_test_parquet_meta.parquet");

        write_parquet(&grid, &path).unwrap();
        let info = parquet_metadata(&path).unwrap();

        assert_eq!(info.num_rows, 3);
        assert_eq!(info.num_columns, 3);
        assert_eq!(info.column_names, vec!["name", "age", "active"]);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn empty_grid_parquet_write_succeeds() {
        // An empty grid (0 rows) can be written to Parquet — the file
        // is valid but contains no record batches. Reading it back
        // returns an error since there are no batches to convert.
        let columns = ColumnModel::new(vec!["a".to_string()]).unwrap();
        let grid = Grid::new(columns);
        let dir = std::env::temp_dir();
        let path = dir.join("refiners_test_parquet_empty.parquet");

        write_parquet(&grid, &path).unwrap();
        // Reading back an empty Parquet file yields no record batches.
        assert!(read_parquet(&path).is_err());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn read_nonexistent_file_fails() {
        let path = Path::new("/nonexistent/path/to/file.parquet");
        assert!(read_parquet(path).is_err());
    }
}
