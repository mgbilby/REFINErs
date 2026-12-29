# Benchmarking — REFINErs criterion targets

Dense reference: what each criterion target measures, at which scales, and how to run it.
A number is citable only with the commit SHA it was measured at; full runs are
executed against the target release commit. Smoke-pass output (`scripts/bench_core.sh`) goes to the gitignored
`scripts/results/` by default (override with `BENCH_SMOKE_OUT`).

Known `--quick` caveats: slow single-iteration targets (`fetch_url_bench`,
`grel_expr_bench`, and occasionally `import_bench` 1M-row cases on loaded hosts) can panic
in criterion for insufficient samples — re-run them without `--quick`. `history_bench`
1M-row cases need more than 8 GiB RAM (OOM-killed on a 7.6 GiB host; the 10K/100K cases
pass).

## Criterion targets

The manifest declares **22 targets**.

| Target | Measures | Scales | Run command |
|---|---|---|---|
| `import_bench` | refiners-core importers: `import_csv`, `import_json`, `import_xml`, `import_fixed_width`, `import_multiple`, `import_xls` (incl. ODS via hand-rolled stored-zip fixture), `import_rdf`, `import_sql` | CSV 10K/100K/1M rows; JSON/XML/fixed-width 10K/100K; multi-file (4 parts) 10K/100K/1M; xls/rdf/sql groups 10K/100K; `import_ods` 10K/100K | `cargo bench --manifest-path crates/bench/Cargo.toml --bench import_bench` |
| `facet_bench` | refiners-core `text_facet` (`name`, `city`) and `numeric_facet` (`age`, `score`); `blank_facet`/`duplicates_facet`/`word_facet`/`text_length_facet` (10K/100K/1M) | 10K/100K/1M rows | `cargo bench --manifest-path crates/bench/Cargo.toml --bench facet_bench` |
| `grel_bench` | refiners-core `eval` (single cell) and `transform_column`; expressions `trim_lower`, `if_blank`, `cells_city` | single-cell eval on 10K grid; transforms 10K/100K/1M rows | `cargo bench --manifest-path crates/bench/Cargo.toml --bench grel_bench` |
| `history_bench` | refiners-core `History` execute/undo/redo round-trips, `Operation::MassEdit`, new-ops group (BlankDown/FillDown/FlagRows/StarRows/JoinMultiValuedCells), `history_remove_columns` (RemoveColumns), `history_recon_ops` (mass_set_recon / match_to_best_candidate / discard_judgments), single-op overhead | round-trips 10K/100K/1M rows; remove_columns 10K/100K/1M; recon ops 10K/100K; `transform_matching_rows` (facet-selection mass edit, ~8% value subset on city, toUppercase on name, 10K/100K/1M); single-op on 1M grid | `cargo bench --manifest-path crates/bench/Cargo.toml --bench history_bench` |
| `batch_bench` | refiners-core `Operation::Batch` execute/undo vs individual-op baseline; MassEdit inners (write-back shape) | SetCell N=100/1K/10K (batch vs individual); MassEdit 1K/10K/100K total changes | `cargo bench --manifest-path crates/bench/Cargo.toml --bench batch_bench` |
| `export_bench` | refiners-export `export_csv`/`export_json`/`export_html`/`export_sql`/`export_template`/`export_xlsx`/`export_project_archive`; `marc_iso2709`/`marc_unimarc`/`marc_alephseq` (MARC-shaped grid fixture, 1K/10K/100K records); `rdf_ntriples` (refiners-core `grid_to_ntriples`, 10K/100K — capped: ~700 bytes/row output) | csv/json/html/sql/archive 10K/100K/1M; template 10K; xlsx 10K/100K | `cargo bench --manifest-path crates/bench/Cargo.toml --bench export_bench` |
| `cluster_bench` | refiners-core `Keyer::key`, `Distance::distance`, `cluster_column`, `cluster_column_knn` | keyer/distance micro 10K values; `cluster_column` 10K/100K/1M; kNN 10K/100K blocked + 10K unblocked | `cargo bench --manifest-path crates/bench/Cargo.toml --bench cluster_bench` |
| `distance_bench` | refiners-core strsim-backed distance costs: JaroWinkler/SorensenDice kNN-style pairwise loops, `Distance::distance` micro pairs (3 distances × 3 pair kinds), full-distance Levenshtein reference (no band) | pairwise 1K/10K pairs over datagen surnames; micro per-call | `cargo bench --manifest-path crates/bench/Cargo.toml --bench distance_bench` |
| `recon_bench` | refiners-core recon client pure paths: manifest parse, `build_query_batch`, `parse_response_batch`, candidate scoring, `form_encode`/`form_decode` (no network) | query build 10K/100K; response parse 1K/10K/100K; scoring 10K/100K; form encode/decode 1K/10K/100K | `cargo bench --manifest-path crates/bench/Cargo.toml --bench recon_bench` |
| `marc_bench` | refiners-core `import_marc`: ISO 2709 streaming, gzip decode path, MARCXML/MARCJSON whole-doc | ISO 2709 1K/10K/100K records; gzip 10K; MARCXML/MARCJSON 10K; dual records/s + bytes/s | `cargo bench --manifest-path crates/bench/Cargo.toml --bench marc_bench` |
| `fetch_url_bench` | refiners-core `plan_url_fetches` (per-row GREL URL planning; no network) | 1K/10K/100K rows | `cargo bench --manifest-path crates/bench/Cargo.toml --bench fetch_url_bench` |
| `project_json_bench` | refiners-core `parse_project_grid_json` with reserved `flagged`/`starred` row keys | 10K/100K rows | `cargo bench --manifest-path crates/bench/Cargo.toml --bench project_json_bench` |
| `export_flags_bench` | refiners-export `export_json`/`export_project_archive` reserved-key (`flagged`/`starred`) emission overhead, plain vs flagged grids; output bytes/s | 10K/100K rows; dual rows/s + output-bytes/s | `cargo bench --manifest-path crates/bench/Cargo.toml --bench export_flags_bench` |
| `keyer_bench` | refiners-core `Keyer::key` for all six keyers (fingerprint, n-gram, Cologne, Daitch-Mokotoff, Beider-Morse, Metaphone3) over a surname vector | 1K surnames (German umlaut + diacritic cases) | `cargo bench --manifest-path crates/bench/Cargo.toml --bench keyer_bench` |
| `grel_expr_bench` | refiners-core `eval` per-row loops: arithmetic, string concat, regex replace, `rowAt` cross-row access | 4 expressions × 10K/100K rows | `cargo bench --manifest-path crates/bench/Cargo.toml --bench grel_expr_bench` |
| `grel_functions_bench` | refiners-core GREL function library: 40 per-function cases across the registered functions | per case definitions in target source | `cargo bench --manifest-path crates/bench/Cargo.toml --bench grel_functions_bench` |
| `sparql_bench` | SPARQL SELECT parse cost via `parse_select_query`, 7 representative query shapes (6 taken verbatim from core tests, 1 composed); `sparql_to_sql` group (translation cost, shapes taken verbatim from core tests incl. regex FILTER, OPTIONAL/LEFT JOIN); parse size-scaling ~1KB/4KB/16KB | per-query micro, single scale | `cargo bench --manifest-path crates/bench/Cargo.toml --bench sparql_bench` |
| `profiling_bench` | column profiling via `profile_column`/`profile_grid` | name+score columns @ 10K/100K/1M, profile_grid @ 10K/100K | `cargo bench --manifest-path crates/bench/Cargo.toml --bench profiling_bench` |
| `arrow_ipc_bench` | Arrow IPC round-trip (`grid_to_record_batch`/`record_batch_to_grid`, refiners-core `arrow-ipc` feature enabled in bench Cargo.toml) | encode/decode/roundtrip @ 10K/100K | `cargo bench --manifest-path crates/bench/Cargo.toml --bench arrow_ipc_bench` |
| `sort_bench` | `compare_cell_values`, `sorted_row_indices` (single/multi-key), and materializing `sort_rows` | comparator micro; indices 10K/100K/1M single-key and 10K/100K multi-key; materialized 10K/100K | `cargo bench --manifest-path crates/bench/Cargo.toml --bench sort_bench` |
| `ops_bench` | Case conversion, cast, fill, replace, merge, split, search/filter, dedup and cross-grid join modules | materializing operations 10K/100K; read-only search/duplicate detection 10K/100K/1M; many-to-many join 1K×1K | `cargo bench --manifest-path crates/bench/Cargo.toml --bench ops_bench` |
| `web_dto_bench` | refiners-web wire paths: `grid_json` serialize / `parse_grid` parse (output/input bytes throughput); `parse_history` / `restore_history` / `load_history` over SetCell ops on a fixed 1K-row grid | 10K/100K rows; wire paths 1K/10K/100K ops | `cargo bench --manifest-path crates/bench/Cargo.toml --bench web_dto_bench` |

## Suite commands and artifacts

| Operation | Command / artifact |
|---|---|
| Full criterion suite | `cargo bench --manifest-path crates/bench/Cargo.toml` |
| Single target | `cargo bench --manifest-path crates/bench/Cargo.toml --bench <target>` (names in the table above) |
| Smoke pass | append `-- --quick` to any bench command |
| Compile check only | `cargo bench --manifest-path crates/bench/Cargo.toml --no-run` |
| Generate datasets | `bash scripts/generate_datasets.sh` |
| Rust/awk generator cross-check | `cargo run --manifest-path crates/bench/Cargo.toml --bin dump_datasets -- /tmp/rust-data` then `diff -r /tmp/rust-data scripts/data` |
| OpenRefine driver | `bash scripts/bench_or.sh --base-url http://127.0.0.1:3333 --reps 1` |
| Native server driver | `python3 scripts/bench_srv.py --profile exhaustive` |
| Head-to-head comparison runner | `bash scripts/bench_all.sh --exhaustive --tag <name> --with-srv` (supports `--only-1m`, `--fill-missing`, `--only-failed`) |
| Published comparison reports | `bench/benchmarks_vm1_exhaustive.md`, `bench/benchmarks_vm2_exhaustive.md` (and `common`/`dev` reports in `bench/`) |
| Full orchestrator run (Criterion + OpenRefine) | `bash scripts/run_benchmarks.sh` |
| Criterion HTML report | `crates/bench/target/criterion/report/index.html` |
| Raw estimates | `crates/bench/target/criterion/<group>/<case>/<size>/new/estimates.json` |
| Combined report | `scripts/results.md` (generated by the orchestrator) |
| Script-level reference | `scripts/README.md` (datasets, prerequisites, driver caveats) |

## Measurement conditions and results contract

| Topic | Value |
|---|---|
| Tool | criterion 0.5.1, release (bench) profile, `sample_size(10)`, mean point estimate |
| Host | record the actual host CPU/RAM with any measurement |
| Results contract | a number is citable only with the commit SHA it was measured at |
| n/a cases | template: default/WASM `16 MiB` output cap (row-scaled fuel up to `256M`); native `refiners-srv` uses `export_template_with_cap` (`256 MiB`) and covers 1M rows; xlsx/ods: workbook memory at 1M; kNN: quadratic within blocks |
| OpenRefine side | measured headlessly against a live OpenRefine 3.10.x via `scripts/bench_or.sh` and `scripts/bench_all.sh` (results in `bench/benchmarks_vm1_*.md` and `bench/benchmarks_vm2_*.md`); Criterion itself measures Rust-only targets, and HTTP round-trips are not strict controlled equivalents of in-process native timings — compare orders of magnitude |
