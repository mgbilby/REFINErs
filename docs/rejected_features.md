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

### 10. Cloud object stores, cloud warehouses, and JVM/Python connector runtimes
- **Status:** Partially updated (2026-12-29): **opt-in local and remote SQL database connectors**
  (DuckDB, SQLite, PostgreSQL, MariaDB/MySQL via pure-Rust drivers or DuckDB's native/scanner
  paths) are **approved** behind explicit opt-in Cargo feature flags and connection settings.
  **Google OAuth / Google Sheets API** (§1), **JVM/Python runtimes** (§2, i.e., no JDBC JVM
  bridge), and the cloud storage/warehouse ecosystems below remain **rejected**.

| App / Project | Category |
|---|---|
| AWS S3 / R2 / MinIO | Object storage |
| BigQuery | Cloud warehouse |
| Snowflake | Cloud warehouse |
| Databricks | Cloud lakehouse |
| Azure Blob / GCS | Object storage |
| JDBC (JVM runtime) | JVM database bridge *(replaced by opt-in pure-Rust/DuckDB DB connectors)* |
| Apache Spark | JVM compute engine |
| PyIceberg | Python Iceberg client |
| Salesforce / SaaS APIs | Proprietary connectors |
| AWS Glue | Cloud catalog service |
| Iceberg REST Catalog / Unity Catalog (OSS) | External catalog services |

---

## Deferred (not rejected)

These are **not** permanently rejected; they are simply out of scope for the current
milestone or awaiting separate design/ruling/benchmarking:

- Browser Import panel UI wiring for non-Turtle RDF syntaxes (N-Triples, RDF/XML, JSON-LD);
  CSV, TSV, JSON, NDJSON, XML, RDF/Turtle, fixed-width, SQL dump, MARC, spreadsheet
  (`.xlsx`/`.xls`/`.xlsm`/`.xlsb`/`.ods`), and archive (`.zip`/`.tar.gz`/`.tar.zst`/`.zst`) are wired.
- Arbitrary DuckDB SQL write-back to the undoable grid (beyond existing 100K-capped structured
  helpers and R/W `Terminal` drawer `sql!`).
- Opt-in local/remote SQL DB read/write connectors (DuckDB, SQLite, PostgreSQL, MariaDB/MySQL),
  multi-table traversal, PK/FK integrity evaluation, cross-table transforms, and table-by-table
  format conversion *(approved 2026-12-29; scheduled separately)*.
- Legacy binary `.xls` (BIFF8) writer *(approved 2026-12-29; scheduled separately)* and
  scatterplot PNG export.
- Full extension/plugin host and Wikibase schema alignment/upload.
- OpenRefine 3.10 archive codecs (`XZ`, `LZMA`, `7zip`, `.Z`).
- Track A (`unkernel`) spike (scheduled after Track B benchmarking).
