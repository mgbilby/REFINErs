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
//! checks inside `crate::duckdb::query`), `sql! <stmt>` (validated
//! single-statement write against [`TERMINAL_TABLE`] via unload →
//! execute → reload), `grel <col> <expr>` and `grel <expr>`
//! (non-mutating preview via [`crate::state::preview_grel`]),
//! `apply <col> <expr>` / `transform <col> <expr>` (mutates `col` via
//! [`refiners_core::transform_column_with_options`] with 1-step
//! `revert`), `revert`, `load`, `columns`, `help`, `clear`.

use refiners_core::importer::{MAX_COLUMNS, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use refiners_core::{
    transform_column_with_options, CellChange, Grid, OnError, Operation, TransformOptions,
};

use crate::state::{self, SqlResultTable};

/// The DuckDB table name the console loads the grid into (`load`,
/// `sql`, and `sql!`). Deliberately distinct from the SQL panel's
/// `refine_sql` table so the two tools never share state.
pub const TERMINAL_TABLE: &str = "grid";

/// Staging analytics table used during `sql!` unload → execute →
/// reload before materializing real column names into [`TERMINAL_TABLE`].
pub const TERMINAL_RAW_TABLE: &str = "grid__raw";

/// How many GREL preview results the console shows.
pub const GREL_PREVIEW_LIMIT: usize = 5;

/// A parsed console command. Column references in `grel`/`apply` are
/// resolved to indices at parse time (the parser has the grid).
#[derive(Clone, Debug, PartialEq)]
pub enum TerminalCommand {
    /// `sql <query>` — the read-only-validated query text.
    Sql(String),
    /// `sql! <stmt>` — single-statement write SQL validated for
    /// [`TERMINAL_TABLE`] via unload → execute → reload.
    SqlWrite(String),
    /// `grel <col> <expr>` / `grel <expr>` — resolved column index and
    /// the expression text (preview only).
    Grel { col: usize, expr: String },
    /// `apply <col> <expr>` / `transform <col> <expr>` — resolved
    /// column index and expression text (mutates grid, 1-step revert).
    Apply { col: usize, expr: String },
    /// `revert` — restore the 1-step snapshot saved before the last
    /// terminal write (`sql!` or `apply`/`transform`).
    Revert,
    /// `load` — load the current grid into DuckDB as [`TERMINAL_TABLE`].
    Load,
    /// `columns` — list column names and their DuckDB mapping.
    Columns,
    /// `help` — show the command list.
    Help,
    /// `clear` — clear the console scrollback (handled by the view).
    Clear,
}

/// Maximum number of entries retained in console command history.
pub const CMD_HIST_CAP: usize = 100;

/// One scrollback line in the console.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalLine {
    pub text: String,
    pub is_error: bool,
}

/// Bounded command history with consecutive-duplicate suppression and
/// `ArrowUp`/`ArrowDown` cursor navigation that preserves any unsent draft.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CmdHistory {
    entries: Vec<String>,
    cursor: Option<usize>,
    draft: String,
}

impl CmdHistory {
    /// Creates an empty command history.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a trimmed non-empty command, skipping consecutive
    /// duplicates and evicting oldest entries past [`CMD_HIST_CAP`].
    pub fn push(&mut self, cmd: &str) {
        let trimmed = cmd.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.entries.last().map(String::as_str) != Some(trimmed) {
            self.entries.push(trimmed.to_string());
            if self.entries.len() > CMD_HIST_CAP {
                let excess = self.entries.len() - CMD_HIST_CAP;
                self.entries.drain(..excess);
            }
        }
        self.reset_cursor();
    }

    /// Steps backward (`ArrowUp`), saving `cur_input` when leaving the
    /// live prompt so `next()` can restore it later.
    pub fn prev(&mut self, cur_input: &str) -> Option<&str> {
        if self.entries.is_empty() {
            return None;
        }
        let next_idx = match self.cursor {
            None => {
                self.draft = cur_input.to_string();
                self.entries.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.cursor = Some(next_idx);
        self.entries.get(next_idx).map(String::as_str)
    }

    /// Steps forward (`ArrowDown`), returning the saved draft once past
    /// the newest history entry.
    pub fn next_entry(&mut self) -> Option<&str> {
        let idx = self.cursor?;
        if idx + 1 < self.entries.len() {
            let next_idx = idx + 1;
            self.cursor = Some(next_idx);
            self.entries.get(next_idx).map(String::as_str)
        } else {
            self.cursor = None;
            Some(self.draft.as_str())
        }
    }

    /// Abandons active history recall and clears any saved draft.
    pub fn reset_cursor(&mut self) {
        self.cursor = None;
        self.draft.clear();
    }

    /// Number of stored commands.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no commands are stored yet.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Read-only view of stored commands in oldest-to-newest order.
    pub fn entries(&self) -> &[String] {
        &self.entries
    }
}

/// Console drawer height presets (`S` / `M` / `L`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrawerSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl DrawerSize {
    /// Ordered presets rendered in the drawer header toggle.
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    /// Scrollback `max-height` in pixels for this preset.
    pub fn max_height_px(self) -> u16 {
        match self {
            Self::Small => 140,
            Self::Medium => 260,
            Self::Large => 440,
        }
    }

    /// Short header button label (`S`, `M`, or `L`).
    pub fn lbl(self) -> &'static str {
        match self {
            Self::Small => "S",
            Self::Medium => "M",
            Self::Large => "L",
        }
    }

    /// Accessible name for the height preset toggle button.
    pub fn aria_lbl(self) -> &'static str {
        match self {
            Self::Small => "Console height small",
            Self::Medium => "Console height medium",
            Self::Large => "Console height large",
        }
    }
}

/// Validates that a reloaded grid fits within core row, column, and
/// total-cell budgets before replacing live UI state.
pub fn vld_grid_budget(grid: &Grid) -> Result<(), String> {
    let rows = grid.len();
    let cols = grid.column_model().len();
    if rows > MAX_IMPORT_ROWS {
        return Err(format!(
            "result has {rows} rows, exceeding the {MAX_IMPORT_ROWS}-row budget"
        ));
    }
    if cols > MAX_COLUMNS {
        return Err(format!(
            "result has {cols} columns, exceeding the {MAX_COLUMNS}-column budget"
        ));
    }
    let total = (rows as u64).saturating_mul(cols as u64);
    if total > MAX_TOTAL_CELLS {
        return Err(format!(
            "result has {total} cells, exceeding the {MAX_TOTAL_CELLS}-cell budget"
        ));
    }
    Ok(())
}

/// Applies a GREL expression to `col` using `OnError::KeepOriginal` on
/// a cloned grid, returning `(next_grid, changed_cell_count)` so the
/// caller only replaces live state on full success.
pub fn apply_grel_col(grid: &Grid, col: usize, expr: &str) -> Result<(Grid, usize), String> {
    if col >= grid.column_model().len() {
        return Err(format!("column index {col} is out of bounds"));
    }
    let opts = TransformOptions {
        on_error: OnError::KeepOriginal,
    };
    let vals = transform_column_with_options(grid, col, expr, &opts).map_err(|e| e.to_string())?;
    let mut changes = Vec::new();
    for (row_idx, new_val) in vals.into_iter().enumerate() {
        let cell = grid.rows()[row_idx]
            .get(col)
            .ok_or_else(|| format!("row {row_idx} missing column {col}"))?;
        if cell.value() != &new_val {
            changes.push(CellChange {
                row: row_idx,
                old: cell.value().clone(),
                new: new_val,
                old_recon: cell.recon().cloned(),
                old_ext_data: cell.ext_data().cloned(),
            });
        }
    }
    let changed = changes.len();
    if changed == 0 {
        return Ok((grid.clone(), 0));
    }
    let mut next_grid = grid.clone();
    Operation::MassEdit { col, changes }
        .apply(&mut next_grid)
        .map_err(|e| e.to_string())?;
    vld_grid_budget(&next_grid)?;
    Ok((next_grid, changed))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SqlTok {
    txt: String,
    quoted: bool,
}

const WRITE_BLOCKED_KWS: &[&str] = &[
    "pragma",
    "install",
    "load",
    "attach",
    "detach",
    "copy",
    "reset",
    "call",
    "export",
    "import",
    "checkpoint",
    "vacuum",
    "use",
    "create",
];

const WRITE_BLOCKED_FNS: &[&str] = &[
    "read_csv",
    "read_csv_auto",
    "read_parquet",
    "read_json",
    "read_json_auto",
    "read_json_objects",
    "read_json_objects_auto",
    "read_ndjson",
    "read_ndjson_auto",
    "read_text",
    "read_blob",
    "read_xlsx",
    "st_read",
    "glob",
    "sniff_csv",
    "sqlite_scan",
    "postgres_scan",
    "mysql_scan",
    "parquet_scan",
    "iceberg_scan",
    "iceberg_metadata",
    "delta_scan",
    "httpfs",
    "query_table",
    "duckdb_tables",
    "duckdb_databases",
    "duckdb_columns",
    "duckdb_views",
    "duckdb_secrets",
    "duckdb_settings",
    "duckdb_extensions",
    "pragma_database_list",
    "pragma_table_info",
];

const WRITE_BLOCKED_SCHEMES: &[&str] = &[
    "s3://", "r2://", "gs://", "az://", "abfss://", "hf://", "file://", "http://", "https://",
    "opfs://", "ftp://",
];

/// Returns true when the next non-whitespace, non-comment byte is `(`.
fn next_is_lparen(bytes: &[u8], mut j: usize) -> bool {
    while j < bytes.len() {
        let b = bytes[j];
        if b.is_ascii_whitespace() {
            j += 1;
        } else if b == b'-' && j + 1 < bytes.len() && bytes[j + 1] == b'-' {
            j += 2;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
        } else if b == b'/' && j + 1 < bytes.len() && bytes[j + 1] == b'*' {
            j += 2;
            let mut closed = false;
            while j + 1 < bytes.len() {
                if bytes[j] == b'*' && bytes[j + 1] == b'/' {
                    j += 2;
                    closed = true;
                    break;
                }
                j += 1;
            }
            if !closed {
                return false;
            }
        } else {
            return b == b'(';
        }
    }
    false
}

/// Checks an unquoted, lowercased identifier for a blocked function name,
/// taking the final dot-separated segment to handle schema-qualified calls.
fn match_blocked_fn(ident_lower: &str) -> Option<String> {
    let leaf = ident_lower.rsplit('.').next().unwrap_or(ident_lower);
    if WRITE_BLOCKED_FNS.contains(&leaf) {
        Some(leaf.to_string())
    } else {
        None
    }
}

/// Validates a single-statement SQL write targeting [`TERMINAL_TABLE`].
/// Allows `UPDATE`, `DELETE`, `INSERT`, `ALTER TABLE`, and
/// `CREATE OR REPLACE TABLE` on `grid`, while rejecting stacked
/// statements, session/IO commands, external reader functions, and
/// cloud/network/local file URI schemes.
pub fn vld_write_sql(sql: &str) -> Result<(), String> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err("sql! needs a write statement — type 'help' for examples".to_string());
    }
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    let mut saw_semi = false;
    let mut toks: Vec<SqlTok> = Vec::new();
    let mut blocked_fn_hit: Option<String> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Single-line comment.
        if b == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment.
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("unclosed block comment in SQL write statement".to_string());
            }
            continue;
        }
        // Reject any token or trailing content after a semicolon.
        if saw_semi {
            return Err("multiple SQL statements are not allowed in sql!".to_string());
        }
        if b == b';' {
            saw_semi = true;
            i += 1;
            continue;
        }
        // Reject DuckDB dollar-quoted string literals ($$...$$ / $tag$...$tag$).
        if b == b'$' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'$' {
                return Err(
                    "dollar-quoted string literals are not allowed in terminal sql!".to_string(),
                );
            }
        }
        // Reject backslash-escaped string literals (E'...' / e'...').
        if (b == b'e' || b == b'E') && i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
            return Err(
                "escape string literals (E'...') are not allowed in terminal sql!".to_string(),
            );
        }
        // Single-quoted string literal: block external URI schemes.
        if b == b'\'' {
            i += 1;
            let start = i;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    let lit = String::from_utf8_lossy(&bytes[start..i]).to_ascii_lowercase();
                    if WRITE_BLOCKED_SCHEMES.iter().any(|s| lit.contains(s)) {
                        return Err(
                            "external URI schemes are not allowed in terminal sql!".to_string()
                        );
                    }
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("unterminated string literal in SQL write statement".to_string());
            }
            continue;
        }
        // Double-quoted identifier.
        if b == b'"' {
            i += 1;
            let mut ident = String::new();
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                        ident.push('"');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    closed = true;
                    break;
                }
                ident.push(bytes[i] as char);
                i += 1;
            }
            if !closed {
                return Err("unterminated quoted identifier in SQL write statement".to_string());
            }
            let lower = ident.to_ascii_lowercase();
            if next_is_lparen(bytes, i) {
                if let Some(hit) = match_blocked_fn(&lower) {
                    blocked_fn_hit = Some(hit);
                }
            }
            toks.push(SqlTok {
                txt: lower,
                quoted: true,
            });
            continue;
        }
        // Bare word (keyword or identifier).
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = trimmed[start..i].to_ascii_lowercase();
            // Detect blocked external reader functions followed by `(`.
            if next_is_lparen(bytes, i) {
                if let Some(hit) = match_blocked_fn(&word) {
                    blocked_fn_hit = Some(hit);
                }
            }
            toks.push(SqlTok {
                txt: word,
                quoted: false,
            });
            continue;
        }
        i += 1;
    }

    if let Some(func) = blocked_fn_hit {
        return Err(format!(
            "external reader function '{func}()' is not allowed in terminal sql!"
        ));
    }
    if toks.is_empty() || toks[0].quoted {
        return Err(
            "sql! must start with UPDATE, DELETE, INSERT, ALTER, or CREATE OR REPLACE TABLE grid"
                .to_string(),
        );
    }

    let is_kw = |idx: usize, expected: &str| -> bool {
        toks.get(idx)
            .is_some_and(|t| !t.quoted && t.txt == expected)
    };
    let is_grid = |idx: usize| -> bool {
        toks.get(idx)
            .is_some_and(|t| t.txt == TERMINAL_TABLE)
    };

    let head = toks[0].txt.as_str();
    let is_alter = head == "alter";
    let is_create_replace = head == "create"
        && is_kw(1, "or")
        && is_kw(2, "replace")
        && is_kw(3, "table")
        && is_grid(4);

    let target_ok = match head {
        "update" => is_grid(1),
        "delete" => is_kw(1, "from") && is_grid(2),
        "insert" => is_kw(1, "into") && is_grid(2),
        "alter" => is_kw(1, "table") && is_grid(2),
        "create" => is_create_replace,
        other => {
            return Err(format!(
                "'{other}' is not allowed in sql! (allowed: UPDATE, DELETE, INSERT, ALTER, CREATE OR REPLACE TABLE {TERMINAL_TABLE})"
            ));
        }
    };
    if !target_ok {
        return Err(format!(
            "sql! writes may only target table '{TERMINAL_TABLE}' (e.g. UPDATE {TERMINAL_TABLE} SET ..., DELETE FROM {TERMINAL_TABLE} ..., INSERT INTO {TERMINAL_TABLE} ..., ALTER TABLE {TERMINAL_TABLE} ..., CREATE OR REPLACE TABLE {TERMINAL_TABLE} AS ...)"
        ));
    }

    // Check blocked keywords across the rest of the statement.
    for (idx, tok) in toks.iter().enumerate() {
        if tok.quoted {
            continue;
        }
        if idx == 0 && tok.txt == "create" && is_create_replace {
            continue;
        }
        if WRITE_BLOCKED_KWS.contains(&tok.txt.as_str()) {
            return Err(format!(
                "keyword '{}' is not allowed in terminal sql!",
                tok.txt
            ));
        }
        if tok.txt == "drop" {
            let allow_drop_col = is_alter && is_kw(idx + 1, "column");
            if !allow_drop_col {
                return Err("DROP is only allowed as ALTER TABLE grid DROP COLUMN".to_string());
            }
        }
    }
    Ok(())
}

/// Resolves a `grel`/`apply` column token to an index: a numeric token
/// is an index (bounds-checked), otherwise an exact column-name match.
fn resolve_column(token: &str, grid: &Grid) -> Option<usize> {
    if let Ok(i) = token.parse::<usize>() {
        if i < grid.column_model().len() {
            return Some(i);
        }
    }
    grid.column_model().names().iter().position(|n| n == token)
}

/// Parses one console input line into a command. The grid is needed to
/// resolve `grel`/`apply` column references. Errors are user-facing
/// messages shown as error lines in the console.
///
/// `grel` parsing rule (documented in help): if the first token after
/// `grel` resolves to a column AND more text follows, it is the column
/// form; otherwise the whole rest is the expression, evaluated on the
/// first column. `apply`/`transform` require an explicit valid column
/// name or index followed by an expression.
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
            state::validate_read_only_sql(rest)
                .map_err(|e| format!("{e} (use 'sql!' for writes on table '{TERMINAL_TABLE}')"))?;
            Ok(TerminalCommand::Sql(rest.to_string()))
        }
        "sql!" => {
            if rest.is_empty() {
                return Err("sql! needs a write statement — type 'help' for examples".to_string());
            }
            vld_write_sql(rest)?;
            Ok(TerminalCommand::SqlWrite(rest.to_string()))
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
        "apply" | "transform" => {
            if grid.column_model().is_empty() {
                return Err("the grid has no columns to transform".to_string());
            }
            let mut parts = rest.splitn(2, char::is_whitespace);
            let first_token = parts.next().unwrap_or("");
            let remainder = parts.next().map(str::trim).unwrap_or("");
            if first_token.is_empty() || remainder.is_empty() {
                return Err(format!(
                    "'{first}' needs a column and expression — e.g. {first} name value.trim()"
                ));
            }
            let col = resolve_column(first_token, grid).ok_or_else(|| {
                format!("unknown column '{first_token}' — use '{first} <col> <expr>' (see 'columns')")
            })?;
            Ok(TerminalCommand::Apply {
                col,
                expr: remainder.to_string(),
            })
        }
        "revert" | "load" | "columns" | "help" | "clear" => {
            if !rest.is_empty() {
                return Err(format!("'{first}' takes no arguments"));
            }
            Ok(match first.to_ascii_lowercase().as_str() {
                "revert" => TerminalCommand::Revert,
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
        "  sql <query>            read-only query (SELECT/WITH/EXPLAIN/DESCRIBE) against table 'grid'",
        "  sql! <stmt>            write via unload -> exec -> reload on 'grid' (UPDATE/DELETE/INSERT/ALTER/CREATE OR REPLACE TABLE)",
        "  grel <col> <expr>      preview a GREL expression on a column (name or index), first 5 rows",
        "  grel <expr>            preview the expression on the first column",
        "  apply <col> <expr>     mutate a column with GREL (alias: transform); OnError::KeepOriginal",
        "  revert                 restore the 1-step snapshot from before the last terminal write",
        "  load                   load the current grid into DuckDB as table 'grid'",
        "  columns                list column names and their DuckDB cN / cN__num mapping",
        "  help                   show this help",
        "  clear                  clear the console",
        "notes: sql is read-only; sql! uses real column names and aborts cleanly on errors/budget limits;",
        "revert restores 1 step inside the console (separate from the main Undo stack).",
        "keys: Enter runs, ArrowUp/ArrowDown recalls history, Esc collapses the drawer.",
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

    // parse grel expression form defaults to first column
    #[test]
    fn parse_grel_expr_form_dfls_to_first_col() {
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
        for cmd in [
            "sql",
            "sql!",
            "grel",
            "apply",
            "transform",
            "revert",
            "load",
            "columns",
            "help",
            "clear",
        ] {
            assert!(help.contains(cmd), "help missing {cmd}");
        }
        assert!(help.contains("read-only"), "help should note read-only sql");
    }

    // history trims, ignores blanks, and drops consecutive duplicates
    #[test]
    fn cmd_hist_push_dedup_and_blank() {
        let mut h = CmdHistory::new();
        h.push("");
        h.push("   ");
        h.push("help");
        h.push("  help  ");
        h.push("columns");
        h.push("help");
        assert_eq!(h.entries(), &["help", "columns", "help"]);
        assert_eq!(h.len(), 3);
        assert!(!h.is_empty());
    }

    // history evicts oldest commands beyond CMD_HIST_CAP
    #[test]
    fn cmd_hist_caps_at_limit() {
        let mut h = CmdHistory::new();
        for i in 0..(CMD_HIST_CAP + 5) {
            h.push(&format!("sql SELECT {i}"));
        }
        assert_eq!(h.len(), CMD_HIST_CAP);
        assert_eq!(h.entries()[0], "sql SELECT 5");
        assert_eq!(
            h.entries().last().map(String::as_str),
            Some("sql SELECT 104")
        );
    }

    // up/down navigation clamps at oldest and restores unsent draft
    #[test]
    fn cmd_hist_nav_up_down_draft() {
        let mut h = CmdHistory::new();
        h.push("load");
        h.push("columns");
        h.push("help");
        assert_eq!(h.prev("sql SE"), Some("help"));
        assert_eq!(h.prev("ignored"), Some("columns"));
        assert_eq!(h.prev("ignored"), Some("load"));
        assert_eq!(h.prev("ignored"), Some("load"));
        assert_eq!(h.next_entry(), Some("columns"));
        assert_eq!(h.next_entry(), Some("help"));
        assert_eq!(h.next_entry(), Some("sql SE"));
        assert_eq!(h.next_entry(), None);
    }

    // empty history and reset_cursor yield None without panicking
    #[test]
    fn cmd_hist_nav_empty_and_reset() {
        let mut h = CmdHistory::new();
        assert_eq!(h.prev("draft"), None);
        assert_eq!(h.next_entry(), None);
        h.push("help");
        assert_eq!(h.prev("draft"), Some("help"));
        h.reset_cursor();
        assert_eq!(h.next_entry(), None);
        assert_eq!(h.prev("new"), Some("help"));
        assert_eq!(h.next_entry(), Some("new"));
    }

    // drawer height presets stay ordered with compact S/M/L labels
    #[test]
    fn drawer_size_heights_and_lbls() {
        assert_eq!(DrawerSize::ALL.map(DrawerSize::lbl), ["S", "M", "L"]);
        assert!(DrawerSize::Small.max_height_px() < DrawerSize::Medium.max_height_px());
        assert!(DrawerSize::Medium.max_height_px() < DrawerSize::Large.max_height_px());
        assert_eq!(DrawerSize::default(), DrawerSize::Medium);
    }

    // write SQL allows single DML/DDL statements targeting grid
    #[test]
    fn write_sql_allows_dml_and_ddl() {
        let ok = [
            "UPDATE grid SET dept = 'Eng' WHERE name = 'Alice'",
            "UPDATE \"grid\" SET dept = 'Ops';",
            "DELETE FROM grid WHERE dept IS NULL",
            "INSERT INTO grid (name, dept) VALUES ('Zed', 'Ops')",
            "ALTER TABLE grid ADD COLUMN note VARCHAR",
            "ALTER TABLE grid DROP COLUMN note",
            "CREATE OR REPLACE TABLE grid AS SELECT name, dept FROM grid",
            "-- comment\nUPDATE grid SET name = 'Bob' WHERE name = 'Robert'",
        ];
        for stmt in ok {
            assert!(vld_write_sql(stmt).is_ok(), "unexpected err for: {stmt}");
        }
    }

    // write SQL rejects stacked statements and session/IO commands
    #[test]
    fn write_sql_blocks_multi_and_io() {
        let bad = [
            "",
            "UPDATE grid SET name = 'a'; DELETE FROM grid",
            "SET memory_limit = '1GB'",
            "RESET threads",
            "PRAGMA show_tables",
            "INSTALL httpfs",
            "LOAD httpfs",
            "ATTACH 'x.db' AS x",
            "DETACH x",
            "COPY grid TO '/tmp/out.csv'",
            "DROP DATABASE main",
            "DROP TABLE grid",
            "/* unclosed comment UPDATE grid SET a = 1",
            "UPDATE grid SET a = 'unterminated",
        ];
        for stmt in bad {
            assert!(vld_write_sql(stmt).is_err(), "expected err for: {stmt}");
        }
    }

    // write SQL rejects writes targeting non-grid tables
    #[test]
    fn write_sql_blocks_bad_targets() {
        let bad = [
            "UPDATE other SET a = 1",
            "DELETE FROM grid__columns",
            "INSERT INTO refine_sql VALUES (1)",
            "ALTER TABLE other ADD COLUMN x INT",
            "CREATE OR REPLACE TABLE other AS SELECT 1",
            "SELECT * FROM grid",
        ];
        for stmt in bad {
            assert!(vld_write_sql(stmt).is_err(), "expected err for: {stmt}");
        }
    }

    // write SQL rejects external reader functions and URI schemes
    #[test]
    fn write_sql_blocks_ext_readers() {
        let bad = [
            "INSERT INTO grid SELECT * FROM read_csv('a.csv')",
            "CREATE OR REPLACE TABLE grid AS SELECT * FROM read_parquet('a.parquet')",
            "INSERT INTO grid SELECT * FROM read_json_auto('a.json')",
            "CREATE OR REPLACE TABLE grid AS SELECT * FROM glob('/etc/*')",
            "UPDATE grid SET dept = 's3://bucket/key'",
            "UPDATE grid SET dept = 'file:///etc/passwd'",
        ];
        for stmt in bad {
            assert!(vld_write_sql(stmt).is_err(), "expected err for: {stmt}");
        }
    }

    // write SQL blocks http/https/opfs/ftp URI schemes case-insensitively
    #[test]
    fn write_sql_blocks_net_schemes() {
        let bad = [
            "UPDATE grid SET dept = 'http://example.com/data.csv'",
            "UPDATE grid SET dept = 'HTTPS://example.com/data.csv'",
            "UPDATE grid SET dept = 'opfs://local/data.parquet'",
            "UPDATE grid SET dept = 'FTP://files.example.com/a.csv'",
        ];
        for stmt in bad {
            assert!(vld_write_sql(stmt).is_err(), "expected err for: {stmt}");
        }
    }

    // write SQL blocks DuckDB metadata and extended reader functions
    #[test]
    fn write_sql_blocks_meta_json_fns() {
        let bad = [
            "INSERT INTO grid SELECT * FROM read_json_objects('a.json')",
            "INSERT INTO grid SELECT * FROM read_json_objects_auto('a.json')",
            "INSERT INTO grid SELECT * FROM read_xlsx('a.xlsx')",
            "INSERT INTO grid SELECT * FROM iceberg_metadata('t')",
            "INSERT INTO grid SELECT * FROM duckdb_tables()",
            "INSERT INTO grid SELECT * FROM duckdb_databases()",
            "INSERT INTO grid SELECT * FROM duckdb_columns()",
            "INSERT INTO grid SELECT * FROM duckdb_views()",
            "INSERT INTO grid SELECT * FROM pragma_database_list()",
            "INSERT INTO grid SELECT * FROM pragma_table_info('grid')",
        ];
        for stmt in bad {
            assert!(vld_write_sql(stmt).is_err(), "expected err for: {stmt}");
        }
    }

    // write SQL blocks quoted and schema-qualified reader function calls
    #[test]
    fn write_sql_blocks_quoted_qual_fns() {
        let bad = [
            "INSERT INTO grid SELECT * FROM \"read_csv_auto\"('a.csv')",
            "INSERT INTO grid SELECT * FROM \"READ_CSV_AUTO\" /* c */ ('a.csv')",
            "INSERT INTO grid SELECT * FROM main.read_csv_auto('a.csv')",
            "INSERT INTO grid SELECT * FROM \"main\".\"read_csv_auto\"('a.csv')",
            "INSERT INTO grid SELECT * FROM \"main\".duckdb_tables()",
            "INSERT INTO grid SELECT * FROM \"main.read_json_objects\"('a.json')",
        ];
        for stmt in bad {
            assert!(vld_write_sql(stmt).is_err(), "expected err for: {stmt}");
        }
    }

    // write SQL rejects dollar-quoted and E'...' escape string literals
    #[test]
    fn write_sql_blocks_alt_literals() {
        let bad = [
            "UPDATE grid SET dept = $$Ops$$",
            "UPDATE grid SET dept = $tag$https://example.com$tag$",
            "UPDATE grid SET dept = E'Ops'",
            "UPDATE grid SET dept = e'foo\\'bar'",
        ];
        for stmt in bad {
            assert!(vld_write_sql(stmt).is_err(), "expected err for: {stmt}");
        }
    }

    // apply and transform require explicit valid column and expression
    #[test]
    fn parse_apply_and_xform_cmds() {
        let grid = demo_grid();
        assert_eq!(
            parse_command("apply name value.toUppercase()", &grid).unwrap(),
            TerminalCommand::Apply {
                col: 0,
                expr: "value.toUppercase()".to_string()
            }
        );
        assert_eq!(
            parse_command("transform 1 value.trim()", &grid).unwrap(),
            TerminalCommand::Apply {
                col: 1,
                expr: "value.trim()".to_string()
            }
        );
        assert!(parse_command("apply", &grid).is_err());
        assert!(parse_command("apply name", &grid).is_err());
        assert!(parse_command("apply nope value.trim()", &grid).is_err());
    }

    // revert rejects args and sql! dispatches validated write SQL
    #[test]
    fn parse_revert_and_sql_bang() {
        let grid = demo_grid();
        assert_eq!(
            parse_command("revert", &grid).unwrap(),
            TerminalCommand::Revert
        );
        assert!(parse_command("revert now", &grid).is_err());
        assert_eq!(
            parse_command("sql! UPDATE grid SET dept = 'Ops'", &grid).unwrap(),
            TerminalCommand::SqlWrite("UPDATE grid SET dept = 'Ops'".to_string())
        );
        assert!(parse_command("sql!", &grid).is_err());
        assert!(parse_command("sql! PRAGMA show_tables", &grid).is_err());
        let err = parse_command("sql DELETE FROM grid", &grid).unwrap_err();
        assert!(err.contains("sql!"), "err should hint sql!: {err}");
    }

    // apply_grel_col mutates a clone and reports zero changes cleanly
    #[test]
    fn apply_grel_col_mutates_and_noop() {
        let grid = demo_grid();
        let (next, changed) = apply_grel_col(&grid, 0, "value.toUppercase()").unwrap();
        assert!(changed > 0);
        assert_ne!(next.rows()[0].get(0), grid.rows()[0].get(0));
        let (_same, zero) = apply_grel_col(&grid, 0, "value").unwrap();
        assert_eq!(zero, 0);
        assert!(apply_grel_col(&grid, 99, "value").is_err());
    }

    // demo grid satisfies row, column, and cell budget limits
    #[test]
    fn vld_grid_budget_accepts_demo() {
        let grid = demo_grid();
        assert!(vld_grid_budget(&grid).is_ok());
    }
}
