//! Pure-Rust bounded domain text importers: BibTeX, RIS, and FASTA.
//!
//! Zero external dependencies, zero `unsafe`, and `wasm32`-clean.
//! Reuses [`RefineError::CsvParse`] and the import budget constants
//! ([`MAX_IMPORT_BYTES`], [`MAX_IMPORT_ROWS`], [`MAX_COLUMNS`],
//! [`MAX_TOTAL_CELLS`]) from [`crate::importer`].

use std::collections::{BTreeMap, BTreeSet};

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

fn check_byte_limit(format: &str, len: usize) -> Result<(), RefineError> {
    if len > MAX_IMPORT_BYTES {
        return Err(RefineError::CsvParse(format!(
            "{format} error: input exceeds the byte limit of {MAX_IMPORT_BYTES} (got {len})"
        )));
    }
    Ok(())
}

fn check_grid_budgets(format: &str, rows: usize, cols: usize) -> Result<(), RefineError> {
    if cols > MAX_COLUMNS {
        return Err(RefineError::CsvParse(format!(
            "{format} error: import exceeds the columns limit of {MAX_COLUMNS} (got {cols})"
        )));
    }
    if rows > MAX_IMPORT_ROWS {
        return Err(RefineError::CsvParse(format!(
            "{format} error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {rows})"
        )));
    }
    let total_cells = (rows as u64).checked_mul(cols as u64).ok_or_else(|| {
        RefineError::CsvParse(format!("{format} error: cell count overflows u64"))
    })?;
    if total_cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "{format} error: import exceeds the total cells limit of {MAX_TOTAL_CELLS} (got {total_cells})"
        )));
    }
    Ok(())
}

/// Imports BibTeX entries (`@type{key, field = {...} | "..." | bare, ...}`)
/// into a [`Grid`] with columns `entry_type`, `cite_key`, and sorted
/// unique field names (lowercased).
///
/// Handles nested `{...}` braces, escaped quotes inside `"..."` values,
/// and `#` concatenation; skips `@comment`, `@preamble`, and `@string`.
pub fn import_bibtex(input: &str) -> Result<Grid, RefineError> {
    check_byte_limit("BibTeX", input.len())?;

    let mut entries: Vec<(String, String, BTreeMap<String, String>)> = Vec::new();
    let mut field_names: BTreeSet<String> = BTreeSet::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let Some(rel_at) = input[i..].find('@') else {
            break;
        };
        i += rel_at + 1;

        let type_start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b':'))
        {
            i += 1;
        }
        let entry_type = input[type_start..i].trim().to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if entry_type.is_empty() || i >= bytes.len() {
            continue;
        }
        let close = match bytes[i] {
            b'{' => b'}',
            b'(' => b')',
            _ => continue,
        };
        let body_start = i + 1;
        let body_end = find_matching_delim(input, i, bytes[i], close).ok_or_else(|| {
            RefineError::CsvParse(format!("BibTeX error: unclosed @{entry_type} entry"))
        })?;
        i = body_end + 1;

        if matches!(entry_type.as_str(), "comment" | "preamble" | "string") {
            continue;
        }

        let body = &input[body_start..body_end];
        let (cite_key, fields) = parse_bibtex_body(body)?;
        for name in fields.keys() {
            field_names.insert(name.clone());
        }
        entries.push((entry_type, cite_key, fields));
        if entries.len() > MAX_IMPORT_ROWS {
            return Err(RefineError::CsvParse(format!(
                "BibTeX error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
                entries.len()
            )));
        }
    }

    if entries.is_empty() {
        return Err(RefineError::CsvParse(
            "BibTeX error: no entries found".to_string(),
        ));
    }

    let total_cols = 2usize.checked_add(field_names.len()).ok_or_else(|| {
        RefineError::CsvParse("BibTeX error: column count overflows usize".to_string())
    })?;
    check_grid_budgets("BibTeX", entries.len(), total_cols)?;

    let mut headers = Vec::with_capacity(total_cols);
    headers.push("entry_type".to_string());
    headers.push("cite_key".to_string());
    let ordered_fields: Vec<String> = field_names.into_iter().collect();
    headers.extend(ordered_fields.iter().cloned());
    let column_model = ColumnModel::new(headers)?;

    let mut rows = Vec::with_capacity(entries.len());
    for (entry_type, cite_key, fields) in entries {
        let mut cells = Vec::with_capacity(total_cols);
        cells.push(CellValue::String(entry_type));
        cells.push(if cite_key.is_empty() {
            CellValue::Null
        } else {
            CellValue::String(cite_key)
        });
        for fname in &ordered_fields {
            match fields.get(fname) {
                Some(v) if !v.is_empty() => cells.push(CellValue::String(v.clone())),
                _ => cells.push(CellValue::Null),
            }
        }
        rows.push(Row::from_values(cells));
    }

    Grid::with_rows(column_model, rows)
}

fn find_matching_delim(input: &str, open_idx: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = input.as_bytes();
    let mut depth = 0usize;
    let mut in_quotes = false;
    let mut i = open_idx;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if b == b'"' && depth <= 1 {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if !in_quotes {
            if b == open {
                depth += 1;
            } else if b == close {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    None
}

fn parse_bibtex_body(body: &str) -> Result<(String, BTreeMap<String, String>), RefineError> {
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let key_start = i;
    while i < bytes.len() && bytes[i] != b',' {
        i += 1;
    }
    let cite_key = body[key_start..i].trim().to_string();
    let mut fields = BTreeMap::new();
    if i >= bytes.len() {
        return Ok((cite_key, fields));
    }
    i += 1; // skip ','

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len() && bytes[i] != b'=' && bytes[i] != b',' {
            i += 1;
        }
        let field_name = body[name_start..i].trim().to_ascii_lowercase();
        if field_name.is_empty() || i >= bytes.len() || bytes[i] != b'=' {
            if i < bytes.len() && bytes[i] == b',' {
                i += 1;
                continue;
            }
            break;
        }
        i += 1; // skip '='

        let mut parts: Vec<String> = Vec::new();
        loop {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() || bytes[i] == b',' {
                break;
            }
            let atom = match bytes[i] {
                b'{' => {
                    let end = find_matching_delim(body, i, b'{', b'}').ok_or_else(|| {
                        RefineError::CsvParse(format!(
                            "BibTeX error: unclosed brace in field '{field_name}'"
                        ))
                    })?;
                    let inner = body[i + 1..end].to_string();
                    i = end + 1;
                    inner
                }
                b'"' => {
                    i += 1;
                    let mut out = String::new();
                    let mut brace_depth = 0usize;
                    let mut closed = false;
                    while i < bytes.len() {
                        let b = bytes[i];
                        if b == b'\\' && i + 1 < bytes.len() {
                            let next = body[i + 1..].chars().next().expect("valid utf-8");
                            if matches!(next, '"' | '\\' | '{' | '}') {
                                out.push(next);
                            } else {
                                out.push('\\');
                                out.push(next);
                            }
                            i += 1 + next.len_utf8();
                            continue;
                        }
                        if b == b'{' {
                            brace_depth += 1;
                            out.push('{');
                            i += 1;
                            continue;
                        }
                        if b == b'}' {
                            brace_depth = brace_depth.saturating_sub(1);
                            out.push('}');
                            i += 1;
                            continue;
                        }
                        if b == b'"' && brace_depth == 0 {
                            i += 1;
                            closed = true;
                            break;
                        }
                        let ch = body[i..].chars().next().expect("valid utf-8");
                        out.push(ch);
                        i += ch.len_utf8();
                    }
                    if !closed {
                        return Err(RefineError::CsvParse(format!(
                            "BibTeX error: unclosed quote in field '{field_name}'"
                        )));
                    }
                    out
                }
                _ => {
                    let start = i;
                    while i < bytes.len() && bytes[i] != b',' && bytes[i] != b'#' {
                        i += 1;
                    }
                    body[start..i].trim().to_string()
                }
            };
            parts.push(atom);
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'#' {
                i += 1;
                continue;
            }
            break;
        }
        fields.insert(field_name, parts.concat());
        if i < bytes.len() && bytes[i] == b',' {
            i += 1;
        }
    }

    Ok((cite_key, fields))
}

/// Imports RIS bibliographic records (`TY  - ...` through `ER  -`) into
/// a [`Grid`]. Repeated tags (e.g. multiple `AU` lines) are joined with
/// `"; "` in encounter order.
pub fn import_ris(input: &str) -> Result<Grid, RefineError> {
    check_byte_limit("RIS", input.len())?;

    let mut records: Vec<BTreeMap<String, Vec<String>>> = Vec::new();
    let mut tags: BTreeSet<String> = BTreeSet::new();
    let mut current: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut last_tag: Option<String> = None;

    for raw_line in input.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some((tag, val)) = parse_ris_line(line) {
            if tag == "ER" {
                if !current.is_empty() {
                    records.push(std::mem::take(&mut current));
                    if records.len() > MAX_IMPORT_ROWS {
                        return Err(RefineError::CsvParse(format!(
                            "RIS error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
                            records.len()
                        )));
                    }
                }
                last_tag = None;
                continue;
            }
            tags.insert(tag.to_string());
            current
                .entry(tag.to_string())
                .or_default()
                .push(val.to_string());
            last_tag = Some(tag.to_string());
        } else if !line.trim().is_empty() {
            if let Some(tag) = &last_tag {
                if let Some(last_val) = current.get_mut(tag).and_then(|v| v.last_mut()) {
                    if !last_val.is_empty() {
                        last_val.push(' ');
                    }
                    last_val.push_str(line.trim());
                }
            }
        }
    }
    if !current.is_empty() {
        records.push(current);
    }

    if records.is_empty() {
        return Err(RefineError::CsvParse(
            "RIS error: no records found".to_string(),
        ));
    }

    let mut headers = Vec::with_capacity(tags.len());
    if tags.remove("TY") {
        headers.push("TY".to_string());
    }
    headers.extend(tags);
    check_grid_budgets("RIS", records.len(), headers.len())?;

    let column_model = ColumnModel::new(headers.clone())?;
    let mut rows = Vec::with_capacity(records.len());
    for rec in records {
        let mut cells = Vec::with_capacity(headers.len());
        for tag in &headers {
            match rec.get(tag) {
                Some(vals) if !vals.is_empty() => {
                    let joined = vals.join("; ");
                    if joined.is_empty() {
                        cells.push(CellValue::Null);
                    } else {
                        cells.push(CellValue::String(joined));
                    }
                }
                _ => cells.push(CellValue::Null),
            }
        }
        rows.push(Row::from_values(cells));
    }

    Grid::with_rows(column_model, rows)
}

fn parse_ris_line(line: &str) -> Option<(&str, &str)> {
    let b = line.as_bytes();
    if b.len() < 5 || !b[0].is_ascii_alphanumeric() || !b[1].is_ascii_alphanumeric() {
        return None;
    }
    if &b[2..5] != b"  -" {
        return None;
    }
    let tag = &line[0..2];
    let val = line[5..].trim();
    Some((tag, val))
}

/// Imports FASTA records (`>id description` followed by wrapped sequence
/// lines) into a [`Grid`] with columns `id`, `description`, `length`,
/// `gc_percent`, and `sequence`.
pub fn import_fasta(input: &str) -> Result<Grid, RefineError> {
    check_byte_limit("FASTA", input.len())?;

    let mut records: Vec<(String, String, String)> = Vec::new();
    let mut current_id: Option<String> = None;
    let mut current_desc = String::new();
    let mut current_seq = String::new();

    for raw_line in input.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(header) = line.strip_prefix('>') {
            if let Some(id) = current_id.take() {
                records.push((
                    id,
                    std::mem::take(&mut current_desc),
                    std::mem::take(&mut current_seq),
                ));
                if records.len() > MAX_IMPORT_ROWS {
                    return Err(RefineError::CsvParse(format!(
                        "FASTA error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
                        records.len()
                    )));
                }
            }
            let header = header.trim();
            if header.is_empty() {
                return Err(RefineError::CsvParse(
                    "FASTA error: empty sequence header".to_string(),
                ));
            }
            let (id, desc) = match header.find(|c: char| c.is_ascii_whitespace()) {
                Some(pos) => (header[..pos].to_string(), header[pos..].trim().to_string()),
                None => (header.to_string(), String::new()),
            };
            current_id = Some(id);
            current_desc = desc;
        } else if current_id.is_some() {
            for ch in line.chars() {
                if !ch.is_ascii_whitespace() {
                    current_seq.push(ch);
                }
            }
        }
    }
    if let Some(id) = current_id {
        records.push((id, current_desc, current_seq));
    }

    if records.is_empty() {
        return Err(RefineError::CsvParse(
            "FASTA error: no records found".to_string(),
        ));
    }

    check_grid_budgets("FASTA", records.len(), 5)?;

    let column_model = ColumnModel::new(vec![
        "id".to_string(),
        "description".to_string(),
        "length".to_string(),
        "gc_percent".to_string(),
        "sequence".to_string(),
    ])?;

    let mut rows = Vec::with_capacity(records.len());
    for (id, desc, seq) in records {
        let len = seq.len();
        let gc_pct = if len == 0 {
            0.0
        } else {
            let gc = seq
                .bytes()
                .filter(|b| matches!(b, b'G' | b'C' | b'g' | b'c'))
                .count();
            ((gc as f64 / len as f64) * 10_000.0).round() / 100.0
        };
        rows.push(Row::from_values(vec![
            CellValue::String(id),
            if desc.is_empty() {
                CellValue::Null
            } else {
                CellValue::String(desc)
            },
            CellValue::Number(len as f64),
            CellValue::Number(gc_pct),
            if seq.is_empty() {
                CellValue::Null
            } else {
                CellValue::String(seq)
            },
        ]));
    }

    Grid::with_rows(column_model, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    // bibtex parses nested braces escapes and skips meta entries
    #[test]
    fn bibtex_parse_nested_braces_escapes_skips() {
        let bib = concat!(
            "@comment{ignored {nested} text}\n",
            "@preamble{\"ignored\"}\n",
            "@string{FOO = \"bar\"}\n",
            "@Article{Knuth1984,\n",
            "  author = {Knuth, Donald E.},\n",
            "  title  = {The {TeX}book},\n",
            "  note   = \"A \\\"classic\\\" {guide}\",\n",
            "  year   = 1984,\n",
            "}\n",
            "@book{empty_note, title = \"Rust\" # \" Book\"}\n",
        );
        let grid = import_bibtex(bib).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.column_model().names(),
            &["entry_type", "cite_key", "author", "note", "title", "year"]
        );
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("article"));
        assert_eq!(r0.get(1).unwrap().value(), &CellValue::string("Knuth1984"));
        assert_eq!(r0.get(3).unwrap().value(), &CellValue::string("A \"classic\" {guide}"));
        assert_eq!(r0.get(4).unwrap().value(), &CellValue::string("The {TeX}book"));
        assert_eq!(r0.get(5).unwrap().value(), &CellValue::string("1984"));

        let r1 = grid.row(1).unwrap();
        assert_eq!(r1.get(2).unwrap().value(), &CellValue::Null);
        assert_eq!(r1.get(4).unwrap().value(), &CellValue::string("Rust Book"));
    }

    #[test]
    fn bibtex_rejects_empty_and_unclosed() {
        assert!(import_bibtex("@comment{only comments}").is_err());
        assert!(import_bibtex("@article{broken, title = {unclosed}").is_err());
    }

    // ris joins multi authors and handles continuations
    #[test]
    fn ris_joins_multi_authors_hnd() {
        let ris = concat!(
            "TY  - JOUR\n",
            "AU  - Doe, Jane\n",
            "AU  - Smith, John\n",
            "TI  - Long title\n",
            "  continued here\n",
            "PY  - 2025\n",
            "ER  -\n",
            "\n",
            "TY  - BOOK\n",
            "AU  - Roe, Alice\n",
            "ER  -\n",
        );
        let grid = import_ris(ris).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(grid.column_model().names(), &["TY", "AU", "PY", "TI"]);
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("JOUR"));
        assert_eq!(
            r0.get(1).unwrap().value(),
            &CellValue::string("Doe, Jane; Smith, John")
        );
        assert_eq!(
            r0.get(3).unwrap().value(),
            &CellValue::string("Long title continued here")
        );
        let r1 = grid.row(1).unwrap();
        assert_eq!(r1.get(2).unwrap().value(), &CellValue::Null);
        assert!(import_ris("   \n  ").is_err());
    }

    // fasta parses wrapped sequences and gc percent
    #[test]
    fn fasta_parse_wrapped_sequences_gc_percent() {
        let fa = concat!(
            ">seq1 sample one\n",
            "ATGC\n",
            "GC\n",
            "\n",
            ">seq2\n",
            "atat\n",
        );
        let grid = import_fasta(fa).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.column_model().names(),
            &["id", "description", "length", "gc_percent", "sequence"]
        );
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("seq1"));
        assert_eq!(r0.get(1).unwrap().value(), &CellValue::string("sample one"));
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::number(6.0));
        assert_eq!(r0.get(3).unwrap().value(), &CellValue::number(66.67));
        assert_eq!(r0.get(4).unwrap().value(), &CellValue::string("ATGCGC"));

        let r1 = grid.row(1).unwrap();
        assert_eq!(r1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(r1.get(3).unwrap().value(), &CellValue::number(0.0));
        assert!(import_fasta("   \n").is_err());
        assert!(import_fasta(">\nACGT\n").is_err());
    }

    #[test]
    fn check_grid_budgets_enforces_caps() {
        assert!(check_grid_budgets("BibTeX", MAX_IMPORT_ROWS + 1, 2).is_err());
        assert!(check_grid_budgets("RIS", 10, MAX_COLUMNS + 1).is_err());
        assert!(check_grid_budgets("FASTA", 3_000_000, 5).is_err());
    }
}
