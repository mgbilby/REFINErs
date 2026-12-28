# REFINErs User Guide

REFINErs is a Rust data-cleaning application with two complementary front ends:

- **Browser app (`refiners-app`)**: a Dioxus/WASM UI with OPFS projects, DuckDB-WASM
  analytics, reconciliation, data protection, and opt-in AI chat.
- **Native server (`refiners-srv`)**: an optional loopback-only HTTP/MCP server with
  authenticated project APIs, persistent DuckDB 2.0.1 storage, and opt-in AI.

The browser app does not require the native server. The native server is not a public
application server: it refuses non-loopback binds and requires a per-process bearer token.

## Contents

1. [Browser panels](#browser-panels)
2. [Importing and appending data](#importing-and-appending-data)
3. [Facets, search, and sorting](#facets-search-and-sorting)
4. [Transforms, columns, and clustering](#transforms-columns-and-clustering)
5. [Reconciliation](#reconciliation)
6. [Personal-data protection](#personal-data-protection)
7. [DuckDB SQL and the terminal](#duckdb-sql-and-the-terminal)
8. [Exporting](#exporting)
9. [Projects and persistence](#projects-and-persistence)
10. [Opt-in AI chat](#opt-in-ai-chat)
11. [Native HTTP and MCP](#native-http-and-mcp)
12. [Progress, limits, and known boundaries](#progress-limits-and-known-boundaries)

## Browser panels

Build and serve the app as described in [../crates/refiners-app/README.md](../crates/refiners-app/README.md).
The grid and header remain visible while the persona/module controls show or hide these
19 modules:

| Module | Purpose |
|---|---|
| Import | Preview, replace, or append CSV/TSV/JSON/XML/MARC sources with format-specific options |
| Facets | Text, boolean, numeric, judgment, and best-score inspection; filtering, labels, and facet-value mass edit |
| Profiling | Null, blank, error, distinct, top-value, numeric, and inferred-type summaries |
| Transform (GREL) | Preview and apply expression-driven transforms with on-error policies |
| Column operations | Add, remove, move, bulk-rename, and clean column names |
| Data protection | Redact, mask, generalize, randomize, shuffle, pseudonymize, and suppress small groups |
| AI chat | Off-by-default, suggestions-only local or cautioned remote chat |
| Clustering | Key-collision and nearest-neighbor groups with undoable merges |
| Search | Cross-column literal or regular-expression search with capped results |
| SQL (read-only) | One SELECT/WITH/EXPLAIN/DESCRIBE statement over the analytical copy |
| Reconciliation | Versioned service manifests, queries, candidates, and judgments |
| Data extension | Add properties from matched reconciliation entities |
| Fetch URLs | Evaluate URLs per row and add fetched text as an undoable column |
| Row sampling | Sample the current grid or a CSV/TSV/Parquet source |
| Export | Seventeen grid, facet, RDF, MARC, spreadsheet, and archive output choices |
| Projects | Named JSON/DuckDB checkpoints, OPFS/file loading, quotas, and history clearing |
| Show the code | Recent operation JSON, latest expression, and history Extract/Apply |
| DuckDB Acceleration | Host-defined proof orchestration and engine status |
| Milestone demo | Headless workflow demo and the SQL/GREL terminal |

Six named personas plus Custom provide module presets. Module overrides and view settings
are stored in app settings. Unknown module IDs fail open so a settings mismatch does not
hide the whole UI. Required modules are added transitively: for example, Data Extension
also shows Reconciliation, and turning off the raw Reconciliation toggle does not hide a
module that still requires it. Required checkboxes are disabled while the requirement is
active; their tooltips distinguish the stored/direct value from resolved visibility.
Settings mutations queue through one writer in event order. Mount restoration is per key,
so a newer choice in one setting neither gets overwritten nor blocks unrelated saved settings
from loading.

Expressed as roles, the presets are:

- **Librarian** — cataloging and metadata curator: MARC imports, authority
  reconciliation, duplicate clustering, and SQL.
- **Government** — public-sector data steward: clean and protect public data with a
  visible operation trail (Show the code).
- **Finance** — financial records analyst: the focused core of clean, transform,
  protect, and export.
- **Researcher** — academic researcher: reconcile, enrich, and sample datasets from
  web sources.
- **General** — general data curator: the full familiar toolset plus SQL, Show the
  code, and the milestone demo.
- **Data Engineer** — data engineer: the full pipeline with SQL, DuckDB acceleration,
  URL fetching, and row sampling.
- **Custom** — your own mix: every module available, toggle individually.

The **Presentation** selector is independent of personas and module gates. **Column-menu**
provides the wrapping layout, column menus, and direct cell inputs; **Modular** retains the
original fixed-rail layout, plain headers, and read-only cells. New sessions default to
Column-menu; existing settings without a presentation key retain Modular.

## Importing and appending data

The browser Import panel accepts:

- CSV and TSV with first-row, no-header, or selected 1-based header-row modes, skipped
  data rows, optional number inference, and selectable file encoding;
- JSON and NDJSON / JSON Lines with a record path written as a JSON array of object-key
  segments, configurable flattening depth, and optional string trimming. Segments are not
  split on `/`, so keys containing slashes remain addressable;
- XML with a record element name or `/`-joined path from the root, optional string
  trimming, and optional number inference;
- RDF / Turtle (`.ttl`), whitespace-aligned fixed-width text, and SQL dumps (`CREATE TABLE`
  / `INSERT ... VALUES ...`);
- MARC ISO 2709, MARCXML, and MARCJSON from picked file bytes, including encoding,
  repeated-value separator, and damaged-record options.

**Preview** parses the complete current source with the same configured parser and normal
budgets used by Replace and Append, then shows the first eight rows, the total row count,
and any encoding note or error. It never changes the grid or history. Changing the source,
format, encoding, or an option clears the snapshot. Editing the textarea also clears the
picked file's name and raw bytes, so a subsequent action cannot accidentally reuse the old
file. Picked CSV/TSV files use their raw bytes for encoding-aware decoding; pasted text is
already decoded and ignores the encoding selector.

Default large CSV/TSV/JSON inputs can use DuckDB when it is available, with engine type
inference. A preview attempt—including a failed preview—or options that require core
semantics force the Rust importer so Preview, Replace, and Append share the configured
behavior. Binary spreadsheet (`.xlsx`, `.xls`, `.xlsm`, `.xlsb`, `.ods`, with sheet/header
options), archive (`.zip`, `.tar.gz`), and MARC (`.mrc`, `.marc`, `.marcxml`, `.marcjson`)
files read the picked file's raw bytes directly via `refiners-core`. The **core library**
additionally implements plain-text, multi-file, and non-Turtle RDF (N-Triples, RDF/XML,
JSON-LD) importers; library support does not imply that every importer is wired into this
browser panel or the native CSV API.

**Import (replaces grid)** starts a new history. **Append buffer rows** uses the same
current source and options, matches incoming columns by name, fills missing values with
null, rejects unknown columns, preserves existing history, and records one undoable append
operation. The browser import budget is 500,000 rows, in addition to the core byte, column,
and total-cell budgets.

## Facets, search, and sorting

The Facets panel shows the selected column's text values, boolean counts, numeric statistics
and histogram. Reconciliation actions add judgment and best-score facets. A custom panel
name and per-value display labels can be saved with a project. Choosing **filter** beside a
text value restricts the grid without changing the project grid or original row identity.
In Rows mode this selects the matching rows. In Records mode a match on any row selects
that row's complete record, including its head and continuation siblings. Choosing **edit**
opens a GREL mass-edit form over the same selected rows; the result is one undoable
operation. Filtering and facet-value transforms include the entire rendered group, so
values such as Number(1) and String("1") are not split by their first matching type. Nulls
remain excluded from the empty-string group.

In Column-menu presentation, column headers offer text facet, transform, ascending/descending
sort, and clear-sort actions. Sorting is view-only and uses original grid-row indices. Rows
mode sorts rows independently. Records mode stable-sorts whole records by their first row,
preserves within-record order, and keeps every record contiguous. Switching Rows↔Records
resets pagination and clears the transform-preview snapshot while retaining filter and sort
settings, which are reinterpreted under the new mode. The grid renders one row-bounded page
at a time with 50, 200, or 1000 rows per page, so a page can split a record; pagination never
truncates filtered transforms or exports. Direct cell inputs commit on change, record one
undoable operation, and produce string values. Clearing a non-empty cell produces null;
numeric/date type inference is not performed, and unchanged values record no history.
Modular presentation keeps cells read-only.

The core also provides blank, duplicates, word, text-length, cell-type, hidden-character,
star, and flag facet engines. Not every engine has a separate browser panel control.

Search covers all columns or a selected column in literal or regex mode (the browser panel uses the core search engine for column-scoped or regex queries and the DuckDB engine path when enabled for default cross-column literal searches). Rendering is
capped; the cap is not a claim that no further matches exist.

Stable multi-key sorting is implemented in `refiners-core::sort`: `sorted_row_indices` and
`sort_rows` are the explicit flat-row APIs, while `sorted_grid_row_indices` and `sort_grid`
are mode-aware and preserve complete records in Records mode. Comparison includes
type-aware ordering and explicit null handling. The browser exposes single-key, view-only
ascending/descending sorting through the Column-menu layout; it does not permanently
reorder the project grid. Multi-key sorting remains a library capability.

## Transforms, columns, and clustering

The Transform panel supports preview before apply and four error policies: fail fast
(the default, aborting the whole transform on the first failing cell), keep original,
store error, and store blank. Expression scope variables are `value`, `rowIndex`,
`columnName`, `row`, and `cells.<column>`. Apply records one undoable history entry for
the whole transform. When a text-facet filter is active, Preview and Apply use the matching
original rows in Rows mode and the complete matching records in Records mode; Apply still
records one ordinary undoable mass edit. Common transforms also use the active view's rows,
leaving hidden rows unchanged. Expression-driven column addition uses the same history
model. See [grel-reference.md](grel-reference.md) for the registered function library and
documented deviations.

Column operations include expression-based add, remove, move, bulk rename, and clean/
deduplicate names. Column insertions, removals, moves, shuffles, fetch-URL additions, and
data extension reset filter/sort state rather than risking stale column indices. Split/join,
fill/blank down, transpose, star/flag, reconciliation, and
protection operations are available in the core history model; the panel exposes the
workflows described in this guide rather than every possible core operation.

Clustering supports fingerprint, n-gram fingerprint, Cologne, Daitch-Mokotoff, Beider-Morse,
Metaphone3, and blocked nearest-neighbor distances. Review each group and choose a canonical
value before merging (the radios default to the most frequent variant, ties broken by
earliest row). Merges are undoable. kNN links similar values within blocks: the distance
threshold defaults to 0.25 and the block size to 6, both overridable in the panel, and kNN
can still be expensive within large blocks. The fingerprint keyer accepts a custom token
separator.

## Reconciliation

1. Enter a service URL and fetch its manifest.
2. Use **Auto**, **0.2**, or **1.0-draft** negotiation as appropriate.
3. Reconcile a column with optional type and candidate-limit settings.
4. Review candidates and apply Match, New, Error, or Discard judgments individually,
   in bulk, or across a column.
5. Extend matched entities with service-defined properties.

The client supports v0.2 and the 1.0-draft JSON query/response shapes, manifest
authentication metadata, suggest endpoints, and bounded session-only custom headers.
`Accept` and `Content-Type` are managed by the selected operation. Headers remain in tab
memory, are excluded from checkpoints/history/HTTP cache, and are not forwarded across
redirects; redirect responses are rejected. Browser CORS rules still apply.

Authentication metadata describes a service; it does not automatically obtain credentials.
Enter only the minimum necessary session header values and do not paste credentials into
shared projects or chat.

The native server also embeds a reconciliation service. Register a service through
`PUT /api/recon/services/{id}`, then use `/recon/{service}`, `/suggest/entity`, and
`/extend`. It serves registered entities; it is not automatically a Wikidata-scale public
reconciliation service.

## Personal-data protection

Data protection supports redaction, masking, date generalization to year/month, random
strings and numbers, column shuffling, consistent pseudonyms, and small-group suppression.
Browser application is one undoable operation. An optional confirmation permanently clears
undo/redo history after applying.

Pseudonym mappings contain sensitive original values. In the browser they exist only in
the current tab, are cleared when the grid is replaced, and are excluded from checkpoints
and exports. Reusing pseudonyms after closing or replacing the tab is therefore not
possible unless the mapping is rebuilt externally. Native pseudonym mappings are likewise
session-scoped.

These features reduce disclosure risk; they do **not** guarantee anonymity. History,
exports, quasi-identifiers, linkage, inference, small groups, and differencing attacks can
retain or reveal original information. Clear history before sharing when appropriate and
review the exported artifact separately.

## DuckDB SQL and the terminal

The SQL panel runs one read-only statement against `refine_sql` or the friendlier
`refine_sql_named` view. Text columns are `c0`, `c1`, … with numeric shadows such as
`c0__num`; the named view uses real column names. Results are capped. Writes and
schema-qualified table names are rejected. Clean data with undoable GREL/grid operations,
not by mutating the analytical copy.

The Milestone demo contains a terminal with:

```text
load
sql SELECT dept, AVG(salary) FROM grid GROUP BY dept
grel name value.trim()
columns
help
clear
```

Terminal SQL uses table `grid`; GREL previews never mutate the grid. Separately, the DuckDB
module re-exports structured write-back helpers for module-generated replace-literal and
trim/lower/upper mass edits, add-column operations, and batched mass edits. They validate
result rows and return core operations for the caller to execute, with a 100K-change cap and
documented type-fidelity limits. They do not make the SQL panel arbitrary or mutable, and a
general browser write-back workflow is not currently exposed.

DuckDB SQL generation, structured write-back planning, and proof orchestration have host
tests. Chrome 159 browser smoke also verified dynamic vendor loading, read-only SQL,
numeric facets, configured and default engine imports, and DuckDB project round-trips;
other browsers and the owner's release pass remain compatibility gates.

Row sampling runs the current grid or an uploaded CSV/TSV/Parquet file through the DuckDB
engine. Grid samples keep numbers via the analytics schema; booleans, dates, and error
cells come back as plain strings, and reconciliation data is not carried. File samples are
read with `read_csv`/`read_parquet` after OPFS upload and VFS registration.

The DuckDB Acceleration panel is an optional proof orchestrator: each step compares a
pushdown result against `refiners-core`, and when the vendored DuckDB bundle is unavailable
the step reports unavailable instead of passing.

## Exporting

The browser Export panel offers CSV, TSV, HTML, Markdown, Quarto, SQL, JSON, minijinja
Template, XLSX, ODS, project archive, three MARC variants, facet CSV, facet JSON, and RDF
(17 choices in UI order). RDF supports
N-Triples, Turtle, RDF/XML, and JSON-LD with configurable prefixes. Project archives carry
grid and history data; facet exports cover text, numeric, judgment, and best-score results.

Exports include **all rows by default**. When a filter or sort is active, **Export only
filtered/sorted rows** uses the complete view in its displayed order across every page, not
just the visible page. In Records mode the scoped view uses the same complete-record
filtering and stable whole-record ordering as the grid, keeping each record's rows
contiguous. An empty view exports zero data rows. This scope reaches the canonical row
exporters, RDF and facet summaries, and accelerated DuckDB CSV/JSON/Parquet downloads.
Facet value labels still apply. **Project archives are the exception:** they always include
all rows and full history, and the scoped checkbox is disabled for that format so grid
indices and history cannot diverge. DuckDB download queries use `ORDER BY rowid` to preserve
the loader's grid/view insertion order; that SQL is host-tested but still needs real-engine
browser verification.

Preview, copy, size estimates, and downloads depend on the format. Binary formats do not
have a text preview. Formula neutralization is enabled by default for CSV/TSV and can be
explicitly disabled where offered. Parquet SQL generation exists in the DuckDB module but
is not a general browser download choice in the 17-format selector.

DuckDB-accelerated downloads load the grid into the engine and export with COPY TO: CSV
writes a header row with the chosen delimiter, JSON emits row objects keyed by column name
in ndjson or array layout, whole-file compression applies to CSV/JSON, and Parquet uses the
chosen column-chunk codec (MIME application/vnd.apache.parquet, no codec suffix in the file
name). Accelerated JSON output is engine-shaped, not OpenRefine's export shape — use the
canonical JSON exporter when parity matters.

MARC exports rebuild one record per row from MARC-shaped columns: a three-digit tag before
010 is a control field, NNN$x a data subfield, other columns are skipped, and the leader
and indicators are synthesized (not stored in the grid); Aleph sequential additionally
needs a 001 column with one to nine digits per row. RDF exports use the key column's cell
text as subjects under the subject prefix (blank keys become blank nodes), column names as
predicates under the predicate prefix, and plain string literals as objects; empty prefixes
fall back to the example.org defaults.

## Projects and persistence

The conservative browser default is **JSON**. Named JSON projects store grid data and a
separate history document in OPFS; loading restores valid history instead of inherently
resetting it. Invalid or absent history is reported and falls back safely. Facet labels
have a sidecar. Project archives provide a portable grid/history package.

Within the header (and available regardless of the Show the code panel toggle), **Extract** pretty-prints the same archive-shaped history
JSON used by checkpoints, including both undo and redo branches. **Apply** parses that JSON
and executes only its `past` operations on the current grid, appending them to existing
history; it does not apply the JSON `future` branch. Before each operation is accepted, a
scratch apply/revert round trip must restore the exact current grid. This rejects captured
prior state from a different source project instead of letting Undo restore source-old values
over target data. Any parse, validation, or execution error restores the original grid and
both existing history branches. Extracted operations can contain old cell values and
reconciliation data, so review them before sharing.

The optional **DuckDB** browser format uses DuckDB-WASM (v1.4.3) and stores full-fidelity cells, recon/data-extension
metadata, project metadata, and history in a transactional DuckDB file (the optional native
`refiners-srv` server runs DuckDB 2.0.1, so dialect details may differ slightly between browser
and native queries). It is an opt-in
path, not a dual-write. Chrome 159 save, overwrite, reload, and load passed on both EH and
COOP/COEP origins using native OPFS saves with checkpoint/flush and a read-only VFS load
fallback. Other browsers remain a compatibility gate; use JSON checkpoints if DuckDB
storage is unavailable. DuckDB projects cannot yet be renamed in the panel.

The header's **Save checkpoint** writes the current-session OPFS JSON grid/history pair.
File System Access grid-only import/export and project-archive import are separate flows;
a grid-only file load reports that history is reset. Quota and reserved WASM memory bars
are visible in the UI. Reserved linear memory is not live heap usage.

Native projects default to one DuckDB 2.0.1 file per project under `./refiners-data`.
Mutations are write-through and transactional, history/checkpoints survive restart, and
`POST /api/projects/{name}/checkpoints` checkpoints persistent storage. Use `--data-dir`
or `REFINERS_DATA_DIR` (legacy fallback: `REFINED_DATA_DIR`) to change the directory, or
`--ephemeral` for memory-only projects.
Native SQL is read-only; persistent DuckDB storage does not imply arbitrary SQL write-back.

Native `POST /api/projects/{name}/operations` and the MCP `apply_operations` tool accept
archive-shaped history and execute only its `past` branch. Each operation must pass a
scratch apply/revert base-state check against the current grid. A validation or execution
failure leaves the original grid and both existing history branches unchanged.

## Opt-in AI chat

Browser AI is **off by default** and the panel is a chat client, not an MCP server.

- **Local (preferred):** explicitly enable the tab, select Local, and enter a loopback
  OpenAI-compatible llama.cpp base URL such as `http://127.0.0.1:8081`. The client appends
  `/v1/chat/completions` when needed. CORS applies.
- **Remote (cautionary):** requires HTTPS, an exact allowed host, and explicit acceptance
  that the provider may retain or review prompts. Remote AI is never the default.

Only messages visible in the chat are sent. REFINErs does not attach the grid, pseudonym
mappings, checkpoints, or ambient browser credentials. Requests omit credentials and
referrers, use `no-store`, and reject redirects. API keys are session-only and can be
forgotten with **Forget key**. Input/output sizes and message counts are capped.

Replies are text suggestions only; they never execute operations automatically. Do not
paste personal data, credentials, or sensitive mappings into either local or remote chat.

## Native HTTP and MCP

Start the loopback server with default persistent storage:

```sh
cargo run -p refiners-srv -- --data-dir ./refiners-data
```

It prints a random session token. Keep it private and supply it as
`Authorization: Bearer <token>` (or `X-Refine-Token`). Requests also undergo Host, Origin,
and Fetch-Site validation. The server binds only to `127.0.0.1`; do not expose it through
a public listener, tunnel, or reverse proxy.

Main routes include:

- `/api/health`, `/api/projects`, and `/api/projects/{name}/grid`;
- `/api/projects/{name}/import/csv`, `/operations`, `/history`, `/status`,
  `/checkpoints`, `/undo`, and `/redo` (all under the same project path);
- `/api/projects/{name}/duckdb/query` for read-only analytical queries;
- `/api/projects/{name}/protect` and `/api/projects/{name}/protection/pseudonymize`;
- `/api/fetch` under the default-deny exact-host egress policy;
- `/api/ai/chat` when AI was explicitly configured;
- reconciliation registration and service routes described above.

`POST /mcp` implements JSON-RPC 2.0 MCP method `initialize`, `ping`, `tools/list`, and
`tools/call` using protocol version `2025-03-26`. Tools cover project listing/loading/
creation, CSV import, GREL transforms, search, operation application, undo/redo, protection,
pseudonymization, URL fetch, AI chat, and read-only DuckDB queries when the native feature
is enabled. MCP uses the same authentication, quotas, persistence, and egress policies as
the HTTP routes. Browser chat does not expose these tools.

Native AI is also off by default. Preferred local opt-in:

```sh
cargo run -p refiners-srv -- --local-ai http://127.0.0.1:8081
```

Remote native AI requires all three of an HTTPS endpoint, `--allow-host EXACT_HOST`, and
`--accept-remote-ai-risk` together with `--remote-ai HTTPS_URL`. Optional provider keys
are read from `REFINERS_LOCAL_AI_API_KEY` and `REFINERS_REMOTE_AI_API_KEY` (legacy
fallbacks: `REFINED_LOCAL_AI_API_KEY` and `REFINED_REMOTE_AI_API_KEY`); do not commit or
log them. Local configuration is preferred when both are present.

## Progress, limits, and known boundaries

Import/file workflows can show progress, elapsed time, and an ETA; core import APIs expose
progress callbacks for supported paths. This is not a universal progress/cancellation
framework: synchronous CPU work may update the bar only when the handler yields, and most
transform/cluster/reconciliation operations do not yet support cancellation. Native
checkpoints protect completed project state; they are not streaming intermediate results
for every long operation.

Other explicit boundaries:

- Host tests cannot prove browser VFS, OPFS, service-worker, or cross-origin behavior.
  Chrome 159 development smoke covered dynamic DuckDB loading, read-only SQL, native OPFS
  persistence on EH and COOP/COEP origins, true server-stopped offline behavior, and CORS;
  other browsers and remote services remain release-matrix gates.
- Presentation modes, grid filtering/sorting/paging, direct editing, scoped exports,
  configured imports, Records transforms, and history Extract/Apply have host tests and
  wasm32 compile checks. Chrome 159 also covered keyboard editing, responsive layouts,
  persistence, configured/default imports, Records Apply/Undo and scoped export; the
  owner's target-browser release pass remains required.
- General OpenRefine extension loading, arbitrary runtime plugins, Jython/Clojure, and every
  upstream UI workflow are not implemented.
- DuckDB analytical storage and read-only queries do not provide arbitrary SQL write-back
  to the undoable grid.
- AI chat is not an autonomous cleaning agent. Authenticated native MCP is the separate
  agent-task integration surface.
- Final application build, browser smoke, and benchmarks are owner-run release gates;
  benchmark numbers are citable only with the exact commit SHA and environment.

## See also

- [Current-state parity matrix](parity.md)
- [GREL function reference](grel-reference.md)
- [Browser app build and PWA notes](../crates/refiners-app/README.md)
- [Benchmark tooling](../scripts/README.md)
