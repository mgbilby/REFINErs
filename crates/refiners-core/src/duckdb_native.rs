//! Optional native DuckDB bridge (feature `duckdb-native`).
//!
//! Requires the `arrow-ipc` feature. **Native-only** — the `duckdb`
//! crate uses C++ FFI and does not compile to WASM. Targets the local
//! server deployment model (PWA + local server), where DuckDB runs
//! natively server-side.
//!
//! # Architecture
//!
//! ```text
//! Grid → RecordBatch (arrow_ipc) → DuckDB table (this module)
//!                                                ↓
//! Grid ← RecordBatch (arrow_ipc) ← SQL query result (this module)
//! ```
//!
//! # Use cases
//!
//! - **SQL queries over grids**: run analytical SQL against loaded
//!   data at native speed, return results as Grids
//! - **Large-scale aggregations**: GROUP BY, window functions, joins
//!   that would be impractical in the browser
//! - **DuckDB ecosystem**: access to DuckDB's full SQL dialect,
//!   extensions, and Parquet/JSON readers
//!
//! # Example
//!
//! ```rust,ignore
//! let mut db = DuckDbBridge::new()?;
//! db.load_grid(&grid, "my_data")?;
//! let result = db.query("SELECT dept, AVG(salary) FROM my_data GROUP BY dept")?;
//! ```

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use arrow::datatypes::DataType;
use arrow::record_batch::RecordBatch;
use duckdb::{AccessMode, Config, Connection};

use crate::arrow_ipc::{grid_to_record_batch, record_batch_to_grid};
use crate::error::RefineError;
use crate::grid::Grid;

pub const MAX_SQL_QUERY_BYTES: usize = 64 * 1024;
pub const MAX_SQL_RESULT_ROWS: usize = 100_000;
pub const MAX_SQL_RESULT_CELLS: usize = 1_000_000;
pub const MAX_SQL_RESULT_BYTES: usize = 64 * 1024 * 1024;
pub const DEFAULT_SQL_QUERY_TIMEOUT: Duration = Duration::from_secs(10);
const RESTRICTED_MAX_MEMORY: &str = "256MB";
const RESTRICTED_MAX_TEMP_DIR_SIZE: &str = "256MB";

pub fn validate_read_only_query(sql: &str) -> Result<(), RefineError> {
    if sql.len() > MAX_SQL_QUERY_BYTES {
        return Err(RefineError::ArrowIpc(format!(
            "SQL query exceeds the {MAX_SQL_QUERY_BYTES}-byte limit"
        )));
    }
    let statements = sqlparser::parser::Parser::parse_sql(
        &sqlparser::dialect::GenericDialect {},
        sql,
    )
    .map_err(|e| RefineError::ArrowIpc(format!("duckdb SQL parse: {e}")))?;
    if statements.len() != 1
        || !matches!(statements.first(), Some(sqlparser::ast::Statement::Query(_)))
    {
        return Err(RefineError::ArrowIpc(
            "only one read-only SELECT/WITH/VALUES query is allowed".to_string(),
        ));
    }
    Ok(())
}

/// A bridge between REFINErs Grids and a native DuckDB connection.
///
/// Wraps a [`duckdb::Connection`] and provides Grid-level operations:
/// load a grid as a table, run SQL queries, and get results back as
/// Grids. The Arrow RecordBatch interchange (via `arrow-ipc`) avoids
/// SQL text generation for data loading.
pub struct DuckDbBridge {
    conn: Connection,
}

fn restricted_config(read_only: bool) -> Result<Config, RefineError> {
    let mut config = Config::default()
        .enable_external_access(false)
        .and_then(|c| c.enable_autoload_extension(false))
        .and_then(|c| c.with("allow_unsigned_extensions", "false"))
        .and_then(|c| c.max_memory(RESTRICTED_MAX_MEMORY))
        .and_then(|c| c.with("max_temp_directory_size", RESTRICTED_MAX_TEMP_DIR_SIZE))
        .and_then(|c| c.with("lock_configuration", "true"))
        .map_err(|e| RefineError::ArrowIpc(format!("duckdb config: {e}")))?;
    if read_only {
        config = config
            .access_mode(AccessMode::ReadOnly)
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb config: {e}")))?;
    }
    Ok(config)
}

impl DuckDbBridge {
    /// Opens an in-memory DuckDB connection.
    pub fn new() -> Result<Self, RefineError> {
        let conn = Connection::open_in_memory()
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb open: {e}")))?;
        Ok(Self { conn })
    }

    /// Opens an in-memory DuckDB connection with external access,
    /// extension loading, and configuration changes disabled.
    pub fn new_restricted() -> Result<Self, RefineError> {
        let config = restricted_config(false)?;
        let conn = Connection::open_in_memory_with_flags(config)
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb open: {e}")))?;
        Ok(Self { conn })
    }

    /// Opens a DuckDB connection to a file path (persistent storage).
    pub fn open(path: &std::path::Path) -> Result<Self, RefineError> {
        let conn = Connection::open(path)
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb open: {e}")))?;
        Ok(Self { conn })
    }

    /// Opens a read-only DuckDB connection to a file path with external
    /// access, extension loading, and configuration changes disabled.
    pub fn open_read_only(path: &std::path::Path) -> Result<Self, RefineError> {
        let config = restricted_config(true)?;
        let conn = Connection::open_with_flags(path, config)
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb open: {e}")))?;
        Ok(Self { conn })
    }

    /// Loads a [`Grid`] into DuckDB as a table with the given name.
    ///
    /// The grid is converted to an Arrow RecordBatch, a table is created
    /// matching the batch schema, and the batch is appended via the
    /// duckdb crate's Arrow appender. If a table with the same name
    /// exists, it is replaced.
    ///
    /// Returns the number of rows loaded.
    pub fn load_grid(&mut self, grid: &Grid, table_name: &str) -> Result<usize, RefineError> {
        validate_table_name(table_name)?;

        let batch = grid_to_record_batch(grid)?;
        let row_count = batch.num_rows();

        // Drop existing table if present, then recreate matching the
        // RecordBatch schema and append the batch through the Arrow
        // appender (duckdb 1.x has no Connection::register_arrow; the
        // appender is the supported Arrow ingest path).
        let drop_sql = format!("DROP TABLE IF EXISTS \"{table_name}\"");
        self.conn
            .execute_batch(&drop_sql)
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb drop: {e}")))?;

        let create_sql = format!(
            "CREATE TABLE \"{table_name}\" ({})",
            batch
                .schema()
                .fields()
                .iter()
                .map(|f| format!("\"{}\" {}", f.name().replace('"', "\"\""), sql_type_for(f.data_type())))
                .collect::<Vec<_>>()
                .join(", ")
        );
        self.conn
            .execute_batch(&create_sql)
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb create: {e}")))?;

        let mut appender = self
            .conn
            .appender(table_name)
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb appender: {e}")))?;
        appender
            .append_record_batch(batch)
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb append: {e}")))?;

        Ok(row_count)
    }

    /// Runs a SQL query and returns the result as a [`Grid`].
    ///
    /// The query result is fetched as Arrow RecordBatches and
    /// converted back to a Grid via [`record_batch_to_grid`].
    /// Supports one read-only DuckDB query (SELECT, WITH, VALUES).
    /// Writes use the separate explicit [`DuckDbBridge::execute`] path.
    pub fn query(&self, sql: &str) -> Result<Grid, RefineError> {
        if sql.trim().is_empty() {
            return Err(RefineError::ArrowIpc("empty SQL query".to_string()));
        }
        validate_read_only_query(sql)?;

        let mut stmt = self
            .conn
            .prepare(sql)
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb prepare: {e}")))?;

        let batches: Vec<RecordBatch> = stmt
            .stream_arrow([])
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb query: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb fetch: {e}")))?;

        if batches.is_empty() {
            return Err(RefineError::ArrowIpc(
                "query returned no record batches".to_string(),
            ));
        }

        if batches.len() == 1 {
            return record_batch_to_grid(&batches[0]);
        }

        // Concatenate multiple batches.
        let first = record_batch_to_grid(&batches[0])?;
        let mut all_rows = first.rows().to_vec();
        let column_model = first.column_model().clone();

        for batch in &batches[1..] {
            let grid = record_batch_to_grid(batch)?;
            all_rows.extend(grid.rows().iter().cloned());
        }

        Grid::with_rows(column_model, all_rows)
    }

    /// Runs a SQL query with the default execution timeout and result
    /// size limits.
    pub fn query_restricted(&self, sql: &str) -> Result<Grid, RefineError> {
        self.query_with_limits(
            sql,
            DEFAULT_SQL_QUERY_TIMEOUT,
            MAX_SQL_RESULT_ROWS,
            MAX_SQL_RESULT_CELLS,
            MAX_SQL_RESULT_BYTES,
        )
    }

    /// Runs a SQL query and returns the result as a [`Grid`], enforcing an
    /// execution timeout and cumulative row/cell/byte caps while reading
    /// Arrow record batches.
    pub fn query_with_limits(
        &self,
        sql: &str,
        timeout: Duration,
        max_rows: usize,
        max_cells: usize,
        max_bytes: usize,
    ) -> Result<Grid, RefineError> {
        if sql.trim().is_empty() {
            return Err(RefineError::ArrowIpc("empty SQL query".to_string()));
        }
        validate_read_only_query(sql)?;

        let interrupt = self.conn.interrupt_handle();
        let state = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let watchdog_state = Arc::clone(&state);
        let watchdog = std::thread::spawn(move || {
            let (lock, cvar) = &*watchdog_state;
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !guard.0 {
                let (next_guard, wait_res) = cvar
                    .wait_timeout_while(guard, timeout, |st| !st.0)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard = next_guard;
                if wait_res.timed_out() && !guard.0 {
                    guard.1 = true;
                    interrupt.interrupt();
                }
            }
        });

        let query_result = (|| -> Result<Grid, RefineError> {
            let mut stmt = self
                .conn
                .prepare(sql)
                .map_err(|e| RefineError::ArrowIpc(format!("duckdb prepare: {e}")))?;

            let stream = stmt
                .stream_arrow([])
                .map_err(|e| RefineError::ArrowIpc(format!("duckdb query: {e}")))?;

            let mut batches: Vec<RecordBatch> = Vec::new();
            let mut total_rows: usize = 0;
            let mut total_cells: usize = 0;
            let mut total_bytes: usize = 0;

            for item in stream {
                let batch =
                    item.map_err(|e| RefineError::ArrowIpc(format!("duckdb fetch: {e}")))?;
                let rows = batch.num_rows();
                let cols = batch.num_columns();
                let cells = rows.checked_mul(cols).ok_or_else(|| {
                    RefineError::ArrowIpc(format!(
                        "query result exceeds the {max_cells}-cell limit"
                    ))
                })?;
                let bytes = batch.get_array_memory_size();

                total_rows = total_rows.checked_add(rows).ok_or_else(|| {
                    RefineError::ArrowIpc(format!(
                        "query result exceeds the {max_rows}-row limit"
                    ))
                })?;
                if total_rows > max_rows {
                    return Err(RefineError::ArrowIpc(format!(
                        "query result exceeds the {max_rows}-row limit"
                    )));
                }

                total_cells = total_cells.checked_add(cells).ok_or_else(|| {
                    RefineError::ArrowIpc(format!(
                        "query result exceeds the {max_cells}-cell limit"
                    ))
                })?;
                if total_cells > max_cells {
                    return Err(RefineError::ArrowIpc(format!(
                        "query result exceeds the {max_cells}-cell limit"
                    )));
                }

                total_bytes = total_bytes.checked_add(bytes).ok_or_else(|| {
                    RefineError::ArrowIpc(format!(
                        "query result exceeds the {max_bytes}-byte limit"
                    ))
                })?;
                if total_bytes > max_bytes {
                    return Err(RefineError::ArrowIpc(format!(
                        "query result exceeds the {max_bytes}-byte limit"
                    )));
                }

                batches.push(batch);
            }

            if batches.is_empty() {
                return Err(RefineError::ArrowIpc(
                    "query returned no record batches".to_string(),
                ));
            }

            if batches.len() == 1 {
                return record_batch_to_grid(&batches[0]);
            }

            let first = record_batch_to_grid(&batches[0])?;
            let mut all_rows = first.rows().to_vec();
            let column_model = first.column_model().clone();

            for batch in &batches[1..] {
                let grid = record_batch_to_grid(batch)?;
                all_rows.extend(grid.rows().iter().cloned());
            }

            Grid::with_rows(column_model, all_rows)
        })();

        let timed_out = {
            let (lock, cvar) = &*state;
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.0 = true;
            let was_timed_out = guard.1;
            cvar.notify_all();
            was_timed_out
        };
        let _ = watchdog.join();

        if timed_out {
            return Err(RefineError::ArrowIpc(format!(
                "SQL query timed out after {}s",
                timeout.as_secs_f64()
            )));
        }

        query_result
    }

    /// Executes a SQL statement that doesn't return rows (CREATE,
    /// INSERT, DROP, etc.).
    pub fn execute(&self, sql: &str) -> Result<(), RefineError> {
        self.conn
            .execute_batch(sql)
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb execute: {e}")))
    }

    /// Lists all tables and views in the database.
    pub fn list_tables(&self) -> Result<Vec<String>, RefineError> {
        let grid = self.query(
            "SELECT table_name FROM information_schema.tables \
             WHERE table_schema = 'main' ORDER BY table_name",
        )?;
        Ok(grid
            .rows()
            .iter()
            .filter_map(|row| row.get(0))
            .map(|cell| cell.value().to_string())
            .collect())
    }

    /// Returns the underlying DuckDB connection for advanced use.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }
}

/// Maps an Arrow data type to a DuckDB column type for CREATE TABLE.
/// Mirrors the type inference in `arrow_ipc::grid_to_record_batch`
/// (Float64 / Boolean / Utf8); anything else falls back to VARCHAR.
fn sql_type_for(data_type: &DataType) -> &'static str {
    match data_type {
        DataType::Float64 => "DOUBLE",
        DataType::Boolean => "BOOLEAN",
        _ => "VARCHAR",
    }
}

/// Validates a table name for safe use in SQL identifiers.
///
/// Allows only alphanumeric characters and underscores. Schema-qualified
/// names and identifier-breaking input are rejected.
fn validate_table_name(name: &str) -> Result<(), RefineError> {
    if name.is_empty() {
        return Err(RefineError::ArrowIpc("empty table name".to_string()));
    }
    if name.len() > 128 {
        return Err(RefineError::ArrowIpc(format!(
            "table name too long: {} chars (max 128)",
            name.len()
        )));
    }
    for c in name.chars() {
        if !c.is_alphanumeric() && c != '_' {
            return Err(RefineError::ArrowIpc(format!(
                "invalid character '{c}' in table name '{name}' (only alphanumeric and underscore allowed; schema-qualified names are not permitted)"
            )));
        }
    }
    Ok(())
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
            "dept".to_string(),
            "salary".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("Alice"),
                CellValue::string("Engineering"),
                CellValue::number(95000.0),
            ]),
            Row::from_values(vec![
                CellValue::string("Bob"),
                CellValue::string("Sales"),
                CellValue::number(65000.0),
            ]),
            Row::from_values(vec![
                CellValue::string("Carol"),
                CellValue::string("Engineering"),
                CellValue::number(88000.0),
            ]),
            Row::from_values(vec![
                CellValue::string("Dave"),
                CellValue::string("Sales"),
                CellValue::number(72000.0),
            ]),
        ];
        Grid::with_rows(columns, rows).unwrap()
    }

    #[test]
    fn load_and_query_round_trip() {
        let mut db = DuckDbBridge::new().unwrap();
        let grid = sample_grid();

        let n = db.load_grid(&grid, "employees").unwrap();
        assert_eq!(n, 4);

        let result = db.query("SELECT * FROM employees ORDER BY name").unwrap();
        assert_eq!(result.len(), 4);
        assert_eq!(
            result.column_model().names(),
            &["name", "dept", "salary"]
        );
    }

    #[test]
    fn aggregation_query() {
        let mut db = DuckDbBridge::new().unwrap();
        let grid = sample_grid();
        db.load_grid(&grid, "employees").unwrap();

        let result = db
            .query(
                "SELECT dept, COUNT(*) AS cnt, AVG(salary) AS avg_sal \
                 FROM employees GROUP BY dept ORDER BY dept",
            )
            .unwrap();

        assert_eq!(result.len(), 2); // Engineering and Sales
        let names: Vec<String> = result
            .rows()
            .iter()
            .filter_map(|r| r.get(0))
            .map(|c| c.value().to_string())
            .collect();
        assert!(names.contains(&"Engineering".to_string()));
        assert!(names.contains(&"Sales".to_string()));
    }

    #[test]
    fn filter_query() {
        let mut db = DuckDbBridge::new().unwrap();
        let grid = sample_grid();
        db.load_grid(&grid, "employees").unwrap();

        let result = db
            .query("SELECT name FROM employees WHERE salary > 80000 ORDER BY name")
            .unwrap();

        assert_eq!(result.len(), 2); // Alice and Carol
    }

    #[test]
    fn list_tables_works() {
        let mut db = DuckDbBridge::new().unwrap();
        let grid = sample_grid();
        db.load_grid(&grid, "my_table").unwrap();

        let tables = db.list_tables().unwrap();
        assert!(tables.contains(&"my_table".to_string()));
    }

    #[test]
    fn invalid_table_name_rejected() {
        let mut db = DuckDbBridge::new().unwrap();
        let grid = sample_grid();

        assert!(db.load_grid(&grid, "").is_err());
        assert!(db.load_grid(&grid, "foo; DROP TABLE bar").is_err());
        assert!(db.load_grid(&grid, "foo'OR'1'='1").is_err());
        assert!(db.load_grid(&grid, "main.secret_table").is_err());
        assert!(db.load_grid(&grid, "pg_catalog.pg_tables").is_err());
        assert!(db.load_grid(&grid, "schema.table").is_err());
    }

    #[test]
    fn query_path_rejects_writes_and_multiple_statements() {
        let db = DuckDbBridge::new().unwrap();
        assert!(db.query("CREATE TABLE t (id INTEGER)").is_err());
        assert!(db.query("SELECT 1; DROP TABLE t").is_err());
        assert!(db.query("WITH x AS (SELECT 1 AS id) SELECT * FROM x").is_ok());
        assert!(db.query("VALUES (1), (2)").is_ok());
        assert!(validate_read_only_query(&" ".repeat(MAX_SQL_QUERY_BYTES + 1)).is_err());
    }

    #[test]
    fn empty_query_rejected() {
        let db = DuckDbBridge::new().unwrap();
        assert!(db.query("").is_err());
        assert!(db.query("   ").is_err());
    }

    #[test]
    fn replace_existing_table() {
        let mut db = DuckDbBridge::new().unwrap();
        let grid = sample_grid();

        db.load_grid(&grid, "t").unwrap();
        // Load again — should replace, not error.
        let n = db.load_grid(&grid, "t").unwrap();
        assert_eq!(n, 4);

        let result = db.query("SELECT COUNT(*) AS c FROM t").unwrap();
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn execute_non_query() {
        let db = DuckDbBridge::new().unwrap();
        db.execute("CREATE TABLE test (id INTEGER, name VARCHAR)").unwrap();
        db.execute("INSERT INTO test VALUES (1, 'a'), (2, 'b')").unwrap();

        let result = db.query("SELECT * FROM test ORDER BY id").unwrap();
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn restricted_bridge_blocks_external_access_and_config_changes() {
        let mut db = DuckDbBridge::new_restricted().unwrap();
        let grid = sample_grid();
        db.load_grid(&grid, "employees").unwrap();

        let ok = db
            .query_restricted("SELECT name FROM employees ORDER BY name")
            .unwrap();
        assert_eq!(ok.len(), 4);

        assert!(db
            .query_restricted("SELECT * FROM read_csv_auto('/etc/hostname')")
            .is_err());
        assert!(db
            .query_restricted("SELECT * FROM glob('/etc/*')")
            .is_err());
        assert!(db.execute("SET enable_external_access = true").is_err());
        assert!(db.execute("SET allow_unsigned_extensions = true").is_err());
        assert!(db.execute("SET max_temp_directory_size = '100GB'").is_err());
        assert!(db.execute("RESET enable_external_access").is_err());
        assert!(db
            .query_restricted("CREATE TABLE nope (id INTEGER)")
            .is_err());
    }

    #[test]
    fn query_with_limits_enforces_row_cell_and_byte_caps() {
        let mut db = DuckDbBridge::new_restricted().unwrap();
        db.load_grid(&sample_grid(), "employees").unwrap();

        let row_err = db
            .query_with_limits(
                "SELECT * FROM employees",
                DEFAULT_SQL_QUERY_TIMEOUT,
                2,
                MAX_SQL_RESULT_CELLS,
                MAX_SQL_RESULT_BYTES,
            )
            .unwrap_err();
        assert!(row_err.to_string().contains("row limit"));

        let cell_err = db
            .query_with_limits(
                "SELECT * FROM employees",
                DEFAULT_SQL_QUERY_TIMEOUT,
                MAX_SQL_RESULT_ROWS,
                6,
                MAX_SQL_RESULT_BYTES,
            )
            .unwrap_err();
        assert!(cell_err.to_string().contains("cell limit"));

        let byte_err = db
            .query_with_limits(
                "SELECT * FROM employees",
                DEFAULT_SQL_QUERY_TIMEOUT,
                MAX_SQL_RESULT_ROWS,
                MAX_SQL_RESULT_CELLS,
                1,
            )
            .unwrap_err();
        assert!(byte_err.to_string().contains("byte limit"));
    }

    #[test]
    fn query_with_limits_interrupts_long_running_query() {
        let db = DuckDbBridge::new_restricted().unwrap();
        let err = db
            .query_with_limits(
                "SELECT COUNT(*) FROM range(50000000) a, range(50000000) b",
                Duration::from_millis(50),
                MAX_SQL_RESULT_ROWS,
                MAX_SQL_RESULT_CELLS,
                MAX_SQL_RESULT_BYTES,
            )
            .unwrap_err();
        assert!(err.to_string().contains("timed out"), "unexpected error: {err}");
    }

    #[test]
    fn open_read_only_allows_select_and_rejects_writes_and_external_access() {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).unwrap();
        let suffix: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let path = std::env::temp_dir().join(format!(
            "refiners-ro-test-{}-{suffix}.duckdb",
            std::process::id()
        ));

        {
            let mut rw = DuckDbBridge::open(&path).unwrap();
            rw.load_grid(&sample_grid(), "employees").unwrap();
        }

        let ro = DuckDbBridge::open_read_only(&path).unwrap();
        let rows = ro
            .query_restricted("SELECT name FROM employees ORDER BY name")
            .unwrap();
        assert_eq!(rows.len(), 4);
        assert!(ro.execute("CREATE TABLE nope (id INTEGER)").is_err());
        assert!(ro.execute("DELETE FROM employees").is_err());
        assert!(ro.execute("SET enable_external_access = true").is_err());
        assert!(ro
            .query_restricted("SELECT * FROM read_csv_auto('/etc/hostname')")
            .is_err());
        drop(ro);

        let _ = std::fs::remove_file(&path);
        let mut wal = path.as_os_str().to_os_string();
        wal.push(".wal");
        let _ = std::fs::remove_file(wal);
    }
}
