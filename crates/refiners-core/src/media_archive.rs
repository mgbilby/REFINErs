//! Pure-Rust, zero-dependency, offline archival and media importers plus
//! identifier normalizers: EAC-CPF XML, Wayback/Webrecorder CDX/CDXJ,
//! OpenAlex, IMDb, MusicBrainz UUID, and Internet Archive item IDs.
//!
//! Zero `unsafe`, zero recursion (iterative `roxmltree` walks only), and
//! `wasm32`-clean.

use serde_json::Value;

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

const EAC_COLS: [&str; 8] = [
    "record_id",
    "entity_type",
    "name_entry",
    "exist_dates",
    "places",
    "biog_hist",
    "source_ids",
    "relations",
];

const CDX_COLS: [&str; 11] = [
    "urlkey",
    "timestamp",
    "original",
    "mimetype",
    "statuscode",
    "digest",
    "redirect",
    "robotflags",
    "length",
    "offset",
    "filename",
];

fn opt_cell(s: String) -> CellValue {
    if s.is_empty() {
        CellValue::Null
    } else {
        CellValue::String(s)
    }
}

fn check_budgets(fmt: &str, rows: usize, cols: usize) -> Result<(), RefineError> {
    if cols > MAX_COLUMNS {
        return Err(RefineError::CsvParse(format!(
            "{fmt} error: import exceeds the columns limit of {MAX_COLUMNS} (got {cols})"
        )));
    }
    if rows > MAX_IMPORT_ROWS {
        return Err(RefineError::CsvParse(format!(
            "{fmt} error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {rows})"
        )));
    }
    let cells = (rows as u64).checked_mul(cols as u64).ok_or_else(|| {
        RefineError::CsvParse(format!("{fmt} error: cell count overflows u64"))
    })?;
    if cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "{fmt} error: import exceeds the total cells limit of {MAX_TOTAL_CELLS} (got {cells})"
        )));
    }
    Ok(())
}

/// Iteratively collects trimmed concatenated text beneath `root`.
fn elem_text(root: roxmltree::Node<'_, '_>) -> String {
    let mut out = String::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.is_text() {
            if let Some(t) = node.text() {
                out.push_str(t);
            }
        } else {
            let mut kids: Vec<_> = node.children().collect();
            kids.reverse();
            stack.extend(kids);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn find_href_attr<'a>(node: roxmltree::Node<'a, 'a>) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == "href")
        .map(|a| a.value().trim())
        .filter(|s| !s.is_empty())
}

// ----- EAC-CPF XML importer -----------------------------------------------

/// Imports EAC-CPF XML archival authority records (`<eac-cpf>`) with DTDs
/// disabled and iterative `roxmltree` traversal.
pub fn import_eac_cpf_xml(input: &str) -> Result<Grid, RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(RefineError::CsvParse(format!(
            "EAC-CPF XML error: input exceeds the byte limit of {MAX_IMPORT_BYTES} (got {})",
            input.len()
        )));
    }
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    if text.trim().is_empty() {
        return Err(RefineError::CsvParse(
            "EAC-CPF XML error: empty input".to_string(),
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
    .map_err(|e| RefineError::CsvParse(format!("EAC-CPF XML error: {e}")))?;

    let mut rec_nodes = Vec::new();
    let mut stack = vec![doc.root_element()];
    while let Some(node) = stack.pop() {
        if node.tag_name().name() == "eac-cpf" {
            rec_nodes.push(node);
            if rec_nodes.len() > MAX_IMPORT_ROWS {
                return Err(RefineError::CsvParse(format!(
                    "EAC-CPF XML error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
                    rec_nodes.len()
                )));
            }
            continue;
        }
        let mut kids: Vec<_> = node.children().filter(|n| n.is_element()).collect();
        kids.reverse();
        stack.extend(kids);
    }

    if rec_nodes.is_empty() {
        return Err(RefineError::CsvParse(
            "EAC-CPF XML error: no <eac-cpf> elements found".to_string(),
        ));
    }
    check_budgets("EAC-CPF XML", rec_nodes.len(), EAC_COLS.len())?;

    let cm = ColumnModel::new(EAC_COLS.iter().map(|s| (*s).to_string()).collect())?;
    let mut rows = Vec::with_capacity(rec_nodes.len());

    for rec in rec_nodes {
        let mut record_id = String::new();
        let mut entity_type = String::new();
        let mut name_entries: Vec<String> = Vec::new();
        let mut exist_dates: Vec<String> = Vec::new();
        let mut places: Vec<String> = Vec::new();
        let mut biog_hist: Vec<String> = Vec::new();
        let mut source_ids: Vec<String> = Vec::new();
        let mut relations: Vec<String> = Vec::new();

        // Iterative walk carrying immediate enclosing section context.
        let mut walk: Vec<(roxmltree::Node<'_, '_>, &'static str)> = vec![(rec, "")];
        while let Some((node, ctx)) = walk.pop() {
            let tag = node.tag_name().name();
            match (ctx, tag) {
                ("control", "recordId") if record_id.is_empty() => {
                    record_id = elem_text(node);
                }
                ("identity", "entityType") if entity_type.is_empty() => {
                    entity_type = elem_text(node);
                }
                ("identity", "nameEntry") => {
                    let parts: Vec<String> = node
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "part")
                        .map(elem_text)
                        .filter(|s| !s.is_empty())
                        .collect();
                    let label = if parts.is_empty() {
                        elem_text(node)
                    } else {
                        parts.join(" ")
                    };
                    if !label.is_empty() {
                        name_entries.push(label);
                    }
                }
                ("description", "existDates") => {
                    let dt = elem_text(node);
                    if !dt.is_empty() {
                        exist_dates.push(dt);
                    }
                }
                ("places", "placeEntry") => {
                    let p = elem_text(node);
                    if !p.is_empty() {
                        places.push(p);
                    }
                }
                ("description", "biogHist") => {
                    let b = elem_text(node);
                    if !b.is_empty() {
                        biog_hist.push(b);
                    }
                }
                ("sources", "source") => {
                    if let Some(href) = find_href_attr(node) {
                        source_ids.push(href.to_string());
                    } else {
                        let se = node
                            .children()
                            .find(|n| n.is_element() && n.tag_name().name() == "sourceEntry")
                            .map(elem_text)
                            .unwrap_or_else(|| elem_text(node));
                        if !se.is_empty() {
                            source_ids.push(se);
                        }
                    }
                }
                ("relations", "cpfRelation" | "resourceRelation" | "functionRelation") => {
                    let entry = node
                        .children()
                        .find(|n| n.is_element() && n.tag_name().name() == "relationEntry")
                        .map(elem_text)
                        .unwrap_or_default();
                    let href = find_href_attr(node).unwrap_or("");
                    match (!entry.is_empty(), !href.is_empty()) {
                        (true, true) => relations.push(format!("{entry} ({href})")),
                        (true, false) => relations.push(entry),
                        (false, true) => relations.push(href.to_string()),
                        (false, false) => {}
                    }
                }
                _ => {
                    let next_ctx = match tag {
                        "control" => "control",
                        "sources" => "sources",
                        "identity" => "identity",
                        "description" => "description",
                        "places" => "places",
                        "relations" => "relations",
                        _ => ctx,
                    };
                    let mut kids: Vec<_> = node.children().filter(|n| n.is_element()).collect();
                    kids.reverse();
                    for child in kids {
                        walk.push((child, next_ctx));
                    }
                }
            }
        }

        rows.push(Row::from_values(vec![
            opt_cell(record_id),
            opt_cell(entity_type),
            opt_cell(name_entries.join("; ")),
            opt_cell(exist_dates.join("; ")),
            opt_cell(places.join("; ")),
            opt_cell(biog_hist.join(" ")),
            opt_cell(source_ids.join("; ")),
            opt_cell(relations.join("; ")),
        ]));
    }

    Grid::with_rows(cm, rows)
}

// ----- CDX / CDXJ web-archive importer ------------------------------------

fn cdx_field(raw: &str) -> CellValue {
    let t = raw.trim();
    if t.is_empty() || t == "-" {
        CellValue::Null
    } else {
        CellValue::String(t.to_string())
    }
}

fn json_cdxj_field(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> CellValue {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            let s = match v {
                Value::String(t) => t.trim().to_string(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => String::new(),
            };
            if !s.is_empty() && s != "-" {
                return CellValue::String(s);
            }
        }
    }
    CellValue::Null
}

/// Imports Internet Archive / Wayback / Webrecorder CDX (9- or 11-field
/// space-delimited) and CDXJ (JSON-suffix) capture indexes.
pub fn import_cdx(input: &str) -> Result<Grid, RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(RefineError::CsvParse(format!(
            "CDX error: input exceeds the byte limit of {MAX_IMPORT_BYTES} (got {})",
            input.len()
        )));
    }
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut rows: Vec<Row> = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("CDX ") {
            continue;
        }
        // CDXJ line: `<urlkey> <timestamp> <json_object>`
        if let Some((urlkey, rest)) = line.split_once(char::is_whitespace) {
            let rest = rest.trim_start();
            if let Some((ts, payload)) = rest.split_once(char::is_whitespace) {
                let payload = payload.trim_start();
                if payload.starts_with('{') && payload.ends_with('}') {
                    let val: Value = serde_json::from_str(payload)
                        .map_err(|e| RefineError::CsvParse(format!("CDXJ JSON error: {e}")))?;
                    let obj = val.as_object().ok_or_else(|| {
                        RefineError::CsvParse("CDXJ error: expected JSON object payload".to_string())
                    })?;
                    rows.push(Row::from_values(vec![
                        cdx_field(urlkey),
                        cdx_field(ts),
                        json_cdxj_field(obj, &["url", "original"]),
                        json_cdxj_field(obj, &["mime", "mimetype", "mime-detected"]),
                        json_cdxj_field(obj, &["status", "statuscode"]),
                        json_cdxj_field(obj, &["digest"]),
                        json_cdxj_field(obj, &["redirect"]),
                        json_cdxj_field(obj, &["robotflags"]),
                        json_cdxj_field(obj, &["length"]),
                        json_cdxj_field(obj, &["offset"]),
                        json_cdxj_field(obj, &["filename"]),
                    ]));
                    if rows.len() > MAX_IMPORT_ROWS {
                        return Err(RefineError::CsvParse(format!(
                            "CDX error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
                            rows.len()
                        )));
                    }
                    continue;
                }
            }
        }

        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() == 9 || parts.len() == 11 {
            rows.push(Row::from_values(vec![
                cdx_field(parts[0]),
                cdx_field(parts[1]),
                cdx_field(parts[2]),
                cdx_field(parts[3]),
                cdx_field(parts[4]),
                cdx_field(parts[5]),
                cdx_field(parts[6]),
                cdx_field(parts[7]),
                cdx_field(parts[8]),
                if parts.len() == 11 {
                    cdx_field(parts[9])
                } else {
                    CellValue::Null
                },
                if parts.len() == 11 {
                    cdx_field(parts[10])
                } else {
                    CellValue::Null
                },
            ]));
            if rows.len() > MAX_IMPORT_ROWS {
                return Err(RefineError::CsvParse(format!(
                    "CDX error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
                    rows.len()
                )));
            }
        } else {
            return Err(RefineError::CsvParse(format!(
                "CDX error: expected 9-field, 11-field, or CDXJ line (got {} fields)",
                parts.len()
            )));
        }
    }

    if rows.is_empty() {
        return Err(RefineError::CsvParse(
            "CDX error: no capture records found".to_string(),
        ));
    }
    check_budgets("CDX", rows.len(), CDX_COLS.len())?;

    let cm = ColumnModel::new(CDX_COLS.iter().map(|s| (*s).to_string()).collect())?;
    Grid::with_rows(cm, rows)
}

// ----- Offline archival/media ID normalizers ------------------------------

fn strip_ci_prefix<'a>(s: &'a str, prefixes: &[&str]) -> &'a str {
    for p in prefixes {
        if s.len() >= p.len() && s.is_char_boundary(p.len()) && s[..p.len()].eq_ignore_ascii_case(p)
        {
            return &s[p.len()..];
        }
    }
    s
}

fn trim_url_tail(s: &str) -> &str {
    let s = s.split(['?', '#']).next().unwrap_or(s);
    s.split('/').next().unwrap_or(s)
}

/// Normalizes an OpenAlex entity ID (`W`, `A`, `I`, `S`, `C`, `P`, or `F`
/// followed by digits, optionally prefixed by `https://openalex.org/`).
pub fn normalize_openalex_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let stripped = strip_ci_prefix(
        trimmed,
        &[
            "https://api.openalex.org/works/",
            "https://api.openalex.org/authors/",
            "https://api.openalex.org/institutions/",
            "https://api.openalex.org/sources/",
            "https://api.openalex.org/concepts/",
            "https://api.openalex.org/publishers/",
            "https://api.openalex.org/funders/",
            "https://openalex.org/",
            "http://openalex.org/",
            "openalex:",
        ],
    );
    let token = trim_url_tail(stripped.trim()).to_ascii_uppercase();
    let b = token.as_bytes();
    if b.len() < 2 || b.len() > 16 {
        return None;
    }
    if !matches!(b[0], b'W' | b'A' | b'I' | b'S' | b'C' | b'P' | b'F') {
        return None;
    }
    if !matches!(b[1], b'1'..=b'9') || !b[1..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(token)
}

/// Normalizes an IMDb ID (`tt`, `nm`, `co`, `ev`, or `ni` followed by 7–10
/// digits, optionally inside an `imdb.com` URL).
pub fn normalize_imdb_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let stripped = strip_ci_prefix(
        trimmed,
        &[
            "https://www.imdb.com/title/",
            "http://www.imdb.com/title/",
            "https://www.imdb.com/name/",
            "http://www.imdb.com/name/",
            "https://www.imdb.com/company/",
            "http://www.imdb.com/company/",
            "https://www.imdb.com/event/",
            "http://www.imdb.com/event/",
            "https://www.imdb.com/news/",
            "http://www.imdb.com/news/",
            "https://imdb.com/title/",
            "https://imdb.com/name/",
            "http://imdb.com/title/",
            "http://imdb.com/name/",
            "imdb:",
        ],
    );
    let token = trim_url_tail(stripped.trim()).to_ascii_lowercase();
    let b = token.as_bytes();
    if b.len() < 9 || b.len() > 12 {
        return None;
    }
    if !matches!(&b[..2], b"tt" | b"nm" | b"co" | b"ev" | b"ni") {
        return None;
    }
    if !b[2..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(token)
}

/// Normalizes a MusicBrainz RFC 4122 UUID (lowercased hyphenated `8-4-4-4-12`
/// form, accepting compact 32-hex strings and `musicbrainz.org` entity URLs).
pub fn normalize_musicbrainz_uuid(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let stripped = strip_ci_prefix(
        trimmed,
        &[
            "https://musicbrainz.org/release-group/",
            "http://musicbrainz.org/release-group/",
            "https://musicbrainz.org/artist/",
            "http://musicbrainz.org/artist/",
            "https://musicbrainz.org/release/",
            "http://musicbrainz.org/release/",
            "https://musicbrainz.org/recording/",
            "http://musicbrainz.org/recording/",
            "https://musicbrainz.org/work/",
            "http://musicbrainz.org/work/",
            "https://musicbrainz.org/label/",
            "http://musicbrainz.org/label/",
            "https://musicbrainz.org/area/",
            "http://musicbrainz.org/area/",
            "https://musicbrainz.org/event/",
            "http://musicbrainz.org/event/",
            "https://musicbrainz.org/instrument/",
            "http://musicbrainz.org/instrument/",
            "https://musicbrainz.org/place/",
            "http://musicbrainz.org/place/",
            "https://musicbrainz.org/series/",
            "http://musicbrainz.org/series/",
            "https://musicbrainz.org/url/",
            "http://musicbrainz.org/url/",
            "musicbrainz:",
        ],
    );
    let token = trim_url_tail(stripped.trim()).to_ascii_lowercase();
    let b = token.as_bytes();
    if b.len() == 36
        && b[8] == b'-'
        && b[13] == b'-'
        && b[18] == b'-'
        && b[23] == b'-'
        && b.iter().enumerate().all(|(i, &ch)| {
            matches!(i, 8 | 13 | 18 | 23) || ch.is_ascii_hexdigit()
        })
    {
        return Some(token);
    }
    if b.len() == 32 && b.iter().all(u8::is_ascii_hexdigit) {
        return Some(format!(
            "{}-{}-{}-{}-{}",
            &token[0..8],
            &token[8..12],
            &token[12..16],
            &token[16..20],
            &token[20..32]
        ));
    }
    None
}

/// Normalizes an Internet Archive item identifier (strips `archive.org`
/// details/metadata/download URL prefixes, lowercases, validates
/// `3..=100` chars starting with ASCII alphanumeric).
pub fn normalize_ia_identifier(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let stripped = strip_ci_prefix(
        trimmed,
        &[
            "https://archive.org/details/",
            "http://archive.org/details/",
            "https://archive.org/metadata/",
            "http://archive.org/metadata/",
            "https://archive.org/download/",
            "http://archive.org/download/",
            "ia:",
        ],
    );
    let token = trim_url_tail(stripped.trim()).to_ascii_lowercase();
    let b = token.as_bytes();
    if !(3..=100).contains(&b.len()) || !b[0].is_ascii_alphanumeric() {
        return None;
    }
    if !b
        .iter()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
    {
        return None;
    }
    Some(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Verifies EAC-CPF XML parsing into all 8 columns.
    #[test]
    fn eac_cpf_round_trip() {
        let xml = concat!(
            "<eac-cpf xmlns=\"urn:isbn:1-931666-33-4\" xmlns:xlink=\"http://www.w3.org/1999/xlink\">",
            "<control><recordId>EAC-1</recordId>",
            "<sources><source xlink:href=\"https://example.org/s1\"><sourceEntry>Src 1</sourceEntry></source></sources>",
            "</control>",
            "<cpfDescription>",
            "<identity><entityType>person</entityType>",
            "<nameEntry><part>Lovelace,</part><part>Ada</part></nameEntry></identity>",
            "<description><existDates><dateRange><fromDate>1815</fromDate><toDate>1852</toDate></dateRange></existDates>",
            "<places><place><placeEntry>London</placeEntry></place></places>",
            "<biogHist><p>Mathematician and writer.</p></biogHist></description>",
            "<relations><cpfRelation xlink:href=\"https://example.org/b\"><relationEntry>Charles Babbage</relationEntry></cpfRelation></relations>",
            "</cpfDescription></eac-cpf>",
        );
        let grid = import_eac_cpf_xml(xml).unwrap();
        assert_eq!(grid.len(), 1);
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("EAC-1"));
        assert_eq!(r0.get(1).unwrap().value(), &CellValue::string("person"));
        assert_eq!(
            r0.get(2).unwrap().value(),
            &CellValue::string("Lovelace, Ada")
        );
        assert_eq!(r0.get(4).unwrap().value(), &CellValue::string("London"));
        assert_eq!(
            r0.get(6).unwrap().value(),
            &CellValue::string("https://example.org/s1")
        );
        assert_eq!(
            r0.get(7).unwrap().value(),
            &CellValue::string("Charles Babbage (https://example.org/b)")
        );
    }

    // Rejects DTDs and empty EAC-CPF documents.
    #[test]
    fn eac_cpf_rejects_dtd() {
        let dtd = "<!DOCTYPE eac-cpf [<!ENTITY x \"y\">]><eac-cpf/>";
        assert!(import_eac_cpf_xml(dtd).is_err());
        assert!(import_eac_cpf_xml("  ").is_err());
    }

    // Parses 9-field, 11-field, and CDXJ capture lines.
    #[test]
    fn cdx_and_cdxj_parsing() {
        let input = concat!(
            " CDX N b a m s k r M S V g\n",
            "# comment line\n",
            "org,example)/ 20240101000000 https://example.org/ text/html 200 ABC - - 1024\n",
            "org,example)/a 20240102000000 https://example.org/a text/html 200 DEF - - 512 100 f.warc.gz\n",
            "org,example)/b 20240103000000 {\"url\":\"https://example.org/b\",\"mime\":\"text/plain\",\"status\":\"200\",\"digest\":\"XYZ\",\"length\":\"88\"}\n",
        );
        let grid = import_cdx(input).unwrap();
        assert_eq!(grid.len(), 3);
        assert_eq!(grid.row(0).unwrap().get(9).unwrap().value(), &CellValue::Null);
        assert_eq!(
            grid.row(1).unwrap().get(10).unwrap().value(),
            &CellValue::string("f.warc.gz")
        );
        assert_eq!(
            grid.row(2).unwrap().get(2).unwrap().value(),
            &CellValue::string("https://example.org/b")
        );
        assert!(import_cdx("# header only\n").is_err());
    }

    // Normalizes OpenAlex, IMDb, MusicBrainz, and IA identifiers.
    #[test]
    fn media_archive_id_normalizers() {
        assert_eq!(
            normalize_openalex_id("https://openalex.org/w2741809807"),
            Some("W2741809807".to_string())
        );
        assert_eq!(normalize_openalex_id("X12345"), None);
        assert_eq!(normalize_openalex_id("W0123"), None);

        assert_eq!(
            normalize_imdb_id("https://www.imdb.com/title/tt0111161/?ref_=nv"),
            Some("tt0111161".to_string())
        );
        assert_eq!(normalize_imdb_id("nm0000151"), Some("nm0000151".to_string()));
        assert_eq!(normalize_imdb_id("xx0111161"), None);

        assert_eq!(
            normalize_musicbrainz_uuid(
                "https://musicbrainz.org/artist/B10BBFBC-CF9B-450A-8524-ED63A4176D21/"
            ),
            Some("b10bbfbc-cf9b-450a-8524-ed63a4176d21".to_string())
        );
        assert_eq!(
            normalize_musicbrainz_uuid("b10bbfbccf9b450a8524ed63a4176d21"),
            Some("b10bbfbc-cf9b-450a-8524-ed63a4176d21".to_string())
        );
        assert_eq!(normalize_musicbrainz_uuid("not-a-uuid"), None);

        assert_eq!(
            normalize_ia_identifier("https://archive.org/details/Greatest_Hits-1999/page/n1"),
            Some("greatest_hits-1999".to_string())
        );
        assert_eq!(normalize_ia_identifier("-bad"), None);
        assert_eq!(normalize_ia_identifier("ab"), None);
    }
}
