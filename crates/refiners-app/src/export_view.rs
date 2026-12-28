//! Export panel (wasm32 only): exporter selector, per-exporter options,
//! on-demand preview, and browser download.
//!
//! All export logic lives in `state.rs` (target-agnostic, host-tested);
//! this module only wires dioxus signals/events to it and implements the
//! browser download. The download flow is hand-rolled on web-sys (Blob +
//! object URL + temporary anchor click) because neither dioxus nor a
//! dedicated crate provides this small flow without pulling in a larger
//! framework.

use dioxus::prelude::*;
use refiners_core::{Grid, History};
use wasm_bindgen::JsCast;

use crate::state::{self, ExporterKind, ExportOptions};

const PANEL_STYLE: &str =
    "border: 1px solid #ddd; border-radius: 4px; padding: 8px; margin-bottom: 12px;";
const BAR_STYLE: &str = "display: flex; gap: 6px; align-items: center; margin: 6px 0; flex-wrap: wrap;";
const BUTTON_STYLE: &str = "font-size: 0.9rem; padding: 3px 10px;";
const STATUS_OK_STYLE: &str = "color: #067d06;";
const STATUS_ERR_STYLE: &str = "color: #b00020;";
const HINT_STYLE: &str = "font-size: 0.8rem; color: #666;";
const TEXTAREA_STYLE: &str =
    "width: 100%; font-family: ui-monospace, monospace; box-sizing: border-box;";

/// The Export section: format selector, per-format options, preview,
/// copy-to-clipboard and download. `grid` and `history` are render-time
/// snapshots passed from `App`; `kind` is the last-used format signal
/// owned by `App` so the choice survives panel remounts. `facet_labels`
/// is the current facet column's value-label overlay (#1011), applied to
/// the facet exports. `duckdb_available` gates the DuckDB-accelerated
/// export section (compressed CSV/TSV, JSON/NDJSON and Parquet families).
/// `view_rows` is the complete filtered/sorted original-index stream, not
/// the current rendering page; `view_active` enables the optional scope.
#[component]
pub fn ExportPanel(
    grid: Grid,
    history: History,
    kind: Signal<ExporterKind>,
    view_rows: Vec<usize>,
    view_active: bool,
    view_valid: bool,
    all_row_count: usize,
    facet_labels: refiners_core::facet::FacetValueLabels,
    duckdb_available: bool,
) -> Element {
    // `Signal` is `Copy`; shadow the prop with a mutable binding for the
    // setters (props themselves are immutable).
    let mut kind = kind;
    let mut opts = use_signal(ExportOptions::default);
    let mut export_filtered = use_signal(|| false);
    let mut preview = use_signal(String::new);
    let mut status = use_signal(String::new);
    let mut status_is_error = use_signal(|| false);
    // #985: DuckDB-accelerated compressed export options (CSV/TSV and
    // JSON/NDJSON families share the compression codecs).
    let mut duckdb_delimiter = use_signal(|| crate::duckdb::CsvDelimiter::Comma);
    let mut duckdb_compression = use_signal(|| crate::duckdb::CsvCompression::None);
    let mut duckdb_base_name = use_signal(|| "refiners-export".to_string());
    let mut duckdb_status = use_signal(String::new);
    let mut duckdb_busy = use_signal(|| false);
    // Export family: CSV/TSV, JSON/NDJSON or Parquet. CSV/JSON share
    // the whole-file compression codecs; Parquet carries its own
    // column-chunk codec (no file-name suffix, constant MIME).
    let mut duckdb_family = use_signal(|| state::DuckDbExportFamily::Csv);
    let mut duckdb_layout = use_signal(|| crate::duckdb::JsonLayout::Ndjson);
    // Parquet column-chunk codec (snappy is the engine default).
    let mut duckdb_parquet_compression =
        use_signal(|| crate::duckdb::ParquetCompression::Snappy);
    // #468: saved export templates (beyond-parity extension — master
    // has no multi-template save/load). Persisted in the OPFS
    // `export_templates.json` sidecar via `refiners_web::projects`.
    let mut saved_templates =
        use_signal(std::collections::BTreeMap::<String, String>::new);
    let mut template_name_input = use_signal(String::new);
    let mut selected_template = use_signal(String::new);
    let mut templates_status = use_signal(String::new);
    let mut templates_status_is_error = use_signal(|| false);

    // Load the saved templates once at mount; the save/delete handlers
    // refresh the list after each mutation.
    use_future(move || async move {
        match refiners_web::projects::load_templates().await {
            Ok(templates) => saved_templates.set(templates),
            Err(e) => {
                templates_status.set(format!("cannot load saved templates: {e}"));
                templates_status_is_error.set(true);
            }
        }
    });

    // Render-time snapshots.
    let kind_value = kind();
    let opts_snapshot = opts.read().clone();
    let scope_supported = kind_value != ExporterKind::ProjectArchive;
    let filter_export = export_filtered() && view_active && view_valid && scope_supported;
    let view_row_count = view_rows.len();
    let estimate_rows = if filter_export {
        Some(view_rows.as_slice())
    } else {
        None
    };
    let scope_text = if !scope_supported {
        "Project archives always include all rows and full history".to_string()
    } else if !view_valid {
        "Current view is invalid; filtered export is unavailable".to_string()
    } else if view_active {
        format!("{view_row_count} of {all_row_count} rows, across all pages")
    } else {
        "No filter or sort is active".to_string()
    };
    let ext = kind_value.extension();
    let download_label = format!("Download .{ext}");
    let status_style = if status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    // Pre-export size estimate (heuristic, host-tested in state.rs) with
    // a warning style above the large-output threshold.
    let estimated_bytes =
        state::estimate_export_size_for_rows(&grid, kind_value, estimate_rows);
    let estimate_text = format!(
        "estimated output ~{}",
        refiners_web::quota::format_bytes(estimated_bytes as u64)
    );
    let estimate_warn = estimated_bytes > state::EXPORT_SIZE_WARN_BYTES;
    let estimate_style = if estimate_warn {
        STATUS_ERR_STYLE
    } else {
        HINT_STYLE
    };

    // Format selector options (with per-format tooltips).
    let kind_options: Vec<Element> = ExporterKind::ALL
        .iter()
        .map(|k| {
            let selected = *k == kind_value;
            let label = k.label();
            let description = k.description();
            rsx! {
                option {
                    key: "{label}",
                    value: "{label}",
                    selected: selected,
                    title: "{description}",
                    "{label}"
                }
            }
        })
        .collect();

    // The panel receives grid/history snapshot props; each handler moves
    // its own clone (Grid and History are not Copy).
    let grid_for_preview = grid.clone();
    let grid_for_download = grid.clone();
    let grid_for_copy = grid.clone();
    let view_rows_for_preview = view_rows.clone();
    let view_rows_for_download = view_rows.clone();
    let view_rows_for_copy = view_rows.clone();
    let history_for_preview = history.clone();
    let history_for_download = history.clone();
    let history_for_copy = history.clone();
    // #1011: the facet-label overlay applied to facet exports; each
    // handler moves its own clone (FacetValueLabels is not Copy).
    let labels_for_preview = facet_labels.clone();
    let labels_for_download = facet_labels.clone();
    let labels_for_copy = facet_labels.clone();

    // Live template validation (parse-level) plus a column reference
    // hint built from the actual grid — only rendered for the Template
    // exporter. Re-computed on each render, so it updates as the user
    // types.
    let (template_msg, template_msg_style) = if kind_value == ExporterKind::Template {
        match state::validate_template_source(&opts_snapshot.template) {
            Ok(()) => ("template parses OK".to_string(), STATUS_OK_STYLE),
            Err(e) => (format!("template error: {e}"), STATUS_ERR_STYLE),
        }
    } else {
        (String::new(), STATUS_OK_STYLE)
    };
    let template_hint = {
        let cols = grid.column_model().names().join(", ");
        format!(
            "Available values: rows (row objects keyed by column name), columns (column names), row_count. This grid's columns: {cols}. Reference a cell inside a for loop over rows as: "
        ) + "{{ row[\"<column>\"] }}"
    };

    // Facet exporters pick the column whose facets are exported. The
    // stored index is clamped into the current width for display (the
    // export clamps too, so a stale index cannot fail the export).
    let facet_column =
        state::clamp_column_index(opts_snapshot.facet_column, grid.column_model().len());
    let facet_column_options =
        crate::app::column_options(grid.column_model().names(), facet_column);
    // #4518: RDF syntax radio options. The outer map borrows the
    // signal; the inner move closures copy it (Signal is Copy), the
    // same pattern as the app's pre-built button vectors. The syntax
    // enum is core's RdfSyntax; the labels come from the app-layer
    // free helper (inherent impls on a foreign type are impossible).
    let rdf_syntax_options: Vec<Element> = state::RDF_SYNTAXES
        .iter()
        .map(|syntax| {
            let sel = *syntax == opts().rdf_syntax;
            let label = state::rdf_syntax_label(*syntax);
            rsx! {
                label {
                    input {
                        r#type: "radio",
                        name: "rdf-syntax",
                        checked: sel,
                        oninput: move |_| opts.write().rdf_syntax = *syntax,
                    }
                    " {label}"
                }
            }
        })
        .collect();

    // MARC ISO 2709 encoding radios (Auto / MARC-8 / UTF-8). By-value
    // into_iter so the inner move closures capture the Copy encoding,
    // never a reference (the duckdb radios' pattern). Shown only for
    // the ISO 2709 format: UNIMARC is always UTF-8 and Aleph sequential
    // is text.
    let marc_encoding_options: Vec<Element> = state::MARC_EXPORT_ENCODINGS
        .into_iter()
        .map(|encoding| {
            let sel = encoding == opts().marc_encoding;
            let label = state::marc_export_encoding_label(encoding);
            rsx! {
                label {
                    input {
                        r#type: "radio",
                        name: "marc-export-encoding",
                        checked: sel,
                        oninput: move |_| opts.write().marc_encoding = encoding,
                    }
                    " {label}"
                }
            }
        })
        .collect();
    // All three MARC formats share the repeat-separator option and the
    // column-shape hint.
    let is_marc = matches!(
        kind_value,
        ExporterKind::MarcIso2709 | ExporterKind::MarcUnimarc | ExporterKind::MarcAlephseq
    );

    // #985: DuckDB-accelerated export radios (delimiter x compression)
    // and the live file-name preview. By-value into_iter so the inner
    // move closures capture Copy values, never references.
    let duckdb_delimiter_options: Vec<Element> = [
        crate::duckdb::CsvDelimiter::Comma,
        crate::duckdb::CsvDelimiter::Tab,
    ]
    .into_iter()
    .map(|d| {
        let sel = d == duckdb_delimiter();
        let label = d.as_str();
        rsx! {
            label {
                input {
                    r#type: "radio",
                    name: "duckdb-delimiter",
                    checked: sel,
                    oninput: move |_| duckdb_delimiter.set(d),
                }
                " {label}"
            }
        }
    })
    .collect();
    let duckdb_compression_options: Vec<Element> = [
        crate::duckdb::CsvCompression::None,
        crate::duckdb::CsvCompression::Gzip,
        crate::duckdb::CsvCompression::Zstd,
    ]
    .into_iter()
    .map(|c| {
        let sel = c == duckdb_compression();
        let label = c.as_str();
        rsx! {
            label {
                input {
                    r#type: "radio",
                    name: "duckdb-compression",
                    checked: sel,
                    oninput: move |_| duckdb_compression.set(c),
                }
                " {label}"
            }
        }
    })
    .collect();
    let duckdb_file_name_preview = match duckdb_family() {
        state::DuckDbExportFamily::Csv => state::duckdb_csv_file_name(
            &duckdb_base_name(),
            duckdb_delimiter(),
            duckdb_compression(),
        ),
        state::DuckDbExportFamily::Json => state::duckdb_json_file_name(
            &duckdb_base_name(),
            duckdb_layout(),
            duckdb_compression(),
        ),
        state::DuckDbExportFamily::Parquet => {
            state::duckdb_parquet_file_name(&duckdb_base_name())
        }
    }
    .unwrap_or_else(|e| format!("invalid base name: {e}"));
    // Family radios, same by-value into_iter pattern as the
    // delimiter/compression radios.
    let duckdb_family_options: Vec<Element> = state::DuckDbExportFamily::ALL
        .into_iter()
        .map(|family| {
            let sel = family == duckdb_family();
            let label = family.label();
            rsx! {
                label {
                    input {
                        r#type: "radio",
                        name: "duckdb-family",
                        checked: sel,
                        oninput: move |_| duckdb_family.set(family),
                    }
                    " {label}"
                }
            }
        })
        .collect();
    let duckdb_layout_options: Vec<Element> = [
        crate::duckdb::JsonLayout::Ndjson,
        crate::duckdb::JsonLayout::Array,
    ]
    .into_iter()
    .map(|l| {
        let sel = l == duckdb_layout();
        let label = l.as_str();
        rsx! {
            label {
                input {
                    r#type: "radio",
                    name: "duckdb-layout",
                    checked: sel,
                    oninput: move |_| duckdb_layout.set(l),
                }
                " {label}"
            }
        }
    })
    .collect();
    // Parquet column-chunk codec radios (six CLI-validated codecs;
    // snappy is the engine default). By-value into_iter like the
    // other radio groups.
    let duckdb_parquet_codec_options: Vec<Element> = [
        crate::duckdb::ParquetCompression::Uncompressed,
        crate::duckdb::ParquetCompression::Snappy,
        crate::duckdb::ParquetCompression::Gzip,
        crate::duckdb::ParquetCompression::Zstd,
        crate::duckdb::ParquetCompression::Lz4,
        crate::duckdb::ParquetCompression::Brotli,
    ]
    .into_iter()
    .map(|c| {
        let sel = c == duckdb_parquet_compression();
        let label = c.as_str();
        rsx! {
            label {
                input {
                    r#type: "radio",
                    name: "duckdb-parquet-codec",
                    checked: sel,
                    oninput: move |_| duckdb_parquet_compression.set(c),
                }
                " {label}"
            }
        }
    })
    .collect();
    // #468: saved-template picker options. The names live in a local
    // Vec so the rsx! option nodes can borrow them (same pattern as
    // `column_options`); BTreeMap keys are already sorted.
    let saved_template_names: Vec<String> = saved_templates().keys().cloned().collect();
    let template_options: Vec<Element> = saved_template_names
        .iter()
        .map(|name| {
            let sel = name == &selected_template();
            rsx! {
                option { key: "{name}", value: "{name}", selected: sel, "{name}" }
            }
        })
        .collect();
    let templates_status_style = if templates_status_is_error() {
        STATUS_ERR_STYLE
    } else {
        STATUS_OK_STYLE
    };
    // The DuckDB export handler moves its own grid clone (Grid is not
    // Copy); the panel prop is a render-time snapshot.
    let grid_for_duckdb = grid.clone();
    let view_rows_for_duckdb = view_rows.clone();

    rsx! {
        div { style: "{PANEL_STYLE}",
            h3 { "Export" }
            div { style: "{BAR_STYLE}",
                label { "Format:" }
                select {
                    aria_label: "Export format",
                    style: "{BUTTON_STYLE}",
                    onchange: move |evt| {
                        if let Some(k) = ExporterKind::from_label(&evt.value()) {
                            kind.set(k);
                            preview.set(String::new());
                            status.set(String::new());
                            status_is_error.set(false);
                        }
                    },
                    {kind_options.into_iter()}
                }
                span { style: "{estimate_style}", "{estimate_text}" }
                if estimate_warn {
                    span { style: "{STATUS_ERR_STYLE}",
                        "— large output; the browser tab may struggle"
                    }
                }
            }
            div { style: "{BAR_STYLE}",
                label {
                    input {
                        r#type: "checkbox",
                        disabled: !scope_supported || !view_active || !view_valid,
                        checked: filter_export,
                        oninput: move |evt| {
                            export_filtered.set(evt.checked());
                            preview.set(String::new());
                            status.set(String::new());
                            status_is_error.set(false);
                        },
                    }
                    " Export only filtered/sorted rows"
                }
                span { style: "{HINT_STYLE}", "{scope_text}" }
            }
            p { style: "{HINT_STYLE}", "{kind_value.description()}" }
            // Expandable per-format help (what the format is for, when
            // to use it). <details>/<summary> are natively keyboard
            // accessible; the text itself is host-tested in state.rs.
            details {
                summary { style: "cursor: pointer; font-size: 0.85rem;",
                    "About this format"
                }
                p { style: "{HINT_STYLE} white-space: pre-wrap;",
                    "{kind_value.help_text()}"
                }
            }
            div { style: "{BAR_STYLE}",
                button {
                    style: "{BUTTON_STYLE}",
                    onclick: move |_| {
                        let mut o = state::scoped_export_options(
                            &opts(),
                            &view_rows_for_preview,
                            filter_export,
                        );
                        o.facet_labels = labels_for_preview.clone();
                        match state::run_export(kind(), &grid_for_preview, &history_for_preview, &o) {
                            Ok(output) => {
                                preview.set(state::preview_export(kind(), &output));
                                status.set(format!("preview refreshed — {} bytes", output.len()));
                                status_is_error.set(false);
                            }
                            Err(e) => {
                                status.set(format!("export failed: {e}"));
                                status_is_error.set(true);
                            }
                        }
                    },
                    "Preview"
                }
                button {
                    class: "refiners-btn-primary",
                    style: "{BUTTON_STYLE}",
                    onclick: move |_| {
                        let mut o = state::scoped_export_options(
                            &opts(),
                            &view_rows_for_download,
                            filter_export,
                        );
                        o.facet_labels = labels_for_download.clone();
                        match state::run_export(kind(), &grid_for_download, &history_for_download, &o) {
                            Ok(output) => {
                                // Keep the preview in sync with what is downloaded.
                                preview.set(state::preview_export(kind(), &output));
                                // #4518: the RDF syntax decides the
                                // file extension (.rdf / .ttl / .jsonld)
                                // and the MIME type; other kinds use
                                // the kind-level defaults.
                                let filename = state::export_filename(kind(), &opts());
                                let mime = if kind() == ExporterKind::Rdf {
                                    state::rdf_syntax_mime_type(opts().rdf_syntax)
                                } else {
                                    state::export_mime_type(kind())
                                };
                                let result = if kind().is_binary() {
                                    download_bytes_file(&filename, &output, mime)
                                } else {
                                    download_text_file(
                                        &filename,
                                        &String::from_utf8_lossy(&output),
                                        mime,
                                    )
                                };
                                match result {
                                    Ok(()) => {
                                        status.set(format!(
                                            "downloaded {filename} ({} bytes)",
                                            output.len()
                                        ));
                                        status_is_error.set(false);
                                    }
                                    Err(e) => {
                                        status.set(format!("download failed: {e}"));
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
                    "{download_label}"
                }
                // Copy to clipboard for text formats (binary formats
                // have no text to copy).
                if !kind_value.is_binary() {
                    button {
                        style: "{BUTTON_STYLE}",
                        onclick: move |_| {
                            let grid_for_copy = grid_for_copy.clone();
                            let history_for_copy = history_for_copy.clone();
                            let labels_for_copy = labels_for_copy.clone();
                            let view_rows_for_copy = view_rows_for_copy.clone();
                            async move {
                            let mut o = state::scoped_export_options(
                                &opts(),
                                &view_rows_for_copy,
                                filter_export,
                            );
                            o.facet_labels = labels_for_copy;
                            match state::run_export(kind(), &grid_for_copy, &history_for_copy, &o) {
                                Ok(output) => {
                                    let text = String::from_utf8_lossy(&output).to_string();
                                    match refiners_web::clipboard::write_text(&text).await {
                                        Ok(()) => {
                                            status.set(format!(
                                                "copied {} bytes to the clipboard",
                                                text.len()
                                            ));
                                            status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            status.set(format!("copy failed: {e}"));
                                            status_is_error.set(true);
                                        }
                                    }
                                }
                                Err(e) => {
                                    status.set(format!("export failed: {e}"));
                                    status_is_error.set(true);
                                }
                            }
                            }
                        },
                        "Copy to clipboard"
                    }
                }
            }
            // ---- per-format options ----
            if kind_value == ExporterKind::Csv
                || kind_value == ExporterKind::Tsv
                || kind_value == ExporterKind::Xlsx
                || kind_value == ExporterKind::Ods
            {
                div { style: "{BAR_STYLE}",
                    label {
                        input {
                            r#type: "checkbox",
                            checked: opts().include_header,
                            oninput: move |evt| opts.write().include_header = evt.checked(),
                        }
                        " include header row"
                    }
                }
            }
            if kind_value == ExporterKind::Csv || kind_value == ExporterKind::Tsv {
                div { style: "{BAR_STYLE}",
                    label { "Columns (0-based indices, comma-separated; empty = all):" }
                    input {
                        r#type: "text",
                        style: "{BUTTON_STYLE}",
                        value: "{opts_snapshot.csv_columns}",
                        oninput: move |evt| opts.write().csv_columns = evt.value(),
                    }
                }
                div { style: "{BAR_STYLE}",
                    label { "Date format (letters y M d H m s; empty = ISO):" }
                    input {
                        r#type: "text",
                        style: "{BUTTON_STYLE}",
                        placeholder: "e.g. yyyy-MM-dd",
                        value: "{opts_snapshot.csv_date_format}",
                        oninput: move |evt| opts.write().csv_date_format = evt.value(),
                    }
                }
                div { style: "{BAR_STYLE}",
                    label {
                        input {
                            r#type: "checkbox",
                            checked: opts().csv_quote_all,
                            oninput: move |evt| opts.write().csv_quote_all = evt.checked(),
                        }
                        " Always quote text (#1494: quote every field, like master's quoteAll)"
                    }
                }
            }
            if kind_value == ExporterKind::Xlsx {
                div { style: "{BAR_STYLE}",
                    label { "Sheet name:" }
                    input {
                        r#type: "text",
                        style: "{BUTTON_STYLE}",
                        value: "{opts_snapshot.xlsx_sheet_name}",
                        oninput: move |evt| opts.write().xlsx_sheet_name = evt.value(),
                    }
                }
            }
            if kind_value == ExporterKind::Ods {
                div { style: "{BAR_STYLE}",
                    label { "Sheet name:" }
                    input {
                        r#type: "text",
                        style: "{BUTTON_STYLE}",
                        value: "{opts_snapshot.ods_sheet_name}",
                        oninput: move |evt| opts.write().ods_sheet_name = evt.value(),
                    }
                }
            }
            if kind_value == ExporterKind::MarcIso2709 {
                div { style: "{BAR_STYLE}",
                    label { "Encoding (ISO 2709 output):" }
                    {marc_encoding_options.into_iter()}
                }
            }
            if is_marc {
                div { style: "{BAR_STYLE}",
                    label { "Repeat separator (splits joined values back into repeated subfields; empty = keep joined; whitespace is significant):" }
                    input {
                        r#type: "text",
                        style: "{BUTTON_STYLE}",
                        value: "{opts_snapshot.marc_repeat_separator}",
                        oninput: move |evt| opts.write().marc_repeat_separator = evt.value(),
                    }
                }
            }
            if kind_value == ExporterKind::FacetsCsv || kind_value == ExporterKind::FacetsJson {
                div { style: "{BAR_STYLE}",
                    label { "Column (whose facets are exported):" }
                    select {
                        style: "{BUTTON_STYLE}",
                        onchange: move |evt| {
                            if let Ok(i) = evt.value().parse::<usize>() {
                                opts.write().facet_column = i;
                            }
                        },
                        {facet_column_options.into_iter()}
                    }
                }
            }
            if kind_value == ExporterKind::Rdf {
                // #4518: syntax picker plus the namespace prefixes.
                // All four syntaxes dispatch through core's
                // grid_to_rdf; serializer failures surface as export
                // errors in the status line.
                div { style: "{BAR_STYLE}",
                    label { "Syntax:" }
                    {rdf_syntax_options.into_iter()}
                }
                div { style: "{BAR_STYLE}",
                    label { "Subject prefix:" }
                    input {
                        r#type: "text",
                        style: "{BUTTON_STYLE}",
                        value: "{opts_snapshot.rdf_subject_prefix}",
                        oninput: move |evt| {
                            opts.write().rdf_subject_prefix = evt.value()
                        },
                    }
                }
                div { style: "{BAR_STYLE}",
                    label { "Predicate prefix:" }
                    input {
                        r#type: "text",
                        style: "{BUTTON_STYLE}",
                        value: "{opts_snapshot.rdf_predicate_prefix}",
                        oninput: move |evt| {
                            opts.write().rdf_predicate_prefix = evt.value()
                        },
                    }
                }
            }
            if kind_value == ExporterKind::Sql {
                div { style: "{BAR_STYLE}",
                    label { "Table name:" }
                    input {
                        r#type: "text",
                        style: "{BUTTON_STYLE}",
                        value: "{opts_snapshot.sql_table_name}",
                        oninput: move |evt| opts.write().sql_table_name = evt.value(),
                    }
                    label {
                        input {
                            r#type: "checkbox",
                            checked: opts().sql_include_create,
                            oninput: move |evt| opts.write().sql_include_create = evt.checked(),
                        }
                        " CREATE TABLE"
                    }
                    label {
                        input {
                            r#type: "checkbox",
                            checked: opts().sql_include_drop,
                            oninput: move |evt| opts.write().sql_include_drop = evt.checked(),
                        }
                        " DROP TABLE IF EXISTS"
                    }
                }
            }
            if kind_value == ExporterKind::Template {
                div {
                    div { style: "{BAR_STYLE}",
                        label { "Template (minijinja):" }
                        label {
                            input {
                                r#type: "checkbox",
                                checked: opts().template_html,
                                oninput: move |evt| opts.write().template_html = evt.checked(),
                            }
                            " HTML output (auto-escape)"
                        }
                        label {
                            input {
                                r#type: "checkbox",
                                checked: opts().template_skip_blank,
                                oninput: move |evt| {
                                    opts.write().template_skip_blank = evt.checked()
                                },
                            }
                            " Skip blank values (#1870: blank cells are omitted from rows; all-blank rows are dropped)"
                        }
                    }
                    textarea {
                        style: "{TEXTAREA_STYLE} height: 80px;",
                        value: "{opts_snapshot.template}",
                        oninput: move |evt| opts.write().template = evt.value(),
                    }
                    p { style: "{template_msg_style}", "{template_msg}" }
                    p { style: "{HINT_STYLE}", "{template_hint}" }
                    // #468: saved templates (OPFS sidecar) — pick and
                    // load, save the current source under a name, or
                    // delete. Handlers re-read the sidecar before
                    // mutating so concurrent tabs cannot clobber each
                    // other's entries silently.
                    div { style: "{BAR_STYLE}",
                        label { "Saved templates:" }
                        select {
                            style: "{BUTTON_STYLE}",
                            onchange: move |evt| selected_template.set(evt.value()),
                            option { value: "", "— choose —" }
                            {template_options.into_iter()}
                        }
                        button {
                            style: "{BUTTON_STYLE}",
                            disabled: selected_template().is_empty(),
                            onclick: move |_| {
                                let name = selected_template();
                                if let Some(source) = saved_templates().get(&name) {
                                    opts.write().template = source.clone();
                                    templates_status
                                        .set(format!("loaded template '{name}'"));
                                    templates_status_is_error.set(false);
                                }
                            },
                            "Load"
                        }
                        input {
                            r#type: "text",
                            style: "{BUTTON_STYLE}",
                            placeholder: "template name",
                            value: "{template_name_input}",
                            oninput: move |evt| template_name_input.set(evt.value()),
                        }
                        button {
                            style: "{BUTTON_STYLE}",
                            onclick: move |_| {
                                async move {
                                    let name = match state::validate_template_name(
                                        &template_name_input(),
                                    ) {
                                        Ok(name) => name,
                                        Err(e) => {
                                            templates_status.set(e);
                                            templates_status_is_error.set(true);
                                            return;
                                        }
                                    };
                                    let source = opts().template;
                                    let result: Result<
                                        std::collections::BTreeMap<String, String>,
                                        String,
                                    > = async {
                                        let mut templates =
                                            refiners_web::projects::load_templates().await?;
                                        if !templates.contains_key(&name)
                                            && templates.len()
                                                >= refiners_web::projects::MAX_TEMPLATES
                                        {
                                            return Err(format!(
                                                "template budget reached ({} saved); delete one first",
                                                refiners_web::projects::MAX_TEMPLATES
                                            ));
                                        }
                                        templates.insert(name.clone(), source.clone());
                                        refiners_web::projects::save_templates(&templates)
                                            .await?;
                                        Ok(templates)
                                    }
                                    .await;
                                    match result {
                                        Ok(templates) => {
                                            saved_templates.set(templates);
                                            selected_template.set(name.clone());
                                            templates_status
                                                .set(format!("saved template '{name}'"));
                                            templates_status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            templates_status
                                                .set(format!("cannot save template: {e}"));
                                            templates_status_is_error.set(true);
                                        }
                                    }
                                }
                            },
                            "Save"
                        }
                        button {
                            style: "{BUTTON_STYLE}",
                            disabled: selected_template().is_empty(),
                            onclick: move |_| {
                                async move {
                                    let name = selected_template();
                                    if name.is_empty() {
                                        return;
                                    }
                                    let result: Result<
                                        std::collections::BTreeMap<String, String>,
                                        String,
                                    > = async {
                                        let mut templates =
                                            refiners_web::projects::load_templates().await?;
                                        templates.remove(&name);
                                        refiners_web::projects::save_templates(&templates)
                                            .await?;
                                        Ok(templates)
                                    }
                                    .await;
                                    match result {
                                        Ok(templates) => {
                                            saved_templates.set(templates);
                                            selected_template.set(String::new());
                                            templates_status
                                                .set(format!("deleted template '{name}'"));
                                            templates_status_is_error.set(false);
                                        }
                                        Err(e) => {
                                            templates_status.set(format!(
                                                "cannot delete template: {e}"
                                            ));
                                            templates_status_is_error.set(true);
                                        }
                                    }
                                }
                            },
                            "Delete"
                        }
                    }
                    p { style: "{templates_status_style}", "{templates_status}" }
                }
            }
            // ---- DuckDB-accelerated compressed export (#985 + Parquet) ----
            div { style: "margin: 8px 0; border-top: 1px solid #eee; padding-top: 6px;",
                h4 { title: "COPY TO export from the DuckDB engine; accelerated JSON is engine-shaped — use the canonical JSON exporter when OpenRefine parity matters", "DuckDB accelerated export (CSV/TSV, JSON/NDJSON, Parquet)" }
                if duckdb_available {
                    div { style: "{BAR_STYLE}",
                        label { "Family:" }
                        {duckdb_family_options.into_iter()}
                        if duckdb_family() == state::DuckDbExportFamily::Csv {
                            label { "Format:" }
                            {duckdb_delimiter_options.into_iter()}
                            label { "Compression:" }
                            {duckdb_compression_options.into_iter()}
                        } else {
                            if duckdb_family() == state::DuckDbExportFamily::Json {
                                label { "Layout:" }
                                {duckdb_layout_options.into_iter()}
                                label { "Compression:" }
                                {duckdb_compression_options.into_iter()}
                            } else {
                                label { "Codec:" }
                                {duckdb_parquet_codec_options.into_iter()}
                            }
                        }
                    }
                    div { style: "{BAR_STYLE}",
                        label { "Base name:" }
                        input {
                            r#type: "text",
                            style: "{BUTTON_STYLE}",
                            value: "{duckdb_base_name}",
                            oninput: move |evt| duckdb_base_name.set(evt.value()),
                        }
                        button {
                            style: "{BUTTON_STYLE}",
                            disabled: duckdb_busy(),
                            onclick: move |_| {
                                // Clone in the FnMut body, before the
                                // async block: `async move` would
                                // otherwise move grid_for_duckdb itself
                                // out of the captured variable on the
                                // first call (E0507).
                                let grid = grid_for_duckdb.clone();
                                let view_rows = view_rows_for_duckdb.clone();
                                async move {
                                let base = duckdb_base_name();
                                let family = duckdb_family();
                                let delimiter = duckdb_delimiter();
                                let layout = duckdb_layout();
                                let compression = duckdb_compression();
                                let parquet_codec = duckdb_parquet_compression();
                                duckdb_busy.set(true);
                                duckdb_status.set("loading grid into DuckDB…".to_string());
                                let export_opts = state::scoped_export_options(
                                    &opts(),
                                    &view_rows,
                                    filter_export,
                                );
                                let grid = match state::grid_for_export_rows(
                                    &grid,
                                    export_opts.rows.as_deref(),
                                ) {
                                    Ok(grid) => grid.into_owned(),
                                    Err(e) => {
                                        duckdb_status.set(format!("DuckDB export failed: {e}"));
                                        duckdb_busy.set(false);
                                        return;
                                    }
                                };
                                // Load the current grid, then COPY TO a
                                // CSV/TSV, JSON/NDJSON or Parquet file
                                // and pull the bytes back for the
                                // download. All three executors return
                                // the shared ExportDownload alias, so
                                // one match covers all families.
                                let result: Result<
                                    crate::duckdb::ExportDownload,
                                    crate::duckdb::DuckDbError,
                                > = async {
                                    crate::duckdb::load_grid_batched(&grid, "refine_csv_export")
                                        .await?;
                                    match family {
                                        state::DuckDbExportFamily::Csv => {
                                            crate::duckdb::csv_export_download(
                                                "refine_csv_export",
                                                &base,
                                                grid.column_model().names(),
                                                delimiter,
                                                compression,
                                            )
                                            .await
                                        }
                                        state::DuckDbExportFamily::Json => {
                                            crate::duckdb::json_export_download(
                                                "refine_csv_export",
                                                &base,
                                                grid.column_model().names(),
                                                layout,
                                                compression,
                                            )
                                            .await
                                        }
                                        state::DuckDbExportFamily::Parquet => {
                                            crate::duckdb::parquet_compressed_export_download(
                                                "refine_csv_export",
                                                &base,
                                                grid.column_model().names(),
                                                parquet_codec,
                                            )
                                            .await
                                        }
                                    }
                                }
                                .await;
                                match result {
                                    Ok(download) => {
                                        let name = download.file_name.clone();
                                        let n = download.bytes.len();
                                        match download_bytes_file(
                                            &download.file_name,
                                            &download.bytes,
                                            download.mime_type,
                                        ) {
                                            Ok(()) => duckdb_status.set(format!(
                                                "downloaded {name} ({n} bytes)"
                                            )),
                                            Err(e) => duckdb_status
                                                .set(format!("download failed: {e}")),
                                        }
                                    }
                                    Err(e) => duckdb_status
                                        .set(format!("DuckDB export failed: {e}")),
                                }
                                duckdb_busy.set(false);
                                }
                            },
                            "Download via DuckDB"
                        }
                    }
                    p { style: "{HINT_STYLE}", "file: {duckdb_file_name_preview}" }
                    p { style: "{HINT_STYLE}", "{duckdb_status}" }
                } else {
                    p { style: "{HINT_STYLE}",
                        "DuckDB is not initialized — press Enable DuckDB in the Projects panel to use the accelerated compressed export."
                    }
                }
            }
            // ---- preview ----
            textarea {
                style: "{TEXTAREA_STYLE} height: 160px;",
                readonly: true,
                placeholder: "Click Preview to generate the export output (first 2000 chars).",
                value: "{preview}",
            }
            div { style: "font-size: 0.85rem; margin-top: 4px;",
                span { style: "{status_style}", "{status}" }
            }
            p { style: "{HINT_STYLE}", "Format and export details: docs/user-guide.md#exporting" }
        }
    }
}

/// Triggers a browser download of `blob` as `filename` via a Blob
/// object URL and a temporary anchor element click.
///
/// Hand-rolled on web-sys: no maintained crate covers this small flow
/// without pulling in a larger framework, and the API surface used here
/// (Blob, Url, Document, HtmlAnchorElement) is stable.
fn download_blob(filename: &str, blob: &web_sys::Blob) -> Result<(), String> {
    let window = web_sys::window().ok_or_else(|| "no window object".to_string())?;
    let document = window
        .document()
        .ok_or_else(|| "no document object".to_string())?;

    let url = web_sys::Url::create_object_url_with_blob(blob)
        .map_err(|e| format!("createObjectURL failed: {}", crate::app::js_error_text(&e)))?;

    let result: Result<(), String> = (|| {
        let element = document
            .create_element("a")
            .map_err(|e| format!("create_element failed: {}", crate::app::js_error_text(&e)))?;
        let anchor = element
            .dyn_ref::<web_sys::HtmlAnchorElement>()
            .ok_or_else(|| "created element is not an HtmlAnchorElement".to_string())?;
        anchor.set_href(&url);
        anchor.set_download(filename);
        let body = document
            .body()
            .ok_or_else(|| "no document body".to_string())?;
        body.append_child(anchor)
            .map_err(|e| format!("append_child failed: {}", crate::app::js_error_text(&e)))?;
        anchor.click();
        anchor.remove();
        Ok(())
    })();

    // Always revoke the object URL, even when the click flow failed.
    let _ = web_sys::Url::revoke_object_url(&url);
    result
}

/// Downloads text content as a Blob built from a single string part,
/// typed with `mime_type` via `BlobPropertyBag` so the browser and
/// downstream tools recognize the payload.
///
/// `pub(crate)` so the app header's "Save to file" button can reuse it
/// as the fallback when the File System Access API is unavailable.
pub(crate) fn download_text_file(
    filename: &str,
    content: &str,
    mime_type: &str,
) -> Result<(), String> {
    let parts = js_sys::Array::new();
    parts.push(&wasm_bindgen::JsValue::from_str(content));
    let bag = web_sys::BlobPropertyBag::new();
    bag.set_type(mime_type);
    let blob = web_sys::Blob::new_with_str_sequence_and_options(parts.as_ref(), &bag)
        .map_err(|e| format!("Blob construction failed: {}", crate::app::js_error_text(&e)))?;
    download_blob(filename, &blob)
}

/// Downloads binary content as a Blob built from a single Uint8Array
/// part (used by the binary exporters: XLSX, the project archive, and
/// the DuckDB-accelerated downloads), typed with `mime_type`.
pub(crate) fn download_bytes_file(filename: &str, content: &[u8], mime_type: &str) -> Result<(), String> {
    let array = js_sys::Uint8Array::from(content);
    let parts = js_sys::Array::new();
    parts.push(&wasm_bindgen::JsValue::from(array));
    let bag = web_sys::BlobPropertyBag::new();
    bag.set_type(mime_type);
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(parts.as_ref(), &bag)
        .map_err(|e| format!("Blob construction failed: {}", crate::app::js_error_text(&e)))?;
    download_blob(filename, &blob)
}
