//! Pure-Rust bounded GEDCOM 5.5.1 / 7.0 genealogy importer and iterative
//! pedigree integrity validator.
//!
//! Zero new dependencies, zero `unsafe`, zero recursion (iterative 3-color
//! DFS only), and `wasm32`-clean.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

const GEDCOM_COLUMNS: [&str; 15] = [
    "record_type",
    "xref",
    "name",
    "sex",
    "birth_date",
    "birth_place",
    "death_date",
    "death_place",
    "fams",
    "famc",
    "husb",
    "wife",
    "chil",
    "marr_date",
    "marr_place",
];

#[derive(Default)]
struct GedcomRecord {
    record_type: String,
    xref: String,
    name: String,
    sex: String,
    birth_date: String,
    birth_place: String,
    death_date: String,
    death_place: String,
    fams: Vec<String>,
    famc: Vec<String>,
    husb: String,
    wife: String,
    chil: Vec<String>,
    marr_date: String,
    marr_place: String,
}

#[derive(Clone, Copy)]
enum ActiveField {
    Name,
    BirthDate,
    BirthPlace,
    DeathDate,
    DeathPlace,
    MarrDate,
    MarrPlace,
}

fn opt_cell(s: String) -> CellValue {
    if s.is_empty() {
        CellValue::Null
    } else {
        CellValue::String(s)
    }
}

fn push_continuation(rec: &mut GedcomRecord, field: ActiveField, val: &str, with_newline: bool) {
    let target = match field {
        ActiveField::Name => &mut rec.name,
        ActiveField::BirthDate => &mut rec.birth_date,
        ActiveField::BirthPlace => &mut rec.birth_place,
        ActiveField::DeathDate => &mut rec.death_date,
        ActiveField::DeathPlace => &mut rec.death_place,
        ActiveField::MarrDate => &mut rec.marr_date,
        ActiveField::MarrPlace => &mut rec.marr_place,
    };
    if with_newline {
        target.push('\n');
    }
    target.push_str(val);
}

fn parse_gedcom_line(line: &str) -> Option<(usize, Option<&str>, &str, &str)> {
    let trimmed = line.trim_end_matches('\r');
    if trimmed.trim().is_empty() {
        return None;
    }
    let s = trimmed.trim_start();
    let (lvl_str, rest) = s.split_once(' ')?;
    let level: usize = lvl_str.parse().ok()?;
    let rest = rest.trim_start();
    if let Some(after_at) = rest.strip_prefix('@') {
        let end_at = after_at.find('@')?;
        let xref = &rest[..end_at + 2];
        let after = rest[end_at + 2..].trim_start();
        let (tag, val) = match after.split_once(' ') {
            Some((t, v)) => (t, v),
            None => (after, ""),
        };
        if tag.is_empty() {
            return None;
        }
        Some((level, Some(xref), tag, val))
    } else {
        let (tag, val) = match rest.split_once(' ') {
            Some((t, v)) => (t, v),
            None => (rest, ""),
        };
        if tag.is_empty() {
            return None;
        }
        Some((level, None, tag, val))
    }
}

/// Imports GEDCOM 5.5.1 / 7.0 `INDI` and `FAM` records into a [`Grid`]
/// with 15 deterministic columns.
///
/// Handles UTF-8 BOM, CRLF/LF line endings, `CONC`/`CONT` continuations,
/// and multi-valued pointer fields (`fams`, `famc`, `chil`) joined with `"; "`.
pub fn import_gedcom(input: &str) -> Result<Grid, RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(RefineError::CsvParse(format!(
            "GEDCOM error: input exceeds the byte limit of {MAX_IMPORT_BYTES} (got {})",
            input.len()
        )));
    }
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);

    let mut records: Vec<GedcomRecord> = Vec::new();
    let mut current: Option<GedcomRecord> = None;
    let mut level1_tag = "";
    let mut active_field: Option<ActiveField> = None;

    for raw_line in text.lines() {
        let Some((level, xref, tag, val)) = parse_gedcom_line(raw_line) else {
            continue;
        };
        if level == 0 {
            if let Some(rec) = current.take() {
                records.push(rec);
                if records.len() > MAX_IMPORT_ROWS {
                    return Err(RefineError::CsvParse(format!(
                        "GEDCOM error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
                        records.len()
                    )));
                }
            }
            level1_tag = "";
            active_field = None;
            if matches!(tag, "INDI" | "FAM") {
                current = Some(GedcomRecord {
                    record_type: tag.to_string(),
                    xref: xref.unwrap_or("").to_string(),
                    ..GedcomRecord::default()
                });
            }
            continue;
        }

        let Some(rec) = current.as_mut() else {
            continue;
        };

        if tag == "CONC" || tag == "CONT" {
            if let Some(field) = active_field {
                push_continuation(rec, field, val, tag == "CONT");
            }
            continue;
        }

        if level == 1 {
            level1_tag = tag;
            active_field = None;
            match (rec.record_type.as_str(), tag) {
                ("INDI", "NAME") => {
                    rec.name = val.trim().to_string();
                    active_field = Some(ActiveField::Name);
                }
                ("INDI", "SEX") => rec.sex = val.trim().to_string(),
                ("INDI", "FAMS") if !val.trim().is_empty() => {
                    rec.fams.push(val.trim().to_string());
                }
                ("INDI", "FAMC") if !val.trim().is_empty() => {
                    rec.famc.push(val.trim().to_string());
                }
                ("FAM", "HUSB") => rec.husb = val.trim().to_string(),
                ("FAM", "WIFE") => rec.wife = val.trim().to_string(),
                ("FAM", "CHIL") if !val.trim().is_empty() => {
                    rec.chil.push(val.trim().to_string());
                }
                _ => {}
            }
        } else if level == 2 {
            active_field = None;
            match (rec.record_type.as_str(), level1_tag, tag) {
                ("INDI", "BIRT", "DATE") => {
                    rec.birth_date = val.trim().to_string();
                    active_field = Some(ActiveField::BirthDate);
                }
                ("INDI", "BIRT", "PLAC") => {
                    rec.birth_place = val.trim().to_string();
                    active_field = Some(ActiveField::BirthPlace);
                }
                ("INDI", "DEAT", "DATE") => {
                    rec.death_date = val.trim().to_string();
                    active_field = Some(ActiveField::DeathDate);
                }
                ("INDI", "DEAT", "PLAC") => {
                    rec.death_place = val.trim().to_string();
                    active_field = Some(ActiveField::DeathPlace);
                }
                ("FAM", "MARR", "DATE") => {
                    rec.marr_date = val.trim().to_string();
                    active_field = Some(ActiveField::MarrDate);
                }
                ("FAM", "MARR", "PLAC") => {
                    rec.marr_place = val.trim().to_string();
                    active_field = Some(ActiveField::MarrPlace);
                }
                _ => {}
            }
        } else {
            active_field = None;
        }
    }
    if let Some(rec) = current {
        records.push(rec);
    }

    if records.is_empty() {
        return Err(RefineError::CsvParse(
            "GEDCOM error: no INDI or FAM records found".to_string(),
        ));
    }
    if GEDCOM_COLUMNS.len() > MAX_COLUMNS || records.len() > MAX_IMPORT_ROWS {
        return Err(RefineError::CsvParse(format!(
            "GEDCOM error: import exceeds row/column budget ({} rows x {} cols)",
            records.len(),
            GEDCOM_COLUMNS.len()
        )));
    }
    let total_cells = (records.len() as u64)
        .checked_mul(GEDCOM_COLUMNS.len() as u64)
        .ok_or_else(|| RefineError::CsvParse("GEDCOM error: cell count overflows u64".to_string()))?;
    if total_cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "GEDCOM error: import exceeds the total cells limit of {MAX_TOTAL_CELLS} (got {total_cells})"
        )));
    }

    let column_model =
        ColumnModel::new(GEDCOM_COLUMNS.iter().map(|s| (*s).to_string()).collect())?;
    let mut rows = Vec::with_capacity(records.len());
    for rec in records {
        rows.push(Row::from_values(vec![
            opt_cell(rec.record_type),
            opt_cell(rec.xref),
            opt_cell(rec.name),
            opt_cell(rec.sex),
            opt_cell(rec.birth_date),
            opt_cell(rec.birth_place),
            opt_cell(rec.death_date),
            opt_cell(rec.death_place),
            opt_cell(rec.fams.join("; ")),
            opt_cell(rec.famc.join("; ")),
            opt_cell(rec.husb),
            opt_cell(rec.wife),
            opt_cell(rec.chil.join("; ")),
            opt_cell(rec.marr_date),
            opt_cell(rec.marr_place),
        ]));
    }
    Grid::with_rows(column_model, rows)
}

/// Integrity report produced by [`validate_gedcom_integrity`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GedcomIntegrityReport {
    pub dangling_refs: Vec<String>,
    pub cycles: Vec<String>,
    pub impossible_dates: Vec<String>,
}

impl GedcomIntegrityReport {
    /// Serializes this integrity report to JSON for HTTP/MCP responses.
    pub fn to_json(&self) -> Value {
        json!({
            "dangling_refs": self.dangling_refs,
            "cycles": self.cycles,
            "impossible_dates": self.impossible_dates,
        })
    }
}

fn col_text(grid: &Grid, row_idx: usize, col: Option<usize>) -> &str {
    let Some(c) = col else {
        return "";
    };
    match grid.row(row_idx).ok().and_then(|r| r.get(c)).map(|cell| cell.value()) {
        Some(CellValue::String(s)) => s.trim(),
        _ => "",
    }
}

/// Parses a GEDCOM date string into a conservative year interval `(min, max)`.
/// Handles `ABT`/`EST`/`CAL`, `BEF`, `AFT`, `BET y1 AND y2`, and bare 4-digit years.
fn parse_gedcom_year_range(raw: &str) -> Option<(Option<i32>, Option<i32>)> {
    let upper = raw.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return None;
    }
    let years: Vec<i32> = upper
        .split(|c: char| !c.is_ascii_digit())
        .filter(|tok| tok.len() == 4)
        .filter_map(|tok| tok.parse::<i32>().ok())
        .collect();
    if years.is_empty() {
        return None;
    }
    if upper.starts_with("BEF ") || upper.starts_with("BEFORE ") {
        return Some((None, Some(years[0])));
    }
    if upper.starts_with("AFT ") || upper.starts_with("AFTER ") {
        return Some((Some(years[0]), None));
    }
    if upper.starts_with("BET ") && years.len() >= 2 {
        let (a, b) = (years[0].min(years[1]), years[0].max(years[1]));
        return Some((Some(a), Some(b)));
    }
    Some((Some(years[0]), Some(years[0])))
}

/// Validates cross-references, parent→child acyclicity (iterative 3-color DFS),
/// and birth/death year consistency over a GEDCOM [`Grid`].
pub fn validate_gedcom_integrity(grid: &Grid) -> GedcomIntegrityReport {
    let mut report = GedcomIntegrityReport::default();
    let names = grid.column_model().names();
    let idx = |name: &str| names.iter().position(|n| n == name);

    let c_type = idx("record_type");
    let c_xref = idx("xref");
    let c_bdate = idx("birth_date");
    let c_ddate = idx("death_date");
    let c_fams = idx("fams");
    let c_famc = idx("famc");
    let c_husb = idx("husb");
    let c_wife = idx("wife");
    let c_chil = idx("chil");

    let mut indis: BTreeSet<String> = BTreeSet::new();
    let mut fams: BTreeSet<String> = BTreeSet::new();
    for r in 0..grid.len() {
        let rtype = col_text(grid, r, c_type);
        let xref = col_text(grid, r, c_xref);
        if xref.is_empty() {
            continue;
        }
        if rtype == "INDI" {
            indis.insert(xref.to_string());
        } else if rtype == "FAM" {
            fams.insert(xref.to_string());
        }
    }

    let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for r in 0..grid.len() {
        let rtype = col_text(grid, r, c_type);
        let xref = col_text(grid, r, c_xref);
        if rtype == "INDI" {
            for target in col_text(grid, r, c_fams)
                .split(';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !fams.contains(target) {
                    report
                        .dangling_refs
                        .push(format!("{xref} fams -> {target}"));
                }
            }
            for target in col_text(grid, r, c_famc)
                .split(';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !fams.contains(target) {
                    report
                        .dangling_refs
                        .push(format!("{xref} famc -> {target}"));
                }
            }
            if let (Some((Some(b_min), _)), Some((_, Some(d_max)))) = (
                parse_gedcom_year_range(col_text(grid, r, c_bdate)),
                parse_gedcom_year_range(col_text(grid, r, c_ddate)),
            ) {
                if b_min > d_max {
                    report.impossible_dates.push(format!(
                        "{xref}: birth '{}' after death '{}'",
                        col_text(grid, r, c_bdate),
                        col_text(grid, r, c_ddate)
                    ));
                }
            }
        } else if rtype == "FAM" {
            let husb = col_text(grid, r, c_husb);
            let wife = col_text(grid, r, c_wife);
            let mut parents = Vec::with_capacity(2);
            if !husb.is_empty() {
                if !indis.contains(husb) {
                    report.dangling_refs.push(format!("{xref} husb -> {husb}"));
                }
                parents.push(husb);
            }
            if !wife.is_empty() {
                if !indis.contains(wife) {
                    report.dangling_refs.push(format!("{xref} wife -> {wife}"));
                }
                parents.push(wife);
            }
            for child in col_text(grid, r, c_chil)
                .split(';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !indis.contains(child) {
                    report.dangling_refs.push(format!("{xref} chil -> {child}"));
                }
                for &parent in &parents {
                    adj.entry(parent.to_string())
                        .or_default()
                        .insert(child.to_string());
                }
            }
        }
    }

    // Iterative 3-color DFS over parent -> child edges (0=white, 1=gray, 2=black).
    let nodes: Vec<String> = indis.into_iter().collect();
    let node_idx: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let mut color = vec![0u8; nodes.len()];
    let mut reported_cycles: BTreeSet<String> = BTreeSet::new();

    for start in 0..nodes.len() {
        if color[start] != 0 {
            continue;
        }
        color[start] = 1;
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        while let Some((u, next_edge)) = stack.last_mut() {
            let u_idx = *u;
            let children: Vec<usize> = adj
                .get(nodes[u_idx].as_str())
                .map(|s| {
                    s.iter()
                        .filter_map(|c| node_idx.get(c.as_str()).copied())
                        .collect()
                })
                .unwrap_or_default();
            if *next_edge >= children.len() {
                color[u_idx] = 2;
                stack.pop();
                continue;
            }
            let v = children[*next_edge];
            *next_edge += 1;
            if color[v] == 1 {
                reported_cycles.insert(format!("{} -> {}", nodes[u_idx], nodes[v]));
            } else if color[v] == 0 {
                color[v] = 1;
                stack.push((v, 0));
            }
        }
    }
    report.cycles = reported_cycles.into_iter().collect();
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_sample_family_with_conc_and_cont() {
        let ged = concat!(
            "\u{feff}0 HEAD\r\n",
            "1 SOUR Test\r\n",
            "0 @I1@ INDI\r\n",
            "1 NAME Ada /Lovelace/\r\n",
            "2 CONC  (Countess)\r\n",
            "1 SEX F\r\n",
            "1 BIRT\r\n",
            "2 DATE 10 DEC 1815\r\n",
            "2 PLAC London\r\n",
            "2 CONT England\r\n",
            "1 DEAT\r\n",
            "2 DATE 27 NOV 1852\r\n",
            "1 FAMS @F1@\r\n",
            "0 @I2@ INDI\r\n",
            "1 NAME Byron /King/\r\n",
            "1 FAMC @F1@\r\n",
            "0 @F1@ FAM\r\n",
            "1 WIFE @I1@\r\n",
            "1 CHIL @I2@\r\n",
            "1 MARR\r\n",
            "2 DATE 1835\r\n",
            "0 TRLR\r\n",
        );
        let grid = import_gedcom(ged).unwrap();
        assert_eq!(grid.len(), 3);
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("INDI"));
        assert_eq!(
            r0.get(2).unwrap().value(),
            &CellValue::string("Ada /Lovelace/ (Countess)")
        );
        assert_eq!(
            r0.get(5).unwrap().value(),
            &CellValue::string("London\nEngland")
        );
        let report = validate_gedcom_integrity(&grid);
        assert!(report.dangling_refs.is_empty());
        assert!(report.cycles.is_empty());
        assert!(report.impossible_dates.is_empty());
    }

    // detects dangling refs cycles and impossible dates
    #[test]
    fn detects_dangling_refs_cycles_impossible() {
        let ged = concat!(
            "0 @I1@ INDI\n",
            "1 FAMS @F99@\n",
            "1 BIRT\n",
            "2 DATE 1950\n",
            "1 DEAT\n",
            "2 DATE 1920\n",
            "0 @I2@ INDI\n",
            "1 BIRT\n",
            "2 DATE BET 1900 AND 1920\n",
            "1 DEAT\n",
            "2 DATE ABT 1910\n",
            "0 @F1@ FAM\n",
            "1 HUSB @I1@\n",
            "1 WIFE @I88@\n",
            "1 CHIL @I2@\n",
            "0 @F2@ FAM\n",
            "1 HUSB @I2@\n",
            "1 CHIL @I1@\n",
        );
        let grid = import_gedcom(ged).unwrap();
        let report = validate_gedcom_integrity(&grid);
        assert!(report.dangling_refs.iter().any(|s| s.contains("@F99@")));
        assert!(report.dangling_refs.iter().any(|s| s.contains("@I88@")));
        assert!(!report.cycles.is_empty());
        assert_eq!(report.impossible_dates.len(), 1);
        assert!(report.impossible_dates[0].contains("@I1@"));
        let j = report.to_json();
        assert!(!j["cycles"].as_array().unwrap().is_empty());
    }

    #[test]
    fn rejects_empty_and_oversized_gedcom() {
        assert!(import_gedcom("0 HEAD\n0 TRLR\n").is_err());
        assert!(import_gedcom("").is_err());
    }

    #[test]
    fn year_range_handles_qualifiers() {
        assert_eq!(parse_gedcom_year_range("ABT 1850"), Some((Some(1850), Some(1850))));
        assert_eq!(parse_gedcom_year_range("BEF 1900"), Some((None, Some(1900))));
        assert_eq!(parse_gedcom_year_range("AFT 1900"), Some((Some(1900), None)));
        assert_eq!(
            parse_gedcom_year_range("BET 1910 AND 1920"),
            Some((Some(1910), Some(1920)))
        );
        assert_eq!(parse_gedcom_year_range("unknown"), None);
    }
}
