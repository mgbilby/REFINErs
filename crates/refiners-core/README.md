# refiners-core

Target-agnostic core data model and data-cleaning engine for [REFINErs](https://github.com/mgbilby/REFINErs), an independent Rust engine compatible with OpenRefine workflows.

> **Independent project notice:** REFINErs is an independent community project and is not affiliated with, endorsed by, or sponsored by the OpenRefine project.

## Capabilities

- **Grid & cell model:** `String`, `Number`, `Boolean`, `Date`, `Error`, and `Null` cell values; rows vs. records mode; undo/redo `History` and operation JSON round-trip.
- **Bounded importers:** CSV/TSV, JSON, XML, fixed-width, plain text, multi-file, Excel/ODS (`.xls`/`.xlsx`/`.xlsm`/`.xlsb`/`.ods` via `calamine`), `.zip`/`.tar.gz` archives (including OpenRefine project archives), RDF (`N-Triples`, `Turtle`, `RDF/XML`, `JSON-LD`), SQL dumps (`CREATE TABLE` / `INSERT`), and MARC (`ISO 2709`, `MARCXML`, `MARCJSON`, compressed `.mrc`).
- **Cleaning & analysis:** GREL expression engine (via `rhai`), faceting (text, numeric, boolean, judgment, word, duplicates), sorting, search, profiling, clustering (fingerprint, n-gram, Cologne, Daitch-Mokotoff, Beider-Morse, Metaphone3, kNN), and personal-data protection/pseudonymization.
- **Reconciliation & extension:** Reconciliation v0.1/v1 clients, embeddable reconciliation server, data extension, URL-fetch planning, ORCID helper, and opt-in AI client helpers.
- **RDF & SPARQL:** RDF export (`N-Triples`, `Turtle`, `RDF/XML`, `JSON-LD`) and SPARQL `SELECT` parsing/SQL translation (`spargebra`).

## Optional Cargo features

- `arrow-ipc` — `Grid` ↔ Arrow `RecordBatch` and Arrow IPC read/write (`arrow`)
- `parquet` — Parquet read/write via Arrow (`arrow-ipc`, `parquet`)
- `duckdb-native` — Native DuckDB bridge via Arrow (`arrow-ipc`, `duckdb`; requires DuckDB 2.0.1 headers/libraries, not `wasm32`)

## Links

- [Repository](https://github.com/mgbilby/REFINErs)
- [Feature matrix](https://github.com/mgbilby/REFINErs/blob/main/docs/parity.md)
- [User guide](https://github.com/mgbilby/REFINErs/blob/main/docs/user-guide.md)
- [Contributing](https://github.com/mgbilby/REFINErs/blob/main/CONTRIBUTING.md)
- [License (BSD-3-Clause)](https://github.com/mgbilby/REFINErs/blob/main/LICENSE.md) & [Third-party notices](https://github.com/mgbilby/REFINErs/blob/main/THIRD-PARTY-NOTICES.md)
