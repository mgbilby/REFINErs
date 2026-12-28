# refiners-app

REFINErs browser UI shell: a [dioxus](https://dioxuslabs.com) 0.7 web app
over `refiners-core`. This is the real app shell; `crates/refiners-web` remains
the minimal wasm-bindgen harness/demo.

## Layout

- `index.html` — hand-written trunk build entry (`<link data-trunk
  rel="rust" ...>`); contains the `<div id="main">` element that
  dioxus-web mounts the app on (its default root).
- `src/lib.rs` — public library modules for target-agnostic logic, DuckDB,
  and the wasm UI; this keeps intentional public APIs reachable to rustc.
- `src/main.rs` — entry point. `dioxus::launch(refiners_app::app::app)` on
  wasm32; a stub message on host targets so workspace-wide host builds stay
  green.
- `src/app.rs` — the root `app` component (wasm32 only): header, undo/redo,
  rows/records mode, checkpoint controls, quota/memory/progress status,
  persona/module controls, OpenRefine/Modular presentation, history
  Extract/Apply, and the 19-module panel shell. State lives in dioxus signals.
- `src/views.rs` — grid and facet components: distinct null/error/recon
  rendering, records mode, original-row filter/sort/pages with complete-record
  Records semantics, OpenRefine column menus and direct inputs,
  text/boolean/numeric facets, custom labels, and facet-value mass edit.
- `src/export_view.rs` — the 15-format Export panel, per-format options,
  full-view row scope, preview/copy helpers, and browser downloads.
- `src/state.rs` — target-agnostic workflow logic over `refiners-core` and
  `refiners-export`, including history, protection, reconciliation,
  persistence DTOs, module policy, configured-import preview/parse/routing,
  mode-aware view rows, and export dispatch. It is unit-tested on the host target.
- `src/duckdb/` — DuckDB-WASM analytics, import routing, read-only SQL,
  proof orchestration, and optional full-fidelity browser checkpoints.
- `src/terminal.rs` / `src/terminal_view.rs` — the read-only SQL/GREL
  console in the Milestone demo module.
- `src/memory.rs` — reserved WASM linear-memory reporting, separate from
  OPFS quota.

Persistence reuses `refiners-web` for grid/history DTO validation, named
OPFS projects, settings, quota, and File System Access. The default JSON
checkpoint stores grid + history + facet-label sidecars. Optional DuckDB
checkpoints use `src/duckdb/persistence.rs`. Chrome 159 save/overwrite/reload/load
passed on EH and COOP/COEP origins with native OPFS checkpoint/flush and a read-only
VFS fallback; other browsers and the owner's release pass remain compatibility gates.

## Build and serve

Requires [trunk](https://trunkrs.dev) plus the wasm-bindgen CLI matching
the workspace's resolved wasm-bindgen version (0.2.130) — both Rust tools,
cargo-installed, no node/npm:

```sh
cargo install trunk --locked
cargo install wasm-bindgen-cli --version 0.2.130 --locked
bash crates/refiners-app/build.sh        # trunk build --release → dist/
```

Copy the vendored DuckDB runtime into the generated site, then serve it:

```sh
cp crates/refiners-web/static/duckdb-glue.js crates/refiners-app/dist/
mkdir -p crates/refiners-app/dist/vendor
cp -a crates/refiners-web/static/vendor/duckdb crates/refiners-app/dist/vendor/
cargo run -p devserver -- --dir crates/refiners-app/dist
# open http://127.0.0.1:8080/
```

Serve only on loopback for local use. The devserver is not an authenticated
public application server.

trunk invokes the `wasm-bindgen` CLI found on `PATH`, so the CLI version
must match the lockfile's wasm-bindgen crate version (0.2.130, pinned by
`refiners-web`; dioxus-web 0.7 accepts ^0.2.100, so the workspace unifies on
0.2.130).

## Features

- Nineteen static modules with six personas plus Custom, per-module
  overrides, transitive requirements, persisted settings, and fail-open
  visibility. Required checkboxes are disabled while active and tooltips
  distinguish direct from resolved visibility. Settings updates use one
  ordered writer. OpenRefine/Modular presentation is orthogonal to module
  gates. AI chat being visible does not enable AI; sending still requires
  the separate opt-in.
- Grid table with rows/records mode, recon rendering, search-hit navigation,
  original-row text-facet filters, view-only sorting, bounded rendering
  pages, and undo/redo over the core history model. Records filters expand to
  complete records and sorts keep contiguous whole records stable; mode switches
  reset page/transform preview while retaining filter/sort. OpenRefine presentation
  adds column menus and direct string/null cell editing; Modular keeps
  plain headers and read-only cells.
- Text, boolean, numeric, judgment, and best-score facets; custom panel and
  value labels; rendered-group filtering across mixed cell types;
  facet-value-driven GREL mass edit; facet CSV/JSON export.
- CSV/TSV/JSON/NDJSON/XML/RDF-Turtle/fixed-width/SQL-dump text and binary
  spreadsheet (`.xlsx`, `.xls`, `.xlsm`, `.xlsb`, `.ods`, with sheet/header
  options), archive (`.zip`, `.tar.gz`), and MARC byte import with format-specific
  options, encoding selection, shared full-parse Preview/Replace/Append, bounded
  append-by-column-name, optional DuckDB routing for default large inputs,
  forced Rust routing for preview attempts/core-only options, and row sampling.
  Source or option edits invalidate the preview; textarea edits clear picked-file
  bytes so stale sources cannot be reused.
- GREL preview/apply with four on-error policies, optional text-facet row
  scope (complete matching records in Records mode), common transforms,
  expression-based column addition,
  remove/move/bulk-rename/clean-name operations, profiling, clustering,
  and cross-column search.
- Versioned v0.2/1.0-draft reconciliation, session-only headers, judgments,
  data extension, and fetch-URL column addition with redirect rejection.
- Undoable personal-data protection: redaction, masking, date generalization,
  randomization, shuffling, pseudonyms, and small-group suppression. Browser
  pseudonym mappings are tab-only and excluded from checkpoints/exports.
- Read-only DuckDB SQL over `refine_sql`/`refine_sql_named`, plus the
  terminal's `grid` table and GREL previews. Separate structured helpers
  convert module-generated results into undoable mass-edit/add-column/batch
  operations with a 100K-change cap; arbitrary SQL and a general browser
  write-back workflow are not exposed.
- Fifteen export choices: CSV, TSV, HTML, SQL, JSON, Template, XLSX, ODS,
  project archive, three MARC formats, facet CSV/JSON, and RDF. All rows
  are the default; optional filtered/sorted scope uses the full view across
  all pages, including ordered accelerated DuckDB exports. Project archives
  remain all-rows/full-history only.
- History Extract/Apply using the checkpoint/archive JSON shape. Apply
  executes only the `past` branch after scratch base-state validation and
  rolls back grid and history on error.
- Named OPFS JSON projects with grid/history/facet-label restoration,
  current-session checkpoints, project archives, File System Access flows,
  quota and reserved-memory reporting, and confirmed history clearing.
- Optional transactional DuckDB browser checkpoints with full-fidelity cell
  and history metadata. This path is not a dual-write. Chrome 159 EH and
  COOP/COEP save/overwrite/reload/load and failure-atomicity checks passed;
  other browsers remain compatibility gates.
- Off-by-default AI chat. Local loopback is preferred; remote requires HTTPS,
  an exact-host allowlist, and explicit risk acceptance. Only visible chat
  messages are sent; replies never execute operations. Authenticated native
  MCP is provided separately by `refiners-srv`, not by this browser panel.

## PWA / offline support

- `manifest.json` + `icon.svg` make the app installable (display:
  standalone, theme color `#2d3e50`); `sw.js` caches the app shell for
  offline use. trunk copies all three into `dist/` via `copy-file`
  links in `index.html`, which also registers the worker.
- Caching strategy (documented at the top of `sw.js`, mirrored by the
  host-tested `state::cache_policy_for` / `state::cache_name` /
  `state::CACHE_VERSION`): navigations are network-first with the cached
  shell as offline fallback; same-origin GET static assets (JS glue,
  wasm — trunk content-hashes filenames, so caching is
  runtime-populated) are cache-first; the vendored DuckDB-WASM files
  (`/duckdb-glue.js`, `/vendor/duckdb/*` — fixed, unhashed names) are
  stale-while-revalidate, so a re-pinned vendor bundle reaches users on
  a later load instead of being pinned out of reach by cache-first;
  cross-origin requests (recon services) and non-GET requests are
  network-only, never cached.
- Version discipline is manual: bump `CACHE_VERSION` in `sw.js` (and the
  mirrored `state::CACHE_VERSION`) whenever the strategy or shell
  changes and whenever the vendored bundle is re-pinned
  (`scripts/fetch_duckdb.sh`); the worker's activate handler deletes
  older `refiners-shell-*` caches, which is what propagates changes.
  No build step injects a build id (deferred to the owner).
- First load offline: the install precache covers only the shell root
  documents; trunk's hashed JS/wasm are runtime-cached during the first
  online page load, and the vendor bundle only after the first DuckDB
  use. A browser that has never been online cannot load the app
  offline; after one online visit the shell works offline, and DuckDB
  works offline once it has been used online at least once.
- Deployment note: the DuckDB glue and vendored files must be served
  same-origin at the web root (`/duckdb-glue.js`, `/vendor/duckdb/*`).
  Trunk itself copies only `manifest.json`, `icon.svg`, and `sw.js`, so the
  build commands above copy the vendor bundle into `dist/`. Without those
  files the app still works and DuckDB features self-gate as unavailable.
- Service workers require a secure context (HTTPS or localhost);
  devserver on 127.0.0.1 qualifies. The status line shows an
  online/offline indicator driven by `navigator.onLine` and the
  `online`/`offline` window events.
- The shipped `manifest.json` is validated by a host test
  (`state::validate_manifest` over `state::MANIFEST_JSON`, embedded via
  `include_str!`), so the file cannot drift out of spec; `sw.js` is
  likewise embedded (`state::SW_JS`) and host-tested to stay in sync
  with the mirrored cache classification and version constant.
- The older wasm harness page (`crates/refiners-web/static/`) carries its
  own manifest/worker with a distinct cache name.

## Keyboard shortcuts

Matched by the host-tested `state::match_shortcut` and dispatched from a
global `keydown` listener (registered once at mount; also listed in the
header's "Shortcuts" disclosure):

- `Ctrl+Z` — undo (same as the header button).
- `Ctrl+Shift+Z` / `Ctrl+Y` — redo.
- `Ctrl+S` — save the session to OPFS (same flow as the header button;
  the raw listener bridges through a signal + effect because it has no
  dioxus scope to spawn in).
- `Esc` — cancel the inline project rename.

Alt-modified combinations are left to the browser/OS.

## Export panel extras

- Per-format descriptions (selector tooltips + a hint line under the
  selector) from `ExporterKind::description`.
- "Copy to clipboard" for text formats (binary XLSX, ODS, project-archive,
  ISO 2709 and UNIMARC outputs are excluded; Aleph sequential is text), via
  `refiners_web::clipboard` (async Clipboard API; secure contexts only).
- A pre-export size estimate (`state::estimate_export_size`, heuristic)
  with a warning above `state::EXPORT_SIZE_WARN_BYTES` (10 MiB).
- The last-used format is owned by `app` (`export_kind` signal) and
  passed to the panel as a prop, so it survives panel remounts.

## Native companion and release verification

`refiners-srv` is a separate loopback-only, bearer-token-authenticated native
server. It provides persistent DuckDB 2.0.1 projects, HTTP project routes,
reconciliation service endpoints, default-deny egress, opt-in AI, and MCP
tools. See [../../docs/user-guide.md](../../docs/user-guide.md) for flags and
routes. Browser AI chat is not an MCP server and cannot invoke those native
tools.

Host unit tests and wasm32 checks do not prove actual browser OPFS/VFS,
service-worker, CORS, or DuckDB behavior. Chrome 159 development smoke covered
those paths, including JSON/DuckDB checkpoints, vendored loading, configured and
default imports, Records workflows, offline behavior, and scoped exports. The
owner-run release pass must still build the bundle and repeat the target-browser
matrix before running the benchmark plan. No benchmark result is citable without
its commit SHA.
