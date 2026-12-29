//! Pure view components for the REFINErs shell (wasm32 only).
//!
//! These components take plain data props (no signals) and only render;
//! all interactive state lives in `app.rs`. Complex pieces are computed
//! as `Element`s in plain Rust before `rsx!` and dropped in via `{expr}`,
//! which keeps the rsx! macro input simple.

use std::borrow::Cow;

use dioxus::prelude::*;
use refiners_core::facet::{
    blank_facet, boolean_facet, cell_type_facet, duplicates_facet, flag_facet, hidden_char_facet,
    star_facet, text_length_facet, word_facet, FacetValueLabels,
};
use refiners_core::{
    numeric_facet, text_facet, Cell, CellValue, Grid, GridMode, NumericFacetStats, OnError,
    ReconJudgment, RefineError, Row,
};

const TABLE_STYLE: &str = "border-collapse: collapse; font-size: 0.88rem; width: 100%;";
const HEADER_STYLE: &str =
    "border: 1px solid var(--table-head-border, #c5cdd6); padding: 6px 10px; background: var(--table-head-bg, #eef2f6); text-align: left; font-weight: 600;";
// Grid cell, null, error, recon, focus, and record-start styles live in
// state::THEME_STYLE under `.refiners-root .refiners-grid ...` so toggling
// Rows/Records mode or reordering sorted rows never rewrites inline style
// declarations on every <td>.
const FOCUS_ROW_STYLE: &str = "background: var(--row-focus-bg, #fff3e0);";
const PANEL_STYLE: &str = "font-size: 0.9rem;";
const ERROR_TEXT_STYLE: &str = "color: #b00020;";
const BAR_STYLE: &str = "display: flex; align-items: flex-end; gap: 1px; height: 60px; margin: 4px 0;";
const FORM_ROW_STYLE: &str = "display: flex; align-items: center; gap: 6px; margin: 6px 0;";
const BAR_CELL_STYLE: &str = "background: #4a90d9; height: 100%;";

/// Renders a cell value as display text without allocating for Null or String cells.
fn cell_text(value: &CellValue) -> Cow<'_, str> {
    match value {
        CellValue::Null => Cow::Borrowed("null"),
        CellValue::String(s) if s.is_empty() => Cow::Borrowed("\"\""),
        CellValue::String(s) => Cow::Borrowed(s.as_str()),
        other => Cow::Owned(other.to_string()),
    }
}

/// Returns the static CSS class for a data cell without allocating.
/// Record-start top borders are applied via `tr.refiners-rec-start > td` so
/// toggling Rows/Records mode never mutates individual `<td>` elements.
#[inline]
fn cell_class(cell: &Cell, focused: bool) -> &'static str {
    if let Some(recon) = cell.recon() {
        match (recon.judgment, focused) {
            (ReconJudgment::None, false) => "refiners-recon-none",
            (ReconJudgment::None, true) => "refiners-recon-none refiners-cell-focus",
            (ReconJudgment::Matched, false) => "refiners-recon-matched",
            (ReconJudgment::Matched, true) => "refiners-recon-matched refiners-cell-focus",
            (ReconJudgment::New, false) => "refiners-recon-new",
            (ReconJudgment::New, true) => "refiners-recon-new refiners-cell-focus",
            (ReconJudgment::Error, false) => "refiners-recon-error",
            (ReconJudgment::Error, true) => "refiners-recon-error refiners-cell-focus",
        }
    } else {
        match (cell.value(), focused) {
            (CellValue::Null, false) => "refiners-cell-null",
            (CellValue::Null, true) => "refiners-cell-null refiners-cell-focus",
            (CellValue::Error(_), false) => "refiners-cell-error",
            (CellValue::Error(_), true) => "refiners-cell-error refiners-cell-focus",
            (_, false) => "",
            (_, true) => "refiners-cell-focus",
        }
    }
}

/// Matches `refiners_core::grid::is_blank_data` for visible record grouping.
#[inline]
fn is_blank_rec_val(val: &CellValue) -> bool {
    match val {
        CellValue::Null | CellValue::Error(_) => true,
        CellValue::String(s) => s.is_empty(),
        _ => false,
    }
}

/// Matches `refiners_core::grid::row_has_non_key_data` for visible record grouping.
#[inline]
fn row_has_non_key(row: &Row, key_idx: usize) -> bool {
    let cells = row.cells();
    if key_idx < cells.len() {
        cells[..key_idx].iter().any(|c| !is_blank_rec_val(c.value()))
            || cells[key_idx + 1..]
                .iter()
                .any(|c| !is_blank_rec_val(c.value()))
    } else {
        cells.iter().any(|c| !is_blank_rec_val(c.value()))
    }
}

/// Computes `(record_index, is_record_start)` strictly for `row_idxs` in a
/// single pass up to `max(row_idxs)` — avoiding full-grid `records()` and
/// `row_record_indices()` allocations when toggling Rows ↔ Records mode.
fn visible_record_meta(grid: &Grid, row_idxs: &[usize]) -> Vec<(usize, bool)> {
    let row_cnt = grid.len();
    if row_idxs.is_empty() || row_cnt == 0 {
        return Vec::new();
    }
    let col_cnt = grid.column_model().len();
    if col_cnt <= 1 {
        return row_idxs.iter().map(|&r| (r, true)).collect();
    }
    let mut out = vec![(0usize, false); row_idxs.len()];
    let mut order: Vec<(usize, usize)> = row_idxs
        .iter()
        .enumerate()
        .filter(|&(_, &r)| r < row_cnt)
        .map(|(pos, &r)| (r, pos))
        .collect();
    if order.is_empty() {
        return out;
    }
    if !order.windows(2).all(|w| w[0].0 <= w[1].0) {
        order.sort_unstable_by_key(|&(r, _)| r);
    }
    let max_row = order[order.len() - 1].0;
    let key_idx = grid.column_model().key_column_index();
    let mut rec_idx = 0usize;
    let mut prior_key = false;
    let mut cursor = 0usize;
    for (i, row) in grid.rows().iter().take(max_row + 1).enumerate() {
        let key_non_blank = row.get(key_idx).is_some_and(|c| !is_blank_rec_val(c.value()));
        let opens = i == 0 || key_non_blank || !prior_key || !row_has_non_key(row, key_idx);
        if i > 0 && opens {
            rec_idx += 1;
        }
        if key_non_blank {
            prior_key = true;
        }
        while cursor < order.len() && order[cursor].0 == i {
            out[order[cursor].1] = (rec_idx, opens);
            cursor += 1;
        }
        if cursor >= order.len() {
            break;
        }
    }
    out
}

/// Tooltip text describing a cell's recon state (empty when the cell
/// carries no recon data).
fn recon_title(cell: &Cell) -> String {
    let Some(recon) = cell.recon() else {
        return String::new();
    };
    let mut s = format!("recon judgment: {}", recon.judgment.as_str());
    if let Some(m) = &recon.matched {
        s.push_str(&format!(" — matched: {} ({})", m.name, m.id));
    }
    if let Some(e) = &recon.error {
        s.push_str(&format!(" — {e}"));
    }
    s.push_str(&format!(" — service: {}", recon.service));
    s
}

/// The grid table: one row per grid row, one cell per column. In records
/// mode an extra leading column shows the record index and the first row
/// of each record gets a heavy top border. `focus_cell` is the
/// click-to-jump target from the search panel: the focused row gets a
/// highlight and an element id (`grid-row-{i}`) the app scrolls to, and
/// the focused cell gets a stronger highlight. The table is not
/// virtualized, so the element id is sufficient for scrolling.
#[component]
pub fn GridView(
    grid: Signal<Grid>,
    data_rev: Signal<u64>,
    schema_rev: Signal<u64>,
    row_mark_rev: Signal<u64>,
    grid_mode: Signal<GridMode>,
    focus_cell: Option<(usize, usize)>,
    row_indices: Vec<usize>,
    presentation: crate::state::PresentationMode,
    on_column_action: EventHandler<(usize, crate::state::ColumnAction)>,
    on_cell_edit: EventHandler<crate::state::CellEditRequest>,
    on_recon_pick: EventHandler<crate::state::ReconPickRequest>,
    on_row_mark: EventHandler<(usize, bool)>,
    #[props(default)] on_cell_edit_all: Option<EventHandler<crate::state::CellEditRequest>>,
) -> Element {
    let editing_cell = use_signal(|| None::<(usize, usize)>);
    let editing_value = use_signal(String::new);
    let editing_type = use_signal(|| crate::state::CellEditType::String);
    let editing_error = use_signal(String::new);
    let menu_pos = use_signal(|| None::<(usize, f64, f64, f64)>);
    let _ = data_rev();
    let _ = schema_rev();
    let _ = row_mark_rev();
    let records_mode = grid_mode() == GridMode::Records;
    let is_or_mode = presentation == crate::state::PresentationMode::OpenRefine;
    let active_edit = if is_or_mode { editing_cell() } else { None };
    let grid_sig = grid;
    let grid = grid_sig.peek();
    let col_names = grid.column_model().names();
    // Single forward pass strictly up to max visible row (O(page) on page 0).
    let rec_meta = if records_mode {
        visible_record_meta(&grid, &row_indices)
    } else {
        Vec::new()
    };

    let head_cells: Vec<Element> = col_names
        .iter()
        .enumerate()
        .map(|(c, name)| match presentation {
            crate::state::PresentationMode::Modular => rsx! {
                th { key: "{c}", style: "{HEADER_STYLE}", "{name}" }
            },
            crate::state::PresentationMode::OpenRefine => rsx! {
                ColumnHeaderMenu {
                    key: "{c}",
                    col: c,
                    name: name.clone(),
                    menu_pos,
                    on_column_action,
                }
            },
        })
        .collect();

    let rows_slice = grid.rows();
    let body_rows: Vec<Element> = row_indices
        .iter()
        .enumerate()
        .filter_map(|(pos, &r)| {
            rows_slice.get(r).map(|row| {
                let rec_info = rec_meta.get(pos).copied();
                grid_row(
                    r,
                    row,
                    grid_sig,
                    records_mode,
                    rec_info,
                    focus_cell,
                    active_edit,
                    presentation,
                    editing_cell,
                    editing_value,
                    editing_type,
                    editing_error,
                    on_cell_edit,
                    on_cell_edit_all,
                    on_recon_pick,
                    on_row_mark,
                )
            })
        })
        .collect();

    rsx! {
        table { class: "refiners-grid", style: "{TABLE_STYLE}", aria_label: "Data grid",
            thead {
                tr {
                    if records_mode {
                        th { scope: "col", style: "{HEADER_STYLE}", "rec" }
                    } else {
                        th { scope: "col", style: "{HEADER_STYLE} width: 72px; text-align: right; color: var(--muted);", "#" }
                    }
                    {head_cells.into_iter()}
                }
            }
            tbody { {body_rows.into_iter()} }
        }
    }
}

/// Computes viewport-clamped `(top, left, max_height)` for a column menu popover.
fn calc_col_menu_pos(col_idx: usize) -> (f64, f64, f64) {
    let Some(win) = web_sys::window() else {
        return (120.0, 12.0, 560.0);
    };
    let vw = win
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(1280.0);
    let vh = win
        .inner_height()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(800.0);
    let Some(el) = win
        .document()
        .and_then(|d| d.get_element_by_id(&format!("col-menu-btn-{col_idx}")))
    else {
        return (120.0, 12.0, (vh - 140.0).max(200.0));
    };
    let rect = el.get_bounding_client_rect();
    let est_w = 212.0;
    let left = rect.left().clamp(8.0, (vw - est_w - 8.0).max(8.0));
    let space_below = vh - rect.bottom() - 12.0;
    let space_above = rect.top() - 12.0;
    let (top, max_h) = if space_below >= 300.0 || space_below >= space_above {
        let t = (rect.bottom() + 2.0).clamp(8.0, (vh - 120.0).max(8.0));
        (t, (vh - t - 10.0).max(160.0))
    } else {
        let h = space_above.max(160.0).min(560.0);
        ((rect.top() - h - 2.0).max(8.0), h)
    };
    (top, left, max_h)
}

/// Closes a column-action `<details>` menu after picking an item.
fn close_col_menu(col_idx: usize) {
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(&format!("col-menu-det-{col_idx}")))
    {
        let _ = el.remove_attribute("open");
    }
}

/// Isolated OpenRefine column-action header menu so clicking the menu trigger
/// only re-renders this header cell instead of all visible grid body rows.
#[component]
fn ColumnHeaderMenu(
    col: usize,
    name: String,
    mut menu_pos: Signal<Option<(usize, f64, f64, f64)>>,
    on_column_action: EventHandler<(usize, crate::state::ColumnAction)>,
) -> Element {
    use crate::state::ColumnAction;

    let menu_style = match menu_pos() {
        Some((active_col, top, left, max_h)) if active_col == col => {
            format!("top: {top:.1}px; left: {left:.1}px; max-height: {max_h:.1}px;")
        }
        _ => "top: 96px; left: 16px; max-height: calc(100vh - 110px);".to_string(),
    };
    let fire = move |act: ColumnAction| {
        close_col_menu(col);
        on_column_action.call((col, act));
    };
    rsx! {
        th { scope: "col", style: "{HEADER_STYLE}",
            div { style: "display: flex; align-items: center; gap: 4px;",
                span { "{name}" }
                details {
                    id: "col-menu-det-{col}",
                    style: "position: relative;",
                    onkeydown: move |evt| {
                        if evt.key() == Key::Escape && !evt.is_composing() {
                            evt.stop_propagation();
                            close_col_menu(col);
                            use wasm_bindgen::JsCast;
                            if let Some(btn) = web_sys::window()
                                .and_then(|w| w.document())
                                .and_then(|d| d.get_element_by_id(&format!("col-menu-btn-{col}")))
                                .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
                            {
                                let _ = btn.focus();
                            }
                        }
                    },
                    summary {
                        id: "col-menu-btn-{col}",
                        class: "refiners-col-menu-btn",
                        title: "Column actions",
                        aria_label: "Column menu for {name}",
                        aria_haspopup: "menu",
                        onclick: move |_| {
                            let (top, left, max_h) = calc_col_menu_pos(col);
                            menu_pos.set(Some((col, top, left, max_h)));
                        },
                        span { aria_hidden: "true", "▾" }
                    }
                    div { class: "refiners-col-menu", style: "{menu_style}",
                        div { class: "refiners-menu-group", "Facet" }
                        button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| fire(ColumnAction::TextFacet), "Text facet" }
                        button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| fire(ColumnAction::TextFilter), "Text filter" }
                        div { class: "refiners-menu-group", "Edit cells" }
                        button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| fire(ColumnAction::Transform), "Transform…" }
                        details { style: "padding: 2px 0;",
                            summary { style: "list-style: none; cursor: pointer; padding: 5px 8px; font-size: 0.84rem; color: var(--text); border-radius: 3px;",
                                "Common transforms "
                                span { aria_hidden: "true", "▸" }
                            }
                            div { style: "padding-left: 10px; border-left: 1px solid var(--border); margin-left: 8px;",
                                for transform in crate::state::CommonTransform::ALL {
                                    button {
                                        key: "{transform.label()}",
                                        r#type: "button",
                                        style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 4px 8px; font-size: 0.82rem; cursor: pointer; border-radius: 3px;",
                                        onclick: move |_| fire(ColumnAction::CommonTransform(transform)),
                                        "{transform.label()}"
                                    }
                                }
                            }
                        }
                        button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| fire(ColumnAction::Cluster), "Cluster and edit…" }
                        div { class: "refiners-menu-group", "Edit column" }
                        button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| fire(ColumnAction::ColumnOps), "Column ops / rename" }
                        div { class: "refiners-menu-group", "Sort" }
                        button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| fire(ColumnAction::SortAscending), "Sort ascending (a–z)" }
                        button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| fire(ColumnAction::SortDescending), "Sort descending (z–a)" }
                        button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| fire(ColumnAction::ClearSort), "Clear sort" }
                        div { class: "refiners-menu-group", "Tools" }
                        button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| fire(ColumnAction::Reconcile), "Reconcile…" }
                        button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| fire(ColumnAction::Protect), "Protect / mask…" }
                        button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| fire(ColumnAction::Sql), "Query in SQL" }
                    }
                }
            }
        }
    }
}

/// One table row; in records mode a leading cell shows the record index.
/// `focus_cell` highlights the focused row (and, via `grid_cell`, the
/// focused cell) for click-to-jump.
fn grid_row(
    r: usize,
    row: &Row,
    grid_sig: Signal<Grid>,
    records_mode: bool,
    rec_info: Option<(usize, bool)>,
    focus_cell: Option<(usize, usize)>,
    active_edit: Option<(usize, usize)>,
    presentation: crate::state::PresentationMode,
    editing_cell: Signal<Option<(usize, usize)>>,
    editing_value: Signal<String>,
    editing_type: Signal<crate::state::CellEditType>,
    editing_error: Signal<String>,
    on_cell_edit: EventHandler<crate::state::CellEditRequest>,
    on_cell_edit_all: Option<EventHandler<crate::state::CellEditRequest>>,
    on_recon_pick: EventHandler<crate::state::ReconPickRequest>,
    on_row_mark: EventHandler<(usize, bool)>,
) -> Element {
    let (rec_idx, record_start) = rec_info.unwrap_or((0, false));
    let row_focused = focus_cell.is_some_and(|(fr, _)| fr == r);
    let row_style = if row_focused { FOCUS_ROW_STYLE } else { "" };
    let row_class = match (row_focused, record_start) {
        (true, true) => "refiners-row-focus refiners-rec-start",
        (true, false) => "refiners-row-focus",
        (false, true) => "refiners-rec-start",
        (false, false) => "",
    };
    let cells: Vec<Element> = row
        .cells()
        .iter()
        .enumerate()
        .map(|(c, cell)| {
            grid_cell(
                r,
                c,
                cell,
                grid_sig,
                focus_cell == Some((r, c)),
                active_edit,
                presentation,
                editing_cell,
                editing_value,
                editing_type,
                editing_error,
                on_cell_edit,
                on_cell_edit_all,
                on_recon_pick,
            )
        })
        .collect();

    rsx! {
        tr { key: "{r}", id: "grid-row-{r}", style: "{row_style}", class: "{row_class}",
            if records_mode {
                td { "{rec_idx}" }
            } else {
                {
                    let starred = row.starred();
                    let flagged = row.flagged();
                    let star_glyph = if starred { "★" } else { "☆" };
                    let flag_glyph = if flagged { "⚑" } else { "⚐" };
                    let star_color = if starred { "#8a5a00" } else { "var(--muted)" };
                    let flag_color = if flagged { "#b00020" } else { "var(--muted)" };
                    rsx! {
                        td { class: "refiners-cell-rownum",
                            button {
                                r#type: "button",
                                aria_label: if starred { "Unstar row" } else { "Star row" },
                                title: if starred { "Unstar row" } else { "Star row" },
                                style: "background: none; border: none; padding: 0 2px; cursor: pointer; font-size: 0.85rem; color: {star_color};",
                                onclick: move |_| on_row_mark.call((r, true)),
                                "{star_glyph}"
                            }
                            button {
                                r#type: "button",
                                aria_label: if flagged { "Unflag row" } else { "Flag row" },
                                title: if flagged { "Unflag row" } else { "Flag row" },
                                style: "background: none; border: none; padding: 0 2px; cursor: pointer; font-size: 0.85rem; color: {flag_color};",
                                onclick: move |_| on_row_mark.call((r, false)),
                                "{flag_glyph}"
                            }
                            "{r + 1}."
                        }
                    }
                }
            }
            {cells.into_iter()}
        }
    }
}

/// One table cell; the first row of a record gets a heavy top border via its
/// parent `tr.refiners-rec-start`. Cells carrying recon data are styled by
/// judgment state (overriding value-based styling), get a tooltip with details,
/// and show an inline candidate selector when candidates are present. Cells
/// carrying data-extension properties get a marker and their property key-value
/// pairs appended to the tooltip.
fn grid_cell(
    row: usize,
    c: usize,
    cell: &Cell,
    grid_sig: Signal<Grid>,
    focused: bool,
    active_edit: Option<(usize, usize)>,
    presentation: crate::state::PresentationMode,
    mut editing_cell: Signal<Option<(usize, usize)>>,
    mut editing_value: Signal<String>,
    mut editing_type: Signal<crate::state::CellEditType>,
    mut editing_error: Signal<String>,
    on_cell_edit: EventHandler<crate::state::CellEditRequest>,
    on_cell_edit_all: Option<EventHandler<crate::state::CellEditRequest>>,
    on_recon_pick: EventHandler<crate::state::ReconPickRequest>,
) -> Element {
    let value = cell.value();
    let cls = cell_class(cell, focused);
    let text = cell_text(value);
    let has_recon = cell.recon().is_some();
    let has_ext = cell.ext_data().is_some();
    let title = if !has_recon && !has_ext {
        String::new()
    } else if !has_ext {
        recon_title(cell)
    } else {
        let ext = crate::state::format_ext_data(cell);
        if !has_recon {
            format!("data extension: {ext}")
        } else {
            let recon = recon_title(cell);
            format!("{recon} — data extension: {ext}")
        }
    };
    let is_or_mode = presentation == crate::state::PresentationMode::OpenRefine;
    let is_editing = is_or_mode && active_edit == Some((row, c));
    let edit_btn_css = "font-size: 0.72rem; padding: 1px 5px; cursor: pointer; color: var(--btn-fg, #1d1d1f); background: var(--btn-bg, #ffffff); border: 1px solid var(--btn-border, #b8c2cc); border-radius: 3px;";
    rsx! {
        td { key: "{c}", class: "{cls}", title: "{title}",
            if is_editing {
                {
                    let current_type = editing_type();
                    let current_err = editing_error();
                    let type_options: Vec<Element> = crate::state::CellEditType::ALL
                        .into_iter()
                        .map(|ty| {
                            let lbl = ty.label();
                            let sel = ty == current_type;
                            rsx! {
                                option { key: "{lbl}", value: "{lbl}", selected: sel, "{lbl}" }
                            }
                        })
                        .collect();
                    rsx! {
                        div {
                            role: "group",
                            aria_label: "Edit cell value",
                            style: "display: flex; flex-direction: column; gap: 2px; min-width: 150px;",
                            // Handle Escape on the wrapper so cancelling works even when
                            // the text input is disabled (Null type) or focus is on buttons.
                            onkeydown: move |evt| {
                                if evt.key() == Key::Escape {
                                    editing_error.set(String::new());
                                    editing_cell.set(None);
                                }
                            },
                            div { style: "display: flex; gap: 3px; align-items: center; flex-wrap: wrap;",
                                select {
                                    aria_label: "Cell value type",
                                    title: "Target CellValue type",
                                    style: "font-size: 0.72rem; padding: 1px 2px;",
                                    onchange: move |evt| {
                                        if let Some(ty) = crate::state::CellEditType::from_label(&evt.value()) {
                                            editing_type.set(ty);
                                            editing_error.set(String::new());
                                        }
                                    },
                                    {type_options.into_iter()}
                                }
                                input {
                                    r#type: "text",
                                    aria_label: "Cell value",
                                    autofocus: true,
                                    disabled: current_type == crate::state::CellEditType::Null,
                                    style: "flex: 1; min-width: 72px; box-sizing: border-box; font: inherit;",
                                    placeholder: match current_type {
                                        crate::state::CellEditType::Date => "YYYY-MM-DD",
                                        crate::state::CellEditType::Boolean => "true / false",
                                        crate::state::CellEditType::Number => "e.g. 42.5",
                                        crate::state::CellEditType::Null => "(null)",
                                        crate::state::CellEditType::String => "",
                                    },
                                    value: "{editing_value}",
                                    title: "Enter to save, Esc to cancel",
                                    oninput: move |evt| {
                                        editing_value.set(evt.value());
                                        if !editing_error.peek().is_empty() {
                                            editing_error.set(String::new());
                                        }
                                    },
                                    onkeydown: move |evt| {
                                        match evt.key() {
                                            Key::Enter => {
                                                let val = editing_value();
                                                let ty = editing_type();
                                                match crate::state::parse_typed_cell_value(&val, ty) {
                                                    Ok(_) => {
                                                        on_cell_edit.call(crate::state::CellEditRequest {
                                                            row,
                                                            col: c,
                                                            value: val,
                                                            value_type: ty,
                                                        });
                                                        editing_error.set(String::new());
                                                        editing_cell.set(None);
                                                    }
                                                    Err(err) => editing_error.set(err),
                                                }
                                            }
                                            Key::Escape => {
                                                editing_error.set(String::new());
                                                editing_cell.set(None);
                                            }
                                            _ => {}
                                        }
                                    },
                                }
                                button {
                                    r#type: "button",
                                    style: "{edit_btn_css}",
                                    onclick: move |_| {
                                        let val = editing_value();
                                        let ty = editing_type();
                                        match crate::state::parse_typed_cell_value(&val, ty) {
                                            Ok(_) => {
                                                on_cell_edit.call(crate::state::CellEditRequest {
                                                    row,
                                                    col: c,
                                                    value: val,
                                                    value_type: ty,
                                                });
                                                editing_error.set(String::new());
                                                editing_cell.set(None);
                                            }
                                            Err(err) => editing_error.set(err),
                                        }
                                    },
                                    "Save"
                                }
                                if let Some(on_edit_all) = on_cell_edit_all {
                                    button {
                                        r#type: "button",
                                        aria_label: "Apply to all identical cells in column",
                                        title: "Replace all identical values in this column in one undoable step",
                                        style: "{edit_btn_css}",
                                        onclick: move |_| {
                                            let val = editing_value();
                                            let ty = editing_type();
                                            match crate::state::parse_typed_cell_value(&val, ty) {
                                                Ok(_) => {
                                                    on_edit_all.call(crate::state::CellEditRequest {
                                                        row,
                                                        col: c,
                                                        value: val,
                                                        value_type: ty,
                                                    });
                                                    editing_error.set(String::new());
                                                    editing_cell.set(None);
                                                }
                                                Err(err) => editing_error.set(err),
                                            }
                                        },
                                        "Apply to all identical"
                                    }
                                } else {
                                    button {
                                        r#type: "button",
                                        disabled: true,
                                        aria_label: "Apply to all identical cells in column",
                                        title: "Replace all identical values in this column (requires on_cell_edit_all handler)",
                                        style: "{edit_btn_css} opacity: 0.65; cursor: not-allowed;",
                                        "Apply to all identical"
                                    }
                                }
                                button {
                                    r#type: "button",
                                    style: "{edit_btn_css}",
                                    onclick: move |_| {
                                        editing_error.set(String::new());
                                        editing_cell.set(None);
                                    },
                                    "Cancel"
                                }
                            }
                            if !current_err.is_empty() {
                                span {
                                    role: "alert",
                                    style: "{ERROR_TEXT_STYLE} font-size: 0.72rem;",
                                    "{current_err}"
                                }
                            }
                        }
                    }
                }
            } else if is_or_mode {
                span {
                    class: "refiners-cell-editable",
                    role: "button",
                    tabindex: "0",
                    aria_label: "Edit cell row {row + 1}, column {c + 1}",
                    title: "Click or press Enter to edit cell value",
                    onclick: move |_| {
                        let (edit_text, initial_type) = {
                            let g = grid_sig.peek();
                            match g.row(row).ok().and_then(|r| r.get(c)) {
                                Some(cell) => {
                                    let val = cell.value();
                                    let txt = match val {
                                        CellValue::Null => String::new(),
                                        other => other.to_string(),
                                    };
                                    (txt, crate::state::CellEditType::of_value(val))
                                }
                                None => (String::new(), crate::state::CellEditType::String),
                            }
                        };
                        editing_value.set(edit_text);
                        editing_type.set(initial_type);
                        if !editing_error.peek().is_empty() {
                            editing_error.set(String::new());
                        }
                        editing_cell.set(Some((row, c)));
                    },
                    onkeydown: move |evt| {
                        if evt.is_composing() {
                            return;
                        }
                        let is_activate = matches!(evt.key(), Key::Enter)
                            || matches!(evt.key(), Key::Character(ref s) if s == " ");
                        if is_activate {
                            evt.prevent_default();
                            let (edit_text, initial_type) = {
                                let g = grid_sig.peek();
                                match g.row(row).ok().and_then(|r| r.get(c)) {
                                    Some(cell) => {
                                        let val = cell.value();
                                        let txt = match val {
                                            CellValue::Null => String::new(),
                                            other => other.to_string(),
                                        };
                                        (txt, crate::state::CellEditType::of_value(val))
                                    }
                                    None => (String::new(), crate::state::CellEditType::String),
                                }
                            };
                            editing_value.set(edit_text);
                            editing_type.set(initial_type);
                            if !editing_error.peek().is_empty() {
                                editing_error.set(String::new());
                            }
                            editing_cell.set(Some((row, c)));
                        }
                    },
                    "{text}"
                }
                if let Some(recon) = cell.recon().filter(|r| !r.candidates.is_empty()) {
                    {
                        let matched_id = if recon.judgment == ReconJudgment::Matched {
                            recon.matched.as_ref().map(|m| m.id.as_str())
                        } else {
                            None
                        };
                        let none_selected = matched_id.is_none();
                        let cand_options: Vec<Element> = recon
                            .candidates
                            .iter()
                            .map(|cand| {
                                let cid = cand.id.clone();
                                let sel = matched_id == Some(cand.id.as_str());
                                let label = format!("{} ({:.0})", cand.name, cand.score);
                                rsx! {
                                    option { key: "{cid}", value: "{cid}", selected: sel, "{label}" }
                                }
                            })
                            .collect();
                        rsx! {
                            select {
                                aria_label: "Reconciliation match",
                                title: "Pick or clear reconciliation candidate match",
                                style: "margin-left: 6px; font-size: 0.72rem; max-width: 145px;",
                                onchange: move |evt| {
                                    let val = evt.value();
                                    on_recon_pick.call(crate::state::ReconPickRequest {
                                        row,
                                        col: c,
                                        candidate_id: if val.is_empty() { None } else { Some(val) },
                                    });
                                },
                                option { value: "", selected: none_selected, "— unjudged —" }
                                {cand_options.into_iter()}
                            }
                        }
                    }
                }
            } else {
                "{text}"
            }
            if has_ext {
                span {
                    role: "img",
                    aria_label: "has data-extension properties",
                    style: "color: var(--ext-marker, #6d47b8); font-weight: 600;",
                    title: "cell has data-extension properties (hover for the values)",
                    " ▪"
                }
            }
        }
    }
}

/// The facet panel: text facet (value counts) and numeric facet
/// (statistics + histogram) for the selected column.
///
/// #1011: `label_input`/`on_label_input` drive the custom panel
/// label (semantic a) and `value_labels`/`on_value_label` the per-value
/// label overlay on text facet rows (semantic b, core `FacetValueLabels`).
/// The app keys the overlays by column name and persists them via the
/// OPFS sidecar.
#[component]
pub fn FacetPanel(
    grid: Signal<Grid>,
    grid_rev: Memo<u64>,
    data_rev: Signal<u64>,
    schema_rev: Signal<u64>,
    row_mark_rev: Signal<u64>,
    col: Signal<usize>,
    mut open_text: Signal<bool>,
    duckdb_available: bool,
    label_input: String,
    on_label_input: EventHandler<String>,
    value_labels: FacetValueLabels,
    on_value_label: EventHandler<(String, String)>,
    on_filter: EventHandler<crate::state::FacetFilterRequest>,
    on_mass_edit: EventHandler<crate::state::FacetMassEdit>,
) -> Element {
    let col_idx = col();
    let current_rev = grid_rev();
    let text_is_open = open_text();
    // Facet-value-click mass edit (parity §1.3): which facet row's
    // inline form is open, plus the form's inputs. The expression,
    // policy and target signals persist across opens so a failed
    // apply can be retried without retyping.
    let mut open_value = use_signal(|| None::<String>);
    let mut mass_expr = use_signal(|| "value".to_string());
    let mut mass_on_error = use_signal(|| OnError::FailFast);
    let mut mass_target_col = use_signal(|| col_idx);
    let facet_show_all = use_signal(|| false);
    let mut show_rename_inputs = use_signal(|| false);
    let facet_value_filter = use_signal(String::new);
    let facet_sort_order = use_signal(crate::state::FacetSortOrder::default);
    // Lazy open gates for the 8 additional core facets so collapsed
    // sections do zero work on large grids (preserving bench_ui.py latency).
    let mut open_blank = use_signal(|| false);
    let mut open_dups = use_signal(|| false);
    let mut open_word = use_signal(|| false);
    let mut open_text_len = use_signal(|| false);
    let mut open_cell_type = use_signal(|| false);
    let mut open_hidden_char = use_signal(|| false);
    let mut open_star = use_signal(|| false);
    let mut open_flag = use_signal(|| false);
    let mut open_numeric = use_signal(|| false);
    let open_boolean = use_signal(|| false);

    // Optional DuckDB pushdown results, keyed by (grid_rev, col_idx) so
    // stale async responses from an earlier revision/column are discarded.
    let mut duckdb_text = use_signal(|| None::<(u64, usize, Vec<(String, usize)>)>);
    let mut duckdb_numeric = use_signal(|| None::<(u64, usize, NumericFacetStats)>);
    use_effect(move || {
        let want_text = open_text();
        let want_numeric = open_numeric();
        let _ = data_rev();
        let rev = grid_rev();
        let active_col = col();
        if !duckdb_available || (!want_text && !want_numeric) {
            return;
        }
        let target = {
            let g = grid.peek();
            let col_names = g.column_model().names().to_vec();
            let row_count = g.len();
            let col_name = g.column_model().name(active_col).map(str::to_string);
            crate::state::cached_duckdb_table(rev, row_count, &col_names)
                .and_then(|table| col_name.ok().map(|name| (table, name)))
        };
        let Some((table, col_name)) = target else {
            return;
        };
        let _ = spawn(async move {
            let text_res = if want_text {
                Some(crate::duckdb::text_facet_column_json(table, &col_name, 1000).await)
            } else {
                None
            };
            let num_res = if want_numeric {
                Some(
                    crate::duckdb::numeric_facet_column_json(
                        table,
                        &col_name,
                        refiners_core::facet::DEFAULT_BUCKET_COUNT,
                    )
                    .await,
                )
            } else {
                None
            };
            if grid_rev() != rev || col() != active_col {
                return;
            }
            if let Some(Ok(json)) = text_res {
                if let Ok(rows) = crate::state::parse_duckdb_text_facet_json(&json) {
                    duckdb_text.set(Some((rev, active_col, rows)));
                }
            }
            if let Some(Ok(json)) = num_res {
                if let Ok(stats) = crate::state::parse_duckdb_numeric_facet_json(&json) {
                    duckdb_numeric.set(Some((rev, active_col, stats)));
                }
            }
        });
    });

    // Gate all heavy facet computations on explicit open state + `data_rev`
    // so mode toggles, row stars/flags, and column renames never rescan rows.
    let text_facet_memo = use_memo(move || {
        if !open_text() {
            return Ok(Vec::new());
        }
        let _ = data_rev();
        text_facet(&grid.peek(), col())
    });
    // Zero-alloc numeric count keeps the collapsed summary label exact without
    // allocating or sorting a Vec<f64> on every grid mutation.
    let numeric_count_memo = use_memo(move || {
        if !open_text() || open_numeric() {
            return 0usize;
        }
        let _ = data_rev();
        let g = grid.peek();
        let active_col = col();
        if active_col >= g.column_model().len() {
            return 0usize;
        }
        g.rows()
            .iter()
            .filter(|r| matches!(r.get(active_col).map(|c| c.value()), Some(CellValue::Number(n)) if n.is_finite()))
            .count()
    });
    let numeric_facet_memo = use_memo(move || {
        if !open_numeric() {
            return None;
        }
        let _ = data_rev();
        Some(numeric_facet(&grid.peek(), col()))
    });
    let boolean_facet_memo = use_memo(move || {
        if !open_boolean() {
            return None;
        }
        let _ = data_rev();
        Some(boolean_facet(&grid.peek(), col()))
    });

    let _ = schema_rev();
    let (column_name, mass_target_options) = {
        let g = grid.peek();
        let name = g.column_model().name(col_idx).unwrap_or("?").to_string();
        let opts: Vec<Element> = if open_value.read().is_some() {
            g.column_model()
                .names()
                .iter()
                .enumerate()
                .map(|(i, col_name)| {
                    let selected = mass_target_col() == i;
                    rsx! {
                        option { key: "{i}", value: "{i}", selected: selected, "{col_name}" }
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        (name, opts)
    };
    // Prefer fresh DuckDB pushdown results when available; fall back cleanly to
    // pure Rust without cloning large facet vectors.
    let duckdb_text_guard = duckdb_text.read();
    let pushed_text: Option<&[(String, usize)]> = if text_is_open {
        duckdb_text_guard
            .as_ref()
            .filter(|(r, c, _)| *r == current_rev && *c == col_idx)
            .map(|(_, _, items)| items.as_slice())
    } else {
        None
    };
    let text_from_duckdb = pushed_text.is_some();
    let text_memo_guard = if text_is_open && pushed_text.is_none() {
        Some(text_facet_memo.read())
    } else {
        None
    };
    let text_el = if !text_is_open {
        rsx! {
            div { style: "display: flex; align-items: center; gap: 6px; margin: 4px 0 6px; flex-wrap: wrap;",
                span { style: "font-size: 0.78rem; color: var(--muted);", "Select a column or open a facet." }
                button {
                    r#type: "button",
                    style: "font-size: 0.78rem; min-height: 24px; padding: 2px 8px; cursor: pointer;",
                    onclick: move |_| open_text.set(true),
                    "Open text facet"
                }
            }
        }
    } else {
        match pushed_text {
            Some(items) => text_facet_el(
                Ok(items),
                false,
                &value_labels,
                on_value_label,
                on_filter,
                open_value,
                mass_target_col,
                col_idx,
                facet_show_all,
                show_rename_inputs(),
                facet_value_filter,
                facet_sort_order,
            ),
            None => match text_memo_guard.as_deref() {
                Some(Ok(items)) => text_facet_el(
                    Ok(items.as_slice()),
                    true,
                    &value_labels,
                    on_value_label,
                    on_filter,
                    open_value,
                    mass_target_col,
                    col_idx,
                    facet_show_all,
                    show_rename_inputs(),
                    facet_value_filter,
                    facet_sort_order,
                ),
                Some(Err(e)) => text_facet_el(
                    Err(e),
                    true,
                    &value_labels,
                    on_value_label,
                    on_filter,
                    open_value,
                    mass_target_col,
                    col_idx,
                    facet_show_all,
                    show_rename_inputs(),
                    facet_value_filter,
                    facet_sort_order,
                ),
                None => rsx! {},
            },
        }
    };
    drop(text_memo_guard);
    drop(duckdb_text_guard);

    let duckdb_num_guard = duckdb_numeric.read();
    let pushed_numeric: Option<&NumericFacetStats> = if open_numeric() {
        duckdb_num_guard
            .as_ref()
            .filter(|(r, c, _)| *r == current_rev && *c == col_idx)
            .map(|(_, _, stats)| stats)
    } else {
        None
    };
    let numeric_from_duckdb = pushed_numeric.is_some();
    let num_memo_guard = if open_numeric() && pushed_numeric.is_none() {
        Some(numeric_facet_memo.read())
    } else {
        None
    };

    // The applied label is the validated input; empty or invalid input
    // falls back to the default title while the raw text stays in the
    // input, so typing is never fought by re-renders.
    let applied_label = crate::state::validate_facet_name(&label_input).ok();
    let title = crate::state::facet_panel_title(&column_name, applied_label.as_deref());
    let numeric_el = if !open_numeric() {
        let summary_label = if text_is_open {
            format!("Numeric facet ({} numeric)", numeric_count_memo())
        } else {
            "Numeric facet".to_string()
        };
        rsx! {
            details { style: "margin-top: 6px; border-top: 1px solid var(--border); padding-top: 4px;",
                summary {
                    style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                    onclick: move |_| open_numeric.set(true),
                    "{summary_label}"
                }
            }
        }
    } else {
        let res = match pushed_numeric {
            Some(stats) => Some(Ok(stats)),
            None => num_memo_guard.as_deref().and_then(|o| o.as_ref().map(|r| r.as_ref())),
        };
        numeric_facet_el(res, open_numeric)
    };
    drop(num_memo_guard);
    drop(duckdb_num_guard);
    let bool_memo_guard = if open_boolean() {
        Some(boolean_facet_memo.read())
    } else {
        None
    };
    let boolean_el = boolean_facet_el(
        bool_memo_guard.as_deref().and_then(|o| o.as_ref().map(|r| r.as_ref())),
        open_boolean,
    );
    drop(bool_memo_guard);
    let any_data_extra_open = open_blank()
        || open_dups()
        || open_word()
        || open_text_len()
        || open_cell_type()
        || open_hidden_char();
    let any_mark_extra_open = open_star() || open_flag();
    let extra_engines_el = {
        let (
            blank_body,
            dups_body,
            word_body,
            text_len_body,
            cell_type_body,
            hidden_char_body,
        ) = if any_data_extra_open {
            let _ = data_rev();
            let g = grid.peek();
            (
                open_blank().then(|| blank_facet_body(blank_facet(&g, col_idx))),
                open_dups().then(|| {
                    list_facet_body(
                        duplicates_facet(&g, col_idx),
                        col_idx,
                        on_filter,
                        "(no duplicates)",
                        "duplicates facet failed",
                    )
                }),
                open_word().then(|| word_facet_body(word_facet(&g, col_idx))),
                open_text_len().then(|| text_length_facet_body(text_length_facet(&g, col_idx))),
                open_cell_type().then(|| cell_type_facet_body(cell_type_facet(&g, col_idx))),
                open_hidden_char().then(|| hidden_char_facet_body(hidden_char_facet(&g, col_idx))),
            )
        } else {
            (None, None, None, None, None, None)
        };
        let (star_body, flag_body) = if any_mark_extra_open {
            let _ = row_mark_rev();
            let g = grid.peek();
            (
                open_star().then(|| star_facet_body(star_facet(&g))),
                open_flag().then(|| flag_facet_body(flag_facet(&g))),
            )
        } else {
            (None, None)
        };
        rsx! {
            details { style: "margin-top: 6px; border-top: 1px solid var(--border); padding-top: 4px;",
                summary {
                    style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                    onclick: move |_| open_blank.set(!open_blank()),
                    "Blank facet"
                }
                if let Some(body) = blank_body { {body} }
            }
            details { style: "margin-top: 6px; border-top: 1px solid var(--border); padding-top: 4px;",
                summary {
                    style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                    onclick: move |_| open_dups.set(!open_dups()),
                    "Duplicates facet"
                }
                if let Some(body) = dups_body { {body} }
            }
            details { style: "margin-top: 6px; border-top: 1px solid var(--border-hairline, var(--border)); padding-top: 4px;",
                summary {
                    style: "cursor: pointer; font-size: 0.8rem; color: var(--muted); font-weight: 600;",
                    title: "Additional facet types (word, text length, cell type, hidden characters, star, flag)",
                    "More facet types"
                }
                details { style: "margin-top: 5px; border-top: 1px solid var(--border-hairline, var(--border)); padding-top: 4px;",
                    summary {
                        style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                        onclick: move |_| open_word.set(!open_word()),
                        "Word facet"
                    }
                    if let Some(body) = word_body { {body} }
                }
                details { style: "margin-top: 5px; border-top: 1px solid var(--border-hairline, var(--border)); padding-top: 4px;",
                    summary {
                        style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                        onclick: move |_| open_text_len.set(!open_text_len()),
                        "Text-length facet"
                    }
                    if let Some(body) = text_len_body { {body} }
                }
                details { style: "margin-top: 5px; border-top: 1px solid var(--border-hairline, var(--border)); padding-top: 4px;",
                    summary {
                        style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                        onclick: move |_| open_cell_type.set(!open_cell_type()),
                        "Cell-type facet"
                    }
                    if let Some(body) = cell_type_body { {body} }
                }
                details { style: "margin-top: 5px; border-top: 1px solid var(--border-hairline, var(--border)); padding-top: 4px;",
                    summary {
                        style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                        onclick: move |_| open_hidden_char.set(!open_hidden_char()),
                        "Hidden-char facet"
                    }
                    if let Some(body) = hidden_char_body { {body} }
                }
                details { style: "margin-top: 5px; border-top: 1px solid var(--border-hairline, var(--border)); padding-top: 4px;",
                    summary {
                        style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                        onclick: move |_| open_star.set(!open_star()),
                        "Star facet"
                    }
                    if let Some(body) = star_body { {body} }
                }
                details { style: "margin-top: 5px; border-top: 1px solid var(--border-hairline, var(--border)); padding-top: 4px;",
                    summary {
                        style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                        onclick: move |_| open_flag.set(!open_flag()),
                        "Flag facet"
                    }
                    if let Some(body) = flag_body { {body} }
                }
            }
        }
    };

    // Mass-edit form render state: snapshot the open value and
    // pre-build the selector options so the rsx captures owned
    // locals.
    let open_value_snapshot = open_value();
    let has_open_form = open_value_snapshot.is_some();
    let mass_form_header = open_value_snapshot
        .as_ref()
        .map(|value| format!("Mass edit rows where '{column_name}' = '{value}'"))
        .unwrap_or_default();
    let mass_on_error_options: Vec<Element> = crate::state::ON_ERROR_CHOICES
        .iter()
        .map(|policy| {
            let selected = mass_on_error() == *policy;
            let label = crate::state::on_error_label(*policy);
            rsx! {
                option { key: "{label}", value: "{label}", selected: selected, "{label}" }
            }
        })
        .collect();
    let engine_hint = if text_from_duckdb || numeric_from_duckdb {
        "DuckDB pushdown active for this revision"
    } else {
        ""
    };

    rsx! {
        div { class: "refiners-facet-box", style: "{PANEL_STYLE}",
            h3 { "{title}" }
            if !engine_hint.is_empty() {
                p { style: "font-size: 0.72rem; color: var(--muted); margin: 0 0 4px;", "{engine_hint}" }
            }
            if text_is_open {
                details { style: "margin-bottom: 6px;",
                    summary {
                        style: "cursor: pointer; font-size: 0.78rem; color: var(--muted);",
                        title: "Rename this facet panel or toggle per-value rename inputs",
                        "Rename"
                    }
                    div { style: "{FORM_ROW_STYLE} margin-top: 4px;",
                        label { style: "font-size: 0.82rem; white-space: nowrap;", "Facet name:" }
                        input {
                            r#type: "text",
                            aria_label: "Custom facet name",
                            style: "flex: 1; min-width: 0; width: 100%; box-sizing: border-box; font-size: 0.82rem; min-height: 26px; padding: 3px 6px;",
                            placeholder: "optional label",
                            title: "Custom facet panel name (#1011; session state)",
                            value: "{label_input}",
                            oninput: move |evt| on_label_input.call(evt.value()),
                        }
                    }
                    label { style: "display: flex; align-items: center; gap: 5px; font-size: 0.78rem; color: var(--muted); margin-top: 4px; cursor: pointer;",
                        input {
                            r#type: "checkbox",
                            checked: show_rename_inputs(),
                            oninput: move |evt| show_rename_inputs.set(evt.checked()),
                        }
                        "Show per-value rename inputs"
                    }
                }
            }
            {text_el}
            {boolean_el}
            // Facet-value-click mass edit form (parity §1.3): opens
            // from a facet row's "edit" button and applies a GREL
            // expression to the matching rows only. Inline styles
            // rather than BAR_STYLE (that const is the histogram
            // bar style in this module).
            if has_open_form {
                div { style: "border: 1px solid var(--border); border-radius: 4px; padding: 6px; margin: 6px 0; background: var(--surface-alt);",
                    p { style: "font-size: 0.8rem;", "{mass_form_header}" }
                    div { style: "display: flex; gap: 6px; align-items: center; margin: 4px 0; flex-wrap: wrap;",
                        label { style: "font-size: 0.8rem;", "Expression:" }
                        input {
                            r#type: "text",
                            aria_label: "Facet mass edit expression",
                            style: "flex:1; min-width: 120px; font-family: ui-monospace, monospace; font-size: 0.8rem;",
                            value: "{mass_expr}",
                            oninput: move |evt| mass_expr.set(evt.value()),
                        }
                        label { style: "font-size: 0.8rem;", "On error:" }
                        select {
                            aria_label: "Facet mass edit error policy",
                            style: "font-size: 0.75rem;",
                            onchange: move |evt| {
                                if let Some(policy) = crate::state::on_error_from_label(&evt.value()) {
                                    mass_on_error.set(policy);
                                }
                            },
                            {mass_on_error_options.into_iter()}
                        }
                    }
                    div { style: "display: flex; gap: 6px; align-items: center; margin: 4px 0; flex-wrap: wrap;",
                        label { style: "font-size: 0.8rem;", "Target column:" }
                        select {
                            aria_label: "Facet mass edit target column",
                            style: "font-size: 0.75rem;",
                            onchange: move |evt| {
                                if let Ok(i) = evt.value().parse::<usize>() {
                                    mass_target_col.set(i);
                                }
                            },
                            {mass_target_options.into_iter()}
                        }
                        button {
                            style: "font-size: 0.75rem; padding: 2px 8px;",
                            onclick: move |_| {
                                if let Some(value) = open_value() {
                                    on_mass_edit.call(crate::state::FacetMassEdit {
                                        facet_col: col(),
                                        rendered: value,
                                        target_col: mass_target_col(),
                                        expr: mass_expr(),
                                        on_error: mass_on_error(),
                                    });
                                    // Close the form; the expression
                                    // and policy persist for the next
                                    // open. The changed-cell count
                                    // appears in the status line.
                                    open_value.set(None);
                                }
                            },
                            "Apply to matching rows"
                        }
                        button {
                            style: "font-size: 0.75rem; padding: 2px 8px;",
                            onclick: move |_| open_value.set(None),
                            "Cancel"
                        }
                    }
                    p { style: "font-size: 0.75rem; color: var(--muted);",
                        "Applies the expression only to rows whose facet cell equals the clicked value, as one undoable edit (the undo button reverts it)."
                    }
                }
            }
            {numeric_el}
            {extra_engines_el}
        }
    }
}

fn text_facet_el(
    result: Result<&[(String, usize)], &RefineError>,
    already_sorted_count_desc: bool,
    value_labels: &FacetValueLabels,
    on_value_label: EventHandler<(String, String)>,
    on_filter: EventHandler<crate::state::FacetFilterRequest>,
    mut open_value: Signal<Option<String>>,
    mut mass_target_col: Signal<usize>,
    facet_col: usize,
    mut show_all: Signal<bool>,
    show_rename_inputs: bool,
    mut value_filter: Signal<String>,
    mut sort_order: Signal<crate::state::FacetSortOrder>,
) -> Element {
    match result {
        Ok(items) => {
            let needle = value_filter().trim().to_lowercase();
            let order = sort_order();
            let filtered_sorted: Option<Vec<&(String, usize)>> = if needle.is_empty()
                && order == crate::state::FacetSortOrder::CountDesc
                && already_sorted_count_desc
            {
                None
            } else {
                let mut refs: Vec<&(String, usize)> = if needle.is_empty() {
                    items.iter().collect()
                } else {
                    items
                        .iter()
                        .filter(|(v, _)| {
                            v.to_lowercase().contains(&needle)
                                || value_labels
                                    .get(v)
                                    .is_some_and(|lbl| lbl.to_lowercase().contains(&needle))
                        })
                        .collect()
                };
                match order {
                    crate::state::FacetSortOrder::CountDesc => {
                        refs.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                    }
                    crate::state::FacetSortOrder::NameAsc => {
                        refs.sort_unstable_by(|a, b| a.0.cmp(&b.0));
                    }
                }
                Some(refs)
            };
            let total = filtered_sorted.as_ref().map_or(items.len(), Vec::len);
            let limit = if show_all() { total } else { 15.min(total) };
            let render_row = |(value, count): &(String, usize)| {
                let current_label = value_labels.get(value).unwrap_or("").to_string();
                let display =
                    crate::state::facet_value_display(value, value_labels.get(value));
                let label = format!("{display} — {count}");
                let input_value = value.clone();
                let edit_value = value.clone();
                let filter_value = value.clone();
                rsx! {
                        li { key: "{value}", class: "refiners-facet-item",
                            div { style: "display: flex; align-items: center; gap: 4px;",
                                span { style: "flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 0.84rem;", title: "{label}", "{label}" }
                                span { class: "refiners-facet-actions",
                                    button {
                                        style: "font-size: 0.74rem; min-height: 22px; padding: 1px 7px; cursor: pointer;",
                                        title: "Filter the grid to rows matching this value",
                                        onclick: move |_| {
                                            on_filter.call(crate::state::FacetFilterRequest {
                                                col: facet_col,
                                                rendered: filter_value.clone(),
                                            });
                                        },
                                        "filter"
                                    }
                                    button {
                                        style: "font-size: 0.74rem; min-height: 22px; padding: 1px 7px; cursor: pointer;",
                                        title: "Mass edit the rows matching this value (GREL expression)",
                                        onclick: move |_| {
                                            open_value.set(Some(edit_value.clone()));
                                            mass_target_col.set(facet_col);
                                        },
                                        "edit"
                                    }
                                }
                            }
                            if show_rename_inputs {
                                input {
                                    r#type: "text",
                                    aria_label: "Rename facet value",
                                    style: "font-size: 0.78rem; width: 100%; box-sizing: border-box; min-height: 24px; padding: 2px 6px;",
                                    placeholder: "rename…",
                                    value: "{current_label}",
                                    title: "Custom label for this facet value (persisted per column)",
                                    oninput: move |evt| {
                                        on_value_label.call((input_value.clone(), evt.value()))
                                    },
                                }
                            }
                        }
                    }
            };
            let rows: Vec<Element> = match &filtered_sorted {
                Some(refs) => refs.iter().take(limit).map(|entry| render_row(entry)).collect(),
                None => items.iter().take(limit).map(render_row).collect(),
            };
            let sort_is_name = sort_order() == crate::state::FacetSortOrder::NameAsc;
            let sort_label = if sort_is_name { "Sort: count" } else { "Sort: name" };
            let more_label = if show_all() {
                "Show top 15".to_string()
            } else {
                format!("Show all ({total})")
            };
            rsx! {
                div {
                    h4 { "Text facet ({limit} of {total})" }
                    div { style: "display: flex; gap: 4px; align-items: center; margin: 4px 0; flex-wrap: wrap;",
                        input {
                            r#type: "text",
                            style: "font-size: 0.78rem; flex: 1; min-width: 90px; min-height: 24px; padding: 2px 6px;",
                            placeholder: "filter values…",
                            aria_label: "Filter facet values",
                            value: "{value_filter}",
                            oninput: move |evt| value_filter.set(evt.value()),
                        }
                        button {
                            r#type: "button",
                            style: "font-size: 0.78rem; min-height: 24px; padding: 2px 8px; cursor: pointer;",
                            onclick: move |_| {
                                sort_order.set(if sort_is_name {
                                    crate::state::FacetSortOrder::CountDesc
                                } else {
                                    crate::state::FacetSortOrder::NameAsc
                                });
                            },
                            "{sort_label}"
                        }
                        if total > 15 {
                            button {
                                r#type: "button",
                                style: "font-size: 0.78rem; min-height: 24px; padding: 2px 8px; cursor: pointer;",
                                onclick: move |_| show_all.set(!show_all()),
                                "{more_label}"
                            }
                        }
                    }
                    if rows.is_empty() {
                        p { "(no matching values)" }
                    }
                    ul { style: "list-style: none; margin: 4px 0 8px; padding: 0;", {rows.into_iter()} }
                }
            }
        }
        Err(e) => rsx! {
            p { style: "{ERROR_TEXT_STYLE}", "text facet failed: {e}" }
        },
    }
}

fn boolean_facet_el(
    result: Option<Result<&refiners_core::facet::BooleanFacetStats, &RefineError>>,
    mut open_boolean: Signal<bool>,
) -> Element {
    let body = match result {
        None => None,
        Some(Ok(stats)) => {
            let true_count = stats.true_count.to_string();
            let false_count = stats.false_count.to_string();
            let null_count = stats.null_count.to_string();
            let other_count = stats.other_count.to_string();
            Some(rsx! {
                p { style: "margin: 4px 0 0; font-size: 0.8rem;", "true: {true_count}, false: {false_count}, null: {null_count}, other: {other_count}" }
            })
        }
        Some(Err(e)) => Some(rsx! {
            p { style: "{ERROR_TEXT_STYLE}", "boolean facet failed: {e}" }
        }),
    };
    rsx! {
        details { style: "margin-top: 6px; border-top: 1px solid var(--border); padding-top: 4px;",
            summary {
                style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                onclick: move |_| open_boolean.set(!open_boolean()),
                "Boolean facet"
            }
            if let Some(body) = body { {body} }
        }
    }
}

fn numeric_facet_el(
    result: Option<Result<&NumericFacetStats, &RefineError>>,
    mut open_numeric: Signal<bool>,
) -> Element {
    match result {
        None => rsx! {
            details { style: "margin-top: 6px; border-top: 1px solid var(--border); padding-top: 4px;",
                summary {
                    style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                    onclick: move |_| open_numeric.set(!open_numeric()),
                    "Numeric facet"
                }
            }
        },
        Some(Ok(stats)) => {
            let count = stats.count.to_string();
            let nulls = stats.null_count.to_string();
            let non_numeric = stats.non_numeric_count.to_string();
            let min = format!("{:.2}", stats.min);
            let max = format!("{:.2}", stats.max);
            let mean = format!("{:.2}", stats.mean);
            let bars = histogram_bars(stats);
            rsx! {
                details { style: "margin-top: 6px; border-top: 1px solid var(--border); padding-top: 4px;",
                    summary {
                        style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;",
                        onclick: move |_| open_numeric.set(!open_numeric()),
                        "Numeric facet ({count} numeric)"
                    }
                    p { style: "margin: 4px 0 2px; font-size: 0.8rem;", "count: {count}, nulls: {nulls}, non-numeric: {non_numeric}" }
                    p { style: "margin: 0 0 4px; font-size: 0.8rem;", "min: {min}, max: {max}, mean: {mean}" }
                    {bars}
                }
            }
        }
        Some(Err(e)) => rsx! {
            p { style: "{ERROR_TEXT_STYLE}", "numeric facet failed: {e}" }
        },
    }
}

/// Renders the histogram buckets as simple proportional bars.
fn histogram_bars(stats: &NumericFacetStats) -> Element {
    if stats.buckets.is_empty() {
        return rsx! { p { "(no numeric values)" } };
    }
    let max_count = stats
        .buckets
        .iter()
        .map(|b| b.2)
        .max()
        .unwrap_or(0)
        .max(1);
    let bars: Vec<Element> = stats
        .buckets
        .iter()
        .map(|(lo, hi, count)| {
            let pct = (*count as f64) / (max_count as f64) * 100.0;
            let label = format!("{lo:.1}–{hi:.1}: {count}");
            let bar_style = format!("{BAR_CELL_STYLE} width:{pct:.0}%; min-width:2px;");
            rsx! {
                div { key: "{label}", style: "flex:1; display:flex; flex-direction:column; justify-content:flex-end;",
                    title: "{label}",
                    div { style: "{bar_style}" }
                }
            }
        })
        .collect();
    rsx! {
        div {
            div { style: "{BAR_STYLE}", {bars.into_iter()} }
            p { style: "font-size:0.75rem; color: var(--muted);", "histogram buckets (hover for ranges)" }
        }
    }
}

fn blank_facet_body(result: Result<refiners_core::facet::BlankFacetStats, RefineError>) -> Element {
    match result {
        Ok(stats) => {
            let total = stats.total_blank();
            rsx! {
                p { style: "margin: 4px 0 0; font-size: 0.8rem;",
                    "blank total: {total} (null: {stats.null_count}, empty: {stats.empty_count}, whitespace: {stats.whitespace_count}), non-blank: {stats.non_blank_count}"
                }
            }
        }
        Err(e) => rsx! {
            p { style: "{ERROR_TEXT_STYLE} font-size: 0.8rem;", "blank facet failed: {e}" }
        },
    }
}

fn list_facet_body(
    result: Result<Vec<(String, usize)>, RefineError>,
    col_idx: usize,
    on_filter: EventHandler<crate::state::FacetFilterRequest>,
    empty_label: &str,
    error_label: &str,
) -> Element {
    match result {
        Ok(items) => {
            if items.is_empty() {
                return rsx! { p { style: "margin: 4px 0 0; font-size: 0.8rem;", "{empty_label}" } };
            }
            let total = items.len();
            let rows: Vec<Element> = items
                .into_iter()
                .take(25)
                .map(|(value, count)| {
                    let display = if value.is_empty() {
                        "\"\"".to_string()
                    } else {
                        value.clone()
                    };
                    let filter_val = value.clone();
                    rsx! {
                        li { key: "{value}", style: "display: flex; align-items: center; gap: 4px; padding: 2px 0; border-bottom: 1px solid var(--border); font-size: 0.8rem;",
                            span { style: "flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;", "{display} — {count}" }
                            button {
                                r#type: "button",
                                style: "font-size: 0.72rem; padding: 1px 6px; cursor: pointer;",
                                onclick: move |_| {
                                    on_filter.call(crate::state::FacetFilterRequest {
                                        col: col_idx,
                                        rendered: filter_val.clone(),
                                    });
                                },
                                "filter"
                            }
                        }
                    }
                })
                .collect();
            rsx! {
                div {
                    p { style: "margin: 4px 0 2px; font-size: 0.78rem; color: var(--muted);", "Showing top {rows.len()} of {total}" }
                    ul { style: "list-style: none; margin: 2px 0 0; padding: 0;", {rows.into_iter()} }
                }
            }
        }
        Err(e) => rsx! {
            p { style: "{ERROR_TEXT_STYLE} font-size: 0.8rem;", "{error_label}: {e}" }
        },
    }
}

fn word_facet_body(result: Result<Vec<(String, usize)>, RefineError>) -> Element {
    match result {
        Ok(items) => {
            if items.is_empty() {
                return rsx! { p { style: "margin: 4px 0 0; font-size: 0.8rem;", "(no words)" } };
            }
            let total = items.len();
            let rows: Vec<Element> = items
                .into_iter()
                .take(25)
                .map(|(word, count)| {
                    rsx! {
                        li { key: "{word}", style: "display: flex; justify-content: space-between; padding: 2px 0; border-bottom: 1px solid var(--border); font-size: 0.8rem;",
                            span { style: "overflow: hidden; text-overflow: ellipsis; white-space: nowrap;", "{word}" }
                            span { style: "color: var(--muted); margin-left: 6px;", "{count}" }
                        }
                    }
                })
                .collect();
            rsx! {
                div {
                    p { style: "margin: 4px 0 2px; font-size: 0.78rem; color: var(--muted);", "Showing top {rows.len()} of {total} words" }
                    ul { style: "list-style: none; margin: 2px 0 0; padding: 0;", {rows.into_iter()} }
                }
            }
        }
        Err(e) => rsx! {
            p { style: "{ERROR_TEXT_STYLE} font-size: 0.8rem;", "word facet failed: {e}" }
        },
    }
}

fn text_length_facet_body(result: Result<NumericFacetStats, RefineError>) -> Element {
    match result {
        Ok(stats) => {
            let min = if stats.count == 0 {
                "—".to_string()
            } else {
                format!("{:.0}", stats.min)
            };
            let max = if stats.count == 0 {
                "—".to_string()
            } else {
                format!("{:.0}", stats.max)
            };
            let mean = if stats.count == 0 {
                "—".to_string()
            } else {
                format!("{:.1}", stats.mean)
            };
            let bars = histogram_bars(&stats);
            rsx! {
                div {
                    p { style: "margin: 4px 0 2px; font-size: 0.8rem;", "count: {stats.count}, nulls: {stats.null_count}" }
                    p { style: "margin: 0 0 4px; font-size: 0.8rem;", "min: {min}, max: {max}, mean: {mean} chars" }
                    {bars}
                }
            }
        }
        Err(e) => rsx! {
            p { style: "{ERROR_TEXT_STYLE} font-size: 0.8rem;", "text-length facet failed: {e}" }
        },
    }
}

fn cell_type_facet_body(
    result: Result<refiners_core::facet::CellTypeFacetStats, RefineError>,
) -> Element {
    match result {
        Ok(stats) => rsx! {
            p { style: "margin: 4px 0 0; font-size: 0.8rem;",
                "string: {stats.string_count}, number: {stats.number_count}, boolean: {stats.boolean_count}, date: {stats.date_count}, null: {stats.null_count}, error: {stats.error_count}"
            }
        },
        Err(e) => rsx! {
            p { style: "{ERROR_TEXT_STYLE} font-size: 0.8rem;", "cell-type facet failed: {e}" }
        },
    }
}

fn hidden_char_facet_body(
    result: Result<refiners_core::facet::HiddenCharFacetStats, RefineError>,
) -> Element {
    match result {
        Ok(stats) => rsx! {
            p { style: "margin: 4px 0 0; font-size: 0.8rem;",
                "with hidden chars: {stats.with_hidden}, clean: {stats.without_hidden}, null: {stats.null_count}"
            }
        },
        Err(e) => rsx! {
            p { style: "{ERROR_TEXT_STYLE} font-size: 0.8rem;", "hidden-char facet failed: {e}" }
        },
    }
}

fn star_facet_body(stats: refiners_core::facet::StarFacetStats) -> Element {
    rsx! {
        p { style: "margin: 4px 0 0; font-size: 0.8rem;",
            "starred: {stats.starred}, unstarred: {stats.unstarred}"
        }
    }
}

fn flag_facet_body(stats: refiners_core::facet::FlagFacetStats) -> Element {
    rsx! {
        p { style: "margin: 4px 0 0; font-size: 0.8rem;",
            "flagged: {stats.flagged}, unflagged: {stats.unflagged}"
        }
    }
}

/// One stacked multi-facet card rendered below the primary [`FacetPanel`].
#[component]
pub fn ExtraFacetCard(
    grid: Signal<Grid>,
    data_rev: Signal<u64>,
    schema_rev: Signal<u64>,
    row_mark_rev: Signal<u64>,
    config: crate::state::FacetConfig,
    on_update: EventHandler<crate::state::FacetConfig>,
    on_remove: EventHandler<u64>,
    on_filter: EventHandler<crate::state::FacetFilterRequest>,
) -> Element {
    let _ = schema_rev();
    if config.kind.is_row_level() {
        let _ = row_mark_rev();
    } else {
        let _ = data_rev();
    }
    let g = grid.peek();
    let col_count = g.column_model().len();
    let safe_col = if col_count == 0 {
        0
    } else {
        config.col.min(col_count - 1)
    };
    let col_name = g.column_model().name(safe_col).unwrap_or("?").to_string();
    let col_options: Vec<Element> = g
        .column_model()
        .names()
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let sel = i == safe_col;
            rsx! {
                option { key: "{i}", value: "{i}", selected: sel, "{name}" }
            }
        })
        .collect();
    let kind_options: Vec<Element> = crate::state::FacetKind::ALL
        .into_iter()
        .map(|k| {
            let lbl = k.label();
            let sel = k == config.kind;
            rsx! {
                option { key: "{lbl}", value: "{lbl}", selected: sel, "{lbl}" }
            }
        })
        .collect();
    let title = if config.kind.is_row_level() {
        format!("{} facet", config.kind.label())
    } else {
        format!("{} — \"{col_name}\"", config.kind.label())
    };
    let body = match config.kind {
        crate::state::FacetKind::Text => list_facet_body(
            text_facet(&g, safe_col),
            safe_col,
            on_filter,
            "(no values)",
            "text facet failed",
        ),
        crate::state::FacetKind::Numeric => match numeric_facet(&g, safe_col) {
            Ok(stats) => {
                let count = stats.count.to_string();
                let nulls = stats.null_count.to_string();
                let non_numeric = stats.non_numeric_count.to_string();
                let min = format!("{:.2}", stats.min);
                let max = format!("{:.2}", stats.max);
                let mean = format!("{:.2}", stats.mean);
                let bars = histogram_bars(&stats);
                rsx! {
                    p { style: "margin: 4px 0 2px; font-size: 0.8rem;", "count: {count}, nulls: {nulls}, non-numeric: {non_numeric}" }
                    p { style: "margin: 0 0 4px; font-size: 0.8rem;", "min: {min}, max: {max}, mean: {mean}" }
                    {bars}
                }
            }
            Err(e) => rsx! {
                p { style: "{ERROR_TEXT_STYLE}", "numeric facet failed: {e}" }
            },
        },
        crate::state::FacetKind::Boolean => match boolean_facet(&g, safe_col) {
            Ok(stats) => {
                let true_count = stats.true_count.to_string();
                let false_count = stats.false_count.to_string();
                let null_count = stats.null_count.to_string();
                let other_count = stats.other_count.to_string();
                rsx! {
                    p { style: "margin: 4px 0 0; font-size: 0.8rem;", "true: {true_count}, false: {false_count}, null: {null_count}, other: {other_count}" }
                }
            }
            Err(e) => rsx! {
                p { style: "{ERROR_TEXT_STYLE}", "boolean facet failed: {e}" }
            },
        },
        crate::state::FacetKind::Blank => blank_facet_body(blank_facet(&g, safe_col)),
        crate::state::FacetKind::Duplicates => list_facet_body(
            duplicates_facet(&g, safe_col),
            safe_col,
            on_filter,
            "(no duplicates)",
            "duplicates facet failed",
        ),
        crate::state::FacetKind::Word => word_facet_body(word_facet(&g, safe_col)),
        crate::state::FacetKind::TextLength => text_length_facet_body(text_length_facet(&g, safe_col)),
        crate::state::FacetKind::CellType => cell_type_facet_body(cell_type_facet(&g, safe_col)),
        crate::state::FacetKind::HiddenChar => {
            hidden_char_facet_body(hidden_char_facet(&g, safe_col))
        }
        crate::state::FacetKind::Star => star_facet_body(star_facet(&g)),
        crate::state::FacetKind::Flag => flag_facet_body(flag_facet(&g)),
    };
    let id = config.id;
    let cfg_kind = config.kind;
    let cfg_col = safe_col;
    rsx! {
        div { style: "border: 1px solid var(--border); border-radius: 5px; padding: 6px; margin-top: 8px;",
            details { open: true,
                summary { style: "cursor: pointer; font-size: 0.82rem; font-weight: 600; display: flex; align-items: center; gap: 6px;",
                    span { style: "flex: 1;", "{title}" }
                    button {
                        r#type: "button",
                        title: "Remove stacked facet",
                        style: "font-size: 0.72rem; padding: 0 5px; cursor: pointer;",
                        onclick: move |_| on_remove.call(id),
                        "×"
                    }
                }
                div { style: "display: flex; gap: 4px; align-items: center; margin: 5px 0; flex-wrap: wrap;",
                    select {
                        aria_label: "Stacked facet kind",
                        style: "font-size: 0.75rem;",
                        onchange: move |evt| {
                            if let Some(kind) = crate::state::FacetKind::from_label(&evt.value()) {
                                on_update.call(crate::state::FacetConfig {
                                    id,
                                    col: cfg_col,
                                    kind,
                                });
                            }
                        },
                        {kind_options.into_iter()}
                    }
                    if !cfg_kind.is_row_level() {
                        select {
                            aria_label: "Stacked facet column",
                            style: "font-size: 0.75rem;",
                            onchange: move |evt| {
                                if let Ok(col) = evt.value().parse::<usize>() {
                                    on_update.call(crate::state::FacetConfig {
                                        id,
                                        col,
                                        kind: cfg_kind,
                                    });
                                }
                            },
                            {col_options.into_iter()}
                        }
                    }
                }
                {body}
            }
        }
    }
}
