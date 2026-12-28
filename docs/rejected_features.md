# Rejected Features

This document records features and architectural approaches that REFINErs intentionally
**does not** implement, along with the rationale and any approved local-file alternatives.
Items that are simply not built yet (or scheduled after v1/benchmarking) are listed separately
under [Deferred (not rejected)](#deferred-not-rejected).

## Rejected

### 1. Google OAuth and direct Google Sheets / Drive API access
- **Status:** Rejected.
- **Rationale:** Keeps REFINErs free of third-party OAuth app registration, cloud credential
  handling, token storage, and implicit network/privacy exposure to Google APIs.
- **Allowed alternative:** **Downloaded Google Sheets files are supported as local files.**
  Users can export a sheet from Google Sheets as `.xlsx`, `.ods`, `.csv`, or `.tsv`, load it
  locally into REFINErs, refine it, and export/write it back locally in `.xlsx`, `.ods`,
  `.csv`, or `.tsv` for re-upload if desired.
  - *Current implementation note:* both `refiners-core::importer` and the browser Import
    panel support CSV, TSV, XLSX, XLS/XLSM/XLSB, and ODS file upload; `refiners-export`
    supports CSV/TSV/XLSX/ODS download.

### 2. Node.js, npm, Python, and JVM runtime dependencies (incl. Jython / Clojure runtimes)
- **Status:** Rejected (repository policy; see `README.md`).
- **Rationale:** REFINErs is a Rust-only toolchain with zero Node/Python/JVM runtime or build
  dependencies. Jython and Clojure expression engines are excluded in favor of GREL (on `rhai`)
  and read-only DuckDB SQL.

### 3. Default-on AI, implicit context sharing, and automatic AI operation execution
- **Status:** Rejected (product & safety policy).
- **Rationale:** AI stays disabled by default. Only explicit visible chat messages are sent,
  replies never execute grid/project operations automatically, and remote AI requires HTTPS,
  an exact-host allowlist, and explicit risk acceptance.

### 4. Unauthenticated or public-interface binding for `refiners-srv` / `devserver`
- **Status:** Rejected (architecture & safety policy).
- **Rationale:** Both `refiners-srv` (bearer-token authenticated) and `devserver` are loopback-only
  by design. Remote viewing (e.g., a local workstation accessing a headless host) uses SSH port-forwarding so
  traffic stays loopback-bound and preserves a browser secure context.

### 5. Default-allow outbound egress and blanket loopback fetching
- **Status:** Rejected (safety policy).
- **Rationale:** Generic HTTP fetching (`/api/fetch` and MCP `fetch_url`) denies all targets
  by default, requires HTTPS and an exact-host allowlist, pins DNS to public unicast IPs, and
  blocks blanket loopback access. Configured local AI uses its own dedicated loopback client.

### 6. Disk or export persistence of pseudonymization mappings
- **Status:** Rejected (privacy policy).
- **Rationale:** Reversible pseudonym mappings remain strictly in memory (tab-local in the
  browser app and in-memory in `refiners-srv`) and are excluded from checkpoints, archives, and
  exports.

### 7. ORCID Member API, Sandbox access, and unthrottled live ORCID API calls
- **Status:** Rejected (matches `yorc` scope).
- **Rationale:** REFINErs integrates `yorc` (`=0.1.0`) with pure-Rust, offline/wasm32-clean
  features only (`id`, `model`, `xml`, `json`, `rows`); the `blocking` HTTP client feature is
  not enabled in `refiners-core`.

### 8. Vendoring owner-published crates (`marcrs`, `yorc`)
- **Status:** Rejected (dependency policy).
- **Rationale:** Consumed as pinned crates.io dependencies rather than vendored source trees.

### 9. Verbatim copying of OpenRefine source, assets, icons, prose, or endorsement claims
- **Status:** Rejected (BSD 3-Clause Clause 3 and clean-room guardrails).
- **Rationale:** REFINErs may emulate observable workflows, layout patterns, and standard
  terminology, but must remain clearly independent and properly attributed.

---

## Deferred (not rejected)

These are **not** permanently rejected; they are simply out of scope for the current
milestone or awaiting separate design/ruling/benchmarking:

- Browser Import panel UI wiring for non-Turtle RDF syntaxes (N-Triples, RDF/XML, JSON-LD);
  CSV, TSV, JSON, NDJSON, XML, RDF/Turtle, fixed-width, SQL dump, MARC, spreadsheet
  (`.xlsx`/`.xls`/`.xlsm`/`.xlsb`/`.ods`), and archive (`.zip`/`.tar.gz`) are wired.
- Arbitrary DuckDB SQL write-back to the undoable grid (beyond existing 100K-capped structured
  helpers).
- Full extension/plugin host and Wikibase schema alignment/upload.
- Legacy binary `.xls` (BIFF8) writer, scatterplot PNG export, PC-Axis/Wikitext importers,
  and browser JDBC/database importers.
- OpenRefine 3.10 archive codecs (`XZ`, `LZMA`, `7zip`, `ZStandard`, `.Z`).
- Stacked multi-facet sidebar, inline cell-level reconciliation candidate choosers, and
  additional core facet engines wired into the browser panel.
- Track A (`unkernel`) spike (scheduled after Track B benchmarking).
