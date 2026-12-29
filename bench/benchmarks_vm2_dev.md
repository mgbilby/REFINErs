# Benchmarks — `dev` (`4ca8c9b`)

- **Profile:** `--dev` (Strict top REFINErs 100K gaps vs OpenRefine from vm1/vm2 exhaustive bench (history_extract, history_apply, text_filter, mode_toggle, move_column, rename_column, flag_row, undo_transform, cluster_cologne, transform_if_blank, export_rows_csv))
- **Generated:** `2026-12-29T10:01:48Z` — all timings in **milliseconds (ms)**.

## Hardware & Environment

| Component | Specification |
|---|---|
| **CPU** | Intel(R) Core(TM) i5-8500B CPU @ 3.00GHz (6 CPUs, x86_64) |
| **Memory** | 15,321 MiB RAM + 4,095 MiB swap |
| **OS** | Ubuntu 26.04.1 LTS |
| **Rust** | `rustc 1.101.0 (4fe83d837 2026-12-22)` (commit `4ca8c9b`) |
| **Java** | `openjdk version "25.0.5.1" 2026-11-17` |
| **Browser** | `Playwright Chromium 161.0.8219.4` |
| **REFINErs.io** | `https://mgbilby.github.io/REFINErs/` |

---

## Parallel Feature Comparison: OpenRefine vs REFINErs.io (`github.io`) vs REFINErs.ui (local)

*`Speedup` = `OpenRefine / REFINErs.ui` (`> 1.00×` = REFINErs.ui faster than OpenRefine; run with `--with-srv` to include `REFINErs srv`).*

| Feature / Scale | OpenRefine | REFINErs.io | REFINErs.ui | Speedup |
|---|---:|---:|---:|---:|
| **App Start** | 2,034.3 ms | — | 204.9 ms | 9.93× |
| **CSV Import — 10K** | 177.0 ms | — | 113.2 ms | 1.56× |
| **CSV Import — 100K** | 162.0 ms | — | 310.6 ms | 0.52× |
| **Transform: `if_blank` — 10K** | 90.0 ms | — | 39.0 ms | 2.31× |
| **Transform: `if_blank` — 100K** | 86.0 ms | — | 121.1 ms | 0.71× |
| **Undo transform — 10K** | 13.0 ms | — | 35.9 ms | 0.36× |
| **Undo transform — 100K** | 20.0 ms | — | 116.3 ms | 0.17× |
| **History Extract — 10K** | 14.0 ms | — | 60.5 ms | 0.23× |
| **History Extract — 100K** | 11.0 ms | — | 59.6 ms | 0.18× |
| **History Apply — 10K** | 60.0 ms | — | 53.2 ms | 1.13× |
| **History Apply — 100K** | 178.0 ms | — | 139.3 ms | 1.28× |
| **Text Filter / Search (`name`) — 10K** | 16.0 ms | — | 52.3 ms | 0.31× |
| **Text Filter / Search (`name`) — 100K** | 11.0 ms | — | 84.2 ms | 0.13× |
| **Rows / Records toggle — 10K** | 23.0 ms | — | 150.5 ms | 0.15× |
| **Rows / Records toggle — 100K** | 15.0 ms | — | 221.9 ms | 0.07× |
| **Rename column (`notes`) — 10K** | 14.0 ms | — | 53.0 ms | 0.26× |
| **Rename column (`notes`) — 100K** | 12.0 ms | — | 135.6 ms | 0.09× |
| **Move column (`city`) — 10K** | 16.0 ms | — | 43.8 ms | 0.37× |
| **Move column (`city`) — 100K** | 19.0 ms | — | 115.3 ms | 0.16× |
| **Flag row — 10K** | 14.0 ms | — | 61.4 ms | 0.23× |
| **Flag row — 100K** | 11.0 ms | — | 121.6 ms | 0.09× |
| **Clustering (`cologne-phonetic`) — 10K** | 55.0 ms | — | 306.7 ms | 0.18× |
| **Clustering (`cologne-phonetic`) — 100K** | 105.0 ms | — | 430.3 ms | 0.24× |
| **CSV Export — 10K** | 79.0 ms | — | 98.0 ms | 0.81× |
| **CSV Export — 100K** | 117.0 ms | — | 252.1 ms | 0.46× |
