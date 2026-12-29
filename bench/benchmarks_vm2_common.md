# Benchmarks — `common` (`e9d66bd`)

- **Profile:** `--common` (10 most common shared features across OpenRefine, REFINErs.io, and REFINErs.ui)
- **Generated:** `2026-12-29T04:38:05Z` — all timings in **milliseconds (ms)**.

## Hardware & Environment

| Component | Specification |
|---|---|
| **CPU** | Intel(R) Core(TM) i5-8500B CPU @ 3.00GHz (6 CPUs, x86_64) |
| **Memory** | 15,321 MiB RAM + 4,095 MiB swap |
| **OS** | Ubuntu 26.04.1 LTS |
| **Rust** | `rustc 1.101.0 (4fe83d837 2026-12-22)` (commit `e9d66bd`) |
| **Java** | `openjdk version "25.0.5.1" 2026-11-17` |
| **Browser** | `Playwright Chromium 161.0.8219.4` |
| **REFINErs.io** | `https://mgbilby.github.io/REFINErs/` |

---

## Parallel Feature Comparison: OpenRefine vs REFINErs.io (`github.io`) vs REFINErs.ui (local)

*`Speedup` = `OpenRefine / REFINErs.ui` (`> 1.00×` = REFINErs.ui faster than OpenRefine; run with `--with-srv` to include `REFINErs srv`).*

| Feature / Scale | OpenRefine | REFINErs.io | REFINErs.ui | Speedup |
|---|---:|---:|---:|---:|
| **App Start** | — | 305.5 ms | 193.7 ms | — |
| **CSV Import — 10K** | 58.0 ms | 304.1 ms | 132.7 ms | 0.44× |
| **CSV Import — 100K** | 145.0 ms | 1,842.6 ms | 367.5 ms | 0.39× |
| **CSV Import — 1M** | 1,532.0 ms | — | — | — |
| **Preview expression — 10K** | 25.0 ms | 324.2 ms | 42.5 ms | 0.59× |
| **Preview expression — 100K** | 10.0 ms | 2,669.7 ms | 47.1 ms | 0.21× |
| **Preview expression — 1M** | 11.0 ms | — | — | — |
| **Transform: `trim_lower` — 10K** | 53.0 ms | 342.1 ms | 96.9 ms | 0.55× |
| **Transform: `trim_lower` — 100K** | 103.0 ms | 3,194.4 ms | 474.0 ms | 0.22× |
| **Transform: `trim_lower` — 1M** | 1,130.0 ms | — | — | — |
| **Undo transform — 10K** | 26.0 ms | 220.1 ms | 55.0 ms | 0.47× |
| **Undo transform — 100K** | 18.0 ms | 1,878.6 ms | 248.5 ms | 0.07× |
| **Undo transform — 1M** | 89.0 ms | — | — | — |
| **Redo transform — 10K** | 25.0 ms | 212.6 ms | 63.7 ms | 0.39× |
| **Redo transform — 100K** | 18.0 ms | 1,924.3 ms | 261.6 ms | 0.07× |
| **Redo transform — 1M** | 91.0 ms | — | — | — |
| **Text Facet (`city`) — 10K** | 33.0 ms | 160.2 ms | 14.2 ms | 2.32× |
| **Text Facet (`city`) — 100K** | 80.0 ms | 1,461.3 ms | 35.1 ms | 2.28× |
| **Text Facet (`city`) — 1M** | 611.0 ms | — | — | — |
| **Sort ascending (`name`) — 10K** | 45.0 ms | 374.0 ms | 208.3 ms | 0.22× |
| **Sort ascending (`name`) — 100K** | 298.0 ms | 1,974.7 ms | 237.4 ms | 1.26× |
| **Sort ascending (`name`) — 1M** | 3,276.0 ms | — | — | — |
| **Clustering (`fingerprint`) — 10K** | 39.0 ms | 517.5 ms | 367.9 ms | 0.11× |
| **Clustering (`fingerprint`) — 100K** | 264.0 ms | 1,951.4 ms | 465.7 ms | 0.57× |
| **Clustering (`fingerprint`) — 1M** | 2,520.0 ms | — | — | — |
| **CSV Export — 10K** | 19.0 ms | 143.7 ms | 108.0 ms | 0.18× |
| **CSV Export — 100K** | 100.0 ms | 583.6 ms | 289.1 ms | 0.35× |
| **CSV Export — 1M** | 1,013.0 ms | — | — | — |
