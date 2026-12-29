# Benchmarks — `common` (`22041f7`)

- **Profile:** `--common` (10 most common shared features across OpenRefine, REFINErs.io, and REFINErs.ui)
- **Generated:** `2026-12-29T02:48:38Z` — all timings in **milliseconds (ms)**.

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
| **App Start** | 3,745.6 ms | 574.0 ms | 519.2 ms | 7.21× |
| **CSV Import — 10K** | 140.0 ms | 702.4 ms | 634.2 ms | 0.22× |
| **CSV Import — 100K** | 284.0 ms | 4,331.4 ms | 3,517.2 ms | 0.08× |
| **CSV Import — 1M** | 5,781.0 ms | — | — | — |
| **Preview expression — 10K** | 23.0 ms | 667.9 ms | 753.1 ms | 0.03× |
| **Preview expression — 100K** | 21.0 ms | 4,605.4 ms | 4,924.3 ms | 0.00× |
| **Preview expression — 1M** | 21.0 ms | — | — | — |
| **Transform: `trim_lower` — 10K** | 57.0 ms | 639.8 ms | 627.6 ms | 0.09× |
| **Transform: `trim_lower` — 100K** | 227.0 ms | 5,380.8 ms | 5,640.0 ms | 0.04× |
| **Transform: `trim_lower` — 1M** | 1,988.0 ms | — | — | — |
| **Undo transform — 10K** | 27.0 ms | 419.9 ms | 409.1 ms | 0.07× |
| **Undo transform — 100K** | 37.0 ms | 3,384.9 ms | 3,513.7 ms | 0.01× |
| **Undo transform — 1M** | 198.0 ms | — | — | — |
| **Redo transform — 10K** | 23.0 ms | 405.2 ms | 420.2 ms | 0.05× |
| **Redo transform — 100K** | 38.0 ms | 3,417.2 ms | 3,526.2 ms | 0.01× |
| **Redo transform — 1M** | 316.0 ms | — | — | — |
| **Text Facet (`city`) — 10K** | 48.0 ms | 277.3 ms | 317.5 ms | 0.15× |
| **Text Facet (`city`) — 100K** | 118.0 ms | 2,509.9 ms | 2,589.5 ms | 0.05× |
| **Text Facet (`city`) — 1M** | 992.0 ms | — | — | — |
| **Sort ascending (`name`) — 10K** | 98.0 ms | 722.5 ms | 742.6 ms | 0.13× |
| **Sort ascending (`name`) — 100K** | 662.0 ms | 3,864.2 ms | 3,691.4 ms | 0.18× |
| **Sort ascending (`name`) — 1M** | 6,275.0 ms | — | — | — |
| **Clustering (`fingerprint`) — 10K** | 132.0 ms | 916.5 ms | 928.0 ms | 0.14× |
| **Clustering (`fingerprint`) — 100K** | 751.0 ms | 3,506.0 ms | 3,692.6 ms | 0.20× |
| **Clustering (`fingerprint`) — 1M** | 6,171.0 ms | — | — | — |
| **CSV Export — 10K** | 69.0 ms | 342.2 ms | 344.8 ms | 0.20× |
| **CSV Export — 100K** | 281.0 ms | 1,431.6 ms | 1,237.7 ms | 0.23× |
| **CSV Export — 1M** | 1,938.0 ms | — | — | — |
