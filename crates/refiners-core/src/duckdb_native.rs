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
pub const MAX_VARIANT_ROWS: usize = 100_000;
pub const MAX_VARIANT_BYTES: usize = 64 * 1024 * 1024;
pub const DEFAULT_SQL_QUERY_TIMEOUT: Duration = Duration::from_secs(10);
const RESTRICTED_MAX_MEMORY: &str = "256MB";
const RESTRICTED_MAX_TEMP_DIR_SIZE: &str = "256MB";

pub fn validate_read_only_query(sql: &str) -> Result<(), RefineError> {
    if sql.len() > MAX_SQL_QUERY_BYTES {
        return Err(RefineError::ArrowIpc(format!(
            "SQL query exceeds the {MAX_SQL_QUERY_BYTES}-byte limit"
        )));
    }
    let dialect = sqlparser::dialect::GenericDialect {};
    let statements = match sqlparser::parser::Parser::parse_sql(&dialect, sql) {
        Ok(stmts) => stmts,
        Err(orig_err) => {
            let Some(norm_sql) = norm_nearest_join_sql(sql) else {
                return Err(RefineError::ArrowIpc(format!(
                    "duckdb SQL parse: {orig_err}"
                )));
            };
            sqlparser::parser::Parser::parse_sql(&dialect, &norm_sql)
                .map_err(|e| RefineError::ArrowIpc(format!("duckdb SQL parse: {e}")))?
        }
    };
    if statements.len() != 1 {
        return Err(RefineError::ArrowIpc(
            "only one read-only SELECT/WITH/VALUES query is allowed".to_string(),
        ));
    }
    match statements.first() {
        Some(sqlparser::ast::Statement::Query(query)) => {
            vld_ro_query_ast(query)?;
            Ok(())
        }
        _ => Err(RefineError::ArrowIpc(
            "only one read-only SELECT/WITH/VALUES query is allowed".to_string(),
        )),
    }
}

/// Recursively rejects write statements and `SELECT ... INTO` embedded
/// anywhere in the query AST (CTEs, `SELECT` projections, `WHERE`, `HAVING`,
/// `QUALIFY`, `JOIN ON`, `GROUP BY`, `ORDER BY`, and table-function args).
fn vld_ro_query_ast(query: &sqlparser::ast::Query) -> Result<(), RefineError> {
    if let Some(with) = &query.with {
        for cte in &with.cte_tables {
            vld_ro_query_ast(&cte.query)?;
        }
    }
    vld_ro_set_expr(&query.body)?;
    if let Some(order_by) = &query.order_by {
        if let sqlparser::ast::OrderByKind::Expressions(exprs) = &order_by.kind {
            for oe in exprs {
                vld_ro_expr(&oe.expr)?;
            }
        }
    }
    if let Some(limit_clause) = &query.limit_clause {
        match limit_clause {
            sqlparser::ast::LimitClause::LimitOffset { limit, offset, .. } => {
                if let Some(l) = limit {
                    vld_ro_expr(l)?;
                }
                if let Some(o) = offset {
                    vld_ro_expr(&o.value)?;
                }
            }
            sqlparser::ast::LimitClause::OffsetCommaLimit { offset, limit } => {
                vld_ro_expr(offset)?;
                vld_ro_expr(limit)?;
            }
        }
    }
    if let Some(fetch) = &query.fetch {
        if let Some(q) = &fetch.quantity {
            vld_ro_expr(q)?;
        }
    }
    Ok(())
}

fn vld_ro_set_expr(body: &sqlparser::ast::SetExpr) -> Result<(), RefineError> {
    use sqlparser::ast::SetExpr;
    match body {
        SetExpr::Select(sel) => vld_ro_select(sel),
        SetExpr::Query(q) => vld_ro_query_ast(q),
        SetExpr::SetOperation { left, right, .. } => {
            vld_ro_set_expr(left)?;
            vld_ro_set_expr(right)
        }
        SetExpr::Values(vals) => {
            for row in &vals.rows {
                for expr in &row.content {
                    vld_ro_expr(expr)?;
                }
            }
            Ok(())
        }
        SetExpr::Insert(_) | SetExpr::Update(_) | SetExpr::Delete(_) | SetExpr::Merge(_) => {
            Err(RefineError::ArrowIpc(
                "only one read-only SELECT/WITH/VALUES query is allowed".to_string(),
            ))
        }
        SetExpr::Table(_) => Ok(()),
    }
}

fn vld_ro_select(sel: &sqlparser::ast::Select) -> Result<(), RefineError> {
    use sqlparser::ast::{GroupByExpr, SelectItem, SelectItemQualifiedWildcardKind};
    if sel.into.is_some() {
        return Err(RefineError::ArrowIpc(
            "SELECT ... INTO is not allowed in read-only queries".to_string(),
        ));
    }
    for item in &sel.projection {
        match item {
            SelectItem::UnnamedExpr(e)
            | SelectItem::ExprWithAlias { expr: e, .. }
            | SelectItem::ExprWithAliases { expr: e, .. } => {
                vld_ro_expr(e)?;
            }
            SelectItem::QualifiedWildcard(SelectItemQualifiedWildcardKind::Expr(e), _) => {
                vld_ro_expr(e)?;
            }
            SelectItem::QualifiedWildcard(SelectItemQualifiedWildcardKind::ObjectName(_), _)
            | SelectItem::Wildcard(_) => {}
        }
    }
    for twj in &sel.from {
        vld_ro_table_factor(&twj.relation)?;
        for join in &twj.joins {
            vld_ro_table_factor(&join.relation)?;
            let constraint = match &join.join_operator {
                sqlparser::ast::JoinOperator::Join(c)
                | sqlparser::ast::JoinOperator::Inner(c)
                | sqlparser::ast::JoinOperator::Left(c)
                | sqlparser::ast::JoinOperator::LeftOuter(c)
                | sqlparser::ast::JoinOperator::Right(c)
                | sqlparser::ast::JoinOperator::RightOuter(c)
                | sqlparser::ast::JoinOperator::FullOuter(c)
                | sqlparser::ast::JoinOperator::Semi(c)
                | sqlparser::ast::JoinOperator::LeftSemi(c)
                | sqlparser::ast::JoinOperator::RightSemi(c)
                | sqlparser::ast::JoinOperator::Anti(c)
                | sqlparser::ast::JoinOperator::LeftAnti(c)
                | sqlparser::ast::JoinOperator::RightAnti(c) => Some(c),
                _ => None,
            };
            if let Some(sqlparser::ast::JoinConstraint::On(e)) = constraint {
                vld_ro_expr(e)?;
            }
        }
    }
    if let Some(e) = &sel.prewhere {
        vld_ro_expr(e)?;
    }
    if let Some(e) = &sel.selection {
        vld_ro_expr(e)?;
    }
    if let GroupByExpr::Expressions(exprs, _) = &sel.group_by {
        for e in exprs {
            vld_ro_expr(e)?;
        }
    }
    if let Some(e) = &sel.having {
        vld_ro_expr(e)?;
    }
    if let Some(e) = &sel.qualify {
        vld_ro_expr(e)?;
    }
    Ok(())
}

fn vld_ro_table_factor(tf: &sqlparser::ast::TableFactor) -> Result<(), RefineError> {
    use sqlparser::ast::TableFactor;
    match tf {
        TableFactor::Derived { subquery, .. } => vld_ro_query_ast(subquery),
        TableFactor::Table { args: Some(a), .. } => {
            for arg in &a.args {
                vld_ro_fn_arg(arg)?;
            }
            Ok(())
        }
        TableFactor::TableFunction { expr, .. } => vld_ro_expr(expr),
        TableFactor::UNNEST { array_exprs, .. } => {
            for e in array_exprs {
                vld_ro_expr(e)?;
            }
            Ok(())
        }
        TableFactor::NestedJoin {
            table_with_joins, ..
        } => {
            vld_ro_table_factor(&table_with_joins.relation)?;
            for join in &table_with_joins.joins {
                vld_ro_table_factor(&join.relation)?;
            }
            Ok(())
        }
        TableFactor::Pivot { table, .. } | TableFactor::Unpivot { table, .. } => {
            vld_ro_table_factor(table)
        }
        _ => Ok(()),
    }
}

fn vld_ro_fn_arg(arg: &sqlparser::ast::FunctionArg) -> Result<(), RefineError> {
    use sqlparser::ast::{FunctionArg, FunctionArgExpr};
    let check_val = |v: &FunctionArgExpr| -> Result<(), RefineError> {
        if let FunctionArgExpr::Expr(e) = v {
            vld_ro_expr(e)?;
        }
        Ok(())
    };
    match arg {
        FunctionArg::Named { arg, .. } | FunctionArg::Unnamed(arg) => check_val(arg),
        FunctionArg::ExprNamed { name, arg, .. } => {
            vld_ro_expr(name)?;
            check_val(arg)
        }
    }
}

fn vld_ro_expr(expr: &sqlparser::ast::Expr) -> Result<(), RefineError> {
    use sqlparser::ast::{Expr, FunctionArguments, WindowType};
    match expr {
        Expr::Subquery(q) | Expr::Exists { subquery: q, .. } => vld_ro_query_ast(q),
        Expr::InSubquery { expr, subquery, .. } => {
            vld_ro_expr(expr)?;
            vld_ro_query_ast(subquery)
        }
        Expr::BinaryOp { left, right, .. }
        | Expr::AnyOp { left, right, .. }
        | Expr::AllOp { left, right, .. } => {
            vld_ro_expr(left)?;
            vld_ro_expr(right)
        }
        Expr::UnaryOp { expr: e, .. }
        | Expr::Nested(e)
        | Expr::IsNull(e)
        | Expr::IsNotNull(e)
        | Expr::IsTrue(e)
        | Expr::IsNotTrue(e)
        | Expr::IsFalse(e)
        | Expr::IsNotFalse(e)
        | Expr::IsUnknown(e)
        | Expr::IsNotUnknown(e)
        | Expr::Cast { expr: e, .. }
        | Expr::Extract { expr: e, .. }
        | Expr::Ceil { expr: e, .. }
        | Expr::Floor { expr: e, .. }
        | Expr::JsonAccess { value: e, .. } => vld_ro_expr(e),
        Expr::IsDistinctFrom(a, b) | Expr::IsNotDistinctFrom(a, b) => {
            vld_ro_expr(a)?;
            vld_ro_expr(b)
        }
        Expr::Between {
            expr, low, high, ..
        } => {
            vld_ro_expr(expr)?;
            vld_ro_expr(low)?;
            vld_ro_expr(high)
        }
        Expr::InList { expr, list, .. } => {
            vld_ro_expr(expr)?;
            for item in list {
                vld_ro_expr(item)?;
            }
            Ok(())
        }
        Expr::Like { expr, pattern, .. }
        | Expr::ILike { expr, pattern, .. }
        | Expr::SimilarTo { expr, pattern, .. }
        | Expr::RLike { expr, pattern, .. } => {
            vld_ro_expr(expr)?;
            vld_ro_expr(pattern)
        }
        Expr::Case {
            operand,
            conditions,
            else_result,
            ..
        } => {
            if let Some(op) = operand {
                vld_ro_expr(op)?;
            }
            for cw in conditions {
                vld_ro_expr(&cw.condition)?;
                vld_ro_expr(&cw.result)?;
            }
            if let Some(el) = else_result {
                vld_ro_expr(el)?;
            }
            Ok(())
        }
        Expr::Function(f) => {
            match &f.args {
                FunctionArguments::Subquery(q) => vld_ro_query_ast(q)?,
                FunctionArguments::List(list) => {
                    for arg in &list.args {
                        vld_ro_fn_arg(arg)?;
                    }
                }
                FunctionArguments::None => {}
            }
            if let Some(filter) = &f.filter {
                vld_ro_expr(filter)?;
            }
            if let Some(WindowType::WindowSpec(spec)) = &f.over {
                for e in &spec.partition_by {
                    vld_ro_expr(e)?;
                }
                for oe in &spec.order_by {
                    vld_ro_expr(&oe.expr)?;
                }
            }
            Ok(())
        }
        Expr::Tuple(exprs) => {
            for e in exprs {
                vld_ro_expr(e)?;
            }
            Ok(())
        }
        Expr::Array(arr) => {
            for e in &arr.elem {
                vld_ro_expr(e)?;
            }
            Ok(())
        }
        Expr::GroupingSets(sets) | Expr::Cube(sets) | Expr::Rollup(sets) => {
            for set in sets {
                for e in set {
                    vld_ro_expr(e)?;
                }
            }
            Ok(())
        }
        Expr::Substring {
            expr,
            substring_from,
            substring_for,
            ..
        } => {
            vld_ro_expr(expr)?;
            if let Some(e) = substring_from {
                vld_ro_expr(e)?;
            }
            if let Some(e) = substring_for {
                vld_ro_expr(e)?;
            }
            Ok(())
        }
        Expr::Trim {
            expr,
            trim_what,
            trim_characters,
            ..
        } => {
            vld_ro_expr(expr)?;
            if let Some(e) = trim_what {
                vld_ro_expr(e)?;
            }
            if let Some(list) = trim_characters {
                for e in list {
                    vld_ro_expr(e)?;
                }
            }
            Ok(())
        }
        Expr::Overlay {
            expr,
            overlay_what,
            overlay_from,
            overlay_for,
        } => {
            vld_ro_expr(expr)?;
            vld_ro_expr(overlay_what)?;
            vld_ro_expr(overlay_from)?;
            if let Some(e) = overlay_for {
                vld_ro_expr(e)?;
            }
            Ok(())
        }
        Expr::Position { expr, r#in } => {
            vld_ro_expr(expr)?;
            vld_ro_expr(r#in)
        }
        _ => Ok(()),
    }
}

/// Rewrites DuckDB 2.0 `[APPROX|EXACT] NEAREST [<k>] BY (SIMILARITY|DISTANCE)`
/// join clauses to `ON` so `sqlparser` 0.62 can strictly validate the full query
/// AST as a single read-only `Statement::Query`. Returns `None` if no valid
/// `NEAREST` clause is present.
fn norm_nearest_join_sql(sql: &str) -> Option<String> {
    use sqlparser::tokenizer::{Token, Tokenizer};

    let dialect = sqlparser::dialect::GenericDialect {};
    let tokens = Tokenizer::new(&dialect, sql).tokenize().ok()?;
    let sig_idxs: Vec<usize> = tokens
        .iter()
        .enumerate()
        .filter_map(|(idx, tok)| {
            if matches!(tok, Token::Whitespace(_)) {
                None
            } else {
                Some(idx)
            }
        })
        .collect();

    let is_kw = |tok_idx: usize, expected: &str| -> bool {
        matches!(
            tokens.get(tok_idx),
            Some(Token::Word(w)) if w.quote_style.is_none() && w.value.eq_ignore_ascii_case(expected)
        )
    };
    let is_uint = |tok_idx: usize| -> bool {
        matches!(
            tokens.get(tok_idx),
            Some(Token::Number(digits, false))
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
        )
    };

    let mut replacements: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0usize;
    while pos < sig_idxs.len() {
        let mut cursor = pos;
        let has_mode =
            is_kw(sig_idxs[cursor], "APPROX") || is_kw(sig_idxs[cursor], "EXACT");
        if has_mode {
            cursor += 1;
        }
        if cursor >= sig_idxs.len() || !is_kw(sig_idxs[cursor], "NEAREST") {
            pos += 1;
            continue;
        }
        let start_tok = sig_idxs[pos];
        cursor += 1;
        if cursor < sig_idxs.len() && is_uint(sig_idxs[cursor]) {
            cursor += 1;
        }
        if cursor + 1 >= sig_idxs.len() || !is_kw(sig_idxs[cursor], "BY") {
            pos += 1;
            continue;
        }
        cursor += 1;
        if !is_kw(sig_idxs[cursor], "SIMILARITY") && !is_kw(sig_idxs[cursor], "DISTANCE") {
            pos += 1;
            continue;
        }
        let end_tok = sig_idxs[cursor];
        replacements.push((start_tok, end_tok));
        pos = cursor + 1;
    }

    if replacements.is_empty() {
        return None;
    }

    let mut out = String::with_capacity(sql.len());
    let mut rep_idx = 0usize;
    let mut tok_idx = 0usize;
    while tok_idx < tokens.len() {
        if let Some(&(start, end)) = replacements.get(rep_idx) {
            if tok_idx == start {
                out.push_str("ON");
                tok_idx = end + 1;
                rep_idx += 1;
                continue;
            }
        }
        out.push_str(&tokens[tok_idx].to_string());
        tok_idx += 1;
    }
    Some(out)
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

    /// Opens an unrestricted persistent DuckDB connection with explicit
    /// DuckDB 2.0.1 `async_threads` (`>= 1`) and `read_ahead_depth`
    /// (`-1` for memory-governed, `0` to disable, or `> 0` bounded jobs).
    /// Leaves `fsync_mode` at DuckDB's durable `STANDARD` default.
    pub fn open_tuned(
        path: &std::path::Path,
        async_threads: usize,
        read_ahead_depth: i64,
    ) -> Result<Self, RefineError> {
        if async_threads == 0 {
            return Err(RefineError::ArrowIpc(
                "async_threads must be at least 1".to_string(),
            ));
        }
        if read_ahead_depth < -1 {
            return Err(RefineError::ArrowIpc(
                "read_ahead_depth must be >= -1".to_string(),
            ));
        }
        let config = Config::default()
            .with("async_threads", async_threads.to_string())
            .and_then(|c| c.with("read_ahead_depth", read_ahead_depth.to_string()))
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb config: {e}")))?;
        let conn = Connection::open_with_flags(path, config)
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
        let schema = batch.schema();
        let mut sql = String::with_capacity(
            table_name
                .len()
                .saturating_mul(2)
                .saturating_add(schema.fields().len().saturating_mul(24))
                .saturating_add(64),
        );
        sql.push_str("DROP TABLE IF EXISTS \"");
        sql.push_str(table_name);
        sql.push_str("\"; CREATE TABLE \"");
        sql.push_str(table_name);
        sql.push_str("\" (");
        for (i, f) in schema.fields().iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            push_escaped_identifier(&mut sql, f.name());
            sql.push(' ');
            sql.push_str(sql_type_for(f.data_type()));
        }
        sql.push(')');
        self.conn
            .execute_batch(&sql)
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

        // Concatenate multiple batches with exact pre-sized capacity.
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

    /// Runs a parameterized read-only SQL query with the default
    /// execution timeout and result size limits, preserving all
    /// restricted-connection isolation, read-only validation, NUL-byte
    /// rejection, and exact placeholder-arity checks.
    pub fn query_restricted_with_params(
        &self,
        sql: &str,
        params: &[&str],
    ) -> Result<Grid, RefineError> {
        self.query_with_limits_params(
            sql,
            params,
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
        self.query_with_limits_params(sql, &[], timeout, max_rows, max_cells, max_bytes)
    }

    /// Parameterized counterpart to [`Self::query_with_limits`].
    /// Binds positional `?` string parameters via
    /// `duckdb::params_from_iter` (no SQL string interpolation), rejects
    /// NUL bytes in parameter values, and verifies exact placeholder
    /// arity outside quoted literals and comments.
    pub fn query_with_limits_params(
        &self,
        sql: &str,
        params: &[&str],
        timeout: Duration,
        max_rows: usize,
        max_cells: usize,
        max_bytes: usize,
    ) -> Result<Grid, RefineError> {
        if sql.trim().is_empty() {
            return Err(RefineError::ArrowIpc("empty SQL query".to_string()));
        }
        validate_read_only_query(sql)?;
        for param in params {
            if param.as_bytes().contains(&0) {
                return Err(RefineError::ArrowIpc(
                    "SQL parameter contains a NUL byte".to_string(),
                ));
            }
        }
        let placeholders = count_sql_placeholders(sql);
        if placeholders != params.len() {
            return Err(RefineError::ArrowIpc(format!(
                "SQL parameter mismatch: {placeholders} placeholders for {} params",
                params.len()
            )));
        }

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
                .stream_arrow(duckdb::params_from_iter(params.iter().copied()))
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

    /// Loads semi-structured JSON payloads into DuckDB as a table with a
    /// native `VARIANT` column (`data VARIANT`).
    ///
    /// Replaces any existing table named `table_name`. Validates
    /// `table_name`, rejects NUL bytes, bounds row and total byte counts,
    /// and binds every JSON string as a parameter instead of interpolating
    /// SQL text. Runs inside a transaction so invalid JSON rolls back
    /// cleanly. Returns the number of rows loaded.
    pub fn load_json_variant(
        &mut self,
        json_rows: &[String],
        table_name: &str,
    ) -> Result<usize, RefineError> {
        validate_table_name(table_name)?;
        if json_rows.len() > MAX_VARIANT_ROWS {
            return Err(RefineError::ArrowIpc(format!(
                "VARIANT row count exceeds the {MAX_VARIANT_ROWS}-row limit"
            )));
        }
        let mut total_bytes = 0usize;
        for row in json_rows {
            if row.as_bytes().contains(&0) {
                return Err(RefineError::ArrowIpc(
                    "JSON row contains a NUL byte".to_string(),
                ));
            }
            total_bytes = total_bytes.checked_add(row.len()).ok_or_else(|| {
                RefineError::ArrowIpc(format!(
                    "VARIANT payload exceeds the {MAX_VARIANT_BYTES}-byte limit"
                ))
            })?;
            if total_bytes > MAX_VARIANT_BYTES {
                return Err(RefineError::ArrowIpc(format!(
                    "VARIANT payload exceeds the {MAX_VARIANT_BYTES}-byte limit"
                )));
            }
        }

        let mut create_sql = String::with_capacity(table_name.len().saturating_mul(2) + 64);
        create_sql.push_str("DROP TABLE IF EXISTS \"");
        create_sql.push_str(table_name);
        create_sql.push_str("\"; CREATE TABLE \"");
        create_sql.push_str(table_name);
        create_sql.push_str("\" (data VARIANT)");

        let mut insert_sql = String::with_capacity(table_name.len() + 64);
        insert_sql.push_str("INSERT INTO \"");
        insert_sql.push_str(table_name);
        insert_sql.push_str("\" (data) VALUES (CAST(? AS JSON)::VARIANT)");

        self.conn
            .execute_batch("BEGIN TRANSACTION")
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb begin: {e}")))?;
        let tx_res = (|| -> Result<usize, RefineError> {
            self.conn
                .execute_batch(&create_sql)
                .map_err(|e| RefineError::ArrowIpc(format!("duckdb create variant: {e}")))?;
            if !json_rows.is_empty() {
                let mut stmt = self
                    .conn
                    .prepare(&insert_sql)
                    .map_err(|e| RefineError::ArrowIpc(format!("duckdb prepare variant: {e}")))?;
                for row in json_rows {
                    stmt.execute([row.as_str()]).map_err(|e| {
                        RefineError::ArrowIpc(format!("duckdb insert variant: {e}"))
                    })?;
                }
            }
            self.conn
                .execute_batch("COMMIT")
                .map_err(|e| RefineError::ArrowIpc(format!("duckdb commit variant: {e}")))?;
            Ok(json_rows.len())
        })();
        if tx_res.is_err() {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
        tx_res
    }

    /// Streams a validated read-only query directly to a CSV file inside
    /// DuckDB without materializing rows in Rust.
    ///
    /// Host-only internal helper (not exposed to untrusted SQL callers).
    /// Rejects existing files and symlinks instead of overwriting them.
    pub fn export_select_to_csv(
        &self,
        sql: &str,
        out_path: &std::path::Path,
    ) -> Result<(), RefineError> {
        self.expt_select_to_file(sql, out_path, "FORMAT CSV, HEADER")
    }

    /// Streams a validated read-only query directly to a Parquet file
    /// inside DuckDB without materializing rows in Rust.
    ///
    /// Host-only internal helper (not exposed to untrusted SQL callers).
    /// Rejects existing files and symlinks instead of overwriting them.
    pub fn export_select_to_parquet(
        &self,
        sql: &str,
        out_path: &std::path::Path,
    ) -> Result<(), RefineError> {
        self.expt_select_to_file(sql, out_path, "FORMAT PARQUET")
    }

    fn expt_select_to_file(
        &self,
        sql: &str,
        out_path: &std::path::Path,
        fmt_opts: &str,
    ) -> Result<(), RefineError> {
        let trimmed = sql.trim();
        if trimmed.is_empty() {
            return Err(RefineError::ArrowIpc("empty SQL query".to_string()));
        }
        validate_read_only_query(trimmed)?;
        let inner_sql = trimmed.trim_end_matches(';').trim();
        if inner_sql.is_empty() {
            return Err(RefineError::ArrowIpc("empty SQL query".to_string()));
        }

        let path_txt = out_path.to_str().ok_or_else(|| {
            RefineError::ArrowIpc("export path must be valid UTF-8".to_string())
        })?;
        if path_txt.is_empty() {
            return Err(RefineError::ArrowIpc("export path is empty".to_string()));
        }
        if path_txt.as_bytes().contains(&0) {
            return Err(RefineError::ArrowIpc(
                "export path contains a NUL byte".to_string(),
            ));
        }
        if std::fs::symlink_metadata(out_path).is_ok() {
            return Err(RefineError::ArrowIpc(format!(
                "export target already exists: {}",
                out_path.display()
            )));
        }
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() && !parent.is_dir() {
                return Err(RefineError::ArrowIpc(format!(
                    "export parent directory does not exist: {}",
                    parent.display()
                )));
            }
        }

        let mut copy_sql =
            String::with_capacity(inner_sql.len() + path_txt.len() + fmt_opts.len() + 32);
        copy_sql.push_str("COPY (");
        copy_sql.push_str(inner_sql);
        copy_sql.push_str(") TO ");
        push_sql_literal(&mut copy_sql, path_txt);
        copy_sql.push_str(" (");
        copy_sql.push_str(fmt_opts);
        copy_sql.push(')');

        self.conn
            .execute_batch(&copy_sql)
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb copy export: {e}")))
    }

    /// Probes `duckdb_extensions()` read-only and returns `(extension_name, installed)`
    /// pairs without issuing `INSTALL` or `LOAD`.
    pub fn available_extensions(&self) -> Result<Vec<(String, bool)>, RefineError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT extension_name, installed FROM duckdb_extensions() ORDER BY extension_name",
            )
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb extensions: {e}")))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
            })
            .map_err(|e| RefineError::ArrowIpc(format!("duckdb extensions: {e}")))?;
        let mut exts = Vec::new();
        for row in rows {
            exts.push(row.map_err(|e| RefineError::ArrowIpc(format!("duckdb extensions: {e}")))?);
        }
        Ok(exts)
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

    /// Loads the DuckDB community `differential` extension if and only if
    /// it is already installed offline. Never executes `INSTALL`.
    #[cfg(feature = "differential-snapshots")]
    pub fn diff_load_extension(&self) -> Result<(), RefineError> {
        let exts = self.available_extensions()?;
        let installed = exts
            .iter()
            .any(|(name, inst)| name == "differential" && *inst);
        if !installed {
            return Err(RefineError::ArrowIpc(
                "duckdb differential extension is not installed offline; \
                 install it manually (`INSTALL differential FROM community;`) \
                 before loading (runtime INSTALL is disabled)"
                    .to_string(),
            ));
        }
        self.execute("LOAD differential;")
    }

    /// Configures `differential_repository` for snapshot storage.
    #[cfg(feature = "differential-snapshots")]
    pub fn diff_set_repository(&self, repo_dir: &std::path::Path) -> Result<(), RefineError> {
        let sql = build_diff_repo_sql(repo_dir)?;
        self.execute(&sql)
    }

    /// Imports an existing local DuckDB file into the `differential` repository.
    #[cfg(feature = "differential-snapshots")]
    pub fn diff_import_database(
        &self,
        db_path: &std::path::Path,
        db_name: &str,
    ) -> Result<(), RefineError> {
        if !db_path.is_file() {
            return Err(RefineError::ArrowIpc(format!(
                "differential import source does not exist: {}",
                db_path.display()
            )));
        }
        let sql = build_diff_import_sql(db_path, db_name)?;
        self.execute(&sql)
    }

    /// Creates a named snapshot in a `differential`-managed database.
    #[cfg(feature = "differential-snapshots")]
    pub fn diff_create_snapshot(
        &self,
        db_name: &str,
        snap_name: &str,
        message: Option<&str>,
    ) -> Result<(), RefineError> {
        let sql = build_diff_snap_sql(db_name, snap_name, message)?;
        self.execute(&sql)
    }

    /// Lists snapshots recorded for a `differential`-managed database.
    #[cfg(feature = "differential-snapshots")]
    pub fn diff_list_snapshots(&self, db_name: &str) -> Result<Grid, RefineError> {
        let sql = build_diff_list_sql(db_name)?;
        self.query(&sql)
    }

    /// Restores a `differential`-managed database to a snapshot ID.
    #[cfg(feature = "differential-snapshots")]
    pub fn diff_restore(&self, db_name: &str, snapshot_id: i64) -> Result<(), RefineError> {
        let sql = build_diff_restore_sql(db_name, snapshot_id)?;
        self.execute(&sql)
    }

    /// Returns the underlying DuckDB connection for advanced use.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }
}

#[cfg(feature = "differential-snapshots")]
const MAX_DIFF_MSG_BYTES: usize = 1024;

#[cfg(feature = "differential-snapshots")]
fn vld_diff_path<'a>(path: &'a std::path::Path, label: &str) -> Result<&'a str, RefineError> {
    let txt = path
        .to_str()
        .ok_or_else(|| RefineError::ArrowIpc(format!("{label} must be valid UTF-8")))?;
    if txt.is_empty() {
        return Err(RefineError::ArrowIpc(format!("{label} is empty")));
    }
    if txt.as_bytes().contains(&0) {
        return Err(RefineError::ArrowIpc(format!(
            "{label} contains a NUL byte"
        )));
    }
    Ok(txt)
}

#[cfg(feature = "differential-snapshots")]
fn vld_diff_snap_name(name: &str) -> Result<(), RefineError> {
    if name.is_empty() {
        return Err(RefineError::ArrowIpc("empty snapshot name".to_string()));
    }
    if name.len() > 128 {
        return Err(RefineError::ArrowIpc(format!(
            "snapshot name too long: {} chars (max 128)",
            name.len()
        )));
    }
    if name.as_bytes().contains(&0) {
        return Err(RefineError::ArrowIpc(
            "snapshot name contains a NUL byte".to_string(),
        ));
    }
    Ok(())
}

#[cfg(feature = "differential-snapshots")]
fn build_diff_repo_sql(repo_dir: &std::path::Path) -> Result<String, RefineError> {
    let txt = vld_diff_path(repo_dir, "differential repository path")?;
    let mut sql = String::with_capacity(txt.len() + 36);
    sql.push_str("SET differential_repository = ");
    push_sql_literal(&mut sql, txt);
    Ok(sql)
}

#[cfg(feature = "differential-snapshots")]
fn build_diff_import_sql(
    db_path: &std::path::Path,
    db_name: &str,
) -> Result<String, RefineError> {
    let txt = vld_diff_path(db_path, "differential import path")?;
    validate_table_name(db_name)?;
    let mut sql = String::with_capacity(txt.len() + db_name.len() + 44);
    sql.push_str("CALL differential_import_database(");
    push_sql_literal(&mut sql, txt);
    sql.push_str(", ");
    push_sql_literal(&mut sql, db_name);
    sql.push(')');
    Ok(sql)
}

#[cfg(feature = "differential-snapshots")]
fn build_diff_snap_sql(
    db_name: &str,
    snap_name: &str,
    message: Option<&str>,
) -> Result<String, RefineError> {
    validate_table_name(db_name)?;
    vld_diff_snap_name(snap_name)?;
    if let Some(msg) = message {
        if msg.len() > MAX_DIFF_MSG_BYTES {
            return Err(RefineError::ArrowIpc(format!(
                "snapshot message too long: {} bytes (max {MAX_DIFF_MSG_BYTES})",
                msg.len()
            )));
        }
        if msg.as_bytes().contains(&0) {
            return Err(RefineError::ArrowIpc(
                "snapshot message contains a NUL byte".to_string(),
            ));
        }
    }
    let msg_len = message.map_or(0, |m| m.len() + 16);
    let mut sql = String::with_capacity(db_name.len() + snap_name.len() + msg_len + 56);
    sql.push_str("CALL differential_create_snapshot(");
    push_sql_literal(&mut sql, db_name);
    sql.push_str(", name => ");
    push_sql_literal(&mut sql, snap_name);
    if let Some(msg) = message {
        sql.push_str(", message => ");
        push_sql_literal(&mut sql, msg);
    }
    sql.push(')');
    Ok(sql)
}

#[cfg(feature = "differential-snapshots")]
fn build_diff_list_sql(db_name: &str) -> Result<String, RefineError> {
    validate_table_name(db_name)?;
    let mut sql = String::with_capacity(db_name.len() + 44);
    sql.push_str("SELECT * FROM differential_snapshots(");
    push_sql_literal(&mut sql, db_name);
    sql.push(')');
    Ok(sql)
}

#[cfg(feature = "differential-snapshots")]
fn build_diff_restore_sql(db_name: &str, snapshot_id: i64) -> Result<String, RefineError> {
    validate_table_name(db_name)?;
    if snapshot_id < 0 {
        return Err(RefineError::ArrowIpc(
            "snapshot_id must be non-negative".to_string(),
        ));
    }
    let mut sql = String::with_capacity(db_name.len() + 56);
    sql.push_str("CALL differential_restore(");
    push_sql_literal(&mut sql, db_name);
    sql.push_str(", ");
    sql.push_str(&snapshot_id.to_string());
    sql.push(')');
    Ok(sql)
}

/// Appends a single-quoted SQL string literal directly into `out`
/// (standard-conforming: only single quotes are doubled).
fn push_sql_literal(out: &mut String, val: &str) {
    out.push('\'');
    let bytes = val.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\'' {
            if start < i {
                out.push_str(&val[start..i]);
            }
            out.push_str("''");
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.push_str(&val[start..]);
    }
    out.push('\'');
}

/// Appends a double-quoted SQL identifier directly into `out`
/// (single pass, doubling internal double quotes).
fn push_escaped_identifier(out: &mut String, name: &str) {
    out.push('"');
    let bytes = name.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'"' {
            if start < i {
                out.push_str(&name[start..i]);
            }
            out.push_str("\"\"");
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.push_str(&name[start..]);
    }
    out.push('"');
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

/// Counts positional `?` placeholders outside single/double-quoted
/// literals and `--` / `/* ... */` comments.
fn count_sql_placeholders(sql: &str) -> usize {
    let bytes = sql.as_bytes();
    let mut count = 0usize;
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut block_depth = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if block_depth > 0 {
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                block_depth += 1;
                i += 2;
                continue;
            }
            if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                block_depth -= 1;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if b == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            block_depth = 1;
            i += 2;
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'?' => count += 1,
            _ => {}
        }
        i += 1;
    }
    count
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

    // query path rejects writes and multiple statements
    #[test]
    fn query_path_rej_writes_multi_statements() {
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

    // restricted bridge blocks external access and config changes
    #[test]
    fn restricted_bridge_blocks_external_access() {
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

    // query with limits enforces row cell and byte caps
    #[test]
    fn query_limits_enforces_row_cell_byte_caps() {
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

    // query with limits interrupts long running query
    #[test]
    fn query_limits_interrupts_long_running() {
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

    // open read only allows select and rejects writes and external access
    #[test]
    fn open_read_allows_select_rej_writes() {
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

    // query restricted with params binds utf8 and quotes safely
    #[test]
    fn query_restricted_params_binds_utf8() {
        let mut db = DuckDbBridge::new_restricted().unwrap();
        let columns = ColumnModel::new(vec!["name".to_string(), "note".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("O'Brien"),
                CellValue::string("café"),
            ]),
            Row::from_values(vec![
                CellValue::string("' OR '1'='1"),
                CellValue::string("literal"),
            ]),
        ];
        let grid = Grid::with_rows(columns, rows).unwrap();
        db.load_grid(&grid, "people").unwrap();

        let found = db
            .query_restricted_with_params(
                "SELECT '?' AS q, name, note FROM people WHERE name = ? AND note = ?",
                &["O'Brien", "café"],
            )
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            found.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("?")
        );
        assert_eq!(
            found.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("O'Brien")
        );
        assert_eq!(
            found.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("café")
        );

        let injected = db
            .query_restricted_with_params(
                "SELECT name FROM people WHERE name = ?",
                &["' OR '1'='1"],
            )
            .unwrap();
        assert_eq!(injected.len(), 1);
        assert_eq!(
            injected.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("' OR '1'='1")
        );
    }

    // query restricted with params rejects nul arity writes and external access
    #[test]
    fn query_restricted_params_rej_nul_arity() {
        let mut db = DuckDbBridge::new_restricted().unwrap();
        db.load_grid(&sample_grid(), "employees").unwrap();

        let nul_err = db
            .query_restricted_with_params(
                "SELECT name FROM employees WHERE name = ?",
                &["bad\0val"],
            )
            .unwrap_err();
        assert!(nul_err.to_string().contains("NUL byte"));

        let arity_err = db
            .query_restricted_with_params(
                "SELECT name FROM employees WHERE name = ? AND dept = ?",
                &["Alice"],
            )
            .unwrap_err();
        assert!(arity_err.to_string().contains("parameter mismatch"));

        let extra_err = db
            .query_restricted_with_params("SELECT 1 /* ? */ -- ?\n", &["extra"])
            .unwrap_err();
        assert!(extra_err.to_string().contains("parameter mismatch"));

        assert!(db
            .query_restricted_with_params("CREATE TABLE nope (id INTEGER)", &[])
            .is_err());
        assert!(db
            .query_restricted_with_params("SELECT * FROM read_csv_auto(?)", &["/etc/hostname"])
            .is_err());
    }

    // variant loads json rows with bound params and extracts fields
    #[test]
    fn variant_load_extract_and_bounds() {
        let mut db = DuckDbBridge::new().unwrap();
        let rows = vec![
            r#"{"user":{"name":"O'Brien","age":30},"tags":["a","b"]}"#.to_string(),
            r#"{"user":{"name":"Alice","age":25},"tags":["c"]}"#.to_string(),
            r#"{"user":{"name":"Bob","age":40},"extra":true}"#.to_string(),
        ];
        let loaded = db.load_json_variant(&rows, "events").unwrap();
        assert_eq!(loaded, 3);

        let col_type = db
            .query("SELECT DISTINCT typeof(data) AS t FROM events")
            .unwrap();
        assert_eq!(
            col_type.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("VARIANT")
        );

        let extracted = db
            .query(
                "SELECT CAST(variant_extract(variant_extract(data, 'user'), 'name') AS VARCHAR) AS uname, \
                        CAST(variant_extract(variant_extract(data, 'user'), 'age') AS INTEGER) AS age \
                 FROM events \
                 WHERE CAST(variant_extract(variant_extract(data, 'user'), 'age') AS INTEGER) >= 30 \
                 ORDER BY age",
            )
            .unwrap();
        assert_eq!(extracted.len(), 2);
        assert_eq!(
            extracted.row(0).unwrap().get(0).unwrap().value().to_string(),
            "O'Brien"
        );
        assert_eq!(
            extracted.row(1).unwrap().get(0).unwrap().value().to_string(),
            "Bob"
        );

        let vtype = db
            .query("SELECT DISTINCT variant_type(data) AS vt FROM events")
            .unwrap();
        assert_eq!(vtype.row(0).unwrap().get(0).unwrap().value().to_string(), "OBJECT");

        // Bounds and validation checks.
        assert!(db.load_json_variant(&rows, "bad;table").is_err());
        assert!(db
            .load_json_variant(&["bad\0json".to_string()], "events_nul")
            .is_err());
        // Invalid JSON rolls back without destroying the prior table.
        assert!(db
            .load_json_variant(&["{not json".to_string()], "events")
            .is_err());
        let intact = db
            .query("SELECT CAST(COUNT(*) AS DOUBLE) AS cnt FROM events")
            .unwrap();
        assert_eq!(
            intact.row(0).unwrap().get(0).unwrap().value().to_string(),
            "3"
        );

        // Empty load creates an empty VARIANT table cleanly.
        assert_eq!(db.load_json_variant(&[], "empty_events").unwrap(), 0);
        let empty_cnt = db
            .query("SELECT CAST(COUNT(*) AS DOUBLE) AS cnt FROM empty_events")
            .unwrap();
        assert_eq!(
            empty_cnt.row(0).unwrap().get(0).unwrap().value().to_string(),
            "0"
        );
    }

    // fetch first and nearest join execute cleanly through read only path
    #[test]
    fn fetch_first_and_nearest_join_ro() {
        let mut db = DuckDbBridge::new_restricted().unwrap();
        db.load_grid(&sample_grid(), "employees").unwrap();

        let top2 = db
            .query_restricted(
                "SELECT name FROM employees ORDER BY salary DESC FETCH FIRST 2 ROWS ONLY",
            )
            .unwrap();
        assert_eq!(top2.len(), 2);
        assert_eq!(top2.row(0).unwrap().get(0).unwrap().value().to_string(), "Alice");
        assert_eq!(top2.row(1).unwrap().get(0).unwrap().value().to_string(), "Carol");

        db.execute(
            "CREATE TABLE q_vecs (id INTEGER, emb DOUBLE[2]); \
             INSERT INTO q_vecs VALUES (1, [1.0, 0.0]), (2, [0.0, 1.0]); \
             CREATE TABLE t_vecs (id INTEGER, label VARCHAR, emb DOUBLE[2]); \
             INSERT INTO t_vecs VALUES (10, 'east', [0.99, 0.1]), \
                                       (20, 'northeast', [0.7, 0.7]), \
                                       (30, 'north', [0.1, 0.99]);",
        )
        .unwrap();

        let sim = db
            .query_restricted(
                "SELECT q.id AS qid, t.label \
                 FROM q_vecs q INNER JOIN t_vecs t \
                 NEAREST 2 BY SIMILARITY array_cosine_similarity(q.emb, t.emb) \
                 ORDER BY q.id, t.id",
            )
            .unwrap();
        assert_eq!(sim.len(), 4);

        let dist = db
            .query_restricted(
                "SELECT q.id AS qid, t.label \
                 FROM q_vecs q INNER JOIN t_vecs t \
                 NEAREST 1 BY DISTANCE array_distance(q.emb, t.emb) \
                 ORDER BY q.id",
            )
            .unwrap();
        assert_eq!(dist.len(), 2);
        assert_eq!(dist.row(0).unwrap().get(1).unwrap().value().to_string(), "east");
        assert_eq!(dist.row(1).unwrap().get(1).unwrap().value().to_string(), "north");
    }

    // validator blocks dml cte select into and forged nearest writes
    #[test]
    fn ro_vld_blocks_dml_cte_and_into() {
        for bad in [
            "WITH d AS (DELETE FROM employees RETURNING *) SELECT * FROM d",
            "WITH i AS (INSERT INTO employees VALUES ('X', 'Y', 1) RETURNING *) SELECT * FROM i",
            "WITH u AS (UPDATE employees SET salary = 0 RETURNING *) SELECT * FROM u",
            "SELECT * INTO new_emp FROM employees",
            "COPY (SELECT 1) TO '/tmp/x.csv'",
            "SET enable_external_access = true",
            "INSTALL fts",
            "LOAD fts",
            "PRAGMA version",
            "SELECT 1; COPY (SELECT 1) TO '/tmp/x.csv'",
            "COPY (SELECT * FROM q JOIN t NEAREST 1 BY SIMILARITY 1) TO '/tmp/x.csv'",
            "SELECT 1; SELECT * FROM q JOIN t NEAREST 1 BY SIMILARITY 1",
            "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d JOIN q NEAREST 1 BY SIMILARITY 1",
        ] {
            assert!(
                validate_read_only_query(bad).is_err(),
                "expected rejection for: {bad}"
            );
        }
        // Quoted literal mentioning NEAREST stays untouched and valid.
        assert!(validate_read_only_query("SELECT 'NEAREST 2 BY SIMILARITY' AS s").is_ok());
    }

    // fused copy export writes csv and parquet without overwriting
    #[test]
    fn expt_select_csv_parquet_no_ovwr() {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).unwrap();
        let suffix: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let dir = std::env::temp_dir().join(format!(
            "refiners-expt-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut db = DuckDbBridge::new().unwrap();
        db.load_grid(&sample_grid(), "employees").unwrap();

        let csv_path = dir.join("o'brien.csv");
        db.export_select_to_csv(
            "SELECT name, salary FROM employees WHERE salary > 70000 ORDER BY name;",
            &csv_path,
        )
        .unwrap();
        let csv_txt = std::fs::read_to_string(&csv_path).unwrap();
        assert!(csv_txt.starts_with("name,salary\n"));
        assert!(csv_txt.contains("Alice,95000"));
        assert!(!csv_txt.contains("Bob"));

        // Overwrite rejected.
        assert!(db
            .export_select_to_csv("SELECT name FROM employees", &csv_path)
            .is_err());

        // Dangling symlink target rejected.
        #[cfg(unix)]
        {
            let link_path = dir.join("dangling.csv");
            std::os::unix::fs::symlink(dir.join("nowhere.csv"), &link_path).unwrap();
            assert!(db
                .export_select_to_csv("SELECT name FROM employees", &link_path)
                .is_err());
        }

        // Non-query rejected.
        let bad_path = dir.join("bad.csv");
        assert!(db
            .export_select_to_csv("DROP TABLE employees", &bad_path)
            .is_err());
        assert!(!bad_path.exists());

        // Missing parent rejected.
        assert!(db
            .export_select_to_csv("SELECT 1", &dir.join("missing/out.csv"))
            .is_err());

        // Parquet fused export round-trip.
        let pq_path = dir.join("employees.parquet");
        db.export_select_to_parquet(
            "SELECT name, dept, salary FROM employees ORDER BY name",
            &pq_path,
        )
        .unwrap();
        assert!(pq_path.metadata().unwrap().len() > 0);
        let reread = db
            .query(&format!(
                "SELECT CAST(COUNT(*) AS DOUBLE) AS cnt FROM read_parquet('{}')",
                pq_path.display()
            ))
            .unwrap();
        assert_eq!(
            reread.row(0).unwrap().get(0).unwrap().value().to_string(),
            "4"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    // available extensions and open tuned settings work offline
    #[test]
    fn avail_exts_and_open_tuned_ok() {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).unwrap();
        let suffix: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let path = std::env::temp_dir().join(format!(
            "refiners-tuned-{}-{suffix}.duckdb",
            std::process::id()
        ));

        let db = DuckDbBridge::open_tuned(&path, 2, 0).unwrap();
        let exts = db.available_extensions().unwrap();
        assert!(exts.iter().any(|(n, inst)| n == "json" && *inst));
        assert!(exts.iter().any(|(n, inst)| n == "parquet" && *inst));

        let mut stmt = db
            .connection()
            .prepare(
                "SELECT name, value FROM duckdb_settings() \
                 WHERE name IN ('async_threads', 'read_ahead_depth', 'fsync_mode') \
                 ORDER BY name",
            )
            .unwrap();
        let settings: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            settings,
            vec![
                ("async_threads".to_string(), "2".to_string()),
                ("fsync_mode".to_string(), "STANDARD".to_string()),
                ("read_ahead_depth".to_string(), "0".to_string()),
            ]
        );
        drop(stmt);
        drop(db);

        assert!(DuckDbBridge::open_tuned(&path, 0, 0).is_err());
        assert!(DuckDbBridge::open_tuned(&path, 1, -2).is_err());

        let _ = std::fs::remove_file(&path);
        let mut wal = path.as_os_str().to_os_string();
        wal.push(".wal");
        let _ = std::fs::remove_file(wal);
    }

    // differential load fails cleanly offline without running install
    #[cfg(feature = "differential-snapshots")]
    #[test]
    fn diff_load_ext_offline_err() {
        let db = DuckDbBridge::new().unwrap();
        let exts = db.available_extensions().unwrap();
        let installed = exts.iter().any(|(n, inst)| n == "differential" && *inst);
        let res = db.diff_load_extension();
        if installed {
            assert!(res.is_ok());
        } else {
            let msg = res.unwrap_err().to_string();
            assert!(msg.contains("not installed offline"), "got: {msg}");
            assert!(msg.contains("INSTALL differential FROM community"));
            assert!(msg.contains("runtime INSTALL is disabled"));
        }
    }

    // differential sql builders escape literals and reject bad inputs
    #[cfg(feature = "differential-snapshots")]
    #[test]
    fn diff_sql_builders_esc_and_vld() {
        let repo = std::path::Path::new("/tmp/o'brien-repo");
        assert_eq!(
            build_diff_repo_sql(repo).unwrap(),
            "SET differential_repository = '/tmp/o''brien-repo'"
        );
        assert!(build_diff_repo_sql(std::path::Path::new("")).is_err());
        assert!(build_diff_repo_sql(std::path::Path::new("bad\0dir")).is_err());

        let db_file = std::path::Path::new("/tmp/it's.duckdb");
        assert_eq!(
            build_diff_import_sql(db_file, "proj_1").unwrap(),
            "CALL differential_import_database('/tmp/it''s.duckdb', 'proj_1')"
        );
        assert!(build_diff_import_sql(db_file, "proj;DROP").is_err());

        let db = DuckDbBridge::new().unwrap();
        assert!(db
            .diff_import_database(std::path::Path::new("/nonexistent/x.duckdb"), "proj_1")
            .is_err());

        assert_eq!(
            build_diff_snap_sql("proj_1", "v1'a", None).unwrap(),
            "CALL differential_create_snapshot('proj_1', name => 'v1''a')"
        );
        assert_eq!(
            build_diff_snap_sql("proj_1", "v2", Some("it's ok")).unwrap(),
            "CALL differential_create_snapshot('proj_1', name => 'v2', message => 'it''s ok')"
        );
        assert!(build_diff_snap_sql("proj_1", "", None).is_err());
        assert!(build_diff_snap_sql("proj_1", "a\0b", None).is_err());
        assert!(build_diff_snap_sql("proj_1", &"a".repeat(129), None).is_err());
        assert!(build_diff_snap_sql("proj_1", "v3", Some("m\0x")).is_err());
        let long_msg = "m".repeat(MAX_DIFF_MSG_BYTES + 1);
        assert!(build_diff_snap_sql("proj_1", "v3", Some(&long_msg)).is_err());

        assert_eq!(
            build_diff_list_sql("proj_1").unwrap(),
            "SELECT * FROM differential_snapshots('proj_1')"
        );
        assert!(build_diff_list_sql("bad.name").is_err());

        assert_eq!(
            build_diff_restore_sql("proj_1", 7).unwrap(),
            "CALL differential_restore('proj_1', 7)"
        );
        assert!(build_diff_restore_sql("proj_1", -1).is_err());
        assert!(build_diff_restore_sql("bad name", 0).is_err());
    }

    // validator blocks disallowed subqueries inside expressions and table args
    #[test]
    fn ro_vld_blocks_expr_subquery_writes() {
        for bad in [
            "SELECT (SELECT * INTO tmp_t FROM t) FROM t",
            "SELECT * FROM t WHERE EXISTS (SELECT * INTO tmp_t FROM t)",
            "SELECT * FROM t WHERE x IN (WITH d AS (DELETE FROM t RETURNING id) SELECT id FROM d)",
            "SELECT * FROM t GROUP BY x HAVING count(*) > (SELECT count(*) INTO tmp_c FROM t)",
            "SELECT * FROM t QUALIFY row_number() OVER () = (SELECT 1 INTO tmp_q)",
            "SELECT * FROM a JOIN b ON a.id = (SELECT id INTO tmp_j FROM b)",
            "SELECT * FROM TABLE(fn((SELECT * INTO tmp_fn FROM t)))",
            "SELECT * FROM t ORDER BY (WITH u AS (UPDATE t SET x = 1 RETURNING x) SELECT x FROM u)",
        ] {
            assert!(
                validate_read_only_query(bad).is_err(),
                "expected rejection for: {bad}"
            );
        }
        // Legitimate read-only nested subqueries remain allowed.
        for ok in [
            "SELECT (SELECT max(x) FROM t) FROM t",
            "SELECT * FROM t WHERE EXISTS (SELECT 1 FROM u WHERE u.id = t.id)",
            "SELECT * FROM t WHERE x IN (SELECT id FROM u)",
        ] {
            assert!(
                validate_read_only_query(ok).is_ok(),
                "expected valid query for: {ok}"
            );
        }
    }
}
