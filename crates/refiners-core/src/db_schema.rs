//! Multi-table database schema inference, PK/FK validation, and dialect DDL/DML export.
//!
//! Pure-Rust, target-agnostic helpers over [`Grid`] for summarizing tables,
//! validating primary and foreign keys (single or composite), inferring
//! single-column FK candidates across tables, and rendering dialect-aware
//! `CREATE TABLE` DDL plus bounded batched `INSERT` statements.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;

/// Maximum number of duplicate or orphan sample keys kept in validation reports.
pub const MAX_KEY_SAMPLES: usize = 20;

/// Hard upper bound on rows emitted in a single batched `INSERT` statement.
pub const MAX_BATCH_SIZE: usize = 10_000;

/// Exact `-2^63` bound for safe `f64`-to-`i64` integrality checks.
const I64_MIN_F64: f64 = -9_223_372_036_854_775_808.0;
/// Exact `+2^63` exclusive upper bound for safe `f64`-to-`i64` integrality checks.
const I64_MAX_EXCL_F64: f64 = 9_223_372_036_854_775_808.0;

/// Target SQL dialect for DDL/DML rendering and identifier quoting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DbDialect {
    DuckDb,
    Sqlite,
    Postgres,
    MySql,
}

impl DbDialect {
    /// Canonical lowercase dialect identifier.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DuckDb => "duckdb",
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::MySql => "mysql",
        }
    }

    /// Parses a dialect name or common alias (case-insensitive).
    pub fn parse(raw: &str) -> Result<Self, RefineError> {
        let norm = raw.trim().to_ascii_lowercase();
        match norm.as_str() {
            "duckdb" | "duck" => Ok(Self::DuckDb),
            "sqlite" | "sqlite3" => Ok(Self::Sqlite),
            "postgres" | "postgresql" | "pg" => Ok(Self::Postgres),
            "mysql" | "mariadb" => Ok(Self::MySql),
            _ => Err(RefineError::CsvParse(format!(
                "unsupported SQL dialect: {raw}"
            ))),
        }
    }

    /// Quotes an identifier safely for this dialect (`"..."` or `` `...` ``).
    pub fn quote_ident(self, name: &str) -> String {
        let mut out = String::with_capacity(name.len() + 2);
        push_quoted_ident(&mut out, name, self);
        out
    }

    /// Returns the dialect-specific SQL column type name for `col_type`.
    pub fn type_name(self, col_type: DbColType) -> &'static str {
        match (self, col_type) {
            (Self::DuckDb, DbColType::Text) => "VARCHAR",
            (Self::DuckDb, DbColType::Integer) => "BIGINT",
            (Self::DuckDb, DbColType::Double) => "DOUBLE",
            (Self::DuckDb, DbColType::Boolean) => "BOOLEAN",
            (Self::DuckDb, DbColType::Timestamp) => "TIMESTAMP",

            (Self::Sqlite, DbColType::Text) => "TEXT",
            (Self::Sqlite, DbColType::Integer) => "INTEGER",
            (Self::Sqlite, DbColType::Double) => "REAL",
            (Self::Sqlite, DbColType::Boolean) => "INTEGER",
            (Self::Sqlite, DbColType::Timestamp) => "TEXT",

            (Self::Postgres, DbColType::Text) => "TEXT",
            (Self::Postgres, DbColType::Integer) => "BIGINT",
            (Self::Postgres, DbColType::Double) => "DOUBLE PRECISION",
            (Self::Postgres, DbColType::Boolean) => "BOOLEAN",
            (Self::Postgres, DbColType::Timestamp) => "TIMESTAMPTZ",

            (Self::MySql, DbColType::Text) => "TEXT",
            (Self::MySql, DbColType::Integer) => "BIGINT",
            (Self::MySql, DbColType::Double) => "DOUBLE",
            (Self::MySql, DbColType::Boolean) => "TINYINT(1)",
            (Self::MySql, DbColType::Timestamp) => "DATETIME",
        }
    }
}

/// Dialect-independent logical SQL column type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DbColType {
    Text,
    Integer,
    Double,
    Boolean,
    Timestamp,
}

/// Inferred schema specification for a single table column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbColSpec {
    pub name: String,
    pub col_type: DbColType,
    pub nullable: bool,
}

/// Schema summary for one relational table backed by a [`Grid`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbTableSummary {
    pub name: String,
    pub row_count: usize,
    pub columns: Vec<DbColSpec>,
    pub primary_key: Vec<String>,
}

/// Foreign-key relationship specification between child and parent tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbForeignKey {
    pub child_table: String,
    pub child_cols: Vec<String>,
    pub parent_table: String,
    pub parent_cols: Vec<String>,
}

/// Outcome of validating a single or composite primary key against a grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PkValidationReport {
    pub table_name: String,
    pub pk_cols: Vec<String>,
    pub total_rows: usize,
    pub null_rows: usize,
    pub dup_groups: usize,
    /// Number of extra duplicate rows beyond the first occurrence per group.
    pub dup_rows: usize,
    pub sample_dup_keys: Vec<String>,
    pub is_valid: bool,
}

/// Outcome of validating a single or composite foreign key across two grids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FkValidationReport {
    pub fk: DbForeignKey,
    pub child_rows: usize,
    pub null_rows: usize,
    pub matched_rows: usize,
    pub orphan_rows: usize,
    pub sample_orphans: Vec<String>,
    pub is_valid: bool,
}

/// Candidate single-column foreign-key link discovered across tables.
#[derive(Clone, Debug, PartialEq)]
pub struct FkCandidate {
    pub child_table: String,
    pub child_col: String,
    pub parent_table: String,
    pub parent_col: String,
    pub matched_unique: usize,
    pub total_unique: usize,
    pub overlap_ratio: f64,
}

/// Infers the logical SQL column type from the non-null values in `col`.
///
/// Integral finite numbers in the `i64` range infer [`DbColType::Integer`],
/// widening to [`DbColType::Double`] when fractional or non-finite numbers
/// appear. Booleans infer [`DbColType::Boolean`], dates infer
/// [`DbColType::Timestamp`], and strings, errors, mixed kinds, or empty/all-null
/// columns fall back to [`DbColType::Text`].
pub fn infer_col_type(grid: &Grid, col: usize) -> Result<DbColType, RefineError> {
    vld_col_idx(grid, col)?;
    let (col_type, _) = scan_col_schema(grid, col);
    Ok(col_type)
}

/// Summarizes a [`Grid`] into a [`DbTableSummary`] with inferred column types,
/// nullability, and validated primary-key column names.
pub fn summarize_table(
    name: &str,
    grid: &Grid,
    pk_cols: &[String],
) -> Result<DbTableSummary, RefineError> {
    vld_ident(name, "table")?;
    let model = grid.column_model();
    let mut seen_pk: HashSet<&str> = HashSet::with_capacity(pk_cols.len());
    for pk_name in pk_cols {
        vld_ident(pk_name, "primary key column")?;
        if model.index_of(pk_name).is_err() {
            return Err(RefineError::CsvParse(format!(
                "primary key column '{pk_name}' does not exist in table '{name}'"
            )));
        }
        if !seen_pk.insert(pk_name.as_str()) {
            return Err(RefineError::CsvParse(format!(
                "duplicate primary key column '{pk_name}' in table '{name}'"
            )));
        }
    }

    let mut cols = Vec::with_capacity(model.len());
    for idx in 0..model.len() {
        let col_name = model.name(idx)?.to_string();
        let (col_type, nullable) = scan_col_schema(grid, idx);
        cols.push(DbColSpec {
            name: col_name,
            col_type,
            nullable,
        });
    }

    Ok(DbTableSummary {
        name: name.to_string(),
        row_count: grid.len(),
        columns: cols,
        primary_key: pk_cols.to_vec(),
    })
}

/// Validates a single or composite primary key over `pk_cols`.
///
/// Any row containing a blank cell (`Null` or empty string) in any key column
/// increments `null_rows` and is excluded from duplicate grouping. Sample
/// duplicate keys are sorted deterministically and capped at
/// [`MAX_KEY_SAMPLES`].
pub fn validate_primary_key(
    table_name: &str,
    grid: &Grid,
    pk_cols: &[usize],
) -> Result<PkValidationReport, RefineError> {
    let pk_names = vld_key_cols(grid, pk_cols, "primary key")?;
    let total_rows = grid.len();
    let mut null_rows = 0usize;
    let mut counts: HashMap<String, (String, usize)> = HashMap::new();
    let mut key_buf = String::new();
    let mut lbl_buf = String::new();

    for row in grid.rows() {
        if !encode_row_key(row, pk_cols, &mut key_buf, &mut lbl_buf) {
            null_rows += 1;
            continue;
        }
        if let Some((_, cnt)) = counts.get_mut(key_buf.as_str()) {
            *cnt += 1;
        } else {
            counts.insert(key_buf.clone(), (lbl_buf.clone(), 1));
        }
    }

    let mut dup_groups = 0usize;
    let mut dup_rows = 0usize;
    let mut dup_samples: Vec<String> = Vec::new();
    for (_, (lbl, cnt)) in counts {
        if cnt > 1 {
            dup_groups += 1;
            dup_rows += cnt - 1;
            dup_samples.push(lbl);
        }
    }
    dup_samples.sort();
    dup_samples.truncate(MAX_KEY_SAMPLES);

    let is_valid = null_rows == 0 && dup_groups == 0;
    Ok(PkValidationReport {
        table_name: table_name.to_string(),
        pk_cols: pk_names,
        total_rows,
        null_rows,
        dup_groups,
        dup_rows,
        sample_dup_keys: dup_samples,
        is_valid,
    })
}

/// Validates a single or composite foreign key from `child` to `parent`.
///
/// Uses SQL `MATCH SIMPLE` semantics: child rows with any blank key component
/// increment `null_rows` and do not count as orphans. Parent rows with blank
/// key components are excluded from the lookup set.
pub fn validate_foreign_key(
    fk_name_child: &str,
    child: &Grid,
    child_cols: &[usize],
    fk_name_parent: &str,
    parent: &Grid,
    parent_cols: &[usize],
) -> Result<FkValidationReport, RefineError> {
    if child_cols.len() != parent_cols.len() {
        return Err(RefineError::CsvParse(format!(
            "foreign key arity mismatch: child '{fk_name_child}' has {} columns, parent '{fk_name_parent}' has {}",
            child_cols.len(),
            parent_cols.len()
        )));
    }
    let child_names = vld_key_cols(child, child_cols, "foreign key child")?;
    let parent_names = vld_key_cols(parent, parent_cols, "foreign key parent")?;

    let mut key_buf = String::new();
    let mut lbl_buf = String::new();

    let mut parent_keys: HashSet<String> = HashSet::with_capacity(parent.len());
    for row in parent.rows() {
        if encode_row_key(row, parent_cols, &mut key_buf, &mut lbl_buf) {
            parent_keys.insert(key_buf.clone());
        }
    }

    let child_rows = child.len();
    let mut null_rows = 0usize;
    let mut matched_rows = 0usize;
    let mut orphan_rows = 0usize;
    let mut orphan_set: HashSet<String> = HashSet::new();

    for row in child.rows() {
        if !encode_row_key(row, child_cols, &mut key_buf, &mut lbl_buf) {
            null_rows += 1;
        } else if parent_keys.contains(key_buf.as_str()) {
            matched_rows += 1;
        } else {
            orphan_rows += 1;
            if !orphan_set.contains(lbl_buf.as_str()) {
                orphan_set.insert(lbl_buf.clone());
            }
        }
    }

    let mut sample_orphans: Vec<String> = orphan_set.into_iter().collect();
    sample_orphans.sort();
    sample_orphans.truncate(MAX_KEY_SAMPLES);

    let is_valid = orphan_rows == 0;
    Ok(FkValidationReport {
        fk: DbForeignKey {
            child_table: fk_name_child.to_string(),
            child_cols: child_names,
            parent_table: fk_name_parent.to_string(),
            parent_cols: parent_names,
        },
        child_rows,
        null_rows,
        matched_rows,
        orphan_rows,
        sample_orphans,
        is_valid,
    })
}

struct ColKeyStats<'a> {
    table_idx: usize,
    table_name: &'a str,
    col_name: &'a str,
    unique_vals: HashSet<String>,
    is_unique_non_null: bool,
}

/// Discovers single-column foreign-key candidates across `tables`.
///
/// Considers cross-table column pairs where the parent column has at least one
/// value, no blank rows, and all values unique; scores each child column by the
/// fraction of its distinct non-blank values found in the parent column.
/// Results with at least one matched value and `overlap_ratio >= min_overlap`
/// are sorted descending by `overlap_ratio`, then ascending by
/// `(child_table, child_col, parent_table, parent_col)`, and capped at
/// `max_candidates`.
pub fn infer_fk_candidates(
    tables: &[(&str, &Grid)],
    min_overlap: f64,
    max_candidates: usize,
) -> Vec<FkCandidate> {
    if max_candidates == 0 || tables.len() < 2 || min_overlap.is_nan() {
        return Vec::new();
    }
    let threshold = min_overlap.clamp(0.0, 1.0);

    let mut stats: Vec<ColKeyStats<'_>> = Vec::new();
    let mut key_buf = String::new();
    for (table_idx, &(table_name, grid)) in tables.iter().enumerate() {
        let model = grid.column_model();
        for col_idx in 0..model.len() {
            let Ok(col_name) = model.name(col_idx) else {
                continue;
            };
            let mut unique_vals: HashSet<String> = HashSet::new();
            let mut non_blank_cnt = 0usize;
            let mut has_blank = false;
            for row in grid.rows() {
                let Some(cell) = row.get(col_idx) else {
                    has_blank = true;
                    continue;
                };
                if cell.value().is_blank() {
                    has_blank = true;
                    continue;
                }
                non_blank_cnt += 1;
                key_buf.clear();
                push_cell_key(&mut key_buf, cell.value());
                if !unique_vals.contains(key_buf.as_str()) {
                    unique_vals.insert(key_buf.clone());
                }
            }
            let is_unique_non_null =
                !has_blank && !unique_vals.is_empty() && non_blank_cnt == unique_vals.len();
            stats.push(ColKeyStats {
                table_idx,
                table_name,
                col_name,
                unique_vals,
                is_unique_non_null,
            });
        }
    }

    let mut out: Vec<FkCandidate> = Vec::new();
    for child in &stats {
        if child.unique_vals.is_empty() {
            continue;
        }
        let total_unique = child.unique_vals.len();
        for parent in &stats {
            if child.table_idx == parent.table_idx || !parent.is_unique_non_null {
                continue;
            }
            let matched_unique = child
                .unique_vals
                .iter()
                .filter(|val| parent.unique_vals.contains(*val))
                .count();
            if matched_unique == 0 {
                continue;
            }
            let overlap_ratio = matched_unique as f64 / total_unique as f64;
            if overlap_ratio >= threshold {
                out.push(FkCandidate {
                    child_table: child.table_name.to_string(),
                    child_col: child.col_name.to_string(),
                    parent_table: parent.table_name.to_string(),
                    parent_col: parent.col_name.to_string(),
                    matched_unique,
                    total_unique,
                    overlap_ratio,
                });
            }
        }
    }

    out.sort_by(|a, b| {
        b.overlap_ratio
            .total_cmp(&a.overlap_ratio)
            .then_with(|| a.child_table.cmp(&b.child_table))
            .then_with(|| a.child_col.cmp(&b.child_col))
            .then_with(|| a.parent_table.cmp(&b.parent_table))
            .then_with(|| a.parent_col.cmp(&b.parent_col))
    });
    out.truncate(max_candidates);
    out
}

/// Renders a dialect-specific `CREATE TABLE` DDL statement for `summary`.
///
/// Rejects empty, whitespace-only, or NUL-containing identifiers, empty column
/// lists, duplicate column names, and primary-key columns missing from
/// `summary.columns`.
pub fn render_create_table_ddl(
    summary: &DbTableSummary,
    dialect: DbDialect,
) -> Result<String, RefineError> {
    vld_ident(&summary.name, "table")?;
    if summary.columns.is_empty() {
        return Err(RefineError::CsvParse(
            "table summary must have at least one column".to_string(),
        ));
    }

    let mut seen_cols: HashSet<&str> = HashSet::with_capacity(summary.columns.len());
    for col in &summary.columns {
        vld_ident(&col.name, "column")?;
        if !seen_cols.insert(col.name.as_str()) {
            return Err(RefineError::CsvParse(format!(
                "duplicate column '{}' in table '{}'",
                col.name, summary.name
            )));
        }
    }

    let mut seen_pk: HashSet<&str> = HashSet::with_capacity(summary.primary_key.len());
    for pk_name in &summary.primary_key {
        vld_ident(pk_name, "primary key column")?;
        if !seen_cols.contains(pk_name.as_str()) {
            return Err(RefineError::CsvParse(format!(
                "primary key column '{}' missing from table '{}'",
                pk_name, summary.name
            )));
        }
        if !seen_pk.insert(pk_name.as_str()) {
            return Err(RefineError::CsvParse(format!(
                "duplicate primary key column '{}' in table '{}'",
                pk_name, summary.name
            )));
        }
    }

    let mut out = String::with_capacity(summary.columns.len().saturating_mul(24) + 64);
    out.push_str("CREATE TABLE ");
    push_quoted_ident(&mut out, &summary.name, dialect);
    out.push_str(" (");
    for (idx, col) in summary.columns.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        push_quoted_ident(&mut out, &col.name, dialect);
        out.push(' ');
        out.push_str(dialect.type_name(col.col_type));
        if !col.nullable {
            out.push_str(" NOT NULL");
        }
    }
    if !summary.primary_key.is_empty() {
        out.push_str(", PRIMARY KEY (");
        for (idx, pk_name) in summary.primary_key.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            push_quoted_ident(&mut out, pk_name, dialect);
        }
        out.push(')');
    }
    out.push_str(");\n");
    Ok(out)
}

/// Renders bounded batched `INSERT INTO ... VALUES ...;` statements for `grid`.
///
/// String literal escaping is dialect-aware: single quotes are always doubled,
/// backslashes are doubled only for [`DbDialect::MySql`], and NUL bytes are
/// rejected. Non-finite floats become `NULL`. Booleans render as `TRUE`/`FALSE`
/// for DuckDB/Postgres and `1`/`0` for SQLite/MySQL.
pub fn render_table_insert_sql(
    table_name: &str,
    grid: &Grid,
    dialect: DbDialect,
    batch_size: usize,
) -> Result<String, RefineError> {
    vld_ident(table_name, "table")?;
    if batch_size == 0 {
        return Err(RefineError::CsvParse(
            "batch_size must be at least 1".to_string(),
        ));
    }
    let names = grid.column_model().names();
    for col_name in names {
        vld_ident(col_name, "column")?;
    }
    if grid.is_empty() {
        return Ok(String::new());
    }

    let eff_batch = batch_size.min(MAX_BATCH_SIZE);
    let mut prefix = String::with_capacity(names.len().saturating_mul(16) + table_name.len() + 32);
    prefix.push_str("INSERT INTO ");
    push_quoted_ident(&mut prefix, table_name, dialect);
    prefix.push_str(" (");
    for (idx, col_name) in names.iter().enumerate() {
        if idx > 0 {
            prefix.push_str(", ");
        }
        push_quoted_ident(&mut prefix, col_name, dialect);
    }
    prefix.push_str(") VALUES ");

    let col_cnt = names.len();
    let mut out = String::with_capacity(grid.len().saturating_mul(col_cnt.saturating_mul(12) + 4));
    let mut num_buf = String::with_capacity(32);

    for chunk in grid.rows().chunks(eff_batch) {
        out.push_str(&prefix);
        for (row_pos, row) in chunk.iter().enumerate() {
            if row_pos > 0 {
                out.push_str(", ");
            }
            out.push('(');
            for col_idx in 0..col_cnt {
                if col_idx > 0 {
                    out.push_str(", ");
                }
                match row.get(col_idx) {
                    Some(cell) => push_sql_val(&mut out, cell.value(), dialect, &mut num_buf)?,
                    None => out.push_str("NULL"),
                }
            }
            out.push(')');
        }
        out.push_str(";\n");
    }
    Ok(out)
}

/// Summarizes a table and renders its `CREATE TABLE` DDL followed by batched
/// `INSERT` statements for `target`.
pub fn convert_table_ddl_and_data(
    table_name: &str,
    grid: &Grid,
    pk_cols: &[String],
    target: DbDialect,
    batch_size: usize,
) -> Result<String, RefineError> {
    let summary = summarize_table(table_name, grid, pk_cols)?;
    let mut sql = render_create_table_ddl(&summary, target)?;
    let inserts = render_table_insert_sql(table_name, grid, target, batch_size)?;
    if !inserts.is_empty() {
        sql.push_str(&inserts);
    }
    Ok(sql)
}

fn vld_col_idx(grid: &Grid, col: usize) -> Result<(), RefineError> {
    let len = grid.column_model().len();
    if col >= len {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len });
    }
    Ok(())
}

fn vld_ident(name: &str, kind: &str) -> Result<(), RefineError> {
    if name.is_empty() || name.trim().is_empty() {
        return Err(RefineError::CsvParse(format!(
            "{kind} identifier must not be empty"
        )));
    }
    if name.as_bytes().contains(&0) {
        return Err(RefineError::CsvParse(format!(
            "{kind} identifier must not contain a NUL byte"
        )));
    }
    Ok(())
}

fn vld_key_cols(grid: &Grid, cols: &[usize], kind: &str) -> Result<Vec<String>, RefineError> {
    if cols.is_empty() {
        return Err(RefineError::CsvParse(format!(
            "{kind} requires at least one column"
        )));
    }
    let model = grid.column_model();
    let mut seen: HashSet<usize> = HashSet::with_capacity(cols.len());
    let mut names = Vec::with_capacity(cols.len());
    for &col_idx in cols {
        vld_col_idx(grid, col_idx)?;
        if !seen.insert(col_idx) {
            return Err(RefineError::CsvParse(format!(
                "duplicate column index {col_idx} in {kind}"
            )));
        }
        names.push(model.name(col_idx)?.to_string());
    }
    Ok(names)
}

fn is_integral_f64(num: f64) -> bool {
    num.is_finite() && num.fract() == 0.0 && (I64_MIN_F64..I64_MAX_EXCL_F64).contains(&num)
}

fn cell_col_type(val: &CellValue) -> Option<DbColType> {
    match val {
        CellValue::Null => None,
        CellValue::Number(num) => {
            if is_integral_f64(*num) {
                Some(DbColType::Integer)
            } else {
                Some(DbColType::Double)
            }
        }
        CellValue::Boolean(_) => Some(DbColType::Boolean),
        CellValue::Date(_) => Some(DbColType::Timestamp),
        CellValue::String(_) | CellValue::Error(_) => Some(DbColType::Text),
    }
}

fn merge_col_type(cur: Option<DbColType>, next: DbColType) -> DbColType {
    match cur {
        None => next,
        Some(prev) if prev == next => prev,
        Some(DbColType::Integer) if next == DbColType::Double => DbColType::Double,
        Some(DbColType::Double) if next == DbColType::Integer => DbColType::Double,
        Some(_) => DbColType::Text,
    }
}

fn scan_col_schema(grid: &Grid, col: usize) -> (DbColType, bool) {
    if grid.is_empty() {
        return (DbColType::Text, true);
    }
    let mut cur: Option<DbColType> = None;
    let mut has_null = false;
    for row in grid.rows() {
        let val = match row.get(col) {
            Some(cell) => cell.value(),
            None => {
                has_null = true;
                continue;
            }
        };
        if val.is_null() {
            has_null = true;
            continue;
        }
        if let Some(next) = cell_col_type(val) {
            cur = Some(merge_col_type(cur, next));
            if cur == Some(DbColType::Text) && has_null {
                break;
            }
        }
    }
    (cur.unwrap_or(DbColType::Text), has_null)
}

/// Appends a collision-free canonical key representation for a single cell.
fn push_cell_key(out: &mut String, val: &CellValue) {
    match val {
        CellValue::Null => {}
        CellValue::String(txt) | CellValue::Date(txt) => out.push_str(txt),
        CellValue::Number(num) => {
            if *num == 0.0 {
                out.push('0');
            } else {
                let _ = write!(out, "{num}");
            }
        }
        CellValue::Boolean(flag) => out.push_str(if *flag { "true" } else { "false" }),
        CellValue::Error(msg) => {
            out.push_str("\0err:");
            out.push_str(msg);
        }
    }
}

/// Encodes a row's key columns into a length-prefixed collision-free internal
/// key (`key_buf`) and a human-readable label (`lbl_buf`). Returns `false` if
/// any key column is missing or blank.
fn encode_row_key(
    row: &crate::row::Row,
    cols: &[usize],
    key_buf: &mut String,
    lbl_buf: &mut String,
) -> bool {
    key_buf.clear();
    lbl_buf.clear();
    let mut cell_tmp = String::new();
    for (pos, &col_idx) in cols.iter().enumerate() {
        let Some(cell) = row.get(col_idx) else {
            return false;
        };
        let val = cell.value();
        if val.is_blank() {
            return false;
        }
        cell_tmp.clear();
        push_cell_key(&mut cell_tmp, val);
        let _ = write!(key_buf, "{}:", cell_tmp.len());
        key_buf.push_str(&cell_tmp);
        if pos > 0 {
            lbl_buf.push_str(" | ");
        }
        if let CellValue::Error(msg) = val {
            lbl_buf.push_str("ERROR(");
            lbl_buf.push_str(msg);
            lbl_buf.push(')');
        } else {
            lbl_buf.push_str(&cell_tmp);
        }
    }
    true
}

fn push_quoted_ident(out: &mut String, name: &str, dialect: DbDialect) {
    let (quote_byte, quote_ch, esc) = match dialect {
        DbDialect::MySql => (b'`', '`', "``"),
        DbDialect::DuckDb | DbDialect::Sqlite | DbDialect::Postgres => (b'"', '"', "\"\""),
    };
    out.push(quote_ch);
    let bytes = name.as_bytes();
    let mut start = 0usize;
    for (idx, &byte) in bytes.iter().enumerate() {
        if byte == quote_byte {
            if start < idx {
                out.push_str(&name[start..idx]);
            }
            out.push_str(esc);
            start = idx + 1;
        }
    }
    if start < bytes.len() {
        out.push_str(&name[start..]);
    }
    out.push(quote_ch);
}

fn push_sql_str(out: &mut String, txt: &str, dialect: DbDialect) -> Result<(), RefineError> {
    if txt.as_bytes().contains(&0) {
        return Err(RefineError::CsvParse(
            "SQL string literal contains a NUL byte".to_string(),
        ));
    }
    let esc_backslash = matches!(dialect, DbDialect::MySql);
    out.push('\'');
    let bytes = txt.as_bytes();
    let mut start = 0usize;
    for (idx, &byte) in bytes.iter().enumerate() {
        let esc: Option<&str> = match byte {
            b'\'' => Some("''"),
            b'\\' if esc_backslash => Some("\\\\"),
            _ => None,
        };
        if let Some(rep) = esc {
            if start < idx {
                out.push_str(&txt[start..idx]);
            }
            out.push_str(rep);
            start = idx + 1;
        }
    }
    if start < bytes.len() {
        out.push_str(&txt[start..]);
    }
    out.push('\'');
    Ok(())
}

fn push_sql_val(
    out: &mut String,
    val: &CellValue,
    dialect: DbDialect,
    num_buf: &mut String,
) -> Result<(), RefineError> {
    match val {
        CellValue::Null => out.push_str("NULL"),
        CellValue::String(txt) | CellValue::Date(txt) | CellValue::Error(txt) => {
            push_sql_str(out, txt, dialect)?;
        }
        CellValue::Number(num) if num.is_finite() => {
            if *num == 0.0 {
                out.push('0');
            } else {
                num_buf.clear();
                let _ = write!(num_buf, "{num}");
                out.push_str(num_buf);
            }
        }
        CellValue::Number(_) => out.push_str("NULL"),
        CellValue::Boolean(flag) => {
            let lit = match (dialect, *flag) {
                (DbDialect::Sqlite | DbDialect::MySql, true) => "1",
                (DbDialect::Sqlite | DbDialect::MySql, false) => "0",
                (DbDialect::DuckDb | DbDialect::Postgres, true) => "TRUE",
                (DbDialect::DuckDb | DbDialect::Postgres, false) => "FALSE",
            };
            out.push_str(lit);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;

    fn mk_grid(cols: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let model = ColumnModel::new(cols.iter().map(|s| (*s).to_string()).collect()).unwrap();
        let grid_rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(model, grid_rows).unwrap()
    }

    // Parse dialect names, aliases, and reject unknown inputs.
    #[test]
    fn dialect_parse_and_roundtrip() {
        assert_eq!(DbDialect::parse("duckdb").unwrap(), DbDialect::DuckDb);
        assert_eq!(DbDialect::parse("Duck").unwrap(), DbDialect::DuckDb);
        assert_eq!(DbDialect::parse("sqlite3").unwrap(), DbDialect::Sqlite);
        assert_eq!(DbDialect::parse("POSTGRESQL").unwrap(), DbDialect::Postgres);
        assert_eq!(DbDialect::parse("pg").unwrap(), DbDialect::Postgres);
        assert_eq!(DbDialect::parse("mariadb").unwrap(), DbDialect::MySql);
        assert_eq!(DbDialect::DuckDb.as_str(), "duckdb");
        assert_eq!(DbDialect::Sqlite.as_str(), "sqlite");
        assert_eq!(DbDialect::Postgres.as_str(), "postgres");
        assert_eq!(DbDialect::MySql.as_str(), "mysql");
        assert!(DbDialect::parse("oracle").is_err());
    }

    // Infer integer, double, boolean, timestamp, text, and mixed columns.
    #[test]
    fn infer_col_type_variants() {
        let g = mk_grid(
            &["i", "d", "b", "ts", "mix", "empty"],
            vec![
                vec![
                    CellValue::number(1.0),
                    CellValue::number(1.0),
                    CellValue::boolean(true),
                    CellValue::date("2026-01-01T00:00:00Z").unwrap(),
                    CellValue::number(1.0),
                    CellValue::Null,
                ],
                vec![
                    CellValue::Null,
                    CellValue::number(2.5),
                    CellValue::boolean(false),
                    CellValue::Null,
                    CellValue::boolean(true),
                    CellValue::Null,
                ],
            ],
        );
        assert_eq!(infer_col_type(&g, 0).unwrap(), DbColType::Integer);
        assert_eq!(infer_col_type(&g, 1).unwrap(), DbColType::Double);
        assert_eq!(infer_col_type(&g, 2).unwrap(), DbColType::Boolean);
        assert_eq!(infer_col_type(&g, 3).unwrap(), DbColType::Timestamp);
        assert_eq!(infer_col_type(&g, 4).unwrap(), DbColType::Text);
        assert_eq!(infer_col_type(&g, 5).unwrap(), DbColType::Text);
        assert!(matches!(
            infer_col_type(&g, 99),
            Err(RefineError::ColumnIndexOutOfBounds { index: 99, len: 6 })
        ));
    }

    // Non-finite float widens numeric column inference to Double.
    #[test]
    fn infer_col_type_nonfinite_double() {
        let g = mk_grid(
            &["x"],
            vec![
                vec![CellValue::number(1.0)],
                vec![CellValue::number(f64::NAN)],
            ],
        );
        assert_eq!(infer_col_type(&g, 0).unwrap(), DbColType::Double);
    }

    // Empty grid summary defaults columns to nullable Text.
    #[test]
    fn summarize_empty_grid_nullable() {
        let g = mk_grid(&["id", "name"], vec![]);
        let sum = summarize_table("items", &g, &["id".to_string()]).unwrap();
        assert_eq!(sum.row_count, 0);
        assert_eq!(sum.columns[0].col_type, DbColType::Text);
        assert!(sum.columns[0].nullable);
        assert!(summarize_table("items", &g, &["missing".to_string()]).is_err());
    }

    // Valid unique non-null primary key passes validation.
    #[test]
    fn pk_valid_single_col() {
        let g = mk_grid(
            &["id"],
            vec![
                vec![CellValue::number(1.0)],
                vec![CellValue::number(2.0)],
                vec![CellValue::number(3.0)],
            ],
        );
        let rep = validate_primary_key("t", &g, &[0]).unwrap();
        assert!(rep.is_valid);
        assert_eq!(rep.total_rows, 3);
        assert_eq!(rep.null_rows, 0);
        assert_eq!(rep.dup_groups, 0);
        assert_eq!(rep.dup_rows, 0);
        assert!(rep.sample_dup_keys.is_empty());
    }

    // Null/blank rows and duplicates invalidate a primary key.
    #[test]
    fn pk_null_and_dup_detected() {
        let g = mk_grid(
            &["id"],
            vec![
                vec![CellValue::string("A")],
                vec![CellValue::string("A")],
                vec![CellValue::string("A")],
                vec![CellValue::string("B")],
                vec![CellValue::string("B")],
                vec![CellValue::Null],
                vec![CellValue::string("")],
            ],
        );
        let rep = validate_primary_key("t", &g, &[0]).unwrap();
        assert!(!rep.is_valid);
        assert_eq!(rep.total_rows, 7);
        assert_eq!(rep.null_rows, 2);
        assert_eq!(rep.dup_groups, 2);
        assert_eq!(rep.dup_rows, 3);
        assert_eq!(rep.sample_dup_keys, vec!["A".to_string(), "B".to_string()]);
    }

    // Composite PK distinguishes delimiter-ambiguous tuples properly.
    #[test]
    fn pk_composite_no_collision() {
        let g = mk_grid(
            &["a", "b"],
            vec![
                vec![CellValue::string("x|y"), CellValue::string("z")],
                vec![CellValue::string("x"), CellValue::string("y|z")],
            ],
        );
        let rep = validate_primary_key("t", &g, &[0, 1]).unwrap();
        assert!(rep.is_valid);
        assert_eq!(rep.dup_groups, 0);
    }

    // Duplicate composite PK reports pipe-joined sample key.
    #[test]
    fn pk_composite_dup_reported() {
        let g = mk_grid(
            &["org", "seq"],
            vec![
                vec![CellValue::string("acme"), CellValue::number(1.0)],
                vec![CellValue::string("acme"), CellValue::number(1.0)],
            ],
        );
        let rep = validate_primary_key("t", &g, &[0, 1]).unwrap();
        assert!(!rep.is_valid);
        assert_eq!(rep.dup_groups, 1);
        assert_eq!(rep.dup_rows, 1);
        assert_eq!(rep.sample_dup_keys, vec!["acme | 1".to_string()]);
    }

    // PK duplicate samples are capped at MAX_KEY_SAMPLES (20).
    #[test]
    fn pk_dup_samples_capped_at_20() {
        let mut rows = Vec::new();
        for idx in 0..25 {
            rows.push(vec![CellValue::string(format!("k{idx:02}"))]);
            rows.push(vec![CellValue::string(format!("k{idx:02}"))]);
        }
        let g = mk_grid(&["id"], rows);
        let rep = validate_primary_key("t", &g, &[0]).unwrap();
        assert_eq!(rep.dup_groups, 25);
        assert_eq!(rep.sample_dup_keys.len(), MAX_KEY_SAMPLES);
    }

    // Empty and duplicate PK column indices are rejected.
    #[test]
    fn pk_invalid_col_specs_err() {
        let g = mk_grid(&["a"], vec![vec![CellValue::string("1")]]);
        assert!(validate_primary_key("t", &g, &[]).is_err());
        assert!(validate_primary_key("t", &g, &[0, 0]).is_err());
        assert!(matches!(
            validate_primary_key("t", &g, &[5]),
            Err(RefineError::ColumnIndexOutOfBounds { index: 5, len: 1 })
        ));
    }

    // Valid FK with nulls passes with accurate match/null counts.
    #[test]
    fn fk_valid_with_nulls() {
        let parent = mk_grid(
            &["id"],
            vec![vec![CellValue::number(1.0)], vec![CellValue::number(2.0)]],
        );
        let child = mk_grid(
            &["pid"],
            vec![
                vec![CellValue::string("1")],
                vec![CellValue::number(2.0)],
                vec![CellValue::Null],
            ],
        );
        let rep = validate_foreign_key("orders", &child, &[0], "users", &parent, &[0]).unwrap();
        assert!(rep.is_valid);
        assert_eq!(rep.child_rows, 3);
        assert_eq!(rep.null_rows, 1);
        assert_eq!(rep.matched_rows, 2);
        assert_eq!(rep.orphan_rows, 0);
        assert!(rep.sample_orphans.is_empty());
    }

    // Orphan FK values fail validation and populate sample_orphans.
    #[test]
    fn fk_orphans_detected() {
        let parent = mk_grid(&["id"], vec![vec![CellValue::string("u1")]]);
        let child = mk_grid(
            &["uid"],
            vec![
                vec![CellValue::string("u1")],
                vec![CellValue::string("u9")],
                vec![CellValue::string("u9")],
                vec![CellValue::string("u2")],
            ],
        );
        let rep = validate_foreign_key("orders", &child, &[0], "users", &parent, &[0]).unwrap();
        assert!(!rep.is_valid);
        assert_eq!(rep.matched_rows, 1);
        assert_eq!(rep.orphan_rows, 3);
        assert_eq!(rep.sample_orphans, vec!["u2".to_string(), "u9".to_string()]);
    }

    // Composite FK validates multi-column tuple membership.
    #[test]
    fn fk_composite_matched_and_orphan() {
        let parent = mk_grid(
            &["tenant", "code"],
            vec![
                vec![CellValue::string("t1"), CellValue::string("A")],
                vec![CellValue::string("t1"), CellValue::string("B")],
            ],
        );
        let child = mk_grid(
            &["t", "c"],
            vec![
                vec![CellValue::string("t1"), CellValue::string("A")],
                vec![CellValue::string("t2"), CellValue::string("A")],
                vec![CellValue::string("t1"), CellValue::Null],
            ],
        );
        let rep = validate_foreign_key("c", &child, &[0, 1], "p", &parent, &[0, 1]).unwrap();
        assert!(!rep.is_valid);
        assert_eq!(rep.matched_rows, 1);
        assert_eq!(rep.null_rows, 1);
        assert_eq!(rep.orphan_rows, 1);
        assert_eq!(rep.sample_orphans, vec!["t2 | A".to_string()]);
    }

    // FK arity mismatch returns an error.
    #[test]
    fn fk_arity_mismatch_err() {
        let p = mk_grid(&["a", "b"], vec![]);
        let c = mk_grid(&["x"], vec![]);
        assert!(validate_foreign_key("c", &c, &[0], "p", &p, &[0, 1]).is_err());
    }

    // FK inference ranks unique parent overlap descending with tiebreaks.
    #[test]
    fn infer_fk_candidates_ranked() {
        let users = mk_grid(
            &["id", "city"],
            vec![
                vec![CellValue::number(1.0), CellValue::string("NY")],
                vec![CellValue::number(2.0), CellValue::string("NY")],
            ],
        );
        let orders = mk_grid(
            &["oid", "user_id"],
            vec![
                vec![CellValue::number(10.0), CellValue::string("1")],
                vec![CellValue::number(11.0), CellValue::string("2")],
                vec![CellValue::number(12.0), CellValue::string("1")],
            ],
        );
        let cands = infer_fk_candidates(&[("users", &users), ("orders", &orders)], 0.8, 10);
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].child_table, "orders");
        assert_eq!(cands[0].child_col, "user_id");
        assert_eq!(cands[0].parent_table, "users");
        assert_eq!(cands[0].parent_col, "id");
        assert_eq!(cands[0].matched_unique, 2);
        assert_eq!(cands[0].total_unique, 2);
        assert!((cands[0].overlap_ratio - 1.0).abs() < 1e-12);
    }

    // DDL quotes identifiers and maps types across all 4 dialects.
    #[test]
    fn ddl_quoting_all_four_dialects() {
        let sum = DbTableSummary {
            name: "my\"`tbl".to_string(),
            row_count: 1,
            columns: vec![
                DbColSpec {
                    name: "id".to_string(),
                    col_type: DbColType::Integer,
                    nullable: false,
                },
                DbColSpec {
                    name: "ok".to_string(),
                    col_type: DbColType::Boolean,
                    nullable: true,
                },
                DbColSpec {
                    name: "at".to_string(),
                    col_type: DbColType::Timestamp,
                    nullable: true,
                },
            ],
            primary_key: vec!["id".to_string()],
        };
        assert_eq!(
            render_create_table_ddl(&sum, DbDialect::DuckDb).unwrap(),
            "CREATE TABLE \"my\"\"`tbl\" (\"id\" BIGINT NOT NULL, \"ok\" BOOLEAN, \"at\" TIMESTAMP, PRIMARY KEY (\"id\"));\n"
        );
        assert_eq!(
            render_create_table_ddl(&sum, DbDialect::Sqlite).unwrap(),
            "CREATE TABLE \"my\"\"`tbl\" (\"id\" INTEGER NOT NULL, \"ok\" INTEGER, \"at\" TEXT, PRIMARY KEY (\"id\"));\n"
        );
        assert_eq!(
            render_create_table_ddl(&sum, DbDialect::Postgres).unwrap(),
            "CREATE TABLE \"my\"\"`tbl\" (\"id\" BIGINT NOT NULL, \"ok\" BOOLEAN, \"at\" TIMESTAMPTZ, PRIMARY KEY (\"id\"));\n"
        );
        assert_eq!(
            render_create_table_ddl(&sum, DbDialect::MySql).unwrap(),
            "CREATE TABLE `my\"``tbl` (`id` BIGINT NOT NULL, `ok` TINYINT(1), `at` DATETIME, PRIMARY KEY (`id`));\n"
        );
    }

    // DDL rejects empty, whitespace, and NUL identifiers.
    #[test]
    fn ddl_rejects_bad_idents() {
        let empty_tbl = DbTableSummary {
            name: "   ".to_string(),
            row_count: 0,
            columns: vec![DbColSpec {
                name: "id".to_string(),
                col_type: DbColType::Integer,
                nullable: false,
            }],
            primary_key: vec![],
        };
        assert!(render_create_table_ddl(&empty_tbl, DbDialect::Sqlite).is_err());

        let nul_col = DbTableSummary {
            name: "t".to_string(),
            row_count: 0,
            columns: vec![DbColSpec {
                name: "a\0b".to_string(),
                col_type: DbColType::Text,
                nullable: true,
            }],
            primary_key: vec![],
        };
        assert!(render_create_table_ddl(&nul_col, DbDialect::Postgres).is_err());
    }

    // INSERT batches rows, escapes quotes/backslashes, handles NaN and bools.
    #[test]
    fn insert_escaping_and_batching() {
        let g = mk_grid(
            &["txt", "num", "ok"],
            vec![
                vec![
                    CellValue::string("O'Brien\\x"),
                    CellValue::number(f64::NAN),
                    CellValue::boolean(true),
                ],
                vec![
                    CellValue::Null,
                    CellValue::number(-0.0),
                    CellValue::boolean(false),
                ],
            ],
        );
        let pg = render_table_insert_sql("t", &g, DbDialect::Postgres, 1).unwrap();
        assert_eq!(
            pg,
            "INSERT INTO \"t\" (\"txt\", \"num\", \"ok\") VALUES ('O''Brien\\x', NULL, TRUE);\n\
             INSERT INTO \"t\" (\"txt\", \"num\", \"ok\") VALUES (NULL, 0, FALSE);\n"
        );
        let my = render_table_insert_sql("t", &g, DbDialect::MySql, 2).unwrap();
        assert_eq!(
            my,
            "INSERT INTO `t` (`txt`, `num`, `ok`) VALUES ('O''Brien\\\\x', NULL, 1), (NULL, 0, 0);\n"
        );
        let sq = render_table_insert_sql("t", &g, DbDialect::Sqlite, 10).unwrap();
        assert_eq!(
            sq,
            "INSERT INTO \"t\" (\"txt\", \"num\", \"ok\") VALUES ('O''Brien\\x', NULL, 1), (NULL, 0, 0);\n"
        );
    }

    // INSERT rejects NUL bytes in strings and zero batch_size.
    #[test]
    fn insert_rejects_nul_and_zero_batch() {
        let g = mk_grid(&["s"], vec![vec![CellValue::string("bad\0str")]]);
        assert!(render_table_insert_sql("t", &g, DbDialect::DuckDb, 10).is_err());
        assert!(render_table_insert_sql("t", &g, DbDialect::DuckDb, 0).is_err());
    }

    // End-to-end table conversion emits CREATE TABLE then batched INSERTs.
    #[test]
    fn convert_ddl_and_data_combined() {
        let g = mk_grid(
            &["id", "flag"],
            vec![
                vec![CellValue::number(1.0), CellValue::boolean(true)],
                vec![CellValue::number(2.0), CellValue::boolean(false)],
            ],
        );
        let out =
            convert_table_ddl_and_data("items", &g, &["id".to_string()], DbDialect::DuckDb, 100)
                .unwrap();
        assert_eq!(
            out,
            "CREATE TABLE \"items\" (\"id\" BIGINT NOT NULL, \"flag\" BOOLEAN NOT NULL, PRIMARY KEY (\"id\"));\n\
             INSERT INTO \"items\" (\"id\", \"flag\") VALUES (1, TRUE), (2, FALSE);\n"
        );
    }
}
