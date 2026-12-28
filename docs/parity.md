# REFINErs × OpenRefine — Parity Matrix (OpenRefine · REFINErs.io · REFINErs srv)

This matrix compares actual implemented capabilities across three targets:

1. **OpenRefine 3.10.x** — upstream Java/JVM reference app.
2. **REFINErs.io** — static GitHub Pages WASM/PWA build (`crates/refiners-app`, `crates/refiners-web`, `.github/workflows/deploy-pwa.yml`). Zero server backend; single-threaded DuckDB-WASM (`eh` worker, no `COOP`/`COEP` headers on GitHub Pages); `128 MiB` export output cap; CORS-limited external fetch/recon/AI. *(Public placeholder repo: `https://github.com/mgbilby/REFINErs`; see subpath deployment note in §1.11.)*
3. **REFINErs srv** — optional authenticated, loopback-only native server (`crates/refiners-srv`). Persistent transactional DuckDB 2.0.1 project files; HTTP + `/mcp` agent tools; SSRF-guarded server-side fetch/recon/AI; `max_temp_directory_size = "256MB"` + restricted read-only query isolation; `1 GiB` native export output cap.

> **Disclaimer:** REFINErs is an independent project and is not affiliated with, endorsed by, or sponsored by OpenRefine or ORCID, Inc. Coverage percentages are maintainer estimates; the named functions and modules are the factual record. For intentionally excluded features (including Google OAuth / direct Google Sheets API), see [`docs/rejected_features.md`](rejected_features.md).

## Legend

| Marker | Meaning |
|---|---|
| ✅ | Implemented |
| ◐ | Partial or environment-constrained |
| ○ | Not started / not applicable |
| ✕ | Intentionally rejected (see `docs/rejected_features.md`) |

## Summary

| Area | OpenRefine 3.10.x | REFINErs.io (WASM/PWA) | REFINErs srv (native) | Benchmarkable |
|---|---|---|---|---|
| 1.1 Data import | ✅ | ◐ (~75% UI / ~85% core) | ✅ (~85% core/API) | headless — `import_bench` (CSV only) |
| 1.2 Data model | ✅ | ✅ (~90%) | ✅ (~90%) | headless — via `import_bench` |
| 1.3 Viewing, facets & theme | ✅ | ◐ (~45% + Dark/System theme) | ◐ (core APIs; no UI) | headless — `facet_bench` |
| 1.4 Cell editing & transforms | ✅ | ◐ (~75%) | ◐ (~75% via ops/MCP) | headless — `grel_bench` |
| 1.5 Column operations | ✅ | ◐ (~55%) | ◐ (~55% via ops/MCP) | headless — `history_bench` |
| 1.6 Clustering | ✅ | ◐ (~80%) | ◐ (~80% core) | headless — `cluster_bench` |
| 1.7 Expression languages | ✅ | ◐ (~90% GREL; no Jython/Clojure) | ◐ (~90% GREL) | headless — `grel_bench` |
| 1.8 Reconciliation | ✅ | ◐ (~85%, CORS-limited) | ◐ (~85%, server + default-deny egress) | headless — unbenched |
| 1.9 History: undo/redo & ops | ✅ | ◐ (~80%, Apply guard) | ✅ (~85%, persistent + rollback) | headless — `history_bench`, `ops_bench` |
| 1.10 Export | ✅ | ◐ (~85%, `128 MiB` cap) | ◐ (~85%, `1 GiB` cap) | headless — `export_bench` |
| 1.11 Project mgmt, PWA & APIs | ✅ (JVM HTTP) | ◐ (OPFS + SW `v3`, no MCP) | ✅ (DuckDB + loopback HTTP/MCP) | partial — browser round-trips unbenched |
| 1.12 Extensions | ✅ | ○ (0%) | ○ (0%) | no |
| 1.13 Analytical pushdown (DuckDB) | ○ | ◐ (EH single-thread on Pages) | ◐ (native DuckDB 2.0.1, `256MB` temp cap) | browser-only / native unbenched |

## 1.1 Data import

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| CSV/TSV/custom delimiter, header toggle, skip rows, number inference, row limit | ✅ | ✅ | ✅ | `import_csv`, `CsvOptions`; `crates/refiners-core/src/importer.rs` |
| JSON, XML, fixed-width, plain text, multi-file | ✅ | ✅ | ✅ | `import_json`, `import_xml`, `import_fixed_width`, `import_text`, `import_multiple`; `importer.rs` |
| Excel (`.xls`, `.xlsx`, `.xlsm`, `.xlsb`) and OpenDocument (`.ods`) | ✅ | ✅ (panel + core) | ✅ (core) | `import_xls` (`calamine`); `importer.rs`, `refiners-app` |
| Archive import (`.zip`, `.tar.gz`) with path-traversal & decompression-bomb guards | ◐ (open #8118) | ✅ (panel + core) | ✅ (core) | `import_archive`; `MAX_ARCHIVE_ENTRIES`, `MAX_ARCHIVE_COMPRESSION_RATIO`; `importer.rs`, `refiners-app` |
| Import resource budgets (bytes, columns, rows, total cells) | ◐ | ✅ | ✅ | `MAX_IMPORT_BYTES` (256 MiB), `MAX_COLUMNS`, `MAX_IMPORT_ROWS`, `MAX_TOTAL_CELLS`; `importer.rs` |
| Encoding detection & selection (BOM, `chardetng`, explicit labels) | ✅ | ✅ (UI selector) | ✅ | `EncodingOption`, `decode_import_bytes`; `importer.rs`, `refiners-app` |
| RDF import (N-Triples, Turtle, RDF/XML, JSON-LD) | ◐ (N-Triples) | ◐ (core ✅; Turtle panel ✅) | ✅ (core) | `import_rdf` (`oxttl`, `oxrdfxml`, `oxjsonld`); `importer.rs`, `refiners-app` |
| SQL dump import with dialect selection | ○ | ✅ (panel + core) | ✅ (core) | `import_sql`, `SqlDialect` (`sqlparser`); `importer.rs`, `refiners-app` |
| MARC import (ISO 2709, MARCXML, MARCJSON, compressed, MARC-8) | ◐ (MARCXML via marc4j) | ✅ (panel + core) | ✅ (core) | `import_marc` (`marcrs`); bounded decompression (`ruzstd` kept until `marcrs` release ships bounded APIs) |
| ORCID v3.0 XML/JSON record import & iD validation | ○ | ✅ (core) | ✅ (core) | `crates/refiners-core/src/orcid.rs` (`yorc =0.1.0`, offline/wasm32-clean) with pre-materialization `SectionCounts` row/cell budget across all 14 sections |
| Google Sheets — **downloaded files** (`.xlsx`, `.ods`, `.csv`, `.tsv`) | ✅ | ✅ (panel + core) | ✅ (core) | Explicitly allowed by `docs/rejected_features.md` |
| Google OAuth / direct Google Sheets API | ✅ | ✕ | ✕ | Intentionally rejected (`docs/rejected_features.md`) |
| Databases, PC-Axis, Wikitext import | ✅ | ○ | ○ | — |

## 1.2 Data model

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| String, number, boolean, date, error, null | ✅ | ✅ | ✅ | `crates/refiners-core/src/{value.rs,cell.rs}` |
| Rows, columns, key column, model rename/add/remove/move | ✅ | ✅ | ✅ | `crates/refiners-core/src/{row.rs,column.rs}` |
| Rows/records mode, record lookup, single-pass record indices | ✅ | ✅ | ✅ | `crates/refiners-core/src/grid.rs` |
| Reconciliation data & undoable judgment ops | ✅ | ✅ | ✅ | `Operation::{SetRecon,MassSetRecon}`; `recon.rs`, `history.rs` |
| Extended cell data from data extension | ✅ | ✅ | ✅ | `CellExtData`; `data_extend.rs` |
| Star/flag row metadata + undoable ops + GREL access | ✅ | ✅ | ✅ | `Row::{flagged,starred}`, `Operation::{FlagRows,StarRows}` |
| Persistent checkpoint storage | ✅ (disk) | ◐ (OPFS JSON + DuckDB-WASM) | ✅ (DuckDB 2.0.1 files, `0700` dir) | Browser Chrome verified (EH + COI); other browsers pending |
| Record-aware GREL variables (`rowAt`, `row.recordIndex`) | ✅ | ◐ | ◐ | `crates/refiners-core/src/grel.rs` |
| Lazy/disk-backed grids | ◐ | ○ | ○ | In-memory grid model |

## 1.3 Viewing, facets & theme

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Text, numeric (with buckets), judgment, best-score, boolean facets | ✅ (boolean #2017) | ✅ | ✅ (core/API) | `crates/refiners-core/src/facet.rs` |
| Blank, duplicates, word, text-length, cell-type, hidden-char, star, flag facets | ◐ | ✅ (core; partial UI) | ✅ (core) | `facet.rs` |
| Custom facet names & value labels | ◐ (#1011) | ✅ | ✅ (core/meta) | Persisted with project settings |
| Cross-column literal/regex search | ◐ (#213) | ✅ (capped, regex compiled once) | ✅ (HTTP/MCP) | `crates/refiners-core/src/search.rs` |
| Grid table, rows/records toggle, 50/200/1000-row pages | ✅ | ◐ | ○ (API only) | `crates/refiners-app/src/{views.rs,state.rs,app.rs}` |
| Stable multi-key sorting | ✅ | ◐ (single-key UI; multi-key lib) | ✅ (lib) | `crates/refiners-core/src/sort.rs` |
| Timeline / scatterplot facets, collapse, permalinks | ✅ | ◐ (DuckDB scatterplot SQL only) | ◐ (SQL only) | Facet collapse & permalinks pending |
| Light / Dark / System theme system (with Escape-to-close menus) | ○ | ✅ (Chrome contrast-verified) | ○ (no UI) | `THEME_STYLE` in `state.rs`: banner `11.00:1`, muted `≥ 6.65:1` (0 below `4.5:1`), `#f8f8f8` `13.90:1` in `dark` and `system`-dark |

## 1.4 Cell editing & transforms

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Expression-driven column transform + `OnError` policies | ✅ | ✅ | ✅ | `transform_column_with_options`; `grel.rs` |
| Expression resource limits (ops, strings, arrays, depth, rewriter) | ◐ | ✅ | ✅ | `grel.rs` |
| Live preview before Apply (on-error + facet/record scope) | ✅ | ✅ | ○ (API transform) | First-8 before/after rows; `state::preview_transform` |
| Single-cell edit (`Operation::SetCell`) | ✅ | ◐ (string/null only) | ✅ (core/API) | Unchanged values record no history |
| One-click common transforms (trim, case/titlecase, collapse whitespace, unescape HTML, smart quotes, dashes) | ✅ | ◐ | ✅ (via ops) | `titlecase_string` aligned with GREL `toTitlecase` and core `case::to_titlecase` (apostrophe-preserving) |
| Fill down / blank down | ✅ | ✅ | ✅ | `Operation::{FillDown,BlankDown}`; record-mode key resets |
| Split / join multi-valued cells | ✅ | ✅ | ✅ | `Operation::{SplitMultiValuedCells,JoinMultiValuedCells}` |
| Replace-operation family & apply-to-all-identical | ✅ | ◐ | ◐ | Partial mass-edit equivalents |

## 1.5 Column operations

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Rename / add / remove / move columns | ✅ | ✅ | ✅ | `column.rs`, `grid.rs`, `history.rs` |
| Expression-based add-column | ✅ | ✅ | ✅ | `Operation::AddColumn` |
| Fetch-URL column addition | ✅ | ◐ (CORS-limited HTTPS) | ◐ (default-deny egress + header validation) | `fetch_url.rs`, `refiners-web/src/fetch_transport.rs`, `refiners-srv/src/transport.rs` |
| Reconciled-column judgment & data extension ops | ✅ | ✅ | ✅ | `Operation::{SetRecon,MassSetRecon,DataExtend}` |
| Transpose family | ✅ | ✅ | ✅ | Core + history ops |
| Row append (`Operation::AppendRows`) | ◐ (#715) | ✅ (append-by-name) | ✅ (core) | Arbitrary reorder/removal pending row identity |
| Bulk column rename / multi-remove / clean column names | ◐ (#901, #1401) | ◐ | ✅ (`RemoveColumns`, `MassRenameColumn`) | Partial browser column-menu parity |

## 1.6 Clustering

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Fingerprint & n-gram fingerprint keyers | ✅ | ✅ | ✅ | `crates/refiners-core/src/cluster.rs` |
| Cologne, Daitch-Mokotoff, Beider-Morse phonetic keyers | ✅ | ✅ | ✅ | `phonetic.rs`, `dm_rules.rs`, `beider_morse.rs`, `bm_rules.rs` |
| Metaphone3 keyer | ✅ | ✅ | ✅ | `metaphone3` 0.2 (13/13 vectors pass) |
| PPM distance | ✅ | ○ | ○ | Deferred (validation blocker) |
| Nearest-neighbor clustering (Levenshtein, Jaro-Winkler, Sørensen–Dice) | ✅ | ◐ | ◐ | `cluster_column_knn` |
| GREL clustering functions & UI merge panel | ✅ | ✅ | ✅ (core) | `Operation::MassEdit` / `merge_cluster` |

## 1.7 Expression languages

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| GREL runtime + regex literals + single-quoted strings | ✅ | ✅ (GREL-on-rhai) | ✅ (GREL-on-rhai) | `crates/refiners-core/src/grel.rs` |
| Expression scope (`value`, `rowIndex`, `cells`, `cell.recon.*`) | ✅ | ◐ (no record tree) | ◐ (no record tree) | `grel.rs` |
| Controls (`if`, `with`, `forEach`, `forEachIndex`, `forRange`, `forNonBlank`) | ✅ | ◐ (eager `if`) | ◐ (eager `if`) | Depth/size-capped rewriter |
| `cross()`, lazy `if`, Jython, Clojure | ✅ | ○ | ○ | — |

## 1.8 Reconciliation

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Recon model, candidates, judgments, errors | ✅ | ✅ | ✅ | `crates/refiners-core/src/recon.rs` |
| W3C Recon API v0.2 & v1.0-draft query/parse | ◐ | ✅ | ✅ | `recon_client.rs`, `recon_v1.rs` |
| Session-only auth headers & header validation | ◐ (#2015) | ◐ (tab-session only) | ◐ (validates/rejects framing headers) | `http_headers.rs`, `transport.rs` |
| Reconciliation transport & service UI | ✅ | ◐ (CORS-limited) | ◐ (default-deny egress) | `refiners-web/src/recon_transport.rs`, `refiners-srv/src/routes.rs` |
| Embedded reconciliation server | ◐ (#2003) | ○ | ◐ (authenticated HTTP routes) | `refiners-core/src/recon_server.rs` |

## 1.9 History: undo/redo & operations

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Execute, undo, redo & operation families | ✅ | ✅ | ✅ | `crates/refiners-core/src/history.rs` |
| Persistence across reload/restart | ✅ | ◐ (OPFS JSON / DuckDB-WASM) | ✅ (DuckDB 2.0.1 files) | `refiners-srv/src/storage.rs`; `mcp::transform_column` persists with rollback |
| History Extract / Apply (past-branch scratch validation + rollback) | ✅ | ✅ (with undo-banner `expected_past_len` guard) | ✅ (HTTP + MCP `apply_operations`) | Chrome-verified banner hides after subsequent edits |
| Autosave & click-to-revert UI | ◐ | ◐ | ○ (API only) | Partial |

## 1.10 Export

All collecting exporters in `crates/refiners-export/` (except the follow-up noted below) now enforce `MAX_EXPORT_OUTPUT_BYTES` via `capped::CappedWriter` (`ExportError::OutputLimit { limit }`): **`128 MiB` on REFINErs.io (`wasm32`)** and **`1 GiB` on REFINErs srv (native)**, while templates retain their stricter **`16 MiB`** cap.

| Capability | OpenRefine 3.10.x | REFINErs.io (`128 MiB` cap) | REFINErs srv (`1 GiB` cap) | Implementation / notes |
|---|---|---|---|---|
| CSV / TSV (default formula neutralization, raw opt-out) | ✅ | ✅ (streaming `to_writer`) | ✅ (streaming `to_writer`) | `csv_exporter.rs` |
| Custom tabular (column order, date patterns, quote-all) | ✅ | ✅ (streaming `to_writer`) | ✅ (streaming `to_writer`) | `csv_exporter.rs` |
| JSON (pretty-printed, recon `{v, r}`, `flagged`/`starred`) | ✅ | ✅ (streaming `to_writer`, no full DOM) | ✅ (streaming `to_writer`, no full DOM) | `json_exporter.rs` |
| SQL (`CREATE`/`DROP`, escaped literals, NUL rejection) | ✅ | ✅ (streaming `to_writer`) | ✅ (streaming `to_writer`) | `sql_exporter.rs` |
| HTML (`export_html` compat + capped `try_export_html` / `to_writer`) | ✅ | ✅ | ✅ | `html_exporter.rs` |
| Markdown (`.md`) & Quarto (`.qmd`) tables | ○ | ✅ (core, `collect_capped`) | ✅ (core, `collect_capped`) | `markdown_exporter.rs` |
| Templating (minijinja, allowlist, fuel budget, `16 MiB` cap) | ✅ (OpenRefine syntax) | ◐ (`16 MiB` cap via `capped::CappedWriter`) | ◐ (`16 MiB` cap via `capped::CappedWriter`) | `template_exporter.rs` |
| XLSX (`.xlsx`) | ✅ | ✅ (post-buffer cap) | ✅ (post-buffer cap) | `xlsx_exporter.rs` |
| ODS (`.ods`) | ✅ | ✅ (per-row XML + zip cap) | ✅ (per-row XML + zip cap) | `ods_exporter.rs` |
| Project archive (`.tar.gz`: grid, history, ext_data) | ✅ | ✅ (capped entry + tar/gz) | ✅ (capped entry + tar/gz) | `archive_exporter.rs` |
| MARC export (ISO 2709, UNIMARC, Aleph sequential) | ○ | ✅ (ISO 2709 streaming; others post-buffer) | ✅ (ISO 2709 streaming; others post-buffer) | `marc_exporter.rs` (`marcrs`) |
| RDF export (N-Triples, Turtle, RDF/XML, JSON-LD) | ✅ | ✅ | ✅ | `crates/refiners-core/src/rdf_export.rs` |
| Facets CSV / JSON export (with value labels) | ◐ (#560) | ✅ (`collect_capped`) | ✅ (`collect_capped`) | `facet_exporter.rs` |
| Legacy `.xls`, scatterplot PNG | ✅ | ○ | ○ | — |
| Google Sheets direct write-back | ✅ | ✕ (download `.xlsx`/`.ods`/`.csv`/`.tsv` instead) | ✕ | `docs/rejected_features.md` |

## 1.11 Project management, PWA & APIs

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Named project management (create/load/delete) | ✅ | ◐ (OPFS JSON / DuckDB; DuckDB rename pending) | ✅ (DuckDB 2.0.1 files) | `refiners-web/src/projects.rs`, `refiners-srv/src/storage.rs` |
| Offline PWA shell & service worker (`sw.js` `v3`) | ○ | ✅ (Chrome-verified) | ○ (N/A) | `install` skips `no-store`/`private`; runtime excludes `/api`, `/mcp`, `/recon`, `Authorization`, `POST` |
| GitHub Pages deployment workflow | ○ | ◐ (manual `workflow_dispatch`, ~76 MB) | ○ (N/A) | `.github/workflows/deploy-pwa.yml` (SHA-pinned, `PUBLIC_URL=/REFINErs/`, scope-relative `sw.js` vendor paths); `.github/workflows/ci.yml` & `.github/FUNDING.yml` prepared |
| File System Access API import/export | ○ | ◐ | ○ (N/A) | `refiners-web/src/fs_access.rs` |
| Authenticated loopback HTTP & `/mcp` server | ◐ (JVM HTTP, no MCP) | ○ | ✅ | `crates/refiners-srv/src/` (bearer tokens, Host/Origin/Fetch-Site checks) |
| Personal-data protection (session-only pseudonym mappings) | ○ | ✅ | ✅ (mappings kept in memory only; cleared on re-save) | `refiners-core/src/data_protection.rs`, `refiners-srv/src/storage.rs` |
| Opt-in AI chat (off by default; local loopback `llama.cpp` preferred) | ○ | ◐ (CORS-limited HTTPS) | ◐ (`Provider::Local` loopback + HTTPS allowlist) | `ai_client.rs`, `ai_transport.rs`, `refiners-srv/src/ai.rs` |

## 1.12 Extensions

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv |
|---|---|---|---|
| Extension mechanism, bundled extensions | ✅ | ○ | ○ |

## 1.13 Analytical pushdown (DuckDB)

| Capability | OpenRefine 3.10.x | REFINErs.io (DuckDB-WASM) | REFINErs srv (native DuckDB 2.0.1) | Implementation / notes |
|---|---|---|---|---|
| Grid loading, facet & extended aggregations | ○ | ◐ (single-threaded `eh` on GitHub Pages) | ◐ (restricted/read-only) | `refiners-app/src/duckdb/`, `refiners-core/src/duckdb_native.rs` |
| Read-only SQL & query limits | ○ | ◐ (read-only panel + terminal) | ✅ (10s interrupt, 100K rows, 1M cells, `64 MiB`, `max_temp_directory_size = "256MB"`, external access disabled) | `duckdb_native.rs::new_restricted` / `open_read_only` |
| Structured result write-back (100K-change cap) | ○ | ◐ | ◐ | `duckdb/writeback.rs`; arbitrary SQL write-back rejected (`rejected_features.md`) |
| Parquet read/export SQL | ◐ (#1929) | ◐ | ◐ | `duckdb/parquet.rs` |
| Host-testable proof orchestration | ○ | ◐ | ◐ | `duckdb/proof.rs` |

## Beyond parity — implemented here, missing or open upstream

| Capability | REFINErs.io | REFINErs srv | OpenRefine 3.10.x |
|---|---|---|---|
| RDF import across 4 syntaxes with row/cell budgets | ✅ (core) | ✅ (core) | N-Triples only (#2823) |
| Decompression-bomb & path-traversal archive guards | ✅ (core) | ✅ (core) | Open issue (#8118) |
| SQL dump import with dialect selection | ✅ (core) | ✅ (core) | ○ |
| MARC field-aware import & export (`marcrs`) | ✅ | ✅ | MARCXML only (#794) |
| Markdown & Quarto table export (`markdown_exporter.rs`) | ✅ (core) | ✅ (core) | ○ |
| ORCID v3.0 import & iD validation (`yorc =0.1.0`, pre-materialization budgets) | ✅ (core) | ✅ (core) | ○ |
| Target-aware export output caps (`128 MiB` / `1 GiB` / `16 MiB` templates) | ✅ | ✅ | ○ |
| "Book style" title case (`toTitlecase` + UI button parity) | ✅ | ✅ | Open issue (#2483) |
| Light / Dark / System theme system (contrast-verified) | ✅ | ○ (no UI) | ○ |
| Personal-data protection workflows (session-only mappings) | ✅ | ✅ | ○ |
| Column profiling & query console (SQL + GREL preview) | ✅ | ◐ (API/SQL) | ○ |
| Persona-based modular UI (19 modules) & show-the-code | ✅ | ○ (no UI) | ○ |
| Authenticated loopback HTTP & `/mcp` agent tools | ○ | ✅ | JVM HTTP only; no MCP |
| Opt-in local/remote AI chat (off by default) | ◐ (CORS) | ◐ | ○ |
| Zero-install PWA (`sw.js` `v3`, OPFS, File System Access) | ✅ | ○ | JVM server |

## Pending verification / release gates

- Run a near-cap (~100 MB 1M-row) CSV/JSON browser export check against the `128 MiB` `wasm32` cap.
- Non-Chrome browsers and the owner's dedicated local benchmark runs (`crates/bench/` — 22 criterion targets) remain open release gates.
