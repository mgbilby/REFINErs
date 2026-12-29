# Benchmarks — `exhaustive` (`17c3666`)

- **Profile:** `--exhaustive` (All UI-reachable parallel features across OpenRefine, REFINErs.io, REFINErs.ui, and REFINErs srv)
- **Generated:** `2026-12-29T15:05:51Z` — all timings in **milliseconds (ms)**.

## Hardware & Environment

| Component | Specification |
|---|---|
| **CPU** | Intel(R) Xeon(R) CPU @ 2.30GHz (4 CPUs, x86_64) |
| **Memory** | 16,010 MiB RAM + 8,191 MiB swap |
| **OS** | Ubuntu 24.04.5 LTS |
| **Rust** | `rustc 1.100.0 (0ef1bc386 2026-11-09)` (commit `17c3666`) |
| **Java** | `openjdk version "21.0.13.0.3" 2026-10-24` |
| **Browser** | `Google Chrome 158.0.8127.36` |
| **REFINErs.io** | `https://mgbilby.github.io/REFINErs/` |

---

## Parallel Feature Comparison: OpenRefine vs REFINErs.io (`github.io`) vs REFINErs.ui (local) vs REFINErs srv (local)

*`Speedup` = `OpenRefine / REFINErs.ui`; `Speedup (OR/srv)` = `OpenRefine / REFINErs srv` (`> 1.00×` = faster than OpenRefine).*

| Feature / Scale | OpenRefine | REFINErs.io | REFINErs.ui | Speedup | REFINErs srv | Speedup (OR/srv) |
|---|---:|---:|---:|---:|---:|---:|
| **App Start** | 4,244.2 ms | — | 700.9 ms | 6.06× | 62.8 ms | 67.58× |
| **CSV Import — 10K** | 438.0 ms | — | 561.6 ms | 0.78× | 17.6 ms | 24.89× |
| **CSV Import — 100K** | 255.0 ms | — | 748.8 ms | 0.34× | 79.6 ms | 3.20× |
| **CSV Import — 1M** | 2,696.0 ms | — | — | — | 1,208.1 ms | 2.23× |
| **TSV Import — 10K** | 121.0 ms | — | 206.4 ms | 0.59× | 15.1 ms | 8.01× |
| **JSON Import — 10K** | 867.0 ms | — | 256.8 ms | 3.38× | 121.3 ms | 7.15× |
| **XML Import — 10K** | 1,350.0 ms | — | 266.0 ms | 5.08× | 110.9 ms | 12.17× |
| **XLSX Import — 10K** | 2,140.0 ms | — | 381.8 ms | 5.61× | 82.6 ms | 25.91× |
| **ODS Import — 10K** | FAILED | — | 274.2 ms | — | 84.9 ms | — |
| **Project Archive Import — 10K** | 38.0 ms | — | 185.5 ms | 0.20× | 14.6 ms | 2.60× |
| **Preview expression — 10K** | 23.0 ms | — | 24.6 ms | 0.93× | 1.2 ms | 19.17× |
| **Preview expression — 100K** | 17.0 ms | — | 63.6 ms | 0.27× | 1.4 ms | 12.14× |
| **Preview expression — 1M** | 20.0 ms | — | — | — | 1.9 ms | 10.53× |
| **Transform: `trim_lower` — 10K** | 180.0 ms | — | 38.1 ms | 4.72× | 27.1 ms | 6.64× |
| **Transform: `trim_lower` — 100K** | 226.0 ms | — | 61.6 ms | 3.67× | 329.9 ms | 0.69× |
| **Transform: `trim_lower` — 1M** | 2,007.0 ms | — | — | — | 3,246.3 ms | 0.62× |
| **Transform: `if_blank` — 10K** | 55.0 ms | — | 6.4 ms | 8.59× | 15.0 ms | 3.67× |
| **Transform: `if_blank` — 100K** | 110.0 ms | — | 37.0 ms | 2.97× | 200.6 ms | 0.55× |
| **Transform: `if_blank` — 1M** | 1,200.0 ms | — | — | — | 2,164.9 ms | 0.55× |
| **Transform: `if_lazy` (short-circuit) — 10K** | 134.0 ms | — | 7.8 ms | 17.18× | 3.0 ms | 44.67× |
| **Transform: `if_lazy` (short-circuit) — 100K** | 226.0 ms | — | 21.1 ms | 10.71× | 28.5 ms | 7.93× |
| **Transform: `if_lazy` (short-circuit) — 1M** | 1,909.0 ms | — | — | — | 225.8 ms | 8.45× |
| **Transform: `cells_city` — 10K** | 149.0 ms | — | 19.4 ms | 7.68× | 49.9 ms | 2.99× |
| **Transform: `cells_city` — 100K** | 564.0 ms | — | 72.7 ms | 7.76× | 541.8 ms | 1.04× |
| **Transform: `cells_city` — 1M** | 6,244.0 ms | — | — | — | 5,267.9 ms | 1.19× |
| **Transform: `noop` (floor) — 10K** | 31.0 ms | — | 7.3 ms | 4.25× | 3.7 ms | 8.38× |
| **Transform: `noop` (floor) — 100K** | 92.0 ms | — | 9.5 ms | 9.68× | 28.3 ms | 3.25× |
| **Transform: `noop` (floor) — 1M** | 914.0 ms | — | — | — | 257.2 ms | 3.55× |
| **Undo transform — 10K** | 20.0 ms | — | 9.8 ms | 2.04× | 17.2 ms | 1.16× |
| **Undo transform — 100K** | 33.0 ms | — | 17.5 ms | 1.89× | 157.0 ms | 0.21× |
| **Undo transform — 1M** | 210.0 ms | — | — | — | 3,091.8 ms | 0.07× |
| **Redo transform — 10K** | 20.0 ms | — | 10.4 ms | 1.92× | 17.1 ms | 1.17× |
| **Redo transform — 100K** | 34.0 ms | — | 14.4 ms | 2.36× | 149.7 ms | 0.23× |
| **Redo transform — 1M** | 262.0 ms | — | — | — | 1,651.0 ms | 0.16× |
| **History Revert-to-entry — 10K** | 30.0 ms | — | 11.3 ms | 2.65× | 18.3 ms | 1.64× |
| **History Revert-to-entry — 100K** | 48.0 ms | — | 30.6 ms | 1.57× | 197.2 ms | 0.24× |
| **History Revert-to-entry — 1M** | 557.0 ms | — | — | — | 2,848.0 ms | 0.20× |
| **History Extract — 10K** | 22.0 ms | — | 60.8 ms | 0.36× | 5.9 ms | 3.73× |
| **History Extract — 100K** | 17.0 ms | — | 82.4 ms | 0.21× | 56.6 ms | 0.30× |
| **History Extract — 1M** | 17.0 ms | — | — | — | 928.2 ms | 0.02× |
| **History Apply — 10K** | 59.0 ms | — | 54.7 ms | 1.08× | 31.0 ms | 1.90× |
| **History Apply — 100K** | 358.0 ms | — | 93.1 ms | 3.85× | 329.4 ms | 1.09× |
| **History Apply — 1M** | 3,151.0 ms | — | — | — | 5,772.7 ms | 0.55× |
| **Text Facet (`city`) — 10K** | 59.0 ms | — | 27.2 ms | 2.17× | 4.5 ms | 13.11× |
| **Text Facet (`city`) — 100K** | 108.0 ms | — | 74.5 ms | 1.45× | 15.0 ms | 7.20× |
| **Text Facet (`city`) — 1M** | 1,155.0 ms | — | — | — | 125.2 ms | 9.23× |
| **Numeric Facet (`age`) — 10K** | 63.0 ms | — | 31.8 ms | 1.98× | 1.9 ms | 33.16× |
| **Numeric Facet (`age`) — 100K** | 173.0 ms | — | 62.1 ms | 2.79× | 12.5 ms | 13.84× |
| **Numeric Facet (`age`) — 1M** | 1,776.0 ms | — | — | — | 95.8 ms | 18.54× |
| **Blank Facet (`notes`) — 10K** | 39.0 ms | — | 3.6 ms | 10.83× | 1.3 ms | 30.00× |
| **Blank Facet (`notes`) — 100K** | 105.0 ms | — | 18.9 ms | 5.56× | 5.2 ms | 20.19× |
| **Blank Facet (`notes`) — 1M** | 1,081.0 ms | — | — | — | 34.3 ms | 31.52× |
| **Duplicates Facet (`city`) — 10K** | 56.0 ms | — | 9.8 ms | 5.71× | 2.2 ms | 25.45× |
| **Duplicates Facet (`city`) — 100K** | 251.0 ms | — | 30.4 ms | 8.26× | 14.7 ms | 17.07× |
| **Duplicates Facet (`city`) — 1M** | 2,270.0 ms | — | — | — | 122.4 ms | 18.55× |
| **Text Filter / Search (`name`) — 10K** | 24.0 ms | — | 21.8 ms | 1.10× | 6.5 ms | 3.69× |
| **Text Filter / Search (`name`) — 100K** | 21.0 ms | — | 51.6 ms | 0.41× | 43.0 ms | 0.49× |
| **Text Filter / Search (`name`) — 1M** | 22.0 ms | — | — | — | 398.6 ms | 0.06× |
| **Sort ascending (`name`) — 10K** | 175.0 ms | — | 184.1 ms | 0.95× | 4.9 ms | 35.71× |
| **Sort ascending (`name`) — 100K** | 603.0 ms | — | 309.1 ms | 1.95× | 72.2 ms | 8.35× |
| **Sort ascending (`name`) — 1M** | 6,578.0 ms | — | — | — | 1,424.4 ms | 4.62× |
| **Multi-key sort (`name`, `city`) — 10K** | 114.0 ms | — | 50.7 ms | 2.25× | 7.1 ms | 16.06× |
| **Multi-key sort (`name`, `city`) — 100K** | 930.0 ms | — | 203.2 ms | 4.58× | 112.2 ms | 8.29× |
| **Multi-key sort (`name`, `city`) — 1M** | 11,579.0 ms | — | — | — | 2,177.4 ms | 5.32× |
| **Rows / Records toggle — 10K** | 24.0 ms | — | 52.5 ms | 0.46× | 1.4 ms | 17.14× |
| **Rows / Records toggle — 100K** | 27.0 ms | — | 67.9 ms | 0.40× | 4.2 ms | 6.43× |
| **Rows / Records toggle — 1M** | 48.0 ms | — | — | — | 27.8 ms | 1.73× |
| **Add column (`name_upper`) — 10K** | 81.0 ms | — | 19.0 ms | 4.26× | 19.7 ms | 4.11× |
| **Add column (`name_upper`) — 100K** | 410.0 ms | — | 76.3 ms | 5.37× | 295.0 ms | 1.39× |
| **Add column (`name_upper`) — 1M** | 4,826.0 ms | — | — | — | 3,798.1 ms | 1.27× |
| **Rename column (`notes`) — 10K** | 24.0 ms | — | 8.6 ms | 2.79× | 17.0 ms | 1.41× |
| **Rename column (`notes`) — 100K** | 19.0 ms | — | 13.4 ms | 1.42× | 256.7 ms | 0.07× |
| **Rename column (`notes`) — 1M** | 22.0 ms | — | — | — | 1,901.7 ms | 0.01× |
| **Move column (`city`) — 10K** | 27.0 ms | — | 7.4 ms | 3.65× | 25.3 ms | 1.07× |
| **Move column (`city`) — 100K** | 32.0 ms | — | 27.4 ms | 1.17× | 210.5 ms | 0.15× |
| **Move column (`city`) — 1M** | 177.0 ms | — | — | — | 1,708.4 ms | 0.10× |
| **Remove column (`notes`) — 10K** | 68.0 ms | — | 9.0 ms | 7.56× | 24.0 ms | 2.83× |
| **Remove column (`notes`) — 100K** | 273.0 ms | — | 54.4 ms | 5.02× | 290.8 ms | 0.94× |
| **Remove column (`notes`) — 1M** | 2,539.0 ms | — | — | — | 2,092.9 ms | 1.21× |
| **Star row — 10K** | 23.0 ms | — | 14.7 ms | 1.56× | 17.0 ms | 1.35× |
| **Star row — 100K** | 17.0 ms | — | 39.5 ms | 0.43× | 159.5 ms | 0.11× |
| **Star row — 1M** | 21.0 ms | — | — | — | 1,914.7 ms | 0.01× |
| **Flag row — 10K** | 21.0 ms | — | 17.0 ms | 1.24× | 15.5 ms | 1.35× |
| **Flag row — 100K** | 17.0 ms | — | 33.8 ms | 0.50× | 152.8 ms | 0.11× |
| **Flag row — 1M** | 16.0 ms | — | — | — | 1,495.9 ms | 0.01× |
| **Clustering (`fingerprint`) — 10K** | 161.0 ms | — | 48.0 ms | 3.35× | 30.1 ms | 5.35× |
| **Clustering (`fingerprint`) — 100K** | 614.0 ms | — | 172.5 ms | 3.56× | 255.9 ms | 2.40× |
| **Clustering (`fingerprint`) — 1M** | 5,728.0 ms | — | — | — | 2,615.5 ms | 2.19× |
| **Clustering (`ngram-fingerprint`) — 10K** | 143.0 ms | — | 48.1 ms | 2.97× | 30.1 ms | 4.75× |
| **Clustering (`ngram-fingerprint`) — 100K** | 804.0 ms | — | 150.1 ms | 5.36× | 298.0 ms | 2.70× |
| **Clustering (`ngram-fingerprint`) — 1M** | 7,344.0 ms | — | — | — | 4,263.1 ms | 1.72× |
| **Clustering (`cologne-phonetic`) — 10K** | 70.0 ms | — | 43.6 ms | 1.61× | 29.2 ms | 2.40× |
| **Clustering (`cologne-phonetic`) — 100K** | 219.0 ms | — | 166.6 ms | 1.31× | 278.5 ms | 0.79× |
| **Clustering (`cologne-phonetic`) — 1M** | 1,170.0 ms | — | — | — | 3,246.5 ms | 0.36× |
| **Clustering (`daitch-mokotoff`) — 10K** | 138.0 ms | — | 73.3 ms | 1.88× | 32.1 ms | 4.30× |
| **Clustering (`daitch-mokotoff`) — 100K** | 530.0 ms | — | 139.0 ms | 3.81× | 276.6 ms | 1.92× |
| **Clustering (`daitch-mokotoff`) — 1M** | 3,742.0 ms | — | — | — | 3,579.5 ms | 1.05× |
| **Clustering (`beider-morse`) — 10K** | 5,099.0 ms | — | 663.6 ms | 7.68× | 464.9 ms | 10.97× |
| **Clustering (`beider-morse`) — 100K** | 27,064.0 ms | — | 1,290.3 ms | 20.97× | 1,161.1 ms | 23.31× |
| **Clustering (`beider-morse`) — 1M** | FAILED | — | — | — | 4,396.4 ms | — |
| **Clustering (`metaphone3`) — 10K** | 368.0 ms | — | 107.4 ms | 3.43× | 39.2 ms | 9.39× |
| **Clustering (`metaphone3`) — 100K** | 1,875.0 ms | — | 121.3 ms | 15.46× | 399.2 ms | 4.70× |
| **Clustering (`metaphone3`) — 1M** | 12,176.0 ms | — | — | — | 4,795.8 ms | 2.54× |
| **Clustering (`kNN Levenshtein`) — 10K** | 566.0 ms | — | 157.7 ms | 3.59× | 50.1 ms | 11.30× |
| **Clustering (`kNN Levenshtein`) — 100K** | 1,969.0 ms | — | 333.4 ms | 5.91× | 400.5 ms | 4.92× |
| **Clustering (`kNN Levenshtein`) — 1M** | 11,919.0 ms | — | — | — | 4,183.5 ms | 2.85× |
| **CSV Export — 10K** | 90.0 ms | — | 102.8 ms | 0.88× | 5.0 ms | 18.00× |
| **CSV Export — 100K** | 213.0 ms | — | 283.7 ms | 0.75× | 38.2 ms | 5.58× |
| **CSV Export — 1M** | 2,016.0 ms | — | — | — | 428.1 ms | 4.71× |
| **TSV Export — 10K** | 168.0 ms | — | 108.8 ms | 1.54× | 3.9 ms | 43.08× |
| **TSV Export — 100K** | 1,187.0 ms | — | 245.7 ms | 4.83× | 47.1 ms | 25.20× |
| **TSV Export — 1M** | 13,282.0 ms | — | — | — | 435.4 ms | 30.51× |
| **HTML Export — 10K** | 221.0 ms | — | 111.0 ms | 1.99× | 12.7 ms | 17.40× |
| **HTML Export — 100K** | 1,390.0 ms | — | 432.8 ms | 3.21× | 132.2 ms | 10.51× |
| **HTML Export — 1M** | 13,554.0 ms | — | — | — | 1,261.0 ms | 10.75× |
| **Template Export — 10K** | 48.0 ms | — | 112.7 ms | 0.43× | 26.4 ms | 1.82× |
| **Template Export — 100K** | 210.0 ms | — | 255.4 ms | 0.82× | 293.2 ms | 0.72× |
| **Template Export — 1M** | 2,044.0 ms | — | — | — | 2,585.5 ms | 0.79× |
| **XLSX Export — 10K** | 769.0 ms | — | 189.0 ms | 4.07× | 42.4 ms | 18.14× |
| **XLSX Export — 100K** | 2,531.0 ms | — | 961.6 ms | 2.63× | 444.6 ms | 5.69× |
| **ODS Export — 10K** | FAILED | — | 273.4 ms | — | 44.2 ms | — |
| **ODS Export — 100K** | FAILED | — | 1,607.8 ms | — | 444.2 ms | — |
| **SQL Export — 10K** | 212.0 ms | — | 131.0 ms | 1.62× | 11.3 ms | 18.76× |
| **SQL Export — 100K** | 457.0 ms | — | 535.4 ms | 0.85× | 168.4 ms | 2.71× |
| **SQL Export — 1M** | 3,698.0 ms | — | — | — | 1,421.9 ms | 2.60× |
| **Project Archive Export — 10K** | 184.0 ms | — | 97.4 ms | 1.89× | 14.8 ms | 12.43× |
| **Project Archive Export — 100K** | 879.0 ms | — | 634.4 ms | 1.39× | 150.0 ms | 5.86× |
| **Project Archive Export — 1M** | 8,776.0 ms | — | — | — | 1,616.2 ms | 5.43× |
