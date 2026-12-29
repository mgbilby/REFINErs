//! Rows: an ordered list of cells, one per column of the grid.

use crate::cell::Cell;
use crate::value::CellValue;

/// A single row of the grid.
///
/// The row-width invariant (one cell per column) is enforced by
/// [`crate::grid::Grid`], not by the row itself.
///
/// `flagged`/`starred` mirror master's `Row.flagged`/`Row.starred`
/// (public booleans, default false, surfaced to expressions via
/// `Row.getField("flagged")`/`("starred")` and serialized as the
/// `flagged`/`starred` row JSON properties). Cloning a row preserves
/// them, like master's `Row.dup()`/`deepCopy()`.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    cells: Vec<Cell>,
    flagged: bool,
    starred: bool,
}

impl Row {
    pub fn new(cells: Vec<Cell>) -> Self {
        Self {
            cells,
            flagged: false,
            starred: false,
        }
    }

    /// Builds a row from raw values, wrapping each in a [`Cell`].
    pub fn from_values(values: Vec<CellValue>) -> Self {
        let mut cells = Vec::with_capacity(values.len());
        cells.extend(values.into_iter().map(Cell::new));
        Self {
            cells,
            flagged: false,
            starred: false,
        }
    }

    /// Master's `Row.isFlagged()` / the `flagged` row JSON property.
    pub fn flagged(&self) -> bool {
        self.flagged
    }

    /// Master's `Row.isStarred()` / the `starred` row JSON property.
    pub fn starred(&self) -> bool {
        self.starred
    }

    /// Sets the flagged state (master's public `Row.flagged` field).
    pub fn set_flagged(&mut self, flagged: bool) {
        self.flagged = flagged;
    }

    /// Sets the starred state (master's public `Row.starred` field).
    pub fn set_starred(&mut self, starred: bool) {
        self.starred = starred;
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// In-place mutable access to the row's cell vector for `Grid`
    /// column insert/remove/move operations, avoiding per-row
    /// `to_vec()` clones while keeping width invariants crate-internal.
    pub(crate) fn cells_vec_mut(&mut self) -> &mut Vec<Cell> {
        &mut self.cells
    }

    /// Replaces the row's cells, preserving the flagged/starred state
    /// (master mutates rows in place, keeping `Row.flagged`/`starred`).
    /// Width changes are validated by [`crate::grid::Grid`], not here.
    pub fn set_cells(&mut self, cells: Vec<Cell>) {
        self.cells = cells;
    }

    pub fn get(&self, index: usize) -> Option<&Cell> {
        self.cells.get(index)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut Cell> {
        self.cells.get_mut(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_from_values_wraps_each_value() {
        let row = Row::from_values(vec![
            CellValue::string("a"),
            CellValue::Null,
            CellValue::number(1.5),
        ]);
        assert_eq!(row.len(), 3);
        assert_eq!(row.get(0).unwrap().value(), &CellValue::string("a"));
        assert!(row.get(1).unwrap().is_blank());
        assert_eq!(row.get(2).unwrap().value(), &CellValue::number(1.5));
        assert!(row.get(3).is_none());
    }

    #[test]
    fn cells_are_mutable_in_place() {
        let mut row = Row::from_values(vec![CellValue::string("a")]);
        row.get_mut(0).unwrap().set_value(CellValue::string("b"));
        assert_eq!(row.get(0).unwrap().value(), &CellValue::string("b"));
    }

    #[test]
    fn flagged_and_starred_default_to_false_and_round_trip() {
        let mut row = Row::from_values(vec![CellValue::string("a")]);
        assert!(!row.flagged());
        assert!(!row.starred());
        row.set_flagged(true);
        row.set_starred(true);
        assert!(row.flagged());
        assert!(row.starred());
        // Cloning preserves the flags (master's Row.dup()).
        let dup = row.clone();
        assert!(dup.flagged());
        assert!(dup.starred());
        // ...and they participate in equality.
        let mut other = Row::from_values(vec![CellValue::string("a")]);
        assert_ne!(row, other);
        other.set_flagged(true);
        other.set_starred(true);
        assert_eq!(row, other);
    }
}
