# Benchmarking scripts — REFINErs vs OpenRefine

## Scripts

| Script / utility | Purpose | Output |
|---|---|---|
| `scripts/generate_datasets.sh` | Generates deterministic CSV datasets with awk | `scripts/data/customers_{10k,100k,1m}.csv` |
| `scripts/generate_exhaustive_fixtures.py` | Generates 10K TSV/JSON/XML/XLSX/ODS fixtures from `customers_10k.csv` for `--exhaustive` | `scripts/data/customers_10k.{tsv,json,xml,xlsx,ods}` |
| `scripts/bench_or.sh` | Headlessly times OpenRefine 3.10.x via curl (`--profile common\|dev\|exhaustive`, `--sizes`, `--only-metrics`) | `RESULT\|<dataset>\|<metric>\|<seconds>` lines |
| `scripts/bench_io.sh` | Headlessly times public `https://mgbilby.github.io/REFINErs/` via Playwright (`--profile common\|dev\|exhaustive`, `--scales`, `--only-metrics`) | `UI_RESULT\|<dataset>\|<metric>\|<ms>` lines |
| `scripts/bench_ui.sh` | Starts local `devserver` and benchmarks `crates/refiners-app/dist` via Playwright (`--profile common\|dev\|exhaustive`, `--scales`, `--only-metrics`) | `UI_RESULT\|<dataset>\|<metric>\|<ms>` lines |
| `scripts/bench_all.sh` | Orchestrates OpenRefine, REFINErs.io, REFINErs.ui, and optional `--with-srv` under `--common`, `--dev`, or `--exhaustive` into unified comparison tables (all ms); supports `--only-1m`, `--fill-missing`, and `--only-failed` | `bench/benchmarks_{common,dev,exhaustive}.md` (or `--tag <name>`) |
| `scripts/run_benchmarks.sh` | Legacy Criterion + OpenRefine orchestrator | Logs, driver output, `scripts/results.md` |
| `scripts/bench_core.sh` | Quick smoke pass over every criterion target (`--quick`, fast-first, graceful FAILED rows); derives targets from `crates/bench/Cargo.toml` at runtime; `--sha` stamps citable output, `--only` runs a subset, `--only-failed` retries only `FAILED` targets from `OUT_MD` | stdout + `scripts/results/bench-smoke-results.md` (gitignored; citable only when `--sha` is passed) |
| `scripts/test_run_benchmarks.sh` | Mocked regression test for `run_benchmarks.sh` (skip-flag and stale-result handling); runs the real orchestrator in a `mktemp` sandbox with a stub `cargo` and stub OpenRefine driver — no network, no repo-state changes | Exit 0 with `ALL SCENARIOS PASSED`, non-zero on any scenario failure |
| `crates/bench/src/bin/dump_datasets.rs` | Writes datasets from the Rust generator | Directory supplied on the command line |

## Tiered Comparison Profiles (`bench_all.sh`)

| Flag | Default output | Scope |
|---|---|---|
| `--common` (default) | `bench/benchmarks_common.md` | 10 most common shared features (`App Start`, `CSV Import`, `Preview expression`, `Transform: trim_lower`, `Undo`, `Redo`, `Text Facet`, `Sort ascending`, `Clustering: fingerprint`, `CSV Export`) |
| `--dev` | `bench/benchmarks_dev.md` | 10K & 100K bottleneck targets where REFINErs.io / REFINErs.ui lag OpenRefine (`App Start`, `CSV Import`, `Preview`, all 4 GREL transforms including `noop`, `Undo`, `Redo`, `Text Facet`, `Numeric Facet`, `Sort`, `Clustering`, `Add column`, `CSV` & `XLSX` exports) |
| `--exhaustive` | `bench/benchmarks_exhaustive.md` | All UI-reachable parallel features (multi-format 10K imports, all GREL transforms, history extract/apply, facets/search, sort & rows/records toggle, column & row ops, all 7 shared clustering algorithms, and real parallel exports including Template & Project Archive) |

## Datasets

| Dataset | Data rows | File |
|---|---:|---|
| Small | 10,000 | `customers_10k.csv` |
| Medium | 100,000 | `customers_100k.csv` |
| Large | 1,000,000 | `customers_1m.csv` |

| Property | Value | Verification |
|---|---|---|
| Columns | `id,name,email,city,age,score,joined,notes` | Fixed generator layout |
| PRNG | Park-Miller MINSTD; seed `123456789`; five draws per row | Fixed generator layout |
| Messy-data cases | Blanks, padded/uppercase names, duplicate names, `N/A` scores, ISO date strings | Fixed generator layout |
| Rust/awk byte identity | Rust `datagen.rs` vs awk `generate_datasets.sh` | Verified by actual run: `dump_datasets` + `diff -r` exit 0 |

## Prerequisites

| Prerequisite | Required for |
|---|---|
| Bash, POSIX awk | Dataset generation and orchestration |
| curl, GNU date | OpenRefine HTTP driver and timing |
| Rust toolchain | Criterion targets and Rust dataset generator |
| OpenRefine 3.10.x at a reachable base URL | OpenRefine driver only |
| `wasm32-unknown-unknown` | Not required for criterion benchmarks |
| node, npm, Python | Not used |

## Criterion targets

The manifest currently declares **22 targets**. `bench_core.sh` derives its target list
from `crates/bench/Cargo.toml`, so newly declared targets are not silently omitted.

| Target | Source | Workload |
|---|---|---|
| `import_bench` | `crates/bench/benches/import_bench.rs` | `import_csv` 10K/100K/1M; `import_json`/`import_xml`/`import_fixed_width` 10K/100K; `import_multiple` (4 parts) 10K/100K/1M; `import_xls` (xlsx round-trip fixture), `import_ods` (hand-rolled stored-zip fixture), `import_rdf_ntriples`, `import_sql_dump` at 10K/100K |
| `facet_bench` | `crates/bench/benches/facet_bench.rs` | `text_facet` `name`/`city`, `numeric_facet` `age`/`score` 10K/100K/1M; `blank_facet` (`name`), `duplicates_facet` (`city`), `word_facet` (`name`), `text_length_facet` (`name`) 10K/100K/1M |
| `grel_bench` | `crates/bench/benches/grel_bench.rs` | Single-cell `eval` (3 expressions) on 10K grid; `transform_column` `trim_lower`/`if_blank`/`cells_city` 10K/100K/1M |
| `history_bench` | `crates/bench/benches/history_bench.rs` | Execute/undo/redo round-trips + `MassEdit` 10K/100K/1M; new-ops group (BlankDown/FillDown/FlagRows/StarRows/Join/RemoveColumn); `history_remove_columns` 10K/100K/1M; `history_recon_ops` (mass_set_recon/match_to_best_candidate/discard_judgments) 10K/100K; `transform_matching_rows` (facet Value selection, ~8% subset) 10K/100K/1M; single-op overhead on 1M grid |
| `export_bench` | `crates/bench/benches/export_bench.rs` | CSV/JSON/HTML/SQL/archive 10K/100K/1M; template 10K; xlsx 10K/100K; `marc_iso2709`/`marc_unimarc`/`marc_alephseq` 1K/10K/100K records; `rdf_ntriples` 10K/100K |
| `cluster_bench` | `crates/bench/benches/cluster_bench.rs` | Keyer/distance micro (10K values); `cluster_column` 10K/100K/1M; kNN Levenshtein/JaroWinkler/SorensenDice blocked + unblocked 10K/100K |
| `recon_bench` | `crates/bench/benches/recon_bench.rs` | Recon client pure paths (no network): manifest parse, query build 10K/100K, response parse 1K/10K/100K, candidate scoring, form encode/decode 1K/10K/100K |
| `marc_bench` | `crates/bench/benches/marc_bench.rs` | `import_marc`: ISO 2709 streaming 1K/10K/100K records, gzip decode 10K, MARCXML/MARCJSON 10K |
| `fetch_url_bench` | `crates/bench/benches/fetch_url_bench.rs` | `plan_url_fetches` (per-row GREL URL planning, no network) 1K/10K/100K |
| `project_json_bench` | `crates/bench/benches/project_json_bench.rs` | `parse_project_grid_json` with reserved `flagged`/`starred` keys 10K/100K |
| `export_flags_bench` | `crates/bench/benches/export_flags_bench.rs` | `export_json`/`export_project_archive` plain vs flagged/starred emission overhead 10K/100K |
| `keyer_bench` | `crates/bench/benches/keyer_bench.rs` | All six keyers (fingerprint, n-gram, Cologne, Daitch-Mokotoff, Beider-Morse, Metaphone3) over 1K surnames |
| `grel_expr_bench` | `crates/bench/benches/grel_expr_bench.rs` | Per-row `eval`: arithmetic, concat, regex replace, `rowAt` × 10K/100K |
| `batch_bench` | `crates/bench/benches/batch_bench.rs` | `Operation::Batch` vs individual SetCell N=100/1K/10K; batch MassEdit 1K/10K/100K changes |
| `distance_bench` | `crates/bench/benches/distance_bench.rs` | JaroWinkler/SorensenDice pairwise 1K/10K; `Distance::distance` micro (3 distances × 3 pair kinds); full-Levenshtein reference |
| `grel_functions_bench` | `crates/bench/benches/grel_functions_bench.rs` | 40 per-function GREL cases in 8 categories, 10K rows |
| `sparql_bench` | `crates/bench/benches/sparql_bench.rs` | `parse_select_query` 7 shapes; `sparql_to_sql` 8 translation shapes; parse size-scaling ~1KB/4KB/16KB |
| `profiling_bench` | `crates/bench/benches/profiling_bench.rs` | `profile_column` `name`/`score` 10K/100K/1M; `profile_grid` 10K/100K |
| `arrow_ipc_bench` | `crates/bench/benches/arrow_ipc_bench.rs` | Arrow IPC encode/decode/roundtrip 10K/100K (refiners-core `arrow-ipc` feature enabled in bench Cargo.toml) |
| `sort_bench` | `crates/bench/benches/sort_bench.rs` | Comparator micro; single-key indices 10K/100K/1M; multi-key indices and materialized sorts 10K/100K |
| `ops_bench` | `crates/bench/benches/ops_bench.rs` | Case/cast/fill/replace/merge/split/search/filter/dedup/join; materializing 10K/100K, read-only search/dedup 10K/100K/1M, many-to-many join 1K×1K |
| `web_dto_bench` | `crates/bench/benches/web_dto_bench.rs` | `grid_json` serialize / `parse_grid` parse 10K/100K rows (output/input bytes throughput); `parse_history` / `restore_history` / `load_history` wire paths at 1K/10K/100K SetCell ops over a fixed 1K-row grid |

## Criterion results

No citable milestone numbers exist yet. Run `scripts/bench_core.sh` for a preliminary
`--quick` pass (output goes to the gitignored `scripts/results/`); per the results contract
in `bench/BENCHMARKING.md` a number is citable only with the commit SHA it was measured at.
Full runs should be executed on the target host and recorded with the commit SHA; current side-by-side comparison reports live in `bench/benchmarks_vm1_exhaustive.md` and `bench/benchmarks_vm2_exhaustive.md`.

## Commands and artifacts

| Operation | Command / artifact |
|---|---|
| Generate datasets | `bash scripts/generate_datasets.sh` |
| Write Rust datasets | `cargo run --manifest-path crates/bench/Cargo.toml --bin dump_datasets -- /tmp/rust-data` |
| Cross-check generators | `diff -r /tmp/rust-data scripts/data` |
| Run full criterion suite | `cargo bench --manifest-path crates/bench/Cargo.toml` |
| Run smoke pass (fixture acceptance before full runs) | `bash scripts/bench_core.sh --sha <commit-sha>` (`--only <t1,t2,...>` for a subset) |
| Run 10-feature comparison (`--common`) | `bash scripts/bench_all.sh --common --or-dir ../OpenRefine --reps 3` (`bench/benchmarks_common.md`) |
| Run dev bottleneck suite (`--dev`) | `bash scripts/bench_all.sh --dev --or-dir ../OpenRefine --reps 3` (`bench/benchmarks_dev.md`) |
| Run full parity suite (`--exhaustive`) | `bash scripts/bench_all.sh --exhaustive --or-dir ../OpenRefine --reps 3` (`bench/benchmarks_exhaustive.md`) |
| Run OpenRefine driver | `bash scripts/bench_or.sh --base-url http://127.0.0.1:3333 --reps 3 --profile common` |
| Run orchestrator (Criterion) | `bash scripts/run_benchmarks.sh` |
| Criterion report | `crates/bench/target/criterion/report/index.html` |
| Raw estimates | `crates/bench/target/criterion/<group>/<case>/<size>/new/estimates.json` |
| Combined report | `scripts/results.md` (generated by `run_benchmarks.sh`) |

## Caveats

| Topic | Caveat |
|---|---|
| OpenRefine comparison | HTTP round-trips are not controlled equivalents of native library timings; compare orders of magnitude |
| Transform alignment | Every OpenRefine transform targets `name`, matching the `name`-context expressions in `crates/bench/benches/grel_bench.rs`; `cells["city"]` maps to `cells["city"].value` |
| Transform decomposition | A transform's time is a fixed dispatch/evaluation floor (measured as `transform_noop`, which writes no cells) plus a write cost per changed cell; subtract the floor before comparing transform totals across sizes |
| Transform semantics | OpenRefine mutates project state and history; `transform_column` returns values without applying them |
| Export alignment | OpenRefine export follows transforms; exporter benches use the original generated grid |
| GREL per-row cost | `transform_column` reparses the expression per row; `eval` builds the engine per call — numbers include that overhead |
| Dataset reuse | The orchestrator reuses existing files based on the 1M file's presence; byte identity requires the explicit cross-check |
| Driver API | Endpoint and payload shapes (CSRF token, create-project redirect, transform payload, preview parameters, export URL/engine, `guessCellValueType`, `get-processes`) are verified against a live OpenRefine 3.10.1 |
| Repeated runs | Each metric is the median of `--reps` runs (default 3); every transform runs on a fresh project because a repeated transform on one project changes no cells |
| Polling and failures | `apply-operations` answers `{"code":"ok"}` synchronously for these operations, and `{"code":"pending"}` is polled via `get-processes` until the project's process list is empty; polling curl errors abort with a non-zero exit, and preview/export failures emit a `FAILED` field that invalidates that timing |
| Orchestrator template | The generated `results.md` template lists all current criterion targets (including `export_bench` and `cluster_bench`), but REFINErs values remain manual TODO placeholders to fill in from the criterion report / estimates.json |
