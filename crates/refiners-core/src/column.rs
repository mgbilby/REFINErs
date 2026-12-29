//! The column model: ordered, uniquely-named columns, plus the key column
//! used by records mode (the first column by default, as in OpenRefine).

use crate::error::RefineError;
use std::collections::HashSet;

/// The ordered set of columns of a grid.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnModel {
    names: Vec<String>,
    key_column_index: usize,
}

impl ColumnModel {
    /// Creates a column model from unique, non-empty column names.
    /// The key column defaults to the first column.
    pub fn new(names: Vec<String>) -> Result<Self, RefineError> {
        if names.is_empty() {
            return Err(RefineError::EmptyColumnModel);
        }
        let mut seen = HashSet::with_capacity(names.len());
        for name in &names {
            if !seen.insert(name.as_str()) {
                return Err(RefineError::DuplicateColumnName(name.clone()));
            }
        }
        Ok(Self {
            names,
            key_column_index: 0,
        })
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn name(&self, index: usize) -> Result<&str, RefineError> {
        self.names
            .get(index)
            .map(String::as_str)
            .ok_or(RefineError::ColumnIndexOutOfBounds {
                index,
                len: self.names.len(),
            })
    }

    pub fn index_of(&self, name: &str) -> Result<usize, RefineError> {
        self.names
            .iter()
            .position(|n| n == name)
            .ok_or_else(|| RefineError::UnknownColumn(name.to_string()))
    }

    /// The column whose cells group rows into records in records mode.
    pub fn key_column_index(&self) -> usize {
        self.key_column_index
    }

    pub fn set_key_column_index(&mut self, index: usize) -> Result<(), RefineError> {
        if index >= self.names.len() {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index,
                len: self.names.len(),
            });
        }
        self.key_column_index = index;
        Ok(())
    }

    /// Renames a column, keeping names unique.
    pub fn rename(&mut self, index: usize, new_name: &str) -> Result<(), RefineError> {
        if index >= self.names.len() {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index,
                len: self.names.len(),
            });
        }
        if self.names[index] == new_name {
            return Ok(());
        }
        if self
            .names
            .iter()
            .enumerate()
            .any(|(i, n)| i != index && n == new_name)
        {
            return Err(RefineError::DuplicateColumnName(new_name.to_string()));
        }
        self.names[index].clear();
        self.names[index].push_str(new_name);
        Ok(())
    }

    /// Renames several columns at once, atomically. All indices and
    /// the uniqueness of the *resulting* name set are validated
    /// before anything is mutated, so a failure leaves the model
    /// untouched; because the final name vector is validated and
    /// assigned as a whole, swaps and rename chains (which would
    /// collide mid-way with one-at-a-time [`rename`](Self::rename))
    /// work correctly. Used by `Operation::MassRenameColumn`.
    pub(crate) fn rename_many(&mut self, changes: &[(usize, &str)]) -> Result<(), RefineError> {
        let mut names = self.names.clone();
        for (index, new_name) in changes {
            if *index >= names.len() {
                return Err(RefineError::ColumnIndexOutOfBounds {
                    index: *index,
                    len: names.len(),
                });
            }
            names[*index] = (*new_name).to_string();
        }
        let mut seen: HashSet<&str> = HashSet::with_capacity(names.len());
        for name in &names {
            if !seen.insert(name.as_str()) {
                return Err(RefineError::DuplicateColumnName(name.clone()));
            }
        }
        self.names = names;
        Ok(())
    }

    /// Appends a column, returning its new index.
    pub fn add_column(&mut self, name: &str) -> Result<usize, RefineError> {
        let index = self.names.len();
        self.insert_column(index, name)?;
        Ok(index)
    }

    /// Inserts a column at `index` (`0..=len`), shifting the columns
    /// at and after it one position to the right. The key column
    /// index is adjusted to keep pointing at the same logical column.
    /// Validated (bounds, name uniqueness) before anything is
    /// mutated, so a failure leaves the model untouched.
    pub fn insert_column(&mut self, index: usize, name: &str) -> Result<(), RefineError> {
        let len = self.names.len();
        if index > len {
            return Err(RefineError::ColumnIndexOutOfBounds { index, len });
        }
        if self.names.iter().any(|n| n == name) {
            return Err(RefineError::DuplicateColumnName(name.to_string()));
        }
        self.names.insert(index, name.to_string());
        if index <= self.key_column_index {
            self.key_column_index += 1;
        }
        Ok(())
    }

    /// Removes a column, returning its name. The key column index is
    /// adjusted to keep pointing at the same logical column where possible.
    pub fn remove_column(&mut self, index: usize) -> Result<String, RefineError> {
        if index >= self.names.len() {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index,
                len: self.names.len(),
            });
        }
        if self.names.len() == 1 {
            return Err(RefineError::CannotRemoveLastColumn);
        }
        let removed = self.names.remove(index);
        if index < self.key_column_index {
            self.key_column_index -= 1;
        }
        if self.key_column_index >= self.names.len() {
            self.key_column_index = self.names.len() - 1;
        }
        Ok(removed)
    }

    /// Moves the column at `from` to position `to`, remapping the key
    /// column index so it keeps pointing at the same logical column.
    pub fn move_column(&mut self, from: usize, to: usize) -> Result<(), RefineError> {
        let len = self.names.len();
        if from >= len {
            return Err(RefineError::ColumnIndexOutOfBounds { index: from, len });
        }
        if to >= len {
            return Err(RefineError::ColumnIndexOutOfBounds { index: to, len });
        }
        if from == to {
            return Ok(());
        }
        if from < to {
            if from + 1 == to {
                self.names.swap(from, to);
            } else {
                self.names[from..=to].rotate_left(1);
            }
        } else if to + 1 == from {
            self.names.swap(to, from);
        } else {
            self.names[to..=from].rotate_right(1);
        }
        self.key_column_index = remap_index(self.key_column_index, from, to);
        Ok(())
    }
}

/// Where index `i` ends up after the element at `from` is moved to `to`.
fn remap_index(i: usize, from: usize, to: usize) -> usize {
    if i == from {
        to
    } else if from < to && i > from && i <= to {
        i - 1
    } else if to < from && i >= to && i < from {
        i + 1
    } else {
        i
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(names: &[&str]) -> ColumnModel {
        ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap()
    }

    #[test]
    fn new_validates_names() {
        assert_eq!(
            ColumnModel::new(vec![]).unwrap_err(),
            RefineError::EmptyColumnModel
        );
        assert_eq!(
            ColumnModel::new(vec!["a".into(), "a".into()]).unwrap_err(),
            RefineError::DuplicateColumnName("a".into())
        );
        let m = model(&["a", "b"]);
        assert_eq!(m.len(), 2);
        assert_eq!(m.key_column_index(), 0);
    }

    #[test]
    fn lookup_by_name_and_index() {
        let m = model(&["a", "b", "c"]);
        assert_eq!(m.name(1).unwrap(), "b");
        assert_eq!(m.index_of("c").unwrap(), 2);
        assert_eq!(
            m.index_of("zzz").unwrap_err(),
            RefineError::UnknownColumn("zzz".into())
        );
        assert!(matches!(
            m.name(3).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 3, len: 3 }
        ));
    }

    #[test]
    fn rename_keeps_names_unique() {
        let mut m = model(&["alpha", "beta"]);
        assert_eq!(
            m.rename(0, "beta").unwrap_err(),
            RefineError::DuplicateColumnName("beta".into())
        );
        let ptr_before = m.names()[0].as_ptr();
        m.rename(0, "alpha").unwrap();
        assert_eq!(m.names()[0].as_ptr(), ptr_before);
        // Renaming to a shorter/same-length string reuses the allocation.
        m.rename(0, "zeta").unwrap();
        assert_eq!(m.names()[0].as_ptr(), ptr_before);
        assert_eq!(m.names(), &["zeta".to_string(), "beta".to_string()]);
    }

    #[test]
    fn add_and_remove_columns() {
        let mut m = model(&["a", "b"]);
        assert_eq!(m.add_column("c").unwrap(), 2);
        assert_eq!(
            m.add_column("a").unwrap_err(),
            RefineError::DuplicateColumnName("a".into())
        );
        assert_eq!(m.remove_column(0).unwrap(), "a");
        assert_eq!(m.names(), &["b".to_string(), "c".to_string()]);

        let mut single = model(&["only"]);
        assert_eq!(
            single.remove_column(0).unwrap_err(),
            RefineError::CannotRemoveLastColumn
        );
    }

    #[test]
    fn insert_column_shifts_positions_and_key_index() {
        let mut m = model(&["a", "b", "c"]);
        m.set_key_column_index(1).unwrap(); // key = "b"

        // Inserting before the key shifts it right, keeping the same
        // logical key column.
        m.insert_column(0, "z").unwrap();
        assert_eq!(m.names(), &["z", "a", "b", "c"]);
        assert_eq!(m.key_column_index(), 2);
        assert_eq!(m.name(m.key_column_index()).unwrap(), "b");

        // Inserting after the key leaves it alone.
        m.insert_column(4, "y").unwrap();
        assert_eq!(m.names(), &["z", "a", "b", "c", "y"]);
        assert_eq!(m.key_column_index(), 2);

        // Inserting at the end appends, like add_column.
        let mut m2 = model(&["a"]);
        m2.insert_column(1, "b").unwrap();
        assert_eq!(m2.names(), &["a", "b"]);
        assert_eq!(m2.key_column_index(), 0);
    }

    #[test]
    fn insert_column_validates_before_mutating() {
        let mut m = model(&["a", "b"]);
        assert_eq!(
            m.insert_column(3, "c").unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 3, len: 2 }
        );
        assert_eq!(
            m.insert_column(0, "a").unwrap_err(),
            RefineError::DuplicateColumnName("a".to_string())
        );
        assert_eq!(m.names(), &["a".to_string(), "b".to_string()]);
        assert_eq!(m.key_column_index(), 0);
    }

    #[test]
    fn remove_adjusts_key_column_index() {
        let mut m = model(&["a", "b", "c"]);
        m.set_key_column_index(2).unwrap();
        m.remove_column(0).unwrap(); // removed before key: key shifts down
        assert_eq!(m.key_column_index(), 1);
        assert_eq!(m.name(m.key_column_index()).unwrap(), "c");

        m.remove_column(1).unwrap(); // removed the key column itself (last position)
        assert_eq!(m.key_column_index(), 0);
    }

    #[test]
    fn move_column_remaps_key_index() {
        let mut m = model(&["a", "b", "c", "d"]);
        m.set_key_column_index(1).unwrap(); // key = "b"

        m.move_column(1, 3).unwrap(); // move key "b" to the end
        assert_eq!(m.names(), &["a", "c", "d", "b"]);
        assert_eq!(m.key_column_index(), 3);

        m.move_column(3, 0).unwrap(); // move "b" back to the front
        assert_eq!(m.names(), &["b", "a", "c", "d"]);
        assert_eq!(m.key_column_index(), 0);

        // Moving a column across the key shifts the key by one.
        let mut m2 = model(&["a", "b", "c", "d"]);
        m2.set_key_column_index(2).unwrap(); // key = "c"
        m2.move_column(0, 3).unwrap(); // "a" jumps over "c"
        assert_eq!(m2.names(), &["b", "c", "d", "a"]);
        assert_eq!(m2.key_column_index(), 1);
        assert_eq!(m2.name(m2.key_column_index()).unwrap(), "c");
    }

    #[test]
    fn key_column_index_is_validated() {
        let mut m = model(&["a"]);
        assert!(matches!(
            m.set_key_column_index(1).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 1, len: 1 }
        ));
        m.set_key_column_index(0).unwrap();
    }
}
