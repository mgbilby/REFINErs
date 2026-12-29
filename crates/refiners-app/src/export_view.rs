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
use refiners_core::svg_charts::{
    render_scatterplot_svg, render_timeline_svg, ChartOpts, MAX_SCATTER_POINTS,
};
use refiners_core::{Grid, History};
use wasm_bindgen::JsCast;

use crate::state::{self, ExporterKind, ExportOptions};

const PANEL_STYLE: &str =
    "border: 1px solid var(--border); border-radius: 4px; padding: 8px; margin-bottom: 12px;";
const BAR_STYLE: &str = "display: flex; gap: 6px; align-items: center; margin: 6px 0; flex-wrap: wrap;";
const BUTTON_STYLE: &str = "font-size: 0.9rem; padding: 3px 10px;";
const STATUS_OK_STYLE: &str = "color: #067d06;";
const STATUS_ERR_STYLE: &str = "color: #b00020;";
const OK_BANNER_STYLE: &str = "color: #067d06; font-size: 0.85rem; margin: 6px 0;";
const ERR_BANNER_STYLE: &str =
    "background: var(--cell-error-bg); border: 1px solid var(--cell-error-fg); border-radius: 4px; padding: 6px 10px; color: var(--cell-error-fg); font-size: 0.85rem; margin: 6px 0;";
const SECTION_STYLE: &str = "margin: 8px 0; border-top: 1px solid var(--border); padding-top: 6px;";
const SUMMARY_STYLE: &str = "cursor: pointer; font-weight: 600; font-size: 0.95rem;";
const HINT_STYLE: &str = "font-size: 0.8rem; color: var(--muted);";
const TEXTAREA_STYLE: &str =
    "width: 100%; font-family: ui-monospace, monospace; box-sizing: border-box;";

/// Maximum inline SVG data-URI preview size (2 MiB); larger SVGs can still
/// download up to `refiners_export::MAX_EXPORT_OUTPUT_BYTES`.
const MAX_SVG_PRV_BYTES: usize = 2 * 1024 * 1024;
const MIN_CHART_W: usize = 160;
const MIN_CHART_H: usize = 120;
const MAX_CHART_DIM: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChartKind {
    Timeline,
    Scatter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CsvDelimKind {
    Comma,
    Tab,
    Semicolon,
    Pipe,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineEndKind {
    Lf,
    Crlf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JsonOutKind {
    Array,
    Ndjson,
}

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
    grid: Signal<Grid>,
    grid_rev: Memo<u64>,
    history: Signal<History>,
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
    let mut csv_delim = use_signal(|| {
        if *kind.peek() == ExporterKind::Tsv {
            CsvDelimKind::Tab
        } else {
            CsvDelimKind::Comma
        }
    });
    let mut csv_custom_delim = use_signal(|| ";".to_string());
    let mut csv_line_end = use_signal(|| LineEndKind::Lf);
    let mut json_fmt = use_signal(|| JsonOutKind::Array);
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
    // Collapsible SVG charts section (Timeline & Scatterplot via core svg_charts).
    let mut chart_open = use_signal(|| false);
    let mut chart_kind = use_signal(|| ChartKind::Timeline);
    let mut chart_col_x = use_signal(|| 0usize);
    let mut chart_col_y = use_signal(|| 1usize);
    let mut chart_title = use_signal(String::new);
    let mut chart_w = use_signal(|| 640usize);
    let mut chart_h = use_signal(|| 360usize);
    let mut chart_max_pts = use_signal(|| 500usize);
    let mut svg_prv = use_signal(String::new);
    let mut svg_sts = use_signal(String::new);
    let mut svg_sts_err = use_signal(|| false);
    // Collapsible domain exports section (GeoJSON via core geo_text_tools).
    let mut dom_open = use_signal(|| false);
    let mut geo_init = use_signal(|| false);
    let mut geo_lat_col = use_signal(|| 0usize);
    let mut geo_lon_col = use_signal(|| 1usize);
    let mut geo_all_props = use_signal(|| true);
    let mut geo_prop_cols = use_signal(String::new);
    let mut geo_sts = use_signal(String::new);
    let mut geo_sts_err = use_signal(|| false);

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
    let ext = if kind_value == ExporterKind::Json && json_fmt() == JsonOutKind::Ndjson {
        "ndjson"
    } else {
        kind_value.extension()
    };
    let download_label = format!("Download .{ext}");
    let csv_delim_err = if matches!(kind_value, ExporterKind::Csv | ExporterKind::Tsv) {
        resolve_csv_delim(csv_delim(), &csv_custom_delim()).err()
    } else {
        None
    };
    let (status_style, status_role) = if status_is_error() {
        (ERR_BANNER_STYLE, "alert")
    } else {
        (OK_BANNER_STYLE, "status")
    };
    let expt_grid_est = use_memo(move || {
        let _ = grid_rev();
        let fmt_kind = kind();
        let g = grid.peek();
        state::estimate_export_size_for_rows(&g, fmt_kind, None)
    });
    // Pre-export size estimate (heuristic, host-tested in state.rs) with
    // a warning style above the large-output threshold.
    let estimated_bytes = if filter_export {
        let g = grid.read();
        state::estimate_export_size_for_rows(&g, kind_value, estimate_rows)
    } else {
        expt_grid_est()
    };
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

    let view_rows_for_preview = view_rows.clone();
    let view_rows_for_download = view_rows.clone();
    let view_rows_for_copy = view_rows.clone();
    // #1011: the facet-label overlay applied to facet exports; each
    // handler moves its own clone (FacetValueLabels is not Copy).
    let labels_for_preview = facet_labels.clone();
    let labels_for_download = facet_labels.clone();
    let labels_for_copy = facet_labels.clone();

    // Live template validation (parse-level) plus a column reference
    // hint built from the actual grid — only rendered for the Template
    // exporter. Re-computed on each render, so it updates as the user
    // types.
    let (template_msg, template_msg_style, template_msg_role) =
        if kind_value == ExporterKind::Template {
            match state::validate_template_source(&opts_snapshot.template) {
                Ok(()) => ("template parses OK".to_string(), OK_BANNER_STYLE, "status"),
                Err(e) => (format!("template error: {e}"), ERR_BANNER_STYLE, "alert"),
            }
        } else {
            (String::new(), OK_BANNER_STYLE, "status")
        };
    let need_tmpl_hint = kind_value == ExporterKind::Template;
    let need_fct_cols =
        kind_value == ExporterKind::FacetsCsv || kind_value == ExporterKind::FacetsJson;
    let (template_hint, facet_column_options) = if need_tmpl_hint || need_fct_cols {
        let g = grid.read();
        let hint = if need_tmpl_hint {
            let cols = g.column_model().names().join(", ");
            format!(
                "Values: rows, columns, row_count. Safe filters: jsonize, chomp(suffix?), escape(mode?)/e (html|xml|csv|url|javascript), escape_html, escape_xml, escape_csv, escape_url, substring(start, end?), to_num, to_str, safe. Grid columns: {cols}. Cell access: "
            ) + "{{ row[\"<column>\"] }}"
        } else {
            String::new()
        };
        let fc_opts = if need_fct_cols {
            let fc = state::clamp_column_index(opts_snapshot.facet_column, g.column_model().len());
            crate::app::column_options(g.column_model().names(), fc)
        } else {
            Vec::new()
        };
        (hint, fc_opts)
    } else {
        (String::new(), Vec::new())
    };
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
    let view_rows_for_duckdb = view_rows.clone();
    let view_rows_svg_prv = view_rows.clone();
    let view_rows_svg_dl = view_rows.clone();
    let view_rows_geo_prv = view_rows.clone();
    let view_rows_geo_dl = view_rows.clone();
    // Build chart/GeoJSON column dropdowns only when their <details> section is open.
    let (
        chart_col_cnt,
        chart_x_opts,
        chart_y_opts,
        geo_lat_opts,
        geo_lon_opts,
    ) = if chart_open() || dom_open() {
        let g = grid.read();
        let names = g.column_model().names();
        let col_cnt = names.len();
        let (cx_opts, cy_opts) = if chart_open() {
            let cx = state::clamp_column_index(chart_col_x(), col_cnt);
            let cy = state::clamp_column_index(chart_col_y(), col_cnt);
            (
                crate::app::column_options(names, cx),
                crate::app::column_options(names, cy),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        let (lat_opts, lon_opts) = if dom_open() {
            let lat_i = state::clamp_column_index(geo_lat_col(), col_cnt);
            let lon_i = state::clamp_column_index(geo_lon_col(), col_cnt);
            (
                crate::app::column_options(names, lat_i),
                crate::app::column_options(names, lon_i),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        (col_cnt, cx_opts, cy_opts, lat_opts, lon_opts)
    } else {
        (0, Vec::new(), Vec::new(), Vec::new(), Vec::new())
    };
    let (svg_sts_style, svg_sts_role) = if svg_sts_err() {
        (ERR_BANNER_STYLE, "alert")
    } else {
        (OK_BANNER_STYLE, "status")
    };
    let (geo_sts_style, geo_sts_role) = if geo_sts_err() {
        (ERR_BANNER_STYLE, "alert")
    } else {
        (OK_BANNER_STYLE, "status")
    };
    let chart_is_scatter = chart_kind() == ChartKind::Scatter;
    let svg_scope = filter_export && view_active && view_valid;
    let geo_scope = filter_export && view_active && view_valid;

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
                            if k == ExporterKind::Csv {
                                csv_delim.set(CsvDelimKind::Comma);
                            } else if k == ExporterKind::Tsv {
                                csv_delim.set(CsvDelimKind::Tab);
                            }
                            preview.set(String::new());
                            status.set(String::new());
                            status_is_error.set(false);
                        }
                    },
                    {kind_options.into_iter()}
                }
                span { style: "{estimate_style}", "{estimate_text}" }
                if estimate_warn {
                    span { role: "alert", style: "{STATUS_ERR_STYLE}",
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
                        match run_panel_export(
                            kind(),
                            &grid.read(),
                            &history.read(),
                            &o,
                            csv_delim(),
                            &csv_custom_delim(),
                            csv_line_end(),
                            json_fmt(),
                        ) {
                            Ok(output) => {
                                preview.set(state::preview_export(kind(), &output));
                                status.set(format!("preview refreshed — {} bytes", output.len()));
                                status_is_error.set(false);
                            }
                            Err(e) => {
                                preview.set(String::new());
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
                        let fmt_kind = *kind.peek();
                        let opts_ref = opts.peek();
                        let mut o = state::scoped_export_options(
                            &opts_ref,
                            &view_rows_for_download,
                            filter_export,
                        );
                        o.facet_labels = labels_for_download.clone();
                        let j_fmt = *json_fmt.peek();
                        match run_panel_export(
                            fmt_kind,
                            &grid.peek(),
                            &history.peek(),
                            &o,
                            *csv_delim.peek(),
                            &csv_custom_delim.peek(),
                            *csv_line_end.peek(),
                            j_fmt,
                        ) {
                            Ok(output) => {
                                // Keep the preview in sync with what is downloaded.
                                preview.set(state::preview_export(fmt_kind, &output));
                                let (filename, mime) = expt_file_meta(fmt_kind, &opts_ref, j_fmt);
                                // Pass raw UTF-8 bytes directly to Blob via Uint8Array to avoid
                                // scanning with from_utf8_lossy and UTF-8 <-> UTF-16 transcoding.
                                let result = download_bytes_file(&filename, &output, mime);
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
                                preview.set(String::new());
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
                            let labels_for_copy = labels_for_copy.clone();
                            let view_rows_for_copy = view_rows_for_copy.clone();
                            async move {
                            let mut o = state::scoped_export_options(
                                &opts(),
                                &view_rows_for_copy,
                                filter_export,
                            );
                            o.facet_labels = labels_for_copy;
                            let res = {
                                let g = grid.read();
                                let h = history.read();
                                run_panel_export(
                                    kind(),
                                    &g,
                                    &h,
                                    &o,
                                    csv_delim(),
                                    &csv_custom_delim(),
                                    csv_line_end(),
                                    json_fmt(),
                                )
                            };
                            match res {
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
                                    preview.set(String::new());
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
            if !status().is_empty() {
                div {
                    role: "{status_role}",
                    style: "{status_style}",
                    "{status}"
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
                    label { "Delimiter:" }
                    for (delim_opt, lbl) in [
                        (CsvDelimKind::Comma, "Comma (,)"),
                        (CsvDelimKind::Tab, "Tab (\\t)"),
                        (CsvDelimKind::Semicolon, "Semicolon (;)"),
                        (CsvDelimKind::Pipe, "Pipe (|)"),
                        (CsvDelimKind::Custom, "Custom:"),
                    ] {
                        label {
                            input {
                                r#type: "radio",
                                name: "csv-delimiter",
                                checked: csv_delim() == delim_opt,
                                oninput: move |_| csv_delim.set(delim_opt),
                            }
                            " {lbl}"
                        }
                    }
                    if csv_delim() == CsvDelimKind::Custom {
                        input {
                            r#type: "text",
                            aria_label: "Custom CSV delimiter",
                            style: "{BUTTON_STYLE} width: 48px;",
                            value: "{csv_custom_delim}",
                            oninput: move |evt| csv_custom_delim.set(evt.value()),
                        }
                    }
                }
                if let Some(ref err_msg) = csv_delim_err {
                    div {
                        role: "alert",
                        style: "{ERR_BANNER_STYLE}",
                        "{err_msg}"
                    }
                }
                div { style: "{BAR_STYLE}",
                    label { "Line ending:" }
                    label {
                        input {
                            r#type: "radio",
                            name: "csv-line-ending",
                            checked: csv_line_end() == LineEndKind::Lf,
                            oninput: move |_| csv_line_end.set(LineEndKind::Lf),
                        }
                        " LF (\\n)"
                    }
                    label {
                        input {
                            r#type: "radio",
                            name: "csv-line-ending",
                            checked: csv_line_end() == LineEndKind::Crlf,
                            oninput: move |_| csv_line_end.set(LineEndKind::Crlf),
                        }
                        " CRLF (\\r\\n)"
                    }
                }
                div { style: "{BAR_STYLE}",
                    label { "Columns (0-based indices, comma-separated; empty = all):" }
                    input {
                        r#type: "text",
                        aria_label: "Export column indices",
                        style: "{BUTTON_STYLE}",
                        value: "{opts_snapshot.csv_columns}",
                        oninput: move |evt| opts.write().csv_columns = evt.value(),
                    }
                }
                div { style: "{BAR_STYLE}",
                    label { "Date format (letters y M d H m s; empty = ISO):" }
                    input {
                        r#type: "text",
                        aria_label: "Export date format",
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
            if kind_value == ExporterKind::Json {
                div { style: "{BAR_STYLE}",
                    label { "JSON layout:" }
                    label {
                        input {
                            r#type: "radio",
                            name: "json-out-fmt",
                            checked: json_fmt() == JsonOutKind::Array,
                            oninput: move |_| {
                                json_fmt.set(JsonOutKind::Array);
                                preview.set(String::new());
                                status.set(String::new());
                                status_is_error.set(false);
                            },
                        }
                        " JSON array (.json)"
                    }
                    label {
                        input {
                            r#type: "radio",
                            name: "json-out-fmt",
                            checked: json_fmt() == JsonOutKind::Ndjson,
                            oninput: move |_| {
                                json_fmt.set(JsonOutKind::Ndjson);
                                preview.set(String::new());
                                status.set(String::new());
                                status_is_error.set(false);
                            },
                        }
                        " NDJSON lines (.ndjson)"
                    }
                }
            }
            if kind_value == ExporterKind::Xlsx {
                div { style: "{BAR_STYLE}",
                    label { "Sheet name:" }
                    input {
                        r#type: "text",
                        aria_label: "XLSX sheet name",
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
                        aria_label: "ODS sheet name",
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
                        aria_label: "MARC repeat separator",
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
                        aria_label: "Facet export column",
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
                        aria_label: "RDF subject prefix",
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
                        aria_label: "RDF predicate prefix",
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
                        aria_label: "SQL table name",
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
                        aria_label: "Export template source",
                        style: "{TEXTAREA_STYLE} height: 80px;",
                        value: "{opts_snapshot.template}",
                        oninput: move |evt| opts.write().template = evt.value(),
                    }
                    div {
                        role: "{template_msg_role}",
                        style: "{template_msg_style}",
                        "{template_msg}"
                    }
                    p { style: "{HINT_STYLE}", "{template_hint}" }
                    // #468: saved templates (OPFS sidecar) — pick and
                    // load, save the current source under a name, or
                    // delete. Handlers re-read the sidecar before
                    // mutating so concurrent tabs cannot clobber each
                    // other's entries silently.
                    div { style: "{BAR_STYLE}",
                        label { "Saved templates:" }
                        select {
                            aria_label: "Saved export templates",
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
                            aria_label: "Template name to save",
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
            div { style: "margin: 8px 0; border-top: 1px solid var(--border-hairline, #e5e8ec); padding-top: 6px;",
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
                            aria_label: "DuckDB export base file name",
                            style: "{BUTTON_STYLE}",
                            value: "{duckdb_base_name}",
                            oninput: move |evt| duckdb_base_name.set(evt.value()),
                        }
                        button {
                            style: "{BUTTON_STYLE}",
                            disabled: duckdb_busy(),
                            onclick: move |_| {
                                let grid = grid.read().clone();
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
                                    if !filter_export
                                        && family == state::DuckDbExportFamily::Json
                                    {
                                        return crate::duckdb::json_export_download_cached(
                                            &grid,
                                            "refine_csv_export",
                                            grid_rev(),
                                            &base,
                                            layout,
                                            compression,
                                        )
                                        .await;
                                    }
                                    if !filter_export {
                                        crate::duckdb::ensure_grid_loaded(
                                            &grid,
                                            "refine_csv_export",
                                            grid_rev(),
                                        )
                                        .await?;
                                    } else {
                                        crate::duckdb::load_grid_batched(&grid, "refine_csv_export")
                                            .await?;
                                    }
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
            // ---- collapsible SVG charts (Timeline & Scatterplot) ----
            details {
                open: chart_open(),
                style: "{SECTION_STYLE}",
                summary {
                    style: "{SUMMARY_STYLE}",
                    onclick: move |evt| {
                        evt.prevent_default();
                        chart_open.toggle();
                    },
                    "Charts (SVG)"
                }
                if chart_open() {
                    div { style: "{BAR_STYLE}",
                        label { "Chart:" }
                        label {
                            input {
                                r#type: "radio",
                                name: "chart-kind",
                                checked: !chart_is_scatter,
                                oninput: move |_| chart_kind.set(ChartKind::Timeline),
                            }
                            " Timeline"
                        }
                        label {
                            input {
                                r#type: "radio",
                                name: "chart-kind",
                                checked: chart_is_scatter,
                                oninput: move |_| chart_kind.set(ChartKind::Scatter),
                            }
                            " Scatterplot"
                        }
                    }
                    div { style: "{BAR_STYLE}",
                        if chart_is_scatter {
                            label { "X column:" }
                            select {
                                aria_label: "Scatterplot X column",
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(idx) = evt.value().parse::<usize>() {
                                        chart_col_x.set(idx);
                                    }
                                },
                                {chart_x_opts.into_iter()}
                            }
                            label { "Y column:" }
                            select {
                                aria_label: "Scatterplot Y column",
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(idx) = evt.value().parse::<usize>() {
                                        chart_col_y.set(idx);
                                    }
                                },
                                {chart_y_opts.into_iter()}
                            }
                            label { "Max points:" }
                            input {
                                r#type: "number",
                                aria_label: "Maximum scatterplot points",
                                style: "{BUTTON_STYLE} width: 76px;",
                                min: "1",
                                max: "{MAX_SCATTER_POINTS}",
                                value: "{chart_max_pts}",
                                oninput: move |evt| {
                                    if let Ok(n) = evt.value().parse::<usize>() {
                                        chart_max_pts.set(n.clamp(1, MAX_SCATTER_POINTS));
                                    }
                                },
                            }
                        } else {
                            label { "Date / year column:" }
                            select {
                                aria_label: "Timeline date column",
                                style: "{BUTTON_STYLE}",
                                onchange: move |evt| {
                                    if let Ok(idx) = evt.value().parse::<usize>() {
                                        chart_col_x.set(idx);
                                    }
                                },
                                {chart_x_opts.into_iter()}
                            }
                        }
                    }
                    div { style: "{BAR_STYLE}",
                        label { "Title:" }
                        input {
                            r#type: "text",
                            aria_label: "Chart title",
                            style: "{BUTTON_STYLE}",
                            placeholder: "optional",
                            value: "{chart_title}",
                            oninput: move |evt| chart_title.set(evt.value()),
                        }
                        label { "W:" }
                        input {
                            r#type: "number",
                            aria_label: "Chart width in pixels",
                            style: "{BUTTON_STYLE} width: 68px;",
                            min: "{MIN_CHART_W}",
                            max: "{MAX_CHART_DIM}",
                            value: "{chart_w}",
                            oninput: move |evt| {
                                if let Ok(n) = evt.value().parse::<usize>() {
                                    chart_w.set(n.clamp(MIN_CHART_W, MAX_CHART_DIM));
                                }
                            },
                        }
                        label { "H:" }
                        input {
                            r#type: "number",
                            aria_label: "Chart height in pixels",
                            style: "{BUTTON_STYLE} width: 68px;",
                            min: "{MIN_CHART_H}",
                            max: "{MAX_CHART_DIM}",
                            value: "{chart_h}",
                            oninput: move |evt| {
                                if let Ok(n) = evt.value().parse::<usize>() {
                                    chart_h.set(n.clamp(MIN_CHART_H, MAX_CHART_DIM));
                                }
                            },
                        }
                    }
                    div { style: "{BAR_STYLE}",
                        button {
                            style: "{BUTTON_STYLE}",
                            disabled: chart_col_cnt == 0,
                            onclick: move |_| {
                                let g = grid.read();
                                match build_chart_svg(
                                    &g,
                                    &view_rows_svg_prv,
                                    svg_scope,
                                    chart_kind(),
                                    chart_col_x(),
                                    chart_col_y(),
                                    &chart_title(),
                                    chart_w(),
                                    chart_h(),
                                    chart_max_pts(),
                                ) {
                                    Ok(svg) => {
                                        let n = svg.len();
                                        if n <= MAX_SVG_PRV_BYTES {
                                            svg_prv.set(svg_data_uri(&svg));
                                            svg_sts.set(format!("SVG preview ready — {n} bytes"));
                                        } else {
                                            svg_prv.set(String::new());
                                            svg_sts.set(format!(
                                                "SVG generated ({n} bytes); preview skipped above {MAX_SVG_PRV_BYTES} bytes"
                                            ));
                                        }
                                        svg_sts_err.set(false);
                                    }
                                    Err(err) => {
                                        svg_prv.set(String::new());
                                        svg_sts.set(format!("SVG chart failed: {err}"));
                                        svg_sts_err.set(true);
                                    }
                                }
                            },
                            "Preview SVG"
                        }
                        button {
                            style: "{BUTTON_STYLE}",
                            disabled: chart_col_cnt == 0,
                            onclick: move |_| {
                                let kind_val = chart_kind();
                                let g = grid.read();
                                match build_chart_svg(
                                    &g,
                                    &view_rows_svg_dl,
                                    svg_scope,
                                    kind_val,
                                    chart_col_x(),
                                    chart_col_y(),
                                    &chart_title(),
                                    chart_w(),
                                    chart_h(),
                                    chart_max_pts(),
                                ) {
                                    Ok(svg) => {
                                        let n = svg.len();
                                        if n <= MAX_SVG_PRV_BYTES {
                                            svg_prv.set(svg_data_uri(&svg));
                                        } else {
                                            svg_prv.set(String::new());
                                        }
                                        let fname = match kind_val {
                                            ChartKind::Timeline => "refiners-timeline.svg",
                                            ChartKind::Scatter => "refiners-scatterplot.svg",
                                        };
                                        match download_bytes_file(
                                            fname,
                                            svg.as_bytes(),
                                            "image/svg+xml",
                                        ) {
                                            Ok(()) => {
                                                svg_sts.set(format!(
                                                    "downloaded {fname} ({n} bytes)"
                                                ));
                                                svg_sts_err.set(false);
                                            }
                                            Err(err) => {
                                                svg_sts.set(format!("download failed: {err}"));
                                                svg_sts_err.set(true);
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        svg_prv.set(String::new());
                                        svg_sts.set(format!("SVG chart failed: {err}"));
                                        svg_sts_err.set(true);
                                    }
                                }
                            },
                            "Download .svg"
                        }
                        if !svg_prv().is_empty() {
                            button {
                                style: "{BUTTON_STYLE}",
                                onclick: move |_| {
                                    svg_prv.set(String::new());
                                    svg_sts.set(String::new());
                                    svg_sts_err.set(false);
                                },
                                "Clear"
                            }
                        }
                        if chart_col_cnt == 0 {
                            span { style: "{HINT_STYLE}", "No columns in grid" }
                        }
                    }
                    if !svg_sts().is_empty() {
                        div {
                            role: "{svg_sts_role}",
                            style: "{svg_sts_style}",
                            "{svg_sts}"
                        }
                    }
                    if !svg_prv().is_empty() {
                        div { style: "margin-top: 6px; overflow-x: auto;",
                            img {
                                src: "{svg_prv}",
                                alt: "SVG chart preview",
                                style: "max-width: 100%; height: auto; border: 1px solid #e5e7eb; border-radius: 4px; background: #fff;",
                            }
                        }
                    }
                }
            }
            // ---- collapsible domain exports (GeoJSON) ----
            details {
                open: dom_open(),
                style: "{SECTION_STYLE}",
                summary {
                    style: "{SUMMARY_STYLE}",
                    onclick: move |evt| {
                        evt.prevent_default();
                        let next = !dom_open();
                        dom_open.set(next);
                        if next && !geo_init() {
                            let g = grid.peek();
                            let names = g.column_model().names();
                            if let Some(idx) = detect_geo_col(names, true) {
                                geo_lat_col.set(idx);
                            }
                            if let Some(idx) = detect_geo_col(names, false) {
                                geo_lon_col.set(idx);
                            } else if names.len() > 1 {
                                geo_lon_col.set(1);
                            }
                            geo_init.set(true);
                        }
                    },
                    "Domain exports"
                }
                if dom_open() {
                    div { style: "{BAR_STYLE}",
                        label { "Latitude:" }
                        select {
                            aria_label: "GeoJSON latitude column",
                            style: "{BUTTON_STYLE}",
                            onchange: move |evt| {
                                if let Ok(idx) = evt.value().parse::<usize>() {
                                    geo_lat_col.set(idx);
                                }
                            },
                            {geo_lat_opts.into_iter()}
                        }
                        label { "Longitude:" }
                        select {
                            aria_label: "GeoJSON longitude column",
                            style: "{BUTTON_STYLE}",
                            onchange: move |evt| {
                                if let Ok(idx) = evt.value().parse::<usize>() {
                                    geo_lon_col.set(idx);
                                }
                            },
                            {geo_lon_opts.into_iter()}
                        }
                    }
                    div { style: "{BAR_STYLE}",
                        label {
                            input {
                                r#type: "checkbox",
                                checked: geo_all_props(),
                                oninput: move |evt| geo_all_props.set(evt.checked()),
                            }
                            " Include all other columns as properties"
                        }
                        if !geo_all_props() {
                            input {
                                r#type: "text",
                                aria_label: "GeoJSON property column indices",
                                style: "{BUTTON_STYLE}",
                                placeholder: "0-based indices, e.g. 0,3",
                                value: "{geo_prop_cols}",
                                oninput: move |evt| geo_prop_cols.set(evt.value()),
                            }
                        }
                    }
                    div { style: "{BAR_STYLE}",
                        button {
                            style: "{BUTTON_STYLE}",
                            disabled: chart_col_cnt == 0,
                            onclick: move |_| {
                                let g = grid.read();
                                match build_geojson(
                                    &g,
                                    &view_rows_geo_prv,
                                    geo_scope,
                                    geo_lat_col(),
                                    geo_lon_col(),
                                    geo_all_props(),
                                    &geo_prop_cols(),
                                ) {
                                    Ok(gj) => {
                                        let n = gj.len();
                                        preview.set(state::preview_text(&gj));
                                        geo_sts.set(format!("GeoJSON preview ready — {n} bytes"));
                                        geo_sts_err.set(false);
                                    }
                                    Err(err) => {
                                        preview.set(String::new());
                                        geo_sts.set(format!("GeoJSON export failed: {err}"));
                                        geo_sts_err.set(true);
                                    }
                                }
                            },
                            "Preview GeoJSON"
                        }
                        button {
                            style: "{BUTTON_STYLE}",
                            disabled: chart_col_cnt == 0,
                            onclick: move |_| {
                                let g = grid.read();
                                match build_geojson(
                                    &g,
                                    &view_rows_geo_dl,
                                    geo_scope,
                                    geo_lat_col(),
                                    geo_lon_col(),
                                    geo_all_props(),
                                    &geo_prop_cols(),
                                ) {
                                    Ok(gj) => {
                                        let n = gj.len();
                                        preview.set(state::preview_text(&gj));
                                        match download_bytes_file(
                                            "refiners-export.geojson",
                                            gj.as_bytes(),
                                            "application/geo+json",
                                        ) {
                                            Ok(()) => {
                                                geo_sts.set(format!(
                                                    "downloaded refiners-export.geojson ({n} bytes)"
                                                ));
                                                geo_sts_err.set(false);
                                            }
                                            Err(err) => {
                                                geo_sts.set(format!("download failed: {err}"));
                                                geo_sts_err.set(true);
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        preview.set(String::new());
                                        geo_sts.set(format!("GeoJSON export failed: {err}"));
                                        geo_sts_err.set(true);
                                    }
                                }
                            },
                            "Download .geojson"
                        }
                        if chart_col_cnt == 0 {
                            span { style: "{HINT_STYLE}", "No columns in grid" }
                        }
                    }
                    if !geo_sts().is_empty() {
                        div {
                            role: "{geo_sts_role}",
                            style: "{geo_sts_style}",
                            "{geo_sts}"
                        }
                    }
                }
            }
            // ---- preview ----
            textarea {
                aria_label: "Export output preview",
                style: "{TEXTAREA_STYLE} height: 160px;",
                readonly: true,
                placeholder: "Click Preview to generate the export output (first 2000 chars).",
                value: "{preview}",
            }
            p { style: "{HINT_STYLE}", "Format and export details: docs/user-guide.md#exporting" }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_chart_svg(
    grid: &Grid,
    view_rows: &[usize],
    use_scope: bool,
    kind: ChartKind,
    col_x: usize,
    col_y: usize,
    title: &str,
    w: usize,
    h: usize,
    max_pts: usize,
) -> Result<String, String> {
    let col_cnt = grid.column_model().len();
    if col_cnt == 0 {
        return Err("grid has no columns".to_string());
    }
    let scope_rows = use_scope.then_some(view_rows);
    let expt_grid = state::grid_for_export_rows(grid, scope_rows)?;
    let trimmed = title.trim();
    let opts = ChartOpts {
        width: w.clamp(MIN_CHART_W, MAX_CHART_DIM),
        height: h.clamp(MIN_CHART_H, MAX_CHART_DIM),
        title: (!trimmed.is_empty()).then(|| trimmed.to_string()),
        max_points: max_pts.clamp(1, MAX_SCATTER_POINTS),
    };
    let cx = state::clamp_column_index(col_x, col_cnt);
    let svg = match kind {
        ChartKind::Timeline => render_timeline_svg(expt_grid.as_ref(), cx, &opts),
        ChartKind::Scatter => {
            let cy = state::clamp_column_index(col_y, col_cnt);
            render_scatterplot_svg(expt_grid.as_ref(), cx, cy, &opts)
        }
    }
    .map_err(|err| err.to_string())?;
    let limit = refiners_export::MAX_EXPORT_OUTPUT_BYTES;
    if svg.len() > limit {
        return Err(format!("SVG output exceeds the {limit}-byte limit"));
    }
    Ok(svg)
}

/// Percent-encodes an SVG document for safe `data:image/svg+xml` preview in `<img>`
/// (escaping `#` so hex colors are never truncated as URL fragments).
fn svg_data_uri(svg: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    const PREFIX: &str = "data:image/svg+xml;charset=utf-8,";
    let mut out = String::with_capacity(PREFIX.len() + svg.len() + svg.len() / 4);
    out.push_str(PREFIX);
    for &b in svg.as_bytes() {
        if matches!(
            b,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' | b'=' | b',' | b';'
        ) {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn detect_geo_col(names: &[String], want_lat: bool) -> Option<usize> {
    names.iter().position(|name| {
        let low = name.trim().to_ascii_lowercase();
        if want_lat {
            matches!(low.as_str(), "lat" | "latitude")
        } else {
            matches!(low.as_str(), "lon" | "lng" | "longitude" | "long")
        }
    })
}

fn parse_prop_col_idxs(raw: &str, col_cnt: usize) -> Result<Vec<usize>, String> {
    let mut out = Vec::new();
    for tok in raw.split(',') {
        let t = tok.trim();
        if t.is_empty() {
            continue;
        }
        let idx = t
            .parse::<usize>()
            .map_err(|_| format!("invalid property column index '{t}'"))?;
        if idx >= col_cnt {
            return Err(format!("property column index {idx} out of bounds (0..{col_cnt})"));
        }
        out.push(idx);
    }
    Ok(out)
}

fn build_geojson(
    grid: &Grid,
    view_rows: &[usize],
    use_scope: bool,
    lat_col: usize,
    lon_col: usize,
    all_props: bool,
    prop_raw: &str,
) -> Result<String, String> {
    let col_cnt = grid.column_model().len();
    if col_cnt == 0 {
        return Err("grid has no columns".to_string());
    }
    let lat_idx = state::clamp_column_index(lat_col, col_cnt);
    let lon_idx = state::clamp_column_index(lon_col, col_cnt);
    let prop_idxs: Vec<usize> = if all_props {
        (0..col_cnt)
            .filter(|&idx| idx != lat_idx && idx != lon_idx)
            .collect()
    } else {
        parse_prop_col_idxs(prop_raw, col_cnt)?
    };
    let scope_rows = use_scope.then_some(view_rows);
    let expt_grid = state::grid_for_export_rows(grid, scope_rows)?;
    let gj = refiners_core::geo_text_tools::grid_to_geojson(
        expt_grid.as_ref(),
        lat_idx,
        lon_idx,
        &prop_idxs,
    )
    .map_err(|err| err.to_string())?;
    let limit = refiners_export::MAX_EXPORT_OUTPUT_BYTES;
    if gj.len() > limit {
        return Err(format!("GeoJSON output exceeds the {limit}-byte limit"));
    }
    Ok(gj)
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

/// Resolves the selected CSV/TSV delimiter preset or validates a single ASCII custom byte.
fn resolve_csv_delim(kind: CsvDelimKind, custom: &str) -> Result<u8, String> {
    match kind {
        CsvDelimKind::Comma => Ok(b','),
        CsvDelimKind::Tab => Ok(b'\t'),
        CsvDelimKind::Semicolon => Ok(b';'),
        CsvDelimKind::Pipe => Ok(b'|'),
        CsvDelimKind::Custom => {
            let mut chars = custom.chars();
            let Some(ch) = chars.next() else {
                return Err("custom delimiter cannot be empty".to_string());
            };
            if chars.next().is_some() {
                return Err("custom delimiter must be a single ASCII character".to_string());
            }
            if !ch.is_ascii() {
                return Err("custom delimiter must be an ASCII character".to_string());
            }
            let b = ch as u8;
            if matches!(b, b'"' | b'\r' | b'\n' | b'\0') {
                return Err("custom delimiter cannot be a quote, newline, or NUL".to_string());
            }
            Ok(b)
        }
    }
}

/// Converts unquoted CSV record-terminating `\n` bytes to `\r\n` without
/// altering newlines inside double-quoted fields, bounded by `MAX_EXPORT_OUTPUT_BYTES`.
fn apply_csv_line_end(csv_txt: &str, line_end: LineEndKind) -> Result<String, String> {
    if line_end == LineEndKind::Lf {
        return Ok(csv_txt.to_string());
    }
    let limit = refiners_export::MAX_EXPORT_OUTPUT_BYTES;
    let bytes = csv_txt.as_bytes();
    let mut out = String::with_capacity(bytes.len().min(limit));
    let mut in_quote = false;
    let mut idx = 0usize;
    let mut start = 0usize;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b == b'"' {
            if in_quote && idx + 1 < bytes.len() && bytes[idx + 1] == b'"' {
                idx += 2;
                continue;
            }
            in_quote = !in_quote;
        } else if b == b'\n' && !in_quote && (idx == 0 || bytes[idx - 1] != b'\r') {
            let chunk = &csv_txt[start..idx];
            if out.len().saturating_add(chunk.len()).saturating_add(2) > limit {
                return Err(format!("CSV output exceeds the {limit}-byte limit"));
            }
            out.push_str(chunk);
            out.push_str("\r\n");
            start = idx + 1;
        }
        idx += 1;
    }
    let tail = &csv_txt[start..];
    if out.len().saturating_add(tail.len()) > limit {
        return Err(format!("CSV output exceeds the {limit}-byte limit"));
    }
    out.push_str(tail);
    Ok(out)
}

/// Serializes the grid (or row subset) as compact NDJSON lines, preserving
/// cell reconciliation wrappers and row flag/star metadata within `MAX_EXPORT_OUTPUT_BYTES`.
fn grid_to_ndjson(grid: &Grid, rows: Option<&[usize]>) -> Result<String, String> {
    let limit = refiners_export::MAX_EXPORT_OUTPUT_BYTES;
    let names = grid.column_model().names();
    let row_cnt = rows.map_or_else(|| grid.rows().len(), <[usize]>::len);
    let mut out = String::with_capacity(row_cnt.saturating_mul(names.len().saturating_mul(16).max(16)).min(4 * 1024 * 1024).min(limit));
    let mut emit_row = |row: &refiners_core::Row| -> Result<(), String> {
        let mut obj = serde_json::Map::with_capacity(names.len());
        for (name, cell) in names.iter().zip(row.cells()) {
            let _ = obj.insert(name.clone(), refiners_export::json_exporter::cell_to_json(cell));
        }
        if row.flagged() {
            let _ = obj.insert("flagged".to_string(), serde_json::Value::Bool(true));
        }
        if row.starred() {
            let _ = obj.insert("starred".to_string(), serde_json::Value::Bool(true));
        }
        let line = serde_json::to_string(&serde_json::Value::Object(obj))
            .map_err(|err| format!("NDJSON serialize failed: {err}"))?;
        if out.len().saturating_add(line.len()).saturating_add(1) > limit {
            return Err(format!("NDJSON output exceeds the {limit}-byte limit"));
        }
        out.push_str(&line);
        out.push('\n');
        Ok(())
    };
    match rows {
        Some(idxs) => {
            for &idx in idxs {
                let row = grid.row(idx).map_err(|err| err.to_string())?;
                emit_row(row)?;
            }
        }
        None => {
            for row in grid.rows() {
                emit_row(row)?;
            }
        }
    }
    Ok(out)
}

/// Resolves download filename and MIME type for the selected exporter and JSON layout.
fn expt_file_meta(
    kind: ExporterKind,
    opts: &ExportOptions,
    json_fmt: JsonOutKind,
) -> (String, &'static str) {
    if kind == ExporterKind::Json && json_fmt == JsonOutKind::Ndjson {
        return ("refiners-export.ndjson".to_string(), "application/x-ndjson");
    }
    let filename = state::export_filename(kind, opts);
    let mime = if kind == ExporterKind::Rdf {
        state::rdf_syntax_mime_type(opts.rdf_syntax)
    } else {
        state::export_mime_type(kind)
    };
    (filename, mime)
}

/// Runs the export panel's active exporter, applying custom CSV/TSV delimiter,
/// line ending, and canonical JSON/NDJSON layout options.
#[allow(clippy::too_many_arguments)]
fn run_panel_export(
    kind: ExporterKind,
    grid: &Grid,
    history: &History,
    opts: &ExportOptions,
    csv_delim: CsvDelimKind,
    csv_custom_delim: &str,
    csv_line_end: LineEndKind,
    json_fmt: JsonOutKind,
) -> Result<Vec<u8>, String> {
    if matches!(kind, ExporterKind::Csv | ExporterKind::Tsv) {
        let delim = resolve_csv_delim(csv_delim, csv_custom_delim)?;
        let dfl_delim = if kind == ExporterKind::Csv { b',' } else { b'\t' };
        if delim == dfl_delim && csv_line_end == LineEndKind::Lf {
            return state::run_export(kind, grid, history, opts);
        }
        let settings = state::custom_tabular_settings(opts)?;
        let custom = refiners_export::CustomTabularExportOptions {
            delimiter: delim,
            include_header: opts.include_header,
            sanitize_formulas: true,
            rows: opts.rows.as_deref(),
            columns: settings.columns.as_deref(),
            date_format: settings.date_format.as_deref(),
            quote_all: opts.csv_quote_all,
        };
        let txt = refiners_export::export_custom_tabular(grid, &custom)
            .map_err(|err| err.to_string())?;
        let out = if csv_line_end == LineEndKind::Crlf {
            apply_csv_line_end(&txt, csv_line_end)?
        } else {
            txt
        };
        return Ok(out.into_bytes());
    }
    if kind == ExporterKind::Json && json_fmt == JsonOutKind::Ndjson {
        return grid_to_ndjson(grid, opts.rows.as_deref()).map(String::into_bytes);
    }
    state::run_export(kind, grid, history, opts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use refiners_core::{CellValue, ColumnModel, Row};

    fn sample_grid() -> Grid {
        let cols = ColumnModel::new(vec!["name".to_string(), "note".to_string()]).unwrap();
        let mut r0 = Row::from_values(vec![CellValue::string("Alice"), CellValue::string("a\nb")]);
        r0.set_flagged(true);
        let r1 = Row::from_values(vec![CellValue::string("Bob"), CellValue::Null]);
        Grid::with_rows(cols, vec![r0, r1]).unwrap()
    }

    // resolve_csv_delim accepts presets and single ascii custom chars
    #[test]
    fn csv_delim_vld_accepts_and_rejects() {
        assert_eq!(resolve_csv_delim(CsvDelimKind::Comma, "").unwrap(), b',');
        assert_eq!(resolve_csv_delim(CsvDelimKind::Tab, "").unwrap(), b'\t');
        assert_eq!(resolve_csv_delim(CsvDelimKind::Semicolon, "").unwrap(), b';');
        assert_eq!(resolve_csv_delim(CsvDelimKind::Pipe, "").unwrap(), b'|');
        assert_eq!(resolve_csv_delim(CsvDelimKind::Custom, ":").unwrap(), b':');
        assert!(resolve_csv_delim(CsvDelimKind::Custom, "").is_err());
        assert!(resolve_csv_delim(CsvDelimKind::Custom, "::").is_err());
        assert!(resolve_csv_delim(CsvDelimKind::Custom, "§").is_err());
        assert!(resolve_csv_delim(CsvDelimKind::Custom, "\"").is_err());
        assert!(resolve_csv_delim(CsvDelimKind::Custom, "\n").is_err());
    }

    // apply_csv_line_end converts only unquoted record newlines
    #[test]
    fn csv_line_end_keeps_quoted_newlines() {
        let src = "a,b\n\"x\ny\",\"z\"\"w\nq\"\r\nlast,row\n";
        assert_eq!(apply_csv_line_end(src, LineEndKind::Lf).unwrap(), src);
        assert_eq!(
            apply_csv_line_end(src, LineEndKind::Crlf).unwrap(),
            "a,b\r\n\"x\ny\",\"z\"\"w\nq\"\r\nlast,row\r\n"
        );
    }

    // grid_to_ndjson writes one compact object per row with flags
    #[test]
    fn grid_to_ndjson_preserves_row_meta() {
        let g = sample_grid();
        let out = grid_to_ndjson(&g, None).unwrap();
        assert_eq!(
            out,
            "{\"name\":\"Alice\",\"note\":\"a\\nb\",\"flagged\":true}\n{\"name\":\"Bob\",\"note\":null}\n"
        );
        let sub = grid_to_ndjson(&g, Some(&[1])).unwrap();
        assert_eq!(sub, "{\"name\":\"Bob\",\"note\":null}\n");
        assert!(grid_to_ndjson(&g, Some(&[9])).is_err());
    }

    // expt_file_meta picks ndjson filename and mime type
    #[test]
    fn expt_file_meta_picks_ndjson_mime() {
        let opts = ExportOptions::default();
        assert_eq!(
            expt_file_meta(ExporterKind::Json, &opts, JsonOutKind::Ndjson),
            ("refiners-export.ndjson".to_string(), "application/x-ndjson")
        );
        assert_eq!(
            expt_file_meta(ExporterKind::Json, &opts, JsonOutKind::Array),
            ("refiners-export.json".to_string(), "application/json")
        );
    }

    // run_panel_export applies custom delimiter crlf and ndjson
    #[test]
    fn panel_export_wires_delim_crlf_json() {
        let g = sample_grid();
        let h = History::new();
        let mut opts = ExportOptions::default();
        opts.csv_quote_all = true;
        let bytes = run_panel_export(
            ExporterKind::Csv,
            &g,
            &h,
            &opts,
            CsvDelimKind::Semicolon,
            "",
            LineEndKind::Crlf,
            JsonOutKind::Array,
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "\"name\";\"note\"\r\n\"Alice\";\"a\nb\"\r\n\"Bob\";\"\"\r\n"
        );
        let nd = run_panel_export(
            ExporterKind::Json,
            &g,
            &h,
            &opts,
            CsvDelimKind::Comma,
            "",
            LineEndKind::Lf,
            JsonOutKind::Ndjson,
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(nd).unwrap().lines().count(),
            2
        );
    }
}
