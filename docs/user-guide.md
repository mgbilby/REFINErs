# REFINErs User Guide

**Version:** `v0.2.0`

REFINErs is a fast, local-first data-cleaning tool built in Rust. Choose the edition that fits your workflow:

| Edition | What it is | Key traits |
|---|---|---|
| **REFINErs.io** | Hosted static browser PWA (`sw.js` `v4`) | Zero install, offline-capable, OPFS persistence, single-threaded DuckDB-WASM (`34 MB` EH worker), `128 MiB` export cap, CORS-limited external fetch/recon/AI |
| **REFINErs.ui** | Local build of the browser app (`crates/refiners-app`) | Same interface and features as REFINErs.io, built and served locally for development or offline use |
| **REFINErs srv** | Optional native server (`crates/refiners-srv`) | Authenticated loopback-only HTTP + `/mcp` server, persistent DuckDB 2.0.1 files, default-deny egress with DNS pinning, `1 GiB` export cap |

The browser app does not require `REFINErs srv`. When you do run `REFINErs srv`, it binds strictly to `127.0.0.1` and requires a per-process bearer token.

> **Note:** REFINErs is an independent project and is not affiliated with, endorsed by, or sponsored by OpenRefine or ORCID, Inc.

## Contents

1. [Home screen & personas](#home-screen--personas)
2. [Accessibility & keyboard navigation](#accessibility--keyboard-navigation)
3. [Core workflows](#core-workflows)
4. [Profiling & Unicode normalization](#profiling--unicode-normalization)
5. [Bottom console / terminal drawer](#bottom-console--terminal-drawer)
6. [Reconciliation](#reconciliation)
7. [Personal-data protection & opt-in AI](#personal-data-protection--opt-in-ai)
8. [Exporting & sharing](#exporting--sharing)
9. [Projects & persistence](#projects--persistence)
10. [`REFINErs srv` quick reference](#refiners-srv-quick-reference)
11. [Intentionally out of scope](#intentionally-out-of-scope)
12. [See also](#see-also)

---

## Home screen & personas

Opening REFINErs lands on a streamlined Home screen organized around three pillars:

- **Create / Import** — start from a local file or pasted text, or try the optional 5-row demo dataset.
- **Open project** — reopen or rename named local projects persisted in OPFS (JSON by default with a separate history document and facet-label sidecar, or optional DuckDB-WASM storage).
- **Personas** — tailor which of the 19 workspace modules appear.

The **searchable persona type-ahead box** (dynamically sizing its match list as you type, with `ArrowUp`/`ArrowDown`/`Enter`/`Escape` keyboard navigation) includes 16 distinct domain presets plus **Custom** (each preset enables a unique default module set; click **Customize modules** to adjust any module freely):

| Group | Presets |
|---|---|
| **Core** | Librarian, Government, Finance, Researcher, General, Data Engineer |
| **Domain** | Geospatial, Astronomer, Bioinformatics, Ecologist, Social Scientist, Archivist, Historian, Linguist, Healthcare, Logs & Telemetry |
| **Flexible** | Custom (all modules available to toggle individually) |

Click **Create custom persona** to open the inline **`CustomPersona`** builder: name your preset, toggle modules on or off, and save & activate it as a quick-select chip for the current session. Required dependencies are enabled transitively (for example, turning on Data Extension keeps Reconciliation active).

In the **Workspace ▾** menu, the **Presentation** selector is independent of personas:

- **Column-menu** (default for new sessions) — wrapping layout, column header menus, and inline cell editing.
- **Modular** — original fixed-rail layout, plain headers, and read-only cells.

---

## Accessibility & keyboard navigation

REFINErs is designed for comfortable keyboard and screen-reader workflows:

- **Color theme** — switch between **System**, **Light**, and **Dark** in the header (saved in `localStorage` under `refiners.theme`). Light and Dark themes are audited against **WCAG 2.1 A/AA** contrast bars (≥4.5:1 text, ≥3:1 UI controls).
- **Focus rings** — high-visibility `:focus-visible` outlines (`2px solid #1a5fb4`, ≥3:1 non-text contrast) appear across interactive controls.
- **Skip link** — press `Tab` on load to reveal **Skip to main content**, jumping straight to `#main-workspace`.
- **Quiet-control tooltips** — icon-only buttons, star/flag toggles, status indicators, and menu actions carry descriptive tooltips (`title`) and `aria-label` attributes. Status updates and errors announce via `role="status"` and `role="alert"`.

### Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Enter` or `Space` | Activate a focused grid cell for editing (ignored during IME composition) |
| `Enter` *(in cell editor)* | Commit the cell edit |
| `Escape` | Cancel inline cell edit, cancel project rename, close **Find & Replace**, or close open menus |
| `Ctrl+Z` | Undo last operation *(native behavior inside text inputs)* |
| `Ctrl+Shift+Z` or `Ctrl+Y` | Redo *(native behavior inside text inputs)* |
| `Ctrl+S` | Save current session checkpoint to OPFS *(native behavior inside text inputs)* |
| `ArrowUp` / `ArrowDown` *(in Terminal)* | Recall previous/next console command while preserving unsent drafts |

---

## Core workflows

### Importing & appending data

The **Import** tab supports **17 dropdown choices** plus plain-text and multi-file import in `refiners-core`:

| Category | Supported formats |
|---|---|
| **Tabular & structured** | CSV, TSV, JSON, NDJSON / JSON Lines, XML, Fixed-width text, PC-Axis (`.px`), Wikitext table (`.wiki`/`.wikitext`) |
| **Database & columnar** | SQL dump (`.sql` with dialect selection), Parquet (`.parquet` via DuckDB-WASM) |
| **Scholarly & semantic** | RDF (`.ttl`, `.nt`, `.rdf`, `.jsonld`), MARC (`.mrc`, `.marc`, `.marcxml`, `.marcjson`), ORCID v3.0 (`.xml`/`.json`, offline file & iD validation) |
| **Spreadsheets** | `.xlsx`, `.xls`, `.xlsm`, `.xlsb`, `.ods` (with sheet and header options) |
| **Archives** | `.zip`, `.tar.gz`, `.zst`, `.tar.zst` (with path-traversal and decompression-bomb guards; `.xz`, `.lzma`, and `.7z` return explicit guidance) |

- **Preview** parses the source using the same options and budgets without mutating the grid or history.
- **Encoding detection** handles BOMs, `chardetng` auto-detection, and explicit labels for picked files.
- **Replace vs Append** — Replace starts a new history; Append matches incoming columns by name, fills missing columns with `null`, rejects unknown columns, and records one undoable operation.
- Browser imports enforce a **500,000-row** cap in addition to core byte (`256 MiB`), column, and total-cell budgets.

### Facets, search & multi-key sort

- **Facets** — text, numeric (buckets), boolean, judgment, and best-score facets, plus lazy `<details>` facets for blank, duplicates, word, text-length, cell-type, hidden-character, star, and flag. Stack multiple facets (AND-composed), save custom panel names and per-value labels, and run facet-value mass edits.
- **Search** — literal or regular-expression search across all columns or a single column. Default cross-column literal searches use DuckDB when available.
- **Multi-key sort** — add criteria via the **Sort stack:** controls for stable, view-only sorting across Rows or Records mode (Records mode keeps complete records contiguous). Grid pagination offers **50**, **200**, or **1000** rows per page without truncating filtered transforms or exports.

### Common transforms (13)

Available alphabetically from the column header menu, applied to the active view's rows as one undoable operation:

1. **Collapse whitespace**
2. **Dashes → ASCII**
3. **Smart quotes → ASCII**
4. **To date**
5. **To empty string**
6. **To lowercase**
7. **To null (blank out)**
8. **To number**
9. **To text**
10. **To titlecase** *(book style)*
11. **To uppercase**
12. **Trim whitespace**
13. **Unescape HTML entities**

### Find & Replace and cell editing

- **Find & Replace (`ReplacePanel`)** — click **Replace** in the header to open the modal dialog. Choose a single column or **All columns**, toggle **Regex**, **Case-sensitive**, **Whole cell**, **First only**, and **Include errors**, and inspect the live non-mutating preview (up to 12 before/after samples). **Apply** records one undoable `MassEdit` (single column) or `Batch` (multiple columns).
- **Direct cell edit** — click a cell or press `Enter`/`Space` to open the typed editor (`CellEditType` selector). Click **Apply to all identical** to replace every identical value in that column in one undoable step. Clearing a non-empty cell produces `null`.

### GREL transforms & `cross()`

Transform expressions preview before applying and support four error policies: **fail fast** (default), **keep original**, **store error**, and **store blank**. Scope variables include `value`, `rowIndex`, `columnName`, `row`, `row.recordIndex`, `row.record.cells`, `cells.<column>`, and `cell.recon.*`, with lazy `if()` short-circuiting.

`cross()` supports cross-project joins and current-grid **self-joins**:

```text
cross(value, "Authors", "id")[0].cells["name"]   // cross-project join on column "id"
cross(value, "Authors")                          // omit column name (uses key column)
cross(value)                                     // self-join against the current grid
```

See [grel-reference.md](grel-reference.md) for the complete function library.

### Clustering

Nine clustering methods are available in the panel:

- **Key collision:** `fingerprint`, `n-gram fingerprint (n=2)`, `cologne phonetic`, `daitch-mokotoff phonetic`, `beider-morse phonetic`, `metaphone3 phonetic`
- **Nearest neighbor (kNN):** `kNN - Levenshtein`, `kNN - Jaro-Winkler`, `kNN - Sorensen-Dice` *(distance threshold defaults to `0.25`, block size to `6`; both editable)*

Review each cluster, pick a canonical value (defaults to most frequent, ties broken by earliest row), and merge as one undoable `MassEdit`. Display is capped at **50 clusters** per run.

> **`kNN - PPM` is live:** bounded order-6 PPM-C compression distance (`Distance::Ppm`) is available in both the Clustering sidebar (**kNN - PPM**) and the native server (`POST /api/projects/{name}/cluster` with `"distance": "ppm"`).

---

## Profiling & Unicode normalization

Open the **Profiling** panel on the **Transform** tab. It computes lazily when expanded and updates automatically when the grid changes without mutating data.

Columns displayed: `Column`, `Type`, **`Unicode`**, `Null`, `Blank`, `Error`, `Distinct`, `Top values`, and `Numeric`. Rows with nulls, blanks, errors, or mixed Unicode forms are flagged with **`⚠`**.

### The `Unicode` column

Mixed precomposed (`NFC`, e.g., `U+00E9` `é`), decomposed (`NFD`, e.g., `e` + `U+0301`), and compatibility forms (e.g., `ﬁ`, `Ａ`, `²`) break joins, grouping, and sorting even when text looks identical. Hover any badge for exact counts (`non-ASCII`, `NFC-only`, `NFD-only`, `both`, `neither`, `compat-diff`, `non-stream-safe`, `ASCII`).

| Badge | Meaning |
|---|---|
| `Empty` / `ASCII` | No non-blank strings, or pure ASCII (valid in every form) |
| `NFC`, `NFD`, `NFC/NFKC`, `NFC (both)`, `NFD/NFKD` | All non-ASCII cells share one canonical form |
| `NFC (compat)` / `NFD (compat)` | Single canonical form, but contains compatibility characters that change under `NFKC`/`NFKD` |
| `⚠ Mixed (NFC/NFD)` | Column mixes precomposed and decomposed cells |
| `⚠ Mixed (cell-level)` | Individual cells contain unnormalized sequences (valid in neither NFC nor NFD) |
| `⚠ Mixed (NFC/NFD/unnorm)` / `⚠ Mixed (NFC/unnorm)` | Combination of mixed and unnormalized text |

### Normalizing in GREL

Use `normalize()` in the Transform panel or terminal:

```text
value.normalize()          // OpenRefine 3.10+ NFKD + diacritic folding to ASCII
value.normalize("nfc")     // Exact canonical composition (case-insensitive)
value.normalize("nfd")     // Exact canonical decomposition
value.normalize("nfkc")    // Compatibility composition (keeps diacritics)
value.normalize("nfkd")    // Compatibility decomposition (keeps diacritics)
```

Passing an unknown form name raises an evaluation error. Unlike one-argument `value.normalize()`, the two-argument form never strips diacritics.

### Character-substitution palette (core library)

`refiners-core::unicode_norm` also ships pure-Rust, `wasm32`-clean detection and substitution helpers for six typographic families—**Apostrophe**, **Double quote**, **Dash**, **Space** (NBSP, narrow/thin/en/em/ideographic), **Invisible** (ZWSP, ZWNJ, ZWJ, SHY, WJ, BOM), and **Ellipsis** (`...` vs `…`)—plus paired quote styles (`Straight` `"…"`, `CurlyEn` `“…”`, `Guillemet` `«…»`, `LowHigh` `„…“`, and `CornerCjk` `「…」`).

---

## Bottom console / terminal drawer

A collapsible, VSCode-style **Terminal** drawer sits at the bottom of the workspace (persona-gated under the SQL module). Toggle drawer height between **`S`** (`140px`), **`M`** (`260px`), and **`L`** (`440px`), click quick-command chips (`columns`, `load`, `revert`, `help`, `clear`), or step through up to **100** history entries with `ArrowUp`/`ArrowDown`.

| Command | Behavior |
|---|---|
| `load` | Load the current grid into DuckDB table `grid` |
| `sql <query>` | Run a read-only SQL query against `grid` |
| `sql! <stmt>` | Run a guarded single-statement write against `grid` (`UPDATE`, `DELETE`, `INSERT`, `ALTER`, or `CREATE OR REPLACE TABLE grid`) via unload → execute → reload with real column names |
| `grel <col> <expr>` *(or `grel <expr>`)* | Non-mutating GREL preview (up to 5 results) |
| `apply <col> <expr>` *(alias: `transform`)* | Mutate a column with GREL using `OnError::KeepOriginal` |
| `revert` | Restore the **1-step** snapshot saved before the last terminal write (`sql!` or `apply`/`transform`) |
| `columns` | List column names and their DuckDB mapping |
| `help` / `clear` | Show command reference or clear scrollback |

> **Guards & history:** `sql!` rejects multiple statements, dollar/escape quotes (`$$`, `E'...'`), external URI schemes, and external reader functions, and aborts cleanly on errors or budget limits. Terminal `revert` is a 1-step console snapshot separate from the main Undo/Redo stack. The standalone **SQL** panel remains strictly read-only (`refine_sql` / `refine_sql_named`).

---

## Reconciliation

1. Enter a reconciliation service URL and fetch its manifest (CORS rules apply in the browser; redirects are rejected).
2. Negotiate **Auto**, **0.2**, or **1.0-draft** protocol shapes, with optional type and candidate limits.
3. Reconcile a column and judge results as **Match**, **New**, **Error**, or **Discard** individually, in bulk, or across a column.
4. Use the **inline cell-level chooser** (`<select>` inside reconciled cells) to pick a candidate by name and score or reset it to `— unjudged —`.
5. Extend matched entities with properties from the service.

Custom auth headers stay in tab memory only and are excluded from checkpoints, history, and HTTP caches.

- **Local-grid matching:** `refiners-core::recon_server` provides `recon_service_from_grid` and memoized fuzzy `match_grid_col_to_service` for matching against another grid without an external service (core library).
- **Embedded server (`REFINErs srv`):** register entities with `PUT /api/recon/services/{id}`, then query `/recon/{service}`, `/suggest/entity`, and `/extend`.

---

## Personal-data protection & opt-in AI

- **Data protection** supports redaction, masking, date generalization (year/month), random strings/numbers, column shuffling, consistent session-only pseudonyms, and small-group suppression—all as one undoable operation, with an optional confirmation to clear history permanently afterward. Pseudonym mappings are never written to checkpoints or exports. These tools reduce disclosure risk but do **not** guarantee anonymity.
- **AI chat** is **off by default** and suggestions-only (it never mutates the grid or runs MCP tools). Prefer a local loopback OpenAI-compatible endpoint (e.g. `http://127.0.0.1:8081`). Remote AI requires HTTPS, an exact allowed host, and explicit risk acceptance. Only messages visible in the chat are sent; API keys are session-only (**Forget key** clears them).

---

## Exporting & sharing

Use the header **Export ▾** dropdown for one-click downloads (CSV, TSV, HTML, XLSX, ODS, SQL, JSON, Project archive) or open the **Export** tab for previews, options, and all **17 formats**:

| Family | Formats & options |
|---|---|
| **Tabular & text** | CSV, TSV *(custom delimiter: comma, tab, semicolon, pipe, or custom; quote-all; **LF / CRLF** line endings; formula neutralization on by default)*, HTML, Markdown (`.md`), Quarto (`.qmd`), SQL |
| **JSON & templates** | JSON *(array or **NDJSON** toggle)*, minijinja **Template** *(saved templates persist in OPFS `export_templates.json`)* |
| **Spreadsheets** | Streaming **XLSX** (deflate level 3, inline strings), **ODS**; pure-Rust legacy **BIFF8 `.xls`** writer available in `refiners-export` |
| **Archives & library** | Project archive (`.tar.gz`, always full grid + history), **MARC** (ISO 2709, UNIMARC, Aleph sequential — streaming), **RDF** (N-Triples, Turtle, RDF/XML, JSON-LD) |
| **Facets** | Facets CSV, Facets JSON (with custom value labels applied) |
| **DuckDB-accelerated** | `COPY TO` CSV/TSV, JSON/NDJSON (with optional compression), and **Parquet** (column-chunk codec such as snappy) when the engine is loaded |
| **Charts & Geo** | Inline **SVG** timeline & scatterplot charts (XSS-safe `data:` `<img>` preview up to `2 MiB`, `.svg` download) and **GeoJSON** (pick lat/lon and property columns, `.geojson` download) |

**Scoped exports:** exports include all rows by default. When a filter or sort is active, enable **Export only filtered/sorted rows** to export the complete view order across every page (Records mode keeps records contiguous). Project archives always export all rows and full history.

**Template filters** (minijinja): `escape` / `e`, `escape_html`, `escape_xml`, `escape_csv`, `escape_url`, `safe`, `jsonize`, `chomp`, `substring`, `to_num`, `to_str`.

**URL-hash permalinks (`Copy link`):** click **Copy link** in the header to write your current view state (tab, facet column, filters, sort, persona) to the URL `#` fragment and copy it to the clipboard. Opening that link restores the view state automatically.

### Export output size caps

| Target | Cap |
|---|---|
| **REFINErs.io / REFINErs.ui** (`wasm32`) | **`128 MiB`** |
| **REFINErs srv** (native) | **`1 GiB`** |
| **Templates** (both targets) | **`16 MiB`** rendered output (`64 KiB` template source) |

---

## Projects & persistence

- **OPFS JSON (default)** — named projects store grid data, history, and facet-label sidecars locally in the browser's Origin Private File System.
- **DuckDB-WASM (optional)** — stores full-fidelity cells, reconciliation/extension metadata, and history in a transactional DuckDB file (note: browser uses DuckDB-WASM `v1.4.3`; native `refiners-srv` runs DuckDB `2.0.1`).
- **History Extract / Apply** — **Extract** emits archive-shaped history JSON (`past` and `future`). **Apply** executes only the `past` branch after a scratch apply/revert base-state check; any error rolls back cleanly. Review extracted JSON before sharing, as it may contain old cell values.
- **Quota & memory bars** — visible in the UI (reserved linear WASM memory is not live heap usage).

---

## `REFINErs srv` quick reference

Start the optional loopback-only server:

```sh
cargo run -p refiners-srv -- --data-dir ./refiners-data
```

It prints a random session token on startup. Send it with `Authorization: Bearer <token>` (or `X-Refine-Token`). Requests undergo `Host`, `Origin`, and `Fetch-Site` validation, and data directories use `0700` permissions.

### CLI flags

| Flag | Description |
|---|---|
| `--port PORT` | Loopback port on `127.0.0.1` (default `3333`) |
| `--data-dir PATH` | Persistent DuckDB 2.0.1 project directory (default `./refiners-data`; env: `REFINERS_DATA_DIR`, legacy `REFINED_DATA_DIR`) |
| `--ephemeral` | Use memory-only projects instead of persistent storage |
| `--db-dir DIR` | Canonical directory enabling `/api/db/*` and MCP `db_*` local DuckDB file operations |
| `--allow-host EXACT_HOST` | Add an exact host to the default-deny egress allowlist (repeatable) |
| `--local-ai LOOPBACK_URL` | Enable preferred local OpenAI-compatible AI (e.g. `http://127.0.0.1:8081`) |
| `--remote-ai HTTPS_URL --accept-remote-ai-risk` | Enable cautionary remote AI (also requires `--allow-host EXACT_HOST`) |

Optional AI API keys are read from `REFINERS_LOCAL_AI_API_KEY` and `REFINERS_REMOTE_AI_API_KEY` (legacy `REFINED_*` fallbacks).

### Opt-in Cargo features

| Feature | Effect |
|---|---|
| `duckdb-native` *(default)* | Persistent DuckDB 2.0.1 storage, read-only SQL (`256MB` temp cap, DML-CTE & `SELECT INTO` guard) |
| `parquet` | Native Parquet read/write support |
| `differential-snapshots` | Named immutable snapshots & time-travel restore via `/snapshots` and MCP (offline-only) |
| `sqlite-conn` | Optional read-only SQLite connector in `db_hub` |
| `postgres-conn` | Optional read-only PostgreSQL connector in `db_hub` |
| `mysql-conn` | Optional read-only MySQL/MariaDB connector in `db_hub` |

Example with optional features:

```sh
cargo run -p refiners-srv --features "differential-snapshots sqlite-conn" -- --data-dir ./refiners-data --db-dir ./dbs
```

### MCP & HTTP surface

- **MCP (`POST /mcp`):** JSON-RPC 2.0, protocol version `2025-03-26`, exposing **103 tools by default** and **105 tools with `--features differential-snapshots`**. Shares the exact same auth, quotas, persistence, and egress rules as HTTP.
- **Core HTTP routes:** `/api/health`, `/api/projects`, `/api/projects/{name}/grid`, `/import/csv`, `/import/duckdb`, `/operations`, `/replace`, `/preview`, `/facets`, `/cluster`, `/history`, `/history/revert`, `/checkpoints`, `/undo`, `/redo`, `/duckdb/query`, `/sparql`, `/profile`, `/protect`, `/protection/pseudonymize`, `/fetch`, `/ai/chat`, and `/recon/*`.
- **Database hub (`--db-dir`):** 8 HTTP routes (`/api/db/backends`, `/tables`, `/read`, `/write`, `/keys`, `/convert`, `/schema/validate`, `/schema/infer-fk`) and 8 matching MCP tools (`db_list_backends`, `db_list_tables`, `db_read_table`, `db_write_table`, `db_introspect_keys`, `db_export_table_sql`, `db_validate_schema`, `db_infer_fk`).

---

## Intentionally out of scope

The following are deliberately excluded (see [rejected_features.md](rejected_features.md) for rationale):

- **Google OAuth & direct Google Sheets API** — export/import local `.xlsx`, `.ods`, `.csv`, or `.tsv` files instead.
- **Jython & Clojure scripting** — REFINErs standardizes on pure-Rust GREL.
- **JVM / JDBC runtime & OpenRefine extension plugins** — no dynamic plugin loader or JVM dependency.
- **Cloud warehouses & object stores** — S3/R2/MinIO, Azure Blob, GCS, BigQuery, Snowflake, Databricks, Spark, Iceberg, Salesforce, and similar direct cloud integrations are excluded.

---

## See also

- [Parity matrix](parity.md)
- [GREL function reference](grel-reference.md)
- [Intentionally excluded & deferred features](rejected_features.md)
- [Browser app build & PWA notes](../crates/refiners-app/README.md)
- [Benchmark tooling](../scripts/README.md)
