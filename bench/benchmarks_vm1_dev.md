# Benchmarks — `dev` (`22041f7`)

- **Profile:** `--dev` (REFINErs bottleneck & optimization targets across 10K and 100K, `--reps 1`)
- **Generated:** `2026-12-29T02:55:07Z` — all timings in **milliseconds (ms)**.

## Hardware & Environment

| Component | Specification |
|---|---|
| **CPU** | Intel(R) Xeon(R) CPU @ 2.30GHz (4 CPUs, x86_64) |
| **Memory** | 16,010 MiB RAM + 8,191 MiB swap |
| **OS** | Ubuntu 24.04.5 LTS |
| **Rust** | `rustc 1.100.0 (0ef1bc386 2026-11-09)` (commit `22041f7`) |
| **Java** | `openjdk version "21.0.13.0.3" 2026-10-24` |
| **Browser** | `Google Chrome 158.0.8127.36` |
| **REFINErs.io** | `https://mgbilby.github.io/REFINErs/` |

---

## Parallel Feature Comparison: OpenRefine vs REFINErs.io (`github.io`) vs REFINErs.ui (local)

*`Speedup` = `OpenRefine / REFINErs.ui` (`> 1.00×` = REFINErs.ui faster than OpenRefine; run with `--with-srv` to include `REFINErs srv`).*

| Feature / Scale | OpenRefine | REFINErs.io | REFINErs.ui | Speedup |
|---|---:|---:|---:|---:|
| **App Start** | 3,444.4 ms | 609.9 ms | 542.8 ms | 6.35× |
| **CSV Import — 10K** | 429.0 ms | 645.2 ms | 612.0 ms | 0.70× |
| **CSV Import — 100K** | 406.0 ms | 3,453.1 ms | 3,653.0 ms | 0.11× |
| **Preview expression — 10K** | 30.0 ms | 743.8 ms | 703.0 ms | 0.04× |
| **Preview expression — 100K** | 36.0 ms | 4,548.1 ms | 5,007.4 ms | 0.01× |
| **Transform: `trim_lower` — 10K** | 190.0 ms | 639.7 ms | 642.3 ms | 0.30× |
| **Transform: `trim_lower` — 100K** | 250.0 ms | 5,460.5 ms | 5,892.1 ms | 0.04× |
| **Transform: `if_blank` — 10K** | 45.0 ms | 684.1 ms | 705.3 ms | 0.06× |
| **Transform: `if_blank` — 100K** | 127.0 ms | 5,714.3 ms | 5,915.7 ms | 0.02× |
| **Transform: `cells_city` — 10K** | 155.0 ms | 656.6 ms | 646.2 ms | 0.24× |
| **Transform: `cells_city` — 100K** | 649.0 ms | 5,477.6 ms | 5,604.7 ms | 0.12× |
| **Transform: `noop` (floor) — 10K** | 35.0 ms | 528.6 ms | 512.6 ms | 0.07× |
| **Transform: `noop` (floor) — 100K** | 191.0 ms | 4,385.0 ms | 4,533.8 ms | 0.04× |
| **Undo transform — 10K** | 24.0 ms | 399.1 ms | 389.8 ms | 0.06× |
| **Undo transform — 100K** | 55.0 ms | 3,314.0 ms | 3,423.9 ms | 0.02× |
| **Redo transform — 10K** | 25.0 ms | 389.7 ms | 381.9 ms | 0.07× |
| **Redo transform — 100K** | 58.0 ms | 3,411.8 ms | 3,498.3 ms | 0.02× |
| **Text Facet (`city`) — 10K** | 64.0 ms | 279.6 ms | 266.6 ms | 0.24× |
| **Text Facet (`city`) — 100K** | 187.0 ms | 2,126.8 ms | 2,200.3 ms | 0.08× |
| **Numeric Facet (`age`) — 10K** | 78.0 ms | 248.6 ms | 242.8 ms | 0.32× |
| **Numeric Facet (`age`) — 100K** | 273.0 ms | 2,134.7 ms | 2,215.0 ms | 0.12× |
| **Sort ascending (`name`) — 10K** | 224.0 ms | 690.1 ms | 671.8 ms | 0.33× |
| **Sort ascending (`name`) — 100K** | 1,243.0 ms | 3,255.2 ms | 3,259.3 ms | 0.38× |
| **Clustering (`fingerprint`) — 10K** | 229.0 ms | 809.1 ms | 903.5 ms | 0.25× |
| **Clustering (`fingerprint`) — 100K** | 742.0 ms | 3,092.1 ms | 3,087.2 ms | 0.24× |
| **Add column (`name_upper`) — 10K** | 94.0 ms | 646.2 ms | 603.7 ms | 0.16× |
| **Add column (`name_upper`) — 100K** | 701.0 ms | 5,253.6 ms | 5,376.3 ms | 0.13× |
| **CSV Export — 10K** | 127.0 ms | 331.2 ms | 307.7 ms | 0.41× |
| **CSV Export — 100K** | 282.0 ms | 1,310.4 ms | 1,272.8 ms | 0.22× |
| **XLSX Export — 10K** | 1,240.0 ms | 440.9 ms | 499.5 ms | 2.48× |
| **XLSX Export — 100K** | 2,437.0 ms | 2,987.6 ms | 2,813.0 ms | 0.87× |
