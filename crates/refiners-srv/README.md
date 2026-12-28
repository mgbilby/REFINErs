# refiners-srv

Authenticated, loopback-only native HTTP/MCP server for [REFINErs](https://github.com/mgbilby/REFINErs), with persistent DuckDB-backed projects. Part of an independent Rust engine compatible with OpenRefine workflows.

> **Independent project notice:** REFINErs is an independent community project and is not affiliated with, endorsed by, or sponsored by the OpenRefine project.
>
> **Not a public application server:** `refiners-srv` refuses non-loopback binds and requires a per-process bearer token printed on startup.

## Layout

- `src/main.rs` — entry point; prints the session bearer token and refuses non-loopback binds.
- `src/auth.rs` — bearer-token authentication for every route.
- `src/routes.rs` / `src/routes/` — HTTP API routes (projects, grid operations, checkpoints).
- `src/state.rs` — server state shared across requests.
- `src/storage.rs` — persistent DuckDB-backed project storage.
- `src/transport.rs` — native HTTP transport implementation for the `refiners-core` clients.
- `src/ai.rs` — opt-in AI endpoints (off by default).
- `src/quotas.rs` — request and storage quota enforcement.

## Cargo features

- `duckdb-native` (default) — persistent DuckDB storage; requires DuckDB 2.0.1 headers/libraries (`DUCKDB_INCLUDE_DIR` / `DUCKDB_LIB_DIR` if not in standard locations).
- Build without native DuckDB: `cargo build -p refiners-srv --no-default-features`.

## Usage

- `cargo run -p refiners-srv -- --data-dir ./refiners-data` — persistent projects in `./refiners-data`.
- `cargo run -p refiners-srv -- --ephemeral` — in-memory, nothing persisted.
- Or install from crates.io: `cargo install refiners-srv`.

## Links

- [Repository](https://github.com/mgbilby/REFINErs)
- [User guide (HTTP/MCP authentication, checkpoints)](https://github.com/mgbilby/REFINErs/blob/main/docs/user-guide.md)
- [License (BSD-3-Clause)](https://github.com/mgbilby/REFINErs/blob/main/LICENSE.md) & [Third-party notices](https://github.com/mgbilby/REFINErs/blob/main/THIRD-PARTY-NOTICES.md)
