//! REFINErs browser UI shell — a dioxus 0.7 web app over `refiners-core`.
//!
//! Build with `bash crates/refiners-app/build.sh` (uses trunk; see
//! build.sh for the required tools and install commands). Serve the
//! resulting `crates/refiners-app/dist/` with any static server (e.g.
//! `devserver --dir crates/refiners-app/dist`).
//!
/// Entry point for the wasm32 web build (built by trunk via index.html).
#[cfg(target_arch = "wasm32")]
fn main() {
    dioxus::launch(refiners_app::app::app);
}

/// Host builds (e.g. `cargo build --workspace`) compile this stub so the
/// workspace stays green; the real app only runs in the browser.
#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!(
        "refiners-app is a wasm32 browser app. Build it with:\n  \
         bash crates/refiners-app/build.sh\n\
         (requires trunk: cargo install trunk --locked)"
    );
}
