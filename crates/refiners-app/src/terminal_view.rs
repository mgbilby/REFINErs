//! Terminal query console panel — wasm32 only.
//!
//! All command parsing, SQL-write validation, history navigation,
//! height presets, GREL apply helper, and result formatting live in
//! `terminal.rs` (target-agnostic, host-tested) and the GREL preview in
//! `state.rs`; this module only wires dioxus signals/events to them and
//! to the DuckDB engine (`crate::duckdb`). The console renders as a
//! collapsible VSCode-style bottom drawer in the app shell's right
//! column and is persona-gated under the sql-input module together with
//! the SQL panel (see `App`).

use dioxus::prelude::*;
use refiners_core::Grid;

use crate::state;
use crate::terminal::{self, CmdHistory, DrawerSize, TerminalLine};

const DRAWER_STYLE: &str = "border: 1px solid var(--border); border-radius: 6px; background: var(--surface); color: var(--text); margin-bottom: 12px; overflow: hidden;";
const HDR_STYLE: &str = "display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 6px 10px; background: var(--surface-alt); flex-wrap: wrap;";
const HDR_GRP_STYLE: &str = "display: flex; align-items: center; gap: 6px; flex-wrap: wrap;";
const TOGGLE_BTN_STYLE: &str = "display: inline-flex; align-items: center; gap: 6px; background: transparent; color: var(--text); border: 1px solid transparent; border-radius: 4px; padding: 2px 6px; font-size: 0.85rem; font-weight: 600; cursor: pointer;";
const BADGE_STYLE: &str = "font-size: 0.72rem; color: var(--muted); padding: 1px 6px; border: 1px solid var(--border); border-radius: 999px; background: var(--surface);";
const CHIP_BTN_STYLE: &str = "font-size: 0.75rem; font-family: ui-monospace, monospace; padding: 2px 7px; border-radius: 4px; border: 1px solid var(--border); background: var(--surface); color: var(--text); cursor: pointer;";
const SIZE_BTN_STYLE: &str = "font-size: 0.72rem; font-weight: 600; min-width: 24px; padding: 2px 6px; border-radius: 4px; border: 1px solid var(--border); background: var(--surface); color: var(--muted); cursor: pointer;";
const SIZE_BTN_ACTIVE_STYLE: &str = "font-size: 0.72rem; font-weight: 700; min-width: 24px; padding: 2px 6px; border-radius: var(--radius-control, 6px); border: 1px solid var(--accent); background: var(--accent-bg); color: var(--accent); cursor: pointer;";
const BODY_BORDER_STYLE: &str = "border-top: 1px solid var(--border-hairline, var(--border));";
const BAR_STYLE: &str = "display: flex; gap: 6px; align-items: center; padding: 6px 10px; border-top: 1px solid var(--border-hairline, var(--border)); background: var(--surface); flex-wrap: wrap;";
const PROMPT_STYLE: &str = "font-family: ui-monospace, monospace; font-size: 0.85rem; font-weight: 700; color: var(--accent); user-select: none;";
const INPUT_STYLE: &str = "flex: 1; min-width: 180px; font-family: ui-monospace, monospace; font-size: 0.82rem; padding: 4px 8px; border-radius: var(--radius-control, 6px); border: 1px solid var(--border); background: var(--bg); color: var(--text);";
const BTN_RUN_STYLE: &str = "font-size: 0.8rem; padding: 4px 10px;";
const HINT_STYLE: &str = "font-size: 0.74rem; color: var(--muted); margin: 0;";
const FOOTER_STYLE: &str = "padding: 4px 10px 6px; background: var(--surface); border-top: 1px solid var(--border);";
const LINE_STYLE: &str = "white-space: pre-wrap; word-break: break-word; padding: 1px 0; color: var(--text);";
const LINE_CMD_STYLE: &str = "white-space: pre-wrap; word-break: break-word; padding: 2px 0 1px; color: var(--accent); font-weight: 600;";
const LINE_ERR_STYLE: &str = "white-space: pre-wrap; word-break: break-word; padding: 1px 0; color: var(--cell-error-fg);";

const QUICK_CMDS: [&str; 5] = ["columns", "load", "revert", "help", "clear"];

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

/// Executes a validated `sql!` statement via unload → execute → reload:
/// stages `snapshot` into [`terminal::TERMINAL_RAW_TABLE`], materializes
/// real column names into [`terminal::TERMINAL_TABLE`], runs `stmt`,
/// reads the resulting table back, validates import budgets, and returns
/// `(new_grid, summary)` only on full success.
async fn run_sql_write(snapshot: &Grid, stmt: &str) -> Result<(Option<Grid>, String), String> {
    terminal::vld_write_sql(stmt)?;
    crate::duckdb::load_grid_batched(snapshot, terminal::TERMINAL_RAW_TABLE)
        .await
        .map_err(|e| format!("unload failed: {e}"))?;
    let names: Vec<String> = snapshot.column_model().names().to_vec();
    let plan = state::sql_named_table_plan(
        terminal::TERMINAL_RAW_TABLE,
        terminal::TERMINAL_TABLE,
        &names,
    )?;
    // Best-effort drop in case a prior run created a view with the same name.
    let _ = crate::duckdb::query(&plan.drop_view_sql).await;
    crate::duckdb::query(&plan.create_table_sql)
        .await
        .map_err(|e| format!("staging table failed: {e}"))?;
    crate::duckdb::query(stmt)
        .await
        .map_err(|e| format!("write failed: {e}"))?;
    let readback_sql = format!(
        "SELECT * FROM {}",
        refiners_export::sql_exporter::escape_identifier(terminal::TERMINAL_TABLE)
    );
    let after_json = crate::duckdb::query(&readback_sql)
        .await
        .map_err(|e| format!("reload failed: {e}"))?;
    let apply = state::plan_sql_table_apply(
        snapshot,
        &after_json,
        Some(&plan.real_columns),
        &plan.shadow_columns,
        &plan.real_columns,
    )?;
    match apply {
        state::SqlGridApply::NoChanges => Ok((
            None,
            "sql! ran — 0 cells changed; grid unchanged".to_string(),
        )),
        state::SqlGridApply::Operation { op, changed_cells } => {
            let mut next_grid = snapshot.clone();
            op.apply(&mut next_grid)
                .map_err(|e| format!("apply failed: {e}"))?;
            terminal::vld_grid_budget(&next_grid)?;
            Ok((
                Some(next_grid),
                format!(
                    "sql! applied: {changed_cells} cell(s) updated (use 'revert' to restore; main Undo stack is separate)"
                ),
            ))
        }
        state::SqlGridApply::ReplaceGrid {
            grid: next_grid,
            rows,
            cols,
        } => {
            terminal::vld_grid_budget(&next_grid)?;
            Ok((
                Some(next_grid),
                format!(
                    "sql! applied: {rows} row(s) × {cols} col(s) (use 'revert' to restore; main Undo stack is separate)"
                ),
            ))
        }
    }
}

/// Executes one parsed console command, appending output lines to the
/// scrollback. Write commands (`sql!`, `apply`/`transform`) save a 1-step
/// snapshot into `prev_grid` and only replace `grid` on full success.
async fn run_command(
    command_text: String,
    mut grid: Signal<Grid>,
    mut prev_grid: Signal<Option<Grid>>,
    duckdb_available: bool,
    mut lines: Signal<Vec<TerminalLine>>,
) {
    let snapshot = grid.read().clone();
    let mut out: Vec<TerminalLine> = vec![info(format!("> {command_text}"))];
    let mut clear = false;
    match terminal::parse_command(&command_text, &snapshot) {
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
            for line in terminal::format_columns(&snapshot) {
                out.push(info(line));
            }
        }
        Ok(terminal::TerminalCommand::Revert) => {
            let saved = prev_grid.read().clone();
            match saved {
                Some(old) => {
                    let rows = old.len();
                    let cols = old.column_model().len();
                    grid.set(old);
                    prev_grid.set(None);
                    out.push(info(format!(
                        "reverted last terminal write ({rows} row(s) × {cols} col(s))"
                    )));
                }
                None => out.push(error(
                    "nothing to revert — no terminal write has been applied yet".to_string(),
                )),
            }
        }
        Ok(terminal::TerminalCommand::Load) => {
            if !duckdb_available {
                out.push(error(
                    "the DuckDB engine is unavailable — 'load', 'sql', and 'sql!' need it"
                        .to_string(),
                ));
            } else {
                match crate::duckdb::load_grid_batched(&snapshot, terminal::TERMINAL_TABLE).await {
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
                    "the DuckDB engine is unavailable — 'load', 'sql', and 'sql!' need it"
                        .to_string(),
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
        Ok(terminal::TerminalCommand::SqlWrite(stmt)) => {
            if !duckdb_available {
                out.push(error(
                    "the DuckDB engine is unavailable — 'load', 'sql', and 'sql!' need it"
                        .to_string(),
                ));
            } else {
                match run_sql_write(&snapshot, &stmt).await {
                    Ok((Some(next_grid), msg)) => {
                        prev_grid.set(Some(snapshot));
                        grid.set(next_grid);
                        out.push(info(msg));
                    }
                    Ok((None, msg)) => out.push(info(msg)),
                    Err(e) => out.push(error(format!("sql! aborted (grid unchanged): {e}"))),
                }
            }
        }
        Ok(terminal::TerminalCommand::Grel { col, expr }) => {
            match state::preview_grel(&snapshot, col, &expr, terminal::GREL_PREVIEW_LIMIT) {
                Ok(values) => {
                    let name = snapshot
                        .column_model()
                        .names()
                        .get(col)
                        .cloned()
                        .unwrap_or_default();
                    for line in terminal::format_grel_preview(col, &name, &values, snapshot.len()) {
                        out.push(info(line));
                    }
                }
                Err(e) => out.push(error(format!("grel failed: {e}"))),
            }
        }
        Ok(terminal::TerminalCommand::Apply { col, expr }) => {
            match terminal::apply_grel_col(&snapshot, col, &expr) {
                Ok((next_grid, changed)) => {
                    let name = snapshot
                        .column_model()
                        .names()
                        .get(col)
                        .cloned()
                        .unwrap_or_default();
                    if changed == 0 {
                        out.push(info(format!(
                            "apply on col {col} ('{name}') — 0 cells changed"
                        )));
                    } else {
                        prev_grid.set(Some(snapshot));
                        grid.set(next_grid);
                        out.push(info(format!(
                            "applied to col {col} ('{name}'): {changed} cell(s) updated (use 'revert' to restore; main Undo stack is separate)"
                        )));
                    }
                }
                Err(e) => out.push(error(format!("apply failed (grid unchanged): {e}"))),
            }
        }
    }
    if clear {
        lines.set(Vec::new());
    } else {
        lines.write().extend(out);
    }
}

/// The collapsible VSCode-style bottom query console: header bar with
/// height presets (`S / M / L`) and quick-action chips, scrollable
/// output log, and a prompt row with `ArrowUp`/`ArrowDown` history
/// recall, `Escape`-to-collapse, read-only `sql`/`grel`, transactional
/// write commands (`sql!` unload → execute → reload and
/// `apply`/`transform`), and 1-step `revert`.
#[component]
pub fn TerminalPanel(grid: Signal<Grid>, duckdb_available: bool) -> Element {
    let mut input = use_signal(String::new);
    let lines = use_signal(Vec::<TerminalLine>::new);
    let mut hist = use_signal(CmdHistory::new);
    let prev_grid = use_signal(|| Option::<Grid>::None);
    let mut busy = use_signal(|| false);
    let mut collapsed = use_signal(|| false);
    let mut drawer_sz = use_signal(DrawerSize::default);

    // Shared runner for quick-action chips and form submission; guards
    // against concurrent execution while a command is still running.
    let exec_cmd = use_callback(move |text: String| {
        if busy() || text.trim().is_empty() {
            return;
        }
        spawn(async move {
            busy.set(true);
            run_command(text, grid, prev_grid, duckdb_available, lines).await;
            busy.set(false);
        });
    });

    // Prompt submission records the command in history and clears the
    // input box after launching execution.
    let on_submit = use_callback(move |_: ()| {
        if busy() {
            return;
        }
        let text = input();
        if text.trim().is_empty() {
            return;
        }
        hist.write().push(&text);
        input.set(String::new());
        exec_cmd.call(text);
    });

    let lines_snapshot = lines();
    let line_cnt = lines_snapshot.len();
    let has_lines = line_cnt > 0;
    let has_revert = prev_grid.read().is_some();
    let is_collapsed = collapsed();
    let cur_sz = drawer_sz();
    let scroll_style = format!(
        "max-height: {}px; min-height: 76px; overflow-y: auto; background: var(--bg); color: var(--text); padding: 8px 10px; font-family: ui-monospace, monospace; font-size: 0.8rem; line-height: 1.45;",
        cur_sz.max_height_px()
    );
    let line_rows: Vec<Element> = lines_snapshot
        .iter()
        .map(|line| {
            let text = line.text.clone();
            let style = if line.is_error {
                LINE_ERR_STYLE
            } else if line.text.starts_with("> ") {
                LINE_CMD_STYLE
            } else {
                LINE_STYLE
            };
            rsx! {
                div { style: style, "{text}" }
            }
        })
        .collect();

    let engine_lbl = if duckdb_available {
        "DuckDB R/W"
    } else {
        "GREL R/W"
    };
    let chevron = if is_collapsed { "▸" } else { "▾" };
    let cnt_lbl = if line_cnt == 1 {
        "1 line".to_string()
    } else {
        format!("{line_cnt} lines")
    };

    rsx! {
        section {
            aria_label: "Console drawer",
            style: DRAWER_STYLE,
            onkeydown: move |evt| {
                if evt.key() == Key::Escape && !evt.is_composing() && !collapsed() {
                    collapsed.set(true);
                }
            },
            div { style: HDR_STYLE,
                div { style: HDR_GRP_STYLE,
                    button {
                        r#type: "button",
                        aria_label: "Toggle console panel",
                        aria_expanded: "{!is_collapsed}",
                        aria_controls: "console-panel-body",
                        style: TOGGLE_BTN_STYLE,
                        onclick: move |_| collapsed.set(!is_collapsed),
                        span { aria_hidden: "true", "{chevron}" }
                        span { "Console" }
                    }
                    span { style: BADGE_STYLE, "{engine_lbl}" }
                    span { style: BADGE_STYLE, "{cnt_lbl}" }
                }
                div { style: HDR_GRP_STYLE,
                    div {
                        role: "group",
                        aria_label: "Console height",
                        style: "display: inline-flex; gap: 3px; align-items: center;",
                        for sz in DrawerSize::ALL {
                            {
                                let active = cur_sz == sz;
                                let btn_style = if active {
                                    SIZE_BTN_ACTIVE_STYLE
                                } else {
                                    SIZE_BTN_STYLE
                                };
                                let lbl = sz.lbl();
                                let aria = sz.aria_lbl();
                                rsx! {
                                    button {
                                        r#type: "button",
                                        aria_label: aria,
                                        aria_pressed: "{active}",
                                        style: btn_style,
                                        onclick: move |_| {
                                            drawer_sz.set(sz);
                                            if collapsed() {
                                                collapsed.set(false);
                                            }
                                        },
                                        "{lbl}"
                                    }
                                }
                            }
                        }
                    }
                    div {
                        role: "group",
                        aria_label: "Console quick actions",
                        style: "display: inline-flex; gap: 4px; align-items: center; flex-wrap: wrap;",
                        for cmd in QUICK_CMDS {
                            {
                                let aria = format!("Run {cmd} command");
                                let disabled = busy() || (cmd == "revert" && !has_revert);
                                let title = match cmd {
                                    "load" if !duckdb_available => "DuckDB unavailable",
                                    "load" => "Load current grid into table 'grid'",
                                    "columns" => "List column names and DuckDB mapping",
                                    "revert" if !has_revert => "No terminal write to revert",
                                    "revert" => "Restore grid snapshot from before last terminal write",
                                    "help" => "Show console command help",
                                    _ => "Clear console output",
                                };
                                rsx! {
                                    button {
                                        r#type: "button",
                                        aria_label: "{aria}",
                                        title: title,
                                        style: CHIP_BTN_STYLE,
                                        disabled: disabled,
                                        onclick: move |_| {
                                            if collapsed() {
                                                collapsed.set(false);
                                            }
                                            exec_cmd.call(cmd.to_string());
                                        },
                                        "{cmd}"
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !is_collapsed {
                div { id: "console-panel-body", style: BODY_BORDER_STYLE,
                    div {
                        role: "log",
                        aria_label: "Console output",
                        aria_live: "polite",
                        style: "{scroll_style}",
                        if !has_lines {
                            p { style: HINT_STYLE, "console ready — type 'help' or click a quick action above" }
                        }
                        {line_rows.into_iter()}
                    }
                    div { style: BAR_STYLE,
                        span { aria_hidden: "true", style: PROMPT_STYLE, ">" }
                        input {
                            r#type: "text",
                            aria_label: "Console command",
                            style: INPUT_STYLE,
                            placeholder: "sql SELECT * FROM grid LIMIT 5 · sql! UPDATE grid SET ... · apply name value.trim() · revert",
                            value: "{input}",
                            oninput: move |evt| {
                                hist.write().reset_cursor();
                                input.set(evt.value());
                            },
                            onkeydown: move |evt| {
                                // Ignore IME composition keystrokes (CJK input).
                                if evt.is_composing() {
                                    return;
                                }
                                match evt.key() {
                                    Key::Enter => {
                                        on_submit.call(());
                                    }
                                    Key::ArrowUp => {
                                        evt.prevent_default();
                                        let cur = input();
                                        let recalled = hist.write().prev(&cur).map(str::to_string);
                                        if let Some(txt) = recalled {
                                            input.set(txt);
                                        }
                                    }
                                    Key::ArrowDown => {
                                        evt.prevent_default();
                                        let recalled = hist.write().next_entry().map(str::to_string);
                                        if let Some(txt) = recalled {
                                            input.set(txt);
                                        }
                                    }
                                    Key::Escape => {
                                        collapsed.set(true);
                                    }
                                    _ => {}
                                }
                            },
                        }
                        button {
                            r#type: "button",
                            class: "refiners-btn-primary",
                            aria_label: "Run console command",
                            style: BTN_RUN_STYLE,
                            disabled: busy(),
                            onclick: move |_| on_submit.call(()),
                            "Run"
                        }
                    }
                    div { style: FOOTER_STYLE,
                        p { style: HINT_STYLE,
                            "read: 'sql' / 'grel' · write: 'sql!' (unload→exec→reload) / 'apply' · 1-step 'revert' · ↑/↓ history · Esc collapse"
                        }
                    }
                }
            }
        }
    }
}
