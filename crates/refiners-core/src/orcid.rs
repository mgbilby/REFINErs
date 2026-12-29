//! ORCID v3.0 record import and iD validation powered by [`yorc`](https://crates.io/crates/yorc).
//!
//! REFINErs is an independent project and is not affiliated with, endorsed by, or
//! sponsored by ORCID, Inc. This module uses only pure-Rust, offline, wasm32-clean
//! `yorc` features (`id`, `model`, `xml`, `json`, `rows`); the optional network
//! `blocking` feature is intentionally not enabled.

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

pub use yorc::rows::Section as OrcidSection;
pub use yorc::{Document, OrcidId};

/// Validates and normalizes an ORCID iD to canonical `XXXX-XXXX-XXXX-XXXX`.
///
/// Accepts bare iDs, hyphenless iDs, lowercase `x`, and `orcid.org` HTTP(S) URLs;
/// rejects malformed inputs and invalid ISO 7064 MOD 11-2 check digits.
pub fn normalize_orcid(input: &str) -> Option<String> {
    yorc::id::normalize(input)
}

/// Returns `true` if `input` is a valid ORCID iD.
pub fn is_valid_orcid(input: &str) -> bool {
    yorc::id::normalize(input).is_some()
}

/// Parses an ORCID v3.0 XML document and converts the chosen [`OrcidSection`]
/// into a [`Grid`], enforcing REFINErs' byte, row, and cell import budgets.
pub fn import_orcid_xml(bytes: &[u8], section: OrcidSection) -> Result<Grid, RefineError> {
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(RefineError::CsvParse(format!(
            "ORCID XML input exceeds the {MAX_IMPORT_BYTES}-byte limit"
        )));
    }
    let doc = yorc::xml::from_slice(bytes)
        .map_err(|e| RefineError::CsvParse(format!("ORCID XML parse error: {e}")))?;
    orcid_document_to_grid(&doc, section, None)
}

/// Parses an ORCID v3.0 JSON document (with the given root `kind`, e.g.
/// `"record"`, `"person"`, `"works"`, `"search"`, `"expanded-search"`) and
/// converts the chosen [`OrcidSection`] into a [`Grid`], enforcing REFINErs'
/// byte, row, and cell import budgets.
pub fn import_orcid_json(
    kind: &str,
    bytes: &[u8],
    section: OrcidSection,
) -> Result<Grid, RefineError> {
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(RefineError::CsvParse(format!(
            "ORCID JSON input exceeds the {MAX_IMPORT_BYTES}-byte limit"
        )));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|e| RefineError::CsvParse(format!("ORCID JSON is not UTF-8: {e}")))?;
    let doc = yorc::json::from_str(kind, text)
        .map_err(|e| RefineError::CsvParse(format!("ORCID JSON parse error: {e}")))?;
    orcid_document_to_grid(&doc, section, None)
}

/// Flattens a parsed [`yorc::Document`] section into a [`Grid`], enforcing
/// REFINErs' row and cell budgets before calling `yorc::rows::section_rows`.
pub fn orcid_document_to_grid(
    doc: &Document,
    section: OrcidSection,
    source_hash: Option<&str>,
) -> Result<Grid, RefineError> {
    orcid_document_to_grid_with_limits(doc, section, source_hash, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS)
}

fn orcid_document_to_grid_with_limits(
    doc: &Document,
    section: OrcidSection,
    source_hash: Option<&str>,
    max_rows: usize,
    max_cells: u64,
) -> Result<Grid, RefineError> {
    let columns: Vec<String> = section
        .columns()
        .iter()
        .map(|col| col.name.to_string())
        .collect();
    let col_count = columns.len();

    // `yorc::rows::section_rows` builds all 14 section tables via
    // `Tables::from_document` before taking the requested section, so check
    // both the target section and the full materialized table budget up front.
    let estimated = SectionCounts::from_document(doc);
    let target_rows = estimated.get(section);
    check_row_cell_budget(section.name(), target_rows, col_count, max_rows, max_cells)?;
    let total_rows = estimated.total_rows();
    if total_rows > max_rows {
        return Err(RefineError::CsvParse(format!(
            "ORCID document would materialize {total_rows} rows across sections, exceeding the {max_rows}-row limit"
        )));
    }
    let total_materialized_cells = estimated.total_cells().ok_or_else(|| {
        RefineError::CsvParse(format!(
            "ORCID document exceeds the {max_cells}-cell limit across materialized sections"
        ))
    })?;
    if total_materialized_cells > max_cells {
        return Err(RefineError::CsvParse(format!(
            "ORCID document would materialize {total_materialized_cells} cells across sections, exceeding the {max_cells}-cell limit"
        )));
    }

    let raw_rows = yorc::rows::section_rows(doc, section, source_hash);

    // Defense-in-depth check in case a newer yorc version emits extra rows.
    check_row_cell_budget(
        section.name(),
        raw_rows.len(),
        col_count,
        max_rows,
        max_cells,
    )?;

    let model = ColumnModel::new(columns)?;
    let rows = raw_rows
        .into_iter()
        .map(|cells| Row::from_values(cells.into_iter().map(convert_cell).collect()))
        .collect();
    Grid::with_rows(model, rows)
}

fn check_row_cell_budget(
    section_name: &str,
    row_count: usize,
    col_count: usize,
    max_rows: usize,
    max_cells: u64,
) -> Result<(), RefineError> {
    if row_count > max_rows {
        return Err(RefineError::CsvParse(format!(
            "ORCID section '{section_name}' has {row_count} rows, exceeding the {max_rows}-row limit"
        )));
    }
    let total_cells = (row_count as u64)
        .checked_mul(col_count as u64)
        .ok_or_else(|| {
            RefineError::CsvParse(format!(
                "ORCID section '{section_name}' exceeds the {max_cells}-cell limit"
            ))
        })?;
    if total_cells > max_cells {
        return Err(RefineError::CsvParse(format!(
            "ORCID section '{section_name}' has {total_cells} cells, exceeding the {max_cells}-cell limit"
        )));
    }
    Ok(())
}

/// Pre-materialization row counts mirroring `yorc::rows::Tables::from_document`.
#[derive(Default)]
struct SectionCounts {
    works: usize,
    fundings: usize,
    affiliations: usize,
    peer_reviews: usize,
    research_resources: usize,
    research_resource_items: usize,
    contributors: usize,
    external_ids: usize,
    person: usize,
    person_items: usize,
    history: usize,
    search_results: usize,
    errors: usize,
    research_resource_hosts: usize,
}

impl SectionCounts {
    fn from_document(doc: &Document) -> Self {
        let mut c = Self::default();
        c.count_root(&doc.root);
        c
    }

    fn get(&self, section: OrcidSection) -> usize {
        match section {
            OrcidSection::Works => self.works,
            OrcidSection::Fundings => self.fundings,
            OrcidSection::Affiliations => self.affiliations,
            OrcidSection::PeerReviews => self.peer_reviews,
            OrcidSection::ResearchResources => self.research_resources,
            OrcidSection::ResearchResourceItems => self.research_resource_items,
            OrcidSection::Contributors => self.contributors,
            OrcidSection::ExternalIds => self.external_ids,
            OrcidSection::Person => self.person,
            OrcidSection::PersonItems => self.person_items,
            OrcidSection::History => self.history,
            OrcidSection::SearchResults => self.search_results,
            OrcidSection::Errors => self.errors,
            OrcidSection::ResearchResourceHosts => self.research_resource_hosts,
            _ => 0,
        }
    }

    fn total_rows(&self) -> usize {
        OrcidSection::ALL
            .iter()
            .fold(0usize, |acc, &s| acc.saturating_add(self.get(s)))
    }

    fn total_cells(&self) -> Option<u64> {
        let mut total = 0u64;
        for &section in OrcidSection::ALL {
            let cells = (self.get(section) as u64).checked_mul(section.columns().len() as u64)?;
            total = total.checked_add(cells)?;
        }
        Some(total)
    }

    fn count_root(&mut self, root: &yorc::Root) {
        use yorc::Root;
        match root {
            Root::Record(r) => {
                if r.history.is_some() {
                    self.history = self.history.saturating_add(1);
                }
                if let Some(p) = &r.person {
                    self.count_person(p);
                }
                if let Some(a) = &r.activities_summary {
                    self.count_activities(a);
                }
            }
            Root::ActivitiesSummary(a) => self.count_activities(a),
            Root::Works(w) => self.count_works(w),
            Root::Work(w) => self.count_work(w),
            Root::WorkSummary(w) => {
                self.works = self.works.saturating_add(1);
                self.external_ids = self.external_ids.saturating_add(w.external_ids.len());
            }
            Root::Fundings(f) => self.count_fundings(f),
            Root::Funding(f) => {
                self.fundings = self.fundings.saturating_add(1);
                self.external_ids = self.external_ids.saturating_add(f.external_ids.len());
                self.contributors = self.contributors.saturating_add(f.contributors.len());
            }
            Root::FundingSummary(f) => {
                self.fundings = self.fundings.saturating_add(1);
                self.external_ids = self.external_ids.saturating_add(f.external_ids.len());
            }
            Root::Affiliations(a) => self.count_affiliations(a),
            Root::Affiliation(a) | Root::AffiliationSummary(a) => {
                self.affiliations = self.affiliations.saturating_add(1);
                self.external_ids = self.external_ids.saturating_add(a.external_ids.len());
            }
            Root::PeerReviews(p) => self.count_peer_reviews(p),
            Root::PeerReview(p) => {
                self.peer_reviews = self.peer_reviews.saturating_add(1);
                self.external_ids = self.external_ids.saturating_add(p.review_identifiers.len());
                if p.subject_external_identifier.is_some() {
                    self.external_ids = self.external_ids.saturating_add(1);
                }
            }
            Root::PeerReviewSummary(p) => {
                self.peer_reviews = self.peer_reviews.saturating_add(1);
                self.external_ids = self.external_ids.saturating_add(p.external_ids.len());
            }
            Root::ResearchResources(r) => self.count_research_resources(r),
            Root::ResearchResource(r) => {
                self.research_resources = self.research_resources.saturating_add(1);
                if let Some(p) = &r.proposal {
                    self.external_ids = self.external_ids.saturating_add(p.external_ids.len());
                    self.research_resource_hosts =
                        self.research_resource_hosts.saturating_add(p.hosts.len());
                }
                for ri in &r.resource_items {
                    self.research_resource_items = self.research_resource_items.saturating_add(1);
                    self.external_ids = self.external_ids.saturating_add(ri.external_ids.len());
                    self.research_resource_hosts =
                        self.research_resource_hosts.saturating_add(ri.hosts.len());
                }
            }
            Root::ResearchResourceSummary(r) => {
                self.research_resources = self.research_resources.saturating_add(1);
                if let Some(p) = &r.proposal {
                    self.external_ids = self.external_ids.saturating_add(p.external_ids.len());
                    self.research_resource_hosts =
                        self.research_resource_hosts.saturating_add(p.hosts.len());
                }
            }
            Root::Person(p) => self.count_person(p),
            Root::PersonalDetails(p) => {
                self.person = self.person.saturating_add(1);
                if let Some(l) = &p.other_names {
                    self.person_items = self.person_items.saturating_add(l.items.len());
                }
            }
            Root::OtherNames(l) => {
                self.person_items = self.person_items.saturating_add(l.items.len());
            }
            Root::ResearcherUrls(l) => {
                self.person_items = self.person_items.saturating_add(l.items.len());
            }
            Root::Emails(l) => {
                self.person_items = self.person_items.saturating_add(l.items.len());
            }
            Root::Addresses(l) => {
                self.person_items = self.person_items.saturating_add(l.items.len());
            }
            Root::Keywords(l) => {
                self.person_items = self.person_items.saturating_add(l.items.len());
            }
            Root::ExternalIdentifiers(l) => {
                self.person_items = self.person_items.saturating_add(l.items.len());
            }
            Root::OtherName(_)
            | Root::ResearcherUrl(_)
            | Root::Email(_)
            | Root::Address(_)
            | Root::Keyword(_)
            | Root::ExternalIdentifier(_) => {
                self.person_items = self.person_items.saturating_add(1);
            }
            Root::History(_) => {
                self.history = self.history.saturating_add(1);
            }
            Root::Bulk(b) => {
                for item in &b.items {
                    match item {
                        yorc::model::BulkItem::Work(w) => self.count_work(w),
                        yorc::model::BulkItem::Error(_) => {
                            self.errors = self.errors.saturating_add(1);
                        }
                        _ => {}
                    }
                }
            }
            Root::Error(_) => {
                self.errors = self.errors.saturating_add(1);
            }
            Root::Search(s) => {
                self.search_results = self.search_results.saturating_add(s.results.len());
            }
            Root::ExpandedSearch(s) => {
                self.search_results = self.search_results.saturating_add(s.results.len());
            }
            _ => {}
        }
    }

    fn count_person(&mut self, p: &yorc::model::Person) {
        self.person = self.person.saturating_add(1);
        for n in [
            p.other_names.as_ref().map(|l| l.items.len()),
            p.researcher_urls.as_ref().map(|l| l.items.len()),
            p.emails.as_ref().map(|l| l.items.len()),
            p.addresses.as_ref().map(|l| l.items.len()),
            p.keywords.as_ref().map(|l| l.items.len()),
            p.external_identifiers.as_ref().map(|l| l.items.len()),
        ]
        .into_iter()
        .flatten()
        {
            self.person_items = self.person_items.saturating_add(n);
        }
    }

    fn count_activities(&mut self, a: &yorc::model::ActivitiesSummary) {
        for aff in [
            a.distinctions.as_ref(),
            a.educations.as_ref(),
            a.employments.as_ref(),
            a.invited_positions.as_ref(),
            a.memberships.as_ref(),
            a.qualifications.as_ref(),
            a.services.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            self.count_affiliations(aff);
        }
        if let Some(f) = &a.fundings {
            self.count_fundings(f);
        }
        if let Some(p) = &a.peer_reviews {
            self.count_peer_reviews(p);
        }
        if let Some(r) = &a.research_resources {
            self.count_research_resources(r);
        }
        if let Some(w) = &a.works {
            self.count_works(w);
        }
    }

    fn count_works(&mut self, w: &yorc::model::Works) {
        for g in &w.groups {
            self.external_ids = self.external_ids.saturating_add(g.external_ids.len());
            for s in &g.work_summaries {
                self.works = self.works.saturating_add(1);
                self.external_ids = self.external_ids.saturating_add(s.external_ids.len());
            }
        }
    }

    fn count_work(&mut self, w: &yorc::model::Work) {
        self.works = self.works.saturating_add(1);
        self.external_ids = self.external_ids.saturating_add(w.external_ids.len());
        self.contributors = self.contributors.saturating_add(w.contributors.len());
    }

    fn count_fundings(&mut self, f: &yorc::model::Fundings) {
        for g in &f.groups {
            self.external_ids = self.external_ids.saturating_add(g.external_ids.len());
            for s in &g.funding_summaries {
                self.fundings = self.fundings.saturating_add(1);
                self.external_ids = self.external_ids.saturating_add(s.external_ids.len());
            }
        }
    }

    fn count_affiliations(&mut self, a: &yorc::model::Affiliations) {
        for g in &a.groups {
            self.external_ids = self.external_ids.saturating_add(g.external_ids.len());
            for s in &g.summaries {
                self.affiliations = self.affiliations.saturating_add(1);
                self.external_ids = self.external_ids.saturating_add(s.external_ids.len());
            }
        }
    }

    fn count_peer_reviews(&mut self, p: &yorc::model::PeerReviews) {
        for g in &p.groups {
            self.external_ids = self.external_ids.saturating_add(g.external_ids.len());
            for d in &g.duplicates {
                self.external_ids = self.external_ids.saturating_add(d.external_ids.len());
                for s in &d.summaries {
                    self.peer_reviews = self.peer_reviews.saturating_add(1);
                    self.external_ids = self.external_ids.saturating_add(s.external_ids.len());
                }
            }
        }
    }

    fn count_research_resources(&mut self, r: &yorc::model::ResearchResources) {
        for g in &r.groups {
            self.external_ids = self.external_ids.saturating_add(g.external_ids.len());
            for s in &g.summaries {
                self.research_resources = self.research_resources.saturating_add(1);
                if let Some(p) = &s.proposal {
                    self.external_ids = self.external_ids.saturating_add(p.external_ids.len());
                    self.research_resource_hosts =
                        self.research_resource_hosts.saturating_add(p.hosts.len());
                }
            }
        }
    }
}

fn convert_cell(cell: yorc::rows::Cell) -> CellValue {
    match cell {
        yorc::rows::Cell::Null => CellValue::Null,
        yorc::rows::Cell::Varchar(s) => CellValue::String(s),
        yorc::rows::Cell::Integer(n) => CellValue::Number(n as f64),
        yorc::rows::Cell::Boolean(b) => CellValue::Boolean(b),
        _ => CellValue::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_RECORD_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<record:record path="/0000-0002-1825-0097"
    xmlns:record="http://www.orcid.org/ns/record"
    xmlns:common="http://www.orcid.org/ns/common"
    xmlns:person="http://www.orcid.org/ns/person"
    xmlns:personal-details="http://www.orcid.org/ns/personal-details"
    xmlns:activities="http://www.orcid.org/ns/activities"
    xmlns:work="http://www.orcid.org/ns/work">
    <common:orcid-identifier>
        <common:uri>https://orcid.org/0000-0002-1825-0097</common:uri>
        <common:path>0000-0002-1825-0097</common:path>
        <common:host>orcid.org</common:host>
    </common:orcid-identifier>
    <person:person path="/0000-0002-1825-0097/person">
        <person:name>
            <personal-details:given-names>Josiah</personal-details:given-names>
            <personal-details:family-name>Carberry</personal-details:family-name>
        </person:name>
    </person:person>
    <activities:activities-summary path="/0000-0002-1825-0097/activities">
        <activities:works path="/0000-0002-1825-0097/works">
            <activities:group>
                <work:work-summary put-code="12345" path="/0000-0002-1825-0097/work/12345">
                    <work:title>
                        <common:title>Psychoceramics</common:title>
                    </work:title>
                    <work:type>journal-article</work:type>
                </work:work-summary>
            </activities:group>
        </activities:works>
    </activities:activities-summary>
</record:record>"#;

    #[test]
    fn normalizes_and_validates_orcid_ids() {
        assert_eq!(
            normalize_orcid("https://orcid.org/000000021694233x").as_deref(),
            Some("0000-0002-1694-233X")
        );
        assert_eq!(
            normalize_orcid(" 0000 0002 1825 0097 ").as_deref(),
            Some("0000-0002-1825-0097")
        );
        assert!(is_valid_orcid("0000-0002-1825-0097"));
        assert!(!is_valid_orcid("0000-0002-1825-0098"));
        assert!(!is_valid_orcid("not-an-orcid"));
    }

    // imports orcid xml person and works sections
    #[test]
    fn imps_orcid_xml_person_and_works_sections() {
        let person = import_orcid_xml(SAMPLE_RECORD_XML.as_bytes(), OrcidSection::Person).unwrap();
        assert_eq!(person.len(), 1);
        let orcid_col = person.column_model().index_of("orcid").unwrap();
        assert_eq!(
            person.row(0).unwrap().get(orcid_col).unwrap().value(),
            &CellValue::string("0000-0002-1825-0097")
        );

        let works = import_orcid_xml(SAMPLE_RECORD_XML.as_bytes(), OrcidSection::Works).unwrap();
        assert_eq!(works.len(), 1);
        let title_col = works.column_model().index_of("title").unwrap();
        assert_eq!(
            works.row(0).unwrap().get(title_col).unwrap().value(),
            &CellValue::string("Psychoceramics")
        );
    }

    #[test]
    fn imports_orcid_json_round_trip() {
        let doc = yorc::xml::from_str(SAMPLE_RECORD_XML).unwrap();
        let json = yorc::json::to_string(&doc.root).unwrap();
        let works = import_orcid_json("record", json.as_bytes(), OrcidSection::Works).unwrap();
        assert_eq!(works.len(), 1);
        let title_col = works.column_model().index_of("title").unwrap();
        assert_eq!(
            works.row(0).unwrap().get(title_col).unwrap().value(),
            &CellValue::string("Psychoceramics")
        );
    }

    #[test]
    fn rejects_oversized_orcid_payloads() {
        let big = vec![b' '; MAX_IMPORT_BYTES + 1];
        assert!(import_orcid_xml(&big, OrcidSection::Works).is_err());
        assert!(import_orcid_json("record", &big, OrcidSection::Works).is_err());
    }

    // pre materialization counts match yorc tables
    #[test]
    fn pre_materialization_cnts_match_yorc() {
        let doc = yorc::xml::from_str(SAMPLE_RECORD_XML).unwrap();
        let counts = SectionCounts::from_document(&doc);
        let tables = yorc::rows::Tables::from_document(&doc, None);
        for &section in OrcidSection::ALL {
            assert_eq!(
                counts.get(section),
                tables.get(section).len(),
                "mismatch for section {}",
                section.name()
            );
        }
    }

    // rejects oversized orcid document before materialization
    #[test]
    fn rej_oversized_orcid_doc_pre() {
        use yorc::model::{ActivitiesSummary, Person, Record, WorkGroup, WorkSummary, Works};

        let doc = Document {
            root_name: "record".to_string(),
            root_path: Some("/0000-0002-1825-0097".to_string()),
            root: yorc::Root::Record(Record {
                person: Some(Person::default()),
                activities_summary: Some(ActivitiesSummary {
                    works: Some(Works {
                        groups: vec![WorkGroup {
                            work_summaries: vec![WorkSummary::default(); 5],
                            ..WorkGroup::default()
                        }],
                        ..Works::default()
                    }),
                    ..ActivitiesSummary::default()
                }),
                ..Record::default()
            }),
        };

        // Target section exceeds row budget.
        let err = orcid_document_to_grid_with_limits(
            &doc,
            OrcidSection::Works,
            None,
            4,
            MAX_TOTAL_CELLS,
        )
        .unwrap_err();
        assert!(err.to_string().contains("row limit"), "got: {err}");

        // Target section (Person = 1 row) fits, but total materialized rows (6) exceed budget.
        let err = orcid_document_to_grid_with_limits(
            &doc,
            OrcidSection::Person,
            None,
            4,
            MAX_TOTAL_CELLS,
        )
        .unwrap_err();
        assert!(err.to_string().contains("across sections"), "got: {err}");

        // Row count fits, but cell budget rejects before calling section_rows.
        let err = orcid_document_to_grid_with_limits(&doc, OrcidSection::Works, None, 10, 10)
            .unwrap_err();
        assert!(err.to_string().contains("cell limit"), "got: {err}");
    }
}
