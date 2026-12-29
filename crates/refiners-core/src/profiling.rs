//! Column profiling: per-column quality statistics for data exploration.
//!
//! Provides the data-profiling dashboard data that Power Query, AWS
//! DataBrew, and Dataiku show per column — null/blank/error counts,
//! distinct values, top-N frequency, and numeric distribution statistics.
//! This is the #1 requested feature in data wrangling tool reviews.
//!
//! Target-agnostic: pure Rust over the existing facet engine, no new
//! dependencies, compiles to both native and WASM targets.

use crate::error::RefineError;
use crate::facet::{NumericFacetStats, DEFAULT_BUCKET_COUNT};
use crate::grid::Grid;
use crate::value::CellValue;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

/// Default number of top values shown in a column profile.
pub const DEFAULT_TOP_N: usize = 10;

/// Quality profile for a single column.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnProfile {
    /// Column name.
    pub name: String,
    /// Column index in the grid.
    pub index: usize,
    /// Total number of rows.
    pub total_rows: usize,
    /// Cells that are `null`.
    pub null_count: usize,
    /// Cells that are empty strings ("").
    pub empty_count: usize,
    /// Cells that are whitespace-only strings.
    pub whitespace_count: usize,
    /// Cells containing error values.
    pub error_count: usize,
    /// Number of distinct non-null rendered values.
    pub distinct_count: usize,
    /// Top-N most frequent values with counts (sorted by count desc).
    pub top_values: Vec<(String, usize)>,
    /// Numeric statistics when the column has numeric values.
    pub numeric_stats: Option<NumericFacetStats>,
    /// Inferred type name: "number", "boolean", "date", "string", or "mixed".
    pub inferred_type: &'static str,
}

impl ColumnProfile {
    /// Percentage of null cells (0.0–100.0).
    pub fn null_percent(&self) -> f64 {
        if self.total_rows == 0 {
            0.0
        } else {
            self.null_count as f64 / self.total_rows as f64 * 100.0
        }
    }

    /// Percentage of blank cells (null + empty + whitespace).
    pub fn blank_percent(&self) -> f64 {
        if self.total_rows == 0 {
            0.0
        } else {
            (self.null_count + self.empty_count + self.whitespace_count) as f64
                / self.total_rows as f64
                * 100.0
        }
    }

    /// Percentage of error cells.
    pub fn error_percent(&self) -> f64 {
        if self.total_rows == 0 {
            0.0
        } else {
            self.error_count as f64 / self.total_rows as f64 * 100.0
        }
    }

    /// Whether the column has any quality issues (nulls, errors, etc.).
    pub fn has_issues(&self) -> bool {
        self.null_count > 0 || self.error_count > 0 || self.empty_count > 0
    }
}

/// Builds `n` equal-width buckets over `[min, max]`, or a single
/// degenerate bucket when `min == max`. Mirrors `facet::build_buckets`.
fn build_buckets(values: &[f64], min: f64, max: f64, n: usize) -> Vec<(f64, f64, usize)> {
    if min == max {
        return vec![(min, max, values.len())];
    }
    let width = (max - min) / n as f64;
    let mut counts = vec![0usize; n];
    for &v in values {
        // Clamp so the maximum value lands in the last bucket.
        let idx = ((v - min) / width).floor() as isize;
        let idx = idx.clamp(0, n as isize - 1) as usize;
        counts[idx] += 1;
    }
    (0..n)
        .map(|i| {
            let lo = min + i as f64 * width;
            // Make the last bucket's upper bound exactly `max`.
            let hi = if i == n - 1 { max } else { min + (i + 1) as f64 * width };
            (lo, hi, counts[i])
        })
        .collect()
}

/// Computes the quality profile for a single column in a single pass.
///
/// Counts null/empty/whitespace/error cells, distinct values, top-N
/// frequencies, numeric distribution statistics, and inferred type
/// without allocating a `String` per cell.
pub fn profile_column(
    grid: &Grid,
    col: usize,
    top_n: usize,
) -> Result<ColumnProfile, RefineError> {
    let names = grid.column_model().names();
    if col >= names.len() {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: names.len(),
        });
    }

    let rows = grid.rows();
    let total_rows = rows.len();
    let mut null_count = 0usize;
    let mut empty_count = 0usize;
    let mut whitespace_count = 0usize;
    let mut error_count = 0usize;
    let mut non_numeric_count = 0usize;

    let mut seen_string = false;
    let mut seen_number = false;
    let mut seen_bool = false;
    let mut seen_date = false;

    let mut numeric_values: Vec<f64> = Vec::new();
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut sum = 0.0f64;

    let mut counts: HashMap<Cow<'_, str>, usize> = HashMap::new();
    let mut num_buf = String::new();

    for (row_idx, row) in rows.iter().enumerate() {
        let value = row.get(col).expect("row width invariant").value();
        match value {
            CellValue::Null => null_count += 1,
            CellValue::Error(s) => {
                error_count += 1;
                non_numeric_count += 1;
                *counts.entry(Cow::Borrowed(s.as_str())).or_insert(0) += 1;
            }
            CellValue::String(s) => {
                seen_string = true;
                non_numeric_count += 1;
                if s.is_empty() {
                    empty_count += 1;
                } else if s.trim().is_empty() {
                    whitespace_count += 1;
                }
                *counts.entry(Cow::Borrowed(s.as_str())).or_insert(0) += 1;
            }
            CellValue::Date(s) => {
                seen_date = true;
                non_numeric_count += 1;
                *counts.entry(Cow::Borrowed(s.as_str())).or_insert(0) += 1;
            }
            CellValue::Boolean(b) => {
                seen_bool = true;
                non_numeric_count += 1;
                let text = if *b { "true" } else { "false" };
                *counts.entry(Cow::Borrowed(text)).or_insert(0) += 1;
            }
            CellValue::Number(n) => {
                seen_number = true;
                if n.is_finite() {
                    if numeric_values.is_empty() {
                        numeric_values.reserve(total_rows - row_idx);
                    }
                    min = min.min(*n);
                    max = max.max(*n);
                    sum += *n;
                    numeric_values.push(*n);
                } else {
                    non_numeric_count += 1;
                }
                num_buf.clear();
                let _ = write!(&mut num_buf, "{n}");
                if let Some(count) = counts.get_mut(num_buf.as_str()) {
                    *count += 1;
                } else {
                    counts.insert(Cow::Owned(num_buf.clone()), 1);
                }
            }
        }
    }

    let distinct_count = counts.len();
    let limit = top_n.max(1);
    let mut items: Vec<(Cow<'_, str>, usize)> = counts.into_iter().collect();
    let cmp = |a: &(Cow<'_, str>, usize), b: &(Cow<'_, str>, usize)| {
        b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))
    };
    if items.len() > limit {
        items.select_nth_unstable_by(limit - 1, cmp);
        items.truncate(limit);
    }
    items.sort_unstable_by(cmp);
    let top_values: Vec<(String, usize)> = items
        .into_iter()
        .map(|(value, count)| (value.into_owned(), count))
        .collect();

    let numeric_stats = if numeric_values.is_empty() {
        None
    } else {
        let count = numeric_values.len();
        let mean = sum / count as f64;
        let buckets = build_buckets(&numeric_values, min, max, DEFAULT_BUCKET_COUNT.max(1));
        Some(NumericFacetStats {
            count,
            null_count,
            non_numeric_count,
            min,
            max,
            mean,
            buckets,
        })
    };

    let type_count = usize::from(seen_string)
        + usize::from(seen_number)
        + usize::from(seen_bool)
        + usize::from(seen_date);
    let inferred_type = match type_count {
        0 => "string", // all null/error — default to string
        1 if seen_number => "number",
        1 if seen_bool => "boolean",
        1 if seen_date => "date",
        1 => "string",
        _ => "mixed",
    };

    Ok(ColumnProfile {
        name: names[col].clone(),
        index: col,
        total_rows,
        null_count,
        empty_count,
        whitespace_count,
        error_count,
        distinct_count,
        top_values,
        numeric_stats,
        inferred_type,
    })
}

/// Computes profiles for all columns in the grid.
pub fn profile_grid(grid: &Grid) -> Result<Vec<ColumnProfile>, RefineError> {
    let col_count = grid.column_model().len();
    let mut profiles = Vec::with_capacity(col_count);
    for col in 0..col_count {
        profiles.push(profile_column(grid, col, DEFAULT_TOP_N)?);
    }
    Ok(profiles)
}

/// Formats a column profile as a human-readable summary string.
pub fn format_profile(profile: &ColumnProfile) -> String {
    let mut lines = vec![
        format!(
            "Column '{}' (index {}): {} rows, type: {}",
            profile.name, profile.index, profile.total_rows, profile.inferred_type
        ),
    ];

    if profile.null_count > 0 {
        lines.push(format!(
            "  null: {} ({:.1}%)",
            profile.null_count,
            profile.null_percent()
        ));
    }
    if profile.empty_count > 0 {
        lines.push(format!("  empty strings: {}", profile.empty_count));
    }
    if profile.whitespace_count > 0 {
        lines.push(format!("  whitespace-only: {}", profile.whitespace_count));
    }
    if profile.error_count > 0 {
        lines.push(format!(
            "  errors: {} ({:.1}%)",
            profile.error_count,
            profile.error_percent()
        ));
    }

    lines.push(format!("  distinct values: {}", profile.distinct_count));

    if !profile.top_values.is_empty() {
        lines.push("  top values:".to_string());
        for (value, count) in profile.top_values.iter().take(5) {
            let display = if value.len() > 40 {
                format!("{}…", &value[..40])
            } else {
                value.clone()
            };
            lines.push(format!("    {} — {}", display, count));
        }
    }

    if let Some(stats) = &profile.numeric_stats {
        lines.push(format!(
            "  numeric: min={:.2}, max={:.2}, mean={:.2}",
            stats.min, stats.max, stats.mean
        ));
    }

    lines.join("\n")
}

// ----- Data Carpentry messy-data quality diagnostics (additive) -----

/// Report produced by [`detect_missing_sentinels`].
///
/// Explicitly separates true numeric `0` from missing-value sentinels so
/// valid zero measurements are never conflated with missing data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SentinelReport {
    /// Total rows inspected.
    pub total_rows: usize,
    /// `CellValue::Null` cells.
    pub null_count: usize,
    /// Empty or whitespace-only string cells.
    pub whitespace_count: usize,
    /// Counts per matched sentinel token (`"-99"`, `"-999"`, `"N/A"`, `"na"`, `"NULL"`, `"null"`, `"."`, `".."`, `"-"`).
    pub sentinel_counts: BTreeMap<String, usize>,
    /// True numeric zero cells (`CellValue::Number(0.0)` / `-0.0`).
    pub numeric_zero_count: usize,
}

impl SentinelReport {
    /// Total sentinel matches (excluding `null_count`, `whitespace_count`, and `numeric_zero_count`).
    pub fn total_sentinels(&self) -> usize {
        self.sentinel_counts.values().sum()
    }
}

/// Detects common missing-value sentinels in `col` while keeping true
/// numeric `0` counted separately.
pub fn detect_missing_sentinels(grid: &Grid, col: usize) -> Result<SentinelReport, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    let mut report = SentinelReport {
        total_rows: grid.len(),
        ..SentinelReport::default()
    };
    for row in grid.rows() {
        let Some(cell) = row.get(col) else { continue };
        match cell.value() {
            CellValue::Null => report.null_count += 1,
            CellValue::Number(n) => {
                if *n == 0.0 {
                    report.numeric_zero_count += 1;
                } else if *n == -99.0 {
                    *report.sentinel_counts.entry("-99".to_string()).or_default() += 1;
                } else if *n == -999.0 {
                    *report
                        .sentinel_counts
                        .entry("-999".to_string())
                        .or_default() += 1;
                }
            }
            CellValue::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    report.whitespace_count += 1;
                } else if matches!(
                    t,
                    "-99" | "-999" | "N/A" | "na" | "NULL" | "null" | "." | ".." | "-"
                ) {
                    *report.sentinel_counts.entry(t.to_string()).or_default() += 1;
                }
            }
            _ => {}
        }
    }
    Ok(report)
}

/// Report produced by [`detect_ambiguous_dates`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DateAmbiguityReport {
    pub total_rows: usize,
    pub iso_count: usize,
    pub dmy_only_count: usize,
    pub mdy_only_count: usize,
    pub ambiguous_count: usize,
    /// Numeric values in the plausible Excel 1900/1904 serial date range (`20_000..=60_000`).
    pub excel_serial_count: usize,
    pub other_count: usize,
}

/// Classifies slash/dash date strings as `dmy_only`, `mdy_only`, `ambiguous`,
/// `iso`, or `other`, and counts plausible Excel serial numbers.
pub fn detect_ambiguous_dates(grid: &Grid, col: usize) -> Result<DateAmbiguityReport, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    let mut report = DateAmbiguityReport {
        total_rows: grid.len(),
        ..DateAmbiguityReport::default()
    };
    for row in grid.rows() {
        let Some(cell) = row.get(col) else { continue };
        match cell.value() {
            CellValue::Null => {}
            CellValue::Date(_) => report.iso_count += 1,
            CellValue::Number(n) => {
                if n.is_finite() && (20_000.0..=60_000.0).contains(n) {
                    report.excel_serial_count += 1;
                } else {
                    report.other_count += 1;
                }
            }
            CellValue::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    continue;
                }
                if is_iso_date_prefix(t) {
                    report.iso_count += 1;
                } else if let Some((a, b)) = parse_slash_or_dash_date_pair(t) {
                    if a > 12 && a <= 31 && (1..=12).contains(&b) {
                        report.dmy_only_count += 1;
                    } else if b > 12 && b <= 31 && (1..=12).contains(&a) {
                        report.mdy_only_count += 1;
                    } else if (1..=12).contains(&a) && (1..=12).contains(&b) {
                        report.ambiguous_count += 1;
                    } else {
                        report.other_count += 1;
                    }
                } else {
                    report.other_count += 1;
                }
            }
            _ => report.other_count += 1,
        }
    }
    Ok(report)
}

fn is_iso_date_prefix(t: &str) -> bool {
    let b = t.as_bytes();
    if b.len() < 10 {
        return false;
    }
    let date_ok = b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit);
    date_ok && (b.len() == 10 || matches!(b[10], b'T' | b' '))
}

fn parse_slash_or_dash_date_pair(t: &str) -> Option<(u32, u32)> {
    let sep = if t.contains('/') {
        '/'
    } else if t.contains('-') {
        '-'
    } else {
        return None;
    };
    let mut parts = t.split(sep);
    let p1 = parts.next()?;
    let p2 = parts.next()?;
    let p3 = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if !(1..=2).contains(&p1.len())
        || !(1..=2).contains(&p2.len())
        || !(p3.len() == 2 || p3.len() == 4)
    {
        return None;
    }
    if !p1.bytes().all(|b| b.is_ascii_digit())
        || !p2.bytes().all(|b| b.is_ascii_digit())
        || !p3.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((p1.parse().ok()?, p2.parse().ok()?))
}

/// Report produced by [`detect_mixed_units`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MixedUnitReport {
    pub total_rows: usize,
    pub pure_numeric_count: usize,
    pub unit_or_qualifier_count: usize,
    pub other_string_count: usize,
    /// Up to 10 sample cells carrying attached units or qualifiers.
    pub sample_values: Vec<String>,
}

/// Detects numeric strings with attached units, qualifiers, or inline notes
/// (e.g. `"12.5 g"`, `"42 cm (est.)"`, `">100"`, `"+/- 0.2"`).
pub fn detect_mixed_units(grid: &Grid, col: usize) -> Result<MixedUnitReport, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    let mut report = MixedUnitReport {
        total_rows: grid.len(),
        ..MixedUnitReport::default()
    };
    for row in grid.rows() {
        let Some(cell) = row.get(col) else { continue };
        match cell.value() {
            CellValue::Number(n) if n.is_finite() => report.pure_numeric_count += 1,
            CellValue::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    continue;
                }
                if t.parse::<f64>().is_ok_and(f64::is_finite) {
                    report.pure_numeric_count += 1;
                } else if has_unit_or_qualifier(t) {
                    report.unit_or_qualifier_count += 1;
                    if report.sample_values.len() < 10
                        && !report.sample_values.iter().any(|v| v == t)
                    {
                        report.sample_values.push(t.to_string());
                    }
                } else {
                    report.other_string_count += 1;
                }
            }
            _ => {}
        }
    }
    Ok(report)
}

fn has_unit_or_qualifier(t: &str) -> bool {
    let after_prefix = ["<=", ">=", "+/-", "±", "<", ">", "~", "ca.", "approx."]
        .iter()
        .find_map(|p| t.strip_prefix(p).map(str::trim_start));

    if let Some(rest) = after_prefix {
        if starts_with_number(rest) > 0 {
            return true;
        }
    }

    let num_len = starts_with_number(t);
    if num_len == 0 || num_len >= t.len() {
        return false;
    }
    let tail = t[num_len..].trim();
    if tail.is_empty() {
        return false;
    }
    tail.chars()
        .any(|c| c.is_ascii_alphabetic() || matches!(c, '%' | '°' | 'µ' | 'μ' | '±' | '('))
}

fn starts_with_number(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let digit_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == digit_start {
        return 0;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        let frac_start = i + 1;
        let mut j = frac_start;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > frac_start {
            i = j;
        }
    }
    i
}

/// Report produced by [`detect_excel_corrupted_ids`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdCorruptionReport {
    pub total_rows: usize,
    pub gene_date_like_count: usize,
    pub leading_zero_numeric_count: usize,
    pub unpadded_numeric_count: usize,
    pub has_mixed_leading_zeros: bool,
    pub length_hints: BTreeMap<String, usize>,
    pub sample_gene_dates: Vec<String>,
}

/// Flags gene-symbol/Excel-mangled date strings (`MARCH1`, `SEPT2`,
/// `1-Mar`, `2-Sep`, etc.) and mixed leading-zero numeric-looking IDs
/// with ZIP/ISBN/UPC/ORCID length hints.
pub fn detect_excel_corrupted_ids(
    grid: &Grid,
    col: usize,
) -> Result<IdCorruptionReport, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    let mut report = IdCorruptionReport {
        total_rows: grid.len(),
        ..IdCorruptionReport::default()
    };
    for row in grid.rows() {
        let Some(cell) = row.get(col) else { continue };
        match cell.value() {
            CellValue::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    continue;
                }
                if is_gene_or_excel_date_symbol(t) {
                    report.gene_date_like_count += 1;
                    if report.sample_gene_dates.len() < 10
                        && !report.sample_gene_dates.iter().any(|v| v == t)
                    {
                        report.sample_gene_dates.push(t.to_string());
                    }
                    continue;
                }
                if is_dashed_orcid(t) {
                    *report
                        .length_hints
                        .entry("orcid_dashed".to_string())
                        .or_default() += 1;
                    continue;
                }
                if t.bytes().all(|b| b.is_ascii_digit()) {
                    if t.len() > 1 && t.starts_with('0') {
                        report.leading_zero_numeric_count += 1;
                    } else {
                        report.unpadded_numeric_count += 1;
                    }
                    if let Some(hint) = id_length_hint(t.len()) {
                        *report.length_hints.entry(hint.to_string()).or_default() += 1;
                    }
                }
            }
            CellValue::Number(n) if n.is_finite() && *n >= 0.0 && n.fract() == 0.0 => {
                report.unpadded_numeric_count += 1;
                let digits = format!("{:.0}", n).len();
                if let Some(hint) = id_length_hint(digits) {
                    *report.length_hints.entry(hint.to_string()).or_default() += 1;
                }
            }
            _ => {}
        }
    }
    report.has_mixed_leading_zeros =
        report.leading_zero_numeric_count > 0 && report.unpadded_numeric_count > 0;
    Ok(report)
}

fn id_length_hint(len: usize) -> Option<&'static str> {
    match len {
        5 => Some("zip_5"),
        9 => Some("zip9_len"),
        10 => Some("isbn_10"),
        12 => Some("upc_12"),
        13 => Some("isbn_13_or_ean_13"),
        16 => Some("orcid_digits_16"),
        _ => None,
    }
}

fn is_dashed_orcid(t: &str) -> bool {
    let b = t.as_bytes();
    if b.len() != 19 || b[4] != b'-' || b[9] != b'-' || b[14] != b'-' {
        return false;
    }
    for (i, &ch) in b.iter().enumerate() {
        if matches!(i, 4 | 9 | 14) {
            continue;
        }
        if i == 18 {
            if !ch.is_ascii_digit() && !matches!(ch, b'X' | b'x') {
                return false;
            }
        } else if !ch.is_ascii_digit() {
            return false;
        }
    }
    true
}

fn is_gene_or_excel_date_symbol(t: &str) -> bool {
    let upper = t.to_ascii_uppercase();
    for prefix in ["MARCH", "SEPT", "MAR", "SEP", "OCT", "DEC"] {
        if let Some(rest) = upper.strip_prefix(prefix) {
            if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                return true;
            }
        }
    }
    const MONTHS: [&str; 12] = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ];
    if let Some((a, b)) = upper.split_once('-') {
        let a_day = (1..=2).contains(&a.len())
            && a.bytes().all(|c| c.is_ascii_digit())
            && a.parse::<u32>().is_ok_and(|d| (1..=31).contains(&d));
        let b_day = (1..=2).contains(&b.len())
            && b.bytes().all(|c| c.is_ascii_digit())
            && b.parse::<u32>().is_ok_and(|d| (1..=31).contains(&d));
        if (a_day && MONTHS.contains(&b)) || (b_day && MONTHS.contains(&a)) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;

    fn sample_grid() -> Grid {
        let columns = ColumnModel::new(vec![
            "name".to_string(),
            "age".to_string(),
            "score".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("Alice"),
                CellValue::number(30.0),
                CellValue::number(95.5),
            ]),
            Row::from_values(vec![
                CellValue::string("Bob"),
                CellValue::number(25.0),
                CellValue::Null,
            ]),
            Row::from_values(vec![
                CellValue::string("Alice"),
                CellValue::Null,
                CellValue::number(88.0),
            ]),
            Row::from_values(vec![
                CellValue::string(""),
                CellValue::number(35.0),
                CellValue::error("bad score"),
            ]),
            Row::from_values(vec![
                CellValue::Null,
                CellValue::number(28.0),
                CellValue::number(92.0),
            ]),
        ];
        Grid::with_rows(columns, rows).unwrap()
    }

    #[test]
    fn profile_string_column() {
        let grid = sample_grid();
        let profile = profile_column(&grid, 0, 10).unwrap();
        assert_eq!(profile.name, "name");
        assert_eq!(profile.total_rows, 5);
        assert_eq!(profile.null_count, 1);
        assert_eq!(profile.empty_count, 1);
        assert_eq!(profile.inferred_type, "string");
        assert_eq!(profile.distinct_count, 3); // "Alice", "Bob", ""
        assert!(!profile.top_values.is_empty());
        // "Alice" appears twice — should be top.
        assert_eq!(profile.top_values[0].0, "Alice");
        assert_eq!(profile.top_values[0].1, 2);
    }

    #[test]
    fn profile_numeric_column() {
        let grid = sample_grid();
        let profile = profile_column(&grid, 1, 10).unwrap();
        assert_eq!(profile.name, "age");
        assert_eq!(profile.null_count, 1);
        assert_eq!(profile.inferred_type, "number");
        assert!(profile.numeric_stats.is_some());
        let stats = profile.numeric_stats.unwrap();
        assert_eq!(stats.count, 4);
        assert_eq!(stats.min, 25.0);
        assert_eq!(stats.max, 35.0);
    }

    #[test]
    fn profile_column_with_errors() {
        let grid = sample_grid();
        let profile = profile_column(&grid, 2, 10).unwrap();
        assert_eq!(profile.name, "score");
        assert_eq!(profile.null_count, 1);
        assert_eq!(profile.error_count, 1);
        assert!(profile.has_issues());
    }

    #[test]
    fn profile_grid_all_columns() {
        let grid = sample_grid();
        let profiles = profile_grid(&grid).unwrap();
        assert_eq!(profiles.len(), 3);
        assert_eq!(profiles[0].name, "name");
        assert_eq!(profiles[1].name, "age");
        assert_eq!(profiles[2].name, "score");
    }

    #[test]
    fn profile_out_of_bounds() {
        let grid = sample_grid();
        assert!(profile_column(&grid, 99, 10).is_err());
    }

    #[test]
    fn null_percent_calculation() {
        let grid = sample_grid();
        let profile = profile_column(&grid, 0, 10).unwrap();
        // 1 null out of 5 rows = 20%
        assert!((profile.null_percent() - 20.0).abs() < 0.01);
    }

    #[test]
    fn format_profile_output() {
        let grid = sample_grid();
        let profile = profile_column(&grid, 0, 10).unwrap();
        let text = format_profile(&profile);
        assert!(text.contains("name"));
        assert!(text.contains("string"));
        assert!(text.contains("distinct"));
    }

    #[test]
    fn empty_grid_profile() {
        let columns = ColumnModel::new(vec!["a".to_string()]).unwrap();
        let grid = Grid::new(columns);
        let profile = profile_column(&grid, 0, 10).unwrap();
        assert_eq!(profile.total_rows, 0);
        assert_eq!(profile.null_count, 0);
        assert_eq!(profile.null_percent(), 0.0);
    }

    #[test]
    fn mixed_type_column() {
        let columns = ColumnModel::new(vec!["mixed".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::number(1.0)]),
            Row::from_values(vec![CellValue::string("text")]),
            Row::from_values(vec![CellValue::boolean(true)]),
        ];
        let grid = Grid::with_rows(columns, rows).unwrap();
        let profile = profile_column(&grid, 0, 10).unwrap();
        assert_eq!(profile.inferred_type, "mixed");
    }

    // detect missing sentinels keeps zero distinct
    #[test]
    fn detect_miss_sentinels_keeps_zero() {
        let columns = ColumnModel::new(vec!["v".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::number(0.0)]),
            Row::from_values(vec![CellValue::number(-99.0)]),
            Row::from_values(vec![CellValue::string("-999")]),
            Row::from_values(vec![CellValue::string("N/A")]),
            Row::from_values(vec![CellValue::string("na")]),
            Row::from_values(vec![CellValue::string("NULL")]),
            Row::from_values(vec![CellValue::string("null")]),
            Row::from_values(vec![CellValue::string(".")]),
            Row::from_values(vec![CellValue::string("..")]),
            Row::from_values(vec![CellValue::string("-")]),
            Row::from_values(vec![CellValue::string("   ")]),
            Row::from_values(vec![CellValue::Null]),
        ];
        let grid = Grid::with_rows(columns, rows).unwrap();
        let rep = detect_missing_sentinels(&grid, 0).unwrap();
        assert_eq!(rep.numeric_zero_count, 1);
        assert_eq!(rep.null_count, 1);
        assert_eq!(rep.whitespace_count, 1);
        assert_eq!(rep.total_sentinels(), 9);
        assert_eq!(rep.sentinel_counts.get("-99"), Some(&1));
        assert_eq!(rep.sentinel_counts.get("N/A"), Some(&1));
        assert!(detect_missing_sentinels(&grid, 5).is_err());
    }

    // detect ambiguous dates classifies all formats
    #[test]
    fn detect_ambiguous_dates_classifies_fmts() {
        let columns = ColumnModel::new(vec!["d".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("2024-03-15")]),
            Row::from_values(vec![CellValue::string("25/04/2024")]),
            Row::from_values(vec![CellValue::string("04/25/2024")]),
            Row::from_values(vec![CellValue::string("04/05/2024")]),
            Row::from_values(vec![CellValue::number(45321.0)]),
            Row::from_values(vec![CellValue::string("not-a-date")]),
        ];
        let grid = Grid::with_rows(columns, rows).unwrap();
        let rep = detect_ambiguous_dates(&grid, 0).unwrap();
        assert_eq!(rep.iso_count, 1);
        assert_eq!(rep.dmy_only_count, 1);
        assert_eq!(rep.mdy_only_count, 1);
        assert_eq!(rep.ambiguous_count, 1);
        assert_eq!(rep.excel_serial_count, 1);
        assert_eq!(rep.other_count, 1);
    }

    // detect mixed units flags qualifiers and units
    #[test]
    fn detect_mixed_units_flags_qualifiers() {
        let columns = ColumnModel::new(vec!["m".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::number(10.0)]),
            Row::from_values(vec![CellValue::string("12.5 g")]),
            Row::from_values(vec![CellValue::string("42 cm (est.)")]),
            Row::from_values(vec![CellValue::string(">100")]),
            Row::from_values(vec![CellValue::string("+/- 0.2")]),
            Row::from_values(vec![CellValue::string("plain text")]),
        ];
        let grid = Grid::with_rows(columns, rows).unwrap();
        let rep = detect_mixed_units(&grid, 0).unwrap();
        assert_eq!(rep.pure_numeric_count, 1);
        assert_eq!(rep.unit_or_qualifier_count, 4);
        assert_eq!(rep.other_string_count, 1);
        assert_eq!(rep.sample_values.len(), 4);
    }

    // detect excel corrupted ids flags genes and leading zeros
    #[test]
    fn detect_excel_corrupted_ids_flags_genes() {
        let columns = ColumnModel::new(vec!["id".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("MARCH1")]),
            Row::from_values(vec![CellValue::string("SEPT2")]),
            Row::from_values(vec![CellValue::string("1-Mar")]),
            Row::from_values(vec![CellValue::string("02138")]),
            Row::from_values(vec![CellValue::number(94105.0)]),
            Row::from_values(vec![CellValue::string("0000-0002-1825-0097")]),
            Row::from_values(vec![CellValue::string("0123456789012")]),
        ];
        let grid = Grid::with_rows(columns, rows).unwrap();
        let rep = detect_excel_corrupted_ids(&grid, 0).unwrap();
        assert_eq!(rep.gene_date_like_count, 3);
        assert_eq!(rep.leading_zero_numeric_count, 2);
        assert_eq!(rep.unpadded_numeric_count, 1);
        assert!(rep.has_mixed_leading_zeros);
        assert_eq!(rep.length_hints.get("zip_5"), Some(&2));
        assert_eq!(rep.length_hints.get("orcid_dashed"), Some(&1));
        assert_eq!(rep.length_hints.get("isbn_13_or_ean_13"), Some(&1));
    }
}
