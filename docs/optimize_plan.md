# REFINErs Next-Steps Optimization & Parity Plan (`REFINErs.io` & `REFINErs.srv`)

**Current baseline:** `v0.2.0` (`OperationRecipe`, streaming `export_example_template`, `FastExpr`, `TransformPreviewBox`, **93 unique MCP tools**, fine-grained reactive revision signals, WCAG AA/a11y/mobile polish, and `vm1`/`vm2` `--exhaustive` baselines; see [`docs/parity.md`](parity.md)).  
**Excluded:** `§1.12 Extensions` and all 10 items in [`docs/rejected_features.md`](rejected_features.md).  
**Verification:** Rust builds, `cargo test`, `clippy`, WASM `build.sh`, and exhaustive benchmarks are recorded on Linux x86_64 hosts (`vm1`, `vm2`).

---

## 1. Historical `vm2` Snapshot (`4ca8c9b`, 100K, ms)

After landing **`OperationRecipe` `history_extract`**, **streaming `export_example_template`**, **`FastExpr::IsBlank`**, **single-pass Cologne + flat `cluster_column_by`**, and **zero-`row_buf` CSV**, `vm2` (`60c25433`) broke every prior timeout:

| Metric (100K) | Prior `vm1`/`vm2` | **New `vm2` (`4ca8c9b`)** | `vm2` OpenRefine | Result |
|---|---:|---:|---:|---|
| **`App Start`** (`--dev`) | `314.5 ms` | **`204.9 ms`** | `2,034.3 ms` | **9.9× faster** |
| **`history_extract`** (`10K` / `100K`) | `1,117.6 ms` / TIMEOUT | **`60.6 ms` / `59.6–61.6 ms`** | `12.0 ms` / `11.0 ms` | **18.4×** faster at 10K; **unblocked** at 100K |
| **`history_apply`** | `1,015.0 ms` (`vm1`) | **`134.0–139.3 ms`** | `159.0–178.0 ms` | **1.19×–1.28× faster than OR** |
| **`export_rows_template`** | TIMEOUT (120s) | **`282.8 ms`** | `123.0 ms` | **>424× faster; unblocked** |
| **`sort_asc`** | TIMEOUT | **`258.1 ms`** | `343.0 ms` | **1.33× faster than OR** |
| **`add_column`** | `400.6 ms` (`vm1`) | **`142.5 ms`** | `238.0 ms` | **1.67× faster than OR** |
| **`text_filter`** | `285.7 ms` | **`84.2–107.1 ms`** | `11.0 ms` | **2.7×–3.4× faster** *(zero-clone search planned)* |
| **`star_row` / `flag_row`** | `126.5 / 118.5 ms` | **`67.3 / 61.9 ms`** | `11.0 ms` | **1.9× faster** *(`grid_row_mark_rev` planned)* |
| **`rename_column` / `move_column`** | cascade | **`135.6–147.4 / 115.3–129.3 ms`** | `12.0 / 19.0 ms` | **Unblocked** *(schema-rev decoupling planned)* |

*(See [`bench/benchmarks_vm1_exhaustive.md`](../bench/benchmarks_vm1_exhaustive.md) and [`bench/benchmarks_vm2_exhaustive.md`](../bench/benchmarks_vm2_exhaustive.md) for current `v0.2.0` numbers including `REFINErs srv`.)*

### Historical `vm2` (`4ca8c9b`) Top Gaps
- `mode_toggle` (`174.7–221.9` vs `15.0 ms`), `rename_column` (`135.6–147.4` vs `12.0 ms`), `text_filter` (`84.2–107.1` vs `11.0 ms`), `move_column` (`115.3–129.3` vs `19.0 ms`), `flag_row` (`61.9–121.6` vs `11.0 ms`), `undo_transform` (`116.3–119.0` vs `20.0 ms`), `history_extract` (`59.6–61.6` vs `11.0 ms`), `cluster_cologne` (`430.3` vs `105.0 ms`), `export_rows_csv` (`249.2–252.1` vs `117.0–128.0 ms`), `transform_if_blank` (`121.1–130.3` vs `63.0–86.0 ms`).

---

## 2. Workstream Status (Prioritized P0 → P3)

| Priority | Workstream | Concrete Scope & Files | Status / Target Outcome |
|---|---|---|---|
| **P0** | **1. Lightweight `history_extract` + fast `history_apply`** | `history.rs`, `lib.rs`, `state.rs`, `app.rs` | ✅ **Verified on `vm2`** (`60.6 ms` / `134.0 ms` beating OR) |
| **P0** | **2. Fix `export_rows_template` 100K timeout** | `template_exporter.rs` | ✅ **Verified on `vm2`** (`282.8 ms`, was 120s timeout) |
| **P0** | **3. Column-menu clipping on short tables (`Query in SQL`)** | `crates/refiners-app/src/views.rs` / `state.rs` (render menu outside grid overflow clip) | ⏳ **Planned** |
| **P1** | **4. Decouple cheap mutations + core search/grid/import/archive fast paths** | `app.rs`, `state.rs`, `views.rs`, `search.rs`, `grid.rs`, `facet.rs`, `importer.rs`, `history.rs`, `archive_exporter.rs` | ✅ **Implemented** |
| **P1** | **5. OpenRefine-style Opening Home Screen + UI polish** | `crates/refiners-app/src/{app.rs,views.rs,state.rs}` — **no demo grid on launch**; **Create / Open / Import** + **Projects** + **Personas** (+ create custom); auto-switch to `Data`, lazy `text_facet_open`, WCAG AA contrast, `390px`/`640px` popover, header `aria-label`, `<h1>`/`<nav>`, `rows / records` active styling, and `200` page-size | ◐ **Implemented** |
| **P2** | **6. Fast paths for `cluster_cologne`, `transform_if_blank`, `export_rows_csv`** | `grel.rs`, `phonetic.rs`, `cluster.rs`, `csv_exporter.rs` | ✅ **Implemented** (`if_blank` `121–130 ms` on `vm2`) |
| **P2** | **7. Wire visualization & n-gram modules into HTTP/MCP & UI** | `routes.rs`, `routes/mcp.rs` (**✅ Done: `93` unique MCP tools**); `refiners-app` UI wiring for `svg_charts`, `url_hash`, and PC-Axis/Wikitext/`.zst` selectors | ◐ **HTTP/MCP Done; UI Partial** |
| **P3** | **8. Release & verification gates** | Redeploy `https://mgbilby.github.io/REFINErs/`; Firefox/Safari OPFS + DuckDB-WASM EH check; near-cap (~100 MB) export check; optional `rust_xlsxwriter` removal | ⏳ **Planned** |

---

## 3. Completed Capabilities & Remaining Architecture Roadmap

### 3.1 Domain Modules & Server Tooling (Shipped in `v0.2.0`)
- **Core (`lib.rs` re-exported):** `xml_tree`, `filename_refine`, `geo_astro`, `domain_text`, `bib_formats`, `citation_formats`, `bibliometrics`, `canonical_cites`, `gedcom`, `vcard_hr`, `identifiers`, `vocab_spell`, `geo_text_tools`, `unit_parse`, `pivot_diff`, `media_archive`, `tei_xml`, `tabular_formats`, `domain_logs`, `editions_ldif`, `edtf`, `google_ngrams`, `scholar_ids`, `ngram_formats`, `bibliometrics_io`, `svg_charts`, `url_hash`.
- **`REFINErs.srv` HTTP + `/mcp`:** **93 unique tools** exposed across all core modules.
- **UI & accessibility:** Launch home screen, contrast, mobile popover, and accessibility polish are shipped in `refiners-app`.

### 3.2 Performance Architecture Roadmap
1. **Full `ColumnStore` cutover** (per [`docs/rfc/columnar_store_rfc.md`](rfc/columnar_store_rfc.md)): replace `Vec<Row>` internals with CoW `Vec<Arc<ColumnData>>` + sparse metadata side tables (`183.7 MB → 12.5 MB` @100K; `1.84 GB → 126.2 MB` @1M; `0.0004 ms` snapshots) — natively crushes `move_column`, `rename_column`, `flag_row`, and `undo`, then raise `IMPORT_ROW_BUDGET` from `500_000` → `1_000_000+`.
2. **Web Worker offload (`REFINErs.io`):** move `ColumnStore`, GREL evaluation, and clustering off the main UI thread using transferable buffers and `grid_rev` stale-response dropping.
3. **DuckDB-resident table mode:** keep Parquet / `.duckdb` / >500K-row projects inside DuckDB without materializing a full Rust `Grid` (`GROUP BY`, `MIN/MAX/AVG/HISTOGRAM`, `ORDER BY ... LIMIT 50`, `COPY TO`).
4. **Optional cleanup:** remove `rust_xlsxwriter` dependency from `crates/refiners-export/{Cargo.toml,src/error.rs}` (streaming `ZipWriter` `xlsx_exporter.rs` already beats OR by **2.0×–2.2×** at 100K).
5. **PWA bundle audit:** lazy-load DuckDB-WASM vendor assets only when needed to reduce initial Pages deploy footprint (~76 MB).

### 3.3 Remaining Non-Excluded Parity Gaps
- **Import UI (`REFINErs.io`):** wire PC-Axis (`.px`), Wikitext, and `.zst`/`.tar.zst` options into the Import panel (`state.rs` / `app.rs` — core + `REFINErs.srv` are done), plus import-time `xml_tree` explorer & record-path picker.
- **Archive codecs:** bounded `.xz`, `.lzma`, and `.7z` import support (existing traversal/bomb guards).
- **Facets & views (`REFINErs.io`):** wire `svg_charts.rs` timeline/scatterplot inline SVG facets & `url_hash.rs` URL-hash permalinks into UI.
- **Transforms & columns (`REFINErs.io`):** `replace` / apply-to-all-identical dialog and optional `row_id` stability for arbitrary row reorder/removal (all 13 Common Transforms already in column menu).
- **GREL (`§1.7`):** wire `cross()` expression syntax atop `join::CrossLookupIndex` and complete lazy `record.cells` tree scope.
- **Clustering (`§1.6`):** PPM distance clustering once `arithcode` / Vicino reference vectors and normalization policy are finalized.
- **Export (`§1.10`):** legacy `.xls` (BIFF8) writer *(low priority / deferred)*.

---

## 4. Post-Parity (`REFINErs.srv` only, opt-in Cargo feature flags)

1. **Read-only SQLite / Postgres connectors:** strictly read-only, bounded to `256 MB` temp cap + row budget, exact-host allowlist + DNS pinning for non-loopback Postgres, zero default egress, no stored OAuth/cloud tokens, no JDBC/JVM bridge.
2. **Read-only Iceberg / Delta Lake snapshot import:** bounded local snapshots/partitions via native DuckDB with bundled/offline extensions (no runtime `INSTALL` auto-download by default; verify `duckdb` crate `1.2` vs linked `2.0.1` alignment in `crates/refiners-core/Cargo.toml`). Export cleaned results back as Parquet/DuckDB/CSV — no transactional catalog writes or cloud OAuth.
3. **DuckDB Quack spike** *(after Quack leaves beta)*: optional loopback-only multi-client listener on `REFINErs.srv` with parsed-statement read-only enforcement (never raw regex filtering), plus optional `REFINErs.io` "attach local server" accelerator once DuckDB-WASM 2.0 aligns.

---

## 5. Beyond-Parity Domain Formats (Post-Parity Backlog)

Target formats largely absent from OpenRefine 3.10.x, grouped by domain and runtime fit. Pure-Rust (`wasm32`-clean) parsers work in both `REFINErs.io` and `REFINErs.srv`; heavy binary/raster/spatial formats stay opt-in on `REFINErs.srv` only.

| Domain | Formats | Target | Notes / Fit |
|---|---|---|---|
| **Geospatial** *(DC Geospatial)* | GeoJSON, TopoJSON, WKT/WKB, KML/KMZ, GPX | Both (text) | Pure-Rust parsing; DMS ↔ decimal degree helpers (**`geo_astro.rs` ✅**) |
| **Geospatial** *(DC Geospatial)* | Shapefile (`.shp`), GeoPackage (`.gpkg`), FlatGeobuf, GeoTIFF / COG metadata | `REFINErs.srv` (opt-in) | DuckDB `spatial` extension (bundled/offline; no runtime auto-download) |
| **Astronomy** *(DC Astronomy)* | VOTable (IVOA XML), sexagesimal RA/Dec, JD/MJD/BJD | Both | Reuses `roxmltree` + `xml_tree` + coordinate/epoch helpers (**`geo_astro.rs` ✅**) |
| **Astronomy** *(DC Astronomy)* | FITS tables/headers, ASDF, HDF5, HEALPix | `REFINErs.srv` (opt-in) | Bounded header + table extraction |
| **Molecular / Chemistry** | SDF, MOL/MOL2, PDB, mmCIF, SMILES, InChI / InChIKey | Both (text) | Bounded text parsing + identifier/format validation |
| **Genomics / Bioinformatics** *(DC Genomics)* | FASTA (**✅**), FASTQ (metadata/QC), VCF, GFF3, GTF, BED, GenBank flat file, Newick | Both (text) | Bounded text tables (zero C deps); Phred/GC% summary helpers (**`domain_text.rs` ✅**) |
| **Genomics / Alignment** *(DC Genomics)* | BCF, SAM/BAM | `REFINErs.srv` (opt-in) | Binary alignment/variant header + bounded table reads |
| **Image Processing** *(DC Image)* | TIFF/EXIF/OME-TIFF metadata tags, ImageJ ROI CSV/ZIP | Both (metadata) | Tabular metadata & ROI coordinate extraction (no pixel-processing suite) |
| **Bibliographic / Scholarly** *(Library Carpentry)* | **BibTeX, RIS** (**`domain_text.rs` ✅**), **CSL-JSON, EndNote XML, NBIB/PubMed** (**`bib_formats.rs` ✅**), BibLaTeX, MODS, MARCXML/MADS, BIBFRAME, DataCite/Crossref JSON | Both | Import/export + **DOI / ISBN / ISSN** checksum validation (**`identifiers.rs` ✅**); pairs with ORCID v3.0 & MARC |
| **Citation Data & Citation Graphs** *(Historian / Librarian)* | **OpenCitations** (`COCI`/`POCI`/Index CSV & JSON: `oci`, `citing`, `cited`, `creation`, `timespan`, `journal_sc`, `author_sc`), **Scholix** JSON/XML, **CiTO** (Citation Typing Ontology RDF), **JATS XML `<ref-list>`**, **TEI `<listBibl>`/`<biblStruct>`/`<cit>`**, **Crossref Cited-by / OpenReferences** offline exports | Both | Directed `citing → cited` edge tables, inline citation context extraction, **self-citation / missing-target / duplicate-edge** lints, **co-citation & bibliographic coupling**, **GraphML/GEXF** network export; pairs with `xml_tree`, `identifiers.rs` (DOI/ISBN/ISSN), and `oxrdf`/`rdf_export` |
| **Bibliometrics / Scientometrics** *(every angle)* | **WoS** tagged `.txt`/TSV, **Scopus** CSV/RIS, **Dimensions** & **Lens.org** CSV/JSON, **Semantic Scholar** JSONL, **Unpaywall** OA JSONL, **COUNTER** usage reports, **Retraction Watch** CSV | Both (`srv` for bulk dumps) | **Indicators:** h/g/i10-index, m-quotient, citation percentiles & supplied-baseline field-normalized ratios, self-citation rate, half-life/immediacy, **Bradford / Lotka / Zipf** distributions, concentration (Gini/Shannon). **Networks:** co-authorship, institution/country collaboration, co-citation, bibliographic coupling, keyword co-occurrence (**VOSviewer/Gephi/GraphML/GEXF**). **OA & integrity:** Gold/Diamond/Green/Hybrid/Bronze/Closed breakdowns, retraction cross-lookup (`CrossLookupIndex`), author/venue/funder disambiguation (`ORCID`/`ISSN`/`ROR`/`ISNI`) |
| **Archival & Canonical Citations** *(Historian / Classics / Legal)* | **Archival box/folder/folio refs** (`MS`, `fol.`, `f. 12r–v`), **CTS URNs** (`urn:cts:...`), **IIIF** canvas citations, **ancient/biblical canonical refs**, **legal citation** exports | Both | Normalize free-text archival/folio/URN strings, validate URN syntax, split `collection / box / folder / item / folio` into structured columns |
| **Scholarly Knowledge Graph (`OpenAlex`)** | **OpenAlex** JSON/JSONL snapshots (`Works`, `Authors`, `Sources`, `Institutions`, `Topics`, `Publishers`, `Funders`, `Concepts`) | Both (offline dumps) | Flatten nested authorships/affiliations/abstract inverted index; pairs directly with `orcid.rs`, `identifiers.rs` (DOI/ISSN/ROR/ISNI), and `bib_formats` |
| **Authority Control IDs** | **VIAF, LCNAF/LCCN, GND, IdRef, FAST, Wikidata QID/PID** | Both (offline) | Format/check-digit validators & URL normalizers alongside `orcid.rs` & `identifiers.rs` (zero live API calls; user-supplied W3C Recon v0.2/v1.0-draft supported) |
| **Cultural & Web Archives (`Internet Archive`)** | **IA item metadata** (`_meta.xml` / JSON exports), **Open Library** JSON/JSONL dumps (`works`, `editions`, `authors`), **CDX/CDXJ** indexes, **WARC/WACZ** metadata headers | Both (text/headers) | Offline dump flattening & manifest inspection (no giant media streaming in browser); reuses `roxmltree` + `xml_tree` |
| **Books & Reading Reviews** | **Goodreads** CSV, **StoryGraph** CSV, **LibraryThing** TSV/JSON, **Hardcover** CSV/JSON, **ONIX for Books** XML | Both | Normalize ISBN/ASIN/ratings/shelves/read-dates, dedup editions; pairs with `identifiers.rs` (ISBN-10→13) & `Open Library` |
| **Film, TV & Media (`IMDb`)** | **IMDb** non-commercial TSV dumps (`title.basics`, `title.ratings`, `title.crew`, `title.principals`, `title.episode`, `name.basics`), **Letterboxd** CSV, **TMDB / Wikidata** exports | Both (`srv` for huge dumps) | Handle `\N` missing sentinels, validate `tconst`/`nconst` IDs, split comma-delimited genres/professions/credits |
| **Music Ontologies & Catalogs** | **MusicBrainz** JSON/MBID exports (`artists`, `releases`, `release-groups`, `recordings`, `works`), **Music Ontology (MO)** RDF (Turtle/JSON-LD/RDF-XML), **Discogs** XML dumps, **MEI** & **MusicXML** metadata, **Last.fm / Spotify** listening-history exports | Both | MBID UUID, **ISRC / ISWC / EAN-UPC** validation; pairs with `oxrdf`/`rdf_export`, `roxmltree`/`xml_tree`, and `TEI-XML` |
| **Prosopography** *(Historian / DH)* | **EAC-CPF, TEI `<listPerson>`/`<person>`, EDTF** (uncertain/approx dates), **GraphML/GEXF** | Both | Pairs with `xml_tree` for `xml:id`/`IDREF` checks, Julian/Gregorian & `fl. c. 1420` dates, and social-network edge exports |
| **Genealogy** | **GEDCOM** (`.ged` 5.5.1 / 7.0 — **`gedcom.rs` ✅**), **GEDCOM X** | Both | Pure-Rust import + iterative pedigree integrity checks (`dangling_refs`, `cycles`, `impossible_dates`); pairs with Daitch-Mokotoff & Beider-Morse phonetic keyers |
| **Institutional Affiliations** | **ROR, ISNI, LEI** (**`identifiers.rs` ✅**), **Ringgold, GRID** + free-text affiliation parsing (**✅**) | Both | Offline format/check-digit validators alongside `orcid.rs`; split `"Dept., Univ., City, Country"` into structured columns + `from`/`to` temporal roles |
| **Employee / HR Records** | **vCard (`.vcf`)** (**`vcard_hr.rs` ✅**), jCard, LDAP/LDIF, HR-XML / HR Open, SCIM JSON | Both (text/JSON) | Email & E.164 phone validators (**`identifiers.rs` ✅**), org-chart hierarchy & effective-date overlap checks (**`vcard_hr.rs` ✅**); pairs with session-only PII protection (`data_protection.rs`) |
| **File Management / Batch Renaming** | **Filename refinement** (**`filename_refine.rs` ✅**) | Both | Delimiter add/remove/swap, token reorder/drop, pattern templates, created/modified date embedding, add/remove/replace extensions, natural-sort zero-padding, cross-platform sanitize, collision resolution, `mv -n` script export |
| **Social Science / Survey** *(DC Social Sciences)* | SPSS (`.sav`), Stata (`.dta`), SAS (`.sas7bdat`), DDI XML codebooks | `REFINErs.srv` (DDI: Both) | Preserve variable labels, factor levels, and missing-value codes (`-99`, `999`) |
| **Archival / Heritage / Humanities / Historian** *(DC Humanities)* | EAD / EAC-CPF, LIDO, METS, IIIF manifests, **TEI-XML** | Both | `xml_tree` mixed-content explorer + authority-file prep; optional `teixml` (`=0.1.3`, MIT, `sync` off = offline) validation |
| **TEI-XML: Correspondence & Documentary** *(`teixml`)* | `FRUS`, `Bullinger`, `AMP`, `Legal Kraus`, `Akademieprotokolle`, `Mitford` | Both | `<correspDesc>`, senders/recipients, dates, places, meeting minutes |
| **TEI-XML: Epigraphy & Papyrology (EpiDoc)** *(`teixml`)* | `IIP`, `IOSPE`, `USEP`, `DHARMA`, `papyri.info` (`Biblio`, `HGV_metadata`) | Both | Inscriptions, standalone `<bibl>`, provenance, raw negative-case XML |
| **TEI-XML: Manuscript Catalogues (`msDesc`)** *(`teixml`)* | `Bodleian Medieval MSS`, `Fihrist`, `Handrit.is` | Both | `<msDesc>`, shelfmarks, scripts, dates, materials, access conditions |
| **TEI-XML: Gazetteers & Prosopography** *(`teixml`)* | `Syriaca.org`, `ENCPOS` | Both | `<listPlace>`, `<listPerson>`, `<bibl>`, `xml:id` uniqueness & `IDREF` linking |
| **TEI-XML: Critical / Variorum Editions** *(`teixml`)* | `Patrologia Latina`, `CSEL`, `CroALa`, `Faust`, `Frankenstein Variorum`, `84000`, `Geste`, `Genji`, `Tolstoy` | Both | Apparatus criticus, witness variants, section/verse references |
| **TEI-XML: Lexical (`Lex-0`) & Literary Corpora** *(`teixml`)* | `FreeDict`, `DARIAH lexicalresources`, `VICAV`, `OpenArabicPE`, `PDL`, `CLiGS`, `conha19`, `DISCO`, `DLK`, `OBVIL`, `roman18` | Both | `<entry>` headwords/senses, periodical articles, genre/author metadata |
| **Linguistics / Text Corpora** | CoNLL-U, ELAN (`.eaf`), TextGrid, CHAT/CLAN | Both | Token/utterance/speaker annotation tables |
| **Financial / Legal / EDI** | OFX, QIF, MT940, CAMT.053, XBRL / iXBRL, X12 / EDIFACT | Both (text/XML) | Statement/invoice line extraction & payee normalization |
| **Healthcare / Clinical** | HL7 v2, FHIR JSON/XML, DICOM metadata | Both (text/meta) | Segment splitting, code normalization (no persisted pseudonym maps) |
| **Logs / Telemetry / IoT** | Syslog, CEF/LEEF, Apache/Nginx logs, TCX/FIT, CAN logs, PCAP/NetFlow summaries | `REFINErs.srv` (logs: Both) | Timestamp normalization & structured key=value extraction |
| **Scientific Arrays / Lab** | NetCDF, Zarr, MATLAB `.mat`, `mzML`, JCAMP-DX, SPC | `REFINErs.srv` (JCAMP: Both) | Header/metadata & bounded summary-table extraction |
| **Graphs / Semantic** | GraphML, GEXF, Cypher dumps, SHACL validation | Both | Node/edge tables & entity resolution |

*(Note: `OpenRefine` 3.10-SNAPSHOT already includes `MarcImporter`, `RdfTripleImporter`, `RdfXmlTripleImporter`, and `RdfJsonldTripleImporter`; it has zero native parsers for BibTeX/RIS/CSL/EndNote/MODS, OpenCitations/Scholix/CiTO/JATS, archival/CTS citations, OpenAlex, Internet Archive/Open Library/WARC, Goodreads/StoryGraph/ONIX, IMDb/Letterboxd, MusicBrainz/MO/Discogs/MEI, GEDCOM, EAC-CPF, ROR/ISNI/LEI, or vCard/LDIF/SCIM.)*

---

## 6. Messy Data Types & Common Remediations *(Data Carpentry / Library Carpentry Competencies)*

Mapped from Data Carpentry (Ecology, Social Sciences, Genomics, Geospatial, Astronomy, Image Processing, Humanities) and Library Carpentry spreadsheet/OpenRefine competencies.

| Messy Data Type | Typical Failure Mode | Common Remediation | REFINErs Status |
|---|---|---|---|
| **Inconsistent dates & Excel serials** *(DC Spreadsheets)* | Mixed `MM/DD/YY`, `DD/MM/YYYY`, `1899`/`1904` serial numbers, partial/uncertain dates (`fl. c. 1420`, `ABT 1850`), Excel auto-converting text (`"1-2"` → Jan 2) | Normalize to **ISO 8601** / **EDTF**; split `day`/`month`/`year`; flag ambiguous DMY/MDY | ✅ (`Date` type + `toDate` + `detect_ambiguous_dates` + `edtf.rs` HTTP/MCP) |
| **Problematic null / missing sentinels** *(DC Ecology / Social Sci / IMDb)* | `0`, `-99`, `-999`, `\N`, `N/A`, `na`, `NULL`, `"."`, `".."`, `"-"`, `""`, whitespace-only | Distinguish true `0` vs missing; map sentinels to `Null` via mass-edit / transform; blank-vs-whitespace facet | ✅ (`isBlank`, blank/hidden-char facets, `mass_edit`, `detect_missing_sentinels`, PC-Axis missing tokens) |
| **Units / comments mixed into numeric cells** *(DC Ecology)* | `"12.5 g"`, `"42 cm (est.)"`, `">100"`, `"+/- 0.2"` | Split numeric value and unit/qualifier/flag into separate columns (`value`, `unit`, `note`) | ✅ (`detect_mixed_units` + `unit_parse.rs` parse/to_si/convert HTTP/MCP) |
| **Multiple values / facts in one cell** *(DC / LC)* | `"Smith, J.; Doe, A."`, `"plot 3A — north"`, `"red/blue"` | Split into columns or multi-valued rows (`SplitMultiValuedCells`), trim & deduplicate tokens | ✅ (`split_multi_valued_cells`, `join_multi_valued_cells`, column split) |
| **Formatting / color as data** *(DC Spreadsheets)* | Highlights, bold, font colors, or merged cells conveying status/outliers | Convert visual flags into explicit columns (e.g. `flagged`, `status`, `verified`) & fill down merged blanks | ✅ (`FlagRows`, `StarRows`, `FillDown`; XLSX fill-color tag extraction future) |
| **Wide / multi-table / multi-header sheets** *(DC Spreadsheets)* | Multiple tables per tab, prose/metadata headers above data, summary/total rows mixed in, pivoted year columns | Skip header rows, strip footer/total rows, **tidy/unpivot** wide → long (`transpose_columns_into_rows`) | ✅ (`skip_rows`, `transpose_*`) |
| **Trailing/leading whitespace, hidden & Unicode chars** *(LC)* | `"NYC "`, NBSP (`\u00A0`), zero-width spaces, smart quotes, mojibake (`Ã©`) | Trim, collapse whitespace, strip hidden chars, NFC normalize, fix encoding via `chardetng`/explicit charset | ✅ (all 13 alphabetical `CommonTransform`s in column header menu + hidden-char facet/`normalize`/`EncodingOption`) |
| **Typographical / categorical variants & factor drift** *(DC Ecology / Social Sci)* | `"female"` / `"F"` / `"fem."`, `"New York"` / `"N.Y."`, surname variants (`Schmidt`/`Schmitt`/`Smith`) | Facet inspection + key-collision/phonetic/kNN clustering + merge into controlled vocabulary | ✅ (all 6 keyers incl. Daitch-Mokotoff & Beider-Morse + 3 kNN metrics + merge UI/API) |
| **Excel-corrupted identifiers & leading zeros** *(DC Genomics / LC)* | Gene symbols turned into dates (`MARCH1`, `SEPT2`), ZIP/ORCID/ISBN/UPC stripped of leading zeros | Import as text (disable number inference per column), zero-pad, validate checksums/regex (ORCID, DOI, ISBN, ISSN, ROR, ISNI, LEI) | ✅ (`detect_excel_corrupted_ids`, `orcid.rs`, `identifiers.rs`, `scholar_ids.rs`, `media_archive.rs`) |
| **Unexpanded / partial sort corruption** *(DC Spreadsheets)* | Sorting one column in isolation breaks row alignment | Always sort whole rows with stable multi-key order & explicit undo | ✅ (stable Schwartzian multi-key sort + undo) |
| **Numeric outliers & type contamination** *(DC Ecology / Social Sci)* | Text `"?"` or `"g"` inside numeric column, order-of-magnitude typos, negative ages/weights | Numeric facet + cell-type facet + range validation + profile min/max/percentiles | ✅ (numeric/cell-type facets + `profile_column`) |
| **Duplicate / near-duplicate records** *(DC / LC)* | Exact duplicate rows, slight ID/name differences, repeated author/entity rows | Duplicates facet, key-based dedup, fuzzy clustering, record-mode grouping | ✅ (`duplicates_facet`, `dedup.rs`, record mode, clustering) |
| **Coordinate & CRS mismatches** *(DC Geospatial / Astronomy)* | Decimal degrees vs DMS vs sexagesimal RA/Dec, swapped lat/lon, mixed WGS84/NAD83/UTM, JD/MJD | Parse & normalize coordinates to standard decimal/ICRS, flag out-of-range lat/lon, record CRS explicitly | ✅ (`geo_astro.rs` DMS/RA/Dec/JD/MJD/swapped-lat-lon) |
| **Hierarchy, pointer & effective-date errors** *(Prosopography / Genealogy / HR)* | Dangling `xml:id`/`IDREF` or `INDI`/`FAM` links, manager-ID cycles, orphan managers, overlapping appointments | Validate referential integrity, detect graph cycles & date overlaps before export | ✅ (`xml_tree`, `gedcom.rs`, `vcard_hr.rs` core + HTTP/MCP) |
| **Raw-data immutability & reproducible provenance** *(DC / LC)* | Overwriting raw spreadsheets, undocumented manual edits | Keep raw source immutable, log every operation as JSON recipe, replayable extract/apply & undo/redo | ✅ (History Extract/Apply, `revert_to`, project archives, DuckDB persistence) |
| **Sensitive / PII fields in shared datasets** *(DC Social Sci / Health / HR)* | Names, emails, employee IDs, participant IDs, free-text identifiers | Detect/flag PII columns, redact/hash/pseudonymize with session-only mappings (never persisted) | ✅ (`data_protection.rs`, session-only pseudonymization) |
| **Problematic column names & filenames** *(DC Spreadsheets)* | Spaces, leading digits, duplicate names, illegal OS chars, `CON.txt`, case-insensitive collisions | Clean/slugify headers, refine filenames with templates/dates/extensions & collision suffixes | ✅ (`Clean column names`, `filename_refine.rs`) |
| **Authority linking & entity resolution** *(LC / Historian)* | Ambiguous person, org, taxon, place, or journal names | Reconcile against controlled vocabularies (VIAF, Wikidata, ROR, GBIF, GeoNames, GND) & extend attributes | ✅ (W3C Recon v0.2/v1.0-draft, inline candidate chooser, `DataExtend`) |

---

## 7. OpenRefine 50-Extension Survey & Top 8 Net-New Targets *(License-Checked)*

Surveyed bundled extensions (`database`, `jython`, `pc-axis`, `wikibase`), active/legacy entries on `openrefine.org/extensions`, and top community W3C Reconciliation services. **Strict IP rule:** no code copied from `EPL-2.0` (`lobid-gnd`), `GPL/LGPL`, `NOASSERTION` (`rdf-transform`, `fast-reconcile`, `refine-gdata-extension`), or unverified legacy repos; only clean-room reimplementations from public specs and open-licensed vocabularies/data (`CC0`, `CC BY`, `MIT`, `BSD`, `Apache-2.0`). Excluded extensions (`jython`, JDBC, OAuth cloud connectors) remain out of scope per `§1.12` / `docs/rejected_features.md`.

*(Verified gap in OpenRefine 3.10-SNAPSHOT: **zero** built-in spell check, language dictionaries, or bundled subject taxonomies such as LCSH/FAST/MeSH/Getty/SKOS.)*

| # | Target (inspired by) | License basis | REFINErs Status |
|---|---|---|---|
| 1 | **Offline spell check & custom dicts** + spell-ranked clustering | Clean-room SymSpell-style; user-loaded `.txt`/`.dic` only (no copyrighted dicts) | ✅ `vocab_spell.rs` + HTTP `/vocab/spell` & MCP `vocab_spell` |
| 2 | **Offline SKOS / TSV controlled-vocabulary matcher** (`reconcile-csv` `BSD-2-Clause`, `csv-reconcile` `MIT`, FAST/LCSH/Getty/MeSH open data) | Clean-room exact + Dice bigram index | ✅ `vocab_spell.rs` + HTTP `/vocab/match` & MCP `vocab_match` |
| 3 | **Pivot table, saved facet presets & side-by-side cell diff** (`VIB-Bits` concepts) | Clean-room | ✅ `pivot_diff.rs` + HTTP `/pivot`, `/diff` & MCP `compute_pivot`, `diff_cell_text` (UI queued after opening home screen) |
| 4 | **GeoJSON export, WKT centroid & Haversine distance** (`GEO Extension`, `GeoJSON Export` concepts) | Clean-room pure Rust (no GDAL/PROJ) | ✅ `geo_text_tools.rs` + HTTP `/geo/tools`, `/export/geojson` & MCP |
| 5 | **Free-text entity/ID extractor** (`extraCTU` concept) | Clean-room (`emails`, `urls`, `dois`, `hex_colors`) | ✅ `geo_text_tools.rs` + HTTP `/geo/tools` & MCP `geo_text_tools` |
| 6 | **Botany/taxonomy binomial cleaner** (`RBGKew/String-Transformers` `MIT` concept) | Clean-room (`parse_binomial_name`) | ✅ `geo_text_tools.rs` + HTTP `/geo/tools` & MCP `geo_text_tools` |
| 7 | **Clinical format validators** (`D2Refine`/CTS2 concept — syntax/check-digit only, no code descriptions) | Clean-room (`ICD-10`, `LOINC`, `NPI` Luhn) | ✅ `geo_text_tools.rs` + HTTP `/geo/tools` & MCP `geo_text_tools` |
| 8 | **Trim-all-cells, `extract_host`, hex-color swatch & Command Palette** (`GOKb`, `Hex Colors`, `Command Palette` concepts) | Clean-room | ◐ `trim_all_cells`, `extract_host`, `extract_hex_colors` ✅ core + HTTP + MCP; `Command Palette` & swatch UI queued |

