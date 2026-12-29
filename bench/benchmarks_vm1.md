# Benchmarks (`d167f3a`)

Generated: `2026-12-29T01:49:43Z` — all timings in **milliseconds (ms)**.

## Hardware & Environment

| Component | Specification |
|---|---|
| **CPU** | Intel(R) Xeon(R) CPU @ 2.30GHz (4 CPUs, x86_64) |
| **Memory** | 16,010 MiB RAM + 8,191 MiB swap |
| **OS** | Ubuntu 24.04.5 LTS |
| **Rust** | `rustc 1.100.0 (0ef1bc386 2026-11-09)` (commit `d167f3a`) |
| **Java** | `openjdk version "21.0.13.0.3" 2026-10-24` |
| **Browser** | `Google Chrome 158.0.8127.36` |
| **REFINErs.io** | `https://mgbilby.github.io/REFINErs/` |

---

## Parallel Feature Comparison: OpenRefine vs REFINErs.io (`github.io`) vs REFINErs.ui (local)

*`Speedup` = `OpenRefine / REFINErs.ui` (`> 1.00×` = REFINErs.ui faster than OpenRefine; run with `--with-srv` to include `REFINErs srv`).*

| Feature / Scale | OpenRefine | REFINErs.io | REFINErs.ui | Speedup |
|---|---:|---:|---:|---:|
| **WASM / App Mount** (cold) | — | 854.8 ms | 591.2 ms | — |
| **CSV Import — 10K** | 64.0 ms | 1,045.6 ms | 634.7 ms | 0.10× |
| **CSV Import — 100K** | 270.0 ms | 5,704.0 ms | 3,762.2 ms | 0.07× |
| **CSV Import — 1M** | 2,421.0 ms | — | — | — |
| **Transform: `trim_lower` — 10K** | 43.0 ms | 634.5 ms | 642.3 ms | 0.07× |
| **Transform: `trim_lower` — 100K** | 213.0 ms | 5,513.1 ms | 5,946.8 ms | 0.04× |
| **Transform: `trim_lower` — 1M** | 2,198.0 ms | — | — | — |
| **Transform: `if_blank` — 10K** | 35.0 ms | 660.6 ms | 680.9 ms | 0.05× |
| **Transform: `if_blank` — 100K** | 123.0 ms | 5,805.4 ms | 6,155.7 ms | 0.02× |
| **Transform: `if_blank` — 1M** | 2,273.0 ms | — | — | — |
| **Transform: `cells_city` — 10K** | 85.0 ms | 726.9 ms | 668.3 ms | 0.13× |
| **Transform: `cells_city` — 100K** | 587.0 ms | 5,620.4 ms | 5,878.8 ms | 0.10× |
| **Transform: `cells_city` — 1M** | 6,622.0 ms | — | — | — |
| **Transform: `noop` (floor) — 10K** | 44.0 ms | 516.9 ms | 536.7 ms | 0.08× |
| **Transform: `noop` (floor) — 100K** | 99.0 ms | 4,471.9 ms | 4,660.0 ms | 0.02× |
| **Transform: `noop` (floor) — 1M** | 1,222.0 ms | — | — | — |
| **Undo transform — 10K** | — | 405.2 ms | 422.4 ms | — |
| **Undo transform — 100K** | — | 3,552.8 ms | 3,710.9 ms | — |
| **Preview expression — 10K** | 21.0 ms | 590.0 ms | 645.4 ms | 0.03× |
| **Preview expression — 100K** | 20.0 ms | 4,928.5 ms | 5,302.9 ms | 0.00× |
| **Preview expression — 1M** | 19.0 ms | — | — | — |
| **CSV Export — 10K** | 41.0 ms | 325.3 ms | 228.4 ms | 0.18× |
| **CSV Export — 100K** | 215.0 ms | 1,648.8 ms | 1,806.9 ms | 0.12× |
| **CSV Export — 1M** | 2,162.0 ms | — | — | — |
| **JSON Export — 10K** | 145.0 ms | 243.7 ms | 193.0 ms | 0.75× |
| **JSON Export — 100K** | 1,281.0 ms | 2,048.5 ms | 2,545.1 ms | 0.50× |
| **JSON Export — 1M** | 13,547.0 ms | — | — | — |
| **HTML Export — 10K** | 161.0 ms | 189.7 ms | 182.0 ms | 0.88× |
| **HTML Export — 100K** | 1,345.0 ms | 1,741.0 ms | 1,397.2 ms | 0.96× |
| **HTML Export — 1M** | 13,678.0 ms | — | — | — |
| **XLSX Export — 10K** | 276.0 ms | 346.5 ms | 334.0 ms | 0.83× |
| **XLSX Export — 100K** | 2,431.0 ms | 2,706.3 ms | 2,764.5 ms | 0.88× |
