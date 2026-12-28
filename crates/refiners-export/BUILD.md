# refiners-export — build & verification note

This crate is a member of the repository root workspace (see the root
`Cargo.toml`). All commands below are run from the repository root.

## Verify

```sh
# Build and run the exporter tests
cargo test -p refiners-export

# Lint (optional; requires the clippy component)
cargo clippy -p refiners-export -- -D warnings

# Browser/WASM compatibility check (Track B wiring)
cargo check -p refiners-export --target wasm32-unknown-unknown
```

## Wasm compatibility

All dependencies are pure Rust and expected to compile for
`wasm32-unknown-unknown`:

- `csv` — already a refiners-core dependency, which targets wasm.
- `minijinja` — pure Rust; the project itself ships a WASM build (its
  online playground). No default feature used here is native-only.
- `serde_json` (+ `indexmap` via `preserve_order`) — pure Rust.
- `rust_xlsxwriter` — pure Rust; `Workbook::save_to_buffer` exists
  precisely so workbooks can be produced without a filesystem (wasm).
- `tar` + `flate2` — pure Rust; `flate2` defaults to the `miniz_oxide`
  backend, no C library involved.
- `refiners-core` — target-agnostic by design.

Run the `cargo check -p refiners-export --target wasm32-unknown-unknown`
command above before wiring this crate into the browser build; if any
dependency turns out to be native-only, the exporters can be gated behind
a native-only feature in the crate that consumes them.

## Dependency notes

- `minijinja = "3"` resolves to 3.1.x; the API used here
  (`Environment::empty`, `render_str`, `set_auto_escape_callback`,
  `set_undefined_behavior`, `set_fuel`, `add_filter`, `add_test`,
  `Value::from_pairs`, `Value::from`, `Error::new`) was checked against
  the vendored 3.1.0 sources. The `fuel` feature is enabled for
  `Environment::set_fuel`, the templating exporter's runaway-loop
  guard. The environment is built with `Environment::empty()` plus an
  explicit filter/test allowlist rather than `Environment::new()`.
- `serde_json` uses the `preserve_order` feature so JSON export keeps
  grid column order in row objects.
- `rust_xlsxwriter = "0.104"` (version verified against crates.io); the
  API used here (`Workbook::new`, `add_worksheet`, `set_name`,
  `write_string`/`write_number`/`write_boolean`, `save_to_buffer`) was
  verified against the vendored 0.104.0 sources — note `RowNum = u32`
  but `ColNum = u16`.
- `tar = "0.4"` and `flate2 = "1"` build the project archive
  (`.tar.gz`); only `Header::new_gnu`/`set_path`/`set_size`/`set_mode`/
  `set_cksum`, `Builder::append`/`finish`/`into_inner` and
  `GzEncoder::new`/`finish` are used (verified against the vendored
  tar 0.4.47 / flate2 1.1.11 sources).
- `csv = "1"` is retained for the public `ExportError::Csv` variant,
  but the CSV exporter writes records directly: the crate's `Writer`
  applies one `QuoteStyle` to the whole writer, while spreadsheet-formula
  neutralization needs per-field forced quoting. The hand-rolled writer
  mirrors the csv-core 0.1.13 default quoting rules exactly (verified
  against the vendored sources).
- No `serde` derive dependency: JSON output is built directly on
  `serde_json::Value`, and the minijinja context is built from
  `minijinja::Value` directly.
- Dev-dependency `zip` (default features off, `deflate-flate2-zlib-rs`)
  is used exclusively by the xlsx exporter tests to open the `.xlsx`
  output as a zip container; it never ships in the wasm bundle. API
  verified against the vendored zip 9.10.0 sources (`ZipFile::name()`
  returns `ZipResult<Cow<str>>`).
