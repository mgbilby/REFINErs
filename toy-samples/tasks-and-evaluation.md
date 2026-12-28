# Persona Tasks, Synthetic Benchmarks & Click/Distance Evaluation

> **Measurement methodology:** Both **REFINErs** (`crates/refiners-app/dist/`) and
> **OpenRefine 3.10-SNAPSHOT [TRUNK]** were tested live in headless Chromium at
> `1280×800` (**0 console errors** in both runs). Fitts's Law human-time estimates use
> `MT = 0.05 + 0.15 × log2(D/W + 1)` seconds per pointer move plus a `1.2 s`/click
> decision allowance. Raw JSON outputs live alongside this file:
> - `refiners-all30-results.json` (30-file browser import pass)
> - `refiners-measurements.json` (12 representative in-grid tasks)
> - `openrefine-all30-results.json` (30-file import pass + 8 in-grid tasks)
> - `llm-bench-results.json` (24 completions across 2 local quantized LLMs)

---

## 1. Live 30-file import comparison (REFINErs vs. OpenRefine 3.10-SNAPSHOT)

All 30 synthetic files (6 personas × 5 diverse formats) were uploaded through each
app's real browser UI at `1280×800`.

| Format (count) | REFINErs browser UI | OpenRefine 3.10-SNAPSHOT | Key finding |
|---|---|---|---|
| **CSV** (6) | **6/6** · 3c · `716.1–716.4 px` · `4.9 s` | **6/6** · 3c · `938.1 px` · `4.9 s` | Tie on clicks/time; REFINErs 24% less pointer travel |
| **TSV** (6) | **6/6** · 3c · `716.1 px` · `4.9 s` | **6/6** · 3c · `938.1 px` · `4.9 s` | Tie on clicks/time; REFINErs 24% less pointer travel |
| **JSON** (6) | **6/6** · 3c · `768.2 px` · `4.9 s` | **6/6** · 4c · `1,308.1 px` · `6.9 s` | REFINErs saves 1 click, 41% travel, `2.0 s` (OR requires clicking `{` record node) |
| **XML** (3) | **3/3** · 3c · `643.1 px` · `4.8 s` | **3/3** · 4c · `1,328.2 px` · `6.5 s` | REFINErs saves 1 click, 52% travel, `1.7 s` (OR requires clicking record tag) |
| **MARCXML** (1) | **1/1** (`10×31` records) · 3c · `643.1 px` · `4.8 s` | **1/1** (`59×8` exploded rows) · 4c · `1,328.2 px` · `6.5 s` | REFINErs preserves 1-row-per-MARC-record structure; OR splits subfields into 59 rows |
| **NDJSON** (1) | **1/1** (`10 rows`) *(updated build)* | **1/1** (`10×9`) · 4c · `1,364.4 px` · `7.0 s` | Auto-detected as `NDJSON / JSON Lines` |
| **RDF / Turtle** (2) | **2/2** (`10 rows`) *(updated build)* | **2/2** (`10×5`) · 3c · `938.1 px` · `4.9 s` | Wired via `refiners_core::importer::import_rdf` |
| **Fixed-width** (2) | **2/2** (`10 rows`) *(updated build)* | **2/2** (`10×6`, `10×7`) · 3c · `938.1 px` · `4.9 s` | Auto-detected via whitespace-aligned column heuristic |
| **SQL** (3) | **3/3** (`10 rows` structured) *(updated build)* | **3/3** raw line-based text (`17–19×1` col) | Wired via `refiners_core::import_sql` — structured columns |
| **Total** | **30/30** structured | **30/30** opened (**27/30** structured, **3/30** raw text lines) | **0** console errors in both apps |

---

## 2. Live in-grid task comparison (`1280×800`)

| Dataset | Task | REFINErs (measured) | OpenRefine 3.10-SNAPSHOT (measured) | Winner / takeaway |
|---|---|---:|---:|---|
| `general.csv` | Trim `full_name` + Undo/Redo | **4c · `1,381.3 px`** | 7c · `1,331.0 px` · `11.2 s` | REFINErs saves **3 clicks**; OR saves `50 px` travel via left-rail `Undo/Redo` tab |
| `general.csv` | Sort ascending via column menu | **2c · `158.4 px`** | 3c · `397.8 px` · `4.7 s` | REFINErs saves 1 click & **60% travel** (no Sort dialog) |
| `general.csv` | Export CSV | 2c · `696.6 px` (opens preview tab) | **2c · `122.3 px` · `2.9 s`** (header dropdown) | OR saves **82% travel** via header `Export ▾` menu |
| `librarian.csv` | Cluster `100$a` author column | **2c · `207.9 px`** | 3c · `350.2 px` · `4.6 s` | REFINErs saves 1 click & **41% travel** (sidebar tab) |
| `government.csv` | Search `"Acme"` / Text filter | 2c · `674.6 px` | *menu item clicked (`72.6 px`), input selector differed* | REFINErs measured end-to-end; OR quick filter avoids tab switch |
| `researcher.csv` | Col menu → Text facet (`author`) | **2c · `89.4 px`** | 3c · `205.5 px` · `4.4 s` | REFINErs saves 1 click & **56% travel** (flat column menu) |
| `general.csv` | Transform dialog (`toUppercase`) | *tab measured* | *`Edit cells` hover submenu (`96.8 px`), Unicode ellipsis* | Live preview dialog remains an OR familiarity advantage |
| `data-engineer.csv` | Toggle Rows ↔ Records view | **2c · `10.5 px`** | 2c · `56.0 px` · `2.8 s` | REFINErs saves **81% travel** (single toggle button) |
| `finance.csv` | Open Profiling | **1c · `0.0 px`** | N/A (not built in) | Built-in REFINErs surface |
| `finance.csv` | Open Data protection | **1c · `0.0 px`** | N/A (not built in) | Built-in REFINErs surface |
| `researcher.csv` | Open Reconcile tab | **1c · `0.0 px`** | ~3c (estimate) | Built-in tab access |
| `data-engineer.csv` | Open SQL & Terminal tab | **1c · `0.0 px`** | N/A (not built in) | Built-in REFINErs surface |

**Ergonomic & correctness takeaways:**
- **Biggest REFINErs travel jump:** `Transform` → top-right header `Undo`/`Redo` (`1,381.3 px`). Adding an OR-style sidebar `Undo / Redo` tab (and keeping keyboard shortcuts `Ctrl+Z` / `Ctrl+Shift+Z`) eliminates that jump.
- **Export dropdown:** Adding a header `Export ▾` dropdown closes the `574 px` gap against OpenRefine while preserving the full `Export` preview tab.
- **Browser-importer parity (resolved):** `.ndjson`, `.ttl` (RDF/Turtle), fixed-width `.txt`, and `.sql` are wired in `ImportFormatKind` (`crates/refiners-app/src/state.rs`), lifting REFINErs to `30/30` structured auto-imports.
- **Stale status note (resolved):** Re-importing a file now clears `cluster_status` (`crates/refiners-app/src/app.rs`).
- **Persona-preset gaps (resolved):** `MODULES` in `crates/refiners-app/src/state.rs` now includes `transform`, `facets`, `search`, `clustering`, and `column-operations` across all six personas.

---

## 3. Local two-small-LLM walkthrough (`llama.cpp` b13735, CPU only)

Two permissive, ungated ~1 GB quantized models were benchmarked **sequentially** via
`llama-server` (`127.0.0.1:8081`, `-c 2048 -t 4`, `temperature=0.2`, generic 4 vCPU /
7.6 GiB RAM / no-GPU host). Each model answered 6 persona tasks under two prompt styles:

- **Style A (`open_tab`, `max_tokens=220`):** REFINErs' existing `AI_SYSTEM_PROMPT` with
  a natural-language question in the isolated `AI` tab (no column samples injected).
- **Style B (`button_structured`, `max_tokens=120`):** Compact JSON-only prompt with
  injected column name, type, and 2–3 representative values (local-only opt-in).

### Latency, throughput, and format compliance

| Model (size, license) | Cold load | `open_tab` mean wall | `open_tab` tok/s | `button_structured` mean (median) wall | Valid JSON | Output quirks |
|---|---:|---:|---:|---:|---:|---|
| **Qwen2.5-1.5B-Instruct** (`Q4_K_M`, `1,065.6 MB`, Apache-2.0) | `3.63 s` | `12.35 s` (`7.39–15.27 s`) | `16.5 tok/s` | `5.92 s` (**`3.50 s`**) | **6/6** *(fenced)* | Wraps JSON in ```` ```json ```` fences; echoed `"note":"<=12 words"` verbatim 4/6 times |
| **SmolLM2-1.7B-Instruct** (`Q4_K_M`, `1,006.7 MB`, Apache-2.0) | `3.34 s` | `13.13 s` (`9.36–19.01 s`) | `14.7 tok/s` | `5.87 s` (**`5.16 s`**) | **6/6** *(bare)* | Bare JSON without fences; copied `"op":"grel|sql|cluster|protect"` verbatim 5/6 times |

### Task accuracy observations (honest qualitative grading)

| Persona | Task | Qwen2.5-1.5B (`open_tab` / `btn`) | SmolLM2-1.7B (`open_tab` / `btn`) |
|---|---|---|---|
| **Librarian** | Trim + titlecase `100$a` | Wrong: suggested SQL `REPLACE` / echoed `"100$a"` | Wrong: invented `REFINE(...)` / `trim(title(replace($1)))` |
| **Government** | Normalize mixed `award_date` | Wrong: repetition loop / Spark `unix_timestamp` | Wrong: `ARRAY_UNION` loop / `format_date($award_date)` |
| **Finance** | SQL `amount < 0` credit memos | **Pass** (`SELECT ... WHERE amount < 0`) / **Pass** (`SELECT * FROM refine_sql_named WHERE amount < 0`, **`2.77 s`**) | **Pass** (`SELECT ... WHERE amount < 0`) / Wrong (echoed sample row JSON) |
| **Researcher** | Strip `https://orcid.org/` + uppercase `x` | Wrong: Sheets `REGEXREPLACE` / echoed `"orcid"` | Wrong: invented `regex_match($row['orcid'])` / echoed sample values |
| **General** | Unescape HTML entities in `notes` | Partial: JS `replace(/&amp;/g,'&')` / bare `"unescape"` | Wrong: invented XML `<grel>` / `unescape($1)` |
| **Data Engineer** | Extract URL host from `payload_url` | Wrong: Apps Script JS / `split(url(...))` | Wrong: `SELECT hostname FROM payload_url` / bare `"url_host"` |

**Key takeaway:** Compact button prompts cut median CPU wait time **~2.5–3.5×** (`~12–13 s` → **`3.5–5.2 s`**), and **SQL worked reliably** on both models because SQL is ubiquitous in pretraining data. **Zero-shot OpenRefine GREL failed on both ~1.5–1.7B models** — they hallucinated Google Sheets, JS, Spark, XML, or literal schema placeholders.

### Can one unified UI optimize both models?

**Yes.** A single two-tier, validator-gated AI UI works identically well for Qwen2.5-1.5B, SmolLM2-1.7B, and larger local/remote models:

1. **Inline contextual action buttons** inside `Transform` (next to the GREL box) and `SQL` (next to the query editor), plus one `"Suggest…"` entry in the column menu — avoids switching to the `AI` tab and saves `600–1,300 px` pointer travel.
2. **Local-only opt-in schema injection + 1-shot real example** (never auto-sent to remote providers; preserves `AI_REMOTE_CAUTION`'s zero-grid-leak posture). Replace abstract placeholders like `"grel|sql|cluster|protect"` and `"<=12 words"` with one concrete example from `GREL_REFERENCE` or `refine_sql_named`.
3. **Model-agnostic JSON parser + optional GBNF grammar:** Strip optional ```` ```json ```` fences before parsing (handles Qwen's fenced JSON and SmolLM2's bare JSON uniformly); optionally pass `llama.cpp` JSON schema/GBNF so outputs stay under ~40 tokens (`~2.3–4.0 s`).
4. **Never auto-execute — route into live preview/validation:** Drop the suggested expression straight into `Transform`'s GREL parser or `SQL`'s validator so hallucinated functions (`REGEXREPLACE`, `title()`, `url_host`, etc.) fail visibly in `<1 ms` before the user touches the grid.
5. **Default port collision (resolved):** `crates/refiners-app/src/app.rs` now defaults `ai_endpoint` to `http://127.0.0.1:8081` so it does not collide with `devserver` on port `8080`.
6. **Pair LLM buttons with deterministic 0-ms chips:** Offer one-click deterministic actions (`Trim`, `Titlecase`, `Unescape HTML`, `Strip ORCID URL`, `Parse ISO date`, `URL host`) right beside `"Suggest…"`, giving instant 100%-accurate results for the 6 most common persona tasks without running inference at all.

---

## 4. Persona task catalogs (60 common tasks)

### Librarian (`librarian.csv`) — 10 most common tasks

1. Import MARC/CSV catalog file (`001`, `100$a`, `245$a`, `260$b`, `260$c`, `020$a`)
2. Profile catalog quality (missing authors, blank notes, ISBN distinctness)
3. Cluster near-duplicate authors (`austen, jane` / `Austen, Jane`, `Brontë` / `bronte`) — *measured: **2c / 207.9 px** vs OR **3c / 350.2 px***
4. Cluster near-duplicate publishers (`Penguin  Classics` / `penguin classics`, `Dover Pub.` / `Dover Publications`)
5. Trim whitespace & normalize case on `100$a` and `245$a` *(preset note: requires enabling `transform`)*
6. Unescape HTML entities (`&amp;`) and convert smart quotes in `500$a`
7. Facet `subject` and `260$c` publication year to spot casing mismatches *(preset note: requires enabling `facets`)*
8. Reconcile authors/works against Wikidata or authority endpoints
9. Extend reconciled rows with authority identifiers / birth dates
10. Export cleaned catalog as MARC21 / MARCXML / CSV / XLSX

### Government (`government.csv`) — 10 most common tasks

1. Import vendor/award registry CSV
2. Inspect missing agencies/amounts in Profiling
3. Search vendor names (`"Acme"`) across all columns — *measured: **2c / 674.6 px***
4. Facet `agency` and `city` to standardize department naming (`IT department` vs `Information Technology`)
5. Cluster near-duplicate vendors (`Acme Paving LLC` / `ACME PAVING, L.L.C.`)
6. Trim whitespace, unescape `&amp;`, normalize smart quotes and dashes in `notes`
7. Standardize mixed ISO & slash `award_date` values (`2025-01-15` vs `01/15/2025`)
8. Redact/mask PII (`contact_email`, `contact_phone`) locally via Data protection
9. Clear undo history before sharing protected datasets (warning confirmation)
10. Export clean public-records CSV / ODS / XLSX / JSON

### Finance (`finance.csv`) — 10 most common tasks

1. Import AP ledger CSV/XLSX
2. Profile `amount` column (nulls, min/max/mean, blank vendors) — *measured: **1c***
3. Facet `currency`, `cost_center`, and `status` to find casing mismatches (`usd` vs `USD`)
4. Normalize `vendor` casing and whitespace (`  northwind cloud  `)
5. Cluster duplicate vendors (`Globex Travel` / `Globex Travel LLC`) *(preset note: requires enabling `clustering`)*
6. Search/filter numeric ranges and negative credit memos (`-400.00`)
7. Standardize mixed `posting_date` formats (`01/12/2025` vs `2025-01-18`)
8. Mask/pseudonymize `reference_email` via Data protection — *measured: **1c***
9. Review/Undo/Redo edits and extract audit-trail history JSON
10. Export clean reconciliation ledger as XLSX / CSV / SQL

### Researcher (`researcher.csv`) — 10 most common tasks

1. Import bibliographic/ORCID CSV or ORCID XML/JSON
2. Facet `author` via column menu — *measured: **2c / 89.4 px** vs OR **3c / 205.5 px***
3. Cluster author & affiliation variants (`State Univ.` vs `State University`, `Patel, R.` vs `patel, rohan`)
4. Normalize ORCID iDs (strip `https://orcid.org/`, uppercase trailing `x`)
5. Filter rows by `year` or duplicate `doi_url`
6. Reconcile authors/affiliations via external reconciliation service — *measured: **1c** to open tab*
7. Extend reconciled rows with external metadata (data extension)
8. Fetch supplemental URLs / metadata (CORS-enabled endpoints)
9. Sample rows for quick pilot checks (DuckDB sampling)
10. Export clean corpus as CSV / RDF (Turtle, JSON-LD, N-Triples) / Quarto / Markdown

### General (`general.csv`) — 10 most common tasks

1. Import CSV via paste or file upload — *measured: **3c / 716.1 px** vs OR **3c / 938.1 px***
2. Trim whitespace on `full_name` + Undo/Redo — *measured: **4c / 1,381.3 px** vs OR **7c / 1,331.0 px***
3. Convert case (`Titlecase` names/cities, `Uppercase` state codes, `Lowercase` emails)
4. Clean punctuation (unescape HTML entities, smart quotes → ASCII, dashes → ASCII)
5. Sort ascending/descending via column menu — *measured: **2c / 158.4 px** vs OR **3c / 397.8 px***
6. Facet `city` / `ticket_type` and filter matching rows
7. Mass-edit or rename facet values directly in the sidebar
8. Cluster duplicate attendee names (`Ben Chen` / `Ben  Chen`)
9. Save/restore project checkpoints to OPFS or export `.tar.gz` archive
10. Preview & export CSV / TSV / XLSX / HTML — *measured: **2c / 696.6 px** vs OR **2c / 122.3 px***

### Data Engineer (`data-engineer.csv`) — 10 most common tasks

1. Import raw CSV/TSV/JSON/NDJSON/SQL-dump extract
2. Profile schema quality (`null%`, `blank%`, `distinct`, numeric stats)
3. Trim & normalize `service`, `env`, and stringified `status_code`
4. Parse URLs (`payload_url.parseUri().host` / query params) via GREL
5. Split/join/add/rename/remove columns via Column operations
6. Toggle Rows ↔ Records view — *measured: **2c / 10.5 px** vs OR **2c / 56.0 px***
7. Run read-only analytical SQL (`SELECT * FROM refine_sql_named LIMIT 10`) — *measured: **1c***
8. Use Terminal query console (`sql`, `grel`, `columns`, `help`) & DuckDB diagnostics
9. Redact/pseudonymize `user_email` locally before sharing extracts
10. Sample rows and export Parquet (DuckDB) / JSON / NDJSON / SQL / CSV

---

## 5. UI alignment summary (REFINErs vs. OpenRefine 3.10-SNAPSHOT)

| Workflow element | OpenRefine 3.10-SNAPSHOT | REFINErs (current UI) |
|---|---|---|
| **Start / Import** | Dedicated 3-tab start page (`Create / Open / Import`) | `Import` tab + `+ Import data` CTA inside `Data` view |
| **Facet / Filter** | Left rail (`300px`), multiple stacked boxes | Left rail (`300px`), single active column + collapsible Boolean/Numeric |
| **Undo / Redo** | Left rail tab with operation list + Extract/Apply | Header `Undo`/`Redo` buttons + `Workspace ▾` Extract/Apply/Clear |
| **Column menus** | Nested submenus (`Facet →`, `Edit cells →`, `Edit column →`, `Sort`) | Flat 7-item dropdown (`Text facet`, `Transform`, `Cluster`, `Column ops / rename`, `Sort asc/desc`, `Clear sort`) |
| **Transform dialog** | Modal dialog with live preview & syntax status | Dedicated `Transform` tab with live preview, Profiling, & Column ops |
| **Export** | Header dropdown → immediate download (`122.3 px`) | Header `Export` shortcut → preview tab (`696.6 px`) with 11+ formats |
| **Dark mode** | Light only | `System` / `Light` / `Dark` (`localStorage`-persisted, `0` contrast failures) |
| **Built-in extras** | Requires plugins | `Protect`, `SQL`, `Terminal`, `Profiling`, `AI`, `MARC`, `ORCID`, `ODS`, `RDF` built in |
