# REFINErs — Deployment Strategy, Implementation Status & Release Gates

REFINErs runs entirely in a browser tab; no separate Windows/Linux/macOS installations are
maintained. Rust is the default for all application logic; DuckDB-WASM is an optional module
used only for capabilities that are impractical to build in Rust. Feature work lands in the
target-agnostic `refiners-core` crate first, then is exposed per track. The current-state
feature matrix lives in [parity.md](parity.md); task-oriented usage notes in
[user-guide.md](user-guide.md).

## 1. Deployment strategy: two tracks

**Track B (Rust-first browser PWA) is the primary track** — it builds on mature, maintained
components and works in browsers today, with no node/npm/python. **Track A (unkernel) is a
secondary option**, deferred until Track B is feature-complete and fully benchmarked; no
feature work depends on it, and it is promoted only if its time-boxed spike succeeds.

### Track B — Rust-first browser PWA (primary)

A static, installable PWA — no node/npm/python required:

- `refiners-core` compiled to `wasm32-unknown-unknown` (Rust): cell/grid semantics, records
  mode, GREL-on-rhai, clustering, undo history, import/export parsing (`csv`, `serde_json`,
  `quick-xml`, `calamine` — xlsx/ods; legacy .xls is fragile under wasm, panics are
  uncatchable with `panic=abort`), and browser persistence via OPFS.
- UI in a Rust frontend framework compiled to WASM — `dioxus`.
- File I/O: File System Access API where available, OPFS, upload/download fallback.
- Local dev serving: the `devserver` Rust static file server (axum + tower-http) — browsers
  block wasm/ES modules over `file://`, so a server is required; no node or Python involved.
- **Optional DuckDB-WASM module** — used only where Rust is impractical: SQL pushdown for
  facet aggregation at scale, Parquet HTTP range requests for large remote files (requires
  CORS + range support on the host), and OPFS-backed analytical storage. Persistence and
  Parquet *can* be built in Rust (OPFS crates, arrow-rs) with more effort — DuckDB is an
  effort/scale accelerator, not a hard requirement. It is controlled through its JavaScript
  API via a thin JS glue layer; its static files are vendored in-repo at
  `crates/refiners-web/static/vendor/duckdb/` and copied into `dist/` at build time; the
  module loads only when enabled.

### Track A — unkernel (secondary option): the native Rust binary in a browser tab

Run the real native server binary inside [unkernel](https://github.com/pithings/unkernel)
(a real Linux 7.x kernel compiled to WebAssembly, first published Nov 2026):
unkernel runs **unmodified aarch64 user-space binaries** via the kwemu CPU
emulator (written in Zig, with JIT), with a real Sv48 MMU, fork/mmap/
copy-on-write, threads, ext4/overlayfs, and a real TCP/IP stack, bridged to the
JavaScript host through paravirtual block/network/display devices.

- Build: `refiners-srv` (axum HTTP server + full native dependency stack: sqlx,
  reqwest, calamine, rust_xlsxwriter, rusqlite) cross-compiled to
  `aarch64-unknown-linux-gnu`, booted under unkernel; the web UI is served by
  the guest server to the host browser.
- Feature richness: potentially **full OpenRefine parity** — real filesystem,
  real threads, guest memory paging backed by virtual block devices (to be
  validated), and DB imports via the guest TCP stack (to be validated against
  the host network bridge).
- Risks / gate: unkernel is a young, pre-first-release project; GPL-2.0 kernel
  licensing must be reviewed before distribution; the paravirtual
  display/network path for serving the UI is unproven; requires very new
  browsers (Chrome 137+, Firefox 153+, Safari 27+). Track A is evaluated
  through a time-boxed spike; if the spike fails or the project stalls, it
  remains a tracked experiment and Track B continues alone. LinuxOnTab (v86 x86
  emulation; 2.0 pairs a wasm-compiled kernel with recompiled-wasm userland)
  is the fallback experiment in the same category.

### Feature richness by track

| Capability | Track B (Rust-first PWA, primary) | Track A (unkernel, secondary) |
|---|---|---|
| CSV / JSON / XML / RDF import | ✅ Rust crates | ✅ |
| Excel / ODS import | ✅ xlsx/ods (calamine); ⚠️ legacy .xls fragile | ✅ full, incl. legacy .xls |
| Database import (PostgreSQL/MySQL/SQLite) | ❌ no raw TCP from browser (CSV workaround) | ✅ expected (guest TCP stack; validate in spike) |
| Facets, transforms, GREL, clustering, undo history | ✅ Rust (rhai, strsim, ...) | ✅ |
| Reconciliation | ⚠️ CORS-enabled services only, or via a small proxy worker (a URL, not an install) | ✅ unrestricted |
| Large data | ⚠️ Rust + OPFS; optional DuckDB module for analytical pushdown / Parquet range requests; browser tab memory limits apply | ✅ native, disk-backed |
| Filesystem import/export | ⚠️ file picker / OPFS / upload-download | ✅ real guest filesystem |
| Project persistence | ✅ Rust + OPFS (DuckDB optional) | ✅ rusqlite / files |
| Install required | ❌ browser tab (installable PWA) | ❌ browser tab |
| Maturity of foundation | ✅ mature components | ⚠️ experiment (unreleased) |

### Shared principles

- `refiners-core` stays target-agnostic; every feature is implemented there
  first, then exposed in Track B, and in Track A only if it is promoted after
  its spike.
- Track-specific gaps are documented per track rather than silently dropped.
- Wikibase extension, Jython/Clojure, PC-Axis/Wikitext importers, legacy
  .xls export and Google Sheets remain deferred beyond v1 in both tracks.

## 2. Implementation status

`refiners-core` implements the grid/data model; bounded CSV/TSV/JSON/XML/fixed-width/text/
multi-file, spreadsheet, OpenDocument, archive, RDF, SQL-dump and MARC import; faceting,
search, sorting, GREL transforms, clustering (six keyers plus kNN with blocking), data
protection, undo/redo history, reconciliation clients, and an embeddable reconciliation
service. `refiners-export` covers tabular, HTML, JSON, SQL, template, XLSX, ODS, RDF, MARC,
facet, project-archive and Markdown/Quarto output.

`refiners-app` is the 19-module dioxus browser shell. `refiners-web` provides OPFS JSON and
DuckDB checkpoint paths, history restore, quota/memory reporting, File System Access and
named project management, with the DuckDB-WASM module vendored and wired into the PWA
(`sw.js` v3). Browser DuckDB persistence still needs an in-browser compatibility pass; the
JSON checkpoint path is the conservative default.

`refiners-srv` is an optional loopback-only native server with bearer-token authentication,
persistent DuckDB 2.0.1 projects, read-only analytical SQL, reconciliation endpoints,
default-deny egress, opt-in local/remote AI, and authenticated MCP tools. `devserver` is the
loopback static file server for local development.

A quick `--quick` smoke pass is available via `scripts/bench_core.sh` (output goes to the gitignored `scripts/results/`); full runs are recorded with their commit SHA and environment.

**Deferred beyond v1 (both tracks)** — Wikibase extension (schema alignment, upload),
Jython/Clojure expression languages, PC-Axis/Wikitext importers, legacy .xls export,
Google Sheets import/export. The Track A spike has not been run; it is scheduled only after
Track B is complete and fully benchmarked.

## 3. Release gates — fixed order

Benchmarking first, then the provenance determination, then release.

1. **Benchmarking milestone** — the criterion targets and the OpenRefine side-by-side
   recorded with their environments. Status: smoke-pass tooling exists (`scripts/bench_core.sh`), and exhaustive 1-rep side-by-side runs (OpenRefine 3.10.x, `REFINErs.ui`, and `REFINErs srv` at 10K/100K/1M) are recorded in [../bench/benchmarks_vm1_exhaustive.md](../bench/benchmarks_vm1_exhaustive.md) and [../bench/benchmarks_vm2_exhaustive.md](../bench/benchmarks_vm2_exhaustive.md).
2. **Clean-room determination** — the final stage before release. Audit the provenance of
   every module that reproduces OpenRefine behaviour and record, per file, whether it was
   written from OpenRefine's documented behaviour or derived from its sources. The outcome
   settles the OpenRefine section of [../THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md):
   confirm the clean room and remove that section, or name the derived files and keep their
   BSD 3-Clause notice alongside the project's own. Status: settled — the derived modules
   are named in [../THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md) and
   [../README.md](../README.md), and OpenRefine's BSD 3-Clause notice is retained. The
   provenance audit covered explicit citations via targeted review, without a line-by-line
   diff against OpenRefine's Java sources (`refiners-srv` and `devserver` were not audited).
3. **Licence and attribution review** — [../LICENSE.md](../LICENSE.md),
   [../THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md) and the dependency licences
   (declared in each crate's manifest; inspect with `cargo metadata`) checked against the
   shipped crates. Status: licence and notices files are in place, including the vendored
   DuckDB-WASM, apache-arrow, flatbuffers and tslib notices, the marcrs and metaphone3
   attributions, and the Apache Commons Lang/Text notices; the transitive dependency
   licence review (`cargo metadata`) is complete — 498 packages, no missing licences, no
   GPL/AGPL; MPL-2.0 file-level copyleft is present in `option-ext` and `smartstring`.
4. **Community prerequisites** — the contribution channels actually offered. Bug reports,
   change proposals and review discussion live on https://github.com/mgbilby/REFINErs
   (with Issues and Pull Requests enabled), and [../CONTRIBUTING.md](../CONTRIBUTING.md)
   names it.
