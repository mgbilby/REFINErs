//! Pure-Rust, zero-new-dependency inline SVG chart generators for timeline
//! histograms and numeric scatterplots.
//!
//! Zero `unsafe`, zero network calls, zero recursion, and `wasm32`-clean.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;

/// Maximum histogram bars emitted by [`render_timeline_svg`].
pub const MAX_TIMELINE_BARS: usize = 60;
/// Hard ceiling on scatterplot `<circle>` elements per SVG.
pub const MAX_SCATTER_POINTS: usize = 5_000;

/// Dimensions, optional title, and point-sampling cap for SVG charts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChartOpts {
    pub width: usize,
    pub height: usize,
    pub title: Option<String>,
    pub max_points: usize,
}

impl Default for ChartOpts {
    fn default() -> Self {
        Self {
            width: 640,
            height: 360,
            title: None,
            max_points: 500,
        }
    }
}

fn xml_escape_into(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    xml_escape_into(&mut out, s);
    out
}

fn extract_year(val: &CellValue) -> Option<i32> {
    match val {
        CellValue::Number(n) if n.is_finite() => {
            let y = n.trunc() as i32;
            (-9999..=9999).contains(&y).then_some(y)
        }
        CellValue::Date(s) | CellValue::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return None;
            }
            let (neg, rest) = match t.strip_prefix('-') {
                Some(r) => (true, r),
                None => (false, t),
            };
            let bytes = rest.as_bytes();
            if bytes.len() < 4 || !bytes[..4].iter().all(u8::is_ascii_digit) {
                return None;
            }
            if bytes.len() > 4 && !matches!(bytes[4], b'-' | b'/' | b'T' | b' ') {
                return None;
            }
            let abs_y = rest[..4].parse::<i32>().ok()?;
            Some(if neg { -abs_y } else { abs_y })
        }
        _ => None,
    }
}

fn extract_finite_f64(val: &CellValue) -> Option<f64> {
    match val {
        CellValue::Number(n) if n.is_finite() => Some(*n),
        CellValue::String(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    }
}

fn check_col(grid: &Grid, col: usize) -> Result<usize, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    Ok(width)
}

/// Renders an inline SVG timeline histogram for valid year / ISO-date values
/// in `col`. Automatically merges years into bounded bins when distinct years
/// exceed [`MAX_TIMELINE_BARS`] and escapes all text in a single pass.
pub fn render_timeline_svg(
    grid: &Grid,
    col: usize,
    opts: &ChartOpts,
) -> Result<String, RefineError> {
    check_col(grid, col)?;
    let w = opts.width.max(160);
    let h = opts.height.max(120);
    let pad_l = 48usize;
    let pad_r = 20usize;
    let pad_t = if opts.title.is_some() { 38usize } else { 20usize };
    let pad_b = 42usize;
    let plot_w = w.saturating_sub(pad_l + pad_r).max(1);
    let plot_h = h.saturating_sub(pad_t + pad_b).max(1);

    let mut counts: BTreeMap<i32, usize> = BTreeMap::new();
    let mut skipped = 0usize;
    for row in grid.rows() {
        match row.get(col).and_then(|c| extract_year(c.value())) {
            Some(y) => *counts.entry(y).or_insert(0) += 1,
            None => skipped += 1,
        }
    }

    let mut svg = String::with_capacity(1024);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#
    );
    let _ = writeln!(
        svg,
        r##"<rect width="{w}" height="{h}" fill="#ffffff"/>"##
    );
    if let Some(title) = &opts.title {
        let _ = writeln!(
            svg,
            r##"<text x="{}" y="24" text-anchor="middle" font-family="sans-serif" font-size="14" font-weight="600" fill="#1e293b">{}</text>"##,
            w / 2,
            xml_escape(title)
        );
    }

    if counts.is_empty() {
        let _ = writeln!(
            svg,
            r##"<text x="{}" y="{}" text-anchor="middle" font-family="sans-serif" font-size="12" fill="#64748b">No valid dates</text>"##,
            w / 2,
            h / 2
        );
        let _ = writeln!(svg, "</svg>");
        return Ok(svg);
    }

    let min_y = *counts.keys().next().unwrap_or(&0);
    let max_y = *counts.keys().next_back().unwrap_or(&min_y);
    let buckets: Vec<(String, usize)> = if counts.len() <= MAX_TIMELINE_BARS {
        counts
            .into_iter()
            .map(|(y, c)| (y.to_string(), c))
            .collect()
    } else {
        let span = (max_y as i64 - min_y as i64 + 1).max(1);
        let bin_w = ((span + MAX_TIMELINE_BARS as i64 - 1) / MAX_TIMELINE_BARS as i64).max(1);
        let mut binned: BTreeMap<i64, usize> = BTreeMap::new();
        for (y, c) in counts {
            let b = (y as i64 - min_y as i64) / bin_w;
            *binned.entry(b).or_insert(0) += c;
        }
        binned
            .into_iter()
            .map(|(b, c)| {
                let lo = min_y as i64 + b * bin_w;
                let hi = (lo + bin_w - 1).min(max_y as i64);
                let label = if lo == hi {
                    lo.to_string()
                } else {
                    format!("{lo}-{hi}")
                };
                (label, c)
            })
            .collect()
    };

    let max_c = buckets.iter().map(|(_, c)| *c).max().unwrap_or(1).max(1);
    let n = buckets.len().max(1);
    let step = plot_w as f64 / n as f64;
    let bar_w = (step * 0.82).max(1.0);

    // Axes.
    let _ = writeln!(
        svg,
        r##"<line x1="{pad_l}" y1="{}" x2="{}" y2="{}" stroke="#94a3b8" stroke-width="1"/>"##,
        pad_t + plot_h,
        pad_l + plot_w,
        pad_t + plot_h
    );
    let _ = writeln!(
        svg,
        r##"<line x1="{pad_l}" y1="{pad_t}" x2="{pad_l}" y2="{}" stroke="#94a3b8" stroke-width="1"/>"##,
        pad_t + plot_h
    );

    for (idx, (label, count)) in buckets.iter().enumerate() {
        let bar_h = (*count as f64 / max_c as f64) * plot_h as f64;
        let x = pad_l as f64 + idx as f64 * step + (step - bar_w) * 0.5;
        let y = pad_t as f64 + plot_h as f64 - bar_h;
        let _ = writeln!(
            svg,
            r##"<rect x="{x:.1}" y="{y:.1}" width="{bar_w:.1}" height="{bar_h:.1}" fill="#2563eb"><title>{}: {count}</title></rect>"##,
            xml_escape(label)
        );
    }

    let _ = writeln!(
        svg,
        r##"<text x="{pad_l}" y="{}" font-family="sans-serif" font-size="10" fill="#475569">{min_y}</text>"##,
        h - 22
    );
    let _ = writeln!(
        svg,
        r##"<text x="{}" y="{}" text-anchor="end" font-family="sans-serif" font-size="10" fill="#475569">{max_y}</text>"##,
        pad_l + plot_w,
        h - 22
    );
    let _ = writeln!(
        svg,
        r##"<text x="{}" y="{}" text-anchor="end" font-family="sans-serif" font-size="9" fill="#64748b">skipped: {skipped}</text>"##,
        pad_l + plot_w,
        h - 8
    );
    let _ = writeln!(svg, "</svg>");
    Ok(svg)
}

/// Renders an inline SVG scatterplot for finite numeric `(x_col, y_col)` pairs
/// using deterministic stride sampling when the pair count exceeds
/// `opts.max_points`.
pub fn render_scatterplot_svg(
    grid: &Grid,
    x_col: usize,
    y_col: usize,
    opts: &ChartOpts,
) -> Result<String, RefineError> {
    check_col(grid, x_col)?;
    check_col(grid, y_col)?;
    let w = opts.width.max(160);
    let h = opts.height.max(120);
    let pad_l = 52usize;
    let pad_r = 24usize;
    let pad_t = if opts.title.is_some() { 38usize } else { 20usize };
    let pad_b = 44usize;
    let plot_w = w.saturating_sub(pad_l + pad_r).max(1);
    let plot_h = h.saturating_sub(pad_t + pad_b).max(1);

    let x_label = grid
        .column_model()
        .names()
        .get(x_col)
        .map_or("x", String::as_str);
    let y_label = grid
        .column_model()
        .names()
        .get(y_col)
        .map_or("y", String::as_str);

    let mut pairs: Vec<(f64, f64)> = Vec::new();
    for row in grid.rows() {
        let Some(xv) = row.get(x_col).and_then(|c| extract_finite_f64(c.value())) else {
            continue;
        };
        let Some(yv) = row.get(y_col).and_then(|c| extract_finite_f64(c.value())) else {
            continue;
        };
        pairs.push((xv, yv));
    }

    let mut svg = String::with_capacity(1024);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#
    );
    let _ = writeln!(
        svg,
        r##"<rect width="{w}" height="{h}" fill="#ffffff"/>"##
    );
    if let Some(title) = &opts.title {
        let _ = writeln!(
            svg,
            r##"<text x="{}" y="24" text-anchor="middle" font-family="sans-serif" font-size="14" font-weight="600" fill="#1e293b">{}</text>"##,
            w / 2,
            xml_escape(title)
        );
    }

    if pairs.is_empty() {
        let _ = writeln!(
            svg,
            r##"<text x="{}" y="{}" text-anchor="middle" font-family="sans-serif" font-size="12" fill="#64748b">No numeric points</text>"##,
            w / 2,
            h / 2
        );
        let _ = writeln!(svg, "</svg>");
        return Ok(svg);
    }

    let cap = opts.max_points.clamp(1, MAX_SCATTER_POINTS);
    let sampled: Vec<(f64, f64)> = if pairs.len() <= cap {
        pairs
    } else {
        let total = pairs.len();
        (0..cap)
            .map(|i| {
                let idx = (i as u128 * (total - 1) as u128 / (cap.max(2) - 1) as u128) as usize;
                pairs[idx.min(total - 1)]
            })
            .collect()
    };

    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(xv, yv) in &sampled {
        min_x = min_x.min(xv);
        max_x = max_x.max(xv);
        min_y = min_y.min(yv);
        max_y = max_y.max(yv);
    }
    let dx = (max_x - min_x).abs();
    let dy = (max_y - min_y).abs();
    let x_span = if dx == 0.0 { 1.0 } else { dx };
    let y_span = if dy == 0.0 { 1.0 } else { dy };

    // Axes.
    let _ = writeln!(
        svg,
        r##"<line x1="{pad_l}" y1="{}" x2="{}" y2="{}" stroke="#94a3b8" stroke-width="1"/>"##,
        pad_t + plot_h,
        pad_l + plot_w,
        pad_t + plot_h
    );
    let _ = writeln!(
        svg,
        r##"<line x1="{pad_l}" y1="{pad_t}" x2="{pad_l}" y2="{}" stroke="#94a3b8" stroke-width="1"/>"##,
        pad_t + plot_h
    );

    for (xv, yv) in &sampled {
        let nx = if dx == 0.0 { 0.5 } else { (*xv - min_x) / x_span };
        let ny = if dy == 0.0 { 0.5 } else { (*yv - min_y) / y_span };
        let cx = pad_l as f64 + nx * plot_w as f64;
        let cy = pad_t as f64 + (1.0 - ny) * plot_h as f64;
        let _ = writeln!(
            svg,
            r##"<circle cx="{cx:.1}" cy="{cy:.1}" r="3" fill="#0f766e" fill-opacity="0.75"/>"##
        );
    }

    let _ = writeln!(
        svg,
        r##"<text x="{}" y="{}" text-anchor="middle" font-family="sans-serif" font-size="11" fill="#334155">{}</text>"##,
        pad_l + plot_w / 2,
        h - 12,
        xml_escape(x_label)
    );
    let _ = writeln!(
        svg,
        r##"<text x="14" y="{}" text-anchor="middle" font-family="sans-serif" font-size="11" fill="#334155" transform="rotate(-90 14 {})">{}</text>"##,
        pad_t + plot_h / 2,
        pad_t + plot_h / 2,
        xml_escape(y_label)
    );
    let _ = writeln!(svg, "</svg>");
    Ok(svg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;

    fn make_grid(cols: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(cols.iter().map(|s| (*s).to_string()).collect()).unwrap();
        let grid_rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, grid_rows).unwrap()
    }

    // Checks timeline bucketing, skipped count, and XML title escaping.
    #[test]
    fn timeline_svg_buckets_and_esc() {
        let g = make_grid(
            &["date"],
            vec![
                vec![CellValue::string("2020-01-01")],
                vec![CellValue::string("2020-05-05")],
                vec![CellValue::number(2022.0)],
                vec![CellValue::Null],
                vec![CellValue::string("bad")],
            ],
        );
        let opts = ChartOpts {
            title: Some("A <B> & C".to_string()),
            ..ChartOpts::default()
        };
        let svg = render_timeline_svg(&g, 0, &opts).unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.contains("A &lt;B&gt; &amp; C"));
        assert!(svg.contains("2020: 2"));
        assert!(svg.contains("skipped: 2"));
    }

    // Verifies finite filtering and deterministic max_points sampling.
    #[test]
    fn scatter_svg_finite_and_cap() {
        let mut rows = Vec::new();
        for i in 0..20 {
            rows.push(vec![CellValue::number(i as f64), CellValue::number((i * 2) as f64)]);
        }
        rows.push(vec![CellValue::number(f64::NAN), CellValue::number(1.0)]);
        let g = make_grid(&["x<1>", "y&2"], rows);
        let opts = ChartOpts {
            max_points: 5,
            ..ChartOpts::default()
        };
        let svg = render_scatterplot_svg(&g, 0, 1, &opts).unwrap();
        assert_eq!(svg.matches("<circle").count(), 5);
        assert!(svg.contains("x&lt;1&gt;"));
        assert!(svg.contains("y&amp;2"));
    }

    // Verifies out-of-bounds columns return ColumnIndexOutOfBounds.
    #[test]
    fn chart_svg_col_oob_error() {
        let g = make_grid(&["a"], vec![vec![CellValue::number(1.0)]]);
        let opts = ChartOpts::default();
        assert!(render_timeline_svg(&g, 3, &opts).is_err());
        assert!(render_scatterplot_svg(&g, 0, 2, &opts).is_err());
    }

    // Ensures empty/non-numeric datasets still render valid SVG.
    #[test]
    fn chart_svg_empty_safe() {
        let g = make_grid(&["a", "b"], vec![vec![CellValue::Null, CellValue::Null]]);
        let opts = ChartOpts::default();
        assert!(render_timeline_svg(&g, 0, &opts).unwrap().contains("No valid dates"));
        assert!(render_scatterplot_svg(&g, 0, 1, &opts).unwrap().contains("No numeric points"));
    }
}
