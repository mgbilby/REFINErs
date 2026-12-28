//! Terminal query console panel — wasm32 only.
//!
//! All command parsing and result formatting lives in `terminal.rs`
//! (target-agnostic, host-tested) and the GREL preview in `state.rs`;
//! this module only wires dioxus signals/events to them and to the
//! DuckDB engine (`crate::duckdb`). The console renders at the bottom
//! of the app shell's right column and is persona-gated under the
//! sql-input module together with the SQL panel (see `App`).

use dioxus::prelude::*;
use refiners_core::Grid;

use crate::state;
use crate::terminal::{self, TerminalLine};

const PANEL_STYLE: &str =
    "border: 1px solid #ddd; border-radius: 4px; padding: 8px; margin-bottom: 12px;";
const BAR_STYLE: &str = "display: flex; gap: 6px; align-items: center; margin: 6px 0; flex-wrap: wrap;";
const BUTTON_STYLE: &str = "font-size: 0.9rem; padding: 3px 10px;";
const HINT_STYLE: &str = "font-size: 0.8rem; color: #666;";
const SCROLLBACK_STYLE: &str = "max-height: 240px; overflow-y: auto; background: #f8f8f8; border: 1px solid #ddd; border-radius: 4px; padding: 6px; font-family: ui-monospace, monospace; font-size: 0.8rem;";
const LINE_STYLE: &str = "white-space: pre-wrap; word-break: break-all; padding: 1px 0;";
const LINE_ERR_STYLE: &str =
    "white-space: pre-wrap; word-break: break-all; padding: 1px 0; color: #b00020;";

fn info(text: String) -> TerminalLine {
    TerminalLine {
        text,
        is_error: false,
    }
}

fn error(text: String) -> TerminalLine {
    TerminalLine {
        text,
        is_error: true,
    }
}

/// Executes one parsed console command, appending output lines to the
/// scrollback. `clear` empties the scrollback instead. Engine commands
/// report a clear error when DuckDB is unavailable.
async fn run_command(
    command_text: String,
    grid: Grid,
    duckdb_available: bool,
    mut lines: Signal<Vec<TerminalLine>>,
) {
    let mut out: Vec<TerminalLine> = vec![info(format!("> {command_text}"))];
    let mut clear = false;
    match terminal::parse_command(&command_text, &grid) {
        Err(e) => out.push(error(e)),
        Ok(terminal::TerminalCommand::Clear) => {
            clear = true;
            out.clear();
        }
        Ok(terminal::TerminalCommand::Help) => {
            for line in terminal::help_lines() {
                out.push(info(line.to_string()));
            }
        }
        Ok(terminal::TerminalCommand::Columns) => {
            for line in terminal::format_columns(&grid) {
                out.push(info(line));
            }
        }
        Ok(terminal::TerminalCommand::Load) => {
            if !duckdb_available {
                out.push(error(
                    "the DuckDB engine is unavailable — 'load' and 'sql' need it".to_string(),
                ));
            } else {
                match crate::duckdb::load_grid_batched(&grid, terminal::TERMINAL_TABLE).await {
                    Ok(n) => out.push(info(format!(
                        "loaded {n} rows into table '{}' — 'sql' queries can now target it",
                        terminal::TERMINAL_TABLE
                    ))),
                    Err(e) => out.push(error(format!("load failed: {e}"))),
                }
            }
        }
        Ok(terminal::TerminalCommand::Sql(query)) => {
            if !duckdb_available {
                out.push(error(
                    "the DuckDB engine is unavailable — 'load' and 'sql' need it".to_string(),
                ));
            } else {
                match crate::duckdb::query(&query).await {
                    Ok(json) => match state::sql_result_table_from_json(&json) {
                        Ok(table) => {
                            for line in terminal::format_sql_result(&table) {
                                out.push(info(line));
                            }
                        }
                        Err(e) => out.push(error(e)),
                    },
                    Err(e) => out.push(error(format!("sql failed: {e}"))),
                }
            }
        }
        Ok(terminal::TerminalCommand::Grel { col, expr }) => {
            match state::preview_grel(&grid, col, &expr, terminal::GREL_PREVIEW_LIMIT) {
                Ok(values) => {
                    let name = grid
                        .column_model()
                        .names()
                        .get(col)
                        .cloned()
                        .unwrap_or_default();
                    for line in
                        terminal::format_grel_preview(col, &name, &values, grid.len())
                    {
                        out.push(info(line));
                    }
                }
                Err(e) => out.push(error(format!("grel failed: {e}"))),
            }
        }
    }
    if clear {
        lines.set(Vec::new());
    } else {
        lines.write().extend(out);
    }
}

/// The terminal query console: a scrollback of command output plus an
/// input row. `grid` is a render-time snapshot passed from `App`;
/// `duckdb_available` gates the engine commands. The panel is rendered
/// by `App` at the bottom of the right column, persona-gated under the
/// sql-input module together with the SQL panel.
#[component]
pub fn TerminalPanel(grid: Grid, duckdb_available: bool) -> Element {
    let mut input = use_signal(String::new);
    let lines = use_signal(Vec::<TerminalLine>::new);
    let mut busy = use_signal(|| false);

    // Shared submit path for the Run button and Enter-to-run. The busy
    // guard lives here so the keyboard path cannot double-submit while
    // a command is running. use_callback replaces the inner closure on
    // every render, so the captured grid prop is always current.
    let on_submit = use_callback(move |_: ()| {
        if busy() {
            return;
        }
        let text = input();
        if text.trim().is_empty() {
            return;
        }
        // Clone in the FnMut body, before the async
        // block (E0507 guard).
        let g = grid.clone();
        spawn(async move {
            busy.set(true);
            run_command(text, g, duckdb_available, lines).await;
            busy.set(false);
        });
        input.set(String::new());
    });

    // Snapshot local keeps the rsx borrows valid (same pattern as the
    // search hit list); has_lines is pre-computed so the rsx `if` does
    // not borrow-then-move the built rows.
    let lines_snapshot = lines();
    let has_lines = !lines_snapshot.is_empty();
    let line_rows: Vec<Element> = lines_snapshot
        .iter()
        .map(|line| {
            let text = line.text.clone();
            let style = if line.is_error {
                LINE_ERR_STYLE
            } else {
                LINE_STYLE
            };
            rsx! {
                div { style: style, "{text}" }
            }
        })
        .collect();

    rsx! {
        div { style: PANEL_STYLE,
            h3 { "Terminal" }
            div { style: SCROLLBACK_STYLE,
                if !has_lines {
                    p { style: HINT_STYLE, "console ready — type 'help' for the command list" }
                }
                {line_rows.into_iter()}
            }
            div { style: BAR_STYLE,
                input {
                    r#type: "text",
                    aria_label: "Terminal command",
                    style: "flex:1; min-width: 200px; font-family: ui-monospace, monospace;",
                    placeholder: "sql SELECT * FROM grid LIMIT 5 · grel name value.toUppercase() · load · columns · help · clear",
                    value: "{input}",
                    oninput: move |evt| input.set(evt.value()),
                    onkeydown: move |evt| {
                        // Enter runs the command; ignore IME
                        // composition keystrokes (CJK input) so a
                        // half-finished composition never submits.
                        if evt.key() == Key::Enter && !evt.is_composing() {
                            on_submit.call(());
                        }
                    },
                }
                button {
                    class: "refiners-btn-primary",
                    style: BUTTON_STYLE,
                    disabled: busy(),
                    onclick: move |_| on_submit.call(()),
                    "Run"
                }
            }
            p { style: HINT_STYLE,
                "commands: sql · grel · load · columns · help · clear — 'sql' runs one read-only statement against the grid's DuckDB copy (table 'grid', loaded with 'load'); 'grel' previews never mutate the grid. Output is capped. Press Enter or click Run to execute."
            }
        }
    }
}
