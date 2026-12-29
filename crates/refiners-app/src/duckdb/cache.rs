//! Revision-keyed cache of grids already loaded into the in-memory DuckDB
//! analytics instance.
//!
//! Avoids re-serializing and re-inserting an unchanged `refiners-core`
//! [`Grid`] on every search, facet, sort, or export operation. A table
//! entry is keyed by table name and verified against `(rev, row_count,
//! col_names)`: mutating the grid (which advances `rev`) or changing its
//! dimensions/schema automatically treats the cached table as stale.
//!
//! Uses `std::sync::{Mutex, OnceLock}`, which compiles and works cleanly
//! on both `wasm32-unknown-unknown` and multi-threaded host unit tests.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use refiners_core::Grid;

use super::PushdownError;

/// Metadata recorded when a [`Grid`] is loaded into a DuckDB table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedTableMeta {
    /// Grid/history revision at the time the table was loaded.
    pub rev: u64,
    /// Number of rows loaded into the table.
    pub row_count: usize,
    /// Column names in positional order (`c0`, `c1`, …).
    pub col_names: Vec<String>,
}

impl LoadedTableMeta {
    fn matches(&self, rev: u64, row_count: usize, col_names: &[String]) -> bool {
        self.rev == rev && self.row_count == row_count && self.col_names.as_slice() == col_names
    }
}

/// Inner cache map, factored out so unit tests can exercise
/// invalidation (including `invalidate_all`) deterministically without
/// racing against parallel tests sharing the process-global cache.
#[derive(Default)]
struct TableCache {
    entries: HashMap<String, LoadedTableMeta>,
}

impl TableCache {
    fn is_fresh(&self, table: &str, rev: u64, row_count: usize, col_names: &[String]) -> bool {
        if table.is_empty() {
            return false;
        }
        self.entries
            .get(table)
            .is_some_and(|meta| meta.matches(rev, row_count, col_names))
    }

    fn mark_loaded(&mut self, table: &str, rev: u64, row_count: usize, col_names: Vec<String>) {
        if table.is_empty() {
            return;
        }
        self.entries.insert(
            table.to_string(),
            LoadedTableMeta {
                rev,
                row_count,
                col_names,
            },
        );
    }

    fn get(&self, table: &str) -> Option<LoadedTableMeta> {
        self.entries.get(table).cloned()
    }

    fn column_index(&self, table: &str, col_name: &str) -> Option<usize> {
        self.entries
            .get(table)?
            .col_names
            .iter()
            .position(|name| name == col_name)
    }

    fn invalidate(&mut self, table: &str) {
        self.entries.remove(table);
    }

    fn invalidate_all(&mut self) {
        self.entries.clear();
    }
}

fn global_cache() -> &'static Mutex<TableCache> {
    static CACHE: OnceLock<Mutex<TableCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(TableCache::default()))
}

fn with_cache<R>(f: impl FnOnce(&TableCache) -> R) -> R {
    let guard = global_cache().lock().unwrap_or_else(|e| e.into_inner());
    f(&guard)
}

fn with_cache_mut<R>(f: impl FnOnce(&mut TableCache) -> R) -> R {
    let mut guard = global_cache().lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

/// Returns `true` when `table` is already loaded in DuckDB with the
/// exact revision, row count, and column schema.
pub fn is_table_fresh(table: &str, rev: u64, row_count: usize, col_names: &[String]) -> bool {
    with_cache(|c| c.is_fresh(table, rev, row_count, col_names))
}

/// Records that `table` now holds a grid matching `(rev, row_count,
/// col_names)`. Empty table names are ignored.
pub fn mark_table_loaded(table: &str, rev: u64, row_count: usize, col_names: Vec<String>) {
    with_cache_mut(|c| c.mark_loaded(table, rev, row_count, col_names));
}

/// Returns a snapshot of the cached metadata for `table`, if loaded.
pub fn get_table_meta(table: &str) -> Option<LoadedTableMeta> {
    with_cache(|c| c.get(table))
}

/// Resolves `col_name` to its 0-based positional column index (`c{i}`)
/// if `table` is tracked in the cache.
pub fn cached_column_index(table: &str, col_name: &str) -> Option<usize> {
    with_cache(|c| c.column_index(table, col_name))
}

/// Removes `table` from the cache so the next [`ensure_grid_loaded`]
/// call reloads it.
pub fn invalidate_table(table: &str) {
    with_cache_mut(|c| c.invalidate(table));
}

/// Removes all entries from the cache (e.g. after switching projects or
/// re-initializing the DuckDB engine).
pub fn invalidate_all_tables() {
    with_cache_mut(|c| c.invalidate_all());
}

/// Ensures `table` in DuckDB matches `grid` at revision `rev`.
///
/// - Returns `Ok(false)` on a cache hit (zero copy, zero Worker
///   round-trips).
/// - Otherwise calls [`super::load_grid_batched`], records the new
///   metadata, and returns `Ok(true)`.
///
/// Because [`super::load_grid_batched`] invalidates the table entry
/// before issuing DDL/INSERT batches, a failed reload leaves the table
/// uncached so the next call retries cleanly.
pub async fn ensure_grid_loaded(
    grid: &Grid,
    table: &str,
    rev: u64,
) -> Result<bool, PushdownError> {
    let row_count = grid.len();
    let col_names = grid.column_model().names();
    if is_table_fresh(table, rev, row_count, col_names) {
        return Ok(false);
    }
    super::load_grid_batched(grid, table).await?;
    mark_table_loaded(table, rev, row_count, col_names.to_vec());
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use refiners_core::{CellValue, ColumnModel, Row};

    fn sample_cols() -> Vec<String> {
        vec!["name".to_string(), "salary".to_string()]
    }

    fn sample_grid() -> Grid {
        let cm = ColumnModel::new(sample_cols()).unwrap();
        let rows = vec![Row::from_values(vec![
            CellValue::string("Alice"),
            CellValue::number(95000.0),
        ])];
        Grid::with_rows(cm, rows).unwrap()
    }

    // table cache tracks freshness across rev rows and schema
    #[test]
    fn table_cache_tracks_freshness_across_rev() {
        let mut cache = TableCache::default();
        let cols = sample_cols();

        assert!(!cache.is_fresh("t", 1, 10, &cols));
        cache.mark_loaded("t", 1, 10, cols.clone());

        // Exact match is fresh.
        assert!(cache.is_fresh("t", 1, 10, &cols));
        assert_eq!(
            cache.get("t"),
            Some(LoadedTableMeta {
                rev: 1,
                row_count: 10,
                col_names: cols.clone(),
            })
        );
        assert_eq!(cache.column_index("t", "name"), Some(0));
        assert_eq!(cache.column_index("t", "salary"), Some(1));
        assert_eq!(cache.column_index("t", "missing"), None);

        // Any change in rev, row_count, or col_names makes it stale.
        assert!(!cache.is_fresh("t", 2, 10, &cols));
        assert!(!cache.is_fresh("t", 1, 11, &cols));
        let renamed = vec!["name".to_string(), "pay".to_string()];
        assert!(!cache.is_fresh("t", 1, 10, &renamed));
        let extra = vec!["name".to_string(), "salary".to_string(), "dept".to_string()];
        assert!(!cache.is_fresh("t", 1, 10, &extra));

        // Different table name is independent.
        assert!(!cache.is_fresh("other", 1, 10, &cols));
    }

    #[test]
    fn table_cache_ignores_empty_table_name() {
        let mut cache = TableCache::default();
        let cols = sample_cols();
        cache.mark_loaded("", 1, 1, cols.clone());
        assert!(!cache.is_fresh("", 1, 1, &cols));
        assert_eq!(cache.get(""), None);
    }

    #[test]
    fn table_cache_invalidate_one_and_all() {
        let mut cache = TableCache::default();
        let cols = sample_cols();
        cache.mark_loaded("a", 1, 2, cols.clone());
        cache.mark_loaded("b", 1, 2, cols.clone());

        cache.invalidate("a");
        assert!(!cache.is_fresh("a", 1, 2, &cols));
        assert!(cache.is_fresh("b", 1, 2, &cols));

        cache.mark_loaded("c", 3, 4, cols.clone());
        cache.invalidate_all();
        assert!(!cache.is_fresh("b", 1, 2, &cols));
        assert!(!cache.is_fresh("c", 3, 4, &cols));
    }

    #[test]
    fn global_cache_functions_round_trip() {
        let table = "global_cache_round_trip_test";
        let cols = sample_cols();
        invalidate_table(table);
        assert!(!is_table_fresh(table, 7, 3, &cols));

        mark_table_loaded(table, 7, 3, cols.clone());
        assert!(is_table_fresh(table, 7, 3, &cols));
        assert!(!is_table_fresh(table, 8, 3, &cols));
        assert_eq!(cached_column_index(table, "salary"), Some(1));

        invalidate_table(table);
        assert!(!is_table_fresh(table, 7, 3, &cols));
    }

    #[cfg(not(target_arch = "wasm32"))]
    // ensure grid loaded hits cache and invalidates on miss
    #[test]
    fn ensure_grid_loaded_hits_cache() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let table = "ensure_grid_loaded_host_test";
        let grid = sample_grid();
        invalidate_table(table);

        // Cold miss calls load_grid_batched -> Unavailable on host.
        let mut cold = std::pin::pin!(ensure_grid_loaded(&grid, table, 1));
        match cold.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::DuckDb(super::super::DuckDbError::Unavailable))) => {}
            other => panic!("expected Unavailable on cold miss, got {other:?}"),
        }
        assert!(!is_table_fresh(table, 1, grid.len(), grid.column_model().names()));

        // Warm cache returns Ok(false) with zero copy even on host.
        mark_table_loaded(table, 1, grid.len(), grid.column_model().names().to_vec());
        let mut hit = std::pin::pin!(ensure_grid_loaded(&grid, table, 1));
        match hit.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Ok(false)) => {}
            other => panic!("expected Ok(false) cache hit, got {other:?}"),
        }

        // Bumping rev misses cache, calls load_grid_batched (invalidating
        // the stale entry), and surfaces Unavailable on host.
        let mut stale = std::pin::pin!(ensure_grid_loaded(&grid, table, 2));
        match stale.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(PushdownError::DuckDb(super::super::DuckDbError::Unavailable))) => {}
            other => panic!("expected Unavailable on stale rev reload, got {other:?}"),
        }
        assert!(!is_table_fresh(table, 1, grid.len(), grid.column_model().names()));
        invalidate_table(table);
    }
}
