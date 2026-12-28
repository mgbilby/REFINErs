# REFINErs Toy Samples & Persona UX Evaluation

Thirty synthetic, intentionally messy toy datasets (**5 per persona**, 10–12 records each)
spanning **9 data formats** supported by REFINErs: **CSV, TSV, JSON, NDJSON, XML, MARCXML,
RDF Turtle (`.ttl`), SQL dump (`.sql`), and fixed-width `.txt`**.

All data is **100% synthetic** (RFC 2606 `example.org` addresses, RFC 5737 `192.0.2.x` IPs,
fictional `555-01xx` phone numbers, synthetic IDs, and public-domain titles). No real PII or
private host data appears anywhere in this directory.

## Complete Dataset Index (30 files — 5 per persona)

| Persona | #1 CSV (flat) | #2 | #3 | #4 | #5 |
|---|---|---|---|---|---|
| **Librarian** | `librarian.csv` | `librarian/marc_records.xml` (MARCXML) | `librarian/periodicals_holdings.tsv` (TSV) | `librarian/authority_links.ttl` (RDF Turtle) | `librarian/shelf_audit_fixed.txt` (Fixed-width) |
| **Government** | `government.csv` | `government/foia_requests.json` (JSON) | `government/public_meetings.xml` (XML) | `government/permits_export.sql` (SQL dump) | `government/budget_lines.tsv` (TSV) |
| **Finance** | `finance.csv` | `finance/invoices.json` (JSON) | `finance/payroll_summary.tsv` (TSV) | `finance/chart_of_accounts.sql` (SQL dump) | `finance/expense_claims.xml` (XML) |
| **Researcher** | `researcher.csv` | `researcher/orcid_profiles.json` (ORCID JSON) | `researcher/lab_measurements.tsv` (TSV) | `researcher/citations_graph.ttl` (RDF Turtle) | `researcher/survey_responses.json` (JSON) |
| **General** | `general.csv` | `general/book_club_votes.json` (JSON) | `general/recipe_index.xml` (XML) | `general/community_inventory.tsv` (TSV) | `general/club_roster_fixed.txt` (Fixed-width) |
| **Data Engineer** | `data-engineer.csv` | `data-engineer/api_logs.ndjson` (NDJSON) | `data-engineer/schema_registry.sql` (SQL dump) | `data-engineer/feature_flags.json` (JSON) | `data-engineer/etl_runs.tsv` (TSV) |

## Evaluation & Measurement Files

- `tasks-and-evaluation.md` — 10 most common tasks per persona (60 tasks total), live
  headless-Chromium REFINErs & OpenRefine 3.10-SNAPSHOT clicks and pointer-travel distance
  (`1280×800`), local small-LLM walkthrough, and ergonomic findings
- `refiners-all30-results.json` — 30-file browser import pass against `crates/refiners-app/dist/`
- `refiners-measurements.json` — 12 representative in-grid browser tasks
- `openrefine-all30-results.json` — 30-file OpenRefine 3.10-SNAPSHOT import pass + in-grid tasks
- `llm-bench-results.json` — 24 local `llama.cpp` completions across two ~1 GB quantized models

## Re-running locally

1. **REFINErs:** serve `crates/refiners-app/dist/` via `cargo run -p devserver -- --dir crates/refiners-app/dist`, open `http://127.0.0.1:8080/`, go to **Import**, and pick or paste any file from this directory.
2. **OpenRefine 3.10.x:** launch OpenRefine locally, choose **Create Project → This Computer**, upload the same file, and record live click counts and timings side by side.
   *(Where a specific row in `tasks-and-evaluation.md` is an estimate rather than live-measured, it is labeled as such.)*
