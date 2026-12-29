//! Facet export: the facet values and statistics of one column as
//! CSV or JSON (upstream feature request #560 — "export facets").
//!
//! Both exporters cover the five facet kinds refiners-core computes for
//! a column, in one document:
//!
//! * **text** — the value/count pairs of [`refiners_core::text_facet`]
//!   (sorted by count descending, then value ascending);
//! * **numeric** — the [`refiners_core::NumericFacetStats`] of
//!   [`refiners_core::numeric_facet`] (count, null/non-numeric counts,
//!   min/max/mean, histogram buckets);
//! * **judgment** — the [`refiners_core::JudgmentFacetStats`] of
//!   [`refiners_core::judgment_facet`] (cells per recon judgment state);
//! * **best_score** — the [`refiners_core::NumericFacetStats`] of
//!   [`refiners_core::best_score_facet`] (statistics over each cell's
//!   best recon candidate score);
//! * **boolean** — true, false, null and other-value counts from
//!   [`refiners_core::facet::boolean_facet`].
//!
//! Facets that do not apply to the column still appear, with empty
//! statistics (e.g. the numeric facet of an all-string column reports
//! `count = 0` and undefined min/max/mean), so the document shape is
//! stable regardless of the column's contents.
//!
//! # CSV shape
//!
//! A tidy three-column document with the fixed header
//! `facet,key,value`: one row per text-facet value (`text,<value>,
//! <count>`), one row per numeric statistic (`numeric,count,<n>`,
//! `numeric,min,<v>`, …, plus one `numeric,bucket [lo, hi),<count>`
//! row per histogram bucket), one row per judgment state
//! (`judgment,matched,<n>`, …), and the same statistic rows again
//! under the `best_score` facet name. Text facet values are
//! formula-neutralized like the CSV exporter's string cells (a leading
//! `=`, `+`, `-` or `@` gets a single-quote prefix) so the output is
//! safe to open in a spreadsheet. Undefined statistics (min/max/mean
//! when `count = 0`) render as empty fields.
//!
//! # JSON shape
//!
//! ```json
//! {
//!   "column": "name",
//!   "text": [{"value": "Alice", "raw": "Alice", "count": 2}],
//!   "numeric": {"count": 3, "null_count": 1, "non_numeric_count": 0,
//!               "min": 1.0, "max": 5.0, "mean": 3.0,
//!               "buckets": [{"lo": 1.0, "hi": 2.0, "count": 1}]},
//!   "judgment": {"no_recon": 4, "none": 0, "matched": 1,
//!                "new": 0, "error": 0},
//!   "best_score": { "…": "same shape as numeric" },
//!   "boolean": {"true": 1, "false": 0, "null": 0, "other": 3}
//! }
//! ```
//!
//! `value` is the display text (the custom label when a label overlay
//! is applied via [`export_facets_json_with_labels`], otherwise the raw
//! value); `raw` is always the raw facet value, so consumers keep the
//! value's identity under a label overlay.
//!
//! Undefined statistics (non-finite min/max/mean, which occur when
//! `count = 0`) serialize as JSON `null`.

use std::fmt::Write as _;

use refiners_core::facet::FacetValueLabels;
use refiners_core::facet::{boolean_facet, BooleanFacetStats};
use refiners_core::{
    best_score_facet, judgment_facet, numeric_facet, text_facet, Grid, JudgmentFacetStats,
    NumericFacetStats,
};

use crate::error::ExportError;

const MAX_PREALLOC_BYTES: usize = 64 * 1024 * 1024;

/// Mirrors `csv_exporter::is_formula_like` so text facet rows get the exact
/// same spreadsheet formula neutralization without allocating a `String`.
#[inline]
fn is_formula_like(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let first = bytes[0];
    if matches!(first, b'\t' | b'\r') {
        return true;
    }
    if (0x21..=0x7E).contains(&first) {
        return matches!(first, b'=' | b'+' | b'-' | b'@');
    }
    text.chars()
        .find(|c| !c.is_whitespace() && !c.is_control())
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@'))
}

/// Writes one CSV field (comma-delimited) directly into `out` without
/// allocating, using RFC 4180 quoting (quotes fields containing `,`, `"`,
/// `\r`, or `\n`, doubles inner `"`, and optionally prefixes `'` for
/// formula neutralization) matching `csv_exporter::write_field_direct`.
#[inline]
fn write_csv_field(out: &mut String, text: &str, prefix_quote: bool, force_quote: bool) {
    let quoted = force_quote
        || prefix_quote
        || text
            .bytes()
            .any(|b| matches!(b, b',' | b'"' | b'\r' | b'\n'));
    if !quoted {
        out.push_str(text);
        return;
    }
    out.push('"');
    if prefix_quote {
        out.push('\'');
    }
    let bytes = text.as_bytes();
    let mut start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'"' {
            out.push_str(&text[start..=i]);
            out.push('"');
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.push_str(&text[start..]);
    }
    out.push('"');
}

/// Renders a statistic float for the JSON output: finite values as
/// numbers, non-finite values as `null`.
#[inline]
fn num_json(v: f64) -> serde_json::Value {
    if v.is_finite() {
        serde_json::json!(v)
    } else {
        serde_json::Value::Null
    }
}

/// The JSON shape of one numeric-style facet (used for both the
/// `numeric` and `best_score` sections).
fn stats_json(stats: &NumericFacetStats) -> serde_json::Value {
    let mut buckets = Vec::with_capacity(stats.buckets.len());
    for &(lo, hi, count) in &stats.buckets {
        let mut bucket = serde_json::Map::with_capacity(3);
        let _ = bucket.insert("lo".to_string(), num_json(lo));
        let _ = bucket.insert("hi".to_string(), num_json(hi));
        let _ = bucket.insert("count".to_string(), serde_json::Value::from(count));
        buckets.push(serde_json::Value::Object(bucket));
    }
    let mut obj = serde_json::Map::with_capacity(7);
    let _ = obj.insert("count".to_string(), serde_json::Value::from(stats.count));
    let _ = obj.insert(
        "null_count".to_string(),
        serde_json::Value::from(stats.null_count),
    );
    let _ = obj.insert(
        "non_numeric_count".to_string(),
        serde_json::Value::from(stats.non_numeric_count),
    );
    let _ = obj.insert("min".to_string(), num_json(stats.min));
    let _ = obj.insert("max".to_string(), num_json(stats.max));
    let _ = obj.insert("mean".to_string(), num_json(stats.mean));
    let _ = obj.insert("buckets".to_string(), serde_json::Value::Array(buckets));
    serde_json::Value::Object(obj)
}

#[inline]
fn write_stat_usize_row(
    writer: &mut crate::capped::CappedWriter<Vec<u8>>,
    row_buf: &mut String,
    facet: &str,
    key: &str,
    value: usize,
) -> std::io::Result<()> {
    row_buf.clear();
    row_buf.push_str(facet);
    row_buf.push(',');
    row_buf.push_str(key);
    row_buf.push(',');
    let _ = write!(row_buf, "{value}");
    row_buf.push('\n');
    std::io::Write::write_all(writer, row_buf.as_bytes())
}

#[inline]
fn write_stat_float_row(
    writer: &mut crate::capped::CappedWriter<Vec<u8>>,
    row_buf: &mut String,
    facet: &str,
    key: &str,
    value: f64,
) -> std::io::Result<()> {
    row_buf.clear();
    row_buf.push_str(facet);
    row_buf.push(',');
    row_buf.push_str(key);
    row_buf.push(',');
    if value.is_finite() {
        let _ = write!(row_buf, "{value}");
    }
    row_buf.push('\n');
    std::io::Write::write_all(writer, row_buf.as_bytes())
}

/// Appends the CSV rows of one numeric-style facet (`numeric` or
/// `best_score`) to `writer` using reusable scratch buffers.
fn write_stats_csv(
    writer: &mut crate::capped::CappedWriter<Vec<u8>>,
    row_buf: &mut String,
    key_buf: &mut String,
    facet: &str,
    stats: &NumericFacetStats,
) -> std::io::Result<()> {
    write_stat_usize_row(writer, row_buf, facet, "count", stats.count)?;
    write_stat_usize_row(writer, row_buf, facet, "null_count", stats.null_count)?;
    write_stat_usize_row(
        writer,
        row_buf,
        facet,
        "non_numeric_count",
        stats.non_numeric_count,
    )?;
    write_stat_float_row(writer, row_buf, facet, "min", stats.min)?;
    write_stat_float_row(writer, row_buf, facet, "max", stats.max)?;
    write_stat_float_row(writer, row_buf, facet, "mean", stats.mean)?;
    for &(lo, hi, count) in &stats.buckets {
        key_buf.clear();
        key_buf.push_str("bucket [");
        if lo.is_finite() {
            let _ = write!(key_buf, "{lo}");
        }
        key_buf.push_str(", ");
        if hi.is_finite() {
            let _ = write!(key_buf, "{hi}");
        }
        key_buf.push(')');

        row_buf.clear();
        row_buf.push_str(facet);
        row_buf.push(',');
        write_csv_field(row_buf, key_buf, false, false);
        row_buf.push(',');
        let _ = write!(row_buf, "{count}");
        row_buf.push('\n');
        std::io::Write::write_all(writer, row_buf.as_bytes())?;
    }
    Ok(())
}

struct ComputedFacets {
    text: Vec<(String, usize)>,
    numeric: NumericFacetStats,
    judgment: JudgmentFacetStats,
    best_score: NumericFacetStats,
    boolean: BooleanFacetStats,
}

/// Computes all five facets of the column at `col`, or the core error
/// when the column index is out of bounds.
fn compute_facets(grid: &Grid, col: usize) -> Result<ComputedFacets, ExportError> {
    let text = text_facet(grid, col).map_err(ExportError::Core)?;
    let numeric = numeric_facet(grid, col).map_err(ExportError::Core)?;
    let judgment = judgment_facet(grid, col).map_err(ExportError::Core)?;
    let best_score = best_score_facet(grid, col).map_err(ExportError::Core)?;
    let boolean = boolean_facet(grid, col).map_err(ExportError::Core)?;
    Ok(ComputedFacets {
        text,
        numeric,
        judgment,
        best_score,
        boolean,
    })
}

/// Exports the facets of the column at `col` as a tidy CSV document
/// (see the module docs for the shape). Text facet values are
/// formula-neutralized like the CSV exporter's string cells.
pub fn export_facets_csv(grid: &Grid, col: usize) -> Result<String, ExportError> {
    export_facets_csv_impl(grid, col, None)
}

/// Like [`export_facets_csv`], with a facet value label overlay
/// (#1011): text facet rows show the label in place of the raw value
/// (counts still compute on raw values). The CSV value column carries
/// the display label; use the JSON variant when the raw value is
/// needed too.
pub fn export_facets_csv_with_labels(
    grid: &Grid,
    col: usize,
    labels: &FacetValueLabels,
) -> Result<String, ExportError> {
    export_facets_csv_impl(grid, col, Some(labels))
}

fn export_facets_csv_impl(
    grid: &Grid,
    col: usize,
    labels: Option<&FacetValueLabels>,
) -> Result<String, ExportError> {
    let ComputedFacets {
        text,
        numeric,
        judgment,
        best_score,
        boolean,
    } = compute_facets(grid, col)?;

    let est_rows = 22usize
        .saturating_add(text.len())
        .saturating_add(numeric.buckets.len())
        .saturating_add(best_score.buckets.len());
    let limit = crate::MAX_EXPORT_OUTPUT_BYTES;
    let est_bytes = est_rows
        .saturating_mul(32)
        .min(MAX_PREALLOC_BYTES)
        .min(limit);
    let mut writer = crate::capped::CappedWriter::new(Vec::with_capacity(est_bytes), limit);
    let mut row_buf = String::with_capacity(64);
    let mut key_buf = String::with_capacity(48);

    let res = (|| -> std::io::Result<()> {
        std::io::Write::write_all(&mut writer, b"facet,key,value\n")?;
        for (value, count) in &text {
            let shown = labels.and_then(|l| l.get(value)).unwrap_or(value.as_str());
            let formula = is_formula_like(shown);
            row_buf.clear();
            row_buf.push_str("text,");
            write_csv_field(&mut row_buf, shown, formula, formula);
            row_buf.push(',');
            let _ = write!(row_buf, "{count}");
            row_buf.push('\n');
            std::io::Write::write_all(&mut writer, row_buf.as_bytes())?;
        }
        write_stats_csv(&mut writer, &mut row_buf, &mut key_buf, "numeric", &numeric)?;
        for (key, count) in [
            ("no_recon", judgment.no_recon),
            ("none", judgment.none),
            ("matched", judgment.matched),
            ("new", judgment.new),
            ("error", judgment.error),
        ] {
            write_stat_usize_row(&mut writer, &mut row_buf, "judgment", key, count)?;
        }
        write_stats_csv(
            &mut writer,
            &mut row_buf,
            &mut key_buf,
            "best_score",
            &best_score,
        )?;
        for (key, count) in [
            ("true", boolean.true_count),
            ("false", boolean.false_count),
            ("null", boolean.null_count),
            ("other", boolean.other_count),
        ] {
            write_stat_usize_row(&mut writer, &mut row_buf, "boolean", key, count)?;
        }
        Ok(())
    })();

    if writer.tripped() {
        return Err(ExportError::OutputLimit { limit });
    }
    res?;
    Ok(String::from_utf8(writer.into_inner())?)
}

/// Exports the facets of the column at `col` as a JSON document (see
/// the module docs for the shape), pretty-printed like
/// [`crate::export_json`].
pub fn export_facets_json(grid: &Grid, col: usize) -> Result<String, ExportError> {
    export_facets_json_impl(grid, col, None)
}

/// Like [`export_facets_json`], with a facet value label overlay
/// (#1011): each text entry carries both `value` (the display label
/// when set, otherwise the raw value) and `raw` (the raw value), so
/// consumers keep the value's identity.
pub fn export_facets_json_with_labels(
    grid: &Grid,
    col: usize,
    labels: &FacetValueLabels,
) -> Result<String, ExportError> {
    export_facets_json_impl(grid, col, Some(labels))
}

fn export_facets_json_impl(
    grid: &Grid,
    col: usize,
    labels: Option<&FacetValueLabels>,
) -> Result<String, ExportError> {
    let ComputedFacets {
        text,
        numeric,
        judgment,
        best_score,
        boolean,
    } = compute_facets(grid, col)?;
    let column = grid.column_model().name(col).unwrap_or("?");
    let text_len = text.len();
    let bucket_len = numeric.buckets.len().saturating_add(best_score.buckets.len());

    let mut text_entries = Vec::with_capacity(text_len);
    for (raw, count) in text {
        let shown = match labels.and_then(|l| l.get(&raw)) {
            Some(label) => label.to_string(),
            None => raw.clone(),
        };
        let mut entry = serde_json::Map::with_capacity(3);
        let _ = entry.insert("value".to_string(), serde_json::Value::String(shown));
        let _ = entry.insert("raw".to_string(), serde_json::Value::String(raw));
        let _ = entry.insert("count".to_string(), serde_json::Value::from(count));
        text_entries.push(serde_json::Value::Object(entry));
    }

    let mut judgment_obj = serde_json::Map::with_capacity(5);
    let _ = judgment_obj.insert(
        "no_recon".to_string(),
        serde_json::Value::from(judgment.no_recon),
    );
    let _ = judgment_obj.insert("none".to_string(), serde_json::Value::from(judgment.none));
    let _ = judgment_obj.insert(
        "matched".to_string(),
        serde_json::Value::from(judgment.matched),
    );
    let _ = judgment_obj.insert("new".to_string(), serde_json::Value::from(judgment.new));
    let _ = judgment_obj.insert(
        "error".to_string(),
        serde_json::Value::from(judgment.error),
    );

    let mut boolean_obj = serde_json::Map::with_capacity(4);
    let _ = boolean_obj.insert(
        "true".to_string(),
        serde_json::Value::from(boolean.true_count),
    );
    let _ = boolean_obj.insert(
        "false".to_string(),
        serde_json::Value::from(boolean.false_count),
    );
    let _ = boolean_obj.insert(
        "null".to_string(),
        serde_json::Value::from(boolean.null_count),
    );
    let _ = boolean_obj.insert(
        "other".to_string(),
        serde_json::Value::from(boolean.other_count),
    );

    let mut root = serde_json::Map::with_capacity(6);
    let _ = root.insert("column".to_string(), serde_json::Value::from(column));
    let _ = root.insert("text".to_string(), serde_json::Value::Array(text_entries));
    let _ = root.insert("numeric".to_string(), stats_json(&numeric));
    let _ = root.insert(
        "judgment".to_string(),
        serde_json::Value::Object(judgment_obj),
    );
    let _ = root.insert("best_score".to_string(), stats_json(&best_score));
    let _ = root.insert(
        "boolean".to_string(),
        serde_json::Value::Object(boolean_obj),
    );
    let value = serde_json::Value::Object(root);

    let limit = crate::MAX_EXPORT_OUTPUT_BYTES;
    let est_bytes = 512usize
        .saturating_add(text_len.saturating_mul(64))
        .saturating_add(bucket_len.saturating_mul(64))
        .min(MAX_PREALLOC_BYTES)
        .min(limit);
    let mut writer = crate::capped::CappedWriter::new(Vec::with_capacity(est_bytes), limit);
    let res = serde_json::to_writer_pretty(&mut writer, &value);
    if writer.tripped() {
        return Err(ExportError::OutputLimit { limit });
    }
    res?;
    Ok(String::from_utf8(writer.into_inner())?)
}

/// Hard upper bound on points emitted by [`export_scatterplot_svg`].
pub const MAX_SCATTERPLOT_POINTS: usize = 50_000;

/// Options controlling [`export_scatterplot_svg`] layout and bounds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScatterplotSvgOptions {
    /// SVG canvas width in pixels (clamped to `120..=4096`).
    pub width: u32,
    /// SVG canvas height in pixels (clamped to `120..=4096`).
    pub height: u32,
    /// Optional chart title (XML-escaped).
    pub title: Option<String>,
    /// Optional X-axis label (defaults to the X column name).
    pub x_label: Option<String>,
    /// Optional Y-axis label (defaults to the Y column name).
    pub y_label: Option<String>,
    /// Maximum plotted points (clamped to `1..=MAX_SCATTERPLOT_POINTS`).
    pub max_points: usize,
}

impl Default for ScatterplotSvgOptions {
    fn default() -> Self {
        Self {
            width: 640,
            height: 400,
            title: None,
            x_label: None,
            y_label: None,
            max_points: 10_000,
        }
    }
}

/// Single-pass XML text/attribute escaping directly into `out`.
fn write_xml_escaped(out: &mut String, text: &str) {
    let bytes = text.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&apos;",
            _ => continue,
        };
        if start < i {
            out.push_str(&text[start..i]);
        }
        out.push_str(esc);
        start = i + 1;
    }
    if start < bytes.len() {
        out.push_str(&text[start..]);
    }
}

/// Exports a pure-Rust, zero-dependency scatterplot SVG comparing two
/// numeric columns (`x_col`, `y_col`), streamed through
/// `crate::capped::CappedWriter` at
/// [`crate::MAX_EXPORT_OUTPUT_BYTES`].
///
/// Output is deterministic across runs: non-numeric, null, and
/// non-finite rows are skipped and counted; at most
/// `options.max_points` (clamped to `1..=MAX_SCATTERPLOT_POINTS`)
/// points are emitted in grid order.
pub fn export_scatterplot_svg(
    grid: &Grid,
    x_col: usize,
    y_col: usize,
    options: &ScatterplotSvgOptions,
) -> Result<String, ExportError> {
    let names = grid.column_model().names();
    if x_col >= names.len() {
        return Err(ExportError::Core(
            refiners_core::RefineError::ColumnIndexOutOfBounds {
                index: x_col,
                len: names.len(),
            },
        ));
    }
    if y_col >= names.len() {
        return Err(ExportError::Core(
            refiners_core::RefineError::ColumnIndexOutOfBounds {
                index: y_col,
                len: names.len(),
            },
        ));
    }

    let max_points = options.max_points.clamp(1, MAX_SCATTERPLOT_POINTS);
    let mut points: Vec<(f64, f64)> = Vec::new();
    let mut skipped = 0usize;
    let mut truncated = false;
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;

    for row in grid.rows() {
        let x_val = row.get(x_col).map(|c| c.value());
        let y_val = row.get(y_col).map(|c| c.value());
        let (Some(refiners_core::CellValue::Number(x)), Some(refiners_core::CellValue::Number(y))) =
            (x_val, y_val)
        else {
            skipped += 1;
            continue;
        };
        if !x.is_finite() || !y.is_finite() {
            skipped += 1;
            continue;
        }
        if points.len() >= max_points {
            truncated = true;
            break;
        }
        x_min = x_min.min(*x);
        x_max = x_max.max(*x);
        y_min = y_min.min(*y);
        y_max = y_max.max(*y);
        points.push((*x, *y));
    }

    let width = options.width.clamp(120, 4096);
    let height = options.height.clamp(120, 4096);
    let margin_left = 68.0_f64;
    let margin_right = 24.0_f64;
    let margin_top = if options.title.is_some() { 44.0 } else { 24.0 };
    let margin_bottom = 52.0_f64;
    let plot_w = (f64::from(width) - margin_left - margin_right).max(1.0);
    let plot_h = (f64::from(height) - margin_top - margin_bottom).max(1.0);

    let (x0, x1) = if points.is_empty() {
        (0.0, 1.0)
    } else if x_max <= x_min {
        (x_min - 1.0, x_max + 1.0)
    } else {
        (x_min, x_max)
    };
    let (y0, y1) = if points.is_empty() {
        (0.0, 1.0)
    } else if y_max <= y_min {
        (y_min - 1.0, y_max + 1.0)
    } else {
        (y_min, y_max)
    };

    let x_label = options.x_label.as_deref().unwrap_or(names[x_col].as_str());
    let y_label = options.y_label.as_deref().unwrap_or(names[y_col].as_str());

    let limit = crate::MAX_EXPORT_OUTPUT_BYTES;
    let est_bytes = points
        .len()
        .saturating_mul(64)
        .saturating_add(1024)
        .min(MAX_PREALLOC_BYTES)
        .min(limit);
    let mut writer = crate::capped::CappedWriter::new(Vec::with_capacity(est_bytes), limit);
    let mut buf = String::with_capacity(192);

    let res = (|| -> std::io::Result<()> {
        buf.clear();
        let _ = writeln!(
            buf,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\" role=\"img\" font-family=\"sans-serif\">"
        );
        let _ = writeln!(
            buf,
            "<rect x=\"0\" y=\"0\" width=\"{width}\" height=\"{height}\" fill=\"#ffffff\"/>"
        );
        if let Some(title) = &options.title {
            let _ = write!(
                buf,
                "<text x=\"{:.2}\" y=\"24\" text-anchor=\"middle\" font-size=\"15\" font-weight=\"600\" fill=\"#111827\">",
                f64::from(width) / 2.0
            );
            write_xml_escaped(&mut buf, title);
            buf.push_str("</text>\n");
        }
        std::io::Write::write_all(&mut writer, buf.as_bytes())?;

        // Gridlines and 5 deterministic ticks per axis (0%, 25%, 50%, 75%, 100%).
        let ticks = 4usize;
        for step in 0..=ticks {
            let frac = step as f64 / ticks as f64;
            let px = margin_left + frac * plot_w;
            let py = margin_top + plot_h - frac * plot_h;
            let vx = x0 + frac * (x1 - x0);
            let vy = y0 + frac * (y1 - y0);

            buf.clear();
            let _ = writeln!(
                buf,
                "<line x1=\"{px:.2}\" y1=\"{margin_top:.2}\" x2=\"{px:.2}\" y2=\"{:.2}\" stroke=\"#e5e7eb\" stroke-width=\"1\"/>",
                margin_top + plot_h
            );
            let _ = writeln!(
                buf,
                "<line x1=\"{margin_left:.2}\" y1=\"{py:.2}\" x2=\"{:.2}\" y2=\"{py:.2}\" stroke=\"#e5e7eb\" stroke-width=\"1\"/>",
                margin_left + plot_w
            );
            let _ = writeln!(
                buf,
                "<text x=\"{px:.2}\" y=\"{:.2}\" text-anchor=\"middle\" font-size=\"10\" fill=\"#4b5563\">{vx:.2}</text>",
                margin_top + plot_h + 15.0
            );
            let _ = writeln!(
                buf,
                "<text x=\"{:.2}\" y=\"{:.2}\" text-anchor=\"end\" font-size=\"10\" fill=\"#4b5563\">{vy:.2}</text>",
                margin_left - 8.0,
                py + 3.0
            );
            std::io::Write::write_all(&mut writer, buf.as_bytes())?;
        }

        // Axes and labels.
        buf.clear();
        let _ = writeln!(
            buf,
            "<line x1=\"{margin_left:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\" stroke=\"#374151\" stroke-width=\"1.25\"/>",
            margin_top + plot_h,
            margin_left + plot_w,
            margin_top + plot_h
        );
        let _ = writeln!(
            buf,
            "<line x1=\"{margin_left:.2}\" y1=\"{margin_top:.2}\" x2=\"{margin_left:.2}\" y2=\"{:.2}\" stroke=\"#374151\" stroke-width=\"1.25\"/>",
            margin_top + plot_h
        );
        let _ = write!(
            buf,
            "<text x=\"{:.2}\" y=\"{:.2}\" text-anchor=\"middle\" font-size=\"12\" fill=\"#111827\">",
            margin_left + plot_w / 2.0,
            f64::from(height) - 18.0
        );
        write_xml_escaped(&mut buf, x_label);
        buf.push_str("</text>\n");
        let y_mid = margin_top + plot_h / 2.0;
        let _ = write!(
            buf,
            "<text x=\"16\" y=\"{y_mid:.2}\" text-anchor=\"middle\" font-size=\"12\" fill=\"#111827\" transform=\"rotate(-90 16 {y_mid:.2})\">"
        );
        write_xml_escaped(&mut buf, y_label);
        buf.push_str("</text>\n");
        std::io::Write::write_all(&mut writer, buf.as_bytes())?;

        if points.is_empty() {
            buf.clear();
            let _ = writeln!(
                buf,
                "<text x=\"{:.2}\" y=\"{y_mid:.2}\" text-anchor=\"middle\" font-size=\"13\" fill=\"#6b7280\">No numeric data</text>",
                margin_left + plot_w / 2.0
            );
            std::io::Write::write_all(&mut writer, buf.as_bytes())?;
        } else {
            let x_span = x1 - x0;
            let y_span = y1 - y0;
            for (x, y) in &points {
                let cx = margin_left + ((x - x0) / x_span) * plot_w;
                let cy = margin_top + plot_h - ((y - y0) / y_span) * plot_h;
                buf.clear();
                let _ = writeln!(
                    buf,
                    "<circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"2.5\" fill=\"#2563eb\" fill-opacity=\"0.75\"/>"
                );
                std::io::Write::write_all(&mut writer, buf.as_bytes())?;
            }
        }

        if truncated || skipped > 0 {
            buf.clear();
            let _ = write!(
                buf,
                "<text x=\"{:.2}\" y=\"{:.2}\" text-anchor=\"end\" font-size=\"10\" fill=\"#6b7280\">",
                margin_left + plot_w,
                f64::from(height) - 4.0
            );
            if truncated {
                let _ = write!(buf, "showing first {} points", points.len());
                if skipped > 0 {
                    buf.push_str("; ");
                }
            }
            if skipped > 0 {
                let _ = write!(buf, "skipped {skipped} non-numeric");
            }
            buf.push_str("</text>\n");
            std::io::Write::write_all(&mut writer, buf.as_bytes())?;
        }

        std::io::Write::write_all(&mut writer, b"</svg>\n")
    })();

    if writer.tripped() {
        return Err(ExportError::OutputLimit { limit });
    }
    res?;
    Ok(String::from_utf8(writer.into_inner())?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::{CellValue, Recon, ReconCandidate, ReconJudgment};

    /// A matched recon whose best candidate scores `score`.
    fn scored_recon(score: f64) -> Recon {
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Douglas Adams".to_string(),
            types: vec!["Q5".to_string()],
            score,
        };
        Recon {
            judgment: ReconJudgment::Matched,
            matched: Some(candidate.clone()),
            candidates: vec![candidate],
            service: "https://recon.example/api".to_string(),
            error: None,
        }
    }

    /// A grid exercising every facet kind: duplicate and
    /// formula-like text values, numbers, a null, and recon data with
    /// scores on some cells.
    fn facet_grid() -> Grid {
        let mut g = grid(
            &["name", "score"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(10.0)],
                vec![CellValue::string("Alice"), CellValue::number(20.0)],
                vec![CellValue::string("=cmd"), CellValue::Null],
                vec![CellValue::string("Bob, Jr."), CellValue::string("n/a")],
            ],
        );
        // Recon with scores on the first two rows of column 0.
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(scored_recon(87.5)));
        g.row_mut(1)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(scored_recon(50.0)));
        g
    }

    #[test]
    fn csv_has_the_tidy_three_column_shape() {
        let g = facet_grid();
        let csv = export_facets_csv(&g, 0).unwrap();
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "facet,key,value");
        // Text facet: count-descending order (Alice twice first).
        assert_eq!(lines[1], "text,Alice,2");
        // Formula-like value neutralized and force-quoted.
        assert!(csv.contains("text,\"'=cmd\",1"), "unexpected: {csv}");
        // Value containing a comma is quoted.
        assert!(csv.contains("text,\"Bob, Jr.\",1"), "unexpected: {csv}");
        // Judgment counts: 2 matched, 2 without recon.
        assert!(csv.contains("judgment,matched,2"), "unexpected: {csv}");
        assert!(csv.contains("judgment,no_recon,2"), "unexpected: {csv}");
        // Numeric facet of column 0 (all strings): empty stats.
        assert!(csv.contains("numeric,count,0"), "unexpected: {csv}");
        assert!(csv.contains("numeric,min,"), "unexpected: {csv}");
        // Best-score facet: two scored cells.
        assert!(csv.contains("best_score,count,2"), "unexpected: {csv}");
        assert!(csv.contains("best_score,mean,68.75"), "unexpected: {csv}");
    }

    // csv numeric column reports stats and buckets
    #[test]
    fn csv_num_col_reports_stats_and_buckets() {
        let g = facet_grid();
        let csv = export_facets_csv(&g, 1).unwrap();
        assert!(csv.contains("numeric,count,2"), "unexpected: {csv}");
        assert!(csv.contains("numeric,null_count,1"), "unexpected: {csv}");
        assert!(
            csv.contains("numeric,non_numeric_count,1"),
            "unexpected: {csv}"
        );
        assert!(csv.contains("numeric,min,10"), "unexpected: {csv}");
        assert!(csv.contains("numeric,max,20"), "unexpected: {csv}");
        assert!(csv.contains("numeric,mean,15"), "unexpected: {csv}");
        // Bucket keys contain a comma, so write_csv_field quotes them.
        assert!(csv.contains("numeric,\"bucket "), "unexpected: {csv}");
    }

    // boolean facet is exported in csv and json
    #[test]
    fn boolean_fct_is_expt_in_csv_and_json() {
        let g = grid(
            &["active"],
            vec![
                vec![CellValue::boolean(true)],
                vec![CellValue::boolean(false)],
                vec![CellValue::Null],
                vec![CellValue::string("unknown")],
            ],
        );
        let csv = export_facets_csv(&g, 0).unwrap();
        assert!(csv.contains("boolean,true,1"));
        assert!(csv.contains("boolean,false,1"));
        assert!(csv.contains("boolean,null,1"));
        assert!(csv.contains("boolean,other,1"));
        let json = export_facets_json(&g, 0).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["boolean"]["true"], 1);
        assert_eq!(value["boolean"]["false"], 1);
        assert_eq!(value["boolean"]["null"], 1);
        assert_eq!(value["boolean"]["other"], 1);
    }

    #[test]
    fn json_has_all_five_facet_sections() {
        let g = facet_grid();
        let json = export_facets_json(&g, 0).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["column"], serde_json::json!("name"));
        // Text facet, count-descending.
        assert_eq!(v["text"][0]["value"], serde_json::json!("Alice"));
        assert_eq!(v["text"][0]["count"], serde_json::json!(2));
        // Numeric facet of an all-string column: undefined stats null.
        assert_eq!(v["numeric"]["count"], serde_json::json!(0));
        assert_eq!(v["numeric"]["min"], serde_json::Value::Null);
        assert_eq!(v["numeric"]["mean"], serde_json::Value::Null);
        // Judgment counts.
        assert_eq!(v["judgment"]["matched"], serde_json::json!(2));
        assert_eq!(v["judgment"]["no_recon"], serde_json::json!(2));
        // Best-score stats over the two scored cells.
        assert_eq!(v["best_score"]["count"], serde_json::json!(2));
        assert_eq!(v["best_score"]["min"], serde_json::json!(50.0));
        assert_eq!(v["best_score"]["max"], serde_json::json!(87.5));
        assert_eq!(v["best_score"]["mean"], serde_json::json!(68.75));
    }

    #[test]
    fn json_numeric_column_reports_buckets() {
        let g = facet_grid();
        let json = export_facets_json(&g, 1).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["numeric"]["count"], serde_json::json!(2));
        assert_eq!(v["numeric"]["null_count"], serde_json::json!(1));
        assert_eq!(v["numeric"]["min"], serde_json::json!(10.0));
        assert!(!v["numeric"]["buckets"].as_array().unwrap().is_empty());
    }

    #[test]
    fn out_of_bounds_column_is_an_error() {
        let g = facet_grid();
        assert!(matches!(
            export_facets_csv(&g, 99),
            Err(ExportError::Core(
                refiners_core::RefineError::ColumnIndexOutOfBounds { .. }
            ))
        ));
        assert!(export_facets_json(&g, 99).is_err());
    }

    #[test]
    fn empty_grid_column_exports_empty_facets() {
        let g = grid(&["a"], vec![]);
        let csv = export_facets_csv(&g, 0).unwrap();
        // Header plus the fixed statistic/judgment rows, no text rows.
        assert!(csv.starts_with("facet,key,value\n"));
        assert!(!csv.contains("text,"), "unexpected: {csv}");
        assert!(csv.contains("judgment,no_recon,0"), "unexpected: {csv}");
        let json = export_facets_json(&g, 0).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["text"], serde_json::json!([]));
        assert_eq!(v["numeric"]["count"], serde_json::json!(0));
    }

    // label overlay shows labels and keeps raw in json
    #[test]
    fn lbl_overlay_shows_lbls_keeps_raw_json() {
        // #1011: the overlay replaces the display value; JSON keeps
        // the raw value alongside so identity is never lost.
        let g = grid(
            &["name"],
            vec![
                vec![CellValue::string("Alice")],
                vec![CellValue::string("Bob")],
            ],
        );
        let mut labels = FacetValueLabels::new();
        labels.set("Alice", "A. Person");

        let csv = export_facets_csv_with_labels(&g, 0, &labels).unwrap();
        assert!(csv.contains("text,A. Person,1"), "unexpected: {csv}");
        assert!(!csv.contains("text,Alice,"), "unexpected: {csv}");

        let json = export_facets_json_with_labels(&g, 0, &labels).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let entry = v["text"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["raw"] == serde_json::json!("Alice"))
            .expect("Alice row present");
        assert_eq!(entry["value"], serde_json::json!("A. Person"));

        // Without an overlay, value and raw agree.
        let plain = export_facets_json(&g, 0).unwrap();
        let pv: serde_json::Value = serde_json::from_str(&plain).unwrap();
        assert_eq!(pv["text"][0]["value"], pv["text"][0]["raw"]);
    }

    // scatterplot svg renders axes labels points and escapes xml
    #[test]
    fn scatterplot_svg_renders_axes_lbls_points() {
        let g = grid(
            &["x <col>", "y & \"col\""],
            vec![
                vec![CellValue::number(0.0), CellValue::number(10.0)],
                vec![CellValue::number(5.0), CellValue::number(20.0)],
                vec![CellValue::number(10.0), CellValue::number(30.0)],
            ],
        );
        let opts = ScatterplotSvgOptions {
            width: 500,
            height: 300,
            title: Some("A < B & 'C' \"D\"".to_string()),
            ..ScatterplotSvgOptions::default()
        };
        let svg1 = export_scatterplot_svg(&g, 0, 1, &opts).unwrap();
        let svg2 = export_scatterplot_svg(&g, 0, 1, &opts).unwrap();
        assert_eq!(svg1, svg2, "output must be deterministic");
        assert!(svg1.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"500\" height=\"300\""));
        assert!(svg1.contains("A &lt; B &amp; &apos;C&apos; &quot;D&quot;"));
        assert!(svg1.contains("x &lt;col&gt;"));
        assert!(svg1.contains("y &amp; &quot;col&quot;"));
        assert_eq!(svg1.matches("<circle ").count(), 3);
        assert!(svg1.ends_with("</svg>\n"));
    }

    // scatterplot svg handles empty zero span and skips non numeric
    #[test]
    fn scatterplot_svg_hnd_emp_zero_span_skips() {
        let empty = grid(&["x", "y"], vec![]);
        let svg_empty =
            export_scatterplot_svg(&empty, 0, 1, &ScatterplotSvgOptions::default()).unwrap();
        assert!(svg_empty.contains("No numeric data"));
        assert_eq!(svg_empty.matches("<circle ").count(), 0);

        let mixed = grid(
            &["x", "y"],
            vec![
                vec![CellValue::number(5.0), CellValue::number(7.0)],
                vec![CellValue::Null, CellValue::number(8.0)],
                vec![CellValue::string("bad"), CellValue::number(9.0)],
                vec![CellValue::number(f64::NAN), CellValue::number(1.0)],
            ],
        );
        let svg_one =
            export_scatterplot_svg(&mixed, 0, 1, &ScatterplotSvgOptions::default()).unwrap();
        assert_eq!(svg_one.matches("<circle ").count(), 1);
        assert!(svg_one.contains("skipped 3 non-numeric"));
    }

    // scatterplot svg respects max points cap and column bounds
    #[test]
    fn scatterplot_svg_respects_max_points_cap() {
        let rows: Vec<Vec<CellValue>> = (0..10)
            .map(|i| vec![CellValue::number(i as f64), CellValue::number((i * 2) as f64)])
            .collect();
        let g = grid(&["x", "y"], rows);
        let opts = ScatterplotSvgOptions {
            max_points: 4,
            ..ScatterplotSvgOptions::default()
        };
        let svg = export_scatterplot_svg(&g, 0, 1, &opts).unwrap();
        assert_eq!(svg.matches("<circle ").count(), 4);
        assert!(svg.contains("showing first 4 points"));

        assert!(matches!(
            export_scatterplot_svg(&g, 9, 0, &ScatterplotSvgOptions::default()),
            Err(ExportError::Core(
                refiners_core::RefineError::ColumnIndexOutOfBounds { .. }
            ))
        ));
        assert!(matches!(
            export_scatterplot_svg(&g, 0, 9, &ScatterplotSvgOptions::default()),
            Err(ExportError::Core(
                refiners_core::RefineError::ColumnIndexOutOfBounds { .. }
            ))
        ));
    }
}
