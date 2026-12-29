//! Pure-Rust, zero-new-dependency pivot tables, saved facet presets,
//! bounded word-level cell text diff, and in-place grid whitespace trimming.
//!
//! Zero `unsafe`, zero network calls, zero recursion, and `wasm32`-clean.
//! Hand-written JSON serialization against `serde_json::Value` keeps
//! `refiners-core` free of a direct `serde` derive dependency.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;

/// Maximum serialized byte length for a preset name.
pub const MAX_PRESET_NAME_BYTES: usize = 128;
/// Maximum serialized byte length for a preset kind tag.
pub const MAX_PRESET_KIND_BYTES: usize = 64;
/// Maximum serialized JSON byte length for preset parameters.
pub const MAX_PRESET_PARAMS_BYTES: usize = 16 * 1024;
/// Maximum middle-section token count per side for exact LCS diff (`N*M <= 128^2`).
const MAX_DIFF_TOKENS: usize = 128;

// ----- Pivot table --------------------------------------------------------

/// Aggregation mode supported by [`compute_pivot`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PivotAgg {
    Count,
    Sum,
    Mean,
    Min,
    Max,
}

/// Aggregated cross-tab result returned by [`compute_pivot`].
#[derive(Clone, Debug, PartialEq)]
pub struct PivotTable {
    pub row_labels: Vec<String>,
    pub col_labels: Vec<String>,
    pub cells: Vec<Vec<Option<f64>>>,
    pub skipped: usize,
    pub truncated: bool,
}

impl PivotTable {
    /// Serializes this pivot table to JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "row_labels": self.row_labels,
            "col_labels": self.col_labels,
            "cells": self.cells,
            "skipped": self.skipped,
            "truncated": self.truncated,
        })
    }
}

#[derive(Default)]
struct CellAcc {
    count: usize,
    sum: f64,
    min: f64,
    max: f64,
}

impl CellAcc {
    fn push_count(&mut self) {
        self.count += 1;
    }

    fn push_num(&mut self, v: f64) {
        if self.count == 0 {
            self.min = v;
            self.max = v;
        } else {
            self.min = self.min.min(v);
            self.max = self.max.max(v);
        }
        self.sum += v;
        self.count += 1;
    }

    fn finish(&self, agg: PivotAgg) -> Option<f64> {
        if self.count == 0 {
            return None;
        }
        let val = match agg {
            PivotAgg::Count => self.count as f64,
            PivotAgg::Sum => self.sum,
            PivotAgg::Mean => self.sum / self.count as f64,
            PivotAgg::Min => self.min,
            PivotAgg::Max => self.max,
        };
        if val.is_finite() {
            Some(val)
        } else {
            None
        }
    }
}

fn cell_label(val: &CellValue) -> Option<String> {
    match val {
        CellValue::Null | CellValue::Error(_) => None,
        CellValue::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        }
        other => Some(other.to_string()),
    }
}

fn cell_finite_f64(val: &CellValue) -> Option<f64> {
    match val {
        CellValue::Number(n) if n.is_finite() => Some(*n),
        CellValue::String(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    }
}

/// Computes a bounded cross-tab pivot table with deterministic sorted labels.
///
/// `Sum`, `Mean`, `Min`, and `Max` require `val_col.is_some()`. Cells with
/// blank/error labels or non-numeric/non-finite values increment `skipped`.
pub fn compute_pivot(
    grid: &Grid,
    row_col: usize,
    pivot_col: usize,
    val_col: Option<usize>,
    agg: PivotAgg,
    max_rows: usize,
    max_cols: usize,
) -> Result<PivotTable, RefineError> {
    let width = grid.column_model().len();
    for col in [row_col, pivot_col] {
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: col,
                len: width,
            });
        }
    }
    if let Some(vc) = val_col {
        if vc >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: vc,
                len: width,
            });
        }
    } else if !matches!(agg, PivotAgg::Count) {
        return Err(RefineError::Expression(
            "numeric pivot aggregation requires val_col".to_string(),
        ));
    }

    let row_cap = max_rows.max(1);
    let col_cap = max_cols.max(1);

    let mut row_set: BTreeSet<String> = BTreeSet::new();
    let mut col_set: BTreeSet<String> = BTreeSet::new();
    let mut accs: BTreeMap<(String, String), CellAcc> = BTreeMap::new();
    let mut skipped = 0usize;

    for row in grid.rows() {
        let Some(rk) = row.get(row_col).and_then(|c| cell_label(c.value())) else {
            skipped += 1;
            continue;
        };
        let Some(ck) = row.get(pivot_col).and_then(|c| cell_label(c.value())) else {
            skipped += 1;
            continue;
        };
        if matches!(agg, PivotAgg::Count) {
            accs.entry((rk.clone(), ck.clone()))
                .or_default()
                .push_count();
        } else {
            let vc = val_col.expect("validated above");
            let Some(num) = row.get(vc).and_then(|c| cell_finite_f64(c.value())) else {
                skipped += 1;
                continue;
            };
            accs.entry((rk.clone(), ck.clone()))
                .or_default()
                .push_num(num);
        }
        row_set.insert(rk);
        col_set.insert(ck);
    }

    let truncated = row_set.len() > row_cap || col_set.len() > col_cap;
    let row_labels: Vec<String> = row_set.into_iter().take(row_cap).collect();
    let col_labels: Vec<String> = col_set.into_iter().take(col_cap).collect();

    let mut cells = Vec::with_capacity(row_labels.len());
    for rl in &row_labels {
        let mut line = Vec::with_capacity(col_labels.len());
        for cl in &col_labels {
            let v = accs
                .get(&(rl.clone(), cl.clone()))
                .and_then(|a| a.finish(agg));
            line.push(v);
        }
        cells.push(line);
    }

    Ok(PivotTable {
        row_labels,
        col_labels,
        cells,
        skipped,
        truncated,
    })
}

// ----- Saved facet presets ------------------------------------------------

/// Portable saved facet configuration (hand-rolled JSON matching
/// `refiners-core`'s zero-`serde`-derive policy).
#[derive(Clone, Debug, PartialEq)]
pub struct SavedFacetPreset {
    pub name: String,
    pub column: usize,
    pub kind: String,
    pub params: Value,
}

impl SavedFacetPreset {
    /// Serializes this preset to a JSON object.
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "column": self.column,
            "kind": self.kind,
            "params": self.params,
        })
    }

    /// Parses a preset from JSON, rejecting unknown fields (equivalent to
    /// `deny_unknown_fields`) and validating bounds.
    pub fn from_json(val: &Value) -> Result<Self, RefineError> {
        let obj = val.as_object().ok_or_else(|| {
            RefineError::Expression("facet preset must be a JSON object".to_string())
        })?;
        for k in obj.keys() {
            if !matches!(k.as_str(), "name" | "column" | "kind" | "params") {
                return Err(RefineError::Expression(format!(
                    "unknown field {k:?} in facet preset"
                )));
            }
        }
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RefineError::Expression("facet preset requires string 'name'".to_string()))?
            .to_string();
        let column = obj
            .get("column")
            .and_then(Value::as_u64)
            .ok_or_else(|| RefineError::Expression("facet preset requires integer 'column'".to_string()))?
            as usize;
        let kind = obj
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| RefineError::Expression("facet preset requires string 'kind'".to_string()))?
            .to_string();
        let params = obj.get("params").cloned().unwrap_or(Value::Null);
        let preset = Self {
            name,
            column,
            kind,
            params,
        };
        validate_facet_preset(&preset)?;
        Ok(preset)
    }
}

/// Validates a [`SavedFacetPreset`]'s name, kind, and serialized params size.
pub fn validate_facet_preset(p: &SavedFacetPreset) -> Result<(), RefineError> {
    let name = p.name.trim();
    if name.is_empty() || p.name.len() > MAX_PRESET_NAME_BYTES {
        return Err(RefineError::Expression(format!(
            "preset name must be non-empty and <= {MAX_PRESET_NAME_BYTES} bytes"
        )));
    }
    if p.name.bytes().any(|b| b.is_ascii_control()) {
        return Err(RefineError::Expression(
            "preset name must not contain control characters".to_string(),
        ));
    }
    let kind = p.kind.trim();
    if kind.is_empty() || p.kind.len() > MAX_PRESET_KIND_BYTES {
        return Err(RefineError::Expression(format!(
            "preset kind must be non-empty and <= {MAX_PRESET_KIND_BYTES} bytes"
        )));
    }
    if !kind
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(RefineError::Expression(
            "preset kind may only contain ASCII alphanumeric, '_', or '-'".to_string(),
        ));
    }
    if p.column >= crate::importer::MAX_COLUMNS {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: p.column,
            len: crate::importer::MAX_COLUMNS,
        });
    }
    let params_len = p.params.to_string().len();
    if params_len > MAX_PRESET_PARAMS_BYTES {
        return Err(RefineError::Expression(format!(
            "preset params exceed {MAX_PRESET_PARAMS_BYTES} bytes (got {params_len})"
        )));
    }
    Ok(())
}

// ----- Bounded word-level cell text diff ----------------------------------

/// Single diff operation returned by [`cell_text_diff`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffOp {
    Eq(String),
    Del(String),
    Ins(String),
}

fn tokenize_diff(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = s[i..].chars().next().expect("valid utf-8");
        let is_ws = ch.is_whitespace();
        let next_start = i + ch.len_utf8();
        if i == start {
            i = next_start;
            continue;
        }
        let prev_ws = s[start..].chars().next().is_some_and(char::is_whitespace);
        if is_ws != prev_ws {
            out.push(&s[start..i]);
            start = i;
        }
        i = next_start;
    }
    if start < bytes.len() {
        out.push(&s[start..]);
    }
    out
}

fn push_diff(ops: &mut Vec<DiffOp>, op: DiffOp) {
    match (ops.last_mut(), &op) {
        (Some(DiffOp::Eq(prev)), DiffOp::Eq(s)) => prev.push_str(s),
        (Some(DiffOp::Del(prev)), DiffOp::Del(s)) => prev.push_str(s),
        (Some(DiffOp::Ins(prev)), DiffOp::Ins(s)) => prev.push_str(s),
        _ => ops.push(op),
    }
}

/// Computes a bounded word/whitespace-token diff between `left` and `right`.
///
/// Strips common prefix and suffix tokens in O(n). When the remaining middle
/// slices satisfy `m * n <= 128 * 128`, runs an exact flat-table LCS diff;
/// otherwise falls back to `Del(mid_left)` + `Ins(mid_right)` to prevent
/// O(n*m) blowups.
pub fn cell_text_diff(left: &str, right: &str) -> Vec<DiffOp> {
    if left == right {
        return if left.is_empty() {
            Vec::new()
        } else {
            vec![DiffOp::Eq(left.to_string())]
        };
    }

    let a = tokenize_diff(left);
    let b = tokenize_diff(right);

    let mut prefix = 0usize;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix + prefix < a.len()
        && suffix + prefix < b.len()
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mid_a = &a[prefix..a.len() - suffix];
    let mid_b = &b[prefix..b.len() - suffix];

    let mut ops = Vec::new();
    if prefix > 0 {
        push_diff(&mut ops, DiffOp::Eq(a[..prefix].concat()));
    }

    if !mid_a.is_empty() || !mid_b.is_empty() {
        let m = mid_a.len();
        let n = mid_b.len();
        if m == 0 {
            push_diff(&mut ops, DiffOp::Ins(mid_b.concat()));
        } else if n == 0 {
            push_diff(&mut ops, DiffOp::Del(mid_a.concat()));
        } else if m.saturating_mul(n) > MAX_DIFF_TOKENS * MAX_DIFF_TOKENS {
            // Bounded fallback: no O(n*m) blowup on large edits.
            push_diff(&mut ops, DiffOp::Del(mid_a.concat()));
            push_diff(&mut ops, DiffOp::Ins(mid_b.concat()));
        } else {
            let cols = n + 1;
            let mut dp = vec![0u32; (m + 1) * cols];
            for i in (0..m).rev() {
                for j in (0..n).rev() {
                    dp[i * cols + j] = if mid_a[i] == mid_b[j] {
                        dp[(i + 1) * cols + (j + 1)] + 1
                    } else {
                        dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
                    };
                }
            }
            let (mut i, mut j) = (0usize, 0usize);
            while i < m && j < n {
                if mid_a[i] == mid_b[j] {
                    push_diff(&mut ops, DiffOp::Eq(mid_a[i].to_string()));
                    i += 1;
                    j += 1;
                } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                    push_diff(&mut ops, DiffOp::Del(mid_a[i].to_string()));
                    i += 1;
                } else {
                    push_diff(&mut ops, DiffOp::Ins(mid_b[j].to_string()));
                    j += 1;
                }
            }
            while i < m {
                push_diff(&mut ops, DiffOp::Del(mid_a[i].to_string()));
                i += 1;
            }
            while j < n {
                push_diff(&mut ops, DiffOp::Ins(mid_b[j].to_string()));
                j += 1;
            }
        }
    }

    if suffix > 0 {
        push_diff(&mut ops, DiffOp::Eq(a[a.len() - suffix..].concat()));
    }
    ops
}

// ----- In-place grid whitespace trimmer -----------------------------------

/// Trims leading and trailing Unicode whitespace across every `String` cell
/// in `grid`, returning the number of cells changed. Performs zero
/// allocation when cells are already trimmed.
pub fn trim_all_cells(grid: &mut Grid) -> usize {
    let width = grid.column_model().len();
    let row_count = grid.len();
    let mut changed = 0usize;
    for r in 0..row_count {
        let Ok(row) = grid.row_mut(r) else {
            continue;
        };
        for c in 0..width {
            let Some(cell) = row.get_mut(c) else {
                continue;
            };
            if let CellValue::String(s) = cell.value_mut() {
                let trimmed = s.trim();
                let new_len = trimmed.len();
                if new_len != s.len() {
                    let lead = s.len() - s.trim_start().len();
                    s.truncate(lead + new_len);
                    if lead > 0 {
                        let _ = s.drain(..lead);
                    }
                    changed += 1;
                }
            }
        }
    }
    changed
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

    // Checks pivot aggregations, sorting, OOB, and truncation caps.
    #[test]
    fn pivot_aggs_and_caps() {
        let g = make_grid(
            &["dept", "q", "rev"],
            vec![
                vec![CellValue::string("Eng"), CellValue::string("Q1"), CellValue::number(10.0)],
                vec![CellValue::string("Eng"), CellValue::string("Q1"), CellValue::number(20.0)],
                vec![CellValue::string("Sales"), CellValue::string("Q2"), CellValue::number(5.0)],
                vec![CellValue::string("Sales"), CellValue::string("Q2"), CellValue::Null],
            ],
        );
        let sum = compute_pivot(&g, 0, 1, Some(2), PivotAgg::Sum, 10, 10).unwrap();
        assert_eq!(sum.row_labels, vec!["Eng", "Sales"]);
        assert_eq!(sum.col_labels, vec!["Q1", "Q2"]);
        assert_eq!(sum.cells[0][0], Some(30.0));
        assert_eq!(sum.cells[1][1], Some(5.0));
        assert_eq!(sum.skipped, 1);
        assert!(!sum.truncated);

        let mean = compute_pivot(&g, 0, 1, Some(2), PivotAgg::Mean, 10, 10).unwrap();
        assert_eq!(mean.cells[0][0], Some(15.0));
        let min = compute_pivot(&g, 0, 1, Some(2), PivotAgg::Min, 10, 10).unwrap();
        assert_eq!(min.cells[0][0], Some(10.0));
        let max = compute_pivot(&g, 0, 1, Some(2), PivotAgg::Max, 10, 10).unwrap();
        assert_eq!(max.cells[0][0], Some(20.0));
        let cnt = compute_pivot(&g, 0, 1, None, PivotAgg::Count, 10, 10).unwrap();
        assert_eq!(cnt.cells[0][0], Some(2.0));

        let capped = compute_pivot(&g, 0, 1, None, PivotAgg::Count, 1, 10).unwrap();
        assert!(capped.truncated);
        assert_eq!(capped.row_labels.len(), 1);
        assert!(compute_pivot(&g, 0, 1, None, PivotAgg::Sum, 10, 10).is_err());
        assert!(compute_pivot(&g, 9, 1, None, PivotAgg::Count, 10, 10).is_err());
    }

    // Verifies facet preset JSON round-trip and validation guards.
    #[test]
    fn facet_preset_validation() {
        let p = SavedFacetPreset {
            name: "Top Cities".to_string(),
            column: 2,
            kind: "text".to_string(),
            params: json!({"limit": 20}),
        };
        assert!(validate_facet_preset(&p).is_ok());
        let decoded = SavedFacetPreset::from_json(&p.to_json()).unwrap();
        assert_eq!(decoded, p);

        assert!(SavedFacetPreset::from_json(&json!({
            "name": "x", "column": 0, "kind": "text", "extra": true
        }))
        .is_err());
        assert!(validate_facet_preset(&SavedFacetPreset {
            name: "  ".to_string(),
            column: 0,
            kind: "text".to_string(),
            params: Value::Null,
        })
        .is_err());
    }

    // Checks exact word LCS diff and large-input cap fallback.
    #[test]
    fn cell_diff_lcs_and_cap() {
        let ops = cell_text_diff("the quick brown fox", "the slow brown dog");
        assert_eq!(
            ops,
            vec![
                DiffOp::Eq("the ".to_string()),
                DiffOp::Del("quick".to_string()),
                DiffOp::Ins("slow".to_string()),
                DiffOp::Eq(" brown ".to_string()),
                DiffOp::Del("fox".to_string()),
                DiffOp::Ins("dog".to_string()),
            ]
        );
        assert!(cell_text_diff("", "").is_empty());

        let left = (0..160).map(|i| format!("a{i}")).collect::<Vec<_>>().join(" ");
        let right = (0..160).map(|i| format!("b{i}")).collect::<Vec<_>>().join(" ");
        let big = cell_text_diff(&left, &right);
        assert_eq!(big.len(), 2);
        assert!(matches!(&big[0], DiffOp::Del(_)));
        assert!(matches!(&big[1], DiffOp::Ins(_)));
    }

    // Checks in-place trimming counts changes and leaves clean cells alone.
    #[test]
    fn trim_all_cells_noop_safe() {
        let mut g = make_grid(
            &["a", "b"],
            vec![
                vec![CellValue::string("  hi "), CellValue::string("clean")],
                vec![CellValue::number(42.0), CellValue::string("\t\n")],
            ],
        );
        assert_eq!(trim_all_cells(&mut g), 2);
        assert_eq!(g.row(0).unwrap().get(0).unwrap().value(), &CellValue::string("hi"));
        assert_eq!(g.row(1).unwrap().get(1).unwrap().value(), &CellValue::string(""));
        assert_eq!(trim_all_cells(&mut g), 0);
    }
}
