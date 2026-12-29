//! SQL export (CREATE TABLE / INSERT statements).
//!
//! Grid columns carry no declared types, so each column's SQL type is
//! inferred from the exported rows: a column whose non-null cells are
//! all numbers becomes `DOUBLE PRECISION`, all booleans `BOOLEAN`, all
//! dates `TIMESTAMP`; anything else — strings, error cells, mixed
//! kinds, or no non-null cells at all — becomes `TEXT`.
//!
//! Value rendering: null → `NULL`; numbers → bare literals
//! (non-finite numbers such as NaN or infinity become `NULL`);
//! booleans → `TRUE`/`FALSE`; dates → the ISO-8601 UTC string as a
//! quoted literal (cast per database as needed); strings and error
//! messages → quoted literals. Identifiers (table and column names)
//! are double-quoted with internal double quotes doubled; string
//! literals are single-quoted with internal single quotes doubled.
//!
//! One `INSERT` statement is emitted per row rather than a single
//! multi-row INSERT: statements stay small and independently
//! re-runnable, matching how OpenRefine's SQL exporter behaves.
//!
//! # Dialect and literal escaping
//!
//! String literals use MySQL-style backslash escaping: single quotes
//! are doubled *and* backslashes are doubled (`\` → `\\`), and NUL
//! bytes are rejected with [`ExportError::Sql`] because no dialect can
//! store them in a literal. Doubling backslashes makes the output
//! injection-safe under MySQL/MariaDB, SQLite and PostgreSQL regardless
//! of the `standard_conforming_strings` setting: no sequence inside a
//! literal can terminate it early (a lone `\'` cannot escape the closing
//! quote, because every backslash is itself escaped).
//!
//! Fidelity note: under PostgreSQL with `standard_conforming_strings=on`
//! (the default since 9.1) backslashes are ordinary characters, so a
//! value containing `\` round-trips with doubled backslashes. Use
//! MySQL/MariaDB, or set `standard_conforming_strings=off`, for exact
//! round-trips of backslash-containing values. Identifier quoting
//! (double quotes, doubled internally) is standard across all three
//! dialects.


use std::fmt::Write as _;

use refiners_core::{CellValue, Grid, Row};

use crate::error::ExportError;
use crate::selected_rows;

/// Options for [`export_sql`].
#[derive(Clone, Debug)]
pub struct SqlExportOptions<'a> {
    /// Name of the table to create and insert into.
    /// Defaults to `"refiners_export"`.
    pub table_name: String,
    /// Emit a `CREATE TABLE` statement. Defaults to `true`.
    pub include_create_table: bool,
    /// Emit `DROP TABLE IF EXISTS` before the `CREATE TABLE`.
    /// Defaults to `false`.
    pub include_drop_table: bool,
    /// Subset of row indices to export, in the given order.
    /// `None` exports all rows.
    pub rows: Option<&'a [usize]>,
}

impl<'a> Default for SqlExportOptions<'a> {
    fn default() -> Self {
        Self {
            table_name: "refiners_export".to_string(),
            include_create_table: true,
            include_drop_table: false,
            rows: None,
        }
    }
}

/// Appends a double-quoted SQL identifier directly to `out` in a single
/// pass, doubling internal double quotes.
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

/// Appends a single-quoted SQL string literal directly to `out` in a
/// single pass: doubles `'` and `\`, and rejects NUL bytes.
fn push_escaped_literal(out: &mut String, text: &str) -> Result<(), ExportError> {
    if text.as_bytes().contains(&0) {
        return Err(ExportError::Sql(
            "string literal contains a NUL byte, which SQL cannot represent".to_string(),
        ));
    }
    out.push('\'');
    let bytes = text.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        let escaped: Option<&str> = match b {
            b'\'' => Some("''"),
            b'\\' => Some("\\\\"),
            _ => None,
        };
        if let Some(esc) = escaped {
            if start < i {
                out.push_str(&text[start..i]);
            }
            out.push_str(esc);
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.push_str(&text[start..]);
    }
    out.push('\'');
    Ok(())
}

/// Double-quotes an SQL identifier, doubling internal double quotes.
pub fn escape_identifier(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 2);
    push_escaped_identifier(&mut out, name);
    out
}

/// Single-quotes an SQL string literal (see the module docs for the
/// dialect): internal single quotes are doubled, backslashes are
/// doubled (MySQL-style), and a NUL byte is rejected with
/// [`ExportError::Sql`] because it cannot be represented in a literal.
pub fn escape_literal(text: &str) -> Result<String, ExportError> {
    let mut out = String::with_capacity(text.len() + 2);
    push_escaped_literal(&mut out, text)?;
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColumnKind {
    Text,
    Number,
    Boolean,
    Date,
}

impl ColumnKind {
    fn sql_type(self) -> &'static str {
        match self {
            Self::Text => "TEXT",
            Self::Number => "DOUBLE PRECISION",
            Self::Boolean => "BOOLEAN",
            Self::Date => "TIMESTAMP",
        }
    }
}

/// Merges a newly seen cell kind into the column's running kind;
/// differing kinds collapse to `Text`.
fn merge_kind(current: &mut Option<ColumnKind>, next: ColumnKind) {
    *current = Some(match *current {
        None => next,
        Some(existing) if existing == next => existing,
        Some(_) => ColumnKind::Text,
    });
}

fn kind_of(value: &CellValue) -> Option<ColumnKind> {
    match value {
        CellValue::Null => None,
        CellValue::String(_) | CellValue::Error(_) => Some(ColumnKind::Text),
        CellValue::Number(_) => Some(ColumnKind::Number),
        CellValue::Boolean(_) => Some(ColumnKind::Boolean),
        CellValue::Date(_) => Some(ColumnKind::Date),
    }
}

/// Infers the SQL kind of one column from the non-null cells of the
/// exported rows.
fn column_kind(rows: &[&Row], col: usize) -> ColumnKind {
    let mut kind = None;
    for row in rows {
        if let Some(cell) = row.get(col) {
            if let Some(k) = kind_of(cell.value()) {
                merge_kind(&mut kind, k);
            }
        }
    }
    kind.unwrap_or(ColumnKind::Text)
}

/// Appends one cell rendered as an SQL value literal directly into `out`,
/// reusing `num_buf` for finite numbers.
fn push_sql_value(
    out: &mut String,
    value: &CellValue,
    num_buf: &mut String,
) -> Result<(), ExportError> {
    match value {
        CellValue::Null => out.push_str("NULL"),
        CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => {
            push_escaped_literal(out, s)?;
        }
        CellValue::Number(n) if n.is_finite() => {
            num_buf.clear();
            let _ = write!(num_buf, "{n}");
            out.push_str(num_buf);
        }
        CellValue::Number(_) => out.push_str("NULL"),
        CellValue::Boolean(b) => out.push_str(if *b { "TRUE" } else { "FALSE" }),
    }
    Ok(())
}

/// Streams the grid (or the given row subset) as SQL statements to `out`,
/// one per line, each terminated with `;`.
pub fn export_sql_to_writer(
    grid: &Grid,
    opts: &SqlExportOptions,
    out: &mut (impl std::io::Write + ?Sized),
) -> Result<(), ExportError> {
    let rows = selected_rows(grid, opts.rows)?;
    let names = grid.column_model().names();
    let table = escape_identifier(&opts.table_name);

    let mut column_list = String::with_capacity(names.len().saturating_mul(16));
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            column_list.push_str(", ");
        }
        push_escaped_identifier(&mut column_list, name);
    }

    let mut stmt_buf = String::with_capacity(
        table
            .len()
            .saturating_add(column_list.len())
            .saturating_add(names.len().saturating_mul(24))
            .saturating_add(64),
    );

    if opts.include_drop_table {
        stmt_buf.push_str("DROP TABLE IF EXISTS ");
        stmt_buf.push_str(&table);
        stmt_buf.push_str(";\n");
        out.write_all(stmt_buf.as_bytes())?;
    }

    if opts.include_create_table {
        stmt_buf.clear();
        stmt_buf.push_str("CREATE TABLE ");
        stmt_buf.push_str(&table);
        stmt_buf.push_str(" (");
        for (i, name) in names.iter().enumerate() {
            if i > 0 {
                stmt_buf.push_str(", ");
            }
            push_escaped_identifier(&mut stmt_buf, name);
            stmt_buf.push(' ');
            stmt_buf.push_str(column_kind(&rows, i).sql_type());
        }
        stmt_buf.push_str(");\n");
        out.write_all(stmt_buf.as_bytes())?;
    }

    let mut insert_prefix = String::with_capacity(
        "INSERT INTO ".len() + table.len() + " (".len() + column_list.len() + ") VALUES (".len(),
    );
    insert_prefix.push_str("INSERT INTO ");
    insert_prefix.push_str(&table);
    insert_prefix.push_str(" (");
    insert_prefix.push_str(&column_list);
    insert_prefix.push_str(") VALUES (");

    let mut num_buf = String::with_capacity(32);
    for row in &rows {
        stmt_buf.clear();
        stmt_buf.push_str(&insert_prefix);
        for (i, cell) in row.cells().iter().enumerate() {
            if i > 0 {
                stmt_buf.push_str(", ");
            }
            push_sql_value(&mut stmt_buf, cell.value(), &mut num_buf)?;
        }
        stmt_buf.push_str(");\n");
        out.write_all(stmt_buf.as_bytes())?;
    }

    Ok(())
}

/// Exports the grid (or the given row subset) as SQL statements,
/// one per line, each terminated with `;`, bounded by
/// [`crate::MAX_EXPORT_OUTPUT_BYTES`].
pub fn export_sql(grid: &Grid, opts: &SqlExportOptions) -> Result<String, ExportError> {
    let bytes = crate::capped::collect_capped(|w| export_sql_to_writer(grid, opts, w))?;
    Ok(String::from_utf8(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::CellValue;

    fn date(iso: &str) -> CellValue {
        CellValue::date(iso).unwrap()
    }

    #[test]
    fn creates_table_and_one_insert_per_row() {
        let g = grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(30.0)],
                vec![CellValue::string("Bob"), CellValue::Null],
            ],
        );
        let out = export_sql(&g, &SqlExportOptions::default()).unwrap();
        let expected = concat!(
            "CREATE TABLE \"refiners_export\" (\"name\" TEXT, \"age\" DOUBLE PRECISION);\n",
            "INSERT INTO \"refiners_export\" (\"name\", \"age\") VALUES ('Alice', 30);\n",
            "INSERT INTO \"refiners_export\" (\"name\", \"age\") VALUES ('Bob', NULL);\n"
        );
        assert_eq!(out, expected);
    }

    #[test]
    fn infers_boolean_date_and_mixed_columns() {
        let g = grid(
            &["flag", "when", "mixed"],
            vec![
                vec![
                    CellValue::boolean(true),
                    date("2026-12-20T15:48:18Z"),
                    CellValue::number(1.5),
                ],
                vec![
                    CellValue::boolean(false),
                    date("2026-01-01T00:00:00Z"),
                    CellValue::string("x"),
                ],
            ],
        );
        let out = export_sql(&g, &SqlExportOptions::default()).unwrap();
        assert!(out.contains("\"flag\" BOOLEAN"));
        assert!(out.contains("\"when\" TIMESTAMP"));
        assert!(out.contains("\"mixed\" TEXT"));
        assert!(out.contains("VALUES (TRUE, '2026-12-20T15:48:18Z', 1.5);"));
        assert!(out.contains("VALUES (FALSE, '2026-01-01T00:00:00Z', 'x');"));
    }

    #[test]
    fn escapes_identifiers_and_literals() {
        let g = grid(
            &["we\"ird"],
            vec![vec![CellValue::string("O'Brien")]],
        );
        let opts = SqlExportOptions {
            table_name: "my\"table".to_string(),
            ..Default::default()
        };
        let out = export_sql(&g, &opts).unwrap();
        assert!(out.contains("CREATE TABLE \"my\"\"table\" (\"we\"\"ird\" TEXT);"));
        assert!(
            out.contains("INSERT INTO \"my\"\"table\" (\"we\"\"ird\") VALUES ('O''Brien');")
        );
    }

    #[test]
    fn backslashes_are_doubled_in_literals() {
        assert_eq!(escape_literal("a\\b").unwrap(), "'a\\\\b'");
        assert_eq!(escape_literal("C:\\temp").unwrap(), "'C:\\\\temp'");
    }

    // backslash quote cannot terminate the literal
    #[test]
    fn backslash_quote_cannot_terminate_literal() {
        // The classic MySQL injection: `\'` makes the backslash escape
        // the closing quote, so the rest of the value is parsed as SQL.
        // With backslashes doubled, every backslash is itself escaped
        // and the literal stays intact.
        let literal = escape_literal("x\\' OR '1'='1").unwrap();
        assert_eq!(literal, "'x\\\\'' OR ''1''=''1'");
    }

    // quote only injection is neutralized through export
    #[test]
    fn quote_injection_neutralized_through_expt() {
        let g = grid(
            &["a"],
            vec![vec![CellValue::string("' OR '1'='1")]],
        );
        let out = export_sql(&g, &SqlExportOptions::default()).unwrap();
        assert!(out.contains("VALUES (''' OR ''1''=''1');"));
    }

    // backslash injection is neutralized through export
    #[test]
    fn backslash_injection_neutralized_through() {
        let g = grid(
            &["a"],
            vec![vec![CellValue::string("x\\'; DROP TABLE t; --")]],
        );
        let out = export_sql(&g, &SqlExportOptions::default()).unwrap();
        // The whole payload stays inside one quoted literal: the
        // backslash is doubled and the quote is doubled.
        assert!(out.contains("VALUES ('x\\\\''; DROP TABLE t; --');"));
    }

    #[test]
    fn nul_bytes_are_rejected() {
        assert!(matches!(escape_literal("a\0b"), Err(ExportError::Sql(_))));
        let g = grid(&["a"], vec![vec![CellValue::string("a\0b")]]);
        assert!(matches!(
            export_sql(&g, &SqlExportOptions::default()),
            Err(ExportError::Sql(_))
        ));
        // Error cells go through the same literal escaping.
        let g = grid(&["a"], vec![vec![CellValue::error("bad\0news")]]);
        assert!(matches!(
            export_sql(&g, &SqlExportOptions::default()),
            Err(ExportError::Sql(_))
        ));
    }

    // drop table option prepends a drop statement
    #[test]
    fn drop_table_opt_prepends_a_drop_statement() {
        let g = grid(&["a"], vec![]);
        let opts = SqlExportOptions {
            include_drop_table: true,
            ..Default::default()
        };
        let out = export_sql(&g, &opts).unwrap();
        assert!(out.starts_with("DROP TABLE IF EXISTS \"refiners_export\";\nCREATE TABLE"));
    }

    #[test]
    fn create_table_can_be_disabled() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let opts = SqlExportOptions {
            include_create_table: false,
            ..Default::default()
        };
        let out = export_sql(&g, &opts).unwrap();
        assert!(!out.contains("CREATE TABLE"));
        assert!(out.contains("INSERT INTO \"refiners_export\" (\"a\") VALUES ('x');"));
    }

    #[test]
    fn non_finite_numbers_become_null() {
        let g = grid(&["a"], vec![vec![CellValue::number(f64::NAN)]]);
        let out = export_sql(&g, &SqlExportOptions::default()).unwrap();
        assert!(out.contains("VALUES (NULL);"));
    }

    // empty grid still creates the table with text columns
    #[test]
    fn emp_grid_still_creates_table_text_cols() {
        let g = grid(&["a", "b"], vec![]);
        let out = export_sql(&g, &SqlExportOptions::default()).unwrap();
        assert_eq!(
            out,
            "CREATE TABLE \"refiners_export\" (\"a\" TEXT, \"b\" TEXT);\n"
        );
    }

    #[test]
    fn row_subset_is_honored() {
        let g = grid(
            &["a"],
            vec![
                vec![CellValue::string("r0")],
                vec![CellValue::string("r1")],
            ],
        );
        let opts = SqlExportOptions {
            rows: Some(&[1]),
            ..Default::default()
        };
        let out = export_sql(&g, &opts).unwrap();
        assert!(out.contains("VALUES ('r1');"));
        assert!(!out.contains("'r0'"));
    }

    #[test]
    fn out_of_bounds_row_index_is_an_error() {
        let g = grid(&["a"], vec![vec![CellValue::string("x")]]);
        let opts = SqlExportOptions {
            rows: Some(&[7]),
            ..Default::default()
        };
        assert!(matches!(
            export_sql(&g, &opts),
            Err(ExportError::Core(
                refiners_core::RefineError::RowIndexOutOfBounds { .. }
            ))
        ));
    }
}
