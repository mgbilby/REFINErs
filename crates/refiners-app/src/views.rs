//! Pure view components for the REFINErs shell (wasm32 only).
//!
//! These components take plain data props (no signals) and only render;
//! all interactive state lives in `app.rs`. Complex pieces are computed
//! as `Element`s in plain Rust before `rsx!` and dropped in via `{expr}`,
//! which keeps the rsx! macro input simple.

use dioxus::prelude::*;
use refiners_core::facet::{boolean_facet, FacetValueLabels};
use refiners_core::{
    numeric_facet, text_facet, Cell, CellValue, Grid, GridMode, NumericFacetStats, OnError,
    ReconJudgment, RefineError, Row,
};

const TABLE_STYLE: &str = "border-collapse: collapse; font-size: 0.88rem; width: 100%;";
const CELL_STYLE: &str =
    "border: 1px solid var(--cell-border, #d0d7de); padding: 5px 10px; text-align: left;";
const HEADER_STYLE: &str =
    "border: 1px solid #b8c2cc; padding: 6px 10px; background: #eef2f6; text-align: left; font-weight: 600;";
// #666 on #fff8dc clears the WCAG AA 4.5:1 text contrast bar (the
// previous #999 did not — see state::TEXT_COLOR_PAIRS, host-tested).
// Colors route through CSS custom properties (defined in
// state::THEME_STYLE) so dark and system-dark themes substitute muted
// tints instead of flattening the cell styling.
const NULL_CELL_STYLE: &str =
    "border: 1px solid var(--cell-border, #d0d7de); padding: 5px 10px; background: var(--cell-null-bg, #fff8dc); color: var(--cell-null-fg, #666); font-style: italic;";
const ERROR_CELL_STYLE: &str =
    "border: 1px solid var(--cell-border, #d0d7de); padding: 5px 10px; background: var(--cell-error-bg, #fdecea); color: var(--cell-error-fg, #b00020);";
// Reconciliation judgment styling (distinct from the null/error value
// styling above): unjudged recon data, matched, new entity, error.
const RECON_NONE_STYLE: &str = "border: 1px solid var(--recon-border, #ccc); padding: 2px 8px; background: var(--recon-none-bg, #fff3cd);";
const RECON_MATCHED_STYLE: &str = "border: 1px solid var(--recon-border, #ccc); padding: 2px 8px; background: var(--recon-matched-bg, #e6f4e6);";
const RECON_NEW_STYLE: &str = "border: 1px solid var(--recon-border, #ccc); padding: 2px 8px; background: var(--recon-new-bg, #e6f0fa);";
const RECON_ERROR_STYLE: &str =
    "border: 1px solid var(--recon-border, #ccc); padding: 2px 8px; background: var(--recon-error-bg, #f8d7da); color: var(--recon-error-fg, #b00020)";
const RECORD_START_BORDER: &str = "border-top: 2px solid var(--record-start-border, #333);";
/// Click-to-jump focus (search panel): the focused row gets a light
/// amber background, the focused cell a stronger amber plus an
/// outline. Amber was chosen to stay distinct from the null (cream),
/// error (red) and recon judgment (green/blue/yellow) stylings above.
/// Colors route through CSS custom properties (state::THEME_STYLE) so
/// dark themes substitute muted tints; the focused row also carries
/// the `refiners-row-focus` class so its cells keep the tint in dark
/// mode (matching rule in THEME_STYLE).
const FOCUS_ROW_STYLE: &str = "background: var(--row-focus-bg, #fff3e0);";
const FOCUS_CELL_STYLE: &str = "background: var(--cell-focus-bg, #ffe0b2); outline: 2px solid var(--cell-focus-outline, #e65100);";
const PANEL_STYLE: &str = "font-size: 0.9rem;";
const ERROR_TEXT_STYLE: &str = "color: #b00020;";
const BAR_STYLE: &str = "display: flex; align-items: flex-end; gap: 1px; height: 60px; margin: 4px 0;";
const FORM_ROW_STYLE: &str = "display: flex; align-items: center; gap: 6px; margin: 6px 0;";
const BAR_CELL_STYLE: &str = "background: #4a90d9; height: 100%;";

/// Renders a cell value as display text; nulls and empty strings are
/// visually distinct from ordinary values.
fn cell_text(value: &CellValue) -> String {
    match value {
        CellValue::Null => "null".to_string(),
        CellValue::String(s) if s.is_empty() => "\"\"".to_string(),
        other => other.to_string(),
    }
}

/// Base style for a cell, depending on its value type.
fn cell_style(value: &CellValue) -> &'static str {
    match value {
        CellValue::Null => NULL_CELL_STYLE,
        CellValue::Error(_) => ERROR_CELL_STYLE,
        _ => CELL_STYLE,
    }
}

/// Background style for a cell's reconciliation judgment, if the cell
/// carries recon data. Recon state takes precedence over the
/// value-based styling (null/error): the judgment is the more specific
/// information about the cell.
fn recon_style(cell: &Cell) -> Option<&'static str> {
    let recon = cell.recon()?;
    Some(match recon.judgment {
        ReconJudgment::None => RECON_NONE_STYLE,
        ReconJudgment::Matched => RECON_MATCHED_STYLE,
        ReconJudgment::New => RECON_NEW_STYLE,
        ReconJudgment::Error => RECON_ERROR_STYLE,
    })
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
    grid: Grid,
    focus_cell: Option<(usize, usize)>,
    row_indices: Vec<usize>,
    presentation: crate::state::PresentationMode,
    on_column_action: EventHandler<(usize, crate::state::ColumnAction)>,
    on_cell_edit: EventHandler<crate::state::CellEditRequest>,
    on_row_mark: EventHandler<(usize, bool)>,
) -> Element {
    let editing_cell = use_signal(|| None::<(usize, usize)>);
    let editing_value = use_signal(String::new);
    let records_mode = grid.mode() == GridMode::Records;
    let headers: Vec<String> = grid.column_model().names().to_vec();
    // Record index of every row in a single O(rows) pass via
    // refiners-core's `row_record_indices` (replaces per-row
    // `record_index_for_row` calls, each of which recomputed the full
    // records vector — O(rows^2) overall). Skipped entirely in rows
    // mode, where no record information is rendered; `grid_row` reads
    // both slices with `get`, so empty slices are safe there.
    let record_of_row: Vec<Option<usize>> = if records_mode {
        grid.row_record_indices().into_iter().map(Some).collect()
    } else {
        Vec::new()
    };
    let is_record_start: Vec<bool> = if records_mode {
        let mut starts = vec![false; grid.len()];
        for rec in grid.records() {
            starts[rec.from_row_index] = true;
        }
        starts
    } else {
        Vec::new()
    };

    let head_cells: Vec<Element> = headers
        .iter()
        .enumerate()
        .map(|(c, name)| column_header(c, name, presentation, on_column_action))
        .collect();

    let body_rows: Vec<Element> = row_indices
        .iter()
        .filter_map(|&r| {
            grid.rows().get(r).map(|row| {
                grid_row(
                    r,
                    row,
                    records_mode,
                    &record_of_row,
                    &is_record_start,
                    focus_cell,
                    presentation,
                    editing_cell,
                    editing_value,
                    on_cell_edit,
                    on_row_mark,
                )
            })
        })
        .collect();

    rsx! {
        table { style: "{TABLE_STYLE}",
            thead {
                tr {
                    if records_mode {
                        th { style: "{HEADER_STYLE}", "rec" }
                    } else {
                        th { style: "{HEADER_STYLE} width: 72px; text-align: right; color: var(--muted);", "#" }
                    }
                    {head_cells.into_iter()}
                }
            }
            tbody { {body_rows.into_iter()} }
        }
    }
}

fn column_header(
    c: usize,
    name: &str,
    presentation: crate::state::PresentationMode,
    on_column_action: EventHandler<(usize, crate::state::ColumnAction)>,
) -> Element {
    use crate::state::{ColumnAction, PresentationMode};

    match presentation {
        PresentationMode::Modular => rsx! {
            th { key: "{c}", style: "{HEADER_STYLE}", "{name}" }
        },
        PresentationMode::OpenRefine => {
            let name = name.to_string();
            rsx! {
                th { key: "{c}", style: "{HEADER_STYLE}",
                    div { style: "display: flex; align-items: center; gap: 4px;",
                        span { "{name}" }
                        details { style: "position: relative;",
                            summary { style: "list-style: none; cursor: pointer; padding: 0 4px; color: var(--accent); font-size: 0.88rem;", title: "Column actions", "▾" }
                            div { style: "position: absolute; top: calc(100% + 2px); left: 0; z-index: 30; min-width: 190px; background: var(--surface); color: var(--text); border: 1px solid var(--border); border-radius: 5px; padding: 4px; box-shadow: 0 4px 12px rgba(0,0,0,0.18);",
                                div { class: "refiners-menu-group", "Facet" }
                                button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| on_column_action.call((c, ColumnAction::TextFacet)), "Text facet" }
                                button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| on_column_action.call((c, ColumnAction::TextFilter)), "Text filter" }
                                div { class: "refiners-menu-group", "Edit cells" }
                                button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| on_column_action.call((c, ColumnAction::Transform)), "Transform…" }
                                button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| on_column_action.call((c, ColumnAction::Cluster)), "Cluster and edit…" }
                                div { class: "refiners-menu-group", "Edit column" }
                                button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| on_column_action.call((c, ColumnAction::ColumnOps)), "Column ops / rename" }
                                div { class: "refiners-menu-group", "Sort" }
                                button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| on_column_action.call((c, ColumnAction::SortAscending)), "Sort ascending (a–z)" }
                                button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| on_column_action.call((c, ColumnAction::SortDescending)), "Sort descending (z–a)" }
                                button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| on_column_action.call((c, ColumnAction::ClearSort)), "Clear sort" }
                                div { class: "refiners-menu-group", "Tools" }
                                button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| on_column_action.call((c, ColumnAction::Reconcile)), "Reconcile…" }
                                button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| on_column_action.call((c, ColumnAction::Protect)), "Protect / mask…" }
                                button { r#type: "button", style: "display: block; width: 100%; text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;", onclick: move |_| on_column_action.call((c, ColumnAction::Sql)), "Query in SQL" }
                            }
                        }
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
    records_mode: bool,
    record_of_row: &[Option<usize>],
    is_record_start: &[bool],
    focus_cell: Option<(usize, usize)>,
    presentation: crate::state::PresentationMode,
    editing_cell: Signal<Option<(usize, usize)>>,
    editing_value: Signal<String>,
    on_cell_edit: EventHandler<crate::state::CellEditRequest>,
    on_row_mark: EventHandler<(usize, bool)>,
) -> Element {
    // `get` rather than indexing: in rows mode both slices are empty.
    let rec_label = record_of_row
        .get(r)
        .copied()
        .flatten()
        .map(|i| i.to_string())
        .unwrap_or_default();
    let record_start = is_record_start.get(r).copied().unwrap_or(false);
    let row_focused = focus_cell.is_some_and(|(fr, _)| fr == r);
    let row_style = if row_focused { FOCUS_ROW_STYLE } else { "" };
    let row_class = if row_focused { "refiners-row-focus" } else { "" };
    let cells: Vec<Element> = row
        .cells()
        .iter()
        .enumerate()
        .map(|(c, cell)| {
            grid_cell(
                r,
                c,
                cell,
                record_start,
                focus_cell == Some((r, c)),
                presentation,
                editing_cell,
                editing_value,
                on_cell_edit,
            )
        })
        .collect();

    let starred = row.starred();
    let flagged = row.flagged();
    let star_glyph = if starred { "★" } else { "☆" };
    let flag_glyph = if flagged { "⚑" } else { "⚐" };
    let star_color = if starred { "#8a5a00" } else { "var(--muted)" };
    let flag_color = if flagged { "#b00020" } else { "var(--muted)" };
    rsx! {
        tr { key: "{r}", id: "grid-row-{r}", style: "{row_style}", class: "{row_class}",
            if records_mode {
                td { style: "{CELL_STYLE}", "{rec_label}" }
            } else {
                td { style: "{CELL_STYLE} color: var(--muted); text-align: right; font-variant-numeric: tabular-nums; user-select: none; white-space: nowrap;",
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
            {cells.into_iter()}
        }
    }
}

/// One table cell; the first row of a record gets a heavy top border.
/// Cells carrying recon data are styled by judgment state (overriding
/// the value-based styling) and get a tooltip with the details. Cells
/// carrying data-extension properties get a marker and their property
/// key-value pairs appended to the tooltip.
fn grid_cell(
    row: usize,
    c: usize,
    cell: &Cell,
    record_start: bool,
    focused: bool,
    presentation: crate::state::PresentationMode,
    mut editing_cell: Signal<Option<(usize, usize)>>,
    mut editing_value: Signal<String>,
    on_cell_edit: EventHandler<crate::state::CellEditRequest>,
) -> Element {
    let value = cell.value();
    let base = recon_style(cell).unwrap_or_else(|| cell_style(value));
    let mut style = base.to_string();
    if record_start {
        style.push(' ');
        style.push_str(RECORD_START_BORDER);
    }
    if focused {
        style.push(' ');
        style.push_str(FOCUS_CELL_STYLE);
    }
    let text = cell_text(value);
    let edit_text = match value {
        CellValue::Null => String::new(),
        other => other.to_string(),
    };
    let ext = crate::state::format_ext_data(cell);
    let title = if ext.is_empty() {
        recon_title(cell)
    } else {
        let recon = recon_title(cell);
        if recon.is_empty() {
            format!("data extension: {ext}")
        } else {
            format!("{recon} — data extension: {ext}")
        }
    };
    let is_editing =
        presentation == crate::state::PresentationMode::OpenRefine && editing_cell() == Some((row, c));
    let edit_text_open = edit_text.clone();
    rsx! {
        td { key: "{c}", style: "{style}", title: "{title}",
            if is_editing {
                input {
                    r#type: "text",
                    autofocus: true,
                    style: "width: 100%; min-width: 80px; box-sizing: border-box; font: inherit;",
                    value: "{editing_value}",
                    title: "Enter to save, Esc to cancel; empty input clears a non-empty cell to null",
                    oninput: move |evt| editing_value.set(evt.value()),
                    onkeydown: move |evt| {
                        match evt.key() {
                            Key::Enter => {
                                on_cell_edit.call(crate::state::CellEditRequest {
                                    row,
                                    col: c,
                                    value: editing_value(),
                                });
                                editing_cell.set(None);
                            }
                            Key::Escape => {
                                editing_cell.set(None);
                            }
                            _ => {}
                        }
                    },
                    onblur: move |_| {
                        if editing_cell() == Some((row, c)) {
                            on_cell_edit.call(crate::state::CellEditRequest {
                                row,
                                col: c,
                                value: editing_value(),
                            });
                            editing_cell.set(None);
                        }
                    },
                }
            } else if presentation == crate::state::PresentationMode::OpenRefine {
                span {
                    class: "refiners-cell-editable",
                    title: "Click to edit cell value",
                    onclick: move |_| {
                        editing_value.set(edit_text_open.clone());
                        editing_cell.set(Some((row, c)));
                    },
                    "{text}"
                }
            } else {
                "{text}"
            }
            if !ext.is_empty() {
                span {
                    style: "color: #7a5cc4; font-weight: 600;",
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
    grid: Grid,
    col: usize,
    label_input: String,
    on_label_input: EventHandler<String>,
    value_labels: FacetValueLabels,
    on_value_label: EventHandler<(String, String)>,
    on_filter: EventHandler<crate::state::FacetFilterRequest>,
    on_mass_edit: EventHandler<crate::state::FacetMassEdit>,
) -> Element {
    // Facet-value-click mass edit (parity §1.3): which facet row's
    // inline form is open, plus the form's inputs. The expression,
    // policy and target signals persist across opens so a failed
    // apply can be retried without retyping.
    let mut open_value = use_signal(|| None::<String>);
    let mut mass_expr = use_signal(|| "value".to_string());
    let mut mass_on_error = use_signal(|| OnError::FailFast);
    let mut mass_target_col = use_signal(|| col);
    let facet_show_all = use_signal(|| false);
    let mut show_rename_inputs = use_signal(|| false);
    let facet_value_filter = use_signal(String::new);
    let facet_sort_order = use_signal(crate::state::FacetSortOrder::default);

    let column_name = grid.column_model().name(col).unwrap_or("?").to_string();
    // The applied label is the validated input; empty or invalid input
    // falls back to the default title while the raw text stays in the
    // input, so typing is never fought by re-renders.
    let applied_label = crate::state::validate_facet_name(&label_input).ok();
    let title = crate::state::facet_panel_title(&column_name, applied_label.as_deref());
    let text_el = text_facet_el(
        text_facet(&grid, col),
        &value_labels,
        on_value_label,
        on_filter,
        open_value,
        mass_target_col,
        col,
        facet_show_all,
        show_rename_inputs(),
        facet_value_filter,
        facet_sort_order,
    );
    let numeric_el = numeric_facet_el(numeric_facet(&grid, col));
    let boolean_el = boolean_facet_el(boolean_facet(&grid, col));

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
    let mass_target_options: Vec<Element> = grid
        .column_model()
        .names()
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let selected = mass_target_col() == i;
            rsx! {
                option { key: "{i}", value: "{i}", selected: selected, "{name}" }
            }
        })
        .collect();

    rsx! {
        div { class: "refiners-facet-box", style: "{PANEL_STYLE}",
            h3 { "{title}" }
            details { style: "margin-bottom: 6px;",
                summary { style: "cursor: pointer; font-size: 0.78rem; color: var(--muted);", "Rename facet panel" }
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
            {text_el}
            {boolean_el}
            // Facet-value-click mass edit form (parity §1.3): opens
            // from a facet row's "edit" button and applies a GREL
            // expression to the matching rows only. Inline styles
            // rather than BAR_STYLE (that const is the histogram
            // bar style in this module).
            if has_open_form {
                div { style: "border: 1px solid #ddd; border-radius: 4px; padding: 6px; margin: 6px 0; background: #f8f8f8;",
                    p { style: "font-size: 0.8rem;", "{mass_form_header}" }
                    div { style: "display: flex; gap: 6px; align-items: center; margin: 4px 0; flex-wrap: wrap;",
                        label { style: "font-size: 0.8rem;", "Expression:" }
                        input {
                            r#type: "text",
                            style: "flex:1; min-width: 120px; font-family: ui-monospace, monospace; font-size: 0.8rem;",
                            value: "{mass_expr}",
                            oninput: move |evt| mass_expr.set(evt.value()),
                        }
                        label { style: "font-size: 0.8rem;", "On error:" }
                        select {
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
                                        facet_col: col,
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
                    p { style: "font-size: 0.75rem; color: #666;",
                        "Applies the expression only to rows whose facet cell equals the clicked value, as one undoable edit (the undo button reverts it)."
                    }
                }
            }
            {numeric_el}
        }
    }
}

fn text_facet_el(
    result: Result<Vec<(String, usize)>, RefineError>,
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
        Ok(mut items) => {
            let needle = value_filter().trim().to_lowercase();
            if !needle.is_empty() {
                items.retain(|(v, _)| {
                    v.to_lowercase().contains(&needle)
                        || value_labels
                            .get(v)
                            .is_some_and(|lbl| lbl.to_lowercase().contains(&needle))
                });
            }
            match sort_order() {
                crate::state::FacetSortOrder::CountDesc => {
                    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                }
                crate::state::FacetSortOrder::NameAsc => {
                    items.sort_by(|a, b| a.0.cmp(&b.0));
                }
            }
            let total = items.len();
            let limit = if show_all() { total } else { 15.min(total) };
            let rows: Vec<Element> = items
                .iter()
                .take(limit)
                .map(|(value, count)| {
                    let current_label = value_labels.get(value).unwrap_or("").to_string();
                    let display =
                        crate::state::facet_value_display(value, value_labels.get(value));
                    let label = format!("{display} — {count}");
                    let input_value = value.clone();
                    let edit_value = value.clone();
                    let filter_value = value.clone();
                    rsx! {
                        li { key: "{value}", style: "border-bottom: 1px solid var(--border); padding: 4px 0; display: flex; flex-direction: column; gap: 3px;",
                            div { style: "display: flex; align-items: center; gap: 4px;",
                                span { style: "flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 0.84rem;", "{label}" }
                                button {
                                    style: "font-size: 0.78rem; min-height: 24px; padding: 2px 8px; cursor: pointer;",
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
                                    style: "font-size: 0.78rem; min-height: 24px; padding: 2px 8px; cursor: pointer;",
                                    title: "Mass edit the rows matching this value (GREL expression)",
                                    onclick: move |_| {
                                        open_value.set(Some(edit_value.clone()));
                                        mass_target_col.set(facet_col);
                                    },
                                    "edit"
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
                })
                .collect();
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
    result: Result<refiners_core::facet::BooleanFacetStats, RefineError>,
) -> Element {
    match result {
        Ok(stats) => {
            let true_count = stats.true_count.to_string();
            let false_count = stats.false_count.to_string();
            let null_count = stats.null_count.to_string();
            let other_count = stats.other_count.to_string();
            rsx! {
                details { style: "margin-top: 6px; border-top: 1px solid var(--border); padding-top: 4px;",
                    summary { style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;", "Boolean facet" }
                    p { style: "margin: 4px 0 0; font-size: 0.8rem;", "true: {true_count}, false: {false_count}, null: {null_count}, other: {other_count}" }
                }
            }
        }
        Err(e) => rsx! {
            p { style: "{ERROR_TEXT_STYLE}", "boolean facet failed: {e}" }
        },
    }
}

fn numeric_facet_el(result: Result<NumericFacetStats, RefineError>) -> Element {
    match result {
        Ok(stats) => {
            let count = stats.count.to_string();
            let nulls = stats.null_count.to_string();
            let non_numeric = stats.non_numeric_count.to_string();
            let min = format!("{:.2}", stats.min);
            let max = format!("{:.2}", stats.max);
            let mean = format!("{:.2}", stats.mean);
            let bars = histogram_bars(&stats);
            rsx! {
                details { style: "margin-top: 6px; border-top: 1px solid var(--border); padding-top: 4px;",
                    summary { style: "cursor: pointer; font-size: 0.82rem; font-weight: 600;", "Numeric facet ({count} numeric)" }
                    p { style: "margin: 4px 0 2px; font-size: 0.8rem;", "count: {count}, nulls: {nulls}, non-numeric: {non_numeric}" }
                    p { style: "margin: 0 0 4px; font-size: 0.8rem;", "min: {min}, max: {max}, mean: {mean}" }
                    {bars}
                }
            }
        }
        Err(e) => rsx! {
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
            p { style: "font-size:0.75rem; color:#666;", "histogram buckets (hover for ranges)" }
        }
    }
}
