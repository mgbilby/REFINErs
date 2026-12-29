//! Pure-Rust bounded vCard (`.vcf` 3.0 / 4.0) importer plus HR org-chart
//! and effective-date overlap validators.
//!
//! Zero new dependencies, zero `unsafe`, zero recursion (iterative 3-color
//! DFS only), and `wasm32`-clean.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

const VCARD_COLUMNS: [&str; 11] = [
    "fn", "n", "org", "title", "email", "tel", "adr", "bday", "url", "note", "uid",
];

fn opt_cell(s: String) -> CellValue {
    if s.is_empty() {
        CellValue::Null
    } else {
        CellValue::String(s)
    }
}

/// Unfolds RFC 2426 / 6350 folded lines (leading single space or tab).
fn unfold_vcard_lines(input: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in input.lines() {
        let line = raw.trim_end_matches('\r');
        if let Some(cont) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            if let Some(prev) = lines.last_mut() {
                prev.push_str(cont);
                continue;
            }
        }
        lines.push(line.to_string());
    }
    lines
}

fn unescape_vcard_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(',') => out.push(','),
                Some(';') => out.push(';'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Imports vCard 3.0 / 4.0 contacts (`BEGIN:VCARD`..`END:VCARD`) into a
/// [`Grid`] with 11 deterministic columns.
pub fn import_vcard(input: &str) -> Result<Grid, RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(RefineError::CsvParse(format!(
            "vCard error: input exceeds the byte limit of {MAX_IMPORT_BYTES} (got {})",
            input.len()
        )));
    }
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    let lines = unfold_vcard_lines(text);

    let mut cards: Vec<BTreeMap<String, Vec<String>>> = Vec::new();
    let mut current: Option<BTreeMap<String, Vec<String>>> = None;

    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("BEGIN:VCARD") {
            current = Some(BTreeMap::new());
            continue;
        }
        if trimmed.eq_ignore_ascii_case("END:VCARD") {
            if let Some(card) = current.take() {
                cards.push(card);
                if cards.len() > MAX_IMPORT_ROWS {
                    return Err(RefineError::CsvParse(format!(
                        "vCard error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
                        cards.len()
                    )));
                }
            }
            continue;
        }
        let Some(card) = current.as_mut() else {
            continue;
        };
        let Some((lhs, rhs)) = line.split_once(':') else {
            continue;
        };
        // Strip optional property group (e.g. `item1.EMAIL;...`).
        let name_part = lhs.split(';').next().unwrap_or("");
        let prop = name_part
            .rsplit_once('.')
            .map(|(_, p)| p)
            .unwrap_or(name_part)
            .trim()
            .to_ascii_lowercase();
        if !VCARD_COLUMNS.contains(&prop.as_str()) {
            continue;
        }
        let unescaped = unescape_vcard_value(rhs.trim());
        if !unescaped.is_empty() {
            card.entry(prop).or_default().push(unescaped);
        }
    }

    if cards.is_empty() {
        return Err(RefineError::CsvParse(
            "vCard error: no vCard records found".to_string(),
        ));
    }
    let total_cells = (cards.len() as u64)
        .checked_mul(VCARD_COLUMNS.len() as u64)
        .ok_or_else(|| RefineError::CsvParse("vCard error: cell count overflows u64".to_string()))?;
    if total_cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "vCard error: import exceeds the total cells limit of {MAX_TOTAL_CELLS} (got {total_cells})"
        )));
    }

    let column_model =
        ColumnModel::new(VCARD_COLUMNS.iter().map(|s| (*s).to_string()).collect())?;
    let mut rows = Vec::with_capacity(cards.len());
    for card in cards {
        let mut cells = Vec::with_capacity(VCARD_COLUMNS.len());
        for col in VCARD_COLUMNS {
            let cell = match card.get(col) {
                Some(vals) if !vals.is_empty() => opt_cell(vals.join("; ")),
                _ => CellValue::Null,
            };
            cells.push(cell);
        }
        rows.push(Row::from_values(cells));
    }
    Grid::with_rows(column_model, rows)
}

// ----- HR org-chart validator ---------------------------------------------

/// Validation report returned by [`validate_org_chart`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OrgChartReport {
    pub missing_managers: Vec<String>,
    pub self_managers: Vec<String>,
    pub cycles: Vec<String>,
    pub duplicate_ids: Vec<String>,
}

impl OrgChartReport {
    /// Serializes this report to JSON for HTTP/MCP responses.
    pub fn to_json(&self) -> Value {
        json!({
            "missing_managers": self.missing_managers,
            "self_managers": self.self_managers,
            "cycles": self.cycles,
            "duplicate_ids": self.duplicate_ids,
        })
    }
}

fn cell_trimmed_text(grid: &Grid, row_idx: usize, col: usize) -> &str {
    match grid
        .row(row_idx)
        .ok()
        .and_then(|r| r.get(col))
        .map(|c| c.value())
    {
        Some(CellValue::String(s)) => s.trim(),
        _ => "",
    }
}

/// Validates an employee org chart (`id_col` → `manager_col`):
/// flags duplicate employee IDs, missing managers, self-managers, and
/// reporting cycles (iterative 3-color DFS, zero recursion).
pub fn validate_org_chart(
    grid: &Grid,
    id_col: usize,
    manager_col: usize,
) -> Result<OrgChartReport, RefineError> {
    let width = grid.column_model().len();
    if id_col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: id_col,
            len: width,
        });
    }
    if manager_col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: manager_col,
            len: width,
        });
    }

    let mut report = OrgChartReport::default();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut dups: BTreeSet<String> = BTreeSet::new();
    let mut mgr_map: BTreeMap<String, String> = BTreeMap::new();

    for r in 0..grid.len() {
        let id = cell_trimmed_text(grid, r, id_col);
        if id.is_empty() {
            continue;
        }
        if !seen.insert(id.to_string()) {
            dups.insert(id.to_string());
        }
        let mgr = cell_trimmed_text(grid, r, manager_col);
        if !mgr.is_empty() {
            mgr_map.entry(id.to_string()).or_insert_with(|| mgr.to_string());
        }
    }
    report.duplicate_ids = dups.into_iter().collect();

    let mut missing: BTreeSet<String> = BTreeSet::new();
    let mut self_mgrs: BTreeSet<String> = BTreeSet::new();
    for (emp, mgr) in &mgr_map {
        if emp == mgr {
            self_mgrs.insert(emp.clone());
        } else if !seen.contains(mgr) {
            missing.insert(format!("{emp} -> {mgr}"));
        }
    }
    report.self_managers = self_mgrs.into_iter().collect();
    report.missing_managers = missing.into_iter().collect();

    // Iterative 3-color DFS along employee -> manager edges.
    let nodes: Vec<String> = seen.into_iter().collect();
    let node_idx: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let mut color = vec![0u8; nodes.len()];
    let mut cycles: BTreeSet<String> = BTreeSet::new();

    for start in 0..nodes.len() {
        if color[start] != 0 {
            continue;
        }
        color[start] = 1;
        let mut stack: Vec<usize> = vec![start];
        while let Some(&u) = stack.last() {
            let next = mgr_map
                .get(nodes[u].as_str())
                .and_then(|m| node_idx.get(m.as_str()).copied());
            match next {
                Some(v) if v == u => {
                    // Self-manager already reported separately.
                    color[u] = 2;
                    stack.pop();
                }
                Some(v) if color[v] == 1 => {
                    cycles.insert(format!("{} -> {}", nodes[u], nodes[v]));
                    color[u] = 2;
                    stack.pop();
                }
                Some(v) if color[v] == 0 => {
                    color[v] = 1;
                    stack.push(v);
                }
                _ => {
                    color[u] = 2;
                    stack.pop();
                }
            }
        }
    }
    report.cycles = cycles.into_iter().collect();
    Ok(report)
}

// ----- Effective-date overlap detector ------------------------------------

/// Validation report returned by [`detect_effective_date_overlaps`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DateOverlapReport {
    pub overlaps: Vec<String>,
    pub invalid_ranges: Vec<String>,
}

impl DateOverlapReport {
    /// Serializes this report to JSON for HTTP/MCP responses.
    pub fn to_json(&self) -> Value {
        json!({
            "overlaps": self.overlaps,
            "invalid_ranges": self.invalid_ranges,
        })
    }
}

/// Parses an ISO-8601 date prefix `YYYY-MM-DD` into a compact comparable `u32`.
fn parse_iso_ymd(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: u32 = s[0..4].parse().ok()?;
    let m: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(y * 10_000 + m * 100 + d)
}

fn format_ymd(ymd: u32) -> String {
    let y = ymd / 10_000;
    let m = (ymd % 10_000) / 100;
    let d = ymd % 100;
    format!("{y:04}-{m:02}-{d:02}")
}

/// Detects overlapping effective-date intervals (`[start, end]`, inclusive)
/// per entity. Blank `end_col` cells represent open-ended future intervals.
pub fn detect_effective_date_overlaps(
    grid: &Grid,
    entity_col: usize,
    start_col: usize,
    end_col: usize,
) -> Result<DateOverlapReport, RefineError> {
    let width = grid.column_model().len();
    for col in [entity_col, start_col, end_col] {
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: col,
                len: width,
            });
        }
    }

    let mut report = DateOverlapReport::default();
    let mut intervals: BTreeMap<String, Vec<(u32, Option<u32>)>> = BTreeMap::new();

    for r in 0..grid.len() {
        let entity = cell_trimmed_text(grid, r, entity_col);
        if entity.is_empty() {
            continue;
        }
        let s_raw = cell_trimmed_text(grid, r, start_col);
        let e_raw = cell_trimmed_text(grid, r, end_col);
        let Some(start) = parse_iso_ymd(s_raw) else {
            report
                .invalid_ranges
                .push(format!("{entity}: invalid start date '{s_raw}'"));
            continue;
        };
        let end = if e_raw.is_empty() {
            None
        } else {
            match parse_iso_ymd(e_raw) {
                Some(v) => Some(v),
                None => {
                    report
                        .invalid_ranges
                        .push(format!("{entity}: invalid end date '{e_raw}'"));
                    continue;
                }
            }
        };
        if let Some(e) = end {
            if e < start {
                report.invalid_ranges.push(format!(
                    "{entity}: end '{e_raw}' precedes start '{s_raw}'"
                ));
                continue;
            }
        }
        intervals
            .entry(entity.to_string())
            .or_default()
            .push((start, end));
    }

    for (entity, mut ranges) in intervals {
        ranges.sort_by_key(|&(s, e)| (s, e.unwrap_or(u32::MAX)));
        for pair in ranges.windows(2) {
            let (s1, e1) = pair[0];
            let (s2, e2) = pair[1];
            let end1 = e1.unwrap_or(u32::MAX);
            if s2 <= end1 {
                let e1_str = e1.map(format_ymd).unwrap_or_else(|| "open".to_string());
                let e2_str = e2.map(format_ymd).unwrap_or_else(|| "open".to_string());
                report.overlaps.push(format!(
                    "{entity}: {}..{} overlaps {}..{}",
                    format_ymd(s1),
                    e1_str,
                    format_ymd(s2),
                    e2_str
                ));
            }
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_grid(cols: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(cols.iter().map(|s| (*s).to_string()).collect()).unwrap();
        let grid_rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, grid_rows).unwrap()
    }

    // vcard unfolds unescapes strips params and joins multi
    #[test]
    fn vcard_unfolds_unescapes_strips_params() {
        let vcf = concat!(
            "BEGIN:VCARD\r\n",
            "VERSION:3.0\r\n",
            "FN:Ada Lovelace\r\n",
            "N:Lovelace;Ada;;;\r\n",
            "ORG:Analytical Engine\\, Ltd.\r\n",
            "TITLE:Mathematician\r\n",
            "item1.EMAIL;TYPE=WORK:ada@work.example\r\n",
            "EMAIL;TYPE=HOME:ada@home.example\r\n",
            "TEL;TYPE=WORK,VOICE:+44-20-7946-0958\r\n",
            "TEL;TYPE=CELL:+44-7700-900077\r\n",
            "NOTE:Line one\\nLine\r\n",
            "  two\\; done\r\n",
            "END:VCARD\r\n",
        );
        let grid = import_vcard(vcf).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(grid.column_model().len(), 11);
        let r0 = grid.row(0).unwrap();
        assert_eq!(
            r0.get(0).unwrap().value(),
            &CellValue::string("Ada Lovelace")
        );
        assert_eq!(
            r0.get(2).unwrap().value(),
            &CellValue::string("Analytical Engine, Ltd.")
        );
        assert_eq!(
            r0.get(4).unwrap().value(),
            &CellValue::string("ada@work.example; ada@home.example")
        );
        assert_eq!(
            r0.get(5).unwrap().value(),
            &CellValue::string("+44-20-7946-0958; +44-7700-900077")
        );
        assert_eq!(
            r0.get(9).unwrap().value(),
            &CellValue::string("Line one\nLine two; done")
        );
        assert!(import_vcard("not a vcard").is_err());
    }

    // org chart detects duplicates self missing and cycles
    #[test]
    fn org_chart_detects_dups_self_miss_cycles() {
        let g = make_grid(
            &["id", "mgr"],
            vec![
                vec![CellValue::string("E1"), CellValue::string("E2")],
                vec![CellValue::string("E2"), CellValue::string("E1")],
                vec![CellValue::string("E3"), CellValue::string("E3")],
                vec![CellValue::string("E4"), CellValue::string("GHOST")],
                vec![CellValue::string("E4"), CellValue::Null],
            ],
        );
        let rep = validate_org_chart(&g, 0, 1).unwrap();
        assert_eq!(rep.duplicate_ids, vec!["E4".to_string()]);
        assert_eq!(rep.self_managers, vec!["E3".to_string()]);
        assert_eq!(rep.missing_managers, vec!["E4 -> GHOST".to_string()]);
        assert!(!rep.cycles.is_empty());
        assert!(!rep.to_json()["cycles"].as_array().unwrap().is_empty());
        assert!(validate_org_chart(&g, 9, 1).is_err());
    }

    // effective date overlaps flags overlaps open ends and inversions
    #[test]
    fn effective_date_overlaps_flags_overlaps() {
        let g = make_grid(
            &["emp", "start", "end"],
            vec![
                vec![
                    CellValue::string("E1"),
                    CellValue::string("2024-01-01"),
                    CellValue::string("2024-06-30"),
                ],
                vec![
                    CellValue::string("E1"),
                    CellValue::string("2024-06-15"),
                    CellValue::Null,
                ],
                vec![
                    CellValue::string("E2"),
                    CellValue::string("2024-01-01"),
                    CellValue::string("2024-03-31"),
                ],
                vec![
                    CellValue::string("E2"),
                    CellValue::string("2024-04-01"),
                    CellValue::string("2024-12-31"),
                ],
                vec![
                    CellValue::string("E3"),
                    CellValue::string("2024-05-01"),
                    CellValue::string("2024-04-01"),
                ],
            ],
        );
        let rep = detect_effective_date_overlaps(&g, 0, 1, 2).unwrap();
        assert_eq!(rep.overlaps.len(), 1);
        assert!(rep.overlaps[0].contains("E1"));
        assert_eq!(rep.invalid_ranges.len(), 1);
        assert!(rep.invalid_ranges[0].contains("E3"));
        assert_eq!(rep.to_json()["overlaps"].as_array().unwrap().len(), 1);
        assert!(detect_effective_date_overlaps(&g, 0, 1, 9).is_err());
    }
}
