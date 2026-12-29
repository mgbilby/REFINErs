//! Pure-Rust, zero-dependency, bounded offline bibliometrics and
//! co-authorship citation-network helpers.
//!
//! Zero `unsafe`, zero network calls, and `wasm32`-clean. Reuses
//! [`crate::identifiers::normalize_doi`] for optional DOI deduplication.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::{json, Value};

use crate::error::RefineError;
use crate::grid::Grid;
use crate::identifiers::normalize_doi;
use crate::value::CellValue;

/// Hard upper bound on authors expanded per row in [`build_coauthorship_edges`].
pub const MAX_COAUTHORS_PER_ROW: usize = 100;
/// Hard upper bound on unique undirected edges emitted by [`build_coauthorship_edges`].
pub const MAX_COAUTHORSHIP_EDGES: usize = 50_000;

// ----- Citation impact metrics --------------------------------------------

/// Returns the Hirsch *h*-index: the largest `h` such that at least `h`
/// papers have `>= h` citations.
pub fn h_index(citations: &[u64]) -> usize {
    if citations.is_empty() {
        return 0;
    }
    let mut sorted = citations.to_vec();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    let mut h = 0usize;
    for (i, &c) in sorted.iter().enumerate() {
        if c >= (i + 1) as u64 {
            h = i + 1;
        } else {
            break;
        }
    }
    h
}

/// Returns Egghe's *g*-index: the largest `g` such that the top `g` papers
/// received at least `g²` citations combined.
pub fn g_index(citations: &[u64]) -> usize {
    if citations.is_empty() {
        return 0;
    }
    let mut sorted = citations.to_vec();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    let mut cum: u128 = 0;
    let mut g = 0usize;
    for (i, &c) in sorted.iter().enumerate() {
        cum = cum.saturating_add(u128::from(c));
        let rank = (i + 1) as u128;
        if cum >= rank * rank {
            g = i + 1;
        }
    }
    g
}

/// Returns the *i10*-index: number of papers with at least 10 citations.
pub fn i10_index(citations: &[u64]) -> usize {
    citations.iter().filter(|&&c| c >= 10).count()
}

/// Returns the mean citations per paper (`0.0` when `citations` is empty).
pub fn citations_per_paper(citations: &[u64]) -> f64 {
    if citations.is_empty() {
        return 0.0;
    }
    let total: u128 = citations.iter().map(|&c| u128::from(c)).sum();
    total as f64 / citations.len() as f64
}

/// Returns the fraction of papers with zero citations (`0.0` when empty).
pub fn uncited_ratio(citations: &[u64]) -> f64 {
    if citations.is_empty() {
        return 0.0;
    }
    let uncited = citations.iter().filter(|&&c| c == 0).count();
    uncited as f64 / citations.len() as f64
}

/// Summary bundle returned by [`compute_citation_impact`].
#[derive(Clone, Debug, PartialEq)]
pub struct CitationImpactSummary {
    pub paper_count: usize,
    pub total_citations: u128,
    pub h_index: usize,
    pub g_index: usize,
    pub i10_index: usize,
    pub citations_per_paper: f64,
    pub uncited_ratio: f64,
}

impl CitationImpactSummary {
    pub fn to_json(&self) -> Value {
        json!({
            "paper_count": self.paper_count,
            "total_citations": self.total_citations.to_string(),
            "h_index": self.h_index,
            "g_index": self.g_index,
            "i10_index": self.i10_index,
            "citations_per_paper": self.citations_per_paper,
            "uncited_ratio": self.uncited_ratio,
        })
    }
}

/// Computes all scalar citation impact metrics in one pass over `citations`.
pub fn compute_citation_impact(citations: &[u64]) -> CitationImpactSummary {
    let total_citations: u128 = citations.iter().map(|&c| u128::from(c)).sum();
    CitationImpactSummary {
        paper_count: citations.len(),
        total_citations,
        h_index: h_index(citations),
        g_index: g_index(citations),
        i10_index: i10_index(citations),
        citations_per_paper: citations_per_paper(citations),
        uncited_ratio: uncited_ratio(citations),
    }
}

// ----- Classical bibliometric distributions -------------------------------

/// Three-zone Bradford scatter partition produced by [`bradford_zones`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BradfordZones {
    pub zone1: Vec<(String, usize)>,
    pub zone2: Vec<(String, usize)>,
    pub zone3: Vec<(String, usize)>,
    pub total_journals: usize,
    pub total_articles: usize,
}

impl BradfordZones {
    pub fn to_json(&self) -> Value {
        let to_arr = |v: &[(String, usize)]| -> Vec<Value> {
            v.iter()
                .map(|(j, c)| json!({ "journal": j, "count": c }))
                .collect()
        };
        json!({
            "zone1": to_arr(&self.zone1),
            "zone2": to_arr(&self.zone2),
            "zone3": to_arr(&self.zone3),
            "total_journals": self.total_journals,
            "total_articles": self.total_articles,
        })
    }
}

/// Partitions journal article counts into three Bradford zones, each aiming
/// for roughly one third of total articles (core → middle → periphery).
pub fn bradford_zones(journals: &[&str]) -> BradfordZones {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_articles = 0usize;
    for raw in journals {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        *counts.entry(name.to_string()).or_default() += 1;
        total_articles += 1;
    }
    let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let total_journals = ranked.len();

    let mut zones = BradfordZones {
        total_journals,
        total_articles,
        ..BradfordZones::default()
    };
    if total_articles == 0 {
        return zones;
    }
    let z1_target = total_articles.div_ceil(3);
    let z2_target = (total_articles.saturating_mul(2)).div_ceil(3);
    let mut cumulative = 0usize;
    for (journal, count) in ranked {
        if cumulative < z1_target {
            zones.zone1.push((journal, count));
        } else if cumulative < z2_target {
            zones.zone2.push((journal, count));
        } else {
            zones.zone3.push((journal, count));
        }
        cumulative += count;
    }
    zones
}

/// Computes Lotka's productivity distribution: sorted `(articles_per_author, author_count)` pairs.
pub fn lotka_distribution(authors: &[&str]) -> Vec<(usize, usize)> {
    let mut per_author: BTreeMap<&str, usize> = BTreeMap::new();
    for raw in authors {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        *per_author.entry(name).or_default() += 1;
    }
    let mut freq: BTreeMap<usize, usize> = BTreeMap::new();
    for count in per_author.into_values() {
        *freq.entry(count).or_default() += 1;
    }
    freq.into_iter().collect()
}

/// Computes bounded Zipf top-`N` lowercased alphanumeric term frequencies
/// (sorted by count descending, then term ascending).
pub fn zipf_terms(texts: &[&str], top_n: usize) -> Vec<(String, usize)> {
    if top_n == 0 {
        return Vec::new();
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for text in texts {
        let mut word = String::new();
        for ch in text.chars() {
            if ch.is_alphanumeric() {
                for lc in ch.to_lowercase() {
                    word.push(lc);
                }
            } else if !word.is_empty() {
                *counts.entry(std::mem::take(&mut word)).or_default() += 1;
            }
        }
        if !word.is_empty() {
            *counts.entry(word).or_default() += 1;
        }
    }
    let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(top_n);
    ranked
}

// ----- Bounded co-authorship network & XML exporters ----------------------

/// A weighted undirected co-authorship edge (`source < target`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkEdge {
    pub source: String,
    pub target: String,
    pub weight: usize,
}

/// Bounded graph built by [`build_coauthorship_edges`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoauthorshipGraph {
    pub nodes: Vec<String>,
    pub edges: Vec<NetworkEdge>,
    pub skipped_rows: usize,
    pub truncated: bool,
    pub unique_dois: usize,
}

impl CoauthorshipGraph {
    pub fn to_json(&self) -> Value {
        json!({
            "nodes": self.nodes,
            "edges": self
                .edges
                .iter()
                .map(|e| json!({ "source": e.source, "target": e.target, "weight": e.weight }))
                .collect::<Vec<_>>(),
            "skipped_rows": self.skipped_rows,
            "truncated": self.truncated,
            "unique_dois": self.unique_dois,
        })
    }
}

/// Builds a bounded undirected co-authorship graph from a multi-valued
/// author column.
///
/// - Rows with more than `max_authors_per_row` (clamped to
///   `1..=MAX_COAUTHORS_PER_ROW`) distinct authors are skipped to prevent
///   O(N²) pair explosions.
/// - Unique edges are capped at `max_edges` (clamped to
///   `1..=MAX_COAUTHORSHIP_EDGES`).
/// - When `doi_col` is supplied, duplicate papers sharing the same
///   normalized DOI ([`normalize_doi`]) are skipped.
pub fn build_coauthorship_edges(
    grid: &Grid,
    author_col: usize,
    doi_col: Option<usize>,
    delimiter: &str,
    max_authors_per_row: usize,
    max_edges: usize,
) -> Result<CoauthorshipGraph, RefineError> {
    let width = grid.column_model().len();
    if author_col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: author_col,
            len: width,
        });
    }
    if let Some(col) = doi_col {
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: col,
                len: width,
            });
        }
    }

    let author_cap = max_authors_per_row.clamp(1, MAX_COAUTHORS_PER_ROW);
    let edge_cap = max_edges.clamp(1, MAX_COAUTHORSHIP_EDGES);
    let delim = if delimiter.is_empty() { ";" } else { delimiter };

    let mut seen_dois: BTreeSet<String> = BTreeSet::new();
    let mut node_set: BTreeSet<String> = BTreeSet::new();
    let mut edge_weights: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut skipped_rows = 0usize;
    let mut truncated = false;

    'rows: for row in grid.rows() {
        if let Some(dc) = doi_col {
            if let Some(CellValue::String(raw_doi)) = row.get(dc).map(|c| c.value()) {
                if let Some(norm) = normalize_doi(raw_doi) {
                    if !seen_dois.insert(norm) {
                        continue;
                    }
                }
            }
        }
        let Some(CellValue::String(raw_authors)) = row.get(author_col).map(|c| c.value()) else {
            continue;
        };
        let unique: BTreeSet<String> = raw_authors
            .split(delim)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if unique.len() < 2 {
            if let Some(only) = unique.into_iter().next() {
                node_set.insert(only);
            }
            continue;
        }
        if unique.len() > author_cap {
            skipped_rows += 1;
            continue;
        }
        let authors: Vec<String> = unique.into_iter().collect();
        for a in &authors {
            node_set.insert(a.clone());
        }
        for i in 0..authors.len() {
            for j in (i + 1)..authors.len() {
                let pair = (authors[i].clone(), authors[j].clone());
                if let Some(w) = edge_weights.get_mut(&pair) {
                    *w += 1;
                } else if edge_weights.len() >= edge_cap {
                    truncated = true;
                    break 'rows;
                } else {
                    edge_weights.insert(pair, 1);
                }
            }
        }
    }

    let nodes: Vec<String> = node_set.into_iter().collect();
    let edges: Vec<NetworkEdge> = edge_weights
        .into_iter()
        .map(|((source, target), weight)| NetworkEdge {
            source,
            target,
            weight,
        })
        .collect();

    Ok(CoauthorshipGraph {
        nodes,
        edges,
        skipped_rows,
        truncated,
        unique_dois: seen_dois.len(),
    })
}

/// Single-pass XML text/attribute escaping directly into `out`.
fn write_xml_escaped(out: &mut String, text: &str) {
    let bytes = text.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&apos;",
            _ => continue,
        };
        if start < i {
            out.push_str(&text[start..i]);
        }
        out.push_str(esc);
        start = i + 1;
    }
    if start < bytes.len() {
        out.push_str(&text[start..]);
    }
}

fn collect_sorted_nodes(edges: &[NetworkEdge]) -> Vec<&str> {
    let mut set: BTreeSet<&str> = BTreeSet::new();
    for edge in edges {
        set.insert(edge.source.as_str());
        set.insert(edge.target.as_str());
    }
    set.into_iter().collect()
}

/// Exports undirected weighted edges as deterministic GraphML 1.0 XML.
pub fn export_edges_graphml(edges: &[NetworkEdge]) -> String {
    let nodes = collect_sorted_nodes(edges);
    let mut out = String::with_capacity(256 + nodes.len() * 48 + edges.len() * 96);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<graphml xmlns=\"http://graphml.graphdrawing.org/xmlns\">\n");
    out.push_str("  <key id=\"w\" for=\"edge\" attr.name=\"weight\" attr.type=\"int\"/>\n");
    out.push_str("  <graph id=\"G\" edgedefault=\"undirected\">\n");
    for node in &nodes {
        out.push_str("    <node id=\"");
        write_xml_escaped(&mut out, node);
        out.push_str("\"/>\n");
    }
    for (idx, edge) in edges.iter().enumerate() {
        let _ = write!(out, "    <edge id=\"e{idx}\" source=\"");
        write_xml_escaped(&mut out, &edge.source);
        out.push_str("\" target=\"");
        write_xml_escaped(&mut out, &edge.target);
        let _ = writeln!(
            out,
            "\"><data key=\"w\">{}</data></edge>",
            edge.weight
        );
    }
    out.push_str("  </graph>\n</graphml>\n");
    out
}

/// Exports undirected weighted edges as deterministic GEXF 1.2 XML.
pub fn export_edges_gexf(edges: &[NetworkEdge]) -> String {
    let nodes = collect_sorted_nodes(edges);
    let mut out = String::with_capacity(256 + nodes.len() * 64 + edges.len() * 96);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<gexf xmlns=\"http://www.gexf.net/1.2draft\" version=\"1.2\">\n");
    out.push_str("  <graph mode=\"static\" defaultedgetype=\"undirected\">\n");
    out.push_str("    <nodes>\n");
    for node in &nodes {
        out.push_str("      <node id=\"");
        write_xml_escaped(&mut out, node);
        out.push_str("\" label=\"");
        write_xml_escaped(&mut out, node);
        out.push_str("\"/>\n");
    }
    out.push_str("    </nodes>\n    <edges>\n");
    for (idx, edge) in edges.iter().enumerate() {
        let _ = write!(out, "      <edge id=\"{idx}\" source=\"");
        write_xml_escaped(&mut out, &edge.source);
        out.push_str("\" target=\"");
        write_xml_escaped(&mut out, &edge.target);
        let _ = writeln!(out, "\" weight=\"{}\"/>", edge.weight);
    }
    out.push_str("    </edges>\n  </graph>\n</gexf>\n");
    out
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

    // citation metrics match hand calculated values
    #[test]
    fn citation_metrics_match_hand_calculated() {
        assert_eq!(h_index(&[]), 0);
        assert_eq!(g_index(&[]), 0);
        assert_eq!(i10_index(&[]), 0);
        assert_eq!(citations_per_paper(&[]), 0.0);
        assert_eq!(uncited_ratio(&[]), 0.0);

        // Sorted desc: [25, 10, 4, 2, 0]
        // h: 2 papers >= 2 (10), 3 papers >= 3 (4) -> h = 3
        // g: cum [25, 35, 39, 41, 41] vs rank^2 [1, 4, 9, 16, 25] -> g = 5
        // i10: 25, 10 -> 2
        // mean: 41 / 5 = 8.2
        // uncited: 1 / 5 = 0.2
        let cites = [4, 0, 25, 2, 10];
        let s = compute_citation_impact(&cites);
        assert_eq!(s.h_index, 3);
        assert_eq!(s.g_index, 5);
        assert_eq!(s.i10_index, 2);
        assert_eq!(s.total_citations, 41);
        assert!((s.citations_per_paper - 8.2).abs() < 1e-9);
        assert!((s.uncited_ratio - 0.2).abs() < 1e-9);
        assert_eq!(s.to_json()["h_index"], 3);
    }

    #[test]
    fn bradford_lotka_and_zipf_distributions() {
        let zones = bradford_zones(&["A", "A", "A", "B", "B", "C", "D", "E", "F"]);
        assert_eq!(zones.total_articles, 9);
        assert_eq!(zones.total_journals, 6);
        assert_eq!(zones.zone1, vec![("A".to_string(), 3)]);
        assert_eq!(zones.zone2.len(), 2); // B(2), C(1)
        assert_eq!(zones.zone3.len(), 3); // D(1), E(1), F(1)

        // Authors: A=3, B=1, C=1, D=2 -> [(1, 2), (2, 1), (3, 1)]
        let lotka = lotka_distribution(&["A", "B", "A", "C", "D", "A", "D"]);
        assert_eq!(lotka, vec![(1, 2), (2, 1), (3, 1)]);

        let top = zipf_terms(&["Rust, rust! Data", "Data science & RUST"], 2);
        assert_eq!(top, vec![("rust".to_string(), 3), ("data".to_string(), 2)]);
        assert!(zipf_terms(&["hello"], 0).is_empty());
    }

    // coauthorship edges dedups dois and enforces caps
    #[test]
    fn coauthorship_edges_dedups_dois_enforces() {
        let g = make_grid(
            &["authors", "doi"],
            vec![
                vec![
                    CellValue::string("Alice; Bob; Alice"),
                    CellValue::string("https://doi.org/10.1000/XYZ"),
                ],
                // Duplicate normalized DOI skipped
                vec![
                    CellValue::string("Alice; Bob"),
                    CellValue::string("doi:10.1000/xyz"),
                ],
                vec![
                    CellValue::string("Bob; Carol; Alice"),
                    CellValue::string("10.1000/second"),
                ],
                // Over per-row author cap (2) -> skipped
                vec![
                    CellValue::string("X; Y; Z"),
                    CellValue::Null,
                ],
            ],
        );
        let graph = build_coauthorship_edges(&g, 0, Some(1), ";", 2, 100).unwrap();
        // First row had 2 unique authors (Alice, Bob) -> 1 edge.
        // Second row skipped (duplicate DOI).
        // Third row had 3 unique authors -> skipped (cap 2).
        // Fourth row had 3 unique authors -> skipped (cap 2).
        assert_eq!(graph.unique_dois, 2);
        assert_eq!(graph.skipped_rows, 2);
        assert_eq!(graph.edges.len(), 1);
        assert_eq!(
            graph.edges[0],
            NetworkEdge {
                source: "Alice".to_string(),
                target: "Bob".to_string(),
                weight: 1,
            }
        );

        let full = build_coauthorship_edges(&g, 0, Some(1), ";", 10, 2).unwrap();
        assert!(full.truncated);
        assert_eq!(full.edges.len(), 2);
    }

    // graphml and gexf escape xml deterministically
    #[test]
    fn graphml_gexf_esc_xml_deterministically() {
        let edges = vec![NetworkEdge {
            source: "A & B".to_string(),
            target: "<C \"D\">".to_string(),
            weight: 3,
        }];
        let gml = export_edges_graphml(&edges);
        assert!(gml.contains("A &amp; B"));
        assert!(gml.contains("&lt;C &quot;D&quot;&gt;"));
        assert!(gml.contains("<data key=\"w\">3</data>"));
        assert_eq!(gml, export_edges_graphml(&edges));

        let gexf = export_edges_gexf(&edges);
        assert!(gexf.contains("label=\"A &amp; B\""));
        assert!(gexf.contains("weight=\"3\""));
        assert_eq!(gexf, export_edges_gexf(&edges));
    }
}
