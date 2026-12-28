# refiners-export

Exporters for [`refiners-core`](https://crates.io/crates/refiners-core) grids, shared by the [REFINErs](https://github.com/mgbilby/REFINErs) browser/WASM shell and native server.

> **Independent project notice:** REFINErs is an independent community project and is not affiliated with, endorsed by, or sponsored by the OpenRefine project.

## Supported formats

- **Tabular:** CSV, TSV, custom tabular (column selection/order, date patterns, formula neutralization)
- **Documents & markup:** HTML table (`export_html`, `try_export_html`), Markdown (`.md`), Quarto (`.qmd`)
- **Structured & query:** JSON (with reconciliation metadata), SQL (`CREATE TABLE` / `DROP TABLE` / `INSERT`), Minijinja templating (fuel- and output-capped)
- **Spreadsheets:** Excel `.xlsx` (`rust_xlsxwriter`), OpenDocument `.ods` (stored zip + `content.xml`)
- **Library & archives:** MARC (`ISO 2709`, `UNIMARC`, Aleph sequential via `marcrs`), facet summaries (CSV/JSON), and project archives (`.tar.gz` with `grid.json`, `history.json`, `ext_data.json`)

Collecting exporters enforce target-aware output caps (`MAX_EXPORT_OUTPUT_BYTES`: 128 MiB on `wasm32`, 1 GiB on native) via `CappedWriter` and return `ExportError::OutputLimit` when exceeded.

## Links

- [Repository](https://github.com/mgbilby/REFINErs)
- [Feature matrix](https://github.com/mgbilby/REFINErs/blob/main/docs/parity.md)
- [User guide](https://github.com/mgbilby/REFINErs/blob/main/docs/user-guide.md)
- [Contributing](https://github.com/mgbilby/REFINErs/blob/main/CONTRIBUTING.md)
- [License (BSD-3-Clause)](https://github.com/mgbilby/REFINErs/blob/main/LICENSE.md) & [Third-party notices](https://github.com/mgbilby/REFINErs/blob/main/THIRD-PARTY-NOTICES.md)
