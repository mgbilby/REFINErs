//! Ensures the DuckDB-WASM glue JS exists at this crate's root so the
//! `#[wasm_bindgen(module = "/duckdb-glue.js")]` import in
//! `src/duckdb/bindings.rs` resolves in clean clones.
//!
//! The canonical copy lives at `../refiners-web/static/duckdb-glue.js`
//! (that directory is what the static server serves to the browser).
//! The crate-root file is a gitignored build artifact — historically a
//! manually created symlink, which clean clones and plain
//! `cargo check --target wasm32-unknown-unknown` runs did not have.
//! This script recreates it (as a copy) whenever it is missing or
//! differs from the canonical file, so any cargo invocation — check,
//! build, test, trunk — works from a fresh checkout with no manual
//! setup step.

use std::path::Path;

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let crate_root = Path::new(&manifest_dir);
    let canonical = crate_root.join("../refiners-web/static/duckdb-glue.js");
    let artifact = crate_root.join("duckdb-glue.js");

    // Re-run this script when the canonical glue changes so the
    // artifact stays in sync.
    println!("cargo:rerun-if-changed={}", canonical.display());

    if !canonical.exists() {
        // refiners-web not checked out (e.g. packaged sources): leave
        // the resolution error to the wasm-bindgen macro, which reports
        // it with the correct span.
        return;
    }

    let stale = match (std::fs::read(&canonical), std::fs::read(&artifact)) {
        (Ok(want), Ok(have)) => want != have,
        (Ok(_), Err(_)) => true,
        _ => false,
    };
    if stale {
        // Remove a pre-existing symlink first: copying onto a symlink
        // would write through to the canonical file.
        if artifact.symlink_metadata().map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            let _ = std::fs::remove_file(&artifact);
        }
        std::fs::copy(&canonical, &artifact).expect("copy duckdb-glue.js into the crate root");
    }
}
