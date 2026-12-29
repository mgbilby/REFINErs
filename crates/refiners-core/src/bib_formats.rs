//! Pure-Rust bounded bibliographic importers: CSL-JSON, EndNote XML, and PubMed/MEDLINE NBIB.
//!
//! Zero new dependencies, zero `unsafe`, zero recursion (iterative XML walks
//! only), and `wasm32`-clean. All parse/limit failures surface as
//! [`RefineError::CsvParse`], enforcing [`MAX_IMPORT_BYTES`],
//! [`MAX_IMPORT_ROWS`], [`MAX_COLUMNS`], and [`MAX_TOTAL_CELLS`].

use std::collections::BTreeMap;

use serde_json::Value;

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

const CSL_COLUMNS: [&str; 15] = [
    "id",
    "type",
    "title",
    "author",
    "editor",
    "container_title",
    "issued",
    "volume",
    "issue",
    "page",
    "publisher",
    "doi",
    "isbn",
    "issn",
    "url",
];

const ENDNOTE_COLUMNS: [&str; 13] = [
    "rec_number",
    "ref_type",
    "title",
    "authors",
    "year",
    "secondary_title",
    "volume",
    "number",
    "pages",
    "publisher",
    "doi",
    "isbn",
    "url",
];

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

fn opt_cell(s: String) -> CellValue {
    if s.is_empty() {
        CellValue::Null
    } else {
        CellValue::String(s)
    }
}

fn strip_bom(input: &str) -> &str {
    input.strip_prefix('\u{feff}').unwrap_or(input)
}

// ----- CSL-JSON -----------------------------------------------------------

/// Imports CSL-JSON citation records (either a JSON array of objects or a
/// single object) into a [`Grid`] with fixed deterministic columns.
pub fn import_csl_json(input: &str) -> Result<Grid, RefineError> {
    check_byte_limit("CSL-JSON", input.len())?;
    let text = strip_bom(input).trim();
    if text.is_empty() {
        return Err(RefineError::CsvParse(
            "CSL-JSON error: empty input".to_string(),
        ));
    }

    let value: Value = serde_json::from_str(text)
        .map_err(|e| RefineError::CsvParse(format!("CSL-JSON error: {e}")))?;

    let items: &[Value] = match &value {
        Value::Array(arr) => arr.as_slice(),
        Value::Object(_) => std::slice::from_ref(&value),
        _ => {
            return Err(RefineError::CsvParse(
                "CSL-JSON error: expected a JSON array of citation objects or a single object"
                    .to_string(),
            ));
        }
    };

    if items.is_empty() {
        return Err(RefineError::CsvParse(
            "CSL-JSON error: no citation records found".to_string(),
        ));
    }
    check_grid_budgets("CSL-JSON", items.len(), CSL_COLUMNS.len())?;

    let column_model = ColumnModel::new(CSL_COLUMNS.iter().map(|s| (*s).to_string()).collect())?;
    let mut rows = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| {
            RefineError::CsvParse(format!(
                "CSL-JSON error: item {idx} is not a JSON object"
            ))
        })?;
        let row_vals = vec![
            opt_cell(json_field_scalar(obj, &["id"])),
            opt_cell(json_field_scalar(obj, &["type"])),
            opt_cell(json_field_scalar(obj, &["title"])),
            opt_cell(format_csl_names(obj.get("author"))),
            opt_cell(format_csl_names(obj.get("editor"))),
            opt_cell(json_field_scalar(obj, &["container-title", "container_title"])),
            opt_cell(format_csl_issued(obj.get("issued"))),
            opt_cell(json_field_scalar(obj, &["volume"])),
            opt_cell(json_field_scalar(obj, &["issue"])),
            opt_cell(json_field_scalar(obj, &["page"])),
            opt_cell(json_field_scalar(obj, &["publisher"])),
            opt_cell(json_field_scalar(obj, &["DOI", "doi"])),
            opt_cell(json_field_scalar(obj, &["ISBN", "isbn"])),
            opt_cell(json_field_scalar(obj, &["ISSN", "issn"])),
            opt_cell(json_field_scalar(obj, &["URL", "url"])),
        ];
        rows.push(Row::from_values(row_vals));
    }

    Grid::with_rows(column_model, rows)
}

fn json_field_scalar(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> String {
    for key in keys {
        if let Some(val) = obj.get(*key) {
            let s = json_value_to_text(val);
            if !s.is_empty() {
                return s;
            }
        }
    }
    String::new()
}

fn json_value_to_text(val: &Value) -> String {
    match val {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Array(arr) => arr
            .iter()
            .map(json_value_to_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("; "),
        _ => String::new(),
    }
}

fn format_csl_names(val: Option<&Value>) -> String {
    let Some(Value::Array(arr)) = val else {
        return String::new();
    };
    let mut names = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let family = obj
            .get("family")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let given = obj
            .get("given")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !family.is_empty() && !given.is_empty() {
            names.push(format!("{family}, {given}"));
        } else if !family.is_empty() {
            names.push(family.to_string());
        } else if !given.is_empty() {
            names.push(given.to_string());
        } else if let Some(lit) = obj.get("literal").and_then(Value::as_str) {
            let trimmed = lit.trim();
            if !trimmed.is_empty() {
                names.push(trimmed.to_string());
            }
        }
    }
    names.join("; ")
}

fn format_csl_issued(val: Option<&Value>) -> String {
    let Some(obj) = val.and_then(Value::as_object) else {
        return val.map(json_value_to_text).unwrap_or_default();
    };
    if let Some(parts) = obj
        .get("date-parts")
        .and_then(Value::as_array)
        .and_then(|outer| outer.first())
        .and_then(Value::as_array)
    {
        let nums: Vec<i64> = parts
            .iter()
            .filter_map(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            })
            .collect();
        return match nums.as_slice() {
            [y] => format!("{y:04}"),
            [y, m] => format!("{y:04}-{m:02}"),
            [y, m, d, ..] => format!("{y:04}-{m:02}-{d:02}"),
            [] => String::new(),
        };
    }
    for fallback in ["raw", "literal"] {
        if let Some(s) = obj.get(fallback).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

// ----- EndNote XML --------------------------------------------------------

/// Imports EndNote XML (`<xml><records><record>...</record></records></xml>`)
/// with DTDs disabled and iterative `roxmltree` traversal.
pub fn import_endnote_xml(input: &str) -> Result<Grid, RefineError> {
    check_byte_limit("EndNote XML", input.len())?;
    let text = strip_bom(input);
    if text.trim().is_empty() {
        return Err(RefineError::CsvParse(
            "EndNote XML error: empty input".to_string(),
        ));
    }

    let doc = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_TOTAL_CELLS as u32,
            entity_resolver: None,
        },
    )
    .map_err(|e| RefineError::CsvParse(format!("EndNote XML error: {e}")))?;

    // Iterative pre-order walk to gather <record> elements.
    let mut record_nodes = Vec::new();
    let mut stack = vec![doc.root_element()];
    while let Some(node) = stack.pop() {
        if node.tag_name().name() == "record" {
            record_nodes.push(node);
            if record_nodes.len() > MAX_IMPORT_ROWS {
                return Err(RefineError::CsvParse(format!(
                    "EndNote XML error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
                    record_nodes.len()
                )));
            }
            continue;
        }
        let mut children: Vec<_> = node.children().filter(|n| n.is_element()).collect();
        children.reverse();
        stack.extend(children);
    }

    if record_nodes.is_empty() {
        return Err(RefineError::CsvParse(
            "EndNote XML error: no <record> elements found".to_string(),
        ));
    }

    check_grid_budgets("EndNote XML", record_nodes.len(), ENDNOTE_COLUMNS.len())?;
    let column_model =
        ColumnModel::new(ENDNOTE_COLUMNS.iter().map(|s| (*s).to_string()).collect())?;

    let mut rows = Vec::with_capacity(record_nodes.len());
    for rec in record_nodes {
        let mut rec_number = String::new();
        let mut ref_type = String::new();
        let mut title = String::new();
        let mut authors: Vec<String> = Vec::new();
        let mut year = String::new();
        let mut secondary_title = String::new();
        let mut volume = String::new();
        let mut number = String::new();
        let mut pages = String::new();
        let mut publisher = String::new();
        let mut doi = String::new();
        let mut isbn = String::new();
        let mut url = String::new();

        // Iterative walk inside one <record>, tracking parent tag path.
        let mut inner_stack: Vec<(roxmltree::Node<'_, '_>, &'static str)> = vec![(rec, "")];
        while let Some((node, ctx)) = inner_stack.pop() {
            let tag = node.tag_name().name();
            match (ctx, tag) {
                ("", "rec-number") if rec_number.is_empty() => {
                    rec_number = collect_element_text(node);
                }
                ("", "ref-type") if ref_type.is_empty() => {
                    ref_type = node
                        .attribute("name")
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| collect_element_text(node));
                }
                ("titles", "title") if title.is_empty() => {
                    title = collect_element_text(node);
                }
                ("titles", "secondary-title") | ("periodical", "full-title")
                    if secondary_title.is_empty() =>
                {
                    secondary_title = collect_element_text(node);
                }
                ("authors", "author") => {
                    let a = collect_element_text(node);
                    if !a.is_empty() {
                        authors.push(a);
                    }
                }
                ("dates", "year") if year.is_empty() => {
                    year = collect_element_text(node);
                }
                ("", "volume") if volume.is_empty() => {
                    volume = collect_element_text(node);
                }
                ("", "number") if number.is_empty() => {
                    number = collect_element_text(node);
                }
                ("", "pages") if pages.is_empty() => {
                    pages = collect_element_text(node);
                }
                ("", "publisher") if publisher.is_empty() => {
                    publisher = collect_element_text(node);
                }
                ("", "electronic-resource-num") if doi.is_empty() => {
                    doi = collect_element_text(node);
                }
                ("", "isbn") if isbn.is_empty() => {
                    isbn = collect_element_text(node);
                }
                ("urls", "url") | ("related-urls", "url") if url.is_empty() => {
                    url = collect_element_text(node);
                }
                _ => {
                    let next_ctx: &'static str = match tag {
                        "record" => "",
                        "titles" => "titles",
                        "periodical" => "periodical",
                        "contributors" => "contributors",
                        "authors" => "authors",
                        "dates" => "dates",
                        "urls" => "urls",
                        "related-urls" => "related-urls",
                        _ => ctx,
                    };
                    let mut children: Vec<_> = node.children().filter(|n| n.is_element()).collect();
                    children.reverse();
                    for child in children {
                        inner_stack.push((child, next_ctx));
                    }
                }
            }
        }

        rows.push(Row::from_values(vec![
            opt_cell(rec_number),
            opt_cell(ref_type),
            opt_cell(title),
            opt_cell(authors.join("; ")),
            opt_cell(year),
            opt_cell(secondary_title),
            opt_cell(volume),
            opt_cell(number),
            opt_cell(pages),
            opt_cell(publisher),
            opt_cell(doi),
            opt_cell(isbn),
            opt_cell(url),
        ]));
    }

    Grid::with_rows(column_model, rows)
}

/// Iteratively collects trimmed concatenated text beneath `root` (capturing
/// EndNote `<style>` wrappers without recursion).
fn collect_element_text(root: roxmltree::Node<'_, '_>) -> String {
    let mut out = String::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.is_text() {
            if let Some(t) = node.text() {
                out.push_str(t);
            }
        } else {
            let mut children: Vec<_> = node.children().collect();
            children.reverse();
            stack.extend(children);
        }
    }
    out.trim().to_string()
}

// ----- PubMed / MEDLINE NBIB ----------------------------------------------

/// Imports PubMed/MEDLINE `.nbib` tagged records (blank-line separated,
/// indented continuation lines). Repeated tags (`AU`, `FAU`, `MH`, `AD`,
/// etc.) are joined with `"; "` in encounter order; `PMID` is placed first
/// when present, followed by encountered tags in deterministic order.
pub fn import_nbib(input: &str) -> Result<Grid, RefineError> {
    check_byte_limit("NBIB", input.len())?;
    let text = strip_bom(input);

    let mut records: Vec<BTreeMap<String, Vec<String>>> = Vec::new();
    let mut tag_order: Vec<String> = Vec::new();
    let mut current: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut last_tag: Option<String> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            if !current.is_empty() {
                records.push(std::mem::take(&mut current));
                if records.len() > MAX_IMPORT_ROWS {
                    return Err(RefineError::CsvParse(format!(
                        "NBIB error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
                        records.len()
                    )));
                }
            }
            last_tag = None;
            continue;
        }
        if let Some((tag, val)) = parse_nbib_line(line) {
            if !tag_order.iter().any(|t| t == tag) {
                tag_order.push(tag.to_string());
                if tag_order.len() > MAX_COLUMNS {
                    return Err(RefineError::CsvParse(format!(
                        "NBIB error: import exceeds the columns limit of {MAX_COLUMNS} (got {})",
                        tag_order.len()
                    )));
                }
            }
            current
                .entry(tag.to_string())
                .or_default()
                .push(val.to_string());
            last_tag = Some(tag.to_string());
        } else if line.starts_with(' ') || line.starts_with('\t') {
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
            "NBIB error: no records found".to_string(),
        ));
    }

    let mut headers = Vec::with_capacity(tag_order.len());
    if let Some(pos) = tag_order.iter().position(|t| t == "PMID") {
        headers.push(tag_order.remove(pos));
    }
    headers.extend(tag_order);
    check_grid_budgets("NBIB", records.len(), headers.len())?;

    let column_model = ColumnModel::new(headers.clone())?;
    let mut rows = Vec::with_capacity(records.len());
    for rec in records {
        let mut cells = Vec::with_capacity(headers.len());
        for tag in &headers {
            match rec.get(tag) {
                Some(vals) if !vals.is_empty() => cells.push(opt_cell(vals.join("; "))),
                _ => cells.push(CellValue::Null),
            }
        }
        rows.push(Row::from_values(cells));
    }

    Grid::with_rows(column_model, rows)
}

fn parse_nbib_line(line: &str) -> Option<(&str, &str)> {
    let b = line.as_bytes();
    // Standard MEDLINE tag prefix is up to 4 chars padded with spaces, then "- ".
    if b.len() < 6 || b[4] != b'-' {
        return None;
    }
    if b[5] != b' ' {
        return None;
    }
    let tag = line[..4].trim_end();
    if tag.is_empty() || !tag.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
        return None;
    }
    Some((tag, line[6..].trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    // csl json imports array authors and issued dates
    #[test]
    fn csl_json_imps_array_authors_issued_dates() {
        let json = r#"[
            {
                "id": "ref1",
                "type": "article-journal",
                "title": "Fast Grids",
                "author": [
                    {"family": "Lovelace", "given": "Ada"},
                    {"family": "Turing", "given": "Alan"}
                ],
                "container-title": "Journal of Data",
                "issued": {"date-parts": [[2025, 3, 9]]},
                "DOI": "10.1000/xyz",
                "volume": 12
            },
            {
                "id": "ref2",
                "type": "book",
                "title": "Tables",
                "issued": {"date-parts": [[2024]]}
            }
        ]"#;
        let grid = import_csl_json(json).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(grid.column_model().len(), 15);
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("ref1"));
        assert_eq!(
            r0.get(3).unwrap().value(),
            &CellValue::string("Lovelace, Ada; Turing, Alan")
        );
        assert_eq!(
            r0.get(5).unwrap().value(),
            &CellValue::string("Journal of Data")
        );
        assert_eq!(r0.get(6).unwrap().value(), &CellValue::string("2025-03-09"));
        assert_eq!(r0.get(7).unwrap().value(), &CellValue::string("12"));
        assert_eq!(r0.get(11).unwrap().value(), &CellValue::string("10.1000/xyz"));

        let r1 = grid.row(1).unwrap();
        assert_eq!(r1.get(3).unwrap().value(), &CellValue::Null);
        assert_eq!(r1.get(6).unwrap().value(), &CellValue::string("2024"));
    }

    // csl json accepts single object and rejects empty
    #[test]
    fn csl_json_accepts_single_object_rej_emp() {
        let one = r#"{"id":"solo","type":"report","title":"One","issued":{"date-parts":[[2023,11]]}}"#;
        let grid = import_csl_json(one).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(6).unwrap().value(),
            &CellValue::string("2023-11")
        );
        assert!(import_csl_json("[]").is_err());
        assert!(import_csl_json("  ").is_err());
    }

    // endnote xml parses records and rejects dtd
    #[test]
    fn endnote_xml_parse_recs_and_rej_dtd() {
        let xml = concat!(
            "<xml><records><record>",
            "<rec-number>7</rec-number>",
            "<ref-type name=\"Journal Article\">17</ref-type>",
            "<contributors><authors>",
            "<author>Doe, Jane</author>",
            "<author>Smith, John</author>",
            "</authors></contributors>",
            "<titles><title><style face=\"italic\">Rust</style> Data</title>",
            "<secondary-title>Data Sci</secondary-title></titles>",
            "<dates><year>2026</year></dates>",
            "<volume>3</volume><pages>10-20</pages>",
            "<electronic-resource-num>10.5555/abc</electronic-resource-num>",
            "<urls><related-urls><url>https://example.org/p</url></related-urls></urls>",
            "</record></records></xml>",
        );
        let grid = import_endnote_xml(xml).unwrap();
        assert_eq!(grid.len(), 1);
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("7"));
        assert_eq!(
            r0.get(1).unwrap().value(),
            &CellValue::string("Journal Article")
        );
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::string("Rust Data"));
        assert_eq!(
            r0.get(3).unwrap().value(),
            &CellValue::string("Doe, Jane; Smith, John")
        );
        assert_eq!(r0.get(4).unwrap().value(), &CellValue::string("2026"));
        assert_eq!(r0.get(5).unwrap().value(), &CellValue::string("Data Sci"));
        assert_eq!(r0.get(10).unwrap().value(), &CellValue::string("10.5555/abc"));
        assert_eq!(
            r0.get(12).unwrap().value(),
            &CellValue::string("https://example.org/p")
        );

        let dtd = "<!DOCTYPE xml [<!ENTITY e \"x\">]><xml><records><record/></records></xml>";
        assert!(import_endnote_xml(dtd).is_err());
        assert!(import_endnote_xml("<xml><records/></xml>").is_err());
    }

    // nbib parses multi author and continuations
    #[test]
    fn nbib_parse_multi_author_continuations() {
        let nbib = concat!(
            "TI  - First line of\n",
            "      a long title\n",
            "PMID- 12345678\n",
            "AU  - Doe J\n",
            "AU  - Roe A\n",
            "MH  - Humans\n",
            "\n",
            "PMID- 87654321\n",
            "TI  - Second paper\n",
        );
        let grid = import_nbib(nbib).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(grid.column_model().names(), &["PMID", "TI", "AU", "MH"]);
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("12345678"));
        assert_eq!(
            r0.get(1).unwrap().value(),
            &CellValue::string("First line of a long title")
        );
        assert_eq!(
            r0.get(2).unwrap().value(),
            &CellValue::string("Doe J; Roe A")
        );
        let r1 = grid.row(1).unwrap();
        assert_eq!(r1.get(2).unwrap().value(), &CellValue::Null);
        assert!(import_nbib("   \n\n").is_err());
    }

    #[test]
    fn budget_checks_enforce_caps() {
        assert!(check_grid_budgets("CSL-JSON", MAX_IMPORT_ROWS + 1, 15).is_err());
        assert!(check_grid_budgets("NBIB", 10, MAX_COLUMNS + 1).is_err());
        assert!(check_grid_budgets("EndNote XML", 1_000_000, 13).is_err());
    }
}
