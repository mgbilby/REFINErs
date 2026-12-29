//! Unified database connector hub across DuckDB, SQLite, PostgreSQL, and
//! MySQL/MariaDB.
//!
//! DuckDB 2.0.1 is enabled by default under `duckdb-native`. SQLite,
//! PostgreSQL, and MySQL/MariaDB are strictly opt-in behind Cargo feature
//! flags (`sqlite-conn`, `postgres-conn`, `mysql-conn`) so default builds
//! stay lean. Remote DSNs default to loopback-only unless the caller
//! explicitly passes `allow_remote = true`.

#[cfg(any(feature = "duckdb-native", feature = "sqlite-conn"))]
use std::fmt::Write as _;
use std::path::Path;

#[cfg(any(
    feature = "duckdb-native",
    feature = "sqlite-conn",
    feature = "postgres-conn",
    feature = "mysql-conn"
))]
use refiners_core::{CellValue, ColumnModel, Grid};
#[cfg(any(
    feature = "sqlite-conn",
    feature = "postgres-conn",
    feature = "mysql-conn"
))]
use refiners_core::Row;
use serde::{Deserialize, Serialize};
use url::{Host, Url};

#[cfg(feature = "duckdb-native")]
use refiners_core::duckdb_native::DuckDbBridge;

/// Maximum allowed SQL identifier length (matches `duckdb_native`).
pub const MAX_DB_IDENT_LEN: usize = 128;

/// Upper bound on rows read or exported in a single hub call.
pub const MAX_DB_LIMIT: usize = 100_000;

#[cfg(feature = "duckdb-native")]
const SQL_BATCH_SIZE: usize = 250;
#[cfg(feature = "duckdb-native")]
const ERR_EMPTY_BATCH: &str = "query returned no record batches";

/// Supported relational database kinds.
///
/// `MariaDb` parses to [`DbKind::MySql`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbKind {
    DuckDb,
    Sqlite,
    Postgres,
    MySql,
}

impl DbKind {
    /// Parses a database kind name (case-insensitive, trimmed).
    pub fn parse(raw: &str) -> Result<Self, String> {
        let norm = raw.trim().to_ascii_lowercase();
        match norm.as_str() {
            "duckdb" => Ok(Self::DuckDb),
            "sqlite" | "sqlite3" => Ok(Self::Sqlite),
            "postgres" | "postgresql" | "pg" => Ok(Self::Postgres),
            "mysql" | "mariadb" => Ok(Self::MySql),
            _ => Err(format!("unsupported database kind: {raw}")),
        }
    }

    /// Canonical lowercase identifier for this database kind.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DuckDb => "duckdb",
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::MySql => "mysql",
        }
    }

    /// Returns true for embedded file-backed databases.
    pub fn is_local_file(self) -> bool {
        matches!(self, Self::DuckDb | Self::Sqlite)
    }
}

impl std::str::FromStr for DbKind {
    type Err = String;

    fn from_str(txt: &str) -> Result<Self, Self::Err> {
        Self::parse(txt)
    }
}

impl std::fmt::Display for DbKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Foreign-key reference metadata for a single column.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbForeignKey {
    pub col: String,
    pub ref_table: String,
    pub ref_col: String,
}

/// Introspected primary-key and foreign-key constraints for a table.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbTableKeys {
    pub table: String,
    pub primary_keys: Vec<String>,
    pub foreign_keys: Vec<DbForeignKey>,
}

/// Reports compile-time availability of each database backend.
pub fn enabled_db_backends() -> Vec<(&'static str, bool)> {
    vec![
        ("duckdb", cfg!(feature = "duckdb-native")),
        ("sqlite", cfg!(feature = "sqlite-conn")),
        ("postgres", cfg!(feature = "postgres-conn")),
        ("mysql", cfg!(feature = "mysql-conn")),
    ]
}

/// Validates a SQL identifier (table or column name) for safe quoting.
///
/// Rejects empty strings, NUL bytes, lengths over [`MAX_DB_IDENT_LEN`], and
/// any character that is not alphanumeric or `_`.
pub fn vld_db_ident(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("empty database identifier".to_string());
    }
    if name.as_bytes().contains(&0) {
        return Err("database identifier contains a NUL byte".to_string());
    }
    if name.len() > MAX_DB_IDENT_LEN {
        return Err(format!(
            "database identifier too long: {} bytes (max {MAX_DB_IDENT_LEN})",
            name.len()
        ));
    }
    for ch in name.chars() {
        if !ch.is_alphanumeric() && ch != '_' {
            return Err(format!(
                "invalid character '{ch}' in database identifier '{name}'"
            ));
        }
    }
    Ok(())
}

/// Validates a local database file path (DuckDB / SQLite).
///
/// Rejects non-UTF-8, empty/whitespace-only, NUL-containing, URI (`://`),
/// and parent-traversal (`..`) paths.
pub fn vld_table_path(path: &Path) -> Result<&str, String> {
    let txt = path
        .to_str()
        .ok_or_else(|| "database path is not valid UTF-8".to_string())?;
    if txt.trim().is_empty() {
        return Err("empty database path".to_string());
    }
    if txt.as_bytes().contains(&0) {
        return Err("database path contains a NUL byte".to_string());
    }
    if txt.contains("://") {
        return Err("database path must be a local file path, not a URI".to_string());
    }
    if path
        .components()
        .any(|comp| matches!(comp, std::path::Component::ParentDir))
    {
        return Err("database path must not contain '..'".to_string());
    }
    Ok(txt)
}

/// Validates a database DSN or file path against loopback policy.
///
/// Local file databases delegate to [`vld_table_path`]. Network databases
/// (`postgres`, `mysql`/`mariadb`) require a valid URI whose scheme matches
/// `kind` and whose host is loopback (`localhost`, `127.0.0.0/8`, `[::1]`)
/// unless `allow_remote` is explicitly `true`. Query parameters that can
/// override the host (`host`, `hostaddr`, `socket`) are also checked.
pub fn vld_remote_dsn(kind: DbKind, dsn: &str, allow_remote: bool) -> Result<(), String> {
    if dsn.trim().is_empty() {
        return Err("empty database DSN".to_string());
    }
    if dsn.as_bytes().contains(&0) {
        return Err("database DSN contains a NUL byte".to_string());
    }
    if kind.is_local_file() {
        return vld_table_path(Path::new(dsn)).map(|_| ());
    }

    let parsed = Url::parse(dsn).map_err(|err| format!("invalid {kind} DSN URL: {err}"))?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    let scheme_ok = match kind {
        DbKind::Postgres => matches!(scheme.as_str(), "postgres" | "postgresql"),
        DbKind::MySql => matches!(scheme.as_str(), "mysql" | "mariadb"),
        DbKind::DuckDb | DbKind::Sqlite => true,
    };
    if !scheme_ok {
        return Err(format!("DSN scheme '{scheme}' does not match {kind}"));
    }

    let host = parsed
        .host()
        .ok_or_else(|| format!("{kind} DSN is missing a host"))?;
    if !allow_remote && !is_loopback_host(&host) {
        return Err(err_remote_blocked(kind, &host.to_string()));
    }

    if !allow_remote {
        for (key, val) in parsed.query_pairs() {
            if key.eq_ignore_ascii_case("host") || key.eq_ignore_ascii_case("hostaddr") {
                for part in val.split(',') {
                    let trimmed = part.trim();
                    if !is_loopback_str(trimmed) {
                        return Err(err_remote_blocked(kind, trimmed));
                    }
                }
            } else if key.eq_ignore_ascii_case("socket") {
                return Err(format!(
                    "DSN socket override blocked for {kind} when allow_remote=false"
                ));
            }
        }
    }
    Ok(())
}

fn err_remote_blocked(kind: DbKind, host: &str) -> String {
    format!("remote host '{host}' blocked for {kind}; loopback required unless allow_remote=true")
}

fn is_loopback_host(host: &Host<&str>) -> bool {
    match host {
        // Non-special schemes (postgres, mysql, etc.) yield IPv4/IPv6 text as Host::Domain.
        Host::Domain(dom) => is_loopback_str(dom),
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
    }
}

fn is_loopback_str(raw: &str) -> bool {
    if raw.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let unbracketed = raw
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw);
    unbracketed
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

#[cfg(any(
    feature = "duckdb-native",
    feature = "sqlite-conn",
    feature = "postgres-conn",
    feature = "mysql-conn"
))]
fn clamp_limit(limit: usize) -> usize {
    limit.min(MAX_DB_LIMIT)
}

#[cfg(any(
    feature = "duckdb-native",
    feature = "sqlite-conn",
    feature = "postgres-conn",
    feature = "mysql-conn"
))]
fn quote_ident(kind: DbKind, name: &str) -> String {
    match kind {
        DbKind::MySql => {
            let mut out = String::with_capacity(name.len() + 2);
            out.push('`');
            for ch in name.chars() {
                if ch == '`' {
                    out.push('`');
                }
                out.push(ch);
            }
            out.push('`');
            out
        }
        DbKind::DuckDb | DbKind::Sqlite | DbKind::Postgres => {
            let mut out = String::with_capacity(name.len() + 2);
            out.push('"');
            for ch in name.chars() {
                if ch == '"' {
                    out.push('"');
                }
                out.push(ch);
            }
            out.push('"');
            out
        }
    }
}

#[cfg(feature = "duckdb-native")]
fn push_sql_val(out: &mut String, val: &CellValue, kind: DbKind) {
    match val {
        CellValue::Null | CellValue::Error(_) => out.push_str("NULL"),
        CellValue::Boolean(flag) => match kind {
            DbKind::DuckDb | DbKind::Postgres => out.push_str(if *flag { "TRUE" } else { "FALSE" }),
            DbKind::Sqlite | DbKind::MySql => out.push(if *flag { '1' } else { '0' }),
        },
        CellValue::Number(num) => {
            if !num.is_finite() {
                out.push_str("NULL");
            } else if num.fract() == 0.0
                && *num >= i64::MIN as f64
                && *num < 9_223_372_036_854_775_808.0
            {
                let iv = *num as i64;
                let _ = write!(out, "{iv}");
            } else {
                let _ = write!(out, "{num}");
            }
        }
        CellValue::String(txt) | CellValue::Date(txt) => {
            out.push('\'');
            for ch in txt.chars() {
                match ch {
                    '\'' => out.push_str("''"),
                    '\\' if kind == DbKind::MySql => out.push_str("\\\\"),
                    '\0' => {}
                    _ => out.push(ch),
                }
            }
            out.push('\'');
        }
    }
}

#[cfg(any(
    feature = "duckdb-native",
    feature = "sqlite-conn",
    feature = "postgres-conn",
    feature = "mysql-conn"
))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InferredColKind {
    Bool,
    Int,
    Float,
    Date,
    Text,
}

#[cfg(any(
    feature = "duckdb-native",
    feature = "sqlite-conn",
    feature = "postgres-conn",
    feature = "mysql-conn"
))]
fn infer_col_kinds(grid: &Grid) -> Vec<InferredColKind> {
    let col_cnt = grid.column_model().len();
    let mut kinds = Vec::with_capacity(col_cnt);
    for col_idx in 0..col_cnt {
        let mut seen = false;
        let mut has_bool = false;
        let mut has_int = false;
        let mut has_float = false;
        let mut has_date = false;
        let mut has_text = false;
        for row in grid.rows() {
            match row.cells().get(col_idx).map(|c| c.value()) {
                Some(CellValue::Null) | Some(CellValue::Error(_)) | None => {}
                Some(CellValue::Boolean(_)) => {
                    seen = true;
                    has_bool = true;
                }
                Some(CellValue::Number(num)) => {
                    if num.is_finite() {
                        seen = true;
                        if num.fract() == 0.0
                            && *num >= i64::MIN as f64
                            && *num < 9_223_372_036_854_775_808.0
                        {
                            has_int = true;
                        } else {
                            has_float = true;
                        }
                    }
                }
                Some(CellValue::Date(_)) => {
                    seen = true;
                    has_date = true;
                }
                Some(CellValue::String(_)) => {
                    seen = true;
                    has_text = true;
                }
            }
        }
        let kind = if !seen || has_text {
            InferredColKind::Text
        } else if has_bool && !has_int && !has_float && !has_date {
            InferredColKind::Bool
        } else if (has_int || has_float) && !has_bool && !has_date {
            if has_float {
                InferredColKind::Float
            } else {
                InferredColKind::Int
            }
        } else if has_date && !has_bool && !has_int && !has_float {
            InferredColKind::Date
        } else {
            InferredColKind::Text
        };
        kinds.push(kind);
    }
    kinds
}

#[cfg(any(
    feature = "duckdb-native",
    feature = "sqlite-conn",
    feature = "postgres-conn",
    feature = "mysql-conn"
))]
fn col_type_sql(db: DbKind, col_kind: InferredColKind) -> &'static str {
    match (db, col_kind) {
        (DbKind::DuckDb, InferredColKind::Bool) => "BOOLEAN",
        (DbKind::DuckDb, InferredColKind::Int) => "BIGINT",
        (DbKind::DuckDb, InferredColKind::Float) => "DOUBLE",
        (DbKind::DuckDb, InferredColKind::Date) => "TIMESTAMP",
        (DbKind::DuckDb, InferredColKind::Text) => "VARCHAR",

        (DbKind::Sqlite, InferredColKind::Bool) => "INTEGER",
        (DbKind::Sqlite, InferredColKind::Int) => "INTEGER",
        (DbKind::Sqlite, InferredColKind::Float) => "REAL",
        (DbKind::Sqlite, InferredColKind::Date) => "TEXT",
        (DbKind::Sqlite, InferredColKind::Text) => "TEXT",

        (DbKind::Postgres, InferredColKind::Bool) => "BOOLEAN",
        (DbKind::Postgres, InferredColKind::Int) => "BIGINT",
        (DbKind::Postgres, InferredColKind::Float) => "DOUBLE PRECISION",
        (DbKind::Postgres, InferredColKind::Date) => "TIMESTAMP",
        (DbKind::Postgres, InferredColKind::Text) => "TEXT",

        (DbKind::MySql, InferredColKind::Bool) => "TINYINT(1)",
        (DbKind::MySql, InferredColKind::Int) => "BIGINT",
        (DbKind::MySql, InferredColKind::Float) => "DOUBLE",
        (DbKind::MySql, InferredColKind::Date) => "DATETIME",
        (DbKind::MySql, InferredColKind::Text) => "TEXT",
    }
}

/// Converts a [`Grid`] and optional key metadata into portable
/// `CREATE TABLE` + batched `INSERT INTO` SQL for the target dialect.
#[cfg(feature = "duckdb-native")]
fn grid_to_sql(
    grid: &Grid,
    table: &str,
    keys: Option<&DbTableKeys>,
    target: DbKind,
) -> Result<String, String> {
    vld_db_ident(table)?;
    let col_names = grid.column_model().names();
    let col_kinds = infer_col_kinds(grid);
    let q_tbl = quote_ident(target, table);
    let q_cols: Vec<String> = col_names.iter().map(|n| quote_ident(target, n)).collect();

    let mut out = String::new();
    let _ = writeln!(out, "CREATE TABLE {q_tbl} (");

    let mut defs: Vec<String> = Vec::with_capacity(col_names.len() + 4);
    for (idx, q_col) in q_cols.iter().enumerate() {
        defs.push(format!("  {q_col} {}", col_type_sql(target, col_kinds[idx])));
    }

    if let Some(meta) = keys {
        if !meta.primary_keys.is_empty() {
            let mut pk_parts = Vec::with_capacity(meta.primary_keys.len());
            for pk in &meta.primary_keys {
                vld_db_ident(pk)?;
                pk_parts.push(quote_ident(target, pk));
            }
            defs.push(format!("  PRIMARY KEY ({})", pk_parts.join(", ")));
        }
        for fk in &meta.foreign_keys {
            vld_db_ident(&fk.col)?;
            vld_db_ident(&fk.ref_table)?;
            vld_db_ident(&fk.ref_col)?;
            defs.push(format!(
                "  FOREIGN KEY ({}) REFERENCES {} ({})",
                quote_ident(target, &fk.col),
                quote_ident(target, &fk.ref_table),
                quote_ident(target, &fk.ref_col)
            ));
        }
    }

    out.push_str(&defs.join(",\n"));
    out.push_str("\n);\n");

    let col_list = q_cols.join(", ");
    for chunk in grid.rows().chunks(SQL_BATCH_SIZE) {
        let _ = writeln!(out, "INSERT INTO {q_tbl} ({col_list}) VALUES");
        for (row_idx, row) in chunk.iter().enumerate() {
            out.push_str("  (");
            for col_idx in 0..col_names.len() {
                if col_idx > 0 {
                    out.push_str(", ");
                }
                let val = row
                    .cells()
                    .get(col_idx)
                    .map(|c| c.value())
                    .unwrap_or(&CellValue::Null);
                push_sql_val(&mut out, val, target);
            }
            if row_idx + 1 < chunk.len() {
                out.push_str("),\n");
            } else {
                out.push_str(");\n");
            }
        }
    }

    Ok(out)
}

#[cfg(any(feature = "duckdb-native", feature = "postgres-conn"))]
fn cell_to_text(val: &CellValue) -> Option<String> {
    match val {
        CellValue::Null | CellValue::Error(_) => None,
        CellValue::String(txt) | CellValue::Date(txt) => Some(txt.clone()),
        CellValue::Number(num) => {
            if num.is_finite() {
                Some(num.to_string())
            } else {
                None
            }
        }
        CellValue::Boolean(flag) => Some(flag.to_string()),
    }
}

#[cfg(feature = "duckdb-native")]
fn duckdb_query_opt(
    bridge: &DuckDbBridge,
    sql: &str,
    params: &[&str],
) -> Result<Option<Grid>, String> {
    match bridge.query_restricted_with_params(sql, params) {
        Ok(grid) => Ok(Some(grid)),
        Err(err) => {
            let msg = err.to_string();
            if msg.contains(ERR_EMPTY_BATCH) {
                Ok(None)
            } else {
                Err(msg)
            }
        }
    }
}

#[cfg(feature = "duckdb-native")]
fn duckdb_grid_col_strings(grid: &Grid, col_idx: usize) -> Vec<String> {
    let mut vals = Vec::with_capacity(grid.rows().len());
    for row in grid.rows() {
        if let Some(txt) = row
            .cells()
            .get(col_idx)
            .and_then(|c| cell_to_text(c.value()))
        {
            vals.push(txt);
        }
    }
    vals
}

/// Lists base tables in the `main` schema of a DuckDB file (read-only).
#[cfg(feature = "duckdb-native")]
pub fn duckdb_list_tables(path: &Path) -> Result<Vec<String>, String> {
    vld_table_path(path)?;
    let bridge = DuckDbBridge::open_read_only(path).map_err(|err| err.to_string())?;
    let sql = "SELECT table_name FROM information_schema.tables \
               WHERE table_schema = 'main' AND table_type = 'BASE TABLE' \
               ORDER BY table_name";
    let Some(grid) = duckdb_query_opt(&bridge, sql, &[])? else {
        return Ok(Vec::new());
    };
    Ok(duckdb_grid_col_strings(&grid, 0))
}

/// Reads up to `limit` rows from a DuckDB table into a [`Grid`] (read-only).
#[cfg(feature = "duckdb-native")]
pub fn duckdb_read_table(path: &Path, table: &str, limit: usize) -> Result<Grid, String> {
    vld_table_path(path)?;
    vld_db_ident(table)?;
    let lim = clamp_limit(limit);
    let bridge = DuckDbBridge::open_read_only(path).map_err(|err| err.to_string())?;
    let q_tbl = quote_ident(DbKind::DuckDb, table);
    let sql = format!("SELECT * FROM {q_tbl} LIMIT {lim}");
    if let Some(grid) = duckdb_query_opt(&bridge, &sql, &[])? {
        return Ok(grid);
    }
    // Preserve column headers for empty tables.
    let col_sql = "SELECT column_name FROM information_schema.columns \
                   WHERE table_schema = 'main' AND table_name = ? \
                   ORDER BY ordinal_position";
    let Some(col_grid) = duckdb_query_opt(&bridge, col_sql, &[table])? else {
        return Err(format!("table not found: {table}"));
    };
    let names = duckdb_grid_col_strings(&col_grid, 0);
    if names.is_empty() {
        return Err(format!("table not found: {table}"));
    }
    let model = ColumnModel::new(names).map_err(|err| err.to_string())?;
    Ok(Grid::new(model))
}

/// Writes a [`Grid`] into a DuckDB file table via Arrow appender.
#[cfg(feature = "duckdb-native")]
pub fn duckdb_write_table(path: &Path, table: &str, grid: &Grid) -> Result<usize, String> {
    vld_table_path(path)?;
    vld_db_ident(table)?;
    let mut bridge = DuckDbBridge::open(path).map_err(|err| err.to_string())?;
    bridge.load_grid(grid, table).map_err(|err| err.to_string())
}

/// Introspects primary-key and foreign-key constraints for a DuckDB table
/// via `information_schema.table_constraints` and `key_column_usage`.
#[cfg(feature = "duckdb-native")]
pub fn duckdb_introspect_keys(path: &Path, table: &str) -> Result<DbTableKeys, String> {
    vld_table_path(path)?;
    vld_db_ident(table)?;
    let bridge = DuckDbBridge::open_read_only(path).map_err(|err| err.to_string())?;

    let pk_sql = "SELECT kcu.column_name \
                  FROM information_schema.table_constraints tc \
                  JOIN information_schema.key_column_usage kcu \
                    ON tc.constraint_name = kcu.constraint_name \
                   AND tc.table_schema = kcu.table_schema \
                   AND tc.table_name = kcu.table_name \
                  WHERE tc.table_schema = 'main' \
                    AND tc.table_name = ? \
                    AND tc.constraint_type = 'PRIMARY KEY' \
                  ORDER BY kcu.ordinal_position";
    let primary_keys = match duckdb_query_opt(&bridge, pk_sql, &[table])? {
        Some(grid) => duckdb_grid_col_strings(&grid, 0),
        None => Vec::new(),
    };

    let fk_sql = "SELECT kcu.column_name AS fk_col, \
                         kcu_ref.table_name AS ref_table, \
                         kcu_ref.column_name AS ref_col \
                  FROM information_schema.table_constraints tc \
                  JOIN information_schema.key_column_usage kcu \
                    ON tc.constraint_name = kcu.constraint_name \
                   AND tc.table_schema = kcu.table_schema \
                   AND tc.table_name = kcu.table_name \
                  JOIN information_schema.referential_constraints rc \
                    ON tc.constraint_name = rc.constraint_name \
                   AND tc.table_schema = rc.constraint_schema \
                  JOIN information_schema.key_column_usage kcu_ref \
                    ON rc.unique_constraint_name = kcu_ref.constraint_name \
                   AND rc.unique_constraint_schema = kcu_ref.table_schema \
                   AND kcu.position_in_unique_constraint = kcu_ref.ordinal_position \
                  WHERE tc.table_schema = 'main' \
                    AND tc.table_name = ? \
                    AND tc.constraint_type = 'FOREIGN KEY' \
                  ORDER BY kcu.ordinal_position";
    let mut foreign_keys = Vec::new();
    if let Some(grid) = duckdb_query_opt(&bridge, fk_sql, &[table])? {
        for row in grid.rows() {
            let col = row.cells().first().and_then(|c| cell_to_text(c.value()));
            let ref_table = row.cells().get(1).and_then(|c| cell_to_text(c.value()));
            let ref_col = row.cells().get(2).and_then(|c| cell_to_text(c.value()));
            if let (Some(col), Some(ref_table), Some(ref_col)) = (col, ref_table, ref_col) {
                foreign_keys.push(DbForeignKey {
                    col,
                    ref_table,
                    ref_col,
                });
            }
        }
    }

    Ok(DbTableKeys {
        table: table.to_string(),
        primary_keys,
        foreign_keys,
    })
}

/// Transfers a DuckDB table to another DuckDB file/table using [`Grid`] as
/// the canonical interchange format.
#[cfg(feature = "duckdb-native")]
pub fn duckdb_convert_table(
    src_path: &Path,
    src_table: &str,
    dst_path: &Path,
    dst_table: &str,
    limit: usize,
) -> Result<usize, String> {
    let grid = duckdb_read_table(src_path, src_table, limit)?;
    duckdb_write_table(dst_path, dst_table, &grid)
}

/// Exports a DuckDB table as portable `CREATE TABLE` + batched `INSERT INTO`
/// SQL targeting `"duckdb"`, `"sqlite"`, `"postgres"`, or `"mysql"`/`"mariadb"`.
#[cfg(feature = "duckdb-native")]
pub fn duckdb_export_table_sql(
    path: &Path,
    table: &str,
    target: &str,
    limit: usize,
) -> Result<String, String> {
    let target_kind = DbKind::parse(target)?;
    let grid = duckdb_read_table(path, table, limit)?;
    let keys = duckdb_introspect_keys(path, table)?;
    grid_to_sql(&grid, table, Some(&keys), target_kind)
}

// ---------------------------------------------------------------------------
// Opt-in SQLite backend (`--features sqlite-conn`)
// ---------------------------------------------------------------------------

#[cfg(feature = "sqlite-conn")]
fn sqlite_open_ro(path: &Path) -> Result<rusqlite::Connection, String> {
    vld_table_path(path)?;
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    rusqlite::Connection::open_with_flags(path, flags).map_err(|err| format!("sqlite open: {err}"))
}

#[cfg(feature = "sqlite-conn")]
fn sqlite_val_to_cell(val: rusqlite::types::ValueRef<'_>) -> CellValue {
    use rusqlite::types::ValueRef;
    match val {
        ValueRef::Null => CellValue::Null,
        ValueRef::Integer(iv) => CellValue::Number(iv as f64),
        ValueRef::Real(fv) => {
            if fv.is_finite() {
                CellValue::Number(fv)
            } else {
                CellValue::Null
            }
        }
        ValueRef::Text(bytes) => CellValue::String(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => {
            let mut hex = String::with_capacity(2 + bytes.len() * 2);
            hex.push_str("0x");
            for byte in bytes {
                let _ = write!(hex, "{byte:02x}");
            }
            CellValue::String(hex)
        }
    }
}

/// Lists user tables in a SQLite database file (read-only).
#[cfg(feature = "sqlite-conn")]
pub fn sqlite_list_tables(path: &Path) -> Result<Vec<String>, String> {
    let conn = sqlite_open_ro(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master \
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
             ORDER BY name",
        )
        .map_err(|err| format!("sqlite prepare: {err}"))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|err| format!("sqlite query: {err}"))?;
    let mut tables = Vec::new();
    for item in rows {
        tables.push(item.map_err(|err| format!("sqlite row: {err}"))?);
    }
    Ok(tables)
}

/// Reads up to `limit` rows from a SQLite table into a [`Grid`] (read-only).
#[cfg(feature = "sqlite-conn")]
pub fn sqlite_read_table(path: &Path, table: &str, limit: usize) -> Result<Grid, String> {
    vld_db_ident(table)?;
    let lim = clamp_limit(limit);
    let conn = sqlite_open_ro(path)?;
    let q_tbl = quote_ident(DbKind::Sqlite, table);
    let sql = format!("SELECT * FROM {q_tbl} LIMIT {lim}");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|err| format!("sqlite prepare: {err}"))?;
    let col_names: Vec<String> = stmt.column_names().iter().map(|n| (*n).to_string()).collect();
    let col_cnt = col_names.len();
    let mut rows_iter = stmt
        .query([])
        .map_err(|err| format!("sqlite query: {err}"))?;
    let mut rows = Vec::new();
    while let Some(row) = rows_iter
        .next()
        .map_err(|err| format!("sqlite fetch: {err}"))?
    {
        let mut vals = Vec::with_capacity(col_cnt);
        for col_idx in 0..col_cnt {
            let vref = row
                .get_ref(col_idx)
                .map_err(|err| format!("sqlite cell: {err}"))?;
            vals.push(sqlite_val_to_cell(vref));
        }
        rows.push(Row::from_values(vals));
    }
    let model = ColumnModel::new(col_names).map_err(|err| err.to_string())?;
    Grid::with_rows(model, rows).map_err(|err| err.to_string())
}

/// Writes a [`Grid`] into a SQLite table (replacing any existing table).
#[cfg(feature = "sqlite-conn")]
pub fn sqlite_write_table(path: &Path, table: &str, grid: &Grid) -> Result<usize, String> {
    vld_table_path(path)?;
    vld_db_ident(table)?;
    let mut conn =
        rusqlite::Connection::open(path).map_err(|err| format!("sqlite open: {err}"))?;
    let tx = conn
        .transaction()
        .map_err(|err| format!("sqlite begin: {err}"))?;
    let q_tbl = quote_ident(DbKind::Sqlite, table);
    let col_names = grid.column_model().names();
    let col_kinds = infer_col_kinds(grid);
    let q_cols: Vec<String> = col_names.iter().map(|n| quote_ident(DbKind::Sqlite, n)).collect();
    let col_defs: Vec<String> = q_cols
        .iter()
        .enumerate()
        .map(|(idx, qc)| format!("{qc} {}", col_type_sql(DbKind::Sqlite, col_kinds[idx])))
        .collect();
    let drop_sql = format!("DROP TABLE IF EXISTS {q_tbl}");
    let create_sql = format!("CREATE TABLE {q_tbl} ({})", col_defs.join(", "));
    tx.execute(&drop_sql, [])
        .map_err(|err| format!("sqlite drop: {err}"))?;
    tx.execute(&create_sql, [])
        .map_err(|err| format!("sqlite create: {err}"))?;

    let placeholders: Vec<&str> = (0..col_names.len()).map(|_| "?").collect();
    let insert_sql = format!(
        "INSERT INTO {q_tbl} ({}) VALUES ({})",
        q_cols.join(", "),
        placeholders.join(", ")
    );
    {
        let mut stmt = tx
            .prepare(&insert_sql)
            .map_err(|err| format!("sqlite prepare insert: {err}"))?;
        for row in grid.rows() {
            let params: Vec<rusqlite::types::Value> = (0..col_names.len())
                .map(|col_idx| match row.cells().get(col_idx).map(|c| c.value()) {
                    Some(CellValue::Null) | Some(CellValue::Error(_)) | None => {
                        rusqlite::types::Value::Null
                    }
                    Some(CellValue::Boolean(flag)) => {
                        rusqlite::types::Value::Integer(if *flag { 1 } else { 0 })
                    }
                    Some(CellValue::Number(num)) => {
                        if !num.is_finite() {
                            rusqlite::types::Value::Null
                        } else if num.fract() == 0.0
                            && *num >= i64::MIN as f64
                            && *num < 9_223_372_036_854_775_808.0
                        {
                            rusqlite::types::Value::Integer(*num as i64)
                        } else {
                            rusqlite::types::Value::Real(*num)
                        }
                    }
                    Some(CellValue::String(txt)) | Some(CellValue::Date(txt)) => {
                        rusqlite::types::Value::Text(txt.clone())
                    }
                })
                .collect();
            stmt.execute(rusqlite::params_from_iter(params))
                .map_err(|err| format!("sqlite insert: {err}"))?;
        }
    }
    tx.commit().map_err(|err| format!("sqlite commit: {err}"))?;
    Ok(grid.rows().len())
}

/// Introspects primary-key and foreign-key metadata for a SQLite table
/// using `PRAGMA table_info` and `PRAGMA foreign_key_list`.
#[cfg(feature = "sqlite-conn")]
pub fn sqlite_introspect_keys(path: &Path, table: &str) -> Result<DbTableKeys, String> {
    vld_db_ident(table)?;
    let conn = sqlite_open_ro(path)?;
    let q_tbl = quote_ident(DbKind::Sqlite, table);

    let pk_sql = format!("PRAGMA table_info({q_tbl})");
    let mut pk_stmt = conn
        .prepare(&pk_sql)
        .map_err(|err| format!("sqlite pragma table_info: {err}"))?;
    let mut pks_ordered: Vec<(i64, String)> = Vec::new();
    let pk_rows = pk_stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(1)?, row.get::<_, i64>(5)?))
        })
        .map_err(|err| format!("sqlite query table_info: {err}"))?;
    for item in pk_rows {
        let (name, pk_ord) = item.map_err(|err| format!("sqlite row table_info: {err}"))?;
        if pk_ord > 0 {
            pks_ordered.push((pk_ord, name));
        }
    }
    pks_ordered.sort_by_key(|(ord, _)| *ord);
    let primary_keys = pks_ordered.into_iter().map(|(_, name)| name).collect();

    let fk_sql = format!("PRAGMA foreign_key_list({q_tbl})");
    let mut fk_stmt = conn
        .prepare(&fk_sql)
        .map_err(|err| format!("sqlite pragma fk: {err}"))?;
    let mut foreign_keys = Vec::new();
    let fk_rows = fk_stmt
        .query_map([], |row| {
            Ok(DbForeignKey {
                ref_table: row.get::<_, String>(2)?,
                col: row.get::<_, String>(3)?,
                ref_col: row.get::<_, String>(4)?,
            })
        })
        .map_err(|err| format!("sqlite query fk: {err}"))?;
    for item in fk_rows {
        foreign_keys.push(item.map_err(|err| format!("sqlite row fk: {err}"))?);
    }

    Ok(DbTableKeys {
        table: table.to_string(),
        primary_keys,
        foreign_keys,
    })
}

// ---------------------------------------------------------------------------
// Opt-in PostgreSQL backend (`--features postgres-conn`)
// ---------------------------------------------------------------------------

/// Connects to PostgreSQL over `NoTls` (loopback only; refuses remote hosts
/// because no TLS connector is configured). Use an encrypted tunnel or local
/// TLS proxy bound to loopback for remote PostgreSQL instances.
#[cfg(feature = "postgres-conn")]
async fn pg_connect(dsn: &str, allow_remote: bool) -> Result<tokio_postgres::Client, String> {
    if allow_remote {
        return Err(
            "remote PostgreSQL requires TLS; NoTls is only permitted for loopback connections (use a local TLS proxy or SSH tunnel)"
                .to_string(),
        );
    }
    vld_remote_dsn(DbKind::Postgres, dsn, false)?;
    let (client, conn) = tokio_postgres::connect(dsn, tokio_postgres::NoTls)
        .await
        .map_err(|err| format!("postgres connect: {err}"))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    Ok(client)
}

#[cfg(feature = "postgres-conn")]
fn pg_cell_to_val(row: &tokio_postgres::Row, col_idx: usize) -> CellValue {
    if let Ok(opt) = row.try_get::<_, Option<bool>>(col_idx) {
        return opt.map_or(CellValue::Null, CellValue::Boolean);
    }
    if let Ok(opt) = row.try_get::<_, Option<i64>>(col_idx) {
        return opt.map_or(CellValue::Null, |v| CellValue::Number(v as f64));
    }
    if let Ok(opt) = row.try_get::<_, Option<i32>>(col_idx) {
        return opt.map_or(CellValue::Null, |v| CellValue::Number(v as f64));
    }
    if let Ok(opt) = row.try_get::<_, Option<i16>>(col_idx) {
        return opt.map_or(CellValue::Null, |v| CellValue::Number(v as f64));
    }
    if let Ok(opt) = row.try_get::<_, Option<f64>>(col_idx) {
        return opt
            .filter(|v| v.is_finite())
            .map_or(CellValue::Null, CellValue::Number);
    }
    if let Ok(opt) = row.try_get::<_, Option<f32>>(col_idx) {
        return opt
            .filter(|v| v.is_finite())
            .map_or(CellValue::Null, |v| CellValue::Number(v as f64));
    }
    if let Ok(opt) = row.try_get::<_, Option<String>>(col_idx) {
        return opt.map_or(CellValue::Null, CellValue::String);
    }
    CellValue::Null
}

/// Lists base tables in the PostgreSQL `public` schema.
#[cfg(feature = "postgres-conn")]
pub async fn postgres_list_tables(dsn: &str, allow_remote: bool) -> Result<Vec<String>, String> {
    let client = pg_connect(dsn, allow_remote).await?;
    let rows = client
        .query(
            "SELECT table_name FROM information_schema.tables \
             WHERE table_schema = 'public' AND table_type = 'BASE TABLE' \
             ORDER BY table_name",
            &[],
        )
        .await
        .map_err(|err| format!("postgres list tables: {err}"))?;
    Ok(rows.into_iter().map(|r| r.get::<_, String>(0)).collect())
}

/// Reads up to `limit` rows from a PostgreSQL table into a [`Grid`].
#[cfg(feature = "postgres-conn")]
pub async fn postgres_read_table(
    dsn: &str,
    table: &str,
    limit: usize,
    allow_remote: bool,
) -> Result<Grid, String> {
    vld_db_ident(table)?;
    let lim = clamp_limit(limit) as i64;
    let client = pg_connect(dsn, allow_remote).await?;
    let q_tbl = quote_ident(DbKind::Postgres, table);
    let sql = format!("SELECT * FROM {q_tbl} LIMIT $1");
    let stmt = client
        .prepare(&sql)
        .await
        .map_err(|err| format!("postgres prepare: {err}"))?;
    let col_names: Vec<String> = stmt.columns().iter().map(|c| c.name().to_string()).collect();
    let pg_rows = client
        .query(&stmt, &[&lim])
        .await
        .map_err(|err| format!("postgres query: {err}"))?;
    let mut rows = Vec::with_capacity(pg_rows.len());
    for pg_row in &pg_rows {
        let mut vals = Vec::with_capacity(col_names.len());
        for col_idx in 0..col_names.len() {
            vals.push(pg_cell_to_val(pg_row, col_idx));
        }
        rows.push(Row::from_values(vals));
    }
    let model = ColumnModel::new(col_names).map_err(|err| err.to_string())?;
    Grid::with_rows(model, rows).map_err(|err| err.to_string())
}

/// Writes a [`Grid`] into a PostgreSQL table (replacing any existing table).
#[cfg(feature = "postgres-conn")]
pub async fn postgres_write_table(
    dsn: &str,
    table: &str,
    grid: &Grid,
    allow_remote: bool,
) -> Result<usize, String> {
    vld_db_ident(table)?;
    let mut client = pg_connect(dsn, allow_remote).await?;
    let tx = client
        .transaction()
        .await
        .map_err(|err| format!("postgres begin: {err}"))?;
    let q_tbl = quote_ident(DbKind::Postgres, table);
    let col_names = grid.column_model().names();
    let col_kinds = infer_col_kinds(grid);
    let q_cols: Vec<String> = col_names
        .iter()
        .map(|n| quote_ident(DbKind::Postgres, n))
        .collect();
    let col_defs: Vec<String> = q_cols
        .iter()
        .enumerate()
        .map(|(idx, qc)| format!("{qc} {}", col_type_sql(DbKind::Postgres, col_kinds[idx])))
        .collect();
    tx.execute(&format!("DROP TABLE IF EXISTS {q_tbl}"), &[])
        .await
        .map_err(|err| format!("postgres drop: {err}"))?;
    tx.execute(
        &format!("CREATE TABLE {q_tbl} ({})", col_defs.join(", ")),
        &[],
    )
    .await
    .map_err(|err| format!("postgres create: {err}"))?;

    let placeholders: Vec<String> = (1..=col_names.len()).map(|i| format!("${i}")).collect();
    let insert_sql = format!(
        "INSERT INTO {q_tbl} ({}) VALUES ({})",
        q_cols.join(", "),
        placeholders.join(", ")
    );
    let stmt = tx
        .prepare(&insert_sql)
        .await
        .map_err(|err| format!("postgres prepare insert: {err}"))?;

    for row in grid.rows() {
        let mut boxed: Vec<Box<dyn tokio_postgres::types::ToSql + Sync + Send>> =
            Vec::with_capacity(col_names.len());
        for (col_idx, ckind) in col_kinds.iter().enumerate() {
            let val = row.cells().get(col_idx).map(|c| c.value());
            match ckind {
                InferredColKind::Bool => {
                    let v = match val {
                        Some(CellValue::Boolean(b)) => Some(*b),
                        _ => None,
                    };
                    boxed.push(Box::new(v));
                }
                InferredColKind::Int => {
                    let v = match val {
                        Some(CellValue::Number(n)) if n.is_finite() => Some(*n as i64),
                        _ => None,
                    };
                    boxed.push(Box::new(v));
                }
                InferredColKind::Float => {
                    let v = match val {
                        Some(CellValue::Number(n)) if n.is_finite() => Some(*n),
                        _ => None,
                    };
                    boxed.push(Box::new(v));
                }
                InferredColKind::Date | InferredColKind::Text => {
                    let v = val.and_then(cell_to_text);
                    boxed.push(Box::new(v));
                }
            }
        }
        let param_refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
            boxed.iter().map(|b| &**b as &(dyn tokio_postgres::types::ToSql + Sync)).collect();
        tx.execute(&stmt, &param_refs)
            .await
            .map_err(|err| format!("postgres insert: {err}"))?;
    }
    tx.commit()
        .await
        .map_err(|err| format!("postgres commit: {err}"))?;
    Ok(grid.rows().len())
}

/// Introspects primary-key and foreign-key metadata for a PostgreSQL table
/// via `information_schema`.
#[cfg(feature = "postgres-conn")]
pub async fn postgres_introspect_keys(
    dsn: &str,
    table: &str,
    allow_remote: bool,
) -> Result<DbTableKeys, String> {
    vld_db_ident(table)?;
    let client = pg_connect(dsn, allow_remote).await?;
    let pk_rows = client
        .query(
            "SELECT kcu.column_name \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON tc.constraint_name = kcu.constraint_name \
              AND tc.table_schema = kcu.table_schema \
             WHERE tc.table_schema = 'public' \
               AND tc.table_name = $1 \
               AND tc.constraint_type = 'PRIMARY KEY' \
             ORDER BY kcu.ordinal_position",
            &[&table],
        )
        .await
        .map_err(|err| format!("postgres introspect pk: {err}"))?;
    let primary_keys = pk_rows.into_iter().map(|r| r.get::<_, String>(0)).collect();

    let fk_rows = client
        .query(
            "SELECT kcu.column_name, ccu.table_name, ccu.column_name \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON tc.constraint_name = kcu.constraint_name \
              AND tc.table_schema = kcu.table_schema \
             JOIN information_schema.constraint_column_usage ccu \
               ON ccu.constraint_name = tc.constraint_name \
              AND ccu.table_schema = tc.table_schema \
             WHERE tc.table_schema = 'public' \
               AND tc.table_name = $1 \
               AND tc.constraint_type = 'FOREIGN KEY' \
             ORDER BY kcu.ordinal_position",
            &[&table],
        )
        .await
        .map_err(|err| format!("postgres introspect fk: {err}"))?;
    let foreign_keys = fk_rows
        .into_iter()
        .map(|r| DbForeignKey {
            col: r.get::<_, String>(0),
            ref_table: r.get::<_, String>(1),
            ref_col: r.get::<_, String>(2),
        })
        .collect();

    Ok(DbTableKeys {
        table: table.to_string(),
        primary_keys,
        foreign_keys,
    })
}

// ---------------------------------------------------------------------------
// Opt-in MySQL / MariaDB backend (`--features mysql-conn`)
// ---------------------------------------------------------------------------

#[cfg(feature = "mysql-conn")]
async fn mysql_open_conn(dsn: &str, allow_remote: bool) -> Result<mysql_async::Conn, String> {
    vld_remote_dsn(DbKind::MySql, dsn, allow_remote)?;
    let pool = mysql_async::Pool::from_url(dsn).map_err(|err| format!("mysql url: {err}"))?;
    pool.get_conn()
        .await
        .map_err(|err| format!("mysql connect: {err}"))
}

#[cfg(feature = "mysql-conn")]
fn mysql_val_to_cell(val: mysql_async::Value) -> CellValue {
    use mysql_async::Value;
    match val {
        Value::NULL => CellValue::Null,
        Value::Int(iv) => CellValue::Number(iv as f64),
        Value::UInt(uv) => CellValue::Number(uv as f64),
        Value::Float(fv) => {
            if fv.is_finite() {
                CellValue::Number(fv as f64)
            } else {
                CellValue::Null
            }
        }
        Value::Double(dv) => {
            if dv.is_finite() {
                CellValue::Number(dv)
            } else {
                CellValue::Null
            }
        }
        Value::Bytes(bytes) => CellValue::String(String::from_utf8_lossy(&bytes).into_owned()),
        Value::Date(y, m, d, h, min, s, _) => {
            CellValue::String(format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}Z"))
        }
        Value::Time(neg, d, h, m, s, _) => {
            let sign = if neg { "-" } else { "" };
            let total_h = d * 24 + u32::from(h);
            CellValue::String(format!("{sign}{total_h:02}:{m:02}:{s:02}"))
        }
    }
}

/// Lists base tables in the active MySQL/MariaDB database.
#[cfg(feature = "mysql-conn")]
pub async fn mysql_list_tables(dsn: &str, allow_remote: bool) -> Result<Vec<String>, String> {
    use mysql_async::prelude::Queryable as _;
    let mut conn = mysql_open_conn(dsn, allow_remote).await?;
    let tables: Vec<String> = conn
        .query(
            "SELECT TABLE_NAME FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA = DATABASE() AND TABLE_TYPE = 'BASE TABLE' \
             ORDER BY TABLE_NAME",
        )
        .await
        .map_err(|err| format!("mysql list tables: {err}"))?;
    Ok(tables)
}

/// Reads up to `limit` rows from a MySQL/MariaDB table into a [`Grid`].
#[cfg(feature = "mysql-conn")]
pub async fn mysql_read_table(
    dsn: &str,
    table: &str,
    limit: usize,
    allow_remote: bool,
) -> Result<Grid, String> {
    use mysql_async::prelude::Queryable as _;
    vld_db_ident(table)?;
    let lim = clamp_limit(limit);
    let mut conn = mysql_open_conn(dsn, allow_remote).await?;
    let q_tbl = quote_ident(DbKind::MySql, table);
    let sql = format!("SELECT * FROM {q_tbl} LIMIT {lim}");
    let mut result = conn
        .query_iter(&sql)
        .await
        .map_err(|err| format!("mysql query: {err}"))?;
    let col_names: Vec<String> = result
        .columns()
        .map(|cols| cols.iter().map(|c| c.name_str().into_owned()).collect())
        .unwrap_or_default();
    let col_cnt = col_names.len();
    let raw_rows: Vec<mysql_async::Row> = result
        .collect()
        .await
        .map_err(|err| format!("mysql fetch: {err}"))?;
    let mut rows = Vec::with_capacity(raw_rows.len());
    for mut raw in raw_rows {
        let mut vals = Vec::with_capacity(col_cnt);
        for col_idx in 0..col_cnt {
            let val = raw.take::<mysql_async::Value, _>(col_idx).unwrap_or(mysql_async::Value::NULL);
            vals.push(mysql_val_to_cell(val));
        }
        rows.push(Row::from_values(vals));
    }
    let model = ColumnModel::new(col_names).map_err(|err| err.to_string())?;
    Grid::with_rows(model, rows).map_err(|err| err.to_string())
}

/// Writes a [`Grid`] into a MySQL/MariaDB table (replacing any existing table).
#[cfg(feature = "mysql-conn")]
pub async fn mysql_write_table(
    dsn: &str,
    table: &str,
    grid: &Grid,
    allow_remote: bool,
) -> Result<usize, String> {
    use mysql_async::prelude::Queryable as _;
    vld_db_ident(table)?;
    let mut conn = mysql_open_conn(dsn, allow_remote).await?;
    let q_tbl = quote_ident(DbKind::MySql, table);
    let col_names = grid.column_model().names();
    let col_kinds = infer_col_kinds(grid);
    let q_cols: Vec<String> = col_names
        .iter()
        .map(|n| quote_ident(DbKind::MySql, n))
        .collect();
    let col_defs: Vec<String> = q_cols
        .iter()
        .enumerate()
        .map(|(idx, qc)| format!("{qc} {}", col_type_sql(DbKind::MySql, col_kinds[idx])))
        .collect();
    conn.query_drop(format!("DROP TABLE IF EXISTS {q_tbl}"))
        .await
        .map_err(|err| format!("mysql drop: {err}"))?;
    conn.query_drop(format!("CREATE TABLE {q_tbl} ({})", col_defs.join(", ")))
        .await
        .map_err(|err| format!("mysql create: {err}"))?;

    let placeholders: Vec<&str> = (0..col_names.len()).map(|_| "?").collect();
    let insert_sql = format!(
        "INSERT INTO {q_tbl} ({}) VALUES ({})",
        q_cols.join(", "),
        placeholders.join(", ")
    );
    let stmt = conn
        .prep(&insert_sql)
        .await
        .map_err(|err| format!("mysql prepare insert: {err}"))?;
    for row in grid.rows() {
        let vals: Vec<mysql_async::Value> = (0..col_names.len())
            .map(|col_idx| match row.cells().get(col_idx).map(|c| c.value()) {
                Some(CellValue::Null) | Some(CellValue::Error(_)) | None => {
                    mysql_async::Value::NULL
                }
                Some(CellValue::Boolean(flag)) => {
                    mysql_async::Value::Int(if *flag { 1 } else { 0 })
                }
                Some(CellValue::Number(num)) => {
                    if !num.is_finite() {
                        mysql_async::Value::NULL
                    } else if num.fract() == 0.0
                        && *num >= i64::MIN as f64
                        && *num < 9_223_372_036_854_775_808.0
                    {
                        mysql_async::Value::Int(*num as i64)
                    } else {
                        mysql_async::Value::Double(*num)
                    }
                }
                Some(CellValue::String(txt)) | Some(CellValue::Date(txt)) => {
                    mysql_async::Value::Bytes(txt.as_bytes().to_vec())
                }
            })
            .collect();
        conn.exec_drop(&stmt, mysql_async::Params::Positional(vals))
            .await
            .map_err(|err| format!("mysql insert: {err}"))?;
    }
    Ok(grid.rows().len())
}

/// Introspects primary-key and foreign-key metadata for a MySQL/MariaDB table
/// via `information_schema`.
#[cfg(feature = "mysql-conn")]
pub async fn mysql_introspect_keys(
    dsn: &str,
    table: &str,
    allow_remote: bool,
) -> Result<DbTableKeys, String> {
    use mysql_async::prelude::Queryable as _;
    vld_db_ident(table)?;
    let mut conn = mysql_open_conn(dsn, allow_remote).await?;
    let primary_keys: Vec<String> = conn
        .exec(
            "SELECT kcu.COLUMN_NAME \
             FROM information_schema.TABLE_CONSTRAINTS tc \
             JOIN information_schema.KEY_COLUMN_USAGE kcu \
               ON tc.CONSTRAINT_NAME = kcu.CONSTRAINT_NAME \
              AND tc.TABLE_SCHEMA = kcu.TABLE_SCHEMA \
              AND tc.TABLE_NAME = kcu.TABLE_NAME \
             WHERE tc.TABLE_SCHEMA = DATABASE() \
               AND tc.TABLE_NAME = ? \
               AND tc.CONSTRAINT_TYPE = 'PRIMARY KEY' \
             ORDER BY kcu.ORDINAL_POSITION",
            (table,),
        )
        .await
        .map_err(|err| format!("mysql introspect pk: {err}"))?;

    let fk_rows: Vec<(String, String, String)> = conn
        .exec(
            "SELECT COLUMN_NAME, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
             FROM information_schema.KEY_COLUMN_USAGE \
             WHERE TABLE_SCHEMA = DATABASE() \
               AND TABLE_NAME = ? \
               AND REFERENCED_TABLE_NAME IS NOT NULL \
             ORDER BY ORDINAL_POSITION",
            (table,),
        )
        .await
        .map_err(|err| format!("mysql introspect fk: {err}"))?;
    let foreign_keys = fk_rows
        .into_iter()
        .map(|(col, ref_table, ref_col)| DbForeignKey {
            col,
            ref_table,
            ref_col,
        })
        .collect();

    Ok(DbTableKeys {
        table: table.to_string(),
        primary_keys,
        foreign_keys,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Parses canonical and alias names for every supported database kind.
    #[test]
    fn db_kind_parse_aliases_ok() {
        assert_eq!(DbKind::parse("duckdb").unwrap(), DbKind::DuckDb);
        assert_eq!(DbKind::parse("  SQLite3 ").unwrap(), DbKind::Sqlite);
        assert_eq!(DbKind::parse("postgres").unwrap(), DbKind::Postgres);
        assert_eq!(DbKind::parse("postgresql").unwrap(), DbKind::Postgres);
        assert_eq!(DbKind::parse("mysql").unwrap(), DbKind::MySql);
        assert_eq!(DbKind::parse("MariaDB").unwrap(), DbKind::MySql);
        assert!(DbKind::DuckDb.is_local_file());
        assert!(DbKind::Sqlite.is_local_file());
        assert!(!DbKind::Postgres.is_local_file());
        assert!(!DbKind::MySql.is_local_file());
    }

    // Rejects unknown database kind strings cleanly.
    #[test]
    fn db_kind_parse_invalid_err() {
        assert!(DbKind::parse("").is_err());
        assert!(DbKind::parse("oracle").is_err());
    }

    // Validates identifier character rules, NUL bytes, and max length.
    #[test]
    fn vld_db_ident_checks_bounds() {
        assert!(vld_db_ident("authors_2026").is_ok());
        assert!(vld_db_ident("").is_err());
        assert!(vld_db_ident("a\0b").is_err());
        assert!(vld_db_ident("main.authors").is_err());
        assert!(vld_db_ident("tbl;DROP").is_err());
        assert!(vld_db_ident(&"a".repeat(MAX_DB_IDENT_LEN)).is_ok());
        assert!(vld_db_ident(&"a".repeat(MAX_DB_IDENT_LEN + 1)).is_err());
    }

    // Rejects empty, whitespace-only, NUL, URI, and traversal local DB paths.
    #[test]
    fn vld_table_path_rejects_bad() {
        assert!(vld_table_path(Path::new("/tmp/sample.duckdb")).is_ok());
        assert!(vld_table_path(Path::new("")).is_err());
        assert!(vld_table_path(Path::new("   ")).is_err());
        assert!(vld_table_path(Path::new("/tmp/bad\0.duckdb")).is_err());
        assert!(vld_table_path(Path::new("http://example.com/a.duckdb")).is_err());
        assert!(vld_table_path(Path::new("/tmp/../evil.duckdb")).is_err());
        assert!(vld_table_path(Path::new("../evil.duckdb")).is_err());
    }

    // Blocks remote DSN hosts unless allow_remote is explicitly true.
    #[test]
    fn vld_remote_dsn_loopback_gate() {
        assert!(vld_remote_dsn(DbKind::Postgres, "postgres://u:p@localhost:5432/db", false).is_ok());
        assert!(vld_remote_dsn(DbKind::Postgres, "postgresql://127.0.0.1/db", false).is_ok());
        assert!(vld_remote_dsn(DbKind::MySql, "mysql://[::1]:3306/db", false).is_ok());
        assert!(vld_remote_dsn(DbKind::MySql, "mariadb://localhost/db", false).is_ok());
        assert!(vld_remote_dsn(DbKind::Postgres, "postgres://db.example.com/app", false).is_err());
        assert!(vld_remote_dsn(DbKind::Postgres, "postgres://db.example.com/app", true).is_ok());
        assert!(vld_remote_dsn(DbKind::MySql, "mysql://10.0.0.5/app", false).is_err());
        assert!(vld_remote_dsn(DbKind::MySql, "mysql://10.0.0.5/app", true).is_ok());
        assert!(vld_remote_dsn(DbKind::Postgres, "mysql://localhost/db", false).is_err());
    }

    // Blocks query-string host and socket overrides when allow_remote is false.
    #[test]
    fn vld_remote_dsn_host_override() {
        let bad_host = "postgres://localhost/db?host=evil.example.com";
        assert!(vld_remote_dsn(DbKind::Postgres, bad_host, false).is_err());
        assert!(vld_remote_dsn(DbKind::Postgres, bad_host, true).is_ok());
        let bad_sock = "mysql://localhost/db?socket=/tmp/mysql.sock";
        assert!(vld_remote_dsn(DbKind::MySql, bad_sock, false).is_err());
    }

    // Reports exact compile-time backend feature flags.
    #[test]
    fn enabled_backends_match_cfg() {
        let flags = enabled_db_backends();
        assert_eq!(flags.len(), 4);
        assert_eq!(flags[0], ("duckdb", cfg!(feature = "duckdb-native")));
        assert_eq!(flags[1], ("sqlite", cfg!(feature = "sqlite-conn")));
        assert_eq!(flags[2], ("postgres", cfg!(feature = "postgres-conn")));
        assert_eq!(flags[3], ("mysql", cfg!(feature = "mysql-conn")));
    }

    #[cfg(feature = "duckdb-native")]
    fn tmp_duckdb_path(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("refiners_hub_{tag}_{}_{nanos}.duckdb", std::process::id()))
    }

    // Round-trips DuckDB write, list, read, PK/FK introspection, and convert.
    #[cfg(feature = "duckdb-native")]
    #[test]
    fn duckdb_roundtrip_keys_and_conv() {
        use refiners_core::Row;
        let src_path = tmp_duckdb_path("src");
        let dst_path = tmp_duckdb_path("dst");
        let fk_path = tmp_duckdb_path("fk");

        // Plain Grid write -> list -> read -> convert.
        let model = ColumnModel::new(vec!["id".to_string(), "name".to_string()]).unwrap();
        let grid = Grid::with_rows(
            model,
            vec![
                Row::from_values(vec![CellValue::number(1.0), CellValue::string("Ada")]),
                Row::from_values(vec![CellValue::number(2.0), CellValue::string("Grace")]),
            ],
        )
        .unwrap();
        assert_eq!(duckdb_write_table(&src_path, "people", &grid).unwrap(), 2);
        assert_eq!(duckdb_list_tables(&src_path).unwrap(), vec!["people"]);
        let loaded = duckdb_read_table(&src_path, "people", 10).unwrap();
        assert_eq!(loaded.rows().len(), 2);
        assert_eq!(loaded.column_model().names(), &["id", "name"]);
        assert_eq!(
            duckdb_convert_table(&src_path, "people", &dst_path, "people_copy", 1).unwrap(),
            1
        );
        assert_eq!(duckdb_list_tables(&dst_path).unwrap(), vec!["people_copy"]);
        let copied = duckdb_read_table(&dst_path, "people_copy", 10).unwrap();
        assert_eq!(copied.rows().len(), 1);

        // Real PK + FK introspection via information_schema.
        {
            let bridge = DuckDbBridge::open(&fk_path).unwrap();
            bridge
                .execute(
                    "CREATE TABLE authors (id INTEGER PRIMARY KEY, name VARCHAR); \
                     CREATE TABLE books (id INTEGER PRIMARY KEY, author_id INTEGER, title VARCHAR, \
                     FOREIGN KEY (author_id) REFERENCES authors(id)); \
                     INSERT INTO authors VALUES (1, 'Ursula'); \
                     INSERT INTO books VALUES (10, 1, 'Earthsea');",
                )
                .unwrap();
        }
        let keys = duckdb_introspect_keys(&fk_path, "books").unwrap();
        assert_eq!(keys.table, "books");
        assert_eq!(keys.primary_keys, vec!["id"]);
        assert_eq!(
            keys.foreign_keys,
            vec![DbForeignKey {
                col: "author_id".to_string(),
                ref_table: "authors".to_string(),
                ref_col: "id".to_string(),
            }]
        );

        let _ = std::fs::remove_file(&src_path);
        let _ = std::fs::remove_file(&dst_path);
        let _ = std::fs::remove_file(&fk_path);
    }

    // Exports a DuckDB table with PK/FK constraints to all four SQL dialects.
    #[cfg(feature = "duckdb-native")]
    #[test]
    fn duckdb_expt_sql_four_dialects() {
        let path = tmp_duckdb_path("expt");
        {
            let bridge = DuckDbBridge::open(&path).unwrap();
            bridge
                .execute(
                    "CREATE TABLE authors (id INTEGER PRIMARY KEY, name VARCHAR); \
                     CREATE TABLE books (id INTEGER PRIMARY KEY, author_id INTEGER, \
                     title VARCHAR, active BOOLEAN, \
                     FOREIGN KEY (author_id) REFERENCES authors(id)); \
                     INSERT INTO authors VALUES (1, 'O''Brien'); \
                     INSERT INTO books VALUES (10, 1, 'A\\B ''Quote''', TRUE);",
                )
                .unwrap();
        }

        for dialect in ["duckdb", "sqlite", "postgres", "mysql"] {
            let sql = duckdb_export_table_sql(&path, "books", dialect, 100).unwrap();
            assert!(sql.contains("CREATE TABLE"), "missing CREATE for {dialect}");
            assert!(sql.contains("PRIMARY KEY"), "missing PK for {dialect}");
            assert!(sql.contains("FOREIGN KEY"), "missing FK for {dialect}");
            assert!(sql.contains("REFERENCES"), "missing REF for {dialect}");
            assert!(sql.contains("INSERT INTO"), "missing INSERT for {dialect}");
            if dialect == "mysql" {
                assert!(sql.contains("`books`"));
                assert!(sql.contains("`author_id`"));
                assert!(sql.contains("\\\\"));
            } else {
                assert!(sql.contains("\"books\""));
            }
            if dialect == "sqlite" || dialect == "mysql" {
                assert!(sql.contains(", 1)"), "expected numeric bool for {dialect}: {sql}");
            } else {
                assert!(sql.contains(", TRUE)"), "expected TRUE bool for {dialect}: {sql}");
            }
        }
        // mariadb alias maps to mysql quoting.
        let maria_sql = duckdb_export_table_sql(&path, "books", "mariadb", 10).unwrap();
        assert!(maria_sql.contains("`books`"));

        let _ = std::fs::remove_file(&path);
    }

    // Preserves column schema when reading an empty DuckDB table.
    #[cfg(feature = "duckdb-native")]
    #[test]
    fn duckdb_read_empty_tbl_schema() {
        let path = tmp_duckdb_path("empty");
        {
            let bridge = DuckDbBridge::open(&path).unwrap();
            bridge
                .execute("CREATE TABLE empty_tbl (id INTEGER, label VARCHAR);")
                .unwrap();
        }
        let grid = duckdb_read_table(&path, "empty_tbl", 50).unwrap();
        assert_eq!(grid.rows().len(), 0);
        assert_eq!(grid.column_model().names(), &["id", "label"]);
        assert!(duckdb_read_table(&path, "missing_tbl", 10).is_err());

        let _ = std::fs::remove_file(&path);
    }
}
