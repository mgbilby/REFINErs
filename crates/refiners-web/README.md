# refiners-web

Wasm harness for `refiners-core` in the browser: wasm-bindgen exports, OPFS persistence, and the browser HTTP transports. Part of [REFINErs](https://github.com/mgbilby/REFINErs), an independent Rust engine compatible with OpenRefine workflows.

> **Independent project notice:** REFINErs is an independent community project and is not affiliated with, endorsed by, or sponsored by the OpenRefine project.

## Layout

- `src/lib.rs` — crate root and public module wiring.
- `src/history_json.rs` — grid/history DTO validation and JSON round-trip used by checkpoints.
- `src/projects.rs` — named OPFS projects (save, load, list, delete).
- `src/quota.rs` — OPFS storage quota checks and user-facing quota errors.
- `src/clipboard.rs` — async clipboard write (secure contexts only).
- `src/fs_access.rs` — File System Access API project import/export (Chromium-only).
- `src/ai_transport.rs`, `src/fetch_transport.rs`, `src/recon_transport.rs` — browser `fetch` HTTP transports for the opt-in AI client, URL fetching, and reconciliation (CORS-limited by the browser).

## Crate notes

- Crate types: `cdylib` (the wasm artifact processed by the wasm-bindgen CLI) and `rlib` (so host `cargo test` works).
- `wasm-bindgen` is pinned to `=0.2.130`; the CLI used by `build.sh` must match exactly.
- `static/` holds the web shell assets (`index.html`, `manifest.json`, `sw.js`, `duckdb-glue.js`, `harness.js`, `icon.svg`). The vendored DuckDB-WASM dist in `static/vendor/` (~68 MiB) is committed to the git repository for zero-node builds but **excluded from the crates.io package** (registry 10 MiB upload cap); without it, DuckDB features self-gate as unavailable.

## Links

- [Repository](https://github.com/mgbilby/REFINErs)
- [User guide](https://github.com/mgbilby/REFINErs/blob/main/docs/user-guide.md)
- [Browser app build and PWA notes](https://github.com/mgbilby/REFINErs/blob/main/crates/refiners-app/README.md)
- [License (BSD-3-Clause)](https://github.com/mgbilby/REFINErs/blob/main/LICENSE.md) & [Third-party notices](https://github.com/mgbilby/REFINErs/blob/main/THIRD-PARTY-NOTICES.md)
