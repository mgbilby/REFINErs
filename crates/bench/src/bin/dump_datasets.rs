//! Writes the synthetic benchmark datasets to a directory, using the
//! Rust generator in [`refine_bench::datagen`].
//!
//! Usage:
//!
//! ```sh
//! cargo run --manifest-path crates/bench/Cargo.toml --bin dump_datasets -- <out-dir>
//! ```
//!
//! The output must be byte-identical to what
//! `scripts/generate_datasets.sh` produces in `scripts/data/`; verify
//! with `diff -r <out-dir> scripts/data/`. This cross-check guards the
//! awk/Rust generator parity that the benchmark comparison relies on.

use std::path::PathBuf;

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("scripts/data"));
    std::fs::create_dir_all(&out_dir).expect("create output directory");

    for (rows, label) in [
        (10_000usize, "customers_10k.csv"),
        (100_000, "customers_100k.csv"),
        (1_000_000, "customers_1m.csv"),
    ] {
        let csv = refine_bench::datagen::generate_csv(rows);
        let path = out_dir.join(label);
        std::fs::write(&path, &csv).expect("write dataset");
        eprintln!("wrote {} ({} data rows, {} bytes)", path.display(), rows, csv.len());
    }
}
