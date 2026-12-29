//! Find and replace modal dialog over `refiners_core::replace::find_replace`.
//!
//! Pure option building, live preview diffing, and undoable `Operation::MassEdit`
//! (or `Operation::Batch` for multi-column edits) construction are host-testable;
//! the `ReplacePanel` Dioxus component is gated on `wasm32`.

use refiners_core::history::Operation;
use refiners_core::replace::{find_replace, ReplaceMode, ReplaceParams};
use refiners_core::value::CellValue;
use refiners_core::Grid;
use std::fmt::Write as _;

/// Maximum number of before/after sample rows shown in the live preview.
pub const MAX_PRV_ROWS: usize = 12;

/// User-selected find-and-replace options.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RplOpts {
    pub search: String,
    pub replace: String,
    /// Target column index, or `None` for all columns.
    pub col_idx: Option<usize>,
    /// Regular expression mode when `true`, literal substring when `false`.
    pub regex: bool,
    /// Case-sensitive matching when `true`.
    pub case_sens: bool,
    /// Match only when the entire cell text matches when `true`.
    pub whole_cell: bool,
    /// Replace only the first match inside each cell when `true`.
    pub first_only: bool,
    /// Search error cell messages when `true`.
    pub include_errs: bool,
}

/// One before/after sample cell for the live match preview table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RplPrvRow {
    pub row_idx: usize,
    pub col_idx: usize,
    pub col_name: String,
    pub before: String,
    pub after: String,
}

/// Summary statistics and sample pairs from a non-mutating preview run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RplPrv {
    pub rpl_cnt: usize,
    pub rows_hit: usize,
    pub cells_hit: usize,
    pub samples: Vec<RplPrvRow>,
}

/// Escapes regex metacharacters so literal text can be anchored safely.
fn esc_regex_lit(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Maps UI [`RplOpts`] into core [`ReplaceParams`] (supporting whole-cell
/// anchoring and case-insensitive regex mode via `(?i)`).
pub fn build_rpl_params(opts: &RplOpts) -> ReplaceParams {
    let cols = opts.col_idx.map_or_else(Vec::new, |idx| vec![idx]);
    if opts.whole_cell {
        let pat = if opts.regex {
            opts.search.clone()
        } else {
            esc_regex_lit(&opts.search)
        };
        let search = if opts.case_sens {
            format!("^(?:{pat})$")
        } else {
            format!("(?i)^(?:{pat})$")
        };
        let replace = if opts.regex {
            opts.replace.clone()
        } else {
            opts.replace.replace('$', "$$")
        };
        ReplaceParams {
            search,
            replace,
            columns: cols,
            mode: ReplaceMode::Regex,
            case_insensitive: false,
            first_only: true,
            include_errors: opts.include_errs,
        }
    } else if opts.regex && !opts.case_sens {
        ReplaceParams {
            search: format!("(?i){}", opts.search),
            replace: opts.replace.clone(),
            columns: cols,
            mode: ReplaceMode::Regex,
            case_insensitive: false,
            first_only: opts.first_only,
            include_errors: opts.include_errs,
        }
    } else {
        ReplaceParams {
            search: opts.search.clone(),
            replace: opts.replace.clone(),
            columns: cols,
            mode: if opts.regex {
                ReplaceMode::Regex
            } else {
                ReplaceMode::Literal
            },
            case_insensitive: !opts.case_sens,
            first_only: opts.first_only,
            include_errors: opts.include_errs,
        }
    }
}

/// Formats a [`CellValue`] concisely for preview display.
fn fmt_cell_txt(val: &CellValue) -> String {
    match val {
        CellValue::Null => String::new(),
        CellValue::String(s) | CellValue::Date(s) => s.clone(),
        CellValue::Error(e) => format!("Error: {e}"),
        other => {
            let mut buf = String::new();
            let _ = write!(&mut buf, "{other}");
            buf
        }
    }
}

/// Computes target column indices for an option set against `width`.
fn target_cols(opts: &RplOpts, width: usize) -> Vec<usize> {
    match opts.col_idx {
        Some(idx) => vec![idx],
        None => (0..width).collect(),
    }
}

/// Runs a non-mutating find-and-replace preview returning match counts and up
/// to `max_samples` before/after cell pairs.
pub fn compute_rpl_prv(grid: &Grid, opts: &RplOpts, max_samples: usize) -> Result<RplPrv, String> {
    if opts.search.is_empty() {
        return Ok(RplPrv::default());
    }
    let params = build_rpl_params(opts);
    let res = find_replace(grid, &params).map_err(|e| e.to_string())?;
    let cols = target_cols(opts, grid.column_model().len());
    let names = grid.column_model().names();
    let mut cells_hit = 0usize;
    let mut samples = Vec::new();
    for (row_idx, (old_row, new_row)) in grid.rows().iter().zip(res.grid.rows().iter()).enumerate() {
        for &col_idx in &cols {
            let old_val = old_row.get(col_idx).expect("row width invariant").value();
            let new_val = new_row.get(col_idx).expect("row width invariant").value();
            if old_val != new_val {
                cells_hit += 1;
                if samples.len() < max_samples {
                    samples.push(RplPrvRow {
                        row_idx,
                        col_idx,
                        col_name: names.get(col_idx).cloned().unwrap_or_default(),
                        before: fmt_cell_txt(old_val),
                        after: fmt_cell_txt(new_val),
                    });
                }
            }
        }
    }
    Ok(RplPrv {
        rpl_cnt: res.replacements,
        rows_hit: res.cells_affected,
        cells_hit,
        samples,
    })
}

/// Builds an undoable [`Operation::MassEdit`] (or single-step
/// [`Operation::Batch`] wrapping per-column `MassEdit`s when multiple columns
/// change). Returns `Ok(None)` when no cells match.
pub fn build_rpl_op(grid: &Grid, opts: &RplOpts) -> Result<Option<(Operation, usize, usize)>, String> {
    let params = build_rpl_params(opts);
    let res = find_replace(grid, &params).map_err(|e| e.to_string())?;
    let cols = target_cols(opts, grid.column_model().len());
    let mut ops = Vec::new();
    let mut cells_hit = 0usize;
    for col_idx in cols {
        let mut new_vals = Vec::new();
        for (row_idx, (old_row, new_row)) in
            grid.rows().iter().zip(res.grid.rows().iter()).enumerate()
        {
            let old_val = old_row.get(col_idx).expect("row width invariant").value();
            let new_val = new_row.get(col_idx).expect("row width invariant").value();
            if old_val != new_val {
                new_vals.push((row_idx, new_val.clone()));
            }
        }
        if !new_vals.is_empty() {
            cells_hit += new_vals.len();
            let op = Operation::mass_edit(grid, col_idx, new_vals).map_err(|e| e.to_string())?;
            ops.push(op);
        }
    }
    if ops.is_empty() {
        return Ok(None);
    }
    let op = if ops.len() == 1 {
        ops.pop().expect("len checked above")
    } else {
        Operation::batch(grid, ops).map_err(|e| e.to_string())?
    };
    Ok(Some((op, cells_hit, res.replacements)))
}

#[cfg(target_arch = "wasm32")]
use dioxus::prelude::*;
#[cfg(target_arch = "wasm32")]
use refiners_core::History;

#[cfg(target_arch = "wasm32")]
const BACKDROP_CSS: &str = "position: fixed; inset: 0; background: rgba(15, 18, 24, 0.34); backdrop-filter: blur(6px); -webkit-backdrop-filter: blur(6px); z-index: 60; display: flex; align-items: flex-start; justify-content: center; padding: 56px 16px 16px; overflow-y: auto;";
#[cfg(target_arch = "wasm32")]
const DIALOG_CSS: &str = "width: min(680px, 100%); background: var(--surface); color: var(--text); border: 1px solid var(--border); border-radius: var(--radius-card, 10px); box-shadow: var(--shadow-sheet, 0 18px 48px rgba(0,0,0,0.22), 0 2px 8px rgba(0,0,0,0.10)); padding: 16px 18px; display: flex; flex-direction: column; gap: 12px;";
#[cfg(target_arch = "wasm32")]
const HDR_CSS: &str = "display: flex; align-items: center; justify-content: space-between; gap: 8px; border-bottom: 1px solid var(--border-hairline, var(--border)); padding-bottom: 8px;";
#[cfg(target_arch = "wasm32")]
const ROW_CSS: &str = "display: flex; align-items: center; gap: 8px; flex-wrap: wrap;";
#[cfg(target_arch = "wasm32")]
const FIELD_CSS: &str = "display: flex; flex-direction: column; gap: 3px; flex: 1; min-width: 180px;";
#[cfg(target_arch = "wasm32")]
const LBL_CSS: &str = "font-size: 0.78rem; color: var(--muted); font-weight: 600;";
#[cfg(target_arch = "wasm32")]
const INPUT_CSS: &str = "width: 100%; box-sizing: border-box; font-family: ui-monospace, monospace; font-size: 0.85rem; padding: 5px 8px; border: 1px solid var(--border); border-radius: var(--radius-control, 6px); background: var(--bg); color: var(--text);";
#[cfg(target_arch = "wasm32")]
const CHK_CSS: &str = "display: inline-flex; align-items: center; gap: 5px; font-size: 0.82rem; color: var(--text); cursor: pointer;";
#[cfg(target_arch = "wasm32")]
const BTN_CSS: &str = "appearance: none; font-size: 0.86rem; line-height: 1.4; padding: 3px 10px; min-height: 28px; border: 1px solid var(--btn-border, rgba(0,0,0,0.14)); border-radius: var(--btn-radius, 7px); background: var(--btn-bg, rgba(255,255,255,0.88)); color: var(--btn-fg, #1d1d1f); cursor: pointer; white-space: nowrap;";
#[cfg(target_arch = "wasm32")]
const ERR_CSS: &str = "background: var(--cell-error-bg); color: var(--cell-error-fg); border: 1px solid var(--cell-error-fg); border-radius: 6px; padding: 6px 10px; font-size: 0.82rem;";
#[cfg(target_arch = "wasm32")]
const OK_CSS: &str = "color: var(--accent); font-size: 0.82rem; font-weight: 600;";
#[cfg(target_arch = "wasm32")]
const HINT_CSS: &str = "font-size: 0.8rem; color: var(--muted); margin: 0;";
#[cfg(target_arch = "wasm32")]
const TBL_WRAP_CSS: &str = "max-height: 220px; overflow: auto; border: 1px solid var(--border); border-radius: var(--radius-control, 6px); background: var(--bg);";
#[cfg(target_arch = "wasm32")]
const TBL_CSS: &str = "width: 100%; border-collapse: collapse; font-size: 0.78rem; font-family: ui-monospace, monospace; font-variant-numeric: tabular-nums;";
#[cfg(target_arch = "wasm32")]
const TH_CSS: &str = "text-align: left; padding: 5px 8px; border-bottom: 1px solid var(--border); background: var(--table-head-bg, var(--surface-alt)); color: var(--text); position: sticky; top: 0;";
#[cfg(target_arch = "wasm32")]
const TD_CSS: &str = "padding: 3px 8px; border-bottom: 1px solid var(--border-hairline, var(--cell-border)); vertical-align: top; word-break: break-word;";

/// Accessible Find & Replace dialog supporting literal/regex matching,
/// case-sensitivity, whole-cell matching, first-only replacement, optional
/// error-cell search, live non-mutating preview, and undoable apply.
#[cfg(target_arch = "wasm32")]
#[component]
pub fn ReplacePanel(
    mut grid: Signal<Grid>,
    mut history: Signal<History>,
    mut grid_data_rev: Signal<u64>,
    default_col: usize,
    on_close: EventHandler<()>,
    mut status: Signal<String>,
    mut status_is_error: Signal<bool>,
) -> Element {
    let col_names = {
        let g = grid.read();
        g.column_model().names().to_vec()
    };
    let init_col = if col_names.is_empty() {
        None
    } else {
        Some(default_col.min(col_names.len() - 1))
    };

    let mut search = use_signal(String::new);
    let mut replace = use_signal(String::new);
    let mut col_idx = use_signal(move || init_col);
    let mut regex = use_signal(|| false);
    let mut case_sens = use_signal(|| false);
    let mut whole_cell = use_signal(|| false);
    let mut first_only = use_signal(|| false);
    let mut include_errs = use_signal(|| false);
    let mut sts_msg = use_signal(String::new);
    let mut sts_err = use_signal(|| false);

    let prv_memo = use_memo(move || {
        let _ = grid_data_rev();
        let opts = RplOpts {
            search: search(),
            replace: replace(),
            col_idx: col_idx(),
            regex: regex(),
            case_sens: case_sens(),
            whole_cell: whole_cell(),
            first_only: first_only(),
            include_errs: include_errs(),
        };
        let g = grid.peek();
        compute_rpl_prv(&g, &opts, MAX_PRV_ROWS)
    });

    let prv_res = prv_memo();
    let has_search = !search().is_empty();
    let can_apply = has_search && matches!(&prv_res, Ok(p) if p.cells_hit > 0);
    let sel_val = col_idx().map_or_else(|| "all".to_string(), |i| i.to_string());

    let apply_now = move |_| {
        let opts = RplOpts {
            search: search(),
            replace: replace(),
            col_idx: col_idx(),
            regex: regex(),
            case_sens: case_sens(),
            whole_cell: whole_cell(),
            first_only: first_only(),
            include_errs: include_errs(),
        };
        let built = {
            let g = grid.peek();
            build_rpl_op(&g, &opts)
        };
        match built {
            Ok(Some((op, cells_hit, rpl_cnt))) => {
                let exec_res = {
                    let mut g = grid.write();
                    let mut h = history.write();
                    h.execute(op, &mut g)
                };
                match exec_res {
                    Ok(()) => {
                        let next_rev = (*grid_data_rev.peek()).wrapping_add(1);
                        grid_data_rev.set(next_rev);
                        let msg = format!("replaced {rpl_cnt} match(es) in {cells_hit} cell(s)");
                        sts_msg.set(msg.clone());
                        sts_err.set(false);
                        status.set(msg);
                        status_is_error.set(false);
                    }
                    Err(e) => {
                        let msg = format!("replace failed: {e}");
                        sts_msg.set(msg.clone());
                        sts_err.set(true);
                        status.set(msg);
                        status_is_error.set(true);
                    }
                }
            }
            Ok(None) => {
                sts_msg.set("no matching cells to replace".to_string());
                sts_err.set(false);
            }
            Err(e) => {
                sts_msg.set(e);
                sts_err.set(true);
            }
        }
    };

    let cur_sts = sts_msg();
    let cur_sts_err = sts_err();

    rsx! {
        div {
            style: BACKDROP_CSS,
            onclick: move |_| on_close.call(()),
            div {
                id: "replace-dialog",
                role: "dialog",
                aria_modal: "true",
                aria_labelledby: "replace-dialog-title",
                style: DIALOG_CSS,
                onclick: move |evt| evt.stop_propagation(),
                onkeydown: move |evt| {
                    if evt.key() == Key::Escape && !evt.is_composing() {
                        evt.stop_propagation();
                        on_close.call(());
                        return;
                    }
                    if evt.key() == Key::Tab && !evt.is_composing() {
                        use wasm_bindgen::JsCast;
                        let shift = evt.modifiers().shift();
                        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
                            return;
                        };
                        let Some(dlg) = doc.get_element_by_id("replace-dialog") else {
                            return;
                        };
                        let sel = "button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex=\"-1\"])";
                        let Ok(list) = dlg.query_selector_all(sel) else {
                            return;
                        };
                        let len = list.length();
                        if len == 0 {
                            return;
                        }
                        let active = doc.active_element();
                        let first = list.item(0);
                        let last = list.item(len - 1);
                        let at_first = active.as_ref().zip(first.as_ref()).is_some_and(|(a, b)| a.is_same_node(Some(b)));
                        let at_last = active.as_ref().zip(last.as_ref()).is_some_and(|(a, b)| a.is_same_node(Some(b)));
                        if shift && at_first {
                            if let Some(el) = last.and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok()) {
                                evt.prevent_default();
                                let _ = el.focus();
                            }
                        } else if !shift && at_last {
                            if let Some(el) = first.and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok()) {
                                evt.prevent_default();
                                let _ = el.focus();
                            }
                        }
                    }
                },
                div { style: HDR_CSS,
                    h3 { id: "replace-dialog-title", style: "margin: 0; font-size: 0.98rem;", "Find & Replace" }
                    button {
                        r#type: "button",
                        aria_label: "Close find and replace",
                        title: "Close (Esc)",
                        style: BTN_CSS,
                        onclick: move |_| on_close.call(()),
                        "Close"
                    }
                }
                div { style: ROW_CSS,
                    label { style: "display: flex; flex-direction: column; gap: 3px; min-width: 160px;",
                        span { style: LBL_CSS, "Column" }
                        select {
                            aria_label: "Target column",
                            style: INPUT_CSS,
                            value: "{sel_val}",
                            onchange: move |evt| {
                                let v = evt.value();
                                if v == "all" {
                                    col_idx.set(None);
                                } else if let Ok(idx) = v.parse::<usize>() {
                                    col_idx.set(Some(idx));
                                }
                            },
                            option { value: "all", selected: sel_val == "all", "All columns" }
                            for (i, name) in col_names.iter().enumerate() {
                                option {
                                    key: "{i}",
                                    value: "{i}",
                                    selected: col_idx() == Some(i),
                                    "{name}"
                                }
                            }
                        }
                    }
                    label { style: FIELD_CSS,
                        span { style: LBL_CSS, "Find" }
                        input {
                            r#type: "text",
                            aria_label: "Find text or pattern",
                            style: INPUT_CSS,
                            placeholder: if regex() { r"Regex pattern (e.g. (\w+), (\w+))" } else { "Text to find" },
                            value: "{search}",
                            autofocus: true,
                            oninput: move |evt| {
                                search.set(evt.value());
                                if !sts_msg.peek().is_empty() {
                                    sts_msg.set(String::new());
                                }
                            },
                        }
                    }
                    label { style: FIELD_CSS,
                        span { style: LBL_CSS, "Replace with" }
                        input {
                            r#type: "text",
                            aria_label: "Replacement text",
                            style: INPUT_CSS,
                            placeholder: if regex() { "Replacement ($1, $2 for groups)" } else { "Replacement text" },
                            value: "{replace}",
                            oninput: move |evt| {
                                replace.set(evt.value());
                                if !sts_msg.peek().is_empty() {
                                    sts_msg.set(String::new());
                                }
                            },
                        }
                    }
                }
                div { style: ROW_CSS,
                    label { style: CHK_CSS,
                        input {
                            r#type: "checkbox",
                            aria_label: "Use regular expression",
                            checked: regex(),
                            onchange: move |evt| regex.set(evt.checked()),
                        }
                        "Regex"
                    }
                    label { style: CHK_CSS,
                        input {
                            r#type: "checkbox",
                            aria_label: "Case-sensitive match",
                            checked: case_sens(),
                            onchange: move |evt| case_sens.set(evt.checked()),
                        }
                        "Case-sensitive"
                    }
                    label { style: CHK_CSS,
                        input {
                            r#type: "checkbox",
                            aria_label: "Match whole cell",
                            checked: whole_cell(),
                            onchange: move |evt| whole_cell.set(evt.checked()),
                        }
                        "Whole cell"
                    }
                    label { style: CHK_CSS,
                        input {
                            r#type: "checkbox",
                            aria_label: "Replace first match only",
                            checked: first_only(),
                            onchange: move |evt| first_only.set(evt.checked()),
                        }
                        "First only"
                    }
                    label { style: CHK_CSS,
                        input {
                            r#type: "checkbox",
                            aria_label: "Include error cells",
                            checked: include_errs(),
                            onchange: move |evt| include_errs.set(evt.checked()),
                        }
                        "Include errors"
                    }
                }
                if !cur_sts.is_empty() {
                    if cur_sts_err {
                        div { role: "alert", style: ERR_CSS, "{cur_sts}" }
                    } else {
                        div { role: "status", style: OK_CSS, "{cur_sts}" }
                    }
                }
                match prv_res {
                    Err(err_txt) => rsx! {
                        div { role: "alert", style: ERR_CSS, "{err_txt}" }
                    },
                    Ok(_) if !has_search => rsx! {
                        p { style: HINT_CSS, title: "Matches are previewed live without modifying the grid; Apply creates one undoable operation", "Type to preview matches." }
                    },
                    Ok(prv) if prv.cells_hit == 0 => rsx! {
                        p { role: "status", aria_live: "polite", style: HINT_CSS, "No matching cells found." }
                    },
                    Ok(prv) => rsx! {
                        div { style: "display: flex; flex-direction: column; gap: 6px;",
                            p { role: "status", aria_live: "polite", style: HINT_CSS,
                                "{prv.rpl_cnt} match(es) in {prv.cells_hit} cell(s) across {prv.rows_hit} row(s)"
                                if prv.cells_hit > prv.samples.len() {
                                    " (showing first {prv.samples.len()})"
                                }
                            }
                            div { style: TBL_WRAP_CSS,
                                table { style: TBL_CSS, aria_label: "Replacement preview",
                                    thead {
                                        tr {
                                            th { scope: "col", style: TH_CSS, "Row" }
                                            th { scope: "col", style: TH_CSS, "Column" }
                                            th { scope: "col", style: TH_CSS, "Before" }
                                            th { scope: "col", style: TH_CSS, "After" }
                                        }
                                    }
                                    tbody {
                                        for item in prv.samples.iter() {
                                            tr { key: "{item.row_idx}-{item.col_idx}",
                                                td { style: TD_CSS, "{item.row_idx + 1}" }
                                                td { style: TD_CSS, "{item.col_name}" }
                                                td { style: TD_CSS, "{item.before}" }
                                                td { style: TD_CSS, "{item.after}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                }
                div { style: "display: flex; justify-content: flex-end; gap: 8px; border-top: 1px solid var(--border); padding-top: 8px;",
                    button {
                        r#type: "button",
                        style: BTN_CSS,
                        onclick: move |_| on_close.call(()),
                        "Cancel"
                    }
                    button {
                        r#type: "button",
                        class: "refiners-btn-primary",
                        aria_label: "Apply replacements",
                        style: BTN_CSS,
                        disabled: !can_apply,
                        onclick: apply_now,
                        "Apply"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use refiners_core::column::ColumnModel;
    use refiners_core::history::History;
    use refiners_core::row::Row;

    fn mk_grid(names: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap();
        let grid_rows: Vec<Row> = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, grid_rows).unwrap()
    }

    // Verifies literal preview reports counts/samples without mutating grid.
    #[test]
    fn rpl_prv_literal_no_mut() {
        let grid = mk_grid(
            &["a", "b"],
            vec![
                vec![CellValue::string("foo bar foo"), CellValue::string("foo")],
                vec![CellValue::string("baz"), CellValue::string("FOO")],
            ],
        );
        let opts = RplOpts {
            search: "foo".to_string(),
            replace: "qux".to_string(),
            col_idx: Some(0),
            ..RplOpts::default()
        };
        let prv = compute_rpl_prv(&grid, &opts, MAX_PRV_ROWS).unwrap();
        assert_eq!(prv.rpl_cnt, 2);
        assert_eq!(prv.cells_hit, 1);
        assert_eq!(prv.rows_hit, 1);
        assert_eq!(prv.samples[0].before, "foo bar foo");
        assert_eq!(prv.samples[0].after, "qux bar qux");
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("foo bar foo")
        );
    }

    // Checks whole-cell literal match handles case sensitivity and dollar signs.
    #[test]
    fn rpl_prv_whole_cell_lit() {
        let grid = mk_grid(
            &["text"],
            vec![
                vec![CellValue::string("cat")],
                vec![CellValue::string("CAT")],
                vec![CellValue::string("caterpillar")],
            ],
        );
        let mut opts = RplOpts {
            search: "cat".to_string(),
            replace: "$10".to_string(),
            whole_cell: true,
            case_sens: false,
            ..RplOpts::default()
        };
        let prv = compute_rpl_prv(&grid, &opts, 10).unwrap();
        assert_eq!(prv.cells_hit, 2);
        assert_eq!(prv.samples[0].after, "$10");

        opts.case_sens = true;
        let prv2 = compute_rpl_prv(&grid, &opts, 10).unwrap();
        assert_eq!(prv2.cells_hit, 1);
        assert_eq!(prv2.samples[0].before, "cat");
    }

    // Checks regex capture groups and invalid regex error reporting.
    #[test]
    fn rpl_prv_regex_and_err() {
        let grid = mk_grid(&["name"], vec![vec![CellValue::string("Doe, Jane")]]);
        let mut opts = RplOpts {
            search: r"(\w+), (\w+)".to_string(),
            replace: "$2 $1".to_string(),
            regex: true,
            ..RplOpts::default()
        };
        let prv = compute_rpl_prv(&grid, &opts, 5).unwrap();
        assert_eq!(prv.cells_hit, 1);
        assert_eq!(prv.samples[0].after, "Jane Doe");

        opts.search = "[unclosed".to_string();
        assert!(compute_rpl_prv(&grid, &opts, 5).is_err());
    }

    // Verifies single-column apply builds MassEdit with full undo/redo.
    #[test]
    fn rpl_op_single_col_undo() {
        let mut grid = mk_grid(
            &["a", "b"],
            vec![
                vec![CellValue::string("old"), CellValue::string("old")],
                vec![CellValue::string("keep"), CellValue::string("old")],
            ],
        );
        let mut hist = History::new();
        let opts = RplOpts {
            search: "old".to_string(),
            replace: "new".to_string(),
            col_idx: Some(0),
            ..RplOpts::default()
        };
        let (op, cells_hit, rpl_cnt) = build_rpl_op(&grid, &opts).unwrap().unwrap();
        assert!(matches!(op, Operation::MassEdit { col: 0, .. }));
        assert_eq!(cells_hit, 1);
        assert_eq!(rpl_cnt, 1);

        hist.execute(op, &mut grid).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("new")
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("old")
        );
        assert!(hist.undo(&mut grid));
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("old")
        );
        assert!(hist.redo(&mut grid));
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("new")
        );
    }

    // Verifies multi-column apply wraps MassEdits in one undoable Batch.
    #[test]
    fn rpl_op_all_cols_batch() {
        let mut grid = mk_grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::string("x")]],
        );
        let mut hist = History::new();
        let opts = RplOpts {
            search: "x".to_string(),
            replace: "y".to_string(),
            col_idx: None,
            ..RplOpts::default()
        };
        let (op, cells_hit, _) = build_rpl_op(&grid, &opts).unwrap().unwrap();
        assert!(matches!(op, Operation::Batch { .. }));
        assert_eq!(cells_hit, 2);

        hist.execute(op, &mut grid).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("y")
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("y")
        );
        assert!(hist.undo(&mut grid));
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("x")
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("x")
        );
    }

    // Checks first_only, include_errs, and no-match None result.
    #[test]
    fn rpl_opts_first_and_errs() {
        let grid = mk_grid(
            &["t"],
            vec![
                vec![CellValue::string("a a")],
                vec![CellValue::Error("a err".to_string())],
            ],
        );
        let opts = RplOpts {
            search: "a".to_string(),
            replace: "b".to_string(),
            first_only: true,
            include_errs: true,
            ..RplOpts::default()
        };
        let prv = compute_rpl_prv(&grid, &opts, 5).unwrap();
        assert_eq!(prv.rpl_cnt, 2);
        assert_eq!(prv.samples[0].after, "b a");
        assert_eq!(prv.samples[1].after, "Error: b err");

        let none_opts = RplOpts {
            search: "zzz".to_string(),
            ..RplOpts::default()
        };
        assert!(build_rpl_op(&grid, &none_opts).unwrap().is_none());
    }

    // Ensures empty search produces empty preview instead of an error.
    #[test]
    fn rpl_empty_search_clean() {
        let grid = mk_grid(&["a"], vec![vec![CellValue::string("hi")]]);
        let prv = compute_rpl_prv(&grid, &RplOpts::default(), 5).unwrap();
        assert_eq!(prv, RplPrv::default());
    }
}
