# Benchmarks — `exhaustive` (`1b96a68`)

- **Profile:** `--exhaustive` (All UI-reachable parallel features across OpenRefine, REFINErs.io, REFINErs.ui, and REFINErs srv)
- **Generated:** `2026-12-29T14:59:20Z` — all timings in **milliseconds (ms)**.

## Hardware & Environment

| Component | Specification |
|---|---|
| **CPU** | Intel(R) Core(TM) i5-8500B CPU @ 3.00GHz (6 CPUs, x86_64) |
| **Memory** | 15,321 MiB RAM + 4,095 MiB swap |
| **OS** | Ubuntu 26.04.1 LTS |
| **Rust** | `rustc 1.101.0 (4fe83d837 2026-12-22)` (commit `1b96a68`) |
| **Java** | `openjdk version "25.0.5.1" 2026-11-17` |
| **Browser** | `Playwright Chromium 161.0.8219.4` |
| **REFINErs.io** | `https://mgbilby.github.io/REFINErs/` |

---

## Parallel Feature Comparison: OpenRefine vs REFINErs.io (`github.io`) vs REFINErs.ui (local) vs REFINErs srv (local)

*`Speedup` = `OpenRefine / REFINErs.ui`; `Speedup (OR/srv)` = `OpenRefine / REFINErs srv` (`> 1.00×` = faster than OpenRefine).*

| Feature / Scale | OpenRefine | REFINErs.io | REFINErs.ui | Speedup | REFINErs srv | Speedup (OR/srv) |
|---|---:|---:|---:|---:|---:|---:|
| **App Start** | 2,002.2 ms | 530.8 ms | 214.4 ms | 9.34× | 20.3 ms | 98.63× |
| **CSV Import — 10K** | 175.0 ms | 132.3 ms | 138.8 ms | 1.26× | 8.3 ms | 21.08× |
| **CSV Import — 100K** | 130.0 ms | 244.8 ms | 243.8 ms | 0.53× | 49.7 ms | 2.62× |
| **CSV Import — 1M** | 1,057.0 ms | — | — | — | 650.0 ms | 1.63× |
| **TSV Import — 10K** | 51.0 ms | 103.9 ms | 85.9 ms | 0.59× | 7.6 ms | 6.71× |
| **JSON Import — 10K** | 473.0 ms | 112.7 ms | 116.1 ms | 4.07× | 73.5 ms | 6.44× |
| **XML Import — 10K** | 791.0 ms | 127.3 ms | 134.6 ms | 5.88× | 61.8 ms | 12.80× |
| **XLSX Import — 10K** | 1,148.0 ms | 165.3 ms | 178.6 ms | 6.43× | 51.1 ms | 22.47× |
| **ODS Import — 10K** | FAILED | 149.1 ms | 153.0 ms | — | 47.5 ms | — |
| **Project Archive Import — 10K** | 17.0 ms | 85.5 ms | 84.8 ms | 0.20× | 8.2 ms | 2.07× |
| **Preview expression — 10K** | 13.0 ms | 13.1 ms | 15.4 ms | 0.84× | 0.4 ms | 32.50× |
| **Preview expression — 100K** | 11.0 ms | 13.7 ms | 16.3 ms | 0.67× | 0.7 ms | 15.71× |
| **Preview expression — 1M** | 29.0 ms | — | — | — | 0.7 ms | 41.43× |
| **Transform: `trim_lower` — 10K** | 106.0 ms | 11.9 ms | 12.4 ms | 8.55× | 13.8 ms | 7.68× |
| **Transform: `trim_lower` — 100K** | 109.0 ms | 14.8 ms | 15.1 ms | 7.22× | 179.0 ms | 0.61× |
| **Transform: `trim_lower` — 1M** | 1,014.0 ms | — | — | — | 1,887.9 ms | 0.54× |
| **Transform: `if_blank` — 10K** | 26.0 ms | 13.0 ms | 12.7 ms | 2.05× | 8.4 ms | 3.10× |
| **Transform: `if_blank` — 100K** | 61.0 ms | 10.5 ms | 16.9 ms | 3.61× | 113.3 ms | 0.54× |
| **Transform: `if_blank` — 1M** | 577.0 ms | — | — | — | 816.1 ms | 0.71× |
| **Transform: `if_lazy` (short-circuit) — 10K** | 60.0 ms | 6.9 ms | 5.5 ms | 10.91× | 2.0 ms | 30.00× |
| **Transform: `if_lazy` (short-circuit) — 100K** | 104.0 ms | 8.0 ms | 10.1 ms | 10.30× | 15.5 ms | 6.71× |
| **Transform: `if_lazy` (short-circuit) — 1M** | 1,109.0 ms | — | — | — | 183.9 ms | 6.03× |
| **Transform: `cells_city` — 10K** | 89.0 ms | 14.0 ms | 11.8 ms | 7.54× | 30.9 ms | 2.88× |
| **Transform: `cells_city` — 100K** | 307.0 ms | 24.1 ms | 25.2 ms | 12.18× | 331.2 ms | 0.93× |
| **Transform: `cells_city` — 1M** | 3,278.0 ms | — | — | — | 2,883.6 ms | 1.14× |
| **Transform: `noop` (floor) — 10K** | 17.0 ms | 13.6 ms | 16.5 ms | 1.03× | 1.9 ms | 8.95× |
| **Transform: `noop` (floor) — 100K** | 51.0 ms | 6.5 ms | 14.9 ms | 3.42× | 15.0 ms | 3.40× |
| **Transform: `noop` (floor) — 1M** | 413.0 ms | — | — | — | 144.2 ms | 2.86× |
| **Undo transform — 10K** | 11.0 ms | 7.1 ms | 12.8 ms | 0.86× | 8.8 ms | 1.25× |
| **Undo transform — 100K** | 19.0 ms | 12.9 ms | 12.9 ms | 1.47× | 91.7 ms | 0.21× |
| **Undo transform — 1M** | 96.0 ms | — | — | — | 855.7 ms | 0.11× |
| **Redo transform — 10K** | 12.0 ms | 12.8 ms | 12.2 ms | 0.98× | 8.8 ms | 1.36× |
| **Redo transform — 100K** | 18.0 ms | 13.1 ms | 13.2 ms | 1.36× | 83.2 ms | 0.22× |
| **Redo transform — 1M** | 98.0 ms | — | — | — | 821.9 ms | 0.12× |
| **History Revert-to-entry — 10K** | 12.0 ms | 8.9 ms | 13.9 ms | 0.86× | 10.4 ms | 1.15× |
| **History Revert-to-entry — 100K** | 26.0 ms | 13.4 ms | 13.4 ms | 1.94× | 107.2 ms | 0.24× |
| **History Revert-to-entry — 1M** | 174.0 ms | — | — | — | 1,359.3 ms | 0.13× |
| **History Extract — 10K** | 20.0 ms | 13.2 ms | 9.3 ms | 2.15× | 3.4 ms | 5.88× |
| **History Extract — 100K** | 10.0 ms | 41.2 ms | 9.3 ms | 1.08× | 30.8 ms | 0.32× |
| **History Extract — 1M** | 10.0 ms | — | — | — | 297.3 ms | 0.03× |
| **History Apply — 10K** | 31.0 ms | 21.6 ms | 22.4 ms | 1.38× | 19.6 ms | 1.58× |
| **History Apply — 100K** | 153.0 ms | 21.9 ms | 22.7 ms | 6.74× | 284.6 ms | 0.54× |
| **History Apply — 1M** | 1,809.0 ms | — | — | — | 1,847.7 ms | 0.98× |
| **Text Facet (`city`) — 10K** | 55.0 ms | 12.3 ms | 14.4 ms | 3.82× | 1.2 ms | 45.83× |
| **Text Facet (`city`) — 100K** | 63.0 ms | 28.9 ms | 26.0 ms | 2.42× | 7.6 ms | 8.29× |
| **Text Facet (`city`) — 1M** | 638.0 ms | — | — | — | 67.2 ms | 9.49× |
| **Numeric Facet (`age`) — 10K** | 34.0 ms | 19.8 ms | 17.0 ms | 2.00× | 0.8 ms | 42.50× |
| **Numeric Facet (`age`) — 100K** | 99.0 ms | 18.7 ms | 17.5 ms | 5.66× | 5.8 ms | 17.07× |
| **Numeric Facet (`age`) — 1M** | 898.0 ms | — | — | — | 49.0 ms | 18.33× |
| **Blank Facet (`notes`) — 10K** | 22.0 ms | 10.2 ms | 12.7 ms | 1.73× | 0.5 ms | 44.00× |
| **Blank Facet (`notes`) — 100K** | 64.0 ms | 13.4 ms | 8.3 ms | 7.71× | 2.4 ms | 26.67× |
| **Blank Facet (`notes`) — 1M** | 536.0 ms | — | — | — | 15.8 ms | 33.92× |
| **Duplicates Facet (`city`) — 10K** | 35.0 ms | 13.3 ms | 13.3 ms | 2.63× | 1.0 ms | 35.00× |
| **Duplicates Facet (`city`) — 100K** | 193.0 ms | 13.2 ms | 12.8 ms | 15.08× | 7.5 ms | 25.73× |
| **Duplicates Facet (`city`) — 1M** | 1,305.0 ms | — | — | — | 66.9 ms | 19.51× |
| **Text Filter / Search (`name`) — 10K** | 13.0 ms | 31.4 ms | 13.2 ms | 0.98× | 3.0 ms | 4.33× |
| **Text Filter / Search (`name`) — 100K** | 11.0 ms | 25.8 ms | 17.4 ms | 0.63× | 25.8 ms | 0.43× |
| **Text Filter / Search (`name`) — 1M** | 11.0 ms | — | — | — | 254.3 ms | 0.04× |
| **Sort ascending (`name`) — 10K** | 76.0 ms | 76.5 ms | 81.4 ms | 0.93× | 2.4 ms | 31.67× |
| **Sort ascending (`name`) — 100K** | 306.0 ms | 123.6 ms | 134.6 ms | 2.27× | 36.5 ms | 8.38× |
| **Sort ascending (`name`) — 1M** | 3,497.0 ms | — | — | — | 630.6 ms | 5.55× |
| **Multi-key sort (`name`, `city`) — 10K** | 72.0 ms | 19.3 ms | 20.6 ms | 3.50× | 3.3 ms | 21.82× |
| **Multi-key sort (`name`, `city`) — 100K** | 479.0 ms | 86.8 ms | 93.4 ms | 5.13× | 55.6 ms | 8.62× |
| **Multi-key sort (`name`, `city`) — 1M** | 5,598.0 ms | — | — | — | 961.1 ms | 5.82× |
| **Rows / Records toggle — 10K** | 14.0 ms | 29.1 ms | 30.6 ms | 0.46× | 0.6 ms | 23.33× |
| **Rows / Records toggle — 100K** | 15.0 ms | 28.0 ms | 29.1 ms | 0.52× | 1.9 ms | 7.89× |
| **Rows / Records toggle — 1M** | 23.0 ms | — | — | — | 20.9 ms | 1.10× |
| **Add column (`name_upper`) — 10K** | 52.0 ms | 8.2 ms | 14.2 ms | 3.66× | 9.8 ms | 5.31× |
| **Add column (`name_upper`) — 100K** | 223.0 ms | 36.0 ms | 36.1 ms | 6.18× | 166.2 ms | 1.34× |
| **Add column (`name_upper`) — 1M** | 2,500.0 ms | — | — | — | 1,927.7 ms | 1.30× |
| **Rename column (`notes`) — 10K** | 13.0 ms | 12.4 ms | 13.1 ms | 0.99× | 9.4 ms | 1.38× |
| **Rename column (`notes`) — 100K** | 12.0 ms | 12.0 ms | 13.2 ms | 0.91× | 86.7 ms | 0.14× |
| **Rename column (`notes`) — 1M** | 11.0 ms | — | — | — | 1,287.7 ms | 0.01× |
| **Move column (`city`) — 10K** | 16.0 ms | 12.7 ms | 8.8 ms | 1.82× | 10.4 ms | 1.54× |
| **Move column (`city`) — 100K** | 18.0 ms | 13.1 ms | 10.7 ms | 1.68× | 160.4 ms | 0.11× |
| **Move column (`city`) — 1M** | 159.0 ms | — | — | — | 1,368.3 ms | 0.12× |
| **Remove column (`notes`) — 10K** | 32.0 ms | 12.8 ms | 13.3 ms | 2.41× | 9.0 ms | 3.56× |
| **Remove column (`notes`) — 100K** | 154.0 ms | 17.3 ms | 17.7 ms | 8.70× | 126.4 ms | 1.22× |
| **Remove column (`notes`) — 1M** | 1,694.0 ms | — | — | — | 1,195.7 ms | 1.42× |
| **Star row — 10K** | 12.0 ms | 9.7 ms | 9.4 ms | 1.28× | 9.7 ms | 1.24× |
| **Star row — 100K** | 11.0 ms | 7.3 ms | 8.1 ms | 1.36× | 91.6 ms | 0.12× |
| **Star row — 1M** | 11.0 ms | — | — | — | 1,353.3 ms | 0.01× |
| **Flag row — 10K** | 11.0 ms | 8.4 ms | 9.2 ms | 1.20× | 9.4 ms | 1.17× |
| **Flag row — 100K** | 10.0 ms | 8.9 ms | 9.2 ms | 1.09× | 88.8 ms | 0.11× |
| **Flag row — 1M** | 10.0 ms | — | — | — | 871.8 ms | 0.01× |
| **Clustering (`fingerprint`) — 10K** | 94.0 ms | 27.7 ms | 24.6 ms | 3.82× | 16.3 ms | 5.77× |
| **Clustering (`fingerprint`) — 100K** | 291.0 ms | 46.1 ms | 41.9 ms | 6.95× | 141.3 ms | 2.06× |
| **Clustering (`fingerprint`) — 1M** | 3,107.0 ms | — | — | — | 1,416.9 ms | 2.19× |
| **Clustering (`ngram-fingerprint`) — 10K** | 84.0 ms | 20.7 ms | 22.0 ms | 3.82× | 16.7 ms | 5.03× |
| **Clustering (`ngram-fingerprint`) — 100K** | 375.0 ms | 36.5 ms | 37.4 ms | 10.03× | 142.0 ms | 2.64× |
| **Clustering (`ngram-fingerprint`) — 1M** | 3,833.0 ms | — | — | — | 1,819.4 ms | 2.11× |
| **Clustering (`cologne-phonetic`) — 10K** | 36.0 ms | 21.2 ms | 22.9 ms | 1.57× | 16.2 ms | 2.22× |
| **Clustering (`cologne-phonetic`) — 100K** | 112.0 ms | 40.3 ms | 40.8 ms | 2.75× | 141.6 ms | 0.79× |
| **Clustering (`cologne-phonetic`) — 1M** | 521.0 ms | — | — | — | 1,882.6 ms | 0.28× |
| **Clustering (`daitch-mokotoff`) — 10K** | 77.0 ms | 33.8 ms | 37.2 ms | 2.07× | 18.7 ms | 4.12× |
| **Clustering (`daitch-mokotoff`) — 100K** | 269.0 ms | 65.2 ms | 64.1 ms | 4.20× | 140.5 ms | 1.91× |
| **Clustering (`daitch-mokotoff`) — 1M** | 1,838.0 ms | — | — | — | 1,917.4 ms | 0.96× |
| **Clustering (`beider-morse`) — 10K** | 1,782.0 ms | 350.7 ms | 369.0 ms | 4.83× | 298.3 ms | 5.97× |
| **Clustering (`beider-morse`) — 100K** | 13,989.0 ms | 638.2 ms | 657.8 ms | 21.27× | 645.2 ms | 21.68× |
| **Clustering (`beider-morse`) — 1M** | FAILED | — | — | — | 2,150.0 ms | — |
| **Clustering (`metaphone3`) — 10K** | 215.0 ms | 33.4 ms | 33.4 ms | 6.44× | 21.9 ms | 9.82× |
| **Clustering (`metaphone3`) — 100K** | 1,161.0 ms | 55.9 ms | 58.4 ms | 19.88× | 147.3 ms | 7.88× |
| **Clustering (`metaphone3`) — 1M** | 7,948.0 ms | — | — | — | 1,913.5 ms | 4.15× |
| **Clustering (`kNN Levenshtein`) — 10K** | 333.0 ms | 77.1 ms | 81.6 ms | 4.08× | 28.7 ms | 11.60× |
| **Clustering (`kNN Levenshtein`) — 100K** | 1,009.0 ms | 170.2 ms | 188.1 ms | 5.36× | 188.3 ms | 5.36× |
| **Clustering (`kNN Levenshtein`) — 1M** | 5,964.0 ms | — | — | — | 1,909.1 ms | 3.12× |
| **CSV Export — 10K** | 57.0 ms | 64.5 ms | 58.8 ms | 0.97× | 2.3 ms | 24.78× |
| **CSV Export — 100K** | 125.0 ms | 129.3 ms | 127.9 ms | 0.98× | 24.2 ms | 5.17× |
| **CSV Export — 1M** | 1,190.0 ms | — | — | — | 257.9 ms | 4.61× |
| **TSV Export — 10K** | 149.0 ms | 42.3 ms | 42.9 ms | 3.47× | 2.2 ms | 67.73× |
| **TSV Export — 100K** | 737.0 ms | 82.0 ms | 90.8 ms | 8.12× | 25.6 ms | 28.79× |
| **TSV Export — 1M** | 8,056.0 ms | — | — | — | 247.9 ms | 32.50× |
| **HTML Export — 10K** | 104.0 ms | 38.7 ms | 44.1 ms | 2.36× | 7.6 ms | 13.68× |
| **HTML Export — 100K** | 713.0 ms | 163.2 ms | 192.8 ms | 3.70× | 72.8 ms | 9.79× |
| **HTML Export — 1M** | 7,675.0 ms | — | — | — | 763.2 ms | 10.06× |
| **Template Export — 10K** | 26.0 ms | 24.9 ms | 27.4 ms | 0.95× | 15.2 ms | 1.71× |
| **Template Export — 100K** | 106.0 ms | 111.7 ms | 89.6 ms | 1.18× | 193.6 ms | 0.55× |
| **Template Export — 1M** | 947.0 ms | — | — | — | 1,809.3 ms | 0.52× |
| **XLSX Export — 10K** | 501.0 ms | 82.8 ms | 83.4 ms | 6.01× | 30.4 ms | 16.48× |
| **XLSX Export — 100K** | 1,253.0 ms | 452.2 ms | 460.5 ms | 2.72× | 301.0 ms | 4.16× |
| **ODS Export — 10K** | FAILED | 82.5 ms | 101.7 ms | — | 22.9 ms | — |
| **ODS Export — 100K** | FAILED | 572.4 ms | 862.3 ms | — | 213.9 ms | — |
| **SQL Export — 10K** | 103.0 ms | 44.7 ms | 47.3 ms | 2.18× | 7.5 ms | 13.73× |
| **SQL Export — 100K** | 213.0 ms | 167.0 ms | 231.0 ms | 0.92× | 73.3 ms | 2.91× |
| **SQL Export — 1M** | 1,672.0 ms | — | — | — | 716.3 ms | 2.33× |
| **Project Archive Export — 10K** | 93.0 ms | 52.8 ms | 47.1 ms | 1.97× | 10.0 ms | 9.30× |
| **Project Archive Export — 100K** | 510.0 ms | 255.0 ms | 265.1 ms | 1.92× | 105.6 ms | 4.83× |
| **Project Archive Export — 1M** | 5,098.0 ms | — | — | — | 1,041.0 ms | 4.90× |

> **Note (`REFINErs.io` backfill):** Missing `REFINErs.io` cells were populated on `2026-12-30T18:17:48Z` against `https://mgbilby.github.io/REFINErs/` (`v0.2.0`, `--reps 1`) from `mmi` (Intel(R) Core(TM) i5-8500B CPU @ 3.00GHz, `Linux x86_64`, `Chromium`). All other columns reflect the original `vm2` run above.
