//! Cells: the units of the grid.
//!
//! A cell wraps a [`CellValue`] plus optional reconciliation data
//! ([`Recon`]) and optional data-extension data
//! ([`CellExtData`]): the judgment state, matched candidate and
//! candidate list live on the cell alongside the value, as in
//! OpenRefine where cells carry recon state, and fetched extension
//! properties live on the cell for GREL's `cell.recon.ext.<id>`
//! access. The value alone determines blankness; recon and extension
//! data never affect it.

use crate::data_extend::CellExtData;
use crate::recon::Recon;
use crate::value::CellValue;

/// A single cell in the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    value: CellValue,
    recon: Option<Box<Recon>>,
    ext_data: Option<Box<CellExtData>>,
}

impl Cell {
    pub fn new(value: CellValue) -> Self {
        Self {
            value,
            recon: None,
            ext_data: None,
        }
    }

    /// A null cell.
    pub fn null() -> Self {
        Self::new(CellValue::Null)
    }

    pub fn value(&self) -> &CellValue {
        &self.value
    }

    pub fn value_mut(&mut self) -> &mut CellValue {
        &mut self.value
    }

    /// Replaces the value, leaving the recon and extension data
    /// untouched (as OpenRefine's `Cell.setValue` does; whether value
    /// *edits* should clear recon and extension data is an
    /// operation-level decision, see [`crate::history`]).
    pub fn set_value(&mut self, value: CellValue) {
        self.value = value;
    }

    /// OpenRefine "blank": null or empty string.
    pub fn is_blank(&self) -> bool {
        self.value.is_blank()
    }

    /// The cell's reconciliation data, if any.
    pub fn recon(&self) -> Option<&Recon> {
        self.recon.as_deref()
    }

    /// Mutable access to the cell's reconciliation data, if any.
    pub fn recon_mut(&mut self) -> Option<&mut Recon> {
        self.recon.as_deref_mut()
    }

    /// Sets or clears the cell's reconciliation data.
    pub fn set_recon(&mut self, recon: Option<Recon>) {
        match (&mut self.recon, recon) {
            (Some(existing), Some(new)) => **existing = new,
            (slot, value) => *slot = value.map(Box::new),
        }
    }

    /// Removes and returns the cell's reconciliation data, if any.
    pub fn take_recon(&mut self) -> Option<Recon> {
        self.recon.take().map(|r| *r)
    }

    /// The cell's data-extension data (fetched property values), if
    /// any.
    pub fn ext_data(&self) -> Option<&CellExtData> {
        self.ext_data.as_deref()
    }

    /// Mutable access to the cell's data-extension data, if any.
    pub fn ext_data_mut(&mut self) -> Option<&mut CellExtData> {
        self.ext_data.as_deref_mut()
    }

    /// Sets or clears the cell's data-extension data.
    pub fn set_ext_data(&mut self, ext_data: Option<CellExtData>) {
        match (&mut self.ext_data, ext_data) {
            (Some(existing), Some(new)) => **existing = new,
            (slot, value) => *slot = value.map(Box::new),
        }
    }

    /// Removes and returns the cell's data-extension data, if any.
    pub fn take_ext_data(&mut self) -> Option<CellExtData> {
        self.ext_data.take().map(|e| *e)
    }
}

impl From<CellValue> for Cell {
    fn from(value: CellValue) -> Self {
        Self::new(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recon::ReconJudgment;

    #[test]
    fn cell_wraps_and_exposes_its_value() {
        let mut cell = Cell::new(CellValue::string("a"));
        assert_eq!(cell.value(), &CellValue::string("a"));
        assert!(!cell.is_blank());

        cell.set_value(CellValue::Null);
        assert!(cell.is_blank());
        assert!(cell.value().is_null());

        *cell.value_mut() = CellValue::number(2.0);
        assert_eq!(cell.value(), &CellValue::number(2.0));
    }

    #[test]
    fn null_constructor_and_from_conversion() {
        assert!(Cell::null().is_blank());
        let cell: Cell = CellValue::boolean(true).into();
        assert_eq!(cell.value(), &CellValue::boolean(true));
    }

    #[test]
    fn recon_defaults_to_none_and_is_settable() {
        let mut cell = Cell::new(CellValue::string("Douglas Adams"));
        assert_eq!(cell.recon(), None);
        assert!(cell.recon_mut().is_none());

        let recon = Recon {
            judgment: ReconJudgment::Matched,
            ..Recon::default()
        };
        cell.set_recon(Some(recon.clone()));
        assert_eq!(cell.recon(), Some(&recon));

        // Mutating through recon_mut is visible through recon().
        cell.recon_mut().unwrap().service = "https://example.com/recon".to_string();
        assert_eq!(
            cell.recon().unwrap().service,
            "https://example.com/recon"
        );

        // Value edits preserve the recon data.
        cell.set_value(CellValue::string("Adams, Douglas"));
        assert!(cell.recon().is_some());

        cell.set_recon(None);
        assert_eq!(cell.recon(), None);
    }

    #[test]
    fn recon_participates_in_equality_and_clone() {
        let mut a = Cell::new(CellValue::string("x"));
        let b = a.clone();
        assert_eq!(a, b);
        a.set_recon(Some(Recon::default()));
        assert_ne!(a, b);
        assert_eq!(a.recon(), Some(&Recon::default()));
    }

    // ext data defaults to none and is settable
    #[test]
    fn ext_data_dfls_to_none_and_is_settable() {
        use crate::data_extend::CellExtData;

        let mut cell = Cell::new(CellValue::string("Douglas Adams"));
        assert_eq!(cell.ext_data(), None);
        assert!(cell.ext_data_mut().is_none());

        let mut ext = CellExtData::new();
        ext.insert("P569", CellValue::string("1952-03-11"));
        cell.set_ext_data(Some(ext.clone()));
        assert_eq!(cell.ext_data(), Some(&ext));

        // Mutating through ext_data_mut is visible through ext_data().
        cell.ext_data_mut()
            .unwrap()
            .insert("P19", CellValue::string("Cambridge"));
        assert_eq!(
            cell.ext_data().unwrap().get("P19"),
            Some(&CellValue::string("Cambridge"))
        );

        // Value edits preserve the extension data (class fidelity,
        // as with recon).
        cell.set_value(CellValue::string("Adams, Douglas"));
        assert!(cell.ext_data().is_some());

        cell.set_ext_data(None);
        assert_eq!(cell.ext_data(), None);
    }

    // ext data participates in equality and clone
    #[test]
    fn ext_data_participates_equality_clone() {
        use crate::data_extend::CellExtData;

        let mut a = Cell::new(CellValue::string("x"));
        let b = a.clone();
        assert_eq!(a, b);
        let mut ext = CellExtData::new();
        ext.insert("P569", CellValue::string("1952-03-11"));
        a.set_ext_data(Some(ext));
        assert_ne!(a, b);
    }
}
