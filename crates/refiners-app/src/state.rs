//! Target-agnostic application logic for the REFINErs UI shell.
//!
//! Pure functions over `refiners-core` types (plus display helpers over
//! `crate::duckdb` proof reports) — no dioxus or wasm types — so this
//! module compiles and is unit-tested on the host target as well as
//! being used by the wasm UI in `app.rs`.

use crate::duckdb::{ProjectListingEntry, ProofReport, ProofStep, StorageFormat};
use refiners_core::facet::FacetValueLabels;
use refiners_core::importer::{
    import_archive, import_fixed_width, import_pc_axis, import_rdf, import_sql, import_wikitext,
    import_xls, import_zst, ArchiveFormat, ArchiveOptions, FixedWidthOptions, RdfFormat,
    RdfOptions, SqlOptions, XlsOptions,
};
use refiners_core::{
    best_score_facet, cluster_column, cluster_column_knn, import_csv, import_json, import_xml,
    judgment_facet, transform_column_with_options, Cell, CellValue, Cluster,
    ColumnModel, ColumnProfile, CsvOptions, DataExtProperty, DataExtendOperation, Distance,
    EncodingOption, Grid, GridMode, History, JsonOptions, JudgmentFacetStats, Keyer, MarcEncoding,
    NumericFacetStats, OnError, Operation, OperationRecipe, QueryOptions, RdfSyntax, Recon,
    ReconCandidate, ReconJudgment, ReconServiceManifest, ReconV1Manifest, Row, ServiceManifest,
    TransformOptions, XmlOptions,
};
use refiners_export::archive_exporter::{history_to_json, operation_to_json};
use refiners_export::sql_exporter::escape_identifier;
use refiners_export::template_exporter::EXAMPLE_TEMPLATE;
use refiners_export::{
    export_custom_tabular, export_facets_csv_with_labels, export_facets_json_with_labels,
    export_html, export_json, export_marc_alephseq, export_marc_iso2709, export_marc_unimarc,
    export_markdown, export_ods, export_project_archive, export_quarto, export_sql,
    export_template, export_xlsx, validate_template, CustomTabularExportOptions, MarcExportOptions,
    OdsExportOptions, QuartoExportOptions, SqlExportOptions, TemplateExportOptions,
    XlsxExportOptions,
};
pub use refiners_web::recon_transport::DEFAULT_RECON_SERVICE_URL;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// Narrow-screen layout rules paired with the main/sidebar/content classes
/// in `app.rs`. Desktop presentation styles remain inline and unchanged.
pub const RESPONSIVE_STYLE: &str = r#"
.refiners-main select,
.refiners-main input,
.refiners-main textarea {
    box-sizing: border-box;
    max-width: 100%;
}
.refiners-sidebar > div,
.refiners-content > div {
    box-sizing: border-box;
    min-width: 0;
    max-width: 100%;
}
.refiners-col-menu {
    position: fixed;
    z-index: 90;
    min-width: 196px;
    max-width: calc(100vw - 16px);
    max-height: calc(100vh - 20px);
    overflow-y: auto;
    background: var(--surface);
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: var(--radius-menu, 8px);
    padding: 5px;
    box-shadow: var(--shadow-menu, 0 10px 30px rgba(0, 0, 0, 0.14), 0 1px 4px rgba(0, 0, 0, 0.08));
    box-sizing: border-box;
}
.refiners-col-menu-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 24px;
    min-height: 24px;
    border-radius: var(--radius-control, 6px);
    list-style: none;
    cursor: pointer;
    color: var(--accent);
    font-size: 0.88rem;
    transition: background 120ms ease;
}
.refiners-col-menu-btn:hover {
    background: var(--accent-bg);
}
.refiners-col-menu button:hover {
    background: var(--accent-bg) !important;
    color: var(--text) !important;
}
.refiners-col-menu summary:hover {
    background: var(--surface-alt);
}
.refiners-facet-item {
    border-bottom: 1px solid var(--border-hairline, rgba(52, 58, 68, 0.14));
    padding: 2px 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-height: 24px;
    justify-content: center;
}
.refiners-facet-item:last-child {
    border-bottom: none;
}
.refiners-facet-actions {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    opacity: 0;
    transition: opacity 120ms ease;
}
.refiners-facet-item:hover .refiners-facet-actions,
.refiners-facet-item:focus-within .refiners-facet-actions {
    opacity: 1;
}
@media (hover: none), (pointer: coarse) {
    .refiners-facet-actions {
        opacity: 1;
    }
}
.refiners-home {
    max-width: 1120px;
    margin: 0 auto;
    padding: 20px 16px 28px;
    box-sizing: border-box;
}
.refiners-home-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
    margin-bottom: 14px;
}
.refiners-home-nav {
    display: flex;
    gap: 4px;
    border-bottom: 1px solid var(--border);
    margin-bottom: 14px;
    flex-wrap: nowrap;
    overflow-x: auto;
}
.refiners-home-card {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--radius-card, 10px);
    padding: 16px 18px;
    box-shadow: var(--shadow-card, 0 1px 2px rgba(0, 0, 0, 0.04));
    box-sizing: border-box;
}
.refiners-home-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
    gap: 14px;
}
.refiners-persona-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(195px, 1fr));
    gap: 7px;
}
.refiners-persona-card {
    display: flex;
    align-items: flex-start;
    gap: 7px;
    padding: 7px 9px;
    border: 1px solid var(--border);
    border-radius: 7px;
    background: var(--surface);
    color: var(--text);
    cursor: pointer;
    font-size: 0.82rem;
    line-height: 1.28;
    box-sizing: border-box;
    transition: border-color 120ms ease, background 120ms ease;
}
.refiners-persona-card:hover {
    border-color: var(--accent);
    background: var(--accent-bg);
}
.refiners-persona-card:has(input:checked) {
    border-color: var(--accent);
    background: var(--accent-bg);
    box-shadow: inset 0 0 0 1px var(--accent);
}
.refiners-persona-desc {
    display: block;
    font-size: 0.72rem;
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.refiners-term-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 14px;
    border-top: 1px solid var(--border);
    background: var(--surface);
    margin-top: 12px;
}
@media (pointer: coarse) {
    .refiners-header button,
    .refiners-header select,
    .refiners-header details > summary,
    .refiners-tab,
    .refiners-link-btn,
    .refiners-col-menu-btn,
    .refiners-col-menu button,
    .refiners-chip {
        min-height: 44px;
        min-width: 44px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
    }
    .refiners-col-menu button {
        justify-content: flex-start;
    }
}
@media (max-width: 900px) {
    .refiners-main {
        flex-wrap: wrap !important;
    }
    .refiners-content {
        order: 1;
        flex: 1 1 100% !important;
        width: 100% !important;
    }
    .refiners-sidebar {
        order: 2;
        width: 100% !important;
        max-width: 100%;
    }
    details[open] > div[style*="position: absolute"] {
        position: fixed !important;
        top: 84px !important;
        left: 6px !important;
        right: 6px !important;
        box-sizing: border-box;
        min-width: 0 !important;
        max-height: calc(100vh - 96px);
    }
    .refiners-modules[open] {
        flex: 1 1 100% !important;
    }
    .refiners-modules[open] > div[style*="position: absolute"] {
        position: static !important;
        width: 100% !important;
        max-width: 100% !important;
    }
}
@media (max-width: 640px) {
    .refiners-header {
        gap: 6px !important;
        padding: 6px 10px !important;
    }
    .refiners-status {
        overflow-wrap: anywhere;
        gap: 6px !important;
        padding: 5px 10px !important;
    }
    .refiners-header .refiners-menu-panel {
        position: fixed !important;
        top: auto !important;
        left: 8px !important;
        right: 8px !important;
        width: auto !important;
        max-width: calc(100vw - 16px) !important;
        max-height: 70vh !important;
        box-sizing: border-box;
    }
    .refiners-content .refiners-tabs {
        flex-wrap: nowrap !important;
        overflow-x: auto !important;
        -webkit-overflow-scrolling: touch;
    }
    .refiners-persona-grid {
        grid-template-columns: repeat(2, minmax(0, 1fr)) !important;
    }
    .refiners-col-menu {
        left: 8px !important;
        right: 8px !important;
        max-width: calc(100vw - 16px) !important;
    }
}
@media (max-width: 480px) {
    .refiners-main {
        gap: 6px !important;
        padding: 6px !important;
    }
    .refiners-home {
        padding: 12px 10px 20px;
    }
}
@media (max-width: 420px) {
    .refiners-persona-grid {
        grid-template-columns: 1fr !important;
    }
}
@media (max-width: 340px) {
    .refiners-header {
        padding: 5px 6px !important;
        gap: 4px !important;
    }
    .refiners-home-card,
    .refiners-panel-card {
        padding: 10px !important;
    }
    .refiners-home-grid {
        grid-template-columns: 1fr !important;
    }
}
"#;

/// The demo grid shown on first load: 3 columns, 5 rows, key column
/// `name` with blank cells (null and empty string) so records mode
/// groups rows.
pub fn demo_grid() -> Grid {
    let columns =
        ColumnModel::new(vec!["name".to_string(), "dept".to_string(), "salary".to_string()])
            .expect("unique column names");
    let rows = vec![
        Row::from_values(vec![
            CellValue::string("Alice"),
            CellValue::string("Engineering"),
            CellValue::number(95000.0),
        ]),
        Row::from_values(vec![
            CellValue::Null,
            CellValue::string("Engineering"),
            CellValue::number(87000.0),
        ]),
        Row::from_values(vec![
            CellValue::string(""),
            CellValue::string("Sales"),
            CellValue::number(62000.0),
        ]),
        Row::from_values(vec![
            CellValue::string("Bob"),
            CellValue::string("Sales"),
            CellValue::number(58000.0),
        ]),
        Row::from_values(vec![
            CellValue::string("Carol"),
            CellValue::string("HR"),
            CellValue::Null,
        ]),
    ];
    Grid::with_rows(columns, rows).expect("row width matches column count")
}

/// Flips the grid between rows mode and records mode.
pub fn toggle_mode(grid: &mut Grid) {
    let next = match grid.mode() {
        GridMode::Rows => GridMode::Records,
        GridMode::Records => GridMode::Rows,
    };
    grid.set_mode(next);
}

/// Maximum number of data rows the UI imports from a single CSV text.
/// Set well below refiners-core's hard `MAX_IMPORT_ROWS` cap so the UI
/// fails with a clear, actionable message first.
pub const IMPORT_ROW_BUDGET: usize = 500_000;

/// How many rows the import panel's non-mutating preview displays.
pub const IMPORT_PREVIEW_LIMIT: usize = 8;

/// Imports CSV text with `CsvOptions::default()` (comma delimiter, header
/// row, number inference) plus a finite row budget: inputs larger than
/// [`IMPORT_ROW_BUDGET`] data rows are rejected with a clear error
/// instead of being silently truncated or allowed to exhaust browser
/// memory. Delegates to the shared delimited-text importer below.
pub fn import_csv_text(text: &str) -> Result<Grid, String> {
    import_delimited_text(text, b',')
}

/// The import formats the UI can detect and dispatch on.
///
/// This is a plain tag enum, deliberately distinct from
/// `refiners_core::ImportFormat` (which carries per-format options
/// payloads): the import panel's dropdown and auto-detection only need
/// the format identity, and the options are constructed at dispatch time
/// in [`import_text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportFormatKind {
    /// Comma-separated text.
    Csv,
    /// Tab-separated text.
    Tsv,
    /// JSON text.
    Json,
    /// Newline-delimited JSON (`.ndjson` / `.jsonl`).
    Ndjson,
    /// XML text.
    Xml,
    /// RDF Turtle text (`.ttl`).
    RdfTurtle,
    /// Fixed-width plain text (`.txt` / `.fwf` with whitespace-aligned columns).
    FixedWidth,
    /// SQL dump (`CREATE TABLE` / `INSERT ... VALUES ...`).
    Sql,
    /// PC-Axis statistical cube file (`.px`).
    PcAxis,
    /// MediaWiki wikitext table (`.wiki` / `.wikitext`).
    Wikitext,
    /// Spreadsheet formats (.xlsx / .xls / .xlsm / .xlsb / .ods) —
    /// imported from the picked file's bytes via `import_xls` with
    /// `XlsOptions` (sheet name/index, header rows, trimming, empty-row
    /// skipping), never through the text pipeline.
    Spreadsheet,
    /// Zip/tar archives (.zip / .tar.gz, e.g. OpenRefine project
    /// archives) — imported from the picked file's bytes via
    /// `import_archive_bytes` / `import_archive`, never through the
    /// text pipeline.
    Archive,
    /// Zstd-compressed single file or tar archive (`.zst` / `.tar.zst` / `.tzst`)
    /// — imported from the picked file's bytes via `import_zst` or `import_archive`.
    Zstd,
    /// MARC bibliographic records (.mrc/.marc binary ISO 2709,
    /// .marcxml, .marcjson) — imported from the file BYTES via
    /// `refiners_core::import_marc`, never through the text pipeline
    /// (binary ISO 2709 is not UTF-8 text).
    Marc,
    /// Offline ORCID v3.0 record files (.xml/.json) — parsed locally
    /// via `refiners_core::orcid` with NO live ORCID API calls.
    Orcid,
    /// Apache Parquet files (.parquet) — read via DuckDB-WASM `read_parquet`
    /// (requires DuckDB to be initialized in the Projects panel).
    Parquet,
    /// Nothing recognizable; the user must pick a format explicitly.
    Unknown,
}

impl ImportFormatKind {
    /// All formats, in dropdown order.
    pub const ALL: [ImportFormatKind; 17] = [
        ImportFormatKind::Csv,
        ImportFormatKind::Tsv,
        ImportFormatKind::Json,
        ImportFormatKind::Ndjson,
        ImportFormatKind::Xml,
        ImportFormatKind::RdfTurtle,
        ImportFormatKind::FixedWidth,
        ImportFormatKind::Sql,
        ImportFormatKind::PcAxis,
        ImportFormatKind::Wikitext,
        ImportFormatKind::Marc,
        ImportFormatKind::Orcid,
        ImportFormatKind::Spreadsheet,
        ImportFormatKind::Archive,
        ImportFormatKind::Zstd,
        ImportFormatKind::Parquet,
        ImportFormatKind::Unknown,
    ];

    /// Human-readable label (also used as the selector option value).
    pub fn label(self) -> &'static str {
        match self {
            ImportFormatKind::Csv => "CSV",
            ImportFormatKind::Tsv => "TSV (tab-separated)",
            ImportFormatKind::Json => "JSON",
            ImportFormatKind::Ndjson => "NDJSON / JSON Lines",
            ImportFormatKind::Xml => "XML",
            ImportFormatKind::RdfTurtle => "RDF (.ttl/.nt/.rdf/.jsonld)",
            ImportFormatKind::FixedWidth => "Fixed-width text",
            ImportFormatKind::Sql => "SQL dump (.sql)",
            ImportFormatKind::PcAxis => "PC-Axis (.px)",
            ImportFormatKind::Wikitext => "Wikitext table (.wiki/.wikitext)",
            ImportFormatKind::Marc => "MARC (.mrc/.marc/.marcxml/.marcjson)",
            ImportFormatKind::Orcid => "ORCID v3.0 (.xml/.json — offline file)",
            ImportFormatKind::Spreadsheet => "Spreadsheet (.xlsx/.xls/.xlsm/.xlsb/.ods)",
            ImportFormatKind::Archive => "Archive (.zip/.tar.gz)",
            ImportFormatKind::Zstd => "Zstd (.zst/.tar.zst)",
            ImportFormatKind::Parquet => "Parquet (.parquet — DuckDB)",
            ImportFormatKind::Unknown => "Unknown — pick a format",
        }
    }

    /// Parses a selector option value back into a format.
    pub fn from_label(label: &str) -> Option<ImportFormatKind> {
        ImportFormatKind::ALL
            .iter()
            .copied()
            .find(|f| f.label() == label)
    }
}

/// Strips a trailing `.zst` suffix so `import_zst` can detect the inner format.
pub fn zst_inner_name(file_name: &str) -> String {
    let trimmed = file_name.trim();
    if let Some(stem) = trimmed
        .strip_suffix(".zst")
        .or_else(|| trimmed.strip_suffix(".ZST"))
    {
        if !stem.is_empty() && stem.contains('.') {
            return stem.to_string();
        }
    }
    "data.csv".to_string()
}

/// Detects the import format from a file name and a content preview.
///
/// A recognized extension wins; otherwise the first non-whitespace
/// content is sniffed: `{|` → Wikitext, `{`/`[` → JSON, `<` → XML, then the first line's
/// delimiters are counted *outside quotes* — more tabs than commas →
/// TSV, otherwise CSV when any comma is present (commas win ties).
/// Anything else is [`ImportFormatKind::Unknown`]. The preview should
/// be the first ~2 KB of the file; sniffing is deliberately shallow
/// (first line only). Counting outside quotes (#4899) keeps a quoted
/// delimiter — e.g. a tab inside a single-quoted CSV field — from
/// misclassifying the file.
pub fn detect_format(filename: &str, content_preview: &str) -> ImportFormatKind {
    let lower = filename.to_lowercase();
    if lower.ends_with(".tar.gz") {
        return ImportFormatKind::Archive;
    }
    if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") || lower.ends_with(".zst") {
        return ImportFormatKind::Zstd;
    }
    // Only treat the suffix as an extension when a dot is present, so a
    // dotless file name falls through to content sniffing.
    let extension = if lower.contains('.') {
        lower.rsplit('.').next().unwrap_or("")
    } else {
        ""
    };
    match extension {
        "csv" => return ImportFormatKind::Csv,
        "tsv" => return ImportFormatKind::Tsv,
        "json" => return ImportFormatKind::Json,
        "ndjson" | "jsonl" => return ImportFormatKind::Ndjson,
        "xml" => return ImportFormatKind::Xml,
        "ttl" | "nt" | "ntriples" | "rdf" | "owl" | "jsonld" => {
            return ImportFormatKind::RdfTurtle
        }
        "fwf" => return ImportFormatKind::FixedWidth,
        "sql" => return ImportFormatKind::Sql,
        "px" => return ImportFormatKind::PcAxis,
        "wiki" | "wikitext" => return ImportFormatKind::Wikitext,
        // MARC: binary ISO 2709 (.mrc/.marc) and the text serializations
        // (.marcxml/.marcjson) all import through `import_marc` on the
        // file bytes; the format option distinguishes them.
        "mrc" | "marc" | "marcxml" | "marcjson" => return ImportFormatKind::Marc,
        "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" => return ImportFormatKind::Spreadsheet,
        "zip" => return ImportFormatKind::Archive,
        "parquet" => return ImportFormatKind::Parquet,
        _ => {}
    }
    sniff_format(content_preview)
}

/// Content-only format sniffing for files without a recognized extension.
fn sniff_format(content_preview: &str) -> ImportFormatKind {
    let trimmed = content_preview.trim_start();
    if trimmed.starts_with("{|") {
        return ImportFormatKind::Wikitext;
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return ImportFormatKind::Json;
    }
    if trimmed.starts_with('<') {
        return ImportFormatKind::Xml;
    }
    let first_line = trimmed.lines().next().unwrap_or("");
    let commas = count_delimiters_outside_quotes(first_line, ',');
    let tabs = count_delimiters_outside_quotes(first_line, '\t');
    if tabs > commas {
        ImportFormatKind::Tsv
    } else if commas > 0 {
        // Commas win ties: CSV is the more common default for an
        // ambiguous first line.
        ImportFormatKind::Csv
    } else if looks_like_fixed_width(trimmed) {
        ImportFormatKind::FixedWidth
    } else {
        ImportFormatKind::Unknown
    }
}

/// Returns true when at least two non-empty lines share whitespace-aligned
/// multi-space column gaps (a lightweight fixed-width heuristic).
fn looks_like_fixed_width(text: &str) -> bool {
    let lines: Vec<Vec<char>> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(6)
        .map(|l| l.chars().collect())
        .collect();
    if lines.len() < 2 {
        return false;
    }
    let min_len = lines.iter().map(|l| l.len()).min().unwrap_or(0);
    if min_len < 6 {
        return false;
    }
    let widths = guess_fixed_width_columns(text);
    widths.len() >= 2
}

/// Guesses fixed-width column widths (in Unicode scalar values) from
/// columns where at least 2 consecutive characters are spaces across
/// the sampled non-empty lines.
pub fn guess_fixed_width_columns(text: &str) -> Vec<usize> {
    let lines: Vec<Vec<char>> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(50)
        .map(|l| l.chars().collect())
        .collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let max_len = lines.iter().map(|l| l.len()).max().unwrap_or(0);
    if max_len == 0 {
        return Vec::new();
    }
    let mut is_space = vec![false; max_len];
    for (col, slot) in is_space.iter_mut().enumerate() {
        let mut non_empty = 0usize;
        let mut spaces = 0usize;
        for line in &lines {
            if col < line.len() {
                non_empty += 1;
                if line[col] == ' ' {
                    spaces += 1;
                }
            } else {
                spaces += 1;
                non_empty += 1;
            }
        }
        // Treat a position as a column gap when all (or all but one) lines have a space there.
        *slot = non_empty >= 2 && spaces == non_empty;
    }
    // Find runs of spaces (length >= 1) preceded by non-space content; start next column after each run.
    let mut starts = vec![0usize];
    let mut i = 0usize;
    while i < max_len {
        if is_space[i] {
            let run_start = i;
            while i < max_len && is_space[i] {
                i += 1;
            }
            if run_start > 0 && i < max_len {
                starts.push(i);
            }
        } else {
            i += 1;
        }
    }
    let mut widths = Vec::with_capacity(starts.len());
    for idx in 0..starts.len() {
        let end = starts.get(idx + 1).copied().unwrap_or(max_len);
        if end > starts[idx] {
            widths.push(end - starts[idx]);
        }
    }
    widths
}

/// Converts newline-delimited JSON objects/values into a JSON array
/// string so `refiners_core::import_json` applies all normal budgets
/// and schema flattening rules.
fn ndjson_to_json_array(text: &str) -> Result<String, String> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut items = Vec::new();
    for (line_idx, raw) in text.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("NDJSON parse error on line {}: {e}", line_idx + 1))?;
        items.push(val);
    }
    if items.is_empty() {
        return Err("NDJSON input contains no JSON records".to_string());
    }
    serde_json::to_string(&items).map_err(|e| format!("NDJSON serialization error: {e}"))
}

/// Imports NDJSON text via `refiners_core::import_json` and enforces the UI row budget.
fn import_ndjson_text(text: &str, max_rows: Option<usize>) -> Result<Grid, String> {
    let array_json = ndjson_to_json_array(text)?;
    let options = JsonOptions {
        max_rows,
        ..JsonOptions::default()
    };
    let grid = import_json(&array_json, &options).map_err(|e| e.to_string())?;
    check_import_budget(grid)
}

/// RDF serialization syntaxes exposed by the Import panel.
pub const RDF_FORMATS: [RdfFormat; 4] = [
    RdfFormat::Turtle,
    RdfFormat::NTriples,
    RdfFormat::RdfXml,
    RdfFormat::JsonLd,
];

/// Human-readable label for an RDF import syntax.
pub fn rdf_format_label(format: RdfFormat) -> &'static str {
    match format {
        RdfFormat::Turtle => "Turtle (.ttl)",
        RdfFormat::NTriples => "N-Triples (.nt)",
        RdfFormat::RdfXml => "RDF/XML (.rdf)",
        RdfFormat::JsonLd => "JSON-LD (.jsonld)",
    }
}

/// Parses an RDF import syntax label back to [`RdfFormat`].
pub fn rdf_format_from_label(label: &str) -> Option<RdfFormat> {
    RDF_FORMATS
        .iter()
        .copied()
        .find(|f| rdf_format_label(*f) == label)
}

/// Infers an [`RdfFormat`] from a file extension (defaulting to Turtle).
pub fn rdf_format_for_file(file_name: &str) -> RdfFormat {
    let lower = file_name.to_lowercase();
    if lower.ends_with(".nt") || lower.ends_with(".ntriples") {
        RdfFormat::NTriples
    } else if lower.ends_with(".rdf") || lower.ends_with(".owl") {
        RdfFormat::RdfXml
    } else if lower.ends_with(".jsonld") {
        RdfFormat::JsonLd
    } else {
        RdfFormat::Turtle
    }
}

/// Imports RDF text in the selected [`RdfFormat`] via `refiners_core::importer::import_rdf`.
fn import_rdf_text(
    text: &str,
    format: RdfFormat,
    max_rows: Option<usize>,
) -> Result<Grid, String> {
    let options = RdfOptions {
        format,
        max_rows,
        ..RdfOptions::default()
    };
    let grid = import_rdf(text, &options).map_err(|e| e.to_string())?;
    check_import_budget(grid)
}

/// Offline ORCID v3.0 file format choice (strictly local file upload; no live API calls).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrcidFileFormat {
    Auto,
    Xml,
    Json,
}

impl OrcidFileFormat {
    pub const ALL: [OrcidFileFormat; 3] = [
        OrcidFileFormat::Auto,
        OrcidFileFormat::Xml,
        OrcidFileFormat::Json,
    ];

    pub fn label(self) -> &'static str {
        match self {
            OrcidFileFormat::Auto => "Auto (.xml / .json)",
            OrcidFileFormat::Xml => "XML (.xml)",
            OrcidFileFormat::Json => "JSON (.json)",
        }
    }

    pub fn from_label(label: &str) -> Option<OrcidFileFormat> {
        Self::ALL.iter().copied().find(|f| f.label() == label)
    }
}

/// Documented ORCID v3.0 JSON root kinds accepted by `refiners_core::orcid::import_orcid_json`.
pub const ORCID_JSON_KINDS: [&str; 5] = [
    "record",
    "person",
    "works",
    "search",
    "expanded-search",
];

/// Available ORCID v3.0 flattened sections as `(key, label)` pairs.
pub const ORCID_SECTIONS: [(&str, &str); 14] = [
    ("works", "Works"),
    ("fundings", "Fundings"),
    ("affiliations", "Affiliations"),
    ("peer_reviews", "Peer reviews"),
    ("research_resources", "Research resources"),
    ("research_resource_items", "Research resource items"),
    ("research_resource_hosts", "Research resource hosts"),
    ("contributors", "Contributors"),
    ("external_ids", "External IDs"),
    ("person", "Person"),
    ("person_items", "Person items"),
    ("history", "History"),
    ("search_results", "Search results"),
    ("errors", "Errors"),
];

/// Maps a UI section key to `refiners_core::orcid::OrcidSection`.
pub fn orcid_section_from_key(key: &str) -> Option<refiners_core::orcid::OrcidSection> {
    use refiners_core::orcid::OrcidSection;
    match key {
        "works" => Some(OrcidSection::Works),
        "fundings" => Some(OrcidSection::Fundings),
        "affiliations" => Some(OrcidSection::Affiliations),
        "peer_reviews" => Some(OrcidSection::PeerReviews),
        "research_resources" => Some(OrcidSection::ResearchResources),
        "research_resource_items" => Some(OrcidSection::ResearchResourceItems),
        "research_resource_hosts" => Some(OrcidSection::ResearchResourceHosts),
        "contributors" => Some(OrcidSection::Contributors),
        "external_ids" => Some(OrcidSection::ExternalIds),
        "person" => Some(OrcidSection::Person),
        "person_items" => Some(OrcidSection::PersonItems),
        "history" => Some(OrcidSection::History),
        "search_results" => Some(OrcidSection::SearchResults),
        "errors" => Some(OrcidSection::Errors),
        _ => None,
    }
}

/// Parses an offline ORCID v3.0 XML or JSON file upload into a [`Grid`].
/// Never performs any network request.
pub fn import_orcid_bytes(
    bytes: &[u8],
    file_name: &str,
    file_format: OrcidFileFormat,
    section_key: &str,
    json_kind: &str,
) -> Result<Grid, String> {
    if bytes.is_empty() {
        return Err("pick a local ORCID v3.0 XML or JSON file with the file picker (offline only — no live API calls)".to_string());
    }
    let section = orcid_section_from_key(section_key)
        .ok_or_else(|| format!("unknown ORCID section '{section_key}'"))?;
    let use_json = match file_format {
        OrcidFileFormat::Xml => false,
        OrcidFileFormat::Json => true,
        OrcidFileFormat::Auto => {
            let lower = file_name.to_lowercase();
            if lower.ends_with(".json") {
                true
            } else if lower.ends_with(".xml") {
                false
            } else {
                let first_non_ws = bytes.iter().copied().find(|b| !b.is_ascii_whitespace());
                matches!(first_non_ws, Some(b'{') | Some(b'['))
            }
        }
    };
    let grid = if use_json {
        let kind = json_kind.trim();
        let kind = if kind.is_empty() { "record" } else { kind };
        refiners_core::orcid::import_orcid_json(kind, bytes, section)
            .map_err(|e| e.to_string())?
    } else {
        refiners_core::orcid::import_orcid_xml(bytes, section).map_err(|e| e.to_string())?
    };
    check_import_budget(grid)
}

/// Imports SQL dump text (`CREATE TABLE` / `INSERT ... VALUES ...`).
fn import_sql_text(text: &str, max_rows: Option<usize>) -> Result<Grid, String> {
    let options = SqlOptions {
        max_rows,
        ..SqlOptions::default()
    };
    let grid = import_sql(text, &options).map_err(|e| e.to_string())?;
    check_import_budget(grid)
}

/// Imports fixed-width text by inferring column boundaries from aligned
/// space gaps and promoting the first row to headers when present.
fn import_fixed_width_text(text: &str, max_rows: Option<usize>) -> Result<Grid, String> {
    let widths = guess_fixed_width_columns(text);
    if widths.is_empty() {
        return Err("fixed-width import could not detect column boundaries".to_string());
    }
    let options = FixedWidthOptions {
        column_widths: widths,
        trim_strings: true,
        skip_lines: 0,
        max_rows,
        infer_numbers: true,
        capture_overflow: true,
    };
    let grid = import_fixed_width(text, &options).map_err(|e| e.to_string())?;
    check_import_budget(grid)
}

/// Counts `delimiter` occurrences on `line` that are outside quoted
/// sections (#4899). A single or double quote opens a quoted section
/// only at a field start (line start or right after a comma/tab), so an
/// apostrophe inside an unquoted word (`farmer's`) does not hide the
/// rest of the line; inside quotes, a doubled quote (`''` / `""`) is an
/// escape and stays inside. Both comma and tab reset the field start,
/// since the actual delimiter is what sniffing is trying to determine.
fn count_delimiters_outside_quotes(line: &str, delimiter: char) -> usize {
    let mut count = 0usize;
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    let mut quote_char = '\0';
    let mut at_field_start = true;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == quote_char {
                if chars.peek() == Some(&quote_char) {
                    chars.next(); // escaped quote pair: stay inside
                } else {
                    in_quotes = false;
                }
            }
            continue;
        }
        match c {
            '"' | '\'' if at_field_start => {
                in_quotes = true;
                quote_char = c;
                at_field_start = false;
            }
            ',' | '\t' => {
                if c == delimiter {
                    count += 1;
                }
                at_field_start = true;
            }
            _ => at_field_start = false,
        }
    }
    count
}

/// Validates an opened project-archive filename: the archive exporter
/// writes `.tar.gz`, and only that extension is accepted (a `.tgz` or
/// plain `.gz` file is rejected with a clear message rather than a
/// confusing parse error).
pub fn validate_archive_filename(name: &str) -> Result<(), String> {
    if name.ends_with(".tar.gz") {
        Ok(())
    } else {
        Err(format!("'{name}' is not a .tar.gz project archive"))
    }
}

/// Whether `data` starts with the gzip magic bytes — a sanity check
/// before handing the bytes to the archive parser, so a wrong file
/// type gets a clear message instead of a low-level parse error.
pub fn looks_like_gzip(data: &[u8]) -> bool {
    data.len() >= 2 && data[0] == 0x1f && data[1] == 0x8b
}

/// Imports a project archive (`.tar.gz` as produced by the project
/// archive export) into a grid + history, delegating to
/// [`refiners_core::import_project_archive`]. Maps the core error to a
/// user-facing string; non-gzip input is rejected up front with a
/// clear message.
pub fn import_archive_bytes(data: &[u8]) -> Result<(Grid, History), String> {
    if !looks_like_gzip(data) {
        return Err("file is not a gzip-compressed project archive".to_string());
    }
    refiners_core::import_project_archive(data).map_err(|e| e.to_string())
}

/// Imports `text` in the given format with the UI's row budget.
///
/// CSV and TSV use [`CsvOptions`] with the comma/tab delimiter and
/// otherwise-default settings; JSON and XML use their default options.
/// Every format applies [`IMPORT_ROW_BUDGET`] the same way
/// [`import_csv_text`] does: the importer's `max_rows` soft limit is set
/// one row past the budget and the result is checked, so an over-budget
/// input fails with a clear error instead of being silently truncated.
/// Spreadsheet and archive inputs are binary: they read the picked
/// file's bytes through the configured byte path, and this text entry
/// point returns a clear error for them. Unknown formats are rejected
/// with a clear message.
pub fn import_text(text: &str, format: ImportFormatKind) -> Result<Grid, String> {
    match format {
        ImportFormatKind::Csv => import_delimited_text(text, b','),
        ImportFormatKind::Tsv => import_delimited_text(text, b'\t'),
        ImportFormatKind::Json => {
            let options = JsonOptions {
                max_rows: Some(IMPORT_ROW_BUDGET + 1),
                ..JsonOptions::default()
            };
            let grid = import_json(text, &options).map_err(|e| e.to_string())?;
            check_import_budget(grid)
        }
        ImportFormatKind::Ndjson => import_ndjson_text(text, Some(IMPORT_ROW_BUDGET + 1)),
        ImportFormatKind::Xml => {
            let options = XmlOptions {
                max_rows: Some(IMPORT_ROW_BUDGET + 1),
                ..XmlOptions::default()
            };
            let grid = import_xml(text, &options).map_err(|e| e.to_string())?;
            check_import_budget(grid)
        }
        ImportFormatKind::RdfTurtle => {
            import_rdf_text(text, RdfFormat::Turtle, Some(IMPORT_ROW_BUDGET + 1))
        }
        ImportFormatKind::FixedWidth => import_fixed_width_text(text, Some(IMPORT_ROW_BUDGET + 1)),
        ImportFormatKind::Sql => import_sql_text(text, Some(IMPORT_ROW_BUDGET + 1)),
        ImportFormatKind::PcAxis => {
            let grid = import_pc_axis(text).map_err(|e| e.to_string())?;
            check_import_budget(grid)
        }
        ImportFormatKind::Wikitext => {
            let grid = import_wikitext(text).map_err(|e| e.to_string())?;
            check_import_budget(grid)
        }
        ImportFormatKind::Orcid => Err(
            "ORCID v3.0 import reads a local XML/JSON file with the file picker (offline only — no live ORCID API calls)"
                .to_string(),
        ),
        ImportFormatKind::Spreadsheet => Err(
            "spreadsheet import (.xlsx/.xls/.xlsm/.xlsb/.ods) reads the file bytes directly — \
             pick a spreadsheet file with the file picker, not the text area"
                .to_string(),
        ),
        ImportFormatKind::Archive => Err(
            "archive import (.zip/.tar.gz) reads the file bytes directly — \
             pick an archive file with the file picker, not the text area"
                .to_string(),
        ),
        ImportFormatKind::Zstd => Err(
            "zstd import (.zst/.tar.zst) reads the file bytes directly — \
             pick a zstd file with the file picker, not the text area"
                .to_string(),
        ),
        // Binary ISO 2709 MARC never flows through the text pipeline:
        // the UI reads the file bytes and calls `import_marc` directly
        // (see `import_marc_bytes`). This arm is defensive — the text
        // area cannot carry binary MARC.
        ImportFormatKind::Marc => Err(
            "MARC import reads the file bytes directly (binary .mrc/.marc is not text) — \
             pick a MARC file with the file picker, not the text area"
                .to_string(),
        ),
        ImportFormatKind::Parquet => Err(
            "Parquet import (.parquet) requires DuckDB and reads the file bytes directly — \
             pick a .parquet file with the file picker, not the text area"
                .to_string(),
        ),
        ImportFormatKind::Unknown => Err(
            "could not determine the file format — pick one explicitly in the dropdown"
                .to_string(),
        ),
    }
}

/// Imports delimited text (CSV/TSV) with the given delimiter byte,
/// otherwise-default [`CsvOptions`], and the UI row budget.
fn import_delimited_text(text: &str, delimiter: u8) -> Result<Grid, String> {
    // refiners-core's `CsvOptions::max_rows` is a soft limit that silently
    // truncates, so probe one row past the budget: a grid that comes
    // back larger than the budget proves the input exceeded it. (The
    // importer's own hard caps — MAX_IMPORT_ROWS, MAX_TOTAL_CELLS —
    // still apply below this budget and their errors propagate.)
    let options = CsvOptions {
        delimiter,
        max_rows: Some(IMPORT_ROW_BUDGET + 1),
        ..CsvOptions::default()
    };
    let grid = import_csv(text, &options).map_err(|e| e.to_string())?;
    check_import_budget(grid)
}

/// Like [`import_text`], with a progress callback for CSV/TSV imports
/// (#4236). The callback fires once per record with byte-offset
/// progress (see [`refiners_core::importer::import_csv_with_progress`]);
/// JSON/XML imports ignore it because their core importers do not
/// report progress yet. Note the callback is synchronous: the app
/// layer renders the bar, but a sync parse blocks the browser's paint
/// between callbacks — visible animation needs the async/chunked core
/// follow-ups documented in the core progress module.
pub fn import_text_with_progress(
    text: &str,
    format: ImportFormatKind,
    progress: refiners_core::progress::ProgressCallback<'_>,
) -> Result<Grid, String> {
    match format {
        ImportFormatKind::Csv => import_delimited_text_with_progress(text, b',', progress),
        ImportFormatKind::Tsv => import_delimited_text_with_progress(text, b'\t', progress),
        other => import_text(text, other),
    }
}

/// Like [`import_delimited_text`], reporting per-record progress
/// through the core callback.
fn import_delimited_text_with_progress(
    text: &str,
    delimiter: u8,
    progress: refiners_core::progress::ProgressCallback<'_>,
) -> Result<Grid, String> {
    let options = CsvOptions {
        delimiter,
        max_rows: Some(IMPORT_ROW_BUDGET + 1),
        ..CsvOptions::default()
    };
    let grid = refiners_core::importer::import_csv_with_progress(text, &options, progress)
        .map_err(|e| e.to_string())?;
    check_import_budget(grid)
}

// ---------------------------------------------------------------------------
// Import encoding selector (#6597): a picked CSV/TSV file imports from
// its RAW BYTES decoded with the chosen `EncodingOption`, instead of
// the lossy UTF-8 text view. Pasted content is already text and stays
// on the existing &str path (the selector is inert there).
// ---------------------------------------------------------------------------

/// The curated encoding choices in the import panel's selector, as
/// (value, label) pairs — the value is what the selector submits (and
/// what [`encoding_option_from_value`] parses), the label what the
/// user sees. Auto is the default; the label list is deliberately
/// short. `iso-8859-1` is offered even though the WHATWG standard maps
/// it to windows-1252 (both decode the accented range identically) —
/// users know the name from their tools.
pub const ENCODING_CHOICES: [(&str, &str); 7] = [
    ("auto", "Auto (detect)"),
    ("utf-8", "UTF-8"),
    ("windows-1252", "Windows-1252 (Western European)"),
    ("iso-8859-1", "ISO-8859-1 (Latin-1)"),
    ("shift_jis", "Shift_JIS (Japanese)"),
    ("utf-16le", "UTF-16LE"),
    ("utf-16be", "UTF-16BE"),
];

/// Parses a selector value back into the core [`EncodingOption`].
/// `auto` → [`EncodingOption::Auto`], `utf-8` → [`EncodingOption::Utf8`],
/// anything else → [`EncodingOption::Label`] — unknown labels are
/// rejected later by the core decoder with a clear error, so a stale
/// or hand-edited value cannot silently mis-decode.
pub fn encoding_option_from_value(value: &str) -> EncodingOption {
    match value {
        "auto" => EncodingOption::Auto,
        "utf-8" => EncodingOption::Utf8,
        other => EncodingOption::Label(other.to_string()),
    }
}

/// Whether the bytes start with a Unicode BOM (UTF-8, UTF-16LE or
/// UTF-16BE) — the cases where detection is definitive rather than a
/// statistical guess, so the status line can say so honestly.
fn has_unicode_bom(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xEF, 0xBB, 0xBF])
        || bytes.starts_with(&[0xFF, 0xFE])
        || bytes.starts_with(&[0xFE, 0xFF])
}

/// The status-line encoding note for a byte-path import. A Unicode
/// BOM wins over every choice in the core decoder (documented
/// semantics), so whenever one is present the note says so — an
/// explicit label alone would misreport what the file actually
/// decodes as. Under Auto without a BOM the note reports what
/// [`refiners_core::detect_encoding`] found, honestly marked
/// `(heuristic)` (the core detector is a statistical guess,
/// unreliable on short inputs). Empty when there are no raw bytes
/// (pasted content: the selector is inert).
pub fn encoding_status_note(bytes: &[u8], option: &EncodingOption) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if has_unicode_bom(bytes) {
        let detected = refiners_core::detect_encoding(bytes);
        return match option {
            EncodingOption::Auto => format!("detected: {detected} (BOM)"),
            EncodingOption::Utf8 => {
                format!("encoding: UTF-8 chosen, but the BOM wins — decoded as {detected}")
            }
            EncodingOption::Label(label) => {
                format!("encoding: {label} chosen, but the BOM wins — decoded as {detected}")
            }
        };
    }
    match option {
        EncodingOption::Auto => {
            let detected = refiners_core::detect_encoding(bytes);
            format!("detected: {detected} (heuristic)")
        }
        EncodingOption::Utf8 => "encoding: UTF-8".to_string(),
        EncodingOption::Label(label) => format!("encoding: {label}"),
    }
}

/// The note formatted as a status-line suffix (empty, or " — <note>").
fn encoding_note_suffix(bytes: &[u8], option: &EncodingOption) -> String {
    let note = encoding_status_note(bytes, option);
    if note.is_empty() {
        String::new()
    } else {
        format!(" — {note}")
    }
}

/// Decodes raw import bytes with the chosen encoding, returning the
/// decoded text and the status-line suffix.
///
/// Used by the engine path ([`engine_import_bytes`]): the DuckDB CSV
/// reader assumes UTF-8, so the engine is fed the decoded UTF-8 bytes.
/// The Rust picked-file path uses the core's nominal
/// [`refiners_core::import_csv_bytes_with_progress`] entry point
/// directly (see [`import_delimited_bytes_with_progress`]) — this
/// helper predates that core variant, when the app hand-rolled the
/// decode to keep the #4236 progress callback working. The raw-byte
/// budget guard mirrors `import_csv_bytes` (which this bypasses).
pub fn decode_import_with_note(
    bytes: &[u8],
    encoding: &EncodingOption,
) -> Result<(String, String), String> {
    if bytes.len() > refiners_core::importer::MAX_IMPORT_BYTES {
        return Err(format!(
            "input exceeds the {} MiB byte budget",
            refiners_core::importer::MAX_IMPORT_BYTES / (1024 * 1024)
        ));
    }
    let text =
        refiners_core::decode_import_bytes(bytes, encoding).map_err(|e| e.to_string())?;
    let suffix = encoding_note_suffix(bytes, encoding);
    Ok((text, suffix))
}

/// The bytes to upload for a CSV/TSV DuckDB engine import (#6597):
/// the picked file's raw bytes decoded with the chosen encoding. The
/// engine's CSV reader assumes UTF-8, so non-UTF-8 input is decoded
/// first and the engine is fed the decoded UTF-8 bytes — keeping the
/// engine path's encoding semantics identical to the Rust importer
/// path (which decodes the same way). Returns the upload bytes and
/// the status-line suffix. JSON engine imports keep the raw bytes
/// (JSON is UTF-8 by specification; the selector is CSV/TSV-scoped).
pub fn engine_import_bytes(
    bytes: &[u8],
    encoding: &EncodingOption,
) -> Result<(Vec<u8>, String), String> {
    let (text, suffix) = decode_import_with_note(bytes, encoding)?;
    Ok((text.into_bytes(), suffix))
}

/// Imports CSV/TSV from the picked file's raw bytes through the core's
/// nominal bytes entry point [`refiners_core::import_csv_bytes_with_progress`]
/// (#6597 + #4236): the chosen [`EncodingOption`] decodes the bytes
/// AND the per-record progress callback keeps working — the
/// combination the app hand-rolled via [`decode_import_with_note`]
/// before this core variant existed. Returns the grid and the
/// status-line encoding suffix. Formats other than CSV/TSV are
/// rejected (the byte path is delimited-only); the row budget is
/// enforced exactly like the text path.
pub fn import_delimited_bytes_with_progress(
    bytes: &[u8],
    format: ImportFormatKind,
    encoding: &EncodingOption,
    progress: refiners_core::progress::ProgressCallback<'_>,
) -> Result<(Grid, String), String> {
    let delimiter = match format {
        ImportFormatKind::Csv => b',',
        ImportFormatKind::Tsv => b'\t',
        other => {
            return Err(format!(
                "the encoding byte path applies to CSV/TSV only, not {}",
                other.label()
            ))
        }
    };
    let options = CsvOptions {
        delimiter,
        max_rows: Some(IMPORT_ROW_BUDGET + 1),
        encoding: encoding.clone(),
        ..CsvOptions::default()
    };
    let grid = refiners_core::import_csv_bytes_with_progress(bytes, &options, progress)
        .map_err(|e| e.to_string())?;
    let grid = check_import_budget(grid)?;
    let suffix = encoding_note_suffix(bytes, encoding);
    Ok((grid, suffix))
}

/// CSV header choices exposed by the import panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsvHeaderMode {
    First,
    None,
    Selected,
}

impl CsvHeaderMode {
    pub const ALL: [CsvHeaderMode; 3] = [
        CsvHeaderMode::First,
        CsvHeaderMode::None,
        CsvHeaderMode::Selected,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CsvHeaderMode::First => "First row",
            CsvHeaderMode::None => "No header",
            CsvHeaderMode::Selected => "Selected row",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|mode| mode.label() == label)
    }
}

/// Complete import-panel configuration shared by preview, replace and append.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportConfig {
    pub format: ImportFormatKind,
    pub encoding: String,
    pub csv_header: CsvHeaderMode,
    pub csv_header_row: usize,
    pub csv_skip_rows: usize,
    pub csv_infer_numbers: bool,
    pub json_record_path: String,
    pub json_max_depth: usize,
    pub json_trim_strings: bool,
    pub xml_record_element: String,
    pub xml_trim_strings: bool,
    pub xml_infer_numbers: bool,
    pub marc_encoding: MarcEncoding,
    pub marc_join_separator: String,
    pub marc_skip_damaged: bool,
    pub xls_sheet_name: String,
    pub xls_sheet_index: usize,
    pub xls_header_rows: usize,
    pub xls_trim_strings: bool,
    pub xls_skip_empty_rows: bool,
    pub rdf_format: RdfFormat,
    pub orcid_file_format: OrcidFileFormat,
    pub orcid_section: String,
    pub orcid_json_kind: String,
}

impl Default for ImportConfig {
    fn default() -> Self {
        Self {
            format: ImportFormatKind::Csv,
            encoding: "auto".to_string(),
            csv_header: CsvHeaderMode::First,
            csv_header_row: 1,
            csv_skip_rows: 0,
            csv_infer_numbers: true,
            json_record_path: "[]".to_string(),
            json_max_depth: 8,
            json_trim_strings: false,
            xml_record_element: String::new(),
            xml_trim_strings: false,
            xml_infer_numbers: true,
            marc_encoding: MarcEncoding::Auto,
            marc_join_separator: "; ".to_string(),
            marc_skip_damaged: false,
            xls_sheet_name: String::new(),
            xls_sheet_index: 0,
            xls_header_rows: 1,
            xls_trim_strings: false,
            xls_skip_empty_rows: true,
            rdf_format: RdfFormat::Turtle,
            orcid_file_format: OrcidFileFormat::Auto,
            orcid_section: "works".to_string(),
            orcid_json_kind: "record".to_string(),
        }
    }
}

impl ImportConfig {
    /// Whether core-only settings require the Rust importer. Encoding is
    /// deliberately excluded: the engine CSV path supports the same decode.
    pub fn requires_rust(&self) -> bool {
        match self.format {
            ImportFormatKind::Csv | ImportFormatKind::Tsv => {
                self.csv_header != CsvHeaderMode::First
                    || self.csv_skip_rows != 0
                    || !self.csv_infer_numbers
            }
            ImportFormatKind::Json => {
                self.json_max_depth != JsonOptions::default().max_depth
                    || self.json_trim_strings
                    || parse_json_record_path(&self.json_record_path)
                        .map(|path| !path.is_empty())
                        .unwrap_or(true)
            }
            ImportFormatKind::Xml => {
                !self.xml_record_element.trim().is_empty()
                    || self.xml_trim_strings
                    || !self.xml_infer_numbers
            }
            _ => false,
        }
    }

    pub fn csv_options(&self) -> Result<CsvOptions, String> {
        let delimiter = match self.format {
            ImportFormatKind::Csv => b',',
            ImportFormatKind::Tsv => b'\t',
            other => {
                return Err(format!(
                    "CSV options apply to CSV/TSV only, not {}",
                    other.label()
                ))
            }
        };
        if self.csv_header == CsvHeaderMode::Selected && self.csv_header_row == 0 {
            return Err("the CSV header row is 1-based; row 0 is invalid".to_string());
        }
        let (has_header, header_row) = match self.csv_header {
            CsvHeaderMode::First => (true, None),
            CsvHeaderMode::None => (false, None),
            CsvHeaderMode::Selected => (true, Some(self.csv_header_row)),
        };
        Ok(CsvOptions {
            delimiter,
            has_header,
            header_row,
            skip_data_rows: self.csv_skip_rows,
            infer_numbers: self.csv_infer_numbers,
            max_rows: Some(IMPORT_ROW_BUDGET + 1),
            encoding: encoding_option_from_value(&self.encoding),
        })
    }

    pub fn json_options(&self) -> Result<JsonOptions, String> {
        Ok(JsonOptions {
            max_depth: self.json_max_depth,
            record_path: parse_json_record_path(&self.json_record_path)?,
            max_rows: Some(IMPORT_ROW_BUDGET + 1),
            trim_strings: self.json_trim_strings,
        })
    }

    pub fn xml_options(&self) -> Result<XmlOptions, String> {
        let record_element = self.xml_record_element.trim();
        Ok(XmlOptions {
            record_element: (!record_element.is_empty()).then(|| record_element.to_string()),
            max_rows: Some(IMPORT_ROW_BUDGET + 1),
            trim_strings: self.xml_trim_strings,
            infer_numbers: self.xml_infer_numbers,
        })
    }

    pub fn xls_options(&self) -> Result<XlsOptions, String> {
        let sheet_name = self.xls_sheet_name.trim();
        Ok(XlsOptions {
            sheet_name: (!sheet_name.is_empty()).then(|| sheet_name.to_string()),
            sheet_index: sheet_name.is_empty().then_some(self.xls_sheet_index),
            header_rows: self.xls_header_rows,
            max_rows: Some(IMPORT_ROW_BUDGET + 1),
            trim_strings: self.xls_trim_strings,
            skip_empty_rows: self.xls_skip_empty_rows,
        })
    }
}

/// Parses a JSON record path as an array of object-key segments. Segments
/// are not split on `/`, so keys containing slashes remain addressable.
pub fn parse_json_record_path(text: &str) -> Result<Vec<String>, String> {
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| format!("JSON record path must be a JSON array of strings: {e}"))?;
    let segments = value
        .as_array()
        .ok_or_else(|| "JSON record path must be a JSON array of strings".to_string())?;
    segments
        .iter()
        .map(|segment| {
            segment
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("JSON record path segment {segment} is not a string"))
        })
        .collect()
}

/// Result of the shared configured parse used by all import actions.
#[derive(Debug)]
pub struct ConfiguredImport {
    pub grid: Grid,
    pub encoding_note: String,
}

/// Maximum picked-file byte size mirrored into the Import `<textarea>`.
/// Larger text files and binary formats (MARC, spreadsheets, archives) stay in
/// `import_file_bytes` so uploading multi-megabyte files does not freeze the
/// browser DOM by laying out tens of megabytes inside a `<textarea>`.
pub const IMPORT_TEXTAREA_MAX_BYTES: usize = 256 * 1024;

/// Returns the text to mirror into the Import `<textarea>` after a file pick,
/// or `None` when the file is binary or exceeds [`IMPORT_TEXTAREA_MAX_BYTES`].
pub fn import_textarea_text(format: ImportFormatKind, bytes: &[u8]) -> Option<String> {
    if matches!(
        format,
        ImportFormatKind::Marc
            | ImportFormatKind::Orcid
            | ImportFormatKind::Spreadsheet
            | ImportFormatKind::Archive
            | ImportFormatKind::Zstd
            | ImportFormatKind::Parquet
    ) || bytes.len() > IMPORT_TEXTAREA_MAX_BYTES
    {
        return None;
    }
    Some(String::from_utf8_lossy(bytes).into_owned())
}

/// Parses one source with the complete UI configuration and normal import
/// budget. Picked CSV/TSV bytes take the encoding-aware raw-byte path;
/// pasted text uses the same options through the text path. Large picked text
/// files that were not mirrored into the `<textarea>` fall back to `bytes`.
pub fn parse_configured_import(
    config: &ImportConfig,
    text: &str,
    bytes: &[u8],
    file_name: &str,
    progress: refiners_core::progress::ProgressCallback<'_>,
) -> Result<ConfiguredImport, String> {
    let owned_text;
    let effective_text = if text.is_empty() && !bytes.is_empty() {
        owned_text = String::from_utf8_lossy(bytes);
        owned_text.as_ref()
    } else {
        text
    };
    match config.format {
        ImportFormatKind::Csv | ImportFormatKind::Tsv => {
            let options = config.csv_options()?;
            if bytes.is_empty() {
                let grid =
                    refiners_core::importer::import_csv_with_progress(text, &options, progress)
                        .map_err(|e| e.to_string())?;
                Ok(ConfiguredImport {
                    grid: check_import_budget(grid)?,
                    encoding_note: String::new(),
                })
            } else {
                let grid = refiners_core::import_csv_bytes_with_progress(bytes, &options, progress)
                    .map_err(|e| e.to_string())?;
                let encoding_note = encoding_note_suffix(bytes, &options.encoding);
                Ok(ConfiguredImport {
                    grid: check_import_budget(grid)?,
                    encoding_note,
                })
            }
        }
        ImportFormatKind::Json => {
            let options = config.json_options()?;
            let grid = import_json(effective_text, &options).map_err(|e| e.to_string())?;
            Ok(ConfiguredImport {
                grid: check_import_budget(grid)?,
                encoding_note: String::new(),
            })
        }
        ImportFormatKind::Ndjson => Ok(ConfiguredImport {
            grid: import_ndjson_text(effective_text, Some(IMPORT_ROW_BUDGET + 1))?,
            encoding_note: String::new(),
        }),
        ImportFormatKind::Xml => {
            let options = config.xml_options()?;
            let grid = import_xml(effective_text, &options).map_err(|e| e.to_string())?;
            Ok(ConfiguredImport {
                grid: check_import_budget(grid)?,
                encoding_note: String::new(),
            })
        }
        ImportFormatKind::RdfTurtle => Ok(ConfiguredImport {
            grid: import_rdf_text(
                effective_text,
                config.rdf_format,
                Some(IMPORT_ROW_BUDGET + 1),
            )?,
            encoding_note: String::new(),
        }),
        ImportFormatKind::FixedWidth => Ok(ConfiguredImport {
            grid: import_fixed_width_text(effective_text, Some(IMPORT_ROW_BUDGET + 1))?,
            encoding_note: String::new(),
        }),
        ImportFormatKind::Sql => Ok(ConfiguredImport {
            grid: import_sql_text(effective_text, Some(IMPORT_ROW_BUDGET + 1))?,
            encoding_note: String::new(),
        }),
        ImportFormatKind::PcAxis => {
            let grid = import_pc_axis(effective_text).map_err(|e| e.to_string())?;
            Ok(ConfiguredImport {
                grid: check_import_budget(grid)?,
                encoding_note: String::new(),
            })
        }
        ImportFormatKind::Wikitext => {
            let grid = import_wikitext(effective_text).map_err(|e| e.to_string())?;
            Ok(ConfiguredImport {
                grid: check_import_budget(grid)?,
                encoding_note: String::new(),
            })
        }
        ImportFormatKind::Orcid => Ok(ConfiguredImport {
            grid: import_orcid_bytes(
                bytes,
                file_name,
                config.orcid_file_format,
                &config.orcid_section,
                &config.orcid_json_kind,
            )?,
            encoding_note: String::new(),
        }),
        ImportFormatKind::Marc => {
            if bytes.is_empty() {
                return Err(
                    "pick a MARC file with the file picker (binary .mrc/.marc reads the file bytes, not the text area)"
                        .to_string(),
                );
            }
            let options = marc_options_for_ui(
                file_name,
                config.marc_encoding,
                &config.marc_join_separator,
                config.marc_skip_damaged,
            )?;
            Ok(ConfiguredImport {
                grid: import_marc_bytes(bytes, &options)?,
                encoding_note: String::new(),
            })
        }
        ImportFormatKind::Spreadsheet => {
            if bytes.is_empty() {
                return Err(
                    "pick a spreadsheet file (.xlsx/.xls/.ods) with the file picker — binary spreadsheets cannot be pasted as text"
                        .to_string(),
                );
            }
            let options = config.xls_options()?;
            let grid = import_xls(bytes, &options).map_err(|e| e.to_string())?;
            Ok(ConfiguredImport {
                grid: check_import_budget(grid)?,
                encoding_note: String::new(),
            })
        }
        ImportFormatKind::Archive => {
            if bytes.is_empty() {
                return Err(
                    "pick an archive file (.zip/.tar.gz) with the file picker — archives cannot be pasted as text"
                        .to_string(),
                );
            }
            let lower = file_name.to_lowercase();
            let grid = if lower.ends_with(".tar.gz") && looks_like_gzip(bytes) {
                match import_archive_bytes(bytes) {
                    Ok((g, _)) => g,
                    Err(_) => import_archive(
                        bytes,
                        ArchiveFormat::TarGz,
                        &ArchiveOptions::default(),
                    )
                    .map_err(|e| e.to_string())?,
                }
            } else {
                import_archive(bytes, ArchiveFormat::Zip, &ArchiveOptions::default())
                    .map_err(|e| e.to_string())?
            };
            Ok(ConfiguredImport {
                grid: check_import_budget(grid)?,
                encoding_note: String::new(),
            })
        }
        ImportFormatKind::Zstd => {
            if bytes.is_empty() {
                return Err(
                    "pick a zstd file (.zst/.tar.zst) with the file picker — binary archives cannot be pasted as text"
                        .to_string(),
                );
            }
            let lower = file_name.to_lowercase();
            let opts = ArchiveOptions::default();
            let grid = if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
                import_archive(bytes, ArchiveFormat::TarZst, &opts).map_err(|e| e.to_string())?
            } else {
                let inner = zst_inner_name(file_name);
                import_zst(bytes, &inner, &opts).map_err(|e| e.to_string())?
            };
            Ok(ConfiguredImport {
                grid: check_import_budget(grid)?,
                encoding_note: String::new(),
            })
        }
        ImportFormatKind::Parquet => Err(
            "Parquet import (.parquet) requires DuckDB in the browser — enable DuckDB in Projects and click Import (preview is not available for Parquet)"
                .to_string(),
        ),
        ImportFormatKind::Unknown => Err(
            "could not determine the file format — pick one explicitly in the dropdown".to_string(),
        ),
    }
}

/// Option-sensitive preview shaped from the same full parse as import.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportPreview {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub total_rows: usize,
    pub truncated: bool,
    pub encoding_note: String,
}

pub fn preview_configured_import(
    config: &ImportConfig,
    text: &str,
    bytes: &[u8],
    file_name: &str,
    limit: usize,
) -> Result<ImportPreview, String> {
    let parsed = parse_configured_import(config, text, bytes, file_name, None)?;
    let grid = parsed.grid;
    let rows: Vec<Vec<String>> = grid
        .rows()
        .iter()
        .take(limit)
        .map(|row| {
            row.cells()
                .iter()
                .map(|cell| cell.value().to_string())
                .collect()
        })
        .collect();
    let total_rows = grid.len();
    Ok(ImportPreview {
        columns: grid.column_model().names().to_vec(),
        truncated: total_rows > rows.len(),
        rows,
        total_rows,
        encoding_note: parsed.encoding_note,
    })
}

/// Rejects grids larger than [`IMPORT_ROW_BUDGET`] with a clear error
/// (the importers' `max_rows` soft limit would otherwise silently
/// truncate).
fn check_import_budget(grid: Grid) -> Result<Grid, String> {
    if grid.len() > IMPORT_ROW_BUDGET {
        return Err(format!(
            "import exceeds the {IMPORT_ROW_BUDGET}-row budget; \
             split the file into smaller imports"
        ));
    }
    Ok(grid)
}

/// Evaluates the GREL expression `expr` for every row in column `col`
/// (via `refiners_core::transform_column_with_options` with the given
/// on-error policy) and applies the resulting values to the grid,
/// recording the whole application as one `Operation::MassEdit` in
/// `history` so a single undo/redo step reverts/re-applies the entire
/// transform.
///
/// Returns the number of cells actually changed; no-op results (new value
/// equal to the old one) are skipped. With [`OnError::FailFast`] (the UI
/// default) a GREL error aborts the whole transform and nothing is
/// applied; the other policies decide per failing cell what value is
/// stored (see [`OnError`]).
pub fn apply_transform(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    expr: &str,
    on_error: OnError,
) -> Result<usize, String> {
    let changes = compute_transform_changes(grid, col, expr, on_error)?;
    apply_precomputed_changes_with_recipe(grid, history, col, changes, expr, on_error)
}

/// Non-mutating GREL evaluation preview for the terminal console
/// Evaluates `expr` over column `col` with
/// [`OnError::KeepOriginal`] — one bad row keeps its original value
/// instead of aborting the preview — and returns up to `limit` display
/// strings. The grid is never modified and no history is recorded.
/// The evaluation is shared with the transform panel's before/after
/// preview ([`preview_transform`]) through `preview_values`; this
/// console variant keeps `cell_preview_text`'s labeling (empty
/// strings render blank).
pub fn preview_grel(
    grid: &Grid,
    col: usize,
    expr: &str,
    limit: usize,
) -> Result<Vec<String>, String> {
    Ok(preview_values(grid, col, expr, OnError::KeepOriginal, limit)?
        .iter()
        .take(limit)
        .map(cell_preview_text)
        .collect())
}

/// Lightweight GREL syntax check for live UI validation: parses and compiles
/// the expression only without evaluating any rows.
pub fn syntax_check_grel(_grid: &Grid, _col: usize, expr: &str) -> Result<(), String> {
    refiners_core::grel::validate_syntax(expr).map_err(|e| e.to_string())
}

/// Builds a tiny slice grid containing only the specified row indices so
/// filtered previews never evaluate all 100K+ rows.
fn slice_grid_rows(grid: &Grid, row_indices: &[usize]) -> Result<Grid, String> {
    let mut rows = Vec::with_capacity(row_indices.len());
    let grid_rows = grid.rows();
    for &idx in row_indices {
        if let Some(r) = grid_rows.get(idx) {
            rows.push(r.clone());
        }
    }
    Grid::with_rows(grid.column_model().clone(), rows).map_err(|e| e.to_string())
}

/// Display text for one previewed cell value: nulls and errors are
/// labeled so console output is unambiguous (CellValue's Display
/// renders null as an empty string, which would look like a blank
/// result in the console).
fn cell_preview_text(value: &CellValue) -> String {
    match value {
        CellValue::Null => "null".to_string(),
        CellValue::Error(msg) => format!("error: {msg}"),
        other => other.to_string(),
    }
}

/// Evaluates `expr` over at most `limit` rows of column `col` with the given
/// on-error policy while preserving full-grid context (`cells`, `rowAt`).
fn preview_values(
    grid: &Grid,
    col: usize,
    expr: &str,
    on_error: OnError,
    limit: usize,
) -> Result<Vec<CellValue>, String> {
    if col >= grid.column_model().len() {
        return Err(format!(
            "column {col} out of range ({} columns)",
            grid.column_model().len()
        ));
    }
    let options = TransformOptions { on_error };
    refiners_core::grel::preview_column_with_options(grid, col, expr, &options, limit)
        .map_err(|e| e.to_string())
}

/// How many rows the transform panel's live preview shows.
pub const TRANSFORM_PREVIEW_LIMIT: usize = 8;

/// One row of the transform panel's before/after preview.
#[derive(Clone, Debug, PartialEq)]
pub struct TransformPreviewRow {
    /// Row index in the grid.
    pub row: usize,
    /// Display text of the cell before the transform.
    pub before: String,
    /// Display text after evaluating the expression.
    pub after: String,
}

/// Non-mutating live transform preview for the transform panel
/// (parity §1.4): evaluates `expr` over column `col` with the same
/// on-error policy the Apply button uses — so the preview fails
/// exactly where Apply would — and returns the first `limit` rows as
/// before/after display pairs. The grid is never modified and no
/// history is recorded; the caller labels the result as a preview.
///
/// Unlike the terminal console's [`preview_grel`], empty strings
/// render as `(empty)` so a blank cell is distinguishable from a
/// missing value in the before/after table.
pub fn preview_transform(
    grid: &Grid,
    col: usize,
    expr: &str,
    on_error: OnError,
    limit: usize,
) -> Result<Vec<TransformPreviewRow>, String> {
    let values = preview_values(grid, col, expr, on_error, limit)?;
    let grid_rows = grid.rows();
    let mut rows = Vec::with_capacity(values.len().min(limit));
    for (i, value) in values.iter().enumerate().take(limit) {
        let before = grid_rows
            .get(i)
            .and_then(|r| r.get(col))
            .map(|c| preview_pair_text(c.value()))
            .unwrap_or_default();
        rows.push(TransformPreviewRow {
            row: i,
            before,
            after: preview_pair_text(value),
        });
    }
    Ok(rows)
}

/// Display text for one side of a before/after preview pair: like
/// [`cell_preview_text`], but empty strings render as `(empty)`.
fn preview_pair_text(value: &CellValue) -> String {
    match value {
        CellValue::String(s) if s.is_empty() => "(empty)".to_string(),
        other => cell_preview_text(other),
    }
}

fn err_col_oob(col: usize, len: usize) -> String {
    format!("column {col} out of range ({len} columns)")
}

/// Builds a validated [`refiners_core::join::CrossLookupRegistry`] from named
/// project grids so GREL `cross(val, "proj", "key_col")` expressions work in
/// browser transforms and previews.
pub fn build_cross_registry(
    projects: &[(&str, &Grid)],
) -> Result<refiners_core::join::CrossLookupRegistry, String> {
    let mut reg = refiners_core::join::CrossLookupRegistry::new();
    for &(raw_name, grid) in projects {
        let proj_name = raw_name.trim();
        if proj_name.is_empty() {
            return Err("cross registry: project name cannot be empty".to_string());
        }
        if reg.contains(proj_name) {
            return Err(format!(
                "cross registry: duplicate project name {proj_name:?}"
            ));
        }
        let col_cnt = grid.column_model().len();
        if col_cnt == 0 {
            return Err(format!(
                "cross registry: project {proj_name:?} has no columns"
            ));
        }
        let key_idx = grid.column_model().key_column_index();
        if key_idx >= col_cnt {
            return Err(format!(
                "cross registry: project {proj_name:?} key {}",
                err_col_oob(key_idx, col_cnt)
            ));
        }
        reg.register(proj_name, grid.clone());
    }
    Ok(reg)
}

/// Evaluates `expr` over all rows of column `col` with a caller-supplied
/// [`refiners_core::join::CrossLookupRegistry`].
pub fn transform_col_with_cross(
    grid: &Grid,
    col: usize,
    expr: &str,
    opts: &TransformOptions,
    reg: &refiners_core::join::CrossLookupRegistry,
) -> Result<Vec<CellValue>, String> {
    let col_cnt = grid.column_model().len();
    if col >= col_cnt {
        return Err(err_col_oob(col, col_cnt));
    }
    refiners_core::grel::transform_column_with_cross(grid, col, expr, opts, reg)
        .map_err(|e| e.to_string())
}

/// Non-mutating transform preview supporting `cross(...)` lookups while
/// preserving full-grid context (`cells`, `row.recordIndex`, `row.record.cells`,
/// and `rowAt`) even when `limit < grid.len()`.
pub fn preview_col_with_cross(
    grid: &Grid,
    col: usize,
    expr: &str,
    on_error: OnError,
    limit: usize,
    reg: &refiners_core::join::CrossLookupRegistry,
) -> Result<Vec<TransformPreviewRow>, String> {
    let col_cnt = grid.column_model().len();
    if col >= col_cnt {
        return Err(err_col_oob(col, col_cnt));
    }
    let count = grid.len().min(limit);
    if count == 0 {
        return Ok(Vec::new());
    }
    let grid_rows = grid.rows();
    let mut rows = Vec::with_capacity(count);
    for row_idx in 0..count {
        let before_val = grid_rows
            .get(row_idx)
            .and_then(|r| r.get(col))
            .map(|c| c.value())
            .unwrap_or(&CellValue::Null);
        let after_val = match refiners_core::grel::eval_with_cross(expr, grid, row_idx, col, reg) {
            Ok(val) => val,
            Err(err) => match on_error {
                OnError::FailFast => return Err(format!("row {row_idx}: {err}")),
                OnError::KeepOriginal => before_val.clone(),
                OnError::StoreError => CellValue::Error(err.to_string()),
                OnError::StoreBlank => CellValue::Null,
            },
        };
        rows.push(TransformPreviewRow {
            row: row_idx,
            before: preview_pair_text(before_val),
            after: preview_pair_text(&after_val),
        });
    }
    Ok(rows)
}

/// Computes `(row, new_value)` pairs that actually differ from the grid
/// without mutating the grid signal or cloning unchanged cell values.
pub fn compute_transform_changes(
    grid: &Grid,
    col: usize,
    expr: &str,
    on_error: OnError,
) -> Result<Vec<(usize, CellValue)>, String> {
    let options = TransformOptions { on_error };
    refiners_core::grel::transform_column_diff_with_options(grid, col, expr, &options)
        .map_err(|e| e.to_string())
}

/// Applies pre-diffed `(row, new_value)` pairs as one atomic mass edit.
pub fn apply_precomputed_changes(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    new_values: Vec<(usize, CellValue)>,
) -> Result<usize, String> {
    if new_values.is_empty() {
        return Ok(0);
    }
    history
        .exec_mass_edit(grid, col, new_values)
        .map_err(|e| e.to_string())
}

/// Applies pre-diffed whole-column transform `(row, new_value)` pairs as one
/// atomic mass edit and attaches a lightweight [`OperationRecipe::TextTransform`]
/// so UI `Extract` stays compact regardless of row count.
pub fn apply_precomputed_changes_with_recipe(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    new_values: Vec<(usize, CellValue)>,
    expr: &str,
    on_error: OnError,
) -> Result<usize, String> {
    if new_values.is_empty() {
        return Ok(0);
    }
    let col_name = grid
        .column_model()
        .name(col)
        .map_err(|e| e.to_string())?
        .to_string();
    let recipe = OperationRecipe::TextTransform {
        col_name,
        expr: expr.to_string(),
        on_error,
    };
    history
        .exec_mass_edit_with_recipe(grid, col, new_values, recipe)
        .map_err(|e| e.to_string())
}

/// The on-error policies offered in the transform bar's selector, in UI
/// order. The first entry ([`OnError::FailFast`]) is the default.
pub const ON_ERROR_CHOICES: [OnError; 4] = [
    OnError::FailFast,
    OnError::KeepOriginal,
    OnError::StoreError,
    OnError::StoreBlank,
];

/// Human-readable label for an on-error policy (also used as the
/// selector option value).
pub fn on_error_label(on_error: OnError) -> &'static str {
    match on_error {
        OnError::FailFast => "fail fast (abort on first error)",
        OnError::KeepOriginal => "keep original",
        OnError::StoreError => "store error",
        OnError::StoreBlank => "set to blank",
    }
}

/// Parses a selector option value back into an on-error policy.
pub fn on_error_from_label(label: &str) -> Option<OnError> {
    ON_ERROR_CHOICES
        .iter()
        .copied()
        .find(|policy| on_error_label(*policy) == label)
}

/// The one-click common transforms offered in the UI, mirroring
/// OpenRefine's Edit cells → Common transforms menu (implemented in
/// `refiners_core::transforms`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommonTransform {
    /// Trim leading and trailing whitespace.
    Trim,
    /// "Collapse consecutive whitespace".
    CollapseWhitespace,
    /// "Unescape HTML entities".
    UnescapeHtmlEntities,
    /// "Replace smart quotes with ASCII".
    SmartQuotesToAscii,
    /// Replace typographic dashes with the ASCII hyphen-minus.
    DashesToAscii,
    /// Convert text to title case.
    ToTitlecase,
    /// Convert text to uppercase.
    ToUppercase,
    /// Convert text to lowercase.
    ToLowercase,
    /// Parse strings/booleans into finite numbers (keep original on failure).
    ToNumber,
    /// Parse ISO-8601 UTC, `YYYY-MM-DD`, or `MM/DD/YYYY` strings into dates (keep original on failure).
    ToDate,
    /// Convert non-null, non-error values to text strings.
    ToText,
    /// Blank out cells to `null`.
    ToNull,
    /// Blank out cells to the empty string `""`.
    ToEmptyString,
}

impl CommonTransform {
    /// All common transforms, in strict alphabetical order by label.
    pub const ALL: [CommonTransform; 13] = [
        CommonTransform::CollapseWhitespace,
        CommonTransform::DashesToAscii,
        CommonTransform::SmartQuotesToAscii,
        CommonTransform::ToDate,
        CommonTransform::ToEmptyString,
        CommonTransform::ToLowercase,
        CommonTransform::ToNull,
        CommonTransform::ToNumber,
        CommonTransform::ToText,
        CommonTransform::ToTitlecase,
        CommonTransform::ToUppercase,
        CommonTransform::Trim,
        CommonTransform::UnescapeHtmlEntities,
    ];

    /// Human-readable button/menu label.
    pub fn label(self) -> &'static str {
        match self {
            CommonTransform::Trim => "Trim whitespace",
            CommonTransform::CollapseWhitespace => "Collapse whitespace",
            CommonTransform::UnescapeHtmlEntities => "Unescape HTML entities",
            CommonTransform::SmartQuotesToAscii => "Smart quotes → ASCII",
            CommonTransform::DashesToAscii => "Dashes → ASCII",
            CommonTransform::ToTitlecase => "To titlecase",
            CommonTransform::ToUppercase => "To uppercase",
            CommonTransform::ToLowercase => "To lowercase",
            CommonTransform::ToNumber => "To number",
            CommonTransform::ToDate => "To date",
            CommonTransform::ToText => "To text",
            CommonTransform::ToNull => "To null (blank out)",
            CommonTransform::ToEmptyString => "To empty string",
        }
    }

    /// The GREL expression equivalent to this button's effect (the
    /// OpenRefine counterpart documented on the core transform
    /// function), shown in the "show the code" transparency panel so
    /// a one-click transform's effect is inspectable as code. The
    /// button itself applies the Rust cell function, not the
    /// expression; the expression is the readable equivalent.
    pub fn grel_equivalent(self) -> &'static str {
        match self {
            CommonTransform::Trim => "value.trim()",
            CommonTransform::CollapseWhitespace => r#"value.replace(/[\p{Zs}\s]+/, ' ')"#,
            CommonTransform::UnescapeHtmlEntities => "value.unescape('html')",
            CommonTransform::SmartQuotesToAscii => {
                // Double-quoted replacement strings use bare / escaped
                // quotes (rhai escape semantics — `\'` would be a
                // malformed escape here); the expression parses in
                // this engine and in OpenRefine's GREL alike and
                // produces the plain ASCII quotes the button writes.
                r#"value.replace(/[‘’‚‛‹›]/, "'").replace(/[“”«»„]/, "\"")"#
            }
            CommonTransform::DashesToAscii => r#"value.replace(/[‐‑‒–—―−]/, "-")"#,
            CommonTransform::ToTitlecase => "value.toTitlecase()",
            CommonTransform::ToUppercase => "value.toUppercase()",
            CommonTransform::ToLowercase => "value.toLowercase()",
            CommonTransform::ToNumber => "value.toNumber()",
            CommonTransform::ToDate => "value.toDate()",
            CommonTransform::ToText => "value.toString()",
            CommonTransform::ToNull => "null",
            CommonTransform::ToEmptyString => r#""""#,
        }
    }

    /// Applies the transform to one cell value.
    fn apply_to_cell(self, value: &CellValue) -> CellValue {
        match self {
            CommonTransform::Trim => match value {
                CellValue::String(s) => CellValue::String(s.trim().to_string()),
                other => other.clone(),
            },
            CommonTransform::CollapseWhitespace => {
                refiners_core::transforms::collapse_whitespace_cell(value)
            }
            CommonTransform::ToUppercase => match value {
                CellValue::String(s) => CellValue::String(s.to_uppercase()),
                other => other.clone(),
            },
            CommonTransform::ToLowercase => match value {
                CellValue::String(s) => CellValue::String(s.to_lowercase()),
                other => other.clone(),
            },
            CommonTransform::ToTitlecase => match value {
                CellValue::String(s) => CellValue::String(titlecase_string(s)),
                other => other.clone(),
            },
            CommonTransform::UnescapeHtmlEntities => {
                refiners_core::transforms::unescape_html_entities_cell(value)
            }
            CommonTransform::SmartQuotesToAscii => {
                refiners_core::transforms::smart_quotes_to_ascii_cell(value)
            }
            CommonTransform::DashesToAscii => {
                refiners_core::transforms::dashes_to_ascii_cell(value)
            }
            CommonTransform::ToNumber => match value {
                CellValue::String(s) => match s.trim().parse::<f64>() {
                    Ok(n) if n.is_finite() => CellValue::Number(n),
                    _ => value.clone(),
                },
                CellValue::Boolean(b) => CellValue::Number(if *b { 1.0 } else { 0.0 }),
                other => other.clone(),
            },
            CommonTransform::ToDate => match value {
                CellValue::String(s) => parse_common_date(s).unwrap_or_else(|| value.clone()),
                other => other.clone(),
            },
            CommonTransform::ToText => match value {
                CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) => {
                    CellValue::String(value.to_string())
                }
                other => other.clone(),
            },
            CommonTransform::ToNull => CellValue::Null,
            CommonTransform::ToEmptyString => CellValue::String(String::new()),
        }
    }
}

/// Parses ISO-8601 UTC (`YYYY-MM-DDTHH:MM:SSZ`), date-only `YYYY-MM-DD`, or
/// month-first `MM/DD/YYYY` strings into canonical [`CellValue::Date`], matching
/// `refiners_core::grel::parse_date_with_order(s, true)`.
fn parse_common_date(input: &str) -> Option<CellValue> {
    let s = input.trim();
    if let Ok(d) = CellValue::date(s) {
        return Some(d);
    }
    let bytes = s.as_bytes();
    if bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        if let Ok(d) = CellValue::date(&format!("{s}T00:00:00Z")) {
            return Some(d);
        }
    }
    let mut parts = s.split('/');
    let (Some(m_str), Some(d_str), Some(y_str), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let (Ok(month), Ok(day), Ok(year)) = (
        m_str.parse::<u32>(),
        d_str.parse::<u32>(),
        y_str.parse::<u32>(),
    ) else {
        return None;
    };
    CellValue::date(&format!("{year:04}-{month:02}-{day:02}T00:00:00Z")).ok()
}

/// Matches `refiners_core::grel::titlecase(s, None)` and
/// `refiners_core::case::to_titlecase`: whitespace-delimited words with the first
/// character uppercased and the remaining characters lowercased.
fn titlecase_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut capitalize_next = true;
    for ch in s.chars() {
        if capitalize_next && !ch.is_whitespace() {
            for upper in ch.to_uppercase() {
                out.push(upper);
            }
            capitalize_next = false;
        } else {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        }
        if ch.is_whitespace() {
            capitalize_next = true;
        }
    }
    out
}

/// Migrates per-column facet value label maps across a column rename
/// (handles single, multiple, and swapped column names without clobbering).
pub fn migrate_facet_value_labels(
    labels: &BTreeMap<String, refiners_core::facet::FacetValueLabels>,
    old_names: &[String],
    new_names: &[String],
) -> BTreeMap<String, refiners_core::facet::FacetValueLabels> {
    let mut migrated = BTreeMap::new();
    let mut rename_map = BTreeMap::new();
    for (old, new) in old_names.iter().zip(new_names.iter()) {
        if old != new {
            rename_map.insert(old.as_str(), new.as_str());
        }
    }
    for (col_name, overlay) in labels {
        let target = rename_map
            .get(col_name.as_str())
            .copied()
            .unwrap_or(col_name.as_str());
        migrated.insert(target.to_string(), overlay.clone());
    }
    migrated
}

/// Bounded recall history for the Transform GREL expression input (Up/Down).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExprHistory {
    entries: Vec<String>,
    cursor: Option<usize>,
    draft: String,
}

impl ExprHistory {
    pub const MAX_ENTRIES: usize = 50;

    pub fn push(&mut self, expr: &str) {
        let trimmed = expr.trim();
        if trimmed.is_empty() {
            self.reset_cursor();
            return;
        }
        if self.entries.last().map(String::as_str) != Some(trimmed) {
            self.entries.push(trimmed.to_string());
            if self.entries.len() > Self::MAX_ENTRIES {
                let overflow = self.entries.len() - Self::MAX_ENTRIES;
                self.entries.drain(0..overflow);
            }
        }
        self.reset_cursor();
    }

    pub fn prev(&mut self, current: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let next_idx = match self.cursor {
            None => {
                self.draft = current.to_string();
                self.entries.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.cursor = Some(next_idx);
        self.entries.get(next_idx).cloned()
    }

    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<String> {
        match self.cursor {
            None => None,
            Some(i) if i + 1 < self.entries.len() => {
                let next_idx = i + 1;
                self.cursor = Some(next_idx);
                self.entries.get(next_idx).cloned()
            }
            Some(_) => {
                self.cursor = None;
                Some(std::mem::take(&mut self.draft))
            }
        }
    }

    pub fn reset_cursor(&mut self) {
        self.cursor = None;
        self.draft.clear();
    }
}

/// Facet value ordering in the facet panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FacetSortOrder {
    #[default]
    CountDesc,
    NameAsc,
}

/// UI color theme preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ThemeMode {
    Light,
    Dark,
    #[default]
    System,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

    pub fn attr(self) -> &'static str {
        match self {
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
            ThemeMode::System => "system",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            ThemeMode::Light => "Light",
            ThemeMode::Dark => "Dark",
            ThemeMode::System => "System",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "light" => ThemeMode::Light,
            "dark" => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }
}

/// Left-sidebar tab selection (OpenRefine-style compact navigation).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarTab {
    #[default]
    Facets,
    History,
    Cluster,
    Projects,
}

/// Primary workspace tab selection (keeps the landing view focused on
/// the data grid while every secondary tool stays one click away).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MainTab {
    #[default]
    Data,
    Transform,
    Search,
    Reconcile,
    Protect,
    Import,
    Export,
    Sql,
    Ai,
}

/// CSS custom-property theme system for Light, Dark, and System modes.
pub const THEME_STYLE: &str = r#"
html:has(.refiners-root[data-theme="dark"]),
body:has(.refiners-root[data-theme="dark"]) {
  background: #181a1f;
  color: #f3f4f6;
}
html:has(.refiners-root[data-theme="light"]),
body:has(.refiners-root[data-theme="light"]) {
  background: #f4f5f7;
  color: #1d1d1f;
}
@media (prefers-color-scheme: dark) {
  html:has(.refiners-root[data-theme="system"]),
  body:has(.refiners-root[data-theme="system"]) {
    background: #181a1f;
    color: #f3f4f6;
  }
}
@media (prefers-color-scheme: light) {
  html:has(.refiners-root[data-theme="system"]),
  body:has(.refiners-root[data-theme="system"]) {
    background: #f4f5f7;
    color: #1d1d1f;
  }
}
.refiners-root {
  --bg: #f4f5f7;
  --surface: #ffffff;
  --surface-alt: rgba(118, 118, 128, 0.09);
  --text: #1d1d1f;
  --muted: #555961;
  --border: rgba(52, 58, 68, 0.58);
  --border-hairline: rgba(52, 58, 68, 0.14);
  --table-head-bg: #eef2f6;
  --table-head-border: #c5cdd6;
  --facet-border: rgba(0, 98, 204, 0.42);
  --facet-bg: rgba(0, 98, 204, 0.05);
  --header-bg: rgba(250, 251, 253, 0.86);
  --header-fg: #1d1d1f;
  --accent: #0062cc;
  --accent-bg: rgba(0, 98, 204, 0.10);
  --focus: #0062cc;
  --ext-marker: #6d47b8;
  --btn-border: rgba(29, 29, 31, 0.52);
  --btn-bg: rgba(255, 255, 255, 0.88);
  --btn-fg: #1d1d1f;
  --btn-hover-border: rgba(29, 29, 31, 0.66);
  --btn-active-border: rgba(29, 29, 31, 0.78);
  --btn-bg-active: rgba(0, 0, 0, 0.06);
  --btn-radius: 7px;
  --radius-card: 10px;
  --radius-menu: 8px;
  --radius-control: 6px;
  --btn-blur: blur(20px) saturate(180%);
  --shadow-card: 0 1px 2px rgba(0, 0, 0, 0.04);
  --shadow-menu: 0 10px 30px rgba(0, 0, 0, 0.14), 0 1px 4px rgba(0, 0, 0, 0.08);
  --shadow-sheet: 0 18px 48px rgba(0, 0, 0, 0.22), 0 2px 8px rgba(0, 0, 0, 0.10);
  --select-chevron: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='12' height='12' viewBox='0 0 12 12'%3E%3Cpath fill='none' stroke='%231d1d1f' stroke-width='1.5' stroke-linecap='round' stroke-linejoin='round' d='M3 4.5L6 7.5L9 4.5'/%3E%3C/svg%3E");
  --hdr-btn-bg: rgba(255, 255, 255, 0.65);
  --hdr-btn-border: rgba(29, 29, 31, 0.52);
  --hdr-btn-hover: rgba(0, 0, 0, 0.06);
  --cell-border: #d0d7de;
  --recon-border: #cccccc;
  --profile-cell-border: #e5e8ec;
  --cell-null-bg: #fff8dc;
  --cell-null-fg: #666666;
  --cell-error-bg: #fdecea;
  --cell-error-fg: #b00020;
  --recon-none-bg: #fff3cd;
  --recon-matched-bg: #e6f4e6;
  --recon-new-bg: #e6f0fa;
  --recon-error-bg: #f8d7da;
  --recon-error-fg: #b00020;
  --record-start-border: #333333;
  --row-focus-bg: #fff3e0;
  --cell-focus-bg: #ffe0b2;
  --cell-focus-outline: #c2410c;
  color-scheme: light;
  background: var(--bg);
  color: var(--text);
  font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", system-ui, sans-serif;
  -webkit-font-smoothing: antialiased;
  min-height: 100vh;
}
.refiners-root select {
  appearance: none;
  -webkit-appearance: none;
  background-image: var(--select-chevron);
  background-repeat: no-repeat;
  background-position: right 8px center;
  background-size: 12px 12px;
  padding-right: 26px !important;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background-color: var(--surface);
  color: var(--text);
  min-height: 26px;
}
.refiners-root input[type="text"],
.refiners-root input[type="search"],
.refiners-root input[type="number"],
.refiners-root input[type="url"],
.refiners-root textarea {
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
}
.refiners-root td,
.refiners-status {
  font-variant-numeric: tabular-nums;
}
.refiners-header {
  display: flex;
  gap: 8px;
  align-items: center;
  padding: 8px 14px;
  background: var(--header-bg);
  backdrop-filter: var(--btn-blur);
  -webkit-backdrop-filter: var(--btn-blur);
  position: relative;
  z-index: 50;
  color: var(--header-fg);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
@supports not (backdrop-filter: blur(1px)) {
  .refiners-header {
    background: #fafbfd;
  }
  .refiners-root[data-theme="dark"] .refiners-header {
    background: #1c1e24;
  }
}
.refiners-header button,
.refiners-header select {
  appearance: none;
  background-color: var(--hdr-btn-bg);
  color: var(--header-fg);
  border: 1px solid var(--hdr-btn-border);
  border-radius: var(--btn-radius);
  padding: 4px 10px;
  font-size: 0.85rem;
  cursor: pointer;
  min-height: 26px;
  transition: background-color 120ms ease, border-color 120ms ease;
}
.refiners-header select {
  background-image: var(--select-chevron);
  background-repeat: no-repeat;
  background-position: right 8px center;
  background-size: 12px 12px;
  padding-right: 26px !important;
}
.refiners-header button:hover:not(:disabled),
.refiners-header select:hover {
  background-color: var(--hdr-btn-hover);
}
.refiners-header button:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
.refiners-header select option {
  background: #ffffff;
  color: #1d1d1f;
}
.refiners-header details > summary {
  list-style: none;
  background: var(--hdr-btn-bg);
  color: var(--header-fg);
  border: 1px solid var(--hdr-btn-border);
  border-radius: var(--btn-radius);
  padding: 4px 10px;
  font-size: 0.85rem;
  cursor: pointer;
  user-select: none;
  min-height: 26px;
  box-sizing: border-box;
  display: inline-flex;
  align-items: center;
  transition: background-color 120ms ease, border-color 120ms ease;
}
.refiners-header details > summary::-webkit-details-marker {
  display: none;
}
.refiners-header details > summary:hover {
  background: var(--hdr-btn-hover);
}
.refiners-header .refiners-menu-panel {
  position: absolute;
  top: calc(100% + 5px);
  right: 0;
  z-index: 40;
  width: 310px;
  max-height: 75vh;
  overflow-y: auto;
  background: var(--surface);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: var(--radius-menu);
  padding: 10px;
  box-shadow: var(--shadow-menu);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.refiners-header .refiners-menu-panel button,
.refiners-header .refiners-menu-panel select {
  background-color: var(--surface-alt);
  color: var(--text);
  border: 1px solid var(--border);
}
.refiners-header .refiners-menu-panel button:hover:not(:disabled) {
  background-color: var(--accent-bg);
  border-color: var(--accent);
}
.refiners-header .refiners-menu-panel details > summary {
  background: var(--surface-alt);
  color: var(--text);
  border: 1px solid var(--border);
}
.refiners-status {
  display: flex;
  flex-wrap: wrap;
  gap: 10px;
  align-items: center;
  padding: 5px 14px;
  font-size: 0.8rem;
  background: var(--surface);
  border-bottom: 1px solid var(--border-hairline);
  color: var(--muted);
}
.refiners-tabs {
  display: flex;
  gap: 2px;
  align-items: center;
  flex-wrap: wrap;
  border-bottom: 1px solid var(--border);
  margin-bottom: 10px;
}
.refiners-tab {
  appearance: none;
  background: transparent;
  color: var(--muted);
  border: 1px solid transparent;
  border-bottom: 2px solid transparent;
  border-radius: 6px 6px 0 0;
  padding: 6px 10px;
  font-size: 0.83rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  margin-bottom: -1px;
  transition: color 120ms ease, background 120ms ease;
}
.refiners-sidebar .refiners-tabs {
  flex-wrap: nowrap;
  overflow-x: auto;
}
.refiners-sidebar .refiners-tab {
  padding: 6px 7px;
  font-size: 0.78rem;
}
.refiners-tab:hover {
  color: var(--text);
  background: var(--surface-alt);
}
.refiners-tab[data-active="true"] {
  color: var(--accent);
  background: var(--surface);
  border-color: var(--border);
  border-bottom-color: var(--accent);
  font-weight: 600;
}
.refiners-skip {
  position: absolute;
  left: -9999px;
  top: 0;
  z-index: 100;
  background: var(--accent);
  color: #ffffff;
  padding: 8px 14px;
  border-radius: 0 0 6px 0;
  font-weight: 600;
  text-decoration: none;
}
.refiners-skip:focus {
  left: 0;
}
.refiners-btn-primary {
  background: var(--accent) !important;
  color: #ffffff !important;
  border: 1px solid var(--accent) !important;
  border-radius: var(--btn-radius);
  font-weight: 600;
  cursor: pointer;
  transition: filter 120ms ease, border-color 120ms ease;
}
.refiners-btn-primary:hover:not(:disabled) {
  filter: brightness(0.92);
}
.refiners-persona-combo {
  position: relative;
  display: inline-block;
  min-width: 220px;
  max-width: min(420px, calc(100vw - 32px));
}
.refiners-persona-listbox {
  margin-top: 6px;
  list-style: none;
  padding: 4px;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: var(--radius-menu);
  box-shadow: var(--shadow-menu);
  max-height: 280px;
  overflow-y: auto;
  box-sizing: border-box;
  width: 100%;
}
.refiners-persona-option {
  display: flex;
  flex-direction: column;
  gap: 1px;
  width: 100%;
  box-sizing: border-box;
  text-align: left;
  padding: 6px 9px;
  border-radius: var(--radius-control);
  cursor: pointer;
  border: 1px solid transparent;
  background: transparent;
  color: var(--text);
  transition: background 100ms ease, border-color 100ms ease;
}
.refiners-persona-option:hover,
.refiners-persona-option[data-focused="true"] {
  background: var(--accent-bg);
  border-color: var(--accent);
}
.refiners-persona-option[aria-selected="true"] {
  background: var(--accent-bg);
  font-weight: 600;
}
.refiners-root ::placeholder {
  color: #59636e;
  opacity: 1;
}
.refiners-root[data-theme="dark"] ::placeholder {
  color: #a3b1c2;
  opacity: 1;
}
.refiners-root[data-theme="dark"] .refiners-skip {
  background: #1a5fb4;
  color: #ffffff;
}
.refiners-root[data-theme="dark"] .refiners-btn-primary {
  background: #1a5fb4 !important;
  border-color: #1a5fb4 !important;
  color: #ffffff !important;
}
.refiners-root[data-theme="dark"] [style*="color: #067d06"],
.refiners-root[data-theme="dark"] [style*="color:#067d06"] {
  color: #4ade80 !important;
}
.refiners-root[data-theme="dark"] [style*="color: #b00020"],
.refiners-root[data-theme="dark"] [style*="color:#b00020"] {
  color: #ff7b72 !important;
}
.refiners-root[data-theme="dark"] [style*="color: #8a5a00"] {
  color: #fbbf24 !important;
}
.refiners-root[data-theme="dark"] [style*="color: #7a5cc4"],
.refiners-root[data-theme="dark"] [style*="color:#7a5cc4"] {
  color: var(--ext-marker) !important;
}
.refiners-root[data-theme="dark"] [style*="color: #b06000"] {
  color: #f59e0b !important;
}
.refiners-root details > summary::-webkit-details-marker {
  display: none;
}
.refiners-facet-box {
  border: 1px solid var(--facet-border, var(--border)) !important;
  background: var(--facet-bg, var(--surface)) !important;
  border-radius: var(--radius-card, 10px) !important;
  box-shadow: var(--shadow-card);
}
.refiners-root[data-theme="dark"] .refiners-facet-box {
  border-color: var(--border) !important;
  background: var(--surface) !important;
}
@media (prefers-color-scheme: dark) {
  .refiners-root[data-theme="system"] .refiners-facet-box {
    border-color: var(--border) !important;
    background: var(--surface) !important;
  }
}
.refiners-cell-editable {
  cursor: text;
  display: inline-block;
  min-width: 24px;
  padding-right: 4px;
}
.refiners-cell-editable:hover {
  outline: 1px dashed var(--accent);
  outline-offset: 2px;
  border-radius: 2px;
}
.refiners-tab-sep {
  width: 1px;
  height: 18px;
  background: var(--border-hairline);
  margin: 0 4px;
  align-self: center;
}
.refiners-link-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-height: 24px;
  min-width: 24px;
  background: none !important;
  border: none !important;
  color: var(--accent) !important;
  padding: 2px 6px !important;
  font-size: 0.8rem !important;
  cursor: pointer;
  text-decoration: underline;
  border-radius: 5px !important;
  transition: background 120ms ease;
}
.refiners-link-btn:hover:not(:disabled):not([data-active="true"]) {
  background: var(--accent-bg) !important;
}
.refiners-link-btn[data-active="true"] {
  color: var(--text) !important;
  background: var(--accent-bg) !important;
  font-weight: 700;
  text-decoration: none;
  cursor: default;
  opacity: 1;
}
.refiners-link-btn:disabled:not([data-active="true"]) {
  color: var(--muted) !important;
  text-decoration: none;
  cursor: default;
  opacity: 0.6;
}
.refiners-chip {
  background: var(--surface-alt);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: 999px;
  padding: 2px 9px;
  font-size: 0.78rem;
  cursor: pointer;
  transition: background 120ms ease, border-color 120ms ease;
}
.refiners-chip:hover {
  background: var(--accent-bg);
  border-color: var(--accent);
}
.refiners-menu-group {
  font-size: 0.7rem;
  font-weight: 600;
  color: var(--muted);
  text-transform: uppercase;
  letter-spacing: 0.05em;
  padding: 5px 8px 2px;
  border-top: 1px solid var(--border-hairline);
  margin-top: 3px;
}
.refiners-menu-group:first-child {
  border-top: none;
  margin-top: 0;
}
@media (prefers-color-scheme: dark) {
  .refiners-root[data-theme="system"] ::placeholder {
    color: #a3b1c2;
    opacity: 1;
  }
  .refiners-root[data-theme="system"] .refiners-skip {
    background: #1a5fb4;
    color: #ffffff;
  }
  .refiners-root[data-theme="system"] .refiners-btn-primary {
    background: #1a5fb4 !important;
    border-color: #1a5fb4 !important;
    color: #ffffff !important;
  }
  .refiners-root[data-theme="system"] [style*="color: #067d06"],
  .refiners-root[data-theme="system"] [style*="color:#067d06"] {
    color: #4ade80 !important;
  }
  .refiners-root[data-theme="system"] [style*="color: #b00020"],
  .refiners-root[data-theme="system"] [style*="color:#b00020"] {
    color: #ff7b72 !important;
  }
  .refiners-root[data-theme="system"] [style*="color: #8a5a00"] {
    color: #fbbf24 !important;
  }
  .refiners-root[data-theme="system"] [style*="color: #7a5cc4"],
  .refiners-root[data-theme="system"] [style*="color:#7a5cc4"] {
    color: var(--ext-marker) !important;
  }
  .refiners-root[data-theme="system"] [style*="color: #b06000"] {
    color: #f59e0b !important;
  }
}
@media (prefers-reduced-motion: reduce) {
  .refiners-root *,
  .refiners-root *::before,
  .refiners-root *::after {
    animation-duration: 0.01ms !important;
    transition-duration: 0.01ms !important;
    scroll-behavior: auto !important;
  }
}
.refiners-panel-card {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: var(--radius-card);
  padding: 12px 14px;
  margin-bottom: 12px;
  box-shadow: var(--shadow-card);
}
.refiners-root[data-theme="dark"] {
  --bg: #181a1f;
  --surface: #23262d;
  --surface-alt: rgba(142, 148, 160, 0.16);
  --text: #f3f4f6;
  --muted: #adb5c2;
  --border: rgba(160, 168, 182, 0.72);
  --border-hairline: rgba(255, 255, 255, 0.10);
  --table-head-bg: #2b2f38;
  --table-head-border: rgba(160, 168, 182, 0.45);
  --facet-border: rgba(121, 192, 255, 0.42);
  --facet-bg: rgba(121, 192, 255, 0.08);
  --header-bg: rgba(28, 30, 36, 0.86);
  --header-fg: #f3f4f6;
  --accent: #79c0ff;
  --accent-bg: rgba(121, 192, 255, 0.14);
  --focus: #79c0ff;
  --ext-marker: #c4b5fd;
  --btn-border: rgba(243, 244, 246, 0.44);
  --btn-bg: rgba(255, 255, 255, 0.08);
  --btn-fg: #f3f4f6;
  --btn-hover-border: rgba(243, 244, 246, 0.62);
  --btn-active-border: rgba(243, 244, 246, 0.74);
  --btn-bg-active: rgba(255, 255, 255, 0.16);
  --btn-radius: 7px;
  --btn-blur: blur(20px) saturate(180%);
  --shadow-card: 0 1px 2px rgba(0, 0, 0, 0.24);
  --shadow-menu: 0 12px 34px rgba(0, 0, 0, 0.45), 0 1px 4px rgba(0, 0, 0, 0.30);
  --shadow-sheet: 0 22px 56px rgba(0, 0, 0, 0.56), 0 2px 10px rgba(0, 0, 0, 0.36);
  --select-chevron: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='12' height='12' viewBox='0 0 12 12'%3E%3Cpath fill='none' stroke='%23f3f4f6' stroke-width='1.5' stroke-linecap='round' stroke-linejoin='round' d='M3 4.5L6 7.5L9 4.5'/%3E%3C/svg%3E");
  --hdr-btn-bg: rgba(255, 255, 255, 0.09);
  --hdr-btn-border: rgba(243, 244, 246, 0.44);
  --hdr-btn-hover: rgba(255, 255, 255, 0.15);
  --cell-border: #343b46;
  --recon-border: #343b46;
  --profile-cell-border: #343b46;
  --cell-null-bg: #2b2615;
  --cell-null-fg: #d7c47a;
  --cell-error-bg: #3a1c20;
  --cell-error-fg: #ff8a92;
  --recon-none-bg: #3a3316;
  --recon-matched-bg: #193221;
  --recon-new-bg: #18293d;
  --recon-error-bg: #3a1c20;
  --recon-error-fg: #ff8a92;
  --record-start-border: #8b949e;
  --row-focus-bg: #382914;
  --cell-focus-bg: #4d3a1a;
  --cell-focus-outline: #ffa657;
  color-scheme: dark;
}
@media (prefers-color-scheme: dark) {
  .refiners-root[data-theme="system"] {
    --bg: #181a1f;
    --surface: #23262d;
    --surface-alt: rgba(142, 148, 160, 0.16);
    --text: #f3f4f6;
    --muted: #adb5c2;
    --border: rgba(160, 168, 182, 0.72);
    --border-hairline: rgba(255, 255, 255, 0.10);
    --table-head-bg: #2b2f38;
    --table-head-border: rgba(160, 168, 182, 0.45);
    --facet-border: rgba(121, 192, 255, 0.42);
    --facet-bg: rgba(121, 192, 255, 0.08);
    --header-bg: rgba(28, 30, 36, 0.86);
    --header-fg: #f3f4f6;
    --accent: #79c0ff;
    --accent-bg: rgba(121, 192, 255, 0.14);
    --focus: #79c0ff;
    --ext-marker: #c4b5fd;
    --btn-border: rgba(243, 244, 246, 0.44);
    --btn-bg: rgba(255, 255, 255, 0.08);
    --btn-fg: #f3f4f6;
    --btn-hover-border: rgba(243, 244, 246, 0.62);
    --btn-active-border: rgba(243, 244, 246, 0.74);
    --btn-bg-active: rgba(255, 255, 255, 0.16);
    --btn-radius: 7px;
    --btn-blur: blur(20px) saturate(180%);
    --shadow-card: 0 1px 2px rgba(0, 0, 0, 0.24);
    --shadow-menu: 0 12px 34px rgba(0, 0, 0, 0.45), 0 1px 4px rgba(0, 0, 0, 0.30);
    --shadow-sheet: 0 22px 56px rgba(0, 0, 0, 0.56), 0 2px 10px rgba(0, 0, 0, 0.36);
    --select-chevron: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='12' height='12' viewBox='0 0 12 12'%3E%3Cpath fill='none' stroke='%23f3f4f6' stroke-width='1.5' stroke-linecap='round' stroke-linejoin='round' d='M3 4.5L6 7.5L9 4.5'/%3E%3C/svg%3E");
    --hdr-btn-bg: rgba(255, 255, 255, 0.09);
    --hdr-btn-border: rgba(243, 244, 246, 0.44);
    --hdr-btn-hover: rgba(255, 255, 255, 0.15);
    --cell-border: #343b46;
    --recon-border: #343b46;
    --profile-cell-border: #343b46;
    --cell-null-bg: #2b2615;
    --cell-null-fg: #d7c47a;
    --cell-error-bg: #3a1c20;
    --cell-error-fg: #ff8a92;
    --recon-none-bg: #3a3316;
    --recon-matched-bg: #193221;
    --recon-new-bg: #18293d;
    --recon-error-bg: #3a1c20;
    --recon-error-fg: #ff8a92;
    --record-start-border: #8b949e;
    --row-focus-bg: #382914;
    --cell-focus-bg: #4d3a1a;
    --cell-focus-outline: #ffa657;
    color-scheme: dark;
  }
}
.refiners-root[data-theme="dark"],
.refiners-root[data-theme="dark"] body {
  background: var(--bg);
  color: var(--text);
}
.refiners-root[data-theme="dark"] .refiners-header select option {
  background: var(--surface);
  color: var(--text);
}
.refiners-root[data-theme="dark"] input,
.refiners-root[data-theme="dark"] select,
.refiners-root[data-theme="dark"] textarea {
  background-color: var(--surface-alt);
  color: var(--text);
  border: 1px solid var(--border);
}
.refiners-root[data-theme="dark"] .refiners-panel-card,
.refiners-root[data-theme="dark"] .refiners-content > div,
.refiners-root[data-theme="dark"] .refiners-sidebar > div {
  background: var(--surface);
  border-color: var(--border);
}
.refiners-root[data-theme="dark"] th {
  background: var(--table-head-bg) !important;
  color: var(--text) !important;
  border-color: var(--table-head-border) !important;
}
.refiners-root[data-theme="dark"] td {
  background: var(--surface);
  color: var(--text);
  border-color: var(--cell-border);
}
/* Focused rows keep their tint on every cell in every theme; inline
   cell tints (null/error/recon/focus cell) still win over this rule
   because inline styles beat stylesheet rules. */
.refiners-root tr.refiners-row-focus > td {
  background: var(--row-focus-bg);
}
/* Data-grid cell classes avoid rewriting inline style strings across every <td>
   when toggling Rows/Records mode or reordering sorted rows. Specificity (0,3,1+)
   intentionally beats theme-scoped td resets (0,2,1) while matching the exact
   colors, borders, and focus precedence of the previous inline styles. */
.refiners-root .refiners-grid td {
  border: 1px solid var(--cell-border, #d0d7de);
  padding: 5px 10px;
  text-align: left;
}
.refiners-root .refiners-grid td.refiners-cell-rownum {
  color: var(--muted);
  text-align: right;
  font-variant-numeric: tabular-nums;
  user-select: none;
  white-space: nowrap;
}
.refiners-root .refiners-grid td.refiners-cell-null {
  background: var(--cell-null-bg, #fff8dc);
  color: var(--cell-null-fg, #666);
  font-style: italic;
}
.refiners-root .refiners-grid td.refiners-cell-error {
  background: var(--cell-error-bg, #fdecea);
  color: var(--cell-error-fg, #b00020);
}
.refiners-root .refiners-grid td.refiners-recon-none {
  border: 1px solid var(--recon-border, #ccc);
  padding: 2px 8px;
  background: var(--recon-none-bg, #fff3cd);
}
.refiners-root .refiners-grid td.refiners-recon-matched {
  border: 1px solid var(--recon-border, #ccc);
  padding: 2px 8px;
  background: var(--recon-matched-bg, #e6f4e6);
}
.refiners-root .refiners-grid td.refiners-recon-new {
  border: 1px solid var(--recon-border, #ccc);
  padding: 2px 8px;
  background: var(--recon-new-bg, #e6f0fa);
}
.refiners-root .refiners-grid td.refiners-recon-error {
  border: 1px solid var(--recon-border, #ccc);
  padding: 2px 8px;
  background: var(--recon-error-bg, #f8d7da);
  color: var(--recon-error-fg, #b00020);
}
.refiners-root .refiners-grid td.refiners-cell-focus {
  background: var(--cell-focus-bg, #ffe0b2);
  outline: 2px solid var(--cell-focus-outline, #e65100);
}
.refiners-root .refiners-grid tr.refiners-rec-start > td {
  border-top: 2px solid var(--record-start-border, #333);
}
/* Hybrid button skin: OpenRefine's compact rectangular type (common.css
   padding/proportions) with macOS materials — 7px radius, translucent fill
   with backdrop blur, hairline border, system font stack and palette.
   Theme vars flip colors for dark and system-dark; tabs and header buttons
   keep their own styling. Inline APP_BUTTON_STYLE carries the same rules. */
.refiners-root .refiners-main button:not(.refiners-tab) {
  appearance: none;
  font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", system-ui, sans-serif;
  font-size: 0.9rem;
  line-height: 1.4;
  padding: 2px 8px;
  border: 1px solid var(--btn-border);
  border-radius: var(--btn-radius);
  background: var(--btn-bg);
  backdrop-filter: var(--btn-blur);
  color: var(--btn-fg);
  cursor: pointer;
  white-space: nowrap;
  transition: border-color 120ms ease, background 120ms ease;
}
.refiners-root .refiners-main button:not(.refiners-tab):disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
.refiners-root .refiners-main input[type="file"]::file-selector-button {
  appearance: none;
  font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", system-ui, sans-serif;
  font-size: 0.9rem;
  padding: 2px 8px;
  border: 1px solid var(--btn-border);
  border-radius: var(--btn-radius);
  background: var(--btn-bg);
  backdrop-filter: var(--btn-blur);
  color: var(--btn-fg);
  cursor: pointer;
  margin-right: 8px;
}
.refiners-root .refiners-main button:not(.refiners-tab):hover:not(:disabled) {
  border-color: var(--btn-hover-border);
}
.refiners-root .refiners-main button:not(.refiners-tab):active:not(:disabled) {
  border-color: var(--btn-active-border);
  background: var(--btn-bg-active);
}
/* Inline-styled buttons (APP_BUTTON_STYLE) win over plain rules, so hover and
   active need !important variants scoped to their inline marker. */
.refiners-root button[style*="--btn-border"]:hover:not(:disabled) {
  border-color: var(--btn-hover-border) !important;
}
.refiners-root button[style*="--btn-border"]:active:not(:disabled) {
  border-color: var(--btn-active-border) !important;
  background: var(--btn-bg-active) !important;
}
.refiners-footer {
  border-top: 1px solid var(--border);
  margin-top: 16px;
  padding: 10px 4px 24px;
}
.refiners-footer p {
  margin: 6px 0;
}
.refiners-root[data-theme="dark"] details > div {
  background: var(--surface) !important;
  color: var(--text) !important;
  border-color: var(--border) !important;
}
.refiners-banner {
  background: #e8f4fd;
  border: 1px solid #90caf9;
  color: #1c232b;
}
.refiners-root[data-theme="dark"] .refiners-banner {
  background: #1a334a;
  border: 1px solid #4a7ebb;
  color: #e6edf3;
}
.refiners-root[data-theme="dark"] [style*="color: #666"],
.refiners-root[data-theme="dark"] [style*="color:#666"],
.refiners-root[data-theme="dark"] [style*="color: #555"],
.refiners-root[data-theme="dark"] [style*="color:#555"],
.refiners-root[data-theme="dark"] [style*="color: #444"],
.refiners-root[data-theme="dark"] [style*="color:#444"] {
  color: var(--muted) !important;
}
.refiners-root[data-theme="dark"] [style*="background: #f8f8f8"],
.refiners-root[data-theme="dark"] [style*="background:#f8f8f8"] {
  background: var(--surface) !important;
  color: var(--text) !important;
  border-color: var(--border) !important;
}
@media (prefers-color-scheme: dark) {
  .refiners-root[data-theme="system"] .refiners-header select option {
    background: var(--surface);
    color: var(--text);
  }
  .refiners-root[data-theme="system"] .refiners-banner {
    background: #1a334a;
    border: 1px solid #4a7ebb;
    color: #e6edf3;
  }
  .refiners-root[data-theme="system"] [style*="color: #666"],
  .refiners-root[data-theme="system"] [style*="color:#666"],
  .refiners-root[data-theme="system"] [style*="color: #555"],
  .refiners-root[data-theme="system"] [style*="color:#555"],
  .refiners-root[data-theme="system"] [style*="color: #444"],
  .refiners-root[data-theme="system"] [style*="color:#444"] {
    color: var(--muted) !important;
  }
  .refiners-root[data-theme="system"] [style*="background: #f8f8f8"],
  .refiners-root[data-theme="system"] [style*="background:#f8f8f8"] {
    background: var(--surface) !important;
    color: var(--text) !important;
    border-color: var(--border) !important;
  }
}
.refiners-root[data-theme="dark"] :focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 1px;
}
@media (prefers-color-scheme: dark) {
  .refiners-root[data-theme="system"] input,
  .refiners-root[data-theme="system"] select,
  .refiners-root[data-theme="system"] textarea {
    background-color: var(--surface-alt);
    color: var(--text);
    border: 1px solid var(--border);
  }
  .refiners-root[data-theme="system"] .refiners-panel-card,
  .refiners-root[data-theme="system"] .refiners-content > div,
  .refiners-root[data-theme="system"] .refiners-sidebar > div {
    background: var(--surface);
    border-color: var(--border);
  }
  .refiners-root[data-theme="system"] th {
    background: var(--table-head-bg) !important;
    color: var(--text) !important;
    border-color: var(--table-head-border) !important;
  }
  .refiners-root[data-theme="system"] td {
    background: var(--surface);
    color: var(--text);
    border-color: var(--cell-border);
  }
  .refiners-root[data-theme="system"] details > div {
    background: var(--surface) !important;
    color: var(--text) !important;
    border-color: var(--border) !important;
  }
  .refiners-root[data-theme="system"] :focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
}
"#;

/// Applies a one-click common transform to every cell of column `col`,
/// recording the whole application as one `Operation::MassEdit` in
/// `history` exactly like [`apply_transform`]. Returns the number of
/// cells actually changed.
pub fn apply_common_transform(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    transform: CommonTransform,
) -> Result<usize, String> {
    let len = grid.len();
    apply_common_xform_iter(grid, history, col, transform, 0..len, len)
}

/// Applies a common transform only to the supplied original row indices,
/// preserving their order in the recorded mass edit. This is the path used
/// for the active filtered/sorted view so hidden rows are never edited.
pub fn apply_common_transform_to_rows(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    transform: CommonTransform,
    rows: &[usize],
) -> Result<usize, String> {
    apply_common_xform_iter(grid, history, col, transform, rows.iter().copied(), rows.len())
}

fn apply_common_xform_iter<I: Iterator<Item = usize>>(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    transform: CommonTransform,
    rows: I,
    row_cnt: usize,
) -> Result<usize, String> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(format!(
            "column index {col} out of bounds for {width} columns"
        ));
    }
    let grid_rows = grid.rows();
    let len = grid_rows.len();
    let mut edits = Vec::new();
    for (i, row) in rows.enumerate() {
        if row >= len {
            return Err(format!("row {row} has no cell in column {col}"));
        }
        let val = grid_rows[row].cells()[col].value();
        let new_val = transform.apply_to_cell(val);
        if *val != new_val {
            if edits.is_empty() {
                edits.reserve(row_cnt - i);
            }
            edits.push((row, new_val));
        }
    }
    if edits.is_empty() {
        return Ok(0);
    }
    if edits.capacity() > 16 && edits.capacity() > edits.len().saturating_mul(2) {
        edits.shrink_to_fit();
    }
    history
        .exec_mass_edit(grid, col, edits)
        .map_err(|e| e.to_string())
}

/// Undoes the most recent operation; returns a human-readable status.
pub fn undo(grid: &mut Grid, history: &mut History) -> String {
    if history.undo(grid) {
        "undid last operation".to_string()
    } else {
        "nothing to undo".to_string()
    }
}

/// Redoes the most recently undone operation; returns a status message.
pub fn redo(grid: &mut Grid, history: &mut History) -> String {
    if history.redo(grid) {
        "redid operation".to_string()
    } else {
        "nothing to redo".to_string()
    }
}

/// Reverts or redoes `history` until `history.past().len() == target_past_len`
/// (clamped to the total undo + redo length). Returns `(changed, status_msg)`.
pub fn revert_history_to(
    grid: &mut Grid,
    history: &mut History,
    target_past_len: usize,
) -> (bool, String) {
    let total = history.past().len() + history.future().len();
    let clamped = target_past_len.min(total);
    let current = history.past().len();
    if clamped == current {
        return (false, format!("already at step {current}"));
    }
    let mut steps = 0usize;
    if clamped < current {
        let needed = current - clamped;
        while steps < needed && history.undo(grid) {
            steps += 1;
        }
        let now = history.past().len();
        (steps > 0, format!("reverted {steps} step(s) to step {now}"))
    } else {
        let needed = clamped - current;
        while steps < needed && history.redo(grid) {
            steps += 1;
        }
        let now = history.past().len();
        (steps > 0, format!("redid {steps} step(s) to step {now}"))
    }
}

/// Clamps a column selector index into the grid's current column count.
///
/// Undo/redo of column-count-changing operations (add column, remove
/// column, data extension) can shrink the grid while a panel's column
/// selector still holds the old index; every downstream consumer is
/// bounds-checked (so the failure mode is a confusing
/// out-of-bounds error, not a panic), but clamping after undo/redo
/// keeps the selectors valid and the panels usable. Returns 0 for an
/// empty grid.
pub fn clamp_column_index(index: usize, column_count: usize) -> usize {
    if column_count == 0 {
        0
    } else {
        index.min(column_count - 1)
    }
}

// ---------------------------------------------------------------------------
// Column operations (undoable via Operation::{AddColumn, RemoveColumn,
// MoveColumn}; the constructors validate before anything is executed).
// ---------------------------------------------------------------------------

/// Adds a column based on `source_col` via the GREL expression `expr`
/// (OpenRefine's "Add column based on this column"), recorded as one
/// undoable `Operation::AddColumn`. The new column is inserted
/// immediately after the source column; the on-error policy is shared
/// with the transform bar. Returns the new column's index.
///
/// A blank name, a duplicate name, a bad source column or a failing
/// expression (under the chosen on-error policy) is rejected before
/// anything is executed.
pub fn add_column_based_on(
    grid: &mut Grid,
    history: &mut History,
    source_col: usize,
    name: &str,
    expr: &str,
    on_error: OnError,
) -> Result<usize, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("new column name must not be empty".to_string());
    }
    let options = TransformOptions { on_error };
    let source_col_name = grid
        .column_model()
        .name(source_col)
        .map_err(|e| e.to_string())?
        .to_string();
    let op =
        Operation::add_column(grid, source_col, name, expr, &options).map_err(|e| e.to_string())?;
    let index = source_col + 1;
    let recipe = OperationRecipe::AddColumn {
        source_col_name,
        name: name.to_string(),
        expr: expr.to_string(),
        on_error,
    };
    history
        .execute_with_recipe(op, grid, recipe)
        .map_err(|e| e.to_string())?;
    Ok(index)
}

/// Removes column `index`, recorded as one undoable
/// `Operation::RemoveColumn` (revert re-inserts it with its prior
/// values). Removing the last remaining column is rejected.
pub fn remove_column_at(
    grid: &mut Grid,
    history: &mut History,
    index: usize,
) -> Result<(), String> {
    let op = Operation::remove_column(grid, index).map_err(|e| e.to_string())?;
    history.execute(op, grid).map_err(|e| e.to_string())
}

/// Removes multiple columns as one undoable `Operation::RemoveColumns`.
/// Rejects an empty selection or removing every remaining column.
pub fn remove_columns_at(
    grid: &mut Grid,
    history: &mut History,
    indices: &[usize],
) -> Result<usize, String> {
    let op = Operation::remove_columns(grid, indices).map_err(|e| e.to_string())?;
    let mut unique = indices.to_vec();
    unique.sort_unstable();
    unique.dedup();
    let count = unique.len();
    history.execute(op, grid).map_err(|e| e.to_string())?;
    Ok(count)
}

/// Moves column `index` one position in direction `delta` (-1 = left,
/// +1 = right), recorded as one undoable `Operation::MoveColumn`.
/// Returns the column's new index. Moving past either edge is an
/// error (the UI disables the buttons there); a zero delta is a no-op
/// that records nothing.
pub fn move_column_by(
    grid: &mut Grid,
    history: &mut History,
    index: usize,
    delta: isize,
) -> Result<usize, String> {
    if delta == 0 {
        return Ok(index);
    }
    let width = grid.column_model().len();
    let to = index as isize + delta;
    if to < 0 || to >= width as isize {
        return Err(format!(
            "cannot move column {index} by {delta}: only {width} columns"
        ));
    }
    let to = to as usize;
    let op = Operation::move_column(grid, index, to).map_err(|e| e.to_string())?;
    history.execute(op, grid).map_err(|e| e.to_string())?;
    Ok(to)
}

pub fn parse_bulk_column_names(text: &str, expected: usize) -> Result<Vec<String>, String> {
    let names: Vec<String> = text
        .lines()
        .map(|line| line.trim().to_string())
        .collect();
    if names.len() != expected {
        return Err(format!(
            "enter exactly {expected} column names, one per line (got {})",
            names.len()
        ));
    }
    if names.iter().any(|name| name.is_empty()) {
        return Err("column names must not be empty".to_string());
    }
    let unique: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    if unique.len() != names.len() {
        return Err("column names must be unique".to_string());
    }
    Ok(names)
}

pub fn rename_columns(
    grid: &mut Grid,
    history: &mut History,
    names: &[String],
) -> Result<usize, String> {
    let width = grid.column_model().len();
    if names.len() != width {
        return Err(format!("expected {width} column names, got {}", names.len()));
    }
    if names.iter().any(|name| name.trim().is_empty()) {
        return Err("column names must not be empty".to_string());
    }
    let unique: BTreeSet<&str> = names.iter().map(|name| name.trim()).collect();
    if unique.len() != names.len() {
        return Err("column names must be unique".to_string());
    }
    let renames: Vec<(usize, String)> = names
        .iter()
        .enumerate()
        .filter(|(index, name)| grid.column_model().names()[*index] != name.trim())
        .map(|(index, name)| (index, name.trim().to_string()))
        .collect();
    let changed = renames.len();
    if changed == 0 {
        return Ok(0);
    }
    let operation = Operation::mass_rename_columns(grid, &renames).map_err(|e| e.to_string())?;
    history.execute(operation, grid).map_err(|e| e.to_string())?;
    Ok(changed)
}

pub fn clean_column_names(
    grid: &mut Grid,
    history: &mut History,
) -> Result<usize, String> {
    refiners_core::transforms::clean_column_names_with_history(grid, history)
        .map_err(|e| e.to_string())
}

pub fn append_grid_rows(
    grid: &mut Grid,
    history: &mut History,
    incoming: &Grid,
) -> Result<usize, String> {
    if incoming.is_empty() {
        return Ok(0);
    }
    let target_names = grid.column_model().names();
    let incoming_names = incoming.column_model().names();
    for name in incoming_names {
        if !target_names.contains(name) {
            return Err(format!("incoming column {name:?} does not exist in the project"));
        }
    }
    let rows = grid
        .len()
        .checked_add(incoming.len())
        .ok_or_else(|| "project row count overflow".to_string())?;
    if rows > refiners_core::importer::MAX_IMPORT_ROWS {
        return Err(format!(
            "append would produce {rows} rows, exceeding the {} row budget",
            refiners_core::importer::MAX_IMPORT_ROWS
        ));
    }
    let cells = rows
        .checked_mul(target_names.len())
        .ok_or_else(|| "project cell count overflow".to_string())?;
    if cells as u64 > refiners_core::importer::MAX_TOTAL_CELLS {
        return Err(format!(
            "append would produce {cells} cells, exceeding the {} cell budget",
            refiners_core::importer::MAX_TOTAL_CELLS
        ));
    }
    let indices: Vec<Option<usize>> = target_names
        .iter()
        .map(|name| incoming_names.iter().position(|candidate| candidate == name))
        .collect();
    let mut rows_to_append = Vec::with_capacity(incoming.len());
    for source in incoming.rows() {
        let mut cells: Vec<Cell> = (0..target_names.len())
            .map(|_| Cell::new(CellValue::Null))
            .collect();
        for (target, source_index) in indices.iter().enumerate() {
            if let Some(source_index) = source_index {
                cells[target] = source
                    .get(*source_index)
                    .expect("incoming row width invariant")
                    .clone();
            }
        }
        let mut row = Row::new(cells);
        row.set_flagged(source.flagged());
        row.set_starred(source.starred());
        rows_to_append.push(row);
    }
    let appended = rows_to_append.len();
    let operation = Operation::append_rows(grid, rows_to_append).map_err(|e| e.to_string())?;
    history.execute(operation, grid).map_err(|e| e.to_string())?;
    Ok(appended)
}

// ---------------------------------------------------------------------------
// Clustering panel support (cluster_column / cluster_column_knn plus
// undoable merges via Operation::merge_cluster).
// ---------------------------------------------------------------------------

/// Fixed kNN parameters for the clustering panel v1 (OpenRefine exposes
/// these as sliders; v1 keeps them fixed): within a block, pairs whose
/// normalized distance is <= this are linked into a cluster.
pub const KNN_MAX_DISTANCE: f64 = 0.25;
/// Fixed kNN blocking size: values are blocked by their first N
/// preprocessed characters (0 would disable blocking).
pub const KNN_BLOCK_SIZE: usize = 6;

/// The clustering methods offered in the clustering panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClusterMethod {
    /// Key-collision clustering with the given keyer.
    Keyer(Keyer),
    /// Nearest-neighbor clustering with the given distance. The
    /// threshold / block size default to [`KNN_MAX_DISTANCE`] /
    /// [`KNN_BLOCK_SIZE`] and can be overridden through
    /// [`run_clustering_from_inputs`].
    Knn(Distance),
}

impl ClusterMethod {
    /// All methods, in UI order. The n-gram keyer is fixed at n=2
    /// (OpenRefine's default).
    pub const ALL: [ClusterMethod; 10] = [
        ClusterMethod::Keyer(Keyer::Fingerprint),
        ClusterMethod::Keyer(Keyer::NGramFingerprint(2)),
        ClusterMethod::Keyer(Keyer::Cologne),
        ClusterMethod::Keyer(Keyer::DaitchMokotoff),
        ClusterMethod::Keyer(Keyer::BeiderMorse),
        ClusterMethod::Keyer(Keyer::Metaphone3),
        ClusterMethod::Knn(Distance::Levenshtein),
        ClusterMethod::Knn(Distance::JaroWinkler),
        ClusterMethod::Knn(Distance::SorensenDice),
        ClusterMethod::Knn(Distance::Ppm),
    ];

    /// Human-readable label (also used as the selector option value).
    pub fn label(self) -> &'static str {
        match self {
            ClusterMethod::Keyer(Keyer::Fingerprint) => "fingerprint",
            ClusterMethod::Keyer(Keyer::NGramFingerprint(_)) => "n-gram fingerprint (n=2)",
            ClusterMethod::Keyer(Keyer::Cologne) => "cologne phonetic",
            ClusterMethod::Keyer(Keyer::DaitchMokotoff) => "daitch-mokotoff phonetic",
            ClusterMethod::Keyer(Keyer::BeiderMorse) => "beider-morse phonetic",
            ClusterMethod::Keyer(Keyer::Metaphone3) => "metaphone3 phonetic",
            ClusterMethod::Knn(Distance::Levenshtein) => "kNN - Levenshtein",
            ClusterMethod::Knn(Distance::JaroWinkler) => "kNN - Jaro-Winkler",
            ClusterMethod::Knn(Distance::SorensenDice) => "kNN - Sorensen-Dice",
            ClusterMethod::Knn(Distance::Ppm) => "kNN - PPM",
        }
    }

    /// Parses a selector option value back into a method.
    pub fn from_label(label: &str) -> Option<ClusterMethod> {
        ClusterMethod::ALL
            .iter()
            .copied()
            .find(|m| m.label() == label)
    }
}

/// Runs the chosen clustering method on column `col` and returns the
/// clusters to display: multi-member clusters only (OpenRefine's UI
/// hides singletons). Key-collision clustering (`cluster_column`)
/// returns all clusters including singletons, so they are filtered
/// here; kNN already returns multi-member clusters only. Blank cells
/// are skipped by the underlying functions.
pub fn run_clustering(
    grid: &Grid,
    col: usize,
    method: ClusterMethod,
) -> Result<Vec<Cluster>, String> {
    match method {
        ClusterMethod::Keyer(keyer) => {
            let clusters = cluster_column(grid, col, &keyer).map_err(|e| e.to_string())?;
            Ok(clusters
                .into_iter()
                .filter(|c| c.members.len() > 1)
                .collect())
        }
        ClusterMethod::Knn(distance) => {
            cluster_column_knn(grid, col, &distance, KNN_MAX_DISTANCE, KNN_BLOCK_SIZE)
                .map_err(|e| e.to_string())
        }
    }
}

/// Parses the custom fingerprint separator text field (#3392): empty or
/// whitespace-only means "use the default fingerprint" (`None`);
/// exactly one character is the separator; anything longer is an error
/// naming the expected shape.
pub fn parse_separator(text: &str) -> Result<Option<char>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut chars = trimmed.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Ok(Some(c)),
        _ => Err("separator must be a single character (e.g. ,)".to_string()),
    }
}

/// Like the keyer arm of [`run_clustering`] with the fingerprint keyer,
/// but tokens are split on `separator` instead of whitespace (#3392) —
/// e.g. separator ',' clusters "Smith, John" with "John, Smith". Returns
/// multi-member clusters only, like [`run_clustering`].
pub fn run_clustering_with_separator(
    grid: &Grid,
    col: usize,
    separator: char,
) -> Result<Vec<Cluster>, String> {
    let clusters =
        refiners_core::cluster::cluster_column_with_separator(grid, col, separator)
            .map_err(|e| e.to_string())?;
    Ok(clusters
        .into_iter()
        .filter(|c| c.members.len() > 1)
        .collect())
}

/// Parses the kNN threshold text field: empty means the default
/// [`KNN_MAX_DISTANCE`]; otherwise a finite number >= 0. Distances
/// lie in [0, 1], so values above 1 link everything — allowed, and
/// noted in the UI hint.
pub fn parse_knn_threshold(text: &str) -> Result<f64, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(KNN_MAX_DISTANCE);
    }
    let value: f64 = trimmed
        .parse()
        .map_err(|_| format!("'{trimmed}' is not a number"))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!(
            "threshold must be a finite number >= 0 (got '{trimmed}')"
        ));
    }
    Ok(value)
}

/// Parses the kNN block-size text field: empty means the default
/// [`KNN_BLOCK_SIZE`]; otherwise a positive whole number.
pub fn parse_knn_block_size(text: &str) -> Result<usize, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(KNN_BLOCK_SIZE);
    }
    let value: usize = trimmed
        .parse()
        .map_err(|_| format!("'{trimmed}' is not a whole number"))?;
    if value == 0 {
        return Err("block size must be at least 1".to_string());
    }
    Ok(value)
}

/// Maximum number of cluster rows mounted in the sidebar before clicking "Show more".
pub const CLUSTER_DISPLAY_LIMIT: usize = 50;

/// Runs clustering from the panel's raw option inputs — the method,
/// the fingerprint separator text, and the kNN threshold/block-size
/// texts (empty means the fixed defaults). Parses and validates
/// everything, so the Compute button and the post-merge refresh share
/// one code path and can never disagree about the options.
pub fn run_clustering_from_inputs(
    grid: &Grid,
    col: usize,
    method: ClusterMethod,
    separator_text: &str,
    knn_threshold_text: &str,
    knn_block_size_text: &str,
) -> Result<Vec<Cluster>, String> {
    match method {
        ClusterMethod::Keyer(Keyer::Fingerprint) => match parse_separator(separator_text)? {
            Some(separator) => run_clustering_with_separator(grid, col, separator),
            None => run_clustering(grid, col, method),
        },
        ClusterMethod::Keyer(_) => run_clustering(grid, col, method),
        ClusterMethod::Knn(distance) => {
            let max_distance = parse_knn_threshold(knn_threshold_text)?;
            let block_size = parse_knn_block_size(knn_block_size_text)?;
            cluster_column_knn(grid, col, &distance, max_distance, block_size)
                .map_err(|e| e.to_string())
        }
    }
}

/// Merges `cluster` in column `col` to its representative value,
/// recorded as one undoable `Operation::MassEdit` (built by
/// `Operation::merge_cluster`; blank cells and cells already holding
/// the representative are skipped). Returns the number of cells
/// changed; 0 means nothing needed editing and no history entry was
/// recorded. The caller re-runs [`run_clustering`] afterwards, since
/// merging changes the values (and thus the clusters).
pub fn merge_cluster_at(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    cluster: &Cluster,
) -> Result<usize, String> {
    let representative = cluster.representative.clone();
    merge_cluster_to_canonical(grid, history, col, cluster, &representative)
}

/// The distinct variant values of a cluster with their occurrence
/// counts, ordered for the merge UI: most frequent first, ties broken
/// by earliest row (members are in row order) — the same ordering
/// core's representative choice uses, so the first entry is always
/// the cluster's default canonical value ([`Cluster::representative`]).
pub fn cluster_variants(cluster: &Cluster) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for (row, value) in &cluster.members {
        let entry = counts.entry(value.as_str()).or_insert((0, *row));
        entry.0 += 1;
    }
    let mut variants: Vec<(&str, usize, usize)> = counts
        .into_iter()
        .map(|(value, (count, first_row))| (value, count, first_row))
        .collect();
    variants.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
    variants
        .into_iter()
        .map(|(value, count, _)| (value.to_string(), count))
        .collect()
}

/// Merges `cluster` in column `col` to a chosen `canonical` value,
/// recorded as one undoable `Operation::MassEdit` (via
/// [`merge_cluster_at`]). `canonical` must be one of the cluster's
/// variant values — the merge UI's radios offer exactly these; the
/// default is the cluster's representative (most frequent variant,
/// ties broken by earliest row, core's choice). Returns the number of
/// cells changed; 0 means every cell already holds the canonical
/// value and no history entry was recorded.
pub fn merge_cluster_to_canonical(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    cluster: &Cluster,
    canonical: &str,
) -> Result<usize, String> {
    let is_variant = cluster.members.iter().any(|(_, v)| v == canonical);
    if !is_variant {
        return Err(format!(
            "canonical value '{canonical}' is not one of this cluster's variants"
        ));
    }
    // Cluster's fields are pub: overriding the representative is the
    // supported way to merge to a user-chosen canonical value —
    // merge_cluster_edits/Operation::merge_cluster read it.
    let mut chosen = cluster.clone();
    chosen.representative = canonical.to_string();
    let op = Operation::merge_cluster(grid, col, &chosen).map_err(|e| e.to_string())?;
    let changed = match &op {
        Operation::MassEdit { changes, .. } => changes.len(),
        _ => 0,
    };
    if changed == 0 {
        return Ok(0);
    }
    history.execute(op, grid).map_err(|e| e.to_string())?;
    Ok(changed)
}

/// Merges multiple selected clusters into their chosen canonical values
/// as a single undoable batch operation. Returns the total number of
/// cells changed.
pub fn merge_selected_clusters(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    selections: &[(Cluster, String)],
) -> Result<usize, String> {
    if selections.is_empty() {
        return Ok(0);
    }
    let mut ops = Vec::with_capacity(selections.len());
    let mut total_changed = 0usize;
    let mut scratch = grid.clone();
    for (cluster, canonical) in selections {
        let is_variant = cluster.members.iter().any(|(_, v)| v == canonical);
        if !is_variant {
            return Err(format!(
                "canonical value '{canonical}' is not one of this cluster's variants"
            ));
        }
        let mut chosen = cluster.clone();
        chosen.representative = canonical.clone();
        let op = Operation::merge_cluster(&scratch, col, &chosen).map_err(|e| e.to_string())?;
        let changed = match &op {
            Operation::MassEdit { changes, .. } => changes.len(),
            _ => 0,
        };
        if changed > 0 {
            op.apply(&mut scratch).map_err(|e| e.to_string())?;
            total_changed += changed;
            ops.push(op);
        }
    }
    if ops.is_empty() {
        return Ok(0);
    }
    let batch = if ops.len() == 1 {
        ops.pop().expect("single op")
    } else {
        Operation::batch(grid, ops).map_err(|e| e.to_string())?
    };
    history.execute(batch, grid).map_err(|e| e.to_string())?;
    Ok(total_changed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtectionActionKind {
    Redact,
    Mask,
    DateYear,
    DateMonth,
    RandomString,
    RandomNumber,
    Shuffle,
    Pseudonymize,
}

impl ProtectionActionKind {
    pub const ALL: [Self; 8] = [
        Self::Redact,
        Self::Mask,
        Self::DateYear,
        Self::DateMonth,
        Self::RandomString,
        Self::RandomNumber,
        Self::Shuffle,
        Self::Pseudonymize,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Redact => "Redact to null",
            Self::Mask => "Mask characters",
            Self::DateYear => "Generalize dates to year",
            Self::DateMonth => "Generalize dates to month",
            Self::RandomString => "Random string",
            Self::RandomNumber => "Random number",
            Self::Shuffle => "Shuffle values",
            Self::Pseudonymize => "Consistent pseudonyms",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|action| action.label() == label)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_protection_policy(
    grid: &Grid,
    column: usize,
    kind: ProtectionActionKind,
    first_parameter: &str,
    second_parameter: &str,
    suppression_enabled: bool,
    suppression_columns: &str,
    suppression_threshold: &str,
) -> Result<refiners_core::ProtectionPolicy, String> {
    if column >= grid.column_model().len() {
        return Err(format!(
            "column index {column} is outside the grid (len {})",
            grid.column_model().len()
        ));
    }
    let parse_usize = |text: &str, label: &str| {
        text.trim()
            .parse::<usize>()
            .map_err(|_| format!("{label} must be a non-negative integer"))
    };
    let action = match kind {
        ProtectionActionKind::Redact => refiners_core::ProtectionAction::Redact,
        ProtectionActionKind::Mask => refiners_core::ProtectionAction::Mask {
            keep_start: parse_usize(first_parameter, "keep start")?,
            keep_end: parse_usize(second_parameter, "keep end")?,
        },
        ProtectionActionKind::DateYear => {
            refiners_core::ProtectionAction::GeneralizeDate(refiners_core::DatePrecision::Year)
        }
        ProtectionActionKind::DateMonth => {
            refiners_core::ProtectionAction::GeneralizeDate(refiners_core::DatePrecision::Month)
        }
        ProtectionActionKind::RandomString => {
            let length = parse_usize(first_parameter, "random string length")?;
            if length == 0 || length > refiners_core::MAX_RANDOM_STRING_CHARS {
                return Err(format!(
                    "random string length must be in 1..={}",
                    refiners_core::MAX_RANDOM_STRING_CHARS
                ));
            }
            refiners_core::ProtectionAction::RandomString { length: Some(length) }
        }
        ProtectionActionKind::RandomNumber => {
            let min = first_parameter
                .trim()
                .parse::<f64>()
                .map_err(|_| "random-number minimum must be a number".to_string())?;
            let max = second_parameter
                .trim()
                .parse::<f64>()
                .map_err(|_| "random-number maximum must be a number".to_string())?;
            if !min.is_finite() || !max.is_finite() || min >= max {
                return Err("random-number bounds must be finite and min < max".to_string());
            }
            refiners_core::ProtectionAction::RandomNumber { min, max }
        }
        ProtectionActionKind::Shuffle => refiners_core::ProtectionAction::Shuffle,
        ProtectionActionKind::Pseudonymize => refiners_core::ProtectionAction::Pseudonymize,
    };
    let suppression = if suppression_enabled {
        let columns = parse_column_selection(suppression_columns)?
            .ok_or_else(|| "small-group suppression requires at least one column".to_string())?;
        let unique: BTreeSet<usize> = columns.iter().copied().collect();
        if unique.len() != columns.len()
            || unique
                .iter()
                .any(|column| *column >= grid.column_model().len())
        {
            return Err("small-group columns must be unique and inside the grid".to_string());
        }
        let threshold = parse_usize(suppression_threshold, "small-group threshold")?;
        if threshold < 2 {
            return Err("small-group threshold must be at least 2".to_string());
        }
        Some(refiners_core::SmallGroupSuppression { columns, threshold })
    } else {
        None
    };
    let mut policy = refiners_core::ProtectionPolicy {
        suppression,
        ..refiners_core::ProtectionPolicy::default()
    };
    policy.actions.insert(column, action);
    Ok(policy)
}

pub fn apply_protection(
    grid: &mut Grid,
    history: &mut History,
    mapping: Option<refiners_core::ProtectionMapping>,
    policy: &refiners_core::ProtectionPolicy,
    seal_history: bool,
) -> Result<
    (
        refiners_core::ProtectionReport,
        Option<refiners_core::ProtectionMapping>,
    ),
    String,
> {
    let result = refiners_core::protect_grid_with_mapping(grid, policy, mapping)
        .map_err(|error| error.to_string())?;
    let refiners_core::ProtectionResult {
        operation,
        mapping,
        report,
        ..
    } = result;
    if let Some(operation) = operation {
        history
            .execute(operation, grid)
            .map_err(|error| error.to_string())?;
    }
    if seal_history {
        history.clear();
    }
    Ok((report, mapping))
}

// ---------------------------------------------------------------------------
// Reconciliation: single-cell judgments (Operation::SetRecon), column-wide
// judgments (Operation::mass_set_recon) and the bulk actions
// (Operation::{match_to_best_candidate, discard_judgments, copy_recon}).
// All are recorded as one undoable history entry per application.
// ---------------------------------------------------------------------------

/// The single-cell judgment actions offered in the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JudgmentAction {
    /// Match the cell to its best (first) reconciliation candidate.
    Match,
    /// Mark the cell as a new entity named after its value.
    New,
    /// Mark the cell as a reconciliation error.
    Error,
    /// Discard the cell's reconciliation data.
    Discard,
}

impl JudgmentAction {
    /// All actions, in UI order.
    pub const ALL: [JudgmentAction; 4] = [
        JudgmentAction::Match,
        JudgmentAction::New,
        JudgmentAction::Error,
        JudgmentAction::Discard,
    ];

    /// Human-readable button label.
    pub fn label(self) -> &'static str {
        match self {
            JudgmentAction::Match => "Match",
            JudgmentAction::New => "New",
            JudgmentAction::Error => "Error",
            JudgmentAction::Discard => "Discard",
        }
    }
}

/// The outcome of computing a judgment action for one cell.
enum CellJudgment {
    /// The action applies; the cell's new recon state (`None` clears
    /// the recon data).
    Apply(Option<Recon>),
    /// The action does not apply to this cell. The reason doubles as
    /// the single-cell panel's error message; column-wide applications
    /// skip such cells silently (like the bulk-action constructors do).
    Skip(&'static str),
}

/// Computes the new recon state of one cell under `action` (the
/// single-cell judgment semantics, shared by [`apply_judgment`] and
/// [`apply_judgment_to_column`]).
///
/// v1 semantics (no reconciliation service is connected yet):
/// - **Match** requires the cell to carry recon data with at least one
///   candidate; the cell is matched to its best (first) candidate.
/// - **New** marks the cell as a new entity named after its value; the
///   candidate id is left empty (a future recon-service slice assigns
///   real ids) and the service identifier is preserved when present.
/// - **Error** marks the cell with a fixed error message; the candidate
///   list is cleared because OpenRefine's invariant forbids an error
///   message and candidates coexisting.
/// - **Discard** clears the cell's recon data.
fn judgment_for_cell(
    value_text: &str,
    current: Option<&Recon>,
    action: JudgmentAction,
) -> CellJudgment {
    match action {
        JudgmentAction::Discard => CellJudgment::Apply(None),
        JudgmentAction::Match => {
            let Some(recon) = current else {
                return CellJudgment::Skip("cell has no recon data to match");
            };
            let Some(best) = recon.best_candidate() else {
                return CellJudgment::Skip("cell has no recon candidates to match to");
            };
            CellJudgment::Apply(Some(Recon {
                judgment: ReconJudgment::Matched,
                matched: Some(best.clone()),
                candidates: recon.candidates.clone(),
                service: recon.service.clone(),
                error: None,
            }))
        }
        JudgmentAction::New => {
            if value_text.is_empty() {
                return CellJudgment::Skip("cannot create a new entity from a blank cell");
            }
            let (service, candidates) = match current {
                Some(r) => (r.service.clone(), r.candidates.clone()),
                None => ("unknown".to_string(), Vec::new()),
            };
            CellJudgment::Apply(Some(Recon {
                judgment: ReconJudgment::New,
                matched: Some(ReconCandidate {
                    // No service-assigned id yet (v1); the name is the
                    // cell's value, as OpenRefine's new-topic judgment.
                    id: String::new(),
                    name: value_text.to_string(),
                    types: Vec::new(),
                    score: 0.0,
                }),
                candidates,
                service,
                error: None,
            }))
        }
        JudgmentAction::Error => {
            let service = current
                .map(|r| r.service.clone())
                .unwrap_or_else(|| "unknown".to_string());
            CellJudgment::Apply(Some(Recon {
                judgment: ReconJudgment::Error,
                matched: None,
                // OpenRefine's invariant: an error message and a
                // non-empty candidate list may not coexist.
                candidates: Vec::new(),
                service,
                error: Some("marked as error by user".to_string()),
            }))
        }
    }
}

/// Applies a single-cell judgment action, recorded as one undoable
/// `Operation::SetRecon` (undo restores the prior recon state exactly).
///
/// Actions that do not apply to the cell (see `judgment_for_cell`)
/// are rejected with the reason before anything is executed, as are
/// bad indices.
pub fn apply_judgment(
    grid: &mut Grid,
    history: &mut History,
    row: usize,
    col: usize,
    action: JudgmentAction,
) -> Result<(), String> {
    // Read the current cell state first (bounds-checked).
    let (value_text, current) = {
        let cell = grid
            .row(row)
            .map_err(|e| e.to_string())?
            .get(col)
            .ok_or_else(|| format!("column index {col} out of bounds"))?;
        (cell.value().to_string(), cell.recon().cloned())
    };
    let new_recon = match judgment_for_cell(&value_text, current.as_ref(), action) {
        CellJudgment::Apply(new) => new,
        CellJudgment::Skip(reason) => return Err(reason.to_string()),
    };
    let op = Operation::set_recon(grid, row, col, new_recon).map_err(|e| e.to_string())?;
    history.execute(op, grid).map_err(|e| e.to_string())
}

/// Request from the grid cell's inline reconciliation chooser: `Some(id)`
/// matches the cell to the candidate with that id; `None` clears the match
/// back to unjudged while preserving candidates and service metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconPickRequest {
    pub row: usize,
    pub col: usize,
    pub candidate_id: Option<String>,
}

/// Applies an inline cell-level reconciliation candidate choice as a single
/// undoable `Operation::SetRecon`. Returns `false` (no history recorded) if
/// the cell's recon state is unchanged.
pub fn apply_recon_candidate_pick(
    grid: &mut Grid,
    history: &mut History,
    row: usize,
    col: usize,
    candidate_id: Option<&str>,
) -> Result<bool, String> {
    let current = grid
        .row(row)
        .map_err(|e| e.to_string())?
        .get(col)
        .ok_or_else(|| format!("column index {col} out of bounds"))?
        .recon()
        .cloned()
        .ok_or_else(|| "cell has no reconciliation data".to_string())?;
    let next = match candidate_id {
        None | Some("") => Recon {
            judgment: ReconJudgment::None,
            matched: None,
            candidates: current.candidates.clone(),
            service: current.service.clone(),
            error: None,
        },
        Some(id) => {
            let candidate = current
                .candidates
                .iter()
                .find(|c| c.id == id)
                .cloned()
                .ok_or_else(|| format!("reconciliation candidate '{id}' not found on cell"))?;
            Recon {
                judgment: ReconJudgment::Matched,
                matched: Some(candidate),
                candidates: current.candidates.clone(),
                service: current.service.clone(),
                error: None,
            }
        }
    };
    if current == next {
        return Ok(false);
    }
    let op = Operation::set_recon(grid, row, col, Some(next)).map_err(|e| e.to_string())?;
    history.execute(op, grid).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Executes a mass recon operation, recording it only when it actually
/// changes something. Returns the number of cells changed; 0 means
/// nothing needed editing and no history entry was recorded.
fn execute_recon_op(
    grid: &mut Grid,
    history: &mut History,
    op: Operation,
) -> Result<usize, String> {
    let changed = match &op {
        Operation::MassSetRecon { changes, .. } => changes.len(),
        _ => 0,
    };
    if changed == 0 {
        return Ok(0);
    }
    history.execute(op, grid).map_err(|e| e.to_string())?;
    Ok(changed)
}

/// The bulk judgment actions offered in the reconciliation panel
/// (OpenRefine's Reconciliation → actions menu), built by the
/// dedicated `Operation` constructors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MassJudgmentAction {
    /// Match every reconciled cell of the column to its best candidate.
    MatchToBestCandidate,
    /// Discard the judgments of every reconciled cell of the column.
    DiscardJudgments,
}

impl MassJudgmentAction {
    /// All bulk actions, in UI order.
    pub const ALL: [MassJudgmentAction; 2] = [
        MassJudgmentAction::MatchToBestCandidate,
        MassJudgmentAction::DiscardJudgments,
    ];

    /// Human-readable button label.
    pub fn label(self) -> &'static str {
        match self {
            MassJudgmentAction::MatchToBestCandidate => "Match all to best candidate",
            MassJudgmentAction::DiscardJudgments => "Discard all judgments",
        }
    }
}

/// Applies a bulk judgment action to every cell of column `col`,
/// recorded as one undoable `Operation::MassSetRecon` (built by
/// `Operation::match_to_best_candidate` / `Operation::discard_judgments`;
/// cells the action does not apply to are skipped by the constructor).
/// Returns the number of cells changed; 0 records no history entry.
pub fn apply_mass_judgment(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    action: MassJudgmentAction,
) -> Result<usize, String> {
    let op = match action {
        MassJudgmentAction::MatchToBestCandidate => Operation::match_to_best_candidate(grid, col),
        MassJudgmentAction::DiscardJudgments => Operation::discard_judgments(grid, col),
    }
    .map_err(|e| e.to_string())?;
    execute_recon_op(grid, history, op)
}

/// Copies the recon data of column `from_col` onto column `to_col`,
/// row by row, recorded as one undoable `Operation::MassSetRecon`
/// (built by `Operation::copy_recon`; rows whose source cell has no
/// recon data are skipped). Returns the number of cells changed; 0
/// records no history entry. The same column as source and target is
/// rejected.
pub fn copy_recon_between_columns(
    grid: &mut Grid,
    history: &mut History,
    from_col: usize,
    to_col: usize,
) -> Result<usize, String> {
    if from_col == to_col {
        return Err("source and target columns must differ".to_string());
    }
    let op = Operation::copy_recon(grid, from_col, to_col).map_err(|e| e.to_string())?;
    execute_recon_op(grid, history, op)
}

/// Applies a single-cell judgment action to every cell of column `col`
/// at once, recorded as one undoable `Operation::MassSetRecon` built
/// directly via `Operation::mass_set_recon`. Cells the action does not
/// apply to (no candidates for Match, blank values for New) are
/// skipped, and cells already in exactly the target state are skipped
/// by the constructor. Returns the number of cells changed; 0 records
/// no history entry.
pub fn apply_judgment_to_column(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    action: JudgmentAction,
) -> Result<usize, String> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(format!(
            "column index {col} out of bounds for {width} columns"
        ));
    }
    let mut new_states = Vec::new();
    for row in 0..grid.len() {
        let cell = grid
            .row(row)
            .ok()
            .and_then(|r| r.get(col))
            .ok_or_else(|| format!("row {row} has no cell in column {col}"))?;
        if let CellJudgment::Apply(new) =
            judgment_for_cell(&cell.value().to_string(), cell.recon(), action)
        {
            new_states.push((row, new));
        }
    }
    let op = Operation::mass_set_recon(grid, col, new_states).map_err(|e| e.to_string())?;
    execute_recon_op(grid, history, op)
}

/// Human-readable description of a cell's current recon judgment, for
/// the judgment panel. Cells without recon data (or out-of-range
/// coordinates) get an explanatory note rather than an error.
pub fn judgment_state_text(grid: &Grid, row: usize, col: usize) -> String {
    let Some(cell) = grid.row(row).ok().and_then(|r| r.get(col)) else {
        return "no such cell".to_string();
    };
    let Some(recon) = cell.recon() else {
        return "no recon data".to_string();
    };
    let mut s = format!("judgment: {}", recon.judgment.as_str());
    if let Some(m) = &recon.matched {
        s.push_str(&format!(" — matched: {} ({})", m.name, m.id));
    }
    if let Some(e) = &recon.error {
        s.push_str(&format!(" — {e}"));
    }
    s.push_str(&format!(" — service: {}", recon.service));
    s
}

// ---------------------------------------------------------------------------
// Recon facets (judgment_facet / best_score_facet), computed on demand
// like the clustering panel so large grids pay no render-time cost.
// ---------------------------------------------------------------------------

/// The recon facet results for one column, held by a dioxus signal
/// between the on-demand computation and the render.
#[derive(Clone, Debug, PartialEq)]
pub struct ReconFacetResults {
    /// Counts of cells per reconciliation judgment state.
    pub judgment: JudgmentFacetStats,
    /// Numeric statistics over the best candidate's recon score.
    pub best_score: NumericFacetStats,
}

/// Computes the recon facets of column `col`: the judgment-state counts
/// ([`judgment_facet`]) and the best-candidate score statistics
/// ([`best_score_facet`]). Bad columns are rejected.
pub fn run_recon_facets(grid: &Grid, col: usize) -> Result<ReconFacetResults, String> {
    let judgment = judgment_facet(grid, col).map_err(|e| e.to_string())?;
    let best_score = best_score_facet(grid, col).map_err(|e| e.to_string())?;
    Ok(ReconFacetResults {
        judgment,
        best_score,
    })
}

/// One-line human-readable summary of the judgment facet counts.
pub fn judgment_facet_summary(stats: &JudgmentFacetStats) -> String {
    format!(
        "no recon: {}, unjudged: {}, matched: {}, new: {}, error: {}",
        stats.no_recon, stats.none, stats.matched, stats.new, stats.error
    )
}

// ---------------------------------------------------------------------------
// Reconciliation service connection (host-testable parts; the HTTP
// transport itself is refiners_web::recon_transport::FetchTransport,
// wasm32 only). The async client functions
// (refiners_core::fetch_manifest / refiners_core::reconcile_column) are
// driven from app.rs's async button handlers.
// ---------------------------------------------------------------------------

/// Appended to recon transport error messages in the UI. Browsers
/// enforce CORS and deliberately hide the details of cross-origin
/// rejections (a blocked fetch rejects with a generic TypeError), so a
/// failed request to a cross-origin service is usually a CORS problem.
pub const CORS_HINT: &str = " (cross-origin services must send CORS headers — Access-Control-Allow-Origin — or the browser blocks the request and hides the details; see the service panel hint)";

/// Validates a recon service URL entered in the UI: trims surrounding
/// whitespace, requires an `http://` or `https://` scheme, a non-empty
/// host, and no whitespace or control characters anywhere. Returns the
/// trimmed URL.
pub fn validate_service_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("service URL must not be empty".to_string());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("service URL must not contain whitespace".to_string());
    }
    let rest = if let Some(rest) = trimmed.strip_prefix("https://") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        rest
    } else {
        return Err("service URL must start with http:// or https://".to_string());
    };
    if rest.is_empty() || rest.starts_with('/') {
        return Err("service URL is missing a host".to_string());
    }
    Ok(trimmed.to_string())
}

/// Human-readable multi-line summary of a service manifest, for the
/// service panel: name, supported versions, default types, view and
/// preview URLs, and batch size (each line omitted when the manifest
/// does not offer it).
pub fn manifest_summary(manifest: &ServiceManifest) -> String {
    let mut lines = vec![format!("name: {}", manifest.name)];
    let versions = if manifest.versions.is_empty() {
        "0.1 only (no versions field)".to_string()
    } else {
        manifest.versions.join(", ")
    };
    lines.push(format!("versions: {versions}"));
    if !manifest.default_types.is_empty() {
        let types: Vec<String> = manifest
            .default_types
            .iter()
            .take(5)
            .map(|t| format!("{} ({})", t.name, t.id))
            .collect();
        let mut line = format!("default types: {}", types.join(", "));
        if manifest.default_types.len() > 5 {
            line.push_str(&format!(" … +{} more", manifest.default_types.len() - 5));
        }
        lines.push(line);
    }
    if let Some(view) = &manifest.view_url {
        lines.push(format!("view: {view}"));
    }
    if let Some(preview) = &manifest.preview {
        let dims = match (preview.width, preview.height) {
            (Some(w), Some(h)) => format!(" {w}x{h}"),
            _ => String::new(),
        };
        lines.push(format!("preview: {}{dims}", preview.url));
    }
    if let Some(batch) = manifest.batch_size {
        lines.push(format!("batch size: {batch}"));
    }
    lines.join("\n")
}

pub fn connected_manifest_summary(manifest: &ReconServiceManifest) -> String {
    match manifest {
        ReconServiceManifest::V02(manifest) => manifest_summary(manifest),
        ReconServiceManifest::V1(manifest) => recon_v1_manifest_summary(manifest),
    }
}

pub fn supports_data_extension(manifest: &Option<ReconServiceManifest>) -> bool {
    matches!(manifest, Some(ReconServiceManifest::V02(_)))
}

fn recon_v1_manifest_summary(manifest: &ReconV1Manifest) -> String {
    let mut lines = vec![
        format!("name: {}", manifest.name),
        format!("versions: {}", manifest.versions.join(", ")),
        format!("view: {}", manifest.view_url),
    ];
    if !manifest.default_types.is_empty() {
        let types: Vec<String> = manifest
            .default_types
            .iter()
            .take(5)
            .map(|kind| format!("{} ({})", kind.name, kind.id))
            .collect();
        lines.push(format!("default types: {}", types.join(", ")));
    }
    if let Some(preview) = &manifest.preview {
        lines.push(format!(
            "preview: {} {}x{}",
            preview.url,
            preview.width.unwrap_or(0),
            preview.height.unwrap_or(0)
        ));
    }
    if let Some(batch) = manifest.batch_size {
        lines.push(format!("batch size: {batch}"));
    }
    if let Some(authentication) = &manifest.authentication {
        let mut line = format!("authentication: {}", authentication.scheme_type);
        if let Some(name) = &authentication.name {
            line.push_str(&format!(" ({name})"));
        }
        if let Some(location) = &authentication.location {
            line.push_str(&format!(" in {location}"));
        }
        lines.push(line);
    }
    lines.push(
        "data extension: use a v0.2 connection in this version of the browser client".to_string(),
    );
    lines.join("\n")
}

/// Applies reconcile results — (row, recon state) pairs as returned by
/// `refiners_core::reconcile_column` — to column `col`, recorded as ONE
/// undoable `Operation::MassSetRecon` (rows whose recon already equals
/// the fetched state are skipped by the constructor). Returns the
/// number of cells changed; 0 records no history entry. Bad row or
/// column indices are rejected before anything is executed.
pub fn apply_recon_results(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    results: Vec<(usize, Recon)>,
) -> Result<usize, String> {
    let op = Operation::mass_set_recon(
        grid,
        col,
        results.into_iter().map(|(r, recon)| (r, Some(recon))).collect(),
    ).map_err(|e| e.to_string())?;
    execute_recon_op(grid, history, op)
}

/// Human-readable preview of a cell's top reconciliation candidates
/// (up to 3, with id and score), for the judgment panel. Cells without
/// recon data (or out-of-range coordinates) get an explanatory note
/// rather than an error.
pub fn candidate_preview_text(grid: &Grid, row: usize, col: usize) -> String {
    let Some(cell) = grid.row(row).ok().and_then(|r| r.get(col)) else {
        return "no such cell".to_string();
    };
    let Some(recon) = cell.recon() else {
        return "no recon data".to_string();
    };
    if recon.candidates.is_empty() {
        return "no candidates".to_string();
    }
    let top: Vec<String> = recon
        .candidates
        .iter()
        .take(3)
        .map(|c| format!("{} ({}, {:.1})", c.name, c.id, c.score))
        .collect();
    let mut s = format!("candidates: {}", top.join(", "));
    if recon.candidates.len() > 3 {
        s.push_str(&format!(" … +{} more", recon.candidates.len() - 3));
    }
    s
}

/// Default maximum candidates per cell offered in the recon panel
/// (OpenRefine's default candidate limit).
pub const DEFAULT_RECON_LIMIT: usize = 3;

/// Maximum accepted candidate limit — a judgment-call cap so a typo
/// cannot request an unbounded candidate list from a service.
pub const MAX_RECON_LIMIT: usize = 100;

/// Builds the [`QueryOptions`] for a reconcile run from the service
/// panel's text inputs. `type_id_text` is trimmed; empty means no type
/// restriction. `limit_text` is trimmed; empty means the default
/// ([`DEFAULT_RECON_LIMIT`]); otherwise it must parse to a number in
/// `1..=MAX_RECON_LIMIT`.
pub fn build_query_options(
    type_id_text: &str,
    limit_text: &str,
) -> Result<QueryOptions, String> {
    let type_id = match type_id_text.trim() {
        "" => None,
        trimmed => Some(trimmed.to_string()),
    };
    let limit = match limit_text.trim() {
        "" => DEFAULT_RECON_LIMIT,
        trimmed => {
            let n: usize = trimmed
                .parse()
                .map_err(|_| format!("candidate limit '{trimmed}' is not a number"))?;
            if n == 0 || n > MAX_RECON_LIMIT {
                return Err(format!(
                    "candidate limit must be between 1 and {MAX_RECON_LIMIT}"
                ));
            }
            n
        }
    };
    Ok(QueryOptions {
        type_id,
        limit: Some(limit),
        type_strict: None,
        properties: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Data extension (property picker validation + operation construction;
// the HTTP fetch itself is refiners_core::recon_client::extend_column,
// driven from the data extension panel in app.rs).
// ---------------------------------------------------------------------------

/// A data-extension property as entered in the UI, before validation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtPropertyInput {
    /// The property identifier in the service's schema (e.g. `P569`).
    pub id: String,
    /// The property's display name.
    pub name: String,
    /// The name of the grid column the property's values are written to.
    pub target_column_name: String,
}

/// Validates data-extension property inputs against the grid, returning
/// trimmed [`DataExtProperty`]s ready for
/// [`DataExtendOperation::data_extend_with_data`].
///
/// Checks, in order: at least one property; every id, name and target
/// column name non-empty after trimming; no target column name
/// collides with an existing grid column; target column names are
/// distinct. Name collisions are caught here (before any fetch) because
/// the operation inserts new columns and would fail at apply time
/// otherwise.
pub fn validate_extend_properties(
    grid: &Grid,
    inputs: &[ExtPropertyInput],
) -> Result<Vec<DataExtProperty>, String> {
    if inputs.is_empty() {
        return Err("add at least one property to fetch".to_string());
    }
    let mut properties: Vec<DataExtProperty> = Vec::with_capacity(inputs.len());
    for (i, input) in inputs.iter().enumerate() {
        let id = input.id.trim();
        let name = input.name.trim();
        let target = input.target_column_name.trim();
        if id.is_empty() {
            return Err(format!("property {} needs an id", i + 1));
        }
        if name.is_empty() {
            return Err(format!("property {} needs a display name", i + 1));
        }
        if target.is_empty() {
            return Err(format!("property {} needs a target column name", i + 1));
        }
        if grid
            .column_model()
            .names()
            .iter()
            .any(|n| n.as_str() == target)
        {
            return Err(format!(
                "target column '{target}' already exists — pick a new name"
            ));
        }
        if properties
            .iter()
            .any(|p| p.target_column_name == target)
        {
            return Err(format!("duplicate target column name '{target}'"));
        }
        properties.push(DataExtProperty {
            id: id.to_string(),
            name: name.to_string(),
            target_column_name: target.to_string(),
        });
    }
    Ok(properties)
}

/// Builds the undoable data-extend operation from pre-fetched values,
/// attaching `service_url` for provenance. Wraps
/// [`DataExtendOperation::data_extend_with_data`], which validates the
/// column index, the fetched-rows shape (one inner vector per grid row,
/// each as wide as the property list) and target-name collisions, so a
/// malformed fetch result fails here with a clear message instead of at
/// apply time.
pub fn build_data_extend_operation(
    grid: &Grid,
    col: usize,
    properties: Vec<DataExtProperty>,
    fetched_rows: Vec<Vec<CellValue>>,
    service_url: &str,
) -> Result<Operation, String> {
    let op = DataExtendOperation::data_extend_with_data(grid, col, properties, fetched_rows)
        .map_err(|e| e.to_string())?
        .with_service_url(service_url);
    Ok(Operation::DataExtend(op))
}

/// Counts the cells in column `col` whose recon judgment is Matched
/// with a candidate — the rows a data-extension fetch requests values
/// for (mirrors the id collection in `refiners_core::extend_column`).
/// Used to reject a fetch with no matches before any request is sent.
pub fn count_matched_cells(grid: &Grid, col: usize) -> usize {
    grid.rows()
        .iter()
        .filter(|row| {
            row.get(col)
                .and_then(|cell| cell.recon())
                .map(|recon| {
                    recon.judgment == ReconJudgment::Matched && recon.matched.is_some()
                })
                .unwrap_or(false)
        })
        .count()
}

/// Formats a cell's data-extension properties for display (grid
/// tooltip): `P569=1950-03-11, P19=Tehran`. Returns an empty string
/// when the cell carries no extension data.
pub fn format_ext_data(cell: &Cell) -> String {
    let Some(ext) = cell.ext_data() else {
        return String::new();
    };
    ext.iter()
        .map(|(id, value)| format!("{id}={value}"))
        .collect::<Vec<_>>()
        .join(", ")
}

// ---------------------------------------------------------------------------
// PWA / offline support (host-testable manifest validation and cache
// policy classification; the service worker itself is sw.js next to
// index.html and mirrors cache_policy_for / cache_name / CACHE_VERSION
// in JS — the SW_JS include_str! host tests assert the real file stays
// in sync with these mirrors).
// ---------------------------------------------------------------------------

/// The app manifest as parsed and validated by [`validate_manifest`].
#[derive(Clone, Debug, PartialEq)]
pub struct ManifestInfo {
    /// Full application name.
    pub name: String,
    /// Short name used under install icons.
    pub short_name: String,
    /// Start URL of the installed app.
    pub start_url: String,
    /// Display mode (e.g. `standalone`).
    pub display: String,
    /// Theme color (CSS color string).
    pub theme_color: String,
    /// Number of declared icons.
    pub icon_count: usize,
}

/// The app manifest shipped next to index.html, embedded so host tests
/// validate the real file rather than a copy.
pub const MANIFEST_JSON: &str = include_str!("../manifest.json");

/// Display modes the manifest validator accepts (the four standard
/// values).
const MANIFEST_DISPLAY_MODES: [&str; 4] = ["fullscreen", "standalone", "minimal-ui", "browser"];

/// Validates a web app manifest JSON document, returning the fields the
/// app and its tests care about. Checks the PWA installability basics:
/// name/short_name/start_url present and non-empty, display one of the
/// four standard modes, at least one icon with a non-empty src, and
/// theme_color present. Unknown extra fields are ignored (forward
/// compatible).
pub fn validate_manifest(json: &str) -> Result<ManifestInfo, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("manifest is not valid JSON: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "manifest top level is not an object".to_string())?;
    let get_str = |key: &str| -> Result<String, String> {
        match obj.get(key) {
            Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Ok(s.clone()),
            Some(_) => Err(format!("manifest field '{key}' is not a non-empty string")),
            None => Err(format!("manifest is missing field '{key}'")),
        }
    };
    let name = get_str("name")?;
    let short_name = get_str("short_name")?;
    let start_url = get_str("start_url")?;
    let display = get_str("display")?;
    if !MANIFEST_DISPLAY_MODES.contains(&display.as_str()) {
        return Err(format!(
            "manifest display '{display}' is not one of {}",
            MANIFEST_DISPLAY_MODES.join(", ")
        ));
    }
    let theme_color = get_str("theme_color")?;
    let icons = obj
        .get("icons")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "manifest field 'icons' is not an array".to_string())?;
    if icons.is_empty() {
        return Err("manifest declares no icons".to_string());
    }
    for icon in icons {
        let src = icon
            .as_object()
            .and_then(|o| o.get("src"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| "manifest icon without a 'src' string".to_string())?;
        if src.trim().is_empty() {
            return Err("manifest icon with an empty 'src'".to_string());
        }
    }
    Ok(ManifestInfo {
        name,
        short_name,
        start_url,
        display,
        theme_color,
        icon_count: icons.len(),
    })
}

/// How the service worker treats one request. Mirrors the fetch handler
/// in `sw.js`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CachePolicy {
    /// Same-origin GET static asset: cache-first, populated at runtime
    /// (trunk content-hashes its output filenames, so a precache list
    /// cannot be written at author time).
    Shell,
    /// Vendored DuckDB-WASM file (the glue or anything under the vendor
    /// prefix): stale-while-revalidate — served from cache immediately
    /// while a background revalidation updates the cache, so a re-pinned
    /// vendor bundle (scripts/fetch_duckdb.sh) reaches users on a later
    /// load. These filenames are NOT content-hashed, which is why they
    /// cannot use [`CachePolicy::Shell`]'s plain cache-first.
    Vendor,
    /// Cross-origin requests (reconciliation services) and non-GET
    /// requests: network-only, never cached — recon data must stay
    /// fresh and POST bodies must never be replayed from a cache.
    NetworkOnly,
}

/// The vendored DuckDB glue's web-root path (the module specifier in
/// `duckdb/bindings.rs`), mirrored by `VENDOR_GLUE` in sw.js.
pub const VENDOR_GLUE_PATH: &str = "/duckdb-glue.js";

/// The vendored DuckDB-WASM directory prefix, mirrored by
/// `VENDOR_PREFIX` in sw.js. Files under it are re-pinned by
/// scripts/fetch_duckdb.sh and are NOT content-hashed.
pub const VENDOR_PREFIX: &str = "/vendor/duckdb/";

/// The service worker's cache strategy version — the single source of
/// truth mirrored by `CACHE_VERSION` in sw.js (the [`SW_JS`] host tests
/// assert the two stay in sync). Bump it when the caching strategy or
/// the shell changes AND when the vendored DuckDB bundle is re-pinned;
/// the worker's activate handler deletes older `refiners-shell-*`
/// caches, which is what propagates changes to installed users. The
/// discipline is manual: no build step injects a build id (deferred to
/// the owner).
pub const CACHE_VERSION: &str = "v4";

/// The service worker source, embedded so host tests assert the real
/// file stays in sync with the mirrors above (same pattern as
/// [`MANIFEST_JSON`]).
pub const SW_JS: &str = include_str!("../sw.js");

/// The DuckDB browser glue, embedded so host tests can guard the
/// persistent open modes, native-only save path and load fallback.
/// Re-exported from `refiners-web`, where the glue file lives; a
/// cross-crate `include_str!` would break this crate's isolated package
/// verification.
pub const DUCKDB_GLUE_JS: &str = refiners_web::DUCKDB_GLUE_JS;

/// Classifies a request for the service worker's caching strategy.
///
/// `method` is the HTTP method (only `GET` is cacheable), `url` the
/// request URL, and `app_origin` the app's own origin (scheme + host +
/// port, e.g. `http://127.0.0.1:8080`). Same-origin GETs are shell
/// assets, except the vendored DuckDB files, which are stale-while-
/// revalidate; everything else is network-only. Navigation requests are
/// handled network-first by the worker itself and are not classified
/// here.
pub fn cache_policy_for(method: &str, url: &str, app_origin: &str) -> CachePolicy {
    if !method.eq_ignore_ascii_case("GET") {
        return CachePolicy::NetworkOnly;
    }
    if app_origin.is_empty() || !url.starts_with(app_origin) {
        return CachePolicy::NetworkOnly;
    }
    let rest = &url[app_origin.len()..];
    let path = rest.split(['?', '#']).next().unwrap_or(rest);
    if ["/api", "/mcp", "/recon"]
        .iter()
        .any(|prefix| path == *prefix || path.starts_with(&format!("{prefix}/")))
    {
        return CachePolicy::NetworkOnly;
    }
    if path == VENDOR_GLUE_PATH || path.starts_with(VENDOR_PREFIX) {
        return CachePolicy::Vendor;
    }
    CachePolicy::Shell
}

/// The cache storage key for a strategy version, e.g.
/// `refiners-shell-v2`. The version must be non-empty and contain only
/// ASCII alphanumerics, dots, dashes and underscores so the key is a
/// single safe segment; bump it when the caching strategy changes (the
/// worker's activate handler deletes older `refiners-shell-*` caches).
pub fn cache_name(version: &str) -> Result<String, String> {
    let version = version.trim();
    if version.is_empty() {
        return Err("cache version must not be empty".to_string());
    }
    if !version
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
    {
        return Err(format!(
            "cache version '{version}' contains characters outside [A-Za-z0-9._-]"
        ));
    }
    Ok(format!("refiners-shell-{version}"))
}

// ---------------------------------------------------------------------------
// DuckDB acceleration diagnostics (host-testable display logic; the
// proof run itself is crate::duckdb::run_all_proofs, driven from
// app.rs's async button handler).
// ---------------------------------------------------------------------------

/// The proof steps displayed in the DuckDB panel, in run order (the
/// order [`crate::duckdb::run_all_proofs`] records them).
pub const PROOF_STEPS: [ProofStep; 15] = [
    ProofStep::Load,
    ProofStep::TextFacet,
    ProofStep::NumericFacet,
    ProofStep::ColumnAgg,
    ProofStep::DistinctCounts,
    ProofStep::Scatter,
    ProofStep::LogBuckets,
    ProofStep::InvertedFacet,
    ProofStep::ByNameFacet,
    ProofStep::Correlation,
    ProofStep::Percentiles,
    ProofStep::TextLengthStats,
    ProofStep::NullCounts,
    ProofStep::WritebackMassEdit,
    ProofStep::WritebackAddColumn,
];

/// The pass/fail flag of one proof step in a report.
pub fn proof_step_ok(report: &ProofReport, step: ProofStep) -> bool {
    match step {
        ProofStep::Load => report.load_ok,
        ProofStep::TextFacet => report.text_facet_ok,
        ProofStep::NumericFacet => report.numeric_facet_ok,
        ProofStep::ColumnAgg => report.column_agg_ok,
        ProofStep::DistinctCounts => report.distinct_counts_ok,
        ProofStep::Scatter => report.scatter_ok,
        ProofStep::LogBuckets => report.log_buckets_ok,
        ProofStep::InvertedFacet => report.inverted_facet_ok,
        ProofStep::ByNameFacet => report.by_name_facet_ok,
        ProofStep::Correlation => report.correlation_ok,
        ProofStep::Percentiles => report.percentiles_ok,
        ProofStep::TextLengthStats => report.text_length_stats_ok,
        ProofStep::NullCounts => report.null_counts_ok,
        ProofStep::WritebackMassEdit => report.writeback_mass_edit_ok,
        ProofStep::WritebackAddColumn => report.writeback_add_column_ok,
    }
}

/// One proof step's display label: a pass/fail icon plus the step name.
pub fn proof_step_label(report: &ProofReport, step: ProofStep) -> String {
    let icon = if proof_step_ok(report, step) {
        "✓"
    } else {
        "✗"
    };
    format!("{icon} {step}")
}

/// The panel's summary line: either the all-passed message or the
/// passed/total count with the recorded error count, plus the proven
/// grid's shape. (A report can have every flag set yet fail
/// `all_ok()` because errors were recorded, so the error count is
/// always shown on the failure path.)
pub fn proof_summary(report: &ProofReport) -> String {
    let shape = format!("{} rows × {} cols", report.grid_rows, report.grid_cols);
    if report.all_ok() {
        format!("all {} proofs passed on {shape}", PROOF_STEPS.len())
    } else {
        let passed = PROOF_STEPS
            .iter()
            .filter(|step| proof_step_ok(report, **step))
            .count();
        format!(
            "{passed}/{} proofs passed on {shape} ({} error(s) recorded)",
            PROOF_STEPS.len(),
            report.errors.len()
        )
    }
}

// ---------------------------------------------------------------------------
// Persistence support (OPFS save/load of the operation history).
// ---------------------------------------------------------------------------

/// Serializes the history to the `history.json` wire format — the shape
/// [`history_to_json`] writes (also used inside project archives) — for
/// saving alongside the grid in OPFS. `refiners_web::history_json` parses
/// and restores it on load.
pub fn history_json(history: &History) -> String {
    serde_json::to_string(&history_to_json(history)).expect("history serialization cannot fail")
}

fn on_error_to_wire(on_error: OnError) -> &'static str {
    match on_error {
        OnError::FailFast => "fail_fast",
        OnError::KeepOriginal => "keep_original",
        OnError::StoreError => "store_error",
        OnError::StoreBlank => "store_blank",
    }
}

fn on_error_from_wire(value: &str) -> Result<OnError, String> {
    match value {
        "fail_fast" => Ok(OnError::FailFast),
        "keep_original" => Ok(OnError::KeepOriginal),
        "store_error" => Ok(OnError::StoreError),
        "store_blank" => Ok(OnError::StoreBlank),
        other => Err(format!("unknown on_error policy '{other}'")),
    }
}

fn is_recipe_op(value: &serde_json::Value) -> bool {
    matches!(
        value.get("op").and_then(serde_json::Value::as_str),
        Some("text_transform" | "add_column_transform")
    )
}

fn parse_recipe_field<'a>(
    obj: &'a serde_json::Map<String, serde_json::Value>,
    field: &str,
) -> Result<&'a str, String> {
    obj.get(field)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("recipe op missing string field '{field}'"))
}

fn parse_recipe_on_error(
    obj: &serde_json::Map<String, serde_json::Value>,
) -> Result<OnError, String> {
    match obj.get("on_error") {
        None => Ok(OnError::FailFast),
        Some(v) => v
            .as_str()
            .ok_or_else(|| "recipe op field 'on_error' must be a string".to_string())
            .and_then(on_error_from_wire),
    }
}

fn apply_recipe_op(
    value: &serde_json::Value,
    grid: &mut Grid,
    history: &mut History,
) -> Result<bool, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "recipe op must be a JSON object".to_string())?;
    let op = parse_recipe_field(obj, "op")?;
    match op {
        "text_transform" => {
            let col_name = parse_recipe_field(obj, "col_name")?.to_string();
            let expr = parse_recipe_field(obj, "expr")?.to_string();
            let on_error = parse_recipe_on_error(obj)?;
            let col = grid
                .column_model()
                .index_of(&col_name)
                .map_err(|e| e.to_string())?;
            let changes = compute_transform_changes(grid, col, &expr, on_error)?;
            if changes.is_empty() {
                return Ok(false);
            }
            let recipe = OperationRecipe::TextTransform {
                col_name,
                expr,
                on_error,
            };
            let applied = history
                .exec_mass_edit_with_recipe(grid, col, changes, recipe)
                .map_err(|e| e.to_string())?;
            Ok(applied > 0)
        }
        "add_column_transform" => {
            let source_col_name = parse_recipe_field(obj, "source_col_name")?.to_string();
            let name = parse_recipe_field(obj, "name")?.trim().to_string();
            if name.is_empty() {
                return Err("new column name must not be empty".to_string());
            }
            let expr = parse_recipe_field(obj, "expr")?.to_string();
            let on_error = parse_recipe_on_error(obj)?;
            let source_col = grid
                .column_model()
                .index_of(&source_col_name)
                .map_err(|e| e.to_string())?;
            let options = TransformOptions { on_error };
            let operation = Operation::add_column(grid, source_col, &name, &expr, &options)
                .map_err(|e| e.to_string())?;
            let recipe = OperationRecipe::AddColumn {
                source_col_name,
                name,
                expr,
                on_error,
            };
            history
                .execute_with_recipe(operation, grid, recipe)
                .map_err(|e| e.to_string())?;
            Ok(true)
        }
        other => Err(format!("unknown recipe op '{other}'")),
    }
}

/// Serializes both history branches for the browser's Extract action.
/// Operations recorded with a replayable [`OperationRecipe`] emit compact
/// recipe descriptors (`text_transform` / `add_column_transform`) instead of
/// per-row `CellChange` arrays, keeping 100K-row extracts tiny and fast.
/// Operations without a recipe fall back to compact [`operation_to_json`].
/// Project archive / OPFS persistence continues to use full [`history_json`].
pub fn extract_history_json(history: &History) -> String {
    use std::io::Write as _;

    fn write_entry(
        buf: &mut Vec<u8>,
        op: &Operation,
        recipe: Option<&OperationRecipe>,
    ) {
        match recipe {
            Some(OperationRecipe::TextTransform {
                col_name,
                expr,
                on_error,
            }) => {
                buf.extend_from_slice(br#"{"op":"text_transform","col_name":"#);
                serde_json::to_writer(&mut *buf, col_name).expect("str JSON cannot fail");
                buf.extend_from_slice(br#","expr":"#);
                serde_json::to_writer(&mut *buf, expr).expect("str JSON cannot fail");
                buf.extend_from_slice(br#","on_error":""#);
                buf.extend_from_slice(on_error_to_wire(*on_error).as_bytes());
                buf.extend_from_slice(br#""}"#);
            }
            Some(OperationRecipe::AddColumn {
                source_col_name,
                name,
                expr,
                on_error,
            }) => {
                buf.extend_from_slice(br#"{"op":"add_column_transform","source_col_name":"#);
                serde_json::to_writer(&mut *buf, source_col_name).expect("str JSON cannot fail");
                buf.extend_from_slice(br#","name":"#);
                serde_json::to_writer(&mut *buf, name).expect("str JSON cannot fail");
                buf.extend_from_slice(br#","expr":"#);
                serde_json::to_writer(&mut *buf, expr).expect("str JSON cannot fail");
                buf.extend_from_slice(br#","on_error":""#);
                buf.extend_from_slice(on_error_to_wire(*on_error).as_bytes());
                buf.extend_from_slice(br#""}"#);
            }
            None => {
                let val = operation_to_json(op);
                serde_json::to_writer(&mut *buf, &val).expect("history JSON cannot fail");
            }
        }
    }

    let past = history.past();
    let future = history.future();
    let mut buf = Vec::with_capacity((past.len() + future.len()) * 96 + 32);
    buf.extend_from_slice(br#"{"past":["#);
    for (i, op) in past.iter().enumerate() {
        if i > 0 {
            let _ = buf.write_all(b",");
        }
        write_entry(&mut buf, op, history.past_recipe(i));
    }
    buf.extend_from_slice(br#"],"future":["#);
    for (i, op) in future.iter().enumerate() {
        if i > 0 {
            let _ = buf.write_all(b",");
        }
        write_entry(&mut buf, op, history.future_recipe(i));
    }
    buf.extend_from_slice(b"]}");
    String::from_utf8(buf).expect("serde_json emits valid UTF-8")
}

/// Validates that an operation's captured prior state belongs to the
/// current grid. Applying and reverting on a scratch clone must restore
/// that grid exactly; otherwise undo after Apply could restore values
/// captured from a different source project.
fn validate_operation_base_state(operation: &Operation, grid: &Grid) -> Result<(), String> {
    let mut scratch = grid.clone();
    operation
        .apply(&mut scratch)
        .map_err(|e| format!("operation does not apply to the current grid: {e}"))?;
    operation
        .revert(&mut scratch)
        .map_err(|e| format!("operation cannot be reverted on the current grid: {e}"))?;
    if scratch != *grid {
        return Err(
            "operation's captured prior state does not match the current grid".to_string(),
        );
    }
    Ok(())
}

/// Applies the `past` operations from extracted history JSON to the
/// current grid, appending them to its existing history. Accepts both
/// lightweight replayable recipe JSON (emitted by [`extract_history_json`])
/// and full archive/OPFS `history.json` payloads (including mixed arrays).
/// The `future` branch is deliberately not applied, matching the native
/// `apply_operations` route. Any failure restores the original grid and
/// both history branches before returning the error.
pub fn apply_history_operations(
    json: &str,
    grid: &mut Grid,
    history: &mut History,
) -> Result<usize, String> {
    let maybe_recipe =
        json.contains("\"text_transform\"") || json.contains("\"add_column_transform\"");
    if maybe_recipe {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(json) {
            if let Some(obj) = value.as_object() {
                let past_opt = obj.get("past").and_then(serde_json::Value::as_array);
                let future_opt = obj.get("future").and_then(serde_json::Value::as_array);
                if let (Some(past_arr), Some(future_arr)) = (past_opt, future_opt) {
                    let has_recipe =
                        past_arr.iter().any(is_recipe_op) || future_arr.iter().any(is_recipe_op);
                    if has_recipe {
                        let count = past_arr.len();
                        if count == 0 {
                            return Ok(0);
                        }
                        let all_recipes = past_arr.iter().all(is_recipe_op);
                        if all_recipes {
                            // Fast path: replay recipe ops directly with O(1)
                            // future snapshot and undo-based rollback, avoiding
                            // full 100K-row grid/history clones.
                            let saved_future = history.take_future();
                            let mut applied_steps = 0usize;
                            for entry in past_arr {
                                match apply_recipe_op(entry, grid, history) {
                                    Ok(pushed) => {
                                        if pushed {
                                            applied_steps += 1;
                                        }
                                    }
                                    Err(error) => {
                                        for _ in 0..applied_steps {
                                            history.undo(grid);
                                        }
                                        history.restore_future(saved_future);
                                        return Err(format!(
                                            "operation application failed; no changes kept: {error}"
                                        ));
                                    }
                                }
                            }
                            return Ok(count);
                        }

                        // Mixed array (recipe + archive ops): full rollback safety.
                        let previous_grid = grid.clone();
                        let previous_history = history.clone();
                        for entry in past_arr {
                            if is_recipe_op(entry) {
                                if let Err(error) = apply_recipe_op(entry, grid, history) {
                                    *grid = previous_grid;
                                    *history = previous_history;
                                    return Err(format!(
                                        "operation application failed; no changes kept: {error}"
                                    ));
                                }
                            } else {
                                let single = serde_json::json!({
                                    "past": [entry],
                                    "future": [],
                                })
                                .to_string();
                                let parsed =
                                    match refiners_web::history_json::parse_history(&single, grid) {
                                        Ok(p) => p,
                                        Err(error) => {
                                            *grid = previous_grid;
                                            *history = previous_history;
                                            return Err(error);
                                        }
                                    };
                                for operation in parsed.past {
                                    if let Err(error) =
                                        validate_operation_base_state(&operation, grid)
                                    {
                                        *grid = previous_grid;
                                        *history = previous_history;
                                        return Err(format!(
                                            "operation base-state check failed; no changes kept: {error}"
                                        ));
                                    }
                                    if let Err(error) = history.execute(operation, grid) {
                                        *grid = previous_grid;
                                        *history = previous_history;
                                        return Err(format!(
                                            "operation application failed; no changes kept: {error}"
                                        ));
                                    }
                                }
                            }
                        }
                        return Ok(count);
                    }
                }
            }
        }
    }

    let parsed = refiners_web::history_json::parse_history(json, grid)?;
    let count = parsed.past.len();
    let previous_grid = grid.clone();
    let previous_history = history.clone();
    for operation in parsed.past {
        if let Err(error) = validate_operation_base_state(&operation, grid) {
            *grid = previous_grid;
            *history = previous_history;
            return Err(format!("operation base-state check failed; no changes kept: {error}"));
        }
        if let Err(error) = history.execute(operation, grid) {
            *grid = previous_grid;
            *history = previous_history;
            return Err(format!("operation application failed; no changes kept: {error}"));
        }
    }
    Ok(count)
}

/// Maximum characters of one operation's JSON shown in the "show the
/// code" transparency panel before truncation, so a huge operation
/// (e.g. a mass edit over thousands of rows) cannot flood the UI.
pub const OP_JSON_DISPLAY_MAX_CHARS: usize = 4000;

/// Truncates `text` to at most `max_chars` characters (never splitting
/// a UTF-8 code point), appending a truncation marker when anything
/// was removed. Used by the "show the code" panel for large
/// operation JSON payloads.
pub fn truncate_display(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let truncated: String = text.chars().take(max_chars).collect();
    format!("{truncated} …[truncated]")
}

/// The pretty-printed JSON of the most recent `count` applied
/// operations (most recent first), in exactly the shape
/// [`operation_to_json`] writes — the same per-entry shape the project
/// archive's history.json and the OPFS history save use — each
/// truncated to [`OP_JSON_DISPLAY_MAX_CHARS`] characters. Empty when
/// no operation has been applied (a fresh grid, or after undoing
/// everything).
pub fn recent_operation_json(history: &History, count: usize) -> Vec<String> {
    history
        .past()
        .iter()
        .rev()
        .take(count)
        .map(|op| {
            truncate_display(
                &serde_json::to_string_pretty(&operation_to_json(op))
                    .expect("operation serialization cannot fail"),
                OP_JSON_DISPLAY_MAX_CHARS,
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Export support (used by the Export panel in export_view.rs).
// ---------------------------------------------------------------------------

/// The exporters offered in the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExporterKind {
    Csv,
    Tsv,
    Html,
    Markdown,
    Quarto,
    Sql,
    Json,
    Template,
    Xlsx,
    /// OpenDocument spreadsheet binary export — stored-zip ODS via
    /// refiners-export's hand-rolled writer (upstream #8162 is still
    /// planned, so this follows the XLSX exporter's conventions).
    Ods,
    ProjectArchive,
    /// MARC ISO 2709 binary export — grid rows rebuilt as records via
    /// the `marcrs` crate (the same crate the MARC importer reads with).
    MarcIso2709,
    /// UNIMARC ISO 2709 binary export via marcrs 0.1.1's UNIMARC writer.
    MarcUnimarc,
    /// Aleph sequential text export via marcrs 0.1.1's writer; needs a
    /// `001` column with one to nine digits per row.
    MarcAlephseq,
    /// Facet values/stats of one column as CSV (upstream #560).
    FacetsCsv,
    /// Facet values/stats of one column as JSON (upstream #560).
    FacetsJson,
    /// RDF export (#4518) — via the core `rdf_export` module's
    /// `grid_to_rdf` dispatcher (N-Triples, Turtle, RDF/XML, JSON-LD).
    Rdf,
}

impl ExporterKind {
    /// All exporter kinds, in UI order.
    pub const ALL: [ExporterKind; 17] = [
        ExporterKind::Csv,
        ExporterKind::Tsv,
        ExporterKind::Html,
        ExporterKind::Markdown,
        ExporterKind::Quarto,
        ExporterKind::Sql,
        ExporterKind::Json,
        ExporterKind::Template,
        ExporterKind::Xlsx,
        ExporterKind::Ods,
        ExporterKind::ProjectArchive,
        ExporterKind::MarcIso2709,
        ExporterKind::MarcUnimarc,
        ExporterKind::MarcAlephseq,
        ExporterKind::FacetsCsv,
        ExporterKind::FacetsJson,
        ExporterKind::Rdf,
    ];

    /// Human-readable label (also used as the selector option value).
    pub fn label(self) -> &'static str {
        match self {
            ExporterKind::Csv => "CSV",
            ExporterKind::Tsv => "TSV",
            ExporterKind::Html => "HTML",
            ExporterKind::Markdown => "Markdown",
            ExporterKind::Quarto => "Quarto",
            ExporterKind::Sql => "SQL",
            ExporterKind::Json => "JSON",
            ExporterKind::Template => "Template",
            ExporterKind::Xlsx => "XLSX",
            ExporterKind::Ods => "ODS",
            ExporterKind::ProjectArchive => "Project archive",
            ExporterKind::MarcIso2709 => "MARC (ISO 2709)",
            ExporterKind::MarcUnimarc => "MARC (UNIMARC)",
            ExporterKind::MarcAlephseq => "MARC (Aleph sequential)",
            ExporterKind::FacetsCsv => "Facets CSV",
            ExporterKind::FacetsJson => "Facets JSON",
            ExporterKind::Rdf => "RDF",
        }
    }

    /// File extension used for the download filename.
    pub fn extension(self) -> &'static str {
        match self {
            ExporterKind::Csv => "csv",
            ExporterKind::Tsv => "tsv",
            ExporterKind::Html => "html",
            ExporterKind::Markdown => "md",
            ExporterKind::Quarto => "qmd",
            ExporterKind::Sql => "sql",
            ExporterKind::Json => "json",
            ExporterKind::Template => "txt",
            ExporterKind::Xlsx => "xlsx",
            ExporterKind::Ods => "ods",
            ExporterKind::ProjectArchive => "tar.gz",
            ExporterKind::MarcIso2709 => "mrc",
            ExporterKind::MarcUnimarc => "mrc",
            ExporterKind::MarcAlephseq => "seq",
            ExporterKind::FacetsCsv => "csv",
            ExporterKind::FacetsJson => "json",
            ExporterKind::Rdf => "rdf",
        }
    }

    /// Whether the exporter produces binary output (no text preview).
    pub fn is_binary(self) -> bool {
        matches!(
            self,
            ExporterKind::Xlsx
                | ExporterKind::Ods
                | ExporterKind::ProjectArchive
                | ExporterKind::MarcIso2709
                | ExporterKind::MarcUnimarc
        )
    }

    /// Default download filename, e.g. `refiners-export.csv`. Facet
    /// exports use a distinct name so they never overwrite a grid
    /// export of the same extension.
    pub fn default_filename(self) -> String {
        match self {
            ExporterKind::FacetsCsv => "refine-facets.csv".to_string(),
            ExporterKind::FacetsJson => "refine-facets.json".to_string(),
            // Distinct names so the three MARC formats never overwrite
            // each other's downloads.
            ExporterKind::MarcIso2709 => "refiners-export.mrc".to_string(),
            ExporterKind::MarcUnimarc => "refiners-export-unimarc.mrc".to_string(),
            ExporterKind::MarcAlephseq => "refiners-export.seq".to_string(),
            _ => format!("refiners-export.{}", self.extension()),
        }
    }

    /// Parses a selector option value back into a kind.
    pub fn from_label(label: &str) -> Option<ExporterKind> {
        ExporterKind::ALL
            .iter()
            .copied()
            .find(|k| k.label() == label)
    }

    /// One-line description of the format, shown under the selector and
    /// as the option tooltip in the Export panel.
    pub fn description(self) -> &'static str {
        match self {
            ExporterKind::Csv => {
                "Comma-separated text with a header row; honors the column-selection and date-format fields"
            }
            ExporterKind::Tsv => "Tab-separated text; same options as CSV",
            ExporterKind::Html => "Standalone HTML table page, readable in any browser",
            ExporterKind::Markdown => "GitHub-Flavored Markdown pipe table (.md)",
            ExporterKind::Quarto => "Quarto document (.qmd) with YAML front matter and Markdown table",
            ExporterKind::Sql => {
                "INSERT statements (optionally with CREATE/DROP TABLE) for a SQL database"
            }
            ExporterKind::Json => "Row objects keyed by column name, with recon data when present",
            ExporterKind::Template => "Rendered with a minijinja template over rows/columns/row_count",
            ExporterKind::Xlsx => "Binary Excel workbook (single sheet, named in the options)",
            ExporterKind::Ods => {
                "Binary OpenDocument spreadsheet (single sheet, named in the options)"
            }
            ExporterKind::ProjectArchive => {
                "Binary tar.gz of grid.json + history.json — the full undoable project"
            }
            ExporterKind::MarcIso2709 => {
                "Binary MARC ISO 2709 records — one record per row, for library systems"
            }
            ExporterKind::MarcUnimarc => {
                "Binary UNIMARC records (UTF-8, leader rewritten per the format)"
            }
            ExporterKind::MarcAlephseq => {
                "Aleph sequential text — one line per field, needs a numeric 001 column"
            }
            ExporterKind::FacetsCsv => {
                "Facet values and stats of one column as CSV (text, numeric, judgment, best-score)"
            }
            ExporterKind::FacetsJson => {
                "Facet values and stats of one column as JSON (text, numeric, judgment, best-score)"
            }
            ExporterKind::Rdf => {
                "RDF triples of the grid (N-Triples, Turtle, RDF/XML, JSON-LD)"
            }
        }
    }

    /// Detailed help for the format: what it is for and when to use
    /// it, shown in the Export panel's expandable "About this format"
    /// section. Host-tested (present and distinct for every kind).
    pub fn help_text(self) -> &'static str {
        match self {
            ExporterKind::Csv => {
                "Comma-separated text with a header row — the most widely compatible tabular format. Use it to move data into spreadsheets, databases, or other tools that accept CSV. Honors the column-selection and date-format fields (custom tabular export), so you can export a subset of columns in a chosen order with dates reformatted."
            }
            ExporterKind::Tsv => {
                "Tab-separated text; identical to CSV except the delimiter is a tab, which avoids quoting when values contain commas. Use it when the data contains many commas or a tool expects tab-delimited input. Honors the same column-selection and date-format fields as CSV."
            }
            ExporterKind::Html => {
                "A standalone HTML page rendering the grid as a table, readable in any browser and easy to print or style. Use it for quick human-readable sharing and reports; it is meant for people, not for re-import into another tool."
            }
            ExporterKind::Markdown => {
                "A GitHub-Flavored Markdown pipe table (.md) with pipes, backslashes, and angle brackets escaped and multi-line cells rendered with <br>. Use it for READMEs, docs, issues, and notes."
            }
            ExporterKind::Quarto => {
                "A Quarto Markdown document (.qmd) with YAML front matter (title and format) followed by a GitHub-Flavored Markdown pipe table. Use it directly in Quarto publishing workflows."
            }
            ExporterKind::Sql => {
                "INSERT statements for a SQL database, optionally wrapped in CREATE TABLE and DROP TABLE IF EXISTS (set the table name in the options). Use it to load the grid into a database. Values are emitted as SQL literals — review the generated statements before running them against a production database."
            }
            ExporterKind::Json => {
                "Row objects keyed by column name; cells that carry reconciliation data use a {\"v\": value, \"r\": recon} wrapper so no judgment information is lost. Use it for programmatic consumption by other tools. Binary-free and diff-friendly."
            }
            ExporterKind::Template => {
                "Rendered with a minijinja template you control, over rows (row objects keyed by column name), columns, and row_count. Use it for any custom text output — reports, markup, code generation. Enable HTML output to auto-escape values; the panel validates the template as you type."
            }
            ExporterKind::Xlsx => {
                "A binary Excel workbook with a single sheet (named in the options). Use it when the destination is Excel or another tool that reads .xlsx files. Binary format, so the panel shows no text preview — download and open it in a spreadsheet application."
            }
            ExporterKind::Ods => {
                "A binary OpenDocument spreadsheet with a single sheet (named in the options). Use it when the destination is LibreOffice, Apache OpenOffice, or another tool that reads .ods files — the open-standard counterpart of the XLSX export. Binary format, so the panel shows no text preview — download and open it in a spreadsheet application."
            }
            ExporterKind::ProjectArchive => {
                "A binary tar.gz containing grid.json, history.json, and (when any cell carries data-extension properties) ext_data.json — the full project state including the undo/redo history. Use it for backup and inspection of everything the app knows about the project. Binary format, so there is no text preview."
            }
            ExporterKind::MarcIso2709 => {
                "Binary MARC ISO 2709 — one bibliographic record per grid row, rebuilt from MARC-shaped columns (a three-digit tag before 010 is a control field; NNN$x is a data subfield; other columns are skipped). Use it to move data into library systems that read .mrc files. The leader and indicators are not stored in the grid, so exports synthesize a default leader and blank indicators; repeated values joined at import stay joined unless a repeat separator is set. Binary format, so the panel shows no text preview."
            }
            ExporterKind::MarcUnimarc => {
                "Binary UNIMARC — the same record reconstruction as MARC ISO 2709, written with the UNIMARC writer: always UTF-8, with the leader rewritten for the format (position 09 blank, 22 indicators, 4500 entry map) and the character set declared in 100$a when present. MARC-8 output is refused, as UNIMARC declares ISO 10646/5426 instead. Use it for UNIMARC cataloguing workflows. Binary format, so there is no text preview."
            }
            ExporterKind::MarcAlephseq => {
                "Aleph sequential text — one line per field with a nine-column record number taken from the digits of each row's 001 cell (one to nine digits; rows without one fail the export). Use it for Aleph ILS workflows. Text format, so the panel shows a preview and offers copy-to-clipboard. The leader and indicators are synthesized as in the other MARC formats."
            }
            ExporterKind::FacetsCsv => {
                "The facet values and statistics of one column as a tidy CSV (facet,key,value rows): the text facet's value counts, the numeric facet's stats and histogram buckets, the judgment facet's recon-state counts, and the best-score facet's stats. Use it to analyze a column's distribution in a spreadsheet — pick the column in the options below. Text values are formula-neutralized so the file is safe to open in Excel."
            }
            ExporterKind::FacetsJson => {
                "The same four facets as Facets CSV, as one JSON document (column, text, numeric, judgment, best_score sections). Use it for programmatic analysis of a column's distribution — pick the column in the options below. Undefined statistics (e.g. the mean of an empty numeric facet) serialize as null."
            }
            ExporterKind::Rdf => {
                "The grid as RDF triples (#4518), in the syntax picked below (N-Triples, Turtle, RDF/XML or JSON-LD). Subjects are the key column's cell text under the subject prefix (blank keys become blank nodes), predicates are column names under the predicate prefix, objects are plain string literals; blank and error cells emit no triple. Serializer-level failures (e.g. an invalid prefix IRI in the oxrdf-based syntaxes) surface as export errors in the status line. Pick the syntax and prefixes in the options below."
            }
        }
    }
}

/// Byte threshold above which the Export panel warns about large
/// outputs before they are generated.
pub const EXPORT_SIZE_WARN_BYTES: usize = 10 * 1024 * 1024;

/// Heuristic estimate of an export's output size in bytes, shown in the
/// Export panel before exporting so large outputs surprise no one.
///
/// Sums the display text length of every cell plus a per-format
/// per-cell overhead (quoting, markup, JSON punctuation). Binary
/// formats (XLSX, project archive) are deflate-compressed in practice,
/// so their estimate applies a compression factor plus a fixed
/// container overhead. This is an order-of-magnitude heuristic, not an
/// exact prediction — the status line reports the true size after the
/// export runs.
pub fn estimate_export_size(grid: &Grid, kind: ExporterKind) -> usize {
    estimate_export_size_for_rows(grid, kind, None)
}

/// Returns the approximate Display byte length of `val` without allocating.
fn cell_byte_len(val: &CellValue) -> usize {
    use std::fmt::Write;

    struct CountWriter(usize);
    impl Write for CountWriter {
        fn write_str(&mut self, txt: &str) -> std::fmt::Result {
            self.0 += txt.len();
            Ok(())
        }
    }

    match val {
        CellValue::Null => 0,
        CellValue::String(txt) | CellValue::Date(txt) | CellValue::Error(txt) => txt.len(),
        CellValue::Boolean(b) => if *b { 4 } else { 5 },
        CellValue::Number(n) => {
            let mut w = CountWriter(0);
            let _ = write!(&mut w, "{n}");
            w.0
        }
    }
}

/// Estimates an export over an optional ordered row subset without
/// materializing a temporary grid. Invalid indices are ignored by this
/// heuristic; the actual exporter validates them and reports an error.
pub fn estimate_export_size_for_rows(
    grid: &Grid,
    kind: ExporterKind,
    rows: Option<&[usize]>,
) -> usize {
    let row_count = rows.map_or(grid.len(), |indices| indices.len());
    // Facet exports are bounded by the row count (at most one text
    // facet row per grid row) plus a fixed statistics block, not by
    // the cell text — estimating them like a grid export would
    // overestimate wide grids by the column count.
    if matches!(kind, ExporterKind::FacetsCsv | ExporterKind::FacetsJson) {
        return row_count.saturating_mul(32).saturating_add(1024);
    }
    let mut text_bytes = 0usize;
    match rows {
        Some(indices) => {
            for &index in indices {
                if let Ok(row) = grid.row(index) {
                    for cell in row.cells() {
                        text_bytes += cell_byte_len(cell.value());
                    }
                }
            }
        }
        None => {
            for row in grid.rows() {
                for cell in row.cells() {
                    text_bytes += cell_byte_len(cell.value());
                }
            }
        }
    }
    let cells = row_count.saturating_mul(grid.column_model().len());
    let per_cell_overhead = match kind {
        ExporterKind::Csv | ExporterKind::Tsv => 2,
        ExporterKind::Json => 16,
        ExporterKind::Html => 48,
        ExporterKind::Markdown | ExporterKind::Quarto => 4,
        ExporterKind::Sql => 24,
        ExporterKind::Template => 8,
        ExporterKind::Xlsx | ExporterKind::ProjectArchive => 0,
        // ODS wraps each cell in content.xml markup (~90-100 chars of
        // table:table-cell/text:p elements); the package is a STORED
        // zip, so unlike XLSX there is no compression benefit and the
        // estimate keeps the raw total (see the branch below).
        ExporterKind::Ods => 96,
        // MARC ISO 2709 / UNIMARC add a 12-byte directory entry plus
        // terminators per field; Aleph sequential adds an 18-column
        // line header plus newline per field.
        ExporterKind::MarcIso2709 | ExporterKind::MarcUnimarc => 16,
        ExporterKind::MarcAlephseq => 24,
        // Unreachable: facet kinds return early above.
        ExporterKind::FacetsCsv | ExporterKind::FacetsJson => 0,
        // RDF emits one triple per cell with full predicate/object
        // text — a large per-cell overhead.
        ExporterKind::Rdf => 64,
    };
    let raw = text_bytes.saturating_add(cells.saturating_mul(per_cell_overhead));
    // Only the zip/gzip container formats whose entries are
    // deflate-compressed in practice (XLSX, project archive) shrink;
    // ODS is a stored zip and MARC ISO 2709 / UNIMARC are raw binary
    // (no preview, but no compression either), so they keep the raw
    // estimate.
    if matches!(kind, ExporterKind::Xlsx | ExporterKind::ProjectArchive) {
        // Deflate typically shrinks repetitive tabular text ~3x; add a
        // fixed container overhead (zip local headers, workbook parts).
        raw / 3 + 2048
    } else {
        raw
    }
}

// ---------------------------------------------------------------------------
// Accessibility (a11y) support: WCAG contrast checking and accessible-name
// constants (host-tested). The CSS style constants themselves live in the
// wasm-only app.rs / views.rs / export_view.rs, so the color pairs below
// mirror them — keep both sides in sync when either changes.
// ---------------------------------------------------------------------------

/// WCAG 2.1 AA minimum contrast ratio for normal text.
pub const WCAG_AA_TEXT_CONTRAST: f64 = 4.5;

/// WCAG 2.1 AA minimum contrast ratio for UI components and graphical
/// objects (focus indicators, control boundaries).
pub const WCAG_AA_NON_TEXT_CONTRAST: f64 = 3.0;

// ---------------------------------------------------------------------------
// OPFS quota feedback (#2792): warning threshold and bar colors, shared by
// the status-line quota bar and the Projects panel bar (host-tested).
// ---------------------------------------------------------------------------

/// Usage percentage above which the quota display switches to its
/// warning color (strictly greater — exactly 80% is still normal).
pub const QUOTA_WARN_PERCENT: f64 = 80.0;

/// Quota bar color at normal usage (matches the Projects panel's
/// historical bar color).
pub const QUOTA_BAR_NORMAL: &str = "#4a7ebb";
/// Quota bar color above [`QUOTA_WARN_PERCENT`]. Amber chosen to clear
/// the WCAG AA 3:1 non-text contrast bar against both the white page
/// and the #eee bar track (host-tested).
pub const QUOTA_BAR_WARNING: &str = "#b45309";

/// Whether the quota usage percentage warrants the warning display.
/// Unknown quota (0%) and exactly-at-threshold usage stay normal.
pub fn quota_warning(percent_used: f64) -> bool {
    percent_used > QUOTA_WARN_PERCENT
}

/// The quota bar color for a usage percentage.
pub fn quota_bar_color(percent_used: f64) -> &'static str {
    if quota_warning(percent_used) {
        QUOTA_BAR_WARNING
    } else {
        QUOTA_BAR_NORMAL
    }
}

/// Action named by the aria-label of the project-rename control (the
/// visible text is the project name; the label adds the action so
/// screen readers announce `"Rename project <name>"`, not just a name).
pub const ARIA_RENAME_PROJECT_ACTION: &str = "Rename project";

/// The app's text color pairs as (name, foreground, background) sRGB
/// triples, mirroring the CSS style constants in app.rs / views.rs:
/// STATUS_OK_STYLE, STATUS_ERR_STYLE, HINT_STYLE, the muted (#555)
/// status-line spans, the header (white on #2d3e50), and the grid-cell
/// styles (error, recon-error, null, and the ext-data marker). Every
/// pair is host-tested against [`WCAG_AA_TEXT_CONTRAST`].
pub type Rgb = (u8, u8, u8);
pub type TextColorPair = (&'static str, Rgb, Rgb);

pub const TEXT_COLOR_PAIRS: &[TextColorPair] = &[
    ("status ok", (0x06, 0x7d, 0x06), (0xff, 0xff, 0xff)),
    ("status error", (0xb0, 0x00, 0x20), (0xff, 0xff, 0xff)),
    ("hint text", (0x59, 0x59, 0x5e), (0xff, 0xff, 0xff)),
    ("hint text on surface-alt light", (0x59, 0x59, 0x5e), (0xef, 0xef, 0xf0)),
    ("muted status text", (0x55, 0x55, 0x55), (0xff, 0xff, 0xff)),
    ("header text light", (0x1d, 0x1d, 0x1f), (0xfa, 0xfa, 0xfc)),
    ("header text dark", (0xf5, 0xf5, 0xf7), (0x1c, 0x1c, 0x1e)),
    ("body text light", (0x1d, 0x1d, 0x1f), (0xf2, 0xf2, 0xf7)),
    ("body text dark", (0xf5, 0xf5, 0xf7), (0x1c, 0x1c, 0x1e)),
    ("muted text dark surface-alt", (0xb0, 0xb0, 0xb8), (0x3e, 0x3e, 0x42)),
    ("accent on accent-bg dark", (0x79, 0xc0, 0xff), (0x37, 0x43, 0x4e)),
    ("placeholder dark", (0xa3, 0xb1, 0xc2), (0x3e, 0x3e, 0x42)),
    ("error cell text", (0xb0, 0x00, 0x20), (0xfd, 0xec, 0xea)),
    ("recon error cell text", (0xb0, 0x00, 0x20), (0xf8, 0xd7, 0xda)),
    ("null cell text", (0x66, 0x66, 0x66), (0xff, 0xf8, 0xdc)),
    ("ext data marker", (0x6d, 0x47, 0xb8), (0xff, 0xff, 0xff)),
    ("ext data marker dark", (0xc4, 0xb5, 0xfd), (0x2c, 0x2c, 0x2e)),
    ("null cell text dark", (0xd7, 0xc4, 0x7a), (0x2b, 0x26, 0x15)),
    ("error cell text dark", (0xff, 0x8a, 0x92), (0x3a, 0x1c, 0x20)),
    ("recon error cell text dark", (0xff, 0x8a, 0x92), (0x3a, 0x1c, 0x20)),
    ("body text on recon none dark", (0xe6, 0xed, 0xf3), (0x3a, 0x33, 0x16)),
    ("body text on recon matched dark", (0xe6, 0xed, 0xf3), (0x19, 0x32, 0x21)),
    ("body text on recon new dark", (0xe6, 0xed, 0xf3), (0x18, 0x29, 0x3d)),
    ("body text on focus cell dark", (0xe6, 0xed, 0xf3), (0x4d, 0x3a, 0x1a)),
];

/// Relative luminance of an sRGB color given as 8-bit (r, g, b), per
/// the WCAG 2.x definition (per-channel sRGB linearization, then the
/// 0.2126 / 0.7152 / 0.0722 weights).
pub fn relative_luminance(rgb: (u8, u8, u8)) -> f64 {
    fn channel(c: u8) -> f64 {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(rgb.0) + 0.7152 * channel(rgb.1) + 0.0722 * channel(rgb.2)
}

/// WCAG contrast ratio between two sRGB colors, in 1.0..=21.0
/// (1.0 = identical colors, 21.0 = black on white). Symmetric in its
/// arguments.
pub fn contrast_ratio(foreground: (u8, u8, u8), background: (u8, u8, u8)) -> f64 {
    let l1 = relative_luminance(foreground);
    let l2 = relative_luminance(background);
    let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (lighter + 0.05) / (darker + 0.05)
}

/// A keyboard shortcut the app recognizes (dispatched from the global
/// keydown listener in app.rs; matching logic is host-tested here).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    /// Ctrl+Z — undo the last operation.
    Undo,
    /// Ctrl+Shift+Z or Ctrl+Y — redo.
    Redo,
    /// Ctrl+S — save the session to OPFS.
    Save,
    /// Escape (no modifiers) — cancel the inline project rename.
    Cancel,
}

/// Matches a keydown event's modifiers and key against the app's
/// shortcuts. `key` is the DOM `KeyboardEvent.key` value; letter
/// matching is case-insensitive. Alt-modified combinations are ignored
/// (browser/OS shortcuts win), and Escape only matches without
/// modifiers so it never swallows dialog keys.
pub fn match_shortcut(ctrl: bool, shift: bool, alt: bool, key: &str) -> Option<Shortcut> {
    if alt {
        return None;
    }
    if ctrl {
        return match key.to_ascii_lowercase().as_str() {
            "z" if shift => Some(Shortcut::Redo),
            "z" => Some(Shortcut::Undo),
            "y" => Some(Shortcut::Redo),
            "s" => Some(Shortcut::Save),
            _ => None,
        };
    }
    if !shift && key == "Escape" {
        return Some(Shortcut::Cancel);
    }
    None
}

/// Target-aware shortcut matching for the global keydown listener.
/// Editable controls keep their native Ctrl+Z/Ctrl+Y/Ctrl+S behavior;
/// unmodified Escape still cancels the inline project rename.
pub fn match_shortcut_for_target(
    ctrl: bool,
    shift: bool,
    alt: bool,
    key: &str,
    editable_target: bool,
) -> Option<Shortcut> {
    if editable_target && ctrl {
        return None;
    }
    match_shortcut(ctrl, shift, alt, key)
}

/// UI-side export options, mirroring the per-exporter option structs of
/// `refiners-export` in one target-agnostic value held by a dioxus signal.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportOptions {
    /// Original grid-row indices to export, in the given order.
    /// `None` exports all rows. The UI supplies the complete
    /// filtered/sorted view here, never just the current page.
    pub rows: Option<Vec<usize>>,
    /// CSV/TSV: write the header row of column names.
    pub include_header: bool,
    /// CSV/TSV custom tabular export: comma-separated 0-based column
    /// indices in export order (empty/whitespace = all columns).
    pub csv_columns: String,
    /// CSV/TSV custom tabular export: date-format pattern applied to
    /// `Date` cells (empty = ISO-8601 UTC output). A Java
    /// `SimpleDateFormat` subset: letters `y M d H m s`.
    pub csv_date_format: String,
    /// CSV/TSV custom tabular export (#1494): quote every field, not
    /// just those needing it — master's `quoteAll` ("Always quote
    /// text").
    pub csv_quote_all: bool,
    /// SQL: table name (empty/whitespace falls back to `refiners_export`).
    pub sql_table_name: String,
    /// SQL: emit a CREATE TABLE statement.
    pub sql_include_create: bool,
    /// SQL: emit DROP TABLE IF EXISTS before the CREATE TABLE.
    pub sql_include_drop: bool,
    /// XLSX: worksheet name (empty/whitespace falls back to `Sheet1`).
    pub xlsx_sheet_name: String,
    /// ODS: sheet name (empty/whitespace falls back to `Sheet1`).
    pub ods_sheet_name: String,
    /// Template exporter: render with HTML auto-escaping instead of
    /// plain text.
    pub template_html: bool,
    /// Template exporter: the minijinja template source.
    pub template: String,
    /// Template exporter (#1870): exclude blank values when rendering —
    /// blank cells (null or empty string) are omitted from the row maps
    /// and all-blank rows are dropped from `rows`/`row_count`.
    pub template_skip_blank: bool,
    /// Facet exporters (Facets CSV / Facets JSON): the 0-based index
    /// of the column whose facets are exported. Clamped into the
    /// grid's current width at export time, so a stale index (after
    /// column operations) cannot fail the export.
    pub facet_column: usize,
    /// RDF exporter (#4518): the output syntax (core's `RdfSyntax`:
    /// N-Triples, Turtle, RDF/XML, JSON-LD). Decides the download
    /// filename extension and MIME type; defaults to N-Triples.
    pub rdf_syntax: RdfSyntax,
    /// Facet exporters (#1011): the value-label overlay applied to the
    /// exported column's text facet (labels show in place of raw
    /// values; counts still compute on raw values).
    pub facet_labels: FacetValueLabels,
    /// RDF exporter (#4518): IRI prefix for row subjects. Empty falls
    /// back to the core default.
    pub rdf_subject_prefix: String,
    /// RDF exporter (#4518): IRI prefix for predicates. Empty falls
    /// back to the core default.
    pub rdf_predicate_prefix: String,
    /// MARC ISO 2709 exporter: the output character encoding. Applies
    /// to ISO 2709 only — UNIMARC is always UTF-8 (MARC-8 is refused)
    /// and Aleph sequential is text output.
    pub marc_encoding: MarcEncoding,
    /// MARC exporters: separator that splits a data cell's text back
    /// into repeated subfields. Used verbatim — whitespace is
    /// significant (the importer's default join is `"; "` with a
    /// trailing space) — so only a truly empty field means "keep the
    /// joined text as a single value".
    pub marc_repeat_separator: String,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            rows: None,
            include_header: true,
            csv_columns: String::new(),
            csv_date_format: String::new(),
            csv_quote_all: false,
            sql_table_name: "refiners_export".to_string(),
            sql_include_create: true,
            sql_include_drop: false,
            xlsx_sheet_name: "Sheet1".to_string(),
            ods_sheet_name: "Sheet1".to_string(),
            template_html: false,
            template: EXAMPLE_TEMPLATE.to_string(),
            template_skip_blank: false,
            facet_column: 0,
            rdf_syntax: RdfSyntax::NTriples,
            facet_labels: FacetValueLabels::new(),
            rdf_subject_prefix: "http://example.org/resource/".to_string(),
            rdf_predicate_prefix: "http://example.org/property/".to_string(),
            marc_encoding: MarcEncoding::Auto,
            marc_repeat_separator: String::new(),
        }
    }
}

/// Applies the export panel's row-scope choice without changing any
/// format-specific options. An active filtered/sorted view supplies its
/// full original-index stream; an empty selection remains an explicit
/// empty export rather than falling back to all rows.
pub fn scoped_export_options(
    opts: &ExportOptions,
    view_rows: &[usize],
    filtered: bool,
) -> ExportOptions {
    let mut scoped = opts.clone();
    scoped.rows = if filtered {
        Some(view_rows.to_vec())
    } else {
        None
    };
    scoped
}

/// CSV/TSV custom-tabular settings parsed from [`ExportOptions`]:
/// the column selection and the date-format pattern. Owned values so
/// the wasm UI can hold them in a signal across renders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomTabularSettings {
    /// Column indices in export order; `None` exports all columns in
    /// grid order.
    pub columns: Option<Vec<usize>>,
    /// Date-format pattern for `Date` cells; `None` keeps the default
    /// ISO-8601 UTC output.
    pub date_format: Option<String>,
}

/// Parses the CSV/TSV column-selection text field: a comma-separated
/// list of 0-based column indices in export order. Empty or
/// whitespace-only text selects all columns (`None`); invalid tokens
/// are an error naming the offending token.
pub fn parse_column_selection(text: &str) -> Result<Option<Vec<usize>>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut indices = Vec::new();
    for token in trimmed.split(',') {
        let token = token.trim();
        if token.is_empty() {
            return Err(
                "empty column index in the selection (check for consecutive or trailing commas)"
                    .to_string(),
            );
        }
        let index: usize = token
            .parse()
            .map_err(|_| format!("invalid column index '{token}' (expected a 0-based number)"))?;
        indices.push(index);
    }
    Ok(Some(indices))
}

/// Builds the CSV/TSV custom-tabular settings from the UI options.
/// Empty fields fall back to the exporter defaults (all columns, ISO
/// date output).
pub fn custom_tabular_settings(opts: &ExportOptions) -> Result<CustomTabularSettings, String> {
    let columns = parse_column_selection(&opts.csv_columns)?;
    let date_format = opts.csv_date_format.trim();
    Ok(CustomTabularSettings {
        columns,
        date_format: if date_format.is_empty() {
            None
        } else {
            Some(date_format.to_string())
        },
    })
}

/// Builds the SQL exporter options from the UI options.
///
/// An empty or whitespace-only table name falls back to the
/// `SqlExportOptions` default (`refiners_export`).
pub fn sql_options(opts: &ExportOptions) -> SqlExportOptions<'_> {
    let trimmed = opts.sql_table_name.trim();
    let table_name = if trimmed.is_empty() {
        SqlExportOptions::default().table_name
    } else {
        trimmed.to_string()
    };
    SqlExportOptions {
        table_name,
        include_create_table: opts.sql_include_create,
        include_drop_table: opts.sql_include_drop,
        rows: opts.rows.as_deref(),
    }
}

/// Builds the XLSX exporter options from the UI options.
///
/// An empty or whitespace-only sheet name falls back to the
/// `XlsxExportOptions` default (`Sheet1`).
pub fn xlsx_options(opts: &ExportOptions) -> XlsxExportOptions<'_> {
    let trimmed = opts.xlsx_sheet_name.trim();
    let sheet_name = if trimmed.is_empty() {
        XlsxExportOptions::default().sheet_name
    } else {
        trimmed.to_string()
    };
    XlsxExportOptions {
        include_header: opts.include_header,
        sheet_name,
        rows: opts.rows.as_deref(),
    }
}

/// Builds the ODS exporter options from the UI options.
///
/// An empty or whitespace-only sheet name falls back to the
/// `OdsExportOptions` default (`Sheet1`).
pub fn ods_options(opts: &ExportOptions) -> OdsExportOptions<'_> {
    let trimmed = opts.ods_sheet_name.trim();
    let sheet_name = if trimmed.is_empty() {
        OdsExportOptions::default().sheet_name
    } else {
        trimmed.to_string()
    };
    OdsExportOptions {
        include_header: opts.include_header,
        sheet_name,
        rows: opts.rows.as_deref(),
    }
}

/// MARC ISO 2709 encodings offered in the Export panel, in UI order.
/// (The import panel has its own encoding radios — see
/// `marc_encoding_label` further down — so the export-side names are
/// distinct.)
pub const MARC_EXPORT_ENCODINGS: [MarcEncoding; 3] = [
    MarcEncoding::Auto,
    MarcEncoding::Marc8,
    MarcEncoding::Utf8,
];

/// Human-readable label for a MARC export encoding option (also the
/// radio option value). Capitalization matches the import panel's
/// `marc_encoding_label`.
pub fn marc_export_encoding_label(encoding: MarcEncoding) -> &'static str {
    match encoding {
        MarcEncoding::Auto => "Auto (Leader/09)",
        MarcEncoding::Marc8 => "MARC-8",
        MarcEncoding::Utf8 => "UTF-8",
    }
}

/// Parses a MARC export encoding option label back into an encoding.
pub fn marc_export_encoding_from_label(label: &str) -> Option<MarcEncoding> {
    MARC_EXPORT_ENCODINGS
        .iter()
        .copied()
        .find(|e| marc_export_encoding_label(*e) == label)
}

/// Builds the MARC exporter options from the UI options.
///
/// The repeat separator is used verbatim — whitespace is significant
/// (the importer's default join is `"; "` with a trailing space) — so
/// only a truly empty field means "no splitting".
pub fn marc_export_options(opts: &ExportOptions) -> MarcExportOptions<'_> {
    MarcExportOptions {
        encoding: opts.marc_encoding,
        repeat_separator: if opts.marc_repeat_separator.is_empty() {
            None
        } else {
            Some(opts.marc_repeat_separator.as_str())
        },
        rows: opts.rows.as_deref(),
    }
}

/// Returns a borrowed grid for an all-rows export or an owned subset for
/// exporters that do not accept row indices directly. Row order, repeats,
/// metadata, column model, and rows/records mode are preserved.
pub fn grid_for_export_rows<'a>(
    grid: &'a Grid,
    rows: Option<&[usize]>,
) -> Result<Cow<'a, Grid>, String> {
    let Some(indices) = rows else {
        return Ok(Cow::Borrowed(grid));
    };
    let selected = indices
        .iter()
        .map(|&index| {
            grid.row(index)
                .cloned()
                .map_err(|e| format!("invalid export row {index}: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut subset = Grid::with_rows(grid.column_model().clone(), selected)
        .map_err(|e| e.to_string())?;
    subset.set_mode(grid.mode());
    Ok(Cow::Owned(subset))
}

/// Runs the selected exporter over all rows or the ordered original-row
/// subset in `opts.rows`, returning the exported bytes or an error.
///
/// Text exporters return their UTF-8 output as bytes; the binary
/// exporters (XLSX, project archive) return the raw file bytes. Project
/// archives require all rows so their grid indices and full `history`
/// remain consistent. CSV/TSV go through
/// the custom tabular exporter, so the column-selection and
/// date-format fields of `opts` apply to them (empty fields reproduce
/// the plain `refiners_export::export_csv` output).
pub fn run_export(
    kind: ExporterKind,
    grid: &Grid,
    history: &History,
    opts: &ExportOptions,
) -> Result<Vec<u8>, String> {
    let rows = opts.rows.as_deref();
    match kind {
        ExporterKind::Csv | ExporterKind::Tsv => {
            let delimiter = if kind == ExporterKind::Csv {
                b','
            } else {
                b'\t'
            };
            let settings = custom_tabular_settings(opts)?;
            let custom = CustomTabularExportOptions {
                delimiter,
                include_header: opts.include_header,
                sanitize_formulas: true,
                rows,
                columns: settings.columns.as_deref(),
                date_format: settings.date_format.as_deref(),
                quote_all: opts.csv_quote_all,
            };
            export_custom_tabular(grid, &custom)
                .map(String::into_bytes)
                .map_err(|e| e.to_string())
        }
        ExporterKind::Html => Ok(export_html(grid, rows).into_bytes()),
        ExporterKind::Markdown => export_markdown(grid, rows)
            .map(String::into_bytes)
            .map_err(|e| e.to_string()),
        ExporterKind::Quarto => export_quarto(
            grid,
            &QuartoExportOptions {
                rows,
                ..QuartoExportOptions::default()
            },
        )
        .map(String::into_bytes)
        .map_err(|e| e.to_string()),
        ExporterKind::Sql => export_sql(grid, &sql_options(opts))
            .map(String::into_bytes)
            .map_err(|e| e.to_string()),
        ExporterKind::Json => export_json(grid, rows)
            .map(String::into_bytes)
            .map_err(|e| e.to_string()),
        ExporterKind::Template => export_template(
            grid,
            &TemplateExportOptions {
                template: opts.template.as_str(),
                rows,
                html: opts.template_html,
                skip_blank: opts.template_skip_blank,
            },
        )
        .map(String::into_bytes)
        .map_err(|e| e.to_string()),
        ExporterKind::Xlsx => {
            export_xlsx(grid, &xlsx_options(opts)).map_err(|e| e.to_string())
        }
        ExporterKind::Ods => {
            export_ods(grid, &ods_options(opts)).map_err(|e| e.to_string())
        }
        ExporterKind::ProjectArchive => {
            if rows.is_some() {
                return Err(
                    "project archives require all rows so grid indices and full history stay consistent; clear filtered/sorted export scope for this format"
                        .to_string(),
                );
            }
            export_project_archive(grid, history, None).map_err(|e| e.to_string())
        }
        ExporterKind::MarcIso2709 | ExporterKind::MarcUnimarc | ExporterKind::MarcAlephseq => {
            let marc_opts = marc_export_options(opts);
            match kind {
                ExporterKind::MarcIso2709 => {
                    export_marc_iso2709(grid, &marc_opts).map_err(|e| e.to_string())
                }
                ExporterKind::MarcUnimarc => {
                    export_marc_unimarc(grid, &marc_opts).map_err(|e| e.to_string())
                }
                _ => export_marc_alephseq(grid, &marc_opts)
                    .map(String::into_bytes)
                    .map_err(|e| e.to_string()),
            }
        }
        ExporterKind::FacetsCsv | ExporterKind::FacetsJson => {
            // Facet summaries have no row-selection parameter, so apply
            // the same validated subset grid used by RDF and DuckDB.
            // Value labels still overlay the selected facet column.
            let export_grid = grid_for_export_rows(grid, rows)?;
            // Clamp the stored column index into the grid's current
            // width: the option survives grid changes (column
            // operations), and a stale index must not fail the export.
            let col = clamp_column_index(opts.facet_column, grid.column_model().len());
            let result = if kind == ExporterKind::FacetsCsv {
                export_facets_csv_with_labels(export_grid.as_ref(), col, &opts.facet_labels)
            } else {
                export_facets_json_with_labels(export_grid.as_ref(), col, &opts.facet_labels)
            };
            result.map(String::into_bytes).map_err(|e| e.to_string())
        }
        ExporterKind::Rdf => {
            // #4518: dispatch to core's grid_to_rdf with the chosen
            // syntax (N-Triples default; Turtle, RDF/XML and JSON-LD
            // via the oxrdf-family serializers). Serializer failures
            // (e.g. an invalid prefix IRI) surface as export errors.
            let defaults = refiners_core::rdf_export::RdfExportOptions::default();
            let options = refiners_core::rdf_export::RdfExportOptions {
                subject_prefix: if opts.rdf_subject_prefix.trim().is_empty() {
                    defaults.subject_prefix
                } else {
                    opts.rdf_subject_prefix.clone()
                },
                predicate_prefix: if opts.rdf_predicate_prefix.trim().is_empty() {
                    defaults.predicate_prefix
                } else {
                    opts.rdf_predicate_prefix.clone()
                },
            };
            let export_grid = grid_for_export_rows(grid, rows)?;
            refiners_core::rdf_export::grid_to_rdf(export_grid.as_ref(), &options, opts.rdf_syntax)
                .map(String::into_bytes)
                .map_err(|e| e.to_string())
        }
    }
}

/// Validates a minijinja template source for the templating exporter
/// without rendering it (parse-level: size cap, syntax, unclosed
/// tags), so the export panel can give live feedback while typing.
/// Unknown filters and undefined variables still surface as render
/// errors on export — see `refiners_export::validate_template`.
pub fn validate_template_source(source: &str) -> Result<(), String> {
    validate_template(source).map_err(|e| e.to_string())
}

/// Maximum number of characters shown in the export preview.
pub const PREVIEW_MAX_CHARS: usize = 2000;

/// Truncates `output` to at most [`PREVIEW_MAX_CHARS`] characters
/// (char-boundary safe) for the preview textarea, appending a marker when
/// truncated.
pub fn preview_text(output: &str) -> String {
    let mut chars = output.chars();
    let prefix: String = chars.by_ref().take(PREVIEW_MAX_CHARS).collect();
    if chars.next().is_some() {
        format!("{prefix}\n… (preview truncated at {PREVIEW_MAX_CHARS} chars)")
    } else {
        prefix
    }
}

/// Builds the preview-pane text for an export result. Text exporters
/// show the (truncated) output; binary exporters show a placeholder
/// with the byte count, since raw `.xlsx`/`.tar.gz` bytes are not
/// meaningful as text.
pub fn preview_export(kind: ExporterKind, output: &[u8]) -> String {
    if kind.is_binary() {
        format!(
            "[binary {} export — {} bytes; no text preview]",
            kind.label(),
            output.len()
        )
    } else {
        // Bound lossy UTF-8 scanning to at most 4 bytes per preview char so
        // downloading a multi-megabyte CSV/TSV/HTML never decodes the full buffer.
        let max_bytes = PREVIEW_MAX_CHARS.saturating_mul(4);
        if output.len() <= max_bytes {
            preview_text(&String::from_utf8_lossy(output))
        } else {
            let mut end = max_bytes;
            while end > 0 && (output[end] & 0b1100_0000) == 0b1000_0000 {
                end -= 1;
            }
            let prv = preview_text(&String::from_utf8_lossy(&output[..end]));
            if prv.ends_with(&format!("truncated at {PREVIEW_MAX_CHARS} chars)")) {
                prv
            } else {
                format!("{prv}\n… (preview truncated at {PREVIEW_MAX_CHARS} chars)")
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Long-operation progress (#4236, #7318): app-layer rendering state.
// The core progress callback lands separately (coordination item); this
// is the display side — a status-line bar plus text, with elapsed time
// and an estimated remaining time when a total is known (#7318).
// ---------------------------------------------------------------------------

/// Progress of a long-running operation, rendered in the status line.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgressState {
    /// Completed work units.
    pub done: usize,
    /// Total work units; 0 means the total is unknown (indeterminate).
    pub total: usize,
    /// Short operation label, e.g. `"importing"`.
    pub label: String,
    /// Elapsed wall-clock time in milliseconds since the operation
    /// started. 0.0 means no timing information is available (the
    /// display then omits the duration/ETA suffix). The app layer
    /// fills this from its own clock — the core `Progress` callback
    /// carries no timestamps.
    pub elapsed_ms: f64,
}

/// Formats a duration in milliseconds for the status line: `450ms`,
/// `1.2s`, `3m04s`, `1h05m`. Non-finite or negative input renders as
/// `0ms`.
pub fn format_duration(ms: f64) -> String {
    if !ms.is_finite() || ms <= 0.0 {
        return "0ms".to_string();
    }
    if ms < 1000.0 {
        format!("{:.0}ms", ms)
    } else if ms < 60_000.0 {
        format!("{:.1}s", ms / 1000.0)
    } else if ms < 3_600_000.0 {
        let total_secs = (ms / 1000.0) as u64;
        format!("{}m{:02}s", total_secs / 60, total_secs % 60)
    } else {
        let total_mins = (ms / 60_000.0) as u64;
        format!("{}h{:02}m", total_mins / 60, total_mins % 60)
    }
}

/// Estimated remaining time in milliseconds for a progress state,
/// assuming a constant rate: `elapsed / done * (total - done)`.
///
/// Returns `None` when no estimate is meaningful: the total is unknown
/// (0), nothing has completed yet (no rate), the elapsed time is
/// non-positive or non-finite, or the elapsed time is 0. A completed
/// operation (done >= total) estimates 0.
pub fn estimate_remaining_ms(done: usize, total: usize, elapsed_ms: f64) -> Option<f64> {
    if total == 0 || done == 0 || !elapsed_ms.is_finite() || elapsed_ms <= 0.0 {
        return None;
    }
    let done = done.min(total);
    if done >= total {
        return Some(0.0);
    }
    Some(elapsed_ms * (total - done) as f64 / done as f64)
}

impl ProgressState {
    /// Completion percentage in 0.0..=100.0. An unknown total (0)
    /// yields 0; `done` is clamped to `total`.
    pub fn percent(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            (self.done.min(self.total) as f64 / self.total as f64) * 100.0
        }
    }

    /// Estimated remaining time (#7318); see
    /// [`estimate_remaining_ms`].
    pub fn eta_ms(&self) -> Option<f64> {
        estimate_remaining_ms(self.done, self.total, self.elapsed_ms)
    }

    /// Status-line text, e.g. `importing: 3/10 (30%)`, or
    /// `importing: 3 done` when the total is unknown. When
    /// `elapsed_ms` is positive, a duration suffix is appended:
    /// ` — elapsed 1.2s`, plus `, ~3.4s left` when an ETA is
    /// computable (#7318).
    pub fn display_text(&self) -> String {
        let base = if self.total == 0 {
            format!("{}: {} done", self.label, self.done)
        } else {
            format!(
                "{}: {}/{} ({:.0}%)",
                self.label,
                self.done,
                self.total,
                self.percent()
            )
        };
        if self.elapsed_ms > 0.0 && self.elapsed_ms.is_finite() {
            let mut text = format!("{base} — elapsed {}", format_duration(self.elapsed_ms));
            if let Some(eta) = self.eta_ms() {
                text.push_str(&format!(", ~{} left", format_duration(eta)));
            }
            text
        } else {
            base
        }
    }
}

// ---------------------------------------------------------------------------
// DuckDB persistence panel (#DuckDB read-write milestone): host-testable
// helpers for the storage-format toggle's settings persistence and the
// project listing display. The button truth tables and listing
// recognition live in crate::duckdb::persistence; the
// OPFS iteration and settings document live in refiners_web::projects.
// ---------------------------------------------------------------------------

/// The settings-document key holding the storage-format toggle.
pub const STORAGE_FORMAT_SETTING_KEY: &str = "storage_format";

/// Parses a persisted settings value into the storage-format toggle
/// state. Missing or unknown values fall back to [`StorageFormat::Json`]
/// (the canonical default), so an older or hand-edited settings document
/// can never put the app in an invalid state.
pub fn storage_format_from_settings(value: Option<&str>) -> StorageFormat {
    value
        .and_then(StorageFormat::parse)
        .unwrap_or(StorageFormat::Json)
}

/// One-line display of a project listing entry (both storage formats):
/// name, humanized size, save time and the format tag. Rich formatting
/// stays app-side per the dependency ruling (app→web only).
pub fn format_listing_entry(entry: &ProjectListingEntry) -> String {
    format!(
        "{} — {}, saved {} [{}]",
        entry.name,
        refiners_web::quota::format_bytes(entry.size_bytes),
        refiners_web::projects::format_saved_at(entry.saved_at_ms),
        entry.format.as_str()
    )
}

/// Preview of the DuckDB-accelerated CSV/TSV export file name (#985):
/// base name + format extension + compression suffix, validated exactly
/// like the executor (`crate::duckdb::csv_download_file_name`), so the
/// export panel can show the name live before downloading.
pub fn duckdb_csv_file_name(
    base: &str,
    delimiter: crate::duckdb::CsvDelimiter,
    compression: crate::duckdb::CsvCompression,
) -> Result<String, String> {
    crate::duckdb::csv_download_file_name(base, delimiter, compression)
        .map_err(|e| e.to_string())
}

/// Preview of the DuckDB-accelerated JSON export file name: base name +
/// layout extension (`.ndjson` / `.json`) + compression suffix,
/// validated exactly like the executor
/// (`crate::duckdb::json_download_file_name`).
pub fn duckdb_json_file_name(
    base: &str,
    layout: crate::duckdb::JsonLayout,
    compression: crate::duckdb::ExportCompression,
) -> Result<String, String> {
    crate::duckdb::json_download_file_name(base, layout, compression).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// View settings across sessions (#292): beyond-parity extension — the
// app persists UI view state (active facet column, rows/records mode)
// in the OPFS settings document so a reload restores the view. Panels
// in this UI are always visible (no open/closed state to persist).
// OpenRefine master persists engine/facet configuration per project
// server-side; this is the browser-local equivalent for the shell.
// ---------------------------------------------------------------------------

/// Settings key for the active facet column index.
pub const VIEW_FACET_COLUMN_KEY: &str = "view.facet_column";
/// Settings key for the grid mode ("rows" / "records").
pub const VIEW_MODE_KEY: &str = "view.mode";

/// Orthogonal presentation choice for the browser shell. This does not
/// change the grid mode, persona, module registry, or operation history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PresentationMode {
    /// Grid-centric presentation with column menus and facet filtering.
    #[default]
    OpenRefine,
    /// The original module-panel arrangement.
    Modular,
}

impl PresentationMode {
    pub const ALL: [Self; 2] = [Self::OpenRefine, Self::Modular];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenRefine => "openrefine",
            Self::Modular => "modular",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenRefine => "Column-menu",
            Self::Modular => "Modular",
        }
    }
}

/// Settings key for the independent presentation choice.
pub const PRESENTATION_MODE_KEY: &str = "presentation.mode";

/// Restores the presentation choice. An entirely empty settings document
/// represents a new session and defaults to OpenRefine; an existing
/// document without this key retains the original Modular presentation.
pub fn presentation_mode_from_settings(
    settings: &BTreeMap<String, String>,
) -> PresentationMode {
    match settings.get(PRESENTATION_MODE_KEY).map(String::as_str) {
        Some("openrefine") => PresentationMode::OpenRefine,
        Some("modular") => PresentationMode::Modular,
        _ if settings.is_empty() => PresentationMode::OpenRefine,
        _ => PresentationMode::Modular,
    }
}

/// Merges one queued settings update without disturbing unrelated keys.
/// The app worker calls this in channel order for each read-modify-write.
pub fn merge_settings_entries(
    settings: &mut BTreeMap<String, String>,
    entries: BTreeMap<String, String>,
) {
    for (key, value) in entries {
        settings.insert(key, value);
    }
}

/// Returns whether a settings key changed since a mount-time snapshot.
pub fn settings_key_changed(
    mount_revisions: &BTreeMap<String, u64>,
    current_revisions: &BTreeMap<String, u64>,
    key: &str,
) -> bool {
    mount_revisions.get(key) != current_revisions.get(key)
}

/// Increments the revision of every key in one queued settings update.
pub fn bump_settings_revisions(
    revisions: &mut BTreeMap<String, u64>,
    entries: &BTreeMap<String, String>,
) {
    for key in entries.keys() {
        *revisions.entry(key.clone()).or_insert(0) += 1;
    }
}

/// Actions exposed by an OpenRefine-style column header menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnAction {
    TextFacet,
    TextFilter,
    Transform,
    CommonTransform(CommonTransform),
    Cluster,
    ColumnOps,
    SortAscending,
    SortDescending,
    ClearSort,
    Reconcile,
    Protect,
    Sql,
}

/// The settings representation of a grid mode.
pub fn mode_settings_value(mode: GridMode) -> &'static str {
    match mode {
        GridMode::Rows => "rows",
        GridMode::Records => "records",
    }
}

/// Parses a persisted mode; missing or unknown values fall back to
/// [`GridMode::Rows`] (the default).
pub fn mode_from_settings(value: Option<&str>) -> GridMode {
    match value {
        Some("records") => GridMode::Records,
        _ => GridMode::Rows,
    }
}

/// Parses a persisted facet column index; missing or invalid values
/// fall back to 0 (the caller clamps into the grid's width).
pub fn facet_column_from_settings(value: Option<&str>) -> usize {
    value
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0)
}

/// The MIME type for a downloaded export of `kind`, set on the Blob so
/// the browser and downstream tools recognize the payload. Template
/// output is typed `text/plain` regardless of the HTML-option (the
/// option changes escaping, not the payload's guaranteed type); RDF is
/// typed for N-Triples (Turtle exports fail before download).
pub fn export_mime_type(kind: ExporterKind) -> &'static str {
    match kind {
        ExporterKind::Csv | ExporterKind::FacetsCsv => "text/csv",
        ExporterKind::Tsv => "text/tab-separated-values",
        ExporterKind::Html => "text/html",
        ExporterKind::Markdown | ExporterKind::Quarto => "text/markdown",
        ExporterKind::Sql => "application/sql",
        ExporterKind::Json | ExporterKind::FacetsJson => "application/json",
        ExporterKind::Template => "text/plain",
        ExporterKind::Xlsx => {
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        }
        ExporterKind::Ods => "application/vnd.oasis.opendocument.spreadsheet",
        ExporterKind::ProjectArchive => "application/gzip",
        // RFC 2220 registers application/marc for MARC 21 binary
        // interchange; UNIMARC shares the container.
        ExporterKind::MarcIso2709 | ExporterKind::MarcUnimarc => "application/marc",
        ExporterKind::MarcAlephseq => "text/plain",
        ExporterKind::Rdf => "application/n-triples",
    }
}

// ---------------------------------------------------------------------------
// Saved export templates (#468): beyond-parity extension — OpenRefine
// master has no multi-template save/load, so this is a documented
// extension. Templates persist in the OPFS `export_templates.json`
// sidecar (refiners_web::projects); this section holds the app-side name
// validation. Budgets mirror the sidecar's.
// ---------------------------------------------------------------------------

/// Maximum byte length of a saved template name (mirrors
/// `refiners_web::projects::MAX_TEMPLATE_NAME_BYTES`).
pub const MAX_TEMPLATE_NAME_BYTES: usize = 64;

/// Validates and normalizes a saved-template name: trims surrounding
/// whitespace, rejects empty names, names over
/// [`MAX_TEMPLATE_NAME_BYTES`] bytes, and names containing control
/// characters. Returns the normalized name.
pub fn validate_template_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("template name must not be empty".to_string());
    }
    if trimmed.len() > MAX_TEMPLATE_NAME_BYTES {
        return Err(format!(
            "template name is {} bytes, exceeding the {MAX_TEMPLATE_NAME_BYTES}-byte budget",
            trimmed.len()
        ));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("template name must not contain control characters".to_string());
    }
    Ok(trimmed.to_string())
}

// ---------------------------------------------------------------------------
// DuckDB-accelerated export families (#985 + Parquet): the panel offers
// three families — CSV/TSV, JSON/NDJSON and Parquet — sharing the base
// name input. CSV/JSON share the whole-file compression codecs
// (CsvCompression); Parquet carries its own column-chunk codec
// (ParquetCompression, engine default snappy, no file-name suffix).
// ---------------------------------------------------------------------------

/// The DuckDB-accelerated export family chosen in the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuckDbExportFamily {
    /// Comma/tab-delimited text with optional whole-file compression.
    Csv,
    /// JSON array or newline-delimited JSON with optional whole-file
    /// compression.
    Json,
    /// Parquet with an explicit column-chunk codec.
    Parquet,
}

impl DuckDbExportFamily {
    /// Every family, in panel order.
    pub const ALL: [DuckDbExportFamily; 3] = [
        DuckDbExportFamily::Csv,
        DuckDbExportFamily::Json,
        DuckDbExportFamily::Parquet,
    ];

    /// The radio label.
    pub fn label(&self) -> &'static str {
        match self {
            DuckDbExportFamily::Csv => "CSV/TSV",
            DuckDbExportFamily::Json => "JSON",
            DuckDbExportFamily::Parquet => "Parquet",
        }
    }

    /// The settings representation (round-trips
    /// [`DuckDbExportFamily::parse`]).
    pub fn as_str(&self) -> &'static str {
        match self {
            DuckDbExportFamily::Csv => "csv",
            DuckDbExportFamily::Json => "json",
            DuckDbExportFamily::Parquet => "parquet",
        }
    }

    /// Parses the settings representation.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "csv" => Some(DuckDbExportFamily::Csv),
            "json" => Some(DuckDbExportFamily::Json),
            "parquet" => Some(DuckDbExportFamily::Parquet),
            _ => None,
        }
    }
}

/// Preview of the DuckDB-accelerated Parquet export file name: base
/// name + `.parquet`, with **no codec suffix** (Parquet compression is
/// internal to the file — see `duckdb::parquet_compression`).
pub fn duckdb_parquet_file_name(base: &str) -> Result<String, String> {
    crate::duckdb::parquet_download_file_name(base).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Engine-path JSON import (the `duckdb::json_import` module + the import
// router): the import UI routes large browser JSON files through the
// engine (`read_json_auto`) and everything else through the Rust
// importer, per `duckdb::route_import`. This section holds the
// app-side planning helpers: the OPFS/VFS upload plan, the two
// constant-table SELECTs, and the key extraction that feeds
// `json_import_mapped`.
// ---------------------------------------------------------------------------

/// The app-side plan for an engine-path JSON import: where the upload
/// lands in OPFS and the worker VFS, and the constant staging/mapped
/// table names the flow uses.
pub struct JsonEngineImportPlan {
    /// Root-level OPFS file name for the upload (dot-prefixed so it
    /// never lists as a project).
    pub opfs_name: String,
    /// Worker-VFS path the engine reads.
    pub vfs_path: String,
    /// Staging table holding the raw engine-schema import (used to
    /// learn the JSON keys).
    pub stage_table: String,
    /// Mapped table holding the analytics `c{i}`/`c{i}__num` schema
    /// the grid is reconstructed from.
    pub mapped_table: String,
    /// The format guard suggested by the file extension (`.ndjson` →
    /// newline-delimited, everything else → auto-detect).
    pub suggested_format: crate::duckdb::JsonReadFormat,
}

/// Builds the engine-path import plan for an uploaded file name.
/// All names are app constants; only the format suggestion depends on
/// the input.
pub fn json_engine_import_plan(file_name: &str) -> JsonEngineImportPlan {
    let lower = file_name.to_lowercase();
    let suggested_format = if lower.ends_with(".ndjson") {
        crate::duckdb::JsonReadFormat::NewlineDelimited
    } else {
        crate::duckdb::JsonReadFormat::Auto
    };
    JsonEngineImportPlan {
        opfs_name: ".json-import-upload.json".to_string(),
        vfs_path: "/json-import-upload.json".to_string(),
        stage_table: "refine_json_stage".to_string(),
        mapped_table: "refine_json_import".to_string(),
        suggested_format,
    }
}

/// Validates a constant table name for the hand-built SELECTs (no
/// user input ever reaches these, but the helpers stay total).
fn validate_constant_table(table: &str) -> Result<(), String> {
    if table.is_empty() {
        return Err("table name is empty".to_string());
    }
    if table.contains('\0') || table.contains('"') {
        return Err("table name contains a NUL byte or double quote".to_string());
    }
    Ok(())
}

/// The probe SELECT that reads one row of the staging table so the
/// app can learn the JSON keys (engine-inferred column names).
pub fn json_engine_probe_sql(stage_table: &str) -> Result<String, String> {
    validate_constant_table(stage_table)?;
    Ok(format!("SELECT * FROM \"{stage_table}\" LIMIT 1"))
}

/// The SELECT that reads every row of the mapped table for grid
/// reconstruction.
pub fn json_engine_select_sql(mapped_table: &str) -> Result<String, String> {
    validate_constant_table(mapped_table)?;
    Ok(format!("SELECT * FROM \"{mapped_table}\""))
}

/// Extracts the JSON keys (column names, in object order) from a
/// one-row probe result: the glue returns result rows as a JSON array
/// of objects keyed by column name, so the first row's keys are the
/// imported columns. Key order follows the document order (refiners-app
/// parses JSON with serde_json's `preserve_order` feature), so
/// engine-path imports keep the file's column order.
pub fn extract_json_keys(rows_json: &str) -> Result<Vec<String>, String> {
    if rows_json.len() > MAX_SAMPLE_JSON_BYTES {
        return Err(format!(
            "probe result is {} bytes, exceeding the {MAX_SAMPLE_JSON_BYTES}-byte budget",
            rows_json.len()
        ));
    }
    let value: serde_json::Value = serde_json::from_str(rows_json)
        .map_err(|e| format!("probe result: invalid JSON: {e}"))?;
    let rows = value
        .as_array()
        .ok_or_else(|| "probe result: expected a JSON array of rows".to_string())?;
    let first = rows
        .first()
        .ok_or_else(|| "probe result has no rows (the file imported zero rows)".to_string())?;
    let obj = first
        .as_object()
        .ok_or_else(|| "probe result row 0 is not a JSON object".to_string())?;
    if obj.is_empty() {
        return Err("probe result row 0 has no keys (no columns to import)".to_string());
    }
    Ok(obj.keys().cloned().collect())
}

/// Maps the UI's import format kind to the router's file format
/// (`duckdb::route_import` input). Formats without an engine import
/// path map to variants the router always sends to the Rust importer.
pub fn import_file_format(kind: ImportFormatKind) -> crate::duckdb::ImportFileFormat {
    use crate::duckdb::ImportFileFormat;
    match kind {
        ImportFormatKind::Csv => ImportFileFormat::Csv,
        ImportFormatKind::Tsv => ImportFileFormat::Tsv,
        ImportFormatKind::Json => ImportFileFormat::Json,
        ImportFormatKind::Ndjson => ImportFileFormat::Json,
        ImportFormatKind::Xml => ImportFileFormat::Xml,
        ImportFormatKind::RdfTurtle => ImportFileFormat::Other,
        ImportFormatKind::FixedWidth => ImportFileFormat::Other,
        ImportFormatKind::Sql => ImportFileFormat::Other,
        ImportFormatKind::PcAxis => ImportFileFormat::Other,
        ImportFormatKind::Wikitext => ImportFileFormat::Other,
        ImportFormatKind::Marc => ImportFileFormat::Marc,
        ImportFormatKind::Orcid => ImportFileFormat::Other,
        ImportFormatKind::Spreadsheet => ImportFileFormat::Excel,
        ImportFormatKind::Archive => ImportFileFormat::Other,
        ImportFormatKind::Zstd => ImportFileFormat::Other,
        ImportFormatKind::Parquet => ImportFileFormat::Other,
        ImportFormatKind::Unknown => ImportFileFormat::Other,
    }
}

/// The byte size the import router should see for the current import
/// buffer: the picked file's raw byte length when a file was picked
/// (`import_file_bytes`), otherwise the text buffer's length (pasted
/// content). Using the raw file size keeps the router's 8 MiB decision
/// faithful to the actual file — the lossy text view can differ in
/// length for non-UTF-8 input. Pure and host-tested; the route hint and
/// the import handler both call this so they never disagree.
pub fn import_size_bytes(file_bytes: &[u8], buffer: &str) -> u64 {
    if file_bytes.is_empty() {
        buffer.len() as u64
    } else {
        file_bytes.len() as u64
    }
}

/// Resolves the effective import path. Default large imports retain the
/// engine route; core-only options or any preview attempt force Rust so
/// the hint, preview, replace and append cannot disagree about semantics.
pub fn effective_import_path(
    config: &ImportConfig,
    size_bytes: u64,
    preview_used: bool,
) -> crate::duckdb::ImportPath {
    if preview_used || config.requires_rust() {
        crate::duckdb::ImportPath::Rust
    } else {
        crate::duckdb::route_import(
            import_file_format(config.format),
            size_bytes,
            crate::duckdb::ImportSourceKind::Browser,
        )
    }
}

/// Routing hint for the complete import configuration.
pub fn import_config_route_hint(
    config: &ImportConfig,
    size_bytes: u64,
    duckdb_available: bool,
    preview_used: bool,
) -> String {
    if config.format == ImportFormatKind::Parquet {
        return if duckdb_available {
            "routing: DuckDB engine path (read_parquet via OPFS/VFS — requires DuckDB)".to_string()
        } else {
            "routing: unavailable (initialize DuckDB in the Projects panel to import .parquet files)"
                .to_string()
        };
    }
    if !matches!(
        config.format,
        ImportFormatKind::Json | ImportFormatKind::Csv | ImportFormatKind::Tsv
    ) {
        return String::new();
    }
    let forced_rust = preview_used || config.requires_rust();
    match effective_import_path(config, size_bytes, preview_used) {
        crate::duckdb::ImportPath::Engine if duckdb_available => format!(
            "routing: DuckDB engine path (file ≥ {} bytes — parse pushdown; engine type inference applies)",
            crate::duckdb::ENGINE_IMPORT_MIN_BYTES
        ),
        crate::duckdb::ImportPath::Engine => {
            "routing: Rust importer (DuckDB is not initialized)".to_string()
        }
        crate::duckdb::ImportPath::Rust if forced_rust => {
            "routing: Rust importer (configured options or preview; parity semantics, enforced budgets)".to_string()
        }
        crate::duckdb::ImportPath::Rust => {
            "routing: Rust importer (parity semantics, enforced budgets)".to_string()
        }
    }
}

/// The routing hint shown under the import format selector: which
/// path [`crate::duckdb::route_import`] the current buffer would take.
/// Empty for formats without a wired engine import path in the UI
/// (JSON, CSV and TSV have one; MARC and everything else always use
/// the Rust importer).
pub fn import_route_hint(
    kind: ImportFormatKind,
    size_bytes: u64,
    duckdb_available: bool,
) -> String {
    import_config_route_hint(
        &ImportConfig {
            format: kind,
            ..ImportConfig::default()
        },
        size_bytes,
        duckdb_available,
        false,
    )
}

// ---------------------------------------------------------------------------
// MARC import (#794/#3006, `refiners_core::import_marc`): the UI
// reads the file BYTES and calls the importer directly — binary ISO
// 2709 never flows through the text pipeline. .marcxml/.marcjson are
// text serializations but share the same byte entry point (the core
// importer validates UTF-8 itself). This section holds the app-side
// option building and the byte-entry wrapper.
// ---------------------------------------------------------------------------

/// The MARC serialization for a file name: `.marcxml` → MARCXML,
/// `.marcjson` → MARC-in-JSON, everything else (`.mrc`/`.marc` or an
/// unknown name) → binary ISO 2709.
pub fn marc_format_for_file(file_name: &str) -> refiners_core::MarcFormat {
    let lower = file_name.to_lowercase();
    if lower.ends_with(".marcxml") {
        refiners_core::MarcFormat::MarcXml
    } else if lower.ends_with(".marcjson") {
        refiners_core::MarcFormat::MarcJson
    } else {
        refiners_core::MarcFormat::Iso2709
    }
}

/// The radio label for a MARC encoding option.
pub fn marc_encoding_label(encoding: refiners_core::MarcEncoding) -> &'static str {
    match encoding {
        refiners_core::MarcEncoding::Auto => "Auto (Leader/09)",
        refiners_core::MarcEncoding::Marc8 => "MARC-8",
        refiners_core::MarcEncoding::Utf8 => "UTF-8",
    }
}

/// Builds the [`refiners_core::MarcOptions`] from the import panel's
/// MARC controls. `join_separator` must be non-empty and free of
/// control characters (it joins repeated values of one column).
pub fn marc_options_for_ui(
    file_name: &str,
    encoding: refiners_core::MarcEncoding,
    join_separator: &str,
    skip_damaged: bool,
) -> Result<refiners_core::MarcOptions, String> {
    if join_separator.is_empty() {
        return Err("the MARC join separator must not be empty".to_string());
    }
    if join_separator.chars().any(|c| c.is_control()) {
        return Err("the MARC join separator must not contain control characters".to_string());
    }
    Ok(refiners_core::MarcOptions {
        format: marc_format_for_file(file_name),
        encoding,
        join_separator: join_separator.to_string(),
        max_rows: Some(IMPORT_ROW_BUDGET + 1),
        skip_damaged,
    })
}

/// Imports MARC records from the file bytes (binary ISO 2709 or the
/// text serializations), enforcing the UI row budget like the text
/// importers do.
pub fn import_marc_bytes(
    data: &[u8],
    options: &refiners_core::MarcOptions,
) -> Result<Grid, String> {
    let grid = refiners_core::import_marc(data, options).map_err(|e| e.to_string())?;
    check_import_budget(grid)
}

// ---------------------------------------------------------------------------
// Engine-path CSV/TSV import (the `duckdb::csv_import` module): mirrors the
// JSON engine flow — OPFS upload → VFS register → raw staging import
// (learns the header names) → mapped import → SELECT all → grid
// reconstruction → VFS drop. The plan carries the delimiter; the read
// options assume a header row, matching the Rust importer's semantics.
// ---------------------------------------------------------------------------

/// The app-side plan for an engine-path CSV/TSV import.
pub struct CsvEngineImportPlan {
    /// Root-level OPFS file name for the upload (dot-prefixed so it
    /// never lists as a project).
    pub opfs_name: String,
    /// Worker-VFS path the engine reads.
    pub vfs_path: String,
    /// Staging table holding the raw engine-schema import.
    pub stage_table: String,
    /// Mapped table holding the analytics `c{i}`/`c{i}__num` schema.
    pub mapped_table: String,
    /// The delimiter for the format kind.
    pub delimiter: crate::duckdb::CsvDelimiter,
}

/// Builds the engine-path CSV/TSV import plan. Only CSV and TSV have
/// an engine path; any other kind is rejected.
pub fn csv_engine_import_plan(
    kind: ImportFormatKind,
) -> Result<CsvEngineImportPlan, String> {
    let delimiter = match kind {
        ImportFormatKind::Csv => crate::duckdb::CsvDelimiter::Comma,
        ImportFormatKind::Tsv => crate::duckdb::CsvDelimiter::Tab,
        other => {
            return Err(format!(
                "no engine CSV import path for {}",
                other.label()
            ))
        }
    };
    let extension = match delimiter {
        crate::duckdb::CsvDelimiter::Comma => "csv",
        crate::duckdb::CsvDelimiter::Tab => "tsv",
    };
    Ok(CsvEngineImportPlan {
        opfs_name: format!(".csv-import-upload.{extension}"),
        vfs_path: format!("/csv-import-upload.{extension}"),
        stage_table: "refine_csv_stage".to_string(),
        mapped_table: "refine_csv_import".to_string(),
        delimiter,
    })
}

/// The engine read options for a CSV/TSV engine import: explicit
/// delimiter, first row is the header (matching the Rust importer's
/// header-row semantics), everything else the engine default.
///
/// names+header=true semantics CLI-validated on the vendored engine
/// (v1.4.3): the header row is consumed and the passed names applied;
/// passing MORE names than the file has columns errors loudly at sniff
/// time — unreachable in this flow by construction (names come from
/// the same file's staging probe).
pub fn csv_engine_read_options(
    delimiter: crate::duckdb::CsvDelimiter,
) -> crate::duckdb::CsvReadOptions {
    crate::duckdb::CsvReadOptions {
        delimiter: Some(delimiter),
        header: crate::duckdb::CsvHeader::FirstRow,
        ..crate::duckdb::CsvReadOptions::default()
    }
}

// ---------------------------------------------------------------------------
// Fetch-URL column addition (#2257, `refiners_core::fetch_url`):
// the app evaluates a GREL URL expression per row, fetches each URL
// through refiners-web's wasm transport, and adds the responses as a new
// column via `Operation::AddColumn` (which stores the fetched values,
// so undo/redo are pure writes). This section holds the host-testable
// option building, status formatting and operation construction.
// ---------------------------------------------------------------------------

/// The radio label for a fetch-URL on-error option.
pub fn fetch_on_error_label(on_error: refiners_core::FetchOnError) -> &'static str {
    match on_error {
        refiners_core::FetchOnError::SetToBlank => "Set to blank",
        refiners_core::FetchOnError::StoreError => "Store error",
    }
}

/// Builds the [`refiners_core::FetchUrlOptions`] from the panel's
/// on-error choice; every other option stays at the core default
/// (30 s timeout, no delay, the default response cap, caching on).
pub fn fetch_url_options(
    on_error: refiners_core::FetchOnError,
) -> refiners_core::FetchUrlOptions {
    fetch_url_options_with_headers(on_error, Vec::new())
}

pub fn fetch_url_options_with_headers(
    on_error: refiners_core::FetchOnError,
    headers: Vec<(String, String)>,
) -> refiners_core::FetchUrlOptions {
    refiners_core::FetchUrlOptions {
        on_error,
        headers,
        ..refiners_core::FetchUrlOptions::default()
    }
}

/// The status-line summary of a fetch-URL run: "N of M fetches
/// failed" when any failed, otherwise a success count.
pub fn fetch_report_status(
    report: &refiners_core::FetchReport,
    planned_count: usize,
) -> String {
    if report.failed == 0 {
        format!("all {planned_count} fetches succeeded")
    } else {
        format!("{} of {planned_count} fetches failed", report.failed)
    }
}

/// Builds the [`refiners_core::Operation::AddColumn`] holding a
/// fetch-URL run's results: the new column is inserted right after
/// `base_column` (master's placement), named `name`, with
/// [`refiners_core::FetchReport::column_values`] as its cells. Validates
/// the base column and the name (non-empty, not a duplicate) up front
/// so a mid-flight edit fails cleanly at execute time instead.
pub fn build_fetch_add_column(
    grid: &Grid,
    base_column: usize,
    name: &str,
    report: &refiners_core::FetchReport,
) -> Result<refiners_core::Operation, String> {
    let width = grid.column_model().len();
    if base_column >= width {
        return Err(format!(
            "base column {base_column} is out of range (grid has {width} columns)"
        ));
    }
    let name = name.trim();
    if name.is_empty() {
        return Err("the new column name must not be empty".to_string());
    }
    if grid.column_model().names().iter().any(|n| n == name) {
        return Err(format!("a column named '{name}' already exists"));
    }
    Ok(refiners_core::Operation::AddColumn {
        index: base_column + 1,
        name: name.to_string(),
        values: report.column_values(grid.len()),
        old_key_column_index: grid.column_model().key_column_index(),
    })
}

// ---------------------------------------------------------------------------
// Search panel (#213 + the engine search backend): cross-column text
// search and a numeric-range variant over the engine's number shadows.
// The engine executors' JSON is parsed exclusively through
// `crate::duckdb::parse_search_results` (never hand-rolled); the core
// `refiners_core::cross_column_search` is the no-DuckDB fallback for text
// search. This section holds the host-testable input parsing, the core
// fallback wrapper, and the hit-label formatting.
// ---------------------------------------------------------------------------

/// How many search hits the panel renders (the result list itself is
/// capped at `crate::duckdb::MAX_SEARCH_HITS` by the parser).
pub const SEARCH_RENDER_CAP: usize = 200;

/// Parses a numeric-range search bound from the panel's text input.
/// Rejects empty text, unparseable numbers, and non-finite values
/// (NaN/infinite bounds are rejected fail-fast by the engine planner
/// too, but the panel validates before dispatching).
pub fn parse_numeric_bound(text: &str) -> Result<f64, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("numeric range bounds must not be empty".to_string());
    }
    let value: f64 = trimmed
        .parse()
        .map_err(|_| format!("'{trimmed}' is not a number"))?;
    if !value.is_finite() {
        return Err(format!("'{trimmed}' is not a finite number"));
    }
    Ok(value)
}

/// Wraps the core cross-column search ([`refiners_core::cross_column_search`])
/// into engine-shaped [`crate::duckdb::SearchHit`]s — the no-DuckDB
/// fallback path for text search (same (row, col, value) triples, same
/// case-insensitive substring semantics).
pub fn core_search_hits(grid: &Grid, query: &str) -> Vec<crate::duckdb::SearchHit> {
    refiners_core::cross_column_search(grid, query)
        .into_iter()
        .map(|(row, col, value)| crate::duckdb::SearchHit { row, col, value })
        .collect()
}

/// Zero-allocation case-insensitive ASCII substring search using pre-lowercased
/// needle bytes. Callers must ensure both `haystack` and `needle_lower` are ASCII
/// when Unicode case-folding parity is required.
#[inline]
fn contains_ascii_icase(haystack: &[u8], needle_lower: &[u8]) -> bool {
    let nlen = needle_lower.len();
    if nlen == 0 {
        return true;
    }
    if haystack.len() < nlen {
        return false;
    }
    let first = needle_lower[0];
    let first_upper = first.to_ascii_uppercase();
    if nlen == 1 {
        return if first == first_upper {
            haystack.contains(&first)
        } else {
            haystack.iter().any(|&b| b == first || b == first_upper)
        };
    }
    let last_start = haystack.len() - nlen;
    let rest = &needle_lower[1..];
    let mut i = 0;
    if first == first_upper {
        while i <= last_start {
            if haystack[i] == first
                && haystack[i + 1..i + nlen]
                    .iter()
                    .zip(rest)
                    .all(|(&h, &n)| h.to_ascii_lowercase() == n)
            {
                return true;
            }
            i += 1;
        }
    } else {
        while i <= last_start {
            let b = haystack[i];
            if (b == first || b == first_upper)
                && haystack[i + 1..i + nlen]
                    .iter()
                    .zip(rest)
                    .all(|(&h, &n)| h.to_ascii_lowercase() == n)
            {
                return true;
            }
            i += 1;
        }
    }
    false
}

/// Folds `text` to lowercase into a reusable buffer without per-cell allocation.
#[inline]
fn fill_lowercase_buf(text: &str, buf: &mut String) {
    buf.clear();
    buf.reserve(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            buf.push(c.to_ascii_lowercase());
        } else {
            for lc in c.to_lowercase() {
                buf.push(lc);
            }
        }
    }
}

/// Fast single-pass literal case-insensitive substring search across `cols`.
/// Emits hits directly in `(row, col)` order, stops at `MAX_SEARCH_HITS`, and
/// avoids per-cell `String` allocations on non-matching rows or re-indexing
/// `grid.row(r)` to stringify hits.
fn contains_search_hits(
    grid: &Grid,
    query: &str,
    cols: &[usize],
) -> Vec<crate::duckdb::SearchHit> {
    use std::fmt::Write as _;

    let query_is_ascii = query.is_ascii();
    let query_lower = if query_is_ascii {
        query.to_ascii_lowercase()
    } else {
        query.to_lowercase()
    };
    let needle_bytes = query_lower.as_bytes();
    let match_any_non_null = query_lower.is_empty();
    let max_hits = crate::duckdb::MAX_SEARCH_HITS;
    let mut hits = Vec::new();
    let mut lower_buf = String::new();
    let mut num_buf = String::new();

    let mut cell_matches = |value: &CellValue| -> bool {
        let text: &str = match value {
            CellValue::Null => return false,
            CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => s.as_str(),
            CellValue::Boolean(b) => if *b { "true" } else { "false" },
            CellValue::Number(n) => {
                num_buf.clear();
                let _ = write!(num_buf, "{n}");
                num_buf.as_str()
            }
        };
        if match_any_non_null {
            return true;
        }
        if query_is_ascii && text.is_ascii() {
            contains_ascii_icase(text.as_bytes(), needle_bytes)
        } else {
            fill_lowercase_buf(text, &mut lower_buf);
            lower_buf.contains(query_lower.as_str())
        }
    };

    if cols.len() == 1 {
        let c = cols[0];
        for (r, row) in grid.rows().iter().enumerate() {
            if let Some(cell) = row.get(c) {
                let val = cell.value();
                if cell_matches(val) {
                    hits.push(crate::duckdb::SearchHit {
                        row: r,
                        col: c,
                        value: val.to_string(),
                    });
                    if hits.len() >= max_hits {
                        return hits;
                    }
                }
            }
        }
    } else {
        for (r, row) in grid.rows().iter().enumerate() {
            for &c in cols {
                if let Some(cell) = row.get(c) {
                    let val = cell.value();
                    if cell_matches(val) {
                        hits.push(crate::duckdb::SearchHit {
                            row: r,
                            col: c,
                            value: val.to_string(),
                        });
                        if hits.len() >= max_hits {
                            return hits;
                        }
                    }
                }
            }
        }
    }
    hits
}

/// Searches all columns or one selected column using literal or regex mode
/// via `refiners_core::search::search_rows` (with a fast early-exit literal
/// substring path for `Contains`).
pub fn core_search_hits_filtered(
    grid: &Grid,
    query: &str,
    column: Option<usize>,
    use_regex: bool,
) -> Result<Vec<crate::duckdb::SearchHit>, String> {
    let col_range: Vec<usize> = match column {
        Some(c) => {
            if c >= grid.column_model().len() {
                return Err(format!("column index {c} out of bounds"));
            }
            vec![c]
        }
        None => (0..grid.column_model().len()).collect(),
    };
    if !use_regex {
        return Ok(contains_search_hits(grid, query, &col_range));
    }
    let mode = refiners_core::search::SearchMode::Regex(query.to_string());
    let mut hits = Vec::new();
    for c in col_range {
        let params = refiners_core::search::SearchParams {
            query: query.to_string(),
            columns: vec![c],
            mode: mode.clone(),
            scope: refiners_core::search::MatchScope::Any,
            limit: Some(crate::duckdb::MAX_SEARCH_HITS.saturating_sub(hits.len()).max(1)),
        };
        let result = refiners_core::search::search_rows(grid, &params).map_err(|e| e.to_string())?;
        for r in result.row_indices {
            let value = grid
                .row(r)
                .ok()
                .and_then(|row| row.get(c))
                .map(|cell| cell.value().to_string())
                .unwrap_or_default();
            hits.push(crate::duckdb::SearchHit { row: r, col: c, value });
            if hits.len() >= crate::duckdb::MAX_SEARCH_HITS {
                return Ok(hits);
            }
        }
    }
    hits.sort_by_key(|h| (h.row, h.col));
    Ok(hits)
}

/// Core fallback for numeric-range search (no DuckDB): scans every cell
/// in Rust and collects the hits within `[lo, hi]` inclusive, capped at
/// `crate::duckdb::MAX_SEARCH_HITS`.
///
/// Numeric coercion mirrors GREL's `toNumber`: `CellValue::Number`
/// (finite) passes through; strings parse via `trim().parse::<f64>()`
/// (GREL's toNumber string semantics — its INT/FLOAT split does not
/// change the compared value); null, boolean, error and unparseable
/// strings are skipped.
///
/// Semantic differences vs the engine path (documented): the engine
/// searches the `__num` shadow column, which `load_grid_batched`
/// populates ONLY from `CellValue::Number` cells — so the engine path
/// does not match numeric-looking strings while this core path does
/// (GREL toNumber coercion). Hit values also differ: the engine renders
/// its own float formatting of the shadow; this path renders the cell's
/// core Display (the original string for string cells), consistent with
/// the text-search fallback.
pub fn core_numeric_range_hits(
    grid: &Grid,
    lo: f64,
    hi: f64,
) -> Result<Vec<crate::duckdb::SearchHit>, String> {
    if !lo.is_finite() || !hi.is_finite() {
        return Err("numeric range bounds must be finite".to_string());
    }
    if lo > hi {
        return Err("numeric range is inverted (lo > hi)".to_string());
    }
    let mut hits = Vec::new();
    'rows: for (r, row) in grid.rows().iter().enumerate() {
        for (c, cell) in row.cells().iter().enumerate() {
            let numeric = match cell.value() {
                CellValue::Number(n) if n.is_finite() => Some(*n),
                CellValue::String(s) => s
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite()),
                _ => None,
            };
            if let Some(v) = numeric {
                if v >= lo && v <= hi {
                    if hits.len() >= crate::duckdb::MAX_SEARCH_HITS {
                        break 'rows;
                    }
                    hits.push(crate::duckdb::SearchHit {
                        row: r,
                        col: c,
                        value: cell.value().to_string(),
                    });
                }
            }
        }
    }
    Ok(hits)
}

/// The display label for one search hit: row index, column name, and
/// the matched value. Presentation note (documented deviation):
/// numeric-range hit values are the ENGINE's float formatting of the
/// matched shadow, not core `CellValue` Display — the label shows the
/// string exactly as the search path delivered it.
pub fn search_hit_label(hit: &crate::duckdb::SearchHit, column_names: &[String]) -> String {
    let column = column_names
        .get(hit.col)
        .map(String::as_str)
        .unwrap_or("<unknown column>");
    format!("row {} · {} · {}", hit.row, column, hit.value)
}

// ---------------------------------------------------------------------------
// SQL input panel: read-only SQL inspection over the grid's
// DuckDB analytics copy. The panel loads the grid into the `refine_sql`
// table (the standard analytics schema: "c{i}" text + "c{i}__num" number
// shadow per column, plus a "{table}__columns" metadata table), creates
// the `refine_sql_named` view mapping those to real column names, runs
// the user's single read-only statement through `crate::duckdb::query`,
// and renders the JSON rows as a generic result table. Results are
// read-only by design: cleaning happens through GREL transforms and
// operations, which stay undoable (see the module docs for the full
// rationale). This section holds the host-testable validation, view
// building, and result parsing.
// ---------------------------------------------------------------------------

/// The table the SQL panel loads the grid into.
pub const SQL_PANEL_TABLE: &str = "refine_sql";

/// The named view over [`SQL_PANEL_TABLE`] mapping the analytics
/// schema's cN / cN__num columns to the grid's real column names.
pub const SQL_PANEL_VIEW: &str = "refine_sql_named";

/// How many result rows the panel renders (the payload itself is
/// byte-capped by [`MAX_SQL_RESULT_JSON_BYTES`]).
pub const SQL_RESULT_ROW_CAP: usize = 200;

/// How many result columns the panel renders.
pub const SQL_RESULT_COL_CAP: usize = 20;

/// Maximum accepted size of a SQL result document (mirrors the sample
/// result budget).
pub const MAX_SQL_RESULT_JSON_BYTES: usize = 16 * 1024 * 1024;

/// The first keywords [`validate_read_only_sql`] accepts.
pub const SQL_READ_ONLY_KEYWORDS: [&str; 4] = ["select", "with", "explain", "describe"];

/// The first keywords accepted for mutating SQL statements in the SQL panel.
pub const SQL_MUTATING_KEYWORDS: [&str; 4] = ["update", "delete", "insert", "alter"];

/// Classification of a single user SQL statement in the SQL panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlStatementKind {
    /// Read-only query (`SELECT`, `WITH`, `EXPLAIN`, `DESCRIBE`).
    ReadOnly,
    /// In-place table edit (`UPDATE`, `DELETE`, `INSERT`, `ALTER`).
    Mutating,
}

/// Extracts the leading SQL keyword after stripping whitespace and comments.
fn leading_sql_keyword(sql: &str) -> String {
    let rest = strip_leading_sql_trivia(sql);
    rest.chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Validates that a user SQL string is a read-only statement for the
/// SQL panel or terminal: after stripping leading whitespace and comments,
/// the first word must be SELECT, WITH, EXPLAIN or DESCRIBE
/// (case-insensitive, whole-word).
///
/// Defense in depth, NOT a security boundary (the same framing as
/// [`crate::duckdb::validate_query`], which `query` applies separately
/// for the single-statement and length checks): this is a UX guard
/// that keeps the panel's contract obvious and catches accidents, not
/// a sandbox. The engine itself remains the execution environment.
pub fn validate_read_only_sql(sql: &str) -> Result<(), String> {
    let rest = strip_leading_sql_trivia(sql);
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    let keyword = word.to_ascii_lowercase();
    if SQL_READ_ONLY_KEYWORDS.contains(&keyword.as_str()) {
        Ok(())
    } else if word.is_empty() {
        Err("enter a read-only statement starting with SELECT, WITH, EXPLAIN or DESCRIBE".to_string())
    } else {
        Err(format!(
            "only read-only statements are allowed (SELECT, WITH, EXPLAIN, DESCRIBE) — got '{word}'"
        ))
    }
}

/// Classifies a SQL panel statement as either read-only (`SELECT`, `WITH`,
/// `EXPLAIN`, `DESCRIBE`) or mutating (`UPDATE`, `DELETE`, `INSERT`, `ALTER`).
/// Rejects empty statements and session/DDL commands (`DROP`, `COPY`, `ATTACH`,
/// `PRAGMA`, `CREATE`, `LOAD`, `INSTALL`, etc.).
pub fn classify_sql(sql: &str) -> Result<SqlStatementKind, String> {
    let rest = strip_leading_sql_trivia(sql);
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    let keyword = word.to_ascii_lowercase();
    if SQL_READ_ONLY_KEYWORDS.contains(&keyword.as_str()) {
        Ok(SqlStatementKind::ReadOnly)
    } else if SQL_MUTATING_KEYWORDS.contains(&keyword.as_str()) {
        Ok(SqlStatementKind::Mutating)
    } else if word.is_empty() {
        Err(
            "enter a SQL statement (SELECT, WITH, EXPLAIN, DESCRIBE, UPDATE, DELETE, INSERT, or ALTER)"
                .to_string(),
        )
    } else {
        Err(format!(
            "unsupported SQL statement '{word}' — allowed: SELECT, WITH, EXPLAIN, DESCRIBE, UPDATE, DELETE, INSERT, ALTER"
        ))
    }
}

/// Returns `true` when `sql` starts with `SELECT` or `WITH` (a tabular query
/// whose result can be materialized into the workspace grid).
pub fn is_tabular_read_only_sql(sql: &str) -> bool {
    matches!(leading_sql_keyword(sql).as_str(), "select" | "with")
}

/// Strips leading whitespace, `--` line comments and `/* ... */` block
/// comments. An unterminated block comment consumes the rest (the
/// statement is then effectively empty and validation rejects it).
fn strip_leading_sql_trivia(sql: &str) -> &str {
    let mut rest = sql;
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("--") {
            match after.find('\n') {
                Some(i) => rest = &after[i + 1..],
                None => return "",
            }
        } else if let Some(after) = rest.strip_prefix("/*") {
            match after.find("*/") {
                Some(i) => rest = &after[i + 2..],
                None => return "",
            }
        } else {
            return rest;
        }
    }
}

/// Picks a unique view alias for `base`: the first occurrence keeps
/// the base name, later collisions get "_2", "_3", … suffixes
/// (tracked against the FINAL aliases, so a column literally named
/// "name_2" cannot collide with a deduped "name").
fn unique_alias(base: &str, used: &mut BTreeSet<String>) -> String {
    if used.insert(base.to_string()) {
        return base.to_string();
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base}_{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

/// Builds the `CREATE OR REPLACE VIEW` statement for the SQL panel's
/// named view: each grid column contributes its text column `"c{i}"`
/// aliased to the column name and its number shadow `"c{i}__num"`
/// aliased to `"<alias>__num"`.
///
/// Alias assignment is deterministic (CLI-verified on engine v1.4.3):
/// the first occurrence of a name keeps it plain, later collisions get
/// "_2", "_3", … suffixes, and an empty column name falls back to its
/// "c{i}" source name (the engine rejects zero-length identifiers).
/// Identifiers are quoted with [`escape_identifier`] (internal quotes
/// doubled). Returns an error for a grid with no columns.
pub fn sql_named_view_sql(
    table: &str,
    view: &str,
    column_names: &[String],
) -> Result<String, String> {
    let built = build_named_column_selects(column_names)?;
    Ok(format!(
        "CREATE OR REPLACE VIEW {} AS SELECT {} FROM {}",
        escape_identifier(view),
        built.selects.join(", "),
        escape_identifier(table)
    ))
}

/// Plan for materializing [`SQL_PANEL_VIEW`] (`refine_sql_named`) as a real
/// mutable DuckDB table so `UPDATE`, `DELETE`, `INSERT`, and `ALTER TABLE`
/// statements run directly against the grid's real column names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlNamedTablePlan {
    /// `DROP VIEW IF EXISTS ...` to clear any legacy view with the same name.
    pub drop_view_sql: String,
    /// `CREATE OR REPLACE TABLE ... AS SELECT ... FROM ...`.
    pub create_table_sql: String,
    /// Deterministic non-shadow column aliases in grid column order.
    pub real_columns: Vec<String>,
    /// Auto-generated `*__num` shadow column names to omit on writeback.
    pub shadow_columns: BTreeSet<String>,
}

struct NamedColumnSelects {
    selects: Vec<String>,
    real_columns: Vec<String>,
    shadow_columns: BTreeSet<String>,
}

fn build_named_column_selects(column_names: &[String]) -> Result<NamedColumnSelects, String> {
    if column_names.is_empty() {
        return Err("the grid has no columns to map into the named view".to_string());
    }
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut selects: Vec<String> = Vec::with_capacity(column_names.len() * 2);
    let mut real_columns: Vec<String> = Vec::with_capacity(column_names.len());
    let mut shadow_columns: BTreeSet<String> = BTreeSet::new();
    for (i, name) in column_names.iter().enumerate() {
        let base = if name.is_empty() {
            format!("c{i}")
        } else {
            name.clone()
        };
        let text_alias = unique_alias(&base, &mut used);
        let num_alias = unique_alias(&format!("{text_alias}__num"), &mut used);
        selects.push(format!(
            "\"c{i}\" AS {}",
            escape_identifier(&text_alias)
        ));
        selects.push(format!(
            "\"c{i}__num\" AS {}",
            escape_identifier(&num_alias)
        ));
        real_columns.push(text_alias);
        shadow_columns.insert(num_alias);
    }
    Ok(NamedColumnSelects {
        selects,
        real_columns,
        shadow_columns,
    })
}

/// Builds the mutable table plan for `refine_sql_named` from the loaded
/// `refine_sql` analytics table.
pub fn sql_named_table_plan(
    table: &str,
    named_table: &str,
    column_names: &[String],
) -> Result<SqlNamedTablePlan, String> {
    let built = build_named_column_selects(column_names)?;
    let quoted_named = escape_identifier(named_table);
    Ok(SqlNamedTablePlan {
        drop_view_sql: format!("DROP VIEW IF EXISTS {quoted_named}"),
        create_table_sql: format!(
            "CREATE OR REPLACE TABLE {quoted_named} AS SELECT {} FROM {}",
            built.selects.join(", "),
            escape_identifier(table)
        ),
        real_columns: built.real_columns,
        shadow_columns: built.shadow_columns,
    })
}

/// Outcome of applying a DuckDB table snapshot or query result back to the grid.
#[derive(Debug)]
pub enum SqlGridApply {
    /// Statement ran cleanly without changing any cells, rows, or columns.
    NoChanges,
    /// Same row count and column aliases: apply as one undoable `History` step
    /// (`Operation::MassEdit` or `Operation::Batch`), preserving row flags,
    /// stars, and untouched cell metadata.
    Operation {
        op: Box<refiners_core::Operation>,
        changed_cells: usize,
    },
    /// Row count or column schema changed (`DELETE`, `INSERT`, `ALTER TABLE`,
    /// or `SELECT` materialized to grid): replace the grid cleanly.
    ReplaceGrid {
        grid: Grid,
        rows: usize,
        cols: usize,
    },
}

fn json_to_cell_value(value: Option<&serde_json::Value>, prefer_number: bool) -> CellValue {
    match value {
        None | Some(serde_json::Value::Null) => CellValue::Null,
        Some(serde_json::Value::Bool(b)) => CellValue::Boolean(*b),
        Some(serde_json::Value::Number(n)) => n
            .as_f64()
            .filter(|f| f.is_finite())
            .map(CellValue::Number)
            .unwrap_or_else(|| CellValue::string(n.to_string())),
        Some(serde_json::Value::String(s)) => {
            if prefer_number {
                if let Ok(f) = s.parse::<f64>() {
                    if f.is_finite() {
                        return CellValue::Number(f);
                    }
                }
            }
            CellValue::string(s.clone())
        }
        Some(other) => CellValue::string(serde_json::to_string(other).unwrap_or_default()),
    }
}

fn column_is_numeric_in_grid(grid: &Grid, col: usize) -> bool {
    let mut saw_number = false;
    for row in grid.rows() {
        if let Some(cell) = row.get(col) {
            match cell.value() {
                CellValue::Number(_) => saw_number = true,
                CellValue::Null => {}
                _ => return false,
            }
        }
    }
    saw_number
}

fn cell_matches_json(orig: &CellValue, value: Option<&serde_json::Value>) -> bool {
    match (orig, value) {
        (CellValue::Null, None | Some(serde_json::Value::Null)) => true,
        (CellValue::Boolean(a), Some(serde_json::Value::Bool(b))) => a == b,
        (CellValue::Number(a), Some(serde_json::Value::Number(n))) => {
            n.as_f64().is_some_and(|b| (*a - b).abs() == 0.0)
        }
        (CellValue::Number(a), Some(serde_json::Value::String(s))) => {
            s.parse::<f64>().ok().is_some_and(|b| (*a - b).abs() == 0.0)
                || orig.to_string() == *s
        }
        (CellValue::String(a), Some(serde_json::Value::String(b))) => a == b,
        (_, Some(v)) => sql_cell_text(v).is_some_and(|t| orig.to_string() == t),
        _ => false,
    }
}

/// Converts a DuckDB table/query JSON array into a [`SqlGridApply`] plan
/// against `original`.
///
/// - When `original_aliases` is `Some(aliases)` (in-place DML/DDL against
///   `refine_sql_named`), keys listed in `shadow_columns` (`*__num`) are
///   omitted. If the resulting columns equal `aliases` and row count equals
///   `original.len()`, changed cells are emitted as one undoable
///   [`refiners_core::Operation::MassEdit`] or [`refiners_core::Operation::Batch`].
/// - Otherwise (row count or schema changed, or materializing a `SELECT`/`WITH`
///   query with `original_aliases = None`), builds a new [`Grid`] within
///   [`IMPORT_ROW_BUDGET`].
pub fn plan_sql_table_apply(
    original: &Grid,
    result_json: &str,
    original_aliases: Option<&[String]>,
    shadow_columns: &BTreeSet<String>,
    fallback_columns: &[String],
) -> Result<SqlGridApply, String> {
    if result_json.len() > MAX_SQL_RESULT_JSON_BYTES {
        return Err(format!(
            "result is {} bytes, exceeding the {MAX_SQL_RESULT_JSON_BYTES}-byte budget",
            result_json.len()
        ));
    }
    let value: serde_json::Value = serde_json::from_str(result_json)
        .map_err(|e| format!("result is not valid JSON: {e}"))?;
    let arr = value
        .as_array()
        .ok_or_else(|| "SQL result is not a row array".to_string())?;
    if arr.len() > IMPORT_ROW_BUDGET {
        return Err(format!(
            "SQL result has {} rows, exceeding the {IMPORT_ROW_BUDGET}-row budget",
            arr.len()
        ));
    }

    let mut columns: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for row in arr {
        if let Some(obj) = row.as_object() {
            for key in obj.keys() {
                if !shadow_columns.contains(key) && seen.insert(key.clone()) {
                    columns.push(key.clone());
                }
            }
        }
    }
    if columns.is_empty() {
        for col in fallback_columns {
            if !shadow_columns.contains(col) && seen.insert(col.clone()) {
                columns.push(col.clone());
            }
        }
    }
    if columns.is_empty() {
        return Err("SQL result has no columns to apply to the grid".to_string());
    }

    // Same-shape in-place edit (e.g., UPDATE on refine_sql_named): emit one
    // undoable MassEdit / Batch operation.
    if let Some(aliases) = original_aliases {
        if columns == aliases && arr.len() == original.len() {
            let mut ops: Vec<refiners_core::Operation> = Vec::new();
            let mut changed_cells = 0usize;
            for (col_idx, col_name) in columns.iter().enumerate() {
                let numeric_col = column_is_numeric_in_grid(original, col_idx);
                let mut col_changes: Vec<(usize, CellValue)> = Vec::new();
                for (row_idx, row_json) in arr.iter().enumerate() {
                    let jv = row_json.as_object().and_then(|o| o.get(col_name));
                    let orig_val = original
                        .row(row_idx)
                        .ok()
                        .and_then(|r| r.get(col_idx))
                        .map(|c| c.value())
                        .unwrap_or(&CellValue::Null);
                    if !cell_matches_json(orig_val, jv) {
                        let prefer_num =
                            numeric_col || matches!(orig_val, CellValue::Number(_));
                        col_changes.push((row_idx, json_to_cell_value(jv, prefer_num)));
                    }
                }
                if !col_changes.is_empty() {
                    changed_cells += col_changes.len();
                    let op = refiners_core::Operation::mass_edit(original, col_idx, col_changes)
                        .map_err(|e| e.to_string())?;
                    ops.push(op);
                }
            }
            return match ops.len() {
                0 => Ok(SqlGridApply::NoChanges),
                1 => Ok(SqlGridApply::Operation {
                    op: Box::new(ops.pop().unwrap()),
                    changed_cells,
                }),
                _ => Ok(SqlGridApply::Operation {
                    op: Box::new(refiners_core::Operation::Batch { operations: ops }),
                    changed_cells,
                }),
            };
        }
    }

    // Schema or row-count change (DELETE, INSERT, ALTER TABLE, or SELECT
    // materialized to grid): build a fresh Grid.
    let mut numeric_by_name: BTreeSet<String> = BTreeSet::new();
    for (idx, name) in original.column_model().names().iter().enumerate() {
        if column_is_numeric_in_grid(original, idx) {
            numeric_by_name.insert(name.clone());
        }
    }
    let col_model = refiners_core::ColumnModel::new(columns.clone()).map_err(|e| e.to_string())?;
    let mut grid = Grid::new(col_model);
    for row_json in arr {
        let obj = row_json.as_object();
        let vals: Vec<CellValue> = columns
            .iter()
            .map(|col| {
                let jv = obj.and_then(|o| o.get(col));
                json_to_cell_value(jv, numeric_by_name.contains(col))
            })
            .collect();
        grid.push_row(refiners_core::Row::from_values(vals))
            .map_err(|e| e.to_string())?;
    }
    let rows = grid.len();
    let cols = grid.column_model().len();
    Ok(SqlGridApply::ReplaceGrid { grid, rows, cols })
}

/// One parsed SQL result, ready to render: column names in first-seen
/// order (capped at [`SQL_RESULT_COL_CAP`]), rows of display cells
/// (capped at [`SQL_RESULT_ROW_CAP`]); `None` = JSON null, rendered
/// with the grid's null styling. `Clone`/`Debug` are required by the
/// app signal holding the result and by test assertions.
#[derive(Clone, Debug)]
pub struct SqlResultTable {
    /// Column names, first-seen order across all payload rows.
    pub columns: Vec<String>,
    /// Rendered rows; each row has one cell per entry in `columns`.
    pub rows: Vec<Vec<Option<String>>>,
    /// Rows in the payload before the render cap.
    pub total_rows: usize,
    /// Whether the payload had more columns than the render cap.
    pub truncated_columns: bool,
}

/// Renders one JSON cell as display text; `None` for JSON null.
/// Numbers and booleans render as their JSON text, strings as
/// themselves (the engine returns 64-bit integers as decimal strings,
/// which display as-is), and arrays/objects as compact JSON.
fn sql_cell_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::Null => None,
        serde_json::Value::Bool(b) => Some(b.to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::String(s) => Some(s.clone()),
        other => Some(serde_json::to_string(other).unwrap_or_default()),
    }
}

/// Parses an engine `query` result (a JSON array of row objects keyed
/// by column name) into a renderable [`SqlResultTable`].
///
/// The column set is the union of keys across ALL payload rows in
/// first-seen order (capped); rows are the first [`SQL_RESULT_ROW_CAP`]
/// with one cell per rendered column. Non-object rows (defensive — the
/// glue always emits objects) render as all-null cells. Rejects
/// over-budget, non-JSON, and non-array payloads with clear errors.
pub fn sql_result_table_from_json(json: &str) -> Result<SqlResultTable, String> {
    if json.len() > MAX_SQL_RESULT_JSON_BYTES {
        return Err(format!(
            "result is {} bytes, exceeding the {MAX_SQL_RESULT_JSON_BYTES}-byte budget",
            json.len()
        ));
    }
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("result is not valid JSON: {e}"))?;
    let arr = value.as_array().ok_or_else(|| {
        "result is not a row array — expected JSON rows from DuckDB".to_string()
    })?;
    let total_rows = arr.len();
    let mut columns: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for row in arr {
        if let Some(obj) = row.as_object() {
            for key in obj.keys() {
                if seen.insert(key.clone()) {
                    columns.push(key.clone());
                }
            }
        }
    }
    let truncated_columns = columns.len() > SQL_RESULT_COL_CAP;
    columns.truncate(SQL_RESULT_COL_CAP);
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    for row in arr.iter().take(SQL_RESULT_ROW_CAP) {
        let obj = row.as_object();
        let cells = columns
            .iter()
            .map(|col| obj.and_then(|o| o.get(col)).and_then(sql_cell_text))
            .collect();
        rows.push(cells);
    }
    Ok(SqlResultTable {
        columns,
        rows,
        total_rows,
        truncated_columns,
    })
}

// ---------------------------------------------------------------------------
// Persona framework: a static compile-time
// module descriptor table, personas as presets over module toggle sets,
// visibility as plain booleans. NO runtime registry, NO plugin loading —
// the table below is the whole framework. The UI wiring is deliberately
// minimal this batch: a persona selector in the header and ONE gated
// panel (the SQL panel) as the proof path; gating the remaining panels
// and the per-module toggle UI are follow-ups.
// ---------------------------------------------------------------------------

/// The UI region a module renders in. Defined here because no panel
/// identifier scheme existed; mirrors the app's h3 panel inventory.
/// Two notes: the row-sampling UI currently renders inside the Import
/// panel's region but is its own module (its persona mapping differs),
/// and the recon module covers both reconciliation h3 panels (service
/// connection and cell judgment).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelId {
    Import,
    Facets,
    Profiling,
    Transform,
    ColumnOperations,
    Protection,
    Ai,
    Clustering,
    Search,
    Sql,
    Recon,
    DataExtension,
    FetchUrls,
    Sampling,
    Export,
    Projects,
    ShowCode,
    DuckDbProof,
    Demo,
}

/// One module's static descriptor. `personas` lists the persona display
/// names whose preset includes this module; `enabled_by_default` is the
/// Custom persona's default visibility; `requires` lists module ids
/// that must be visible for this module to make sense.
pub struct ModuleDescriptor {
    pub id: &'static str,
    pub name: &'static str,
    pub personas: &'static [&'static str],
    pub panel: PanelId,
    pub enabled_by_default: bool,
    pub requires: &'static [&'static str],
}

/// The sixteen curated personas (six core + ten domain-specific
/// Data Carpentry / messy-data personas) plus the Custom fallback.
pub const PERSONAS: [&str; 16] = [
    "Librarian",
    "Government",
    "Finance",
    "Researcher",
    "General",
    "Data Engineer",
    "Geospatial",
    "Astronomer",
    "Bioinformatics",
    "Ecologist",
    "Social Scientist",
    "Archivist",
    "Historian",
    "Linguist",
    "Healthcare",
    "Logs & Telemetry",
];

/// The Custom persona: every module defaults to its `enabled_by_default`
/// and the user toggles individually. The default fallback.
pub const CUSTOM_PERSONA: &str = "Custom";

/// All persona choices in selector order (the sixteen + Custom).
pub const PERSONA_CHOICES: [&str; 17] = [
    "Librarian",
    "Government",
    "Finance",
    "Researcher",
    "General",
    "Data Engineer",
    "Geospatial",
    "Astronomer",
    "Bioinformatics",
    "Ecologist",
    "Social Scientist",
    "Archivist",
    "Historian",
    "Linguist",
    "Healthcare",
    "Logs & Telemetry",
    CUSTOM_PERSONA,
];

/// Opening home-screen navigation pillars (OpenRefine-style Create/Open/Personas).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HomePillar {
    #[default]
    Create,
    Open,
    Personas,
}

impl HomePillar {
    pub const ALL: [HomePillar; 3] = [HomePillar::Create, HomePillar::Open, HomePillar::Personas];

    pub fn label(self) -> &'static str {
        match self {
            HomePillar::Create => "Create / Import",
            HomePillar::Open => "Open project",
            HomePillar::Personas => "Personas",
        }
    }
}

/// Concise single-line description for each of the 17 persona choices.
pub fn persona_short_desc(name: &str) -> &'static str {
    match name {
        "Librarian" => "MARC, catalog metadata, recon",
        "Government" => "Public records, audits, privacy",
        "Finance" => "Ledgers, vendors, clean numbers",
        "Researcher" => "ORCID, citations, URL fetch",
        "General" => "Everyday spreadsheets & cleanup",
        "Data Engineer" => "Pipelines, SQL, DuckDB, sampling",
        "Geospatial" => "Coordinates, places, recon, SQL",
        "Astronomer" => "Catalogs, epochs, SQL, sampling",
        "Bioinformatics" => "Identifiers, URLs, DuckDB, SQL",
        "Ecologist" => "Field tables, taxonomy, sampling",
        "Social Scientist" => "Surveys, codes, SQL, sampling",
        "Archivist" => "Finding aids, editions, recon",
        "Historian" => "Primary sources, dates, recon",
        "Linguist" => "Corpora, labels, text facets",
        "Healthcare" => "Clinical tables, PII protection",
        "Logs & Telemetry" => "Events, metrics, DuckDB, SQL",
        _ => "All modules, custom toggles",
    }
}

/// Filters [`PERSONA_CHOICES`] case-insensitively by `query`, placing label
/// prefix matches ahead of label/description substring matches while
/// preserving preset order inside each tier.
pub fn filter_persona_choices(query: &str) -> Vec<&'static str> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return PERSONA_CHOICES.to_vec();
    }
    let mut prefix = Vec::new();
    let mut substr = Vec::new();
    for name in PERSONA_CHOICES {
        let lower = name.to_ascii_lowercase();
        let desc_lower = persona_short_desc(name).to_ascii_lowercase();
        if lower.starts_with(&q) {
            prefix.push(name);
        } else if lower.contains(&q) || desc_lower.contains(&q) {
            substr.push(name);
        }
    }
    prefix.extend(substr);
    prefix
}

/// Returns `(enabled_count, total_modules)` for the given persona state.
pub fn persona_enabled_count(state: &PersonaState) -> (usize, usize) {
    let enabled = resolved_module_ids(state).len();
    (enabled, MODULES.len())
}

/// User-created persona preset stored in memory (and optionally persisted in session).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomPersona {
    pub name: String,
    pub toggles: BTreeMap<String, bool>,
}

/// Validates and stores a custom persona definition, replacing any prior custom entry of the same name.
pub fn add_custom_persona(
    list: &mut Vec<CustomPersona>,
    raw_name: &str,
    toggles: BTreeMap<String, bool>,
) -> Result<String, String> {
    let name = raw_name.trim();
    if name.is_empty() {
        return Err("enter a persona name".to_string());
    }
    if PERSONA_CHOICES
        .iter()
        .any(|p| p.eq_ignore_ascii_case(name))
    {
        return Err(format!("'{name}' is a built-in persona name"));
    }
    if let Some(existing) = list.iter_mut().find(|p| p.name.eq_ignore_ascii_case(name)) {
        existing.name = name.to_string();
        existing.toggles = toggles;
    } else {
        list.push(CustomPersona {
            name: name.to_string(),
            toggles,
        });
    }
    Ok(name.to_string())
}

/// Activates a saved custom persona by switching to `Custom` and applying its module toggles.
pub fn apply_custom_persona(state: &mut PersonaState, persona: &CustomPersona) {
    state.active = CUSTOM_PERSONA.to_string();
    state.toggles = persona.toggles.clone();
}

/// The static module table — the entire module registry. `personas`
/// curates each named persona's preset (with
/// judgment calls from the actual panel inventory); every current
/// module is `enabled_by_default` so the Custom persona reproduces
/// today's UI exactly (no behavior change for existing users).
/// Modules added later (e.g. `profiling`) are also
/// `enabled_by_default`, so Custom users see new panels by default.
pub const MODULES: &[ModuleDescriptor] = &[
    ModuleDescriptor {
        id: "import",
        name: "Import",
        personas: &[
            "Librarian",
            "Government",
            "Finance",
            "Researcher",
            "General",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::Import,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "facets",
        name: "Facets",
        personas: &[
            "Librarian",
            "Government",
            "Finance",
            "Researcher",
            "General",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::Facets,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "profiling",
        name: "Profiling",
        personas: &[
            "Librarian",
            "Government",
            "Finance",
            "Researcher",
            "General",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::Profiling,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "transform",
        name: "Transform (GREL)",
        personas: &[
            "Librarian",
            "Government",
            "Finance",
            "Researcher",
            "General",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::Transform,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "column-operations",
        name: "Column operations",
        personas: &[
            "Librarian",
            "Government",
            "Finance",
            "Researcher",
            "General",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::ColumnOperations,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "data-protection",
        name: "Data protection",
        personas: &[
            "Librarian",
            "Government",
            "Finance",
            "Researcher",
            "General",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::Protection,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "ai-chat",
        name: "AI chat (opt-in)",
        personas: &[
            "Librarian",
            "Government",
            "Finance",
            "Researcher",
            "General",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Logs & Telemetry",
        ],
        panel: PanelId::Ai,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "clustering",
        name: "Clustering",
        personas: &[
            "Librarian",
            "Government",
            "Finance",
            "Researcher",
            "General",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::Clustering,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "search",
        name: "Search",
        personas: &[
            "Librarian",
            "Government",
            "Finance",
            "Researcher",
            "General",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::Search,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "sql-input",
        name: "SQL (read-only)",
        personas: &[
            "Librarian",
            "Data Engineer",
            "General",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Historian",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::Sql,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "recon",
        name: "Reconciliation",
        personas: &[
            "Librarian",
            "Researcher",
            "General",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
        ],
        panel: PanelId::Recon,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "data-extension",
        name: "Data extension",
        personas: &[
            "Librarian",
            "Researcher",
            "Data Engineer",
            "Geospatial",
            "Bioinformatics",
            "Ecologist",
            "Archivist",
            "Historian",
        ],
        panel: PanelId::DataExtension,
        enabled_by_default: true,
        requires: &["recon"],
    },
    ModuleDescriptor {
        id: "fetch-urls",
        name: "Fetch URLs",
        personas: &["Researcher", "Data Engineer", "Bioinformatics"],
        panel: PanelId::FetchUrls,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "sampling",
        name: "Row sampling",
        personas: &[
            "Researcher",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::Sampling,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "export",
        name: "Export",
        personas: &[
            "Librarian",
            "Government",
            "Finance",
            "Researcher",
            "General",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::Export,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "projects",
        name: "Projects",
        personas: &[
            "Librarian",
            "Government",
            "Finance",
            "Researcher",
            "General",
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::Projects,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "show-code",
        name: "Show the code",
        personas: &[
            "Government",
            "General",
            "Data Engineer",
            "Astronomer",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ],
        panel: PanelId::ShowCode,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "duckdb-proof",
        name: "DuckDB Acceleration",
        personas: &[
            "Data Engineer",
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Historian",
            "Logs & Telemetry",
        ],
        panel: PanelId::DuckDbProof,
        enabled_by_default: true,
        requires: &[],
    },
    ModuleDescriptor {
        id: "demo",
        name: "Milestone demo",
        personas: &["General"],
        panel: PanelId::Demo,
        enabled_by_default: true,
        requires: &[],
    },
];

/// The SQL panel's module id (aligned with the
/// table entry — the additive placeholder const used "sql" before the
/// table existed). Used by the panel's visibility proof path.
pub const SQL_PANEL_MODULE_ID: &str = "sql-input";

/// Looks up a module descriptor by id.
pub fn module_by_id(id: &str) -> Option<&'static ModuleDescriptor> {
    MODULES.iter().find(|m| m.id == id)
}

/// The resolved persona state: the active persona name plus per-module
/// toggle overrides. Plain data, host-testable, persisted to the
/// app-level settings document.
#[derive(Clone, Debug, PartialEq)]
pub struct PersonaState {
    /// The active persona name (one of [`PERSONA_CHOICES`]).
    pub active: String,
    /// Per-module visibility overrides (module id → enabled). A toggle
    /// wins over the persona default; toggles apply globally, not per
    /// persona (documented simplification).
    pub toggles: BTreeMap<String, bool>,
}

impl Default for PersonaState {
    /// The Custom fallback: no overrides, so every module shows its
    /// `enabled_by_default` visibility (today's UI for current modules).
    fn default() -> Self {
        Self {
            active: CUSTOM_PERSONA.to_string(),
            toggles: BTreeMap::new(),
        }
    }
}

/// The persona-default visibility of a module: named personas show the
/// modules whose `personas` list contains them; Custom shows each
/// module's `enabled_by_default`.
pub fn module_default_visible(module: &ModuleDescriptor, persona: &str) -> bool {
    if persona == CUSTOM_PERSONA {
        module.enabled_by_default
    } else {
        module.personas.contains(&persona)
    }
}

/// The direct visibility of a module before dependency requirements
/// are applied: a persisted toggle wins over the persona default.
fn module_direct_visible(module: &ModuleDescriptor, state: &PersonaState) -> bool {
    match state.toggles.get(module.id) {
        Some(enabled) => *enabled,
        None => module_default_visible(module, &state.active),
    }
}

/// Resolves module visibility and all transitive requirements for a
/// descriptor table. Requirements are additive: a visible module keeps
/// its own visibility and makes each known requirement visible too.
/// The fixed-point loop also terminates for dependency cycles.
fn resolved_module_ids_for(
    modules: &[ModuleDescriptor],
    state: &PersonaState,
) -> BTreeSet<&'static str> {
    let mut visible: BTreeSet<&'static str> = modules
        .iter()
        .filter(|module| module_direct_visible(module, state))
        .map(|module| module.id)
        .collect();
    loop {
        let mut changed = false;
        for module in modules {
            if !visible.contains(module.id) {
                continue;
            }
            for required in module.requires {
                if modules.iter().any(|candidate| candidate.id == *required)
                    && visible.insert(*required)
                {
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    visible
}

/// The resolved module ids, including transitive requirements.
pub fn resolved_module_ids(state: &PersonaState) -> BTreeSet<&'static str> {
    resolved_module_ids_for(MODULES, state)
}

/// The resolved visibility of a module, including requirements added
/// by other visible modules. Unknown descriptors retain the direct
/// fail-open behavior used by the app gates.
pub fn module_visible(module: &ModuleDescriptor, state: &PersonaState) -> bool {
    if module_by_id(module.id).is_none() {
        return module_direct_visible(module, state);
    }
    resolved_module_ids(state).contains(module.id)
}

/// Sets the active persona, validating the name against
/// [`PERSONA_CHOICES`].
pub fn set_active_persona(state: &mut PersonaState, name: &str) -> Result<(), String> {
    if PERSONA_CHOICES.contains(&name) {
        state.active = name.to_string();
        Ok(())
    } else {
        Err(format!("unknown persona '{name}'"))
    }
}

/// Sets a per-module toggle override, validating the module id.
pub fn set_module_toggle(
    state: &mut PersonaState,
    id: &str,
    enabled: bool,
) -> Result<(), String> {
    if module_by_id(id).is_none() {
        return Err(format!("unknown module '{id}'"));
    }
    state.toggles.insert(id.to_string(), enabled);
    Ok(())
}

/// The panel ids visible under the current state, in table order.
pub fn visible_panels(state: &PersonaState) -> Vec<PanelId> {
    let visible = resolved_module_ids(state);
    MODULES
        .iter()
        .filter(|m| visible.contains(m.id))
        .map(|m| m.panel)
        .collect()
}

/// The settings-document key holding the active persona name.
pub const PERSONA_SETTING_KEY: &str = "persona.active";

/// The settings-document key prefix for per-module toggles.
pub const MODULE_TOGGLE_KEY_PREFIX: &str = "module.";

/// The settings-document key for one module's toggle.
pub fn module_toggle_setting_key(id: &str) -> String {
    format!("{MODULE_TOGGLE_KEY_PREFIX}{id}")
}

/// Serializes the persona state into settings-document entries (the
/// caller merges them into the app-level settings map).
pub fn persona_state_to_settings(state: &PersonaState) -> Vec<(String, String)> {
    let mut entries = vec![(PERSONA_SETTING_KEY.to_string(), state.active.clone())];
    for (id, enabled) in &state.toggles {
        entries.push((module_toggle_setting_key(id), enabled.to_string()));
    }
    entries
}

/// Parses persona state from the app-level settings map. An unknown
/// persona name falls back to Custom; toggles for unknown modules and
/// malformed booleans are ignored (forward/backward compatibility —
/// the settings document is untrusted OPFS input).
pub fn persona_state_from_settings(settings: &BTreeMap<String, String>) -> PersonaState {
    let mut state = PersonaState::default();
    if let Some(name) = settings.get(PERSONA_SETTING_KEY) {
        // Invalid names leave the Custom default in place.
        let _ = set_active_persona(&mut state, name);
    }
    for module in MODULES {
        if let Some(raw) = settings.get(&module_toggle_setting_key(module.id)) {
            if let Ok(enabled) = raw.parse::<bool>() {
                state.toggles.insert(module.id.to_string(), enabled);
            }
        }
    }
    state
}

/// Merges a mount-time persona snapshot with newer per-key user choices.
/// Unchanged keys restore from `restored`; changed keys keep `current`.
pub fn merge_persona_restoration(
    mut restored: PersonaState,
    current: PersonaState,
    mount_revisions: &BTreeMap<String, u64>,
    current_revisions: &BTreeMap<String, u64>,
) -> PersonaState {
    if settings_key_changed(
        mount_revisions,
        current_revisions,
        PERSONA_SETTING_KEY,
    ) {
        restored.active = current.active;
    }
    for (id, enabled) in current.toggles {
        let key = module_toggle_setting_key(&id);
        if settings_key_changed(mount_revisions, current_revisions, &key) {
            restored.toggles.insert(id, enabled);
        }
    }
    restored
}

/// One row of the module-toggle UI: the module's identity, its
/// resolved visibility (what the checkbox shows), and whether a
/// persisted toggle override or another module's requirement
/// determines that visibility.
#[derive(Clone, Debug)]
pub struct ModuleToggleRow {
    pub id: &'static str,
    pub name: &'static str,
    /// Resolved visibility after dependency requirements are applied.
    pub checked: bool,
    /// Direct persona/toggle visibility before requirements are applied.
    pub direct_checked: bool,
    /// Whether a persisted toggle override is present for this module.
    pub is_override: bool,
    /// Visible modules that directly require this module.
    pub required_by: Vec<&'static str>,
}

/// Builds the module-toggle UI rows in table order from the current
/// persona state.
pub fn module_toggle_rows(state: &PersonaState) -> Vec<ModuleToggleRow> {
    let visible = resolved_module_ids(state);
    MODULES
        .iter()
        .map(|m| ModuleToggleRow {
            id: m.id,
            name: m.name,
            checked: visible.contains(m.id),
            direct_checked: module_direct_visible(m, state),
            is_override: state.toggles.contains_key(m.id),
            required_by: MODULES
                .iter()
                .filter(|candidate| {
                    visible.contains(candidate.id) && candidate.requires.contains(&m.id)
                })
                .map(|candidate| candidate.id)
                .collect(),
        })
        .collect()
}

/// The tooltip text explaining where a row's current visibility comes
/// from — surfaces global overrides and dependency requirements.
pub fn toggle_source_text(row: &ModuleToggleRow, active_persona: &str) -> String {
    let direct_text = if row.direct_checked { "on" } else { "off" };
    let resolved_text = if row.checked { "on" } else { "off" };
    if !row.required_by.is_empty() {
        let required_by = row.required_by.join(", ");
        if row.is_override {
            format!(
                "required by {required_by}; toggle override: {direct_text}; resolved visibility: {resolved_text}"
            )
        } else {
            format!(
                "required by {required_by}; {active_persona} default: {direct_text}; resolved visibility: {resolved_text}"
            )
        }
    } else if row.is_override {
        format!("toggle override: {direct_text}")
    } else {
        format!("{active_persona} default: {direct_text}")
    }
}

// ---------------------------------------------------------------------------
// Row sampling (#705, the `duckdb::sample` module): app-side integration.
// The engine returns sampled rows as a JSON array of objects keyed by the
// analytics schema's column names ("c{i}" text + "c{i}__num" number
// shadow); reconstructing a Grid from them is the app-side integration
// point. File sources (read_csv/read_parquet) additionally need worker-VFS
// registration, which is deferred — the UI samples the current grid via
// the Table source only.
// ---------------------------------------------------------------------------

/// Maximum accepted size of a sample result document.
const MAX_SAMPLE_JSON_BYTES: usize = 16 * 1024 * 1024;

/// Reconstructs a [`Grid`] from a `sample_json` result (#705).
///
/// `column_names` are the sampled grid's column names, in order; the
/// row objects carry the analytics schema's fields `"c{i}"` (rendered
/// text) and `"c{i}__num"` (finite-number shadow). Reconstruction rules:
/// a number shadow wins (the cell was a finite number), a JSON-null text
/// with a null shadow is a null cell, and any other text becomes a
/// string cell.
///
/// Fidelity caveats (the analytics schema is lossy — see the duckdb
/// module docs): booleans, dates and error cells come back as their
/// plain Display strings (the shape has no type tag), and recon/ext
/// data is not carried at all. Null vs empty string IS preserved (JSON
/// null vs `""`).
///
/// The input is untrusted (engine output over the glue bridge): shape,
/// field presence, finiteness and the row budget are all validated.
pub fn grid_from_sample_rows(json: &str, column_names: &[String]) -> Result<Grid, String> {
    if json.len() > MAX_SAMPLE_JSON_BYTES {
        return Err(format!(
            "sample result is {} bytes, exceeding the {MAX_SAMPLE_JSON_BYTES}-byte budget",
            json.len()
        ));
    }
    if column_names.is_empty() {
        return Err("sample result has no columns to reconstruct".to_string());
    }
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|e| format!("sample result: invalid JSON: {e}"))?;
    let rows = value
        .as_array()
        .ok_or_else(|| "sample result: expected a JSON array of rows".to_string())?;
    if rows.len() > IMPORT_ROW_BUDGET {
        return Err(format!(
            "sample result has {} rows, exceeding the {IMPORT_ROW_BUDGET}-row budget",
            rows.len()
        ));
    }
    let mut parsed_rows = Vec::with_capacity(rows.len());
    for (r, row) in rows.iter().enumerate() {
        let obj = row
            .as_object()
            .ok_or_else(|| format!("sample row {r}: not a JSON object"))?;
        let mut values = Vec::with_capacity(column_names.len());
        for i in 0..column_names.len() {
            let text_key = format!("c{i}");
            let num_key = format!("c{i}__num");
            let text = obj
                .get(&text_key)
                .ok_or_else(|| format!("sample row {r}: missing field \"{text_key}\""))?;
            let num = obj
                .get(&num_key)
                .ok_or_else(|| format!("sample row {r}: missing field \"{num_key}\""))?;
            let cell = match (text, num) {
                (_, serde_json::Value::Number(n)) => {
                    let f = n
                        .as_f64()
                        .ok_or_else(|| format!("sample row {r} column {i}: bad number shadow"))?;
                    if !f.is_finite() {
                        return Err(format!(
                            "sample row {r} column {i}: non-finite number shadow"
                        ));
                    }
                    CellValue::Number(f)
                }
                (serde_json::Value::Null, serde_json::Value::Null) => CellValue::Null,
                (serde_json::Value::String(s), serde_json::Value::Null) => {
                    CellValue::String(s.clone())
                }
                (t, n) => {
                    return Err(format!(
                        "sample row {r} column {i}: unexpected field shapes (text={t:?}, num={n:?})"
                    ))
                }
            };
            values.push(cell);
        }
        parsed_rows.push(Row::from_values(values));
    }
    let columns = ColumnModel::new(column_names.to_vec()).map_err(|e| e.to_string())?;
    Grid::with_rows(columns, parsed_rows).map_err(|e| e.to_string())
}

/// Parses the sampling UI inputs into a [`crate::duckdb::SampleMethod`]
/// (#705). `method` is one of `first`, `every-kth`, `reservoir-rows`,
/// `reservoir-percent`, `bernoulli`; `size_text` is the row count,
/// stride or percent depending on the method; `seed_text` is an
/// optional `u64` seed (reservoir/bernoulli only — ignored elsewhere).
pub fn parse_sample_method(
    method: &str,
    size_text: &str,
    seed_text: &str,
) -> Result<crate::duckdb::SampleMethod, String> {
    use crate::duckdb::{SampleMethod, SampleSize};
    let seed = match seed_text.trim() {
        "" => None,
        s => Some(
            s.parse::<u64>()
                .map_err(|_| format!("seed '{s}' is not an unsigned integer"))?,
        ),
    };
    let size = size_text.trim();
    let parse_count = |what: &str| -> Result<usize, String> {
        let n = size
            .parse::<usize>()
            .map_err(|_| format!("{what} '{size}' is not a positive integer"))?;
        if n == 0 {
            return Err(format!("{what} must be at least 1"));
        }
        Ok(n)
    };
    let parse_percent = || -> Result<f64, String> {
        let p = size
            .parse::<f64>()
            .map_err(|_| format!("percent '{size}' is not a number"))?;
        if !p.is_finite() || p <= 0.0 || p > 100.0 {
            return Err("percent must be in (0, 100]".to_string());
        }
        Ok(p)
    };
    match method {
        "first" => Ok(SampleMethod::First {
            rows: parse_count("row count")?,
        }),
        "every-kth" => Ok(SampleMethod::EveryKth {
            k: parse_count("stride")?,
        }),
        "reservoir-rows" => Ok(SampleMethod::Reservoir {
            size: SampleSize::Rows(parse_count("row count")?),
            seed,
        }),
        "reservoir-percent" => Ok(SampleMethod::Reservoir {
            size: SampleSize::Percent(parse_percent()?),
            seed,
        }),
        "bernoulli" => Ok(SampleMethod::Bernoulli {
            percent: parse_percent()?,
            seed,
        }),
        other => Err(format!("unknown sampling method '{other}'")),
    }
}

/// The plan for sampling a user-picked file (#705): where the upload
/// lands in OPFS, the worker-VFS path it is registered under, and the
/// sample source that reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct SampleFilePlan {
    /// OPFS root file name the upload is written to (dot-prefixed so it
    /// never lists as a project).
    pub opfs_name: String,
    /// Worker-VFS path the upload is registered under.
    pub vfs_path: String,
    /// The sample source reading the registered file.
    pub source: crate::duckdb::SampleSource,
}

/// Plans the file-source sampling flow for a picked file (#705):
/// `.parquet` → `read_parquet`; CSV/TSV (by extension or content
/// sniffing via [`detect_format`]) → `read_csv` with the matching
/// delimiter and a header row; anything else is rejected with a clear
/// error. Sampled rows from file sources are reconstructed with
/// [`refiners_core::importer::parse_project_grid_json`] (the row-object
/// matrix shape the glue returns), not [`grid_from_sample_rows`] —
/// file sources never pass through the analytics schema.
pub fn plan_sample_file(file_name: &str, preview: &str) -> Result<SampleFilePlan, String> {
    if file_name.to_lowercase().ends_with(".parquet") {
        let vfs_path = "/sample-input.parquet".to_string();
        return Ok(SampleFilePlan {
            opfs_name: ".sample-upload.parquet".to_string(),
            vfs_path: vfs_path.clone(),
            source: crate::duckdb::SampleSource::ReadParquet { path: vfs_path },
        });
    }
    let (delimiter, ext) = match detect_format(file_name, preview) {
        ImportFormatKind::Csv => (crate::duckdb::CsvDelimiter::Comma, "csv"),
        ImportFormatKind::Tsv => (crate::duckdb::CsvDelimiter::Tab, "tsv"),
        other => {
            return Err(format!(
                "cannot sample '{file_name}': detected format {} is not CSV, TSV or Parquet",
                other.label()
            ))
        }
    };
    let vfs_path = format!("/sample-input.{ext}");
    Ok(SampleFilePlan {
        opfs_name: format!(".sample-upload.{ext}"),
        vfs_path: vfs_path.clone(),
        source: crate::duckdb::SampleSource::ReadCsv {
            path: vfs_path,
            header: true,
            delimiter,
        },
    })
}

// ---------------------------------------------------------------------------
// Custom facet names (#1011): validation and display formatting for both
// semantics — (a) a custom panel label and (b) a per-value label overlay.
// The overlays use core's FacetValueLabels and persist via the OPFS
// facet_labels.json sidecar (see facet_labels_to_json/from_json below);
// the panel label itself is pure app UI state (core deliberately does
// not model it).
// ---------------------------------------------------------------------------

/// Maximum byte length of a custom facet name or value label.
pub const FACET_NAME_MAX_BYTES: usize = 200;

/// Validates a custom facet name / value label (#1011): trims
/// surrounding whitespace, rejects empty names and names over
/// [`FACET_NAME_MAX_BYTES`]. Returns the trimmed name.
pub fn validate_facet_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("facet name must not be empty".to_string());
    }
    if trimmed.len() > FACET_NAME_MAX_BYTES {
        return Err(format!(
            "facet name of {} bytes exceeds the {FACET_NAME_MAX_BYTES}-byte budget",
            trimmed.len()
        ));
    }
    Ok(trimmed.to_string())
}

/// Facet panel title (#1011a): the custom label when set, otherwise the
/// default `Facet — column "<name>"` title. The column name stays
/// visible so the label never hides which column is faceted.
pub fn facet_panel_title(column_name: &str, custom_label: Option<&str>) -> String {
    match custom_label {
        Some(label) if !label.is_empty() => {
            format!("Facet — {label} (column \"{column_name}\")")
        }
        _ => format!("Facet — column \"{column_name}\""),
    }
}

/// Display text for one facet value row (#1011b): the custom label
/// when present and non-empty, otherwise the raw value.
pub fn facet_value_display<'a>(value: &'a str, label: Option<&'a str>) -> &'a str {
    match label {
        Some(l) if !l.is_empty() => l,
        _ => value,
    }
}

/// Serializes the per-column facet value label overlays (#1011) for
/// the OPFS sidecar: `{"<column name>": {"<raw value>": "<label>"}}`.
/// Column names key the overlays so labels survive column reordering.
pub fn facet_labels_to_json(labels: &BTreeMap<String, FacetValueLabels>) -> serde_json::Value {
    let mut columns = serde_json::Map::new();
    for (column, overlay) in labels {
        columns.insert(column.clone(), overlay.to_json());
    }
    serde_json::Value::Object(columns)
}

/// Parses the sidecar shape produced by [`facet_labels_to_json`].
/// The input is untrusted (OPFS-loaded): non-JSON, non-object shapes,
/// invalid per-column overlays and oversized label sets are rejected
/// with a clear error rather than panicking or exhausting memory.
pub fn facet_labels_from_json(json: &str) -> Result<BTreeMap<String, FacetValueLabels>, String> {
    const MAX_LABEL_COLUMNS: usize = 1024;
    const MAX_LABELS_TOTAL: usize = 100_000;
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("facet labels: invalid JSON: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "facet labels: top level is not an object".to_string())?;
    if obj.len() > MAX_LABEL_COLUMNS {
        return Err(format!(
            "facet labels: {} columns exceed the {MAX_LABEL_COLUMNS}-column budget",
            obj.len()
        ));
    }
    let mut out = BTreeMap::new();
    let mut total = 0usize;
    for (column, overlay) in obj {
        let parsed = FacetValueLabels::from_json(overlay)
            .map_err(|e| format!("facet labels for column '{column}': {e}"))?;
        total += parsed.len();
        if total > MAX_LABELS_TOTAL {
            return Err(format!(
                "facet labels: more than {MAX_LABELS_TOTAL} labels in total"
            ));
        }
        if !parsed.is_empty() {
            out.insert(column.clone(), parsed);
        }
    }
    Ok(out)
}

/// A rendered facet-row selection used by the grid view. Matching by
/// display string preserves the facet's group across mixed cell types;
/// nulls remain excluded, as they are in the text facet itself.
#[derive(Clone, Debug, PartialEq)]
pub struct FacetFilter {
    pub col: usize,
    pub rendered: String,
}

/// A rendered facet-row choice sent from the view to the app, which
/// validates it against the current grid before storing the filter.
#[derive(Clone, Debug, PartialEq)]
pub struct FacetFilterRequest {
    pub col: usize,
    pub rendered: String,
}

/// Explicit target type for the inline typed cell editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellEditType {
    String,
    Number,
    Boolean,
    Date,
    Null,
}

impl CellEditType {
    pub const ALL: [CellEditType; 5] = [
        CellEditType::String,
        CellEditType::Number,
        CellEditType::Boolean,
        CellEditType::Date,
        CellEditType::Null,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CellEditType::String => "string",
            CellEditType::Number => "number",
            CellEditType::Boolean => "boolean",
            CellEditType::Date => "date",
            CellEditType::Null => "null",
        }
    }

    pub fn from_label(label: &str) -> Option<CellEditType> {
        Self::ALL.iter().copied().find(|t| t.label() == label)
    }

    pub fn of_value(value: &CellValue) -> Self {
        match value {
            CellValue::String(_) | CellValue::Error(_) => CellEditType::String,
            CellValue::Number(_) => CellEditType::Number,
            CellValue::Boolean(_) => CellEditType::Boolean,
            CellValue::Date(_) => CellEditType::Date,
            CellValue::Null => CellEditType::Null,
        }
    }
}

/// Validates and parses an inline cell editor string into the exact
/// [`CellValue`] variant requested by `value_type`.
pub fn parse_typed_cell_value(text: &str, value_type: CellEditType) -> Result<CellValue, String> {
    match value_type {
        CellEditType::Null => Ok(CellValue::Null),
        CellEditType::String => Ok(CellValue::string(text)),
        CellEditType::Number => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err("enter a valid finite number (or choose type 'null')".to_string());
            }
            let n = trimmed
                .parse::<f64>()
                .map_err(|_| format!("'{trimmed}' is not a valid number"))?;
            if !n.is_finite() {
                return Err(format!("'{trimmed}' must be a finite number"));
            }
            Ok(CellValue::number(n))
        }
        CellEditType::Boolean => {
            let lower = text.trim().to_ascii_lowercase();
            match lower.as_str() {
                "true" => Ok(CellValue::Boolean(true)),
                "false" => Ok(CellValue::Boolean(false)),
                _ => Err(format!(
                    "'{}' is not a valid boolean (use true or false)",
                    text.trim()
                )),
            }
        }
        CellEditType::Date => {
            let trimmed = text.trim();
            let normalized = if is_iso_date_only(trimmed) {
                format!("{trimmed}T00:00:00Z")
            } else if is_iso8601_utc_valid(trimmed) {
                trimmed.to_string()
            } else {
                return Err(format!(
                    "'{trimmed}' is not a valid ISO date (use YYYY-MM-DD or YYYY-MM-DDTHH:MM:SSZ)"
                ));
            };
            if !is_iso8601_utc_valid(&normalized) {
                return Err(format!("'{trimmed}' is not a valid ISO-8601 UTC date"));
            }
            Ok(CellValue::Date(normalized))
        }
    }
}

fn is_iso_date_only(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[8..10].iter().all(|c| c.is_ascii_digit())
        && matches!(s[5..7].parse::<u8>(), Ok(1..=12))
        && matches!(s[8..10].parse::<u8>(), Ok(1..=31))
}

fn is_iso8601_utc_valid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 20
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'Z'
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[8..10].iter().all(|c| c.is_ascii_digit())
        && b[11..13].iter().all(|c| c.is_ascii_digit())
        && b[14..16].iter().all(|c| c.is_ascii_digit())
        && b[17..19].iter().all(|c| c.is_ascii_digit())
        && matches!(s[5..7].parse::<u8>(), Ok(1..=12))
        && matches!(s[8..10].parse::<u8>(), Ok(1..=31))
        && matches!(s[11..13].parse::<u8>(), Ok(0..=23))
        && matches!(s[14..16].parse::<u8>(), Ok(0..=59))
        && matches!(s[17..19].parse::<u8>(), Ok(0..=59))
}

/// A direct typed edit requested by a grid cell.
#[derive(Clone, Debug, PartialEq)]
pub struct CellEditRequest {
    pub row: usize,
    pub col: usize,
    pub value: String,
    pub value_type: CellEditType,
}

/// Facet engine kinds exposed in the facet sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FacetKind {
    Text,
    Numeric,
    Boolean,
    Blank,
    Duplicates,
    Word,
    TextLength,
    CellType,
    HiddenChar,
    Star,
    Flag,
}

impl FacetKind {
    pub const ALL: [FacetKind; 11] = [
        FacetKind::Text,
        FacetKind::Numeric,
        FacetKind::Boolean,
        FacetKind::Blank,
        FacetKind::Duplicates,
        FacetKind::Word,
        FacetKind::TextLength,
        FacetKind::CellType,
        FacetKind::HiddenChar,
        FacetKind::Star,
        FacetKind::Flag,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FacetKind::Text => "Text",
            FacetKind::Numeric => "Numeric",
            FacetKind::Boolean => "Boolean",
            FacetKind::Blank => "Blank",
            FacetKind::Duplicates => "Duplicates",
            FacetKind::Word => "Word",
            FacetKind::TextLength => "Text length",
            FacetKind::CellType => "Cell type",
            FacetKind::HiddenChar => "Hidden characters",
            FacetKind::Star => "Star (rows)",
            FacetKind::Flag => "Flag (rows)",
        }
    }

    pub fn from_label(label: &str) -> Option<FacetKind> {
        Self::ALL.iter().copied().find(|k| k.label() == label)
    }

    pub fn is_row_level(self) -> bool {
        matches!(self, FacetKind::Star | FacetKind::Flag)
    }
}

/// One stacked facet card configuration in the multi-facet sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FacetConfig {
    pub id: u64,
    pub col: usize,
    pub kind: FacetKind,
}

pub const DEFAULT_GRID_PAGE_SIZE: usize = 200;
pub const MAX_GRID_PAGE_SIZE: usize = 1000;

/// Derived, non-history view state shared by both presentation modes.
#[derive(Clone, Debug, PartialEq)]
pub struct GridViewState {
    pub filter: Option<FacetFilter>,
    pub extra_filters: Vec<FacetFilter>,
    pub sort: Option<refiners_core::SortKey>,
    pub extra_sorts: Vec<refiners_core::SortKey>,
    pub page: usize,
    pub page_size: usize,
}

impl GridViewState {
    /// Returns `true` when any primary or stacked facet filter is active.
    pub fn has_any_filter(&self) -> bool {
        self.filter.is_some() || !self.extra_filters.is_empty()
    }

    /// Returns `true` when any primary or secondary sort criterion is active.
    pub fn has_any_sort(&self) -> bool {
        self.sort.is_some() || !self.extra_sorts.is_empty()
    }

    /// Returns the ordered sort key stack (primary followed by secondary keys).
    pub fn sort_keys(&self) -> Vec<refiners_core::SortKey> {
        let mut keys =
            Vec::with_capacity(usize::from(self.sort.is_some()) + self.extra_sorts.len());
        if let Some(primary) = self.sort {
            keys.push(primary);
        }
        keys.extend_from_slice(&self.extra_sorts);
        keys
    }

    /// Clears all primary and secondary sort criteria.
    pub fn clear_sort(&mut self) {
        self.sort = None;
        self.extra_sorts.clear();
    }

    /// Appends a sort key if its column is not already present in the stack.
    pub fn push_sort_key(&mut self, key: refiners_core::SortKey) -> bool {
        if self.sort.is_some_and(|k| k.column == key.column)
            || self.extra_sorts.iter().any(|k| k.column == key.column)
        {
            return false;
        }
        if self.sort.is_none() {
            self.sort = Some(key);
        } else {
            self.extra_sorts.push(key);
        }
        true
    }

    /// Reverses the direction of the sort key at `stack_idx` (0 = primary).
    pub fn toggle_sort_direction(&mut self, stack_idx: usize) -> bool {
        if stack_idx == 0 {
            if let Some(ref mut k) = self.sort {
                k.direction = k.direction.reversed();
                return true;
            }
            false
        } else if let Some(k) = self.extra_sorts.get_mut(stack_idx - 1) {
            k.direction = k.direction.reversed();
            true
        } else {
            false
        }
    }

    /// Removes the sort key at `stack_idx` (0 = primary, promoting the next key if any).
    pub fn remove_sort_key(&mut self, stack_idx: usize) -> bool {
        if stack_idx == 0 {
            if self.sort.is_some() {
                self.sort = if self.extra_sorts.is_empty() {
                    None
                } else {
                    Some(self.extra_sorts.remove(0))
                };
                return true;
            }
            false
        } else {
            let extra_idx = stack_idx - 1;
            if extra_idx < self.extra_sorts.len() {
                self.extra_sorts.remove(extra_idx);
                true
            } else {
                false
            }
        }
    }
}

impl Default for GridViewState {
    fn default() -> Self {
        Self {
            filter: None,
            extra_filters: Vec::new(),
            sort: None,
            extra_sorts: Vec::new(),
            page: 0,
            page_size: DEFAULT_GRID_PAGE_SIZE,
        }
    }
}

/// One bounded page of original grid-row indices.
#[derive(Clone, Debug, PartialEq)]
pub struct GridViewPage {
    pub rows: Vec<usize>,
    pub page: usize,
    pub page_count: usize,
    pub total_rows: usize,
}

/// Resolves a rendered text-facet choice to the display-group selection
/// used by filtering, transforms, and exports.
pub fn facet_filter_from_rendered(
    grid: &Grid,
    col: usize,
    rendered: &str,
) -> Option<FacetFilter> {
    match facet_value_selection(grid, col, rendered) {
        Some(refiners_core::transforms::FacetSelection::Rendered { col, rendered }) => {
            Some(FacetFilter { col, rendered })
        }
        _ => None,
    }
}

/// Converts the view filter to core's selection type.
pub fn facet_filter_selection(
    filter: &FacetFilter,
) -> refiners_core::transforms::FacetSelection {
    refiners_core::transforms::FacetSelection::Rendered {
        col: filter.col,
        rendered: filter.rendered.clone(),
    }
}

/// Returns rows matching a facet selection in the grid's current mode.
/// Rows mode preserves the flat core match. Records mode expands every
/// match to its complete record in original row order, including the
/// head and all continuation siblings.
pub fn matching_view_rows(
    grid: &Grid,
    selection: &refiners_core::transforms::FacetSelection,
) -> Result<Vec<usize>, String> {
    let matching =
        refiners_core::transforms::matching_rows(grid, selection).map_err(|e| e.to_string())?;
    if grid.mode() == GridMode::Rows {
        return Ok(matching);
    }
    let record_indices = grid.row_record_indices();
    let selected: BTreeSet<usize> = matching
        .iter()
        .filter_map(|&row| record_indices.get(row).copied())
        .collect();
    Ok(record_indices
        .iter()
        .enumerate()
        .filter_map(|(row, record)| selected.contains(record).then_some(row))
        .collect())
}

/// Returns original grid-row indices for the current filter(s) and optional
/// stable view-only sort. Filtering never clones or reorders the project
/// grid, so history and GREL row indices retain their original meaning.
/// Primary and stacked `extra_filters` compose with AND semantics.
/// Records mode filters and sorts complete records without interleaving.
pub fn grid_view_row_indices(grid: &Grid, view: &GridViewState) -> Result<Vec<usize>, String> {
    let has_filter = view.has_any_filter();
    let sort_keys = view.sort_keys();
    if !has_filter {
        return if sort_keys.is_empty() {
            Ok((0..grid.len()).collect())
        } else {
            refiners_core::sorted_grid_row_indices(grid, &sort_keys).map_err(|e| e.to_string())
        };
    }
    let mut iter = view.filter.iter().chain(view.extra_filters.iter());
    let first = iter.next().expect("has_any_filter is true");
    let mut filtered = matching_view_rows(grid, &facet_filter_selection(first))?;
    for extra in iter {
        if filtered.is_empty() {
            break;
        }
        let next = matching_view_rows(grid, &facet_filter_selection(extra))?;
        let mut mask = vec![false; grid.len()];
        for idx in next {
            if let Some(slot) = mask.get_mut(idx) {
                *slot = true;
            }
        }
        filtered.retain(|&idx| mask.get(idx).copied().unwrap_or(false));
    }
    if sort_keys.is_empty() || filtered.is_empty() {
        return Ok(filtered);
    }
    let sorted =
        refiners_core::sorted_grid_row_indices(grid, &sort_keys).map_err(|e| e.to_string())?;
    let mut allowed = vec![false; grid.len()];
    for idx in filtered {
        if let Some(slot) = allowed.get_mut(idx) {
            *slot = true;
        }
    }
    Ok(sorted
        .into_iter()
        .filter(|&index| allowed.get(index).copied().unwrap_or(false))
        .collect())
}

/// Returns one bounded page while preserving the full filtered/sorted
/// index stream for export and other non-visual consumers.
pub fn grid_view_page(
    grid: &Grid,
    view: &GridViewState,
) -> Result<GridViewPage, String> {
    grid_view_page_and_row_indices(grid, view).map(|(page, _)| page)
}

/// Returns both the bounded rendering page and the complete original-row
/// index stream in one pass, so export never mistakes a page for the view.
pub fn grid_view_page_and_row_indices(
    grid: &Grid,
    view: &GridViewState,
) -> Result<(GridViewPage, Vec<usize>), String> {
    let all = grid_view_row_indices(grid, view)?;
    let total_rows = all.len();
    let page_size = view.page_size.clamp(1, MAX_GRID_PAGE_SIZE);
    let page_count = if total_rows == 0 {
        0
    } else {
        (total_rows - 1) / page_size + 1
    };
    let page = if page_count == 0 {
        0
    } else {
        view.page.min(page_count - 1)
    };
    let start = page.saturating_mul(page_size);
    let rows = all
        .iter()
        .skip(start)
        .take(page_size)
        .copied()
        .collect();
    Ok((
        GridViewPage {
            rows,
            page,
            page_count,
            total_rows,
        },
        all,
    ))
}

/// Applies a direct text edit through `Operation::set_cell`, preserving
/// exact undo/redo of the prior value, reconciliation, and extension data.
/// Returns `false` without recording history when the value is unchanged.
pub fn apply_cell_edit_text(
    grid: &mut Grid,
    history: &mut History,
    row: usize,
    col: usize,
    text: &str,
) -> Result<bool, String> {
    let old = grid
        .row(row)
        .map_err(|e| e.to_string())?
        .get(col)
        .ok_or_else(|| format!("column {col} out of range"))?
        .value()
        .clone();
    let new = if text.is_empty() && !matches!(&old, CellValue::String(s) if s.is_empty()) {
        CellValue::Null
    } else {
        CellValue::string(text)
    };
    if old == new {
        return Ok(false);
    }
    let operation = Operation::set_cell(grid, row, col, new).map_err(|e| e.to_string())?;
    history.execute(operation, grid).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Applies a typed inline cell edit through `Operation::set_cell`,
/// preserving exact undo/redo of the prior value, reconciliation, and
/// extension data. Returns `false` without recording history when unchanged.
pub fn apply_cell_edit_typed(
    grid: &mut Grid,
    history: &mut History,
    row: usize,
    col: usize,
    text: &str,
    value_type: CellEditType,
) -> Result<bool, String> {
    let old = grid
        .row(row)
        .map_err(|e| e.to_string())?
        .get(col)
        .ok_or_else(|| format!("column {col} out of range"))?
        .value()
        .clone();
    let new = parse_typed_cell_value(text, value_type)?;
    if old == new {
        return Ok(false);
    }
    let operation = Operation::set_cell(grid, row, col, new).map_err(|e| e.to_string())?;
    history.execute(operation, grid).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Replaces every cell in `col` whose value equals `old_val` with `new_val`
/// in a single undoable `Operation::MassEdit` (preserving prior reconciliation
/// and extension data for undo). Returns `Ok(0)` without recording history
/// when `old_val == new_val` or no cells match.
pub fn apply_identical_cell_edit(
    grid: &mut Grid,
    history: &mut History,
    col: usize,
    old_val: &CellValue,
    new_val: CellValue,
) -> Result<usize, String> {
    let col_cnt = grid.column_model().len();
    if col >= col_cnt {
        return Err(err_col_oob(col, col_cnt));
    }
    if *old_val == new_val {
        return Ok(0);
    }
    let new_vals: Vec<(usize, CellValue)> = grid
        .rows()
        .iter()
        .enumerate()
        .filter_map(|(row_idx, row)| {
            let cell_val = row.get(col).map(|c| c.value()).unwrap_or(&CellValue::Null);
            if cell_val == old_val {
                Some((row_idx, new_val.clone()))
            } else {
                None
            }
        })
        .collect();
    if new_vals.is_empty() {
        return Ok(0);
    }
    history
        .exec_mass_edit(grid, col, new_vals)
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// DuckDB pushdown cache & result parsers (target-agnostic, host-tested)
// ---------------------------------------------------------------------------

/// Returns the first cached DuckDB table name that is fresh for `(rev, row_count, col_names)`.
pub fn cached_duckdb_table(
    rev: u64,
    row_count: usize,
    col_names: &[String],
) -> Option<&'static str> {
    const CANDIDATES: [&str; 3] = [
        crate::duckdb::DEFAULT_TABLE,
        "refine_search",
        "refine_csv_export",
    ];
    CANDIDATES
        .into_iter()
        .find(|table| crate::duckdb::is_table_fresh(table, rev, row_count, col_names))
}

/// Returns `true` when DuckDB's positional VARCHAR `ORDER BY ... ASC NULLS LAST, rowid ASC`
/// matches `refiners_core::sorted_grid_row_indices` byte-for-byte.
pub fn column_supports_duckdb_text_sort(
    grid: &Grid,
    col: usize,
    direction: refiners_core::SortDirection,
) -> bool {
    if grid.mode() != GridMode::Rows || direction != refiners_core::SortDirection::Ascending {
        return false;
    }
    if col >= grid.column_model().len() {
        return false;
    }
    grid.rows().iter().all(|row| {
        matches!(
            row.get(col).map(|c| c.value()),
            Some(CellValue::String(_) | CellValue::Null)
        )
    })
}

fn json_usize(v: &serde_json::Value) -> Option<usize> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .or_else(|| v.as_str().and_then(|s| s.parse::<usize>().ok()))
}

fn json_opt_f64(v: &serde_json::Value) -> Result<f64, String> {
    match v {
        serde_json::Value::Null => Ok(f64::NAN),
        other => other
            .as_f64()
            .ok_or_else(|| format!("expected number or null, got {other}")),
    }
}

/// Parses `duckdb::text_facet_column_json` output (`[{"val": ..., "cnt": ...}]`).
pub fn parse_duckdb_text_facet_json(json: &str) -> Result<Vec<(String, usize)>, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid DuckDB text facet JSON: {e}"))?;
    let rows = value
        .as_array()
        .ok_or_else(|| "DuckDB text facet JSON must be an array".to_string())?;
    let mut out = Vec::with_capacity(rows.len());
    for (idx, row) in rows.iter().enumerate() {
        let obj = row
            .as_object()
            .ok_or_else(|| format!("DuckDB text facet row {idx} is not an object"))?;
        let val = obj
            .get("val")
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("DuckDB text facet row {idx} missing string 'val'"))?;
        let cnt = obj
            .get("cnt")
            .and_then(json_usize)
            .ok_or_else(|| format!("DuckDB text facet row {idx} missing integer 'cnt'"))?;
        out.push((val.to_string(), cnt));
    }
    Ok(out)
}

/// Parses `duckdb::numeric_facet_column_json` output into `NumericFacetStats`.
pub fn parse_duckdb_numeric_facet_json(json: &str) -> Result<NumericFacetStats, String> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|e| format!("invalid DuckDB numeric facet JSON: {e}"))?;
    let rows = value
        .as_array()
        .ok_or_else(|| "DuckDB numeric facet JSON must be an array".to_string())?;
    let Some(first) = rows.first() else {
        return Ok(NumericFacetStats {
            count: 0,
            null_count: 0,
            non_numeric_count: 0,
            min: f64::NAN,
            max: f64::NAN,
            mean: f64::NAN,
            buckets: Vec::new(),
        });
    };
    let obj = first
        .as_object()
        .ok_or_else(|| "DuckDB numeric facet row 0 is not an object".to_string())?;
    let count = obj
        .get("count")
        .and_then(json_usize)
        .ok_or_else(|| "DuckDB numeric facet missing 'count'".to_string())?;
    let null_count = obj
        .get("null_count")
        .and_then(json_usize)
        .ok_or_else(|| "DuckDB numeric facet missing 'null_count'".to_string())?;
    let non_numeric_count = obj
        .get("non_numeric_count")
        .and_then(json_usize)
        .ok_or_else(|| "DuckDB numeric facet missing 'non_numeric_count'".to_string())?;
    let min = obj
        .get("min")
        .map(json_opt_f64)
        .transpose()?
        .unwrap_or(f64::NAN);
    let max = obj
        .get("max")
        .map(json_opt_f64)
        .transpose()?
        .unwrap_or(f64::NAN);
    let mean = obj
        .get("avg")
        .map(json_opt_f64)
        .transpose()?
        .unwrap_or(f64::NAN);
    let mut buckets = Vec::new();
    if count > 0 {
        for (idx, row) in rows.iter().enumerate() {
            let bobj = row
                .as_object()
                .ok_or_else(|| format!("DuckDB numeric facet row {idx} is not an object"))?;
            if matches!(bobj.get("bucket_idx"), None | Some(serde_json::Value::Null)) {
                continue;
            }
            let lo = bobj
                .get("lo")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| format!("DuckDB numeric facet bucket {idx} missing 'lo'"))?;
            let hi = bobj
                .get("hi")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| format!("DuckDB numeric facet bucket {idx} missing 'hi'"))?;
            let bc = bobj
                .get("bucket_count")
                .and_then(json_usize)
                .ok_or_else(|| {
                    format!("DuckDB numeric facet bucket {idx} missing 'bucket_count'")
                })?;
            buckets.push((lo, hi, bc));
        }
    }
    Ok(NumericFacetStats {
        count,
        null_count,
        non_numeric_count,
        min,
        max,
        mean,
        buckets,
    })
}

/// Parses `duckdb::sort_page_json` output (`[{"__row": ..., ...}]`) into original 0-based row indices.
pub fn parse_duckdb_sort_page_rows(json: &str) -> Result<Vec<usize>, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid DuckDB sort page JSON: {e}"))?;
    let rows = value
        .as_array()
        .ok_or_else(|| "DuckDB sort page JSON must be an array".to_string())?;
    let mut out = Vec::with_capacity(rows.len());
    for (idx, row) in rows.iter().enumerate() {
        let obj = row
            .as_object()
            .ok_or_else(|| format!("DuckDB sort page row {idx} is not an object"))?;
        let r = obj
            .get("__row")
            .and_then(json_usize)
            .ok_or_else(|| format!("DuckDB sort page row {idx} missing integer '__row'"))?;
        out.push(r);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Facet-value-click mass edit (parity §1.3): a clicked text
// facet row opens an inline form whose GREL expression is applied to only
// the matching rows, through core's transforms::transform_matching_rows
// (recorded as one plain Operation::MassEdit, so the existing undo/redo
// buttons work). The selection is resolved here from the row's RENDERED
// value, because the facet groups cells by their Display string.
// ---------------------------------------------------------------------------

/// A facet-value-click mass edit request, sent from the facet panel
/// (views.rs) to the app shell (app.rs), which owns the grid and
/// history signals.
#[derive(Clone, Debug, PartialEq)]
pub struct FacetMassEdit {
    /// The facet column index (the selection's column).
    pub facet_col: usize,
    /// The clicked facet row's rendered value.
    pub rendered: String,
    /// The column the expression transforms (may differ from the
    /// facet column).
    pub target_col: usize,
    /// The GREL expression.
    pub expr: String,
    /// The on-error policy for the matching rows.
    pub on_error: OnError,
}

/// Resolves a clicked text-facet row to core's rendered `FacetSelection`.
///
/// The text facet groups cells by their rendered (Display) value, so the
/// selection preserves that entire group even when different types render
/// identically (for example Number(1.0) and String("1")). Nulls are skipped
/// deliberately: `text_facet` skips them, and null renders as "" exactly
/// like an empty string. Returns `None` when no non-null cell renders as
/// `rendered` (a stale facet row).
pub fn facet_value_selection(
    grid: &Grid,
    col: usize,
    rendered: &str,
) -> Option<refiners_core::transforms::FacetSelection> {
    if col >= grid.column_model().len() {
        return None;
    }
    for row in grid.rows() {
        let Some(cell) = row.get(col) else {
            continue;
        };
        let value = cell.value();
        if *value != CellValue::Null && value.to_string() == rendered {
            return Some(refiners_core::transforms::FacetSelection::Rendered {
                col,
                rendered: rendered.to_string(),
            });
        }
    }
    None
}

/// Applies a GREL expression to the rows matching a clicked facet
/// value, as one undoable history entry. `target_col` is the column
/// the expression transforms; it may differ from the facet column
/// (facet on one column, edit another). Returns the number of cells
/// actually changed — an empty match or an all-no-op transform
/// returns `Ok(0)` and records no history entry. A stale facet value
/// and an out-of-range target column are errors; a failing expression
/// leaves the grid untouched (core semantics).
pub fn apply_facet_value_transform(
    grid: &mut Grid,
    history: &mut History,
    facet_col: usize,
    rendered: &str,
    target_col: usize,
    expr: &str,
    on_error: OnError,
) -> Result<usize, String> {
    let selection = facet_value_selection(grid, facet_col, rendered).ok_or_else(|| {
        format!(
            "no cell in column {facet_col} renders as '{rendered}' — the facet may be stale; click the value again"
        )
    })?;
    if target_col >= grid.column_model().len() {
        return Err(format!(
            "column {target_col} out of range ({} columns)",
            grid.column_model().len()
        ));
    }
    let options = TransformOptions { on_error };
    let rows = matching_view_rows(grid, &selection)?;
    refiners_core::transforms::transform_rows(
        grid, history, &rows, target_col, expr, &options,
    )
    .map_err(|e| e.to_string())
}

/// Applies a GREL expression to the rows selected by an active raw
/// facet filter, recording one ordinary undoable MassEdit.
pub fn apply_facet_filter_transform(
    grid: &mut Grid,
    history: &mut History,
    filter: &FacetFilter,
    target_col: usize,
    expr: &str,
    on_error: OnError,
) -> Result<usize, String> {
    if target_col >= grid.column_model().len() {
        return Err(format!(
            "column {target_col} out of range ({} columns)",
            grid.column_model().len()
        ));
    }
    let options = TransformOptions { on_error };
    let selection = facet_filter_selection(filter);
    let rows = matching_view_rows(grid, &selection)?;
    refiners_core::transforms::transform_rows(
        grid, history, &rows, target_col, expr, &options,
    )
    .map_err(|e| e.to_string())
}

/// Previews a transform over a precomputed slice of original row indices.
pub fn preview_rows_slice(
    grid: &Grid,
    rows: &[usize],
    col: usize,
    expr: &str,
    on_error: OnError,
    limit: usize,
) -> Result<Vec<TransformPreviewRow>, String> {
    let sample_rows: Vec<usize> = rows.iter().copied().take(limit).collect();
    let sample = slice_grid_rows(grid, &sample_rows)?;
    let values = transform_column_with_options(&sample, col, expr, &TransformOptions { on_error })
        .map_err(|e| e.to_string())?;
    let mut preview = Vec::with_capacity(sample_rows.len());
    for (row, value) in sample_rows.into_iter().zip(values) {
        let before = grid
            .row(row)
            .ok()
            .and_then(|r| r.get(col))
            .map(|c| preview_pair_text(c.value()))
            .unwrap_or_default();
        preview.push(TransformPreviewRow {
            row,
            before,
            after: preview_pair_text(&value),
        });
    }
    Ok(preview)
}

/// Previews a transform over only the active facet-filter rows. The
/// returned row numbers are original grid indices, not positions in a
/// filtered clone, and no history is recorded.
pub fn preview_facet_filter_transform(
    grid: &Grid,
    filter: &FacetFilter,
    col: usize,
    expr: &str,
    on_error: OnError,
    limit: usize,
) -> Result<Vec<TransformPreviewRow>, String> {
    let rows = matching_view_rows(grid, &facet_filter_selection(filter))?;
    preview_rows_slice(grid, &rows, col, expr, on_error, limit)
}

// ---------------------------------------------------------------------------
// Column profiling panel: display helpers over
// refiners_core's profiling module (profile_grid / ColumnProfile). The
// panel recomputes profiles once per grid change — a dioxus memo in
// app.rs keyed on the grid signal calls profile_panel_data — so these
// helpers only shape already-computed profiles for display.
// Everything is non-mutating.
// ---------------------------------------------------------------------------

/// How many top values the profiling table lists per column.
pub const PROFILE_TOP_VALUES_SHOWN: usize = 3;

/// Maximum characters of one top value before it is truncated.
pub const PROFILE_VALUE_MAX_CHARS: usize = 24;

/// Computes the profiling panel's data: one [`ColumnProfile`] per
/// column via core's `profile_grid`, with errors mapped to display
/// strings. Called from the grid-keyed memo in app.rs, so it runs
/// once per grid change rather than once per render.
pub fn profile_panel_data(grid: &Grid) -> Result<Vec<ColumnProfile>, String> {
    refiners_core::profile_grid(grid).map_err(|e| e.to_string())
}

/// The panel's summary caption: "3 columns · 2 with quality issues".
pub fn profile_summary(profiles: &[ColumnProfile]) -> String {
    let issues = profiles.iter().filter(|p| p.has_issues()).count();
    format!(
        "{} column{} · {issues} with quality issues",
        profiles.len(),
        if profiles.len() == 1 { "" } else { "s" }
    )
}

/// Formats a non-negative count with thousands separators (`10000` -> `"10,000"`).
pub fn format_count(n: usize) -> String {
    let s = n.to_string();
    let len = s.len();
    if len <= 3 {
        return s;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Condenses an encoding suffix such as `" — detected: UTF-8 (heuristic)"`
/// into a compact tag (`" · UTF-8"`). Returns empty for an empty note.
pub fn short_encoding_tag(note: &str) -> String {
    let trimmed = note
        .trim()
        .trim_start_matches('—')
        .trim_start_matches('-')
        .trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let stripped = trimmed
        .strip_prefix("detected:")
        .map(str::trim)
        .unwrap_or(trimmed);
    let label = stripped
        .split(" (")
        .next()
        .map(str::trim)
        .unwrap_or(stripped);
    if label.is_empty() {
        String::new()
    } else {
        format!(" · {label}")
    }
}

/// Formats a percentage for the profiling table: whole numbers
/// render without a decimal ("20%"), fractions with one ("12.5%").
pub fn format_profile_percent(percent: f64) -> String {
    if (percent - percent.round()).abs() < 1e-9 {
        format!("{:.0}%", percent.round())
    } else {
        format!("{percent:.1}%")
    }
}

/// Formats the top-values cell: "Alice ×2, Bob ×1" — up to
/// [`PROFILE_TOP_VALUES_SHOWN`] entries, each value truncated to
/// [`PROFILE_VALUE_MAX_CHARS`] characters; empty strings render as
/// `(empty)` so a blank value is visible in the list.
pub fn format_profile_top_values(top_values: &[(String, usize)]) -> String {
    if top_values.is_empty() {
        return "(none)".to_string();
    }
    top_values
        .iter()
        .take(PROFILE_TOP_VALUES_SHOWN)
        .map(|(value, count)| format!("{} ×{count}", profile_value_text(value)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Formats the numeric-stats cell: "min 25 · mean 30.25 · max 35 (n=4)".
pub fn format_profile_numeric(stats: &NumericFacetStats) -> String {
    format!(
        "min {} · mean {} · max {} (n={})",
        format_profile_number(stats.min),
        format_profile_number(stats.mean),
        format_profile_number(stats.max),
        stats.count
    )
}

/// One top value's display text: empty strings as `(empty)`, long
/// values truncated with an ellipsis (char-based, UTF-8 safe).
fn profile_value_text(value: &str) -> String {
    if value.is_empty() {
        return "(empty)".to_string();
    }
    if value.chars().count() > PROFILE_VALUE_MAX_CHARS {
        let truncated: String = value.chars().take(PROFILE_VALUE_MAX_CHARS).collect();
        format!("{truncated}…")
    } else {
        value.to_string()
    }
}

/// Formats one numeric stat compactly: integral values without a
/// decimal point, others with two.
fn format_profile_number(value: f64) -> String {
    if value.is_finite() && (value - value.round()).abs() < 1e-9 {
        format!("{:.0}", value.round())
    } else {
        format!("{value:.2}")
    }
}

// ---------------------------------------------------------------------------
// RDF export (#4518): the kind, syntax choice, prefixes and filename
// logic are app-layer and host-tested here; the triple generation
// itself lives in core's rdf_export module, dispatched through
// `grid_to_rdf` with core's `RdfSyntax` (the single source of truth
// for the syntax enum — the app-layer helpers below are free
// functions because inherent impls on a foreign type are impossible).
// ---------------------------------------------------------------------------

/// All RDF syntaxes, in UI order. Mirrors core's `RdfSyntax`
/// variants; core's enum is the single source of truth.
pub const RDF_SYNTAXES: [RdfSyntax; 4] = [
    RdfSyntax::NTriples,
    RdfSyntax::Turtle,
    RdfSyntax::RdfXml,
    RdfSyntax::JsonLd,
];

/// Human-readable label for the syntax radio buttons.
pub fn rdf_syntax_label(syntax: RdfSyntax) -> &'static str {
    match syntax {
        RdfSyntax::NTriples => "N-Triples",
        RdfSyntax::Turtle => "Turtle",
        RdfSyntax::RdfXml => "RDF/XML",
        RdfSyntax::JsonLd => "JSON-LD",
    }
}

/// File extension for the chosen syntax. N-Triples and RDF/XML share
/// `.rdf` (filename continuity with the original N-Triples-only
/// exporter; the strict `.nt` alternative was declined).
pub fn rdf_syntax_extension(syntax: RdfSyntax) -> &'static str {
    match syntax {
        RdfSyntax::NTriples | RdfSyntax::RdfXml => "rdf",
        RdfSyntax::Turtle => "ttl",
        RdfSyntax::JsonLd => "jsonld",
    }
}

/// MIME type for the chosen syntax, used for the download Blob.
pub fn rdf_syntax_mime_type(syntax: RdfSyntax) -> &'static str {
    match syntax {
        RdfSyntax::NTriples => "application/n-triples",
        RdfSyntax::Turtle => "text/turtle",
        RdfSyntax::RdfXml => "application/rdf+xml",
        RdfSyntax::JsonLd => "application/ld+json",
    }
}

/// Download filename for an export (#4518): the kind's default,
/// except RDF where the chosen syntax decides the extension
/// (`.rdf` for N-Triples and RDF/XML, `.ttl` for Turtle, `.jsonld`
/// for JSON-LD).
pub fn export_filename(kind: ExporterKind, opts: &ExportOptions) -> String {
    if kind == ExporterKind::Rdf {
        return format!("refiners-export.{}", rdf_syntax_extension(opts.rdf_syntax));
    }
    kind.default_filename()
}

/// Deterministic zero-latency quick actions offered beside inline AI suggestions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickAction {
    pub label: &'static str,
    pub expr: &'static str,
    pub title: &'static str,
}

pub const DETERMINISTIC_QUICK_ACTIONS: &[QuickAction] = &[
    QuickAction {
        label: "Trim",
        expr: "value.trim()",
        title: "Strip leading and trailing whitespace",
    },
    QuickAction {
        label: "Titlecase",
        expr: "value.trim().toTitlecase()",
        title: "Trim and capitalize each word",
    },
    QuickAction {
        label: "Unescape HTML",
        expr: "value.unescape('html')",
        title: "Decode HTML entities such as &amp;",
    },
    QuickAction {
        label: "Clean ORCID",
        expr: "value.replace('https://orcid.org/', '').trim().toUppercase()",
        title: "Strip ORCID URL prefix and uppercase trailing X",
    },
    QuickAction {
        label: "ISO date",
        expr: "value.toDate('yyyy-MM-dd', 'MM/dd/yyyy').toString('yyyy-MM-dd')",
        title: "Normalize YYYY-MM-DD and MM/DD/YYYY dates to ISO",
    },
    QuickAction {
        label: "URL host",
        expr: "value.parseUri().host",
        title: "Extract hostname from URL values",
    },
];

/// Parsed structured suggestion returned by a local or remote LLM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiSuggestion {
    pub op: String,
    pub expr: String,
    pub note: String,
}

/// Builds a compact, concrete 1-shot prompt for local-only inline LLM suggestions
/// (avoids abstract placeholder strings that ~1.5B quantized models echo verbatim).
pub fn build_local_suggest_prompt(
    kind: &str,
    column: &str,
    samples: &[String],
    goal: &str,
) -> (String, String) {
    let sample_str = samples
        .iter()
        .take(3)
        .map(|s| format!("{s:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    if kind == "sql" {
        let sys = "Return only JSON with keys op, expr, note. Example: {\"op\":\"sql\",\"expr\":\"SELECT * FROM refine_sql_named WHERE amount < 0\",\"note\":\"Find negative rows\"}. Table name is refine_sql_named.";
        let usr = format!("Column: {column} | Samples: [{sample_str}] | Goal: {goal}");
        (sys.to_string(), usr)
    } else {
        let sys = "Return only JSON with keys op, expr, note using OpenRefine GREL (variable is value). Example: {\"op\":\"grel\",\"expr\":\"value.trim().toTitlecase()\",\"note\":\"Trim and titlecase\"}.";
        let usr = format!("Column: {column} | Samples: [{sample_str}] | Goal: {goal}");
        (sys.to_string(), usr)
    }
}

/// Strips optional markdown code fences and parses a structured AI suggestion,
/// rejecting echoed template placeholders from small quantized models.
pub fn parse_ai_suggestion(raw: &str) -> Result<AiSuggestion, String> {
    let mut text = raw.trim();
    if let Some(after_open) = text.strip_prefix("```") {
        let body = after_open
            .split_once('\n')
            .map(|(_, rest)| rest)
            .unwrap_or(after_open);
        text = body.trim().strip_suffix("```").unwrap_or(body).trim();
    }
    let val: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| format!("AI reply was not valid JSON: {e}"))?;
    let op = val
        .get("op")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let expr = val
        .get("expr")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let note = val
        .get("note")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if op.is_empty() || op.contains('|') {
        return Err(format!("AI returned an invalid op placeholder: '{op}'"));
    }
    if expr.is_empty() || expr == note {
        return Err("AI returned an empty or unusable expression".to_string());
    }
    let clean_note = if note == "<=12 words" {
        String::new()
    } else {
        note
    };
    Ok(AiSuggestion {
        op,
        expr,
        note: clean_note,
    })
}

/// Toggles the starred state on `row_index`. Returns the new state, or
/// `None` if the row index is out of bounds.
pub fn toggle_row_star(grid: &mut Grid, row_index: usize) -> Option<bool> {
    let row = grid.row_mut(row_index).ok()?;
    let next = !row.starred();
    row.set_starred(next);
    Some(next)
}

/// Toggles the flagged state on `row_index`. Returns the new state, or
/// `None` if the row index is out of bounds.
pub fn toggle_row_flag(grid: &mut Grid, row_index: usize) -> Option<bool> {
    let row = grid.row_mut(row_index).ok()?;
    let next = !row.flagged();
    row.set_flagged(next);
    Some(next)
}

/// Returns the built-in GREL function reference text (generated from
/// `refiners_core::grel_reference::GREL_REFERENCE`).
pub fn grel_reference_text() -> &'static str {
    refiners_core::grel_reference::GREL_REFERENCE
}

/// Built-in synthetic starter datasets shown in the first-run empty state
/// (100% synthetic RFC 2606 / 555-01xx records matching `toy-samples/`).
#[derive(Clone, Copy, Debug)]
pub struct SampleDataset {
    pub id: &'static str,
    pub persona: &'static str,
    pub filename: &'static str,
    pub csv: &'static str,
}

pub const SAMPLE_DATASETS: &[SampleDataset] = &[
    SampleDataset {
        id: "librarian",
        persona: "Librarian",
        filename: "librarian-sample.csv",
        csv: "001,100$a,245$a,260$b,260$c,subject\n10001,\"  austen, jane  \",\"Pride and Prejudice\",Penguin Classics,2003,Fiction\n10002,\"Austen, Jane\",\"pride and prejudice\",\"penguin classics\",2003,fiction\n10003,\"bronte, charlotte\",\"Jane Eyre\",\"Oxford Univ. Press\",2008,Fiction\n10004,\"Brontë, Charlotte\",\"Jane Eyre  \",\"Oxford University Press\",2008,Gothic fiction\n10005,\"shelley, mary\",\"Frankenstein\",\"Penguin  Classics\",2018,Sci-Fi\n",
    },
    SampleDataset {
        id: "government",
        persona: "Government",
        filename: "government-sample.csv",
        csv: "record_id,agency,vendor_name,contact_email,award_date,amount,city,notes\nGOV-001,\"  dept of public works  \",\"Acme Paving LLC\",\"billing@example.org\",\"2025-01-15\",45200.50,Springfield,\"FY25 Q1 &amp; Q2\"\nGOV-002,\"Dept. of Public Works\",\"ACME PAVING, L.L.C.\",\"ap@example.org\",\"01/15/2025\",45200.50,springfield,\"duplicate check\"\nGOV-003,\"IT department\",\"CloudBridge Systems\",\"admin@example.org\",\"2025-04-02\",22000,North Haverbrook,\"security audit\"\nGOV-004,\"Information Technology\",\"Cloudbridge Systems LLC\",\"ops@example.org\",\"04/10/2025\",15000,North Haverbrook,\"\"\n",
    },
    SampleDataset {
        id: "finance",
        persona: "Finance",
        filename: "finance-sample.csv",
        csv: "txn_id,posting_date,vendor,cost_center,amount,currency,status,memo\nTX-1001,2025-01-05,\"  northwind cloud  \",ENG-01,1250.00,USD,posted,\"Hosting &amp; DNS\"\nTX-1002,2025-01-05,\"Northwind Cloud Inc.\",eng-01,1250.00,usd,posted,\"duplicate check\"\nTX-1003,01/12/2025,\"Acme Legal LLP\",ADM-01,4800.00,USD,approved,\"Q1 retainer\"\nTX-1004,2025-01-25,\"Acme Legal\",ADM-01,-400.00,USD,posted,\"credit memo\"\n",
    },
    SampleDataset {
        id: "researcher",
        persona: "Researcher",
        filename: "researcher-sample.csv",
        csv: "paper_id,author,orcid,affiliation,year,title,doi_url\nP-01,\"  kim, mina  \",0000-0002-1825-0097,\"State Univ.\",2022,\"Open Data Cleaning Workflows\",https://doi.org/10.5555/example.001\nP-02,\"Kim, Mina\",https://orcid.org/0000-0002-1825-0097,\"State University\",2023,\"Evaluating Faceted Browsing\",https://doi.org/10.5555/example.002\nP-03,\"santos, elena\",0000-0002-1694-233x,\"Coastal Univ\",2020,\"Tidy Archival Metadata\",https://doi.org/10.5555/example.005\nP-04,\"Santos, Elena\",0000-0002-1694-233X,\"Coastal University\",2020,\"Tidy Archival Metadata\",https://doi.org/10.5555/example.005\n",
    },
    SampleDataset {
        id: "general",
        persona: "General",
        filename: "general-sample.csv",
        csv: "reg_id,full_name,email,city,state,signup_date,ticket_type,notes\nR-01,\"  alice rivera  \",alice@example.org,austin,TX,2025-03-01,Standard,\"Vegan &amp; nut-free\"\nR-02,\"Alice Rivera\",ALICE@example.org,\"Austin \",tx,03/01/2025,standard,\"duplicate?\"\nR-03,\"ben chen\",ben@example.org,seattle,WA,2025-03-04,VIP,\"Early bird\"\nR-04,\"Ben  Chen\",ben@example.org,Seattle,wa,2025-03-05,vip,\"\"\n",
    },
    SampleDataset {
        id: "data-engineer",
        persona: "Data Engineer",
        filename: "data-engineer-sample.csv",
        csv: "event_id,service,env,status_code,latency_ms,payload_url,user_email,error_msg\nE-001,\"  auth-api  \",prod,200,42,\"https://api.example.org/v1/login?ref=web\",u1@example.org,\"\"\nE-002,\"Auth-API\",PROD,200,38,\"https://api.example.org/v1/login?ref=app\",u2@example.org,\"\"\nE-003,\"ingest-worker\",staging,500,1240,\"https://api.example.org/v1/ingest\",u3@example.org,\"timeout &amp; retry\"\nE-004,\"query-api\",dev,200,67,\"https://api.example.org/v1/sql?debug=1\",u7@example.org,\"\"\n",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn records_fixture() -> Grid {
        let columns = ColumnModel::new(vec![
            "key".to_string(),
            "facet".to_string(),
            "target".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("B"),
                CellValue::string("same"),
                CellValue::string("b0"),
            ]),
            Row::from_values(vec![
                CellValue::string(""),
                CellValue::string("b-cont"),
                CellValue::string("b1"),
            ]),
            Row::from_values(vec![
                CellValue::string("A"),
                CellValue::string("other"),
                CellValue::string("a0"),
            ]),
            Row::from_values(vec![
                CellValue::string(""),
                CellValue::string("same"),
                CellValue::string("a1"),
            ]),
            Row::from_values(vec![
                CellValue::string("C"),
                CellValue::string("other"),
                CellValue::string("c0"),
            ]),
            Row::from_values(vec![
                CellValue::string(""),
                CellValue::string("c-cont"),
                CellValue::string("c1"),
            ]),
        ];
        let mut grid = Grid::with_rows(columns, rows).unwrap();
        grid.set_mode(GridMode::Records);
        grid
    }

    #[test]
    fn demo_grid_shape() {
        let grid = demo_grid();
        assert_eq!(grid.len(), 5);
        assert_eq!(grid.column_model().len(), 3);
        assert_eq!(grid.records().len(), 3);
        assert_eq!(grid.mode(), GridMode::Rows);
    }

    #[test]
    fn toggle_mode_flips_between_rows_and_records() {
        let mut grid = demo_grid();
        toggle_mode(&mut grid);
        assert_eq!(grid.mode(), GridMode::Records);
        toggle_mode(&mut grid);
        assert_eq!(grid.mode(), GridMode::Rows);
    }

    #[test]
    fn import_csv_text_uses_default_options() {
        let grid = import_csv_text("name,dept\nAlice,Eng\nBob,Sales\n").unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(grid.column_model().len(), 2);
        assert_eq!(grid.column_model().name(0).unwrap(), "name");
        assert_eq!(grid.column_model().name(1).unwrap(), "dept");
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
    }

    #[test]
    fn configured_csv_options_cover_header_skip_and_inference() {
        let mut config = ImportConfig {
            csv_header: CsvHeaderMode::Selected,
            csv_header_row: 2,
            csv_skip_rows: 1,
            csv_infer_numbers: false,
            ..Default::default()
        };
        let parsed = parse_configured_import(
            &config,
            "junk0\njunk1\nname,value\nAlice,001\n",
            &[],
            "",
            None,
        )
        .unwrap();
        assert_eq!(parsed.grid.len(), 1);
        assert_eq!(parsed.grid.column_model().names(), &["name", "value"]);
        assert_eq!(
            parsed.grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("001")
        );
        assert!(config.requires_rust());

        config.csv_header = CsvHeaderMode::None;
        config.csv_skip_rows = 0;
        let no_header = parse_configured_import(&config, "x,1\ny,2\n", &[], "", None).unwrap();
        assert_eq!(no_header.grid.len(), 2);
        assert_eq!(
            no_header.grid.column_model().names(),
            &["Column 1", "Column 2"]
        );

        config.csv_header = CsvHeaderMode::Selected;
        config.csv_header_row = 0;
        let parse_error = parse_configured_import(&config, "a\n1\n", &[], "", None)
            .err()
            .unwrap();
        let preview_error = preview_configured_import(&config, "a\n1\n", &[], "", 8)
            .err()
            .unwrap();
        assert_eq!(parse_error, preview_error);
    }

    #[test]
    fn configured_json_path_depth_and_trimming_match_full_preview() {
        let mut config = ImportConfig {
            format: ImportFormatKind::Json,
            ..ImportConfig::default()
        };
        config.json_record_path = r#"["a/b","rows"]"#.to_string();
        config.json_trim_strings = true;
        config.json_max_depth = 2;
        let text = r#"{"a/b":{"rows":[{"name":" Alice ","n":1},{"name":" Bob ","n":2}]}}"#;
        assert_eq!(
            parse_json_record_path(&config.json_record_path).unwrap(),
            vec!["a/b", "rows"]
        );
        assert!(parse_json_record_path(r#"["a",1]"#).is_err());
        assert!(parse_json_record_path("a/b").is_err());

        let parsed = parse_configured_import(&config, text, &[], "", None).unwrap();
        assert_eq!(parsed.grid.len(), 2);
        assert_eq!(
            parsed.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        let preview = preview_configured_import(&config, text, &[], "", 1).unwrap();
        assert_eq!(preview.total_rows, 2);
        assert_eq!(preview.rows.len(), 1);
        assert!(preview.truncated);
        assert_eq!(preview.columns, parsed.grid.column_model().names());
        assert_eq!(preview.rows[0][0], "Alice");
        assert!(config.requires_rust());
    }

    #[test]
    fn configured_xml_record_path_trimming_and_inference_match_preview() {
        let mut config = ImportConfig {
            format: ImportFormatKind::Xml,
            ..ImportConfig::default()
        };
        config.xml_record_element = "root/item".to_string();
        config.xml_trim_strings = true;
        config.xml_infer_numbers = false;
        let text = "<root><item><name> Alice </name><n>001</n></item><item><name> Bob </name><n>002</n></item></root>";
        let parsed = parse_configured_import(&config, text, &[], "", None).unwrap();
        assert_eq!(parsed.grid.len(), 2);
        assert_eq!(
            parsed.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            parsed.grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("001")
        );
        let preview = preview_configured_import(&config, text, &[], "", 1).unwrap();
        assert_eq!(preview.total_rows, 2);
        assert_eq!(preview.rows.len(), 1);
        assert!(preview.truncated);
        assert_eq!(preview.rows[0][0], "Alice");
        assert!(config.requires_rust());
    }

    #[test]
    fn configured_non_utf8_source_is_shared_by_preview_replace_and_append() {
        let config = ImportConfig {
            encoding: "windows-1252".to_string(),
            ..Default::default()
        };
        let bytes = b"name,dept\nAndr\xe9,Engineering\n";
        let lossy = String::from_utf8_lossy(bytes);
        let parsed = parse_configured_import(&config, &lossy, bytes, "legacy.csv", None).unwrap();
        assert_eq!(
            parsed.grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("André")
        );
        assert!(parsed.encoding_note.contains("windows-1252"));

        let preview = preview_configured_import(&config, &lossy, bytes, "legacy.csv", 8).unwrap();
        assert_eq!(preview.total_rows, 1);
        assert_eq!(preview.rows[0][0], "André");
        assert_eq!(preview.encoding_note, parsed.encoding_note);

        let repeated = parse_configured_import(&config, &lossy, bytes, "legacy.csv", None).unwrap();
        assert_eq!(repeated.grid, parsed.grid);
        let mut target =
            parse_configured_import(&ImportConfig::default(), "name,dept\n", &[], "", None)
                .unwrap()
                .grid;
        let mut history = History::new();
        assert_eq!(
            append_grid_rows(&mut target, &mut history, &parsed.grid).unwrap(),
            1
        );
        assert_eq!(
            target.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("André")
        );
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn configured_routing_preserves_default_engine_and_forces_rust() {
        let mut config = ImportConfig::default();
        assert_eq!(
            effective_import_path(&config, crate::duckdb::ENGINE_IMPORT_MIN_BYTES, false),
            crate::duckdb::ImportPath::Engine
        );
        config.encoding = "windows-1252".to_string();
        assert_eq!(
            effective_import_path(&config, crate::duckdb::ENGINE_IMPORT_MIN_BYTES, false),
            crate::duckdb::ImportPath::Engine,
            "encoding alone remains supported by the engine path"
        );
        config.csv_infer_numbers = false;
        assert_eq!(
            effective_import_path(&config, crate::duckdb::ENGINE_IMPORT_MIN_BYTES, false),
            crate::duckdb::ImportPath::Rust
        );

        let config = ImportConfig::default();
        assert_eq!(
            effective_import_path(&config, crate::duckdb::ENGINE_IMPORT_MIN_BYTES, true),
            crate::duckdb::ImportPath::Rust,
            "any preview attempt forces the same Rust semantics for replace"
        );
    }

    #[test]
    fn import_csv_text_rejects_duplicate_headers() {
        assert!(import_csv_text("a,a\n1,2\n").is_err());
    }

    #[test]
    fn import_csv_text_enforces_the_row_budget() {
        // Well under the budget: imports fine.
        let text = format!("a\n{}", "x\n".repeat(10));
        assert_eq!(import_csv_text(&text).unwrap().len(), 10);

        // Over the budget: a clear error, not a silent truncation.
        // (One column keeps the input ~1 MB, so the test stays cheap.)
        let text = format!("a\n{}", "x\n".repeat(IMPORT_ROW_BUDGET + 1));
        let err = import_csv_text(&text).unwrap_err();
        assert!(err.contains("budget"), "unexpected error: {err}");
    }

    #[test]
    fn detect_format_by_extension() {
        assert_eq!(detect_format("data.csv", ""), ImportFormatKind::Csv);
        assert_eq!(detect_format("data.TSV", ""), ImportFormatKind::Tsv);
        assert_eq!(detect_format("data.json", ""), ImportFormatKind::Json);
        assert_eq!(detect_format("data.xml", ""), ImportFormatKind::Xml);
        assert_eq!(
            detect_format("data.xlsx", ""),
            ImportFormatKind::Spreadsheet
        );
        assert_eq!(detect_format("data.xls", ""), ImportFormatKind::Spreadsheet);
        assert_eq!(
            detect_format("data.xlsm", ""),
            ImportFormatKind::Spreadsheet
        );
        assert_eq!(
            detect_format("data.xlsb", ""),
            ImportFormatKind::Spreadsheet
        );
        assert_eq!(detect_format("data.ods", ""), ImportFormatKind::Spreadsheet);
        assert_eq!(detect_format("data.zip", ""), ImportFormatKind::Archive);
        assert_eq!(
            detect_format("bundle.tar.gz", ""),
            ImportFormatKind::Archive
        );
        // A recognized extension wins over contradictory content.
        assert_eq!(detect_format("data.csv", "<rows/>"), ImportFormatKind::Csv);
    }

    #[test]
    fn detect_format_sniffs_content_without_a_recognized_extension() {
        assert_eq!(
            detect_format("data.txt", "{\"a\": 1}"),
            ImportFormatKind::Json
        );
        assert_eq!(detect_format("data.txt", "[1, 2]"), ImportFormatKind::Json);
        assert_eq!(detect_format("data.txt", "<rows/>"), ImportFormatKind::Xml);
        assert_eq!(detect_format("data", "a\tb\n1\t2"), ImportFormatKind::Tsv);
        assert_eq!(detect_format("data", "a,b\n1,2"), ImportFormatKind::Csv);
        assert_eq!(
            detect_format("data", "hello world"),
            ImportFormatKind::Unknown
        );
        assert_eq!(detect_format("noext", ""), ImportFormatKind::Unknown);
        // Leading whitespace is skipped before sniffing.
        assert_eq!(
            detect_format("data.unknownext", "  { \"x\": 1 }"),
            ImportFormatKind::Json
        );
        // `.tar.gz` archives are recognized directly by extension.
        assert_eq!(
            detect_format("archive.tar.gz", "a,b"),
            ImportFormatKind::Archive
        );
    }

    #[test]
    fn detect_format_ignores_quoted_delimiters() {
        // #4899: a tab inside a single-quoted CSV field must not
        // reclassify the file as TSV.
        assert_eq!(
            detect_format("data.txt", "'a\tb',c\n1,2"),
            ImportFormatKind::Csv
        );
        // Same with double quotes.
        assert_eq!(
            detect_format("data.txt", "\"a\tb\",c\n1,2"),
            ImportFormatKind::Csv
        );
        // A comma inside a quoted TSV field must not reclassify as CSV.
        assert_eq!(
            detect_format("data.txt", "a\t'b,c'\n1\t2"),
            ImportFormatKind::Tsv
        );
        // An apostrophe inside an unquoted word is not a quote opening.
        assert_eq!(
            detect_format("data.txt", "farmer's market,price\n1,2"),
            ImportFormatKind::Csv
        );
        // Escaped quote pairs stay inside the quoted section.
        assert_eq!(
            detect_format("data.txt", "'it''s\tx',y\n1,2"),
            ImportFormatKind::Csv
        );
        // Plain delimited files still sniff as before.
        assert_eq!(detect_format("data", "a\tb\tc"), ImportFormatKind::Tsv);
        assert_eq!(detect_format("data", "a,b,c"), ImportFormatKind::Csv);
        // An ambiguous line (one of each) breaks toward CSV.
        assert_eq!(detect_format("data", "a,b\tc"), ImportFormatKind::Csv);
    }

    #[test]
    fn validate_archive_filename_accepts_tar_gz_only() {
        assert!(validate_archive_filename("project.tar.gz").is_ok());
        assert!(validate_archive_filename("my project.tar.gz").is_ok());
        let err = validate_archive_filename("project.json").unwrap_err();
        assert!(err.contains(".tar.gz"), "unexpected: {err}");
        assert!(validate_archive_filename("project.tgz").is_err());
        assert!(validate_archive_filename("project.gz").is_err());
        assert!(validate_archive_filename("tar.gz").is_err());
    }

    #[test]
    fn looks_like_gzip_checks_the_magic_bytes() {
        assert!(looks_like_gzip(&[0x1f, 0x8b, 0x08]));
        assert!(!looks_like_gzip(&[]));
        assert!(!looks_like_gzip(&[0x1f]));
        assert!(!looks_like_gzip(&[0x00, 0x00]));
    }

    #[test]
    fn import_archive_bytes_round_trips_an_exported_archive() {
        let mut grid = demo_grid();
        let mut history = History::new();
        let op = Operation::set_cell(&grid, 0, 0, CellValue::string("Alicia")).unwrap();
        history.execute(op, &mut grid).unwrap();

        let bytes = refiners_export::export_project_archive(&grid, &history, None).unwrap();
        let (grid2, history2) = import_archive_bytes(&bytes).unwrap();
        // The demo grid uses the default mode and key column, which
        // the archive format round-trips exactly (see the core
        // importer's documented limitations).
        assert_eq!(grid2, grid);
        assert_eq!(history2.past(), history.past());
        assert_eq!(history2.future(), history.future());
    }

    #[test]
    fn import_archive_bytes_rejects_non_gzip_data() {
        let err = import_archive_bytes(b"not a gzip file").unwrap_err();
        assert!(err.contains("gzip"), "unexpected: {err}");
        assert!(import_archive_bytes(&[]).is_err());
    }

    #[test]
    fn mass_edit_old_ext_data_survives_archive_round_trip() {
        // Cells of column 0 carry data-extension data; a mass edit
        // over that column clears it (value edits discard derived
        // data) while capturing the prior ext data for undo.
        let mut grid = demo_grid();
        for r in 0..grid.len() {
            let mut ext = refiners_core::CellExtData::new();
            ext.insert("P19", CellValue::string(format!("place-{r}")));
            grid.row_mut(r)
                .unwrap()
                .get_mut(0)
                .unwrap()
                .set_ext_data(Some(ext));
        }
        let mut history = History::new();
        let op = Operation::mass_edit(
            &grid,
            0,
            vec![
                (0, CellValue::string("Alicia")),
                (1, CellValue::string("Bob2")),
            ],
        )
        .unwrap();
        history.execute(op, &mut grid).unwrap();
        // The edited cells lost their ext data; the untouched rows
        // keep theirs (and ride along in ext_data.json).
        assert!(grid.row(0).unwrap().get(0).unwrap().ext_data().is_none());
        assert!(grid.row(2).unwrap().get(0).unwrap().ext_data().is_some());

        // Export the project archive and re-import it: the grid
        // (including the surviving ext data) and the history must
        // round-trip exactly.
        let bytes = refiners_export::export_project_archive(&grid, &history, None).unwrap();
        let (grid2, history2) = import_archive_bytes(&bytes).unwrap();
        assert_eq!(grid2, grid);
        assert_eq!(history2.past(), history.past());

        // Undo on the restored history must bring the edited cells'
        // ext data back — this is the serialization gap regression
        // test: without old_ext_data in the mass_edit JSON, the
        // restored operation could not revert the ext data.
        let mut g2 = grid2.clone();
        let mut h2 = history2;
        assert!(h2.undo(&mut g2));
        let ext = g2.row(0).unwrap().get(0).unwrap().ext_data().unwrap();
        assert_eq!(ext.get("P19"), Some(&CellValue::string("place-0")));
        let ext1 = g2.row(1).unwrap().get(0).unwrap().ext_data().unwrap();
        assert_eq!(ext1.get("P19"), Some(&CellValue::string("place-1")));
        // And the values revert too.
        assert_eq!(
            g2.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
    }

    #[test]
    fn import_format_kind_labels_round_trip() {
        for f in ImportFormatKind::ALL {
            assert_eq!(ImportFormatKind::from_label(f.label()), Some(f));
        }
        assert_eq!(ImportFormatKind::from_label("nope"), None);
    }

    #[test]
    fn import_text_dispatches_per_format() {
        let csv = "name,dept\nAlice,Engineering\nBob,Sales";
        let grid = import_text(csv, ImportFormatKind::Csv).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(grid.column_model().name(0).unwrap(), "name");
        assert_eq!(grid.column_model().name(1).unwrap(), "dept");

        let tsv = "name\tdept\nAlice\tEngineering";
        let grid = import_text(tsv, ImportFormatKind::Tsv).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(grid.column_model().name(0).unwrap(), "name");
        assert_eq!(grid.column_model().name(1).unwrap(), "dept");

        let json = "[{\"name\": \"Alice\"}, {\"name\": \"Bob\"}]";
        let grid = import_text(json, ImportFormatKind::Json).unwrap();
        assert_eq!(grid.len(), 2);

        // The XML heuristic: the root's repeated element children are rows.
        let xml = "<rows><row><name>Alice</name></row><row><name>Bob</name></row></rows>";
        let grid = import_text(xml, ImportFormatKind::Xml).unwrap();
        assert_eq!(grid.len(), 2);
    }

    #[test]
    fn import_text_rejects_unsupported_and_unknown_formats() {
        let err = import_text("x", ImportFormatKind::Spreadsheet).unwrap_err();
        assert!(err.contains("file picker"), "unexpected: {err}");
        let err = import_text("x", ImportFormatKind::Archive).unwrap_err();
        assert!(err.contains("file picker"), "unexpected: {err}");
        let err = import_text("x", ImportFormatKind::Unknown).unwrap_err();
        assert!(err.contains("pick one"), "unexpected: {err}");
        // Parse failures propagate as errors.
        assert!(import_text("not json {{{", ImportFormatKind::Json).is_err());
    }

    #[test]
    fn configured_spreadsheet_and_archive_bytes_preview_replace_and_append() {
        let grid = demo_grid();
        let xlsx_bytes =
            refiners_export::export_xlsx(&grid, &XlsxExportOptions::default()).unwrap();
        let ods_bytes =
            refiners_export::export_ods(&grid, &OdsExportOptions::default()).unwrap();

        let sp_cfg = ImportConfig {
            format: ImportFormatKind::Spreadsheet,
            ..ImportConfig::default()
        };
        let xlsx_parsed =
            parse_configured_import(&sp_cfg, "", &xlsx_bytes, "sheet.xlsx", None).unwrap();
        assert_eq!(xlsx_parsed.grid.len(), grid.len());
        let xlsx_preview =
            preview_configured_import(&sp_cfg, "", &xlsx_bytes, "sheet.xlsx", 2).unwrap();
        assert_eq!(xlsx_preview.total_rows, grid.len());
        assert_eq!(xlsx_preview.rows.len(), 2);

        let ods_parsed =
            parse_configured_import(&sp_cfg, "", &ods_bytes, "sheet.ods", None).unwrap();
        assert_eq!(ods_parsed.grid.len(), grid.len());

        // Append round-trip
        let mut target = xlsx_parsed.grid.clone();
        let mut history = History::new();
        assert_eq!(
            append_grid_rows(&mut target, &mut history, &ods_parsed.grid).unwrap(),
            grid.len()
        );
        assert_eq!(target.len(), grid.len() * 2);

        // Sheet-name, header_rows=0, trim_strings, and missing-sheet error
        let named_cfg = ImportConfig {
            format: ImportFormatKind::Spreadsheet,
            xls_sheet_name: "Sheet1".to_string(),
            xls_header_rows: 0,
            xls_trim_strings: true,
            xls_skip_empty_rows: true,
            ..ImportConfig::default()
        };
        let no_hdr =
            parse_configured_import(&named_cfg, "", &xlsx_bytes, "sheet.xlsx", None).unwrap();
        assert_eq!(no_hdr.grid.len(), grid.len() + 1);

        let missing_sheet = ImportConfig {
            format: ImportFormatKind::Spreadsheet,
            xls_sheet_name: "NoSuchSheet".to_string(),
            ..ImportConfig::default()
        };
        assert!(parse_configured_import(&missing_sheet, "", &xlsx_bytes, "sheet.xlsx", None)
            .is_err());

        // Missing bytes / corrupt bytes return clear errors without panicking
        assert!(parse_configured_import(&sp_cfg, "", &[], "empty.xlsx", None).is_err());
        assert!(parse_configured_import(&sp_cfg, "", b"not an xls", "bad.xls", None).is_err());

        // Project archive (.tar.gz) round-trips through Archive format
        let archive_bytes =
            refiners_export::export_project_archive(&grid, &History::new(), None).unwrap();
        let ar_cfg = ImportConfig {
            format: ImportFormatKind::Archive,
            ..ImportConfig::default()
        };
        let ar_parsed =
            parse_configured_import(&ar_cfg, "", &archive_bytes, "project.tar.gz", None).unwrap();
        assert_eq!(ar_parsed.grid.len(), grid.len());
    }

    #[test]
    fn apply_transform_records_history_and_supports_undo_redo() {
        let mut grid = demo_grid();
        let mut history = History::new();
        // `rowIndex` is a GREL scope variable (INT) that evaluates on every
        // row regardless of cell content, so this transform always succeeds.
        let applied = apply_transform(&mut grid, &mut history, 0, "rowIndex", OnError::FailFast).unwrap();
        assert_eq!(applied, 5);
        assert_eq!(
            grid.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::number(3.0)
        );
        assert!(history.can_undo());
        assert!(!history.can_redo());

        // The whole transform is ONE history entry: a single undo
        // reverts every changed cell, not just the most recent one.
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            grid.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::string("Bob")
        );
        assert_eq!(
            grid.row(4).unwrap().get(0).unwrap().value(),
            &CellValue::string("Carol")
        );
        // The single entry is spent: nothing left to undo.
        assert!(!history.can_undo());
        assert!(history.can_redo());

        // Redo re-applies the whole transform in one step.
        assert_eq!(redo(&mut grid, &mut history), "redid operation");
        assert_eq!(
            grid.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::number(3.0)
        );
        assert_eq!(
            grid.row(4).unwrap().get(0).unwrap().value(),
            &CellValue::number(4.0)
        );
        assert!(history.can_undo());
        assert!(!history.can_redo());
    }

    #[test]
    fn apply_transform_skips_noop_values() {
        let mut grid = demo_grid();
        let mut history = History::new();
        // Identity expression on the dept column: every result equals the
        // old value, so nothing is applied and no history is recorded.
        let applied = apply_transform(&mut grid, &mut history, 1, "value", OnError::FailFast).unwrap();
        assert_eq!(applied, 0);
        assert!(!history.can_undo());
    }

    #[test]
    fn apply_transform_propagates_grel_errors_without_mutating() {
        let mut grid = demo_grid();
        let mut history = History::new();
        let err = apply_transform(&mut grid, &mut history, 0, "no_such_variable", OnError::FailFast)
            .unwrap_err();
        assert!(!err.is_empty());
        assert!(!history.can_undo());
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
    }

    #[test]
    fn undo_redo_on_empty_history_report_nothing() {
        let mut grid = demo_grid();
        let mut history = History::new();
        assert_eq!(undo(&mut grid, &mut history), "nothing to undo");
        assert_eq!(redo(&mut grid, &mut history), "nothing to redo");
    }

    #[test]
    fn exporter_kind_labels_extensions_and_roundtrip() {
        let expected = [
            (ExporterKind::Csv, "CSV", "csv", "refiners-export.csv"),
            (ExporterKind::Tsv, "TSV", "tsv", "refiners-export.tsv"),
            (ExporterKind::Html, "HTML", "html", "refiners-export.html"),
            (ExporterKind::Markdown, "Markdown", "md", "refiners-export.md"),
            (ExporterKind::Quarto, "Quarto", "qmd", "refiners-export.qmd"),
            (ExporterKind::Sql, "SQL", "sql", "refiners-export.sql"),
            (ExporterKind::Json, "JSON", "json", "refiners-export.json"),
            (ExporterKind::Template, "Template", "txt", "refiners-export.txt"),
            (ExporterKind::Xlsx, "XLSX", "xlsx", "refiners-export.xlsx"),
            (ExporterKind::Ods, "ODS", "ods", "refiners-export.ods"),
            (
                ExporterKind::ProjectArchive,
                "Project archive",
                "tar.gz",
                "refiners-export.tar.gz",
            ),
            (
                ExporterKind::MarcIso2709,
                "MARC (ISO 2709)",
                "mrc",
                "refiners-export.mrc",
            ),
            (
                ExporterKind::MarcUnimarc,
                "MARC (UNIMARC)",
                "mrc",
                "refiners-export-unimarc.mrc",
            ),
            (
                ExporterKind::MarcAlephseq,
                "MARC (Aleph sequential)",
                "seq",
                "refiners-export.seq",
            ),
            // Facet exports use distinct filenames so they never
            // overwrite a grid export of the same extension.
            (ExporterKind::FacetsCsv, "Facets CSV", "csv", "refine-facets.csv"),
            (
                ExporterKind::FacetsJson,
                "Facets JSON",
                "json",
                "refine-facets.json",
            ),
            (ExporterKind::Rdf, "RDF", "rdf", "refiners-export.rdf"),
        ];
        assert_eq!(ExporterKind::ALL.len(), expected.len());
        for (kind, label, ext, filename) in expected {
            assert_eq!(kind.label(), label);
            assert_eq!(kind.extension(), ext);
            assert_eq!(kind.default_filename(), filename);
            assert_eq!(ExporterKind::from_label(label), Some(kind));
        }
        assert_eq!(ExporterKind::from_label("nope"), None);
    }

    #[test]
    fn binary_kinds_are_contained_formats_and_marc_iso() {
        for kind in ExporterKind::ALL {
            assert_eq!(
                kind.is_binary(),
                matches!(
                    kind,
                    ExporterKind::Xlsx
                        | ExporterKind::Ods
                        | ExporterKind::ProjectArchive
                        | ExporterKind::MarcIso2709
                        | ExporterKind::MarcUnimarc
                ),
                "unexpected is_binary for {kind:?}"
            );
        }
    }

    #[test]
    fn export_options_default_matches_exporter_defaults() {
        let opts = ExportOptions::default();
        assert!(opts.include_header);
        assert_eq!(opts.csv_columns, "");
        assert_eq!(opts.csv_date_format, "");
        assert_eq!(opts.sql_table_name, "refiners_export");
        assert!(opts.sql_include_create);
        assert!(!opts.sql_include_drop);
        assert_eq!(opts.xlsx_sheet_name, "Sheet1");
        assert_eq!(opts.ods_sheet_name, "Sheet1");
        assert!(!opts.template_html);
        assert_eq!(opts.template, EXAMPLE_TEMPLATE);
        assert_eq!(opts.marc_encoding, MarcEncoding::Auto);
        assert_eq!(opts.marc_repeat_separator, "");
    }

    #[test]
    fn parse_column_selection_parses_indices_and_rejects_bad_tokens() {
        assert_eq!(parse_column_selection(""), Ok(None));
        assert_eq!(parse_column_selection("   "), Ok(None));
        assert_eq!(parse_column_selection("0,2"), Ok(Some(vec![0, 2])));
        assert_eq!(parse_column_selection(" 1 , 3 "), Ok(Some(vec![1, 3])));
        // Order and repeats are preserved (export order is chosen).
        assert_eq!(parse_column_selection("2,0,2"), Ok(Some(vec![2, 0, 2])));
        assert!(parse_column_selection("a").is_err());
        assert!(parse_column_selection("-1").is_err());
        assert!(parse_column_selection("1,,2").is_err());
        assert!(parse_column_selection("1,2,").is_err());
    }

    #[test]
    fn custom_tabular_settings_defaults_and_parsing() {
        let opts = ExportOptions::default();
        let settings = custom_tabular_settings(&opts).unwrap();
        assert_eq!(settings.columns, None);
        assert_eq!(settings.date_format, None);

        let mut opts = ExportOptions {
            csv_columns: "1,0".to_string(),
            csv_date_format: "  yyyy-MM-dd  ".to_string(),
            ..ExportOptions::default()
        };
        let settings = custom_tabular_settings(&opts).unwrap();
        assert_eq!(settings.columns, Some(vec![1, 0]));
        assert_eq!(settings.date_format.as_deref(), Some("yyyy-MM-dd"));

        opts.csv_columns = "x".to_string();
        assert!(custom_tabular_settings(&opts).is_err());
    }

    #[test]
    fn sql_options_falls_back_on_blank_table_name() {
        let mut opts = ExportOptions {
            sql_table_name: "   ".to_string(),
            ..ExportOptions::default()
        };
        assert_eq!(sql_options(&opts).table_name, "refiners_export");
        opts.sql_table_name = "  my table  ".to_string();
        let sql = sql_options(&opts);
        assert_eq!(sql.table_name, "my table");
        assert!(sql.include_create_table);
        assert!(!sql.include_drop_table);
        assert!(sql.rows.is_none());
    }

    #[test]
    fn xlsx_options_falls_back_on_blank_sheet_name() {
        let mut opts = ExportOptions {
            xlsx_sheet_name: "   ".to_string(),
            ..ExportOptions::default()
        };
        assert_eq!(xlsx_options(&opts).sheet_name, "Sheet1");
        opts.xlsx_sheet_name = "  My Data  ".to_string();
        opts.include_header = false;
        let xlsx = xlsx_options(&opts);
        assert_eq!(xlsx.sheet_name, "My Data");
        assert!(!xlsx.include_header);
        assert!(xlsx.rows.is_none());
    }

    #[test]
    fn ods_options_falls_back_on_blank_sheet_name() {
        let mut opts = ExportOptions {
            ods_sheet_name: "   ".to_string(),
            ..ExportOptions::default()
        };
        assert_eq!(ods_options(&opts).sheet_name, "Sheet1");
        opts.ods_sheet_name = "  My Data  ".to_string();
        opts.include_header = false;
        let ods = ods_options(&opts);
        assert_eq!(ods.sheet_name, "My Data");
        assert!(!ods.include_header);
        assert!(ods.rows.is_none());
    }

    /// Runs a text exporter and decodes the bytes, for tests that assert
    /// on the exported text.
    fn run_text(kind: ExporterKind, grid: &Grid, opts: &ExportOptions) -> String {
        let bytes = run_export(kind, grid, &History::new(), opts).unwrap();
        String::from_utf8(bytes).expect("text exporter output is UTF-8")
    }

    #[test]
    fn run_export_csv_and_tsv() {
        let grid = demo_grid();
        let opts = ExportOptions::default();
        let csv = run_text(ExporterKind::Csv, &grid, &opts);
        assert!(csv.contains("name,dept,salary"));
        assert!(csv.contains("Alice,Engineering,95000"));
        // header + 5 data rows
        assert_eq!(csv.lines().count(), 6);

        let tsv = run_text(ExporterKind::Tsv, &grid, &opts);
        assert!(tsv.contains("name\tdept\tsalary"));

        let no_header = ExportOptions {
            include_header: false,
            ..ExportOptions::default()
        };
        let csv_no_header = run_text(ExporterKind::Csv, &grid, &no_header);
        assert!(!csv_no_header.contains("name,dept,salary"));
        assert_eq!(csv_no_header.lines().count(), 5);
    }

    #[test]
    fn export_row_scope_uses_the_full_view_not_the_current_page() {
        let grid = demo_grid();
        let filter = facet_filter_from_rendered(&grid, 1, "Sales").unwrap();
        let view = GridViewState {
            filter: Some(filter),
            extra_filters: Vec::new(),
            sort: Some(refiners_core::SortKey::desc(0)),
            extra_sorts: Vec::new(),
            page: 1,
            page_size: 1,
        };
        let (page, rows) = grid_view_page_and_row_indices(&grid, &view).unwrap();
        assert_eq!(page.rows, vec![2]);
        assert_eq!(page.total_rows, 2);
        assert_eq!(rows, vec![3, 2]);

        let opts = scoped_export_options(&ExportOptions::default(), &rows, true);
        let csv = run_text(ExporterKind::Csv, &grid, &opts);
        assert_eq!(csv.lines().count(), 3, "header plus both view rows: {csv}");
        assert!(csv.contains("Bob,Sales,58000"), "unexpected: {csv}");
        assert!(csv.contains(",Sales,62000"), "unexpected: {csv}");
        assert!(!csv.contains("Alice"), "unexpected: {csv}");
        assert!(csv.find("Bob").unwrap() < csv.find("62000").unwrap());

        let all = scoped_export_options(&ExportOptions::default(), &rows, false);
        assert!(all.rows.is_none());
        assert_eq!(run_text(ExporterKind::Csv, &grid, &all).lines().count(), 6);

        let empty = scoped_export_options(&ExportOptions::default(), &[], true);
        assert_eq!(empty.rows, Some(Vec::new()));
        let empty_csv = run_text(ExporterKind::Csv, &grid, &empty);
        assert_eq!(empty_csv.lines().count(), 1);
        assert!(empty_csv.contains("name,dept,salary"));
        let empty_json: serde_json::Value =
            serde_json::from_str(&run_text(ExporterKind::Json, &grid, &empty)).unwrap();
        assert_eq!(empty_json.as_array().unwrap().len(), 0);
    }

    #[test]
    fn export_row_scope_reaches_text_rdf_and_facet_exporters() {
        let grid = demo_grid();
        let opts = ExportOptions {
            rows: Some(vec![3]),
            facet_column: 0,
            ..ExportOptions::default()
        };
        for kind in [
            ExporterKind::Csv,
            ExporterKind::Tsv,
            ExporterKind::Html,
            ExporterKind::Markdown,
            ExporterKind::Quarto,
            ExporterKind::Sql,
            ExporterKind::Json,
            ExporterKind::Template,
            ExporterKind::Rdf,
            ExporterKind::FacetsCsv,
            ExporterKind::FacetsJson,
        ] {
            let output = run_text(kind, &grid, &opts);
            assert!(output.contains("Bob"), "{} omitted row 3: {output}", kind.label());
            assert!(!output.contains("Alice"), "{} leaked row 0: {output}", kind.label());
            assert!(!output.contains("Carol"), "{} leaked row 4: {output}", kind.label());
        }
    }

    #[test]
    fn run_export_csv_quote_all_option_quotes_every_field() {
        // #1494: the app-layer option reaches the custom tabular
        // exporter. The demo grid's first data row is
        // Alice,Engineering,95000.
        let grid = demo_grid();
        let opts = ExportOptions {
            csv_quote_all: true,
            ..ExportOptions::default()
        };
        let csv = run_text(ExporterKind::Csv, &grid, &opts);
        assert!(csv.contains("\"name\",\"dept\",\"salary\""), "unexpected: {csv}");
        assert!(
            csv.contains("\"Alice\",\"Engineering\",\"95000\""),
            "unexpected: {csv}"
        );
        // Default off keeps the unquoted output.
        let plain = run_text(ExporterKind::Csv, &grid, &ExportOptions::default());
        assert!(plain.contains("Alice,Engineering,95000"), "unexpected: {plain}");
        assert!(!plain.contains("\"Alice\""), "unexpected: {plain}");
    }

    #[test]
    fn run_export_html_sql_json_template() {
        let grid = demo_grid();
        let opts = ExportOptions::default();

        let html = run_text(ExporterKind::Html, &grid, &opts);
        assert!(html.contains("<table"));
        assert!(html.contains("Alice"));

        let md = run_text(ExporterKind::Markdown, &grid, &opts);
        assert!(md.contains("| name | dept | salary |\n| --- | --- | --- |\n"));
        assert!(md.contains("| Alice | Engineering | 95000 |\n"));

        let qmd = run_text(ExporterKind::Quarto, &grid, &opts);
        assert!(qmd.starts_with("---\ntitle: \"REFINErs export\"\nformat: \"html\"\n---\n\n"));
        assert!(qmd.contains("| Alice | Engineering | 95000 |\n"));

        let sql = run_text(ExporterKind::Sql, &grid, &opts);
        assert!(sql.contains("CREATE TABLE"));
        assert!(sql.contains("\"refiners_export\""));
        assert!(!sql.contains("DROP TABLE"));

        let drop_opts = ExportOptions {
            sql_include_drop: true,
            sql_table_name: "my table".to_string(),
            ..ExportOptions::default()
        };
        let sql_drop = run_text(ExporterKind::Sql, &grid, &drop_opts);
        assert!(sql_drop.contains("DROP TABLE IF EXISTS"));
        assert!(sql_drop.contains("\"my table\""));

        let json = run_text(ExporterKind::Json, &grid, &opts);
        // export_json emits a pretty-printed JSON array, one object per row
        assert!(json.trim_start().starts_with('['));
        assert!(json.contains("Alice"));

        let rendered = run_text(ExporterKind::Template, &grid, &opts);
        assert!(rendered.contains("1. Alice"));
    }

    #[test]
    fn run_export_facets_csv_and_json() {
        let grid = demo_grid();
        // Column 2 (salary) is numeric: the numeric facet has stats.
        let mut opts = ExportOptions {
            facet_column: 2,
            ..ExportOptions::default()
        };

        let csv = run_text(ExporterKind::FacetsCsv, &grid, &opts);
        assert!(csv.starts_with("facet,key,value\n"));
        assert!(csv.contains("numeric,count,4"), "unexpected: {csv}");
        assert!(csv.contains("judgment,no_recon,5"), "unexpected: {csv}");

        let json = run_text(ExporterKind::FacetsJson, &grid, &opts);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["column"], serde_json::json!("salary"));
        assert_eq!(v["numeric"]["count"], serde_json::json!(4));

        // A stale facet_column (left over from a wider grid) is
        // clamped into the current width instead of failing.
        opts.facet_column = 99;
        let clamped = run_text(ExporterKind::FacetsCsv, &grid, &opts);
        assert!(clamped.contains("numeric,count,4"), "unexpected: {clamped}");
        let v2: serde_json::Value =
            serde_json::from_str(&run_text(ExporterKind::FacetsJson, &grid, &opts)).unwrap();
        // Clamped to the last column (salary, index 2).
        assert_eq!(v2["column"], serde_json::json!("salary"));
    }

    #[test]
    fn run_export_xlsx_produces_a_zip_container() {
        let grid = demo_grid();
        let opts = ExportOptions::default();
        let bytes = run_export(ExporterKind::Xlsx, &grid, &History::new(), &opts).unwrap();
        // Every zip file (and therefore every .xlsx) starts with the
        // local file header signature.
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        assert!(bytes.len() > 100);
    }

    #[test]
    fn run_export_ods_round_trips_through_import_xls() {
        // String/number/boolean/null cells only: Date and Error cells
        // have documented lossy ODS round-trip mappings (they come
        // back as strings), so they are not part of the equality pin.
        let grid = Grid::with_rows(
            ColumnModel::new(vec!["name".to_string(), "age".to_string(), "flag".to_string()])
                .unwrap(),
            vec![
                Row::from_values(vec![
                    CellValue::string("Alice"),
                    CellValue::number(30.0),
                    CellValue::boolean(true),
                ]),
                Row::from_values(vec![
                    CellValue::string("Bob & <Co>"),
                    CellValue::number(25.5),
                    CellValue::Null,
                ]),
            ],
        )
        .unwrap();
        let opts = ExportOptions::default();
        let bytes = run_export(ExporterKind::Ods, &grid, &History::new(), &opts).unwrap();
        // Every zip file (and therefore every .ods) starts with the
        // local file header signature.
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        // The full path round-trips: the app's run_export output
        // re-imports through refiners-core's calamine ODS reader with
        // the same column names and cell values.
        let back = refiners_core::import_xls(
            &bytes,
            &refiners_core::XlsOptions {
                skip_empty_rows: false,
                ..Default::default()
            },
        )
        .expect("exported ODS re-imports");
        assert_eq!(back.column_model().names(), grid.column_model().names());
        assert_eq!(back.len(), 2);
        for r in 0..2 {
            for c in 0..3 {
                assert_eq!(
                    back.row(r).unwrap().get(c).unwrap().value(),
                    grid.row(r).unwrap().get(c).unwrap().value(),
                    "cell ({r}, {c})"
                );
            }
        }
    }

    #[test]
    fn run_export_project_archive_produces_a_gzip_stream() {
        let mut grid = demo_grid();
        let mut history = History::new();
        let applied = apply_transform(&mut grid, &mut history, 0, "rowIndex", OnError::FailFast).unwrap();
        assert_eq!(applied, 5);

        let opts = ExportOptions::default();
        let bytes = run_export(ExporterKind::ProjectArchive, &grid, &history, &opts).unwrap();
        // gzip magic bytes.
        assert_eq!(&bytes[..2], &[0x1f, 0x8b]);
        assert!(bytes.len() > 100);
    }

    #[test]
    fn export_row_scope_reaches_binary_exporters_and_guards_project_archive() {
        let mut grid = demo_grid();
        let mut history = History::new();
        apply_transform(
            &mut grid,
            &mut history,
            0,
            "rowIndex",
            OnError::FailFast,
        )
        .unwrap();
        assert!(history.undo(&mut grid));
        assert_eq!(history.future().len(), 1);
        let opts = ExportOptions {
            rows: Some(vec![3, 2]),
            ..ExportOptions::default()
        };
        for kind in [ExporterKind::Xlsx, ExporterKind::Ods] {
            let bytes = run_export(kind, &grid, &history, &opts).unwrap();
            let back = refiners_core::import_xls(
                &bytes,
                &refiners_core::XlsOptions {
                    skip_empty_rows: false,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(back.len(), 2, "{} exported the wrong row count", kind.label());
            assert_eq!(
                back.row(0).unwrap().get(0).unwrap().value(),
                &CellValue::string("Bob")
            );
            assert_eq!(
                back.row(1).unwrap().get(1).unwrap().value(),
                &CellValue::string("Sales")
            );
        }

        let error = run_export(ExporterKind::ProjectArchive, &grid, &history, &opts)
            .unwrap_err();
        assert!(error.contains("require all rows"), "unexpected: {error}");
        let all_opts = ExportOptions::default();
        let actual = run_export(ExporterKind::ProjectArchive, &grid, &history, &all_opts).unwrap();
        let expected = export_project_archive(&grid, &history, None).unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn export_subset_grid_preserves_order_mode_and_row_metadata() {
        let mut grid = demo_grid();
        grid.set_mode(GridMode::Records);
        grid.row_mut(3).unwrap().set_flagged(true);
        grid.row_mut(3).unwrap().set_starred(true);
        let subset = grid_for_export_rows(&grid, Some(&[3, 3, 2]))
            .unwrap()
            .into_owned();
        assert_eq!(subset.len(), 3);
        assert_eq!(subset.mode(), GridMode::Records);
        assert_eq!(subset.column_model(), grid.column_model());
        assert!(subset.row(0).unwrap().flagged());
        assert!(subset.row(0).unwrap().starred());
        assert!(subset.row(1).unwrap().flagged());
        assert_eq!(
            subset.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("")
        );
        assert!(grid_for_export_rows(&grid, Some(&[99])).is_err());
        assert!(matches!(
            grid_for_export_rows(&grid, None).unwrap(),
            Cow::Borrowed(_)
        ));

        let full_estimate = estimate_export_size(&grid, ExporterKind::Csv);
        let subset_estimate =
            estimate_export_size_for_rows(&grid, ExporterKind::Csv, Some(&[3]));
        assert!(subset_estimate < full_estimate);
        assert_eq!(
            estimate_export_size_for_rows(&grid, ExporterKind::Csv, Some(&[])),
            0
        );
    }

    /// A grid with MARC-shaped columns (as the MARC importer produces),
    /// for the MARC export tests.
    fn marc_grid() -> Grid {
        let cm = ColumnModel::new(vec![
            "001".to_string(),
            "245$a".to_string(),
            "245$b".to_string(),
            "650$a".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("000000001"),
                CellValue::string("A title"),
                CellValue::string("subtitle"),
                CellValue::string("Topic"),
            ]),
            Row::from_values(vec![
                CellValue::string("000000002"),
                CellValue::string("Another title"),
                CellValue::Null,
                CellValue::Null,
            ]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    #[test]
    fn marc_export_encoding_labels_roundtrip() {
        for encoding in MARC_EXPORT_ENCODINGS {
            assert_eq!(
                marc_export_encoding_from_label(marc_export_encoding_label(encoding)),
                Some(encoding)
            );
        }
        assert_eq!(marc_export_encoding_from_label("nope"), None);
    }

    #[test]
    fn marc_export_options_uses_the_separator_verbatim() {
        let mut opts = ExportOptions::default();
        // Empty means no splitting.
        assert_eq!(marc_export_options(&opts).repeat_separator, None);
        assert_eq!(marc_export_options(&opts).encoding, MarcEncoding::Auto);
        // Whitespace is significant: "; " keeps its trailing space.
        opts.marc_repeat_separator = "; ".to_string();
        opts.marc_encoding = MarcEncoding::Utf8;
        let built = marc_export_options(&opts);
        assert_eq!(built.repeat_separator, Some("; "));
        assert_eq!(built.encoding, MarcEncoding::Utf8);
    }

    #[test]
    fn run_export_marc_iso2709_round_trips_through_the_importer() {
        let grid = marc_grid();
        let opts = ExportOptions::default();
        let bytes = run_export(ExporterKind::MarcIso2709, &grid, &History::new(), &opts).unwrap();
        assert!(!bytes.is_empty());
        // The core MARC importer reads the exported bytes back into the
        // same grid (the synthesized leader declares UTF-8, which Auto
        // follows; the test data is ASCII).
        let back = refiners_core::import_marc(&bytes, &refiners_core::MarcOptions::default()).unwrap();
        assert_eq!(back, grid);
    }

    #[test]
    fn run_export_marc_unimarc_and_alephseq() {
        let grid = marc_grid();
        let opts = ExportOptions::default();

        // UNIMARC: binary output that still parses as ISO 2709. Force
        // UTF-8 on re-import — the UNIMARC leader's position 09 is
        // blank, which Auto would read as MARC-8.
        let bytes = run_export(ExporterKind::MarcUnimarc, &grid, &History::new(), &opts).unwrap();
        assert!(!bytes.is_empty());
        let options = refiners_core::MarcOptions {
            encoding: MarcEncoding::Utf8,
            ..refiners_core::MarcOptions::default()
        };
        let back = refiners_core::import_marc(&bytes, &options).unwrap();
        assert_eq!(
            back.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("A title")
        );

        // Aleph sequential: text output whose lines start with the
        // nine-column record number taken from 001.
        let text = run_text(ExporterKind::MarcAlephseq, &grid, &opts);
        assert!(text.starts_with("000000001 LDR"));
        assert!(text.contains(" 245   L $$aA title$$bsubtitle"));
        assert!(text.contains("000000002 001   L 000000002"));
    }

    #[test]
    fn run_export_marc_honors_row_scope() {
        let grid = marc_grid();
        let opts = ExportOptions {
            rows: Some(vec![1]),
            ..ExportOptions::default()
        };
        let text = run_text(ExporterKind::MarcAlephseq, &grid, &opts);
        assert!(text.starts_with("000000002 LDR"), "unexpected: {text}");
        assert!(text.contains("Another title"), "unexpected: {text}");
        assert!(!text.contains("000000001"), "unexpected: {text}");
        assert!(!text.contains("A title"), "unexpected: {text}");
    }

    #[test]
    fn run_export_marc_unimarc_refuses_marc8() {
        let grid = marc_grid();
        let opts = ExportOptions {
            marc_encoding: MarcEncoding::Marc8,
            ..ExportOptions::default()
        };
        let err = run_export(ExporterKind::MarcUnimarc, &grid, &History::new(), &opts)
            .unwrap_err();
        assert!(err.contains("UTF-8"), "unexpected error: {err}");
        // The same option is honored by the ISO 2709 exporter (ASCII
        // test data encodes fine as MARC-8).
        let bytes = run_export(ExporterKind::MarcIso2709, &grid, &History::new(), &opts).unwrap();
        assert!(!bytes.is_empty());
    }

    #[test]
    fn run_export_marc_alephseq_requires_a_numeric_001() {
        // The demo grid has no 001 column, so Aleph sequential export
        // fails with the marcrs error surfaced as a message.
        let grid = demo_grid();
        let opts = ExportOptions::default();
        let err = run_export(ExporterKind::MarcAlephseq, &grid, &History::new(), &opts)
            .unwrap_err();
        assert!(err.contains("001"), "unexpected error: {err}");
        // ISO 2709 export of the same grid succeeds: its non-MARC
        // column names are simply skipped, leaving empty records.
        let bytes = run_export(ExporterKind::MarcIso2709, &grid, &History::new(), &opts).unwrap();
        assert!(!bytes.is_empty());
    }

    #[test]
    fn run_export_template_error_propagates() {
        let grid = demo_grid();
        let opts = ExportOptions {
            template: "{% for row in rows %}".to_string(), // unclosed tag
            ..ExportOptions::default()
        };
        assert!(run_export(ExporterKind::Template, &grid, &History::new(), &opts).is_err());
    }

    #[test]
    fn run_export_template_html_option_escapes_markup() {
        let grid = import_csv_text("name\n<b>x</b>\n").unwrap();
        let mut opts = ExportOptions {
            template: "{{ rows[0][\"name\"] }}".to_string(),
            ..ExportOptions::default()
        };

        let plain = run_export(ExporterKind::Template, &grid, &History::new(), &opts).unwrap();
        assert_eq!(String::from_utf8(plain).unwrap(), "<b>x</b>");

        opts.template_html = true;
        let html = run_export(ExporterKind::Template, &grid, &History::new(), &opts).unwrap();
        let html = String::from_utf8(html).unwrap();
        assert!(html.contains("&lt;b&gt;"), "unexpected output: {html}");
        assert!(!html.contains("<b>"), "unexpected output: {html}");
    }

    #[test]
    fn run_export_template_skip_blank_option_drops_blank_rows() {
        // #1870: the app-layer option reaches the exporter. Row 0 has
        // a null note, row 1 is all-blank (null + empty string), row 2
        // is fully populated.
        let grid = Grid::with_rows(
            ColumnModel::new(vec!["name".to_string(), "note".to_string()]).unwrap(),
            vec![
                Row::from_values(vec![CellValue::string("Alice"), CellValue::Null]),
                Row::from_values(vec![CellValue::Null, CellValue::string("")]),
                Row::from_values(vec![
                    CellValue::string("Bob"),
                    CellValue::string("hi"),
                ]),
            ],
        )
        .unwrap();
        let mut opts = ExportOptions {
            template: "{{ row_count }}:{% for row in rows %}{{ row[\"name\"] }}:{{ row[\"note\"] is defined }};{% endfor %}".to_string(),
            ..ExportOptions::default()
        };

        // Default off: every row present, every key defined (null maps
        // to none, which is still a defined value).
        let plain = run_export(ExporterKind::Template, &grid, &History::new(), &opts).unwrap();
        assert_eq!(
            String::from_utf8(plain).unwrap(),
            "3:Alice:True;None:True;Bob:True;"
        );

        // Option on: the all-blank row is dropped and blank cells are
        // omitted (note is no longer defined for Alice).
        opts.template_skip_blank = true;
        let skipped =
            run_export(ExporterKind::Template, &grid, &History::new(), &opts).unwrap();
        assert_eq!(String::from_utf8(skipped).unwrap(), "2:Alice:False;Bob:True;");
    }

    #[test]
    fn run_export_csv_neutralizes_formula_like_cells() {
        let grid = import_csv_text("cmd\n=1+1\nhello\n").unwrap();
        let opts = ExportOptions::default();
        let out = run_export(ExporterKind::Csv, &grid, &History::new(), &opts).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("\"'=1+1\""), "unexpected output: {text}");
        assert!(text.contains("hello"), "unexpected output: {text}");
    }

    #[test]
    fn validate_template_source_reports_parse_errors() {
        assert!(validate_template_source(EXAMPLE_TEMPLATE).is_ok());
        assert!(validate_template_source("").is_ok());
        // Unclosed tag and unclosed variable tag are parse errors.
        assert!(validate_template_source("{% for row in rows %}").is_err());
        assert!(validate_template_source("{{ row").is_err());
    }

    #[test]
    fn preview_text_passthrough_and_truncation() {
        assert_eq!(preview_text("abc"), "abc");
        assert_eq!(preview_text(""), "");

        let long = "x".repeat(PREVIEW_MAX_CHARS + 500);
        let preview = preview_text(&long);
        assert!(preview.starts_with(&"x".repeat(PREVIEW_MAX_CHARS)));
        assert!(preview.contains("truncated"));

        // Char-boundary safe: multi-byte characters are never split.
        let multibyte = "é".repeat(PREVIEW_MAX_CHARS + 100);
        let preview = preview_text(&multibyte);
        assert!(preview.chars().take(PREVIEW_MAX_CHARS).all(|c| c == 'é'));
        assert!(preview.contains("truncated"));

        // Exactly at the limit: no truncation marker.
        let exact = "y".repeat(PREVIEW_MAX_CHARS);
        assert_eq!(preview_text(&exact), exact);
    }

    #[test]
    fn preview_export_shows_text_or_a_binary_placeholder() {
        // Text kinds pass through (lossy-decoded and truncated).
        let text = preview_export(ExporterKind::Csv, b"a,b\n1,2\n");
        assert_eq!(text, "a,b\n1,2\n");

        // Binary kinds show a placeholder with the byte count.
        let placeholder = preview_export(ExporterKind::Xlsx, b"PK\x03\x04binary");
        assert!(placeholder.contains("binary XLSX export"));
        assert!(placeholder.contains("10 bytes"));
        assert!(!placeholder.contains("PK"));

        let placeholder = preview_export(ExporterKind::ProjectArchive, &[0x1f, 0x8b]);
        assert!(placeholder.contains("binary Project archive export"));
        assert!(placeholder.contains("2 bytes"));
    }

    // Verifies preview_export slices multi-MB UTF-8 buffers cleanly without splitting chars.
    #[test]
    fn preview_expt_bounds_utf8() {
        let txt = format!("a{}", "😀".repeat(PREVIEW_MAX_CHARS + 500));
        let prv = preview_export(ExporterKind::Csv, txt.as_bytes());
        assert!(prv.starts_with("a😀"));
        assert!(!prv.contains('\u{FFFD}'));
        assert!(prv.contains("truncated at 2000 chars"));
    }

    // Verifies zero-alloc cell_byte_len matches Display byte lengths across all variants.
    #[test]
    fn cell_byte_len_exact() {
        let vals = [
            CellValue::Null,
            CellValue::string("hello"),
            CellValue::number(42.5),
            CellValue::Boolean(true),
            CellValue::Boolean(false),
            CellValue::Date("2026-12-29T10:00:00Z".to_string()),
            CellValue::Error("boom".to_string()),
        ];
        for val in &vals {
            assert_eq!(cell_byte_len(val), val.to_string().len(), "mismatch for {val:?}");
        }
    }

    // ---- on-error policies ----

    /// A grid whose single column mixes a date-parseable and an
    /// unparseable string, for the on-error policy tests. `toDate(value)`
    /// succeeds on row 0 and fails on row 1 (verified against
    /// refiners-core's own on-error tests).
    fn date_mix_grid() -> Grid {
        let cm = ColumnModel::new(vec!["d".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("2026-01-15")]),
            Row::from_values(vec![CellValue::string("not a date")]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    #[test]
    fn on_error_labels_roundtrip() {
        for policy in ON_ERROR_CHOICES {
            assert_eq!(on_error_from_label(on_error_label(policy)), Some(policy));
        }
        assert_eq!(on_error_from_label("nope"), None);
    }

    #[test]
    fn apply_transform_fail_fast_aborts_without_mutating() {
        let mut grid = date_mix_grid();
        let mut history = History::new();
        let err =
            apply_transform(&mut grid, &mut history, 0, "toDate(value)", OnError::FailFast)
                .unwrap_err();
        assert!(!err.is_empty());
        assert!(!history.can_undo());
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("2026-01-15")
        );
    }

    #[test]
    fn apply_transform_keep_original_skips_failing_cells() {
        let mut grid = date_mix_grid();
        let mut history = History::new();
        let applied =
            apply_transform(&mut grid, &mut history, 0, "toDate(value)", OnError::KeepOriginal)
                .unwrap();
        // Row 0 parses to a date (changed); row 1 fails and keeps its
        // original string (unchanged, not recorded).
        assert_eq!(applied, 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::date("2026-01-15T00:00:00Z").unwrap()
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("not a date")
        );
        assert!(history.can_undo());
    }

    #[test]
    fn apply_transform_store_error_records_error_cells() {
        let mut grid = date_mix_grid();
        let mut history = History::new();
        let applied =
            apply_transform(&mut grid, &mut history, 0, "toDate(value)", OnError::StoreError)
                .unwrap();
        assert_eq!(applied, 2);
        assert!(matches!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            CellValue::Error(_)
        ));
    }

    #[test]
    fn apply_transform_store_blank_nulls_failing_cells() {
        let mut grid = date_mix_grid();
        let mut history = History::new();
        let applied =
            apply_transform(&mut grid, &mut history, 0, "toDate(value)", OnError::StoreBlank)
                .unwrap();
        assert_eq!(applied, 2);
        assert_eq!(grid.row(1).unwrap().get(0).unwrap().value(), &CellValue::Null);
    }

    // ---- one-click common transforms ----

    /// A single-column grid of arbitrary cell values.
    fn text_grid(values: Vec<CellValue>) -> Grid {
        let cm = ColumnModel::new(vec!["text".to_string()]).unwrap();
        let rows = values
            .into_iter()
            .map(|v| Row::from_values(vec![v]))
            .collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    #[test]
    fn common_transform_labels_are_unique() {
        let labels: Vec<&str> = CommonTransform::ALL.iter().map(|t| t.label()).collect();
        let mut dedup = labels.clone();
        dedup.sort_unstable();
        dedup.dedup();
        assert_eq!(labels.len(), dedup.len());
    }

    #[test]
    fn apply_common_transform_collapse_whitespace_records_history() {
        let mut grid = text_grid(vec![
            CellValue::string("a  b\t\tc"),
            CellValue::string("x   y"),
            CellValue::string("plain"),
            CellValue::Null,
        ]);
        let mut history = History::new();
        let applied = apply_common_transform(
            &mut grid,
            &mut history,
            0,
            CommonTransform::CollapseWhitespace,
        )
        .unwrap();
        // Two cells change; the others are no-ops.
        assert_eq!(applied, 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("a b c")
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("x y")
        );
        assert!(history.can_undo());
        // One undo step reverts the WHOLE transform (both cells), not
        // just the most recent cell.
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("a  b\t\tc")
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("x   y")
        );
        assert!(!history.can_undo());
        // Redo re-applies both cells in one step.
        assert_eq!(redo(&mut grid, &mut history), "redid operation");
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("a b c")
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("x y")
        );
    }

    #[test]
    fn apply_common_transform_string_transforms() {
        // Smart quotes → ASCII.
        let mut grid = text_grid(vec![CellValue::string("\u{201C}hi\u{201D} \u{2014} ok")]);
        let mut history = History::new();
        let applied = apply_common_transform(
            &mut grid,
            &mut history,
            0,
            CommonTransform::SmartQuotesToAscii,
        )
        .unwrap();
        assert_eq!(applied, 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("\"hi\" \u{2014} ok")
        );
        // Dashes → ASCII (applied on top of the previous result).
        let applied = apply_common_transform(&mut grid, &mut history, 0, CommonTransform::DashesToAscii)
            .unwrap();
        assert_eq!(applied, 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("\"hi\" - ok")
        );
        // Unescape HTML entities.
        let mut grid = text_grid(vec![CellValue::string("&lt;tag&gt; &amp;")]);
        let mut history = History::new();
        let applied = apply_common_transform(
            &mut grid,
            &mut history,
            0,
            CommonTransform::UnescapeHtmlEntities,
        )
        .unwrap();
        assert_eq!(applied, 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("<tag> &")
        );
    }

    #[test]
    fn apply_common_transform_to_rows_leaves_hidden_rows_unchanged() {
        let mut grid = text_grid(vec![
            CellValue::string("hidden  value"),
            CellValue::string("visible  value"),
            CellValue::string("other  value"),
        ]);
        let original = grid.clone();
        let mut history = History::new();
        assert_eq!(
            apply_common_transform_to_rows(
                &mut grid,
                &mut history,
                0,
                CommonTransform::CollapseWhitespace,
                &[1],
            )
            .unwrap(),
            1
        );
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("hidden  value")
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("visible value")
        );
        assert_eq!(
            grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("other  value")
        );
        assert_eq!(history.len(), 1);
        assert!(history.undo(&mut grid));
        assert_eq!(grid, original);
    }

    #[test]
    fn apply_common_transform_passes_non_string_cells_through() {
        let mut grid = text_grid(vec![
            CellValue::number(3.0),
            CellValue::boolean(true),
            CellValue::Null,
            CellValue::date("2024-03-05T14:30:07Z").unwrap(),
        ]);
        let mut history = History::new();
        for transform in CommonTransform::ALL {
            if matches!(
                transform,
                CommonTransform::ToNumber
                    | CommonTransform::ToDate
                    | CommonTransform::ToText
                    | CommonTransform::ToNull
                    | CommonTransform::ToEmptyString
            ) {
                continue;
            }
            let applied = apply_common_transform(&mut grid, &mut history, 0, transform).unwrap();
            assert_eq!(applied, 0, "unexpected change for {transform:?}");
        }
        assert!(!history.can_undo());
    }

    #[test]
    fn apply_common_transform_type_and_blank_variants() {
        let mut grid = text_grid(vec![
            CellValue::string(" 42.5 "),
            CellValue::string("2024-03-05"),
            CellValue::boolean(true),
            CellValue::string("keep"),
        ]);
        let mut history = History::new();
        assert_eq!(
            apply_common_transform(&mut grid, &mut history, 0, CommonTransform::ToNumber).unwrap(),
            2
        );
        assert_eq!(grid.rows()[0].cells()[0].value(), &CellValue::number(42.5));
        assert_eq!(grid.rows()[2].cells()[0].value(), &CellValue::number(1.0));
        assert_eq!(grid.rows()[3].cells()[0].value(), &CellValue::string("keep"));

        assert_eq!(
            apply_common_transform(&mut grid, &mut history, 0, CommonTransform::ToDate).unwrap(),
            1
        );
        assert_eq!(
            grid.rows()[1].cells()[0].value(),
            &CellValue::date("2024-03-05T00:00:00Z").unwrap()
        );

        assert_eq!(
            apply_common_transform(&mut grid, &mut history, 0, CommonTransform::ToText).unwrap(),
            3
        );
        assert_eq!(grid.rows()[0].cells()[0].value(), &CellValue::string("42.5"));
        assert_eq!(
            grid.rows()[1].cells()[0].value(),
            &CellValue::string("2024-03-05T00:00:00Z")
        );

        assert_eq!(
            apply_common_transform(&mut grid, &mut history, 0, CommonTransform::ToEmptyString)
                .unwrap(),
            4
        );
        assert_eq!(grid.rows()[0].cells()[0].value(), &CellValue::string(""));

        assert_eq!(
            apply_common_transform(&mut grid, &mut history, 0, CommonTransform::ToNull).unwrap(),
            4
        );
        assert_eq!(grid.rows()[0].cells()[0].value(), &CellValue::Null);
        assert!(history.undo(&mut grid));
        assert_eq!(grid.rows()[0].cells()[0].value(), &CellValue::string(""));
    }

    #[test]
    fn apply_common_transform_rejects_out_of_bounds_column() {
        let mut grid = text_grid(vec![CellValue::string("x")]);
        let mut history = History::new();
        assert!(
            apply_common_transform(&mut grid, &mut history, 1, CommonTransform::CollapseWhitespace)
                .is_err()
        );
        assert!(!history.can_undo());
    }

    // ---- custom tabular export (CSV/TSV options) ----

    /// A grid with a date cell and a label cell.
    fn date_grid() -> Grid {
        let cm = ColumnModel::new(vec!["when".to_string(), "label".to_string()]).unwrap();
        let rows = vec![Row::from_values(vec![
            CellValue::date("2024-03-05T14:30:07Z").unwrap(),
            CellValue::string("x"),
        ])];
        Grid::with_rows(cm, rows).unwrap()
    }

    #[test]
    fn run_export_csv_applies_column_selection_and_date_format() {
        let grid = date_grid();
        let opts = ExportOptions {
            csv_columns: "1,0".to_string(),
            csv_date_format: "yyyy-MM-dd".to_string(),
            ..ExportOptions::default()
        };

        let out = run_text(ExporterKind::Csv, &grid, &opts);
        assert_eq!(out, "label,when\nx,2024-03-05\n");

        // TSV honors the same options with a tab delimiter.
        let out = run_text(ExporterKind::Tsv, &grid, &opts);
        assert_eq!(out, "label\twhen\nx\t2024-03-05\n");

        // Default options keep all columns and the ISO date output.
        let out = run_text(ExporterKind::Csv, &grid, &ExportOptions::default());
        assert_eq!(out, "when,label\n2024-03-05T14:30:07Z,x\n");
    }

    #[test]
    fn run_export_csv_rejects_invalid_custom_tabular_options() {
        let grid = date_grid();

        let opts = ExportOptions {
            csv_columns: "nope".to_string(),
            ..ExportOptions::default()
        };
        assert!(run_export(ExporterKind::Csv, &grid, &History::new(), &opts).is_err());

        let opts = ExportOptions {
            csv_date_format: "yyyy-QQ".to_string(),
            ..ExportOptions::default()
        };
        let err = run_export(ExporterKind::Csv, &grid, &History::new(), &opts).unwrap_err();
        assert!(
            err.contains("invalid export option"),
            "unexpected error: {err}"
        );
    }

    // ---- column operations ----

    /// The column names of `grid` as a Vec of &str, for order assertions.
    fn col_names(grid: &Grid) -> Vec<&str> {
        grid.column_model()
            .names()
            .iter()
            .map(|s| s.as_str())
            .collect()
    }

    #[test]
    fn add_column_based_on_inserts_after_source_and_undoes() {
        let mut grid = demo_grid();
        let mut history = History::new();
        let index = add_column_based_on(
            &mut grid,
            &mut history,
            0,
            "upper",
            "value.toUppercase()",
            OnError::FailFast,
        )
        .unwrap();
        // Inserted immediately after the source column (0).
        assert_eq!(index, 1);
        assert_eq!(col_names(&grid), vec!["name", "upper", "dept", "salary"]);
        // Null receivers null-propagate (row 1), so only non-null rows
        // are asserted here.
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("ALICE")
        );
        assert_eq!(
            grid.row(3).unwrap().get(1).unwrap().value(),
            &CellValue::string("BOB")
        );
        // One undo removes the whole column; redo re-adds it.
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert_eq!(col_names(&grid), vec!["name", "dept", "salary"]);
        assert!(!history.can_undo());
        assert_eq!(redo(&mut grid, &mut history), "redid operation");
        assert_eq!(col_names(&grid), vec!["name", "upper", "dept", "salary"]);
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("ALICE")
        );
    }

    #[test]
    fn add_column_rejects_blank_duplicate_and_failing_expr() {
        let mut grid = demo_grid();
        let mut history = History::new();
        // Blank name (after trimming).
        assert!(
            add_column_based_on(&mut grid, &mut history, 0, "  ", "rowIndex", OnError::FailFast)
                .is_err()
        );
        // Duplicate name.
        assert!(
            add_column_based_on(&mut grid, &mut history, 0, "dept", "rowIndex", OnError::FailFast)
                .is_err()
        );
        // Failing expression under the fail-fast policy.
        assert!(
            add_column_based_on(
                &mut grid,
                &mut history,
                0,
                "x",
                "no_such_variable",
                OnError::FailFast
            )
            .is_err()
        );
        // Bad source column.
        assert!(
            add_column_based_on(&mut grid, &mut history, 9, "x", "rowIndex", OnError::FailFast)
                .is_err()
        );
        // Nothing was executed.
        assert_eq!(col_names(&grid), vec!["name", "dept", "salary"]);
        assert!(!history.can_undo());
    }

    #[test]
    fn remove_column_at_removes_and_undo_restores() {
        let mut grid = demo_grid();
        let mut history = History::new();
        remove_column_at(&mut grid, &mut history, 1).unwrap();
        assert_eq!(col_names(&grid), vec!["name", "salary"]);
        // Undo re-inserts the column with its prior values.
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert_eq!(col_names(&grid), vec!["name", "dept", "salary"]);
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("Engineering")
        );
        assert_eq!(redo(&mut grid, &mut history), "redid operation");
        assert_eq!(col_names(&grid), vec!["name", "salary"]);
    }

    #[test]
    fn remove_column_rejects_last_remaining_column() {
        let mut grid = text_grid(vec![CellValue::string("x")]);
        let mut history = History::new();
        assert!(remove_column_at(&mut grid, &mut history, 0).is_err());
        assert_eq!(col_names(&grid), vec!["text"]);
        assert!(!history.can_undo());
    }

    #[test]
    fn move_column_by_nudges_and_undo_restores_order() {
        let mut grid = demo_grid();
        let mut history = History::new();
        let to = move_column_by(&mut grid, &mut history, 0, 1).unwrap();
        assert_eq!(to, 1);
        assert_eq!(col_names(&grid), vec!["dept", "name", "salary"]);
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert_eq!(col_names(&grid), vec!["name", "dept", "salary"]);
        assert_eq!(redo(&mut grid, &mut history), "redid operation");
        assert_eq!(col_names(&grid), vec!["dept", "name", "salary"]);
    }

    #[test]
    fn move_column_by_rejects_moving_past_the_edges() {
        let mut grid = demo_grid();
        let mut history = History::new();
        assert!(move_column_by(&mut grid, &mut history, 0, -1).is_err());
        assert!(move_column_by(&mut grid, &mut history, 2, 1).is_err());
        // A zero delta is a no-op that records nothing.
        assert_eq!(move_column_by(&mut grid, &mut history, 1, 0).unwrap(), 1);
        assert!(!history.can_undo());
        assert_eq!(col_names(&grid), vec!["name", "dept", "salary"]);
    }

    #[test]
    fn bulk_rename_validates_and_undoes_as_one_operation() {
        let mut grid = demo_grid();
        let mut history = History::new();
        let names = parse_bulk_column_names("person\nteam\npay", 3).unwrap();
        assert_eq!(rename_columns(&mut grid, &mut history, &names).unwrap(), 3);
        assert_eq!(col_names(&grid), vec!["person", "team", "pay"]);
        assert_eq!(history.len(), 1);
        assert!(history.undo(&mut grid));
        assert_eq!(col_names(&grid), vec!["name", "dept", "salary"]);
        assert!(parse_bulk_column_names("a\na\nc", 3).is_err());
        assert!(parse_bulk_column_names("a\n\nc", 3).is_err());
        assert!(parse_bulk_column_names("a\nb", 3).is_err());
    }

    #[test]
    fn clean_column_names_is_undoable() {
        let mut grid = demo_grid();
        grid.column_model_mut().rename(0, "  First   Name!!! ").unwrap();
        grid.column_model_mut().rename(1, "First Name").unwrap();
        let mut history = History::new();
        assert_eq!(clean_column_names(&mut grid, &mut history).unwrap(), 2);
        assert_eq!(col_names(&grid), vec!["First Name", "First Name 2", "salary"]);
        assert!(history.undo(&mut grid));
        assert_eq!(col_names(&grid), vec!["  First   Name!!! ", "First Name", "salary"]);
    }

    #[test]
    fn append_rows_maps_by_name_and_preserves_missing_cells_as_null() {
        let mut grid = demo_grid();
        let incoming = Grid::with_rows(
            ColumnModel::new(vec!["salary".to_string(), "name".to_string()]).unwrap(),
            vec![Row::from_values(vec![
                CellValue::number(1.0),
                CellValue::string("Dora"),
            ])],
        )
        .unwrap();
        let mut history = History::new();
        assert_eq!(append_grid_rows(&mut grid, &mut history, &incoming).unwrap(), 1);
        assert_eq!(grid.len(), 6);
        assert_eq!(grid.row(5).unwrap().get(0).unwrap().value(), &CellValue::string("Dora"));
        assert_eq!(grid.row(5).unwrap().get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(grid.row(5).unwrap().get(2).unwrap().value(), &CellValue::number(1.0));
        assert!(history.undo(&mut grid));
        assert_eq!(grid.len(), 5);

        let unknown = Grid::with_rows(
            ColumnModel::new(vec!["unknown".to_string()]).unwrap(),
            vec![Row::from_values(vec![CellValue::string("x")])],
        )
        .unwrap();
        assert!(append_grid_rows(&mut grid, &mut history, &unknown).is_err());
        assert_eq!(grid.len(), 5);
    }

    // ---- clustering panel ----

    /// A single-column grid with colliding values for the clustering
    /// tests: three spellings of "New York" (same fingerprint key),
    /// two identical "Boston" rows, one singleton "Chicago", one blank.
    fn cluster_grid() -> Grid {
        let cm = ColumnModel::new(vec!["city".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("New York")]),
            Row::from_values(vec![CellValue::string("new york")]),
            Row::from_values(vec![CellValue::string("NEW YORK")]),
            Row::from_values(vec![CellValue::string("Boston")]),
            Row::from_values(vec![CellValue::string("Boston")]),
            Row::from_values(vec![CellValue::string("Chicago")]),
            Row::from_values(vec![CellValue::Null]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    #[test]
    fn cluster_method_labels_roundtrip() {
        for method in ClusterMethod::ALL {
            assert_eq!(ClusterMethod::from_label(method.label()), Some(method));
        }
        assert_eq!(ClusterMethod::from_label("nope"), None);
    }

    #[test]
    fn run_clustering_keyer_filters_singletons_and_sorts() {
        let grid = cluster_grid();
        let clusters =
            run_clustering(&grid, 0, ClusterMethod::Keyer(Keyer::Fingerprint)).unwrap();
        // "Chicago" is a singleton and is filtered out; the blank cell
        // is skipped by cluster_column.
        assert_eq!(clusters.len(), 2);
        // Sorted by member count descending: New York (3) before
        // Boston (2). The representative is the most frequent value,
        // ties broken by earliest row.
        assert_eq!(clusters[0].members.len(), 3);
        assert_eq!(clusters[0].representative, "New York");
        assert_eq!(clusters[1].members.len(), 2);
        assert_eq!(clusters[1].representative, "Boston");
    }

    #[test]
    fn run_clustering_knn_groups_identical_processed_values() {
        let grid = cluster_grid();
        let clusters =
            run_clustering(&grid, 0, ClusterMethod::Knn(Distance::Levenshtein)).unwrap();
        // The three "New York" spellings preprocess identically
        // (distance 0, same block), as do the two "Boston" rows;
        // "Chicago" is a singleton and kNN returns multi-member
        // clusters only.
        assert_eq!(clusters.len(), 2);
        assert_eq!(clusters[0].members.len(), 3);
        assert_eq!(clusters[1].members.len(), 2);
    }

    #[test]
    fn parse_separator_validates_single_character() {
        // #3392: empty means "default fingerprint"; one char is the
        // separator; longer input is rejected.
        assert_eq!(parse_separator("").unwrap(), None);
        assert_eq!(parse_separator("   ").unwrap(), None);
        assert_eq!(parse_separator(",").unwrap(), Some(','));
        assert_eq!(parse_separator(" ; ").unwrap(), Some(';'));
        assert!(parse_separator("::").is_err());
        assert!(parse_separator("ab").is_err());
    }

    #[test]
    fn cluster_variants_counts_and_orders_like_the_representative() {
        let grid = cluster_grid();
        let clusters =
            run_clustering(&grid, 0, ClusterMethod::Keyer(Keyer::Fingerprint)).unwrap();
        // The New York cluster: three spellings, one occurrence each —
        // ties break by earliest row, so the first variant is the
        // representative.
        let ny = &clusters[0];
        let variants = cluster_variants(ny);
        assert_eq!(variants.len(), 3);
        assert!(variants.iter().all(|(_, count)| *count == 1));
        assert_eq!(variants[0].0, ny.representative);
        assert_eq!(variants[0].0, "New York"); // earliest row wins the tie
        // The Boston cluster: two identical values.
        let boston = &clusters[1];
        assert_eq!(cluster_variants(boston), vec![("Boston".to_string(), 2)]);
        assert_eq!(boston.representative, "Boston");
    }

    #[test]
    fn merge_cluster_to_canonical_merges_to_the_chosen_variant() {
        let mut grid = cluster_grid();
        let mut history = History::new();
        let clusters =
            run_clustering(&grid, 0, ClusterMethod::Keyer(Keyer::Fingerprint)).unwrap();
        let ny = clusters[0].clone();
        // Default canonical (the representative) merges the two
        // other spellings into "New York".
        let changed = merge_cluster_to_canonical(&mut grid, &mut history, 0, &ny, "New York").unwrap();
        assert_eq!(changed, 2);
        assert_eq!(grid.row(1).unwrap().get(0).unwrap().value(), &CellValue::string("New York"));
        assert_eq!(grid.row(2).unwrap().get(0).unwrap().value(), &CellValue::string("New York"));
        // One undoable history entry; undo restores the spellings.
        assert!(history.can_undo());
        assert!(history.undo(&mut grid));
        assert_eq!(grid.row(1).unwrap().get(0).unwrap().value(), &CellValue::string("new york"));
        // Merging to a non-representative variant works too: pick
        // "NEW YORK" as canonical.
        let clusters =
            run_clustering(&grid, 0, ClusterMethod::Keyer(Keyer::Fingerprint)).unwrap();
        let ny = clusters[0].clone();
        let changed = merge_cluster_to_canonical(&mut grid, &mut history, 0, &ny, "NEW YORK").unwrap();
        assert_eq!(changed, 2);
        assert_eq!(grid.row(0).unwrap().get(0).unwrap().value(), &CellValue::string("NEW YORK"));
        assert_eq!(grid.row(1).unwrap().get(0).unwrap().value(), &CellValue::string("NEW YORK"));
        // A canonical value outside the cluster's variants is rejected.
        assert!(merge_cluster_to_canonical(&mut grid, &mut history, 0, &ny, "Boston").is_err());
    }

    #[test]
    fn merge_cluster_to_canonical_noop_when_all_cells_hold_the_canonical() {
        // A cluster whose members all already hold the same value
        // (identical strings share a fingerprint key): merging to that
        // value changes nothing and records no history entry.
        let cm = ColumnModel::new(vec!["city".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("Boston")]),
            Row::from_values(vec![CellValue::string("Boston")]),
        ];
        let mut grid = Grid::with_rows(cm, rows).unwrap();
        let mut history = History::new();
        let clusters =
            run_clustering(&grid, 0, ClusterMethod::Keyer(Keyer::Fingerprint)).unwrap();
        assert_eq!(clusters.len(), 1);
        let changed =
            merge_cluster_to_canonical(&mut grid, &mut history, 0, &clusters[0], "Boston").unwrap();
        assert_eq!(changed, 0);
        assert!(!history.can_undo());
    }

    #[test]
    fn parse_knn_options_validate_inputs() {
        // Threshold: empty = default, finite >= 0 accepted.
        assert_eq!(parse_knn_threshold("").unwrap(), KNN_MAX_DISTANCE);
        assert_eq!(parse_knn_threshold("  ").unwrap(), KNN_MAX_DISTANCE);
        assert_eq!(parse_knn_threshold("0.5").unwrap(), 0.5);
        assert_eq!(parse_knn_threshold("0").unwrap(), 0.0);
        assert!(parse_knn_threshold("abc").is_err());
        assert!(parse_knn_threshold("-0.1").is_err());
        assert!(parse_knn_threshold("NaN").is_err());
        assert!(parse_knn_threshold("inf").is_err());
        // Block size: empty = default, positive whole numbers only.
        assert_eq!(parse_knn_block_size("").unwrap(), KNN_BLOCK_SIZE);
        assert_eq!(parse_knn_block_size("4").unwrap(), 4);
        assert!(parse_knn_block_size("0").is_err());
        assert!(parse_knn_block_size("-3").is_err());
        assert!(parse_knn_block_size("2.5").is_err());
        assert!(parse_knn_block_size("x").is_err());
    }

    #[test]
    fn run_clustering_from_inputs_dispatches_per_method() {
        let grid = cluster_grid();
        // kNN with explicit options matches the fixed-default path.
        let via_inputs = run_clustering_from_inputs(
            &grid,
            0,
            ClusterMethod::Knn(Distance::Levenshtein),
            "",
            "",
            "",
        )
        .unwrap();
        let via_defaults =
            run_clustering(&grid, 0, ClusterMethod::Knn(Distance::Levenshtein)).unwrap();
        assert_eq!(via_inputs, via_defaults);
        // A zero threshold still groups identically-processed values
        // (distance 0) but nothing else.
        let strict = run_clustering_from_inputs(
            &grid,
            0,
            ClusterMethod::Knn(Distance::Levenshtein),
            "",
            "0",
            "",
        )
        .unwrap();
        assert_eq!(strict.len(), 2);
        // Invalid kNN inputs surface as errors.
        assert!(run_clustering_from_inputs(
            &grid,
            0,
            ClusterMethod::Knn(Distance::Levenshtein),
            "",
            "abc",
            ""
        )
        .is_err());
        // Fingerprint with a custom separator splits tokens on that
        // character instead of whitespace (#3392).
        let cm = ColumnModel::new(vec!["name".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("Smith, John")]),
            Row::from_values(vec![CellValue::string("John, Smith")]),
            Row::from_values(vec![CellValue::string("Bob")]),
        ];
        let names = Grid::with_rows(cm, rows).unwrap();
        let clusters = run_clustering_from_inputs(
            &names,
            0,
            ClusterMethod::Keyer(Keyer::Fingerprint),
            ",",
            "",
            "",
        )
        .unwrap();
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].members.len(), 2);
        // A distinguishing case: with the default fingerprint, ';'
        // is stripped punctuation, so "a;b" and "ab" share the key
        // "ab" and cluster; with ';' as the custom separator, "a;b"
        // splits into tokens "a"/"b" (key "a b") and no longer
        // matches "ab" (key "ab").
        let cm2 = ColumnModel::new(vec!["v".to_string()]).unwrap();
        let rows2 = vec![
            Row::from_values(vec![CellValue::string("a;b")]),
            Row::from_values(vec![CellValue::string("ab")]),
        ];
        let pairs = Grid::with_rows(cm2, rows2).unwrap();
        let default_clusters = run_clustering_from_inputs(
            &pairs,
            0,
            ClusterMethod::Keyer(Keyer::Fingerprint),
            "",
            "",
            "",
        )
        .unwrap();
        assert_eq!(default_clusters.len(), 1);
        let custom = run_clustering_from_inputs(
            &pairs,
            0,
            ClusterMethod::Keyer(Keyer::Fingerprint),
            ";",
            "",
            "",
        )
        .unwrap();
        assert!(custom.is_empty());
    }

    #[test]
    fn run_clustering_with_separator_splits_tokens_on_the_separator() {
        // #3392: with separator ',' and no surrounding whitespace,
        // "Smith,John" and "John,Smith" share a fingerprint key. The
        // default fingerprint strips the comma as punctuation without
        // splitting, giving "smithjohn" vs "johnsmith" — distinct keys.
        let cm = ColumnModel::new(vec!["name".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("Smith,John")]),
            Row::from_values(vec![CellValue::string("John,Smith")]),
            Row::from_values(vec![CellValue::string("Doe,Jane")]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();

        let clusters = run_clustering_with_separator(&grid, 0, ',').unwrap();
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].members.len(), 2);

        // The default fingerprint keeps all three apart (each is a
        // singleton and filtered out).
        let default_clusters =
            run_clustering(&grid, 0, ClusterMethod::Keyer(Keyer::Fingerprint)).unwrap();
        assert!(default_clusters.is_empty());
    }

    #[test]
    fn merge_cluster_at_merges_to_representative_and_undoes() {
        let mut grid = cluster_grid();
        let mut history = History::new();
        let clusters =
            run_clustering(&grid, 0, ClusterMethod::Keyer(Keyer::Fingerprint)).unwrap();
        // Merge the New York cluster (representative "New York"): the
        // row-0 cell already holds it and is skipped; rows 1-2 change.
        let changed = merge_cluster_at(&mut grid, &mut history, 0, &clusters[0]).unwrap();
        assert_eq!(changed, 2);
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("New York")
        );
        assert_eq!(
            grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("New York")
        );
        assert!(history.can_undo());
        // One undo restores both cells.
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("new york")
        );
        assert_eq!(
            grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("NEW YORK")
        );
        assert!(!history.can_undo());
    }

    #[test]
    fn merge_cluster_at_noop_records_no_history() {
        let mut grid = cluster_grid();
        let mut history = History::new();
        let clusters =
            run_clustering(&grid, 0, ClusterMethod::Keyer(Keyer::Fingerprint)).unwrap();
        // The Boston cluster's members already hold the representative.
        let changed = merge_cluster_at(&mut grid, &mut history, 0, &clusters[1]).unwrap();
        assert_eq!(changed, 0);
        assert!(!history.can_undo());
    }

    #[test]
    fn run_clustering_rejects_bad_column() {
        let grid = cluster_grid();
        assert!(run_clustering(&grid, 5, ClusterMethod::Keyer(Keyer::Fingerprint)).is_err());
        assert!(run_clustering(&grid, 5, ClusterMethod::Knn(Distance::Levenshtein)).is_err());
        assert!(run_clustering(&grid, 5, ClusterMethod::Knn(Distance::Ppm)).is_err());
    }

    // kNN PPM method round-trips label and groups near-duplicate strings.
    #[test]
    fn cluster_ppm_groups_near_dups() {
        assert_eq!(ClusterMethod::ALL.len(), 10);
        assert_eq!(
            ClusterMethod::from_label("kNN - PPM"),
            Some(ClusterMethod::Knn(Distance::Ppm))
        );
        let grid = cluster_grid();
        let clusters = run_clustering_from_inputs(
            &grid,
            0,
            ClusterMethod::Knn(Distance::Ppm),
            "",
            "0.45",
            "6",
        )
        .unwrap();
        assert_eq!(clusters.len(), 2);
        assert_eq!(clusters[0].members.len(), 3);
        assert_eq!(clusters[1].members.len(), 2);
    }

    #[test]
    fn protection_policy_validates_parameters_and_suppression() {
        let grid = demo_grid();
        let policy = build_protection_policy(
            &grid,
            0,
            ProtectionActionKind::RandomNumber,
            "1.5",
            "9.5",
            true,
            "0,2",
            "3",
        )
        .unwrap();
        assert_eq!(
            policy.actions.get(&0),
            Some(&refiners_core::ProtectionAction::RandomNumber {
                min: 1.5,
                max: 9.5
            })
        );
        assert_eq!(policy.suppression.unwrap().threshold, 3);
        assert!(build_protection_policy(
            &grid,
            0,
            ProtectionActionKind::RandomNumber,
            "9",
            "1",
            false,
            "",
            "2",
        )
        .is_err());
        assert!(build_protection_policy(
            &grid,
            0,
            ProtectionActionKind::Redact,
            "",
            "",
            true,
            "0,0",
            "2",
        )
        .is_err());
        assert!(build_protection_policy(
            &grid,
            0,
            ProtectionActionKind::Redact,
            "",
            "",
            true,
            "0",
            "1",
        )
        .is_err());
    }

    #[test]
    fn protection_applies_once_and_reuses_pseudonym_mapping() {
        let mut grid = demo_grid();
        let mut history = History::new();
        let policy = build_protection_policy(
            &grid,
            0,
            ProtectionActionKind::Pseudonymize,
            "",
            "",
            false,
            "",
            "2",
        )
        .unwrap();
        let (report, mapping) =
            apply_protection(&mut grid, &mut history, None, &policy, false).unwrap();
        assert!(report.changed_cells > 0);
        assert_eq!(history.past().len(), 1);
        let protected = grid.clone();
        let (repeated, mapping) =
            apply_protection(&mut grid, &mut history, mapping, &policy, false).unwrap();
        assert_eq!(repeated.changed_cells, 0);
        assert_eq!(grid, protected);
        assert_eq!(history.past().len(), 1);

        let (report, _) =
            apply_protection(&mut grid, &mut history, mapping, &policy, true).unwrap();
        assert_eq!(report.changed_cells, 0);
        assert!(!history.can_undo());
        assert!(!history.can_redo());
    }

    // ---- reconciliation judgments ----

    /// A grid whose first cell carries recon data with one candidate
    /// (unjudged), for the judgment tests.
    fn recon_cell_grid() -> Grid {
        let mut grid = text_grid(vec![
            CellValue::string("Douglas Adams"),
            CellValue::string("plain"),
        ]);
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Douglas Adams".to_string(),
            types: vec!["Q5".to_string()],
            score: 87.5,
        };
        let recon = Recon {
            judgment: ReconJudgment::None,
            matched: None,
            candidates: vec![candidate],
            service: "https://recon.example/api".to_string(),
            error: None,
        };
        grid.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(recon));
        grid
    }

    #[test]
    fn judgment_action_labels_are_unique() {
        let labels: Vec<&str> = JudgmentAction::ALL.iter().map(|a| a.label()).collect();
        let mut dedup = labels.clone();
        dedup.sort_unstable();
        dedup.dedup();
        assert_eq!(labels.len(), dedup.len());
    }

    #[test]
    fn apply_judgment_match_uses_best_candidate_and_undoes() {
        let mut grid = recon_cell_grid();
        let mut history = History::new();
        apply_judgment(&mut grid, &mut history, 0, 0, JudgmentAction::Match).unwrap();
        let recon = grid.row(0).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(recon.judgment, ReconJudgment::Matched);
        assert_eq!(recon.matched.as_ref().unwrap().id, "Q42");
        // Service and candidates are preserved.
        assert_eq!(recon.service, "https://recon.example/api");
        assert_eq!(recon.candidates.len(), 1);
        // The produced state satisfies OpenRefine's parse invariant.
        assert!(Recon::from_json(&recon.to_json()).is_ok());
        // One undo restores the prior (unjudged) recon state.
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        let recon = grid.row(0).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(recon.judgment, ReconJudgment::None);
        assert!(recon.matched.is_none());
        assert!(!history.can_undo());
    }

    #[test]
    fn apply_judgment_match_requires_candidates() {
        // No recon data at all.
        let mut grid = text_grid(vec![CellValue::string("x")]);
        let mut history = History::new();
        assert!(apply_judgment(&mut grid, &mut history, 0, 0, JudgmentAction::Match).is_err());
        // Recon data but an empty candidate list.
        let mut grid = text_grid(vec![CellValue::string("x")]);
        grid.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(Recon::new("svc")));
        let mut history = History::new();
        assert!(apply_judgment(&mut grid, &mut history, 0, 0, JudgmentAction::Match).is_err());
        assert!(!history.can_undo());
    }

    #[test]
    fn apply_judgment_new_names_entity_after_value() {
        let mut grid = text_grid(vec![CellValue::string("Douglas Adams")]);
        let mut history = History::new();
        apply_judgment(&mut grid, &mut history, 0, 0, JudgmentAction::New).unwrap();
        let recon = grid.row(0).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(recon.judgment, ReconJudgment::New);
        let matched = recon.matched.as_ref().unwrap();
        assert_eq!(matched.name, "Douglas Adams");
        assert_eq!(recon.service, "unknown");
        assert!(Recon::from_json(&recon.to_json()).is_ok());
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert!(grid.row(0).unwrap().get(0).unwrap().recon().is_none());
        // Blank cells cannot become new entities.
        let mut grid = text_grid(vec![CellValue::string("")]);
        let mut history = History::new();
        assert!(apply_judgment(&mut grid, &mut history, 0, 0, JudgmentAction::New).is_err());
        assert!(!history.can_undo());
    }

    #[test]
    fn apply_judgment_error_clears_candidates_and_undoes() {
        let mut grid = recon_cell_grid();
        let mut history = History::new();
        apply_judgment(&mut grid, &mut history, 0, 0, JudgmentAction::Error).unwrap();
        let recon = grid.row(0).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(recon.judgment, ReconJudgment::Error);
        assert!(recon.error.is_some());
        // OpenRefine's invariant: no candidates alongside an error.
        assert!(recon.candidates.is_empty());
        assert!(recon.matched.is_none());
        // Service preserved; the state round-trips through JSON.
        assert_eq!(recon.service, "https://recon.example/api");
        assert!(Recon::from_json(&recon.to_json()).is_ok());
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().recon().unwrap().judgment,
            ReconJudgment::None
        );
    }

    #[test]
    fn apply_judgment_discard_clears_recon_and_undoes() {
        let mut grid = recon_cell_grid();
        let mut history = History::new();
        apply_judgment(&mut grid, &mut history, 0, 0, JudgmentAction::Discard).unwrap();
        assert!(grid.row(0).unwrap().get(0).unwrap().recon().is_none());
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert!(grid.row(0).unwrap().get(0).unwrap().recon().is_some());
    }

    #[test]
    fn apply_judgment_rejects_bad_coordinates() {
        let mut grid = recon_cell_grid();
        let mut history = History::new();
        assert!(apply_judgment(&mut grid, &mut history, 9, 0, JudgmentAction::Discard).is_err());
        assert!(apply_judgment(&mut grid, &mut history, 0, 9, JudgmentAction::Discard).is_err());
        assert!(!history.can_undo());
    }

    #[test]
    fn judgment_state_text_describes_cells() {
        let grid = recon_cell_grid();
        assert_eq!(
            judgment_state_text(&grid, 0, 0),
            "judgment: none — service: https://recon.example/api"
        );
        assert_eq!(judgment_state_text(&grid, 1, 0), "no recon data");
        assert_eq!(judgment_state_text(&grid, 9, 0), "no such cell");
    }

    // ---- mass judgments and column-wide judgments ----

    /// A two-column grid whose first column carries recon data on rows
    /// 0 (unjudged, with a candidate) and 1 (already matched to that
    /// candidate); row 2 and the whole second column have no recon.
    fn mass_recon_grid() -> Grid {
        let cm = ColumnModel::new(vec!["a".to_string(), "b".to_string()]).unwrap();
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Douglas Adams".to_string(),
            types: vec!["Q5".to_string()],
            score: 87.5,
        };
        let unjudged = Recon {
            judgment: ReconJudgment::None,
            matched: None,
            candidates: vec![candidate.clone()],
            service: "https://recon.example/api".to_string(),
            error: None,
        };
        let matched = Recon {
            judgment: ReconJudgment::Matched,
            matched: Some(candidate.clone()),
            candidates: vec![candidate],
            service: "https://recon.example/api".to_string(),
            error: None,
        };
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("Douglas Adams"),
                CellValue::string("x"),
            ]),
            Row::from_values(vec![
                CellValue::string("already matched"),
                CellValue::string("y"),
            ]),
            Row::from_values(vec![CellValue::string("plain"), CellValue::string("z")]),
        ];
        let mut grid = Grid::with_rows(cm, rows).unwrap();
        grid.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(unjudged));
        grid.row_mut(1)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(matched));
        grid
    }

    #[test]
    fn mass_judgment_action_labels_are_unique() {
        let labels: Vec<&str> = MassJudgmentAction::ALL.iter().map(|a| a.label()).collect();
        let mut dedup = labels.clone();
        dedup.sort_unstable();
        dedup.dedup();
        assert_eq!(labels.len(), dedup.len());
    }

    #[test]
    fn mass_match_to_best_candidate_changes_only_unjudged_cells() {
        let mut grid = mass_recon_grid();
        let mut history = History::new();
        let changed = apply_mass_judgment(
            &mut grid,
            &mut history,
            0,
            MassJudgmentAction::MatchToBestCandidate,
        )
        .unwrap();
        // Row 0 is unjudged with a candidate: matched. Row 1 already
        // holds exactly that state (skipped as a no-op); row 2 has no
        // recon data (skipped).
        assert_eq!(changed, 1);
        let recon = grid.row(0).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(recon.judgment, ReconJudgment::Matched);
        assert_eq!(recon.matched.as_ref().unwrap().id, "Q42");
        assert_eq!(history.len(), 1);
        // One undo restores the prior unjudged state.
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().recon().unwrap().judgment,
            ReconJudgment::None
        );
        assert!(!history.can_undo());
    }

    #[test]
    fn mass_discard_judgments_clears_judgments_but_keeps_service() {
        let mut grid = mass_recon_grid();
        let mut history = History::new();
        let changed = apply_mass_judgment(
            &mut grid,
            &mut history,
            0,
            MassJudgmentAction::DiscardJudgments,
        )
        .unwrap();
        // Both recon cells change; the plain cell is skipped.
        assert_eq!(changed, 2);
        for row in 0..2 {
            let recon = grid.row(row).unwrap().get(0).unwrap().recon().unwrap();
            assert_eq!(recon.judgment, ReconJudgment::None);
            assert!(recon.candidates.is_empty());
            assert!(recon.matched.is_none());
            assert_eq!(recon.service, "https://recon.example/api");
        }
        assert!(grid.row(2).unwrap().get(0).unwrap().recon().is_none());
        // One undo restores both prior states exactly.
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        let recon = grid.row(0).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(recon.judgment, ReconJudgment::None);
        assert_eq!(recon.candidates.len(), 1);
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().recon().unwrap().judgment,
            ReconJudgment::Matched
        );
    }

    #[test]
    fn mass_judgment_noop_records_no_history() {
        // No recon data anywhere: nothing to discard.
        let mut grid = text_grid(vec![CellValue::string("x")]);
        let mut history = History::new();
        let changed = apply_mass_judgment(
            &mut grid,
            &mut history,
            0,
            MassJudgmentAction::DiscardJudgments,
        )
        .unwrap();
        assert_eq!(changed, 0);
        assert!(!history.can_undo());

        // Every recon cell already matched to its best candidate.
        let mut grid = mass_recon_grid();
        apply_mass_judgment(
            &mut grid,
            &mut history,
            0,
            MassJudgmentAction::MatchToBestCandidate,
        )
        .unwrap();
        let len = history.len();
        let changed = apply_mass_judgment(
            &mut grid,
            &mut history,
            0,
            MassJudgmentAction::MatchToBestCandidate,
        )
        .unwrap();
        assert_eq!(changed, 0);
        assert_eq!(history.len(), len);
    }

    #[test]
    fn copy_recon_between_columns_copies_and_undoes() {
        let mut grid = mass_recon_grid();
        let mut history = History::new();
        let changed = copy_recon_between_columns(&mut grid, &mut history, 0, 1).unwrap();
        // Rows 0 and 1 have source recon data; row 2 does not.
        assert_eq!(changed, 2);
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().recon(),
            grid.row(0).unwrap().get(0).unwrap().recon()
        );
        assert!(grid.row(2).unwrap().get(1).unwrap().recon().is_none());
        // One undo clears the copied recon data again.
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert!(grid.row(0).unwrap().get(1).unwrap().recon().is_none());
        assert!(grid.row(1).unwrap().get(1).unwrap().recon().is_none());
        // Same source and target, and bad columns, are rejected.
        assert!(copy_recon_between_columns(&mut grid, &mut history, 0, 0).is_err());
        assert!(copy_recon_between_columns(&mut grid, &mut history, 0, 9).is_err());
        assert!(copy_recon_between_columns(&mut grid, &mut history, 9, 1).is_err());
        assert!(!history.can_undo());
    }

    #[test]
    fn apply_judgment_to_column_new_skips_blank_cells_and_undoes() {
        let mut grid = text_grid(vec![
            CellValue::string("x"),
            CellValue::string(""),
            CellValue::string("y"),
        ]);
        let mut history = History::new();
        let changed =
            apply_judgment_to_column(&mut grid, &mut history, 0, JudgmentAction::New).unwrap();
        assert_eq!(changed, 2);
        let recon = grid.row(0).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(recon.judgment, ReconJudgment::New);
        assert_eq!(recon.matched.as_ref().unwrap().name, "x");
        assert!(grid.row(1).unwrap().get(0).unwrap().recon().is_none());
        assert_eq!(
            grid.row(2)
                .unwrap()
                .get(0)
                .unwrap()
                .recon()
                .unwrap()
                .matched
                .as_ref()
                .unwrap()
                .name,
            "y"
        );
        // One undo reverts the whole column application.
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert!(grid.row(0).unwrap().get(0).unwrap().recon().is_none());
        assert!(grid.row(2).unwrap().get(0).unwrap().recon().is_none());
        assert!(!history.can_undo());
    }

    #[test]
    fn apply_judgment_to_column_error_is_idempotent() {
        let mut grid = text_grid(vec![CellValue::string("x"), CellValue::string("y")]);
        let mut history = History::new();
        let changed =
            apply_judgment_to_column(&mut grid, &mut history, 0, JudgmentAction::Error).unwrap();
        assert_eq!(changed, 2);
        assert_eq!(history.len(), 1);
        // Re-applying produces exactly the same state: no new entry.
        let changed =
            apply_judgment_to_column(&mut grid, &mut history, 0, JudgmentAction::Error).unwrap();
        assert_eq!(changed, 0);
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn apply_judgment_to_column_match_skips_cells_without_candidates() {
        let mut grid = mass_recon_grid();
        let mut history = History::new();
        // Column 1 has no recon data at all: nothing to match.
        let changed =
            apply_judgment_to_column(&mut grid, &mut history, 1, JudgmentAction::Match).unwrap();
        assert_eq!(changed, 0);
        assert!(!history.can_undo());
        // Column 0: row 0 has a candidate (matched), row 1 is already
        // matched (no-op skip), row 2 has no recon data (skip).
        let changed =
            apply_judgment_to_column(&mut grid, &mut history, 0, JudgmentAction::Match).unwrap();
        assert_eq!(changed, 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().recon().unwrap().judgment,
            ReconJudgment::Matched
        );
    }

    #[test]
    fn column_judgments_reject_bad_columns() {
        let mut grid = mass_recon_grid();
        let mut history = History::new();
        assert!(apply_judgment_to_column(&mut grid, &mut history, 9, JudgmentAction::New).is_err());
        assert!(
            apply_mass_judgment(&mut grid, &mut history, 9, MassJudgmentAction::DiscardJudgments)
                .is_err()
        );
        assert!(!history.can_undo());
    }

    // ---- recon facets ----

    /// A grid with one cell per judgment state plus a no-recon cell,
    /// for the recon facet tests. Best-candidate scores: 80 (row 1)
    /// and 100 (row 2); rows 0, 3, 4 have no candidate.
    fn recon_facet_grid() -> Grid {
        let cm = ColumnModel::new(vec!["a".to_string()]).unwrap();
        let candidate = |id: &str, score: f64| ReconCandidate {
            id: id.to_string(),
            name: format!("name {id}"),
            types: vec![],
            score,
        };
        let rows = vec![
            Row::from_values(vec![CellValue::string("none")]),
            Row::from_values(vec![CellValue::string("unjudged")]),
            Row::from_values(vec![CellValue::string("matched")]),
            Row::from_values(vec![CellValue::string("new")]),
            Row::from_values(vec![CellValue::string("error")]),
        ];
        let mut grid = Grid::with_rows(cm, rows).unwrap();
        // Row 0 keeps no recon data.
        grid.row_mut(1)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(Recon {
                judgment: ReconJudgment::None,
                matched: None,
                candidates: vec![candidate("Q1", 80.0)],
                service: "svc".to_string(),
                error: None,
            }));
        grid.row_mut(2)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(Recon {
                judgment: ReconJudgment::Matched,
                matched: Some(candidate("Q2", 100.0)),
                candidates: vec![candidate("Q2", 100.0)],
                service: "svc".to_string(),
                error: None,
            }));
        grid.row_mut(3)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(Recon {
                judgment: ReconJudgment::New,
                matched: Some(candidate("Q3", 0.0)),
                candidates: vec![],
                service: "svc".to_string(),
                error: None,
            }));
        grid.row_mut(4)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(Recon {
                judgment: ReconJudgment::Error,
                matched: None,
                candidates: vec![],
                service: "svc".to_string(),
                error: Some("boom".to_string()),
            }));
        grid
    }

    #[test]
    fn run_recon_facets_counts_judgments_and_best_scores() {
        let grid = recon_facet_grid();
        let results = run_recon_facets(&grid, 0).unwrap();
        assert_eq!(
            results.judgment,
            JudgmentFacetStats {
                no_recon: 1,
                none: 1,
                matched: 1,
                new: 1,
                error: 1,
            }
        );
        assert_eq!(
            judgment_facet_summary(&results.judgment),
            "no recon: 1, unjudged: 1, matched: 1, new: 1, error: 1"
        );
        let bs = &results.best_score;
        assert_eq!(bs.count, 2);
        assert_eq!(bs.null_count, 3);
        assert_eq!(bs.non_numeric_count, 0);
        assert_eq!(bs.min, 80.0);
        assert_eq!(bs.max, 100.0);
        assert_eq!(bs.mean, 90.0);
    }

    #[test]
    fn run_recon_facets_rejects_bad_column() {
        let grid = recon_facet_grid();
        assert!(run_recon_facets(&grid, 9).is_err());
    }

    // ---- recon service connection ----

    #[test]
    fn validate_service_url_accepts_http_urls_and_rejects_bad_ones() {
        assert_eq!(
            validate_service_url(DEFAULT_RECON_SERVICE_URL).unwrap(),
            DEFAULT_RECON_SERVICE_URL
        );
        assert_eq!(
            validate_service_url("  https://example.com/api  ").unwrap(),
            "https://example.com/api"
        );
        assert_eq!(
            validate_service_url("http://localhost:8080/reconcile").unwrap(),
            "http://localhost:8080/reconcile"
        );
        for bad in [
            "",
            "   ",
            "example.com/api",
            "ftp://example.com/api",
            "https://",
            "https:///path",
            "https://exa mple.com",
            "https://example.com/a\tb",
        ] {
            assert!(validate_service_url(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn manifest_summary_lists_offered_metadata() {
        let value = serde_json::json!({
            "name": "Wikidata Reconciliation Service",
            "identifierSpace": "http://www.wikidata.org/entity/",
            "schemaSpace": "http://www.wikidata.org/prop/direct/",
            "versions": ["0.2"],
            "defaultTypes": [
                {"id": "Q5", "name": "human"},
                {"id": "Q515", "name": "city"}
            ],
            "view": {"url": "https://www.wikidata.org/wiki/{{id}}"},
            "preview": {
                "url": "https://wikidata.reconci.link/en/preview/{{id}}",
                "width": 400,
                "height": 200
            },
            "batchSize": 10
        });
        let manifest = ServiceManifest::from_json(&value, DEFAULT_RECON_SERVICE_URL).unwrap();
        let summary = manifest_summary(&manifest);
        assert!(summary.contains("name: Wikidata Reconciliation Service"));
        assert!(summary.contains("versions: 0.2"));
        assert!(summary.contains("default types: human (Q5), city (Q515)"));
        assert!(summary.contains("view: https://www.wikidata.org/wiki/{{id}}"));
        assert!(
            summary.contains("preview: https://wikidata.reconci.link/en/preview/{{id}} 400x200")
        );
        assert!(summary.contains("batch size: 10"));

        // Minimal manifest: required fields only, no versions field.
        let value = serde_json::json!({
            "name": "VIAF",
            "identifierSpace": "http://viaf.org/",
            "schemaSpace": "http://viaf.org/"
        });
        let manifest = ServiceManifest::from_json(&value, "https://viaf.org/reconcile").unwrap();
        let summary = manifest_summary(&manifest);
        assert!(summary.contains("name: VIAF"));
        assert!(summary.contains("versions: 0.1 only"));
        assert!(!summary.contains("default types"));
        assert!(!summary.contains("preview"));
        assert!(!summary.contains("batch size"));
    }

    #[test]
    fn connected_manifest_summary_covers_v1_and_extension_support() {
        let v1 = ReconV1Manifest::from_json(
            &serde_json::json!({
                "versions": ["1.0-draft"],
                "name": "VIAF",
                "view": { "url": "https://viaf.org/viaf/{id}" },
                "batchSize": 25,
                "authentication": {
                    "type": "apiKey",
                    "name": "apikey",
                    "in": "header"
                }
            }),
            "https://example.com/api",
        )
        .unwrap();
        let connected = ReconServiceManifest::V1(v1);
        let summary = connected_manifest_summary(&connected);
        assert!(summary.contains("name: VIAF"));
        assert!(summary.contains("versions: 1.0-draft"));
        assert!(summary.contains("batch size: 25"));
        assert!(summary.contains("authentication: apiKey (apikey) in header"));
        assert!(!supports_data_extension(&Some(connected)));
        assert!(!supports_data_extension(&None));
    }

    #[test]
    fn apply_recon_results_records_one_undoable_entry() {
        let mut grid = text_grid(vec![
            CellValue::string("Douglas Adams"),
            CellValue::string("Bob"),
        ]);
        let mut history = History::new();
        let recon = Recon {
            judgment: ReconJudgment::None,
            matched: None,
            candidates: vec![ReconCandidate {
                id: "Q42".to_string(),
                name: "Douglas Adams".to_string(),
                types: vec!["Q5".to_string()],
                score: 87.5,
            }],
            service: "Wikidata".to_string(),
            error: None,
        };
        let changed =
            apply_recon_results(&mut grid, &mut history, 0, vec![(0, recon.clone())]).unwrap();
        assert_eq!(changed, 1);
        let cell_recon = grid.row(0).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(cell_recon.service, "Wikidata");
        assert_eq!(cell_recon.candidates.len(), 1);
        assert_eq!(cell_recon.judgment, ReconJudgment::None);
        assert_eq!(history.len(), 1);
        // Row 1 has no result entry and stays untouched.
        assert!(grid.row(1).unwrap().get(0).unwrap().recon().is_none());
        // One undo clears the applied recon data.
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert!(grid.row(0).unwrap().get(0).unwrap().recon().is_none());
        assert!(!history.can_undo());
    }

    #[test]
    fn apply_recon_results_noop_and_bad_indices() {
        let mut grid = text_grid(vec![CellValue::string("x")]);
        let mut history = History::new();
        // No results: nothing recorded.
        assert_eq!(
            apply_recon_results(&mut grid, &mut history, 0, vec![]).unwrap(),
            0
        );
        assert!(!history.can_undo());
        // Out-of-bounds row and column are rejected before anything runs.
        let recon = Recon::new("svc");
        assert!(apply_recon_results(&mut grid, &mut history, 0, vec![(9, recon.clone())]).is_err());
        assert!(apply_recon_results(&mut grid, &mut history, 9, vec![(0, recon)]).is_err());
        assert!(!history.can_undo());
        // Re-applying the same state is a no-op (the constructor skips
        // rows whose recon already equals the new state).
        let recon = Recon::new("svc");
        apply_recon_results(&mut grid, &mut history, 0, vec![(0, recon.clone())]).unwrap();
        let len = history.len();
        assert_eq!(
            apply_recon_results(&mut grid, &mut history, 0, vec![(0, recon)]).unwrap(),
            0
        );
        assert_eq!(history.len(), len);
    }

    #[test]
    fn candidate_preview_text_shows_top_candidates() {
        let mut grid = text_grid(vec![CellValue::string("Douglas Adams")]);
        let candidates: Vec<ReconCandidate> = (1..=4)
            .map(|i| ReconCandidate {
                id: format!("Q{i}"),
                name: format!("Candidate {i}"),
                types: vec![],
                score: 100.0 - i as f64,
            })
            .collect();
        grid.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(Recon {
                judgment: ReconJudgment::None,
                matched: None,
                candidates,
                service: "svc".to_string(),
                error: None,
            }));
        assert_eq!(
            candidate_preview_text(&grid, 0, 0),
            "candidates: Candidate 1 (Q1, 99.0), Candidate 2 (Q2, 98.0), Candidate 3 (Q3, 97.0) … +1 more"
        );
        // No recon data / no such cell / empty candidate list.
        let grid = text_grid(vec![CellValue::string("x")]);
        assert_eq!(candidate_preview_text(&grid, 0, 0), "no recon data");
        assert_eq!(candidate_preview_text(&grid, 9, 0), "no such cell");
        let mut grid = text_grid(vec![CellValue::string("x")]);
        grid.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(Recon::new("svc")));
        assert_eq!(candidate_preview_text(&grid, 0, 0), "no candidates");
    }

    #[test]
    fn build_query_options_defaults_and_parsing() {
        // Empty inputs: no type restriction, the default limit.
        let opts = build_query_options("", "").unwrap();
        assert_eq!(opts.type_id, None);
        assert_eq!(opts.limit, Some(DEFAULT_RECON_LIMIT));
        assert_eq!(opts.type_strict, None);
        assert!(opts.properties.is_empty());

        // Whitespace is trimmed; explicit values are honored.
        let opts = build_query_options("  Q5  ", " 5 ").unwrap();
        assert_eq!(opts.type_id.as_deref(), Some("Q5"));
        assert_eq!(opts.limit, Some(5));

        // The cap boundary is inclusive.
        let opts = build_query_options("", &MAX_RECON_LIMIT.to_string()).unwrap();
        assert_eq!(opts.limit, Some(MAX_RECON_LIMIT));

        // Bad limits are rejected with a clear message.
        for bad in ["0", "abc", "-1", "1.5"] {
            assert!(
                build_query_options("Q5", bad).is_err(),
                "accepted limit {bad:?}"
            );
        }
        assert!(build_query_options("Q5", &(MAX_RECON_LIMIT + 1).to_string()).is_err());
        let err = build_query_options("Q5", "0").unwrap_err();
        assert!(err.contains("between 1 and"), "unexpected: {err}");
    }

    // ---- data extension ----

    /// A property input row for the validation tests.
    fn ext_input(id: &str, name: &str, target: &str) -> ExtPropertyInput {
        ExtPropertyInput {
            id: id.to_string(),
            name: name.to_string(),
            target_column_name: target.to_string(),
        }
    }

    #[test]
    fn validate_extend_properties_checks_inputs() {
        let grid = demo_grid();
        // Empty list.
        let err = validate_extend_properties(&grid, &[]).unwrap_err();
        assert!(err.contains("at least one"), "unexpected: {err}");
        // Blank fields (after trimming).
        for bad in [
            ext_input("", "n", "t"),
            ext_input("  ", "n", "t"),
            ext_input("P1", "", "t"),
            ext_input("P1", "n", " "),
        ] {
            assert!(
                validate_extend_properties(&grid, std::slice::from_ref(&bad)).is_err(),
                "accepted {bad:?}"
            );
        }
        // Target collides with an existing column.
        let err = validate_extend_properties(&grid, &[ext_input("P1", "n", "dept")]).unwrap_err();
        assert!(err.contains("already exists"), "unexpected: {err}");
        // Duplicate target names.
        let err = validate_extend_properties(
            &grid,
            &[ext_input("P1", "n", "x"), ext_input("P2", "m", " x ")],
        )
        .unwrap_err();
        assert!(err.contains("duplicate"), "unexpected: {err}");
        // Valid inputs are trimmed and returned in order.
        let props = validate_extend_properties(
            &grid,
            &[
                ext_input(" P569 ", " date of birth ", " dob "),
                ext_input("P19", "place of birth", "pob"),
            ],
        )
        .unwrap();
        assert_eq!(props.len(), 2);
        assert_eq!(props[0].id, "P569");
        assert_eq!(props[0].name, "date of birth");
        assert_eq!(props[0].target_column_name, "dob");
        assert_eq!(props[1].target_column_name, "pob");
    }

    #[test]
    fn build_data_extend_operation_constructs_applies_and_undoes() {
        let mut grid = demo_grid();
        let before = grid.clone();
        let properties =
            validate_extend_properties(&grid, &[ext_input("P569", "dob", "dob_col")]).unwrap();
        let fetched_rows: Vec<Vec<CellValue>> = (0..grid.len())
            .map(|r| vec![CellValue::string(format!("v{r}"))])
            .collect();
        let op = build_data_extend_operation(
            &grid,
            0,
            properties,
            fetched_rows,
            "https://recon.example/api",
        )
        .unwrap();

        let mut history = History::new();
        history.execute(op, &mut grid).unwrap();
        // One new column inserted right after column 0.
        assert_eq!(grid.column_model().len(), before.column_model().len() + 1);
        assert_eq!(grid.column_model().name(1).unwrap(), "dob_col");
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("v0")
        );
        // Undo reverts the whole extension in one step.
        assert!(history.undo(&mut grid));
        assert_eq!(grid, before);
        // Redo re-applies it.
        assert!(history.redo(&mut grid));
        assert_eq!(grid.column_model().name(1).unwrap(), "dob_col");
    }

    #[test]
    fn build_data_extend_operation_rejects_bad_shapes() {
        let grid = demo_grid();
        let properties =
            validate_extend_properties(&grid, &[ext_input("P569", "dob", "dob_col")]).unwrap();
        // No fetched rows.
        assert!(build_data_extend_operation(&grid, 0, properties.clone(), vec![], "s").is_err());
        // Wrong row width.
        let wrong_width: Vec<Vec<CellValue>> = (0..grid.len())
            .map(|_| vec![CellValue::Null, CellValue::Null])
            .collect();
        assert!(
            build_data_extend_operation(&grid, 0, properties.clone(), wrong_width, "s").is_err()
        );
        // Out-of-bounds column.
        let rows: Vec<Vec<CellValue>> = (0..grid.len()).map(|_| vec![CellValue::Null]).collect();
        assert!(
            build_data_extend_operation(&grid, 99, properties, rows, "s").is_err()
        );
    }

    #[test]
    fn count_matched_cells_counts_only_matched_judgments() {
        let mut grid = text_grid(vec![
            CellValue::string("Douglas Adams"),
            CellValue::string("plain"),
            CellValue::string("unjudged"),
        ]);
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Douglas Adams".to_string(),
            types: vec!["Q5".to_string()],
            score: 87.5,
        };
        // Row 0: matched with a candidate id — counted.
        let matched = Recon {
            judgment: ReconJudgment::Matched,
            matched: Some(candidate.clone()),
            candidates: vec![candidate.clone()],
            service: "svc".to_string(),
            error: None,
        };
        grid.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(matched));
        // Row 1: no recon data — not counted.
        // Row 2: unjudged recon (candidates but judgment None) — not counted.
        let unjudged = Recon {
            judgment: ReconJudgment::None,
            matched: None,
            candidates: vec![candidate],
            service: "svc".to_string(),
            error: None,
        };
        grid.row_mut(2)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(unjudged));

        assert_eq!(count_matched_cells(&grid, 0), 1);
        // Out-of-range column counts nothing (row.get returns None).
        assert_eq!(count_matched_cells(&grid, 5), 0);
        // A grid with no recon data at all.
        assert_eq!(count_matched_cells(&demo_grid(), 0), 0);
    }

    #[test]
    fn format_ext_data_formats_property_pairs() {
        // No extension data — empty string.
        let plain = Cell::new(CellValue::string("x"));
        assert_eq!(format_ext_data(&plain), "");

        // With extension data — `id=value` pairs in insertion order.
        let mut cell = Cell::new(CellValue::string("Douglas Adams"));
        let mut ext = refiners_core::CellExtData::new();
        ext.insert("P569", CellValue::string("1952-03-11"));
        ext.insert("P19", CellValue::string("Cambridge"));
        cell.set_ext_data(Some(ext));
        assert_eq!(
            format_ext_data(&cell),
            "P569=1952-03-11, P19=Cambridge"
        );

        // Empty ext data also formats as empty.
        let mut empty = Cell::new(CellValue::Null);
        empty.set_ext_data(Some(refiners_core::CellExtData::new()));
        assert_eq!(format_ext_data(&empty), "");
    }

    // ---- PWA / offline support ----

    #[test]
    fn manifest_file_validates_and_describes_the_app() {
        // Validates the real shipped manifest.json (embedded via
        // include_str), so the file cannot drift out of spec.
        let info = validate_manifest(MANIFEST_JSON).unwrap();
        assert!(info.name.contains("REFINErs"), "unexpected: {}", info.name);
        assert!(!info.short_name.is_empty());
        assert_eq!(info.display, "standalone");
        assert!(!info.start_url.is_empty());
        assert!(!info.theme_color.is_empty());
        assert!(info.icon_count >= 1);
    }

    #[test]
    fn validate_manifest_rejects_bad_documents() {
        assert!(validate_manifest("not json {").is_err());
        assert!(validate_manifest("[]").is_err());
        // Missing name.
        let err = validate_manifest(
            "{\"short_name\":\"R\",\"start_url\":\"./\",\"display\":\"standalone\",\"theme_color\":\"#fff\",\"icons\":[{\"src\":\"i.svg\"}]}",
        )
        .unwrap_err();
        assert!(err.contains("name"), "unexpected: {err}");
        // Bad display mode.
        let err = validate_manifest(
            "{\"name\":\"R\",\"short_name\":\"R\",\"start_url\":\"./\",\"display\":\"holographic\",\"theme_color\":\"#fff\",\"icons\":[{\"src\":\"i.svg\"}]}",
        )
        .unwrap_err();
        assert!(err.contains("display"), "unexpected: {err}");
        // No icons.
        let err = validate_manifest(
            "{\"name\":\"R\",\"short_name\":\"R\",\"start_url\":\"./\",\"display\":\"standalone\",\"theme_color\":\"#fff\",\"icons\":[]}",
        )
        .unwrap_err();
        assert!(err.contains("icons"), "unexpected: {err}");
        // Icon without src.
        let err = validate_manifest(
            "{\"name\":\"R\",\"short_name\":\"R\",\"start_url\":\"./\",\"display\":\"standalone\",\"theme_color\":\"#fff\",\"icons\":[{\"sizes\":\"any\"}]}",
        )
        .unwrap_err();
        assert!(err.contains("src"), "unexpected: {err}");
    }

    #[test]
    fn cache_policy_classification() {
        let origin = "http://127.0.0.1:8080";
        // Same-origin GETs are shell assets.
        assert_eq!(
            cache_policy_for("GET", "http://127.0.0.1:8080/pkg/app_bg.wasm", origin),
            CachePolicy::Shell
        );
        assert_eq!(
            cache_policy_for("get", "http://127.0.0.1:8080/index.html", origin),
            CachePolicy::Shell
        );
        // Non-GET is never cached (recon POSTs must not replay).
        assert_eq!(
            cache_policy_for("POST", "http://127.0.0.1:8080/api", origin),
            CachePolicy::NetworkOnly
        );
        // Cross-origin (recon services) is network-only.
        assert_eq!(
            cache_policy_for("GET", "https://wikidata.reconci.link/en/api", origin),
            CachePolicy::NetworkOnly
        );
        // Empty origin classifies everything as network-only.
        assert_eq!(
            cache_policy_for("GET", "http://127.0.0.1:8080/x.js", ""),
            CachePolicy::NetworkOnly
        );
        // API, MCP, and reconciliation paths are always network-only.
        for path in [
            "/api",
            "/api/projects",
            "/api/projects/demo?limit=1",
            "/mcp",
            "/mcp/messages",
            "/recon",
            "/recon/default",
        ] {
            assert_eq!(
                cache_policy_for("GET", &format!("{origin}{path}"), origin),
                CachePolicy::NetworkOnly,
                "expected network-only for {path}"
            );
        }
    }

    #[test]
    fn duckdb_persistent_open_modes_are_explicit() {
        let save = DUCKDB_GLUE_JS
            .split("export async function openPersistentDbForSave")
            .nth(1)
            .expect("save function")
            .split("export async function openPersistentDbForLoad")
            .next()
            .expect("save function body");
        assert_eq!(
            save.matches("accessMode: duckdb.DuckDBAccessMode.READ_WRITE")
                .count(),
            1,
            "save must open native OPFS read/write"
        );
        assert!(!save.contains("DuckDBAccessMode.READ_ONLY"));

        let load = DUCKDB_GLUE_JS
            .split("export async function openPersistentDbForLoad")
            .nth(1)
            .expect("load function")
            .split("// Runs one statement on the persistent connection")
            .next()
            .expect("load function body");
        assert_eq!(
            load.matches("accessMode: duckdb.DuckDBAccessMode.READ_ONLY")
                .count(),
            2,
            "native and VFS load paths must both open read-only"
        );
        assert!(!load.contains("DuckDBAccessMode.READ_WRITE"));
    }

    #[test]
    fn duckdb_persistent_save_checkpoints_native_opfs() {
        let save = DUCKDB_GLUE_JS
            .split("export async function openPersistentDbForSave")
            .nth(1)
            .expect("save function")
            .split("export async function openPersistentDbForLoad")
            .next()
            .expect("save function body");
        assert_eq!(save.matches("path: `opfs://${fileName}`").count(), 1);
        assert!(!save.contains("path: `/${fileName}`"));

        let close = DUCKDB_GLUE_JS
            .split("export async function closePersistentDb")
            .nth(1)
            .expect("close function");
        let save_ok = close
            .split("if (mode === 'save-ok')")
            .nth(1)
            .expect("save-ok branch")
            .split("} else if (mode === 'save-failed')")
            .next()
            .expect("save-ok branch body");
        let checkpoint = save_ok
            .find("await conn.query('CHECKPOINT');")
            .expect("save must checkpoint");
        let flush = save_ok
            .find("await db.flushFiles();")
            .expect("save must flush");
        assert!(checkpoint < flush, "checkpoint must precede flush");
        assert!(!save_ok.contains("copyFileToBuffer"));
    }

    #[test]
    fn duckdb_persistent_worker_pins_eh_without_changing_analytics() {
        let persistent = DUCKDB_GLUE_JS
            .split("async function createPersistentInstance")
            .nth(1)
            .expect("persistent instance factory")
            .split("function resetPersistentState")
            .next()
            .expect("persistent instance factory body");
        assert!(persistent.contains("const bundle = BUNDLES.eh;"));
        assert!(!persistent.contains("selectBundle"));
        assert_eq!(
            DUCKDB_GLUE_JS
                .matches("await duckdb.selectBundle(BUNDLES)")
                .count(),
            1,
            "analytics must retain dynamic bundle selection"
        );
    }

    #[test]
    fn cache_policy_classifies_vendor_files_for_swr() {
        let origin = "http://127.0.0.1:8080";
        // The vendored glue and everything under the vendor prefix are
        // stale-while-revalidate.
        assert_eq!(
            cache_policy_for("GET", "http://127.0.0.1:8080/duckdb-glue.js", origin),
            CachePolicy::Vendor
        );
        assert_eq!(
            cache_policy_for(
                "GET",
                "http://127.0.0.1:8080/vendor/duckdb/duckdb-eh.wasm",
                origin
            ),
            CachePolicy::Vendor
        );
        // Non-GET vendor requests are still never cached.
        assert_eq!(
            cache_policy_for(
                "POST",
                "http://127.0.0.1:8080/vendor/duckdb/duckdb-eh.wasm",
                origin
            ),
            CachePolicy::NetworkOnly
        );
        // Cross-origin vendor-looking URLs are network-only.
        assert_eq!(
            cache_policy_for(
                "GET",
                "https://cdn.example.com/vendor/duckdb/duckdb-eh.wasm",
                origin
            ),
            CachePolicy::NetworkOnly
        );
        // Ordinary hashed assets remain cache-first shell.
        assert_eq!(
            cache_policy_for("GET", "http://127.0.0.1:8080/pkg/app_bg.wasm", origin),
            CachePolicy::Shell
        );
    }

    #[test]
    fn sw_js_stays_in_sync_with_the_mirrors() {
        // The worker's version constant matches the Rust source of
        // truth, and the cache name derives from it the same way.
        assert!(SW_JS.contains(&format!("const CACHE_VERSION = '{CACHE_VERSION}';")));
        assert_eq!(
            cache_name(CACHE_VERSION).unwrap(),
            format!("refiners-shell-{CACHE_VERSION}")
        );
        assert!(SW_JS.contains("refiners-shell-${CACHE_VERSION}"));
        // The vendor classification exists in both languages.
        assert!(SW_JS.contains(VENDOR_GLUE_PATH));
        assert!(SW_JS.contains(VENDOR_PREFIX));
        // All three lifecycle listeners are registered.
        assert!(SW_JS.contains("addEventListener('install'"));
        assert!(SW_JS.contains("addEventListener('activate'"));
        assert!(SW_JS.contains("addEventListener('fetch'"));
        // Dynamic/authenticated endpoints and non-cacheable responses are excluded.
        assert!(SW_JS.contains("isUncacheablePath(url)"));
        assert!(SW_JS.contains("request.headers.has('authorization')"));
        assert!(SW_JS.contains("if (isCacheableResponse(response))"));
        assert!(SW_JS.contains("'no-store'"));
        assert!(SW_JS.contains("'private'"));
        assert!(!SW_JS.contains("cache.add("));
    }

    #[test]
    fn cache_name_validation() {
        assert_eq!(cache_name("v1").unwrap(), "refiners-shell-v1");
        assert_eq!(cache_name(" 1.2.3 ").unwrap(), "refiners-shell-1.2.3");
        assert!(cache_name("").is_err());
        assert!(cache_name("   ").is_err());
        assert!(cache_name("v 1").is_err());
        assert!(cache_name("v/1").is_err());
    }

    // ---- export panel improvements ----

    #[test]
    fn exporter_descriptions_cover_all_kinds() {
        for kind in ExporterKind::ALL {
            assert!(
                !kind.description().is_empty(),
                "missing description for {kind:?}"
            );
        }
        // Descriptions are distinct per format (no copy-paste drift).
        let mut seen = std::collections::HashSet::new();
        for kind in ExporterKind::ALL {
            assert!(seen.insert(kind.description()), "duplicate description for {kind:?}");
        }
    }

    #[test]
    fn estimate_export_size_heuristics() {
        let grid = demo_grid();
        // A small grid estimates small for every format.
        for kind in ExporterKind::ALL {
            let estimate = estimate_export_size(&grid, kind);
            assert!(estimate > 0, "zero estimate for {kind:?}");
            assert!(
                estimate < EXPORT_SIZE_WARN_BYTES,
                "demo grid over the warn threshold for {kind:?}: {estimate}"
            );
        }
        // Binary formats estimate smaller than text formats once content
        // dominates the fixed container overhead (compression factor).
        let columns = ColumnModel::new(vec![
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
        ])
        .unwrap();
        let rows: Vec<Row> = (0..200)
            .map(|r| {
                Row::from_values(vec![
                    CellValue::string(format!("value-{r}-abcdefghij")),
                    CellValue::string(format!("other-{r}-klmnopqrst")),
                    CellValue::number(r as f64),
                ])
            })
            .collect();
        let medium = Grid::with_rows(columns, rows).unwrap();
        assert!(
            estimate_export_size(&medium, ExporterKind::Xlsx)
                < estimate_export_size(&medium, ExporterKind::Csv),
            "binary estimate should benefit from compression on content-heavy grids"
        );
        // A grid with one huge cell crosses the warn threshold for text
        // formats.
        let big = "x".repeat(EXPORT_SIZE_WARN_BYTES + 1);
        let columns = ColumnModel::new(vec!["a".to_string()]).unwrap();
        let rows = vec![Row::from_values(vec![CellValue::string(big)])];
        let huge = Grid::with_rows(columns, rows).unwrap();
        assert!(estimate_export_size(&huge, ExporterKind::Csv) > EXPORT_SIZE_WARN_BYTES);
        // More content estimates larger (monotonic in text bytes).
        let small_text = Grid::with_rows(
            ColumnModel::new(vec!["a".to_string()]).unwrap(),
            vec![Row::from_values(vec![CellValue::string("x")])],
        )
        .unwrap();
        assert!(
            estimate_export_size(&huge, ExporterKind::Csv)
                > estimate_export_size(&small_text, ExporterKind::Csv)
        );
    }

    // ---- keyboard shortcuts ----

    #[test]
    fn match_shortcut_matching() {
        use Shortcut::*;
        assert_eq!(match_shortcut(true, false, false, "z"), Some(Undo));
        assert_eq!(match_shortcut(true, false, false, "Z"), Some(Undo));
        assert_eq!(match_shortcut(true, true, false, "z"), Some(Redo));
        assert_eq!(match_shortcut(true, false, false, "y"), Some(Redo));
        assert_eq!(match_shortcut(true, false, false, "s"), Some(Save));
        assert_eq!(match_shortcut(true, true, false, "s"), Some(Save));
        assert_eq!(match_shortcut(false, false, false, "Escape"), Some(Cancel));
        // Non-shortcuts.
        assert_eq!(match_shortcut(false, false, false, "z"), None);
        assert_eq!(match_shortcut(true, false, false, "x"), None);
        assert_eq!(match_shortcut(false, true, false, "Escape"), None);
        assert_eq!(match_shortcut(false, false, false, "Enter"), None);
        // Alt-modified combinations are left to the browser/OS.
        assert_eq!(match_shortcut(true, false, true, "z"), None);
        assert_eq!(match_shortcut(true, false, true, "s"), None);
        assert_eq!(match_shortcut(false, false, true, "Escape"), None);
    }

    #[test]
    fn editable_targets_keep_native_ctrl_shortcuts() {
        use Shortcut::*;
        assert_eq!(
            match_shortcut_for_target(true, false, false, "z", true),
            None
        );
        assert_eq!(
            match_shortcut_for_target(true, true, false, "z", true),
            None
        );
        assert_eq!(
            match_shortcut_for_target(true, false, false, "y", true),
            None
        );
        assert_eq!(
            match_shortcut_for_target(true, false, false, "s", true),
            None
        );
        assert_eq!(
            match_shortcut_for_target(false, false, false, "Escape", true),
            Some(Cancel)
        );
        assert_eq!(
            match_shortcut_for_target(true, false, false, "z", false),
            Some(Undo)
        );
        assert_eq!(
            match_shortcut_for_target(true, false, false, "s", false),
            Some(Save)
        );
    }

    // ---- DuckDB proof panel display logic ----

    /// A report with every flag set and no errors.
    fn all_ok_report() -> ProofReport {
        ProofReport {
            grid_rows: 5,
            grid_cols: 3,
            load_ok: true,
            text_facet_ok: true,
            numeric_facet_ok: true,
            column_agg_ok: true,
            distinct_counts_ok: true,
            scatter_ok: true,
            log_buckets_ok: true,
            inverted_facet_ok: true,
            by_name_facet_ok: true,
            correlation_ok: true,
            percentiles_ok: true,
            text_length_stats_ok: true,
            null_counts_ok: true,
            writeback_mass_edit_ok: true,
            writeback_add_column_ok: true,
            errors: Vec::new(),
        }
    }

    #[test]
    fn proof_steps_cover_all_report_flags() {
        assert_eq!(PROOF_STEPS.len(), 15);
        let names: Vec<String> = PROOF_STEPS.iter().map(|s| s.to_string()).collect();
        let mut dedup = names.clone();
        dedup.sort();
        dedup.dedup();
        assert_eq!(names.len(), dedup.len(), "duplicate step names");

        let mut report = all_ok_report();
        assert!(report.all_ok());
        for step in PROOF_STEPS {
            assert!(proof_step_ok(&report, step), "step {step} should pass");
            assert_eq!(proof_step_label(&report, step), format!("✓ {step}"));
        }
        assert!(proof_summary(&report).contains("all 15 proofs passed"));
        assert!(proof_summary(&report).contains("5 rows × 3 cols"));

        // Flipping one flag fails exactly that step and the summary.
        report.numeric_facet_ok = false;
        assert!(!proof_step_ok(&report, ProofStep::NumericFacet));
        assert!(proof_step_ok(&report, ProofStep::Load));
        assert!(!report.all_ok());
        assert_eq!(
            proof_step_label(&report, ProofStep::NumericFacet),
            "✗ numeric_facet"
        );
        assert!(proof_summary(&report).contains("14/15 proofs passed"));

        // Recorded errors break all_ok even when every flag is set,
        // and the summary surfaces the error count.
        report.numeric_facet_ok = true;
        report.errors.push("scatter: boom".to_string());
        assert!(!report.all_ok());
        let summary = proof_summary(&report);
        assert!(summary.contains("15/15 proofs passed"), "unexpected: {summary}");
        assert!(summary.contains("1 error(s) recorded"), "unexpected: {summary}");
    }

    // ---- history persistence ----

    #[test]
    fn history_json_round_trips_through_refiners_web() {
        let mut grid = demo_grid();
        let mut history = History::new();
        // A column add (AddColumn) on the string column, a judgment
        // (SetRecon) on the new column, and a transform (MassEdit)
        // whose value edit clears that judgment — exercising the
        // old_recon capture in the round-trip.
        add_column_based_on(
            &mut grid,
            &mut history,
            0,
            "upper",
            "value.toUppercase()",
            OnError::FailFast,
        )
        .unwrap();
        apply_judgment(&mut grid, &mut history, 0, 1, JudgmentAction::New).unwrap();
        apply_transform(&mut grid, &mut history, 1, "rowIndex", OnError::FailFast).unwrap();
        // Undo the transform so the redo branch is non-empty too.
        assert!(history.undo(&mut grid));

        let json = history_json(&history);
        let restored = refiners_web::history_json::load_history(&json, &grid).unwrap();
        assert_eq!(restored.past(), history.past());
        assert_eq!(restored.future(), history.future());

        // The restored history behaves identically on the real grid:
        // redo re-applies the undone transform (a value edit, so the
        // judgment recon data stays cleared).
        let mut g2 = grid.clone();
        let mut h2 = restored;
        assert!(h2.redo(&mut g2));
        assert_eq!(
            g2.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(0.0)
        );
        assert!(g2.row(0).unwrap().get(1).unwrap().recon().is_none());
    }

    #[test]
    fn extract_and_apply_history_reuse_archive_format_and_ignore_future() {
        let mut source = demo_grid();
        let mut source_history = History::new();
        apply_transform(
            &mut source,
            &mut source_history,
            0,
            "value.toUppercase()",
            OnError::FailFast,
        )
        .unwrap();
        apply_transform(
            &mut source,
            &mut source_history,
            1,
            "value.toUppercase()",
            OnError::FailFast,
        )
        .unwrap();
        assert!(source_history.undo(&mut source));
        let json = extract_history_json(&source_history);
        assert!(!json.contains("\n  \"past\""), "extract should emit compact JSON");
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["past"].as_array().unwrap().len(), 1);
        assert_eq!(value["future"].as_array().unwrap().len(), 1);
        assert_eq!(value["past"][0]["op"], "text_transform");
        assert_eq!(value["future"][0]["op"], "text_transform");
        assert!(
            !json.contains("\"changes\""),
            "recipe extract must not serialize per-row CellChange arrays"
        );
        // Full archive/OPFS persistence format remains untouched.
        let archive_json = history_json(&source_history);
        let archive_val: serde_json::Value = serde_json::from_str(&archive_json).unwrap();
        assert_eq!(archive_val["past"][0]["op"], "mass_edit");

        let mut target = demo_grid();
        let mut target_history = History::new();
        apply_transform(
            &mut target,
            &mut target_history,
            2,
            "rowIndex",
            OnError::FailFast,
        )
        .unwrap();
        assert!(target_history.undo(&mut target));
        assert!(target_history.can_redo());
        let before_apply = target.clone();

        assert_eq!(
            apply_history_operations(&json, &mut target, &mut target_history).unwrap(),
            1
        );
        assert_eq!(
            target.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("ALICE")
        );
        assert_eq!(
            target.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("Engineering"),
            "the extracted future branch must not be applied"
        );
        assert_eq!(
            target.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::number(95000.0),
            "the target's previous future branch is cleared, not redone"
        );
        assert_eq!(target_history.len(), 1);
        assert!(!target_history.can_redo());
        assert!(target_history.undo(&mut target));
        assert_eq!(target, before_apply, "undo must restore the target's prior grid");
    }

    #[test]
    fn apply_history_operations_rejects_source_captured_prior_state() {
        let mut source = demo_grid();
        let mut source_history = History::new();
        let operation = Operation::set_cell(
            &source,
            0,
            0,
            CellValue::string("ALICE"),
        )
        .unwrap();
        source_history.execute(operation, &mut source).unwrap();
        let json = extract_history_json(&source_history);

        let mut target = demo_grid();
        target
            .row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_value(CellValue::string("Alicia"));
        let mut target_history = History::new();
        let before_grid = target.clone();
        let error = apply_history_operations(&json, &mut target, &mut target_history)
            .unwrap_err();
        assert!(error.contains("prior state"), "unexpected: {error}");
        assert!(error.contains("no changes kept"), "unexpected: {error}");
        assert_eq!(target, before_grid);
        assert!(!target_history.can_undo() && !target_history.can_redo());
    }

    #[test]
    fn apply_history_operations_rolls_back_grid_and_both_history_branches() {
        let original = demo_grid();
        let options = TransformOptions {
            on_error: OnError::FailFast,
        };
        // Both operations are valid against the original grid. The second
        // fails only after the first adds the same column name.
        let first = Operation::add_column(&original, 0, "upper", "value", &options).unwrap();
        let second = Operation::add_column(&original, 0, "upper", "value", &options).unwrap();
        let json = serde_json::json!({
            "past": [operation_to_json(&first), operation_to_json(&second)],
            "future": [],
        })
        .to_string();

        let mut target = demo_grid();
        let mut target_history = History::new();
        apply_transform(&mut target, &mut target_history, 0, "rowIndex", OnError::FailFast)
            .unwrap();
        apply_transform(&mut target, &mut target_history, 1, "rowIndex", OnError::FailFast)
            .unwrap();
        assert!(target_history.undo(&mut target));
        let before_grid = target.clone();
        let before_history = target_history.clone();
        assert!(before_history.can_undo() && before_history.can_redo());

        let error = apply_history_operations(&json, &mut target, &mut target_history)
            .unwrap_err();
        assert!(error.contains("no changes kept"), "unexpected: {error}");
        assert_eq!(target, before_grid);
        assert_eq!(target_history.past(), before_history.past());
        assert_eq!(target_history.future(), before_history.future());

        assert!(apply_history_operations("not json", &mut target, &mut target_history).is_err());
        assert_eq!(target, before_grid);
        assert_eq!(target_history.past(), before_history.past());
        assert_eq!(target_history.future(), before_history.future());
    }

    #[test]
    fn apply_history_operations_keeps_full_archive_json_backwards_compatible() {
        let mut source = demo_grid();
        let mut source_history = History::new();
        apply_transform(
            &mut source,
            &mut source_history,
            0,
            "value.toUppercase()",
            OnError::FailFast,
        )
        .unwrap();
        let archive_json = history_json(&source_history);
        assert!(archive_json.contains("\"mass_edit\""));

        let mut target = demo_grid();
        let mut target_history = History::new();
        assert_eq!(
            apply_history_operations(&archive_json, &mut target, &mut target_history).unwrap(),
            1
        );
        assert_eq!(target, source);
        assert!(target_history.undo(&mut target));
        assert_eq!(target, demo_grid());
    }

    #[test]
    fn apply_history_operations_replays_add_column_recipe_and_mixed_archive_ops() {
        let mut source = demo_grid();
        let mut source_history = History::new();
        add_column_based_on(
            &mut source,
            &mut source_history,
            0,
            "name_upper",
            "value.toUppercase()",
            OnError::FailFast,
        )
        .unwrap();
        source_history
            .execute(
                Operation::RenameColumn {
                    index: 0,
                    old: "name".to_string(),
                    new: "full_name".to_string(),
                },
                &mut source,
            )
            .unwrap();
        apply_transform(
            &mut source,
            &mut source_history,
            0,
            "value.toLowercase()",
            OnError::FailFast,
        )
        .unwrap();

        let extracted = extract_history_json(&source_history);
        let parsed: serde_json::Value = serde_json::from_str(&extracted).unwrap();
        assert_eq!(parsed["past"][0]["op"], "add_column_transform");
        assert_eq!(parsed["past"][1]["op"], "rename_column");
        assert_eq!(parsed["past"][2]["op"], "text_transform");

        let mut target = demo_grid();
        let mut target_history = History::new();
        assert_eq!(
            apply_history_operations(&extracted, &mut target, &mut target_history).unwrap(),
            3
        );
        assert_eq!(target, source);
        assert_eq!(target_history.len(), 3);
        // Undo all 3 back to demo_grid.
        assert!(target_history.undo(&mut target));
        assert!(target_history.undo(&mut target));
        assert!(target_history.undo(&mut target));
        assert_eq!(target, demo_grid());
    }

    #[test]
    fn apply_history_operations_rolls_back_recipe_batch_and_preserves_future() {
        let mut target = demo_grid();
        let mut target_history = History::new();
        apply_transform(
            &mut target,
            &mut target_history,
            0,
            "value.toUppercase()",
            OnError::FailFast,
        )
        .unwrap();
        assert!(target_history.undo(&mut target));
        let before_grid = target.clone();
        let before_history = target_history.clone();
        assert!(before_history.can_redo());

        let bad_recipe = serde_json::json!({
            "past": [
                {"op": "text_transform", "col_name": "name", "expr": "value.toLowercase()", "on_error": "fail_fast"},
                {"op": "text_transform", "col_name": "no_such_col", "expr": "value", "on_error": "fail_fast"}
            ],
            "future": []
        })
        .to_string();

        let err = apply_history_operations(&bad_recipe, &mut target, &mut target_history)
            .unwrap_err();
        assert!(err.contains("no changes kept"), "unexpected: {err}");
        assert_eq!(target, before_grid);
        assert_eq!(target_history.past(), before_history.past());
        assert_eq!(target_history.future(), before_history.future());
        // Redo recipe must also remain intact.
        assert!(target_history.future_recipe(0).is_some());
    }

    #[test]
    fn extract_history_json_is_tiny_and_round_trips_100k_rows() {
        let cm = ColumnModel::new(vec!["name".to_string()]).unwrap();
        let rows: Vec<Row> = (0..100_000)
            .map(|i| {
                let s = if i % 10 == 0 {
                    String::new()
                } else {
                    format!("  Alice {i} ")
                };
                Row::from_values(vec![CellValue::string(s)])
            })
            .collect();
        let mut grid = Grid::with_rows(cm, rows).unwrap();
        let baseline = grid.clone();
        let mut history = History::new();

        apply_transform(
            &mut grid,
            &mut history,
            0,
            "value.trim().toLowercase()",
            OnError::FailFast,
        )
        .unwrap();
        apply_transform(
            &mut grid,
            &mut history,
            0,
            "if(isBlank(value), \"x\", value)",
            OnError::FailFast,
        )
        .unwrap();
        let expected = grid.clone();

        let extracted = extract_history_json(&history);
        assert!(
            extracted.len() < 512,
            "expected lightweight recipe JSON, got {} bytes",
            extracted.len()
        );

        assert!(history.undo(&mut grid));
        assert!(history.undo(&mut grid));
        assert_eq!(grid, baseline);

        assert_eq!(
            apply_history_operations(&extracted, &mut grid, &mut history).unwrap(),
            2
        );
        assert_eq!(grid, expected);
    }

    // ---- export format help texts ----

    #[test]
    fn export_help_texts_are_present_and_distinct() {
        let mut seen = std::collections::HashSet::new();
        for kind in ExporterKind::ALL {
            let help = kind.help_text();
            assert!(
                !help.trim().is_empty(),
                "{} has no help text",
                kind.label()
            );
            assert!(
                help.len() > kind.description().len(),
                "{} help text should be more detailed than the one-line description",
                kind.label()
            );
            assert!(
                seen.insert(help),
                "duplicate help text for {}",
                kind.label()
            );
        }
    }

    // ---- accessibility: WCAG contrast ----

    #[test]
    fn contrast_ratio_extremes_and_symmetry() {
        let black = (0, 0, 0);
        let white = (255, 255, 255);
        assert!((contrast_ratio(black, white) - 21.0).abs() < 0.1);
        assert!((contrast_ratio(white, white) - 1.0).abs() < 1e-9);
        assert!((contrast_ratio(black, white) - contrast_ratio(white, black)).abs() < 1e-9);
    }

    #[test]
    fn relative_luminance_known_values() {
        assert!((relative_luminance((255, 255, 255)) - 1.0).abs() < 1e-9);
        assert!(relative_luminance((0, 0, 0)).abs() < 1e-9);
    }

    #[test]
    fn app_text_colors_meet_wcag_aa() {
        // Guards the CSS style constants in app.rs / views.rs (mirrored
        // in TEXT_COLOR_PAIRS): every text color pair must clear the
        // WCAG AA 4.5:1 bar.
        for (name, fg, bg) in TEXT_COLOR_PAIRS {
            let ratio = contrast_ratio(*fg, *bg);
            assert!(
                ratio >= WCAG_AA_TEXT_CONTRAST,
                "{name} contrast {ratio:.2} is below WCAG AA {WCAG_AA_TEXT_CONTRAST}"
            );
        }
    }

    #[test]
    fn focus_indicator_color_meets_non_text_contrast() {
        // Mirrors FOCUS_STYLE in app.rs (#1a5fb4 outline on the white
        // page background); UI components need 3:1, not 4.5:1.
        let ratio = contrast_ratio((0x1a, 0x5f, 0xb4), (0xff, 0xff, 0xff));
        assert!(
            ratio >= WCAG_AA_NON_TEXT_CONTRAST,
            "focus outline contrast {ratio:.2} is below WCAG AA non-text {WCAG_AA_NON_TEXT_CONTRAST}"
        );
    }

    #[test]
    fn responsive_style_stacks_columns_and_contains_controls() {
        for required in [
            ".refiners-main select",
            ".refiners-sidebar > div",
            ".refiners-content > div",
            "box-sizing: border-box",
            "max-width: 100%",
            "@media (max-width: 900px)",
            "flex-wrap: wrap !important",
            "flex: 1 1 100% !important",
            "width: 100% !important",
            "details[open] > div[style*=\"position: absolute\"]",
            "position: fixed !important",
            "max-height: calc(100vh - 96px)",
            ".refiners-modules[open]",
            "position: static !important",
            "@media (max-width: 480px)",
        ] {
            assert!(
                RESPONSIVE_STYLE.contains(required),
                "responsive CSS is missing {required:?}"
            );
        }
    }

    #[test]
    fn quota_warning_threshold_boundaries() {
        assert!(!quota_warning(0.0), "unknown quota stays normal");
        assert!(!quota_warning(79.9));
        assert!(
            !quota_warning(QUOTA_WARN_PERCENT),
            "exactly at the threshold is still normal"
        );
        assert!(quota_warning(80.1));
        assert!(quota_warning(100.0));
        assert_eq!(quota_bar_color(50.0), QUOTA_BAR_NORMAL);
        assert_eq!(quota_bar_color(QUOTA_WARN_PERCENT), QUOTA_BAR_NORMAL);
        assert_eq!(quota_bar_color(95.0), QUOTA_BAR_WARNING);
    }

    #[test]
    fn quota_bar_colors_meet_non_text_contrast() {
        // Both bar colors must clear the WCAG AA 3:1 non-text bar
        // against the white page and the #eee bar track. The match
        // catches palette drift: add new colors here when changing them.
        for (color, rgb) in [
            (QUOTA_BAR_NORMAL, (0x4a, 0x7e, 0xbb)),
            (QUOTA_BAR_WARNING, (0xb4, 0x53, 0x09)),
        ] {
            for bg in [(0xff, 0xff, 0xff), (0xee, 0xee, 0xee)] {
                let ratio = contrast_ratio(rgb, bg);
                assert!(
                    ratio >= WCAG_AA_NON_TEXT_CONTRAST,
                    "{color} on {bg:?} contrast {ratio:.2} is below WCAG AA non-text {WCAG_AA_NON_TEXT_CONTRAST}"
                );
            }
        }
    }

    // ---- #4236/#7318 progress state ----

    #[test]
    fn progress_percent_and_display_text() {
        let p = ProgressState {
            done: 3,
            total: 10,
            label: "importing".to_string(),
            elapsed_ms: 0.0,
        };
        assert_eq!(p.percent(), 30.0);
        assert_eq!(p.display_text(), "importing: 3/10 (30%)");

        // done is clamped to total.
        let over = ProgressState {
            done: 15,
            total: 10,
            label: "exporting".to_string(),
            elapsed_ms: 0.0,
        };
        assert_eq!(over.percent(), 100.0);

        // Unknown total: indeterminate, no percentage.
        let unknown = ProgressState {
            done: 7,
            total: 0,
            label: "reconciling".to_string(),
            elapsed_ms: 0.0,
        };
        assert_eq!(unknown.percent(), 0.0);
        assert_eq!(unknown.display_text(), "reconciling: 7 done");

        let empty = ProgressState {
            done: 0,
            total: 0,
            label: "working".to_string(),
            elapsed_ms: 0.0,
        };
        assert_eq!(empty.percent(), 0.0);
        assert_eq!(empty.display_text(), "working: 0 done");
    }

    #[test]
    fn format_duration_covers_all_ranges() {
        // #7318: pure formatting helper.
        assert_eq!(format_duration(0.0), "0ms");
        assert_eq!(format_duration(-5.0), "0ms");
        assert_eq!(format_duration(f64::NAN), "0ms");
        assert_eq!(format_duration(450.0), "450ms");
        assert_eq!(format_duration(999.0), "999ms");
        assert_eq!(format_duration(1200.0), "1.2s");
        assert_eq!(format_duration(59_000.0), "59.0s");
        assert_eq!(format_duration(184_000.0), "3m04s");
        assert_eq!(format_duration(3_725_000.0), "1h02m");
    }

    #[test]
    fn estimate_remaining_ms_requires_a_rate_and_a_total() {
        // #7318: no estimate without a known total, completed work or
        // positive elapsed time.
        assert_eq!(estimate_remaining_ms(3, 0, 1000.0), None); // unknown total
        assert_eq!(estimate_remaining_ms(0, 10, 1000.0), None); // no rate yet
        assert_eq!(estimate_remaining_ms(3, 10, 0.0), None); // no elapsed
        assert_eq!(estimate_remaining_ms(3, 10, -1.0), None);
        assert_eq!(estimate_remaining_ms(3, 10, f64::NAN), None);
        // Constant rate: 3/10 done in 1500ms → 7 left at 500ms/unit.
        assert_eq!(estimate_remaining_ms(3, 10, 1500.0), Some(3500.0));
        // Completed: nothing left.
        assert_eq!(estimate_remaining_ms(10, 10, 1500.0), Some(0.0));
        // done is clamped to total.
        assert_eq!(estimate_remaining_ms(15, 10, 1500.0), Some(0.0));
    }

    #[test]
    fn display_text_appends_elapsed_and_eta_when_timed() {
        // #7318: the status-line text gains a duration suffix only
        // when timing information is present.
        let timed = ProgressState {
            done: 3,
            total: 10,
            label: "importing".to_string(),
            elapsed_ms: 1500.0,
        };
        // 3/10 in 1.5s → 7 remaining at 0.5s/unit = 3.5s.
        assert_eq!(
            timed.display_text(),
            "importing: 3/10 (30%) — elapsed 1.5s, ~3.5s left"
        );
        assert_eq!(timed.eta_ms(), Some(3500.0));

        // Unknown total: elapsed shows, no ETA.
        let indeterminate = ProgressState {
            done: 7,
            total: 0,
            label: "reconciling".to_string(),
            elapsed_ms: 2000.0,
        };
        assert_eq!(
            indeterminate.display_text(),
            "reconciling: 7 done — elapsed 2.0s"
        );
        assert_eq!(indeterminate.eta_ms(), None);

        // No timing info: plain status text.
        let untimed = ProgressState {
            done: 3,
            total: 10,
            label: "importing".to_string(),
            elapsed_ms: 0.0,
        };
        assert_eq!(untimed.display_text(), "importing: 3/10 (30%)");
    }

    // ---- DuckDB persistence panel helpers ----

    #[test]
    fn storage_format_settings_round_trip_and_fallback() {
        // Every format round-trips through its settings representation.
        for format in [StorageFormat::Json, StorageFormat::DuckDb] {
            assert_eq!(
                storage_format_from_settings(Some(format.as_str())),
                format,
                "round-trip failed for {format:?}"
            );
        }
        // Missing or unknown values fall back to the canonical default.
        assert_eq!(storage_format_from_settings(None), StorageFormat::Json);
        assert_eq!(
            storage_format_from_settings(Some("parquet")),
            StorageFormat::Json
        );
        assert_eq!(storage_format_from_settings(Some("")), StorageFormat::Json);
    }

    #[test]
    fn listing_entry_display_covers_both_formats() {
        let json_entry = ProjectListingEntry {
            name: "foo".to_string(),
            size_bytes: 2048,
            saved_at_ms: 1_700_000_000_000.0,
            format: StorageFormat::Json,
        };
        let line = format_listing_entry(&json_entry);
        assert!(line.contains("foo"), "unexpected: {line}");
        assert!(line.contains("2.0 KiB"), "unexpected: {line}");
        assert!(line.contains("2023-11-14 22:13:20 UTC"), "unexpected: {line}");
        assert!(line.contains("[json]"), "unexpected: {line}");

        let duckdb_entry = ProjectListingEntry {
            format: StorageFormat::DuckDb,
            ..json_entry.clone()
        };
        let line = format_listing_entry(&duckdb_entry);
        assert!(line.contains("[duckdb]"), "unexpected: {line}");
        // Unknown mtime renders as "unknown" (delegated formatting).
        let no_mtime = ProjectListingEntry {
            saved_at_ms: f64::NAN,
            ..json_entry.clone()
        };
        assert!(format_listing_entry(&no_mtime).contains("unknown"));
    }

    #[test]
    fn duckdb_csv_file_name_combines_extension_and_compression() {
        // #985: base + format extension + compression suffix.
        use crate::duckdb::{CsvCompression, CsvDelimiter};
        assert_eq!(
            duckdb_csv_file_name("export", CsvDelimiter::Comma, CsvCompression::None).unwrap(),
            "export.csv"
        );
        assert_eq!(
            duckdb_csv_file_name("export", CsvDelimiter::Tab, CsvCompression::Gzip).unwrap(),
            "export.tsv.gz"
        );
        assert_eq!(
            duckdb_csv_file_name("export", CsvDelimiter::Comma, CsvCompression::Zstd).unwrap(),
            "export.csv.zst"
        );
        // Invalid base names surface the executor's validation error.
        assert!(duckdb_csv_file_name("", CsvDelimiter::Comma, CsvCompression::None).is_err());
        assert!(duckdb_csv_file_name("a/b", CsvDelimiter::Comma, CsvCompression::None).is_err());

        // JSON layouts: .ndjson / .json plus the compression suffix.
        use crate::duckdb::JsonLayout;
        assert_eq!(
            duckdb_json_file_name("export", JsonLayout::Ndjson, CsvCompression::None).unwrap(),
            "export.ndjson"
        );
        assert_eq!(
            duckdb_json_file_name("export", JsonLayout::Array, CsvCompression::Gzip).unwrap(),
            "export.json.gz"
        );
        assert_eq!(
            duckdb_json_file_name("export", JsonLayout::Ndjson, CsvCompression::Zstd).unwrap(),
            "export.ndjson.zst"
        );
        assert!(duckdb_json_file_name("", JsonLayout::Array, CsvCompression::None).is_err());
    }

    #[test]
    fn view_settings_round_trip_and_fallbacks() {
        // #292: mode and facet column persist through their settings
        // representations; missing or invalid values fall back safely.
        assert_eq!(mode_settings_value(GridMode::Rows), "rows");
        assert_eq!(mode_settings_value(GridMode::Records), "records");
        assert_eq!(mode_from_settings(Some("rows")), GridMode::Rows);
        assert_eq!(mode_from_settings(Some("records")), GridMode::Records);
        assert_eq!(mode_from_settings(None), GridMode::Rows);
        assert_eq!(mode_from_settings(Some("bogus")), GridMode::Rows);

        assert_eq!(facet_column_from_settings(Some("2")), 2);
        assert_eq!(facet_column_from_settings(Some(" 3 ")), 3);
        assert_eq!(facet_column_from_settings(None), 0);
        assert_eq!(facet_column_from_settings(Some("abc")), 0);
        assert_eq!(facet_column_from_settings(Some("-1")), 0);
    }

    #[test]
    fn presentation_mode_settings_distinguish_new_and_existing_sessions() {
        let empty = BTreeMap::new();
        assert_eq!(
            presentation_mode_from_settings(&empty),
            PresentationMode::OpenRefine
        );
        let mut existing = BTreeMap::new();
        existing.insert(VIEW_MODE_KEY.to_string(), "records".to_string());
        assert_eq!(
            presentation_mode_from_settings(&existing),
            PresentationMode::Modular
        );
        existing.insert(PRESENTATION_MODE_KEY.to_string(), "openrefine".to_string());
        assert_eq!(
            presentation_mode_from_settings(&existing),
            PresentationMode::OpenRefine
        );
        existing.insert(PRESENTATION_MODE_KEY.to_string(), "modular".to_string());
        assert_eq!(
            presentation_mode_from_settings(&existing),
            PresentationMode::Modular
        );
        existing.insert(PRESENTATION_MODE_KEY.to_string(), "invalid".to_string());
        assert_eq!(
            presentation_mode_from_settings(&existing),
            PresentationMode::Modular
        );
        for mode in PresentationMode::ALL {
            assert!(!mode.as_str().is_empty());
            assert!(!mode.label().is_empty());
        }
    }

    #[test]
    fn settings_updates_merge_in_fifo_order() {
        use futures::StreamExt;

        let (sender, receiver) =
            futures::channel::mpsc::unbounded::<BTreeMap<String, String>>();
        let mut first = BTreeMap::new();
        first.insert(PRESENTATION_MODE_KEY.to_string(), "openrefine".to_string());
        first.insert(VIEW_MODE_KEY.to_string(), "records".to_string());
        let mut second = BTreeMap::new();
        second.insert(PRESENTATION_MODE_KEY.to_string(), "modular".to_string());
        second.insert(PERSONA_SETTING_KEY.to_string(), "Researcher".to_string());
        sender.unbounded_send(first).unwrap();
        sender.unbounded_send(second).unwrap();
        drop(sender);

        let updates = futures::executor::block_on(receiver.collect::<Vec<_>>());
        let mut settings = BTreeMap::from([(
            "unrelated".to_string(),
            "preserved".to_string(),
        )]);
        for entries in updates {
            merge_settings_entries(&mut settings, entries);
        }
        assert_eq!(
            settings.get(PRESENTATION_MODE_KEY).map(String::as_str),
            Some("modular")
        );
        assert_eq!(
            settings.get(VIEW_MODE_KEY).map(String::as_str),
            Some("records")
        );
        assert_eq!(
            settings.get(PERSONA_SETTING_KEY).map(String::as_str),
            Some("Researcher")
        );
        assert_eq!(
            settings.get("unrelated").map(String::as_str),
            Some("preserved")
        );
    }

    #[test]
    fn settings_revisions_preserve_changed_keys_and_restore_unchanged_keys() {
        let mut revisions = BTreeMap::new();
        let storage = BTreeMap::from([(
            STORAGE_FORMAT_SETTING_KEY.to_string(),
            "json".to_string(),
        )]);
        bump_settings_revisions(&mut revisions, &storage);
        bump_settings_revisions(&mut revisions, &storage);
        let presentation = BTreeMap::from([(
            PRESENTATION_MODE_KEY.to_string(),
            "modular".to_string(),
        )]);
        bump_settings_revisions(&mut revisions, &presentation);
        assert_eq!(revisions.get(STORAGE_FORMAT_SETTING_KEY), Some(&2));
        assert_eq!(revisions.get(PRESENTATION_MODE_KEY), Some(&1));

        let mount_revisions = revisions.clone();
        bump_settings_revisions(&mut revisions, &storage);
        assert!(settings_key_changed(
            &mount_revisions,
            &revisions,
            STORAGE_FORMAT_SETTING_KEY
        ));
        assert!(!settings_key_changed(
            &mount_revisions,
            &revisions,
            PRESENTATION_MODE_KEY
        ));
        assert!(!settings_key_changed(
            &mount_revisions,
            &revisions,
            VIEW_MODE_KEY
        ));

        let mut saved = BTreeMap::new();
        saved.insert(PERSONA_SETTING_KEY.to_string(), "Data Engineer".to_string());
        saved.insert(module_toggle_setting_key("recon"), "false".to_string());
        saved.insert(module_toggle_setting_key("clustering"), "false".to_string());
        let restored = persona_state_from_settings(&saved);
        let mut current = PersonaState::default();
        current.toggles.insert("recon".to_string(), true);
        let mount_revisions = BTreeMap::new();
        let mut current_revisions = BTreeMap::new();
        current_revisions.insert(module_toggle_setting_key("recon"), 1);
        let merged = merge_persona_restoration(
            restored,
            current,
            &mount_revisions,
            &current_revisions,
        );
        assert_eq!(merged.active, "Data Engineer");
        assert_eq!(merged.toggles.get("recon"), Some(&true));
        assert_eq!(merged.toggles.get("clustering"), Some(&false));

        let restored = persona_state_from_settings(&saved);
        let mut current = PersonaState::default();
        current.toggles.insert("recon".to_string(), true);
        current_revisions.insert(PERSONA_SETTING_KEY.to_string(), 1);
        let merged = merge_persona_restoration(
            restored,
            current,
            &mount_revisions,
            &current_revisions,
        );
        assert_eq!(merged.active, CUSTOM_PERSONA);
        assert_eq!(merged.toggles.get("recon"), Some(&true));
        assert_eq!(merged.toggles.get("clustering"), Some(&false));
    }

    #[test]
    fn export_mime_type_covers_every_kind() {
        // Every exporter kind maps to a non-empty MIME type; spot-check
        // the important ones.
        for kind in ExporterKind::ALL {
            assert!(
                !export_mime_type(kind).is_empty(),
                "empty MIME type for {kind:?}"
            );
            assert!(
                export_mime_type(kind).contains('/'),
                "malformed MIME type for {kind:?}"
            );
        }
        assert_eq!(export_mime_type(ExporterKind::Csv), "text/csv");
        assert_eq!(
            export_mime_type(ExporterKind::Tsv),
            "text/tab-separated-values"
        );
        assert_eq!(export_mime_type(ExporterKind::Json), "application/json");
        assert_eq!(export_mime_type(ExporterKind::Rdf), "application/n-triples");
        assert_eq!(export_mime_type(ExporterKind::ProjectArchive), "application/gzip");
    }

    #[test]
    fn validate_template_name_normalizes_and_rejects() {
        assert_eq!(validate_template_name("rows").unwrap(), "rows");
        assert_eq!(validate_template_name("  rows as list  ").unwrap(), "rows as list");
        // Exactly at the budget is accepted.
        let at_budget = "n".repeat(MAX_TEMPLATE_NAME_BYTES);
        assert_eq!(validate_template_name(&at_budget).unwrap(), at_budget);
        // Rejections.
        assert!(validate_template_name("").is_err());
        assert!(validate_template_name("   ").is_err());
        assert!(validate_template_name(&"n".repeat(MAX_TEMPLATE_NAME_BYTES + 1)).is_err());
        assert!(validate_template_name("bad\nname").is_err());
        assert!(validate_template_name("bad\tname").is_err());
    }

    #[test]
    fn duckdb_export_family_round_trips() {
        for family in DuckDbExportFamily::ALL {
            assert_eq!(
                DuckDbExportFamily::parse(family.as_str()),
                Some(family),
                "round-trip failed for {family:?}"
            );
            assert!(!family.label().is_empty());
        }
        assert_eq!(DuckDbExportFamily::ALL.len(), 3);
        assert_eq!(DuckDbExportFamily::parse("parquet"), Some(DuckDbExportFamily::Parquet));
        assert_eq!(DuckDbExportFamily::parse("xml"), None);
    }

    #[test]
    fn duckdb_parquet_file_name_has_no_codec_suffix() {
        assert_eq!(duckdb_parquet_file_name("export").unwrap(), "export.parquet");
        // The codec never appears in the name (Parquet compression is
        // internal to the file).
        assert!(!duckdb_parquet_file_name("export").unwrap().contains("zstd"));
        assert!(duckdb_parquet_file_name("").is_err());
        assert!(duckdb_parquet_file_name("a/b").is_err());
    }

    #[test]
    fn json_engine_import_plan_suggests_format_from_extension() {
        let plan = json_engine_import_plan("data.ndjson");
        assert_eq!(
            plan.suggested_format,
            crate::duckdb::JsonReadFormat::NewlineDelimited
        );
        let plan = json_engine_import_plan("DATA.NDJSON");
        assert_eq!(
            plan.suggested_format,
            crate::duckdb::JsonReadFormat::NewlineDelimited
        );
        let plan = json_engine_import_plan("data.json");
        assert_eq!(plan.suggested_format, crate::duckdb::JsonReadFormat::Auto);
        // The upload names are app constants and stay stable.
        assert_eq!(plan.opfs_name, ".json-import-upload.json");
        assert_eq!(plan.vfs_path, "/json-import-upload.json");
        assert!(!plan.stage_table.is_empty());
        assert!(!plan.mapped_table.is_empty());
        assert_ne!(plan.stage_table, plan.mapped_table);
    }

    #[test]
    fn json_engine_sql_helpers_build_and_validate() {
        assert_eq!(
            json_engine_probe_sql("refine_json_stage").unwrap(),
            "SELECT * FROM \"refine_json_stage\" LIMIT 1"
        );
        assert_eq!(
            json_engine_select_sql("refine_json_import").unwrap(),
            "SELECT * FROM \"refine_json_import\""
        );
        assert!(json_engine_probe_sql("").is_err());
        assert!(json_engine_probe_sql("a\"b").is_err());
        assert!(json_engine_select_sql("a\0b").is_err());
    }

    #[test]
    fn extract_json_keys_reads_the_first_row() {
        // Keys come back in document order (refiners-app parses JSON
        // with preserve_order), so engine-path imports keep the
        // file's column order.
        let keys = extract_json_keys("[{\"b\":1,\"a\":\"x\"},{\"b\":2,\"a\":\"y\"}]").unwrap();
        assert_eq!(keys, vec!["b".to_string(), "a".to_string()]);
        // Rejections.
        assert!(extract_json_keys("not json").is_err());
        assert!(extract_json_keys("{\"a\":1}").is_err()); // not an array
        assert!(extract_json_keys("[]").is_err()); // no rows
        assert!(extract_json_keys("[1]").is_err()); // row not an object
        assert!(extract_json_keys("[{}]").is_err()); // no keys
        let oversized = "x".repeat(MAX_SAMPLE_JSON_BYTES + 1);
        assert!(extract_json_keys(&oversized).is_err());
    }

    #[test]
    fn import_file_format_maps_every_kind() {
        use crate::duckdb::ImportFileFormat;
        assert_eq!(import_file_format(ImportFormatKind::Csv), ImportFileFormat::Csv);
        assert_eq!(import_file_format(ImportFormatKind::Tsv), ImportFileFormat::Tsv);
        assert_eq!(import_file_format(ImportFormatKind::Json), ImportFileFormat::Json);
        assert_eq!(import_file_format(ImportFormatKind::Xml), ImportFileFormat::Xml);
        assert_eq!(import_file_format(ImportFormatKind::Marc), ImportFileFormat::Marc);
        assert_eq!(
            import_file_format(ImportFormatKind::Spreadsheet),
            ImportFileFormat::Excel
        );
        assert_eq!(
            import_file_format(ImportFormatKind::Archive),
            ImportFileFormat::Other
        );
        assert_eq!(
            import_file_format(ImportFormatKind::Unknown),
            ImportFileFormat::Other
        );
        // The router sends every non-engine format to Rust regardless
        // of size (browser source).
        for kind in ImportFormatKind::ALL {
            let format = import_file_format(kind);
            let path = crate::duckdb::route_import(
                format,
                u64::MAX,
                crate::duckdb::ImportSourceKind::Browser,
            );
            let engine_capable = matches!(
                kind,
                ImportFormatKind::Csv
                    | ImportFormatKind::Tsv
                    | ImportFormatKind::Json
                    | ImportFormatKind::Ndjson
            );
            assert_eq!(
                path == crate::duckdb::ImportPath::Engine,
                engine_capable,
                "unexpected route for {kind:?}"
            );
        }
    }

    #[test]
    fn import_route_hint_covers_the_routing_table() {
        // Formats without a wired engine path show no hint.
        assert!(import_route_hint(ImportFormatKind::Xml, u64::MAX, true).is_empty());
        assert!(import_route_hint(ImportFormatKind::Marc, u64::MAX, true).is_empty());
        // Small files of engine-capable formats: Rust importer.
        for kind in [
            ImportFormatKind::Json,
            ImportFormatKind::Csv,
            ImportFormatKind::Tsv,
        ] {
            let hint = import_route_hint(kind, 1024, true);
            assert!(hint.contains("Rust importer"), "unexpected: {hint}");
        }
        // Large JSON file with DuckDB available: engine path.
        let hint = import_route_hint(
            ImportFormatKind::Json,
            crate::duckdb::ENGINE_IMPORT_MIN_BYTES,
            true,
        );
        assert!(hint.contains("engine path"), "unexpected: {hint}");
        // Large JSON file without DuckDB: falls back to Rust.
        let hint = import_route_hint(
            ImportFormatKind::Json,
            crate::duckdb::ENGINE_IMPORT_MIN_BYTES,
            false,
        );
        assert!(hint.contains("Rust importer"), "unexpected: {hint}");
        assert!(hint.contains("not initialized"), "unexpected: {hint}");
    }

    #[test]
    fn import_size_bytes_prefers_the_raw_file_size() {
        // No file picked: the text buffer length rules (pasted content).
        assert_eq!(import_size_bytes(&[], "abcd"), 4);
        assert_eq!(import_size_bytes(&[], ""), 0);
        // File picked: the raw byte length rules, even when the lossy
        // text view differs in length (invalid UTF-8 expands to
        // multi-byte replacement characters).
        assert_eq!(import_size_bytes(&[0u8; 100], "ab"), 100);
        let raw = [0xFFu8, 0xFE]; // invalid UTF-8
        let lossy = String::from_utf8_lossy(&raw);
        assert_eq!(lossy.len(), 6); // two 3-byte replacement chars
        assert_eq!(import_size_bytes(&raw, &lossy), 2);
    }

    #[test]
    fn import_textarea_text_skips_binary_and_oversized_files() {
        assert_eq!(
            import_textarea_text(ImportFormatKind::Csv, b"a,b\n1,2\n"),
            Some("a,b\n1,2\n".to_string())
        );
        assert_eq!(
            import_textarea_text(ImportFormatKind::Spreadsheet, b"PK\x03\x04"),
            None
        );
        assert_eq!(
            import_textarea_text(ImportFormatKind::Archive, b"PK\x03\x04"),
            None
        );
        assert_eq!(
            import_textarea_text(ImportFormatKind::Marc, b"00000"),
            None
        );
        let huge = vec![b'a'; IMPORT_TEXTAREA_MAX_BYTES + 1];
        assert_eq!(import_textarea_text(ImportFormatKind::Csv, &huge), None);
    }

    #[test]
    fn parse_configured_import_falls_back_to_bytes_when_textarea_empty() {
        let cfg = ImportConfig {
            format: ImportFormatKind::Json,
            ..Default::default()
        };
        let json_bytes = br#"[{"a":1,"b":"x"},{"a":2,"b":"y"}]"#;
        let parsed = parse_configured_import(&cfg, "", json_bytes, "large.json", None)
            .expect("json should parse from raw bytes when textarea is empty");
        assert_eq!(parsed.grid.len(), 2);
    }

    #[test]
    fn detect_format_recognizes_marc_extensions() {
        assert_eq!(detect_format("data.mrc", ""), ImportFormatKind::Marc);
        assert_eq!(detect_format("data.marc", ""), ImportFormatKind::Marc);
        assert_eq!(detect_format("data.marcxml", ""), ImportFormatKind::Marc);
        assert_eq!(detect_format("data.marcjson", ""), ImportFormatKind::Marc);
        assert_eq!(detect_format("DATA.MRC", ""), ImportFormatKind::Marc);
        // Unrelated extensions are unaffected.
        assert_eq!(detect_format("data.xml", ""), ImportFormatKind::Xml);
        assert_eq!(detect_format("data.json", ""), ImportFormatKind::Json);
    }

    #[test]
    fn marc_format_for_file_maps_extensions() {
        assert_eq!(
            marc_format_for_file("data.marcxml"),
            refiners_core::MarcFormat::MarcXml
        );
        assert_eq!(
            marc_format_for_file("data.marcjson"),
            refiners_core::MarcFormat::MarcJson
        );
        assert_eq!(
            marc_format_for_file("data.mrc"),
            refiners_core::MarcFormat::Iso2709
        );
        assert_eq!(
            marc_format_for_file("data.marc"),
            refiners_core::MarcFormat::Iso2709
        );
        assert_eq!(
            marc_format_for_file("no-extension"),
            refiners_core::MarcFormat::Iso2709
        );
    }

    #[test]
    fn marc_options_for_ui_validates_the_separator() {
        let options = marc_options_for_ui(
            "data.mrc",
            refiners_core::MarcEncoding::Marc8,
            " | ",
            true,
        )
        .unwrap();
        assert_eq!(options.format, refiners_core::MarcFormat::Iso2709);
        assert_eq!(options.encoding, refiners_core::MarcEncoding::Marc8);
        assert_eq!(options.join_separator, " | ");
        assert!(options.skip_damaged);
        assert_eq!(options.max_rows, Some(IMPORT_ROW_BUDGET + 1));
        // Rejections.
        assert!(marc_options_for_ui("data.mrc", refiners_core::MarcEncoding::Auto, "", false).is_err());
        assert!(
            marc_options_for_ui("data.mrc", refiners_core::MarcEncoding::Auto, "a\nb", false)
                .is_err()
        );
    }

    #[test]
    fn import_marc_bytes_rejects_bad_input() {
        let options = refiners_core::MarcOptions::default();
        // Empty input carries no records.
        assert!(import_marc_bytes(&[], &options).is_err());
        // Garbage is not valid ISO 2709.
        assert!(import_marc_bytes(b"not a marc record at all", &options).is_err());
        // The text pipeline refuses MARC (defensive arm).
        assert!(import_text("<collection/>", ImportFormatKind::Marc).is_err());
    }

    #[test]
    fn csv_engine_import_plan_maps_kinds_to_delimiters() {
        let plan = csv_engine_import_plan(ImportFormatKind::Csv).unwrap();
        assert_eq!(plan.delimiter, crate::duckdb::CsvDelimiter::Comma);
        assert_eq!(plan.opfs_name, ".csv-import-upload.csv");
        assert_eq!(plan.vfs_path, "/csv-import-upload.csv");
        let plan = csv_engine_import_plan(ImportFormatKind::Tsv).unwrap();
        assert_eq!(plan.delimiter, crate::duckdb::CsvDelimiter::Tab);
        assert_eq!(plan.opfs_name, ".csv-import-upload.tsv");
        // Non-CSV kinds are rejected.
        assert!(csv_engine_import_plan(ImportFormatKind::Json).is_err());
        assert!(csv_engine_import_plan(ImportFormatKind::Marc).is_err());
        // The read options pin the delimiter and the header row.
        let options = csv_engine_read_options(crate::duckdb::CsvDelimiter::Tab);
        assert_eq!(options.delimiter, Some(crate::duckdb::CsvDelimiter::Tab));
        assert_eq!(options.header, crate::duckdb::CsvHeader::FirstRow);
    }

    #[test]
    fn fetch_report_status_formats_failures() {
        let mut report = refiners_core::FetchReport::default();
        assert_eq!(fetch_report_status(&report, 5), "all 5 fetches succeeded");
        report.failed = 2;
        assert_eq!(fetch_report_status(&report, 5), "2 of 5 fetches failed");
        report.failed = 5;
        assert_eq!(fetch_report_status(&report, 5), "5 of 5 fetches failed");
    }

    #[test]
    fn fetch_url_options_keeps_core_defaults() {
        let options = fetch_url_options(refiners_core::FetchOnError::StoreError);
        assert_eq!(options.on_error, refiners_core::FetchOnError::StoreError);
        assert_eq!(
            options.timeout,
            refiners_core::FetchUrlOptions::default().timeout
        );
        assert_eq!(
            options.max_response_bytes,
            refiners_core::DEFAULT_MAX_RESPONSE_BYTES
        );
        assert!(options.cache);
        assert!(options.headers.is_empty());
        let headers = vec![("Authorization".to_string(), "Bearer secret".to_string())];
        let options = fetch_url_options_with_headers(
            refiners_core::FetchOnError::SetToBlank,
            headers.clone(),
        );
        assert_eq!(options.headers, headers);
        assert_eq!(
            fetch_on_error_label(refiners_core::FetchOnError::SetToBlank),
            "Set to blank"
        );
        assert_eq!(
            fetch_on_error_label(refiners_core::FetchOnError::StoreError),
            "Store error"
        );
    }

    #[test]
    fn build_fetch_add_column_validates_and_maps_values() {
        let grid = crate::state::demo_grid();
        let mut report = refiners_core::FetchReport::default();
        report.values.push((0, refiners_core::CellValue::string("body0")));
        report.values.push((
            2,
            refiners_core::CellValue::Error("boom".to_string()),
        ));
        report.failed = 1;

        let op = build_fetch_add_column(&grid, 1, "fetched", &report).unwrap();
        match op {
            refiners_core::Operation::AddColumn {
                index,
                name,
                values,
                old_key_column_index,
            } => {
                assert_eq!(index, 2); // right after the base column
                assert_eq!(name, "fetched");
                assert_eq!(values.len(), grid.len());
                // Reported rows carry their values; the rest stay null.
                assert_eq!(values[0], refiners_core::CellValue::string("body0"));
                assert_eq!(values[1], refiners_core::CellValue::Null);
                assert_eq!(
                    values[2],
                    refiners_core::CellValue::Error("boom".to_string())
                );
                assert_eq!(
                    old_key_column_index,
                    grid.column_model().key_column_index()
                );
            }
            other => panic!("unexpected operation: {other:?}"),
        }
        // Rejections.
        assert!(build_fetch_add_column(&grid, 99, "x", &report).is_err());
        assert!(build_fetch_add_column(&grid, 0, "  ", &report).is_err());
        assert!(build_fetch_add_column(&grid, 0, "name", &report).is_err()); // duplicate
    }

    #[test]
    fn parse_numeric_bound_validates_inputs() {
        assert_eq!(parse_numeric_bound("1.5").unwrap(), 1.5);
        assert_eq!(parse_numeric_bound("  -3 ").unwrap(), -3.0);
        assert_eq!(parse_numeric_bound("0").unwrap(), 0.0);
        // Rejections.
        assert!(parse_numeric_bound("").is_err());
        assert!(parse_numeric_bound("   ").is_err());
        assert!(parse_numeric_bound("abc").is_err());
        assert!(parse_numeric_bound("NaN").is_err());
        assert!(parse_numeric_bound("inf").is_err());
        assert!(parse_numeric_bound("1e999").is_err()); // overflows to inf
    }

    #[test]
    fn core_search_hits_wraps_the_core_search() {
        let grid = demo_grid();
        // Case-insensitive substring across columns (core semantics).
        let hits = core_search_hits(&grid, "ALICE");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].row, 0);
        assert_eq!(hits[0].col, 0);
        assert_eq!(hits[0].value, "Alice");
        // "engineering" appears in two rows of the dept column.
        let hits = core_search_hits(&grid, "engineering");
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|h| h.col == 1));
        // No match -> empty.
        assert!(core_search_hits(&grid, "zzz-no-such-value").is_empty());
    }

    #[test]
    fn search_hit_label_formats_row_column_value() {
        let names = vec!["name".to_string(), "dept".to_string()];
        let hit = crate::duckdb::SearchHit {
            row: 3,
            col: 1,
            value: "Engineering".to_string(),
        };
        assert_eq!(search_hit_label(&hit, &names), "row 3 · dept · Engineering");
        // Out-of-range column falls back to a placeholder.
        let hit = crate::duckdb::SearchHit {
            row: 0,
            col: 99,
            value: "x".to_string(),
        };
        assert_eq!(search_hit_label(&hit, &names), "row 0 · <unknown column> · x");
    }

    #[test]
    fn core_numeric_range_hits_scans_with_grel_coercion() {
        let grid = demo_grid();
        // Salary column (col 2): 95000, 87000, 62000, 58000, null.
        // [60000, 90000] inclusive matches rows 1 and 2 only.
        let hits = core_numeric_range_hits(&grid, 60000.0, 90000.0).unwrap();
        let pairs: Vec<(usize, usize)> = hits.iter().map(|h| (h.row, h.col)).collect();
        assert_eq!(pairs, vec![(1, 2), (2, 2)]);
        // Hit values render through core Display, like the text fallback.
        assert_eq!(hits[0].value, grid.row(1).unwrap().get(2).unwrap().value().to_string());
        // Inclusive bounds: exactly 95000 matches row 0.
        let hits = core_numeric_range_hits(&grid, 95000.0, 95000.0).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].row, hits[0].col), (0, 2));
        // Validation.
        assert!(core_numeric_range_hits(&grid, 5.0, 1.0).is_err()); // inverted
        assert!(core_numeric_range_hits(&grid, f64::NAN, 1.0).is_err());
        assert!(core_numeric_range_hits(&grid, 0.0, f64::INFINITY).is_err());
    }

    #[test]
    fn core_numeric_range_hits_coerces_strings_like_grel_to_number() {
        // Single-column grid builder for the coercion cases.
        fn str_grid(values: &[&str]) -> Grid {
            let columns = ColumnModel::new(vec!["n".to_string()]).unwrap();
            let rows = values
                .iter()
                .map(|v| Row::from_values(vec![CellValue::string(*v)]))
                .collect();
            Grid::with_rows(columns, rows).unwrap()
        }
        let grid = str_grid(&["42", " 7.5 ", "abc", ""]);
        // [7, 42] inclusive: "42" and " 7.5 " (trimmed parse) match;
        // "abc" and "" do not parse.
        let hits = core_numeric_range_hits(&grid, 7.0, 42.0).unwrap();
        let rows: Vec<usize> = hits.iter().map(|h| h.row).collect();
        assert_eq!(rows, vec![0, 1]);
        // The hit value is the ORIGINAL string, not the parsed number.
        assert_eq!(hits[0].value, "42");
        assert_eq!(hits[1].value, " 7.5 ");
        // Boolean cells never match (toNumber does not coerce them).
        let mut g2 = str_grid(&["1"]);
        g2.row_mut(0).unwrap().get_mut(0).unwrap().set_value(CellValue::Boolean(true));
        assert!(core_numeric_range_hits(&g2, 0.0, 2.0).unwrap().is_empty());
    }

    #[test]
    fn grid_from_sample_rows_reconstructs_and_validates() {
        // #705: the analytics schema's fields reconstruct a grid;
        // number shadows win, JSON null is a null cell, other text is
        // a string (booleans/dates/errors degrade to strings).
        let names = vec!["name".to_string(), "score".to_string(), "note".to_string()];
        let json = "[\
            {\"c0\":\"Alice\",\"c0__num\":null,\"c1\":\"95000\",\"c1__num\":95000.0,\"c2\":null,\"c2__num\":null},\
            {\"c0\":\"Bob\",\"c0__num\":null,\"c1\":\"3.5\",\"c1__num\":3.5,\"c2\":\"\",\"c2__num\":null}\
        ]";
        let grid = grid_from_sample_rows(json, &names).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(grid.column_model().names(), names.as_slice());
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::Number(95000.0)
        );
        assert_eq!(
            grid.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::Null
        );
        // Empty string is preserved as a string, distinct from null.
        assert_eq!(
            grid.row(1).unwrap().get(2).unwrap().value(),
            &CellValue::string("")
        );

        // Untrusted input rejections.
        assert!(grid_from_sample_rows("not json", &names).is_err());
        assert!(grid_from_sample_rows("{}", &names).is_err());
        assert!(grid_from_sample_rows("[]", &[]).is_err());
        // Missing field.
        let missing = "[{\"c0\":\"x\",\"c0__num\":null}]";
        assert!(grid_from_sample_rows(missing, &names).is_err());
        // Wrong shape: text present but shadow is a string.
        let bad_shape =
            "[{\"c0\":\"x\",\"c0__num\":null,\"c1\":\"y\",\"c1__num\":\"oops\",\"c2\":null,\"c2__num\":null}]";
        assert!(grid_from_sample_rows(bad_shape, &names).is_err());
        // Byte budget (binds before the row budget for this schema:
        // even minimal rows are ~40 bytes each).
        let oversized = "x".repeat(MAX_SAMPLE_JSON_BYTES + 1);
        assert!(grid_from_sample_rows(&oversized, &names).is_err());
    }

    #[test]
    fn parse_sample_method_validates_ui_inputs() {
        // #705: the four methods sub4 implemented, plus input errors.
        use crate::duckdb::{SampleMethod, SampleSize};
        assert_eq!(
            parse_sample_method("first", "100", "").unwrap(),
            SampleMethod::First { rows: 100 }
        );
        assert_eq!(
            parse_sample_method("every-kth", "5", "").unwrap(),
            SampleMethod::EveryKth { k: 5 }
        );
        assert_eq!(
            parse_sample_method("reservoir-rows", "50", "42").unwrap(),
            SampleMethod::Reservoir {
                size: SampleSize::Rows(50),
                seed: Some(42)
            }
        );
        assert_eq!(
            parse_sample_method("reservoir-percent", "10", "").unwrap(),
            SampleMethod::Reservoir {
                size: SampleSize::Percent(10.0),
                seed: None
            }
        );
        assert_eq!(
            parse_sample_method("bernoulli", "2.5", "7").unwrap(),
            SampleMethod::Bernoulli {
                percent: 2.5,
                seed: Some(7)
            }
        );
        // Input errors.
        assert!(parse_sample_method("first", "0", "").is_err());
        assert!(parse_sample_method("first", "abc", "").is_err());
        assert!(parse_sample_method("every-kth", "0", "").is_err());
        assert!(parse_sample_method("reservoir-percent", "0", "").is_err());
        assert!(parse_sample_method("reservoir-percent", "101", "").is_err());
        assert!(parse_sample_method("bernoulli", "-5", "").is_err());
        assert!(parse_sample_method("first", "10", "not-a-seed").is_err());
        assert!(parse_sample_method("bogus", "10", "").is_err());
    }

    #[test]
    fn plan_sample_file_maps_formats_to_sources() {
        // #705: parquet → read_parquet; CSV/TSV (extension or sniffed)
        // → read_csv with the matching delimiter; others rejected.
        use crate::duckdb::{CsvDelimiter, SampleSource};

        let plan = plan_sample_file("data.csv", "a,b\n1,2").unwrap();
        assert_eq!(plan.opfs_name, ".sample-upload.csv");
        assert_eq!(plan.vfs_path, "/sample-input.csv");
        assert_eq!(
            plan.source,
            SampleSource::ReadCsv {
                path: "/sample-input.csv".to_string(),
                header: true,
                delimiter: CsvDelimiter::Comma,
            }
        );

        let plan = plan_sample_file("data.tsv", "a\tb").unwrap();
        assert_eq!(
            plan.source,
            SampleSource::ReadCsv {
                path: "/sample-input.tsv".to_string(),
                header: true,
                delimiter: CsvDelimiter::Tab,
            }
        );

        // Content sniffing when the extension is unrecognized.
        let plan = plan_sample_file("data.txt", "a,b\n1,2").unwrap();
        assert_eq!(plan.opfs_name, ".sample-upload.csv");

        let plan = plan_sample_file("data.PARQUET", "").unwrap();
        assert_eq!(plan.opfs_name, ".sample-upload.parquet");
        assert_eq!(
            plan.source,
            SampleSource::ReadParquet {
                path: "/sample-input.parquet".to_string(),
            }
        );

        // Unsupported formats are rejected with a clear error.
        let err = plan_sample_file("data.json", "{\"a\": 1}").unwrap_err();
        assert!(err.contains("JSON"), "unexpected: {err}");
        assert!(plan_sample_file("data.txt", "hello world").is_err());
    }

    // ---- #1011 custom facet names ----

    #[test]
    fn facet_name_validation() {
        assert_eq!(validate_facet_name("  My facet  ").unwrap(), "My facet");
        assert!(validate_facet_name("").is_err());
        assert!(validate_facet_name("   ").is_err());
        let long = "x".repeat(FACET_NAME_MAX_BYTES + 1);
        assert!(validate_facet_name(&long).is_err());
        let exact = "x".repeat(FACET_NAME_MAX_BYTES);
        assert!(validate_facet_name(&exact).is_ok());
    }

    #[test]
    fn facet_panel_title_formatting() {
        assert_eq!(
            facet_panel_title("name", None),
            "Facet — column \"name\""
        );
        assert_eq!(
            facet_panel_title("name", Some("")),
            "Facet — column \"name\""
        );
        assert_eq!(
            facet_panel_title("name", Some("People")),
            "Facet — People (column \"name\")"
        );
    }

    #[test]
    fn facet_value_display_formatting() {
        assert_eq!(facet_value_display("Alice", None), "Alice");
        assert_eq!(facet_value_display("Alice", Some("")), "Alice");
        assert_eq!(facet_value_display("Alice", Some("A. Person")), "A. Person");
    }

    // ---- #4518 RDF export ----

    #[test]
    fn rdf_syntax_labels_extensions_and_mime_types() {
        assert_eq!(RDF_SYNTAXES.len(), 4);
        assert_eq!(rdf_syntax_label(RdfSyntax::NTriples), "N-Triples");
        assert_eq!(rdf_syntax_label(RdfSyntax::Turtle), "Turtle");
        assert_eq!(rdf_syntax_label(RdfSyntax::RdfXml), "RDF/XML");
        assert_eq!(rdf_syntax_label(RdfSyntax::JsonLd), "JSON-LD");
        // N-Triples and RDF/XML share .rdf (filename continuity).
        assert_eq!(rdf_syntax_extension(RdfSyntax::NTriples), "rdf");
        assert_eq!(rdf_syntax_extension(RdfSyntax::Turtle), "ttl");
        assert_eq!(rdf_syntax_extension(RdfSyntax::RdfXml), "rdf");
        assert_eq!(rdf_syntax_extension(RdfSyntax::JsonLd), "jsonld");
        assert_eq!(
            rdf_syntax_mime_type(RdfSyntax::NTriples),
            "application/n-triples"
        );
        assert_eq!(rdf_syntax_mime_type(RdfSyntax::Turtle), "text/turtle");
        assert_eq!(
            rdf_syntax_mime_type(RdfSyntax::RdfXml),
            "application/rdf+xml"
        );
        assert_eq!(
            rdf_syntax_mime_type(RdfSyntax::JsonLd),
            "application/ld+json"
        );
        // Default options use N-Triples.
        assert_eq!(ExportOptions::default().rdf_syntax, RdfSyntax::NTriples);
    }

    #[test]
    fn export_filename_follows_the_rdf_syntax() {
        let mut opts = ExportOptions::default();
        assert_eq!(
            export_filename(ExporterKind::Rdf, &opts),
            "refiners-export.rdf"
        );
        opts.rdf_syntax = RdfSyntax::Turtle;
        assert_eq!(
            export_filename(ExporterKind::Rdf, &opts),
            "refiners-export.ttl"
        );
        // RDF/XML shares .rdf with N-Triples; JSON-LD gets .jsonld.
        opts.rdf_syntax = RdfSyntax::RdfXml;
        assert_eq!(
            export_filename(ExporterKind::Rdf, &opts),
            "refiners-export.rdf"
        );
        opts.rdf_syntax = RdfSyntax::JsonLd;
        assert_eq!(
            export_filename(ExporterKind::Rdf, &opts),
            "refiners-export.jsonld"
        );
        // Other kinds keep their default filenames.
        assert_eq!(
            export_filename(ExporterKind::Csv, &opts),
            "refiners-export.csv"
        );
        assert_eq!(
            export_filename(ExporterKind::FacetsJson, &opts),
            "refine-facets.json"
        );
    }

    #[test]
    fn run_export_rdf_all_syntaxes_work() {
        // #4518: the arm dispatches through core's grid_to_rdf; the
        // default syntax is N-Triples, whose output shape is asserted
        // in detail below.
        let grid = demo_grid();
        let opts = ExportOptions::default();
        let out = run_text(ExporterKind::Rdf, &grid, &opts);
        // Subject = key column (name) under the default prefix.
        assert!(
            out.contains("<http://example.org/resource/Alice>"),
            "unexpected: {out}"
        );
        assert!(
            out.contains("<http://example.org/property/dept>"),
            "unexpected: {out}"
        );
        assert!(out.contains("\"Engineering\""), "unexpected: {out}");
        // Blank key cells get blank-node subjects (row 1's name is
        // null, row 2's is an empty string).
        assert!(out.contains("_:row1"), "unexpected: {out}");
        assert!(out.contains("_:row2"), "unexpected: {out}");
        // Blank cells emit no triple: salary is null only for Carol
        // (row 4), so exactly four salary triples exist.
        assert_eq!(
            out.matches("<http://example.org/property/salary>").count(),
            4,
            "unexpected: {out}"
        );

        // Custom prefixes are honored; empty falls back to the default.
        let prefixed = ExportOptions {
            rdf_subject_prefix: "http://example.com/r/".to_string(),
            ..ExportOptions::default()
        };
        let out2 = run_text(ExporterKind::Rdf, &grid, &prefixed);
        assert!(
            out2.contains("<http://example.com/r/Alice>"),
            "unexpected: {out2}"
        );

        // Every syntax the picker offers renders without error on the
        // demo grid (conservative assertions: serializer output shapes
        // differ per syntax, so only non-emptiness is asserted).
        for syntax in RDF_SYNTAXES {
            let syntax_opts = ExportOptions {
                rdf_syntax: syntax,
                ..ExportOptions::default()
            };
            let out = run_text(ExporterKind::Rdf, &grid, &syntax_opts);
            assert!(!out.is_empty(), "syntax {syntax:?} produced no output");
        }
        // The default is byte-identical to an explicit N-Triples choice.
        let explicit = ExportOptions {
            rdf_syntax: RdfSyntax::NTriples,
            ..ExportOptions::default()
        };
        assert_eq!(
            run_text(ExporterKind::Rdf, &grid, &opts),
            run_text(ExporterKind::Rdf, &grid, &explicit)
        );
    }

    #[test]
    fn import_text_with_progress_reports_byte_offsets() {
        // #4236: the core callback fires per record with byte-offset
        // progress; the app-layer wrapper passes it through.
        let text = "name,dept\nAlice,Eng\nBob,Sales\n";
        let mut calls: Vec<(u64, u64)> = Vec::new();
        {
            let mut cb = |p: refiners_core::progress::Progress| calls.push((p.done, p.total));
            let grid =
                import_text_with_progress(text, ImportFormatKind::Csv, Some(&mut cb)).unwrap();
            assert_eq!(grid.len(), 2);
        }
        assert!(!calls.is_empty(), "no progress callbacks fired");
        assert!(
            calls.iter().all(|(_, total)| *total == text.len() as u64),
            "unexpected totals: {calls:?}"
        );
        assert!(
            calls.windows(2).all(|w| w[0].0 <= w[1].0),
            "offsets not monotonic: {calls:?}"
        );
        // JSON imports ignore the callback but still import.
        let grid = import_text_with_progress(
            "[{\"a\": 1}]",
            ImportFormatKind::Json,
            Some(&mut |_| {}),
        )
        .unwrap();
        assert_eq!(grid.len(), 1);
    }

    #[test]
    fn facet_labels_json_round_trip_and_validation() {
        // #1011: the sidecar shape round-trips and rejects bad input.
        let mut labels: BTreeMap<String, FacetValueLabels> = BTreeMap::new();
        let mut overlay = FacetValueLabels::new();
        overlay.set("Alice", "A. Person");
        overlay.set("Bob", "B. Person");
        labels.insert("name".to_string(), overlay);
        let json = facet_labels_to_json(&labels).to_string();
        let parsed = facet_labels_from_json(&json).unwrap();
        assert_eq!(
            parsed.get("name").and_then(|o| o.get("Alice")),
            Some("A. Person")
        );
        assert_eq!(parsed.get("name").unwrap().len(), 2);

        assert!(facet_labels_from_json("not json").is_err());
        assert!(facet_labels_from_json("[]").is_err());
        assert!(facet_labels_from_json("{\"name\": 42}").is_err());
        assert!(facet_labels_from_json("{\"name\": {\"Alice\": 5}}").is_err());
        // Empty overlays are dropped on parse.
        let empty = facet_labels_from_json("{\"name\": {}}").unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn run_export_facets_honor_value_labels() {
        // #1011: the export shows labels in place of raw values while
        // counts still compute on raw values; JSON carries both.
        let grid = demo_grid();
        let mut opts = ExportOptions {
            facet_column: 0,
            ..ExportOptions::default()
        };
        let mut labels = FacetValueLabels::new();
        labels.set("Alice", "A. Person");
        opts.facet_labels = labels;

        let csv = run_text(ExporterKind::FacetsCsv, &grid, &opts);
        assert!(csv.contains("A. Person"), "unexpected: {csv}");
        assert!(!csv.contains("text,Alice,"), "unexpected: {csv}");

        let json = run_text(ExporterKind::FacetsJson, &grid, &opts);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let entry = v["text"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["raw"] == serde_json::json!("Alice"))
            .expect("Alice row present");
        assert_eq!(entry["value"], serde_json::json!("A. Person"));
        // Unlabeled rows show the raw value in both fields.
        let bob = v["text"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["raw"] == serde_json::json!("Bob"))
            .expect("Bob row present");
        assert_eq!(bob["value"], serde_json::json!("Bob"));

        opts.facet_labels.set("Bob", "B. Person");
        opts.rows = Some(vec![3]);
        let filtered_csv = run_text(ExporterKind::FacetsCsv, &grid, &opts);
        assert!(filtered_csv.contains("B. Person"), "unexpected: {filtered_csv}");
        assert!(!filtered_csv.contains("Alice"), "unexpected: {filtered_csv}");
        assert!(!filtered_csv.contains("A. Person"), "unexpected: {filtered_csv}");
        let filtered_json: serde_json::Value = serde_json::from_str(
            &run_text(ExporterKind::FacetsJson, &grid, &opts),
        )
        .unwrap();
        let filtered_bob = filtered_json["text"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["raw"] == serde_json::json!("Bob"))
            .expect("filtered Bob row present");
        assert_eq!(filtered_bob["value"], serde_json::json!("B. Person"));
        assert!(!filtered_json.to_string().contains("Alice"));
    }

    #[test]
    fn clamp_column_index_keeps_selectors_valid() {
        assert_eq!(clamp_column_index(0, 3), 0);
        assert_eq!(clamp_column_index(2, 3), 2);
        // Stale index after an add-column undo shrinks the grid.
        assert_eq!(clamp_column_index(3, 3), 2);
        assert_eq!(clamp_column_index(10, 3), 2);
        // Empty grid (no columns): every index clamps to 0.
        assert_eq!(clamp_column_index(5, 0), 0);
        assert_eq!(clamp_column_index(0, 0), 0);
    }

    #[test]
    fn truncate_display_preserves_short_text_and_marks_truncation() {
        // Short and exact-fit text passes through unchanged.
        assert_eq!(truncate_display("abc", 10), "abc");
        assert_eq!(truncate_display("abc", 3), "abc");
        // Over-limit text is cut with the truncation marker.
        let long = "x".repeat(OP_JSON_DISPLAY_MAX_CHARS + 100);
        let truncated = truncate_display(&long, OP_JSON_DISPLAY_MAX_CHARS);
        assert!(truncated.ends_with("…[truncated]"));
        assert_eq!(
            truncated.chars().count(),
            OP_JSON_DISPLAY_MAX_CHARS + " …[truncated]".chars().count()
        );
        // Multibyte characters are never split mid-codepoint.
        let multibyte = "é".repeat(10);
        let cut = truncate_display(&multibyte, 5);
        assert!(cut.starts_with("ééééé"));
        assert!(cut.ends_with("…[truncated]"));
    }

    #[test]
    fn recent_operation_json_lists_most_recent_first_in_archive_shape() {
        let mut grid = demo_grid();
        let mut history = History::new();
        // No operations yet: nothing to display.
        assert!(recent_operation_json(&history, 3).is_empty());
        apply_transform(&mut grid, &mut history, 0, "rowIndex", OnError::FailFast).unwrap();
        apply_transform(&mut grid, &mut history, 1, "rowIndex", OnError::FailFast).unwrap();
        let entries = recent_operation_json(&history, 3);
        assert_eq!(entries.len(), 2);
        // Most recent first: the dept (col 1) transform, then the
        // name (col 0) one — both recorded as mass_edit operations in
        // the same per-entry shape the project archive's history.json
        // uses.
        assert!(entries[0].contains("\"op\": \"mass_edit\""));
        assert!(entries[0].contains("\"col\": 1"));
        assert!(entries[1].contains("\"col\": 0"));
        // The count limits how many entries are returned.
        assert_eq!(recent_operation_json(&history, 1).len(), 1);
        // Small operations are not truncated.
        assert!(!entries[0].contains("[truncated]"));
    }

    #[test]
    fn recent_operation_json_truncates_very_large_operations() {
        // A mass edit over many rows produces JSON far beyond the
        // display budget; the panel entry must carry the truncation
        // marker instead of flooding the UI.
        let columns = ColumnModel::new(vec!["c".to_string()]).unwrap();
        let rows: Vec<Row> = (0..500)
            .map(|i| Row::from_values(vec![CellValue::string(format!("value number {i}"))]))
            .collect();
        let mut grid = Grid::with_rows(columns, rows).expect("row width matches");
        let mut history = History::new();
        // `rowIndex` evaluates on every row regardless of cell
        // content, so the transform always succeeds and changes all
        // 500 cells (their old string values keep the JSON large).
        apply_transform(&mut grid, &mut history, 0, "rowIndex", OnError::FailFast).unwrap();
        let entries = recent_operation_json(&history, 1);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].ends_with("…[truncated]"));
        assert!(entries[0].chars().count() < 5000);
    }

    #[test]
    fn common_transform_grel_equivalents_are_distinct_and_nonempty() {
        let equivalents: Vec<&str> = CommonTransform::ALL
            .iter()
            .map(|t| t.grel_equivalent())
            .collect();
        assert_eq!(equivalents.len(), 13);
        for (i, (&t, a)) in CommonTransform::ALL
            .iter()
            .zip(equivalents.iter())
            .enumerate()
        {
            assert!(!a.is_empty());
            match t {
                CommonTransform::ToNull => assert_eq!(*a, "null"),
                CommonTransform::ToEmptyString => assert_eq!(*a, r#""""#),
                _ => assert!(a.starts_with("value.")),
            }
            for b in &equivalents[i + 1..] {
                assert_ne!(a, b);
            }
        }
        // Spot-check the documented counterparts.
        assert_eq!(
            CommonTransform::Trim.grel_equivalent(),
            "value.trim()"
        );
        assert_eq!(
            CommonTransform::UnescapeHtmlEntities.grel_equivalent(),
            "value.unescape('html')"
        );
        assert!(CommonTransform::CollapseWhitespace
            .grel_equivalent()
            .contains("replace"));
    }

    #[test]
    fn migrate_facet_value_labels_handles_rename_and_swap() {
        let mut labels = BTreeMap::new();
        let mut a = refiners_core::facet::FacetValueLabels::default();
        a.set("x", "X-label");
        let mut b = refiners_core::facet::FacetValueLabels::default();
        b.set("y", "Y-label");
        labels.insert("first".to_string(), a);
        labels.insert("second".to_string(), b);

        let moved = migrate_facet_value_labels(
            &labels,
            &["first".to_string(), "second".to_string()],
            &["second".to_string(), "first".to_string()],
        );
        assert_eq!(moved["second"].get("x"), Some("X-label"));
        assert_eq!(moved["first"].get("y"), Some("Y-label"));
    }

    #[test]
    fn expr_history_recalls_and_restores_draft() {
        let mut h = ExprHistory::default();
        assert_eq!(h.prev("draft"), None);
        h.push("value.trim()");
        h.push("value.toUppercase()");
        h.push("value.toUppercase()"); // dedup adjacent
        assert_eq!(h.prev("cur").as_deref(), Some("value.toUppercase()"));
        assert_eq!(h.prev("cur").as_deref(), Some("value.trim()"));
        assert_eq!(h.prev("cur").as_deref(), Some("value.trim()"));
        assert_eq!(h.next().as_deref(), Some("value.toUppercase()"));
        assert_eq!(h.next().as_deref(), Some("cur"));
        assert_eq!(h.next(), None);
    }

    #[test]
    fn common_transform_trim_and_case_work() {
        let mut grid = Grid::with_rows(
            ColumnModel::new(vec!["name".to_string()]).unwrap(),
            vec![Row::from_values(vec![CellValue::string("  hello world  ")])],
        )
        .unwrap();
        let mut history = History::new();
        assert_eq!(
            apply_common_transform(&mut grid, &mut history, 0, CommonTransform::Trim).unwrap(),
            1
        );
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("hello world")
        );
        apply_common_transform(&mut grid, &mut history, 0, CommonTransform::ToTitlecase).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Hello World")
        );
        apply_common_transform(&mut grid, &mut history, 0, CommonTransform::ToUppercase).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("HELLO WORLD")
        );
        apply_common_transform(&mut grid, &mut history, 0, CommonTransform::ToLowercase).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("hello world")
        );
    }

    #[test]
    fn merge_selected_clusters_batches_into_one_undo_entry() {
        let mut grid = Grid::with_rows(
            ColumnModel::new(vec!["city".to_string()]).unwrap(),
            vec![
                Row::from_values(vec![CellValue::string("nyc")]),
                Row::from_values(vec![CellValue::string("NYC")]),
                Row::from_values(vec![CellValue::string("la")]),
                Row::from_values(vec![CellValue::string("LA")]),
            ],
        )
        .unwrap();
        let mut history = History::new();
        let clusters = vec![
            (
                Cluster {
                    key: "nyc".to_string(),
                    representative: "nyc".to_string(),
                    members: vec![(0, "nyc".to_string()), (1, "NYC".to_string())],
                },
                "NYC".to_string(),
            ),
            (
                Cluster {
                    key: "la".to_string(),
                    representative: "la".to_string(),
                    members: vec![(2, "la".to_string()), (3, "LA".to_string())],
                },
                "LA".to_string(),
            ),
        ];
        assert_eq!(merge_selected_clusters(&mut grid, &mut history, 0, &clusters).unwrap(), 2);
        assert_eq!(history.past().len(), 1);
        assert!(undo(&mut grid, &mut history).starts_with("undid"));
        assert_eq!(grid.row(0).unwrap().get(0).unwrap().value().to_string(), "nyc");
        assert_eq!(grid.row(2).unwrap().get(0).unwrap().value().to_string(), "la");
    }

    #[test]
    fn core_search_hits_filtered_supports_column_and_regex() {
        let grid = Grid::with_rows(
            ColumnModel::new(vec!["name".to_string(), "code".to_string()]).unwrap(),
            vec![
                Row::from_values(vec![CellValue::string("Alice"), CellValue::string("A-101")]),
                Row::from_values(vec![CellValue::string("Bob"), CellValue::string("B-202")]),
                Row::from_values(vec![CellValue::string("Müller"), CellValue::number(202.0)]),
                Row::from_values(vec![CellValue::Null, CellValue::boolean(true)]),
            ],
        )
        .unwrap();
        let col_hits = core_search_hits_filtered(&grid, "a", Some(0), false).unwrap();
        assert_eq!(col_hits.len(), 1);
        assert_eq!((col_hits[0].row, col_hits[0].col), (0, 0));

        // Unicode case-folding, numeric/boolean stringification, null exclusion, and row-major order.
        let uni_hits = core_search_hits_filtered(&grid, "müller", Some(0), false).unwrap();
        assert_eq!(uni_hits.len(), 1);
        assert_eq!((uni_hits[0].row, uni_hits[0].col), (2, 0));

        let multi_hits = core_search_hits_filtered(&grid, "202", None, false).unwrap();
        assert_eq!(multi_hits.len(), 2);
        assert_eq!((multi_hits[0].row, multi_hits[0].col), (1, 1));
        assert_eq!((multi_hits[1].row, multi_hits[1].col), (2, 1));

        let bool_hits = core_search_hits_filtered(&grid, "TRUE", Some(1), false).unwrap();
        assert_eq!(bool_hits.len(), 1);
        assert_eq!((bool_hits[0].row, bool_hits[0].col), (3, 1));

        let re_hits = core_search_hits_filtered(&grid, r"^[A-Z]-2\d+$", None, true).unwrap();
        assert_eq!(re_hits.len(), 1);
        assert_eq!((re_hits[0].row, re_hits[0].col), (1, 1));

        assert!(core_search_hits_filtered(&grid, "[invalid", None, true).is_err());

        // preview_rows_slice matches preview on precomputed subset indices.
        let preview = preview_rows_slice(
            &grid,
            &[1, 2],
            0,
            "value.toLowercase()",
            OnError::KeepOriginal,
            8,
        )
        .unwrap();
        assert_eq!(preview.len(), 2);
        assert_eq!((preview[0].row, preview[0].after.as_str()), (1, "bob"));
        assert_eq!((preview[1].row, preview[1].after.as_str()), (2, "müller"));
    }

    #[test]
    fn theme_mode_round_trip_and_css_variables() {
        assert_eq!(ThemeMode::parse("dark"), ThemeMode::Dark);
        assert_eq!(ThemeMode::parse("LIGHT"), ThemeMode::Light);
        assert_eq!(ThemeMode::parse("unknown"), ThemeMode::System);
        assert_eq!(ThemeMode::Dark.attr(), "dark");
        assert_eq!(ThemeMode::Light.display_label(), "Light");
        assert!(THEME_STYLE.contains("[data-theme=\"dark\"]"));
        assert!(THEME_STYLE.contains("prefers-color-scheme: dark"));
        assert!(THEME_STYLE.contains("--bg:"));
        assert_eq!(titlecase_string("don't stop o'reilly"), "Don't Stop O'reilly");
        assert!(THEME_STYLE.contains(".refiners-banner"));
        assert!(THEME_STYLE.contains("color: var(--muted) !important"));
        assert!(THEME_STYLE.contains("background: var(--surface) !important"));
        assert!(THEME_STYLE.contains("--focus:"));
        assert!(!THEME_STYLE.contains(".refiners-root[data-theme=\"dark\"] .refiners-root"));
        assert!(!THEME_STYLE.contains(".refiners-root[data-theme=\"system\"] .refiners-root"));
        assert!(THEME_STYLE.contains(".refiners-root[data-theme=\"dark\"] .refiners-facet-box"));
        assert!(THEME_STYLE.contains(".refiners-root[data-theme=\"system\"] .refiners-facet-box"));
        assert!(
            THEME_STYLE
                .contains(".refiners-root[data-theme=\"system\"] [style*=\"color: #8a5a00\"]")
        );
        assert!(THEME_STYLE.contains(".refiners-root .refiners-grid td"));
        assert!(THEME_STYLE.contains(".refiners-root .refiners-grid tr.refiners-rec-start > td"));
    }

    /// Builds a UTF-16LE fixture with its BOM programmatically —
    /// hand-written byte literals invite transcription errors (a
    /// 0x41 'A' vs 0x61 'a' case mix-up cost a verify cycle).
    /// Mirrors the core importer tests' utf16_fixture helper.
    fn utf16le_bom_fixture(s: &str) -> Vec<u8> {
        let mut data = vec![0xFF, 0xFE];
        for unit in s.encode_utf16() {
            let bytes = unit.to_le_bytes();
            data.extend_from_slice(&bytes);
        }
        data
    }

    #[test]
    fn encoding_option_from_value_maps_selector_values() {
        assert_eq!(encoding_option_from_value("auto"), EncodingOption::Auto);
        assert_eq!(encoding_option_from_value("utf-8"), EncodingOption::Utf8);
        assert_eq!(
            encoding_option_from_value("windows-1252"),
            EncodingOption::Label("windows-1252".to_string())
        );
        // Every curated choice round-trips through the parser.
        for (value, _) in ENCODING_CHOICES {
            let option = encoding_option_from_value(value);
            match value {
                "auto" => assert_eq!(option, EncodingOption::Auto),
                "utf-8" => assert_eq!(option, EncodingOption::Utf8),
                other => assert_eq!(option, EncodingOption::Label(other.to_string())),
            }
        }
        // Unknown values become labels — the core decoder rejects
        // them loudly rather than silently mis-decoding.
        assert_eq!(
            encoding_option_from_value("x-weird"),
            EncodingOption::Label("x-weird".to_string())
        );
    }

    #[test]
    fn encoding_status_note_reports_detection_honestly() {
        // No raw bytes (pasted content): the selector is inert.
        assert_eq!(encoding_status_note(b"", &EncodingOption::Auto), "");
        // A BOM makes detection definitive.
        let utf8_bom = b"\xEF\xBB\xBFa,b\n";
        assert_eq!(
            encoding_status_note(utf8_bom, &EncodingOption::Auto),
            "detected: UTF-8 (BOM)"
        );
        let utf16le_bom = utf16le_bom_fixture("A,B");
        assert_eq!(
            encoding_status_note(&utf16le_bom, &EncodingOption::Auto),
            "detected: UTF-16LE (BOM)"
        );
        // Without a BOM the note is honestly marked heuristic; the
        // detected name itself is the detector's guess and is not
        // pinned here.
        let note = encoding_status_note(b"a,b\n", &EncodingOption::Auto);
        assert!(note.starts_with("detected: "), "note: {note}");
        assert!(note.ends_with(" (heuristic)"), "note: {note}");
        // Explicit choices report the label, not a detection.
        assert_eq!(
            encoding_status_note(b"a,b\n", &EncodingOption::Utf8),
            "encoding: UTF-8"
        );
        assert_eq!(
            encoding_status_note(
                b"a,b\n",
                &EncodingOption::Label("windows-1252".to_string())
            ),
            "encoding: windows-1252"
        );
        // A BOM wins over an explicit choice in the core decoder, and
        // the note says so instead of misreporting the decode.
        let utf16le_bom = utf16le_bom_fixture("A,B");
        assert_eq!(
            encoding_status_note(&utf16le_bom, &EncodingOption::Utf8),
            "encoding: UTF-8 chosen, but the BOM wins — decoded as UTF-16LE"
        );
        assert_eq!(
            encoding_status_note(
                &utf16le_bom,
                &EncodingOption::Label("windows-1252".to_string())
            ),
            "encoding: windows-1252 chosen, but the BOM wins — decoded as UTF-16LE"
        );
    }

    #[test]
    fn decode_import_with_note_decodes_bom_utf16le() {
        // "a,b\n" in UTF-16LE with its BOM — deterministic detection.
        let bytes = utf16le_bom_fixture("a,b\n");
        let (text, suffix) =
            decode_import_with_note(&bytes, &EncodingOption::Auto).unwrap();
        assert_eq!(text, "a,b\n");
        assert_eq!(suffix, " — detected: UTF-16LE (BOM)");
    }

    #[test]
    fn decode_import_with_note_decodes_windows_1252_label() {
        // "André,Zürich" with windows-1252 accented bytes (invalid
        // UTF-8) — the lossy text view would corrupt these.
        let bytes = b"name,city\nAndr\xE9,Z\xFCrich\n";
        let (text, suffix) = decode_import_with_note(
            bytes,
            &EncodingOption::Label("windows-1252".to_string()),
        )
        .unwrap();
        assert!(text.contains("André"), "text: {text}");
        assert!(text.contains("Zürich"), "text: {text}");
        assert_eq!(suffix, " — encoding: windows-1252");
        // The same bytes as UTF-8 stay lossy-but-honest (U+FFFD
        // replacement), which is what the old text path produced.
        let (lossy, _) =
            decode_import_with_note(bytes, &EncodingOption::Utf8).unwrap();
        assert!(lossy.contains('\u{FFFD}'), "text: {lossy}");
    }

    #[test]
    fn decode_import_with_note_rejects_unknown_labels() {
        let result = decode_import_with_note(
            b"a,b\n",
            &EncodingOption::Label("x-no-such-encoding".to_string()),
        );
        assert!(result.is_err());
    }

    #[test]
    fn decode_import_with_note_enforces_the_byte_budget() {
        let huge = vec![0u8; refiners_core::importer::MAX_IMPORT_BYTES + 1];
        let result = decode_import_with_note(&huge, &EncodingOption::Auto);
        assert!(result.is_err());
        let message = result.unwrap_err();
        assert!(message.contains("byte budget"), "message: {message}");
    }

    #[test]
    fn engine_import_bytes_feeds_the_engine_decoded_utf8() {
        // windows-1252 input decodes to clean UTF-8 bytes for the
        // engine's UTF-8-assuming CSV reader.
        let bytes = b"name,city\nAndr\xE9,Z\xFCrich\n";
        let (upload, suffix) = engine_import_bytes(
            bytes,
            &EncodingOption::Label("windows-1252".to_string()),
        )
        .unwrap();
        let text = std::str::from_utf8(&upload).expect("engine bytes are UTF-8");
        assert!(text.contains("André"), "text: {text}");
        assert_eq!(suffix, " — encoding: windows-1252");
        // BOM'd UTF-16LE input likewise becomes plain UTF-8 bytes.
        let (upload, suffix) =
            engine_import_bytes(&utf16le_bom_fixture("a,b\n"), &EncodingOption::Auto)
                .unwrap();
        assert_eq!(upload, b"a,b\n".to_vec());
        assert_eq!(suffix, " — detected: UTF-16LE (BOM)");
    }

    #[test]
    fn validate_read_only_sql_accepts_read_only_statements() {
        for sql in [
            "SELECT 1",
            "  select 1  ",
            "-- comment\nSELECT 1",
            "/* block */ WITH x AS (SELECT 1) SELECT * FROM x",
            "EXPLAIN SELECT 1",
            "DESCRIBE t",
            "With x AS (SELECT 1) SELECT * FROM x",
            "-- c1\n-- c2\n/* c3 */ select 1",
        ] {
            assert!(validate_read_only_sql(sql).is_ok(), "sql: {sql}");
        }
    }

    #[test]
    fn validate_read_only_sql_rejects_writes_and_empty() {
        for sql in [
            "",
            "   ",
            "-- only a comment",
            "/* unterminated",
            "DELETE FROM t",
            "drop table t",
            "INSERT INTO t VALUES (1)",
            "UPDATE t SET x = 1",
            "(SELECT 1)",
            // Whole-word matching: SELECTIVE is not SELECT.
            "SELECTIVE 1",
        ] {
            assert!(validate_read_only_sql(sql).is_err(), "sql: {sql}");
        }
    }

    #[test]
    fn sql_named_view_sql_builds_deterministic_aliases() {
        let names = vec!["name".to_string(), "dept".to_string()];
        let sql = sql_named_view_sql(SQL_PANEL_TABLE, SQL_PANEL_VIEW, &names).unwrap();
        assert_eq!(
            sql,
            "CREATE OR REPLACE VIEW \"refine_sql_named\" AS SELECT \
             \"c0\" AS \"name\", \"c0__num\" AS \"name__num\", \
             \"c1\" AS \"dept\", \"c1__num\" AS \"dept__num\" FROM \"refine_sql\""
        );
    }

    #[test]
    fn sql_named_view_sql_handles_duplicates_empty_and_quotes() {
        // CLI-verified on engine v1.4.3: duplicate aliases, an empty
        // name (zero-length identifiers are a parser error), a name
        // colliding with another column's __num shadow, and embedded
        // quotes all produce a valid, deterministic view.
        let names = vec![
            "name".to_string(),
            "name".to_string(),
            String::new(),
            "foo".to_string(),
            "foo__num".to_string(),
            "we\"ird".to_string(),
        ];
        let sql = sql_named_view_sql(SQL_PANEL_TABLE, SQL_PANEL_VIEW, &names).unwrap();
        assert_eq!(
            sql,
            "CREATE OR REPLACE VIEW \"refine_sql_named\" AS SELECT \
             \"c0\" AS \"name\", \"c0__num\" AS \"name__num\", \
             \"c1\" AS \"name_2\", \"c1__num\" AS \"name_2__num\", \
             \"c2\" AS \"c2\", \"c2__num\" AS \"c2__num\", \
             \"c3\" AS \"foo\", \"c3__num\" AS \"foo__num\", \
             \"c4\" AS \"foo__num_2\", \"c4__num\" AS \"foo__num_2__num\", \
             \"c5\" AS \"we\"\"ird\", \"c5__num\" AS \"we\"\"ird__num\" \
             FROM \"refine_sql\""
        );
    }

    #[test]
    fn sql_named_view_sql_rejects_empty_grid() {
        assert!(sql_named_view_sql(SQL_PANEL_TABLE, SQL_PANEL_VIEW, &[]).is_err());
    }

    #[test]
    fn classify_sql_distinguishes_read_only_mutating_and_rejected() {
        for q in [
            "SELECT * FROM refine_sql_named",
            "  with t as (select 1) select * from t",
            "-- lead\nEXPLAIN SELECT 1",
            "/* block */ DESCRIBE refine_sql_named",
        ] {
            assert_eq!(classify_sql(q), Ok(SqlStatementKind::ReadOnly), "q={q}");
        }
        for q in [
            "UPDATE refine_sql_named SET status = 'posted'",
            "  delete from refine_sql_named where status = 'hold'",
            "-- add row\nINSERT INTO refine_sql_named VALUES ('x', 'y')",
            "ALTER TABLE refine_sql_named ADD COLUMN note VARCHAR",
        ] {
            assert_eq!(classify_sql(q), Ok(SqlStatementKind::Mutating), "q={q}");
        }
        for q in [
            "",
            "   -- comment only",
            "DROP TABLE refine_sql_named",
            "COPY refine_sql_named TO 'out.csv'",
            "ATTACH 'foo.db'",
            "PRAGMA version",
            "CREATE TABLE evil (a INT)",
        ] {
            assert!(classify_sql(q).is_err(), "expected rejection for q={q}");
        }
        assert!(is_tabular_read_only_sql("SELECT 1"));
        assert!(is_tabular_read_only_sql("WITH x AS (SELECT 1) SELECT * FROM x"));
        assert!(!is_tabular_read_only_sql("EXPLAIN SELECT 1"));
        assert!(!is_tabular_read_only_sql("UPDATE refine_sql_named SET a = '1'"));
    }

    #[test]
    fn sql_named_table_plan_creates_mutable_table_and_tracks_shadows() {
        let names = vec!["vendor".to_string(), "amount".to_string()];
        let plan = sql_named_table_plan(SQL_PANEL_TABLE, SQL_PANEL_VIEW, &names).unwrap();
        assert_eq!(plan.drop_view_sql, r#"DROP VIEW IF EXISTS "refine_sql_named""#);
        assert!(plan.create_table_sql.starts_with(r#"CREATE OR REPLACE TABLE "refine_sql_named" AS SELECT "#));
        assert_eq!(plan.real_columns, vec!["vendor", "amount"]);
        assert!(plan.shadow_columns.contains("vendor__num"));
        assert!(plan.shadow_columns.contains("amount__num"));
    }

    #[test]
    fn plan_sql_table_apply_update_produces_undoable_operation_and_preserves_types() {
        let mut g = Grid::new(
            refiners_core::ColumnModel::new(vec![
                "name".into(),
                "amount".into(),
                "status".into(),
            ])
            .unwrap(),
        );
        g.push_row(refiners_core::Row::from_values(vec![
            CellValue::string("Alice"),
            CellValue::Number(10.0),
            CellValue::string("pending"),
        ]))
        .unwrap();
        g.push_row(refiners_core::Row::from_values(vec![
            CellValue::string("Bob"),
            CellValue::Number(20.0),
            CellValue::string("posted"),
        ]))
        .unwrap();

        let plan = sql_named_table_plan(
            SQL_PANEL_TABLE,
            SQL_PANEL_VIEW,
            g.column_model().names(),
        )
        .unwrap();

        // Single-column UPDATE: MassEdit (undoable)
        let after_single = r#"[
            {"name":"Alice","name__num":null,"amount":"10","amount__num":10.0,"status":"posted","status__num":null},
            {"name":"Bob","name__num":null,"amount":"20","amount__num":20.0,"status":"posted","status__num":null}
        ]"#;
        let outcome = plan_sql_table_apply(
            &g,
            after_single,
            Some(&plan.real_columns),
            &plan.shadow_columns,
            &plan.real_columns,
        )
        .unwrap();
        match outcome {
            SqlGridApply::Operation { op, changed_cells } => {
                assert_eq!(changed_cells, 1);
                let mut h = History::new();
                h.execute(*op, &mut g).unwrap();
                assert_eq!(g.row(0).unwrap().get(2).unwrap().value(), &CellValue::string("posted"));
                assert_eq!(g.row(0).unwrap().get(1).unwrap().value(), &CellValue::Number(10.0));
                assert!(h.undo(&mut g));
                assert_eq!(g.row(0).unwrap().get(2).unwrap().value(), &CellValue::string("pending"));
            }
            other => panic!("expected undoable Operation, got {other:?}"),
        }

        // Multi-column UPDATE (text + numeric): Batch (undoable, numeric preserved)
        let after_multi = r#"[
            {"name":"ALICE","name__num":null,"amount":"15.5","amount__num":10.0,"status":"pending","status__num":null},
            {"name":"Bob","name__num":null,"amount":"20","amount__num":20.0,"status":"posted","status__num":null}
        ]"#;
        let outcome = plan_sql_table_apply(
            &g,
            after_multi,
            Some(&plan.real_columns),
            &plan.shadow_columns,
            &plan.real_columns,
        )
        .unwrap();
        match outcome {
            SqlGridApply::Operation { op, changed_cells } => {
                assert_eq!(changed_cells, 2);
                let mut h = History::new();
                h.execute(*op, &mut g).unwrap();
                assert_eq!(g.row(0).unwrap().get(0).unwrap().value(), &CellValue::string("ALICE"));
                assert_eq!(g.row(0).unwrap().get(1).unwrap().value(), &CellValue::Number(15.5));
                assert!(h.undo(&mut g));
                assert_eq!(g.row(0).unwrap().get(1).unwrap().value(), &CellValue::Number(10.0));
            }
            other => panic!("expected undoable Batch Operation, got {other:?}"),
        }

        // No-op UPDATE -> NoChanges
        let unchanged = r#"[
            {"name":"Alice","name__num":null,"amount":"10","amount__num":10.0,"status":"pending","status__num":null},
            {"name":"Bob","name__num":null,"amount":"20","amount__num":20.0,"status":"posted","status__num":null}
        ]"#;
        assert!(matches!(
            plan_sql_table_apply(
                &g,
                unchanged,
                Some(&plan.real_columns),
                &plan.shadow_columns,
                &plan.real_columns,
            )
            .unwrap(),
            SqlGridApply::NoChanges
        ));
    }

    #[test]
    fn plan_sql_table_apply_handles_delete_alter_and_select_replace() {
        let mut g = Grid::new(
            refiners_core::ColumnModel::new(vec!["name".into(), "amount".into()]).unwrap(),
        );
        g.push_row(refiners_core::Row::from_values(vec![
            CellValue::string("Alice"),
            CellValue::Number(10.0),
        ]))
        .unwrap();
        g.push_row(refiners_core::Row::from_values(vec![
            CellValue::string("Bob"),
            CellValue::Number(20.0),
        ]))
        .unwrap();
        let plan = sql_named_table_plan(
            SQL_PANEL_TABLE,
            SQL_PANEL_VIEW,
            g.column_model().names(),
        )
        .unwrap();

        // DELETE row -> ReplaceGrid with 1 row and shadow columns stripped
        let after_delete = r#"[{"name":"Bob","name__num":null,"amount":"20","amount__num":20.0}]"#;
        match plan_sql_table_apply(
            &g,
            after_delete,
            Some(&plan.real_columns),
            &plan.shadow_columns,
            &plan.real_columns,
        )
        .unwrap()
        {
            SqlGridApply::ReplaceGrid { grid, rows, cols } => {
                assert_eq!((rows, cols), (1, 2));
                assert_eq!(grid.column_model().names(), &["name", "amount"]);
                assert_eq!(grid.row(0).unwrap().get(1).unwrap().value(), &CellValue::Number(20.0));
            }
            other => panic!("expected ReplaceGrid, got {other:?}"),
        }

        // DELETE all rows -> ReplaceGrid with 0 rows and fallback schema preserved
        match plan_sql_table_apply(
            &g,
            "[]",
            Some(&plan.real_columns),
            &plan.shadow_columns,
            &plan.real_columns,
        )
        .unwrap()
        {
            SqlGridApply::ReplaceGrid { grid, rows, cols } => {
                assert_eq!((rows, cols), (0, 2));
                assert_eq!(grid.column_model().names(), &["name", "amount"]);
            }
            other => panic!("expected empty ReplaceGrid, got {other:?}"),
        }

        // ALTER TABLE ADD COLUMN -> ReplaceGrid with 3 columns
        let after_alter = r#"[
            {"name":"Alice","name__num":null,"amount":"10","amount__num":10.0,"tier":"vip"},
            {"name":"Bob","name__num":null,"amount":"20","amount__num":20.0,"tier":"std"}
        ]"#;
        match plan_sql_table_apply(
            &g,
            after_alter,
            Some(&plan.real_columns),
            &plan.shadow_columns,
            &plan.real_columns,
        )
        .unwrap()
        {
            SqlGridApply::ReplaceGrid { grid, rows, cols } => {
                assert_eq!((rows, cols), (2, 3));
                assert_eq!(grid.column_model().names(), &["name", "amount", "tier"]);
            }
            other => panic!("expected ReplaceGrid with added col, got {other:?}"),
        }

        // Apply SELECT result (no shadow stripping) -> ReplaceGrid
        let select_json = r#"[{"who":"Alice","doubled":20}]"#;
        match plan_sql_table_apply(&g, select_json, None, &BTreeSet::new(), &[]).unwrap() {
            SqlGridApply::ReplaceGrid { grid, rows, cols } => {
                assert_eq!((rows, cols), (1, 2));
                assert_eq!(grid.column_model().names(), &["who", "doubled"]);
                assert_eq!(grid.row(0).unwrap().get(1).unwrap().value(), &CellValue::Number(20.0));
            }
            other => panic!("expected ReplaceGrid from SELECT, got {other:?}"),
        }
    }

    #[test]
    fn sql_result_table_from_json_parses_and_unions_columns() {
        // Columns union across rows in first-seen order; missing keys
        // and JSON null both render as None; numbers, booleans and
        // nested arrays render as display text.
        let json = r#"[{"a": 1, "b": "x"}, {"b": null, "c": true}, {"a": [1, 2]}]"#;
        let table = sql_result_table_from_json(json).unwrap();
        assert_eq!(table.columns, vec!["a", "b", "c"]);
        assert_eq!(table.total_rows, 3);
        assert!(!table.truncated_columns);
        assert_eq!(table.rows.len(), 3);
        assert_eq!(
            table.rows[0],
            vec![Some("1".to_string()), Some("x".to_string()), None]
        );
        assert_eq!(
            table.rows[1],
            vec![None, None, Some("true".to_string())]
        );
        assert_eq!(
            table.rows[2],
            vec![Some("[1,2]".to_string()), None, None]
        );
        // An empty result is valid: no columns, no rows.
        let empty = sql_result_table_from_json("[]").unwrap();
        assert_eq!(empty.total_rows, 0);
        assert!(empty.columns.is_empty());
        assert!(empty.rows.is_empty());
    }

    #[test]
    fn sql_result_table_from_json_caps_rows_and_columns() {
        let mut payload: Vec<serde_json::Value> = Vec::new();
        for i in 0..250 {
            let mut obj = serde_json::Map::new();
            for j in 0..25 {
                obj.insert(format!("col{j}"), serde_json::json!(i * 100 + j));
            }
            payload.push(serde_json::Value::Object(obj));
        }
        let json = serde_json::to_string(&payload).unwrap();
        let table = sql_result_table_from_json(&json).unwrap();
        assert_eq!(table.total_rows, 250);
        assert_eq!(table.rows.len(), SQL_RESULT_ROW_CAP);
        assert_eq!(table.columns.len(), SQL_RESULT_COL_CAP);
        assert!(table.truncated_columns);
        // First-seen column order is preserved under the cap.
        assert_eq!(table.columns[0], "col0");
        assert_eq!(table.columns[SQL_RESULT_COL_CAP - 1], "col19");
    }

    #[test]
    fn sql_result_table_from_json_rejects_bad_payloads() {
        let over_budget = "x".repeat(MAX_SQL_RESULT_JSON_BYTES + 1);
        let err = sql_result_table_from_json(&over_budget).unwrap_err();
        assert!(err.contains("budget"), "err: {err}");
        assert!(sql_result_table_from_json("not json {{{").is_err());
        let err = sql_result_table_from_json("{}").unwrap_err();
        assert!(err.contains("row array"), "err: {err}");
    }

    #[test]
    fn import_delimited_bytes_with_progress_decodes_and_reports() {
        // windows-1252 bytes with the explicit label: decodes
        // correctly through the core's nominal bytes entry point, the
        // status suffix reports the choice, and the #4236 progress
        // callback fires.
        let bytes = b"name,city\nAndr\xE9,Z\xFCrich\n";
        let mut calls = 0;
        let mut cb = |_p: refiners_core::progress::Progress| {
            calls += 1;
        };
        let (grid, suffix) = import_delimited_bytes_with_progress(
            bytes,
            ImportFormatKind::Csv,
            &EncodingOption::Label("windows-1252".to_string()),
            Some(&mut cb),
        )
        .unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::String("André".to_string())
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::String("Zürich".to_string())
        );
        assert_eq!(suffix, " — encoding: windows-1252");
        assert!(calls > 0, "progress callback should fire");
    }

    #[test]
    fn import_delimited_bytes_with_progress_tsv_and_format_guard() {
        // TSV delimiter is honored on the byte path.
        let (grid, _) = import_delimited_bytes_with_progress(
            b"a\tb\n1\t2\n",
            ImportFormatKind::Tsv,
            &EncodingOption::Utf8,
            None,
        )
        .unwrap();
        assert_eq!(grid.column_model().len(), 2);
        assert_eq!(grid.len(), 1);
        // Non-delimited formats are rejected by the guard.
        let result = import_delimited_bytes_with_progress(
            b"a,b\n",
            ImportFormatKind::Json,
            &EncodingOption::Auto,
            None,
        );
        assert!(result.is_err());
    }

    /// Test-local helper: the visible module ids under a state, in
    /// table order.
    fn visible_module_ids(state: &PersonaState) -> Vec<&'static str> {
        MODULES
            .iter()
            .filter(|m| module_visible(m, state))
            .map(|m| m.id)
            .collect()
    }

    #[test]
    fn module_table_integrity() {
        assert_eq!(MODULES.len(), 19);
        // Unique ids.
        let mut ids = BTreeSet::new();
        for m in MODULES {
            assert!(ids.insert(m.id), "duplicate module id {}", m.id);
        }
        // Every module has at least one VALID persona, and every
        // requires entry resolves to an existing, different module.
        for m in MODULES {
            assert!(!m.personas.is_empty(), "module {} has no persona", m.id);
            for p in m.personas {
                assert!(PERSONAS.contains(p), "module {} unknown persona {p}", m.id);
            }
            for req in m.requires {
                assert!(module_by_id(req).is_some(), "module {} requires unknown {req}", m.id);
                assert_ne!(req, &m.id, "module {} requires itself", m.id);
            }
        }
        // Every persona presets at least one module.
        for p in PERSONAS {
            assert!(
                MODULES.iter().any(|m| m.personas.contains(&p)),
                "persona {p} has no modules"
            );
        }
    }

    #[test]
    fn persona_presets_resolve_curated_sets() {
        let mut state = PersonaState::default();
        // Librarian (marc-import, recon, clustering — the
        // MARC options live in the import module; profiling joined in
        // profiling module, table order after facets).
        set_active_persona(&mut state, "Librarian").unwrap();
        assert_eq!(
            visible_module_ids(&state),
            vec![
                "import",
                "facets",
                "profiling",
                "transform",
                "column-operations",
                "data-protection",
                "ai-chat",
                "clustering",
                "search",
                "sql-input",
                "recon",
                "data-extension",
                "export",
                "projects"
            ]
        );
        // Data Engineer: sql-input, show-the-code, duckdb among others.
        set_active_persona(&mut state, "Data Engineer").unwrap();
        let de = visible_module_ids(&state);
        for expected in [
            "sql-input",
            "show-code",
            "duckdb-proof",
            "sampling",
            "fetch-urls",
            "profiling",
        ] {
            assert!(de.contains(&expected), "Data Engineer missing {expected}");
        }
        // General includes sql-input;
        // Finance does not.
        set_active_persona(&mut state, "General").unwrap();
        assert!(visible_module_ids(&state).contains(&"sql-input"));
        set_active_persona(&mut state, "Finance").unwrap();
        assert!(!visible_module_ids(&state).contains(&"sql-input"));
    }

    #[test]
    fn dependency_requirements_are_additive_and_override_raw_toggles() {
        let mut state = PersonaState::default();
        set_active_persona(&mut state, "Data Engineer").unwrap();
        let visible = resolved_module_ids(&state);
        assert!(visible.contains("data-extension"));
        assert!(visible.contains("recon"));

        set_module_toggle(&mut state, "recon", false).unwrap();
        let visible = resolved_module_ids(&state);
        assert!(visible.contains("data-extension"));
        assert!(visible.contains("recon"));
        let rows = module_toggle_rows(&state);
        let recon = rows.iter().find(|row| row.id == "recon").unwrap();
        assert!(recon.checked);
        assert!(!recon.direct_checked);
        assert_eq!(recon.required_by, vec!["data-extension"]);
        let source = toggle_source_text(recon, &state.active);
        assert!(source.contains("required by data-extension"));
        assert!(source.contains("toggle override: off"), "unexpected: {source}");
        assert!(source.contains("resolved visibility: on"), "unexpected: {source}");

        set_module_toggle(&mut state, "data-extension", false).unwrap();
        let visible = resolved_module_ids(&state);
        assert!(!visible.contains("data-extension"));
        assert!(!visible.contains("recon"));
    }

    #[test]
    fn domain_personas_resolve_expected_modules() {
        let mut state = PersonaState::default();
        for persona in [
            "Geospatial",
            "Astronomer",
            "Bioinformatics",
            "Ecologist",
            "Social Scientist",
            "Archivist",
            "Historian",
            "Linguist",
            "Healthcare",
            "Logs & Telemetry",
        ] {
            set_active_persona(&mut state, persona).unwrap();
            let visible = resolved_module_ids(&state);
            assert!(visible.contains("import"), "{persona} missing import");
            assert!(visible.contains("facets"), "{persona} missing facets");
            assert!(visible.contains("profiling"), "{persona} missing profiling");
            assert!(visible.contains("data-protection"), "{persona} missing data-protection");
            assert!(visible.contains("export"), "{persona} missing export");
            assert!(!visible.contains("demo"), "{persona} should not enable demo");
        }
        set_active_persona(&mut state, "Historian").unwrap();
        let hist = resolved_module_ids(&state);
        assert!(hist.contains("sql-input"));
        assert!(hist.contains("recon"));
        assert!(hist.contains("data-extension"));
        assert!(hist.contains("sampling"));
        assert!(hist.contains("show-code"));
        assert!(hist.contains("duckdb-proof"));
        set_active_persona(&mut state, "Bioinformatics").unwrap();
        let bio = resolved_module_ids(&state);
        assert!(bio.contains("duckdb-proof"));
        assert!(bio.contains("fetch-urls"));
        assert!(bio.contains("data-extension"));
        assert!(bio.contains("recon"));

        set_active_persona(&mut state, "Geospatial").unwrap();
        let geo = resolved_module_ids(&state);
        assert!(geo.contains("sql-input"));
        assert!(geo.contains("duckdb-proof"));
        assert!(geo.contains("data-extension"));

        set_active_persona(&mut state, "Logs & Telemetry").unwrap();
        let logs = resolved_module_ids(&state);
        assert!(logs.contains("sql-input"));
        assert!(logs.contains("duckdb-proof"));
        assert!(!logs.contains("recon"));
    }

    #[test]
    fn dependency_resolution_handles_cycles_and_unknown_requirements() {
        let modules = [
            ModuleDescriptor {
                id: "a",
                name: "A",
                personas: &["General"],
                panel: PanelId::Import,
                enabled_by_default: false,
                requires: &["b"],
            },
            ModuleDescriptor {
                id: "b",
                name: "B",
                personas: &["General"],
                panel: PanelId::Facets,
                enabled_by_default: false,
                requires: &["c"],
            },
            ModuleDescriptor {
                id: "c",
                name: "C",
                personas: &["General"],
                panel: PanelId::Profiling,
                enabled_by_default: false,
                requires: &["a"],
            },
            ModuleDescriptor {
                id: "d",
                name: "D",
                personas: &["General"],
                panel: PanelId::Transform,
                enabled_by_default: false,
                requires: &["missing"],
            },
        ];
        let mut state = PersonaState::default();
        state.toggles.insert("a".to_string(), true);
        state.toggles.insert("d".to_string(), true);
        let visible = resolved_module_ids_for(&modules, &state);
        assert_eq!(visible.len(), 4);
        for id in ["a", "b", "c", "d"] {
            assert!(visible.contains(id), "missing resolved module {id}");
        }
        assert!(!visible.contains("missing"));
    }

    #[test]
    fn every_visible_module_has_its_transitive_requirements() {
        for persona in PERSONA_CHOICES {
            let mut state = PersonaState::default();
            set_active_persona(&mut state, persona).unwrap();
            let visible = resolved_module_ids(&state);
            for module in MODULES {
                if visible.contains(module.id) {
                    for required in module.requires {
                        assert!(visible.contains(required), "{persona}: {} lacks {required}", module.id);
                    }
                }
            }
        }
    }

    #[test]
    fn all_personas_have_distinct_default_module_sets() {
        let mut seen: BTreeMap<Vec<&'static str>, &'static str> = BTreeMap::new();
        for persona in PERSONAS {
            let mut state = PersonaState::default();
            set_active_persona(&mut state, persona).unwrap();
            let set: Vec<&'static str> = resolved_module_ids(&state).into_iter().collect();
            if let Some(prev) = seen.insert(set, persona) {
                panic!("persona '{persona}' duplicates default module set of '{prev}'");
            }
        }
        assert_eq!(seen.len(), PERSONAS.len());
    }

    #[test]
    fn filter_persona_choices_ranks_prefix_then_substring() {
        assert_eq!(filter_persona_choices("").len(), PERSONA_CHOICES.len());
        assert_eq!(filter_persona_choices("   ").len(), PERSONA_CHOICES.len());

        let lib = filter_persona_choices("lib");
        assert_eq!(lib, vec!["Librarian"]);

        let hist = filter_persona_choices("his");
        assert_eq!(hist, vec!["Historian"]);

        // Substring on description matches too, after any label prefix matches.
        let sql_matches = filter_persona_choices("sql");
        assert!(sql_matches.contains(&"Data Engineer"));
        assert!(sql_matches.contains(&"Logs & Telemetry"));

        // Prefix match comes before description substring match.
        let eco = filter_persona_choices("eco");
        assert_eq!(eco[0], "Ecologist");

        // No match yields empty slice.
        assert!(filter_persona_choices("zzz-nonexistent").is_empty());

        let mut p = PersonaState::default();
        set_active_persona(&mut p, "Healthcare").unwrap();
        let (enabled, total) = persona_enabled_count(&p);
        assert_eq!(total, MODULES.len());
        assert!(enabled < total);
        assert!(!resolved_module_ids(&p).contains("ai-chat"));
    }

    #[test]
    fn format_count_and_short_encoding_tag() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(12), "12");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1,000");
        assert_eq!(format_count(10_000), "10,000");
        assert_eq!(format_count(1_000_000), "1,000,000");

        assert_eq!(short_encoding_tag(""), "");
        assert_eq!(short_encoding_tag(" — detected: UTF-8 (heuristic)"), " · UTF-8");
        assert_eq!(short_encoding_tag(" — detected: UTF-16LE (BOM)"), " · UTF-16LE");
        assert_eq!(short_encoding_tag("windows-1252"), " · windows-1252");
    }

    #[test]
    fn custom_persona_shows_all_default_enabled_modules() {
        // The default fallback reproduces today's UI: every current
        // module is enabled_by_default.
        let state = PersonaState::default();
        assert_eq!(state.active, CUSTOM_PERSONA);
        assert_eq!(visible_module_ids(&state).len(), MODULES.len());
        assert_eq!(visible_panels(&state).len(), MODULES.len());
    }

    #[test]
    fn toggles_override_persona_defaults() {
        let mut state = PersonaState::default();
        // Finance does not preset sql-input; a toggle turns it on.
        set_active_persona(&mut state, "Finance").unwrap();
        assert!(!visible_module_ids(&state).contains(&"sql-input"));
        set_module_toggle(&mut state, "sql-input", true).unwrap();
        assert!(visible_module_ids(&state).contains(&"sql-input"));
        // Data Engineer presets sql-input; a toggle turns it off.
        set_active_persona(&mut state, "Data Engineer").unwrap();
        assert!(visible_module_ids(&state).contains(&"sql-input"));
        set_module_toggle(&mut state, "sql-input", false).unwrap();
        assert!(!visible_module_ids(&state).contains(&"sql-input"));
        // Validation: unknown modules and personas are rejected.
        assert!(set_module_toggle(&mut state, "no-such-module", true).is_err());
        assert!(set_active_persona(&mut state, "No Such Persona").is_err());
    }

    #[test]
    fn persona_settings_roundtrip() {
        let mut state = PersonaState::default();
        set_active_persona(&mut state, "Researcher").unwrap();
        set_module_toggle(&mut state, "sql-input", false).unwrap();
        set_module_toggle(&mut state, "recon", true).unwrap();
        // Serialize → collect into a settings map → parse back.
        let entries = persona_state_to_settings(&state);
        let settings: BTreeMap<String, String> = entries.into_iter().collect();
        assert_eq!(
            settings.get(PERSONA_SETTING_KEY).map(String::as_str),
            Some("Researcher")
        );
        assert_eq!(
            settings.get(&module_toggle_setting_key("sql-input")).map(String::as_str),
            Some("false")
        );
        let parsed = persona_state_from_settings(&settings);
        assert_eq!(parsed, state);
    }

    #[test]
    fn persona_settings_parsing_is_defensive() {
        // Untrusted OPFS input: unknown persona falls back to Custom,
        // unknown-module toggles and malformed booleans are ignored.
        let mut settings = BTreeMap::new();
        settings.insert(PERSONA_SETTING_KEY.to_string(), "No Such Persona".to_string());
        settings.insert(module_toggle_setting_key("no-such-module"), "true".to_string());
        settings.insert(module_toggle_setting_key("recon"), "not-a-bool".to_string());
        settings.insert(module_toggle_setting_key("clustering"), "false".to_string());
        let state = persona_state_from_settings(&settings);
        assert_eq!(state.active, CUSTOM_PERSONA);
        assert_eq!(state.toggles.len(), 1);
        assert_eq!(state.toggles.get("clustering"), Some(&false));
    }

    #[test]
    fn sql_panel_descriptor_matches_approved_mapping() {
        // The additive placeholder consts are folded into the table:
        // the id constant aligns with the persona mapping and
        // the descriptor carries the approved persona list.
        let module = module_by_id(SQL_PANEL_MODULE_ID).expect("sql panel module exists");
        assert_eq!(module.id, "sql-input");
        assert_eq!(
            module.personas,
            &[
                "Librarian",
                "Data Engineer",
                "General",
                "Geospatial",
                "Astronomer",
                "Bioinformatics",
                "Ecologist",
                "Social Scientist",
                "Historian",
                "Healthcare",
                "Logs & Telemetry",
            ]
        );
        assert_eq!(module.panel, PanelId::Sql);
    }

    #[test]
    fn module_toggle_rows_reflect_resolved_visibility() {
        // Default (Custom) state: every module is enabled_by_default,
        // so all rows check on with no overrides.
        let state = PersonaState::default();
        let rows = module_toggle_rows(&state);
        assert_eq!(rows.len(), MODULES.len());
        assert!(rows.iter().all(|r| r.checked));
        assert!(rows.iter().all(|r| !r.is_override));
        // Table order is preserved and ids/names come from the table.
        assert_eq!(rows[0].id, "import");
        assert_eq!(rows[0].name, "Import");
        // A named persona curates down: Finance hides sql-input.
        let mut finance = PersonaState::default();
        set_active_persona(&mut finance, "Finance").unwrap();
        let rows = module_toggle_rows(&finance);
        let sql_row = rows.iter().find(|r| r.id == "sql-input").unwrap();
        assert!(!sql_row.checked);
        assert!(!sql_row.is_override);
        let import_row = rows.iter().find(|r| r.id == "import").unwrap();
        assert!(import_row.checked);
    }

    #[test]
    fn module_toggle_rows_mark_overrides() {
        // Data Engineer presets sql-input on; a toggle override turns
        // it off and the row marks the override.
        let mut state = PersonaState::default();
        set_active_persona(&mut state, "Data Engineer").unwrap();
        set_module_toggle(&mut state, "sql-input", false).unwrap();
        let rows = module_toggle_rows(&state);
        let sql_row = rows.iter().find(|r| r.id == "sql-input").unwrap();
        assert!(!sql_row.checked);
        assert!(sql_row.is_override);
        // Untouched modules show no override even when the persona
        // default differs from Custom.
        let import_row = rows.iter().find(|r| r.id == "import").unwrap();
        assert!(import_row.checked);
        assert!(!import_row.is_override);
    }

    #[test]
    fn toggle_source_text_describes_the_source() {
        let mut state = PersonaState::default();
        set_active_persona(&mut state, "Librarian").unwrap();
        let rows = module_toggle_rows(&state);
        let import_row = rows.iter().find(|r| r.id == "import").unwrap();
        assert_eq!(
            toggle_source_text(import_row, &state.active),
            "Librarian default: on"
        );
        let sql_row = rows.iter().find(|r| r.id == "sql-input").unwrap();
        assert_eq!(
            toggle_source_text(sql_row, &state.active),
            "Librarian default: on"
        );
        // An override row reports the override, not the persona.
        set_module_toggle(&mut state, "sql-input", false).unwrap();
        let rows = module_toggle_rows(&state);
        let sql_row = rows.iter().find(|r| r.id == "sql-input").unwrap();
        assert_eq!(toggle_source_text(sql_row, &state.active), "toggle override: off");
    }

    #[test]
    fn every_persona_keeps_import_and_projects_reachable() {
        // UX guard (panel gating expansion): no preset may strand the
        // user without the Import or Projects panels. Verified against
        // the mapping itself — no UI special-casing.
        for persona in PERSONA_CHOICES {
            let mut state = PersonaState::default();
            set_active_persona(&mut state, persona).unwrap();
            let visible = visible_module_ids(&state);
            assert!(visible.contains(&"import"), "{persona} hides import");
            assert!(visible.contains(&"projects"), "{persona} hides projects");
        }
    }

    #[test]
    fn persona_panel_lists_are_complete() {
        // Full resolved panel list per persona, in table order — pins
        // the gating expansion's resolution end to end. Custom (the
        // default) shows all 19 panels: the profiling module joined in
        // with its own gate.
        let cases: [(&str, Vec<PanelId>); 7] = [
            (
                "Librarian",
                vec![
                    PanelId::Import,
                    PanelId::Facets,
                    PanelId::Profiling,
                    PanelId::Transform,
                    PanelId::ColumnOperations,
                    PanelId::Protection,
                    PanelId::Ai,
                    PanelId::Clustering,
                    PanelId::Search,
                    PanelId::Sql,
                    PanelId::Recon,
                    PanelId::DataExtension,
                    PanelId::Export,
                    PanelId::Projects,
                ],
            ),
            (
                "Government",
                vec![
                    PanelId::Import,
                    PanelId::Facets,
                    PanelId::Profiling,
                    PanelId::Transform,
                    PanelId::ColumnOperations,
                    PanelId::Protection,
                    PanelId::Ai,
                    PanelId::Clustering,
                    PanelId::Search,
                    PanelId::Export,
                    PanelId::Projects,
                    PanelId::ShowCode,
                ],
            ),
            (
                "Finance",
                vec![
                    PanelId::Import,
                    PanelId::Facets,
                    PanelId::Profiling,
                    PanelId::Transform,
                    PanelId::ColumnOperations,
                    PanelId::Protection,
                    PanelId::Ai,
                    PanelId::Clustering,
                    PanelId::Search,
                    PanelId::Export,
                    PanelId::Projects,
                ],
            ),
            (
                "Researcher",
                vec![
                    PanelId::Import,
                    PanelId::Facets,
                    PanelId::Profiling,
                    PanelId::Transform,
                    PanelId::ColumnOperations,
                    PanelId::Protection,
                    PanelId::Ai,
                    PanelId::Clustering,
                    PanelId::Search,
                    PanelId::Recon,
                    PanelId::DataExtension,
                    PanelId::FetchUrls,
                    PanelId::Sampling,
                    PanelId::Export,
                    PanelId::Projects,
                ],
            ),
            (
                "General",
                vec![
                    PanelId::Import,
                    PanelId::Facets,
                    PanelId::Profiling,
                    PanelId::Transform,
                    PanelId::ColumnOperations,
                    PanelId::Protection,
                    PanelId::Ai,
                    PanelId::Clustering,
                    PanelId::Search,
                    PanelId::Sql,
                    PanelId::Recon,
                    PanelId::Export,
                    PanelId::Projects,
                    PanelId::ShowCode,
                    PanelId::Demo,
                ],
            ),
            (
                "Data Engineer",
                vec![
                    PanelId::Import,
                    PanelId::Facets,
                    PanelId::Profiling,
                    PanelId::Transform,
                    PanelId::ColumnOperations,
                    PanelId::Protection,
                    PanelId::Ai,
                    PanelId::Clustering,
                    PanelId::Search,
                    PanelId::Sql,
                    PanelId::Recon,
                    PanelId::DataExtension,
                    PanelId::FetchUrls,
                    PanelId::Sampling,
                    PanelId::Export,
                    PanelId::Projects,
                    PanelId::ShowCode,
                    PanelId::DuckDbProof,
                ],
            ),
            (
                CUSTOM_PERSONA,
                vec![
                    PanelId::Import,
                    PanelId::Facets,
                    PanelId::Profiling,
                    PanelId::Transform,
                    PanelId::ColumnOperations,
                    PanelId::Protection,
                    PanelId::Ai,
                    PanelId::Clustering,
                    PanelId::Search,
                    PanelId::Sql,
                    PanelId::Recon,
                    PanelId::DataExtension,
                    PanelId::FetchUrls,
                    PanelId::Sampling,
                    PanelId::Export,
                    PanelId::Projects,
                    PanelId::ShowCode,
                    PanelId::DuckDbProof,
                    PanelId::Demo,
                ],
            ),
        ];
        for (persona, expected) in cases {
            let mut state = PersonaState::default();
            set_active_persona(&mut state, persona).unwrap();
            assert_eq!(visible_panels(&state), expected, "persona {persona}");
        }
    }

    #[test]
    fn profiling_module_has_its_own_gate() {
        // Profiling has its own gate separate from facets.
        // dedicated module — pin the decoupling in both directions.
        let module = module_by_id("profiling").expect("profiling module exists");
        assert_eq!(module.panel, PanelId::Profiling);
        assert_eq!(
            module.personas.len(),
            PERSONAS.len(),
            "all named personas preset profiling"
        );

        // Default (Custom): both panels visible.
        let state = PersonaState::default();
        assert!(visible_panels(&state).contains(&PanelId::Profiling));
        assert!(visible_panels(&state).contains(&PanelId::Facets));

        // Toggling profiling off hides only profiling.
        let mut state = PersonaState::default();
        set_module_toggle(&mut state, "profiling", false).unwrap();
        let visible = visible_panels(&state);
        assert!(!visible.contains(&PanelId::Profiling));
        assert!(visible.contains(&PanelId::Facets));

        // Toggling facets off hides only facets.
        let mut state = PersonaState::default();
        set_module_toggle(&mut state, "facets", false).unwrap();
        let visible = visible_panels(&state);
        assert!(!visible.contains(&PanelId::Facets));
        assert!(visible.contains(&PanelId::Profiling));

        // Librarian now includes facets too, and profiling remains
        // independently toggleable from facets.
        let mut librarian = PersonaState::default();
        set_active_persona(&mut librarian, "Librarian").unwrap();
        let visible = visible_panels(&librarian);
        assert!(visible.contains(&PanelId::Profiling));
        assert!(visible.contains(&PanelId::Facets));
    }

    #[test]
    fn preview_grel_uppercases_without_mutating_the_grid() {
        let grid = demo_grid();
        let before = grid.row(0).unwrap().get(0).unwrap().value().clone();
        let values = preview_grel(&grid, 0, "value.toUppercase()", 5).unwrap();
        // Null receivers null-propagate (row 1) and render as "null";
        // the empty string (row 2) uppercases to itself.
        let expected: Vec<String> = ["ALICE", "null", "", "BOB", "CAROL"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(values, expected);
        // Non-mutating: the preview takes &Grid and records no history.
        assert_eq!(grid.row(0).unwrap().get(0).unwrap().value(), &before);
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::Null
        );
    }

    #[test]
    fn preview_grel_respects_the_limit() {
        let grid = demo_grid();
        let values = preview_grel(&grid, 0, "value", 2).unwrap();
        assert_eq!(values.len(), 2);
        assert_eq!(values[0], "Alice");
        assert_eq!(values[1], "null");
        // A limit larger than the row count returns every row.
        let all = preview_grel(&grid, 0, "value", 99).unwrap();
        assert_eq!(all.len(), 5);
    }

    #[test]
    fn preview_grel_numeric_column() {
        let grid = demo_grid();
        let values = preview_grel(&grid, 2, "value + 1", 5).unwrap();
        let expected: Vec<String> = ["95001", "87001", "62001", "58001", "null"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(values, expected);
    }

    #[test]
    fn preview_grel_rejects_out_of_range_column() {
        let grid = demo_grid();
        let err = preview_grel(&grid, 9, "value", 5).unwrap_err();
        assert!(err.contains("out of range"), "err: {err}");
    }

    #[test]
    fn preview_grel_keep_original_swallows_row_errors() {
        // Under OnError::KeepOriginal a row-level evaluation failure
        // keeps the row's original value instead of aborting the
        // preview. rhai parses the expression per row inside the
        // eval, so even an unknown function degrades to originals
        // rather than surfacing an error.
        let grid = demo_grid();
        let values = preview_grel(&grid, 0, "nosuchfn(value)", 5).unwrap();
        assert_eq!(values[0], "Alice");
        assert_eq!(values[1], "null");
        assert_eq!(values[3], "Bob");
    }

    #[test]
    fn preview_grel_rejects_oversized_expressions() {
        // The rewriter's resource guard (expressions over 10_000
        // chars) rejects the preview regardless of the on-error
        // policy — this is the expression-content error path.
        let grid = demo_grid();
        let huge = format!("value{}", " ".repeat(20_000));
        assert!(preview_grel(&grid, 0, &huge, 5).is_err());
    }

    #[test]
    fn preview_transform_pairs_before_and_after() {
        let grid = demo_grid();
        let rows = preview_transform(&grid, 0, "value.toUppercase()", OnError::KeepOriginal, 8)
            .unwrap();
        // The whole column fits under the limit: 5 rows. Null
        // receivers null-propagate and render as "null"; empty
        // strings render as "(empty)" on both sides.
        let expected = vec![
            TransformPreviewRow {
                row: 0,
                before: "Alice".to_string(),
                after: "ALICE".to_string(),
            },
            TransformPreviewRow {
                row: 1,
                before: "null".to_string(),
                after: "null".to_string(),
            },
            TransformPreviewRow {
                row: 2,
                before: "(empty)".to_string(),
                after: "(empty)".to_string(),
            },
            TransformPreviewRow {
                row: 3,
                before: "Bob".to_string(),
                after: "BOB".to_string(),
            },
            TransformPreviewRow {
                row: 4,
                before: "Carol".to_string(),
                after: "CAROL".to_string(),
            },
        ];
        assert_eq!(rows, expected);
    }

    #[test]
    fn preview_transform_does_not_mutate_the_grid() {
        let grid = demo_grid();
        let before_first = grid.row(0).unwrap().get(0).unwrap().value().clone();
        let before_len = grid.len();
        let _ = preview_transform(&grid, 0, "value.toUppercase()", OnError::FailFast, 8).unwrap();
        assert_eq!(grid.len(), before_len);
        assert_eq!(grid.row(0).unwrap().get(0).unwrap().value(), &before_first);
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::Null
        );
    }

    #[test]
    fn preview_transform_respects_the_limit() {
        let grid = demo_grid();
        let rows = preview_transform(&grid, 0, "value", OnError::KeepOriginal, 2).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].row, 0);
        assert_eq!(rows[1].row, 1);
        // A limit larger than the row count returns every row.
        let all = preview_transform(&grid, 0, "value", OnError::KeepOriginal, 99).unwrap();
        assert_eq!(all.len(), 5);
    }

    #[test]
    fn preview_transform_rejects_out_of_range_column() {
        let grid = demo_grid();
        let err = preview_transform(&grid, 9, "value", OnError::KeepOriginal, 8).unwrap_err();
        assert!(err.contains("out of range"), "err: {err}");
    }

    #[test]
    fn preview_transform_keep_original_swallows_row_errors() {
        // Under KeepOriginal a row-level failure keeps the original
        // value, so every after equals its before.
        let grid = demo_grid();
        let rows = preview_transform(&grid, 0, "nosuchfn(value)", OnError::KeepOriginal, 8).unwrap();
        assert_eq!(rows.len(), 5);
        assert!(rows.iter().all(|r| r.before == r.after));
    }

    #[test]
    fn preview_transform_fail_fast_errors_like_apply() {
        // The preview honors the selected policy: under FailFast the
        // first bad row aborts, exactly where Apply would fail.
        let grid = demo_grid();
        let err = preview_transform(&grid, 0, "nosuchfn(value)", OnError::FailFast, 8).unwrap_err();
        assert!(err.contains("row 0"), "err: {err}");
    }

    #[test]
    fn preview_transform_store_error_labels_errors() {
        // Under StoreError the failing rows render their error message
        // on the after side while the before side keeps the original.
        let grid = demo_grid();
        let rows = preview_transform(&grid, 0, "nosuchfn(value)", OnError::StoreError, 8).unwrap();
        assert_eq!(rows[0].before, "Alice");
        assert!(
            rows[0].after.starts_with("error: "),
            "after: {}",
            rows[0].after
        );
    }

    #[test]
    fn preview_transform_numeric_column() {
        let grid = demo_grid();
        let rows = preview_transform(&grid, 2, "value + 1", OnError::KeepOriginal, 8).unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].before, "95000");
        assert_eq!(rows[0].after, "95001");
        // The null salary (row 4) keeps its null on both sides.
        assert_eq!(rows[4].before, "null");
        assert_eq!(rows[4].after, "null");
    }

    #[test]
    fn format_profile_percent_renders_compactly() {
        assert_eq!(format_profile_percent(0.0), "0%");
        assert_eq!(format_profile_percent(20.0), "20%");
        assert_eq!(format_profile_percent(100.0), "100%");
        assert_eq!(format_profile_percent(12.5), "12.5%");
        assert_eq!(format_profile_percent(100.0 / 3.0), "33.3%");
    }

    #[test]
    fn format_profile_top_values_caps_truncates_and_labels() {
        // Empty list.
        assert_eq!(format_profile_top_values(&[]), "(none)");
        // Basic pairing.
        let top = vec![
            ("Alice".to_string(), 2),
            ("Bob".to_string(), 1),
        ];
        assert_eq!(format_profile_top_values(&top), "Alice ×2, Bob ×1");
        // Capped at PROFILE_TOP_VALUES_SHOWN entries.
        let many: Vec<(String, usize)> = (0..5)
            .map(|i| (format!("v{i}"), 1))
            .collect();
        let rendered = format_profile_top_values(&many);
        assert_eq!(rendered.matches('×').count(), PROFILE_TOP_VALUES_SHOWN);
        // Empty-string values are labeled, not blank.
        let blank = vec![(String::new(), 3)];
        assert_eq!(format_profile_top_values(&blank), "(empty) ×3");
        // Long values truncate at PROFILE_VALUE_MAX_CHARS chars + ellipsis
        // (the count suffix follows the ellipsis, so it is contained, not final).
        let long = vec![("x".repeat(PROFILE_VALUE_MAX_CHARS + 10), 1)];
        let rendered = format_profile_top_values(&long);
        assert!(rendered.contains('…'), "rendered: {rendered}");
        assert_eq!(
            rendered.chars().count(),
            PROFILE_VALUE_MAX_CHARS + 1 + " ×1".chars().count()
        );
    }

    #[test]
    fn format_profile_numeric_renders_compactly() {
        let stats = NumericFacetStats {
            count: 4,
            null_count: 1,
            non_numeric_count: 0,
            min: 25.0,
            max: 35.0,
            mean: 30.25,
            buckets: Vec::new(),
        };
        assert_eq!(
            format_profile_numeric(&stats),
            "min 25 · mean 30.25 · max 35 (n=4)"
        );
        // Integral mean renders without decimals.
        let integral = NumericFacetStats {
            mean: 30.0,
            ..stats
        };
        assert_eq!(
            format_profile_numeric(&integral),
            "min 25 · mean 30 · max 35 (n=4)"
        );
    }

    #[test]
    fn profile_summary_counts_quality_issues() {
        // demo_grid: name has a null + an empty string, salary has a
        // null, dept is clean — 2 of 3 columns with issues.
        let grid = demo_grid();
        let profiles = profile_panel_data(&grid).unwrap();
        assert_eq!(profile_summary(&profiles), "3 columns · 2 with quality issues");
        assert_eq!(profile_summary(&[]), "0 columns · 0 with quality issues");
    }

    #[test]
    fn profile_panel_data_profiles_every_column() {
        let grid = demo_grid();
        let profiles = profile_panel_data(&grid).unwrap();
        assert_eq!(profiles.len(), 3);
        assert_eq!(profiles[0].name, "name");
        assert_eq!(profiles[1].name, "dept");
        assert_eq!(profiles[2].name, "salary");
        // The salary column is numeric with one null (row 4).
        let salary = &profiles[2];
        assert_eq!(salary.inferred_type, "number");
        assert_eq!(salary.null_count, 1);
        assert!(salary.numeric_stats.is_some());
        // Percent helpers agree with the counts (1 null of 5 rows).
        assert_eq!(format_profile_percent(salary.null_percent()), "20%");
        // The name column: 1 null + 1 empty of 5 rows.
        let name = &profiles[0];
        assert_eq!(name.null_count, 1);
        assert_eq!(name.empty_count, 1);
        assert_eq!(format_profile_percent(name.blank_percent()), "40%");
    }

    #[test]
    fn facet_value_selection_resolves_rendered_values() {
        let grid = demo_grid();
        // String value.
        let sel = facet_value_selection(&grid, 0, "Alice").unwrap();
        assert_eq!(
            refiners_core::transforms::matching_rows(&grid, &sel).unwrap(),
            vec![0]
        );
        // Numeric value: the rendered "95000" selects the display group
        // containing the Number cell.
        let sel = facet_value_selection(&grid, 2, "95000").unwrap();
        assert_eq!(
            refiners_core::transforms::matching_rows(&grid, &sel).unwrap(),
            vec![0]
        );
        // Stale value and out-of-range column.
        assert!(facet_value_selection(&grid, 0, "Nonexistent").is_none());
        assert!(facet_value_selection(&grid, 9, "Alice").is_none());
    }

    #[test]
    fn facet_value_selection_skips_nulls_for_empty_rendering() {
        // demo_grid column 0: row 1 is Null (renders "") and row 2 is
        // an empty string (renders ""). text_facet skips nulls, so
        // the "" facet row must select only the empty-string cell.
        let grid = demo_grid();
        let sel = facet_value_selection(&grid, 0, "").unwrap();
        assert_eq!(
            refiners_core::transforms::matching_rows(&grid, &sel).unwrap(),
            vec![2]
        );
    }

    #[test]
    fn rendered_facet_filter_and_transform_include_mixed_type_groups() {
        let columns = ColumnModel::new(vec!["facet".to_string(), "target".to_string()]).unwrap();
        let grid = Grid::with_rows(
            columns,
            vec![
                Row::from_values(vec![CellValue::number(1.0), CellValue::string("a")]),
                Row::from_values(vec![CellValue::string("1"), CellValue::string("b")]),
                Row::from_values(vec![CellValue::number(2.0), CellValue::string("c")]),
            ],
        )
        .unwrap();
        let selection = facet_value_selection(&grid, 0, "1").unwrap();
        assert_eq!(
            refiners_core::transforms::matching_rows(&grid, &selection).unwrap(),
            vec![0, 1]
        );
        let filter = facet_filter_from_rendered(&grid, 0, "1").unwrap();
        let view = GridViewState {
            filter: Some(filter.clone()),
            ..Default::default()
        };
        assert_eq!(grid_view_row_indices(&grid, &view).unwrap(), vec![0, 1]);

        let mut transformed = grid.clone();
        let mut history = History::new();
        assert_eq!(
            apply_facet_filter_transform(
                &mut transformed,
                &mut history,
                &filter,
                1,
                "value + \"!\"",
                OnError::FailFast,
            )
            .unwrap(),
            2
        );
        assert_eq!(
            transformed.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("a!")
        );
        assert_eq!(
            transformed.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::string("b!")
        );
        assert_eq!(
            transformed.row(2).unwrap().get(1).unwrap().value(),
            &CellValue::string("c")
        );
        assert_eq!(history.len(), 1);
        assert!(history.undo(&mut transformed));
        assert_eq!(transformed, grid);
    }

    #[test]
    fn grid_view_indices_preserve_original_rows_and_stable_sort() {
        let grid = demo_grid();
        let original = grid.clone();
        let filter = facet_filter_from_rendered(&grid, 1, "Sales").unwrap();
        let view = GridViewState {
            filter: Some(filter),
            sort: Some(refiners_core::SortKey::desc(0)),
            ..Default::default()
        };
        assert_eq!(grid_view_row_indices(&grid, &view).unwrap(), vec![3, 2]);
        assert_eq!(grid, original);

        let unfiltered = GridViewState {
            filter: None,
            sort: Some(refiners_core::SortKey::asc(2)),
            ..Default::default()
        };
        assert_eq!(
            grid_view_row_indices(&grid, &unfiltered).unwrap(),
            vec![3, 2, 1, 0, 4]
        );
    }

    #[test]
    fn grid_view_page_clamps_boundaries_and_preserves_indices() {
        let columns = ColumnModel::new(vec![
            "n".to_string(),
            "facet".to_string(),
            "value".to_string(),
        ])
        .unwrap();
        let rows = (0..455)
            .map(|i| {
                Row::from_values(vec![
                    CellValue::number(i as f64),
                    CellValue::string("x"),
                    CellValue::number(i as f64),
                ])
            })
            .collect();
        let grid = Grid::with_rows(columns.clone(), rows).unwrap();
        let first = grid_view_page(
            &grid,
            &GridViewState {
                page_size: 200,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(first.page, 0);
        assert_eq!(first.page_count, 3);
        assert_eq!(first.total_rows, 455);
        assert_eq!(first.rows.len(), 200);
        assert_eq!(first.rows[0], 0);
        assert_eq!(first.rows[199], 199);

        let last = grid_view_page(
            &grid,
            &GridViewState {
                page: 99,
                page_size: 200,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(last.page, 2);
        assert_eq!(last.rows.len(), 55);
        assert_eq!(last.rows[0], 400);
        assert_eq!(last.rows[54], 454);

        // Previous/Next handlers start from this clamped rendered page,
        // not the stale stored value 99.
        let previous = grid_view_page(
            &grid,
            &GridViewState {
                page: last.page.saturating_sub(1),
                page_size: 200,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(previous.page, 1);
        assert_eq!(previous.rows.len(), 200);
        assert_eq!(previous.rows[0], 200);

        let empty = Grid::with_rows(columns, Vec::new()).unwrap();
        let empty_page = grid_view_page(&empty, &GridViewState::default()).unwrap();
        assert_eq!(empty_page.page, 0);
        assert_eq!(empty_page.page_count, 0);
        assert_eq!(empty_page.total_rows, 0);
        assert!(empty_page.rows.is_empty());
    }

    #[test]
    fn facet_filter_preview_uses_original_row_indices() {
        let grid = demo_grid();
        let filter = facet_filter_from_rendered(&grid, 1, "Sales").unwrap();
        let rows = preview_facet_filter_transform(
            &grid,
            &filter,
            0,
            "value.toUppercase()",
            OnError::FailFast,
            8,
        )
        .unwrap();
        assert_eq!(rows.iter().map(|row| row.row).collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!(rows[1].before, "Bob");
        assert_eq!(rows[1].after, "BOB");
    }

    #[test]
    fn direct_cell_edit_preserves_null_empty_and_history_semantics() {
        let mut grid = demo_grid();
        let mut history = History::new();
        assert!(!apply_cell_edit_text(&mut grid, &mut history, 1, 0, "").unwrap());
        assert!(!apply_cell_edit_text(&mut grid, &mut history, 2, 0, "").unwrap());
        assert!(!history.can_undo());

        assert!(apply_cell_edit_text(&mut grid, &mut history, 3, 0, "Robert").unwrap());
        assert_eq!(
            grid.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::string("Robert")
        );
        assert_eq!(history.len(), 1);
        assert!(history.undo(&mut grid));
        assert_eq!(
            grid.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::string("Bob")
        );
        assert!(history.redo(&mut grid));
        assert_eq!(
            grid.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::string("Robert")
        );

        assert!(apply_cell_edit_text(&mut grid, &mut history, 3, 0, "").unwrap());
        assert_eq!(grid.row(3).unwrap().get(0).unwrap().value(), &CellValue::Null);
    }

    #[test]
    fn presentation_modes_share_filter_transform_and_history() {
        let original = demo_grid();
        let mut results = Vec::new();
        for mode in PresentationMode::ALL {
            let mut grid = original.clone();
            let mut history = History::new();
            let filter = facet_filter_from_rendered(&grid, 1, "Sales").unwrap();
            let changed = match mode {
                PresentationMode::OpenRefine | PresentationMode::Modular => {
                    apply_facet_filter_transform(
                        &mut grid,
                        &mut history,
                        &filter,
                        0,
                        "value.toUppercase()",
                        OnError::FailFast,
                    )
                }
            }
            .unwrap();
            assert_eq!(changed, 1);
            assert_eq!(history.len(), 1);
            let applied_grid = grid.clone();
            let applied_history = history.clone();
            assert!(history.undo(&mut grid));
            assert_eq!(grid, original);
            assert!(history.redo(&mut grid));
            assert_eq!(grid, applied_grid);
            assert_eq!(history, applied_history);
            results.push((grid, history));
        }
        assert_eq!(results[0], results[1]);
    }

    #[test]
    fn apply_facet_value_transform_edits_matching_rows_only() {
        let mut grid = demo_grid();
        let mut history = History::new();
        let n = apply_facet_value_transform(
            &mut grid,
            &mut history,
            0,
            "Alice",
            0,
            "value.toUppercase()",
            OnError::FailFast,
        )
        .unwrap();
        assert_eq!(n, 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("ALICE")
        );
        // Other rows untouched.
        assert_eq!(
            grid.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::string("Bob")
        );
        // One undoable history entry — the existing undo path.
        assert!(history.can_undo());
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
    }

    #[test]
    fn apply_facet_value_transform_cross_column() {
        let mut grid = demo_grid();
        let mut history = History::new();
        // Facet on dept, edit name: the Sales rows are 2 and 3;
        // row 2's name is "" (no-op under toUppercase), row 3's
        // "Bob" changes — exactly one cell changes.
        let n = apply_facet_value_transform(
            &mut grid,
            &mut history,
            1,
            "Sales",
            0,
            "value.toUppercase()",
            OnError::FailFast,
        )
        .unwrap();
        assert_eq!(n, 1);
        assert_eq!(
            grid.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::string("BOB")
        );
        // Untouched rows keep their values.
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
    }

    #[test]
    fn apply_facet_value_transform_noop_records_nothing() {
        let mut grid = demo_grid();
        let mut history = History::new();
        // Identity expression: every result equals the current value.
        let n = apply_facet_value_transform(
            &mut grid, &mut history, 1, "Sales", 0, "value", OnError::FailFast,
        )
        .unwrap();
        assert_eq!(n, 0);
        assert!(!history.can_undo());
    }

    #[test]
    fn records_matching_and_sorting_keep_complete_records_contiguous() {
        let grid = records_fixture();
        let continuation_only = refiners_core::transforms::FacetSelection::Rendered {
            col: 2,
            rendered: "a1".to_string(),
        };
        assert_eq!(
            matching_view_rows(&grid, &continuation_only).unwrap(),
            vec![2, 3]
        );
        let missing = refiners_core::transforms::FacetSelection::Rendered {
            col: 1,
            rendered: "missing".to_string(),
        };
        assert!(matching_view_rows(&grid, &missing).unwrap().is_empty());

        let filter = facet_filter_from_rendered(&grid, 1, "same").unwrap();
        let view = GridViewState {
            filter: Some(filter),
            sort: Some(refiners_core::SortKey::asc(0)),
            ..Default::default()
        };
        let original = grid.clone();
        assert_eq!(
            grid_view_row_indices(&grid, &view).unwrap(),
            vec![2, 3, 0, 1]
        );
        assert_eq!(grid, original, "view computation must not mutate the project");

        let mut rows_grid = original;
        rows_grid.set_mode(GridMode::Rows);
        assert_eq!(
            grid_view_row_indices(&rows_grid, &view).unwrap(),
            vec![3, 0],
            "Rows mode retains the original flat matching and sorting"
        );
    }

    #[test]
    fn records_preview_apply_and_facet_edit_share_expanded_rows() {
        let grid = records_fixture();
        let filter = facet_filter_from_rendered(&grid, 1, "same").unwrap();
        let preview = preview_facet_filter_transform(
            &grid,
            &filter,
            2,
            "value.toUppercase()",
            OnError::FailFast,
            8,
        )
        .unwrap();
        assert_eq!(
            preview.iter().map(|row| row.row).collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );

        let mut filtered = grid.clone();
        let mut filtered_history = History::new();
        assert_eq!(
            apply_facet_filter_transform(
                &mut filtered,
                &mut filtered_history,
                &filter,
                2,
                "value.toUppercase()",
                OnError::FailFast,
            )
            .unwrap(),
            4
        );
        assert_eq!(filtered_history.len(), 1);

        let mut clicked = grid.clone();
        let mut clicked_history = History::new();
        assert_eq!(
            apply_facet_value_transform(
                &mut clicked,
                &mut clicked_history,
                1,
                "same",
                2,
                "value.toUppercase()",
                OnError::FailFast,
            )
            .unwrap(),
            4
        );
        assert_eq!(clicked_history.len(), 1);
        assert_eq!(filtered, clicked);
        for row in 0..4 {
            assert_eq!(
                filtered.row(row).unwrap().get(2).unwrap().value(),
                &CellValue::string(match row {
                    0 => "B0",
                    1 => "B1",
                    2 => "A0",
                    _ => "A1",
                })
            );
        }
        assert_eq!(
            filtered.row(4).unwrap().get(2).unwrap().value(),
            &CellValue::string("c0")
        );
        assert_eq!(
            filtered.row(5).unwrap().get(2).unwrap().value(),
            &CellValue::string("c1")
        );
        assert_eq!(filtered.mode(), GridMode::Records);
        assert!(filtered_history.undo(&mut filtered));
        assert_eq!(filtered, grid);
        assert!(clicked_history.undo(&mut clicked));
        assert_eq!(clicked, grid);
    }

    #[test]
    fn apply_facet_value_transform_surfaces_errors() {
        let mut grid = demo_grid();
        let mut history = History::new();
        // Stale facet value.
        let err = apply_facet_value_transform(
            &mut grid,
            &mut history,
            0,
            "Nonexistent",
            0,
            "value",
            OnError::FailFast,
        )
        .unwrap_err();
        assert!(err.contains("stale"), "err: {err}");
        // Out-of-range target column.
        let err = apply_facet_value_transform(
            &mut grid, &mut history, 0, "Alice", 9, "value", OnError::FailFast,
        )
        .unwrap_err();
        assert!(err.contains("out of range"), "err: {err}");
        // Failing expression under fail-fast leaves the grid
        // untouched and records nothing.
        let err = apply_facet_value_transform(
            &mut grid,
            &mut history,
            0,
            "Alice",
            0,
            "nosuchfn(value)",
            OnError::FailFast,
        )
        .unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert!(!history.can_undo());
    }

    #[test]
    fn ndjson_ttl_and_fixed_width_detect_and_import() {
        assert_eq!(detect_format("api_logs.ndjson", ""), ImportFormatKind::Ndjson);
        assert_eq!(detect_format("events.jsonl", ""), ImportFormatKind::Ndjson);
        assert_eq!(detect_format("links.ttl", ""), ImportFormatKind::RdfTurtle);
        assert_eq!(detect_format("dump.fwf", ""), ImportFormatKind::FixedWidth);

        let fwf = "ID    NAME          CITY\n001   Alice Rivera  Austin\n002   Ben Chen      Seattle\n";
        assert_eq!(detect_format("audit.txt", fwf), ImportFormatKind::FixedWidth);
        let fw_grid = import_text(fwf, ImportFormatKind::FixedWidth).unwrap();
        assert!(fw_grid.len() >= 2 && fw_grid.column_model().len() >= 3);

        let nd = "{\"id\":\"1\",\"svc\":\"auth\"}\n{\"id\":\"2\",\"svc\":\"api\"}\n";
        let nd_grid = import_text(nd, ImportFormatKind::Ndjson).unwrap();
        assert_eq!(nd_grid.len(), 2);
        assert_eq!(nd_grid.column_model().len(), 2);

        let ttl = "@prefix dc: <http://purl.org/dc/terms/> .\n<http://example.org/b1> dc:title \"Pride\" .\n<http://example.org/b2> dc:title \"Emma\" .\n";
        let ttl_grid = import_text(ttl, ImportFormatKind::RdfTurtle).unwrap();
        assert_eq!(ttl_grid.len(), 2);

        assert_eq!(detect_format("dump.sql", ""), ImportFormatKind::Sql);
        let sql = "CREATE TABLE items (id INTEGER, name TEXT);\nINSERT INTO items VALUES (1, 'Alpha'), (2, 'Beta');\n";
        let sql_grid = import_text(sql, ImportFormatKind::Sql).unwrap();
        assert_eq!(sql_grid.len(), 2);
        assert_eq!(sql_grid.column_model().len(), 2);
    }

    #[test]
    fn core_cleaning_modules_enabled_for_all_six_personas() {
        for id in ["facets", "profiling", "transform", "column-operations", "clustering", "search", "import", "export"] {
            let m = module_by_id(id).unwrap();
            for p in ["Librarian", "Government", "Finance", "Researcher", "General", "Data Engineer"] {
                assert!(m.personas.contains(&p), "module {id} missing persona {p}");
            }
        }
    }

    #[test]
    fn ai_json_parser_handles_fenced_and_bare_and_rejects_placeholders() {
        let qwen = "```json\n{\"op\":\"sql\",\"expr\":\"SELECT * FROM refine_sql_named WHERE amount < 0\",\"note\":\"filter credit memos\"}\n```";
        let parsed = parse_ai_suggestion(qwen).unwrap();
        assert_eq!(parsed.op, "sql");
        assert!(parsed.expr.contains("refine_sql_named"));

        let bare = "{\"op\":\"grel\",\"expr\":\"value.trim().toTitlecase()\",\"note\":\"clean names\"}";
        let parsed2 = parse_ai_suggestion(bare).unwrap();
        assert_eq!(parsed2.op, "grel");

        let bad_op = "{\"op\":\"grel|sql|cluster|protect\",\"expr\":\"trim(x)\",\"note\":\"<=12 words\"}";
        assert!(parse_ai_suggestion(bad_op).is_err());
    }

    #[test]
    fn built_in_sample_datasets_import_cleanly() {
        for s in SAMPLE_DATASETS {
            let g = import_text(s.csv, ImportFormatKind::Csv).unwrap();
            assert!(g.len() >= 4, "sample {} should have rows", s.id);
        }
    }

    #[test]
    fn row_star_and_flag_toggle_and_grel_ref_present() {
        let mut g = demo_grid();
        assert_eq!(toggle_row_star(&mut g, 0), Some(true));
        assert!(g.row(0).unwrap().starred());
        assert_eq!(toggle_row_star(&mut g, 0), Some(false));
        assert_eq!(toggle_row_flag(&mut g, 1), Some(true));
        assert!(g.row(1).unwrap().flagged());
        assert_eq!(toggle_row_star(&mut g, 999), None);
        assert!(grel_reference_text().contains("GREL"));
        assert!(!ImportFormatKind::Spreadsheet.label().contains("not supported"));
        assert!(!ImportFormatKind::Archive.label().contains("not supported"));
    }

    #[test]
    fn revert_history_to_walks_undo_and_redo_and_clamps() {
        let mut grid = demo_grid();
        let mut history = History::new();
        remove_column_at(&mut grid, &mut history, 2).unwrap();
        let after_one = grid.clone();
        remove_column_at(&mut grid, &mut history, 1).unwrap();
        assert_eq!(history.past().len(), 2);

        let (changed, msg) = revert_history_to(&mut grid, &mut history, 2);
        assert!(!changed);
        assert!(msg.contains("already"));

        let (changed, _) = revert_history_to(&mut grid, &mut history, 0);
        assert!(changed);
        assert_eq!(history.past().len(), 0);
        assert_eq!(history.future().len(), 2);
        assert_eq!(col_names(&grid), vec!["name", "dept", "salary"]);

        let (changed, _) = revert_history_to(&mut grid, &mut history, 1);
        assert!(changed);
        assert_eq!(history.past().len(), 1);
        assert_eq!(history.future().len(), 1);
        assert_eq!(grid, after_one);

        let (changed, _) = revert_history_to(&mut grid, &mut history, 99);
        assert!(changed);
        assert_eq!(history.past().len(), 2);
        assert_eq!(history.future().len(), 0);
        assert_eq!(col_names(&grid), vec!["name"]);
    }

    #[test]
    fn grid_view_multi_key_sort_stack_breaks_ties() {
        let columns = ColumnModel::new(vec!["dept".to_string(), "score".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("B"), CellValue::number(10.0)]),
            Row::from_values(vec![CellValue::string("A"), CellValue::number(20.0)]),
            Row::from_values(vec![CellValue::string("A"), CellValue::number(5.0)]),
            Row::from_values(vec![CellValue::string("B"), CellValue::number(30.0)]),
        ];
        let grid = Grid::with_rows(columns, rows).unwrap();

        let mut view = GridViewState::default();
        assert!(!view.has_any_sort());
        assert!(view.push_sort_key(refiners_core::SortKey::asc(0)));
        assert!(!view.push_sort_key(refiners_core::SortKey::desc(0)));
        assert!(view.push_sort_key(refiners_core::SortKey::desc(1)));
        assert!(view.has_any_sort());
        assert_eq!(
            grid_view_row_indices(&grid, &view).unwrap(),
            vec![1, 2, 3, 0]
        );

        assert!(view.toggle_sort_direction(1));
        assert_eq!(
            grid_view_row_indices(&grid, &view).unwrap(),
            vec![2, 1, 0, 3]
        );

        assert!(view.remove_sort_key(0));
        assert_eq!(view.sort, Some(refiners_core::SortKey::asc(1)));
        assert!(view.extra_sorts.is_empty());

        view.clear_sort();
        assert!(!view.has_any_sort());
    }

    #[test]
    fn remove_columns_at_removes_batch_and_undoes_as_one() {
        let mut grid = demo_grid();
        let mut history = History::new();
        assert!(remove_columns_at(&mut grid, &mut history, &[]).is_err());
        assert!(remove_columns_at(&mut grid, &mut history, &[0, 1, 2]).is_err());
        assert_eq!(remove_columns_at(&mut grid, &mut history, &[0, 2]).unwrap(), 2);
        assert_eq!(col_names(&grid), vec!["dept"]);
        assert_eq!(history.len(), 1);
        assert_eq!(undo(&mut grid, &mut history), "undid last operation");
        assert_eq!(col_names(&grid), vec!["name", "dept", "salary"]);
    }

    #[test]
    fn parquet_import_format_detects_and_routes_cleanly() {
        assert_eq!(detect_format("events.parquet", ""), ImportFormatKind::Parquet);
        assert_eq!(
            import_textarea_text(ImportFormatKind::Parquet, b"PAR1"),
            None
        );
        assert!(import_text("PAR1", ImportFormatKind::Parquet).is_err());
        let cfg = ImportConfig {
            format: ImportFormatKind::Parquet,
            ..Default::default()
        };
        assert!(parse_configured_import(&cfg, "", b"PAR1", "events.parquet", None).is_err());
        assert!(import_config_route_hint(&cfg, 16, true, false).contains("read_parquet"));
        assert!(import_config_route_hint(&cfg, 16, false, false).contains("unavailable"));
    }

    // Detects PC-Axis, Wikitext, and Zstd extensions plus wikitext table prefix.
    #[test]
    fn detect_fmt_pc_axis_wiki_zst() {
        assert_eq!(detect_format("stats.px", ""), ImportFormatKind::PcAxis);
        assert_eq!(detect_format("tbl.wiki", ""), ImportFormatKind::Wikitext);
        assert_eq!(detect_format("tbl.wikitext", ""), ImportFormatKind::Wikitext);
        assert_eq!(detect_format("notes.txt", "{| class=\"wikitable\"\n|}"), ImportFormatKind::Wikitext);
        assert_eq!(detect_format("a.csv.zst", ""), ImportFormatKind::Zstd);
        assert_eq!(detect_format("a.tar.zst", ""), ImportFormatKind::Zstd);
        assert_eq!(detect_format("a.tzst", ""), ImportFormatKind::Zstd);
        assert_eq!(zst_inner_name("events.tsv.zst"), "events.tsv");
        assert_eq!(zst_inner_name("blob.zst"), "data.csv");
        assert_eq!(import_textarea_text(ImportFormatKind::Zstd, b"\x28\xb5\x2f\xfd"), None);
    }

    // Parses PC-Axis cube text and MediaWiki wikitext table through import_text.
    #[test]
    fn imp_pc_axis_and_wikitext_ok() {
        let px = concat!(
            "STUB=\"region\";\n",
            "HEADING=\"year\";\n",
            "VALUES(\"region\")=\"North\",\"South\";\n",
            "VALUES(\"year\")=\"2024\",\"2025\";\n",
            "DATA=10 20 30 40;\n",
        );
        let px_grid = import_text(px, ImportFormatKind::PcAxis).unwrap();
        assert_eq!(px_grid.len(), 2);
        assert_eq!(col_names(&px_grid), vec!["region", "2024", "2025"]);

        let wt = "{| class=\"wikitable\"\n! Name !! Role\n|-\n| Alice || Eng\n|-\n| Bob || Ops\n|}\n";
        let wt_grid = import_text(wt, ImportFormatKind::Wikitext).unwrap();
        assert_eq!(wt_grid.len(), 2);
        assert_eq!(col_names(&wt_grid), vec!["Name", "Role"]);
    }

    // Parses raw-block zstd CSV via parse_configured_import using inner name.
    #[test]
    fn imp_zst_csv_round_trip() {
        let csv = b"name,city\nAlice,Austin\nBob,Denver\n";
        let mut frame = vec![0x28u8, 0xb5, 0x2f, 0xfd, 0x00, 0x50];
        let hdr = ((csv.len() as u32) << 3) | 1;
        frame.extend_from_slice(&hdr.to_le_bytes()[..3]);
        frame.extend_from_slice(csv);
        let cfg = ImportConfig {
            format: ImportFormatKind::Zstd,
            ..Default::default()
        };
        let imp = parse_configured_import(&cfg, "", &frame, "people.csv.zst", None).unwrap();
        assert_eq!(imp.grid.len(), 2);
        assert_eq!(col_names(&imp.grid), vec!["name", "city"]);
        assert!(import_text("raw", ImportFormatKind::Zstd).is_err());
    }

    // Verifies all 17 persona choices have concise single-line descriptions.
    #[test]
    fn persona_short_desc_all_17() {
        assert_eq!(PERSONA_CHOICES.len(), 17);
        for name in PERSONA_CHOICES {
            let txt = persona_short_desc(name);
            assert!(!txt.is_empty(), "empty desc for {name}");
            assert!(!txt.contains('\n'), "multiline desc for {name}");
            assert!(txt.len() <= 48, "desc too long for {name}: {txt}");
        }
    }

    // Validates creating, replacing, and applying a session custom persona.
    #[test]
    fn custom_persona_add_and_apply() {
        let mut list = Vec::new();
        assert!(add_custom_persona(&mut list, "  ", BTreeMap::new()).is_err());
        assert!(add_custom_persona(&mut list, "Librarian", BTreeMap::new()).is_err());
        let mut toggles = BTreeMap::new();
        toggles.insert("ai-chat".to_string(), false);
        let lbl = add_custom_persona(&mut list, "  Audit  ", toggles.clone()).unwrap();
        assert_eq!(lbl, "Audit");
        assert_eq!(list.len(), 1);
        let mut p_state = PersonaState::default();
        apply_custom_persona(&mut p_state, &list[0]);
        assert_eq!(p_state.active, CUSTOM_PERSONA);
        assert_eq!(p_state.toggles.get("ai-chat"), Some(&false));
    }

    // Validates cross registry checks and cross() column transform lookups.
    #[test]
    fn cross_reg_validates_and_looks_up() {
        let books_cm = ColumnModel::new(vec!["author_id".into(), "title".into()]).unwrap();
        let books = Grid::with_rows(
            books_cm,
            vec![
                Row::from_values(vec![CellValue::number(1.0), CellValue::string("B1")]),
                Row::from_values(vec![CellValue::number(2.0), CellValue::string("B2")]),
                Row::from_values(vec![CellValue::number(99.0), CellValue::string("B3")]),
            ],
        )
        .unwrap();
        let authors_cm = ColumnModel::new(vec!["id".into(), "name".into()]).unwrap();
        let authors = Grid::with_rows(
            authors_cm,
            vec![
                Row::from_values(vec![CellValue::number(1.0), CellValue::string("Ada")]),
                Row::from_values(vec![CellValue::number(2.0), CellValue::string("Grace")]),
            ],
        )
        .unwrap();
        assert!(build_cross_registry(&[("  ", &authors)]).is_err());
        assert!(build_cross_registry(&[("Authors", &authors), (" Authors ", &books)]).is_err());

        let reg = build_cross_registry(&[("Authors", &authors)]).unwrap();
        let opts = TransformOptions::default();
        let out = transform_col_with_cross(
            &books,
            0,
            "forEach(cross(value, \"Authors\", \"id\"), r, r.cells[\"name\"]).join(\",\")",
            &opts,
            &reg,
        )
        .unwrap();
        assert_eq!(
            out,
            vec![
                CellValue::string("Ada"),
                CellValue::string("Grace"),
                CellValue::string(""),
            ]
        );
        assert!(transform_col_with_cross(&books, 5, "value", &opts, &reg).is_err());
    }

    // Verifies cross preview preserves full record context and on-error modes.
    #[test]
    fn cross_prv_rec_and_err_policies() {
        let cm = ColumnModel::new(vec!["key".into(), "tag".into()]).unwrap();
        let grid = Grid::with_rows(
            cm,
            vec![
                Row::from_values(vec![CellValue::string("k1"), CellValue::string("a")]),
                Row::from_values(vec![CellValue::Null, CellValue::string("b")]),
                Row::from_values(vec![CellValue::Null, CellValue::string("c")]),
                Row::from_values(vec![CellValue::string("k2"), CellValue::string("d")]),
            ],
        )
        .unwrap();
        let ref_cm = ColumnModel::new(vec!["k".into(), "lbl".into()]).unwrap();
        let ref_grid = Grid::with_rows(
            ref_cm,
            vec![Row::from_values(vec![
                CellValue::string("k1"),
                CellValue::string("one"),
            ])],
        )
        .unwrap();
        let reg = build_cross_registry(&[("Ref", &ref_grid)]).unwrap();

        // Limit = 2 stops inside record 0 (rows 0..=2); full record cells stay visible.
        let rec_prv = preview_col_with_cross(
            &grid,
            1,
            "row.record.cells[\"tag\"].join(\"|\")",
            OnError::FailFast,
            2,
            &reg,
        )
        .unwrap();
        assert_eq!(rec_prv.len(), 2);
        assert_eq!(rec_prv[0].after, "a|b|c");
        assert_eq!(rec_prv[1].after, "a|b|c");

        let idx_prv =
            preview_col_with_cross(&grid, 0, "row.recordIndex", OnError::FailFast, 4, &reg)
                .unwrap();
        assert_eq!(idx_prv[0].after, "0");
        assert_eq!(idx_prv[2].after, "0");
        assert_eq!(idx_prv[3].after, "1");

        // Cross lookup preview with non-matching key and error policies.
        let x_prv = preview_col_with_cross(
            &grid,
            0,
            "cross(value, \"Ref\", \"k\")[0].cells[\"lbl\"]",
            OnError::KeepOriginal,
            1,
            &reg,
        )
        .unwrap();
        assert_eq!(x_prv[0].before, "k1");
        assert_eq!(x_prv[0].after, "one");

        assert!(preview_col_with_cross(&grid, 0, "nosuchfn()", OnError::FailFast, 2, &reg).is_err());
        let keep = preview_col_with_cross(&grid, 0, "nosuchfn()", OnError::KeepOriginal, 2, &reg)
            .unwrap();
        assert_eq!(keep[0].after, "k1");
        let err_store =
            preview_col_with_cross(&grid, 0, "nosuchfn()", OnError::StoreError, 2, &reg).unwrap();
        assert!(err_store[0].after.starts_with("error: "));
        let blank = preview_col_with_cross(&grid, 0, "nosuchfn()", OnError::StoreBlank, 2, &reg)
            .unwrap();
        assert_eq!(blank[0].after, "null");
        assert!(preview_col_with_cross(&grid, 9, "value", OnError::FailFast, 2, &reg).is_err());
        assert!(preview_col_with_cross(&grid, 0, "value", OnError::FailFast, 0, &reg)
            .unwrap()
            .is_empty());
    }

    // Replaces all identical cells in one undoable MassEdit keeping recon data.
    #[test]
    fn apply_ident_edit_undo_redo() {
        let mut grid = demo_grid();
        let mut hist = History::new();
        let recon = Recon::new("svc");
        grid.row_mut(1)
            .unwrap()
            .get_mut(1)
            .unwrap()
            .set_recon(Some(recon.clone()));

        assert_eq!(
            apply_identical_cell_edit(
                &mut grid,
                &mut hist,
                1,
                &CellValue::string("Engineering"),
                CellValue::string("Engineering"),
            )
            .unwrap(),
            0
        );
        assert!(hist.past().is_empty());
        assert_eq!(
            apply_identical_cell_edit(
                &mut grid,
                &mut hist,
                1,
                &CellValue::string("NoMatch"),
                CellValue::string("Other"),
            )
            .unwrap(),
            0
        );
        assert!(hist.past().is_empty());
        assert!(apply_identical_cell_edit(
            &mut grid,
            &mut hist,
            9,
            &CellValue::Null,
            CellValue::string("x"),
        )
        .is_err());

        let changed = apply_identical_cell_edit(
            &mut grid,
            &mut hist,
            1,
            &CellValue::string("Engineering"),
            CellValue::string("R&D"),
        )
        .unwrap();
        assert_eq!(changed, 2);
        assert_eq!(hist.past().len(), 1);
        assert!(matches!(hist.past()[0], Operation::MassEdit { col: 1, .. }));
        assert_eq!(grid.row(0).unwrap().get(1).unwrap().value(), &CellValue::string("R&D"));
        assert_eq!(grid.row(1).unwrap().get(1).unwrap().value(), &CellValue::string("R&D"));
        assert_eq!(grid.row(2).unwrap().get(1).unwrap().value(), &CellValue::string("Sales"));
        assert!(grid.row(1).unwrap().get(1).unwrap().recon().is_none());

        assert!(hist.undo(&mut grid));
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("Engineering")
        );
        assert_eq!(
            grid.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::string("Engineering")
        );
        assert_eq!(grid.row(1).unwrap().get(1).unwrap().recon(), Some(&recon));

        assert!(hist.redo(&mut grid));
        assert_eq!(grid.row(0).unwrap().get(1).unwrap().value(), &CellValue::string("R&D"));
        assert_eq!(grid.row(1).unwrap().get(1).unwrap().value(), &CellValue::string("R&D"));
    }
}
