//! Pure-Rust bounded importers for LDAP/LDIF directories, Quicken Interchange
//! Format (QIF), and JCAMP-DX spectroscopy header metadata.
//!
//! Zero `unsafe`, zero network calls, zero new dependencies, zero Base64
//! decoding, and `wasm32`-clean.

use std::collections::HashMap;

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

const QIF_COLS: &[&str] = &[
    "type", "date", "amount", "payee", "memo", "category", "number", "cleared", "address",
];

const JCAMP_COLS: &[&str] = &["record", "key", "value"];

fn err_parse(msg: impl Into<String>) -> RefineError {
    RefineError::CsvParse(msg.into())
}

fn check_bytes(input: &str, label: &str) -> Result<(), RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(err_parse(format!(
            "{label} input exceeds {MAX_IMPORT_BYTES} bytes"
        )));
    }
    Ok(())
}

fn check_budget(rows: usize, cols: usize, label: &str) -> Result<(), RefineError> {
    if rows > MAX_IMPORT_ROWS {
        return Err(err_parse(format!(
            "{label} exceeds {MAX_IMPORT_ROWS} rows"
        )));
    }
    if cols > MAX_COLUMNS {
        return Err(err_parse(format!(
            "{label} exceeds {MAX_COLUMNS} columns"
        )));
    }
    let total = (rows as u64).saturating_mul(cols as u64);
    if total > MAX_TOTAL_CELLS {
        return Err(err_parse(format!(
            "{label} exceeds {MAX_TOTAL_CELLS} total cells"
        )));
    }
    Ok(())
}

/// Imports an LDAP/LDIF directory dump, unfolding RFC 2849 continuation lines,
/// skipping `#` comments, joining multi-valued attributes with `"; "`, and
/// replacing `::` Base64 values with `"<base64 omitted>"` without decoding.
pub fn import_ldif(input: &str) -> Result<Grid, RefineError> {
    check_bytes(input, "LDIF")?;
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);

    // RFC 2849 line unfolding: a leading single space continues the prior line.
    let mut logical: Vec<String> = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some(cont) = line.strip_prefix(' ') {
            if let Some(last) = logical.last_mut() {
                last.push_str(cont);
                continue;
            }
        }
        logical.push(line.to_string());
    }

    let mut cols: Vec<String> = vec!["dn".to_string()];
    let mut col_idx: HashMap<String, usize> = HashMap::new();
    col_idx.insert("dn".to_string(), 0);

    let mut records: Vec<HashMap<String, String>> = Vec::new();
    let mut cur: HashMap<String, String> = HashMap::new();

    for line in &logical {
        if line.is_empty() {
            if !cur.is_empty() {
                check_budget(records.len() + 1, cols.len(), "LDIF")?;
                records.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let Some((attr_raw, rest)) = line.split_once(':') else {
            continue;
        };
        let attr = attr_raw.trim().to_ascii_lowercase();
        if attr.is_empty() {
            continue;
        }
        if attr == "version" && records.is_empty() && cur.is_empty() {
            continue;
        }

        let val = if rest.starts_with(':') {
            // Never decode Base64 binary LDIF values.
            "<base64 omitted>".to_string()
        } else if let Some(url_val) = rest.strip_prefix('<') {
            // Never fetch LDIF URL references.
            url_val.trim().to_string()
        } else {
            rest.trim().to_string()
        };

        if !col_idx.contains_key(&attr) {
            let next_cols = cols.len() + 1;
            check_budget(records.len() + 1, next_cols, "LDIF")?;
            col_idx.insert(attr.clone(), cols.len());
            cols.push(attr.clone());
        }

        cur.entry(attr)
            .and_modify(|existing| {
                existing.push_str("; ");
                existing.push_str(&val);
            })
            .or_insert(val);
    }
    if !cur.is_empty() {
        check_budget(records.len() + 1, cols.len(), "LDIF")?;
        records.push(cur);
    }

    if records.is_empty() {
        return Err(err_parse("LDIF input contains no entries"));
    }

    let mut rows = Vec::with_capacity(records.len());
    for rec in records {
        let mut vals = Vec::with_capacity(cols.len());
        for c in &cols {
            match rec.get(c) {
                Some(v) if !v.is_empty() => vals.push(CellValue::string(v.clone())),
                _ => vals.push(CellValue::Null),
            }
        }
        rows.push(Row::from_values(vals));
    }

    let cm = ColumnModel::new(cols)?;
    Grid::with_rows(cm, rows)
}

fn parse_qif_amount(raw: &str) -> CellValue {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !matches!(c, ',' | '$' | ' '))
        .collect();
    match cleaned.parse::<f64>() {
        Ok(n) if n.is_finite() => CellValue::number(n),
        _ => CellValue::string(raw.trim()),
    }
}

/// Imports a Quicken Interchange Format (QIF) file into a 9-column grid,
/// tracking `!Type:` headers and parsing numeric amounts (`T`) to `Number`.
pub fn import_qif(input: &str) -> Result<Grid, RefineError> {
    check_bytes(input, "QIF")?;
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);

    let mut cur_type: Option<String> = None;
    let mut rows: Vec<Row> = Vec::new();
    let mut date: Option<String> = None;
    let mut amount: Option<String> = None;
    let mut amount_u: Option<String> = None;
    let mut payee: Option<String> = None;
    let mut memo: Option<String> = None;
    let mut category: Option<String> = None;
    let mut number: Option<String> = None;
    let mut cleared: Option<String> = None;
    let mut address: Vec<String> = Vec::new();

    let flush = |rows: &mut Vec<Row>,
                 cur_type: &Option<String>,
                 date: &mut Option<String>,
                 amount: &mut Option<String>,
                 amount_u: &mut Option<String>,
                 payee: &mut Option<String>,
                 memo: &mut Option<String>,
                 category: &mut Option<String>,
                 number: &mut Option<String>,
                 cleared: &mut Option<String>,
                 address: &mut Vec<String>|
     -> Result<(), RefineError> {
        let has_any = date.is_some()
            || amount.is_some()
            || amount_u.is_some()
            || payee.is_some()
            || memo.is_some()
            || category.is_some()
            || number.is_some()
            || cleared.is_some()
            || !address.is_empty();
        if !has_any {
            return Ok(());
        }
        check_budget(rows.len() + 1, QIF_COLS.len(), "QIF")?;
        let amt_val = amount
            .take()
            .or_else(|| amount_u.take())
            .map_or(CellValue::Null, |s| parse_qif_amount(&s));
        let _ = amount_u.take();
        let addr_val = if address.is_empty() {
            CellValue::Null
        } else {
            let joined = address.join(", ");
            address.clear();
            CellValue::string(joined)
        };
        let vals = vec![
            cur_type
                .as_ref()
                .map_or(CellValue::Null, |s| CellValue::string(s.clone())),
            date.take().map_or(CellValue::Null, CellValue::string),
            amt_val,
            payee.take().map_or(CellValue::Null, CellValue::string),
            memo.take().map_or(CellValue::Null, CellValue::string),
            category.take().map_or(CellValue::Null, CellValue::string),
            number.take().map_or(CellValue::Null, CellValue::string),
            cleared.take().map_or(CellValue::Null, CellValue::string),
            addr_val,
        ];
        rows.push(Row::from_values(vals));
        Ok(())
    };

    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if let Some(hdr) = line.strip_prefix('!') {
            if let Some(ty) = hdr.strip_prefix("Type:").or_else(|| hdr.strip_prefix("type:")) {
                cur_type = Some(ty.trim().to_string());
            }
            continue;
        }
        if line.trim() == "^" {
            flush(
                &mut rows,
                &cur_type,
                &mut date,
                &mut amount,
                &mut amount_u,
                &mut payee,
                &mut memo,
                &mut category,
                &mut number,
                &mut cleared,
                &mut address,
            )?;
            continue;
        }
        let mut chars = line.chars();
        let code = chars.next().unwrap_or(' ');
        let val = chars.as_str().trim();
        match code {
            'D' => date = Some(val.to_string()),
            'T' => amount = Some(val.to_string()),
            'U' => amount_u = Some(val.to_string()),
            'P' => payee = Some(val.to_string()),
            'M' => memo = Some(val.to_string()),
            'L' => category = Some(val.to_string()),
            'N' => number = Some(val.to_string()),
            'C' => cleared = Some(val.to_string()),
            'A' if !val.is_empty() => address.push(val.to_string()),
            _ => {}
        }
    }

    flush(
        &mut rows,
        &cur_type,
        &mut date,
        &mut amount,
        &mut amount_u,
        &mut payee,
        &mut memo,
        &mut category,
        &mut number,
        &mut cleared,
        &mut address,
    )?;

    if rows.is_empty() {
        return Err(err_parse("QIF input contains no transactions"));
    }

    let cm = ColumnModel::new(QIF_COLS.iter().map(|s| (*s).to_string()).collect())?;
    Grid::with_rows(cm, rows)
}

/// Imports JCAMP-DX spectroscopy header metadata (`##KEY=value` pairs) into a
/// 3-column grid (`record`, `key`, `value`), stopping cleanly at `##END=`.
pub fn import_jcamp_dx(input: &str) -> Result<Grid, RefineError> {
    check_bytes(input, "JCAMP-DX")?;
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);

    let mut rows: Vec<Row> = Vec::new();
    let mut record = 0usize;
    let mut in_data_block = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("$$") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("##") {
            let Some((key_raw, val_raw)) = rest.split_once('=') else {
                continue;
            };
            let key = key_raw.trim().to_ascii_uppercase();
            let val = val_raw.trim();
            if key == "END" {
                break;
            }
            if key == "TITLE" && !rows.is_empty() {
                record += 1;
            }
            in_data_block = matches!(
                key.as_str(),
                "XYDATA" | "XYPOINTS" | "PEAK TABLE" | "DATA TABLE" | "RADATA"
            );
            check_budget(rows.len() + 1, JCAMP_COLS.len(), "JCAMP-DX")?;
            rows.push(Row::from_values(vec![
                CellValue::number(record as f64),
                CellValue::string(key),
                if val.is_empty() {
                    CellValue::Null
                } else {
                    CellValue::string(val)
                },
            ]));
        } else if !in_data_block {
            // Skip stray non-header lines cleanly.
            continue;
        }
    }

    if rows.is_empty() {
        return Err(err_parse("JCAMP-DX input contains no metadata headers"));
    }

    let cm = ColumnModel::new(JCAMP_COLS.iter().map(|s| (*s).to_string()).collect())?;
    Grid::with_rows(cm, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Verifies LDIF line unfolding, multi-values, and Base64 omission.
    #[test]
    fn ldif_unfold_and_base64_omit() {
        let doc = concat!(
            "version: 1\n",
            "# directory comment\n",
            "dn: uid=ada,ou=people,\n",
            " dc=example,dc=org\n",
            "cn: Ada Lovelace\n",
            "mail: ada@example.org\n",
            "mail: lovelace@example.org\n",
            "jpegPhoto:: /9j/4AAQSkZJRg==\n",
        );
        let g = import_ldif(doc).unwrap();
        assert_eq!(g.len(), 1);
        let r0 = g.row(0).unwrap();
        assert_eq!(
            r0.get(0).unwrap().value(),
            &CellValue::string("uid=ada,ou=people,dc=example,dc=org")
        );
        assert_eq!(
            r0.get(2).unwrap().value(),
            &CellValue::string("ada@example.org; lovelace@example.org")
        );
        assert_eq!(
            r0.get(3).unwrap().value(),
            &CellValue::string("<base64 omitted>")
        );
    }

    // Checks QIF !Type headers, fields, and numeric amount parsing.
    #[test]
    fn qif_header_fields_and_amounts() {
        let doc = concat!(
            "!Type:Bank\n",
            "D01/15/2024\n",
            "T-1,250.50\n",
            "PAcme Books\n",
            "MOrder 42\n",
            "LExpenses:Books\n",
            "C*\n",
            "A100 Main St\n",
            "ATown\n",
            "^\n",
        );
        let g = import_qif(doc).unwrap();
        assert_eq!(g.len(), 1);
        let r0 = g.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("Bank"));
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::number(-1250.5));
        assert_eq!(r0.get(8).unwrap().value(), &CellValue::string("100 Main St, Town"));
    }

    // Checks JCAMP-DX metadata extraction stops cleanly at ##END=.
    #[test]
    fn jcamp_dx_meta_stops_at_end() {
        let doc = concat!(
            "##TITLE=Acetone\n",
            "##JCAMP-DX=5.00\n",
            "$$ comment line\n",
            "##XYDATA=(X++(Y..Y))\n",
            "100 1.0 2.0\n",
            "##END=\n",
            "##IGNORED=should_not_appear\n",
        );
        let g = import_jcamp_dx(doc).unwrap();
        assert_eq!(g.len(), 3);
        assert_eq!(g.row(0).unwrap().get(1).unwrap().value(), &CellValue::string("TITLE"));
        assert_eq!(g.row(2).unwrap().get(1).unwrap().value(), &CellValue::string("XYDATA"));
    }

    // Verifies empty inputs fail cleanly with CsvParse errors.
    #[test]
    fn editions_ldif_empty_and_caps() {
        assert!(import_ldif("# only comments\n").is_err());
        assert!(import_qif("!Type:Bank\n^\n").is_err());
        assert!(import_jcamp_dx("$$ comment only\n##END=\n").is_err());
    }
}
