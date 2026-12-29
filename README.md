# REFINErs

*The future of data refinement ... is in your browser.*

[![License: BSD-3-Clause](https://img.shields.io/badge/license-BSD--3--Clause-blue.svg)](LICENSE.md)
[![CI](https://github.com/mgbilby/REFINErs/actions/workflows/ci.yml/badge.svg)](https://github.com/mgbilby/REFINErs/actions/workflows/ci.yml)
[![GitHub Pages](https://github.com/mgbilby/REFINErs/actions/workflows/deploy-pwa.yml/badge.svg)](https://github.com/mgbilby/REFINErs/actions/workflows/deploy-pwa.yml)
[![crates.io: refiners-core pending](https://img.shields.io/badge/crates.io-refiners--core%20pending-lightgrey.svg)](https://crates.io/crates/refiners-core)
[![crates.io: refiners-export pending](https://img.shields.io/badge/crates.io-refiners--export%20pending-lightgrey.svg)](https://crates.io/crates/refiners-export)
[![crates.io: refiners-web pending](https://img.shields.io/badge/crates.io-refiners--web%20pending-lightgrey.svg)](https://crates.io/crates/refiners-web)
[![crates.io: refiners-app pending](https://img.shields.io/badge/crates.io-refiners--app%20pending-lightgrey.svg)](https://crates.io/crates/refiners-app)
[![crates.io: refiners-srv pending](https://img.shields.io/badge/crates.io-refiners--srv%20pending-lightgrey.svg)](https://crates.io/crates/refiners-srv)
[![Target: wasm32](https://img.shields.io/badge/target-wasm32--unknown--unknown-654ff0.svg)](crates/refiners-app)
[![Rust](https://img.shields.io/badge/rust-stable-orange.svg)](https://www.rust-lang.org/)
<!-- Uncomment once published on crates.io (badge set mirrors the marcrs and yorc crates.io packages):
[![crates.io: refiners-core](https://img.shields.io/crates/v/refiners-core.svg)](https://crates.io/crates/refiners-core)
[![crates.io: refiners-export](https://img.shields.io/crates/v/refiners-export.svg)](https://crates.io/crates/refiners-export)
[![crates.io: refiners-web](https://img.shields.io/crates/v/refiners-web.svg)](https://crates.io/crates/refiners-web)
[![crates.io: refiners-app](https://img.shields.io/crates/v/refiners-app.svg)](https://crates.io/crates/refiners-app)
[![crates.io: refiners-srv](https://img.shields.io/crates/v/refiners-srv.svg)](https://crates.io/crates/refiners-srv)
[![docs.rs](https://img.shields.io/docsrs/refiners-core)](https://docs.rs/refiners-core)
-->

A Rust-based power tool for working with messy data: load it, interpret it, clean it, reconcile it, anonymize it, and augment it with data from trusted web sources.
The general user app runs in your browser, hosted as a github.io site. The full-featured version is a downloadable server with a browser-based client, allowing for 
persistent DuckDB projects, HTTP APIs, and MCP tools. The project uses no Node.js,
Python, or JVM tooling.

**Repository:** https://github.com/mgbilby/REFINErs

> **REFINErs is an independent community project.** It is not affiliated with, endorsed
> by, or sponsored by the OpenRefine project, its maintainers, or its fiscal sponsor.
> "OpenRefine" appears here only to describe the software whose observable behaviour
> this project tracks, and the upstream project it draws its documentation vocabulary
> from. See [Licensing and legal issues](#licensing-and-legal-issues).

## Highlights

- **Pick your data curation persona** — custom views and tooling for roles as Librarian, Government, Finance, Researcher, General, Data Engineer, or Custom 
- **Runs entirely in your browser** — a Rust/wasm app with no Node.js, Python, or JVM; the core workflow needs no server and keeps projects in browser storage.
- **OpenRefine-familiar workflow** — facets, GREL transforms, clustering, reconciliation, and full undo/redo, tracking OpenRefine's observable behavior ([docs/parity.md](docs/parity.md)).
- **Imports 30 formats and exports 17** — CSV/TSV/JSON/NDJSON/XML/RDF/fixed-width/SQL dumps, spreadsheets (.xlsx/.xls/.xlsm/.xlsb/.ods), archives (.zip/.tar.gz), and MARC in; 17 export formats out, from CSV/JSON to XLSX, ODS, MARC, RDF, and project archives, all client-side.
- **SQL and exports accelerated by DuckDB-WASM** — analytical queries and CSV/JSON/Parquet export run in the browser tab, no database server required.
- **Data protection that runs locally** — consistent pseudonymization and small-group suppression with explicit residual-risk warnings; mappings never leave the tab.
- **Reconciliation against real services** — manifest negotiation, candidate scoring, and per-cell match judgments, with Wikidata prefilled.
- **Optional native server** — an authenticated, loopback-only `refiners-srv` with persistent DuckDB projects, read-only SQL enforcement, HTTP APIs, MCP tooling, and optional local AI model assistance.

## Bench Highlights

Top 20 speedups from the latest committed exhaustive benchmark ([`bench/benchmarks_vm2_exhaustive.md`](bench/benchmarks_vm2_exhaustive.md), `8cd0141` / `v0.2.0`, `vm2` Linux x86_64, OpenRefine 3.10.x vs local `REFINErs.ui` WASM release build, `1` rep; `Speedup = OpenRefine / REFINErs.ui`).

| # | Feature / Scale | OpenRefine | REFINErs.ui | Speedup |
|---:|---|---:|---:|---:|
| 1 | **Clustering (`beider-morse`) — 100K** | 14,094.0 ms | 653.8 ms | **21.56×** |
| 2 | **Clustering (`metaphone3`) — 100K** | 1,237.0 ms | 61.0 ms | **20.28×** |
| 3 | **Duplicates Facet (`city`) — 100K** | 193.0 ms | 13.5 ms | **14.30×** |
| 4 | **Transform: `if_lazy` (short-circuit) — 10K** | 58.0 ms | 4.5 ms | **12.89×** |
| 5 | **Transform: `cells_city` — 10K** | 88.0 ms | 6.9 ms | **12.75×** |
| 6 | **Transform: `cells_city` — 100K** | 307.0 ms | 25.5 ms | **12.04×** |
| 7 | **Clustering (`ngram-fingerprint`) — 100K** | 380.0 ms | 38.9 ms | **9.77×** |
| 8 | **Transform: `trim_lower` — 10K** | 103.0 ms | 11.2 ms | **9.20×** |
| 9 | **Remove column (`notes`) — 100K** | 156.0 ms | 17.4 ms | **8.97×** |
| 10 | **TSV Export — 100K** | 790.0 ms | 95.3 ms | **8.29×** |
| 11 | **App Start** | 2,013.9 ms | 265.8 ms | **7.58×** |
| 12 | **Blank Facet (`notes`) — 100K** | 63.0 ms | 8.4 ms | **7.50×** |
| 13 | **Transform: `trim_lower` — 100K** | 112.0 ms | 15.1 ms | **7.42×** |
| 14 | **Clustering (`fingerprint`) — 100K** | 299.0 ms | 43.1 ms | **6.94×** |
| 15 | **Blank Facet (`notes`) — 10K** | 23.0 ms | 3.4 ms | **6.76×** |
| 16 | **History Apply — 100K** | 152.0 ms | 22.8 ms | **6.67×** |
| 17 | **Transform: `if_lazy` (short-circuit) — 100K** | 101.0 ms | 15.2 ms | **6.64×** |
| 18 | **Add column (`name_upper`) — 100K** | 230.0 ms | 36.2 ms | **6.35×** |
| 19 | **Clustering (`metaphone3`) — 10K** | 211.0 ms | 33.7 ms | **6.26×** |
| 20 | **Clustering (`kNN Levenshtein`) — 100K** | 1,131.0 ms | 187.7 ms | **6.03×** |

## Screenshots

| | |
|---|---|
| ![Grid with text facet](docs/screenshots/grid-facets.png)<br>*Data tab: grid, text facet with counts, null highlighting, star/flag rows* | ![Import](docs/screenshots/import.png)<br>*Import tab: options across text, spreadsheet, and archive formats* |
| ![Column profiling](docs/screenshots/profiling.png)<br>*Transform tab: per-column quality profiling* | ![GREL transform](docs/screenshots/grel-transform.png)<br>*Transform tab: GREL with syntax check and live preview* |
| ![Reconciliation](docs/screenshots/reconcile.png)<br>*Reconcile tab: service manifest and URL fetch by GREL* | ![Data protection](docs/screenshots/data-protection.png)<br>*Protect tab: local pseudonymization and small-group suppression* |
| ![In-browser SQL](docs/screenshots/sql-duckdb.png)<br>*SQL tab: queries on DuckDB-WASM, no server required* | ![Export](docs/screenshots/export.png)<br>*Export tab: 17 formats with DuckDB-accelerated downloads* |
| ![Clustering](docs/screenshots/clustering.png)<br>*Cluster sidebar: fingerprint clustering with one-click merge* | ![Dark theme](docs/screenshots/dark-mode.png)<br>*Dark theme with semantic cell tints* |

### Bibliography and MARC examples

| | |
|---|---|
| ![MARCXML import](docs/screenshots/biblio/marcxml-grid.png)<br>*MARCXML records projected to tag$subfield columns, faceted on 001* | ![MARC-shaped CSV](docs/screenshots/biblio/librarian-csv-grid.png)<br>*Bibliography CSV with messy data and a subject facet* |
| ![Aleph sequential preview](docs/screenshots/biblio/marc-aleph-preview.png)<br>*Export tab: MARC (Aleph sequential) preview* | |

### Persona presets

| | |
|---|---|
| ![Librarian modules](docs/screenshots/personas/persona-librarian-modules.png)<br>*Librarian preset: module checklist* | ![Librarian grid](docs/screenshots/personas/persona-librarian-grid.png)<br>*Librarian: MARC-shaped bibliography grid* |
| ![Government modules](docs/screenshots/personas/persona-government-modules.png)<br>*Government preset: module checklist* | ![Government grid](docs/screenshots/personas/persona-government-grid.png)<br>*Government: agency award records* |
| ![Finance modules](docs/screenshots/personas/persona-finance-modules.png)<br>*Finance preset: module checklist* | ![Finance grid](docs/screenshots/personas/persona-finance-grid.png)<br>*Finance: transaction records* |
| ![Researcher modules](docs/screenshots/personas/persona-researcher-modules.png)<br>*Researcher preset: module checklist* | ![Researcher grid](docs/screenshots/personas/persona-researcher-grid.png)<br>*Researcher: paper and citation records* |
| ![General modules](docs/screenshots/personas/persona-general-modules.png)<br>*General preset: module checklist* | ![General grid](docs/screenshots/personas/persona-general-grid.png)<br>*General: event registration records* |
| ![Data Engineer modules](docs/screenshots/personas/persona-data-engineer-modules.png)<br>*Data Engineer preset: module checklist* | ![Data Engineer grid](docs/screenshots/personas/persona-data-engineer-grid.png)<br>*Data Engineer: service event logs* |

## Run as a local server

Requires a Rust toolchain (2021 or later). The browser artifacts additionally require the
`wasm32-unknown-unknown` target, trunk, and the wasm-bindgen CLI version pinned in
`crates/refiners-app/README.md`. Note that the repository commits ~67 MiB of pre-compiled
DuckDB-WASM assets (`crates/refiners-web/static/vendor/duckdb/`) so building requires zero
Node.js/npm or CDN fetches.

```sh
cargo test --workspace --exclude refiners-srv
# Without native DuckDB installed:
cargo test -p refiners-srv --no-default-features
# With DuckDB 2.0.1 headers/libraries configured as described below:
cargo test -p refiners-srv

bash crates/refiners-app/build.sh
cp crates/refiners-web/static/duckdb-glue.js crates/refiners-app/dist/
mkdir -p crates/refiners-app/dist/vendor
cp -a crates/refiners-web/static/vendor/duckdb crates/refiners-app/dist/vendor/
cargo run -p devserver -- --dir crates/refiners-app/dist
# open http://127.0.0.1:8080/
```

The trunk `dist/` directory does not include the vendored DuckDB files, so the commands
above copy `duckdb-glue.js` and `vendor/duckdb/` into the served site. Without them,
DuckDB features self-gate as unavailable.

The optional native server defaults to persistent files in `./refiners-data` and prints
a session bearer token on startup. Its default features require DuckDB 2.0.1 headers and
libraries; set `DUCKDB_INCLUDE_DIR` and `DUCKDB_LIB_DIR` if they are not in the standard
locations.

```sh
cargo run -p refiners-srv -- --data-dir ./refiners-data
# or: cargo run -p refiners-srv -- --ephemeral
```

See [docs/user-guide.md](docs/user-guide.md) for HTTP/MCP authentication, checkpoints,
data protection, reconciliation, and the opt-in AI flags. See
[bench/BENCHMARKING.md](bench/BENCHMARKING.md) for build and benchmark instructions.

## Documentation

* [Current-state feature matrix](docs/parity.md) — including partial and deferred capabilities
* [User guide](docs/user-guide.md) — task-oriented usage and security notes
* [Deployment strategy, status and release gates](docs/feature-map.md) — two-track deployment and implementation status
* [Benchmark targets and methodology](bench/BENCHMARKING.md)
* [Benchmark tooling](scripts/README.md)
* [Contributing guide](CONTRIBUTING.md)

## Contributing to the project

REFINErs is community-based and started from a new seed. Contributions of every size are
welcome — code, tests, benchmarking, documentation, and review. Automated and agentic
contributions are welcome on the same terms as human ones: a change is judged by whether
it is correct, evidenced and reviewable.

* [Contributing guide](CONTRIBUTING.md)

## Contact us

Use GitHub Issues and Pull Requests on https://github.com/mgbilby/REFINErs to report bugs,
propose changes, and discuss the project. There is no community forum, chat or mailing list
yet.

## Licensing and legal issues

REFINErs is open source under the **BSD 3-Clause licence**; the full text is in
[LICENSE.md](LICENSE.md). Derived and vendored third-party components remain under their
own terms, reproduced in full in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md):

| Component | Licence | Where |
|---|---|---|
| Apache Commons Codec | Apache License 2.0 | Cologne and Daitch-Mokotoff phonetic keyers, Beider-Morse engine and rule tables: `crates/refiners-core/src/{phonetic.rs,dm_rules.rs,beider_morse.rs,bm_rules.rs}` |
| Apache Commons Lang / Text | Apache License 2.0 | GREL string/escaping/splitting semantics and HTML entity decoding: `crates/refiners-core/src/{grel.rs,grid.rs,transforms.rs}` |
| OpenRefine | BSD 3-Clause | Derived algorithms/data shapes (`grel.rs`, `grel_reference.rs`, `transforms.rs`, `recon.rs`, `importer.rs`, `cluster.rs`) and behavioural reference ([docs/parity.md](docs/parity.md)) |
| metaphone3 | MIT + BSD 3-Clause | External crate `metaphone3` 0.2 (`Keyer::Metaphone3` in `crates/refiners-core/src/cluster.rs`), descended from `dlclark/metaphone3` and Lawrence Philips' `Metaphone3.java` |
| yorc | MIT | External crate `yorc` =0.1.0 ([crates.io](https://crates.io/crates/yorc); `crates/refiners-core/src/orcid.rs`) |
| marcrs | MIT | External crate `marcrs` 0.1.1 ([crates.io](https://crates.io/crates/marcrs); `crates/refiners-core/src/importer.rs`, `crates/refiners-export/src/marc_exporter.rs`) |
| DuckDB-WASM vendored assets | MIT / Apache-2.0 / 0BSD | `crates/refiners-web/static/vendor/duckdb/` (`@duckdb/duckdb-wasm`, `apache-arrow`, `flatbuffers`, `tslib`) |

Clean-room modules inspired at the **idea, workflow, or open-standard specification level**
(no upstream code copied, no copyrighted dictionaries/thesauri/code tables bundled) —
including `vocab_spell.rs` (SymSpell-style concept, `reconcile-csv` / `csv-reconcile` ideas,
W3C SKOS), `geo_text_tools.rs` (geo/extraction/syntax-check concepts inspired by
`RBGKew/String-Transformers`, GEO/GeoJSON, `extraCTU`, `GOKb`, `Hex Colors`, `D2Refine`),
`canonical_cites.rs` (open OSIS/USFM & CITE CTS URNs; no SBL2/OCD4/OLD/TLG lists),
`identifiers.rs`, `citation_formats.rs`, `bibliometrics.rs`, and the staged standalone
`extensions/viaf-duckdb/` (MIT, public VIAF layout, not affiliated with OCLC/VIAF) — are
itemized in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

Third-party dependency licences are declared in each crate's manifest (inspect with
`cargo metadata`). Contributions are accepted under the same BSD 3-Clause terms — see
[CONTRIBUTING.md](CONTRIBUTING.md).

Clause 3 of the licence forbids using the copyright holder's or contributors' names to endorse
or promote derived products, which is why this page states plainly that REFINErs is not
affiliated with or endorsed by the OpenRefine project.

## Credits

REFINErs is a new, independently developed implementation. Its behavioural reference and
documentation vocabulary come from **OpenRefine**, the data-cleaning tool originally created
by Metaweb Technologies, Inc. and conceived by David Huynh, later renamed Google Refine and
in 2012 OpenRefine as it became a community-driven project. The feature areas, terminology
and API shapes tracked by this project are OpenRefine's. Ecosystem extensions and open
standards that informed clean-room feature design (distinct from code/crate dependencies)
are credited in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

See [CONTRIBUTING.md](./CONTRIBUTING.md) for instructions on how to contribute yourself.
