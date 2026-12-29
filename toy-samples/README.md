# REFINErs Toy Samples & Persona UX Evaluation

Eighty synthetic, intentionally messy toy datasets (**5 per persona**, 10–16 records per flat CSV)
covering **all 16 named personas** in REFINErs `v0.2.0` plus the full set of text, archive,
spreadsheet, bibliographic, archival, scientific, and Unicode/CharPolicy formats supported by
`refiners-core`.

All data is **100% synthetic** (RFC 2606 `example.org` addresses, RFC 5737 `192.0.2.x` /
`198.51.100.x` / `203.0.113.x` IPs, fictional `555-01xx` phone numbers, synthetic MRNs/IDs, and
public-domain titles). No real PII or private host data appears anywhere in this directory.

## Complete Dataset Index (80 files — 16 personas × 5)

| Persona | #1 CSV (flat) | #2 | #3 | #4 | #5 |
|---|---|---|---|---|---|
| **Librarian** | `librarian.csv` | `librarian/marc_records.xml` (MARCXML) | `librarian/periodicals_holdings.tsv` (TSV) | `librarian/authority_links.ttl` (RDF Turtle) | `librarian/shelf_audit_fixed.txt` (Fixed-width `.txt`) |
| **Government** | `government.csv` | `government/foia_requests.json` (JSON) | `government/public_meetings.xml` (XML) | `government/permits_export.sql` (SQL dump) | `government/budget_lines.tsv` (TSV) |
| **Finance** | `finance.csv` | `finance/invoices.json` (JSON) | `finance/payroll_summary.tsv` (TSV) | `finance/chart_of_accounts.sql` (SQL dump) | `finance/expense_claims.xml` (XML) |
| **Researcher** | `researcher.csv` | `researcher/orcid_profiles.json` (ORCID JSON) | `researcher/lab_measurements.tsv` (TSV) | `researcher/citations_graph.ttl` (RDF Turtle) | `researcher/survey_responses.json` (JSON) |
| **General** | `general.csv` | `general/book_club_votes.json` (JSON) | `general/recipe_index.xml` (XML) | `general/community_inventory.tsv` (TSV) | `general/club_roster_fixed.txt` (Fixed-width `.txt`) |
| **Data Engineer** | `data-engineer.csv` | `data-engineer/api_logs.ndjson` (NDJSON) | `data-engineer/schema_registry.sql` (SQL dump) | `data-engineer/feature_flags.json` (JSON) | `data-engineer/etl_runs.tsv` (TSV) |
| **Geospatial** | `geospatial.csv` | `geospatial/field_stations.geojson` (GeoJSON) | `geospatial/gazetteer.nt` (RDF N-Triples) | `geospatial/boundaries.jsonld` (RDF JSON-LD) | `geospatial/survey_tiles.tar.gz` (Archive `.tar.gz`) |
| **Astronomer** | `astronomer.csv` | `astronomer/star_catalog.fwf` (Fixed-width `.fwf`) | `astronomer/spectra_headers.jdx` (JCAMP-DX) | `astronomer/observatory_objects.rdf` (RDF/XML) | `astronomer/sky_observations.tsv` (TSV) |
| **Bioinformatics** | `bioinformatics.csv` | `bioinformatics/sequences.fasta` (FASTA) | `bioinformatics/variants.vcf` (Genomic VCF 4.2) | `bioinformatics/annotations.gff3` (GFF3) | `bioinformatics/pubmed_refs.nbib` (PubMed NBIB) |
| **Ecologist** | `ecologist.csv` | `ecologist/plot_summary.ods` (ODS spreadsheet) | `ecologist/habitat_features.arff` (Weka ARFF) | `ecologist/species_refs.ris` (RIS citations) | `ecologist/transect_weather.json` (JSON) |
| **Social Scientist** | `social-scientist.csv` | `social-scientist/regional_survey.px` (PC-Axis) | `social-scientist/codebook.xlsx` (XLSX spreadsheet) | `social-scientist/literature_csl.csl.json` (CSL-JSON) | `social-scientist/study_bibliography.bib` (BibTeX) |
| **Archivist** | `archivist.csv` | `archivist/authority_eac.xml` (EAC-CPF XML) | `archivist/web_captures.cdx` (CDX/CDXJ) | `archivist/collection_records.mrc` (MARC21 ISO 2709) | `archivist/authorities.marcjson` (MARC-in-JSON) |
| **Historian** | `historian.csv` | `historian/treaty_chronology.wiki` (Wikitext table) | `historian/letters.tei.xml` (TEI-XML) | `historian/family_tree.ged` (GEDCOM 5.5.1) | `historian/archive_mods.xml` (MODS XML) |
| **Linguist** | `linguist.csv` | `linguist/multilingual_ud.conllu` (CoNLL-U) | `linguist/google_ngrams.tsv` (Google Ngrams v3) | `linguist/unicode_policy_samples.tsv` (Unicode/CharPolicy) | `linguist/endnote_corpus.xml` (EndNote XML) |
| **Healthcare** | `healthcare.csv` | `healthcare/lab_messages.hl7` (HL7 v2.5) | `healthcare/directory.ldif` (LDAP LDIF) | `healthcare/staff_contacts.vcard.vcf` (vCard 3.0/4.0) | `healthcare/clinic_ledger.qif` (QIF) |
| **Logs & Telemetry** | `logs-telemetry.csv` | `logs-telemetry/http_access.log` (HTTP Access Log) | `logs-telemetry/telemetry_stream.jsonl` (JSONL/NDJSON) | `logs-telemetry/incident_bundle.zip` (Archive `.zip`) | `logs-telemetry/alerts_schema.sql` (SQL dump) |

## Format Coverage Checklist

### Core `ImportFormatKind` Formats
- [x] **CSV** (`.csv`) — all 16 `<persona>.csv` files
- [x] **TSV** (`.tsv`) — `librarian/periodicals_holdings.tsv`, `government/budget_lines.tsv`, `finance/payroll_summary.tsv`, `researcher/lab_measurements.tsv`, `general/community_inventory.tsv`, `data-engineer/etl_runs.tsv`, `astronomer/sky_observations.tsv`, `linguist/unicode_policy_samples.tsv`
- [x] **JSON** (`.json`) — `government/foia_requests.json`, `finance/invoices.json`, `researcher/survey_responses.json`, `general/book_club_votes.json`, `data-engineer/feature_flags.json`, `ecologist/transect_weather.json`
- [x] **NDJSON / JSON Lines** (`.ndjson`, `.jsonl`) — `data-engineer/api_logs.ndjson`, `logs-telemetry/telemetry_stream.jsonl`
- [x] **XML** (`.xml`) — `government/public_meetings.xml`, `finance/expense_claims.xml`, `general/recipe_index.xml`
- [x] **RDF Turtle** (`.ttl`) — `librarian/authority_links.ttl`, `researcher/citations_graph.ttl`
- [x] **RDF N-Triples** (`.nt`) — `geospatial/gazetteer.nt`
- [x] **RDF/XML** (`.rdf`) — `astronomer/observatory_objects.rdf`
- [x] **RDF JSON-LD** (`.jsonld`) — `geospatial/boundaries.jsonld`
- [x] **Fixed-width text** (`.txt`, `.fwf`) — `librarian/shelf_audit_fixed.txt`, `general/club_roster_fixed.txt`, `astronomer/star_catalog.fwf`
- [x] **SQL dump** (`.sql`) — `government/permits_export.sql`, `finance/chart_of_accounts.sql`, `data-engineer/schema_registry.sql`, `logs-telemetry/alerts_schema.sql`
- [x] **PC-Axis** (`.px`) — `social-scientist/regional_survey.px`
- [x] **Wikitext table** (`.wiki`) — `historian/treaty_chronology.wiki`
- [x] **MARC** (`.mrc`, `.xml` MARCXML, `.marcjson`) — `archivist/collection_records.mrc` (binary ISO 2709 UTF-8), `librarian/marc_records.xml`, `archivist/authorities.marcjson`
- [x] **ORCID v3.0** (`.json` offline record) — `researcher/orcid_profiles.json`
- [x] **Spreadsheet** (`.xlsx`, `.ods`) — `social-scientist/codebook.xlsx` (minimal OOXML), `ecologist/plot_summary.ods` (minimal OpenDocument)
- [x] **Archive** (`.zip`, `.tar.gz`) — `logs-telemetry/incident_bundle.zip`, `geospatial/survey_tiles.tar.gz`
- [ ] **Zstd** (`.zst`, `.tar.zst`) — *skipped* (`zstd` CLI and Python `zstandard` package not available in generation environment)
- [ ] **Parquet** (`.parquet`) — *skipped* (`pyarrow` / `duckdb` Python packages not available in generation environment)
- [ ] **Legacy binary spreadsheets / Arrow IPC** (`.xls`, `.xlsm`, `.xlsb`, `.arrow`) — *skipped* (no Python stdlib writer)

### Specialized `refiners-core` Domain Importers
- [x] **GeoJSON** (`import_geojson`) — `geospatial/field_stations.geojson`
- [x] **JCAMP-DX** (`import_jcamp_dx`) — `astronomer/spectra_headers.jdx`
- [x] **FASTA** (`import_fasta`) — `bioinformatics/sequences.fasta`
- [x] **VCF 4.2 genomic** (`import_vcf`) — `bioinformatics/variants.vcf`
- [x] **GFF3** (`import_gff3`) — `bioinformatics/annotations.gff3`
- [x] **PubMed NBIB** (`import_nbib`) — `bioinformatics/pubmed_refs.nbib`
- [x] **Weka ARFF** (`import_arff`) — `ecologist/habitat_features.arff`
- [x] **RIS** (`import_ris`) — `ecologist/species_refs.ris`
- [x] **CSL-JSON** (`import_csl_json`) — `social-scientist/literature_csl.csl.json`
- [x] **BibTeX** (`import_bibtex`) — `social-scientist/study_bibliography.bib`
- [x] **EAC-CPF XML** (`import_eac_cpf_xml`) — `archivist/authority_eac.xml`
- [x] **CDX / CDXJ** (`import_cdx`) — `archivist/web_captures.cdx`
- [x] **TEI-XML** (`import_tei_headers`, `persons`, `correspondence`, `bibl`, `speeches`) — `historian/letters.tei.xml`
- [x] **GEDCOM 5.5.1** (`import_gedcom`) — `historian/family_tree.ged`
- [x] **MODS XML** (`import_mods_xml`) — `historian/archive_mods.xml`
- [x] **CoNLL-U** (`import_conllu`) — `linguist/multilingual_ud.conllu`
- [x] **Google Books Ngrams v3** (`import_google_ngrams`) — `linguist/google_ngrams.tsv`
- [x] **EndNote XML** (`import_endnote_xml`) — `linguist/endnote_corpus.xml`
- [x] **HL7 v2.5** (`import_hl7_v2`) — `healthcare/lab_messages.hl7`
- [x] **LDAP LDIF** (`import_ldif`) — `healthcare/directory.ldif`
- [x] **vCard 3.0 / 4.0** (`import_vcard`) — `healthcare/staff_contacts.vcard.vcf`
- [x] **QIF** (`import_qif`) — `healthcare/clinic_ledger.qif`
- [x] **HTTP Access Log** (`import_access_log`) — `logs-telemetry/http_access.log`
- [x] **Unicode / Classical Greek / `CharPolicy`** (`unicode_norm`) — `linguist.csv`, `linguist/multilingual_ud.conllu`, `linguist/unicode_policy_samples.tsv` (NFC vs NFD, curly vs straight quotes, ZWSP/BOM/SHY, `;` `U+003B` vs `;` `U+037E`, `·` `U+00B7` vs `·` `U+0387`)

## Evaluation & Measurement Files

- `tasks-and-evaluation.md` — 10 most common tasks per persona (original 6 personas, 60 tasks total), live
  headless-Chromium REFINErs & OpenRefine 3.10-SNAPSHOT clicks and pointer-travel distance
  (`1280×800`), local small-LLM walkthrough, and ergonomic findings
- `refiners-all30-results.json` — 30-file browser import pass against `crates/refiners-app/dist/`
- `refiners-measurements.json` — 12 representative in-grid browser tasks
- `openrefine-all30-results.json` — 30-file OpenRefine 3.10-SNAPSHOT import pass + in-grid tasks
- `llm-bench-results.json` — 24 local `llama.cpp` completions across two ~1 GB quantized models

## Re-running locally

1. **REFINErs:** serve `crates/refiners-app/dist/` via `cargo run -p devserver -- --dir crates/refiners-app/dist`, open `http://127.0.0.1:8080/`, go to **Import**, and pick or paste any file from this directory.
2. **OpenRefine 3.10.x:** launch OpenRefine locally, choose **Create Project → This Computer**, upload the same file, and record live click counts and timings side by side.
   *(Where a specific row in `tasks-and-evaluation.md` is an estimate rather than live-measured, it is labeled as such.)*
