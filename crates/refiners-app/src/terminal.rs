//! Terminal query console: command parsing, result
//! formatting, and help text for the console panel at the bottom of
//! the app shell's right column.
//!
//! Target-agnostic like `state.rs` — no dioxus or wasm types — so the
//! parsing and formatting logic compiles and is unit-tested on the
//! host target; `terminal_view.rs` (wasm32 only) wires it to dioxus
//! signals and the DuckDB engine.
//!
//! Commands: `sql <query>` (read-only, validated at parse time through
//! [`crate::state::validate_read_only_sql`]; execution additionally
//! passes the engine's own `validate_query` single-statement/length
//! checks inside `crate::duckdb::query`), `grel <col> <expr>` and
//! `grel <expr>` (non-mutating preview via [`crate::state::preview_grel`]),
//! `load`, `columns`, `help`, `clear`.

use refiners_core::Grid;

use crate::state::{self, SqlResultTable};

/// The DuckDB table name the console loads the grid into (`load` and
/// the `sql` command's target). Deliberately distinct from the SQL
/// panel's `refine_sql` table so the two tools never share state.
pub const TERMINAL_TABLE: &str = "grid";

/// How many GREL preview results the console shows.
pub const GREL_PREVIEW_LIMIT: usize = 5;

/// A parsed console command. Column references in `grel` are resolved
/// to indices at parse time (the parser has the grid).
#[derive(Clone, Debug, PartialEq)]
pub enum TerminalCommand {
    /// `sql <query>` — the read-only-validated query text.
    Sql(String),
    /// `grel <col> <expr>` / `grel <expr>` — resolved column index and
    /// the expression text.
    Grel { col: usize, expr: String },
    /// `load` — load the current grid into DuckDB as [`TERMINAL_TABLE`].
    Load,
    /// `columns` — list column names and their DuckDB mapping.
    Columns,
    /// `help` — show the command list.
    Help,
    /// `clear` — clear the console scrollback (handled by the view).
    Clear,
}

/// One scrollback line in the console.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalLine {
    pub text: String,
    pub is_error: bool,
}

/// Resolves a `grel` column token to an index: a numeric token is an
/// index (bounds-checked), otherwise an exact column-name match.
fn resolve_column(token: &str, grid: &Grid) -> Option<usize> {
    if let Ok(i) = token.parse::<usize>() {
        if i < grid.column_model().len() {
            return Some(i);
        }
    }
    grid.column_model().names().iter().position(|n| n == token)
}

/// Parses one console input line into a command. The grid is needed to
/// resolve `grel` column references. Errors are user-facing messages
/// shown as error lines in the console.
///
/// `grel` parsing rule (documented in help): if the first token after
/// `grel` resolves to a column AND more text follows, it is the column
/// form; otherwise the whole rest is the expression, evaluated on the
/// first column. So `grel name value.toUppercase()` targets the `name`
/// column, while `grel value.toUppercase()` previews on column 0.
pub fn parse_command(input: &str, grid: &Grid) -> Result<TerminalCommand, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("empty command — type 'help' for the command list".to_string());
    }
    let (first, rest) = match trimmed.find(char::is_whitespace) {
        Some(i) => (&trimmed[..i], trimmed[i..].trim()),
        None => (trimmed, ""),
    };
    match first.to_ascii_lowercase().as_str() {
        "sql" => {
            if rest.is_empty() {
                return Err("sql needs a query — type 'help' for examples".to_string());
            }
            // Read-only guard at parse time (host-testable); the
            // engine's own validate_query runs again inside query().
            state::validate_read_only_sql(rest)?;
            Ok(TerminalCommand::Sql(rest.to_string()))
        }
        "grel" => {
            if rest.is_empty() {
                return Err("grel needs an expression — type 'help' for examples".to_string());
            }
            let mut parts = rest.splitn(2, char::is_whitespace);
            let first_token = parts.next().unwrap_or("");
            let remainder = parts.next().map(str::trim).unwrap_or("");
            if !remainder.is_empty() {
                if let Some(col) = resolve_column(first_token, grid) {
                    return Ok(TerminalCommand::Grel {
                        col,
                        expr: remainder.to_string(),
                    });
                }
            }
            if grid.column_model().is_empty() {
                return Err("the grid has no columns to evaluate on".to_string());
            }
            Ok(TerminalCommand::Grel {
                col: 0,
                expr: rest.to_string(),
            })
        }
        "load" | "columns" | "help" | "clear" => {
            if !rest.is_empty() {
                return Err(format!("'{first}' takes no arguments"));
            }
            Ok(match first.to_ascii_lowercase().as_str() {
                "load" => TerminalCommand::Load,
                "columns" => TerminalCommand::Columns,
                "help" => TerminalCommand::Help,
                _ => TerminalCommand::Clear,
            })
        }
        other => Err(format!(
            "unknown command '{other}' — type 'help' for the command list"
        )),
    }
}

/// The console's help text, one line per entry.
pub fn help_lines() -> Vec<&'static str> {
    vec![
        "commands:",
        "  sql <query>        run a read-only query (SELECT/WITH/EXPLAIN/DESCRIBE) against table 'grid'",
        "  grel <col> <expr>  preview a GREL expression on a column (name or index), first 5 rows",
        "  grel <expr>        preview the expression on the first column",
        "  load               load the current grid into DuckDB as table 'grid'",
        "  columns            list column names and their DuckDB cN / cN__num mapping",
        "  help               show this help",
        "  clear              clear the console",
        "notes: sql is read-only (writes are rejected); grel previews never mutate the grid",
        "(OnError::KeepOriginal, so one bad row does not abort); sql results are capped.",
    ]
}

/// Formats the `columns` command output: the grid's column names with
/// their DuckDB analytics-schema mapping.
pub fn format_columns(grid: &Grid) -> Vec<String> {
    let mut lines = vec![format!(
        "{} column(s); DuckDB table '{TERMINAL_TABLE}' mapping:",
        grid.column_model().len()
    )];
    for (i, name) in grid.column_model().names().iter().enumerate() {
        lines.push(format!("  {name} → c{i} (text), c{i}__num (number shadow)"));
    }
    lines
}

/// Formats the `grel` preview output: a header naming the column, one
/// line per previewed value, and a truncation note when the grid has
/// more rows than the preview limit.
pub fn format_grel_preview(
    col: usize,
    column_name: &str,
    values: &[String],
    total_rows: usize,
) -> Vec<String> {
    let mut lines = vec![format!("grel on column {col} ('{column_name}'):")];
    for (i, value) in values.iter().enumerate() {
        lines.push(format!("  [{i}] {value}"));
    }
    if total_rows > values.len() {
        lines.push(format!(
            "  … showing first {} of {total_rows} rows",
            values.len()
        ));
    }
    lines
}

/// Formats a parsed SQL result as console lines: a header row of
/// column names, one pipe-joined line per row (nulls as `null`), and
/// truncation notes when the result exceeded the render caps.
pub fn format_sql_result(table: &SqlResultTable) -> Vec<String> {
    let mut lines = Vec::new();
    if table.columns.is_empty() {
        lines.push("(no columns)".to_string());
        return lines;
    }
    lines.push(table.columns.join(" | "));
    for row in &table.rows {
        let cells: Vec<String> = row
            .iter()
            .map(|cell| cell.clone().unwrap_or_else(|| "null".to_string()))
            .collect();
        lines.push(cells.join(" | "));
    }
    if table.total_rows > table.rows.len() {
        lines.push(format!(
            "… showing first {} of {} rows",
            table.rows.len(),
            table.total_rows
        ));
    }
    if table.truncated_columns {
        lines.push(format!(
            "… showing first {} columns",
            state::SQL_RESULT_COL_CAP
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::demo_grid;

    #[test]
    fn parse_sql_basic() {
        let grid = demo_grid();
        assert_eq!(
            parse_command("sql SELECT * FROM grid LIMIT 5", &grid).unwrap(),
            TerminalCommand::Sql("SELECT * FROM grid LIMIT 5".to_string())
        );
    }

    #[test]
    fn parse_sql_rejects_writes_and_empty() {
        let grid = demo_grid();
        assert!(parse_command("sql DELETE FROM grid", &grid).is_err());
        assert!(parse_command("sql drop table grid", &grid).is_err());
        assert!(parse_command("sql", &grid).is_err());
        assert!(parse_command("sql   ", &grid).is_err());
    }

    #[test]
    fn parse_grel_with_column_name() {
        let grid = demo_grid();
        assert_eq!(
            parse_command("grel name value.toUppercase()", &grid).unwrap(),
            TerminalCommand::Grel {
                col: 0,
                expr: "value.toUppercase()".to_string()
            }
        );
        assert_eq!(
            parse_command("grel salary value + 1", &grid).unwrap(),
            TerminalCommand::Grel {
                col: 2,
                expr: "value + 1".to_string()
            }
        );
    }

    #[test]
    fn parse_grel_with_column_index() {
        let grid = demo_grid();
        assert_eq!(
            parse_command("grel 1 value", &grid).unwrap(),
            TerminalCommand::Grel {
                col: 1,
                expr: "value".to_string()
            }
        );
        // Out-of-range index does not resolve → expression form.
        assert_eq!(
            parse_command("grel 99 value", &grid).unwrap(),
            TerminalCommand::Grel {
                col: 0,
                expr: "99 value".to_string()
            }
        );
    }

    #[test]
    fn parse_grel_expression_form_defaults_to_first_column() {
        let grid = demo_grid();
        assert_eq!(
            parse_command("grel value.toUppercase()", &grid).unwrap(),
            TerminalCommand::Grel {
                col: 0,
                expr: "value.toUppercase()".to_string()
            }
        );
        // A single token that happens to be a column name is treated
        // as an expression (documented parsing rule).
        assert_eq!(
            parse_command("grel name", &grid).unwrap(),
            TerminalCommand::Grel {
                col: 0,
                expr: "name".to_string()
            }
        );
    }

    #[test]
    fn parse_grel_rejects_empty() {
        let grid = demo_grid();
        assert!(parse_command("grel", &grid).is_err());
        assert!(parse_command("grel   ", &grid).is_err());
    }

    #[test]
    fn parse_simple_commands() {
        let grid = demo_grid();
        assert_eq!(parse_command("load", &grid).unwrap(), TerminalCommand::Load);
        assert_eq!(
            parse_command("columns", &grid).unwrap(),
            TerminalCommand::Columns
        );
        assert_eq!(parse_command("help", &grid).unwrap(), TerminalCommand::Help);
        assert_eq!(parse_command("clear", &grid).unwrap(), TerminalCommand::Clear);
        // Case-insensitive command names.
        assert_eq!(parse_command("HELP", &grid).unwrap(), TerminalCommand::Help);
        // Arguments are rejected for the no-argument commands.
        assert!(parse_command("load now", &grid).is_err());
        assert!(parse_command("clear all", &grid).is_err());
    }

    #[test]
    fn parse_rejects_unknown_and_empty() {
        let grid = demo_grid();
        let err = parse_command("frobnicate x", &grid).unwrap_err();
        assert!(err.contains("unknown command"), "err: {err}");
        assert!(err.contains("help"), "err: {err}");
        assert!(parse_command("", &grid).is_err());
        assert!(parse_command("   ", &grid).is_err());
    }

    #[test]
    fn format_columns_lists_mapping() {
        let grid = demo_grid();
        let lines = format_columns(&grid);
        assert_eq!(lines.len(), 4); // header + 3 columns
        assert!(lines[0].contains("3 column(s)"), "line: {}", lines[0]);
        assert!(lines[0].contains("'grid'"), "line: {}", lines[0]);
        assert_eq!(lines[1], "  name → c0 (text), c0__num (number shadow)");
        assert_eq!(lines[2], "  dept → c1 (text), c1__num (number shadow)");
        assert_eq!(lines[3], "  salary → c2 (text), c2__num (number shadow)");
    }

    #[test]
    fn format_grel_preview_notes_truncation() {
        let values = vec!["ALICE".to_string(), "BOB".to_string()];
        let lines = format_grel_preview(0, "name", &values, 5);
        assert_eq!(lines[0], "grel on column 0 ('name'):");
        assert_eq!(lines[1], "  [0] ALICE");
        assert_eq!(lines[2], "  [1] BOB");
        assert_eq!(lines[3], "  … showing first 2 of 5 rows");
        // No truncation note when all rows fit.
        let lines = format_grel_preview(0, "name", &values, 2);
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn format_sql_result_renders_table() {
        let json = r#"[{"name": "Alice", "dept": null}, {"name": "Bob", "dept": "Sales"}]"#;
        let table = state::sql_result_table_from_json(json).unwrap();
        let lines = format_sql_result(&table);
        assert_eq!(lines[0], "name | dept");
        assert_eq!(lines[1], "Alice | null");
        assert_eq!(lines[2], "Bob | Sales");
        assert_eq!(lines.len(), 3); // no truncation notes
        // Empty result.
        let empty = state::sql_result_table_from_json("[]").unwrap();
        assert_eq!(format_sql_result(&empty), vec!["(no columns)".to_string()]);
    }

    #[test]
    fn format_sql_result_notes_truncation() {
        let mut payload: Vec<serde_json::Value> = Vec::new();
        for i in 0..250 {
            payload.push(serde_json::json!({ "n": i }));
        }
        let json = serde_json::to_string(&payload).unwrap();
        let table = state::sql_result_table_from_json(&json).unwrap();
        let lines = format_sql_result(&table);
        assert!(lines
            .iter()
            .any(|l| l.contains("showing first 200 of 250 rows")), "lines: {lines:?}");
    }

    #[test]
    fn help_lists_every_command() {
        let help = help_lines().join("\n");
        for cmd in ["sql", "grel", "load", "columns", "help", "clear"] {
            assert!(help.contains(cmd), "help missing {cmd}");
        }
        assert!(help.contains("read-only"), "help should note read-only sql");
    }
}
