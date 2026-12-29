# Parity Matrix [ OpenRefine | REFINErs.io | REFINErs srv ]

This matrix compares implemented capabilities across three targets:

1. **OpenRefine 3.10.x** — upstream Java/JVM reference app.
2. **REFINErs.io** — static GitHub Pages WASM/PWA build (`crates/refiners-app`, `crates/refiners-web`, `.github/workflows/deploy-pwa.yml`). Zero server backend; single-threaded DuckDB-WASM (`eh` worker, no `COOP`/`COEP` headers on GitHub Pages); `128 MiB` export output cap; CORS-limited external fetch/recon/AI. *(Public site: `https://mgbilby.github.io/REFINErs/`.)*
3. **REFINErs srv** — optional authenticated, loopback-only native server (`crates/refiners-srv`). Persistent transactional DuckDB 2.0.1 project files; HTTP + `/mcp` agent tools (**103 unique tools** default; **105** with `--features differential-snapshots`); default-deny egress with DNS pinning; `max_temp_directory_size = "256MB"` + restricted read-only query isolation; `1 GiB` native export output cap.

> **Disclaimer:** REFINErs is an independent project and is not affiliated with, endorsed by, or sponsored by OpenRefine or ORCID, Inc. Coverage percentages exclude `§1.12 Extensions` and the 10 items in [`docs/rejected_features.md`](rejected_features.md); the named modules and routes are the factual record.
>

## Legend

| Marker | Meaning |
|---|---|
| ✅ | Implemented |
| ◐ | Partial, environment-constrained, or pending target verification |
| ○ | Not started / not applicable |
| ✕ | Intentionally rejected (see [`docs/rejected_features.md`](rejected_features.md)) |

## Summary *(non-excluded scope)*

| Area | OpenRefine 3.10.x *(incl. noted exts)* | REFINErs.io (WASM/PWA) | REFINErs srv (native) |
|---|---|---|---|
| 1.1 Data import | ✅ *(+ bundled `database`, `pc-axis`, `wikibase`; comm. RDF)* | ◐ (~94%; PC-Axis/Wikitext/`.zst` UI wired; `.xz`/`.lzma`/`.7z` open) | ✅ (~96% core/HTTP/MCP) |
| 1.2 Data model | ✅ | ◐ (~94%; `ColumnStore` CoW + lazy `record.cells`) | ◐ (~94%; `ColumnStore` CoW + lazy `record.cells`) |
| 1.3 Viewing, facets & theme | ✅ *(+ comm. chart/palette exts)* | ✅ (~95% + Dark/System theme, SVG charts & `url_hash` permalinks) | ◐ (API/MCP parity; SVG charts & `url_hash` wired) |
| 1.4 Cell editing & transforms | ✅ *(+ comm. string/vocab exts)* | ✅ (~96%; 13 common transforms, Find & Replace modal, Apply-to-all identical) | ✅ (~96% HTTP/MCP incl. `/preview`, `/replace`) |
| 1.5 Column operations | ✅ | ✅ (~93%; `reorder_rows`/`remove_rows_at`/`move_row` core ready) | ✅ (~93% HTTP/MCP `/ops`) |
| 1.6 Clustering | ✅ *(+ comm. `VIB-Bits`/phonetic exts)* | ✅ (~98%; fingerprint, n-gram, phonetic & kNN incl. `PPM`) | ✅ (~98% HTTP/MCP incl. `distance: "ppm"`) |
| 1.7 Expression languages | ✅ *(+ bundled `jython`; comm. Clojure)* | ◐ (~97% GREL incl. lazy `if()`, `record.cells`, `cross()` state helpers; no Jython/Clojure) | ◐ (~97% GREL incl. `/transform/cross`; no Jython/Clojure) |
| 1.8 Reconciliation | ✅ *(+ bundled `wikibase`; comm. `reconcile-csv`)* | ◐ (~90%, CORS-limited; inline chooser wired) | ◐ (~90%, hardened server + default-deny egress) |
| 1.9 History: undo/redo & ops | ✅ | ✅ (~94%; `OperationRecipe` + revert-to-entry + Blake2b manifests / signed envelopes core) | ✅ (~97%, persistent + opt-in `differential-snapshots` HTTP/MCP) |
| 1.10 Export | ✅ *(+ bundled `wikibase`; comm. RDF, GeoJSON)* | ✅ (~97%, streaming XLSX/MARC, SVG/GeoJSON, delim/CRLF/NDJSON, 10+ template filters, `128 MiB` cap) | ✅ (~97% HTTP/MCP, `COPY TO` CSV/Parquet, `1 GiB` cap) |
| 1.11 Project mgmt, PWA & APIs | ✅ (JVM HTTP) | ✅ (Home screen + persona type-ahead + OPFS + SW `v3`, no MCP) | ✅ (DuckDB 2.0.1 + loopback HTTP/MCP, **103 / 105 tools**) |
| 1.12 Extensions | ✅ *(bundled: `database`, `jython`, `pc-axis`, `wikibase`)* | ○ (0%, out of scope) | ○ (0%, out of scope) |
| 1.13 Analytical pushdown (DuckDB) | ○ | ◐ (cache + facet/sort pushdown + R/W `Terminal` drawer w/ rev sync; EH single-thread) | ✅ (DuckDB 2.0.1 `VARIANT`, `NEAREST`, `FETCH FIRST`, `COPY TO`, opt-in `differential-snapshots`) |

---

## 1.1 Data import

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| CSV/TSV/custom delimiter, header toggle, skip rows, number inference, row limit | ✅ | ✅ | ✅ | `import_csv`, `CsvOptions`; streaming single-`StringRecord` import (`importer.rs`) |
| JSON, XML, fixed-width, plain text, multi-file | ✅ | ✅ | ✅ | `import_json`, `import_xml`, `import_fixed_width`, `import_text`, `import_multiple` |
| Excel (`.xls`, `.xlsx`, `.xlsm`, `.xlsb`) and OpenDocument (`.ods`) | ✅ | ✅ | ✅ (core) | `import_xls` (`calamine`); `importer.rs`, `refiners-app` |
| Archive import (`.zip`, `.tar.gz`, `.tar.zst`, `.zst`) with traversal/bomb guards | ◐ (open #8118) | ✅ (`.zip`/`.tar.gz`/`.tar.zst`/`.zst` UI + core) | ✅ (core; `ruzstd = "0.9"`) | `import_archive`, `ArchiveFormat::TarZst`, `import_zst` (`MAX_ARCHIVE_ENTRIES`, `MAX_ARCHIVE_COMPRESSION_RATIO`) |
| Extended archive codecs (`.xz`, `.lzma`, `.7z`) | ◐ (core 3.10) | ○ (explicit error guidance) | ○ (explicit error guidance) | `unsupported_archive_codec_msg` (`importer.rs`); zero LZMA/XZ/7z deps |
| Import resource budgets (bytes, columns, rows, total cells) | ◐ | ✅ | ✅ | `MAX_IMPORT_BYTES` (256 MiB), `MAX_COLUMNS`, `MAX_IMPORT_ROWS`, `MAX_TOTAL_CELLS` |
| Encoding detection & selection (BOM, `chardetng`, explicit labels) | ✅ | ✅ | ✅ | `EncodingOption`, `decode_import_bytes_cow` |
| RDF import (N-Triples, Turtle, RDF/XML, JSON-LD) | ◐ (`RdfTripleImporter` NT/N3/TTL/RDFXML/JSONLD; UI #2823; comm. ext: `RDF Extension` / `rdf-transform`) | ✅ (syntax selector + core) | ✅ (core) | `import_rdf` (`oxttl`, `oxrdfxml`, `oxjsonld`), `state.rs`, `app.rs` |
| SQL dump import with dialect selection | ○ *(bundled ext: `database` adds live JDBC DB import, not SQL-dump files)* | ✅ | ✅ (core) | `import_sql`, `SqlDialect` (`sqlparser`) |
| MARC import (ISO 2709, MARCXML, MARCJSON, compressed, MARC-8) | ◐ (MARCXML via marc4j) | ✅ | ✅ (core) | `import_marc` (`marcrs`) |
| ORCID v3.0 XML/JSON offline file import & iD validation | ○ *(no bundled ext; comm. scripts/reconcilers only)* | ✅ (file-upload UI + core) | ✅ (HTTP + MCP `import_orcid`) | `orcid.rs` (`yorc =0.1.0`, offline only — live API rejected) |
| PC-Axis (`.px`) & Wikitext table import | ✅ *(bundled ext: `pc-axis` for `.px`; Wikitext built in)* | ✅ (UI selectors + core, `e96b69b`) | ✅ (HTTP + MCP) | `import_pc_axis`, `import_wikitext` (`ImportFormatKind::ALL`, 17 formats) |
| Local `.parquet` file import | ◐ *(comm. ext / open #1929)* | ✅ (file picker → DuckDB-WASM) | ✅ (HTTP `--features parquet` + MCP guidance) | `parquet_io::read_parquet`, `duckdb::parquet_read_json` |
| Read-only `.duckdb` file import | ○ *(bundled ext: `database` JDBC bridge only if driver added)* | ◐ (WASM SQL path) | ✅ (HTTP upload + MCP guidance, `AccessMode::ReadOnly`) | `POST /api/projects/{name}/import/duckdb` (`enable_external_access(false)`) |
| Google Sheets & cloud-exported local files (`.xlsx`, `.ods`, `.csv`, `.tsv`) | ✅ | ✅ | ✅ | Supported across all targets ([`docs/rejected_features.md`](rejected_features.md)) |
| Direct OAuth & live cloud/warehouse APIs (`Google OAuth / Sheets API`, `S3/R2/MinIO`, `Azure Blob`, `GCS`, `BigQuery`, `Snowflake`, `Databricks`, `JDBC`, `Spark`, `PyIceberg`, `Salesforce`, `AWS Glue`, `Iceberg REST`, `OSS Unity Catalog`) | ✅ *(bundled ext: `database` for JDBC; core Google Sheets importer)* / varies | ✕ | ✕ | Rejected ([`docs/rejected_features.md`](rejected_features.md) #1, #10) |
| Post-parity read-only SQLite / Postgres & MariaDB/MySQL connectors | ◐ *(bundled ext: `database` for JDBC)* | ○ (local file/Parquet only) | ◐ (`db_hub.rs` opt-in `--features sqlite-conn` / `postgres-conn` / `mysql-conn`, loopback-by-default) | Approved 2026-12-29 ([`docs/rejected_features.md`](rejected_features.md) #10); Google OAuth & cloud warehouses remain rejected |

## 1.2 Data model

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| String, number, boolean, date, error, null | ✅ | ✅ | ✅ | `value.rs`, `cell.rs` (boxed `Option<Box<Recon>>` / `CellExtData`: `216 B → ~48 B`) |
| Rows, columns, key column, model rename/add/remove/move | ✅ | ✅ | ✅ | `row.rs`, `column.rs` |
| Rows/records mode, record lookup, single-pass record indices | ✅ | ✅ | ✅ | `grid.rs` (page-bounded `visible_record_meta` in `views.rs`) |
| Reconciliation data & undoable judgment ops | ✅ *(+ bundled ext: `wikibase` statements/schema)* | ✅ | ✅ | `Operation::{SetRecon,MassSetRecon}` |
| Extended cell data & star/flag row metadata | ✅ | ✅ | ✅ | `CellExtData`, `Row::{flagged,starred}`, `Operation::{FlagRows,StarRows}` |
| Persistent checkpoint storage | ✅ (disk) | ◐ (OPFS JSON + DuckDB-WASM) | ✅ (DuckDB 2.0.1 files, `0700` dir) | Chrome-verified; Firefox/Safari pending |
| Record-aware GREL variables (`rowAt`, `row.recordIndex`, `row.record.cells`) | ✅ | ✅ (lazy `ScopeNeeds::needs_record`) | ✅ (lazy `ScopeNeeds::needs_record`) | `grel.rs` |
| Columnar CoW store & lazy/disk-backed grids | ◐ | ◐ (`ColumnStore` CoW) | ◐ (`ColumnStore` CoW) | `column_store.rs` (`collapse_ws_col`, `to_titlecase_col`, `replace_literal_col`, `reorder_rows`; full `Vec<Row>` cutover pending) |

## 1.3 Viewing, facets & theme

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Text, numeric (buckets), judgment, best-score, boolean facets | ✅ | ✅ | ✅ (`/facets` + MCP `compute_facet`) | `facet.rs` (borrowed `Cow` + single-pass `NumericAccumulator`) |
| Blank, duplicates, word, text-length, cell-type, hidden-char, star, flag facets | ◐ *(+ comm. exts: `VIB-Bits`, `extraCTU`)* | ✅ (lazy `<details>` in `FacetPanel`) | ✅ (all 13 engines on `/facets` + MCP) | `facet.rs` (`is_blank_str`, `collect_text_counts_min`), `views.rs`, `routes.rs`, `routes/mcp.rs` |
| Stacked multi-facet sidebar (AND-composed filters) | ✅ | ✅ | ✅ | `GridViewState.extra_filters`, `ExtraFacetCard` |
| Custom facet names & value labels | ◐ (#1011) | ✅ | ✅ (core/meta) | Persisted with project settings |
| Cross-column literal/regex search | ◐ (#213) | ✅ (cached DuckDB path) | ✅ (HTTP/MCP) | `search.rs`, `duckdb/cache.rs` |
| Grid table, rows/records toggle, 50/200/1000-row pages | ✅ | ✅ | ✅ (API `/rows` + MCP `get_rows`) | `views.rs`, `routes.rs` (isolated `ModeToggleBtn` / `StatusLine` / `ColumnHeaderMenu`) |
| Stable multi-key sorting | ✅ | ✅ (`"Sort stack:"` UI) | ✅ (`sorting` array on `/rows` + `get_rows`) | `sort.rs` (borrowed 8B-prefix `StrKey` + `sort_unstable_by`), `app.rs` |
| Timeline / scatterplot inline SVG charts & URL-hash permalinks | ✅ *(built-in timeline/scatterplot facets)* | ✅ (SVG charts in `Export` + `Copy link` / hash restore) | ◐ (HTTP + MCP routes wired) | `svg_charts.rs`, `url_hash.rs`, `export_view.rs`, `app.rs` |
| Light / Dark / System theme system (Escape-to-close menus) | ○ *(comm. ext: theme stylesheets only)* | ✅ (WCAG 2.1 A/AA audited & remediated; Light/Dark ≥4.5:1 text & ≥3:1 UI) | ○ (API-first) | `THEME_STYLE` in `state.rs`, `views.rs`, `app.rs` |

## 1.4 Cell editing & transforms

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Expression-driven column transform + `OnError` policies | ✅ | ✅ | ✅ | `transform_column_with_options` (compile-once Rhai AST + `ScopeNeeds`) |
| Expression resource limits (ops, strings, arrays, depth, rewriter) | ◐ | ✅ | ✅ | `grel.rs` (`MAX_CONTROL_DEPTH = 64`, Rhai `max_expr_depths(128, 32)`) |
| Live preview before Apply (on-error + facet/record scope) | ✅ | ✅ | ✅ (`/preview` + MCP `preview_transform`) | `preview_column_with_options` (isolated `TransformPreviewBox`) |
| Single-cell edit (`Operation::SetCell`) | ✅ | ✅ (typed selector + Escape/a11y) | ✅ (core/API) | `apply_cell_edit_typed`, `views.rs`, `state.rs` |
| One-click common transforms menu | ✅ (12 built-in) | ✅ (all 13 incl. Dashes → ASCII) | ✅ (via ops) | `COMMON_TRANSFORMS` (`state.rs`, `67f2aad`) |
| Fill down / blank down / split & join multi-valued cells | ✅ | ✅ | ✅ (`/ops` + MCP `apply_op`) | `Operation::{FillDown,BlankDown,SplitMultiValuedCells,JoinMultiValuedCells}` |
| Find & Replace dialog & apply-to-all-identical UI | ✅ *(+ comm. ext: `RBGKew/String-Transformers`)* | ✅ (`ReplacePanel` modal + `Apply to all identical` button) | ✅ (`POST /replace` + MCP `find_replace`, `dry_run` + undoable `MassEdit`) | `replace_view.rs`, `app.rs`, `views.rs`, `state.rs`, `routes.rs`, `routes/mcp.rs` |

## 1.5 Column operations

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Rename / add / remove / move columns | ✅ | ✅ | ✅ | `column.rs`, `grid.rs`, `history.rs`, `column_store.rs` CoW ops |
| Bulk column rename, clean names & multi-remove | ◐ (#901, #1401) | ✅ (`Clean column names`, `Apply bulk rename`, multi-remove `<details>`) | ✅ (`RemoveColumns`, `MassRenameColumn`) | `remove_columns_at`, `app.rs` |
| Expression-based add-column | ✅ | ✅ | ✅ | `Operation::AddColumn` |
| Fetch-URL column addition | ✅ | ✅ (duckdb extensions and CORS-limited HTTPS by design) | ✅ (duckdb extensions and default-deny egress + DNS pinning by design) | `fetch_url.rs`, `transport.rs` *(assumes VIAF ext accepted)* |
| Reconciled-column judgment & data extension ops | ✅ *(+ bundled ext: `wikibase` entity data extension)* | ✅ | ✅ | `Operation::{SetRecon,MassSetRecon,DataExtend}` |
| Transpose family, row append & row reorder/remove (`grid.rs`) | ◐ (#715) | ✅ (append-by-name; `reorder_rows`/`remove_rows_at`/`insert_rows_at`/`move_row` core ✅) | ✅ (`/ops` + MCP `apply_op`) | `grid.rs`, `column_store.rs` (bijection-validated, verbatim undo) |

## 1.6 Clustering

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Fingerprint, n-gram, Cologne, Daitch-Mokotoff, Beider-Morse, Metaphone3 | ✅ *(+ comm. exts: `VIB-Bits`)* | ✅ | ✅ (`/cluster` + MCP `compute_clusters`) | `cluster.rs` (`fingerprint_key_into`, `u16` `ngram_key_into`, `CompactKey`), `metaphone3` 0.2 |
| Nearest-neighbor (Levenshtein, Jaro-Winkler, Sørensen–Dice) | ✅ | ✅ (`ClusterMethod::ALL` + radius/block UI) | ✅ (`/cluster` + `/cluster/merge`) | `cluster_column_knn` (`state.rs`, `app.rs`) |
| PPM distance | ✅ | ✅ (`ClusterMethod::Knn(Distance::Ppm)`, `"kNN - PPM"`) | ✅ (`/cluster` `distance: "ppm"`) | `cluster.rs` (`ppm_compressed_len`, `ppm_distance`, `cluster_column_ppm`), `state.rs`, `routes.rs` |
| GREL clustering functions & UI merge panel | ✅ | ✅ (`CLUSTER_DISPLAY_LIMIT = 50`) | ✅ (MCP `merge_clusters`) | Transactional `Operation::MassEdit` merge + rollback |

## 1.7 Expression languages

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| GREL runtime + regex literals + single-quoted strings | ✅ | ✅ | ✅ | `grel.rs` (compile-once AST, `ScopeNeeds`, `validate_syntax`) |
| Controls (`if`, `with`, `forEach`, `forEachIndex`, `forRange`, `forNonBlank`) | ✅ | ✅ (**lazy `FastExpr::If` short-circuit**) | ✅ (**lazy `FastExpr::If` short-circuit**) | Block-scoped Rhai rewrite + zero-VM `FastExpr::If` fast path |
| Expression scope (`value`, `rowIndex`, `cells`, `cell.recon.*`, `row.recordIndex`, `row.record.cells`) | ✅ | ✅ (lazy `ScopeNeeds::needs_record`) | ✅ (lazy `ScopeNeeds::needs_record`) | `grel.rs` |
| `cross()` cross-project join | ✅ | ✅ | ✅ | `join.rs`, `grel.rs`, `state.rs`, `routes.rs`, `routes/mcp.rs` |
| Jython / Clojure | ✅ *(bundled ext: `jython`; comm. ext: Clojure)* | ✕ | ✕ | Rejected ([`docs/rejected_features.md`](rejected_features.md) #2) |

## 1.8 Reconciliation

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Recon model, candidates, judgments, errors | ✅ *(+ bundled ext: `wikibase` schema/Wikidata recon)* | ✅ | ✅ | `recon.rs` |
| W3C Recon API v0.2 & v1.0-draft query/parse | ◐ | ✅ | ✅ | `recon_client.rs`, `recon_v1.rs` |
| Session-only auth headers & header validation | ◐ (#2015) | ◐ (tab-session only) | ✅ (quota, `Content-Type`, batch limits) | `http_headers.rs`, `routes.rs` |
| Inline cell-level candidate chooser | ✅ | ✅ (`<select>` inside cells) | ○ (API) | `apply_recon_candidate_pick` (`views.rs`, `state.rs`) |
| Reconciliation transport & read-only summary | ✅ *(+ comm. ext: `reconcile-csv` / `csv-reconcile`)* | ◐ (duckdb extensions, CORS-limited by design) | ✅ (`GET /recon`, MCP `get_recon_summary`) | Default-deny egress, zero mutation |
| Embedded reconciliation server | ◐ (#2003; comm. ext: `reconcile-csv`) | ◐ (`recon_service_from_grid` + memoized fuzzy matcher core ready) | ◐ (authenticated routes + `to_json`/`from_json` core ready) | `recon_server.rs`, `routes.rs` |

## 1.9 History: undo/redo & operations

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| Execute, undo, redo & operation families | ✅ | ✅ | ✅ | `history.rs` (zero-clone diff/apply/revert) |
| Persistence across reload/restart | ✅ | ◐ (OPFS JSON / DuckDB-WASM) | ✅ (DuckDB 2.0.1 files) | `storage.rs` |
| History Extract / Apply (scratch validation + rollback) | ✅ | ✅ (`OperationRecipe` `< 512 B`, `expected_past_len` guard) | ✅ (HTTP + MCP `apply_operations`) | Verified (`443fc4b`; fast `parse_proj_grid_fast` 7.7× archive import) |
| Click-to-revert history UI / API | ◐ | ✅ (`revert_history_to`) | ✅ (`/history`, `/history/revert`, MCP `get_history`/`revert_to`) | Transactional rollback on error |
| Named immutable snapshots, time travel & restore | ○ *(linear undo/redo + `.tar.gz` export only; no snapshot ext)* | ○ (WASM unsupported) | ✅ (opt-in `--features differential-snapshots`, HTTP `/snapshots` + MCP `list_snapshots`/`manage_snapshot`, offline-only) | `duckdb_native.rs`, `routes.rs`, `routes/mcp.rs` (zero runtime `INSTALL`) |
| Content-addressed manifests & signed curation envelopes | ○ *(no standard ext)* | ✅ (core pure-Rust, `wasm32`-clean) | ✅ (core pure-Rust) | `bundle_manifest.rs` (Blake2b-256), `stmt_envelope.rs` (Ed25519, `256 KiB` cap) |

## 1.10 Export

All collecting exporters enforce `MAX_EXPORT_OUTPUT_BYTES` (`128 MiB` on `REFINErs.io`, `1 GiB` on `REFINErs srv`, `16 MiB` for templates).

| Capability | OpenRefine 3.10.x | REFINErs.io (`128 MiB`) | REFINErs srv (`1 GiB`) | Implementation / notes |
|---|---|---|---|---|
| CSV / TSV / custom tabular | ✅ | ✅ (streaming SWAR + custom delim, quote-all & LF/CRLF UI) | ✅ (HTTP + MCP) | `csv_exporter.rs`, `export_view.rs` |
| JSON, NDJSON, SQL, HTML, Markdown (`.md`), Quarto (`.qmd`) | ◐ (SQL exporter built in; no `.md`/`.qmd`) | ✅ (single-pass + JSON array / NDJSON UI toggle) | ✅ (HTTP + MCP) | `json/sql/html/markdown_exporter.rs`, `export_view.rs` |
| Templating (minijinja, `16 MiB` cap) | ✅ (OpenRefine syntax incl. `jsonize`, `chomp`, `escape`, `substring`) | ✅ (`jsonize`, `chomp`, `escape(mode?)`, `escape_{html,xml,csv,url}`, `substring`, `to_num`, `to_str`, `role="alert"`) | ✅ (shared allowlisted filters + SWAR streaming example template) | `template_exporter.rs`, `export_view.rs` |
| XLSX (`.xlsx`) | ✅ | ✅ (direct streaming `ZipWriter`, `CappedCursor`) | ✅ (HTTP + MCP) | `xlsx_exporter.rs` (deflate level 3, inline strings) |
| Legacy `.xls` (BIFF8 / OLE2) writer | ✅ | ✅ (pure-Rust CFB v3 + BIFF8, `SST`/`CONTINUE`, `calamine` verified) | ✅ (core `export_xls`) | `xls_exporter.rs` (`cfb = "0.17"`, zero `unsafe`, `wasm32`-clean) |
| ODS (`.ods`) & Project Archive (`.tar.gz`) | ✅ | ✅ (direct GNU tar + `Compression::fast()`) | ✅ (HTTP + MCP) | `ods_exporter.rs`, `archive_exporter.rs` |
| MARC export (ISO 2709, UNIMARC, Aleph sequential) | ○ *(no standard ext)* | ✅ (all 3 streaming `CappedWriter`) | ✅ (HTTP + MCP) | `marc_exporter.rs` (`marcrs`) |
| RDF export (N-Triples, Turtle, RDF/XML, JSON-LD) | ○ *(comm. ext: `RDF Extension` / `rdf-transform`)* | ✅ | ✅ (HTTP + MCP) | `rdf_export.rs` |
| Facets CSV / JSON export | ◐ (#560) | ✅ | ✅ (HTTP + MCP) | `facet_exporter.rs` |
| Parquet & CSV fused DuckDB export | ○ | ✅ (DuckDB-WASM Parquet) | ✅ (`--features parquet` + `COPY (<SELECT>) TO`) | `parquet_io::write_parquet`, `duckdb_native.rs` |
| SVG timeline/scatterplot & GeoJSON export | ◐ *(built-in timeline/scatter; comm. ext: `GEO Extension` / `GeoJSON Export`)* | ✅ (XSS-safe `data:` `<img>` + `.svg`/`.geojson` download) | ✅ (HTTP + MCP) | `export_view.rs`, `svg_charts.rs`, `geo_text_tools.rs` |
| Scatterplot PNG export | ✅ | ○ | ○ | Deferred (`docs/rejected_features.md` §Deferred) |
| Google Sheets direct write-back | ✅ *(core Google Sheets / `gdata`)* | ✕ | ✕ | [`docs/rejected_features.md`](rejected_features.md) #1 |

## 1.11 Project management, PWA & APIs

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv | Implementation / notes |
|---|---|---|---|---|
| OpenRefine-style Home screen & named project management | ✅ (Home Create/Open/Import) | ✅ (Home screen + OPFS JSON + DuckDB rename) | ✅ (DuckDB 2.0.1 files) | `app.rs`, `projects.rs`, `storage.rs` |
| Offline PWA shell & service worker (`sw.js` `v4`, EH-only DuckDB-WASM `34 MB`) | ○ | ✅ (Chrome-verified) | ○ (N/A) | `deploy-pwa.yml` (`64e518c`, `PUBLIC_URL=/REFINErs/`) |
| File System Access API import/export | ○ | ◐ | ○ (N/A) | `fs_access.rs` |
| Authenticated loopback HTTP server | ◐ (JVM HTTP, no auth) | ○ (N/A) | ✅ (Rust + DuckDB 2.0.1, bearer token, `0700` dirs) | `auth.rs`, `main.rs`, `routes.rs` |
| `/mcp` agent server | ○ (no MCP) | ○ (N/A) | ✅ (**103 / 105 tools** w/ `differential-snapshots`) | `routes/mcp.rs` |
| Personal-data protection (session-only pseudonym mappings) | ○ | ✅ | ✅ | `data_protection.rs` (mappings never persisted) |
| Opt-in AI chat (off by default; local loopback `llama.cpp` preferred) | ○ *(comm. exts only)* | ◐ (CORS-limited HTTPS) | ◐ (local loopback + HTTPS allowlist) | `ai_client.rs`, `refiners-srv/src/ai.rs` |
| Domain personas (16 distinct named presets + Custom, incl. Historian / TEI-XML & Data Carpentry) | ○ | ✅ (searchable dynamic type-ahead combobox + inline `CustomPersona` builder) | ○ (N/A) | `PERSONAS` / `PERSONA_CHOICES` (`state.rs`, `e96b69b`) |

## 1.12 Extensions

| Capability | OpenRefine 3.10.x | REFINErs.io | REFINErs srv |
|---|---|---|---|
| Extension mechanism, bundled extensions | ✅ (bundled: `database`, `jython`, `pc-axis`, `wikibase`; comm.: `RDF Extension`/`rdf-transform`, `reconcile-csv`, `VIB-Bits`, `GEO Extension`, `extraCTU`, `RBGKew/String-Transformers`, `D2Refine`, `GOKb`, `Hex Colors`, `Command Palette`) | ○ (out of scope) | ○ (out of scope) |

## 1.13 Analytical pushdown (DuckDB)

| Capability | OpenRefine 3.10.x | REFINErs.io (DuckDB-WASM `1.32.0` / `v1.4.3`) | REFINErs srv (native DuckDB `2.0.1`) | Implementation / notes |
|---|---|---|---|---|
| Revision-keyed table cache & batched loader | ○ | ✅ (`16 MiB` `ReusableBatch`) | ✅ (persistent files, `open_tuned(path, 2, 0)`) | `duckdb/cache.rs`, `storage.rs` |
| Facet/sort pushdown & cached JSON/CSV exports | ○ | ✅ (`grid_rev`-guarded) | ✅ | `text_facet_column_json`, `numeric_facet_column_json`, `sort_page_json`, `json_export_download_cached` |
| Read-only SQL, parameterized queries & limits | ○ *(bundled ext: `database` runs external SQL only)* | ◐ (read-only panel & `sql` console; `sql!` write path) | ✅ (`query_restricted_with_params`, DML-CTE & `SELECT INTO` guard, `256MB` temp cap) | `duckdb_native.rs`, `terminal.rs` |
| DuckDB 2.0.1 `VARIANT`, `NEAREST`, `FETCH FIRST` & `COPY TO` | ○ | ◐ (`VARIANT` & `FETCH FIRST` ✅ in `v1.4.3`; `NEAREST` in `1.33.1-dev136`, held on `1.32.0` due to 1.5–2.5× facet/sort/parquet_read regressions) | ✅ (transactional `load_json_variant`, tokenizer rewrite, fused CSV/Parquet `COPY TO`) | `duckdb_native.rs` |
| Multi-DB hub, PK/FK validation & table-by-table SQL conversion | ○ *(bundled ext: `database` read-only JDBC import)* | ✅ (`db_schema.rs` pure-Rust PK/FK validation, FK inference & 4-dialect DDL/INSERT) | ✅ (`db_hub.rs` + 8 `/api/db/*` HTTP & 8 MCP tools; opt-in `sqlite-conn`/`postgres-conn`/`mysql-conn`) | `db_schema.rs`, `db_hub.rs`, `routes.rs`, `routes/mcp.rs` |
| Read-only SPARQL query translation | ○ *(comm. ext: `RDF Extension` / `rdf-transform`)* | ◐ (core) | ✅ (`/sparql` + MCP `sparql_query`) | `sparql.rs`, `routes.rs` |
| Column profiling endpoint | ○ | ✅ (core/UI) | ✅ (`/profile` + MCP `profile_column`) | `profiling.rs` |
| SQL-driven editing (structured undoable `mass_edit`/`add_column` write-back, 100K-change cap) | ○ | ✅ (live in `SQL` tab) | ◐ | `duckdb/writeback.rs` (`mass_edit_batch_query`, `MAX_WRITEBACK_CHANGES`) |
| VSCode-style bottom console / terminal panel | ○ | ✅ (global collapsible `S/M/L` drawer, `TerminalSync` rev sync, R/W `sql!`, `apply`/`transform`, 1-step `revert`, history) | ○ (API/MCP-first) | `terminal.rs`, `terminal_view.rs`, `app.rs` |
| Parquet read/write & `.duckdb` upload | ◐ (#1929) | ◐ (`.parquet` file picker) | ✅ (`--features parquet` + `/import/duckdb`) | `duckdb/parquet.rs`, `parquet_io.rs` |
| Opt-in snapshot/time-travel (`differential-snapshots`) | ○ *(linear undo/redo + `.tar.gz` only)* | ○ (WASM unsupported) | ✅ (`--features differential-snapshots`, HTTP `/snapshots` + MCP tools, offline-only) | `duckdb_native.rs`, `routes.rs`, `routes/mcp.rs` |

## Beyond Parity [ in REFINErs NOT in OpenRefine ]

| Capability | REFINErs.io | REFINErs srv | OpenRefine 3.10.x *(incl. bundled & comm. exts)* |
|---|---|---|---|
| All 13 alphabetical Common Transforms in column header menu | ✅ (incl. Dashes → ASCII) | ○ (N/A) | 12 of 13 (no Dashes → ASCII) |
| Archival & media metadata (`media_archive.rs`: EAC-CPF, CDX/CDXJ, OpenAlex/IMDb/MusicBrainz/IA) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Authenticated loopback HTTP server (bearer token, `0700` dirs) | ○ (N/A) | ✅ | JVM HTTP only (no auth) |
| Batch filename refinement (`filename_refine.rs`) | ◐ (core ready; UI pending) | ✅ (`/refine/filenames` + MCP) | ○ |
| Bibliographic formats (`bib_formats.rs`: CSL-JSON, EndNote XML, NBIB) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Bibliometric IO & journal usage (`bibliometrics_io.rs`: retraction flags, COUNTER, WoS/Scopus/OpenAlex/Dimensions headers) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Bibliometrics & co-authorship graphs (`bibliometrics.rs`: h/g/i10, Bradford/Lotka/Zipf, GraphML/GEXF) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Blake2b-256 content-addressed bundle manifests (`bundle_manifest.rs`) | ✅ (core, `wasm32`-clean) | ✅ (core) | ○ *(no standard ext; zero network/blockchain required)* |
| "Book style" title case | ✅ | ✅ | Open / ○ *(no standard ext)* |
| Boolean search & multi-condition filter (`bool_search.rs`: `AND`/`OR`/`NOT`/`-`, parens, `col:val`, `blank`/`empty`/`null`/`error`, `= != < <= > >=`, `/regex/`) | ◐ (core ready; UI pending) | ◐ (core ready; route pending) | ○ *(separate facet panels only)* |
| Canonical biblical, classical & CTS citations (`canonical_cites.rs`) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Citation formats & graph metrics (`citation_formats.rs`: MODS XML, citation links, co-citation/coupling) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Collapsible XML tree outline & subtree inspector (`xml_tree.rs`) | ◐ (core ready; UI pending) | ✅ (`/api/xml/*` + MCP `inspect_xml_tree`) | ○ |
| Column profiling UI & API (`profiling.rs`) | ✅ (UI) | ✅ (`/profile` + MCP `profile_column`) | ○ *(no profiling API/MCP)* |
| Contacts & HR (`vcard_hr.rs`: vCard, org-chart, date-overlap) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Dark / Light / System UI theme | ✅ | ○ (N/A) | ○ *(no standard theme ext)* |
| Decompression-bomb & path-traversal archive guards (`.zip`, `.tar.gz`, `.tar.zst`, `.zst`) | ✅ | ✅ | Open issue (#8118) |
| Domain text helpers (`domain_text.rs`) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ *(comm. exts: `VIB-Bits`, `extraCTU`, `D2Refine`, `GOKb`, `Hex Colors`, `Command Palette`)* |
| DuckDB 2.0.1 analytical pushdown (`VARIANT`, `NEAREST`, `FETCH FIRST`, fused `COPY TO`, DML-CTE guard) | ◐ (`VARIANT`/`FETCH FIRST` in `v1.4.3`) | ✅ | ○ *(no DuckDB 2.0 pushdown)* |
| Ed25519-signed statement envelopes (`stmt_envelope.rs`, `256 KiB` cap) | ✅ (core, `wasm32`-clean) | ✅ (core) | ○ *(no standard ext; recipes, recon judgments, peer-review scores)* |
| Exact-match `FastExpr` (incl. `FastExpr::If` lazy short-circuit) + isolated `TransformPreviewBox` + memoized `live_grel_syntax` | ✅ | ✅ | ○ |
| Extended Date/Time Format validation (`edtf.rs`: EDTF) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Genealogy (`gedcom.rs`: GEDCOM) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| General & org ID validators (`identifiers.rs`: DOI, ISBN, ISSN, ISNI, ROR, LEI, email, E.164, affiliation) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ *(bundled ext: `wikibase` handles Wikidata/Q-IDs, not check-digit validation)* |
| Geo & free-text extractors (`geo_text_tools.rs`, `geo_astro.rs`) | ◐ (GeoJSON live; rest core ready) | ✅ (HTTP + MCP) | ○ *(comm. ext: `GEO Extension` / `GeoJSON Export`)* |
| Google Ngrams, Syntactic & GDELT counts (`google_ngrams.rs`, `ngram_formats.rs`) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Inline SVG timeline/scatterplot export (`svg_charts.rs`) | ✅ (live XSS-safe `data:` `<img>` + `.svg`) | ✅ (HTTP + MCP) | ○ *(comm. chart exts only)* |
| MARC field-aware import & streaming export (ISO 2709, UNIMARC, Aleph) | ✅ | ✅ | MARCXML only (#794; no standard ISO 2709/UNIMARC/Aleph ext) |
| Markdown (`.md`) & Quarto (`.qmd`) table export | ✅ | ✅ | ○ |
| `/mcp` agent server (**103 default / 105 w/ `differential-snapshots`**) | ○ (N/A) | ✅ | ○ *(no MCP ext)* |
| Multi-DB schema PK/FK validation, FK candidate inference & table-by-table 4-dialect conversion (`db_schema.rs`, `db_hub.rs`) | ✅ (`db_schema` core) | ✅ (DuckDB + 8 `/api/db/*` HTTP & 8 MCP tools; opt-in `sqlite-conn`/`postgres-conn`/`mysql-conn`) | ○ *(bundled ext: `database` read-only JDBC import only)* |
| Offline spellcheck & vocabulary matching (`vocab_spell.rs`) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ *(comm. ext: `reconcile-csv` / `csv-reconcile`)* |
| Opt-in named immutable snapshots (`differential-snapshots`) | ○ *(WASM unsupported)* | ✅ (`--features differential-snapshots`, HTTP `/snapshots` + MCP, offline-only) | ○ *(no snapshot ext)* |
| ORCID v3.0 offline import & iD validation (`yorc =0.1.0`) | ✅ | ✅ | ○ *(no standard ext)* |
| Pivot, diff & trim-all transforms (`pivot_diff.rs`) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ *(comm. ext: `RBGKew/String-Transformers`)* |
| RDF import across 4 syntaxes (UI + core) & RDF export | ✅ | ✅ | Import: `RdfTripleImporter` NT/N3/TTL/RDFXML/JSONLD (UI #2823); export: comm. ext: `RDF Extension` / `rdf-transform` |
| Read-only SPARQL `SELECT` → DuckDB SQL console/API | ◐ (core) | ✅ | ○ *(comm. ext: `RDF Extension` / `rdf-transform` for RDF workflows)* |
| Scholarly ID validators (`scholar_ids.rs`: OCI, OMID, PMID, arXiv, OpenAlex abstract) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Scientific & tabular formats (`tabular_formats.rs`) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Server logs & LDIF/editions (`domain_logs.rs`, `editions_ldif.rs`) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Session-only PII pseudonymization (`data_protection.rs`) | ✅ | ✅ | ○ *(no standard ext)* |
| SQL dump import with dialect selection | ✅ | ✅ | ○ *(bundled ext: `database` JDBC import; no SQL-dump file parser)* |
| SQL-driven editing (undoable `mass_edit`/`add_column` write-back via DuckDB, 100K-change cap) | ✅ (live in `SQL` tab) | ◐ | ○ *(no standard ext)* |
| Target-aware export caps (`128 MiB` / `1 GiB` / `16 MiB` templates) | ✅ | ✅ | ○ |
| TEI-XML scholarly text import (`tei_xml.rs`) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| Unicode normalization detection, char-substitution palette & `CharPolicy` tables (`unicode_norm.rs`: NFC/NFD/NFKC/NFKD, single vs mixed, paired quotes, 5 presets, TSV/JSON I/O) | ✅ (Profiling `Unicode` badge + **`Unicode & character policy`** palette live) | ◐ (core ready) | One-way `replace-smartquotes` only |
| Unit parsing & conversion (`unit_parse.rs`) | ◐ (core ready; UI pending) | ✅ (HTTP + MCP) | ○ |
| URL hash view permalinks (`url_hash.rs`) | ✅ (live `Copy link` + mount restore) | ○ (N/A) | ○ *(no permalink ext)* |
| VSCode-style bottom console / terminal panel (R/W `sql!`, `apply`/`transform`, 1-step `revert`, read-only `sql`/`grel`, history, collapsible `S/M/L` drawer) | ✅ | ○ (N/A) | ○ *(no standard ext)* |
| Zero-install offline PWA (`sw.js` `v4`, OPFS, EH-only DuckDB-WASM `34 MB`, Home screen + persona selector) | ✅ | ○ | JVM server *(no standard WASM/PWA ext)* |
