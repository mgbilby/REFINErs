//! Pure-Rust, zero-dependency, offline MODS XML importer, citation-link
//! normalizer, and bounded co-citation / bibliographic-coupling builders.
//!
//! Zero `unsafe`, zero recursion (iterative `roxmltree` walks only), and
//! `wasm32`-clean. Reuses [`crate::identifiers::normalize_doi`] and
//! [`crate::bibliometrics::{NetworkEdge, MAX_COAUTHORSHIP_EDGES}`].

use std::collections::{BTreeMap, BTreeSet};

use crate::bibliometrics::{NetworkEdge, MAX_COAUTHORSHIP_EDGES};
use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::identifiers::normalize_doi;
use crate::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

const MODS_COLS: [&str; 12] = [
    "title",
    "authors",
    "year",
    "container",
    "volume",
    "issue",
    "pages",
    "doi",
    "isbn",
    "issn",
    "abstract",
    "subjects",
];

fn opt_cell(s: String) -> CellValue {
    if s.is_empty() {
        CellValue::Null
    } else {
        CellValue::String(s)
    }
}

fn check_mods_budgets(rows: usize, cols: usize) -> Result<(), RefineError> {
    if cols > MAX_COLUMNS {
        return Err(RefineError::CsvParse(format!(
            "MODS XML error: import exceeds the columns limit of {MAX_COLUMNS} (got {cols})"
        )));
    }
    if rows > MAX_IMPORT_ROWS {
        return Err(RefineError::CsvParse(format!(
            "MODS XML error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {rows})"
        )));
    }
    let cells = (rows as u64).checked_mul(cols as u64).ok_or_else(|| {
        RefineError::CsvParse("MODS XML error: cell count overflows u64".to_string())
    })?;
    if cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "MODS XML error: import exceeds the total cells limit of {MAX_TOTAL_CELLS} (got {cells})"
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
    out.trim().to_string()
}

fn format_mods_name(node: roxmltree::Node<'_, '_>) -> String {
    let mut family = String::new();
    let mut given = String::new();
    let mut plain = Vec::new();
    for child in node.children().filter(|n| n.is_element()) {
        if child.tag_name().name() != "namePart" {
            continue;
        }
        let text = elem_text(child);
        if text.is_empty() {
            continue;
        }
        match child.attribute("type").map(str::to_ascii_lowercase).as_deref() {
            Some("family") if family.is_empty() => family = text,
            Some("given") if given.is_empty() => given = text,
            Some("date") => {}
            _ => plain.push(text),
        }
    }
    if !family.is_empty() && !given.is_empty() {
        format!("{family}, {given}")
    } else if !family.is_empty() {
        family
    } else if !given.is_empty() {
        given
    } else {
        plain.join(" ")
    }
}

/// Imports MODS XML (`<mods>` or `<modsCollection><mods>...</mods></modsCollection>`)
/// with DTDs disabled and iterative `roxmltree` traversal.
pub fn import_mods_xml(input: &str) -> Result<Grid, RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(RefineError::CsvParse(format!(
            "MODS XML error: input exceeds the byte limit of {MAX_IMPORT_BYTES} (got {})",
            input.len()
        )));
    }
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    if text.trim().is_empty() {
        return Err(RefineError::CsvParse(
            "MODS XML error: empty input".to_string(),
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
    .map_err(|e| RefineError::CsvParse(format!("MODS XML error: {e}")))?;

    // Iterative walk gathering top-level <mods> records.
    let mut rec_nodes = Vec::new();
    let mut stack = vec![doc.root_element()];
    while let Some(node) = stack.pop() {
        if node.tag_name().name() == "mods" {
            rec_nodes.push(node);
            if rec_nodes.len() > MAX_IMPORT_ROWS {
                return Err(RefineError::CsvParse(format!(
                    "MODS XML error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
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
            "MODS XML error: no <mods> elements found".to_string(),
        ));
    }
    check_mods_budgets(rec_nodes.len(), MODS_COLS.len())?;

    let cm = ColumnModel::new(MODS_COLS.iter().map(|s| (*s).to_string()).collect())?;
    let mut rows = Vec::with_capacity(rec_nodes.len());

    for rec in rec_nodes {
        let mut title = String::new();
        let mut authors: Vec<String> = Vec::new();
        let mut year = String::new();
        let mut container = String::new();
        let mut volume = String::new();
        let mut issue = String::new();
        let mut pages = String::new();
        let mut doi = String::new();
        let mut isbn = String::new();
        let mut issn = String::new();
        let mut abstract_txt = String::new();
        let mut subjects: Vec<String> = Vec::new();

        for child in rec.children().filter(|n| n.is_element()) {
            match child.tag_name().name() {
                "titleInfo" if title.is_empty() => {
                    for sub in child.children().filter(|n| n.is_element()) {
                        if sub.tag_name().name() == "title" {
                            title = elem_text(sub);
                            break;
                        }
                    }
                }
                "name" => {
                    let a = format_mods_name(child);
                    if !a.is_empty() {
                        authors.push(a);
                    }
                }
                "originInfo" if year.is_empty() => {
                    for sub in child.children().filter(|n| n.is_element()) {
                        let tname = sub.tag_name().name();
                        if tname == "dateIssued" || (tname == "dateCreated" && year.is_empty()) {
                            let val = elem_text(sub);
                            if !val.is_empty() {
                                year = val;
                                if tname == "dateIssued" {
                                    break;
                                }
                            }
                        }
                    }
                }
                "relatedItem" => {
                    let is_host = child
                        .attribute("type")
                        .is_some_and(|t| t.eq_ignore_ascii_case("host"));
                    if !is_host {
                        continue;
                    }
                    for sub in child.children().filter(|n| n.is_element()) {
                        match sub.tag_name().name() {
                            "titleInfo" if container.is_empty() => {
                                for s2 in sub.children().filter(|n| n.is_element()) {
                                    if s2.tag_name().name() == "title" {
                                        container = elem_text(s2);
                                        break;
                                    }
                                }
                            }
                            "part" => {
                                for part_el in sub.children().filter(|n| n.is_element()) {
                                    match part_el.tag_name().name() {
                                        "detail" => {
                                            let dtype = part_el
                                                .attribute("type")
                                                .map(str::to_ascii_lowercase);
                                            let num = part_el
                                                .children()
                                                .find(|n| {
                                                    n.is_element()
                                                        && n.tag_name().name() == "number"
                                                })
                                                .map(elem_text)
                                                .unwrap_or_default();
                                            match dtype.as_deref() {
                                                Some("volume") if volume.is_empty() => {
                                                    volume = num;
                                                }
                                                Some("issue") if issue.is_empty() => issue = num,
                                                _ => {}
                                            }
                                        }
                                        "extent" if pages.is_empty() => {
                                            let mut p_start = String::new();
                                            let mut p_end = String::new();
                                            for ex in part_el.children().filter(|n| n.is_element())
                                            {
                                                match ex.tag_name().name() {
                                                    "start" => p_start = elem_text(ex),
                                                    "end" => p_end = elem_text(ex),
                                                    _ => {}
                                                }
                                            }
                                            if !p_start.is_empty() && !p_end.is_empty() {
                                                pages = format!("{p_start}-{p_end}");
                                            } else if !p_start.is_empty() {
                                                pages = p_start;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "identifier" => {
                    let raw = elem_text(child);
                    if raw.is_empty() {
                        continue;
                    }
                    match child.attribute("type").map(str::to_ascii_lowercase).as_deref() {
                        Some("doi") if doi.is_empty() => {
                            doi = normalize_doi(&raw).unwrap_or(raw);
                        }
                        Some("isbn") if isbn.is_empty() => isbn = raw,
                        Some("issn") if issn.is_empty() => issn = raw,
                        _ => {}
                    }
                }
                "abstract" if abstract_txt.is_empty() => abstract_txt = elem_text(child),
                "subject" => {
                    for sub in child.children().filter(|n| n.is_element()) {
                        if sub.tag_name().name() == "topic" {
                            let t = elem_text(sub);
                            if !t.is_empty() {
                                subjects.push(t);
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        rows.push(Row::from_values(vec![
            opt_cell(title),
            opt_cell(authors.join("; ")),
            opt_cell(year),
            opt_cell(container),
            opt_cell(volume),
            opt_cell(issue),
            opt_cell(pages),
            opt_cell(doi),
            opt_cell(isbn),
            opt_cell(issn),
            opt_cell(abstract_txt),
            opt_cell(subjects.join("; ")),
        ]));
    }

    Grid::with_rows(cm, rows)
}

// ----- Citation-link normalizer (OpenCitations / Scholix style) -----------

/// Canonicalized `(citing, cited, timespan)` link returned by [`normalize_citation_link`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CitationLink {
    pub citing: String,
    pub cited: String,
    pub timespan: Option<String>,
    pub self_citation: bool,
}

/// Normalizes an OpenCitations/Scholix-style `(citing, cited, timespan)` link,
/// canonicalizing both DOIs via [`normalize_doi`] and flagging self-citations.
/// Returns `None` if either endpoint is not a valid DOI.
pub fn normalize_citation_link(
    citing: &str,
    cited: &str,
    timespan: Option<&str>,
) -> Option<CitationLink> {
    let norm_citing = normalize_doi(citing)?;
    let norm_cited = normalize_doi(cited)?;
    let self_citation = norm_citing == norm_cited;
    let timespan = timespan
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(CitationLink {
        citing: norm_citing,
        cited: norm_cited,
        timespan,
        self_citation,
    })
}

// ----- Bounded co-citation & bibliographic-coupling edge builders ---------

/// Shared bounded pair-projection helper used by co-citation and coupling.
fn build_bipartite_pairs(
    groups: BTreeMap<String, BTreeSet<String>>,
    max_degree: usize,
    max_edges: usize,
) -> Vec<NetworkEdge> {
    let deg_cap = max_degree.clamp(1, MAX_COAUTHORSHIP_EDGES);
    let edge_cap = max_edges.clamp(1, MAX_COAUTHORSHIP_EDGES);
    let mut weights: BTreeMap<(String, String), usize> = BTreeMap::new();

    'outer: for members in groups.into_values() {
        if members.len() < 2 || members.len() > deg_cap {
            continue;
        }
        let items: Vec<String> = members.into_iter().collect();
        for i in 0..items.len() {
            for j in (i + 1)..items.len() {
                let key = (items[i].clone(), items[j].clone());
                if let Some(w) = weights.get_mut(&key) {
                    *w += 1;
                } else if weights.len() >= edge_cap {
                    break 'outer;
                } else {
                    weights.insert(key, 1);
                }
            }
        }
    }

    weights
        .into_iter()
        .map(|((source, target), weight)| NetworkEdge {
            source,
            target,
            weight,
        })
        .collect()
}

/// Builds bounded undirected **co-citation** edges: two cited papers share an
/// edge weighted by the number of citing papers that cite both.
///
/// Citing papers with more than `max_degree` distinct references are skipped
/// to prevent O(N²) pair blowups; total edges are capped at `max_edges`
/// (clamped to `1..=MAX_COAUTHORSHIP_EDGES`).
pub fn build_cocitation_edges(
    citations: &[(String, String)],
    max_degree: usize,
    max_edges: usize,
) -> Vec<NetworkEdge> {
    let mut by_citing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (citing, cited) in citations {
        let a = citing.trim();
        let b = cited.trim();
        if a.is_empty() || b.is_empty() || a == b {
            continue;
        }
        by_citing
            .entry(a.to_string())
            .or_default()
            .insert(b.to_string());
    }
    build_bipartite_pairs(by_citing, max_degree, max_edges)
}

/// Builds bounded undirected **bibliographic coupling** edges: two citing
/// papers share an edge weighted by the number of references they cite in common.
///
/// Cited references with more than `max_degree` distinct citing papers are
/// skipped to prevent hub O(N²) explosions; total edges are capped at `max_edges`
/// (clamped to `1..=MAX_COAUTHORSHIP_EDGES`).
pub fn build_bib_coupling_edges(
    citations: &[(String, String)],
    max_degree: usize,
    max_edges: usize,
) -> Vec<NetworkEdge> {
    let mut by_cited: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (citing, cited) in citations {
        let a = citing.trim();
        let b = cited.trim();
        if a.is_empty() || b.is_empty() || a == b {
            continue;
        }
        by_cited
            .entry(b.to_string())
            .or_default()
            .insert(a.to_string());
    }
    build_bipartite_pairs(by_cited, max_degree, max_edges)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Verifies MODS XML record parsing into all 12 columns.
    #[test]
    fn mods_xml_round_trip() {
        let xml = concat!(
            "<modsCollection xmlns=\"http://www.loc.gov/mods/v3\">",
            "<mods>",
            "<titleInfo><title>Rust Bibliometrics</title></titleInfo>",
            "<name><namePart type=\"family\">Lovelace</namePart><namePart type=\"given\">Ada</namePart></name>",
            "<name><namePart type=\"family\">Turing</namePart><namePart type=\"given\">Alan</namePart></name>",
            "<originInfo><dateIssued>2025</dateIssued></originInfo>",
            "<relatedItem type=\"host\">",
            "<titleInfo><title>Data Journal</title></titleInfo>",
            "<part><detail type=\"volume\"><number>4</number></detail>",
            "<detail type=\"issue\"><number>2</number></detail>",
            "<extent unit=\"page\"><start>10</start><end>25</end></extent></part>",
            "</relatedItem>",
            "<identifier type=\"doi\">https://doi.org/10.1000/XYZ</identifier>",
            "<identifier type=\"issn\">0317-8471</identifier>",
            "<abstract>A concise study.</abstract>",
            "<subject><topic>Data</topic><topic>Graphs</topic></subject>",
            "</mods></modsCollection>",
        );
        let grid = import_mods_xml(xml).unwrap();
        assert_eq!(grid.len(), 1);
        let r0 = grid.row(0).unwrap();
        assert_eq!(
            r0.get(0).unwrap().value(),
            &CellValue::string("Rust Bibliometrics")
        );
        assert_eq!(
            r0.get(1).unwrap().value(),
            &CellValue::string("Lovelace, Ada; Turing, Alan")
        );
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::string("2025"));
        assert_eq!(r0.get(3).unwrap().value(), &CellValue::string("Data Journal"));
        assert_eq!(r0.get(4).unwrap().value(), &CellValue::string("4"));
        assert_eq!(r0.get(5).unwrap().value(), &CellValue::string("2"));
        assert_eq!(r0.get(6).unwrap().value(), &CellValue::string("10-25"));
        assert_eq!(r0.get(7).unwrap().value(), &CellValue::string("10.1000/xyz"));
        assert_eq!(r0.get(9).unwrap().value(), &CellValue::string("0317-8471"));
        assert_eq!(
            r0.get(11).unwrap().value(),
            &CellValue::string("Data; Graphs")
        );
    }

    // Rejects DTDs, empty inputs, and documents without <mods>.
    #[test]
    fn mods_xml_rejects_dtd_and_empty() {
        let dtd = "<!DOCTYPE mods [<!ENTITY x \"y\">]><mods/>";
        assert!(import_mods_xml(dtd).is_err());
        assert!(import_mods_xml("   ").is_err());
        assert!(import_mods_xml("<root><other/></root>").is_err());
    }

    // Normalizes DOI pairs and flags self-citations.
    #[test]
    fn citation_link_norm_and_self_cite() {
        let link = normalize_citation_link(
            "https://doi.org/10.1000/A",
            "doi:10.1000/B",
            Some(" P1Y2M "),
        )
        .unwrap();
        assert_eq!(link.citing, "10.1000/a");
        assert_eq!(link.cited, "10.1000/b");
        assert_eq!(link.timespan.as_deref(), Some("P1Y2M"));
        assert!(!link.self_citation);

        let self_link =
            normalize_citation_link("10.1000/A", "http://dx.doi.org/10.1000/a", None).unwrap();
        assert!(self_link.self_citation);
        assert!(self_link.timespan.is_none());
        assert!(normalize_citation_link("bad", "10.1000/b", None).is_none());
    }

    // Checks hand-calculated co-citation and coupling edge weights.
    #[test]
    fn cocitation_and_coupling_weights() {
        // P1 cites R1, R2; P2 cites R1, R2, R3
        let cites = vec![
            ("P1".to_string(), "R1".to_string()),
            ("P1".to_string(), "R2".to_string()),
            ("P2".to_string(), "R1".to_string()),
            ("P2".to_string(), "R2".to_string()),
            ("P2".to_string(), "R3".to_string()),
        ];
        let cocit = build_cocitation_edges(&cites, 10, 100);
        // (R1,R2)=2, (R1,R3)=1, (R2,R3)=1
        assert_eq!(cocit.len(), 3);
        assert_eq!(
            cocit[0],
            NetworkEdge {
                source: "R1".to_string(),
                target: "R2".to_string(),
                weight: 2,
            }
        );

        let coup = build_bib_coupling_edges(&cites, 10, 100);
        // (P1,P2)=2 (shared R1 and R2)
        assert_eq!(
            coup,
            vec![NetworkEdge {
                source: "P1".to_string(),
                target: "P2".to_string(),
                weight: 2,
            }]
        );
    }

    // Enforces per-node degree cap and total edge cap.
    #[test]
    fn graph_builders_enforce_caps() {
        let cites = vec![
            ("P1".to_string(), "R1".to_string()),
            ("P1".to_string(), "R2".to_string()),
            ("P1".to_string(), "R3".to_string()),
        ];
        // Degree cap 2 skips P1 (3 references).
        assert!(build_cocitation_edges(&cites, 2, 100).is_empty());
        // Edge cap 1 keeps only 1 of 3 pairs.
        assert_eq!(build_cocitation_edges(&cites, 10, 1).len(), 1);
    }
}
