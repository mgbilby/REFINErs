//! Benchmark support library for `refine-bench`.
//!
//! Currently this is the deterministic synthetic data generator shared by
//! every benchmark target ([`datagen`]). The same generator is mirrored
//! byte-for-byte by `scripts/generate_datasets.sh` (awk), so the REFINErs
//! criterion benches and the OpenRefine HTTP driver run on identical data.

pub mod datagen;
