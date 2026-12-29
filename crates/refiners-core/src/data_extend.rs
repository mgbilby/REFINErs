//! Data extension: columns fetched from a reconciliation service for
//! reconciled cells.
//!
//! Mirrors OpenRefine's data-extension feature — its
//! `ExtendDataOperation` / `DataExtensionChange` ("add columns from
//! reconciled values"): for the cells of a reconciled column that
//! matched a candidate, the service returns extra properties (date of
//! birth, place of birth, ...), which appear as new columns inserted
//! right after the reconciled column. Apply also records the fetched
//! values on the source cells' [`CellExtData`] (merged with any
//! existing entries; null fetched values are not written), which is
//! what the UI's extended-data indicator and GREL's
//! `cell.recon.ext.<id>` read; revert restores the prior ext data
//! captured in [`DataExtendOperation::old_ext_data`].
//!
//! # Split of responsibilities
//!
//! Unlike OpenRefine, where the operation itself performs the HTTP
//! fetch (its `ReconciledDataExtensionJob`) and so cannot be replayed
//! deterministically, the fetch happens at the app layer —
//! [`crate::recon_client`] speaks the reconciliation protocol's
//! `extend` request — and [`DataExtendOperation`] stores the
//! **pre-fetched** values. Apply, undo and redo are then pure writes
//! over the grid, and the operation can be serialized and re-applied
//! without network access.
//!
//! # Deviations from OpenRefine
//!
//! - OpenRefine fetches only the rows whose base cell carries a recon
//!   match; here the caller supplies one value row per grid row (use
//!   [`CellValue::Null`] for rows that were not fetched).
//! - OpenRefine's change can insert extra rows below a row when one
//!   entity yields several values for a property (multi-value
//!   extensions); this model stores exactly one value per
//!   (row, property) and never inserts rows.
//! - OpenRefine tags the new columns with a recon config
//!   (`DataExtensionReconConfig`) so they carry recon stats; column
//!   recon configs are not modeled in refiners-core yet.
//! - Fetched [`CellValue::Error`] values are stored as-is (error
//!   cells in the new columns, entries in the source cells' ext
//!   data); only nulls are skipped. Failures therefore stay visible
//!   rather than silently disappearing — the same StoreError
//!   precedent as the fetch-URL feature. (Owner decision point if
//!   errors should instead be excluded from ext data.)
//! - Parsed ext data is bounded: [`MAX_CELL_EXT_ENTRIES`] caps the
//!   entries one cell's JSON may carry, so crafted history entries
//!   cannot make parsing superlinear or allocate without limit.
//!
//! # GREL access
//!
//! [`CellExtData`] is the per-cell store (property id -> value) that
//! GREL's `cell.recon.ext.<property_id>` access reads; see
//! [`crate::grel`]. Independently of that, the extended values are
//! reachable as ordinary columns through `cells["<target column
//! name>"]` once the operation has been applied.

use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;
use crate::value_json::{json_to_value, value_to_json};
use std::collections::HashSet;

/// Parse-time bound on the number of entries in one cell's extended
/// data ([`CellExtData::from_json`]). Legitimate ext data accumulates
/// one entry per fetched property across data-extension operations —
/// far below this in practice. The bound exists so a crafted history
/// entry can neither allocate without limit nor make parsing
/// superlinear (each [`CellExtData::insert`] scans the entries
/// collected so far, so unbounded input would be quadratic).
/// Apply-time growth through `insert` is deliberately uncapped: it is
/// driven by real operations, not parsed input.
pub const MAX_CELL_EXT_ENTRIES: usize = 1024;

/// One property fetched from the reconciliation service.
#[derive(Clone, Debug, PartialEq)]
pub struct DataExtProperty {
    /// The property identifier in the service's schema (e.g. a
    /// Wikidata property id like `P569`).
    pub id: String,
    /// The property's display name, as proposed by the service.
    pub name: String,
    /// The name of the grid column the property's values are written
    /// to.
    pub target_column_name: String,
}

/// The extended data fetched for a single cell: property id -> value.
///
/// This is the per-cell store behind GREL's `cell.recon.ext.
/// <property_id>` access ([`crate::grel`]); it is deliberately
/// independent of the column model so a cell can carry extended data
/// regardless of how the values are also materialized as columns.
/// Embed it on the cell (or its recon data) where that storage is
/// owned.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellExtData {
    entries: Vec<(String, CellValue)>,
}

impl CellExtData {
    /// An empty extended-data store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the fetched `value` for `property_id`, replacing any
    /// prior entry for the same id.
    pub fn insert(&mut self, property_id: impl Into<String>, value: CellValue) {
        let property_id = property_id.into();
        for (id, slot) in self.entries.iter_mut() {
            if *id == property_id {
                *slot = value;
                return;
            }
        }
        self.entries.push((property_id, value));
    }

    /// The fetched value for `property_id`, if present.
    pub fn get(&self, property_id: &str) -> Option<&CellValue> {
        self.entries
            .iter()
            .find(|(id, _)| id.as_str() == property_id)
            .map(|(_, value)| value)
    }

    /// Whether no extended data was fetched for the cell.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates over the (property id, value) pairs in insertion
    /// order.
    pub fn iter<'a>(&'a self) -> impl Iterator<Item = (&'a str, &'a CellValue)> + 'a {
        self.entries
            .iter()
            .map(|(id, value)| (id.as_str(), value))
    }

    /// Serializes the extended data to its JSON shape:
    /// `{"entries": [{"id": ..., "value": ...}, ...]}`, in insertion
    /// order — the shape the archive exporter uses for a cell's
    /// `old_ext_data`. Cell values map through the shared
    /// [`value_to_json`] (crate::value_json).
    pub fn to_json(&self) -> serde_json::Value {
        let entries: Vec<serde_json::Value> = self
            .entries
            .iter()
            .map(|(id, value)| {
                let mut entry = serde_json::Map::new();
                entry.insert("id".to_string(), serde_json::Value::String(id.clone()));
                entry.insert("value".to_string(), value_to_json(value));
                serde_json::Value::Object(entry)
            })
            .collect();
        let mut obj = serde_json::Map::new();
        obj.insert("entries".to_string(), serde_json::Value::Array(entries));
        serde_json::Value::Object(obj)
    }

    /// Parses extended data from its JSON shape, the inverse of
    /// [`to_json`](Self::to_json). Malformed input is a
    /// [`RefineError::Expression`] naming the offending entry, and so
    /// is an entry count beyond [`MAX_CELL_EXT_ENTRIES`] (crafted-input
    /// bound; see the constant).
    ///
    /// Round-trip limitations (documented): date values come back as
    /// plain strings (the shape carries no type tag, like the grid
    /// JSON format), and duplicate ids collapse to the last entry
    /// (matching [`insert`](Self::insert)).
    pub fn from_json(value: &serde_json::Value) -> Result<Self, RefineError> {
        let obj = value.as_object().ok_or_else(|| {
            RefineError::Expression("cell ext data: not a JSON object".to_string())
        })?;
        let entries = match obj.get("entries") {
            Some(serde_json::Value::Array(items)) => items,
            _ => {
                return Err(RefineError::Expression(
                    "cell ext data: missing or invalid \"entries\" array".to_string(),
                ))
            }
        };
        if entries.len() > MAX_CELL_EXT_ENTRIES {
            return Err(RefineError::Expression(format!(
                "cell ext data: {} entries exceed the {MAX_CELL_EXT_ENTRIES}-entry budget",
                entries.len()
            )));
        }
        let mut ext = CellExtData::new();
        for (i, item) in entries.iter().enumerate() {
            let entry = item.as_object().ok_or_else(|| {
                RefineError::Expression(format!("cell ext data: entry {i} is not an object"))
            })?;
            let id = match entry.get("id") {
                Some(serde_json::Value::String(s)) => s.clone(),
                _ => {
                    return Err(RefineError::Expression(format!(
                        "cell ext data: entry {i} has no string \"id\""
                    )))
                }
            };
            let cell_value = match entry.get("value") {
                Some(v) => json_to_value(v).map_err(|e| {
                    RefineError::Expression(format!("cell ext data: entry {i} (\"{id}\"): {e}"))
                })?,
                None => {
                    return Err(RefineError::Expression(format!(
                        "cell ext data: entry {i} (\"{id}\") has no \"value\""
                    )))
                }
            };
            ext.insert(id, cell_value);
        }
        Ok(ext)
    }
}

/// A data-extension edit: the new columns added after a reconciled
/// column, with the pre-fetched values that populate them.
///
/// Built with [`DataExtendOperation::data_extend_with_data`], which
/// validates the fetched data and captures the prior column model so
/// [`revert`](Self::revert) restores the grid exactly. Apply, undo
/// and redo are pure writes; the HTTP fetch that produced
/// `fetched_rows` happens at the app layer (see the module docs).
///
/// Fields are public so the operation can be embedded in
/// [`crate::history::Operation`] and serialized; treat them as
/// read-only after construction — [`apply`](Self::apply) and
/// [`revert`](Self::revert) re-validate them against the grid
/// regardless.
#[derive(Clone, Debug, PartialEq)]
pub struct DataExtendOperation {
    /// 0-based index of the reconciled column the data was fetched
    /// for.
    pub col: usize,
    /// The reconciliation service endpoint the data was fetched
    /// from. Provenance only: the operation never performs I/O.
    pub service_url: String,
    /// The fetched properties, in column order.
    pub properties: Vec<DataExtProperty>,
    /// The pre-fetched values: one inner vector per grid row, each
    /// holding one value per property (row-major,
    /// `fetched_rows[row][property]`).
    pub fetched_rows: Vec<Vec<CellValue>>,
    /// 0-based index the first new column is inserted at (`col + 1`
    /// when the operation was built).
    pub inserted_at: usize,
    /// The column names before the operation. Revert verifies the
    /// grid still matches this snapshot plus the added columns
    /// before mutating anything.
    pub old_column_names: Vec<String>,
    /// The key column index before the operation, restored on
    /// revert.
    pub old_key_column_index: usize,
    /// The source cells' prior extended data, one entry per grid row
    /// (each for the source column `col`), captured at construction
    /// so [`revert`](Self::revert) can restore it. `None` means the
    /// prior state was not captured — operations deserialized from
    /// history files written before this field existed — in which
    /// case revert leaves ext data untouched, matching those files'
    /// original apply behavior (which never touched ext data).
    pub old_ext_data: Option<Vec<Option<CellExtData>>>,
}

impl DataExtendOperation {
    /// Builds the operation that adds one column per property right
    /// after column `col` of `grid`, populated from `fetched_rows`.
    ///
    /// Validates, before anything is captured:
    /// - `col` exists in the grid;
    /// - `properties` is non-empty;
    /// - `fetched_rows` has one inner vector per grid row, each as
    ///   wide as `properties`;
    /// - the target column names are distinct and collide with none
    ///   of the grid's existing column names.
    ///
    /// The service URL is not part of this signature (the fetch has
    /// already happened by the time the operation is built); attach
    /// it afterwards with [`with_service_url`](Self::with_service_url)
    /// for provenance.
    pub fn data_extend_with_data(
        grid: &Grid,
        col: usize,
        properties: Vec<DataExtProperty>,
        fetched_rows: Vec<Vec<CellValue>>,
    ) -> Result<Self, RefineError> {
        let width = grid.column_model().len();
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
        }
        if properties.is_empty() {
            return Err(RefineError::Expression(
                "data extension requires at least one property".to_string(),
            ));
        }
        if fetched_rows.len() != grid.len() {
            return Err(RefineError::RowIndexOutOfBounds {
                index: fetched_rows.len(),
                len: grid.len(),
            });
        }
        for (row, values) in fetched_rows.iter().enumerate() {
            if values.len() != properties.len() {
                return Err(RefineError::RowWidthMismatch {
                    row,
                    expected: properties.len(),
                    actual: values.len(),
                });
            }
        }
        // Name collision checks via sets: the previous per-property
        // scan of the existing names plus a prefix scan of the
        // properties was O(properties × width + properties²) — fine
        // for real operations but disproportionate on a crafted
        // operation at the parse bounds (same class as the
        // extend_column dedup fix in recon_client).
        let existing = grid.column_model().names();
        let existing_set: HashSet<&str> = existing.iter().map(|n| n.as_str()).collect();
        let mut seen: HashSet<&str> = HashSet::new();
        for property in &properties {
            let name = property.target_column_name.as_str();
            if existing_set.contains(name) || !seen.insert(name) {
                return Err(RefineError::DuplicateColumnName(
                    property.target_column_name.clone(),
                ));
            }
        }
        // Capture the source cells' prior ext data for revert.
        let mut old_ext_data = Vec::with_capacity(grid.len());
        for r in 0..grid.len() {
            let row = grid.row(r)?;
            let cell = row.get(col).ok_or(RefineError::ColumnIndexOutOfBounds {
                index: col,
                len: width,
            })?;
            old_ext_data.push(cell.ext_data().cloned());
        }
        Ok(Self {
            col,
            service_url: String::new(),
            properties,
            fetched_rows,
            inserted_at: col + 1,
            old_column_names: existing.to_vec(),
            old_key_column_index: grid.column_model().key_column_index(),
            old_ext_data: Some(old_ext_data),
        })
    }

    /// Attaches the service endpoint the data was fetched from
    /// (provenance; the operation never performs I/O).
    pub fn with_service_url(mut self, service_url: impl Into<String>) -> Self {
        self.service_url = service_url.into();
        self
    }

    /// Adds the new columns after the reconciled column, populates
    /// them from the stored fetched values, and records the fetched
    /// property values on the source cells' ext data (merged with
    /// any existing entries, so unrelated properties survive) — this
    /// is what makes the UI's extended-data indicator appear on the
    /// reconciled cells.
    ///
    /// Value policy (pinned by tests): null fetched values are not
    /// written and do not overwrite existing entries; [`CellValue::Error`]
    /// values, unlike nulls, ARE written — as error cells in the new
    /// columns and as ext-data entries — so a failed fetch stays
    /// visible rather than silently disappearing (the same StoreError
    /// precedent as the fetch-URL feature).
    ///
    /// Everything the inserts and ext-data writes need is
    /// re-validated against the current grid before the first
    /// mutation, so a failure leaves the grid untouched (the
    /// [`crate::history::History`] execute contract).
    pub fn apply(&self, grid: &mut Grid) -> Result<(), RefineError> {
        self.validate_apply(grid)?;
        for (i, property) in self.properties.iter().enumerate() {
            let values: Vec<CellValue> = self
                .fetched_rows
                .iter()
                .map(|row| row[i].clone())
                .collect();
            grid.insert_column(self.inserted_at + i, &property.target_column_name, values)?;
        }
        // Populate the source cells' ext data. Null fetched values
        // (rows without a recon match) are not written and do not
        // overwrite existing entries. All accesses were validated
        // above, so this loop cannot fail halfway through.
        let width = grid.column_model().len();
        for (r, values) in self.fetched_rows.iter().enumerate() {
            let row = grid.row_mut(r)?;
            let cell = row
                .get_mut(self.col)
                .ok_or(RefineError::ColumnIndexOutOfBounds {
                    index: self.col,
                    len: width,
                })?;
            let mut merged = cell.ext_data().cloned().unwrap_or_default();
            for (i, property) in self.properties.iter().enumerate() {
                let value = &values[i];
                if !value.is_null() {
                    merged.insert(property.id.clone(), value.clone());
                }
            }
            if merged.is_empty() {
                cell.set_ext_data(None);
            } else {
                cell.set_ext_data(Some(merged));
            }
        }
        Ok(())
    }

    /// Removes the added columns, restores the prior key column
    /// index and the source cells' prior ext data, returning the
    /// grid to its exact pre-apply state.
    ///
    /// Validated before the first removal: the grid must still be in
    /// the post-apply state (the prior columns unchanged, the added
    /// columns present with their target names at their inserted
    /// positions), so a failure leaves the grid untouched.
    pub fn revert(&self, grid: &mut Grid) -> Result<(), RefineError> {
        self.validate_revert(grid)?;
        for i in (0..self.properties.len()).rev() {
            grid.remove_column(self.inserted_at + i)?;
        }
        grid.column_model_mut()
            .set_key_column_index(self.old_key_column_index)?;
        // Restore the source cells' prior ext data (skipped for
        // operations whose prior state was never captured).
        if let Some(old_ext_data) = &self.old_ext_data {
            for (r, old) in old_ext_data.iter().enumerate() {
                let row = grid.row_mut(r)?;
                if let Some(cell) = row.get_mut(self.col) {
                    cell.set_ext_data(old.clone());
                }
            }
        }
        Ok(())
    }

    /// Re-validates everything `apply` needs against the current
    /// grid, so the sequence of inserts cannot fail halfway through.
    fn validate_apply(&self, grid: &Grid) -> Result<(), RefineError> {
        if self.properties.is_empty() {
            return Err(RefineError::Expression(
                "data extension requires at least one property".to_string(),
            ));
        }
        let width = grid.column_model().len();
        if self.inserted_at > width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: self.inserted_at,
                len: width,
            });
        }
        if self.col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: self.col,
                len: width,
            });
        }
        if self.inserted_at <= self.col {
            return Err(RefineError::Expression(
                "data extension columns must be inserted after the source column".to_string(),
            ));
        }
        if self.fetched_rows.len() != grid.len() {
            return Err(RefineError::RowIndexOutOfBounds {
                index: self.fetched_rows.len(),
                len: grid.len(),
            });
        }
        for (row, values) in self.fetched_rows.iter().enumerate() {
            if values.len() != self.properties.len() {
                return Err(RefineError::RowWidthMismatch {
                    row,
                    expected: self.properties.len(),
                    actual: values.len(),
                });
            }
        }
        let names = grid.column_model().names();
        let name_set: HashSet<&str> = names.iter().map(|n| n.as_str()).collect();
        let mut seen: HashSet<&str> = HashSet::new();
        for property in &self.properties {
            let name = property.target_column_name.as_str();
            if name_set.contains(name) || !seen.insert(name) {
                return Err(RefineError::DuplicateColumnName(
                    property.target_column_name.clone(),
                ));
            }
        }
        Ok(())
    }

    /// Re-validates everything `revert` needs against the current
    /// grid, so the sequence of removals cannot fail halfway through.
    fn validate_revert(&self, grid: &Grid) -> Result<(), RefineError> {
        let old_width = self.old_column_names.len();
        if old_width == 0 {
            return Err(RefineError::Expression(
                "data extension operation captures no prior column model".to_string(),
            ));
        }
        if self.inserted_at > old_width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: self.inserted_at,
                len: old_width,
            });
        }
        if self.col >= old_width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: self.col,
                len: old_width,
            });
        }
        if self.inserted_at <= self.col {
            return Err(RefineError::Expression(
                "data extension columns must be inserted after the source column".to_string(),
            ));
        }
        if let Some(old_ext_data) = &self.old_ext_data {
            if old_ext_data.len() != grid.len() {
                return Err(RefineError::RowIndexOutOfBounds {
                    index: old_ext_data.len(),
                    len: grid.len(),
                });
            }
        }
        // After the removals the model has old_width columns again,
        // so the restored key index must be below that.
        if self.old_key_column_index >= old_width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: self.old_key_column_index,
                len: old_width,
            });
        }
        // The grid must still show the post-apply column model: the
        // prior names with the target names inserted at `inserted_at`.
        let mut expected: Vec<&str> = Vec::with_capacity(old_width + self.properties.len());
        expected.extend(
            self.old_column_names[..self.inserted_at]
                .iter()
                .map(|n| n.as_str()),
        );
        expected.extend(
            self.properties
                .iter()
                .map(|p| p.target_column_name.as_str()),
        );
        expected.extend(
            self.old_column_names[self.inserted_at..]
                .iter()
                .map(|n| n.as_str()),
        );
        let actual: Vec<&str> = grid
            .column_model()
            .names()
            .iter()
            .map(|n| n.as_str())
            .collect();
        if actual != expected {
            return Err(RefineError::Expression(
                "grid columns do not match the data extension's post-apply state".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;

    /// A small grid:
    ///   name    | age
    ///   "Iran"  | 30.0
    ///   "Japan" | 25.0
    fn sample_grid() -> Grid {
        let cm = ColumnModel::new(vec!["name".to_string(), "age".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("Iran"), CellValue::number(30.0)]),
            Row::from_values(vec![CellValue::string("Japan"), CellValue::number(25.0)]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    fn properties() -> Vec<DataExtProperty> {
        vec![
            DataExtProperty {
                id: "P569".to_string(),
                name: "date of birth".to_string(),
                target_column_name: "dob".to_string(),
            },
            DataExtProperty {
                id: "P19".to_string(),
                name: "place of birth".to_string(),
                target_column_name: "pob".to_string(),
            },
        ]
    }

    fn fetched_rows() -> Vec<Vec<CellValue>> {
        vec![
            vec![
                CellValue::string("1950-03-11"),
                CellValue::string("Tehran"),
            ],
            vec![CellValue::Null, CellValue::string("Tokyo")],
        ]
    }

    fn column_names(grid: &Grid) -> Vec<&str> {
        grid.column_model()
            .names()
            .iter()
            .map(|n| n.as_str())
            .collect()
    }

    #[test]
    fn constructor_rejects_an_unknown_column() {
        let g = sample_grid();
        let err =
            DataExtendOperation::data_extend_with_data(&g, 5, properties(), fetched_rows())
                .unwrap_err();
        assert!(matches!(
            err,
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 2 }
        ));
    }

    #[test]
    fn constructor_rejects_empty_properties() {
        let g = sample_grid();
        let err = DataExtendOperation::data_extend_with_data(&g, 0, vec![], fetched_rows())
            .unwrap_err();
        assert!(matches!(err, RefineError::Expression(_)));
    }

    #[test]
    fn constructor_rejects_a_row_count_mismatch() {
        let g = sample_grid();
        let err = DataExtendOperation::data_extend_with_data(
            &g,
            0,
            properties(),
            vec![vec![CellValue::Null, CellValue::Null]],
        )
        .unwrap_err();
        assert!(matches!(
            err,
            RefineError::RowIndexOutOfBounds { index: 1, len: 2 }
        ));
    }

    #[test]
    fn constructor_rejects_a_width_mismatch() {
        let g = sample_grid();
        let mut rows = fetched_rows();
        rows[1].pop();
        let err = DataExtendOperation::data_extend_with_data(&g, 0, properties(), rows)
            .unwrap_err();
        assert!(matches!(
            err,
            RefineError::RowWidthMismatch {
                row: 1,
                expected: 2,
                actual: 1
            }
        ));
    }

    // constructor rejects duplicate target names
    #[test]
    fn constructor_rej_dup_target_names() {
        let g = sample_grid();
        let mut props = properties();
        props[1].target_column_name = "dob".to_string();
        let err = DataExtendOperation::data_extend_with_data(&g, 0, props, fetched_rows())
            .unwrap_err();
        match err {
            RefineError::DuplicateColumnName(name) => assert_eq!(name, "dob"),
            other => panic!("expected DuplicateColumnName, got {other:?}"),
        }
    }

    // constructor rejects a target name colliding with an existing column
    #[test]
    fn constructor_rej_target_name_colliding() {
        let g = sample_grid();
        let mut props = properties();
        props[0].target_column_name = "age".to_string();
        let err = DataExtendOperation::data_extend_with_data(&g, 0, props, fetched_rows())
            .unwrap_err();
        match err {
            RefineError::DuplicateColumnName(name) => assert_eq!(name, "age"),
            other => panic!("expected DuplicateColumnName, got {other:?}"),
        }
    }

    #[test]
    fn constructor_captures_the_prior_state() {
        let g = sample_grid();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap();
        assert_eq!(op.col, 0);
        assert_eq!(op.inserted_at, 1);
        assert_eq!(op.old_column_names, vec!["name".to_string(), "age".to_string()]);
        assert_eq!(op.old_key_column_index, 0);
        assert!(op.service_url.is_empty());
        assert_eq!(op.properties.len(), 2);
        assert_eq!(op.fetched_rows.len(), 2);
    }

    #[test]
    fn with_service_url_attaches_provenance() {
        let g = sample_grid();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap()
            .with_service_url("https://wikidata.example/recon");
        assert_eq!(op.service_url, "https://wikidata.example/recon");
    }

    // apply adds the columns after the reconciled column
    #[test]
    fn apply_adds_cols_post_reconciled_col() {
        let mut g = sample_grid();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap();

        op.apply(&mut g).unwrap();

        assert_eq!(column_names(&g), vec!["name", "dob", "pob", "age"]);
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("1950-03-11")
        );
        assert_eq!(
            g.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("Tehran")
        );
        assert_eq!(g.row(1).unwrap().get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(
            g.row(1).unwrap().get(2).unwrap().value(),
            &CellValue::string("Tokyo")
        );
        // The prior columns are untouched, only shifted right.
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Iran")
        );
        assert_eq!(
            g.row(0).unwrap().get(3).unwrap().value(),
            &CellValue::number(30.0)
        );
    }

    #[test]
    fn apply_preserves_the_fetched_value_types() {
        let mut g = sample_grid();
        let rows = vec![
            vec![CellValue::number(1.5), CellValue::boolean(true)],
            vec![
                CellValue::date("1950-03-11T00:00:00Z").unwrap(),
                CellValue::Null,
            ],
        ];
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), rows).unwrap();

        op.apply(&mut g).unwrap();

        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(1.5)
        );
        assert_eq!(
            g.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::boolean(true)
        );
        assert_eq!(
            g.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::Date("1950-03-11T00:00:00Z".to_string())
        );
        assert_eq!(g.row(1).unwrap().get(2).unwrap().value(), &CellValue::Null);
    }

    // apply shifts the key column index and revert restores it
    #[test]
    fn apply_shifts_key_col_idx_revert_restores() {
        let mut g = sample_grid();
        g.column_model_mut().set_key_column_index(1).unwrap();
        let original = g.clone();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap();
        assert_eq!(op.old_key_column_index, 1);

        op.apply(&mut g).unwrap();
        // Both inserts land at or before the key column, so the key
        // index shifts right twice and still points at "age".
        assert_eq!(g.column_model().key_column_index(), 3);
        assert_eq!(g.column_model().name(3).unwrap(), "age");

        op.revert(&mut g).unwrap();
        assert_eq!(g, original);
        assert_eq!(g.column_model().key_column_index(), 1);
    }

    #[test]
    fn revert_restores_the_exact_prior_grid() {
        let mut g = sample_grid();
        let original = g.clone();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap();

        op.apply(&mut g).unwrap();
        assert_ne!(g, original);

        op.revert(&mut g).unwrap();
        assert_eq!(g, original);
    }

    #[test]
    fn apply_revert_apply_redoes_identically() {
        let mut g = sample_grid();
        let original = g.clone();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap();

        op.apply(&mut g).unwrap();
        let applied = g.clone();
        op.revert(&mut g).unwrap();
        assert_eq!(g, original);

        op.apply(&mut g).unwrap();
        assert_eq!(g, applied);
    }

    // apply fails without mutating when the grid changed
    #[test]
    fn apply_fails_wo_mutating_grid_changed() {
        let mut g = sample_grid();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap();
        // A column named "dob" appears after the operation was built.
        g.insert_column(2, "dob", vec![CellValue::Null, CellValue::Null])
            .unwrap();
        let before = g.clone();

        match op.apply(&mut g) {
            Err(RefineError::DuplicateColumnName(name)) => assert_eq!(name, "dob"),
            other => panic!("expected DuplicateColumnName, got {other:?}"),
        }
        assert_eq!(g, before);
    }

    // revert fails without mutating when the grid changed
    #[test]
    fn revert_fails_wo_mutating_grid_changed() {
        let mut g = sample_grid();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap();
        op.apply(&mut g).unwrap();
        // One of the added columns is renamed after the apply.
        g.column_model_mut().rename(1, "renamed").unwrap();
        let before = g.clone();

        match op.revert(&mut g) {
            Err(RefineError::Expression(_)) => {}
            other => panic!("expected Expression, got {other:?}"),
        }
        assert_eq!(g, before);
    }

    // cell ext data records replaces and iterates
    #[test]
    fn cell_ext_data_recs_repl_and_iterates() {
        let mut ext = CellExtData::new();
        assert!(ext.is_empty());
        assert_eq!(ext.get("P569"), None);

        ext.insert("P569", CellValue::string("1950-03-11"));
        ext.insert("P19", CellValue::string("Tehran"));
        assert!(!ext.is_empty());
        assert_eq!(ext.get("P569"), Some(&CellValue::string("1950-03-11")));
        assert_eq!(ext.get("P19"), Some(&CellValue::string("Tehran")));
        assert_eq!(ext.get("P000"), None);

        // Re-inserting an id replaces its value, keeping one entry.
        ext.insert("P569", CellValue::Null);
        assert_eq!(ext.get("P569"), Some(&CellValue::Null));
        let entries: Vec<(&str, &CellValue)> = ext.iter().collect();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, "P569");
        assert_eq!(entries[1].0, "P19");
    }

    // cell ext data to json matches the archive shape
    #[test]
    fn cell_ext_data_json_match_arch_shape() {
        // The shape the archive exporter uses for old_ext_data, in
        // insertion order.
        let mut ext = CellExtData::new();
        ext.insert("P569", CellValue::string("1952-03-11"));
        ext.insert("P31", CellValue::number(5.0));
        assert_eq!(
            ext.to_json(),
            serde_json::json!({
                "entries": [
                    {"id": "P569", "value": "1952-03-11"},
                    {"id": "P31", "value": 5.0},
                ]
            })
        );
        // Empty store.
        assert_eq!(
            CellExtData::new().to_json(),
            serde_json::json!({"entries": []})
        );
        // Every CellValue variant maps as refiners-export's
        // value_to_json does (dates as ISO strings, errors as
        // {"error": ...}, non-finite numbers as null).
        let mut all = CellExtData::new();
        all.insert("n", CellValue::Null);
        all.insert("b", CellValue::boolean(true));
        all.insert("d", CellValue::date("2026-01-02T03:04:05Z").unwrap());
        all.insert("e", CellValue::error("boom"));
        all.insert("nan", CellValue::number(f64::NAN));
        assert_eq!(
            all.to_json(),
            serde_json::json!({
                "entries": [
                    {"id": "n", "value": null},
                    {"id": "b", "value": true},
                    {"id": "d", "value": "2026-01-02T03:04:05Z"},
                    {"id": "e", "value": {"error": "boom"}},
                    {"id": "nan", "value": null},
                ]
            })
        );
    }

    #[test]
    fn cell_ext_data_json_round_trip() {
        let mut ext = CellExtData::new();
        ext.insert("P569", CellValue::string("1952-03-11"));
        ext.insert("P31", CellValue::number(5.0));
        ext.insert("P21", CellValue::boolean(true));
        ext.insert("Px", CellValue::Null);
        ext.insert("Pe", CellValue::error("boom"));
        let recovered = CellExtData::from_json(&ext.to_json()).unwrap();
        assert_eq!(recovered, ext);

        // Documented limitation: dates come back as plain strings
        // (the JSON shape carries no type tag).
        let mut with_date = CellExtData::new();
        with_date.insert("D", CellValue::date("2026-01-02T03:04:05Z").unwrap());
        let recovered = CellExtData::from_json(&with_date.to_json()).unwrap();
        assert_eq!(
            recovered.get("D"),
            Some(&CellValue::string("2026-01-02T03:04:05Z"))
        );
    }

    // cell ext data from json rejects malformed input
    #[test]
    fn cell_ext_data_json_rej_malformed_input() {
        // Not an object.
        assert!(CellExtData::from_json(&serde_json::json!([1, 2])).is_err());
        assert!(CellExtData::from_json(&serde_json::json!("x")).is_err());
        // Missing or invalid "entries".
        assert!(CellExtData::from_json(&serde_json::json!({})).is_err());
        assert!(CellExtData::from_json(&serde_json::json!({"entries": {}})).is_err());
        // Entry not an object.
        assert!(CellExtData::from_json(&serde_json::json!({"entries": [1]})).is_err());
        // Missing or non-string id.
        assert!(
            CellExtData::from_json(&serde_json::json!({"entries": [{"value": 1}]})).is_err()
        );
        assert!(
            CellExtData::from_json(&serde_json::json!({"entries": [{"id": 1, "value": 1}]}))
                .is_err()
        );
        // Missing value.
        assert!(
            CellExtData::from_json(&serde_json::json!({"entries": [{"id": "P"}]})).is_err()
        );
        // Values that cannot be stored in a cell.
        assert!(
            CellExtData::from_json(&serde_json::json!({"entries": [{"id": "P", "value": [1]}]}))
                .is_err()
        );
        assert!(
            CellExtData::from_json(
                &serde_json::json!({"entries": [{"id": "P", "value": {"x": 1}}]})
            )
            .is_err()
        );
        // An empty entries array is valid.
        assert_eq!(
            CellExtData::from_json(&serde_json::json!({"entries": []})).unwrap(),
            CellExtData::new()
        );
    }

    // ----- ext data population on the source cells -------------------

    /// The ext data of the source column's (column 0) cell in row `r`.
    fn source_ext(g: &Grid, r: usize) -> Option<CellExtData> {
        g.row(r).unwrap().get(0).unwrap().ext_data().cloned()
    }

    // apply populates the source cells ext data
    #[test]
    fn apply_populates_the_src_cells_ext_data() {
        let mut g = sample_grid();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap();

        op.apply(&mut g).unwrap();

        // Row 0 fetched both properties; row 1 fetched only P19 (its
        // P569 value is null and is not written).
        let ext0 = source_ext(&g, 0).unwrap();
        assert_eq!(ext0.get("P569"), Some(&CellValue::string("1950-03-11")));
        assert_eq!(ext0.get("P19"), Some(&CellValue::string("Tehran")));
        let ext1 = source_ext(&g, 1).unwrap();
        assert_eq!(ext1.get("P569"), None);
        assert_eq!(ext1.get("P19"), Some(&CellValue::string("Tokyo")));
        // The fetched columns are still added as before.
        assert_eq!(column_names(&g), vec!["name", "dob", "pob", "age"]);
    }

    // apply merges with existing ext data and revert restores it
    #[test]
    fn apply_merges_exist_ext_data_revert() {
        let mut g = sample_grid();
        // An unrelated property already fetched onto row 0's cell.
        let mut prior = CellExtData::new();
        prior.insert("P31", CellValue::string("Q5"));
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_ext_data(Some(prior.clone()));
        let original = g.clone();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap();
        // The constructor captured the prior ext data.
        assert_eq!(op.old_ext_data.as_ref().unwrap()[0], Some(prior.clone()));
        assert_eq!(op.old_ext_data.as_ref().unwrap()[1], None);

        op.apply(&mut g).unwrap();
        let ext0 = source_ext(&g, 0).unwrap();
        // The unrelated property survives the merge.
        assert_eq!(ext0.get("P31"), Some(&CellValue::string("Q5")));
        assert_eq!(ext0.get("P569"), Some(&CellValue::string("1950-03-11")));

        op.revert(&mut g).unwrap();
        assert_eq!(g, original);
        assert_eq!(source_ext(&g, 0), Some(prior));
        assert_eq!(source_ext(&g, 1), None);
    }

    // apply revert apply redoes the ext data identically
    #[test]
    fn apply_revert_apply_redoes_ext_data() {
        let mut g = sample_grid();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap();

        op.apply(&mut g).unwrap();
        let applied = g.clone();
        op.revert(&mut g).unwrap();
        assert_eq!(source_ext(&g, 0), None);

        // Re-apply merges into the restored (empty) ext data, so the
        // redo produces exactly the first apply's state.
        op.apply(&mut g).unwrap();
        assert_eq!(g, applied);
    }

    // apply leaves cells without fetched values untouched
    #[test]
    fn apply_leaves_cells_wo_fetched_vals() {
        let mut g = sample_grid();
        // No property fetched for either row: all nulls.
        let rows = vec![
            vec![CellValue::Null, CellValue::Null],
            vec![CellValue::Null, CellValue::Null],
        ];
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), rows).unwrap();

        op.apply(&mut g).unwrap();

        // No empty ext-data stores are created on the source cells.
        assert_eq!(source_ext(&g, 0), None);
        assert_eq!(source_ext(&g, 1), None);
    }

    // ----- crafted-operation bounds -----------------------------------
    // The history parser builds DataExtendOperation field by field,
    // bypassing the constructor — so apply/revert's own re-validation
    // is the real gate against crafted entries. These tests pin that
    // gate: loud errors, no panics, no partial mutation.

    /// A field-by-field operation like the history parser builds.
    fn crafted_op(fetched_rows: Vec<Vec<CellValue>>) -> DataExtendOperation {
        DataExtendOperation {
            col: 0,
            service_url: String::new(),
            properties: properties(),
            fetched_rows,
            inserted_at: 1,
            old_column_names: vec!["name".to_string(), "age".to_string()],
            old_key_column_index: 0,
            old_ext_data: None,
        }
    }

    // apply rejects crafted fetched rows dimensions without mutating
    #[test]
    fn apply_rej_crafted_fetched_rows() {
        // More rows than the grid.
        let mut g = sample_grid();
        let before = g.clone();
        let op = crafted_op(vec![
            vec![CellValue::Null, CellValue::Null],
            vec![CellValue::Null, CellValue::Null],
            vec![CellValue::Null, CellValue::Null],
        ]);
        assert!(matches!(
            op.apply(&mut g),
            Err(RefineError::RowIndexOutOfBounds { .. })
        ));
        assert_eq!(g, before);
        // A row wider than the property list.
        let mut g = sample_grid();
        let before = g.clone();
        let op = crafted_op(vec![
            vec![CellValue::Null, CellValue::Null, CellValue::Null],
            vec![CellValue::Null, CellValue::Null],
        ]);
        assert!(matches!(
            op.apply(&mut g),
            Err(RefineError::RowWidthMismatch { .. })
        ));
        assert_eq!(g, before);
        // A row narrower than the property list.
        let mut g = sample_grid();
        let before = g.clone();
        let op = crafted_op(vec![vec![CellValue::Null], vec![CellValue::Null]]);
        assert!(matches!(
            op.apply(&mut g),
            Err(RefineError::RowWidthMismatch { .. })
        ));
        assert_eq!(g, before);
        // Fewer rows than the grid.
        let mut g = sample_grid();
        let before = g.clone();
        let op = crafted_op(vec![vec![CellValue::Null, CellValue::Null]]);
        assert!(matches!(
            op.apply(&mut g),
            Err(RefineError::RowIndexOutOfBounds { .. })
        ));
        assert_eq!(g, before);
    }

    // apply rejects crafted insert positions without mutating
    #[test]
    fn apply_rej_crafted_insert_positions_wo() {
        // inserted_at beyond the grid width.
        let mut g = sample_grid();
        let before = g.clone();
        let mut op = crafted_op(fetched_rows());
        op.inserted_at = 5;
        assert!(matches!(
            op.apply(&mut g),
            Err(RefineError::ColumnIndexOutOfBounds { .. })
        ));
        assert_eq!(g, before);
        // inserted_at not after the source column.
        let mut g = sample_grid();
        let before = g.clone();
        let mut op = crafted_op(fetched_rows());
        op.inserted_at = 0;
        assert!(matches!(op.apply(&mut g), Err(RefineError::Expression(_))));
        assert_eq!(g, before);
        // Source column beyond the grid width.
        let mut g = sample_grid();
        let before = g.clone();
        let mut op = crafted_op(fetched_rows());
        op.col = 7;
        assert!(matches!(
            op.apply(&mut g),
            Err(RefineError::ColumnIndexOutOfBounds { .. })
        ));
        assert_eq!(g, before);
    }

    // apply rejects crafted duplicate target names
    #[test]
    fn apply_rej_crafted_dup_target_names() {
        // The constructor refuses these; a field-by-field crafted
        // operation must be refused by apply's own re-validation.
        let mut g = sample_grid();
        let before = g.clone();
        let mut op = crafted_op(fetched_rows());
        op.properties[1].target_column_name = "dob".to_string();
        assert!(matches!(
            op.apply(&mut g),
            Err(RefineError::DuplicateColumnName(_))
        ));
        assert_eq!(g, before);
        // Colliding with an existing column name.
        let mut g = sample_grid();
        let before = g.clone();
        let mut op = crafted_op(fetched_rows());
        op.properties[0].target_column_name = "age".to_string();
        assert!(matches!(
            op.apply(&mut g),
            Err(RefineError::DuplicateColumnName(_))
        ));
        assert_eq!(g, before);
    }

    // revert rejects crafted old ext data row counts without mutating
    #[test]
    fn revert_rej_crafted_old_ext_data_row_cnts() {
        let mut g = sample_grid();
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), fetched_rows())
            .unwrap();
        op.apply(&mut g).unwrap();
        let applied = g.clone();
        // A crafted revert whose captured old_ext_data does not match
        // the grid's row count.
        let mut crafted = op.clone();
        crafted.old_ext_data = Some(vec![None]);
        assert!(matches!(
            crafted.revert(&mut g),
            Err(RefineError::RowIndexOutOfBounds { .. })
        ));
        assert_eq!(g, applied);
    }

    // apply stores error values as visible error cells
    #[test]
    fn apply_stores_err_vals_visible_err_cells() {
        // Pinned intended behavior: a fetched Error value is data,
        // not a null — it is written as an error cell in the new
        // column and merged into the source cell's ext data (only
        // nulls are skipped), so failures stay visible.
        let mut g = sample_grid();
        let rows = vec![
            vec![
                CellValue::Error("fetch failed".to_string()),
                CellValue::Null,
            ],
            vec![CellValue::Null, CellValue::Null],
        ];
        let op = DataExtendOperation::data_extend_with_data(&g, 0, properties(), rows).unwrap();
        op.apply(&mut g).unwrap();
        // The new column carries the error cell.
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::Error("fetch failed".to_string())
        );
        // ... and the ext data records it under the property id.
        let ext0 = source_ext(&g, 0).unwrap();
        assert_eq!(
            ext0.get("P569"),
            Some(&CellValue::Error("fetch failed".to_string()))
        );
        // Row 1 (all nulls) is untouched.
        assert_eq!(source_ext(&g, 1), None);
    }

    // cell ext data from json caps the entry count
    #[test]
    fn cell_ext_data_json_caps_entry_cnt() {
        // At the cap: parses (all ids distinct).
        let entries: Vec<serde_json::Value> = (0..MAX_CELL_EXT_ENTRIES)
            .map(|i| serde_json::json!({"id": format!("P{i}"), "value": i}))
            .collect();
        let ext = CellExtData::from_json(&serde_json::json!({"entries": entries})).unwrap();
        assert_eq!(ext.iter().count(), MAX_CELL_EXT_ENTRIES);
        // Over the cap: a loud error, not a silent truncate.
        let entries: Vec<serde_json::Value> = (0..=MAX_CELL_EXT_ENTRIES)
            .map(|i| serde_json::json!({"id": format!("P{i}"), "value": i}))
            .collect();
        assert!(matches!(
            CellExtData::from_json(&serde_json::json!({"entries": entries})),
            Err(RefineError::Expression(msg)) if msg.contains("entry budget")
        ));
    }
}
