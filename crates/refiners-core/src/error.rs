//! Error types for the refiners-core data model.

use std::fmt;

/// Errors returned by the data-model constructors and operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefineError {
    /// A column model was created with no columns.
    EmptyColumnModel,
    /// Two columns share the same name.
    DuplicateColumnName(String),
    /// A column name that does not exist was looked up.
    UnknownColumn(String),
    /// Removing the last remaining column would leave an invalid model.
    CannotRemoveLastColumn,
    /// A column index is out of range.
    ColumnIndexOutOfBounds { index: usize, len: usize },
    /// A row index is out of range.
    RowIndexOutOfBounds { index: usize, len: usize },
    /// A row's cell count does not match the column count.
    RowWidthMismatch {
        row: usize,
        expected: usize,
        actual: usize,
    },
    /// A date string is not valid ISO-8601 UTC `YYYY-MM-DDTHH:MM:SSZ`.
    InvalidDate(String),
    /// The CSV/TSV input could not be parsed.
    CsvParse(String),
    /// A header field of an imported file is empty.
    EmptyHeader,
    /// An expression failed to parse or evaluate, or produced a value
    /// that cannot be stored in a cell.
    Expression(String),
    /// An Arrow IPC read/write or conversion error (feature `arrow-ipc`).
    ArrowIpc(String),
}

impl fmt::Display for RefineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyColumnModel => write!(f, "column model must have at least one column"),
            Self::DuplicateColumnName(name) => write!(f, "duplicate column name: {name}"),
            Self::UnknownColumn(name) => write!(f, "unknown column: {name}"),
            Self::CannotRemoveLastColumn => {
                write!(f, "cannot remove the last remaining column")
            }
            Self::ColumnIndexOutOfBounds { index, len } => {
                write!(f, "column index {index} out of bounds for {len} columns")
            }
            Self::RowIndexOutOfBounds { index, len } => {
                write!(f, "row index {index} out of bounds for {len} rows")
            }
            Self::RowWidthMismatch {
                row,
                expected,
                actual,
            } => write!(
                f,
                "row {row} has {actual} cells, expected {expected}"
            ),
            Self::InvalidDate(iso) => write!(f, "invalid ISO-8601 UTC date: {iso}"),
            Self::CsvParse(msg) => write!(f, "CSV parse error: {msg}"),
            Self::EmptyHeader => write!(f, "header contains an empty column name"),
            Self::Expression(msg) => write!(f, "expression error: {msg}"),
            Self::ArrowIpc(msg) => write!(f, "arrow IPC error: {msg}"),
        }
    }
}

impl std::error::Error for RefineError {}
