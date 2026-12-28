//! The REFINErs app shell (wasm32 only): layout, state signals, and the
//! interactive sections — transform bar (GREL), CSV import, undo/redo,
//! rows/records mode toggle, OPFS save/load, and file save/open (File
//! System Access API with Blob-download / file-input fallbacks).
//!
//! State lives in dioxus signals held by `App`; pure rendering is in
//! `views.rs` and target-agnostic logic in `state.rs`. Persistence reuses
//! `refiners-web`'s pub JSON round-trip fns and OPFS wrappers.

use dioxus::prelude::*;
use futures::StreamExt;
use refiners_core::{Cluster, Grid, History, OnError};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

use crate::export_view::ExportPanel;
use crate::state;
use crate::state::RESPONSIVE_STYLE;
use crate::terminal_view::TerminalPanel;
use crate::views::{FacetPanel, GridView};

const HEADER_STYLE: &str = "";
const MAIN_STYLE: &str = "display: flex; gap: 14px; padding: 12px 14px; align-items: flex-start;";
const LEFT_STYLE: &str = "width: 300px; flex-shrink: 0;";
const RIGHT_STYLE: &str = "flex: 1; min-width: 0;";
const PANEL_STYLE: &str = "background: var(--surface); border: 1px solid var(--border); border-radius: 6px; padding: 10px 12px; margin-bottom: 12px;";
const BAR_STYLE: &str = "display: flex; gap: 6px; align-items: center; margin: 6px 0; flex-wrap: wrap;";
const BUTTON_STYLE: &str = "font-size: 0.9rem; padding: 3px 10px;";
// Hybrid skin: OpenRefine compact button type (common.css padding/proportions)
// with macOS materials — 7px radius, translucent fill + backdrop blur, hairline
// border, system font stack. Theme vars flip colors for dark and system-dark;
// hover/active rules live in state::THEME_STYLE.
const APP_BUTTON_STYLE: &str = "appearance: none; font-family: -apple-system, BlinkMacSystemFont, 'SF Pro Text', 'Helvetica Neue', Arial, sans-serif; font-size: 0.9rem; line-height: 1.4; padding: 1px 6px; border: 1px solid var(--btn-border, rgba(0,0,0,0.14)); border-radius: var(--btn-radius, 7px); background: var(--btn-bg, rgba(255,255,255,0.75)); backdrop-filter: var(--btn-blur, blur(20px) saturate(180%)); color: var(--btn-fg, #1d1d1f); cursor: pointer; white-space: nowrap;";
const STATUS_OK_STYLE: &str = "color: #067d06;";
const STATUS_ERR_STYLE: &str = "color: #b00020;";
const HINT_STYLE: &str = "font-size: 0.8rem; color: var(--muted);";
const PROFILE_CELL_STYLE: &str =
    "padding: 2px 8px; border-bottom: 1px solid var(--profile-cell-border, #eee); font-size: 0.78rem; white-space: nowrap;";
const PROFILE_HEAD_STYLE: &str =
    "padding: 2px 8px; border-bottom: 2px solid #ddd; font-size: 0.78rem; text-align: left; color: #444;";
/// Global keyboard focus indicator (injected as a <style> element at
/// the app root). #1a5fb4 on the white page background clears the WCAG
/// AA 3:1 non-text contrast bar — host-tested in state.rs
/// (`focus_indicator_color_meets_non_text_contrast`).
const FOCUS_STYLE: &str =
    ":focus-visible { outline: 2px solid #1a5fb4; outline-offset: 1px; }";

/// One settings-document mutation awaiting the app's single writer.
/// Storage-format updates also carry their completion status targets.
struct SettingsUpdate {
    entries: BTreeMap<String, String>,
    status: Option<(Signal<String>, Signal<bool>, String)>,
}

#[derive(Clone, Copy)]
struct SettingsSender {
    sender: Signal<futures::channel::mpsc::UnboundedSender<SettingsUpdate>>,
    revisions: Signal<BTreeMap<String, u64>>,
}

type SettingsReceiver = futures::channel::mpsc::UnboundedReceiver<SettingsUpdate>;

/// Queues a settings mutation at event time. The single worker performs
/// each read-modify-write in channel order, preventing stale full-document
/// writes from overtaking newer choices.
fn queue_settings_update(
    mut sender: SettingsSender,
    entries: BTreeMap<String, String>,
    status: Option<(Signal<String>, Signal<bool>, String)>,
) -> Result<(), String> {
    let mut revisions = sender.revisions.write();
    state::bump_settings_revisions(&mut revisions, &entries);
    drop(revisions);
    sender
        .sender
        .read()
        .unbounded_send(SettingsUpdate { entries, status })
        .map_err(|e| format!("settings writer is unavailable: {e}"))
}

/// Runs the only browser settings writer until every sender is dropped.
async fn run_settings_writer(mut receiver: SettingsReceiver) {
    while let Some(update) = receiver.next().await {
        let SettingsUpdate { entries, status } = update;
        let result: Result<(), String> = async {
            let mut settings = refiners_web::projects::load_settings().await?;
            state::merge_settings_entries(&mut settings, entries);
            refiners_web::projects::save_settings(&settings).await
        }
        .await;
        if let Some((mut status_target, mut is_error, format)) = status {
            match result {
                Ok(()) => {
                    status_target.set(format!("storage format: {format}"));
                    is_error.set(false);
                }
                Err(e) => {
                    status_target.set(format!(
                        "storage format set to {format} but the settings save failed: {e}"
                    ));
                    is_error.set(true);
                }
            }
        }
    }
}

/// Builds the <option> list for a column selector, marking `selected`
/// as the current choice.
///
/// `pub(crate)` so the export panel reuses it for the facet exporters'
/// column picker.
pub(crate) fn column_options(column_names: &[String], selected: usize) -> Vec<Element> {
    column_names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let sel = selected == i;
            rsx! {
                option { key: "{i}", value: "{i}", selected: sel, "{name}" }
            }
        })
        .collect()
}

/// Bundle of the signals a grid load must reset, so the load paths
/// (OPFS, file picker, file-input fallback, project panel, import)
/// share one implementation instead of duplicating the selector-reset
/// block. All fields are `Copy` signals, so the bundle is constructed
/// once per render and moved into any number of handlers.
#[derive(Clone, Copy)]
struct LoadTargets {
    grid: Signal<Grid>,
    history: Signal<History>,
    history_io_open: Signal<bool>,
    history_io_text: Signal<String>,
    history_io_status: Signal<String>,
    history_io_status_is_error: Signal<bool>,
    facet_col: Signal<usize>,
    view_state: Signal<state::GridViewState>,
    facet_label_input: Signal<String>,
    facet_value_labels: Signal<BTreeMap<String, refiners_core::facet::FacetValueLabels>>,
    transform_col: Signal<usize>,
    col_op_col: Signal<usize>,
    protection_mapping: Signal<Option<refiners_core::ProtectionMapping>>,
    cluster_col: Signal<usize>,
    clusters: Signal<Vec<Cluster>>,
    cluster_ran: Signal<bool>,
    cluster_status: Signal<String>,
    merge_canonical: Signal<BTreeMap<usize, String>>,
    judge_row: Signal<usize>,
    judge_col: Signal<usize>,
    copy_source_col: Signal<usize>,
    recon_facets: Signal<Option<state::ReconFacetResults>>,
    recon_facets_status: Signal<String>,
    search_hits: Signal<Vec<crate::duckdb::SearchHit>>,
    search_status: Signal<String>,
    sql_result: Signal<Option<state::SqlResultTable>>,
    sql_last_json: Signal<Option<String>>,
    sql_status: Signal<String>,
    last_persisted_json: Signal<String>,
    last_expression: Signal<Option<(String, String)>>,
}

/// Applies a loaded/imported grid + history and resets every column/row
/// selector and derived panel state. `persisted_json` is the exact
/// serialization that was loaded (or saved); pass `String::new()` for
/// content that is not persisted anywhere (e.g. a fresh import) so
/// unsaved-changes detection treats the grid as dirty.
fn apply_loaded_grid(
    targets: &LoadTargets,
    grid_value: Grid,
    history_value: History,
    persisted_json: String,
) {
    // `Signal` is `Copy` but its setters take `&mut self`; work on a
    // mutable local copy so they are callable through the shared ref.
    let mut t = *targets;
    t.grid.set(grid_value);
    t.history.set(history_value);
    t.history_io_open.set(false);
    t.history_io_text.set(String::new());
    t.history_io_status.set(String::new());
    t.history_io_status_is_error.set(false);
    t.facet_col.set(0);
    t.view_state.set(state::GridViewState::default());
    // #1011: facet names belong to the previous grid's columns.
    t.facet_label_input.set(String::new());
    t.facet_value_labels.set(BTreeMap::new());
    t.transform_col.set(0);
    t.col_op_col.set(0);
    t.protection_mapping.set(None);
    t.cluster_col.set(0);
    t.clusters.set(Vec::new());
    t.cluster_ran.set(false);
    t.cluster_status.set(String::new());
    t.merge_canonical.set(BTreeMap::new());
    t.judge_row.set(0);
    t.judge_col.set(0);
    t.copy_source_col.set(0);
    t.recon_facets.set(None);
    t.recon_facets_status.set(String::new());
    // Search hits belong to the previous grid's rows.
    t.search_hits.set(Vec::new());
    t.search_status.set(String::new());
    // SQL results belong to the previous grid's analytics copy.
    t.sql_result.set(None);
    t.sql_last_json.set(None);
    t.sql_status.set(String::new());
    t.last_persisted_json.set(persisted_json);
    // The last-evaluated expression belongs to the previous grid.
    t.last_expression.set(None);
}

/// Human-readable text for a JavaScript error value.
///
/// The OPFS wrappers in refiners-web fail with `JsValue` (usually a
/// DOMException), whose `Debug` representation is opaque and would
/// leak internal structure into user-facing messages. Prefers the
/// DOMException `message` property, then a plain string value, and
/// only falls back to `Debug` when neither exists.
///
/// `pub(crate)` so export_view.rs's download helpers can reuse it for
/// their own `JsValue` failures.
pub(crate) fn js_error_text(e: &wasm_bindgen::JsValue) -> String {
    if let Some(s) = e.as_string() {
        return s;
    }
    if let Ok(message) = js_sys::Reflect::get(e, &wasm_bindgen::JsValue::from_str("message")) {
        if let Some(s) = message.as_string() {
            return s;
        }
    }
    format!("{e:?}")
}

/// Returns true when the keydown originated in a native editing control.
/// Global Ctrl shortcuts must not replace text editing or contenteditable
/// behavior in those targets.
fn is_editable_keyboard_target(evt: &web_sys::KeyboardEvent) -> bool {
    let Some(target) = evt.target() else {
        return false;
    };
    if let Some(element) = target.dyn_ref::<web_sys::Element>() {
        if matches!(
            element.tag_name().to_ascii_uppercase().as_str(),
            "INPUT" | "TEXTAREA" | "SELECT"
        ) {
            return true;
        }
    }
    target
        .dyn_ref::<web_sys::HtmlElement>()
        .map(|element| element.is_content_editable())
        .unwrap_or(false)
}

/// Sleeps `ms` milliseconds (wasm32: setTimeout; host: no-op). Used
/// by the click-to-jump focus effect to let the render land before
/// scrolling and to clear the highlight after a brief moment.
#[cfg(target_arch = "wasm32")]
async fn sleep_ms(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        match web_sys::window() {
            Some(window) => {
                let _ = window
                    .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
            }
            None => {
                let _ = resolve.call0(&wasm_bindgen::JsValue::UNDEFINED);
            }
        }
    });
    let _ = js_sys::futures::JsFuture::from(promise).await;
}

#[cfg(not(target_arch = "wasm32"))]
async fn sleep_ms(_ms: i32) {}

/// Scrolls the grid row `row` into view (click-to-jump target). The
/// grid is a plain table (no virtualization), so the row's element id
/// is enough; the small delay lets the render that added the focus
/// highlight land first. Host: no-op.
#[cfg(target_arch = "wasm32")]
async fn scroll_row_into_view(row: usize) {
    sleep_ms(30).await;
    let element = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(&format!("grid-row-{row}")));
    if let Some(el) = element {
        el.scroll_into_view();
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn scroll_row_into_view(_row: usize) {}

/// Clamps every column selector into the grid's current column count
/// and clears derived panel results (clusters, recon facets) after an
/// undo/redo: history operations can change the column count (add /
/// remove column, data extension) and cell values, so selectors and
/// computed results referencing the old grid would otherwise go stale
/// (downstream consumers are bounds-checked, so the failure mode is a
/// confusing out-of-bounds error rather than a panic). All signals
/// are `Copy`; pass them by value.
fn clamp_after_history_change(grid: &Grid, targets: LoadTargets) {
    let mut t = targets;
    let cols = grid.column_model().len();
    t.view_state.set(state::GridViewState::default());
    t.facet_col
        .set(state::clamp_column_index((t.facet_col)(), cols));
    t.transform_col
        .set(state::clamp_column_index((t.transform_col)(), cols));
    t.col_op_col
        .set(state::clamp_column_index((t.col_op_col)(), cols));
    t.cluster_col
        .set(state::clamp_column_index((t.cluster_col)(), cols));
    t.judge_col
        .set(state::clamp_column_index((t.judge_col)(), cols));
    t.copy_source_col
        .set(state::clamp_column_index((t.copy_source_col)(), cols));
    t.clusters.set(Vec::new());
    t.cluster_ran.set(false);
    t.cluster_status.set(String::new());
    t.recon_facets.set(None);
}

/// Reloads the project list into the panel signals, composing
/// refiners-web's raw OPFS root listing with the app-side listing rules
/// (dependency ruling: app→web only, so the DuckDB recognition and
/// display formatting happen here via crate::duckdb's helpers).
async fn refresh_projects(
    mut projects: Signal<Vec<crate::duckdb::ProjectListingEntry>>,
    mut status: Signal<String>,
    mut is_error: Signal<bool>,
) {
    match refiners_web::projects::list_root_files().await {
        Ok(files) => {
            let mut list: Vec<crate::duckdb::ProjectListingEntry> = files
                .iter()
                .filter_map(|f| {
                    crate::duckdb::listing_entry_from_file(
                        &f.file_name,
                        f.size_bytes,
                        f.saved_at_ms,
                    )
                })
                .collect();
            list.sort_by(|a, b| a.name.cmp(&b.name));
            let n = list.len();
            projects.set(list);
            status.set(format!("{n} saved project(s)"));
            is_error.set(false);
        }
        Err(e) => {
            status.set(format!("could not list projects: {e}"));
            is_error.set(true);
        }
    }
}

/// Loads a project's facet-labels sidecar into the label signal,
/// returning a status note (empty when there is nothing to report).
/// Shared by the header OPFS load and the Projects panel load so both
/// paths apply the same fallback and error policy: a missing sidecar is
/// silent, an invalid or unreadable one never blocks the grid load (the
/// labels reset with a clear note instead).
async fn load_facet_labels_for_project(
    project: &str,
    mut facet_value_labels: Signal<
        BTreeMap<String, refiners_core::facet::FacetValueLabels>,
    >,
) -> String {
    match refiners_web::load_facet_labels_opfs(project).await {
        Ok(Some(saved)) => match state::facet_labels_from_json(&saved) {
            Ok(labels) => {
                let n: usize = labels.values().map(|o| o.len()).sum();
                facet_value_labels.set(labels);
                if n == 0 {
                    String::new()
                } else {
                    format!(" + facet labels ({n})")
                }
            }
            Err(e) => {
                facet_value_labels.set(BTreeMap::new());
                format!(" (facet labels invalid: {e}; labels reset)")
            }
        },
        Ok(None) => String::new(),
        Err(e) => {
            facet_value_labels.set(BTreeMap::new());
            format!(
                " (facet labels read failed: {}; labels reset)",
                js_error_text(&e)
            )
        }
    }
}

/// Persists the storage-format toggle: updates the signal immediately,
/// then writes the settings document (read-modify-write so other
/// settings keys survive). A settings write failure is reported in the
/// status but never reverts the in-memory choice.
fn persist_storage_format(
    format: crate::duckdb::StorageFormat,
    sender: SettingsSender,
    mut storage_format: Signal<crate::duckdb::StorageFormat>,
    mut status: Signal<String>,
    mut is_error: Signal<bool>,
) {
    storage_format.set(format);
    let mut entries = BTreeMap::new();
    entries.insert(
        state::STORAGE_FORMAT_SETTING_KEY.to_string(),
        format.as_str().to_string(),
    );
    let format_text = format.as_str().to_string();
    status.set(format!("storage format: {format_text} (saving…)"));
    is_error.set(false);
    if let Err(e) = queue_settings_update(
        sender,
        entries,
        Some((status, is_error, format_text.clone())),
    ) {
        status.set(format!(
            "storage format set to {format_text} but the settings save failed: {e}"
        ));
        is_error.set(true);
    }
}

/// Persists the #292 view state (facet column, mode) to the OPFS
/// settings document, read-modify-write so other keys survive.
/// Best-effort: view settings are cosmetic, so failures are silently
/// ignored.
fn persist_view_settings(
    sender: SettingsSender,
    facet_column: usize,
    mode: refiners_core::GridMode,
) {
    let mut entries = BTreeMap::new();
    entries.insert(
        state::VIEW_FACET_COLUMN_KEY.to_string(),
        facet_column.to_string(),
    );
    entries.insert(
        state::VIEW_MODE_KEY.to_string(),
        state::mode_settings_value(mode).to_string(),
    );
    let _ = queue_settings_update(sender, entries, None);
}

/// Persists the independent presentation choice without changing the
/// Rows/Records mode or persona settings.
fn persist_presentation_mode(sender: SettingsSender, mode: state::PresentationMode) {
    let mut entries = BTreeMap::new();
    entries.insert(
        state::PRESENTATION_MODE_KEY.to_string(),
        mode.as_str().to_string(),
    );
    let _ = queue_settings_update(sender, entries, None);
}

/// Shared "Save to OPFS" flow for the header button and the Ctrl+S
/// shortcut: serialize the grid + history + facet-label sidecar, write
/// the OPFS files, update dirty tracking, and refresh the quota display.
/// Sets `io_busy` for the duration so the header buttons show a busy
/// state. `project` names the project whose files are written — the
/// header flow writes the default current-session pair, so both
/// call sites pass `"project"`.
async fn save_session_opfs(
    targets: LoadTargets,
    project: &str,
    mut opfs_status: Signal<String>,
    mut quota_info: Signal<Option<refiners_web::quota::QuotaInfo>>,
    mut io_busy: Signal<bool>,
) {
    let mut t = targets;
    io_busy.set(true);
    let (json, history_json, labels_json) = {
        let snapshot = t.grid.read();
        let h = t.history.read();
        let labels = t.facet_value_labels.read();
        (
            refiners_web::grid_json(&snapshot),
            state::history_json(&h),
            state::facet_labels_to_json(&labels).to_string(),
        )
    };
    match refiners_web::save_project_opfs(&json).await {
        Ok(n) => {
            // The grid file is persisted from this point on, even if the
            // sidecar writes below fail.
            t.last_persisted_json.set(json);
            match refiners_web::save_history_opfs(&history_json).await {
                Ok(hn) => {
                    match refiners_web::save_facet_labels_opfs(project, &labels_json).await {
                        Ok(ln) => opfs_status.set(format!(
                            "saved {n} bytes grid + {hn} bytes history + {ln} bytes facet labels to OPFS"
                        )),
                        Err(e) => opfs_status.set(format!(
                            "grid + history saved ({n} + {hn} bytes) but facet labels save failed: {}",
                            js_error_text(&e)
                        )),
                    }
                }
                Err(e) => opfs_status.set(format!(
                    "grid saved ({n} bytes) but history save failed: {}",
                    js_error_text(&e)
                )),
            }
        }
        Err(e) => opfs_status.set(format!("save failed: {}", js_error_text(&e))),
    }
    // Refresh the quota display after the write.
    if let Ok(info) = refiners_web::quota::check_quota().await {
        quota_info.set(Some(info));
    }
    io_busy.set(false);
}

/// The root component: header (undo/redo, mode toggle, OPFS save/load),
/// status line, and the main split — facet panel left, grid + transform +
/// import right.
pub fn app() -> Element {
    // ---- state (dioxus signals) ----
    let mut grid = use_signal(state::demo_grid);
    let mut history = use_signal(History::new);
    let mut facet_col = use_signal(|| 0usize);
    let mut presentation_mode = use_signal(state::PresentationMode::default);
    let mut theme_mode = use_signal(|| {
        web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item("refiners.theme").ok().flatten())
            .map(|v| state::ThemeMode::parse(&v))
            .unwrap_or_default()
    });
    let mut sidebar_tab = use_signal(state::SidebarTab::default);
    let mut main_tab = use_signal(state::MainTab::default);
    let mut view_state = use_signal(state::GridViewState::default);
    // Custom facet names (#1011): (a) the panel label input text and
    // (b) the per-value label overlays, keyed by column name so labels
    // survive column reordering. Persisted via the OPFS sidecar
    // (facet_labels.json) using core's FacetValueLabels JSON helpers.
    let mut facet_label_input = use_signal(String::new);
    let mut facet_value_labels =
        use_signal(BTreeMap::<String, refiners_core::facet::FacetValueLabels>::new);
    let mut transform_col = use_signal(|| 0usize);
    let mut on_error = use_signal(|| OnError::FailFast);
    let mut expr = use_signal(|| "value".to_string());
    let mut expr_history = use_signal(state::ExprHistory::default);
    let mut history_apply_banner = use_signal(|| None::<(usize, usize)>);
    let mut transform_preview = use_signal(String::new);
    // Live transform preview (parity §1.4): before/after rows from
    // the last Preview click, plus its caption/error line. Distinct
    // from `transform_preview` above, which summarizes Apply results.
    let mut transform_preview_rows = use_signal(Vec::<state::TransformPreviewRow>::new);
    let mut transform_preview_status = use_signal(String::new);
    let mut transform_preview_status_is_error = use_signal(|| false);
    let mut import_buffer = use_signal(String::new);
    let mut import_format = use_signal(|| state::ImportFormatKind::Csv);
    // #6597: the import encoding selector's value (CSV/TSV byte path;
    // "auto" is the default, pasted content ignores it).
    let mut import_encoding = use_signal(|| "auto".to_string());
    // The picked file's name (empty when the buffer was pasted) — feeds
    // the engine-import plan's format suggestion (.ndjson detection).
    let mut import_file_name = use_signal(String::new);
    // The picked file's raw bytes — MARC import reads these directly
    // (binary ISO 2709 never flows through the text pipeline).
    let mut import_file_bytes = use_signal(Vec::<u8>::new);
    // MARC options (shown when the detected format is MARC).
    let mut marc_encoding = use_signal(|| refiners_core::MarcEncoding::Auto);
    let mut marc_join_separator = use_signal(|| "; ".to_string());
    let mut marc_skip_damaged = use_signal(|| false);
    let mut import_csv_header = use_signal(|| state::CsvHeaderMode::First);
    let mut import_csv_header_row = use_signal(|| 1usize);
    let mut import_csv_skip_rows = use_signal(|| 0usize);
    let mut import_csv_infer_numbers = use_signal(|| true);
    let mut import_json_record_path = use_signal(|| "[]".to_string());
    let mut import_json_max_depth = use_signal(|| 8usize);
    let mut import_json_trim_strings = use_signal(|| false);
    let mut import_xml_record_element = use_signal(String::new);
    let mut import_xml_trim_strings = use_signal(|| false);
    let mut import_xml_infer_numbers = use_signal(|| true);
    let mut import_xls_sheet_name = use_signal(String::new);
    let mut import_xls_sheet_index = use_signal(|| 0usize);
    let mut import_xls_header_rows = use_signal(|| 1usize);
    let mut import_xls_trim_strings = use_signal(|| false);
    let mut import_xls_skip_empty_rows = use_signal(|| true);
    let mut import_preview = use_signal(|| None::<Result<state::ImportPreview, String>>);
    let mut import_preview_used = use_signal(|| false);
    let mut invalidate_import_preview = move || {
        import_preview.set(None);
        import_preview_used.set(false);
    };
    let current_import_config = move || state::ImportConfig {
        format: import_format(),
        encoding: import_encoding(),
        csv_header: import_csv_header(),
        csv_header_row: import_csv_header_row(),
        csv_skip_rows: import_csv_skip_rows(),
        csv_infer_numbers: import_csv_infer_numbers(),
        json_record_path: import_json_record_path(),
        json_max_depth: import_json_max_depth(),
        json_trim_strings: import_json_trim_strings(),
        xml_record_element: import_xml_record_element(),
        xml_trim_strings: import_xml_trim_strings(),
        xml_infer_numbers: import_xml_infer_numbers(),
        marc_encoding: marc_encoding(),
        marc_join_separator: marc_join_separator(),
        marc_skip_damaged: marc_skip_damaged(),
        xls_sheet_name: import_xls_sheet_name(),
        xls_sheet_index: import_xls_sheet_index(),
        xls_header_rows: import_xls_header_rows(),
        xls_trim_strings: import_xls_trim_strings(),
        xls_skip_empty_rows: import_xls_skip_empty_rows(),
    };
    // Fetch-URL column addition (#2257).
    let mut fetch_base_col = use_signal(|| 0usize);
    let mut fetch_column_name = use_signal(String::new);
    let mut fetch_expression = use_signal(|| "value".to_string());
    let mut fetch_on_error = use_signal(|| refiners_core::FetchOnError::SetToBlank);
    let mut fetch_headers = use_signal(String::new);
    let mut fetch_status = use_signal(String::new);
    let mut fetch_status_is_error = use_signal(|| false);
    let mut fetch_busy = use_signal(|| false);
    // Search panel (#213 + engine numeric range).
    let mut search_query = use_signal(String::new);
    let mut search_numeric = use_signal(|| false);
    let mut search_col = use_signal(|| None::<usize>);
    let mut search_regex = use_signal(|| false);
    let mut search_lo = use_signal(String::new);
    let mut search_hi = use_signal(String::new);
    let mut search_hits = use_signal(Vec::<crate::duckdb::SearchHit>::new);
    let mut search_status = use_signal(String::new);
    let mut search_status_is_error = use_signal(|| false);
    let mut search_busy = use_signal(|| false);
    // Click-to-jump target from the search panel: (row, col) of the
    // cell to focus and briefly highlight in the grid view.
    let mut focus_cell = use_signal(|| None::<(usize, usize)>);
    // SQL panel: queries and edits over the grid's DuckDB table.
    let mut sql_query = use_signal(String::new);
    let mut sql_result = use_signal(|| None::<state::SqlResultTable>);
    let mut sql_last_json = use_signal(|| None::<String>);
    let mut sql_status = use_signal(String::new);
    let mut sql_status_is_error = use_signal(|| false);
    let mut sql_busy = use_signal(|| false);
    // Persona framework: active persona + module toggles.
    let mut persona_state = use_signal(state::PersonaState::default);
    // #705: row sampling via the DuckDB engine (the `duckdb::sample` module).
    let mut sample_method = use_signal(|| "first".to_string());
    let mut sample_size = use_signal(|| "100".to_string());
    let mut sample_seed = use_signal(String::new);
    let mut sample_status = use_signal(String::new);
    let mut sample_busy = use_signal(|| false);
    // File-source sampling: "grid" samples the current grid (Table
    // source); "file" samples an uploaded CSV/TSV/Parquet via OPFS +
    // VFS registration.
    let mut sample_source = use_signal(|| "grid".to_string());
    let mut sample_file_name = use_signal(String::new);
    let mut sample_file_bytes = use_signal(Vec::<u8>::new);
    let mut status = use_signal(|| "ready".to_string());
    let mut status_is_error = use_signal(|| false);
    let mut opfs_status = use_signal(String::new);
    // Column operations panel.
    let mut col_op_col = use_signal(|| 0usize);
    let mut new_col_name = use_signal(String::new);
    let mut new_col_expr = use_signal(|| "value".to_string());
    let mut bulk_column_names = use_signal(String::new);
    let mut protection_col = use_signal(|| 0usize);
    let mut protection_action = use_signal(|| state::ProtectionActionKind::Pseudonymize);
    let mut protection_first_parameter = use_signal(String::new);
    let mut protection_second_parameter = use_signal(String::new);
    let mut protection_suppression = use_signal(|| false);
    let mut protection_suppression_columns = use_signal(String::new);
    let mut protection_threshold = use_signal(|| "5".to_string());
    let mut protection_seal_history = use_signal(|| false);
    let mut protection_mapping = use_signal(|| None::<refiners_core::ProtectionMapping>);
    let mut protection_status = use_signal(String::new);
    let mut protection_status_is_error = use_signal(|| false);
    let mut ai_enabled = use_signal(|| false);
    let mut ai_provider = use_signal(|| refiners_core::ai_client::AiProvider::Local);
    let mut ai_endpoint = use_signal(|| "http://127.0.0.1:8081".to_string());
    let mut ai_model = use_signal(|| "refiners".to_string());
    let mut ai_api_key = use_signal(String::new);
    let mut ai_allow_host = use_signal(String::new);
    let mut ai_remote_risk = use_signal(|| false);
    let mut ai_input = use_signal(String::new);
    let mut ai_messages = use_signal(Vec::<refiners_core::ai_client::AiChatMessage>::new);
    let mut ai_status = use_signal(|| "AI is off; no requests will be sent".to_string());
    let mut ai_status_is_error = use_signal(|| false);
    let mut ai_busy = use_signal(|| false);
    // Clustering panel.
    let mut cluster_col = use_signal(|| 0usize);
    let mut cluster_method = use_signal(|| state::ClusterMethod::ALL[0]);
    // #3392: custom fingerprint token separator (applies to the
    // fingerprint keyer; empty = default whitespace splitting).
    let mut cluster_separator = use_signal(String::new);
    // kNN options (apply to the kNN methods only; empty = the fixed
    // defaults KNN_MAX_DISTANCE / KNN_BLOCK_SIZE).
    let mut knn_threshold_text = use_signal(String::new);
    let mut knn_block_size_text = use_signal(String::new);
    // "Show the code" transparency panel: the toggle, and the most
    // recent GREL expression evaluated this session with a label of
    // what it was applied to. (Operations themselves do not store
    // expressions — the panel reads the operation JSON from the
    // history and only the expression from this signal.)
    let mut show_code = use_signal(|| false);
    let mut history_io_open = use_signal(|| false);
    let mut history_io_text = use_signal(String::new);
    let mut history_io_status = use_signal(String::new);
    let mut history_io_status_is_error = use_signal(|| false);
    let mut last_expression = use_signal(|| None::<(String, String)>);
    let mut clusters = use_signal(Vec::<Cluster>::new);
    let mut cluster_ran = use_signal(|| false);
    let mut cluster_status = use_signal(String::new);
    let mut cluster_status_is_error = use_signal(|| false);
    // Per-cluster chosen canonical value for the merge radios, keyed
    // by cluster index; absent means the cluster's representative
    // (most frequent variant, ties broken by earliest row — core's
    // choice). Cleared whenever the cluster list is replaced.
    let mut merge_canonical = use_signal(BTreeMap::<usize, String>::new);
    let mut cluster_selected = use_signal(std::collections::BTreeSet::<usize>::new);
    // Reconciliation judgment panel.
    let mut judge_row = use_signal(|| 0usize);
    let mut judge_col = use_signal(|| 0usize);
    // Reconciliation mass actions (bulk judgments, column-wide
    // judgments, recon copy source column).
    let mut copy_source_col = use_signal(|| 0usize);
    // Recon facets (computed on demand, like the clustering panel).
    let mut recon_facets = use_signal(|| None::<state::ReconFacetResults>);
    let mut recon_facets_status = use_signal(String::new);
    let mut recon_facets_is_error = use_signal(|| false);
    // Recon service connection (fetch transport, wasm only).
    let mut recon_service_url = use_signal(|| state::DEFAULT_RECON_SERVICE_URL.to_string());
    let mut recon_version = use_signal(|| refiners_core::ReconVersionChoice::Auto);
    let mut recon_headers = use_signal(String::new);
    let mut recon_manifest = use_signal(|| None::<refiners_core::ReconServiceManifest>);
    let mut recon_status = use_signal(String::new);
    let mut recon_status_is_error = use_signal(|| false);
    let mut recon_busy = use_signal(|| false);
    // Recon query options (type filter, candidate limit).
    let mut recon_type_id = use_signal(String::new);
    let mut recon_limit = use_signal(|| state::DEFAULT_RECON_LIMIT.to_string());
    // Data extension panel (property picker + fetch via
    // refiners_core::recon_client::extend_column).
    let mut ext_properties = use_signal(|| vec![state::ExtPropertyInput::default()]);
    let mut ext_status = use_signal(String::new);
    let mut ext_status_is_error = use_signal(|| false);
    let mut ext_busy = use_signal(|| false);
    // Offline indicator (navigator.onLine + online/offline events,
    // listeners registered once at mount below).
    let mut online = use_signal(|| {
        web_sys::window()
            .map(|w| w.navigator().on_line())
            .unwrap_or(true)
    });
    // Ctrl+S bridge: the raw keydown listener sets this; the effect
    // below performs the async save from component scope.
    let mut save_requested = use_signal(|| false);
    // Guards the OPFS save/load buttons while an async file operation is
    // in flight (set inside save_session_opfs and the load handler).
    let mut io_busy = use_signal(|| false);
    // Milestone demo scenario (crate::demo::run_demo): replaces the
    // current grid + history with the demo run's result.
    let mut demo_busy = use_signal(|| false);
    let mut demo_status = use_signal(String::new);
    // The demo run's step log, rendered as a collapsible list.
    let mut demo_steps = use_signal(Vec::<crate::demo::DemoStep>::new);
    // Long-operation progress (#4236): set by the core progress
    // callbacks (import) and the file-read handlers; rendered as a
    // status-line bar alongside the quota bar.
    let mut progress = use_signal(|| None::<state::ProgressState>);
    // Last-used export format, owned by App so the choice survives
    // ExportPanel remounts.
    let export_kind = use_signal(|| state::ExporterKind::Csv);
    // DuckDB acceleration diagnostics panel.
    let mut proof_report = use_signal(|| None::<crate::duckdb::ProofReport>);
    let mut proof_busy = use_signal(|| false);
    // OPFS quota display (loaded at mount, refreshed after saves/loads).
    // Held as the parsed QuotaInfo so the projects panel can render a
    // usage bar; the status line derives its text from it.
    let mut quota_info = use_signal(|| None::<refiners_web::quota::QuotaInfo>);
    let mut memory_info = use_signal(|| crate::memory::memory_info().ok());
    // Project management panel. The listing covers both storage formats
    // (JSON and DuckDB), composed app-side from refiners-web's raw OPFS
    // root listing via crate::duckdb::listing_entry_from_file.
    let projects = use_signal(Vec::<crate::duckdb::ProjectListingEntry>::new);
    let mut projects_status = use_signal(String::new);
    let mut projects_status_is_error = use_signal(|| false);
    let mut projects_busy = use_signal(|| false);
    let mut new_project_name = use_signal(String::new);
    let mut rename_target = use_signal(|| None::<String>);
    let mut rename_text = use_signal(String::new);
    // Storage-format toggle (#DuckDB persistence): JSON is the canonical
    // default, DuckDB the opt-in accelerator (no dual-write). Persisted
    // in the OPFS settings document; loaded once at mount below.
    let mut storage_format = use_signal(|| crate::duckdb::StorageFormat::Json);
    // Whether the DuckDB engine initialized in this session (drives the
    // persistence button truth tables and the Enable button).
    let mut duckdb_available = use_signal(|| false);
    // Dirty tracking for load confirmation: the grid JSON exactly as
    // last persisted (OPFS save, file save, project save-as, or load).
    // The initial demo grid counts as persisted so the first load does
    // not prompt.
    let mut last_persisted_json = use_signal(|| refiners_web::grid_json(&state::demo_grid()));

    // One ordered settings writer for presentation, persona, view, and
    // storage-format mutations. The receiver is taken once by the worker.
    let (settings_tx, settings_rx) = use_hook(|| {
        let (sender, receiver) = futures::channel::mpsc::unbounded::<SettingsUpdate>();
        (sender, Rc::new(RefCell::new(Some(receiver))))
    });
    let settings_sender = SettingsSender {
        sender: use_signal(|| settings_tx),
        revisions: use_signal(BTreeMap::new),
    };
    use_future(move || {
        let settings_rx = settings_rx.clone();
        async move {
            let receiver = settings_rx.borrow_mut().take();
            if let Some(receiver) = receiver {
                run_settings_writer(receiver).await;
            }
        }
    });

    // Load the quota display once at mount; the save/load handlers
    // refresh it after each operation.
    use_future(move || async move {
        match refiners_web::quota::check_quota().await {
            Ok(info) => quota_info.set(Some(info)),
            Err(_) => quota_info.set(None),
        }
    });

    // Load the project list once at mount; the panel's handlers refresh
    // it after each mutation.
    use_future(move || async move {
        refresh_projects(projects, projects_status, projects_status_is_error).await;
    });

    // Load the persisted settings (storage-format toggle, #292 view
    // state) and the DuckDB engine availability once at mount.
    use_future(move || async move {
        // Peek avoids subscribing this one-time restoration to its own
        // revision updates. Each key is restored independently so a newer
        // choice in one setting cannot block unrelated saved settings.
        let mount_revisions = (*settings_sender.revisions.peek()).clone();
        let loaded = refiners_web::projects::load_settings().await;
        let current_revisions = (*settings_sender.revisions.peek()).clone();
        let changed = |key: &str| {
            state::settings_key_changed(&mount_revisions, &current_revisions, key)
        };
        match loaded {
            Ok(settings) => {
                if !changed(state::STORAGE_FORMAT_SETTING_KEY) {
                    storage_format.set(state::storage_format_from_settings(
                        settings.get(state::STORAGE_FORMAT_SETTING_KEY).map(String::as_str),
                    ));
                }
                if !changed(state::VIEW_FACET_COLUMN_KEY) {
                    let restored = state::facet_column_from_settings(
                        settings.get(state::VIEW_FACET_COLUMN_KEY).map(String::as_str),
                    );
                    facet_col.set(state::clamp_column_index(
                        restored,
                        grid.peek().column_model().len(),
                    ));
                }
                if !changed(state::VIEW_MODE_KEY) {
                    let mode = state::mode_from_settings(
                        settings.get(state::VIEW_MODE_KEY).map(String::as_str),
                    );
                    grid.write().set_mode(mode);
                }
                let restored = state::persona_state_from_settings(&settings);
                let current = (*persona_state.peek()).clone();
                persona_state.set(state::merge_persona_restoration(
                    restored,
                    current,
                    &mount_revisions,
                    &current_revisions,
                ));
                if !changed(state::PRESENTATION_MODE_KEY) {
                    let restored = state::presentation_mode_from_settings(&settings);
                    presentation_mode.set(restored);
                    if !settings.contains_key(state::PRESENTATION_MODE_KEY) {
                        let mut initial = BTreeMap::new();
                        initial.insert(
                            state::PRESENTATION_MODE_KEY.to_string(),
                            restored.as_str().to_string(),
                        );
                        let _ = queue_settings_update(settings_sender, initial, None);
                    }
                }
            }
            Err(_) => {
                if !changed(state::STORAGE_FORMAT_SETTING_KEY) {
                    storage_format.set(crate::duckdb::StorageFormat::Json);
                }
                if !changed(state::PRESENTATION_MODE_KEY) {
                    presentation_mode.set(state::PresentationMode::default());
                }
            }
        }
        duckdb_available.set(crate::duckdb::is_available());
    });

    // Shared load-reset bundle for every grid-replacing handler below.
    let load_targets = LoadTargets {
        grid,
        history,
        history_io_open,
        history_io_text,
        history_io_status,
        history_io_status_is_error,
        facet_col,
        view_state,
        facet_label_input,
        facet_value_labels,
        transform_col,
        col_op_col,
        protection_mapping,
        cluster_col,
        clusters,
        cluster_ran,
        cluster_status,
        merge_canonical,
        judge_row,
        judge_col,
        copy_source_col,
        recon_facets,
        recon_facets_status,
        search_hits,
        search_status,
        sql_result,
        sql_last_json,
        sql_status,
        last_persisted_json,
        last_expression,
    };

    // Global listeners (online/offline indicator, keyboard shortcuts),
    // registered once at mount. `into_js_value` hands closure ownership
    // to the JS side (they live for the page lifetime — the app never
    // unmounts), the same pattern dioxus-web's own history listener
    // uses. Raw listeners do synchronous signal writes only; the async
    // Ctrl+S save is bridged through `save_requested` + the effect
    // below, where `spawn` has a valid scope (a raw listener has no
    // dioxus scope to spawn in).
    use_future(move || async move {
        let Some(window) = web_sys::window() else {
            return;
        };
        let on_online = Closure::<dyn FnMut()>::new(move || online.set(true));
        let on_offline = Closure::<dyn FnMut()>::new(move || online.set(false));
        let _ = window.add_event_listener_with_callback(
            "online",
            &on_online.into_js_value().unchecked_into(),
        );
        let _ = window.add_event_listener_with_callback(
            "offline",
            &on_offline.into_js_value().unchecked_into(),
        );

        let on_keydown = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(move |evt: web_sys::KeyboardEvent| {
            match state::match_shortcut_for_target(
                evt.ctrl_key(),
                evt.shift_key(),
                evt.alt_key(),
                &evt.key(),
                is_editable_keyboard_target(&evt),
            ) {
                Some(state::Shortcut::Undo) => {
                    evt.prevent_default();
                    let msg = state::undo(&mut grid.write(), &mut history.write());
                    let is_err = msg.starts_with("nothing");
                    if !is_err {
                        clamp_after_history_change(
                            &grid.read(),
                            load_targets,
                        );
                    }
                    status.set(msg);
                    status_is_error.set(is_err);
                }
                Some(state::Shortcut::Redo) => {
                    evt.prevent_default();
                    let msg = state::redo(&mut grid.write(), &mut history.write());
                    let is_err = msg.starts_with("nothing");
                    if !is_err {
                        clamp_after_history_change(
                            &grid.read(),
                            load_targets,
                        );
                    }
                    status.set(msg);
                    status_is_error.set(is_err);
                }
                Some(state::Shortcut::Save) => {
                    evt.prevent_default();
                    save_requested.set(true);
                }
                Some(state::Shortcut::Cancel) => {
                    // Escape: cancel the inline project rename and close any
                    // open <details> dropdown menus.
                    rename_target.set(None);
                    if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
                        while let Ok(Some(el)) = doc.query_selector("details[open]") {
                            let _ = el.remove_attribute("open");
                        }
                    }
                }
                None => {}
            }
        });
        let _ = window.add_event_listener_with_callback(
            "keydown",
            &on_keydown.into_js_value().unchecked_into(),
        );
    });

    // Ctrl+S bridge: runs in component scope after the signal write
    // triggers a re-render, where `spawn` is valid.
    use_effect(move || {
        if save_requested() {
            save_requested.set(false);
            let _ = spawn(async move {
                save_session_opfs(
                    load_targets,
                    "project",
                    opfs_status,
                    quota_info,
                    io_busy,
                )
                .await;
            });
        }
    });

    // Click-to-jump (search panel): when a hit focuses a cell, scroll
    // its row into view and clear the highlight after a brief moment.
    // Runs post-render, so the row element already exists; the effect
    // re-runs on every focus change (the None clear re-entry is
    // guarded by the `if let`).
    use_effect(move || {
        if let Some((row, col)) = focus_cell() {
            let _ = spawn(async move {
                scroll_row_into_view(row).await;
                sleep_ms(2000).await;
                // Clear only if this focus is still the current one —
                // a newer click may have replaced it while this timer
                // was pending.
                if focus_cell() == Some((row, col)) {
                    focus_cell.set(None);
                }
            });
        }
    });

    // ---- render snapshots ----
    let grid_snapshot: Grid = grid.read().clone();
    // Column profiling: profiles recompute once per
    // grid change — the memo subscribes only to the grid signal, so
    // unrelated re-renders (typing in any input) reuse the cache.
    let profiles_memo = use_memo(move || state::profile_panel_data(&grid.read()));
    let column_names: Vec<String> = grid_snapshot.column_model().names().to_vec();
    let presentation_snapshot = presentation_mode();
    let (main_style, left_style) = match presentation_snapshot {
        state::PresentationMode::OpenRefine => (
            "display: flex; gap: 12px; padding: 12px; align-items: flex-start; flex-wrap: wrap;",
            "width: 280px; flex-shrink: 0;",
        ),
        state::PresentationMode::Modular => (MAIN_STYLE, LEFT_STYLE),
    };
    let view_state_snapshot = view_state();
    let (
        view_row_indices,
        view_page_number,
        view_page_count,
        total_row_count,
        view_error,
        export_view_row_indices,
    ) = match state::grid_view_page_and_row_indices(&grid_snapshot, &view_state_snapshot) {
        Ok((page, all_rows)) => {
            let page_number = page.page;
            let page_count = page.page_count;
            let total_rows = page.total_rows;
            (
                page.rows,
                page_number,
                page_count,
                total_rows,
                None,
                all_rows,
            )
        }
        Err(error) => {
            let total = grid_snapshot.len();
            let all_rows: Vec<usize> = (0..total).collect();
            let rows = all_rows
                .iter()
                .take(state::DEFAULT_GRID_PAGE_SIZE)
                .copied()
                .collect();
            (
                rows,
                0,
                if total == 0 { 0 } else { 1 },
                total,
                Some(error),
                all_rows,
            )
        }
    };
    let has_view_filter = view_state_snapshot.filter.is_some();
    let has_view_sort = view_state_snapshot.sort.is_some();
    let view_valid = view_error.is_none();
    let visible_row_count = view_row_indices.len();
    let view_page_size = view_state_snapshot
        .page_size
        .clamp(1, state::MAX_GRID_PAGE_SIZE);
    // Persist a clamped page after render so a later row-count increase
    // cannot make a stale stored page valid again and jump the view.
    // Avoid recomputing the sort, and do not overwrite a newer view/grid.
    let snapshot_row_count = grid_snapshot.len();
    use_effect(move || {
        if view_state_snapshot.page == view_page_number {
            return;
        }
        let current = view_state();
        if current != view_state_snapshot || grid.read().len() != snapshot_row_count {
            return;
        }
        let mut corrected = current;
        corrected.page = view_page_number;
        view_state.set(corrected);
    });
    let mode = grid_snapshot.mode();
    let mode_label = format!("Mode: {mode:?}");
    let can_undo = history.read().can_undo();
    let can_redo = history.read().can_redo();
    let undo_disabled = !can_undo;
    let redo_disabled = !can_redo;
    let history_past_count = history.read().past().len();
    let history_future_count = history.read().future().len();
    let history_total_count = history_past_count + history_future_count;
    let history_past_labels: Vec<String> = history
        .read()
        .past()
        .iter()
        .enumerate()
        .map(|(i, op)| format!("{}. {:?}", i + 1, op))
        .map(|s| if s.len() > 72 { format!("{}…", s.chars().take(72).collect::<String>()) } else { s })
        .collect();
    let live_grel_syntax: Result<(), String> = {
        let e = expr();
        if e.trim().is_empty() {
            Ok(())
        } else {
            state::preview_transform(&grid_snapshot, transform_col(), &e, refiners_core::OnError::FailFast, 1)
                .map(|_| ())
        }
    };
    let project_title_label = {
        let name = import_file_name();
        if !name.trim().is_empty() {
            name
        } else {
            "Demo dataset".to_string()
        }
    };
    let page_first_row = if visible_row_count == 0 {
        0
    } else {
        view_page_number.saturating_mul(view_page_size) + 1
    };
    let page_last_row = if visible_row_count == 0 {
        0
    } else {
        page_first_row + visible_row_count - 1
    };
    // "Show the code" transparency panel: the most recent operations'
    // JSON (the archive history.json per-entry shape) and the last
    // GREL expression evaluated this session, snapshotted once per
    // render. Operations do not store expressions, so the expression
    // comes from its own signal rather than the history.
    let code_op_json: Vec<String> = {
        let h = history.read();
        state::recent_operation_json(&h, 3)
    };
    let has_code_ops = !code_op_json.is_empty();
    let last_expr_snapshot: Option<(String, String)> = last_expression();
    let has_last_expr = last_expr_snapshot.is_some();
    let code_toggle_label = if show_code() {
        "⟨/⟩ Hide code"
    } else {
        "⟨/⟩ Show code"
    };
    // Copy-to-clipboard blocks for the panel (mirrors the Export
    // panel's copy button: clone the text into the handler, then
    // async move).
    let code_expr_block: Vec<Element> = match last_expr_snapshot {
        Some((label, code)) => {
            let copy_text = code.clone();
            vec![rsx! {
                div { style: "margin: 4px 0;",
                    p { style: "margin: 2px 0;", strong { "{label}" } }
                    pre {
                        style: "background: #f6f6f6; border: 1px solid #ddd; padding: 6px; overflow-x: auto; font-size: 0.8rem; white-space: pre-wrap; word-break: break-all;",
                        "{code}"
                    }
                    button {
                        style: "{APP_BUTTON_STYLE}",
                        onclick: move |_| {
                            let text = copy_text.clone();
                            async move {
                                match refiners_web::clipboard::write_text(&text).await {
                                    Ok(()) => {
                                        status.set(
                                            "copied expression to the clipboard".to_string()
                                        );
                                        status_is_error.set(false);
                                    }
                                    Err(e) => {
                                        status.set(format!("copy failed: {e}"));
                                        status_is_error.set(true);
                                    }
                                }
                            }
                        },
                        "Copy expression"
                    }
                }
            }]
        }
        None => Vec::new(),
    };
    let code_op_blocks: Vec<Element> = code_op_json
        .into_iter()
        .enumerate()
        .map(|(i, json)| {
            let copy_text = json.clone();
            rsx! {
                div { key: "{i}", style: "margin: 4px 0;",
                    pre {
                        style: "background: #f6f6f6; border: 1px solid #ddd; padding: 6px; overflow-x: auto; font-size: 0.8rem; max-height: 240px; overflow-y: auto; white-space: pre-wrap; word-break: break-all;",
                        "{json}"
                    }
                    button {
                        style: "{APP_BUTTON_STYLE}",
                        onclick: move |_| {
                            let text = copy_text.clone();
                            async move {
                                match refiners_web::clipboard::write_text(&text).await {
                                    Ok(()) => {
                                        status.set(
                                            "copied operation JSON to the clipboard".to_string()
                                        );
                                        status_is_error.set(false);
                                    }
                                    Err(e) => {
                                        status.set(format!("copy failed: {e}"));
                                        status_is_error.set(true);
                                    }
                                }
                            }
                        },
                        "Copy JSON"
                    }
                }
            }
        })
        .collect();
    let quota_display = match quota_info.read().as_ref() {
        Some(info) => refiners_web::quota::format_quota(info),
        None => "OPFS quota: unavailable".to_string(),
    };
    let memory_display = match memory_info.read().as_ref() {
        Some(info) => crate::memory::format_memory_info(info),
        None => "WASM memory: unavailable".to_string(),
    };
    let memory_percent = memory_info
        .read()
        .as_ref()
        .map(|info| info.percent_used().clamp(0.0, 100.0))
        .unwrap_or(0.0);
    let memory_bar_color = if memory_percent >= 95.0 {
        "#b00020"
    } else if memory_percent >= 80.0 {
        "#b06000"
    } else {
        "#4a7ebb"
    };
    let online_text = if online() {
        "● online"
    } else {
        "● offline — shell cached; recon services unreachable"
    };
    let online_style = if online() {
        "margin-left: 12px; color: #067d06;"
    } else {
        "margin-left: 12px; color: #b00020; font-weight: 600;"
    };
    let quota_percent = quota_info
        .read()
        .as_ref()
        .map(|info| info.percent_used.clamp(0.0, 100.0))
        .unwrap_or(0.0);
    // Quota warning state (#2792): shared by the persistent status-line
    // bar and the Projects panel bar (threshold logic host-tested in
    // state.rs).
    let quota_warning = quota_info
        .read()
        .as_ref()
        .map(|info| state::quota_warning(info.percent_used))
        .unwrap_or(false);
    let quota_bar_color = quota_info
        .read()
        .as_ref()
        .map(|info| state::quota_bar_color(info.percent_used))
        .unwrap_or(state::QUOTA_BAR_NORMAL);
    let quota_text_style = if quota_warning {
        "margin-left: 6px; color: #b00020; font-weight: 600;"
    } else {
        "margin-left: 6px; color: #555;"
    };
    // Long-operation progress (#4236): snapshots for the status-line
    // bar. Set by the import progress callback and the file-read
    // handlers; synchronous parse work only shows the final state
    // (the browser cannot paint mid-handler).
    let (progress_active, progress_width, progress_text) = match progress.read().as_ref() {
        Some(p) => (true, format!("{:.0}%", p.percent()), p.display_text()),
        None => (false, String::new(), String::new()),
    };
    let import_format_options: Vec<Element> = state::ImportFormatKind::ALL
        .iter()
        .map(|f| {
            let sel = *f == import_format();
            rsx! {
                option { key: "{f.label()}", value: "{f.label()}", selected: sel, "{f.label()}" }
            }
        })
        .collect();
    // #6597: the encoding selector's options (shown for CSV/TSV).
    let encoding_options: Vec<Element> = state::ENCODING_CHOICES
        .iter()
        .map(|(value, label)| {
            let sel = import_encoding() == *value;
            rsx! {
                option { key: "{value}", value: "{value}", selected: sel, "{label}" }
            }
        })
        .collect();
    let import_csv_header_options: Vec<Element> = state::CsvHeaderMode::ALL
        .iter()
        .map(|mode| {
            let sel = *mode == import_csv_header();
            rsx! {
                option { key: "{mode.label()}", value: "{mode.label()}", selected: sel, "{mode.label()}" }
            }
        })
        .collect();
    let projects_status_style = if projects_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    let status_style = if status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };

    // Column <option> lists for the two selectors.
    // Name of the currently-selected facet column: the value-label
    // overlays are keyed by it (#1011).
    let facet_column_name = grid_snapshot
        .column_model()
        .name(facet_col())
        .unwrap_or("?")
        .to_string();
    // The value-label callback below moves its capture into an FnMut
    // closure; the export panel further down still borrows the
    // original, so the callback gets its own clone.
    let facet_column_name_cb = facet_column_name.clone();
    let facet_options: Vec<Element> = column_names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let selected = facet_col() == i;
            rsx! {
                option { key: "{i}", value: "{i}", selected: selected, "{name}" }
            }
        })
        .collect();
    let transform_options: Vec<Element> = column_names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let selected = transform_col() == i;
            rsx! {
                option { key: "{i}", value: "{i}", selected: selected, "{name}" }
            }
        })
        .collect();
    // On-error policy selector options (default: fail fast).
    let on_error_options: Vec<Element> = state::ON_ERROR_CHOICES
        .iter()
        .map(|policy| {
            let selected = on_error() == *policy;
            let label = state::on_error_label(*policy);
            rsx! {
                option { key: "{label}", value: "{label}", selected: selected, "{label}" }
            }
        })
        .collect();
    // One-click common-transform buttons; each handler moves its own
    // copy of the (Copy) transform kind.
    let common_transform_buttons: Vec<Element> = state::CommonTransform::ALL
        .into_iter()
        .map(|transform| {
            let label = transform.label();
            rsx! {
                button {
                    key: "{label}",
                    style: "{APP_BUTTON_STYLE}",
                    onclick: move |_| {
                        let col = transform_col();
                        let mut g = grid.write();
                        let mut h = history.write();
                        let result = state::grid_view_row_indices(&g, &view_state())
                            .and_then(|rows| {
                                state::apply_common_transform_to_rows(
                                    &mut g,
                                    &mut h,
                                    col,
                                    transform,
                                    &rows,
                                )
                            });
                        match result {
                            Ok(n) => {
                                // Remember the GREL equivalent for the
                                // "show the code" panel.
                                let col_name = g
                                    .column_model()
                                    .names()
                                    .get(col)
                                    .cloned()
                                    .unwrap_or_default();
                                last_expression.set(Some((
                                    format!(
                                        "common transform '{label}' on column '{col_name}' (GREL equivalent)"
                                    ),
                                    transform.grel_equivalent().to_string(),
                                )));
                                status.set(format!(
                                    "applied '{label}' to {n} cell(s) in column {col}"
                                ));
                                status_is_error.set(false);
                            }
                            Err(e) => {
                                status.set(format!("transform failed: {e}"));
                                status_is_error.set(true);
                            }
                        }
                    },
                    "{label}"
                }
            }
        })
        .collect();

    // ---- live transform preview render state (parity §1.4) ----
    // Snapshot the preview signals and pre-compute the row elements
    // and styles so the rsx `if` blocks neither borrow-then-move the
    // rows nor read signals inline.
    let preview_rows_snapshot = transform_preview_rows();
    let has_preview_rows = !preview_rows_snapshot.is_empty();
    let preview_status_text = transform_preview_status();
    let has_preview_status = !preview_status_text.is_empty();
    let preview_status_style = if transform_preview_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        HINT_STYLE
    };
    let preview_row_elements: Vec<Element> = preview_rows_snapshot
        .iter()
        .map(|row| {
            let text = format!("{} | {} → {}", row.row, row.before, row.after);
            rsx! {
                div { style: "white-space: pre-wrap; word-break: break-all; padding: 1px 0;", "{text}" }
            }
        })
        .collect();

    // ---- profiling panel render state ----
    // Snapshot the memo so the rsx captures owned locals; the table
    // rows are pre-built so the rsx `if` does not borrow-then-move.
    let profiles_snapshot = profiles_memo.read().clone();
    let profiles_error = profiles_snapshot.as_ref().err().cloned().unwrap_or_default();
    let profiles = profiles_snapshot.unwrap_or_default();
    let has_profiles = !profiles.is_empty();
    let profiles_summary = state::profile_summary(&profiles);
    let profile_row_elements: Vec<Element> = profiles
        .iter()
        .map(|p| {
            let name = p.name.clone();
            let inferred = p.inferred_type;
            let null_pct = state::format_profile_percent(p.null_percent());
            let blank_pct = state::format_profile_percent(p.blank_percent());
            let error_pct = state::format_profile_percent(p.error_percent());
            let distinct = p.distinct_count;
            let top = state::format_profile_top_values(&p.top_values);
            let numeric = p
                .numeric_stats
                .as_ref()
                .map(state::format_profile_numeric)
                .unwrap_or_default();
            let row_style = if p.has_issues() {
                "background: #fdf3f3;"
            } else {
                ""
            };
            rsx! {
                tr { style: row_style,
                    td { style: "{PROFILE_CELL_STYLE}", "{name}" }
                    td { style: "{PROFILE_CELL_STYLE}", "{inferred}" }
                    td { style: "{PROFILE_CELL_STYLE}", "{null_pct}" }
                    td { style: "{PROFILE_CELL_STYLE}", "{blank_pct}" }
                    td { style: "{PROFILE_CELL_STYLE}", "{error_pct}" }
                    td { style: "{PROFILE_CELL_STYLE}", "{distinct}" }
                    td { style: "{PROFILE_CELL_STYLE}", "{top}" }
                    td { style: "{PROFILE_CELL_STYLE}", "{numeric}" }
                }
            }
        })
        .collect();

    // ---- column operations + clustering panel render state ----
    let col_op_index = col_op_col();
    let col_count = grid_snapshot.column_model().len();
    let col_op_options = column_options(&column_names, col_op_index);
    let cluster_col_options = column_options(&column_names, cluster_col());
    let move_left_disabled = col_op_index == 0;
    let move_right_disabled = col_op_index + 1 >= col_count;
    let remove_disabled = col_count <= 1;

    let cluster_method_options: Vec<Element> = state::ClusterMethod::ALL
        .iter()
        .map(|m| {
            let selected = cluster_method() == *m;
            let label = m.label();
            rsx! {
                option { key: "{label}", value: "{label}", selected: selected, "{label}" }
            }
        })
        .collect();

    // Whether the selected method is a kNN variant (drives the
    // threshold / block-size inputs in the method bar).
    let cluster_is_knn = matches!(cluster_method(), state::ClusterMethod::Knn(_));

    // One row per displayed cluster; the Merge button re-runs
    // clustering on the updated grid so the list stays consistent.
    // Each cluster offers one radio per variant value (with its
    // occurrence count) to choose the canonical value — defaulting to
    // the cluster's representative (most frequent variant, ties
    // broken by earliest row, core's choice) — and the merge applies
    // the chosen canonical through history.execute (one undoable
    // MassEdit).
    let merge_canonical_snapshot = merge_canonical();
    let cluster_rows: Vec<Element> = clusters()
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let rep = c.representative.clone();
            let count = c.members.len();
            let chosen = merge_canonical_snapshot
                .get(&i)
                .cloned()
                .unwrap_or_else(|| rep.clone());
            let variant_radios: Vec<Element> = state::cluster_variants(c)
                .iter()
                .map(|(value, variant_count)| {
                    let value = value.clone();
                    let sel = value == chosen;
                    let label = format!("{value} ({variant_count})");
                    let radio_name = format!("merge-canonical-{i}");
                    rsx! {
                        label { style: "font-size: 0.85rem; margin-right: 8px; white-space: nowrap;",
                            input {
                                r#type: "radio",
                                name: "{radio_name}",
                                checked: sel,
                                oninput: move |_| {
                                    merge_canonical.write().insert(i, value.clone());
                                },
                            }
                            " {label}"
                        }
                    }
                })
                .collect();
            let is_selected = cluster_selected().contains(&i);
            rsx! {
                div { key: "{i}", style: "border-top: 1px solid #eee; padding: 4px 0;",
                    div { style: "display: flex; gap: 6px; align-items: center;",
                        input {
                            r#type: "checkbox",
                            checked: is_selected,
                            aria_label: "Select cluster {rep}",
                            oninput: move |evt| {
                                let mut sel = cluster_selected.write();
                                if evt.checked() {
                                    sel.insert(i);
                                } else {
                                    sel.remove(&i);
                                }
                            },
                        }
                        span { style: "flex: 1; min-width: 0; overflow-wrap: anywhere;",
                            strong { "{rep}" }
                            span { " — {count} value(s)" }
                        }
                        button {
                            style: "{APP_BUTTON_STYLE}",
                            onclick: move |_| {
                                let cluster = clusters().get(i).cloned();
                                if let Some(cluster) = cluster {
                                    let col = cluster_col();
                                    let canonical = merge_canonical()
                                        .get(&i)
                                        .cloned()
                                        .unwrap_or_else(|| cluster.representative.clone());
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    match state::merge_cluster_to_canonical(
                                        &mut g, &mut h, col, &cluster, &canonical,
                                    ) {
                                        Ok(n) => {
                                            match state::run_clustering_from_inputs(
                                                &g,
                                                col,
                                                cluster_method(),
                                                &cluster_separator(),
                                                &knn_threshold_text(),
                                                &knn_block_size_text(),
                                            ) {
                                                Ok(updated) => {
                                                    let remaining = updated.len();
                                                    clusters.set(updated);
                                                    merge_canonical.set(BTreeMap::new());
                                                    if n == 0 {
                                                        cluster_status.set(format!(
                                                            "nothing to merge — all cells already hold '{canonical}'"
                                                        ));
                                                    } else {
                                                        cluster_status.set(format!(
                                                            "merged {n} cell(s) into '{canonical}' — {remaining} cluster(s) remaining"
                                                        ));
                                                    }
                                                    cluster_status_is_error.set(false);
                                                }
                                                Err(e) => {
                                                    cluster_status.set(format!("cluster failed: {e}"));
                                                    cluster_status_is_error.set(true);
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            cluster_status.set(format!("merge failed: {e}"));
                                            cluster_status_is_error.set(true);
                                        }
                                    }
                                }
                            },
                            "Merge cluster"
                        }
                    }
                    div { style: "display: flex; flex-wrap: wrap; gap: 2px 8px; padding-left: 4px;",
                        {variant_radios.into_iter()}
                    }
                }
            }
        })
        .collect();
    let cluster_status_style = if cluster_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    // ---- reconciliation judgment panel render state ----
    let judge_row_index = judge_row();
    let judge_col_index = judge_col();
    let judge_col_options = column_options(&column_names, judge_col_index);
    let judge_state = state::judgment_state_text(&grid_snapshot, judge_row_index, judge_col_index);
    let judgment_buttons: Vec<Element> = state::JudgmentAction::ALL
        .into_iter()
        .map(|action| {
            let label = action.label();
            rsx! {
                button {
                    key: "{label}",
                    style: "{APP_BUTTON_STYLE}",
                    onclick: move |_| {
                        let row = judge_row();
                        let col = judge_col();
                        let mut g = grid.write();
                        let mut h = history.write();
                        match state::apply_judgment(&mut g, &mut h, row, col, action) {
                            Ok(()) => {
                                recon_facets.set(None);
                                status.set(format!(
                                    "applied judgment '{label}' to cell ({row}, {col})"
                                ));
                                status_is_error.set(false);
                            }
                            Err(e) => {
                                status.set(format!("judgment failed: {e}"));
                                status_is_error.set(true);
                            }
                        }
                    },
                    "{label}"
                }
            }
        })
        .collect();

    // Bulk judgment buttons (whole-column actions on the judgment
    // panel's column); each handler moves its own copy of the (Copy)
    // action kind.
    let mass_judgment_buttons: Vec<Element> = state::MassJudgmentAction::ALL
        .into_iter()
        .map(|action| {
            let label = action.label();
            rsx! {
                button {
                    key: "{label}",
                    style: "{APP_BUTTON_STYLE}",
                    onclick: move |_| {
                        let col = judge_col();
                        let mut g = grid.write();
                        let mut h = history.write();
                        match state::apply_mass_judgment(&mut g, &mut h, col, action) {
                            Ok(n) => {
                                recon_facets.set(None);
                                status.set(format!(
                                    "applied '{label}' to {n} cell(s) in column {col}"
                                ));
                                status_is_error.set(false);
                            }
                            Err(e) => {
                                status.set(format!("mass judgment failed: {e}"));
                                status_is_error.set(true);
                            }
                        }
                    },
                    "{label}"
                }
            }
        })
        .collect();
    // Column-wide single-judgment buttons ("All: <action>").
    let column_judgment_buttons: Vec<Element> = state::JudgmentAction::ALL
        .into_iter()
        .map(|action| {
            let label = format!("All: {}", action.label());
            let key = label.clone();
            let text = label.clone();
            rsx! {
                button {
                    key: "{key}",
                    style: "{APP_BUTTON_STYLE}",
                    onclick: move |_| {
                        let col = judge_col();
                        let mut g = grid.write();
                        let mut h = history.write();
                        match state::apply_judgment_to_column(&mut g, &mut h, col, action) {
                            Ok(n) => {
                                recon_facets.set(None);
                                status.set(format!(
                                    "applied '{label}' to {n} cell(s) in column {col}"
                                ));
                                status_is_error.set(false);
                            }
                            Err(e) => {
                                status.set(format!("column judgment failed: {e}"));
                                status_is_error.set(true);
                            }
                        }
                    },
                    "{text}"
                }
            }
        })
        .collect();
    let copy_source_options = column_options(&column_names, copy_source_col());

    // ---- recon facets render state (computed on demand) ----
    let recon_facets_status_style = if recon_facets_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    let recon_facets_body: Element = match recon_facets() {
        Some(results) => {
            let summary = state::judgment_facet_summary(&results.judgment);
            let bs = &results.best_score;
            let count = bs.count.to_string();
            let no_candidate = bs.null_count.to_string();
            let non_finite = bs.non_numeric_count.to_string();
            let min = format!("{:.2}", bs.min);
            let max = format!("{:.2}", bs.max);
            let mean = format!("{:.2}", bs.mean);
            rsx! {
                div {
                    p { style: "{HINT_STYLE}", "{summary}" }
                    p { style: "{HINT_STYLE}",
                        "best score — count: {count}, no candidate: {no_candidate}, non-finite: {non_finite}, min: {min}, max: {max}, mean: {mean}"
                    }
                }
            }
        },
        None => rsx! {
            p { style: "{HINT_STYLE}", "(not computed yet — computed on demand, like clustering)" }
        },
    };

    let protection_status_style = if protection_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    let ai_status_style = if ai_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    let ai_message_rows: Vec<Element> = ai_messages()
        .iter()
        .enumerate()
        .map(|(index, message)| {
            let role = message.role.clone();
            let content = message.content.clone();
            rsx! {
                div { key: "{index}", style: "border-top: 1px solid #ddd; padding: 6px 0; white-space: pre-wrap;",
                    strong { "{role}: " }
                    span { "{content}" }
                }
            }
        })
        .collect();
    // ---- recon service connection render state ----
    let recon_status_style = if recon_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    let manifest_summary_text = match recon_manifest() {
        Some(m) => state::connected_manifest_summary(&m),
        None => "(no service connected — fetch a manifest first)".to_string(),
    };
    let fetch_manifest_disabled = recon_busy();
    let reconcile_disabled = recon_busy() || recon_manifest().is_none();
    // Busy-state button labels: loading indicators for the async operations.
    let fetch_manifest_label = if recon_busy() {
        "Fetching…"
    } else {
        "Fetch manifest"
    };
    let reconcile_label = if recon_busy() {
        "Reconciling…"
    } else {
        "Reconcile column"
    };
    let extend_label = if ext_busy() {
        "Extending…"
    } else {
        "Fetch and extend"
    };
    let proof_label = if proof_busy() { "Running…" } else { "Run proof" };
    let save_opfs_label = if io_busy() { "Saving…" } else { "Save checkpoint" };
    let load_opfs_label = if io_busy() { "Loading…" } else { "Load from OPFS" };
    let demo_label = if demo_busy() { "Running demo…" } else { "Run demo" };
    let busy_indicator = if recon_busy()
        || ext_busy()
        || io_busy()
        || demo_busy()
        || proof_busy()
        || projects_busy()
        || progress_active
    {
        "⏳ working…"
    } else {
        ""
    };
    // Demo step log rows for the collapsible list in the demo panel
    // (pre-built outside rsx!, matching the other panel row builders).
    let demo_step_count = demo_steps().len();
    let demo_step_rows: Vec<Element> = demo_steps()
        .iter()
        .map(|s| {
            let name = s.name.to_string();
            let detail = s.detail.clone();
            rsx! {
                li { key: "{name}",
                    strong { "{name}" }
                    " — {detail}"
                }
            }
        })
        .collect();
    let ext_status_style = if ext_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    let ext_fetch_disabled = ext_busy() || !state::supports_data_extension(&recon_manifest());
    // Data extension property rows: id / name / target column inputs
    // plus a remove button per row.
    let ext_property_rows: Vec<Element> = ext_properties()
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let id_value = p.id.clone();
            let name_value = p.name.clone();
            let target_value = p.target_column_name.clone();
            rsx! {
                div { key: "{i}", style: "{BAR_STYLE}",
                    input {
                        r#type: "text",
                        style: "{BUTTON_STYLE} width: 90px;",
                        placeholder: "id (e.g. P569)",
                        value: "{id_value}",
                        oninput: move |evt| {
                            let v = evt.value();
                            let mut props = ext_properties.write();
                            if let Some(p) = props.get_mut(i) {
                                p.id = v;
                            }
                        },
                    }
                    input {
                        r#type: "text",
                        style: "{BUTTON_STYLE} width: 130px;",
                        placeholder: "display name",
                        value: "{name_value}",
                        oninput: move |evt| {
                            let v = evt.value();
                            let mut props = ext_properties.write();
                            if let Some(p) = props.get_mut(i) {
                                p.name = v;
                            }
                        },
                    }
                    input {
                        r#type: "text",
                        style: "{BUTTON_STYLE} width: 130px;",
                        placeholder: "target column name",
                        value: "{target_value}",
                        oninput: move |evt| {
                            let v = evt.value();
                            let mut props = ext_properties.write();
                            if let Some(p) = props.get_mut(i) {
                                p.target_column_name = v;
                            }
                        },
                    }
                    button {
                        style: "{APP_BUTTON_STYLE}",
                        disabled: ext_properties().len() <= 1,
                        onclick: move |_| {
                            let mut props = ext_properties.write();
                            if i < props.len() && props.len() > 1 {
                                props.remove(i);
                            }
                        },
                        "Remove"
                    }
                }
            }
        })
        .collect();
    let candidate_preview =
        state::candidate_preview_text(&grid_snapshot, judge_row_index, judge_col_index);

    // ---- DuckDB proof panel render state ----
    let proof_summary_text = match proof_report() {
        Some(report) => state::proof_summary(&report),
        None => "(no proof run yet — press Run proof)".to_string(),
    };
    let proof_status_style = match proof_report() {
        Some(report) if !report.all_ok() => STATUS_ERR_STYLE,
        _ => STATUS_OK_STYLE,
    };
    let proof_run_disabled = proof_busy();
    let proof_rows: Vec<Element> = match proof_report() {
        Some(report) => state::PROOF_STEPS
            .iter()
            .map(|step| {
                let ok = state::proof_step_ok(&report, *step);
                let label = state::proof_step_label(&report, *step);
                let style = if ok { STATUS_OK_STYLE } else { STATUS_ERR_STYLE };
                // The step's error message (errors are "<step>: <msg>"
                // lines); the label already shows the step name, so the
                // prefix is stripped.
                let prefix = format!("{step}: ");
                let error_el: Element = match report.errors.iter().find(|e| e.starts_with(&prefix)) {
                    Some(e) => {
                        let msg = e[prefix.len()..].to_string();
                        rsx! { span { style: "{HINT_STYLE}", " — {msg}" } }
                    }
                    None => rsx! { span {} },
                };
                rsx! {
                    div { key: "{step}",
                        span { style: "{style}", "{label}" }
                        {error_el}
                    }
                }
            })
            .collect(),
        None => Vec::new(),
    };

    // Project panel rows: each saved project (JSON or DuckDB) with
    // load/delete buttons, or an inline rename input while renaming
    // (rename is JSON-only for now — DuckDB files are binary and the
    // web-layer copy helpers are text-only).
    let project_rows: Vec<Element> = projects()
        .iter()
        .map(|p| {
            let name = p.name.clone();
            let format = p.format;
            let info_line = state::format_listing_entry(p);
            // Per-row load button state from the persistence truth
            // table (the row's own format drives the DuckDB checks).
            let row_load_input = crate::duckdb::PersistenceButtonInput {
                project_loaded: !grid_snapshot.is_empty(),
                format,
                duckdb_available: duckdb_available(),
                opfs_available: refiners_web::opfs_available(),
                busy: projects_busy(),
            };
            let row_load_state = crate::duckdb::load_button_state(&row_load_input);
            let row_load_tooltip = row_load_state.disabled_reason.unwrap_or("");
            let is_renaming = rename_target().as_deref() == Some(name.as_str());
            if is_renaming {
                let old_name = name.clone();
                rsx! {
                    div { key: "{name}", style: "{BAR_STYLE}",
                        input {
                            style: "flex: 1; min-width: 0; font-size: 0.85rem;",
                            value: "{rename_text}",
                            oninput: move |evt| rename_text.set(evt.value()),
                        }
                        button {
                            style: "{APP_BUTTON_STYLE}",
                            disabled: projects_busy(),
                            onclick: move |_| {
                                let old_name = old_name.clone();
                                async move {
                                let new_name = rename_text();
                                projects_busy.set(true);
                                match refiners_web::projects::rename_project(&old_name, &new_name).await {
                                    Ok(()) => {
                                        rename_target.set(None);
                                        projects_status.set(format!(
                                            "renamed '{old_name}' to '{new_name}'"
                                        ));
                                        projects_status_is_error.set(false);
                                        refresh_projects(
                                            projects,
                                            projects_status,
                                            projects_status_is_error,
                                        )
                                        .await;
                                    }
                                    Err(e) => {
                                        projects_status.set(format!("rename failed: {e}"));
                                        projects_status_is_error.set(true);
                                    }
                                }
                                projects_busy.set(false);
                                }
                            },
                            "Save"
                        }
                        button {
                            style: "{APP_BUTTON_STYLE}",
                            onclick: move |_| rename_target.set(None),
                            "Cancel"
                        }
                    }
                }
            } else {
                let load_name = name.clone();
                let delete_name = name.clone();
                let duplicate_name = name.clone();
                let span_name = name.clone();
                // Accessible name for the rename control: the visible
                // text is the project name, the aria-label adds the
                // action (constant host-tested in state.rs).
                let rename_label = format!("{} {name}", state::ARIA_RENAME_PROJECT_ACTION);
                rsx! {
                    div { key: "{name}", style: "margin: 4px 0;",
                        div { style: "{BAR_STYLE}",
                            // A link-style <button> rather than a
                            // clickable <span>: buttons are natively
                            // keyboard-focusable and activate on
                            // Enter/Space, so renaming works without a
                            // mouse. Rename is JSON-only for now:
                            // DuckDB files are binary and the web
                            // layer's copy helpers are text-only.
                            if format == crate::duckdb::StorageFormat::Json {
                                button {
                                    style: "background: none; border: none; padding: 0; margin: 0; cursor: pointer; text-decoration: underline dotted; font: inherit; font-size: 0.9rem; color: inherit;",
                                    title: "Click to rename",
                                    aria_label: "{rename_label}",
                                    onclick: move |_| {
                                        rename_target.set(Some(span_name.clone()));
                                        rename_text.set(span_name.clone());
                                    },
                                    "{name}"
                                }
                            } else {
                                span {
                                    style: "font-size: 0.9rem;",
                                    title: "Rename is not yet supported for DuckDB projects",
                                    "{name}"
                                }
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: !row_load_state.enabled,
                                title: "{row_load_tooltip}",
                                onclick: move |_| {
                                    let load_name = load_name.clone();
                                    async move {
                                    // Confirm before replacing unsaved changes.
                                    let current_json = refiners_web::grid_json(&grid.read());
                                    if current_json != last_persisted_json() {
                                        let confirmed = web_sys::window()
                                            .and_then(|w| {
                                                w.confirm_with_message(
                                                    "Load this project? Unsaved changes to the current grid will be lost.",
                                                )
                                                .ok()
                                            })
                                            .unwrap_or(false);
                                        if !confirmed {
                                            return;
                                        }
                                    }
                                    projects_busy.set(true);
                                    // Load grid + history blob in the
                                    // row's storage format, normalized to
                                    // one shape so both paths share the
                                    // apply tail below.
                                    let loaded: Result<
                                        Option<(Grid, Option<String>, String)>,
                                        String,
                                    > = match format {
                                        crate::duckdb::StorageFormat::Json => {
                                            match refiners_web::projects::load_project(&load_name).await {
                                                Ok(Some(loaded)) => {
                                                    match refiners_web::parse_grid(&loaded.grid_json) {
                                                        Ok(g) => Ok(Some((
                                                            g,
                                                            loaded.history_json,
                                                            loaded.grid_json,
                                                        ))),
                                                        Err(e) => Err(format!(
                                                            "project '{load_name}' is not a valid grid: {e}"
                                                        )),
                                                    }
                                                }
                                                Ok(None) => Ok(None),
                                                Err(e) => Err(format!("load failed: {e}")),
                                            }
                                        }
                                        crate::duckdb::StorageFormat::DuckDb => {
                                            match crate::duckdb::load_project_db(&load_name).await {
                                                Ok(loaded) => {
                                                    // The DuckDB file is the
                                                    // persisted baseline, so the
                                                    // freshly loaded session is
                                                    // not immediately dirty.
                                                    let baseline =
                                                        refiners_web::grid_json(&loaded.grid);
                                                    Ok(Some((
                                                        loaded.grid,
                                                        loaded.history_json,
                                                        baseline,
                                                    )))
                                                }
                                                Err(e) => Err(format!("load failed: {e}")),
                                            }
                                        }
                                    };
                                    match loaded {
                                        Ok(Some((g, history_json, persisted_json))) => {
                                            let rows = g.len();
                                            // Restore the sidecar history when
                                            // present; an invalid sidecar never
                                            // blocks the grid load.
                                            let (history_value, history_note) =
                                                match history_json {
                                                    Some(saved) => {
                                                        match refiners_web::history_json::load_history(&saved, &g) {
                                                            Ok(h) => {
                                                                let ops = h.len();
                                                                (
                                                                    h,
                                                                    format!(
                                                                        " + history ({ops} op(s))"
                                                                    ),
                                                                )
                                                            }
                                                            Err(e) => (
                                                                History::new(),
                                                                format!(
                                                                    " (saved history invalid: {e}; history reset)"
                                                                ),
                                                            ),
                                                        }
                                                    }
                                                    None => (
                                                        History::new(),
                                                        " (no saved history)".to_string(),
                                                    ),
                                                };
                                            apply_loaded_grid(
                                                &load_targets,
                                                g,
                                                history_value,
                                                persisted_json,
                                            );
                                            // apply_loaded_grid resets the
                                            // label overlays; restore the
                                            // project's own afterwards.
                                            let labels_note =
                                                load_facet_labels_for_project(
                                                    &load_name,
                                                    facet_value_labels,
                                                )
                                                .await;
                                            projects_status.set(format!(
                                                "loaded project '{load_name}' ({rows} rows){history_note}{labels_note}"
                                            ));
                                            projects_status_is_error.set(false);
                                        }
                                        Ok(None) => {
                                            projects_status.set(format!(
                                                "project '{load_name}' no longer exists"
                                            ));
                                            projects_status_is_error.set(true);
                                        }
                                        Err(e) => {
                                            projects_status.set(e);
                                            projects_status_is_error.set(true);
                                        }
                                    }
                                    projects_busy.set(false);
                                    }
                                },
                                "Load"
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: projects_busy(),
                                onclick: move |_| {
                                    let delete_name = delete_name.clone();
                                    async move {
                                    let confirmed = web_sys::window()
                                        .and_then(|w| {
                                            w.confirm_with_message(&format!(
                                                "Delete project '{delete_name}'? This cannot be undone."
                                            ))
                                            .ok()
                                        })
                                        .unwrap_or(false);
                                    if !confirmed {
                                        return;
                                    }
                                    projects_busy.set(true);
                                    let delete_result = match format {
                                        crate::duckdb::StorageFormat::Json => {
                                            refiners_web::projects::delete_project(&delete_name).await
                                        }
                                        crate::duckdb::StorageFormat::DuckDb => {
                                            refiners_web::projects::delete_duckdb_project(
                                                &delete_name,
                                            )
                                            .await
                                        }
                                    };
                                    match delete_result {
                                        Ok(()) => {
                                            projects_status.set(format!(
                                                "deleted project '{delete_name}'"
                                            ));
                                            projects_status_is_error.set(false);
                                            refresh_projects(
                                                projects,
                                                projects_status,
                                                projects_status_is_error,
                                            )
                                            .await;
                                        }
                                        Err(e) => {
                                            projects_status.set(format!("delete failed: {e}"));
                                            projects_status_is_error.set(true);
                                        }
                                    }
                                    projects_busy.set(false);
                                    }
                                },
                                "Delete"
                            }
                            // #7633: duplicate a JSON project under a
                            // new name (beyond-parity extension;
                            // DuckDB rows are binary and unsupported).
                            if format == crate::duckdb::StorageFormat::Json {
                                button {
                                    style: "{APP_BUTTON_STYLE}",
                                    disabled: projects_busy(),
                                    onclick: move |_| {
                                        // Clone in the FnMut body before the
                                        // async block: `async move` would
                                        // otherwise move duplicate_name out of
                                        // the captured variable (E0507).
                                        let duplicate_name = duplicate_name.clone();
                                        async move {
                                        let suggested = format!("{duplicate_name}-copy");
                                        let new_name = web_sys::window()
                                            .and_then(|w| {
                                                w.prompt_with_message_and_default(
                                                    "Duplicate project — new name:",
                                                    &suggested,
                                                )
                                                .ok()
                                                .flatten()
                                            })
                                            .unwrap_or_default();
                                        if new_name.trim().is_empty() {
                                            return;
                                        }
                                        projects_busy.set(true);
                                        match refiners_web::projects::duplicate_project(
                                            &duplicate_name,
                                            &new_name,
                                        )
                                        .await
                                        {
                                            Ok(()) => {
                                                projects_status.set(format!(
                                                    "duplicated '{duplicate_name}' as '{new_name}'"
                                                ));
                                                projects_status_is_error.set(false);
                                                refresh_projects(
                                                    projects,
                                                    projects_status,
                                                    projects_status_is_error,
                                                )
                                                .await;
                                            }
                                            Err(e) => {
                                                projects_status
                                                    .set(format!("duplicate failed: {e}"));
                                                projects_status_is_error.set(true);
                                            }
                                        }
                                        projects_busy.set(false);
                                        }
                                    },
                                    "Duplicate"
                                }
                            }
                        }
                        p { style: "{HINT_STYLE}", "{info_line}" }
                    }
                }
            }
        })
        .collect();

    // Persistence save button state (truth table from crate::duckdb;
    // the disabled reason surfaces as a tooltip).
    let save_input = crate::duckdb::PersistenceButtonInput {
        project_loaded: !grid_snapshot.is_empty(),
        format: storage_format(),
        duckdb_available: duckdb_available(),
        opfs_available: refiners_web::opfs_available(),
        busy: projects_busy(),
    };
    let save_state = crate::duckdb::save_button_state(&save_input);
    let save_tooltip = save_state.disabled_reason.unwrap_or("");
    // #705: sampling button tooltip (pre-computed; rsx attribute
    // expressions stay simple).
    let sample_title = if duckdb_available() {
        "Sample the current grid via the DuckDB engine (#705)"
    } else {
        "Enable DuckDB in the Projects panel first"
    };
    // Engine-path JSON import: the routing hint under the format
    // selector (pre-computed; rsx text stays simple).
    let import_config_snapshot = current_import_config();
    let import_preview_used_snapshot = import_preview_used();
    let import_route_hint = state::import_config_route_hint(
        &import_config_snapshot,
        state::import_size_bytes(&import_file_bytes(), &import_buffer()),
        duckdb_available(),
        import_preview_used_snapshot,
    );
    let import_preview_snapshot = import_preview();
    let import_preview_visible = import_preview_snapshot.is_some();
    let (
        import_preview_summary,
        import_preview_error,
        import_preview_column_elements,
        import_preview_row_elements,
    ) = match import_preview_snapshot {
        Some(Ok(preview)) => {
            let summary = format!(
                "preview (non-mutating) — {} of {} row(s){}{}",
                preview.rows.len(),
                preview.total_rows,
                if preview.truncated {
                    " (truncated)"
                } else {
                    ""
                },
                preview.encoding_note,
            );
            let columns = preview
                .columns
                .iter()
                .map(|column| {
                    rsx! { th { style: "{PROFILE_HEAD_STYLE}", "{column}" } }
                })
                .collect::<Vec<Element>>();
            let rows = preview
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let cells = row
                        .iter()
                        .map(|value| {
                            rsx! { td { style: "{PROFILE_CELL_STYLE}", "{value}" } }
                        })
                        .collect::<Vec<Element>>();
                    rsx! {
                        tr { key: "{index}",
                            td { style: "{PROFILE_CELL_STYLE}", "{index}" }
                            {cells.into_iter()}
                        }
                    }
                })
                .collect::<Vec<Element>>();
            (summary, String::new(), columns, rows)
        }
        Some(Err(error)) => (
            String::new(),
            format!("preview failed: {error}"),
            Vec::new(),
            Vec::new(),
        ),
        None => (String::new(), String::new(), Vec::new(), Vec::new()),
    };
    // MARC encoding radios (shown when the format is MARC).
    let marc_encoding_options: Vec<Element> = [
        refiners_core::MarcEncoding::Auto,
        refiners_core::MarcEncoding::Marc8,
        refiners_core::MarcEncoding::Utf8,
    ]
    .into_iter()
    .map(|encoding| {
        let sel = encoding == marc_encoding();
        let label = state::marc_encoding_label(encoding);
        rsx! {
            label {
                input {
                    r#type: "radio",
                    name: "marc-encoding",
                    checked: sel,
                    oninput: move |_| {
                        marc_encoding.set(encoding);
                        invalidate_import_preview();
                    },
                }
                " {label}"
            }
        }
    })
    .collect();
    let protection_col_options = column_options(
        &column_names,
        state::clamp_column_index(protection_col(), col_count),
    );
    let protection_action_options: Vec<Element> = state::ProtectionActionKind::ALL
        .iter()
        .map(|action| {
            let selected = *action == protection_action();
            let label = action.label();
            rsx! {
                option { key: "{label}", value: "{label}", selected: selected, "{label}" }
            }
        })
        .collect();
    let (protection_first_label, protection_second_label) = match protection_action() {
        state::ProtectionActionKind::Mask => ("Keep start:", "Keep end:"),
        state::ProtectionActionKind::RandomString => ("Length:", ""),
        state::ProtectionActionKind::RandomNumber => ("Minimum:", "Maximum:"),
        _ => ("", ""),
    };
    // Fetch-URL panel builders (#2257): base-column options, on-error
    // radios, and the status line style.
    let fetch_base_col_options = column_options(
        &column_names,
        state::clamp_column_index(fetch_base_col(), col_count),
    );
    let fetch_on_error_options: Vec<Element> = [
        refiners_core::FetchOnError::SetToBlank,
        refiners_core::FetchOnError::StoreError,
    ]
    .into_iter()
    .map(|on_error| {
        let sel = on_error == fetch_on_error();
        let label = state::fetch_on_error_label(on_error);
        rsx! {
            label {
                input {
                    r#type: "radio",
                    name: "fetch-on-error",
                    checked: sel,
                    oninput: move |_| fetch_on_error.set(on_error),
                }
                " {label}"
            }
        }
    })
    .collect();
    let fetch_status_style = if fetch_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    // Search panel builders (#213): the hit list (capped render), the
    // truncation note, and the status line style. The snapshot local
    // keeps the rsx borrows valid (same pattern as the template
    // picker's names).
    let search_hits_snapshot = search_hits();
    let search_hit_rows: Vec<Element> = search_hits_snapshot
        .iter()
        .take(state::SEARCH_RENDER_CAP)
        .map(|hit| {
            let row = hit.row;
            let col = hit.col;
            let label = state::search_hit_label(hit, &column_names);
            rsx! {
                div {
                    key: "{row}-{col}",
                    style: "font-size: 0.85rem; padding: 2px 0; border-top: 1px solid #eee; cursor: pointer;",
                    title: "click to focus this cell in the grid",
                    onclick: move |_| focus_cell.set(Some((row, col))),
                    "{label}"
                }
            }
        })
        .collect();
    let search_truncated_note = if search_hits_snapshot.len() > state::SEARCH_RENDER_CAP {
        format!(
            "showing the first {} of {} hits",
            state::SEARCH_RENDER_CAP,
            search_hits_snapshot.len()
        )
    } else {
        String::new()
    };
    let search_status_style = if search_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    // SQL panel builders: the result table (capped render)
    // and its truncation note. The snapshot local keeps the rsx
    // borrows valid (same pattern as the search hit list). Null cells
    // reuse the grid view's null styling values.
    let sql_result_snapshot = sql_result();
    let (sql_head_cells, sql_body_rows, sql_result_note): (Vec<Element>, Vec<Element>, String) =
        match &sql_result_snapshot {
            Some(table) => {
                let head = table
                    .columns
                    .iter()
                    .map(|col| {
                        rsx! {
                            th {
                                style: "border: 1px solid #999; padding: 2px 8px; background: #eee; text-align: left;",
                                "{col}"
                            }
                        }
                    })
                    .collect();
                let body = table
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(i, row)| {
                        let cells: Vec<Element> = row
                            .iter()
                            .map(|cell| match cell {
                                Some(text) => rsx! {
                                    td {
                                        style: "border: 1px solid var(--recon-border, #ccc); padding: 2px 8px; text-align: left;",
                                        "{text}"
                                    }
                                },
                                None => rsx! {
                                    td {
                                        style: "border: 1px solid var(--recon-border, #ccc); padding: 2px 8px; background: var(--cell-null-bg, #fff8dc); color: var(--cell-null-fg, #666); font-style: italic;",
                                        "null"
                                    }
                                },
                            })
                            .collect();
                        rsx! {
                            tr { key: "{i}", {cells.into_iter()} }
                        }
                    })
                    .collect();
                let mut notes: Vec<String> = Vec::new();
                if table.total_rows > table.rows.len() {
                    notes.push(format!(
                        "showing the first {} of {} rows",
                        table.rows.len(),
                        table.total_rows
                    ));
                }
                if table.truncated_columns {
                    notes.push(format!(
                        "showing the first {} columns (widen the cap for more)",
                        state::SQL_RESULT_COL_CAP
                    ));
                }
                (head, body, notes.join(" · "))
            }
            None => (Vec::new(), Vec::new(), String::new()),
        };
    let sql_status_style = if sql_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    // Pre-computed so the rsx `if` moves the built cells without a
    // borrow-then-move on the same local.
    let has_sql_result = !sql_head_cells.is_empty();
    let presentation_options: Vec<Element> = state::PresentationMode::ALL
        .iter()
        .map(|mode| {
            let sel = presentation_snapshot == *mode;
            let value = mode.as_str();
            let label = mode.label();
            rsx! {
                option { key: "{value}", value: "{value}", selected: sel, "{label}" }
            }
        })
        .collect();
    // Persona framework: the selector options and the SQL
    // panel's resolved visibility — the proof path, the only gated
    // panel this batch. Fail-open: an unresolvable module id keeps the
    // panel visible rather than hiding it.
    let persona_options: Vec<Element> = state::PERSONA_CHOICES
        .iter()
        .map(|name| {
            let sel = persona_state().active == *name;
            rsx! {
                option { key: "{name}", value: "{name}", selected: sel, "{name}" }
            }
        })
        .collect();
    let sql_panel_visible = state::module_by_id(state::SQL_PANEL_MODULE_ID)
        .map(|m| state::module_visible(m, &persona_state()))
        .unwrap_or(true);
    // Module toggle UI: one checkbox per module
    // showing resolved visibility; toggles are global overrides (the
    // tooltip says where each value comes from). Snapshot locals keep
    // the rsx captures owned/'static.
    let persona_snapshot = persona_state();
    let toggle_rows = state::module_toggle_rows(&persona_snapshot);
    let module_toggle_rows: Vec<Element> = toggle_rows
        .iter()
        .map(|row| {
            let id = row.id;
            let name = row.name;
            let checked = row.checked;
            let is_override = row.is_override;
            let has_requirement = !row.required_by.is_empty();
            let source = state::toggle_source_text(row, &persona_snapshot.active);
            rsx! {
                label {
                    style: "display: flex; align-items: center; gap: 8px; font-size: 0.85rem; padding: 4px 6px; min-height: 26px; white-space: nowrap; color: var(--text); cursor: pointer;",
                    title: "{source}",
                    input {
                        r#type: "checkbox",
                        aria_label: "{name}",
                        disabled: has_requirement,
                        checked: checked,
                        oninput: move |evt| {
                            let enabled = evt.checked();
                            let mut current = persona_state();
                            if let Err(e) = state::set_module_toggle(&mut current, id, enabled) {
                                status.set(format!("toggle failed: {e}"));
                                status_is_error.set(true);
                                return;
                            }
                            let entries = state::persona_state_to_settings(&current);
                            persona_state.set(current);
                            // Queue in event order through the single writer.
                            let entries: BTreeMap<String, String> = entries.into_iter().collect();
                            if let Err(e) = queue_settings_update(settings_sender, entries, None) {
                                status.set(format!("settings save failed: {e}"));
                                status_is_error.set(true);
                            }
                        },
                    }
                    span { "{name}" }
                    if is_override {
                        span { style: "color: #666; font-size: 0.75rem;", "(override)" }
                    }
                    if has_requirement {
                        span { style: "color: #666; font-size: 0.75rem;", "(required)" }
                    }
                }
            }
        })
        .collect();

    // Panel gating: resolved visibility
    // for every remaining module, fail-open like the SQL proof path.
    // Computed from the same render-time persona snapshot as the toggle
    // UI so the whole render agrees on one state. The grid view panel
    // itself is not a module and stays ungated.
    let panel_visible = |id: &str| {
        state::module_by_id(id)
            .map(|m| state::module_visible(m, &persona_snapshot))
            .unwrap_or(true)
    };
    let import_visible = panel_visible("import");
    let facets_visible = panel_visible("facets");
    // Column profiling has its own module gate, separate from the
    // facets gate (which excludes Librarian and
    // Data Engineer. Fail-open like every other gate.
    let profiling_visible = panel_visible("profiling");
    let transform_visible = panel_visible("transform");
    let column_operations_visible = panel_visible("column-operations");
    let protection_visible = panel_visible("data-protection");
    let ai_visible = panel_visible("ai-chat");
    let clustering_visible = panel_visible("clustering");
    let search_visible = panel_visible("search");
    let recon_visible = panel_visible("recon");
    let data_extension_visible = panel_visible("data-extension");
    let fetch_urls_visible = panel_visible("fetch-urls");
    let sampling_visible = panel_visible("sampling");
    let export_visible = panel_visible("export");
    let projects_visible = panel_visible("projects");
    let show_code_module_visible = panel_visible("show-code");
    let duckdb_proof_visible = panel_visible("duckdb-proof");
    let demo_visible = panel_visible("demo");
    let history_io_status_style = if history_io_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };

    let theme_attr = theme_mode().attr();
    rsx! {
        div {
            class: "refiners-root",
            "data-theme": "{theme_attr}",
            style: "font-family: system-ui, sans-serif;",
            // Theme variables, global keyboard focus indicator, and responsive rules.
            style { "{state::THEME_STYLE}" }
            style { "{FOCUS_STYLE}" }
            style { "{RESPONSIVE_STYLE}" }
            a { class: "refiners-skip", href: "#main-workspace", "Skip to data grid" }
            // ---- header ----
            header { class: "refiners-header", style: "{HEADER_STYLE}",
                strong { style: "font-size: 1.05rem; letter-spacing: 0.01em;", "REFINErs" }
                span { style: "opacity:0.9; font-size: 0.85rem; padding-left: 4px; border-left: 1px solid rgba(255,255,255,0.28);", "{project_title_label}" }
                span { style: "opacity:0.75; font-size: 0.8rem;", "· {total_row_count} rows" }
                span { style: "flex:1;" }
                select {
                    aria_label: "Color theme",
                    title: "Color theme (System, Light, or Dark; saved in browser)",
                    style: "{BUTTON_STYLE}",
                    onchange: move |evt| {
                        let mode = state::ThemeMode::parse(&evt.value());
                        theme_mode.set(mode);
                        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
                            let _ = storage.set_item("refiners.theme", mode.attr());
                        }
                        status.set(format!("Theme: {}", mode.display_label()));
                        status_is_error.set(false);
                    },
                    for mode in state::ThemeMode::ALL {
                        option {
                            key: "{mode.attr()}",
                            value: "{mode.attr()}",
                            selected: theme_mode() == mode,
                            "{mode.display_label()}"
                        }
                    }
                }
                if export_visible {
                    details { style: "position: relative;",
                        summary { "Export ▾" }
                        div { class: "refiners-menu-panel", style: "width: 240px;",
                            for kind in [
                                state::ExporterKind::Csv,
                                state::ExporterKind::Tsv,
                                state::ExporterKind::Html,
                                state::ExporterKind::Xlsx,
                                state::ExporterKind::Ods,
                                state::ExporterKind::Sql,
                                state::ExporterKind::Json,
                                state::ExporterKind::ProjectArchive,
                            ] {
                                button {
                                    key: "{kind.label()}",
                                    style: "{APP_BUTTON_STYLE} text-align: left;",
                                    onclick: move |_| {
                                        let g = grid.read().clone();
                                        let h = history.read().clone();
                                        let opts = state::ExportOptions::default();
                                        match state::run_export(kind, &g, &h, &opts) {
                                            Ok(bytes) => {
                                                let filename = state::export_filename(kind, &opts);
                                                let mime = state::export_mime_type(kind);
                                                match crate::export_view::download_bytes_file(&filename, &bytes, mime) {
                                                    Ok(()) => {
                                                        status.set(format!("exported {filename} ({} bytes)", bytes.len()));
                                                        status_is_error.set(false);
                                                    }
                                                    Err(e) => {
                                                        status.set(format!("export download failed: {e}"));
                                                        status_is_error.set(true);
                                                    }
                                                }
                                            }
                                            Err(e) => {
                                                status.set(format!("export failed: {e}"));
                                                status_is_error.set(true);
                                            }
                                        }
                                    },
                                    "{kind.label()}"
                                }
                            }
                            button {
                                style: "{APP_BUTTON_STYLE} text-align: left; border-top: 1px solid var(--border); margin-top: 2px;",
                                onclick: move |_| main_tab.set(state::MainTab::Export),
                                "Preview / more formats…"
                            }
                        }
                    }
                }
                button {
                    style: "{APP_BUTTON_STYLE}",
                    disabled: undo_disabled,
                    onclick: move |_| {
                        let msg = state::undo(&mut grid.write(), &mut history.write());
                        let is_err = msg.starts_with("nothing");
                        if !is_err {
                            clamp_after_history_change(
                                &grid.read(),
                                load_targets,
                            );
                        }
                        status.set(msg);
                        status_is_error.set(is_err);
                    },
                    "Undo"
                }
                button {
                    style: "{APP_BUTTON_STYLE}",
                    disabled: redo_disabled,
                    onclick: move |_| {
                        let msg = state::redo(&mut grid.write(), &mut history.write());
                        let is_err = msg.starts_with("nothing");
                        if !is_err {
                            clamp_after_history_change(
                                &grid.read(),
                                load_targets,
                            );
                        }
                        status.set(msg);
                        status_is_error.set(is_err);
                    },
                    "Redo"
                }
                details { style: "position: relative;",
                    summary { "Workspace ▾" }
                    div { class: "refiners-menu-panel",
                button {
                    style: "{APP_BUTTON_STYLE}",
                    disabled: !history.read().can_undo() && !history.read().can_redo(),
                    title: "Irreversibly discard undo/redo entries without changing the grid; use before sharing protected data",
                    onclick: move |_| {
                        let confirmed = web_sys::window()
                            .and_then(|window| {
                                window
                                    .confirm_with_message(
                                        "Permanently clear all undo/redo history? The current grid will not change. Old cell values stored in history will be discarded; this cannot be undone.",
                                    )
                                    .ok()
                            })
                            .unwrap_or(false);
                        if confirmed {
                            history.write().clear();
                            history_io_open.set(false);
                            history_io_text.set(String::new());
                            history_io_status.set(String::new());
                            history_io_status_is_error.set(false);
                            last_expression.set(None);
                            history_apply_banner.set(None);
                            status.set("history cleared; the current grid is unchanged".to_string());
                            status_is_error.set(false);
                        }
                    },
                    "Clear history"
                }
                button {
                    style: "{APP_BUTTON_STYLE}",
                    title: "Extract the current undo/redo history as archive-shaped JSON",
                    onclick: move |_| {
                        let (json, past, future) = {
                            let h = history.read();
                            (
                                state::extract_history_json(&h),
                                h.past().len(),
                                h.future().len(),
                            )
                        };
                        history_io_text.set(json);
                        history_io_open.set(true);
                        history_io_status.set(format!(
                            "extracted {past} undo and {future} redo operation(s)"
                        ));
                        history_io_status_is_error.set(false);
                    },
                    "Extract"
                }
                button {
                    style: "{APP_BUTTON_STYLE}",
                    title: "Paste extracted history JSON and apply its undo operations to this grid",
                    onclick: move |_| {
                        history_io_open.set(true);
                        history_io_status.set(if history_io_text().is_empty() {
                            "paste extracted history JSON below".to_string()
                        } else {
                            "review the JSON below, then choose Apply operations".to_string()
                        });
                        history_io_status_is_error.set(false);
                    },
                    "Apply"
                }
                button {
                    style: "{APP_BUTTON_STYLE}",
                    title: "Show the operation JSON and GREL expression behind the most recent actions",
                    onclick: move |_| show_code.set(!show_code()),
                    "{code_toggle_label}"
                }
                button {
                    style: "{APP_BUTTON_STYLE}",
                    onclick: move |_| {
                        state::toggle_mode(&mut grid.write());
                        view_state.write().page = 0;
                        transform_preview.set(String::new());
                        transform_preview_rows.set(Vec::new());
                        transform_preview_status.set(String::new());
                        let new_mode = grid.read().mode();
                        status.set(format!("mode switched to {new_mode:?}"));
                        status_is_error.set(false);
                        // #292: persist the view state.
                        let facet_column = facet_col();
                        persist_view_settings(settings_sender, facet_column, new_mode);
                    },
                    "{mode_label}"
                }
                label { "Presentation:" }
                select {
                    aria_label: "Presentation layout",
                    style: "{BUTTON_STYLE}",
                    title: "Independent presentation choice; module visibility and operation history are unchanged",
                    onchange: move |evt| {
                        let value = evt.value();
                        let mode = match value.as_str() {
                            "openrefine" => state::PresentationMode::OpenRefine,
                            _ => state::PresentationMode::Modular,
                        };
                        presentation_mode.set(mode);
                        persist_presentation_mode(settings_sender, mode);
                    },
                    {presentation_options.into_iter()}
                }
                label { "Persona:" }
                select {
                    aria_label: "Persona preset",
                    style: "{BUTTON_STYLE}",
                    title: "Persona preset: curates which modules are visible; Custom shows all default-enabled modules and lets you toggle individually",
                    onchange: move |evt| {
                        let name = evt.value();
                        let mut current = persona_state();
                        if let Err(e) = state::set_active_persona(&mut current, &name) {
                            status.set(format!("persona failed: {e}"));
                            status_is_error.set(true);
                            return;
                        }
                        let entries = state::persona_state_to_settings(&current);
                        persona_state.set(current);
                        // Queue in event order through the single writer.
                        let entries: BTreeMap<String, String> = entries.into_iter().collect();
                        if let Err(e) = queue_settings_update(settings_sender, entries, None) {
                            status.set(format!("settings save failed: {e}"));
                            status_is_error.set(true);
                        }
                    },
                    {persona_options.into_iter()}
                }
                // Module toggles: collapsible dropdown of per-module checkboxes
                // next to the persona selector. All 19 panels read their resolved
                // visibility from `panel_visible`.
                details { class: "refiners-modules", style: "position: relative;",
                    summary { style: "{BUTTON_STYLE} cursor: pointer;", "Modules ▾" }
                    div { style: "position: absolute; top: 100%; left: 0; z-index: 20; background: var(--surface); color: var(--text); border: 1px solid var(--border); border-radius: 4px; padding: 6px; max-height: 320px; overflow-y: auto; min-width: 240px; box-shadow: 0 2px 8px rgba(0,0,0,0.15);",
                        {module_toggle_rows.into_iter()}
                    }
                }
                button {
                    style: "{APP_BUTTON_STYLE}",
                    disabled: io_busy(),
                    onclick: move |_| async move {
                        save_session_opfs(
                            load_targets,
                            "project",
                            opfs_status,
                            quota_info,
                            io_busy,
                        )
                        .await;
                    },
                    "{save_opfs_label}"
                }
                button {
                    style: "{APP_BUTTON_STYLE}",
                    disabled: io_busy(),
                    onclick: move |_| async move {
                        io_busy.set(true);
                        match refiners_web::load_project_opfs().await {
                            Ok(json) => {
                                // Parse once; the round-trip check re-serializes
                                // the parsed grid instead of parsing the file a
                                // second time.
                                match refiners_web::parse_grid(&json) {
                                    Ok(g) => {
                                        let rows = g.len();
                                        let check = if refiners_web::grid_json(&g) == json {
                                            1
                                        } else {
                                            0
                                        };
                                        // Restore the saved history when the
                                        // save carries one. Older saves without
                                        // history.json load grid-only, and an
                                        // invalid history file never blocks the
                                        // grid load (the history resets with a
                                        // clear status message instead).
                                        let (history_value, history_note) = match refiners_web::load_history_opfs().await {
                                            Ok(Some(saved)) => {
                                                match refiners_web::history_json::load_history(&saved, &g) {
                                                    Ok(h) => {
                                                        let ops = h.len();
                                                        (h, format!(" + history ({ops} op(s))"))
                                                    }
                                                    Err(e) => (
                                                        History::new(),
                                                        format!(
                                                            " (saved history invalid: {e}; history reset)"
                                                        ),
                                                    ),
                                                }
                                            }
                                            Ok(None) => {
                                                (History::new(), " (no saved history)".to_string())
                                            }
                                            Err(e) => (
                                                History::new(),
                                                format!(
                                                    " (history read failed: {}; history reset)",
                                                    js_error_text(&e)
                                                ),
                                            ),
                                        };
                                        apply_loaded_grid(&load_targets, g, history_value, json);
                                        // apply_loaded_grid resets the
                                        // label overlays; restore the
                                        // loaded ones afterwards (the
                                        // header flow loads the default
                                        // current-session pair).
                                        let labels_note =
                                            load_facet_labels_for_project("project", facet_value_labels)
                                                .await;
                                        opfs_status.set(format!(
                                            "loaded {rows} rows from OPFS{history_note}{labels_note} (round-trip check: {check})"
                                        ));
                                    }
                                    Err(e) => {
                                        opfs_status.set(format!("loaded file is not a valid grid: {e}"));
                                    }
                                }
                            }
                            Err(e) => opfs_status.set(format!("load failed: {}", js_error_text(&e))),
                        }
                        // Refresh the quota display after the load.
                        if let Ok(info) = refiners_web::quota::check_quota().await {
                            quota_info.set(Some(info));
                        }
                        io_busy.set(false);
                    },
                    "{load_opfs_label}"
                }
                button {
                    style: "{APP_BUTTON_STYLE}",
                    disabled: io_busy(),
                    onclick: move |_| async move {
                        io_busy.set(true);
                        let (json, name) = {
                            let snapshot = grid.read();
                            (
                                refiners_web::grid_json(&snapshot),
                                refiners_web::fs_access::sanitize_filename("refiners-project.json"),
                            )
                        };
                        if refiners_web::fs_access::fs_access_available() {
                            match refiners_web::fs_access::save_project_to_file(&json, &name).await {
                                Ok(true) => {
                                    opfs_status.set(format!("saved project to file '{name}'"));
                                    last_persisted_json.set(json);
                                }
                                Ok(false) => opfs_status.set("save dialog cancelled".to_string()),
                                Err(e) => opfs_status.set(format!("file save failed: {e}")),
                            }
                        } else {
                            // Fallback for browsers without the File System
                            // Access API (Firefox, Safari): Blob download.
                            match crate::export_view::download_text_file(&name, &json, "application/json") {
                                Ok(()) => {
                                    opfs_status.set(format!(
                                        "downloaded project as '{name}' (File System Access unavailable — Blob download fallback)"
                                    ));
                                    last_persisted_json.set(json);
                                }
                                Err(e) => opfs_status.set(format!("download failed: {e}")),
                            }
                        }
                        io_busy.set(false);
                    },
                    "Save to file"
                }
                button {
                    style: "{APP_BUTTON_STYLE}",
                    disabled: io_busy(),
                    onclick: move |_| async move {
                        if refiners_web::fs_access::fs_access_available() {
                            io_busy.set(true);
                            match refiners_web::fs_access::load_project_from_file().await {
                                Ok(Some(json)) => {
                                    match refiners_web::parse_grid(&json) {
                                        Ok(g) => {
                                            let rows = g.len();
                                            apply_loaded_grid(&load_targets, g, History::new(), json);
                                            opfs_status.set(format!(
                                                "loaded {rows} rows from file (history reset — file exports carry the grid only)"
                                            ));
                                        }
                                        Err(e) => {
                                            opfs_status.set(format!("file is not a valid grid: {e}"))
                                        }
                                    }
                                }
                                Ok(None) => opfs_status.set("open dialog cancelled".to_string()),
                                Err(e) => opfs_status.set(format!("file open failed: {e}")),
                            }
                            io_busy.set(false);
                        } else {
                            // Fallback for browsers without the File System
                            // Access API: click the hidden file input; its
                            // onchange handler does the load.
                            let clicked = web_sys::window()
                                .and_then(|w| w.document())
                                .and_then(|d| d.get_element_by_id("project-file-input"))
                                .and_then(|el| el.dyn_into::<web_sys::HtmlInputElement>().ok())
                                .map(|input| {
                                    input.click();
                                    true
                                })
                                .unwrap_or(false);
                            if !clicked {
                                opfs_status.set("file input unavailable".to_string());
                            }
                        }
                    },
                    "Open from file"
                }
                // Hidden file input backing the "Open from file" fallback
                // (browsers without the File System Access API). Its
                // onchange handler performs the load.
                input {
                    id: "project-file-input",
                    r#type: "file",
                    accept: ".json,application/json",
                    style: "display: none;",
                    onchange: move |evt| async move {
                        let Some(file) = evt.files().first().cloned() else {
                            return;
                        };
                        let name = file.name();
                        if !refiners_web::fs_access::has_project_extension(&name) {
                            opfs_status.set(format!("'{name}' is not a .json project file"));
                            return;
                        }
                        io_busy.set(true);
                        // #4236: indeterminate bar while the file read
                        // is in flight (the await yields, so it paints).
                        progress.set(Some(state::ProgressState {
                            done: 0,
                            total: 0,
                            label: "reading file".to_string(),
                            elapsed_ms: 0.0,
                        }));
                        match file.read_string().await {
                            Ok(json) => {
                                match refiners_web::parse_grid(&json) {
                                    Ok(g) => {
                                        let rows = g.len();
                                        apply_loaded_grid(&load_targets, g, History::new(), json);
                                        opfs_status.set(format!(
                                            "loaded {rows} rows from file '{name}' (history reset — file exports carry the grid only)"
                                        ));
                                    }
                                    Err(e) => {
                                        opfs_status.set(format!("file is not a valid grid: {e}"))
                                    }
                                }
                            }
                            Err(e) => opfs_status.set(format!("reading file failed: {e}")),
                        }
                        progress.set(None);
                        io_busy.set(false);
                    },
                }
                // Open a project archive (.tar.gz as produced by the
                // project archive export): restores the grid AND the
                // undo/redo history. Like the Open-from-file fallback,
                // the button clicks a hidden file input whose onchange
                // handler performs the import.
                button {
                    style: "{APP_BUTTON_STYLE}",
                    disabled: io_busy(),
                    onclick: move |_| {
                        let clicked = web_sys::window()
                            .and_then(|w| w.document())
                            .and_then(|d| d.get_element_by_id("archive-file-input"))
                            .and_then(|el| el.dyn_into::<web_sys::HtmlInputElement>().ok())
                            .map(|input| {
                                input.click();
                                true
                            })
                            .unwrap_or(false);
                        if !clicked {
                            opfs_status.set("file input unavailable".to_string());
                        }
                    },
                    "Open project archive"
                }
                input {
                    id: "archive-file-input",
                    r#type: "file",
                    accept: ".tar.gz,application/gzip",
                    style: "display: none;",
                    onchange: move |evt| async move {
                        let Some(file) = evt.files().first().cloned() else {
                            return;
                        };
                        let name = file.name();
                        if let Err(e) = state::validate_archive_filename(&name) {
                            opfs_status.set(e);
                            return;
                        }
                        io_busy.set(true);
                        progress.set(Some(state::ProgressState {
                            done: 0,
                            total: 0,
                            label: "reading archive".to_string(),
                            elapsed_ms: 0.0,
                        }));
                        match file.read_bytes().await {
                            Ok(bytes) => {
                                match state::import_archive_bytes(&bytes) {
                                    Ok((g, h)) => {
                                        let rows = g.len();
                                        let ops = h.len();
                                        // The grid is persisted in the
                                        // archive file: use its current
                                        // serialization as the persisted
                                        // baseline so the freshly opened
                                        // session is not immediately dirty.
                                        let baseline = refiners_web::grid_json(&g);
                                        apply_loaded_grid(&load_targets, g, h, baseline);
                                        opfs_status.set(format!(
                                            "opened project archive '{name}' ({rows} rows, {ops} history op(s))"
                                        ));
                                    }
                                    Err(e) => {
                                        opfs_status.set(format!("archive open failed: {e}"))
                                    }
                                }
                            }
                            Err(e) => opfs_status.set(format!("reading file failed: {e}")),
                        }
                        progress.set(None);
                        io_busy.set(false);
                    },
                }
                // Keyboard shortcut reference (matches state::match_shortcut).
                details {
                    summary {
                        style: "cursor: pointer; font-size: 0.8rem;",
                        "Shortcuts"
                    }
                    div { style: "font-size: 0.8rem; line-height: 1.5; padding: 6px 8px; border: 1px solid var(--border); border-radius: 4px; margin-top: 4px;",
                        p { style: "margin: 2px 0;", "Ctrl+Z — undo" }
                        p { style: "margin: 2px 0;", "Ctrl+Shift+Z / Ctrl+Y — redo" }
                        p { style: "margin: 2px 0;", "Ctrl+S — save session to OPFS" }
                        p { style: "margin: 2px 0;", "Esc — cancel inline project rename" }
                    }
                }
                    }
                }
            }
            // ---- status line ----
            div { class: "refiners-status",
                span {
                    style: "{status_style}",
                    role: if status_is_error() { "alert" } else { "status" },
                    aria_live: if status_is_error() { "assertive" } else { "polite" },
                    "{status}"
                }
                span { style: "margin-left: 12px; color: #555;", "{opfs_status}" }
                // Long-operation progress bar (#4236): rendered
                // whenever a progress state is set.
                if progress_active {
                    span {
                        title: "{progress_text}",
                        style: "margin-left: 12px; display: inline-block; width: 60px; height: 8px; background: #eee; border-radius: 4px; overflow: hidden; vertical-align: middle;",
                        span { style: "display: block; height: 100%; width: {progress_width}; background: #4a7ebb;" }
                    }
                    span { style: "margin-left: 6px; color: #555;", "{progress_text}" }
                }
                span { style: "flex: 1;" }
                details { style: "position: relative;",
                    summary { style: "cursor: pointer; font-size: 0.78rem;", "Storage & memory ▾" }
                    div { style: "position: absolute; right: 0; top: calc(100% + 4px); z-index: 30; min-width: 260px; background: var(--surface); color: var(--text); border: 1px solid var(--border); border-radius: 6px; padding: 8px 10px; box-shadow: 0 4px 14px rgba(0,0,0,0.16); display: flex; flex-direction: column; gap: 6px;",
                        div {
                            span {
                                title: "{quota_display}",
                                style: "display: inline-block; width: 70px; height: 8px; background: var(--surface-alt); border-radius: 4px; overflow: hidden; vertical-align: middle; margin-right: 6px;",
                                span { style: "display: block; height: 100%; width: {quota_percent}%; background: {quota_bar_color};" }
                            }
                            span { style: "{quota_text_style}", "{quota_display}" }
                        }
                        div {
                            span {
                                title: "Reserved WebAssembly linear memory against the 128 MiB application budget",
                                style: "display: inline-block; width: 70px; height: 8px; background: var(--surface-alt); border-radius: 4px; overflow: hidden; vertical-align: middle; margin-right: 6px;",
                                span { style: "display: block; height: 100%; width: {memory_percent}%; background: {memory_bar_color};" }
                            }
                            span { style: "color: var(--muted);", "{memory_display}" }
                        }
                        button {
                            style: "align-self: flex-start; font-size: 0.78rem; padding: 2px 8px;",
                            title: "Refresh the WebAssembly linear-memory reading",
                            onclick: move |_| memory_info.set(crate::memory::memory_info().ok()),
                            "Refresh memory"
                        }
                    }
                }
                span { style: "{online_style}", "{online_text}" }
                span { style: "margin-left: 12px; color: #555;", "{busy_indicator}" }
            }
            // ---- history extract/apply (same archive shape as native) ----
            if let Some((applied_count, expected_past_len)) = history_apply_banner() {
                if history.read().past().len() == expected_past_len {
                    div {
                        class: "refiners-banner",
                        role: "status",
                        aria_live: "polite",
                        style: "margin: 4px 12px; padding: 6px 10px; border-radius: 4px; display: flex; gap: 8px; align-items: center; font-size: 0.85rem;",
                        span { "Applied {applied_count} history operation(s)." }
                        button {
                            style: "{APP_BUTTON_STYLE}",
                            onclick: move |_| {
                                let mut g = grid.write();
                                let mut h = history.write();
                                if h.past().len() != expected_past_len {
                                    history_apply_banner.set(None);
                                    status.set("later operations exist; use header Undo to step back safely".to_string());
                                    status_is_error.set(true);
                                    return;
                                }
                                let mut undone = 0usize;
                                for _ in 0..applied_count {
                                    let msg = state::undo(&mut g, &mut h);
                                    if msg.starts_with("nothing") {
                                        break;
                                    }
                                    undone += 1;
                                }
                                clamp_after_history_change(&g, load_targets);
                                history_apply_banner.set(None);
                                status.set(format!("undid {undone} applied history operation(s)"));
                                status_is_error.set(false);
                            },
                            "Undo applied operations"
                        }
                        button {
                            style: "{APP_BUTTON_STYLE}",
                            onclick: move |_| history_apply_banner.set(None),
                            "Dismiss"
                        }
                    }
                }
            }
            if history_io_open() {
                div { style: "{PANEL_STYLE}",
                    h3 { title: "Apply executes only the past branch; review extracted JSON before sharing — it can contain old cell values", "History Extract / Apply" }
                    textarea {
                        style: "width: 100%; min-height: 180px; font-family: ui-monospace, monospace; box-sizing: border-box;",
                        value: "{history_io_text}",
                        oninput: move |evt| history_io_text.set(evt.value()),
                    }
                    div { style: "{BAR_STYLE}",
                        button {
                            style: "{APP_BUTTON_STYLE}",
                            onclick: move |_| {
                                let json = history_io_text();
                                let result = {
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    let result = state::apply_history_operations(&json, &mut g, &mut h);
                                    let new_past_len = h.past().len();
                                    if let Ok(count) = &result {
                                        if *count > 0 {
                                            clamp_after_history_change(&g, load_targets);
                                        }
                                    }
                                    result.map(|count| (count, new_past_len))
                                };
                                match result {
                                    Ok((count, new_past_len)) => {
                                        let message = format!(
                                            "applied {count} history operation(s); the JSON future branch was not applied"
                                        );
                                        if count > 0 {
                                            history_apply_banner.set(Some((count, new_past_len)));
                                        }
                                        history_io_status.set(message.clone());
                                        history_io_status_is_error.set(false);
                                        status.set(message);
                                        status_is_error.set(false);
                                    }
                                    Err(e) => {
                                        let message = format!("history apply failed: {e}");
                                        history_io_status.set(message.clone());
                                        history_io_status_is_error.set(true);
                                        status.set(message);
                                        status_is_error.set(true);
                                    }
                                }
                            },
                            "Apply operations"
                        }
                        button {
                            style: "{APP_BUTTON_STYLE}",
                            onclick: move |_| history_io_open.set(false),
                            "Close"
                        }
                    }
                    p {
                        style: "{history_io_status_style}",
                        role: if history_io_status_is_error() { "alert" } else { "status" },
                        aria_live: if history_io_status_is_error() { "assertive" } else { "polite" },
                        "{history_io_status}"
                    }
                }
            }
            // ---- "show the code" transparency panel ----
            if show_code() && show_code_module_visible {
                div { style: "{PANEL_STYLE}",
                    h3 { title: "Every action records one undoable operation, shown as history.json entries (most recent first)", "Show the code" }
                    if !has_last_expr {
                        p { style: "{HINT_STYLE}",
                            "No GREL expression evaluated yet this session — apply a transform, a common transform, or add a column to see its expression here."
                        }
                    }
                    {code_expr_block.into_iter()}
                    if !has_code_ops {
                        p { style: "{HINT_STYLE}",
                            "No operations recorded yet — every action (transform, edit, merge, judgment) records one operation in the undo history; they appear here as JSON."
                        }
                    }
                    {code_op_blocks.into_iter()}
                }
            }
            // ---- main split ----
            div { class: "refiners-main", style: "{main_style}",
                // left: facet panel
                aside { class: "refiners-sidebar", aria_label: "Facets, clustering, and projects", style: "{left_style}",
                    div { class: "refiners-tabs", role: "tablist", aria_label: "Sidebar views",
                        if facets_visible {
                            button {
                                class: "refiners-tab",
                                role: "tab",
                                aria_selected: "{sidebar_tab() == state::SidebarTab::Facets}",
                                "data-active": "{sidebar_tab() == state::SidebarTab::Facets}",
                                onclick: move |_| sidebar_tab.set(state::SidebarTab::Facets),
                                "Facets"
                            }
                        }
                        button {
                            class: "refiners-tab",
                            role: "tab",
                            aria_selected: "{sidebar_tab() == state::SidebarTab::History}",
                            "data-active": "{sidebar_tab() == state::SidebarTab::History}",
                            onclick: move |_| sidebar_tab.set(state::SidebarTab::History),
                            "Undo {history_past_count}/{history_total_count}"
                        }
                        if clustering_visible {
                            button {
                                class: "refiners-tab",
                                role: "tab",
                                aria_selected: "{sidebar_tab() == state::SidebarTab::Cluster}",
                                "data-active": "{sidebar_tab() == state::SidebarTab::Cluster}",
                                onclick: move |_| sidebar_tab.set(state::SidebarTab::Cluster),
                                "Cluster"
                            }
                        }
                        if projects_visible {
                            button {
                                class: "refiners-tab",
                                role: "tab",
                                aria_selected: "{sidebar_tab() == state::SidebarTab::Projects}",
                                "data-active": "{sidebar_tab() == state::SidebarTab::Projects}",
                                onclick: move |_| sidebar_tab.set(state::SidebarTab::Projects),
                                "Projects"
                            }
                        }
                    }
                    if sidebar_tab() == state::SidebarTab::History {
                        div { class: "refiners-facet-box", style: "{PANEL_STYLE}",
                            h3 { "Undo / Redo ({history_past_count} / {history_total_count})" }
                            div { style: "display: flex; gap: 6px; margin-bottom: 8px; flex-wrap: wrap;",
                                button {
                                    style: "{APP_BUTTON_STYLE}",
                                    disabled: undo_disabled,
                                    onclick: move |_| {
                                        let msg = state::undo(&mut grid.write(), &mut history.write());
                                        let is_err = msg.starts_with("nothing");
                                        if !is_err {
                                            clamp_after_history_change(&grid.read(), load_targets);
                                        }
                                        status.set(msg);
                                        status_is_error.set(is_err);
                                    },
                                    "Undo ({history_past_count})"
                                }
                                button {
                                    style: "{APP_BUTTON_STYLE}",
                                    disabled: redo_disabled,
                                    onclick: move |_| {
                                        let msg = state::redo(&mut grid.write(), &mut history.write());
                                        let is_err = msg.starts_with("nothing");
                                        if !is_err {
                                            clamp_after_history_change(&grid.read(), load_targets);
                                        }
                                        status.set(msg);
                                        status_is_error.set(is_err);
                                    },
                                    "Redo ({history_future_count})"
                                }
                            }
                            if history_past_labels.is_empty() {
                                p { style: "{HINT_STYLE}", "0. Create project (no edits yet)." }
                            } else {
                                ol { style: "margin: 0; padding-left: 18px; font-size: 0.8rem; max-height: 360px; overflow-y: auto;",
                                    for (idx, lbl) in history_past_labels.iter().enumerate() {
                                        li { key: "{idx}", style: "padding: 3px 0; border-bottom: 1px solid var(--border); word-break: break-word;", "{lbl}" }
                                    }
                                }
                            }
                            p { style: "{HINT_STYLE} margin-top: 8px;", "Use Workspace ▾ to Extract, Apply, or Clear history JSON." }
                        }
                    }
                    if facets_visible && sidebar_tab() == state::SidebarTab::Facets {
                    div { style: "{PANEL_STYLE}",
                        h3 { "Facets" }
                        div { style: "{BAR_STYLE}",
                            label { "Column:" }
                            select {
                                aria_label: "Facet column",
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(i) = evt.value().parse::<usize>() {
                                        facet_col.set(i);
                                        view_state.set(state::GridViewState::default());
                                        transform_preview_rows.set(Vec::new());
                                        transform_preview_status.set(String::new());
                                        recon_facets.set(None);
                                        recon_facets_status.set(String::new());
                                        // #1011: the panel label belongs
                                        // to the previous column; the
                                        // value overlays are keyed by
                                        // column name so they persist
                                        // across column switches.
                                        facet_label_input.set(String::new());
                                        // #292: persist the view state.
                                        let mode = grid.read().mode();
                                        persist_view_settings(settings_sender, i, mode);
                                    }
                                },
                                {facet_options.into_iter()}
                            }
                        }
                        FacetPanel {
                            grid: grid_snapshot.clone(),
                            col: facet_col(),
                            // #1011: custom facet names — the panel
                            // label plus the per-value overlays keyed
                            // by column name (persisted via the OPFS
                            // sidecar).
                            label_input: facet_label_input(),
                            on_label_input: move |name: String| facet_label_input.set(name),
                            value_labels: facet_value_labels()
                                .get(facet_column_name.as_str())
                                .cloned()
                                .unwrap_or_default(),
                            on_value_label: move |(value, name): (String, String)| {
                                let column = facet_column_name_cb.clone();
                                let mut all = facet_value_labels.write();
                                let overlay = all.entry(column.clone()).or_default();
                                if name.trim().is_empty() {
                                    overlay.remove(&value);
                                } else if let Ok(trimmed) =
                                    state::validate_facet_name(&name)
                                {
                                    overlay.set(&value, &trimmed);
                                }
                                // Over-budget input is ignored (the
                                // previous label stays).
                                if overlay.is_empty() {
                                    all.remove(&column);
                                }
                            },
                            on_filter: move |req: state::FacetFilterRequest| {
                                let filter = {
                                    let g = grid.read();
                                    state::facet_filter_from_rendered(&g, req.col, &req.rendered)
                                };
                                match filter {
                                    Some(filter) => {
                                        let col_name = {
                                            let g = grid.read();
                                            g.column_model()
                                                .name(req.col)
                                                .unwrap_or("?")
                                                .to_string()
                                        };
                                        let mut current = view_state();
                                        current.filter = Some(filter);
                                        current.page = 0;
                                        view_state.set(current);
                                        facet_col.set(req.col);
                                        transform_preview_rows.set(Vec::new());
                                        transform_preview_status.set(String::new());
                                        status.set(format!("filtering rows where '{col_name}' = '{}'", req.rendered));
                                        status_is_error.set(false);
                                    }
                                    None => {
                                        status.set("facet filter is stale; choose the value again".to_string());
                                        status_is_error.set(true);
                                    }
                                }
                            },
                            // Facet-value-click mass edit (parity
                            // §1.3): the panel sends the request; the
                            // app shell owns the grid/history signals.
                            on_mass_edit: move |req: state::FacetMassEdit| {
                                let state::FacetMassEdit {
                                    facet_col,
                                    rendered,
                                    target_col,
                                    expr,
                                    on_error,
                                } = req;
                                let mut g = grid.write();
                                let mut h = history.write();
                                match state::apply_facet_value_transform(
                                    &mut g,
                                    &mut h,
                                    facet_col,
                                    &rendered,
                                    target_col,
                                    &expr,
                                    on_error,
                                ) {
                                    Ok(n) => {
                                        // Remember the expression for
                                        // the show-the-code panel
                                        // (same as the transform
                                        // bar's Apply).
                                        let col_name = g
                                            .column_model()
                                            .names()
                                            .get(target_col)
                                            .cloned()
                                            .unwrap_or_default();
                                        last_expression.set(Some((
                                            format!(
                                                "mass edit on rows matching '{rendered}' -> column '{col_name}'"
                                            ),
                                            expr.clone(),
                                        )));
                                        status.set(format!(
                                            "applied to {n} cell(s) in rows matching '{rendered}'"
                                        ));
                                        status_is_error.set(false);
                                    }
                                    Err(e) => {
                                        status.set(format!("facet mass edit failed: {e}"));
                                        status_is_error.set(true);
                                    }
                                }
                            },
                        }
                        div { style: "{BAR_STYLE}",
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                onclick: move |_| {
                                    let col = facet_col();
                                    let g = grid.read();
                                    match state::run_recon_facets(&g, col) {
                                        Ok(results) => {
                                            recon_facets.set(Some(results));
                                            recon_facets_status.set(format!(
                                                "recon facets computed for column {col}"
                                            ));
                                            recon_facets_is_error.set(false);
                                        }
                                        Err(e) => {
                                            recon_facets.set(None);
                                            recon_facets_status.set(format!(
                                                "recon facet failed: {e}"
                                            ));
                                            recon_facets_is_error.set(true);
                                        }
                                    }
                                },
                                "Compute recon facets"
                            }
                        }
                        p { style: "{recon_facets_status_style}", "{recon_facets_status}" }
                        {recon_facets_body}
                    }
                    }
                    if clustering_visible && sidebar_tab() == state::SidebarTab::Cluster {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Keyers group values by collision key; kNN links within blocks. Merge rewrites members to the radio-selected canonical value — undoable", "Clustering" }
                        div { style: "{BAR_STYLE}",
                            label { "Column:" }
                            select {
                                aria_label: "Clustering column",
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(i) = evt.value().parse::<usize>() {
                                        cluster_col.set(i);
                                        clusters.set(Vec::new());
                                        cluster_ran.set(false);
                                    }
                                },
                                {cluster_col_options.into_iter()}
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Method:" }
                            select {
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Some(m) = state::ClusterMethod::from_label(&evt.value()) {
                                        cluster_method.set(m);
                                        clusters.set(Vec::new());
                                        cluster_ran.set(false);
                                    }
                                },
                                {cluster_method_options.into_iter()}
                            }
                            // #3392: custom token separator for the
                            // fingerprint keyer.
                            if cluster_method()
                                == state::ClusterMethod::Keyer(refiners_core::Keyer::Fingerprint)
                            {
                                label { "Separator:" }
                                input {
                                    r#type: "text",
                                    style: "{BUTTON_STYLE} width: 70px;",
                                    placeholder: "e.g. ,",
                                    title: "Custom fingerprint token separator (#3392); empty = default whitespace splitting",
                                    value: "{cluster_separator}",
                                    oninput: move |evt| cluster_separator.set(evt.value()),
                                }
                            }
                            // kNN options (threshold / block size);
                            // empty inputs mean the fixed defaults.
                            if cluster_is_knn {
                                label { "Threshold:" }
                                input {
                                    r#type: "text",
                                    style: "{BUTTON_STYLE} width: 60px;",
                                    placeholder: "0.25",
                                    title: "Maximum link distance for kNN clustering (0..=1); empty = default 0.25",
                                    value: "{knn_threshold_text}",
                                    oninput: move |evt| knn_threshold_text.set(evt.value()),
                                }
                                label { "Block size:" }
                                input {
                                    r#type: "text",
                                    style: "{BUTTON_STYLE} width: 50px;",
                                    placeholder: "6",
                                    title: "kNN blocking window in characters; empty = default 6",
                                    value: "{knn_block_size_text}",
                                    oninput: move |evt| knn_block_size_text.set(evt.value()),
                                }
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                onclick: move |_| {
                                    let col = cluster_col();
                                    let method = cluster_method();
                                    let g = grid.read();
                                    // Unified entry point: parses the
                                    // separator / kNN inputs and
                                    // dispatches per method.
                                    let result = state::run_clustering_from_inputs(
                                        &g,
                                        col,
                                        method,
                                        &cluster_separator(),
                                        &knn_threshold_text(),
                                        &knn_block_size_text(),
                                    );
                                    match result {
                                        Ok(found) => {
                                            let n = found.len();
                                            clusters.set(found);
                                            cluster_ran.set(true);
                                            merge_canonical.set(BTreeMap::new());
                                            cluster_selected.set(std::collections::BTreeSet::new());
                                            if n == 0 {
                                                cluster_status.set(
                                                    "no multi-value clusters found in this column"
                                                        .to_string(),
                                                );
                                            } else {
                                                cluster_status.set(format!("{n} cluster(s) found"));
                                            }
                                            cluster_status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            clusters.set(Vec::new());
                                            cluster_ran.set(true);
                                            cluster_status.set(format!("cluster failed: {e}"));
                                            cluster_status_is_error.set(true);
                                        }
                                    }
                                },
                                "Cluster"
                            }
                        }
                        if !clusters().is_empty() {
                            div { style: "{BAR_STYLE}",
                                button {
                                    style: "{APP_BUTTON_STYLE}",
                                    onclick: move |_| {
                                        let count = clusters().len();
                                        let all: std::collections::BTreeSet<usize> =
                                            (0..count).collect();
                                        if cluster_selected().len() == count {
                                            cluster_selected.set(std::collections::BTreeSet::new());
                                        } else {
                                            cluster_selected.set(all);
                                        }
                                    },
                                    if cluster_selected().len() == clusters().len() {
                                        "Select none"
                                    } else {
                                        "Select all"
                                    }
                                }
                                button {
                                    style: "{APP_BUTTON_STYLE}",
                                    disabled: cluster_selected().is_empty(),
                                    onclick: move |_| {
                                        let current_clusters = clusters();
                                        let chosen_map = merge_canonical();
                                        let selected = cluster_selected();
                                        let selections: Vec<(Cluster, String)> = selected
                                            .iter()
                                            .filter_map(|&idx| {
                                                let c = current_clusters.get(idx)?;
                                                let canonical = chosen_map
                                                    .get(&idx)
                                                    .cloned()
                                                    .unwrap_or_else(|| c.representative.clone());
                                                Some((c.clone(), canonical))
                                            })
                                            .collect();
                                        let col = cluster_col();
                                        let mut g = grid.write();
                                        let mut h = history.write();
                                        match state::merge_selected_clusters(
                                            &mut g,
                                            &mut h,
                                            col,
                                            &selections,
                                        ) {
                                            Ok(n) => {
                                                match state::run_clustering_from_inputs(
                                                    &g,
                                                    col,
                                                    cluster_method(),
                                                    &cluster_separator(),
                                                    &knn_threshold_text(),
                                                    &knn_block_size_text(),
                                                ) {
                                                    Ok(updated) => {
                                                        let remaining = updated.len();
                                                        clusters.set(updated);
                                                        merge_canonical.set(BTreeMap::new());
                                                        cluster_selected.set(
                                                            std::collections::BTreeSet::new(),
                                                        );
                                                        cluster_status.set(format!(
                                                            "merged {n} cell(s) across {} selected cluster(s) as one undoable batch — {remaining} cluster(s) remaining",
                                                            selections.len()
                                                        ));
                                                        cluster_status_is_error.set(false);
                                                    }
                                                    Err(e) => {
                                                        cluster_status.set(format!("cluster failed: {e}"));
                                                        cluster_status_is_error.set(true);
                                                    }
                                                }
                                            }
                                            Err(e) => {
                                                cluster_status.set(format!("batch merge failed: {e}"));
                                                cluster_status_is_error.set(true);
                                            }
                                        }
                                    },
                                    "Merge selected & re-cluster"
                                }
                            }
                        }
                        if cluster_ran() && clusters().is_empty() {
                            p { style: "{HINT_STYLE}", "(no multi-value clusters)" }
                        }
                        {cluster_rows.into_iter()}
                        p { style: "{cluster_status_style}", "{cluster_status}" }
                    }
                    }
                    // ---- projects panel ----
                    if projects_visible && sidebar_tab() == state::SidebarTab::Projects {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Stored in browser OPFS storage; Load replaces the current grid (confirms when there are unsaved changes)", "Projects" }
                        // Quota usage bar (shared quota_info snapshot and
                        // warning color with the status-line bar).
                        div { style: "margin: 4px 0;",
                            div { style: "height: 8px; background: #eee; border-radius: 4px; overflow: hidden;",
                                div {
                                    style: "height: 100%; width: {quota_percent}%; background: {quota_bar_color};",
                                }
                            }
                            p { style: "{HINT_STYLE}", "{quota_display}" }
                        }
                        div { style: "{BAR_STYLE}",
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: projects_busy(),
                                onclick: move |_| async move {
                                    projects_busy.set(true);
                                    refresh_projects(
                                        projects,
                                        projects_status,
                                        projects_status_is_error,
                                    )
                                    .await;
                                    projects_busy.set(false);
                                },
                                "Refresh"
                            }
                        }
                        // Storage-format toggle (#DuckDB persistence):
                        // JSON is the canonical path, DuckDB the opt-in
                        // accelerator (no dual-write). The choice
                        // persists in the OPFS settings document.
                        div { style: "display: flex; flex-direction: column; gap: 4px; margin: 6px 0; font-size: 0.85rem;",
                            span { style: "font-weight: 600;", "Storage format:" }
                            div { style: "display: flex; gap: 10px; align-items: center; flex-wrap: wrap;",
                            label {
                                input {
                                    r#type: "radio",
                                    name: "storage-format",
                                    checked: storage_format() == crate::duckdb::StorageFormat::Json,
                                    oninput: move |_| {
                                        persist_storage_format(
                                            crate::duckdb::StorageFormat::Json,
                                            settings_sender,
                                            storage_format,
                                            projects_status,
                                            projects_status_is_error,
                                        );
                                    },
                                }
                                " JSON"
                            }
                            label {
                                input {
                                    r#type: "radio",
                                    name: "storage-format",
                                    checked: storage_format() == crate::duckdb::StorageFormat::DuckDb,
                                    oninput: move |_| {
                                        persist_storage_format(
                                            crate::duckdb::StorageFormat::DuckDb,
                                            settings_sender,
                                            storage_format,
                                            projects_status,
                                            projects_status_is_error,
                                        );
                                    },
                                }
                                " DuckDB"
                            }
                            if !duckdb_available() {
                                button {
                                    style: "{APP_BUTTON_STYLE}",
                                    disabled: projects_busy(),
                                    onclick: move |_| async move {
                                        projects_busy.set(true);
                                        match crate::duckdb::init().await {
                                            Ok(()) => {
                                                duckdb_available.set(true);
                                                projects_status
                                                    .set("DuckDB engine initialized".to_string());
                                                projects_status_is_error.set(false);
                                            }
                                            Err(e) => {
                                                projects_status
                                                    .set(format!("DuckDB init failed: {e}"));
                                                projects_status_is_error.set(true);
                                            }
                                        }
                                        projects_busy.set(false);
                                    },
                                    "Enable DuckDB"
                                }
                            }
                            }
                        }
                        if storage_format() == crate::duckdb::StorageFormat::DuckDb
                            && !duckdb_available()
                        {
                            p { style: "{HINT_STYLE}",
                                "DuckDB storage is selected but the engine is not initialized yet — press Enable DuckDB (save/load buttons stay disabled until it succeeds)."
                            }
                        }
                        p { style: "{projects_status_style}", "{projects_status}" }
                        // Save the current grid + history as a named project.
                        div { style: "{BAR_STYLE}",
                            input {
                                aria_label: "New project name",
                                style: "flex: 1; min-width: 0; font-size: 0.85rem;",
                                placeholder: "new project name",
                                value: "{new_project_name}",
                                oninput: move |evt| new_project_name.set(evt.value()),
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: !save_state.enabled,
                                title: "{save_tooltip}",
                                onclick: move |_| async move {
                                    let name = match refiners_web::projects::validate_project_name(
                                        &new_project_name(),
                                    ) {
                                        Ok(n) => n,
                                        Err(e) => {
                                            projects_status.set(e);
                                            projects_status_is_error.set(true);
                                            return;
                                        }
                                    };
                                    let (grid_json, history_json, labels_json) = {
                                        let snapshot = grid.read();
                                        let h = history.read();
                                        let labels = facet_value_labels.read();
                                        (
                                            refiners_web::grid_json(&snapshot),
                                            state::history_json(&h),
                                            state::facet_labels_to_json(&labels).to_string(),
                                        )
                                    };
                                    projects_busy.set(true);
                                    let format = storage_format();
                                    let save_result: Result<(), String> = match format {
                                        crate::duckdb::StorageFormat::Json => {
                                            refiners_web::projects::save_project(
                                                &name,
                                                &grid_json,
                                                &history_json,
                                            )
                                            .await
                                        }
                                        crate::duckdb::StorageFormat::DuckDb => {
                                            // Clone before the await: no read
                                            // guard may be held across it.
                                            let snapshot = grid.read().clone();
                                            match crate::duckdb::save_project_db(
                                                &snapshot,
                                                Some(history_json.as_str()),
                                                &name,
                                            )
                                            .await
                                            {
                                                Ok(()) => Ok(()),
                                                Err(e) => Err(e.to_string()),
                                            }
                                        }
                                    };
                                    match save_result {
                                        Ok(()) => {
                                            // Persist the facet-labels
                                            // sidecar under the same project
                                            // name (best-effort: a failure is
                                            // noted but does not fail the
                                            // save).
                                            let labels_note =
                                                match refiners_web::save_facet_labels_opfs(
                                                    &name,
                                                    &labels_json,
                                                )
                                                .await
                                                {
                                                    Ok(_) => String::new(),
                                                    Err(e) => format!(
                                                        " (facet labels save failed: {})",
                                                        js_error_text(&e)
                                                    ),
                                                };
                                            // The persisted baseline follows
                                            // the format written.
                                            let baseline = match format {
                                                crate::duckdb::StorageFormat::Json => grid_json,
                                                crate::duckdb::StorageFormat::DuckDb => {
                                                    refiners_web::grid_json(&grid.read())
                                                }
                                            };
                                            last_persisted_json.set(baseline);
                                            new_project_name.set(String::new());
                                            projects_status.set(format!(
                                                "saved current grid as project '{name}' ({}){labels_note}",
                                                format.as_str()
                                            ));
                                            projects_status_is_error.set(false);
                                            refresh_projects(
                                                projects,
                                                projects_status,
                                                projects_status_is_error,
                                            )
                                            .await;
                                        }
                                        Err(e) => {
                                            projects_status.set(format!("save failed: {e}"));
                                            projects_status_is_error.set(true);
                                        }
                                    }
                                    projects_busy.set(false);
                                },
                                "Save as new"
                            }
                        }
                        {project_rows.into_iter()}
                    }
                    }
                }
                // right: grid, transform bar, import area
                main { id: "main-workspace", class: "refiners-content", aria_label: "Workspace", style: "{RIGHT_STYLE}",
                    div { class: "refiners-tabs", role: "tablist", aria_label: "Workspace views",
                        button {
                            class: "refiners-tab",
                            role: "tab",
                            aria_selected: "{main_tab() == state::MainTab::Data}",
                            "data-active": "{main_tab() == state::MainTab::Data}",
                            onclick: move |_| main_tab.set(state::MainTab::Data),
                            "Data"
                        }
                        if import_visible || sampling_visible || demo_visible {
                            button {
                                class: "refiners-tab",
                                role: "tab",
                                aria_selected: "{main_tab() == state::MainTab::Import}",
                                "data-active": "{main_tab() == state::MainTab::Import}",
                                onclick: move |_| main_tab.set(state::MainTab::Import),
                                "Import"
                            }
                        }
                        if transform_visible || column_operations_visible || profiling_visible {
                            button {
                                class: "refiners-tab",
                                role: "tab",
                                aria_selected: "{main_tab() == state::MainTab::Transform}",
                                "data-active": "{main_tab() == state::MainTab::Transform}",
                                onclick: move |_| main_tab.set(state::MainTab::Transform),
                                "Transform"
                            }
                        }
                        if search_visible {
                            button {
                                class: "refiners-tab",
                                role: "tab",
                                aria_selected: "{main_tab() == state::MainTab::Search}",
                                "data-active": "{main_tab() == state::MainTab::Search}",
                                onclick: move |_| main_tab.set(state::MainTab::Search),
                                "Search"
                            }
                        }
                        span { class: "refiners-tab-sep", aria_hidden: "true" }
                        if recon_visible || data_extension_visible || fetch_urls_visible {
                            button {
                                class: "refiners-tab",
                                role: "tab",
                                aria_selected: "{main_tab() == state::MainTab::Reconcile}",
                                "data-active": "{main_tab() == state::MainTab::Reconcile}",
                                onclick: move |_| main_tab.set(state::MainTab::Reconcile),
                                "Reconcile"
                            }
                        }
                        if protection_visible {
                            button {
                                class: "refiners-tab",
                                role: "tab",
                                aria_selected: "{main_tab() == state::MainTab::Protect}",
                                "data-active": "{main_tab() == state::MainTab::Protect}",
                                onclick: move |_| main_tab.set(state::MainTab::Protect),
                                "Protect"
                            }
                        }
                        if sql_panel_visible || duckdb_proof_visible {
                            button {
                                class: "refiners-tab",
                                role: "tab",
                                aria_selected: "{main_tab() == state::MainTab::Sql}",
                                "data-active": "{main_tab() == state::MainTab::Sql}",
                                onclick: move |_| main_tab.set(state::MainTab::Sql),
                                "SQL"
                            }
                        }
                        if ai_visible {
                            button {
                                class: "refiners-tab",
                                role: "tab",
                                aria_selected: "{main_tab() == state::MainTab::Ai}",
                                "data-active": "{main_tab() == state::MainTab::Ai}",
                                onclick: move |_| main_tab.set(state::MainTab::Ai),
                                "AI"
                            }
                        }
                        if export_visible {
                            button {
                                class: "refiners-tab",
                                role: "tab",
                                aria_selected: "{main_tab() == state::MainTab::Export}",
                                "data-active": "{main_tab() == state::MainTab::Export}",
                                onclick: move |_| main_tab.set(state::MainTab::Export),
                                "Export"
                            }
                        }
                    }
                    if main_tab() == state::MainTab::Data {
                    div { style: "{PANEL_STYLE}",
                        div { style: "display: flex; align-items: center; gap: 10px; margin-bottom: 6px; flex-wrap: wrap;",
                            h3 { style: "margin: 0;", "{total_row_count} rows" }
                            span { style: "{HINT_STYLE}", "({column_names.len()} cols)" }
                            span { style: "flex: 1;" }
                            details { style: "position: relative;",
                                summary { style: "{BUTTON_STYLE} list-style: none; cursor: pointer;", "Load sample ▾" }
                                div { style: "position: absolute; top: calc(100% + 2px); right: 0; z-index: 35; min-width: 190px; background: var(--surface); color: var(--text); border: 1px solid var(--border); border-radius: 5px; padding: 4px; box-shadow: 0 4px 12px rgba(0,0,0,0.18); display: flex; flex-direction: column; gap: 2px;",
                                    for sample in state::SAMPLE_DATASETS {
                                        button {
                                            key: "{sample.id}",
                                            r#type: "button",
                                            style: "text-align: left; border: none; background: transparent; color: var(--text); padding: 5px 8px; font-size: 0.84rem; cursor: pointer; border-radius: 3px;",
                                            onclick: move |_| {
                                                match state::import_text(sample.csv, state::ImportFormatKind::Csv) {
                                                    Ok(new_grid) => {
                                                        let rows = new_grid.len();
                                                        import_file_name.set(sample.filename.to_string());
                                                        apply_loaded_grid(&load_targets, new_grid, History::new(), String::new());
                                                        status.set(format!("loaded {} sample ({rows} rows)", sample.persona));
                                                        status_is_error.set(false);
                                                    }
                                                    Err(e) => {
                                                        status.set(format!("sample load failed: {e}"));
                                                        status_is_error.set(true);
                                                    }
                                                }
                                            },
                                            "{sample.persona}"
                                        }
                                    }
                                }
                            }
                            if import_visible {
                                button {
                                    class: "refiners-btn-primary",
                                    style: "{APP_BUTTON_STYLE}",
                                    onclick: move |_| main_tab.set(state::MainTab::Import),
                                    "+ Import data"
                                }
                            }
                        }
                        div { style: "{BAR_STYLE} font-size: 0.82rem;",
                            span { style: "{HINT_STYLE}", "Show as:" }
                            button {
                                class: "refiners-link-btn",
                                "data-active": "{mode == refiners_core::GridMode::Rows}",
                                disabled: mode == refiners_core::GridMode::Rows,
                                onclick: move |_| {
                                    if grid.read().mode() != refiners_core::GridMode::Rows {
                                        state::toggle_mode(&mut grid.write());
                                        view_state.write().page = 0;
                                        transform_preview.set(String::new());
                                        transform_preview_rows.set(Vec::new());
                                        transform_preview_status.set(String::new());
                                        status.set("mode switched to Rows".to_string());
                                        status_is_error.set(false);
                                        persist_view_settings(settings_sender, facet_col(), refiners_core::GridMode::Rows);
                                    }
                                },
                                "rows"
                            }
                            button {
                                class: "refiners-link-btn",
                                "data-active": "{mode == refiners_core::GridMode::Records}",
                                disabled: mode == refiners_core::GridMode::Records,
                                onclick: move |_| {
                                    if grid.read().mode() != refiners_core::GridMode::Records {
                                        state::toggle_mode(&mut grid.write());
                                        view_state.write().page = 0;
                                        transform_preview.set(String::new());
                                        transform_preview_rows.set(Vec::new());
                                        transform_preview_status.set(String::new());
                                        status.set("mode switched to Records".to_string());
                                        status_is_error.set(false);
                                        persist_view_settings(settings_sender, facet_col(), refiners_core::GridMode::Records);
                                    }
                                },
                                "records"
                            }
                            span { style: "{HINT_STYLE} margin-left: 8px;", "Show:" }
                            for sz in [5usize, 10, 25, 50, 100, 500, 1000] {
                                button {
                                    key: "{sz}",
                                    class: "refiners-link-btn",
                                    "data-active": "{view_page_size == sz}",
                                    disabled: view_page_size == sz,
                                    onclick: move |_| {
                                        let mut current = view_state();
                                        current.page_size = sz;
                                        current.page = 0;
                                        view_state.set(current);
                                    },
                                    "{sz}"
                                }
                            }
                            span { style: "{HINT_STYLE}", "rows" }
                            if has_view_filter {
                                button {
                                    style: "{APP_BUTTON_STYLE}",
                                    onclick: move |_| {
                                        let mut current = view_state();
                                        current.filter = None;
                                        current.page = 0;
                                        view_state.set(current);
                                    },
                                    "Clear facet filter"
                                }
                            }
                            if has_view_sort {
                                button {
                                    style: "{APP_BUTTON_STYLE}",
                                    onclick: move |_| {
                                        let mut current = view_state();
                                        current.sort = None;
                                        current.page = 0;
                                        view_state.set(current);
                                    },
                                    "Clear sort"
                                }
                            }
                            span { style: "flex: 1;" }
                            button {
                                class: "refiners-link-btn",
                                disabled: view_page_number == 0,
                                onclick: move |_| {
                                    let mut current = view_state();
                                    current.page = 0;
                                    view_state.set(current);
                                },
                                "« first"
                            }
                            button {
                                class: "refiners-link-btn",
                                disabled: view_page_number == 0,
                                onclick: move |_| {
                                    let mut current = view_state();
                                    current.page = view_page_number.saturating_sub(1);
                                    view_state.set(current);
                                },
                                "‹ previous"
                            }
                            span { style: "{HINT_STYLE}", "{page_first_row}–{page_last_row} of {total_row_count}" }
                            button {
                                class: "refiners-link-btn",
                                disabled: view_page_number + 1 >= view_page_count,
                                onclick: move |_| {
                                    let mut current = view_state();
                                    current.page = view_page_number.saturating_add(1);
                                    view_state.set(current);
                                },
                                "next ›"
                            }
                            button {
                                class: "refiners-link-btn",
                                disabled: view_page_number + 1 >= view_page_count,
                                onclick: move |_| {
                                    let mut current = view_state();
                                    current.page = view_page_count.saturating_sub(1);
                                    view_state.set(current);
                                },
                                "last »"
                            }
                        }
                        if let Some(error) = view_error {
                            p { style: "{STATUS_ERR_STYLE}", "view failed: {error}" }
                        }
                        div { style: "overflow-x: auto; min-height: 460px;",
                            GridView {
                                grid: grid_snapshot.clone(),
                                focus_cell: focus_cell(),
                                row_indices: view_row_indices,
                                presentation: presentation_snapshot,
                                on_column_action: move |(col, action)| {
                                    match action {
                                        state::ColumnAction::TextFacet => {
                                            sidebar_tab.set(state::SidebarTab::Facets);
                                            facet_col.set(col);
                                            facet_label_input.set(String::new());
                                            recon_facets.set(None);
                                            let mut current = view_state();
                                            current.filter = None;
                                            current.page = 0;
                                            view_state.set(current);
                                            transform_preview_rows.set(Vec::new());
                                            transform_preview_status.set(String::new());
                                        }
                                        state::ColumnAction::Transform => {
                                            main_tab.set(state::MainTab::Transform);
                                            transform_col.set(col);
                                            transform_preview_rows.set(Vec::new());
                                            transform_preview_status.set(String::new());
                                        }
                                        state::ColumnAction::Cluster => {
                                            sidebar_tab.set(state::SidebarTab::Cluster);
                                            cluster_col.set(col);
                                        }
                                        state::ColumnAction::ColumnOps => {
                                            main_tab.set(state::MainTab::Transform);
                                            col_op_col.set(col);
                                        }
                                        state::ColumnAction::SortAscending => {
                                            let mut current = view_state();
                                            current.sort = Some(refiners_core::SortKey::asc(col));
                                            current.page = 0;
                                            view_state.set(current);
                                        }
                                        state::ColumnAction::SortDescending => {
                                            let mut current = view_state();
                                            current.sort = Some(refiners_core::SortKey::desc(col));
                                            current.page = 0;
                                            view_state.set(current);
                                        }
                                        state::ColumnAction::ClearSort => {
                                            let mut current = view_state();
                                            current.sort = None;
                                            current.page = 0;
                                            view_state.set(current);
                                        }
                                        state::ColumnAction::TextFilter => {
                                            main_tab.set(state::MainTab::Search);
                                        }
                                        state::ColumnAction::Reconcile => {
                                            main_tab.set(state::MainTab::Reconcile);
                                        }
                                        state::ColumnAction::Protect => {
                                            main_tab.set(state::MainTab::Protect);
                                        }
                                        state::ColumnAction::Sql => {
                                            main_tab.set(state::MainTab::Sql);
                                        }
                                    }
                                },
                                on_cell_edit: move |req: state::CellEditRequest| {
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    match state::apply_cell_edit_text(
                                        &mut g,
                                        &mut h,
                                        req.row,
                                        req.col,
                                        &req.value,
                                    ) {
                                        Ok(changed) => {
                                            clusters.set(Vec::new());
                                            cluster_ran.set(false);
                                            recon_facets.set(None);
                                            transform_preview_rows.set(Vec::new());
                                            transform_preview_status.set(String::new());
                                            status.set(if changed {
                                                format!("edited cell at row {}, column {}", req.row, req.col)
                                            } else {
                                                "cell unchanged; no history recorded".to_string()
                                            });
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("cell edit failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                },
                                on_row_mark: move |(row_idx, is_star): (usize, bool)| {
                                    let mut g = grid.write();
                                    let changed = if is_star {
                                        state::toggle_row_star(&mut g, row_idx)
                                    } else {
                                        state::toggle_row_flag(&mut g, row_idx)
                                    };
                                    if let Some(val) = changed {
                                        let kind = if is_star { "starred" } else { "flagged" };
                                        status.set(format!("row {} {kind}={val}", row_idx + 1));
                                        status_is_error.set(false);
                                    }
                                },
                            }
                        }
                    }
                    }
                    // ---- column profiling panel:
                    // per-column quality statistics for the current
                    // grid; shares the facets module gate ----
                    if profiling_visible && main_tab() == state::MainTab::Transform {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Per-column quality statistics, recomputed on grid change; non-mutating", "Profiling" }
                        if !profiles_error.is_empty() {
                            p { style: "{STATUS_ERR_STYLE}", "profiling failed: {profiles_error}" }
                        }
                        if has_profiles {
                            p { style: "{HINT_STYLE}", "{profiles_summary}" }
                            div { style: "overflow-x: auto;",
                                table { style: "border-collapse: collapse;",
                                    thead {
                                        tr {
                                            th { style: "{PROFILE_HEAD_STYLE}", "Column" }
                                            th { style: "{PROFILE_HEAD_STYLE}", "Type" }
                                            th { style: "{PROFILE_HEAD_STYLE}", "Null" }
                                            th { style: "{PROFILE_HEAD_STYLE}", "Blank" }
                                            th { style: "{PROFILE_HEAD_STYLE}", "Error" }
                                            th { style: "{PROFILE_HEAD_STYLE}", "Distinct" }
                                            th { style: "{PROFILE_HEAD_STYLE}", "Top values" }
                                            th { style: "{PROFILE_HEAD_STYLE}", "Numeric" }
                                        }
                                    }
                                    tbody {
                                        {profile_row_elements.into_iter()}
                                    }
                                }
                            }
                        }
                        if !has_profiles && profiles_error.is_empty() {
                            p { style: "{HINT_STYLE}", "no columns to profile — import or load a grid first" }
                        }
                    }
                    }
                    if transform_visible && main_tab() == state::MainTab::Transform {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Scope variables: value, rowIndex, columnName, row, cells.<column>", "Transform (GREL)" }
                        div { style: "display: flex; flex-wrap: wrap; gap: 6px; align-items: center; margin-bottom: 6px;",
                            span { style: "{HINT_STYLE}", "Quick:" }
                            for qa in state::DETERMINISTIC_QUICK_ACTIONS {
                                button {
                                    key: "{qa.label}",
                                    class: "refiners-chip",
                                    title: "{qa.title}",
                                    onclick: move |_| {
                                        expr.set(qa.expr.to_string());
                                        let col = transform_col();
                                        let g = grid.read();
                                        match state::preview_transform(&g, col, qa.expr, on_error(), state::TRANSFORM_PREVIEW_LIMIT) {
                                            Ok(rows) => {
                                                let shown = rows.len();
                                                transform_preview_rows.set(rows);
                                                transform_preview_status.set(format!("preview ({}) — first {shown} rows; nothing applied", qa.label));
                                                transform_preview_status_is_error.set(false);
                                            }
                                            Err(e) => {
                                                transform_preview_rows.set(Vec::new());
                                                transform_preview_status.set(format!("preview failed: {e}"));
                                                transform_preview_status_is_error.set(true);
                                            }
                                        }
                                    },
                                    "{qa.label}"
                                }
                            }
                            if ai_visible && ai_enabled() && ai_provider() == refiners_core::ai_client::AiProvider::Local {
                                button {
                                    class: "refiners-chip",
                                    style: "border-color: var(--accent); color: var(--accent); font-weight: 600;",
                                    disabled: ai_busy(),
                                    title: "Ask your local llama.cpp model to suggest a GREL expression (never auto-applies)",
                                    onclick: move |_| async move {
                                        ai_busy.set(true);
                                        let col = transform_col();
                                        let (col_name, samples) = {
                                            let g = grid.read();
                                            let cname = g.column_model().name(col).unwrap_or("column").to_string();
                                            let vals: Vec<String> = g.rows().iter().take(3).filter_map(|r| r.get(col).map(|c| c.value().to_string())).collect();
                                            (cname, vals)
                                        };
                                        let goal = if expr().trim().is_empty() {
                                            "clean and standardize this column".to_string()
                                        } else {
                                            expr().trim().to_string()
                                        };
                                        let (sys_p, usr_p) = state::build_local_suggest_prompt("grel", &col_name, &samples, &goal);
                                        let settings = refiners_core::ai_client::AiSettings {
                                            enabled: true,
                                            provider: refiners_core::ai_client::AiProvider::Local,
                                            endpoint: ai_endpoint(),
                                            model: ai_model(),
                                            api_key: None,
                                            allow_host: String::new(),
                                            remote_risk_accepted: false,
                                        };
                                        match settings.validate() {
                                            Ok(valid) => {
                                                let msgs = vec![
                                                    refiners_core::ai_client::AiChatMessage::user(format!("{sys_p}\n{usr_p}")),
                                                ];
                                                match refiners_web::ai_transport::chat(&valid, &msgs).await {
                                                    Ok(reply) => match state::parse_ai_suggestion(&reply.content) {
                                                        Ok(s) => {
                                                            expr.set(s.expr.clone());
                                                            let g = grid.read();
                                                            match state::preview_transform(&g, col, &s.expr, on_error(), state::TRANSFORM_PREVIEW_LIMIT) {
                                                                Ok(rows) => {
                                                                    transform_preview_rows.set(rows);
                                                                    transform_preview_status.set(format!("AI suggestion previewed — review before Apply{}", if s.note.is_empty() { String::new() } else { format!(" ({})", s.note) }));
                                                                    transform_preview_status_is_error.set(false);
                                                                }
                                                                Err(e) => {
                                                                    transform_preview_rows.set(Vec::new());
                                                                    transform_preview_status.set(format!("AI suggested invalid GREL: {e}"));
                                                                    transform_preview_status_is_error.set(true);
                                                                }
                                                            }
                                                        }
                                                        Err(e) => {
                                                            transform_preview_status.set(format!("AI suggestion rejected: {e}"));
                                                            transform_preview_status_is_error.set(true);
                                                        }
                                                    },
                                                    Err(e) => {
                                                        transform_preview_status.set(format!("AI suggest failed: {e}"));
                                                        transform_preview_status_is_error.set(true);
                                                    }
                                                }
                                            }
                                            Err(e) => {
                                                transform_preview_status.set(e.to_string());
                                                transform_preview_status_is_error.set(true);
                                            }
                                        }
                                        ai_busy.set(false);
                                    },
                                    if ai_busy() { "Suggesting…" } else { "Suggest GREL (AI)" }
                                }
                            }
                            details { style: "position: relative; margin-left: auto;",
                                summary { class: "refiners-chip", style: "list-style: none;", "GREL help ▾" }
                                div { style: "position: absolute; top: calc(100% + 4px); right: 0; z-index: 40; width: 460px; max-width: 90vw; max-height: 320px; overflow-y: auto; background: var(--surface); color: var(--text); border: 1px solid var(--border); border-radius: 6px; padding: 10px; box-shadow: 0 6px 20px rgba(0,0,0,0.2);",
                                    pre { style: "margin: 0; font-family: ui-monospace, monospace; font-size: 0.72rem; white-space: pre-wrap; line-height: 1.4;", "{state::grel_reference_text()}" }
                                }
                            }
                        }
                        if let Err(msg) = &live_grel_syntax {
                            p { style: "margin: 0 0 6px; font-size: 0.78rem; color: #b00020;", "{msg}" }
                        } else {
                            p { style: "margin: 0 0 6px; font-size: 0.78rem; color: #067d06;", "No syntax error." }
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Column:" }
                            select {
                                aria_label: "Transform column",
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(i) = evt.value().parse::<usize>() {
                                        transform_col.set(i);
                                    }
                                },
                                {transform_options.into_iter()}
                            }
                            label { r#for: "transform-expr", "Expression:" }
                            input {
                                id: "transform-expr",
                                r#type: "text",
                                style: "flex:1; min-width: 200px; font-family: ui-monospace, monospace;",
                                placeholder: "e.g. value, rowIndex, cells.dept (Up/Down for history)",
                                value: "{expr}",
                                oninput: move |evt| {
                                    expr_history.write().reset_cursor();
                                    let next_expr = evt.value();
                                    expr.set(next_expr.clone());
                                    let col = transform_col();
                                    let policy = on_error();
                                    let g = grid.read();
                                    let filter = view_state().filter;
                                    let res = match filter {
                                        Some(filter) => state::preview_facet_filter_transform(
                                            &g,
                                            &filter,
                                            col,
                                            &next_expr,
                                            policy,
                                            state::TRANSFORM_PREVIEW_LIMIT,
                                        ),
                                        None => state::preview_transform(
                                            &g,
                                            col,
                                            &next_expr,
                                            policy,
                                            state::TRANSFORM_PREVIEW_LIMIT,
                                        ),
                                    };
                                    match res {
                                        Ok(rows) => {
                                            let shown = rows.len();
                                            transform_preview_rows.set(rows);
                                            transform_preview_status.set(format!(
                                                "live preview (non-mutating) — first {shown} rows; nothing applied"
                                            ));
                                            transform_preview_status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            transform_preview_rows.set(Vec::new());
                                            transform_preview_status.set(format!("preview failed: {e}"));
                                            transform_preview_status_is_error.set(true);
                                        }
                                    }
                                },
                                onkeydown: move |evt| {
                                    match evt.key() {
                                        Key::ArrowUp => {
                                            if let Some(prev) = expr_history.write().prev(&expr()) {
                                                expr.set(prev);
                                            }
                                        }
                                        Key::ArrowDown => {
                                            if let Some(next) = expr_history.write().next() {
                                                expr.set(next);
                                            }
                                        }
                                        _ => {}
                                    }
                                },
                            }
                            label { "On error:" }
                            select {
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Some(policy) = state::on_error_from_label(&evt.value()) {
                                        on_error.set(policy);
                                    }
                                },
                                {on_error_options.into_iter()}
                            }
                            // Live preview (parity §1.4): shows the first
                            // rows as before/after pairs without mutating
                            // the grid or recording history. Honors the
                            // selected on-error policy, so it fails
                            // exactly where Apply would.
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                onclick: move |_| {
                                    let col = transform_col();
                                    let expression = expr();
                                    let policy = on_error();
                                    let g = grid.read();
                                    let filter = view_state().filter;
                                    let total = match &filter {
                                        Some(filter) => state::matching_view_rows(
                                            &g,
                                            &state::facet_filter_selection(filter),
                                        )
                                        .map(|rows| rows.len())
                                        .unwrap_or(g.len()),
                                        None => g.len(),
                                    };
                                    let result = match filter {
                                        Some(filter) => state::preview_facet_filter_transform(
                                            &g,
                                            &filter,
                                            col,
                                            &expression,
                                            policy,
                                            state::TRANSFORM_PREVIEW_LIMIT,
                                        ),
                                        None => state::preview_transform(
                                            &g,
                                            col,
                                            &expression,
                                            policy,
                                            state::TRANSFORM_PREVIEW_LIMIT,
                                        ),
                                    };
                                    match result {
                                        Ok(rows) => {
                                            let shown = rows.len();
                                            let col_name = g
                                                .column_model()
                                                .names()
                                                .get(col)
                                                .cloned()
                                                .unwrap_or_default();
                                            transform_preview_rows.set(rows);
                                            transform_preview_status.set(format!(
                                                "preview (non-mutating) — first {shown} of {total} rows in column '{col_name}'; nothing applied"
                                            ));
                                            transform_preview_status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            transform_preview_rows.set(Vec::new());
                                            transform_preview_status
                                                .set(format!("preview failed: {e}"));
                                            transform_preview_status_is_error.set(true);
                                        }
                                    }
                                },
                                "Preview"
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                onclick: move |_| {
                                    let col = transform_col();
                                    let expression = expr();
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    let filter = view_state().filter;
                                    let filtered = filter.is_some();
                                    let result = match filter {
                                        Some(filter) => state::apply_facet_filter_transform(
                                            &mut g,
                                            &mut h,
                                            &filter,
                                            col,
                                            &expression,
                                            on_error(),
                                        ),
                                        None => state::apply_transform(
                                            &mut g,
                                            &mut h,
                                            col,
                                            &expression,
                                            on_error(),
                                        ),
                                    };
                                    match result {
                                        Ok(n) => {
                                            // Remember the expression for the
                                            // "show the code" panel (the
                                            // recorded operation does not store
                                            // expressions).
                                            let col_name = g
                                                .column_model()
                                                .names()
                                                .get(col)
                                                .cloned()
                                                .unwrap_or_default();
                                            last_expression.set(Some((
                                                if filtered {
                                                    format!("filtered transform on column '{col_name}'")
                                                } else {
                                                    format!("transform on column '{col_name}'")
                                                },
                                                expression.clone(),
                                            )));
                                            expr_history.write().push(&expression);
                                            // Show the first few resulting values in the current view.
                                            let row_indices = state::grid_view_row_indices(&g, &view_state())
                                                .unwrap_or_else(|_| (0..g.len()).collect());
                                            let preview = row_indices
                                                .iter()
                                                .take(5)
                                                .map(|&r| {
                                                    g.row(r)
                                                        .ok()
                                                        .and_then(|row| row.get(col))
                                                        .map(|c| c.value().to_string())
                                                        .unwrap_or_default()
                                                })
                                                .collect::<Vec<_>>()
                                                .join(", ");
                                            transform_preview.set(format!(
                                                "first resulting values: [{preview}]"
                                            ));
                                            // The applied transform
                                            // invalidates any preview
                                            // snapshot.
                                            transform_preview_rows.set(Vec::new());
                                            transform_preview_status.set(String::new());
                                            status.set(format!(
                                                "applied transform to {n} cell(s) in column {col}"
                                            ));
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            transform_preview.set(String::new());
                                            status.set(format!("transform failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                },
                                "Apply"
                            }
                        }
                        // ---- live transform preview region (parity
                        // §1.4): renders inside the already-gated
                        // transform panel, so it inherits that gate ----
                        if has_preview_status {
                        div { style: "border: 1px solid #ddd; border-radius: 4px; padding: 6px; margin: 6px 0; background: #f8f8f8;",
                            p { style: "{preview_status_style}", "{preview_status_text}" }
                            if has_preview_rows {
                                div { style: "font-family: ui-monospace, monospace; font-size: 0.8rem;",
                                    div { style: "color: #666;", "row | before → after" }
                                    {preview_row_elements.into_iter()}
                                }
                            }
                        }
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Common transforms:" }
                            {common_transform_buttons.into_iter()}
                        }
                        p { style: "{HINT_STYLE}", "{transform_preview}" }
                    }
                    }
                    // ---- column operations (below the transform bar) ----
                    if column_operations_visible && main_tab() == state::MainTab::Transform {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Add column evaluates the expression on the selected column and inserts it after — undoable", "Column operations" }
                        div { style: "{BAR_STYLE}",
                            label { "Column:" }
                            select {
                                aria_label: "Column operations target column",
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(i) = evt.value().parse::<usize>() {
                                        col_op_col.set(i);
                                    }
                                },
                                {col_op_options.into_iter()}
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: move_left_disabled,
                                onclick: move |_| {
                                    let index = col_op_col();
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    match state::move_column_by(&mut g, &mut h, index, -1) {
                                        Ok(to) => {
                                            view_state.set(state::GridViewState::default());
                                            col_op_col.set(to);
                                            clusters.set(Vec::new());
                                            cluster_ran.set(false);
                                            recon_facets.set(None);
                                            status.set(format!("moved column to index {to}"));
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("move failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                },
                                "Move left"
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: move_right_disabled,
                                onclick: move |_| {
                                    let index = col_op_col();
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    match state::move_column_by(&mut g, &mut h, index, 1) {
                                        Ok(to) => {
                                            view_state.set(state::GridViewState::default());
                                            col_op_col.set(to);
                                            clusters.set(Vec::new());
                                            cluster_ran.set(false);
                                            recon_facets.set(None);
                                            status.set(format!("moved column to index {to}"));
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("move failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                },
                                "Move right"
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: remove_disabled,
                                onclick: move |_| {
                                    let index = col_op_col();
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    match state::remove_column_at(&mut g, &mut h, index) {
                                        Ok(()) => {
                                            view_state.set(state::GridViewState::default());
                                            // Clamp every column selector into
                                            // the new width and drop stale
                                            // cluster results.
                                            let w = g.column_model().len();
                                            if facet_col() >= w { facet_col.set(w - 1); }
                                            if transform_col() >= w { transform_col.set(w - 1); }
                                            if cluster_col() >= w { cluster_col.set(w - 1); }
                                            if col_op_col() >= w { col_op_col.set(w - 1); }
                                            clusters.set(Vec::new());
                                            cluster_ran.set(false);
                                            recon_facets.set(None);
                                            status.set(format!("removed column {index}"));
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("remove failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                },
                                "Remove column"
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Add based on this column — name:" }
                            input {
                                r#type: "text",
                                style: "{BUTTON_STYLE}",
                                value: "{new_col_name}",
                                oninput: move |evt| new_col_name.set(evt.value()),
                            }
                            label { "Expression:" }
                            input {
                                r#type: "text",
                                style: "flex:1; min-width: 160px; font-family: ui-monospace, monospace;",
                                value: "{new_col_expr}",
                                oninput: move |evt| new_col_expr.set(evt.value()),
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                onclick: move |_| {
                                    let source = col_op_col();
                                    let name = new_col_name();
                                    let expr = new_col_expr();
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    match state::add_column_based_on(&mut g, &mut h, source, &name, &expr, on_error()) {
                                        Ok(index) => {
                                            view_state.set(state::GridViewState::default());
                                            // Remember the expression for the
                                            // "show the code" panel.
                                            let source_name = g
                                                .column_model()
                                                .names()
                                                .get(source)
                                                .cloned()
                                                .unwrap_or_default();
                                            last_expression.set(Some((
                                                format!(
                                                    "add column '{name}' based on column '{source_name}'"
                                                ),
                                                expr.clone(),
                                            )));
                                            col_op_col.set(index);
                                            clusters.set(Vec::new());
                                            cluster_ran.set(false);
                                            recon_facets.set(None);
                                            status.set(format!("added column '{name}' at index {index}"));
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("add column failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                },
                                "Add column"
                            }
                        }
                        div { style: "{BAR_STYLE} align-items: flex-start;",
                            label { "All column names (one per line):" }
                            textarea {
                                style: "flex:1; min-width: 220px; height: 76px; font-family: ui-monospace, monospace;",
                                value: "{bulk_column_names}",
                                oninput: move |evt| bulk_column_names.set(evt.value()),
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                onclick: move |_| {
                                    bulk_column_names.set(grid.read().column_model().names().join("\n"));
                                },
                                "Load current names"
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                onclick: move |_| {
                                    let width = grid.read().column_model().len();
                                    let names = match state::parse_bulk_column_names(&bulk_column_names(), width) {
                                        Ok(names) => names,
                                        Err(e) => {
                                            status.set(format!("bulk rename failed: {e}"));
                                            status_is_error.set(true);
                                            return;
                                        }
                                    };
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    let old_names = g.column_model().names().to_vec();
                                    match state::rename_columns(&mut g, &mut h, &names) {
                                        Ok(changed) => {
                                            let new_names = g.column_model().names().to_vec();
                                            let migrated = state::migrate_facet_value_labels(
                                                &facet_value_labels(),
                                                &old_names,
                                                &new_names,
                                            );
                                            facet_value_labels.set(migrated);
                                            bulk_column_names.set(new_names.join("\n"));
                                            clusters.set(Vec::new());
                                            cluster_ran.set(false);
                                            recon_facets.set(None);
                                            status.set(format!("renamed {changed} column(s) as one undoable operation"));
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("bulk rename failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                },
                                "Apply bulk rename"
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                onclick: move |_| {
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    let old_names = g.column_model().names().to_vec();
                                    match state::clean_column_names(&mut g, &mut h) {
                                        Ok(changed) => {
                                            let new_names = g.column_model().names().to_vec();
                                            let migrated = state::migrate_facet_value_labels(
                                                &facet_value_labels(),
                                                &old_names,
                                                &new_names,
                                            );
                                            facet_value_labels.set(migrated);
                                            bulk_column_names.set(new_names.join("\n"));
                                            clusters.set(Vec::new());
                                            cluster_ran.set(false);
                                            recon_facets.set(None);
                                            status.set(format!("cleaned {changed} column name(s) as one undoable operation"));
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("clean column names failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                },
                                "Clean column names"
                            }
                        }
                    }
                    }
                    if protection_visible && main_tab() == state::MainTab::Protect {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Reduces disclosure risk but does not guarantee anonymity — review exports and clear history before sharing", "Data protection (runs locally)" }
                        div { style: "{BAR_STYLE}",
                            label { "Column:" }
                            select {
                                aria_label: "Data protection column",
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(index) = evt.value().parse::<usize>() {
                                        protection_col.set(index);
                                    }
                                },
                                {protection_col_options.into_iter()}
                            }
                            label { "Action:" }
                            select {
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Some(action) = state::ProtectionActionKind::from_label(&evt.value()) {
                                        protection_action.set(action);
                                        let (first, second) = match action {
                                            state::ProtectionActionKind::Mask => ("0", "0"),
                                            state::ProtectionActionKind::RandomString => ("12", ""),
                                            state::ProtectionActionKind::RandomNumber => ("0", "1"),
                                            _ => ("", ""),
                                        };
                                        protection_first_parameter.set(first.to_string());
                                        protection_second_parameter.set(second.to_string());
                                    }
                                },
                                {protection_action_options.into_iter()}
                            }
                        }
                        if !protection_first_label.is_empty() {
                            div { style: "{BAR_STYLE}",
                                label { "{protection_first_label}" }
                                input {
                                    r#type: "text",
                                    style: "{BUTTON_STYLE} width: 100px;",
                                    value: "{protection_first_parameter}",
                                    oninput: move |evt| protection_first_parameter.set(evt.value()),
                                }
                                if !protection_second_label.is_empty() {
                                    label { "{protection_second_label}" }
                                    input {
                                        r#type: "text",
                                        style: "{BUTTON_STYLE} width: 100px;",
                                        value: "{protection_second_parameter}",
                                        oninput: move |evt| protection_second_parameter.set(evt.value()),
                                    }
                                }
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            label {
                                input {
                                    r#type: "checkbox",
                                    checked: protection_suppression(),
                                    oninput: move |evt| protection_suppression.set(evt.checked()),
                                }
                                " Enable small-group suppression"
                            }
                            if protection_suppression() {
                                label { "Columns (0-based, comma-separated):" }
                                input {
                                    r#type: "text",
                                    style: "{BUTTON_STYLE} width: 130px;",
                                    placeholder: "0,2,3",
                                    value: "{protection_suppression_columns}",
                                    oninput: move |evt| protection_suppression_columns.set(evt.value()),
                                }
                                label { "Threshold:" }
                                input {
                                    r#type: "number",
                                    min: "2",
                                    style: "{BUTTON_STYLE} width: 70px;",
                                    value: "{protection_threshold}",
                                    oninput: move |evt| protection_threshold.set(evt.value()),
                                }
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            label {
                                input {
                                    r#type: "checkbox",
                                    checked: protection_seal_history(),
                                    oninput: move |evt| protection_seal_history.set(evt.checked()),
                                }
                                " Clear undo/redo history after applying (irreversible)"
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                onclick: move |_| {
                                    if protection_seal_history() {
                                        let confirmed = web_sys::window()
                                            .and_then(|window| window.confirm_with_message(
                                                "Apply data protection and permanently clear all undo/redo history? Original values in history will be discarded; this cannot be undone.",
                                            ).ok())
                                            .unwrap_or(false);
                                        if !confirmed {
                                            protection_status.set("protection cancelled; the grid and history are unchanged".to_string());
                                            protection_status_is_error.set(false);
                                            return;
                                        }
                                    }
                                    let column = state::clamp_column_index(
                                        protection_col(),
                                        grid.read().column_model().len(),
                                    );
                                    protection_col.set(column);
                                    let policy = {
                                        let snapshot = grid.read();
                                        match state::build_protection_policy(
                                            &snapshot,
                                            column,
                                            protection_action(),
                                            &protection_first_parameter(),
                                            &protection_second_parameter(),
                                            protection_suppression(),
                                            &protection_suppression_columns(),
                                            &protection_threshold(),
                                        ) {
                                            Ok(policy) => policy,
                                            Err(error) => {
                                                protection_status.set(format!("invalid protection policy: {error}"));
                                                protection_status_is_error.set(true);
                                                return;
                                            }
                                        }
                                    };
                                    let seal_history = protection_seal_history();
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    match state::apply_protection(
                                        &mut g,
                                        &mut h,
                                        protection_mapping(),
                                        &policy,
                                        seal_history,
                                    ) {
                                        Ok((report, mapping)) => {
                                            protection_mapping.set(mapping);
                                            view_state.set(state::GridViewState::default());
                                            clusters.set(Vec::new());
                                            cluster_ran.set(false);
                                            recon_facets.set(None);
                                            search_hits.set(Vec::new());
                                            sql_result.set(None);
                                            protection_status.set(format!(
                                                "changed {} cell(s); suppressed {} row(s); pseudonymized {} value(s); shuffled {} column(s){}",
                                                report.changed_cells,
                                                report.suppressed_rows,
                                                report.pseudonymized_values,
                                                report.shuffled_columns,
                                                if seal_history { "; history cleared" } else { "" },
                                            ));
                                            protection_status_is_error.set(false);
                                        }
                                        Err(error) => {
                                            protection_status.set(format!("protection failed: {error}"));
                                            protection_status_is_error.set(true);
                                        }
                                    }
                                },
                                "Apply protection"
                            }
                        }
                        p { style: "{protection_status_style} white-space: pre-wrap;", "{protection_status}" }
                    }
                    }
                    if ai_visible && main_tab() == state::MainTab::Ai {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Off by default; remote AI requires HTTPS, an exact-host allowlist, and explicit risk acceptance. Replies never execute operations", "AI chat (opt-in, suggestions only)" }
                        div { style: "{BAR_STYLE}",
                            label {
                                input {
                                    r#type: "checkbox",
                                    checked: ai_enabled(),
                                    disabled: ai_busy(),
                                    oninput: move |evt| {
                                        ai_enabled.set(evt.checked());
                                        ai_messages.set(Vec::new());
                                        ai_input.set(String::new());
                                        ai_status.set(if evt.checked() {
                                            "AI enabled for this tab; local loopback is preferred".to_string()
                                        } else {
                                            "AI is off; no requests will be sent".to_string()
                                        });
                                        ai_status_is_error.set(false);
                                    },
                                }
                                " Enable AI in this tab"
                            }
                            label { "Provider:" }
                            select {
                                style: "{BUTTON_STYLE}",
                                disabled: ai_busy(),
                                onchange: move |evt| {
                                    if let Some(provider) = refiners_core::ai_client::AiProvider::parse(&evt.value()) {
                                        ai_provider.set(provider);
                                        ai_endpoint.set(match provider {
                                            refiners_core::ai_client::AiProvider::Local => "http://127.0.0.1:8081",
                                            refiners_core::ai_client::AiProvider::Remote => "https://",
                                        }.to_string());
                                        ai_allow_host.set(String::new());
                                        ai_remote_risk.set(false);
                                        ai_messages.set(Vec::new());
                                        ai_input.set(String::new());
                                        ai_status.set("provider changed; chat history cleared".to_string());
                                        ai_status_is_error.set(false);
                                    }
                                },
                                option { value: "local", selected: ai_provider() == refiners_core::ai_client::AiProvider::Local, "Local llama.cpp (preferred)" }
                                option { value: "remote", selected: ai_provider() == refiners_core::ai_client::AiProvider::Remote, "Remote (caution required)" }
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Endpoint:" }
                            input {
                                r#type: "text",
                                style: "flex:1; min-width: 240px; font-family: ui-monospace, monospace;",
                                disabled: ai_busy(),
                                value: "{ai_endpoint}",
                                onchange: move |evt| {
                                    ai_endpoint.set(evt.value());
                                    ai_remote_risk.set(false);
                                    ai_messages.set(Vec::new());
                                    ai_input.set(String::new());
                                    ai_status.set("endpoint changed; chat history and remote acknowledgement cleared".to_string());
                                    ai_status_is_error.set(false);
                                },
                            }
                            label { "Model:" }
                            input {
                                r#type: "text",
                                style: "{BUTTON_STYLE} width: 130px;",
                                disabled: ai_busy(),
                                value: "{ai_model}",
                                oninput: move |evt| ai_model.set(evt.value()),
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            label { "API key (session only):" }
                            input {
                                r#type: "password",
                                autocomplete: "off",
                                style: "flex:1; min-width: 180px;",
                                disabled: ai_busy(),
                                value: "{ai_api_key}",
                                oninput: move |evt| ai_api_key.set(evt.value()),
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: ai_busy(),
                                onclick: move |_| {
                                    ai_api_key.set(String::new());
                                    ai_status.set("API key forgotten".to_string());
                                    ai_status_is_error.set(false);
                                },
                                "Forget key"
                            }
                        }
                        if ai_provider() == refiners_core::ai_client::AiProvider::Remote {
                            div { style: "{BAR_STYLE}",
                                label { "Exact allowed host:" }
                                input {
                                    r#type: "text",
                                    style: "{BUTTON_STYLE} width: 180px;",
                                    placeholder: "api.example.com",
                                    disabled: ai_busy(),
                                    value: "{ai_allow_host}",
                                    oninput: move |evt| ai_allow_host.set(evt.value()),
                                }
                                label {
                                    input {
                                        r#type: "checkbox",
                                        checked: ai_remote_risk(),
                                        disabled: ai_busy(),
                                        oninput: move |evt| ai_remote_risk.set(evt.checked()),
                                    }
                                    " I accept that the remote provider may retain or review prompts"
                                }
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            textarea {
                                style: "flex:1; min-width: 280px; min-height: 72px;",
                                placeholder: "Ask for a deterministic cleaning suggestion; do not paste personal data or credentials",
                                disabled: ai_busy(),
                                value: "{ai_input}",
                                oninput: move |evt| ai_input.set(evt.value()),
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: ai_busy(),
                                onclick: move |_| async move {
                                    ai_busy.set(true);
                                    let content = ai_input().trim().to_string();
                                    if content.is_empty() {
                                        ai_status.set("enter a message before sending".to_string());
                                        ai_status_is_error.set(true);
                                        ai_busy.set(false);
                                        return;
                                    }
                                    let api_key = match ai_api_key() {
                                        key if key.is_empty() => None,
                                        key => Some(key),
                                    };
                                    let settings = refiners_core::ai_client::AiSettings {
                                        enabled: ai_enabled(),
                                        provider: ai_provider(),
                                        endpoint: ai_endpoint(),
                                        model: ai_model(),
                                        api_key,
                                        allow_host: ai_allow_host(),
                                        remote_risk_accepted: ai_remote_risk(),
                                    };
                                    let settings = match settings.validate() {
                                        Ok(settings) => settings,
                                        Err(error) => {
                                            ai_status.set(error.to_string());
                                            ai_status_is_error.set(true);
                                            ai_busy.set(false);
                                            return;
                                        }
                                    };
                                    let mut messages = ai_messages();
                                    messages.push(refiners_core::ai_client::AiChatMessage::user(content));
                                    match refiners_web::ai_transport::chat(&settings, &messages).await {
                                        Ok(reply) => {
                                            let refiners_core::ai_client::AiChatReply {
                                                content,
                                                provider,
                                                caution,
                                            } = reply;
                                            messages.push(refiners_core::ai_client::AiChatMessage::assistant(content));
                                            ai_messages.set(messages);
                                            ai_input.set(String::new());
                                            ai_status.set(format!(
                                                "{} reply received; review the suggestion before applying it{}",
                                                provider.as_str(),
                                                if caution.is_some() { " — remote prompt may be retained or reviewed" } else { "" },
                                            ));
                                            ai_status_is_error.set(false);
                                        }
                                        Err(error) => {
                                            ai_status.set(format!("AI request failed: {error}"));
                                            ai_status_is_error.set(true);
                                        }
                                    }
                                    ai_busy.set(false);
                                },
                                if ai_busy() { "Waiting…" } else { "Send message" }
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: ai_busy(),
                                onclick: move |_| {
                                    ai_messages.set(Vec::new());
                                    ai_input.set(String::new());
                                    ai_status.set("chat history cleared".to_string());
                                    ai_status_is_error.set(false);
                                },
                                "Clear chat"
                            }
                        }
                        div { style: "max-height: 320px; overflow-y: auto;",
                            {ai_message_rows.into_iter()}
                        }
                        p { style: "{ai_status_style} white-space: pre-wrap;", "{ai_status}" }
                    }
                    }
                    // ---- fetch-URL column addition (#2257) ----
                    if fetch_urls_visible && main_tab() == state::MainTab::Reconcile {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Fetches each row's URL in the browser (CORS-limited); headers stay in this tab's memory; undoable", "Fetch URLs (add column)" }
                        div { style: "{BAR_STYLE}",
                            label { "Base column:" }
                            select {
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(i) = evt.value().parse::<usize>() {
                                        fetch_base_col.set(i);
                                    }
                                },
                                {fetch_base_col_options.into_iter()}
                            }
                            label { "New column:" }
                            input {
                                r#type: "text",
                                style: "{BUTTON_STYLE}",
                                value: "{fetch_column_name}",
                                oninput: move |evt| fetch_column_name.set(evt.value()),
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Session headers (one Name: value per line):" }
                            textarea {
                                style: "flex:1; min-width: 260px; min-height: 48px; font-family: ui-monospace, monospace;",
                                rows: 2,
                                placeholder: "Authorization: Bearer …",
                                value: "{fetch_headers}",
                                oninput: move |evt| fetch_headers.set(evt.value()),
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            label { "URL expression (GREL):" }
                            input {
                                r#type: "text",
                                style: "flex:1; min-width: 160px; font-family: ui-monospace, monospace;",
                                value: "{fetch_expression}",
                                oninput: move |evt| fetch_expression.set(evt.value()),
                            }
                            label { "On error:" }
                            {fetch_on_error_options.into_iter()}
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: fetch_busy(),
                                onclick: move |_| {
                                    // Clone in the FnMut body, before the
                                    // async block (the same E0507 guard as
                                    // the other async handlers).
                                    let snapshot = grid.read().clone();
                                    async move {
                                        fetch_busy.set(true);
                                        let headers = match refiners_core::parse_session_headers(&fetch_headers()) {
                                            Ok(headers) => headers,
                                            Err(e) => {
                                                fetch_status.set(format!("invalid headers: {e}"));
                                                fetch_status_is_error.set(true);
                                                fetch_busy.set(false);
                                                return;
                                            }
                                        };
                                        fetch_status.set("planning fetches…".to_string());
                                        fetch_status_is_error.set(false);
                                        let base = state::clamp_column_index(
                                            fetch_base_col(),
                                            snapshot.column_model().len(),
                                        );
                                        let name = fetch_column_name();
                                        let expr = fetch_expression();
                                        let on_error = fetch_on_error();
                                        let result: Result<
                                            (
                                                refiners_core::Operation,
                                                refiners_core::FetchReport,
                                                usize,
                                            ),
                                            String,
                                        > = async {
                                            let planned = refiners_core::plan_url_fetches(
                                                &snapshot,
                                                base,
                                                &expr,
                                                None,
                                            )
                                            .map_err(|e| e.to_string())?;
                                            let transport =
                                                refiners_web::fetch_transport::UrlFetchTransport::new()
                                                    .map_err(|e| e.message)?;
                                            let options = state::fetch_url_options_with_headers(on_error, headers);
                                            let report =
                                                refiners_core::fetch_url_values(
                                                    &transport,
                                                    &planned,
                                                    &options,
                                                )
                                                .await;
                                            let op = state::build_fetch_add_column(
                                                &snapshot, base, &name, &report,
                                            )?;
                                            Ok((op, report, planned.len()))
                                        }
                                        .await;
                                        match result {
                                            Ok((op, report, planned)) => {
                                                let summary =
                                                    state::fetch_report_status(&report, planned);
                                                let mut g = grid.write();
                                                let mut h = history.write();
                                                match h.execute(op, &mut g) {
                                                    Ok(()) => {
                                                        view_state.set(state::GridViewState::default());
                                                        fetch_status.set(format!(
                                                            "added column — {summary} (undoable via the header buttons)"
                                                        ));
                                                        fetch_status_is_error
                                                            .set(report.failed > 0);
                                                    }
                                                    Err(e) => {
                                                        fetch_status.set(format!(
                                                            "applying the column failed: {e}"
                                                        ));
                                                        fetch_status_is_error.set(true);
                                                    }
                                                }
                                            }
                                            Err(e) => {
                                                fetch_status
                                                    .set(format!("fetch-URL failed: {e}"));
                                                fetch_status_is_error.set(true);
                                            }
                                        }
                                        fetch_busy.set(false);
                                    }
                                },
                                "Fetch and add column"
                            }
                        }
                        p { style: "{fetch_status_style}", "{fetch_status}" }
                    }
                    }
                    // ---- search (#213 + engine numeric range) ----
                    if search_visible && main_tab() == state::MainTab::Search {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Literal or regex, case-insensitive; all columns or a selected column; click a hit to focus its cell", "Search" }
                        div { style: "{BAR_STYLE}",
                            label {
                                input {
                                    r#type: "checkbox",
                                    checked: search_numeric(),
                                    oninput: move |evt| search_numeric.set(evt.checked()),
                                }
                                " Numeric range"
                            }
                            if !search_numeric() {
                                label { r#for: "search-column", "Column:" }
                                select {
                                    id: "search-column",
                                    style: "{BUTTON_STYLE}",
                                    onchange: move |evt| {
                                        let v = evt.value();
                                        search_col.set(if v == "all" {
                                            None
                                        } else {
                                            v.parse::<usize>().ok()
                                        });
                                    },
                                    option { value: "all", selected: search_col().is_none(), "All columns" }
                                    for (idx, col_name) in grid_snapshot.column_model().names().iter().enumerate() {
                                        option {
                                            key: "{idx}",
                                            value: "{idx}",
                                            selected: search_col() == Some(idx),
                                            "{col_name}"
                                        }
                                    }
                                }
                                label {
                                    input {
                                        r#type: "checkbox",
                                        checked: search_regex(),
                                        oninput: move |evt| search_regex.set(evt.checked()),
                                    }
                                    " Regex"
                                }
                                label { r#for: "search-query", "Query:" }
                                input {
                                    id: "search-query",
                                    r#type: "text",
                                    style: "flex:1; min-width: 140px;",
                                    value: "{search_query}",
                                    oninput: move |evt| search_query.set(evt.value()),
                                }
                            } else {
                                label { "Lo:" }
                                input {
                                    r#type: "text",
                                    style: "{BUTTON_STYLE} width: 90px;",
                                    value: "{search_lo}",
                                    oninput: move |evt| search_lo.set(evt.value()),
                                }
                                label { "Hi:" }
                                input {
                                    r#type: "text",
                                    style: "{BUTTON_STYLE} width: 90px;",
                                    value: "{search_hi}",
                                    oninput: move |evt| search_hi.set(evt.value()),
                                }
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: search_busy(),
                                onclick: move |_| {
                                    // Clone in the FnMut body, before the
                                    // async block (E0507 guard).
                                    let snapshot = grid.read().clone();
                                    async move {
                                        search_busy.set(true);
                                        search_status.set("searching…".to_string());
                                        search_status_is_error.set(false);
                                        let numeric = search_numeric();
                                        let column_count =
                                            snapshot.column_model().len();
                                        let result: Result<
                                            Vec<crate::duckdb::SearchHit>,
                                            String,
                                        > = async {
                                            if numeric {
                                                let lo = state::parse_numeric_bound(
                                                    &search_lo(),
                                                )?;
                                                let hi = state::parse_numeric_bound(
                                                    &search_hi(),
                                                )?;
                                                if !duckdb_available() {
                                                    // No-DuckDB fallback: the
                                                    // core scan (GREL toNumber
                                                    // coercion; see
                                                    // core_numeric_range_hits'
                                                    // docs for the semantic
                                                    // differences vs the
                                                    // engine path).
                                                    return state::core_numeric_range_hits(
                                                        &snapshot, lo, hi,
                                                    );
                                                }
                                                crate::duckdb::load_grid_batched(
                                                    &snapshot,
                                                    "refine_search",
                                                )
                                                .await
                                                .map_err(|e| e.to_string())?;
                                                let json = crate::duckdb::numeric_range_search_json(
                                                    "refine_search",
                                                    column_count,
                                                    lo,
                                                    hi,
                                                )
                                                .await
                                                .map_err(|e| e.to_string())?;
                                                crate::duckdb::parse_search_results(&json)
                                                    .map_err(|e| e.to_string())
                                            } else {
                                                let query = search_query();
                                                let query = query.trim();
                                                if query.is_empty() {
                                                    return Err(
                                                        "enter a search query".to_string()
                                                    );
                                                }
                                                let selected_col = search_col()
                                                    .filter(|&c| c < column_count);
                                                let use_regex = search_regex();
                                                if selected_col.is_some() || use_regex {
                                                    state::core_search_hits_filtered(
                                                        &snapshot,
                                                        query,
                                                        selected_col,
                                                        use_regex,
                                                    )
                                                } else if duckdb_available() {
                                                    crate::duckdb::load_grid_batched(
                                                        &snapshot,
                                                        "refine_search",
                                                    )
                                                    .await
                                                    .map_err(|e| e.to_string())?;
                                                    let json = crate::duckdb::cross_column_search_json(
                                                        "refine_search",
                                                        column_count,
                                                        query,
                                                    )
                                                    .await
                                                    .map_err(|e| e.to_string())?;
                                                    crate::duckdb::parse_search_results(&json)
                                                        .map_err(|e| e.to_string())
                                                } else {
                                                    // No-DuckDB fallback: the
                                                    // core cross-column search
                                                    // (same triple shape).
                                                    Ok(state::core_search_hits(
                                                        &snapshot, query,
                                                    ))
                                                }
                                            }
                                        }
                                        .await;
                                        match result {
                                            Ok(hits) => {
                                                let n = hits.len();
                                                search_hits.set(hits);
                                                search_status.set(format!(
                                                    "{n} hit{}",
                                                    if n == 1 { "" } else { "s" }
                                                ));
                                                search_status_is_error.set(false);
                                            }
                                            Err(e) => {
                                                search_hits.set(Vec::new());
                                                search_status
                                                    .set(format!("search failed: {e}"));
                                                search_status_is_error.set(true);
                                            }
                                        }
                                        search_busy.set(false);
                                    }
                                },
                                "Search"
                            }
                        }
                        {search_hit_rows.into_iter()}
                        if !search_truncated_note.is_empty() {
                            p { style: "{HINT_STYLE}", "{search_truncated_note}" }
                        }
                        p {
                            style: "{search_status_style}",
                            role: if search_status_is_error() { "alert" } else { "status" },
                            aria_live: if search_status_is_error() { "assertive" } else { "polite" },
                            "{search_status}"
                        }
                    }
                    }
                    // ---- SQL panel: queries and edits over the
                    // grid's DuckDB table. Persona-gated
                    // (inner indentation left
                    // unchanged to keep the gating diff minimal) ----
                    if sql_panel_visible && main_tab() == state::MainTab::Sql {
                    div { style: "{PANEL_STYLE}",
                        h3 {
                            title: "Run SELECT/WITH/EXPLAIN/DESCRIBE queries or UPDATE/DELETE/INSERT/ALTER edits against refine_sql_named",
                            "SQL"
                        }
                        div { style: "{BAR_STYLE}",
                            label { "SQL:" }
                            input {
                                r#type: "text",
                                aria_label: "SQL query",
                                style: "flex:1; min-width: 200px; font-family: ui-monospace, monospace;",
                                placeholder: "SELECT * FROM refine_sql_named LIMIT 10  |  UPDATE refine_sql_named SET col = 'val' WHERE ...",
                                value: "{sql_query}",
                                oninput: move |evt| sql_query.set(evt.value()),
                            }
                            button {
                                class: "refiners-btn-primary",
                                style: "{APP_BUTTON_STYLE}",
                                disabled: sql_busy(),
                                title: "Run SELECT/WITH/EXPLAIN/DESCRIBE query or apply UPDATE/DELETE/INSERT/ALTER directly to the grid",
                                onclick: move |_| {
                                    // Clone in the FnMut body, before the
                                    // async block (E0507 guard).
                                    let snapshot = grid.read().clone();
                                    async move {
                                        sql_busy.set(true);
                                        sql_status.set("running…".to_string());
                                        sql_status_is_error.set(false);
                                        enum SqlRunOutcome {
                                            ReadOnly {
                                                table: state::SqlResultTable,
                                                tabular_json: Option<String>,
                                            },
                                            Mutated {
                                                apply: state::SqlGridApply,
                                                preview: state::SqlResultTable,
                                            },
                                        }
                                        let result: Result<SqlRunOutcome, String> = async {
                                            let sql = sql_query();
                                            let sql = sql.trim();
                                            if sql.is_empty() {
                                                return Err("enter a SQL statement".to_string());
                                            }
                                            let kind = state::classify_sql(sql)?;
                                            if !duckdb_available() {
                                                return Err(
                                                    "the SQL panel needs the DuckDB engine, which is unavailable"
                                                        .to_string(),
                                                );
                                            }
                                            crate::duckdb::load_grid_batched(
                                                &snapshot,
                                                state::SQL_PANEL_TABLE,
                                            )
                                            .await
                                            .map_err(|e| e.to_string())?;
                                            let names: Vec<String> =
                                                snapshot.column_model().names().to_vec();
                                            let plan = state::sql_named_table_plan(
                                                state::SQL_PANEL_TABLE,
                                                state::SQL_PANEL_VIEW,
                                                &names,
                                            )?;
                                            // Best-effort: DuckDB errors on DROP VIEW IF EXISTS
                                            // when refine_sql_named is already a TABLE from a
                                            // previous run; CREATE OR REPLACE TABLE handles tables.
                                            let _ = crate::duckdb::query(&plan.drop_view_sql).await;
                                            crate::duckdb::query(&plan.create_table_sql)
                                                .await
                                                .map_err(|e| e.to_string())?;
                                            match kind {
                                                state::SqlStatementKind::ReadOnly => {
                                                    let json = crate::duckdb::query(sql)
                                                        .await
                                                        .map_err(|e| e.to_string())?;
                                                    let table =
                                                        state::sql_result_table_from_json(&json)?;
                                                    let tabular_json =
                                                        if state::is_tabular_read_only_sql(sql) {
                                                            Some(json)
                                                        } else {
                                                            None
                                                        };
                                                    Ok(SqlRunOutcome::ReadOnly {
                                                        table,
                                                        tabular_json,
                                                    })
                                                }
                                                state::SqlStatementKind::Mutating => {
                                                    crate::duckdb::query(sql)
                                                        .await
                                                        .map_err(|e| e.to_string())?;
                                                    let readback_sql = format!(
                                                        "SELECT * FROM {}",
                                                        refiners_export::sql_exporter::escape_identifier(
                                                            state::SQL_PANEL_VIEW
                                                        )
                                                    );
                                                    let after_json =
                                                        crate::duckdb::query(&readback_sql)
                                                            .await
                                                            .map_err(|e| e.to_string())?;
                                                    let apply = state::plan_sql_table_apply(
                                                        &snapshot,
                                                        &after_json,
                                                        Some(&plan.real_columns),
                                                        &plan.shadow_columns,
                                                        &plan.real_columns,
                                                    )?;
                                                    let preview =
                                                        state::sql_result_table_from_json(
                                                            &after_json,
                                                        )?;
                                                    Ok(SqlRunOutcome::Mutated { apply, preview })
                                                }
                                            }
                                        }
                                        .await;
                                        sql_busy.set(false);
                                        match result {
                                            Ok(SqlRunOutcome::ReadOnly {
                                                table,
                                                tabular_json,
                                            }) => {
                                                let n = table.total_rows;
                                                sql_result.set(Some(table));
                                                sql_last_json.set(tabular_json);
                                                sql_status.set(format!("{n} row(s) returned"));
                                                sql_status_is_error.set(false);
                                            }
                                            Ok(SqlRunOutcome::Mutated { apply, preview }) => {
                                                match apply {
                                                    state::SqlGridApply::NoChanges => {
                                                        sql_result.set(Some(preview));
                                                        sql_last_json.set(None);
                                                        sql_status.set(
                                                            "SQL edit ran — 0 cells changed"
                                                                .to_string(),
                                                        );
                                                        sql_status_is_error.set(false);
                                                    }
                                                    state::SqlGridApply::Operation {
                                                        op,
                                                        changed_cells,
                                                    } => {
                                                        let exec_res = history
                                                            .write()
                                                            .execute(*op, &mut grid.write());
                                                        match exec_res {
                                                            Ok(()) => {
                                                                let msg = format!(
                                                                    "SQL edit applied: {changed_cells} cell(s) updated (undoable)"
                                                                );
                                                                sql_result.set(Some(preview));
                                                                sql_last_json.set(None);
                                                                sql_status.set(msg.clone());
                                                                sql_status_is_error.set(false);
                                                                status.set(msg);
                                                                status_is_error.set(false);
                                                            }
                                                            Err(e) => {
                                                                sql_status.set(format!(
                                                                    "SQL edit failed: {e}"
                                                                ));
                                                                sql_status_is_error.set(true);
                                                            }
                                                        }
                                                    }
                                                    state::SqlGridApply::ReplaceGrid {
                                                        grid: new_grid,
                                                        rows,
                                                        cols,
                                                    } => {
                                                        apply_loaded_grid(
                                                            &load_targets,
                                                            new_grid,
                                                            History::new(),
                                                            String::new(),
                                                        );
                                                        let msg = format!(
                                                            "SQL edit applied: {rows} row(s) × {cols} col(s) (history cleared)"
                                                        );
                                                        sql_result.set(Some(preview));
                                                        sql_status.set(msg.clone());
                                                        sql_status_is_error.set(false);
                                                        status.set(msg);
                                                        status_is_error.set(false);
                                                    }
                                                }
                                            }
                                            Err(e) => {
                                                sql_result.set(None);
                                                sql_last_json.set(None);
                                                sql_status.set(format!("SQL failed: {e}"));
                                                sql_status_is_error.set(true);
                                            }
                                        }
                                    }
                                },
                                "Run SQL"
                            }
                            if sql_last_json().is_some() {
                                button {
                                    style: "{BUTTON_STYLE}",
                                    disabled: sql_busy(),
                                    title: "Replace the workspace grid with all rows from the current SELECT/WITH result",
                                    onclick: move |_| {
                                        let Some(raw_json) = sql_last_json() else {
                                            return;
                                        };
                                        let snapshot = grid.read().clone();
                                        let empty_shadows = std::collections::BTreeSet::new();
                                        match state::plan_sql_table_apply(
                                            &snapshot,
                                            &raw_json,
                                            None,
                                            &empty_shadows,
                                            &[],
                                        ) {
                                            Ok(state::SqlGridApply::ReplaceGrid {
                                                grid: new_grid,
                                                rows,
                                                cols,
                                            }) => {
                                                apply_loaded_grid(
                                                    &load_targets,
                                                    new_grid,
                                                    History::new(),
                                                    String::new(),
                                                );
                                                let msg = format!(
                                                    "applied SQL result to grid: {rows} row(s) × {cols} col(s) (history cleared)"
                                                );
                                                sql_status.set(msg.clone());
                                                sql_status_is_error.set(false);
                                                status.set(msg);
                                                status_is_error.set(false);
                                            }
                                            Ok(_) => {
                                                sql_status.set(
                                                    "SQL result had no changes to apply".to_string(),
                                                );
                                                sql_status_is_error.set(false);
                                            }
                                            Err(e) => {
                                                sql_status.set(format!(
                                                    "apply SQL result failed: {e}"
                                                ));
                                                sql_status_is_error.set(true);
                                            }
                                        }
                                    },
                                    "Apply result to grid"
                                }
                            }
                            if ai_visible && ai_enabled() && ai_provider() == refiners_core::ai_client::AiProvider::Local {
                                button {
                                    class: "refiners-chip",
                                    style: "border-color: var(--accent); color: var(--accent); font-weight: 600;",
                                    disabled: ai_busy(),
                                    title: "Ask local llama.cpp to suggest a DuckDB SQL statement on refine_sql_named",
                                    onclick: move |_| async move {
                                        ai_busy.set(true);
                                        let col_names: Vec<String> = grid.read().column_model().names().to_vec();
                                        let goal = if sql_query().trim().is_empty() {
                                            "inspect rows and summary statistics".to_string()
                                        } else {
                                            sql_query().trim().to_string()
                                        };
                                        let (sys_p, usr_p) = state::build_local_suggest_prompt("sql", &col_names.join(", "), &[], &goal);
                                        let settings = refiners_core::ai_client::AiSettings {
                                            enabled: true,
                                            provider: refiners_core::ai_client::AiProvider::Local,
                                            endpoint: ai_endpoint(),
                                            model: ai_model(),
                                            api_key: None,
                                            allow_host: String::new(),
                                            remote_risk_accepted: false,
                                        };
                                        if let Ok(valid) = settings.validate() {
                                            let msgs = vec![refiners_core::ai_client::AiChatMessage::user(format!("{sys_p}\n{usr_p}"))];
                                            match refiners_web::ai_transport::chat(&valid, &msgs).await {
                                                Ok(reply) => match state::parse_ai_suggestion(&reply.content) {
                                                    Ok(s) => {
                                                        sql_query.set(s.expr.clone());
                                                        match state::classify_sql(&s.expr) {
                                                            Ok(_) => {
                                                                sql_status.set("AI SQL suggestion ready — review and click Run SQL".to_string());
                                                                sql_status_is_error.set(false);
                                                            }
                                                            Err(e) => {
                                                                sql_status.set(format!("AI suggested invalid SQL: {e}"));
                                                                sql_status_is_error.set(true);
                                                            }
                                                        }
                                                    }
                                                    Err(e) => {
                                                        sql_status.set(format!("AI suggestion rejected: {e}"));
                                                        sql_status_is_error.set(true);
                                                    }
                                                },
                                                Err(e) => {
                                                    sql_status.set(format!("AI suggest failed: {e}"));
                                                    sql_status_is_error.set(true);
                                                }
                                            }
                                        }
                                        ai_busy.set(false);
                                    },
                                    if ai_busy() { "Suggesting…" } else { "Suggest SQL (AI)" }
                                }
                            }
                        }
                        p { style: "{HINT_STYLE}", "Table: refine_sql_named (UPDATE is undoable; DELETE/INSERT/ALTER and Apply replace the grid). Dialect: docs/duckdb-dialect-notes.md." }
                        if !sql_result_note.is_empty() {
                            p { style: "{HINT_STYLE}", "{sql_result_note}" }
                        }
                        if has_sql_result {
                            div { style: "overflow-x: auto; max-height: 320px; overflow-y: auto;",
                                table { style: "border-collapse: collapse; font-size: 0.85rem;",
                                    thead { tr { {sql_head_cells.into_iter()} } }
                                    tbody { {sql_body_rows.into_iter()} }
                                }
                            }
                        }
                        p { style: "{sql_status_style}", "{sql_status}" }
                    }
                    }
                    // ---- reconciliation: service connection ----
                    if recon_visible && main_tab() == state::MainTab::Reconcile {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Browser clients need CORS-enabled services; headers stay in this tab's memory and are never saved", "Reconciliation service" }
                        div { style: "{BAR_STYLE}",
                            label { "Service URL:" }
                            input {
                                r#type: "text",
                                style: "flex:1; min-width: 220px; font-family: ui-monospace, monospace;",
                                value: "{recon_service_url}",
                                oninput: move |evt| recon_service_url.set(evt.value()),
                            }
                            label { "API version:" }
                            select {
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(version) = refiners_core::ReconVersionChoice::parse(&evt.value()) {
                                        recon_version.set(version);
                                        recon_manifest.set(None);
                                    }
                                },
                                option { value: "auto", selected: recon_version() == refiners_core::ReconVersionChoice::Auto, "Automatic" }
                                option { value: "0.2", selected: recon_version() == refiners_core::ReconVersionChoice::V02, "0.2" }
                                option { value: "1.0-draft", selected: recon_version() == refiners_core::ReconVersionChoice::V1Draft, "1.0 draft" }
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: fetch_manifest_disabled,
                                onclick: move |_| async move {
                                    recon_busy.set(true);
                                    let url = match state::validate_service_url(&recon_service_url()) {
                                        Ok(url) => url,
                                        Err(e) => {
                                            recon_status.set(format!("invalid service URL: {e}"));
                                            recon_status_is_error.set(true);
                                            recon_busy.set(false);
                                            return;
                                        }
                                    };
                                    let headers = match refiners_core::parse_session_headers(&recon_headers()) {
                                        Ok(headers) => headers,
                                        Err(e) => {
                                            recon_status.set(format!("invalid headers: {e}"));
                                            recon_status_is_error.set(true);
                                            recon_busy.set(false);
                                            return;
                                        }
                                    };
                                    let version = recon_version();
                                    let transport = match refiners_web::recon_transport::FetchTransport::new() {
                                        Ok(t) => t,
                                        Err(e) => {
                                            recon_status.set(format!("transport unavailable: {e}"));
                                            recon_status_is_error.set(true);
                                            recon_busy.set(false);
                                            return;
                                        }
                                    };
                                    match refiners_core::recon_v1::fetch_service_manifest(
                                        &transport,
                                        &url,
                                        &headers,
                                        version,
                                    )
                                    .await
                                    {
                                        Ok(manifest) => {
                                            let name = manifest.name().to_string();
                                            let version = manifest.version_label();
                                            recon_manifest.set(Some(manifest));
                                            recon_status.set(format!("connected to {name} (API {version})"));
                                            recon_status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            recon_manifest.set(None);
                                            recon_status.set(format!(
                                                "manifest fetch failed: {e}{}",
                                                state::CORS_HINT
                                            ));
                                            recon_status_is_error.set(true);
                                        }
                                    }
                                    recon_busy.set(false);
                                },
                                "{fetch_manifest_label}"
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Session headers (one Name: value per line):" }
                            textarea {
                                style: "flex:1; min-width: 260px; min-height: 48px; font-family: ui-monospace, monospace;",
                                rows: 2,
                                placeholder: "Authorization: Bearer …",
                                value: "{recon_headers}",
                                oninput: move |evt| recon_headers.set(evt.value()),
                            }
                        }
                        p { style: "{recon_status_style} white-space: pre-wrap;", "{recon_status}" }
                        p { style: "{HINT_STYLE} white-space: pre-wrap;", "{manifest_summary_text}" }
                        div { style: "{BAR_STYLE}",
                            label { "Type filter (optional):" }
                            input {
                                r#type: "text",
                                style: "{BUTTON_STYLE} width: 90px;",
                                placeholder: "e.g. Q5 (human)",
                                value: "{recon_type_id}",
                                oninput: move |evt| recon_type_id.set(evt.value()),
                            }
                            label { "Candidate limit:" }
                            input {
                                r#type: "number",
                                style: "{BUTTON_STYLE} width: 70px;",
                                value: "{recon_limit}",
                                oninput: move |evt| recon_limit.set(evt.value()),
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: reconcile_disabled,
                                onclick: move |_| async move {
                                    recon_busy.set(true);
                                    let col = judge_col();
                                    let Some(manifest) = recon_manifest() else {
                                        recon_status.set("fetch a manifest first".to_string());
                                        recon_status_is_error.set(true);
                                        recon_busy.set(false);
                                        return;
                                    };
                                    let headers = match refiners_core::parse_session_headers(&recon_headers()) {
                                        Ok(headers) => headers,
                                        Err(e) => {
                                            recon_status.set(format!("invalid headers: {e}"));
                                            recon_status_is_error.set(true);
                                            recon_busy.set(false);
                                            return;
                                        }
                                    };
                                    let transport = match refiners_web::recon_transport::FetchTransport::new() {
                                        Ok(t) => t,
                                        Err(e) => {
                                            recon_status.set(format!("transport unavailable: {e}"));
                                            recon_status_is_error.set(true);
                                            recon_busy.set(false);
                                            return;
                                        }
                                    };
                                    // Snapshot the grid for the query batch; the
                                    // results are applied to the live grid after
                                    // the response arrives (v1: if the grid
                                    // changed mid-flight, row indices may shift).
                                    let options = match state::build_query_options(&recon_type_id(), &recon_limit()) {
                                        Ok(options) => options,
                                        Err(e) => {
                                            recon_status.set(format!("invalid query options: {e}"));
                                            recon_status_is_error.set(true);
                                            recon_busy.set(false);
                                            return;
                                        }
                                    };
                                    let snapshot = grid.read().clone();
                                    let results = match &manifest {
                                        refiners_core::ReconServiceManifest::V02(manifest) => {
                                            refiners_core::reconcile_column_with_headers(
                                                &transport,
                                                manifest,
                                                &snapshot,
                                                col,
                                                &options,
                                                &headers,
                                            )
                                            .await
                                        }
                                        refiners_core::ReconServiceManifest::V1(manifest) => {
                                            refiners_core::recon_v1::reconcile_column(
                                                &transport,
                                                manifest,
                                                &snapshot,
                                                col,
                                                &options,
                                                &headers,
                                            )
                                            .await
                                        }
                                    };
                                    match results {
                                        Ok(results) => {
                                            let with_candidates = results
                                                .iter()
                                                .filter(|(_, r)| !r.candidates.is_empty())
                                                .count();
                                            let mut g = grid.write();
                                            let mut h = history.write();
                                            match state::apply_recon_results(&mut g, &mut h, col, results) {
                                                Ok(n) => {
                                                    recon_facets.set(None);
                                                    recon_status.set(format!(
                                                        "reconciled {n} cell(s) in column {col} ({with_candidates} with candidates) — pick a row below and judge"
                                                    ));
                                                    recon_status_is_error.set(false);
                                                }
                                                Err(e) => {
                                                    recon_status.set(format!("applying results failed: {e}"));
                                                    recon_status_is_error.set(true);
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            recon_status.set(format!(
                                                "reconcile failed: {e}{}",
                                                state::CORS_HINT
                                            ));
                                            recon_status_is_error.set(true);
                                        }
                                    }
                                    recon_busy.set(false);
                                },
                                "{reconcile_label}"
                            }
                            span { style: "{HINT_STYLE}", "targets the judgment panel's column below" }
                        }
                    }
                    }
                    // ---- reconciliation: data extension ----
                    if data_extension_visible && main_tab() == state::MainTab::Reconcile {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Adds service properties as new columns for Matched cells — one undoable history entry", "Data extension" }
                        {ext_property_rows.into_iter()}
                        div { style: "{BAR_STYLE}",
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: ext_busy(),
                                onclick: move |_| {
                                    ext_properties.write().push(state::ExtPropertyInput::default());
                                },
                                "Add property"
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: ext_fetch_disabled,
                                onclick: move |_| async move {
                                    ext_busy.set(true);
                                    let inputs = ext_properties();
                                    let snapshot = grid.read().clone();
                                    let col = judge_col();
                                    // Validate the property inputs before
                                    // any request is sent.
                                    let properties = match state::validate_extend_properties(
                                        &snapshot,
                                        &inputs,
                                    ) {
                                        Ok(p) => p,
                                        Err(e) => {
                                            ext_status
                                                .set(format!("invalid properties: {e}"));
                                            ext_status_is_error.set(true);
                                            ext_busy.set(false);
                                            return;
                                        }
                                    };
                                    let n_properties = properties.len();
                                    let Some(connected) = recon_manifest() else {
                                        ext_status.set("fetch a manifest first".to_string());
                                        ext_status_is_error.set(true);
                                        ext_busy.set(false);
                                        return;
                                    };
                                    let refiners_core::ReconServiceManifest::V02(manifest) = connected else {
                                        ext_status.set(
                                            "data extension currently requires a v0.2 connection".to_string(),
                                        );
                                        ext_status_is_error.set(true);
                                        ext_busy.set(false);
                                        return;
                                    };
                                    let headers = match refiners_core::parse_session_headers(&recon_headers()) {
                                        Ok(headers) => headers,
                                        Err(e) => {
                                            ext_status.set(format!("invalid headers: {e}"));
                                            ext_status_is_error.set(true);
                                            ext_busy.set(false);
                                            return;
                                        }
                                    };
                                    // Reject a fetch with nothing to request:
                                    // extend_column would return all-null rows.
                                    let matched = state::count_matched_cells(&snapshot, col);
                                    if matched == 0 {
                                        ext_status.set(format!(
                                            "no matched cells in column {col} — reconcile and judge cells first"
                                        ));
                                        ext_status_is_error.set(true);
                                        ext_busy.set(false);
                                        return;
                                    }
                                    let transport = match refiners_web::recon_transport::FetchTransport::new() {
                                        Ok(t) => t,
                                        Err(e) => {
                                            ext_status
                                                .set(format!("transport unavailable: {e}"));
                                            ext_status_is_error.set(true);
                                            ext_busy.set(false);
                                            return;
                                        }
                                    };
                                    // The fetch runs against a snapshot; the
                                    // operation is built against the live grid
                                    // afterwards (validated, so a mid-flight
                                    // edit fails cleanly instead of corrupting).
                                    match refiners_core::recon_client::extend_column_with_headers(
                                        &transport,
                                        &manifest,
                                        &snapshot,
                                        col,
                                        &properties,
                                        &headers,
                                    )
                                    .await
                                    {
                                        Ok(fetched_rows) => {
                                            let mut g = grid.write();
                                            let mut h = history.write();
                                            match state::build_data_extend_operation(
                                                &g,
                                                col,
                                                properties,
                                                fetched_rows,
                                                &manifest.endpoint,
                                            ) {
                                                Ok(op) => match h.execute(op, &mut g) {
                                                    Ok(()) => {
                                                        // Column indices after
                                                        // `col` shifted: reset
                                                        // derived panel/view state
                                                        // and select the first
                                                        // extended column.
                                                        view_state.set(state::GridViewState::default());
                                                        clusters.set(Vec::new());
                                                        cluster_ran.set(false);
                                                        recon_facets.set(None);
                                                        recon_facets_status
                                                            .set(String::new());
                                                        col_op_col.set(col + 1);
                                                        ext_status.set(format!(
                                                            "extended column {col} with {n_properties} propert{} from {matched} matched cell{} — added as new columns, undoable via the header buttons",
                                                            if n_properties == 1 { "y" } else { "ies" },
                                                            if matched == 1 { "" } else { "s" },
                                                        ));
                                                        ext_status_is_error.set(false);
                                                    }
                                                    Err(e) => {
                                                        ext_status.set(format!(
                                                            "applying the extension failed: {e}"
                                                        ));
                                                        ext_status_is_error.set(true);
                                                    }
                                                },
                                                Err(e) => {
                                                    ext_status.set(format!(
                                                        "could not build the extension operation: {e}"
                                                    ));
                                                    ext_status_is_error.set(true);
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            ext_status.set(format!(
                                                "extend failed: {e}{}",
                                                state::CORS_HINT
                                            ));
                                            ext_status_is_error.set(true);
                                        }
                                    }
                                    ext_busy.set(false);
                                },
                                "{extend_label}"
                            }
                            span { style: "{HINT_STYLE}", "targets the judgment panel's column" }
                        }
                        p { style: "{ext_status_style}", "{ext_status}" }
                    }
                    }
                    // ---- reconciliation: single-cell judgments ----
                    if recon_visible && main_tab() == state::MainTab::Reconcile {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Match uses the best candidate; New marks a new entity; Error flags a recon error; Discard clears recon data — all undoable", "Reconciliation (cell judgment)" }
                        div { style: "{BAR_STYLE}",
                            label { "Row:" }
                            input {
                                r#type: "number",
                                style: "{BUTTON_STYLE} width: 70px;",
                                value: "{judge_row}",
                                oninput: move |evt| {
                                    if let Ok(i) = evt.value().parse::<usize>() {
                                        judge_row.set(i);
                                    }
                                },
                            }
                            label { "Column:" }
                            select {
                                aria_label: "Reconciliation column",
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(i) = evt.value().parse::<usize>() {
                                        judge_col.set(i);
                                    }
                                },
                                {judge_col_options.into_iter()}
                            }
                            span { style: "{HINT_STYLE}", "{judge_state}" }
                            span { style: "{HINT_STYLE}", "{candidate_preview}" }
                        }
                        div { style: "{BAR_STYLE}",
                            {judgment_buttons.into_iter()}
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Bulk actions:" }
                            {mass_judgment_buttons.into_iter()}
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Whole column:" }
                            {column_judgment_buttons.into_iter()}
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Copy recon from column:" }
                            select {
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(i) = evt.value().parse::<usize>() {
                                        copy_source_col.set(i);
                                    }
                                },
                                {copy_source_options.into_iter()}
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                onclick: move |_| {
                                    let from = copy_source_col();
                                    let to = judge_col();
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    match state::copy_recon_between_columns(&mut g, &mut h, from, to) {
                                        Ok(n) => {
                                            recon_facets.set(None);
                                            status.set(format!(
                                                "copied recon from column {from} to column {to} ({n} cell(s))"
                                            ));
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("copy recon failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                },
                                "Copy recon"
                            }
                        }
                    }
                    }
                    // ---- export section (below the transform bar) ----
                    if export_visible && main_tab() == state::MainTab::Export {
                    ExportPanel {
                        grid: grid_snapshot.clone(),
                        history: history.read().clone(),
                        kind: export_kind,
                        view_rows: export_view_row_indices,
                        view_active: has_view_filter || has_view_sort,
                        view_valid,
                        all_row_count: grid_snapshot.len(),
                        // #1011: the facet column's value-label overlay
                        // is applied to the facet exports.
                        facet_labels: facet_value_labels()
                            .get(facet_column_name.as_str())
                            .cloned()
                            .unwrap_or_default(),
                        // #985: gates the DuckDB-accelerated export.
                        duckdb_available: duckdb_available(),
                    }
                    }
                    if import_visible && main_tab() == state::MainTab::Import {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Spreadsheet and archive files are read from the picked file's bytes; encoding Auto detects a BOM, otherwise heuristic", "Import" }
                        // File picker: reads the file into the text area and
                        // auto-detects the format (extension first, then
                        // content sniffing on the first ~2 KB).
                        div { style: "{BAR_STYLE}",
                            input {
                                r#type: "file",
                                accept: ".csv,.tsv,.json,.ndjson,.jsonl,.xml,.ttl,.fwf,.sql,.txt,.mrc,.marc,.marcxml,.marcjson,.xlsx,.xls,.xlsm,.xlsb,.ods,.zip,.tar.gz,.gz",
                                onchange: move |evt| async move {
                                    invalidate_import_preview();
                                    let Some(file) = evt.files().first().cloned() else {
                                        return;
                                    };
                                    let name = file.name();
                                    io_busy.set(true);
                                    progress.set(Some(state::ProgressState {
                                        done: 0,
                                        total: 0,
                                        label: "reading file".to_string(),
                                        elapsed_ms: 0.0,
                                    }));
                                    match file.read_bytes().await {
                                        Ok(bytes) => {
                                            // Sniff only a small prefix for
                                            // format detection and avoid
                                            // mirroring binary or large files
                                            // into the DOM <textarea>.
                                            let sniff_len = bytes.len().min(4096);
                                            let sniff_text =
                                                String::from_utf8_lossy(&bytes[..sniff_len]);
                                            let preview: String =
                                                sniff_text.chars().take(2048).collect();
                                            let detected =
                                                state::detect_format(&name, &preview);
                                            import_format.set(detected);
                                            import_file_name.set(name.clone());
                                            let textarea_text =
                                                state::import_textarea_text(detected, &bytes);
                                            let buffered_directly = textarea_text.is_none();
                                            let byte_len = bytes.len() as u64;
                                            import_file_bytes.set(bytes.to_vec());
                                            import_buffer.set(textarea_text.unwrap_or_default());
                                            if buffered_directly {
                                                status.set(format!(
                                                    "loaded '{name}' ({}) — detected format: {} (buffered directly; not shown in text area)",
                                                    refiners_web::quota::format_bytes(byte_len),
                                                    detected.label()
                                                ));
                                            } else {
                                                status.set(format!(
                                                    "loaded '{name}' — detected format: {}",
                                                    detected.label()
                                                ));
                                            }
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("reading file failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                    progress.set(None);
                                    io_busy.set(false);
                                },
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Format:" }
                            select {
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Some(f) =
                                        state::ImportFormatKind::from_label(&evt.value())
                                    {
                                        import_format.set(f);
                                        invalidate_import_preview();
                                    }
                                },
                                {import_format_options.into_iter()}
                            }
                            // #6597: encoding of the picked file's raw
                            // bytes (CSV/TSV only; pasted content is
                            // already text and ignores this).
                            if matches!(
                                import_format(),
                                state::ImportFormatKind::Csv
                                    | state::ImportFormatKind::Tsv
                            ) {
                                label { "Encoding:" }
                                select {
                                    style: "{BUTTON_STYLE}",
                                    title: "Encoding used to decode the picked file's raw bytes; pasted content ignores this",
                                    onchange: move |evt| {
                                        import_encoding.set(evt.value());
                                        invalidate_import_preview();
                                    },
                                    {encoding_options.into_iter()}
                                }
                            }
                        }
                        if matches!(
                            import_format(),
                            state::ImportFormatKind::Csv | state::ImportFormatKind::Tsv
                        ) {
                            div { style: "{BAR_STYLE}",
                                label { "Header row:" }
                                select {
                                    style: "{BUTTON_STYLE}",
                                    onchange: move |evt| {
                                        if let Some(mode) = state::CsvHeaderMode::from_label(&evt.value()) {
                                            import_csv_header.set(mode);
                                            invalidate_import_preview();
                                        }
                                    },
                                    {import_csv_header_options.into_iter()}
                                }
                                if import_csv_header() == state::CsvHeaderMode::Selected {
                                    label { "Header row number (1-based):" }
                                    input {
                                        r#type: "number",
                                        min: "1",
                                        style: "{BUTTON_STYLE}",
                                        value: "{import_csv_header_row}",
                                        oninput: move |evt| {
                                            if let Ok(row) = evt.value().parse::<usize>() {
                                                import_csv_header_row.set(row);
                                                invalidate_import_preview();
                                            }
                                        },
                                    }
                                }
                                label { "Discard initial N row(s):" }
                                input {
                                    r#type: "number",
                                    min: "0",
                                    style: "{BUTTON_STYLE}",
                                    value: "{import_csv_skip_rows}",
                                    oninput: move |evt| {
                                        if let Ok(rows) = evt.value().parse::<usize>() {
                                            import_csv_skip_rows.set(rows);
                                            invalidate_import_preview();
                                        }
                                    },
                                }
                                label {
                                    input {
                                        r#type: "checkbox",
                                        checked: import_csv_infer_numbers(),
                                        oninput: move |evt| {
                                            import_csv_infer_numbers.set(evt.checked());
                                            invalidate_import_preview();
                                        },
                                    }
                                    " Attempt to parse cell text into numbers"
                                }
                            }
                        }
                        if import_format() == state::ImportFormatKind::Json {
                            div { style: "{BAR_STYLE}",
                                label { "Record path (JSON segments):" }
                                input {
                                    r#type: "text",
                                    style: "flex: 1; min-width: 180px; font-family: ui-monospace, monospace;",
                                    placeholder: "[\"payload\",\"rows\"]",
                                    value: "{import_json_record_path}",
                                    oninput: move |evt| {
                                        import_json_record_path.set(evt.value());
                                        invalidate_import_preview();
                                    },
                                }
                                label { "Max depth:" }
                                input {
                                    r#type: "number",
                                    min: "0",
                                    style: "{BUTTON_STYLE}",
                                    value: "{import_json_max_depth}",
                                    oninput: move |evt| {
                                        if let Ok(depth) = evt.value().parse::<usize>() {
                                            import_json_max_depth.set(depth);
                                            invalidate_import_preview();
                                        }
                                    },
                                }
                                label {
                                    input {
                                        r#type: "checkbox",
                                        checked: import_json_trim_strings(),
                                        oninput: move |evt| {
                                            import_json_trim_strings.set(evt.checked());
                                            invalidate_import_preview();
                                        },
                                    }
                                    " Trim strings"
                                }
                            }
                            p { style: "{HINT_STYLE}",
                                "Record path is a JSON array of object-key segments, for example [\"payload\",\"rows\"]. An empty array [] uses the root value."
                            }
                        }
                        if import_format() == state::ImportFormatKind::Xml {
                            div { style: "{BAR_STYLE}",
                                label { "Record element/path:" }
                                input {
                                    r#type: "text",
                                    style: "flex: 1; min-width: 180px; font-family: ui-monospace, monospace;",
                                    placeholder: "row or root/row",
                                    value: "{import_xml_record_element}",
                                    oninput: move |evt| {
                                        import_xml_record_element.set(evt.value());
                                        invalidate_import_preview();
                                    },
                                }
                                label {
                                    input {
                                        r#type: "checkbox",
                                        checked: import_xml_trim_strings(),
                                        oninput: move |evt| {
                                            import_xml_trim_strings.set(evt.checked());
                                            invalidate_import_preview();
                                        },
                                    }
                                    " Trim strings"
                                }
                                label {
                                    input {
                                        r#type: "checkbox",
                                        checked: import_xml_infer_numbers(),
                                        oninput: move |evt| {
                                            import_xml_infer_numbers.set(evt.checked());
                                            invalidate_import_preview();
                                        },
                                    }
                                    " Attempt to parse cell text into numbers"
                                }
                            }
                        }
                        if !import_route_hint.is_empty() {
                            p { style: "{HINT_STYLE}", "{import_route_hint}" }
                        }
                        if import_format() == state::ImportFormatKind::Spreadsheet {
                            div { style: "{BAR_STYLE}",
                                label { "Sheet name:" }
                                input {
                                    r#type: "text",
                                    style: "width: 130px;",
                                    placeholder: "blank = use index",
                                    value: "{import_xls_sheet_name}",
                                    oninput: move |evt| {
                                        import_xls_sheet_name.set(evt.value());
                                        invalidate_import_preview();
                                    },
                                }
                                label { "Sheet index:" }
                                input {
                                    r#type: "number",
                                    min: "0",
                                    style: "width: 64px;",
                                    disabled: !import_xls_sheet_name().trim().is_empty(),
                                    value: "{import_xls_sheet_index}",
                                    oninput: move |evt| {
                                        if let Ok(idx) = evt.value().parse::<usize>() {
                                            import_xls_sheet_index.set(idx);
                                            invalidate_import_preview();
                                        }
                                    },
                                }
                                label { "Header rows:" }
                                input {
                                    r#type: "number",
                                    min: "0",
                                    style: "width: 64px;",
                                    value: "{import_xls_header_rows}",
                                    oninput: move |evt| {
                                        if let Ok(rows) = evt.value().parse::<usize>() {
                                            import_xls_header_rows.set(rows);
                                            invalidate_import_preview();
                                        }
                                    },
                                }
                                label {
                                    input {
                                        r#type: "checkbox",
                                        checked: import_xls_trim_strings(),
                                        oninput: move |evt| {
                                            import_xls_trim_strings.set(evt.checked());
                                            invalidate_import_preview();
                                        },
                                    }
                                    " Trim leading & trailing whitespace"
                                }
                                label {
                                    input {
                                        r#type: "checkbox",
                                        checked: import_xls_skip_empty_rows(),
                                        oninput: move |evt| {
                                            import_xls_skip_empty_rows.set(evt.checked());
                                            invalidate_import_preview();
                                        },
                                    }
                                    " Skip empty rows"
                                }
                            }
                        }
                        if import_format() == state::ImportFormatKind::Marc {
                            div { style: "{BAR_STYLE}",
                                label { "Encoding:" }
                                {marc_encoding_options.into_iter()}
                                label { "Join separator:" }
                                input {
                                    r#type: "text",
                                    style: "{BUTTON_STYLE}",
                                    value: "{marc_join_separator}",
                                    oninput: move |evt| {
                                        marc_join_separator.set(evt.value());
                                        invalidate_import_preview();
                                    },
                                }
                                label {
                                    input {
                                        r#type: "checkbox",
                                        checked: marc_skip_damaged(),
                                        oninput: move |evt| {
                                            marc_skip_damaged.set(evt.checked());
                                            invalidate_import_preview();
                                        },
                                    }
                                    " Skip damaged records (ISO 2709)"
                                }
                            }
                        }
                        textarea {
                            style: "width: 100%; height: 90px; font-family: ui-monospace, monospace; box-sizing: border-box;",
                            placeholder: "name,dept\nAlice,Engineering\nBob,Sales",
                            value: "{import_buffer}",
                            oninput: move |evt| {
                                import_buffer.set(evt.value());
                                import_file_name.set(String::new());
                                import_file_bytes.set(Vec::new());
                                invalidate_import_preview();
                            },
                        }
                        div { style: "{BAR_STYLE}",
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                title: "Parse the current source and options without changing the grid or history",
                                onclick: move |_| {
                                    import_preview_used.set(true);
                                    let config = current_import_config();
                                    let result = state::preview_configured_import(
                                        &config,
                                        &import_buffer(),
                                        &import_file_bytes(),
                                        &import_file_name(),
                                        state::IMPORT_PREVIEW_LIMIT,
                                    );
                                    import_preview.set(Some(result));
                                },
                                "Preview"
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                onclick: move |_| {
                                    async move {
                                    let config = current_import_config();
                                    let format = config.format;
                                    let preview_used = import_preview_used();
                                    let routed = state::effective_import_path(
                                        &config,
                                        state::import_size_bytes(
                                            &import_file_bytes(),
                                            &import_buffer(),
                                        ),
                                        preview_used,
                                    );
                                    // MARC import reads the picked file's
                                    // bytes directly — binary ISO 2709 never
                                    // flows through the text pipeline.
                                    if matches!(
                                        format,
                                        state::ImportFormatKind::Marc
                                            | state::ImportFormatKind::Spreadsheet
                                            | state::ImportFormatKind::Archive
                                    ) {
                                        return match state::parse_configured_import(
                                            &config,
                                            &import_buffer(),
                                            &import_file_bytes(),
                                            &import_file_name(),
                                            None,
                                        ) {
                                            Ok(parsed) => {
                                                let rows = parsed.grid.len();
                                                apply_loaded_grid(
                                                    &load_targets,
                                                    parsed.grid,
                                                    History::new(),
                                                    String::new(),
                                                );
                                                status.set(format!(
                                                    "imported {rows} rows ({}) via the core importer (history cleared)",
                                                    format.label()
                                                ));
                                                status_is_error.set(false);
                                            }
                                            Err(e) => {
                                                status.set(format!("import failed: {e}"));
                                                status_is_error.set(true);
                                            }
                                        };
                                    }
                                    // Engine-path import: large browser
                                    // JSON/CSV/TSV files route through the
                                    // DuckDB engine (the import router +
                                    // json_import/csv_import modules);
                                    // everything else keeps the Rust
                                    // importer's parity semantics.
                                    if matches!(
                                        format,
                                        state::ImportFormatKind::Json
                                            | state::ImportFormatKind::Csv
                                            | state::ImportFormatKind::Tsv
                                    ) && routed == crate::duckdb::ImportPath::Engine
                                        && duckdb_available()
                                    {
                                        // Prefer the picked file's raw bytes over
                                        // the lossy text buffer (pasted content
                                        // has no raw bytes and uses the buffer).
                                        // #6597: CSV/TSV files are decoded with
                                        // the chosen encoding first — the
                                        // engine's CSV reader assumes UTF-8, so
                                        // it is fed the decoded UTF-8 bytes
                                        // (same semantics as the Rust path).
                                        // JSON keeps the raw bytes (JSON is
                                        // UTF-8 by spec; the selector is
                                        // CSV/TSV-scoped).
                                        let mut engine_enc_note = String::new();
                                        let bytes = {
                                            let raw = import_file_bytes();
                                            if raw.is_empty() {
                                                import_buffer().into_bytes()
                                            } else if matches!(
                                                format,
                                                state::ImportFormatKind::Csv
                                                    | state::ImportFormatKind::Tsv
                                            ) {
                                                let enc = state::encoding_option_from_value(
                                                    &import_encoding(),
                                                );
                                                match state::engine_import_bytes(&raw, &enc) {
                                                    Ok((decoded, note)) => {
                                                        engine_enc_note = note;
                                                        decoded
                                                    }
                                                    Err(e) => {
                                                        status.set(format!(
                                                            "import failed: {e}"
                                                        ));
                                                        status_is_error.set(true);
                                                        return;
                                                    }
                                                }
                                            } else {
                                                raw
                                            }
                                        };
                                        if bytes.is_empty() {
                                            status.set(
                                                "import failed: the import buffer is empty"
                                                    .to_string(),
                                            );
                                            status_is_error.set(true);
                                            return;
                                        }
                                        // Common plan fields plus the
                                        // per-format import options.
                                        let (
                                            opfs_name,
                                            vfs_path,
                                            stage_table,
                                            mapped_table,
                                            json_guard,
                                            csv_options,
                                        ) = if format == state::ImportFormatKind::Json {
                                            let p = state::json_engine_import_plan(
                                                &import_file_name(),
                                            );
                                            (
                                                p.opfs_name,
                                                p.vfs_path,
                                                p.stage_table,
                                                p.mapped_table,
                                                Some(p.suggested_format),
                                                None,
                                            )
                                        } else {
                                            match state::csv_engine_import_plan(format) {
                                                Ok(p) => {
                                                    let options =
                                                        state::csv_engine_read_options(p.delimiter);
                                                    (
                                                        p.opfs_name,
                                                        p.vfs_path,
                                                        p.stage_table,
                                                        p.mapped_table,
                                                        None,
                                                        Some(options),
                                                    )
                                                }
                                                Err(e) => {
                                                    status.set(format!("import failed: {e}"));
                                                    status_is_error.set(true);
                                                    return;
                                                }
                                            }
                                        };
                                        io_busy.set(true);
                                        progress.set(Some(state::ProgressState {
                                            done: 0,
                                            total: 0,
                                            label: "engine import".to_string(),
                                            elapsed_ms: 0.0,
                                        }));
                                        status.set(
                                            "uploading to OPFS and registering in the DuckDB VFS…"
                                                .to_string(),
                                        );
                                        status_is_error.set(false);
                                        // register -> raw staging import (learn the
                                        // column names) -> mapped import ->
                                        // select all -> reconstruct the grid.
                                        let result: Result<Grid, String> = async {
                                            refiners_web::projects::write_opfs_bytes(
                                                &opfs_name,
                                                &bytes,
                                            )
                                            .await?;
                                            crate::duckdb::register_opfs_file(&opfs_name, &vfs_path)
                                                .await
                                                .map_err(|e| e.to_string())?;
                                            let keys = if let Some(guard) = json_guard {
                                                crate::duckdb::json_import(
                                                    &vfs_path,
                                                    &stage_table,
                                                    guard,
                                                    None,
                                                )
                                                .await
                                                .map_err(|e| e.to_string())?;
                                                let probe = crate::duckdb::query(
                                                    &state::json_engine_probe_sql(&stage_table)?,
                                                )
                                                .await
                                                .map_err(|e| e.to_string())?;
                                                let keys = state::extract_json_keys(&probe)?;
                                                crate::duckdb::json_import_mapped(
                                                    &vfs_path,
                                                    &mapped_table,
                                                    &keys,
                                                    guard,
                                                    None,
                                                )
                                                .await
                                                .map_err(|e| e.to_string())?;
                                                keys
                                            } else if let Some(options) = csv_options {
                                                crate::duckdb::csv_import(
                                                    &vfs_path,
                                                    &stage_table,
                                                    &options,
                                                )
                                                .await
                                                .map_err(|e| e.to_string())?;
                                                let probe = crate::duckdb::query(
                                                    &state::json_engine_probe_sql(&stage_table)?,
                                                )
                                                .await
                                                .map_err(|e| e.to_string())?;
                                                let keys = state::extract_json_keys(&probe)?;
                                                crate::duckdb::csv_import_mapped(
                                                    &vfs_path,
                                                    &mapped_table,
                                                    &keys,
                                                    &options,
                                                )
                                                .await
                                                .map_err(|e| e.to_string())?;
                                                keys
                                            } else {
                                                return Err(
                                                    "no engine import path for this format"
                                                        .to_string(),
                                                );
                                            };
                                            let rows_json = crate::duckdb::query(
                                                &state::json_engine_select_sql(&mapped_table)?,
                                            )
                                            .await
                                            .map_err(|e| e.to_string())?;
                                            state::grid_from_sample_rows(&rows_json, &keys)
                                        }
                                        .await;
                                        // Best-effort VFS cleanup:
                                        // register -> import -> drop.
                                        let _ = crate::duckdb::drop_vfs_file(&vfs_path).await;
                                        // Best-effort OPFS cleanup too:
                                        // the upload dot-file is only
                                        // needed for the VFS register.
                                        let _ =
                                            refiners_web::projects::delete_opfs_file(&opfs_name)
                                                .await;
                                        progress.set(None);
                                        io_busy.set(false);
                                        match result {
                                            Ok(g) => {
                                                let rows = g.len();
                                                apply_loaded_grid(
                                                    &load_targets,
                                                    g,
                                                    History::new(),
                                                    String::new(),
                                                );
                                                status.set(format!(
                                                    "imported {rows} rows via the DuckDB engine path (history cleared; engine type inference applies){engine_enc_note}"
                                                ));
                                                status_is_error.set(false);
                                            }
                                            Err(e) => {
                                                status.set(format!("engine import failed: {e}"));
                                                status_is_error.set(true);
                                            }
                                        }
                                        return;
                                    }
                                    // #4236/#7318: report per-record import
                                    // progress through the core callback,
                                    // with elapsed time and an ETA from the
                                    // app layer's own clock (the core
                                    // Progress carries no timestamps).
                                    // The parse is synchronous CPU work,
                                    // so the bar jumps to the final state
                                    // when the handler returns; the
                                    // callback keeps the state correct
                                    // for a future chunked/async parser.
                                    let started_at_ms = js_sys::Date::now();
                                    let mut on_progress =
                                        |p: refiners_core::progress::Progress| {
                                            progress.set(Some(state::ProgressState {
                                                done: usize::try_from(p.done)
                                                    .unwrap_or(usize::MAX),
                                                total: usize::try_from(p.total)
                                                    .unwrap_or(usize::MAX),
                                                label: "importing".to_string(),
                                                elapsed_ms: js_sys::Date::now() - started_at_ms,
                                            }));
                                        };
                                    // Picked CSV/TSV files use their raw
                                    // bytes; pasted content uses the text
                                    // buffer. Both paths share the complete
                                    // configuration with Preview and Append.
                                    let result = state::parse_configured_import(
                                        &config,
                                        &import_buffer(),
                                        &import_file_bytes(),
                                        &import_file_name(),
                                        Some(&mut on_progress),
                                    )
                                    .map(|parsed| (parsed.grid, parsed.encoding_note));
                                    progress.set(None);
                                    match result {
                                        Ok((g, enc_note)) => {
                                            let rows = g.len();
                                            // A fresh import is not persisted
                                            // anywhere: empty persisted JSON
                                            // marks the grid as dirty.
                                            apply_loaded_grid(
                                                &load_targets,
                                                g,
                                                History::new(),
                                                String::new(),
                                            );
                                            status.set(format!(
                                                "imported {rows} rows via the {}{enc_note}",
                                                if preview_used || config.requires_rust() {
                                                    "Rust importer (configured options/preview; history cleared)"
                                                } else if routed == crate::duckdb::ImportPath::Engine {
                                                    // The router preferred the
                                                    // engine path for this size,
                                                    // but the engine flow did not
                                                    // run: DuckDB is unavailable.
                                                    "Rust importer (history cleared; the router preferred the engine path for this size, but DuckDB is unavailable)"
                                                } else {
                                                    "Rust importer (history cleared)"
                                                }
                                            ));
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("import failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                    }
                                },
                                "Import (replaces grid)"
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                title: "Parse the current source and options and append its rows to the current project, matching columns by name",
                                onclick: move |_| {
                                    let config = current_import_config();
                                    let incoming = match state::parse_configured_import(
                                        &config,
                                        &import_buffer(),
                                        &import_file_bytes(),
                                        &import_file_name(),
                                        None,
                                    ) {
                                        Ok(parsed) => parsed.grid,
                                        Err(e) => {
                                            status.set(format!("append import failed: {e}"));
                                            status_is_error.set(true);
                                            return;
                                        }
                                    };
                                    let mut g = grid.write();
                                    let mut h = history.write();
                                    match state::append_grid_rows(&mut g, &mut h, &incoming) {
                                        Ok(appended) => {
                                            clusters.set(Vec::new());
                                            cluster_ran.set(false);
                                            recon_facets.set(None);
                                            status.set(format!("appended {appended} row(s) as one undoable operation; columns were matched by name"));
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("append failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                },
                                "Append buffer rows"
                            }
                        }
                        if import_preview_visible {
                            div { style: "border: 1px solid #ddd; border-radius: 4px; padding: 6px; margin: 6px 0; background: #f8f8f8;",
                                if !import_preview_summary.is_empty() {
                                    p { style: "{STATUS_OK_STYLE}", "{import_preview_summary}" }
                                }
                                if !import_preview_error.is_empty() {
                                    p { style: "{STATUS_ERR_STYLE}", "{import_preview_error}" }
                                }
                                if !import_preview_column_elements.is_empty() {
                                    div { style: "overflow-x: auto; max-height: 320px; overflow-y: auto;",
                                        table { style: "border-collapse: collapse; font-size: 0.85rem;",
                                            thead {
                                                tr {
                                                    th { style: "{PROFILE_HEAD_STYLE}", "Row" }
                                                    {import_preview_column_elements.into_iter()}
                                                }
                                            }
                                            tbody { {import_preview_row_elements.into_iter()} }
                                        }
                                    }
                                }
                            }
                        }
                        // ---- row sampling (DuckDB #705) ----
                        if sampling_visible {
                        div { style: "{BAR_STYLE}",
                            label { "Source:" }
                            select {
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| sample_source.set(evt.value()),
                                option { value: "grid", selected: sample_source() == "grid", "current grid" }
                                option { value: "file", selected: sample_source() == "file", "file (CSV/TSV/Parquet)" }
                            }
                            if sample_source() == "file" {
                                input {
                                    r#type: "file",
                                    accept: ".csv,.tsv,.parquet",
                                    onchange: move |evt| async move {
                                        let Some(file) = evt.files().first().cloned() else {
                                            return;
                                        };
                                        let name = file.name();
                                        match file.read_bytes().await {
                                            Ok(bytes) => {
                                                let n = bytes.len();
                                                sample_file_name.set(name.clone());
                                                sample_file_bytes.set(bytes.to_vec());
                                                sample_status.set(format!(
                                                    "loaded '{name}' ({n} bytes) — press Sample current grid"
                                                ));
                                            }
                                            Err(e) => {
                                                sample_status
                                                    .set(format!("reading file failed: {e}"));
                                            }
                                        }
                                    },
                                }
                            }
                        }
                        div { style: "{BAR_STYLE}",
                            label { "Sample rows:" }
                            select {
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| sample_method.set(evt.value()),
                                option { value: "first", selected: sample_method() == "first", "first N" }
                                option { value: "every-kth", selected: sample_method() == "every-kth", "every Kth" }
                                option { value: "reservoir-rows", selected: sample_method() == "reservoir-rows", "reservoir (rows)" }
                                option { value: "reservoir-percent", selected: sample_method() == "reservoir-percent", "reservoir (%)" }
                                option { value: "bernoulli", selected: sample_method() == "bernoulli", "bernoulli (%)" }
                            }
                            input {
                                r#type: "text",
                                style: "{BUTTON_STYLE} width: 70px;",
                                placeholder: "size",
                                title: "Row count, stride or percent depending on the method",
                                value: "{sample_size}",
                                oninput: move |evt| sample_size.set(evt.value()),
                            }
                            input {
                                r#type: "text",
                                style: "{BUTTON_STYLE} width: 90px;",
                                placeholder: "seed (opt.)",
                                title: "Optional seed for repeatable reservoir/bernoulli samples",
                                value: "{sample_seed}",
                                oninput: move |evt| sample_seed.set(evt.value()),
                            }
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: sample_busy() || !duckdb_available(),
                                title: "{sample_title}",
                                onclick: move |_| async move {
                                    let method = match state::parse_sample_method(
                                        &sample_method(),
                                        &sample_size(),
                                        &sample_seed(),
                                    ) {
                                        Ok(m) => m,
                                        Err(e) => {
                                            sample_status.set(format!("sample failed: {e}"));
                                            return;
                                        }
                                    };
                                    sample_busy.set(true);
                                    if sample_source() == "file" {
                                        // #705 file source: upload to
                                        // OPFS, register in the worker
                                        // VFS, sample with read_csv /
                                        // read_parquet, reconstruct via
                                        // the core grid.json parser.
                                        let name = sample_file_name();
                                        let bytes = sample_file_bytes();
                                        if bytes.is_empty() {
                                            sample_status
                                                .set("pick a file first".to_string());
                                            sample_busy.set(false);
                                            return;
                                        }
                                        let preview = String::from_utf8_lossy(
                                            &bytes[..bytes.len().min(2048)],
                                        )
                                        .to_string();
                                        let plan = match state::plan_sample_file(&name, &preview)
                                        {
                                            Ok(p) => p,
                                            Err(e) => {
                                                sample_status
                                                    .set(format!("sample failed: {e}"));
                                                sample_busy.set(false);
                                                return;
                                            }
                                        };
                                        sample_status
                                            .set("uploading file to OPFS…".to_string());
                                        let result: Result<Grid, String> = async {
                                            refiners_web::projects::write_opfs_bytes(
                                                &plan.opfs_name,
                                                &bytes,
                                            )
                                            .await?;
                                            crate::duckdb::register_opfs_file(
                                                &plan.opfs_name,
                                                &plan.vfs_path,
                                            )
                                            .await
                                            .map_err(|e| e.to_string())?;
                                            let json = crate::duckdb::sample_json(
                                                &plan.source,
                                                &method,
                                            )
                                            .await
                                            .map_err(|e| e.to_string())?;
                                            let parsed =
                                                refiners_core::importer::parse_project_grid_json(
                                                    &json,
                                                )
                                                .map_err(|e| e.to_string());
                                            // Best-effort VFS cleanup:
                                            // register -> sample -> drop.
                                            let _ =
                                                crate::duckdb::drop_vfs_file(&plan.vfs_path).await;
                                            // Best-effort OPFS cleanup of
                                            // the upload dot-file.
                                            let _ = refiners_web::projects::delete_opfs_file(
                                                &plan.opfs_name,
                                            )
                                            .await;
                                            parsed
                                        }
                                        .await;
                                        match result {
                                            Ok(sampled) => {
                                                let rows = sampled.len();
                                                apply_loaded_grid(
                                                    &load_targets,
                                                    sampled,
                                                    History::new(),
                                                    String::new(),
                                                );
                                                sample_status.set(format!(
                                                    "sampled {rows} rows from '{name}' (history cleared)"
                                                ));
                                            }
                                            Err(e) => {
                                                sample_status
                                                    .set(format!("sample failed: {e}"));
                                            }
                                        }
                                        sample_busy.set(false);
                                        return;
                                    }
                                    sample_status
                                        .set("loading grid into DuckDB…".to_string());
                                    let snapshot = grid.read().clone();
                                    let mode = snapshot.mode();
                                    let names: Vec<String> =
                                        snapshot.column_model().names().to_vec();
                                    let result: Result<Grid, String> = async {
                                        crate::duckdb::load_grid_batched(
                                            &snapshot,
                                            "refine_sample_src",
                                        )
                                        .await
                                        .map_err(|e| e.to_string())?;
                                        let json = crate::duckdb::sample_json(
                                            &crate::duckdb::SampleSource::Table {
                                                name: "refine_sample_src".to_string(),
                                            },
                                            &method,
                                        )
                                        .await
                                        .map_err(|e| e.to_string())?;
                                        state::grid_from_sample_rows(&json, &names)
                                    }
                                    .await;
                                    match result {
                                        Ok(sampled) => {
                                            let rows = sampled.len();
                                            let mut sampled = sampled;
                                            sampled.set_mode(mode);
                                            // A sample is a fresh
                                            // grid: not persisted
                                            // anywhere, history
                                            // cleared (same as import).
                                            apply_loaded_grid(
                                                &load_targets,
                                                sampled,
                                                History::new(),
                                                String::new(),
                                            );
                                            sample_status.set(format!(
                                                "sampled {rows} rows (history cleared)"
                                            ));
                                        }
                                        Err(e) => {
                                            sample_status
                                                .set(format!("sample failed: {e}"));
                                        }
                                    }
                                    sample_busy.set(false);
                                },
                                "Sample current grid"
                            }
                        }
                        p { style: "{HINT_STYLE}", "{sample_status}" }
                        }
                    }
                    }
                    // ---- DuckDB acceleration diagnostics ----
                    if duckdb_proof_visible && main_tab() == state::MainTab::Sql {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Optional accelerator; each step compares pushdown results against refiners-core", "DuckDB Acceleration" }
                        div { style: "{BAR_STYLE}",
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: proof_run_disabled,
                                onclick: move |_| async move {
                                    proof_busy.set(true);
                                    let snapshot = grid.read().clone();
                                    let report =
                                        crate::duckdb::run_all_proofs(&snapshot, "refine_grid").await;
                                    proof_report.set(Some(report));
                                    proof_busy.set(false);
                                },
                                "{proof_label}"
                            }
                            span { style: "{HINT_STYLE}",
                                "proves the DuckDB pushdown pipeline against the pure-Rust reference on the current grid"
                            }
                        }
                        p { style: "{proof_status_style}", "{proof_summary_text}" }
                        {proof_rows.into_iter()}
                    }
                    }
                    // ---- milestone demo scenario ----
                    if demo_visible && main_tab() == state::MainTab::Import {
                    div { style: "{PANEL_STYLE}",
                        h3 { title: "Headless scenario against a mock recon service; no network; fully undoable", "Milestone demo" }
                        div { style: "{BAR_STYLE}",
                            button {
                                style: "{APP_BUTTON_STYLE}",
                                disabled: demo_busy(),
                                onclick: move |_| async move {
                                    demo_busy.set(true);
                                    demo_steps.set(Vec::new());
                                    match crate::demo::run_demo().await {
                                        Ok(run) => {
                                            let step_count = run.steps.len();
                                            // Surface the step log in the
                                            // collapsible list below.
                                            demo_steps.set(run.steps);
                                            // Not persisted anywhere, so the
                                            // demo grid counts as unsaved
                                            // changes (same as a fresh import).
                                            apply_loaded_grid(
                                                &load_targets,
                                                run.grid,
                                                run.history,
                                                String::new(),
                                            );
                                            demo_status.set(format!(
                                                "demo complete ({step_count} steps) — expand the step log below"
                                            ));
                                            status.set(
                                                "demo scenario loaded — every step is undoable via the header buttons"
                                                    .to_string(),
                                            );
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            demo_status.set(format!("demo failed: {e}"));
                                            status.set(format!("demo failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                    demo_busy.set(false);
                                },
                                "{demo_label}"
                            }
                            span { style: "{HINT_STYLE}",
                                "runs the full headless scenario against a mock recon service and loads the result as the current grid"
                            }
                        }
                        p { style: "{HINT_STYLE} white-space: pre-wrap;", "{demo_status}" }
                        // Collapsible step log: <details>/<summary> are
                        // natively keyboard accessible (Enter/Space
                        // toggles), so the log works without a mouse.
                        if demo_step_count > 0 {
                            details {
                                summary { style: "cursor: pointer; font-size: 0.85rem;",
                                    "Step log ({demo_step_count} steps)"
                                }
                                ol { style: "font-size: 0.85rem; margin: 4px 0; padding-left: 20px;",
                                    {demo_step_rows.into_iter()}
                                }
                            }
                        }
                    }
                    }
                    // ---- terminal query console: the
                    // 'sql' command is the SQL panel's capability in
                    // console form, so the terminal shares the
                    // sql-input module gate (fail-open, one
                    // resolution point) instead of a new module id.
                    if sql_panel_visible && main_tab() == state::MainTab::Sql {
                    TerminalPanel {
                        grid: grid_snapshot.clone(),
                        duckdb_available: duckdb_available(),
                    }
                    }
                }
            }
            footer { class: "refiners-footer",
                details {
                    summary { style: "cursor: pointer; font-size: 0.8rem; color: var(--muted);", "Disclaimers and privacy notes" }
                    div { style: "font-size: 0.8rem; color: var(--muted); max-width: 960px; line-height: 1.5;",
                        p { "Data protection: transformations reduce disclosure risk but do not guarantee anonymity. Evaluate linkage, inference, small-group, and differencing risks before release; undo history and exports can retain original values. Pseudonym mappings stay only in this tab's memory and are not included in checkpoints or exports — clear history before sharing and review exported files separately." }
                        p { "AI: off by default. Remote AI requires HTTPS, an exact-host allowlist, and explicit risk acceptance. Only messages visible in the chat are sent; grids, mappings, checkpoints, and ambient browser credentials are never included. Requests reject redirects and omit credentials; replies are text suggestions only and never execute operations." }
                        p { "URL fetch and reconciliation: optional headers are sent with every request, stay in this tab's memory, and are never saved in checkpoints, history, or the HTTP cache; redirects are rejected so credentials are not forwarded. Browser clients can only reach services that send CORS headers." }
                        p { "History extract: extracted JSON can contain old cell values and reconciliation data — review it before sharing." }
                    }
                }
            }
        }
    }
}
