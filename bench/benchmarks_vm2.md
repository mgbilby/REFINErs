# Benchmarks (`64c44e4`)

Generated: `2026-12-29T01:59:22Z` — all timings in **milliseconds (ms)**.

## Hardware & Environment

| Component | Specification |
|---|---|
| **CPU** | Intel(R) Core(TM) i5-8500B CPU @ 3.00GHz (6 CPUs, x86_64) |
| **Memory** | 15,321 MiB RAM + 4,095 MiB swap |
| **OS** | Ubuntu 26.04.1 LTS |
| **Rust** | `rustc 1.101.0 (4fe83d837 2026-12-22)` (commit `64c44e4`) |
| **Java** | `openjdk version "25.0.5.1" 2026-11-17` |
| **Browser** | `Playwright Chromium 161.0.8219.4` |
| **REFINErs.io** | `https://mgbilby.github.io/REFINErs/` |

---

## Parallel Feature Comparison: OpenRefine vs REFINErs.io (`github.io`) vs REFINErs.ui (local)

*`Speedup` = `OpenRefine / REFINErs.ui` (`> 1.00×` = REFINErs.ui faster than OpenRefine; run with `--with-srv` to include `REFINErs srv`).*

| Feature / Scale | OpenRefine | REFINErs.io | REFINErs.ui | Speedup |
|---|---:|---:|---:|---:|
| **WASM / App Mount** (cold) | — | 309.9 ms | 200.9 ms | — |
| **CSV Import — 10K** | 70.0 ms | 282.6 ms | 284.9 ms | 0.25× |
| **CSV Import — 100K** | 129.0 ms | 1,868.5 ms | 1,857.1 ms | 0.07× |
| **CSV Import — 1M** | 1,271.0 ms | — | — | — |
| **Transform: `trim_lower` — 10K** | 40.0 ms | 336.9 ms | 349.9 ms | 0.11× |
| **Transform: `trim_lower` — 100K** | 109.0 ms | 3,102.6 ms | 3,189.0 ms | 0.03× |
| **Transform: `trim_lower` — 1M** | 1,058.0 ms | — | — | — |
| **Transform: `if_blank` — 10K** | 39.0 ms | 353.2 ms | 348.6 ms | 0.11× |
| **Transform: `if_blank` — 100K** | 59.0 ms | 3,246.3 ms | 3,212.6 ms | 0.02× |
| **Transform: `if_blank` — 1M** | 602.0 ms | — | — | — |
| **Transform: `cells_city` — 10K** | 72.0 ms | 350.4 ms | 350.7 ms | 0.21× |
| **Transform: `cells_city` — 100K** | 303.0 ms | 3,121.0 ms | 3,207.3 ms | 0.09× |
| **Transform: `cells_city` — 1M** | 3,156.0 ms | — | — | — |
| **Transform: `noop` (floor) — 10K** | 23.0 ms | 273.5 ms | 263.1 ms | 0.09× |
| **Transform: `noop` (floor) — 100K** | 49.0 ms | 2,423.0 ms | 2,380.4 ms | 0.02× |
| **Transform: `noop` (floor) — 1M** | 395.0 ms | — | — | — |
| **Undo transform — 10K** | — | 218.7 ms | 218.7 ms | — |
| **Undo transform — 100K** | — | 1,919.2 ms | 1,918.8 ms | — |
| **Preview expression — 10K** | 20.0 ms | 318.1 ms | 313.0 ms | 0.06× |
| **Preview expression — 100K** | 13.0 ms | 2,688.1 ms | 2,777.2 ms | 0.00× |
| **Preview expression — 1M** | 10.0 ms | — | — | — |
| **CSV Export — 10K** | 46.0 ms | 92.5 ms | 93.1 ms | 0.49× |
| **CSV Export — 100K** | 117.0 ms | 560.0 ms | 563.2 ms | 0.21× |
| **CSV Export — 1M** | 1,170.0 ms | — | — | — |
| **JSON Export — 10K** | 84.0 ms | 112.1 ms | 111.0 ms | 0.76× |
| **JSON Export — 100K** | 751.0 ms | 776.5 ms | 774.5 ms | 0.97× |
| **JSON Export — 1M** | 7,725.0 ms | — | — | — |
| **HTML Export — 10K** | 87.0 ms | 94.9 ms | 94.6 ms | 0.92× |
| **HTML Export — 100K** | 729.0 ms | 618.5 ms | 623.1 ms | 1.17× |
| **HTML Export — 1M** | 7,173.0 ms | — | — | — |
| **XLSX Export — 10K** | 169.0 ms | 186.6 ms | 181.9 ms | 0.93× |
| **XLSX Export — 100K** | 1,334.0 ms | 1,360.7 ms | 1,389.8 ms | 0.96× |
