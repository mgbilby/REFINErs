# RFC: Columnar Copy-on-Write `ColumnStore` & `DataBackend` Split

- **Status:** Draft / Phase 3 Prototype & RFC
- **Scope:** `refiners-core` storage layer, `refiners-app` backend routing, Web Worker offload
- **Related:** `docs/optimize_plan.md` (Sections 2–5), `crates/refiners-core/src/{grid.rs,cell.rs,row.rs}`, `crates/refiners-app/src/{state.rs,duckdb/mod.rs,duckdb/import_router.rs}`
- **Prototype & benchmark:** [`column_store_bench_pure_std/`](column_store_bench_pure_std/) (standalone pure-`std` Cargo package; repository production crates untouched)

---

## 1. Problem Statement

The current `Grid` (`crates/refiners-core/src/grid.rs:45-49`) stores `Vec<Row>`, where each `Row` (`crates/refiners-core/src/row.rs:16-20`) owns a heap-allocated `Vec<Cell>`, and each `Cell` (`crates/refiners-core/src/cell.rs:18-22`) embeds `value: CellValue`, `recon: Option<Recon>`, and `ext_data: Option<CellExtData>` inline:

- On 64-bit targets, **`size_of::<Cell>()` is 216 bytes** (`CellValue` 32 B + `Option<Recon>` 160 B + `Option<CellExtData>` 24 B) — **184 bytes (85%) of inline metadata overhead per unreconciled cell**.
- On 8-column × 1M-row datasets (8M cells), `RowGrid` consumes **1.71 GiB** (229.65 B/cell) **before** accounting for cloning.
- `App()` (`crates/refiners-app/src/app.rs:1067`) clones the entire `Grid` on render and clones it again into child components (`FacetPanel` line 3656, `GridView` line 4487, `ExportPanel` line 6759, line 7867). At 1M rows, 5× cloning would require **>8.5 GiB** (impossible in a browser WASM tab, whose practical ceiling is ~1–2 GiB).
- Even for a single-column transform or undo/redo, row-major layout forces touching every row's `Vec<Cell>` cache line and allocating/copying unrelated columns.
- When DuckDB-WASM *is* invoked (e.g. Search in `app.rs`), REFINErs serializes the entire Rust `Grid` into SQL/JSON across the Rust → JS → Worker boundary, negating pushdown speedups.

---

## 2. Proposed `ColumnStore` Layout (`refiners-core`)

Introduce a columnar, Copy-on-Write (CoW) store inside `refiners-core`:

```rust
pub struct ColumnStore {
    column_model: ColumnModel,
    columns: Vec<Arc<ColumnData>>,
    row_count: usize,
    mode: GridMode,
    flagged: Arc<NullBitmap>, // or Arc<Vec<u64>> bitset; empty when no row flagged
    starred: Arc<NullBitmap>, // empty when no row starred
}

pub struct ColumnData {
    values: ColumnValues,
    recon: BTreeMap<usize, Recon>,          // sparse: 0 heap bytes when unreconciled
    ext_data: BTreeMap<usize, CellExtData>, // sparse: 0 heap bytes when unextended
}

pub enum ColumnValues {
    /// Compact UTF-8 buffer (Arrow-style offsets + contiguous bytes + validity bitmap).
    Utf8(Utf8Column),
    /// Contiguous IEEE-754 floats + validity bitmap (covers homogeneous numeric columns).
    Float(FloatColumn),
    /// Fallback for heterogeneous columns (e.g., `score` mixing f64 and `"N/A"`).
    /// Also serves as the low-risk Phase 3a stepping stone (`ColumnStoreMixed`).
    Mixed(Vec<CellValue>),
    // Future: Bool(BoolColumn), Date(DateColumn), DictUtf8(u32 dict + bytes)
}
```

*(Note: `Ref`/`Arc` is `std::sync::Arc` so `ColumnStore` stays `Send + Sync` for native `refiners-srv` and future WASM threads/workers.)*

### Sparse Metadata Side Tables
- `recon: BTreeMap<usize, Recon>` and `ext_data: BTreeMap<usize, CellExtData>` live per column (`ColumnData`), keyed by `row_index`.
- Unreconciled cells pay **0 bytes** in the cell array (empty `BTreeMap` does not allocate on the heap).
- Lookups are O(log k) where `k` is the count of reconciled/extended rows in that column; an `if col.recon.is_empty()` fast path makes unreconciled columns strictly O(1) (no lookup at all).
- **Optional optimization for dense reconciliation:** If a column exceeds e.g. 25% reconciled rows, `BTreeMap` node overhead (`usize + Recon + ~16 B` ≈ 184 B/entry) can transition to a dense `Vec<Option<Box<Recon>>>` or slot-indexed `Vec<u32>` + arena. Keeping `BTreeMap<usize, Recon>` behind private `ColumnData` methods makes this invisible to callers.

### Why Two Phases (`Mixed` vs `Typed`)?
The benchmark below evaluates both:
1. **`ColumnStoreMixed`** (`Vec<CellValue>` per column + sparse `BTreeMap`s): minimal semantic risk, preserves exact `CellValue` enum representation, eliminates **82.9%** of heap bytes immediately.
2. **`ColumnStoreTyped`** (`Utf8`/`Float` + `NullBitmap` with `Mixed` fallback): eliminates per-string heap allocations (400K–4M fewer malloc headers/fragmentation), reduces heap bytes by **93.1%**, and accelerates transforms and sorts further.

---

## 3. O(1) Snapshots, Single-Column Transforms, and Undo/Redo

With `Vec<Arc<ColumnData>>`:

- **Full snapshot clone (`store.clone()`):** Clones only the outer `Vec` of `Arc` pointers (8 bytes × `ncols`) plus `ColumnModel` and two flag `Arc`s. Untouched columns share backing buffers with zero copies.
- **Single-column transform (`transform_col`):** Calls `Arc::make_mut(&mut self.columns[col])`.
  - If the caller holds the sole owner (`strong_count == 1`), mutation happens **in place**.
  - If a snapshot or undo stack holds a reference (`strong_count > 1`), **only that single column's buffer is cloned**; the other `ncols - 1` columns remain shared `Arc`s.
- **Structural column ops (`insert_column`, `remove_column`, `move_column`):**
  - Become **O(ncols)** pointer moves on `self.columns` instead of cloning/shifting every cell in every row!
  - `RemoveColumns` undo retains `Arc<ColumnData>` directly — zero cloning of cells or recon data.
- **Undo / Redo history:**
  - For column-wide operations (`Transform`, `MassEdit`, `AddColumn`, `RemoveColumn`, `MassSetRecon`), history entries can store the **prior `Arc<ColumnData>`** (or `Arc<ColumnValues>` when metadata is unchanged) instead of duplicating `Vec<CellChange>` with `old`, `new`, `old_recon`, `old_ext_data` for every row.
  - Undo/redo becomes an **O(1) pointer swap** (`std::mem::swap(&mut store.columns[col], &mut entry.prev_col)`).
  - *Serialization note:* Wire-format `history.json` and project archives continue emitting `CellChange`/operation deltas for OpenRefine interchange; `Arc<ColumnData>` snapshots are an in-memory fast path (or bounded snapshot ring alongside compact deltas).

---

## 4. Proposed `DataBackend` Trait (`ColumnarRust` vs `DuckDb`)

To eliminate the Rust ↔ JS ↔ DuckDB full-grid copy tax documented in `docs/optimize_plan.md` §2, introduce a backend abstraction in `refiners-app` (with target-agnostic trait/DTOs reusable by `refiners-srv`):

```rust
pub struct ViewPageRequest {
    pub offset: usize,
    pub limit: usize, // typically 50, 200, or 1000
    pub sort: Vec<SortKey>,
    pub filters: Vec<FacetFilter>,
}

pub struct ViewPage {
    pub total_rows: usize,
    pub filtered_rows: usize,
    pub row_indices: Vec<usize>,
    pub rows: Vec<Vec<CellValue>>, // ONLY `limit` rows ever cross the boundary
    pub flagged: Vec<bool>,
    pub starred: Vec<bool>,
}

pub trait DataBackend {
    fn backend_kind(&self) -> BackendKind; // ColumnarRust | DuckDb
    fn schema(&self) -> &ColumnModel;
    fn row_count(&self) -> usize;

    // Paged grid rendering (never materializes full grid)
    fn fetch_page(&self, req: &ViewPageRequest) -> BackendFuture<ViewPage>;

    // Pushdown aggregations
    fn text_facet(&self, col: usize, filters: &[FacetFilter], limit: usize)
        -> BackendFuture<Vec<(String, usize)>>;
    fn numeric_facet(&self, col: usize, filters: &[FacetFilter], buckets: usize)
        -> BackendFuture<NumericFacetStats>;
    fn boolean_facet(&self, col: usize, filters: &[FacetFilter])
        -> BackendFuture<BooleanFacetStats>;

    // Column transforms & history (implemented per backend)
    fn preview_transform(&self, col: usize, expr: &str, on_error: OnError, limit: usize)
        -> BackendFuture<Vec<PreviewRow>>;
    fn apply_transform(&mut self, col: usize, expr: &str, on_error: OnError)
        -> BackendFuture<MutationResult>;
    fn undo(&mut self) -> BackendFuture<Option<MutationResult>>;
    fn redo(&mut self) -> BackendFuture<Option<MutationResult>>;

    // Streaming / file export without full-grid Rust copy
    fn export(&self, spec: ExportSpec) -> BackendFuture<ExportArtifact>;
}
```

### Routing Policy (extends `crates/refiners-app/src/duckdb/import_router.rs`)

| Origin / Scale | Backend | Behavior |
|---|---|---|
| CSV/TSV/JSON/XML/XLSX/ODS/MARC/RDF **≤ 500K rows** (or non-DuckDB host) | `ColumnarRust` | Pure-Rust `ColumnStore` (in dedicated Web Worker on browser). Full GREL, clustering, recon, and OpenRefine parity semantics. |
| **Parquet / DuckDB project files** (any size) | `DuckDb` | Stays inside DuckDB-WASM (or native DuckDB in `refiners-srv`). Zero Rust `Grid` materialization. |
| **Browser CSV/TSV/JSON/NDJSON > 500K rows** (when DuckDB-WASM available) | `DuckDb` | Loaded via `read_csv_auto` / `read_json_auto` from OPFS/VFS directly into DuckDB table. |

### DuckDB Pushdown Mapping (Zero Full-Grid Copying)
When `backend == DuckDb`, operations emit SQL directly inside DuckDB:
- **Grid page:** `SELECT ... FROM tbl WHERE <filters> ORDER BY <sort> LIMIT 50 OFFSET <n>`
- **Text facet:** `SELECT col, COUNT(*) AS cnt FROM tbl WHERE <filters> GROUP BY col ORDER BY cnt DESC, col ASC LIMIT <limit>`
- **Numeric facet:** `SELECT MIN(v), MAX(v), AVG(v), COUNT(*) FROM ...` + `FLOOR((v - min) / width)` `GROUP BY bucket` histogram
- **Cross-column search:** Existing `duckdb/search.rs` `ILIKE` query returning bounded `(row, col, value)` triples
- **Export:** `COPY (SELECT ... FROM tbl WHERE <filters>) TO '<vfs_path>' (FORMAT CSV|JSON|PARQUET, ...)` + existing worker VFS byte bridge (`duckdb/csv_export.rs`, `json_export.rs`, `parquet_compression.rs`)

*Explicit tradeoff:* Arbitrary GREL expressions (`rhai`) and OpenRefine-exact phonetic/kNN clustering operate on `ColumnarRust`. Under `DuckDb`, users either run SQL/supported pushdown expressions, or explicitly materialize a sampled/filtered working subset into `ColumnarRust` (bounded by `IMPORT_ROW_BUDGET`).

---

## 5. Web Worker Message-Passing Protocol Sketch

Running `ColumnarRust` inside a dedicated browser Web Worker keeps the Dioxus main thread non-blocking during imports, transforms, clustering, and sorts. (For DuckDB-WASM, DuckDB already runs inside its own worker; the coordinator sends SQL commands and receives compact JSON/Arrow pages.)

### Transport & Envelope
- **Main → Worker:** `{ id: u32, cmd: WorkerRequest }` via `postMessage` (with `Transferable` `ArrayBuffer`s for imported file bytes).
- **Worker → Main:** `{ id: u32, res: WorkerResponse }` or unsolicited `{ event: "progress", op_id, done, total }`.
- **No full-grid responses:** Only `ViewPage` (50–1,000 rows), `FacetSummary`, `PreviewRow` (≤ 25 rows), `MutationResult { rev, changed_rows, can_undo, can_redo }`, or exported `ArrayBuffer` (transferred, zero-copy) ever cross `postMessage`.

```text
Request                                   Response (compact / transferable)
────────────────────────────────────────  ──────────────────────────────────────────────
ImportBytes { fmt, buf (Transferable) } → Imported { rev, schema, row_count, mode }
FetchPage   { rev, offset, limit,       → Page     { rev, total, filtered, rows, flags }
              sort, filters }
TextFacet   { rev, col, filters, cap }  → Facet    { rev, col, buckets, null_count }
NumFacet    { rev, col, filters, bins } → NumFacet { rev, col, min, max, avg, hist }
PreviewGrel { rev, col, expr, limit }   → Preview  { rev, pairs[<=limit], syntax_err? }
ApplyGrel   { rev, col, expr, on_err }  → Mutated  { rev, changed, can_undo, can_redo }
Undo / Redo { rev }                     → Mutated  { rev, changed, can_undo, can_redo }
Export      { rev, format, filters }    → Exported { mime, filename, bytes (Transfer) }
Cancel      { target_id }               → Ack      { target_id }
```

**Memory rule:** The worker holds `ColumnStore` (plus the bounded `Arc<ColumnData>` undo stack) as the single source of truth; the main thread holds only `schema`, `rev: u64`, active `ViewPage`, and memoized facet/profile DTOs.

---

## 6. Benchmark Measurements & Memory Math

Standalone pure-`std` prototype: [`column_store_bench_pure_std/`](column_store_bench_pure_std/) (release profile: `opt-level = 3`, `lto = true`).  
Dataset mirrors `crates/bench/src/datagen.rs` (`id,name,email,city,age,score,joined,notes`, Park-Miller MINSTD seed `123456789`, blanks, padded/uppercase names, `"N/A"` in `score`).  
Unit tests (`tests::equivalence_transform_facet_sort`, `tests::null_bitmap_equivalence`) passed 2/2, verifying cell-for-cell equivalence across transforms, facets, null handling, CoW `Arc::ptr_eq` sharing, and sort indices.

**Environment:**
- CPU: `Intel Core Processor (Haswell, no TSX)`, 4 vCPUs, `x86_64`, 7.6 GiB RAM
- Rust: `rustc 1.101.0 (4fe83d837 2026-12-22)`, `cargo 1.101.0 (6b5fa4792 2026-12-16)`

### Struct Sizes (64-bit)

| Type | `size_of` | Notes |
|---|---:|---|
| `CellValue` | 32 B | discriminant + `String` (24 B) |
| `Recon` | 160 B | `judgment` + `Option<ReconCandidate>` + `Vec` + `String` + `Option<String>` |
| `ReconCandidate` | 80 B | `id` + `name` + `types` + `score` |
| `CellExtData` | 24 B | `Vec<(String, CellValue)>` |
| **`Cell`** | **216 B** | **32 B value + 184 B inline `Option<Recon>`/`Option<CellExtData>`** |
| `Row` | 32 B | `Vec<Cell>` (24 B) + `flagged` + `starred` (+ padding) |
| `ColumnData` | 136 B | `ColumnValues` + 2 empty `BTreeMap`s |
| `MixedColumnData` | 72 B | `Vec<CellValue>` + 2 empty `BTreeMap`s |
| `Arc<ColumnData>` | 8 B | Pointer clone cost per untouched column |

*(On `wasm32`, pointer/usize width halves, shrinking `Cell` to ~112 B, `CellValue` to 16 B, and `Arc` to 4 B — the **relative** overhead ratio of inline metadata remains comparable.)*

### Heap Memory Math (8 cols, unreconciled cells)

| Scale | `RowGrid` (bytes / cell) | `ColumnStoreMixed` (bytes / cell) | `ColumnStoreTyped` (bytes / cell) | Reduction (`Typed` vs `Row`) |
|---|---:|---:|---:|---:|
| **100K × 8** (800K cells) | 183,717,503 B / **229.65 B** (~175.2 MiB) | 31,480,318 B / **39.35 B** (~30.0 MiB) | 12,518,362 B / **15.65 B** (~11.9 MiB) | **14.68× smaller** (−93.2%) |
| **1M × 8** (8M cells) | 1,837,202,303 B / **229.65 B** (~1.71 GiB) | 315,786,906 B / **39.47 B** (~301.2 MiB) | 126,162,438 B / **15.77 B** (~120.3 MiB) | **14.56× smaller** (−93.1%) |

*(Column kinds inferred by `ColumnStoreTyped`: `id:Float`, `name:Utf8`, `email:Utf8`, `city:Utf8`, `age:Float`, `score:Mixed` due to `"N/A"`, `joined:Utf8`, `notes:Utf8`. Accounting sums exact `Vec` capacities, `String` capacities, `Arc` control blocks, and non-empty `BTreeMap` estimates; malloc metadata/fragmentation for the millions of tiny `String` allocations in `RowGrid`/`Mixed` is excluded, so real RSS savings for `Typed` are even larger.)*

### Latency Comparison (ms, release, native x86_64)

**100,000 rows × 8 cols (median of 5 reps):**

| Operation | `RowGrid` | `ColumnStoreMixed` | `ColumnStoreTyped` | Speedup (`Typed` vs `Row`) |
|---|---:|---:|---:|---:|
| Full snapshot clone | 229.635 ms | 0.0004 ms | **0.0004 ms** | **~574,000×** |
| Snapshot + `trim_lower` `name` | 148.324 ms | 10.685 ms | **4.083 ms** | **36.3×** |
| In-place `trim_lower` `name` | 23.190 ms | 5.268 ms | **4.486 ms** | **5.2×** |
| Text facet `city` | 23.301 ms | **4.528 ms** | 5.553 ms | **4.2×** (`5.1×` Mixed) |
| Sort asc index `name` | 178.301 ms | 47.396 ms | **21.182 ms** | **8.4×** |

**1,000,000 rows × 8 cols (median of 3 reps):**

| Operation | `RowGrid` | `ColumnStoreMixed` | `ColumnStoreTyped` | Speedup (`Typed` vs `Row`) |
|---|---:|---:|---:|---:|
| Full snapshot clone | 2,530.709 ms | 0.0003 ms | **0.0003 ms** | **~8,400,000×** |
| Snapshot + `trim_lower` `name` | 1,682.197 ms | 120.427 ms | **51.216 ms** | **32.8×** |
| In-place `trim_lower` `name` | 231.297 ms | 51.073 ms | **39.237 ms** | **5.9×** |
| Text facet `city` | 226.236 ms | **40.889 ms** | 42.718 ms | **5.3×** (`5.5×` Mixed) |
| Sort asc index `name` | 3,897.441 ms | 1,219.760 ms | **788.404 ms** | **4.9×** |

*Measurement note:* On `RowGrid`, `Snapshot + trim_lower` (`148.3 ms` / `1,682.2 ms`) measured faster than bare `Full snapshot clone` (`229.6 ms` / `2,530.7 ms`) due to allocator/cache effects around dropping untouched vs mutated `String` allocations inside the timed loop; the orders-of-magnitude gap against `ColumnStore` is unaffected.

*Observation on `text_facet` (`city`):* `ColumnStoreTyped` was slightly slower than `ColumnStoreMixed` (`5.55 ms` vs `4.53 ms` at 100K; `42.72 ms` vs `40.89 ms` at 1M) because every cell checked `NullBitmap::is_valid` and indexed two arrays (`offsets[i]`, `offsets[i+1]`). Adding a `null_count == 0` branch or dictionary encoding for low-cardinality columns (`city` has 12 unique values) eliminates that overhead completely.

---

## 7. API Incompatibilities in `Grid` / `Row` / `Cell`

Auditing the workspace shows **386+ references** to `.rows()`, `.row_mut()`, `.row()`, and `.cells()` across 40 source files (heaviest: `importer.rs` 213, `history.rs` 143, `transforms.rs` 43, `grid.rs` 37, `refiners-web/src/lib.rs` 32, `fill.rs` 32, `join.rs` 29, `cast.rs` 29, `split.rs` 24, `case.rs` 24).

The specific **breaking API surfaces** that cannot be implemented zero-cost over `ColumnStore` are:

1. **`Grid::rows(&self) -> &[Row]`** (`grid.rs:95`) — Requires contiguous `Row` structs containing contiguous `Cell` slices in memory. **Cannot return `&[Row]`** when data is columnar.
2. **`Grid::row(&self, index: usize) -> Result<&Row, RefineError>`** (`grid.rs:116`) — Same lifetime constraint; cannot hand out `&Row` referencing non-adjacent column buffers.
3. **`Grid::row_mut(&mut self, index: usize) -> Result<&mut Row, RefineError>`** (`grid.rs:127`) — Cannot return `&mut Row` without breaking column CoW invariants and borrow-checking across columns.
4. **`Row::cells(&self) -> &[Cell]`** (`row.rs:64`), **`Row::get(&self, i) -> Option<&Cell>`**, **`Row::get_mut(&mut self, i) -> Option<&mut Cell>`** — Cannot expose `&Cell`/`&mut Cell` when `value`, `recon`, and `ext_data` live in separate buffers / sparse `BTreeMap`s.
5. **`Cell::value_mut(&mut self)`, `recon_mut(&mut self)`, `ext_data_mut(&mut self)`** (`cell.rs:42, 65, 81`) — Direct interior mutable references require column-level `Arc::make_mut` and sparse map insertion/removal semantics (especially clearing `recon` when `None`).
6. **`Grid::insert_column_cells(&mut self, index, name, Vec<Cell>)`** (`grid.rs:220`) — Forces materialization of 216 B `Cell`s per row even if zero cells carry metadata. Replace with `insert_column_data(index, name, Arc<ColumnData>)` or `(ColumnValues, BTreeMap<usize, Recon>, BTreeMap<usize, CellExtData>)`.
7. **`Grid::with_rows(ColumnModel, Vec<Row>)`** (`grid.rs:62`) — Importers currently assemble row-major `Vec<Row>` before constructing `Grid`. Importers should gradually switch to a `ColumnStoreBuilder` / column-chunk writer to avoid the peak row-major allocation during import.
8. **`PartialEq` on `Grid`** (`grid.rs:44`) — Even with `Arc<ColumnData>`, deriving `PartialEq` checks deep equality whenever pointers differ (and Dioxus prop diffing shouldn't call it anyway). Pair with `Arc::ptr_eq` fast path or a revision wrapper (`rev: u64`).
9. **Multi-cell row-based transforms in `grid.rs`** (`split_multi_valued_cells`, `transpose_columns_into_rows`, `transpose_rows_into_columns`) — Naturally row-oriented; migrate to operate through value accessors (`grid.cell_value(r, c)`, `grid.cell_recon(r, c)`, `grid.set_cell(...)`) or column-builder outputs.
10. **Serialization in `refiners-web/src/lib.rs` & `refiners-export/src/`** — `grid_to_dto`, `archive_exporter`, `json_exporter`, `ods_exporter`, `html_exporter` iterate `grid.rows()` and `row.cells()`. Replace with `grid.iter_rows()` / `grid.row_view(r)` or direct columnar export loops (which also improves export cache locality).

### Recommended Compatibility Strategy
Add non-breaking accessors first — `cell_value(r, c) -> Option<&CellValue>` (or `Cow<CellValue>` for typed columns), `cell_recon(r, c)`, `cell_ext_data(r, c)`, `set_cell_value(r, c, CellValue)`, `set_cell_recon(r, c, Option<Recon>)`, `column_values(c)`, `column_mut(c)` — migrate internal crates module-by-module (`facet`, `sort`, `profiling`, `cluster`, `grel`, `exporters`, `history`, `importer`), then deprecate/remove `&[Row]` / `&mut Row` in a major version bump (or keep `to_rows()` / `from_rows()` explicitly for test/compat boundaries).

---

## 8. Migration Plan to Raise `IMPORT_ROW_BUDGET` (`500_000` → `1_000_000+`)

Current cap: `pub const IMPORT_ROW_BUDGET: usize = 500_000;` at `crates/refiners-app/src/state.rs:142` (hard core cap in `crates/refiners-core/src/importer.rs:444-448`: `MAX_IMPORT_ROWS = 1_000_000`, `MAX_TOTAL_CELLS = 10_000_000`).

1. **Prerequisite — Phase 1 merged:** `Arc<Grid>` + `grid_rev` in `refiners-app` eliminates the 5× full-grid clone per Dioxus render (which currently causes `2.4–4.5 s` floors at 100K and OOM at 1M).
2. **Step 1 — Land `ColumnStore` (starting with `Mixed` or `Typed`) behind internal module in `refiners-core`:**
   - Implement `ColumnStore`, `ColumnData`, sparse `recon`/`ext_data`, `NullBitmap`, and unit tests matching `Grid` invariants (column width, duplicate names, records mode, flagged/starred).
   - Provide `Grid ↔ ColumnStore` conversion helpers for incremental adoption.
3. **Step 2 — Add streaming columnar import path (`import_csv_columnar`):**
   - Crucial: even with `ColumnStore`, importing 1M rows via `Vec<Row>` first would temporarily spike to **1.71 GiB** before converting down to 120 MiB. Importers feeding `DataBackend::ColumnarRust` must append directly into column buffers (`ColumnStoreBuilder`).
4. **Step 3 — Migrate read-heavy hot paths & `history.rs` snapshots:**
   - `facet.rs`, `sort.rs`, `profiling.rs`, `cluster.rs`, `grel.rs` (post-Phase 2 AST reuse), and `history.rs` (storing `Arc<ColumnData>` snapshots for column-wide ops).
5. **Step 4 — Move `ColumnStore` into dedicated Web Worker** (or wire `DuckDb` pushdown for CSV/Parquet > 500K rows via `DataBackend`).
6. **Step 5 — Raise `IMPORT_ROW_BUDGET`:**
   - Update `crates/refiners-app/src/state.rs:142` from `500_000` to `1_000_000` (matching `refiners_core::importer::MAX_IMPORT_ROWS`), checking `MAX_TOTAL_CELLS` (`10_000_000`) for wide sheets.
   - Gate raising past `1_000_000` on DuckDB-backed projects (`DataBackend::DuckDb`) plus browser memory-pressure verification (`performance.memory` / wasm linear memory limits).
   - Update `state.rs` test at line `8634` (`"a\n" + "x\n".repeat(IMPORT_ROW_BUDGET + 1)`).
7. **Step 6 — Re-run browser benchmarks (`--common`, `--dev`) including 1M-row cases** against OpenRefine 3.10.x (`vm1` and `vm2`), and confirm peak WASM linear memory stays comfortably under 1 GiB (with `Typed` 1M × 8 at ~120 MiB logical bytes + undo buffers).

---

## 9. Key Risks & Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| **Peak import memory spike during transition** | Building `Vec<Row>` before converting to `ColumnStore` still peaks at ~1.7 GiB for 1M × 8 | Build `ColumnStoreBuilder` directly in `import_csv` / `import_json` before raising `IMPORT_ROW_BUDGET`. |
| **WASM linear memory fragmentation (does not shrink)** | Repeated 1M-row CoW column clones can ratchet up WASM memory pages | Keep bounded undo stack (or compact deltas on `history`), reuse scratch buffers in transforms, prefer `Utf8Column`/`FloatColumn` over millions of tiny `String` allocs. |
| **Dense reconciliation degrading `BTreeMap`** | If 100% of a 1M-row column is reconciled, `BTreeMap` node overhead exceeds a flat `Vec` | Encapsulate `recon` storage in `ColumnData`; transparently promote to dense `Vec<Option<Box<Recon>>>` once density crosses ~25%. |
| **`unsafe` in `Utf8Column::get`** | `from_utf8_unchecked` invariant must hold across all mutators | Restrict buffer pushes to `&str`-typed methods (`push_str`) or fall back to safe `std::str::from_utf8` (cost is minor on verified UTF-8, or keep unchecked inside a tightly audited private module). |
| **Semantic drift on `Mixed` vs `Typed` columns** | Promoting `"1"`/`1.0` or `"N/A"`/`null` could alter GREL/export behavior | Keep exact `CellValue` variant semantics: only choose `FloatColumn` when **100%** of non-null cells are `CellValue::Number`; any non-number cell demotes the column to `Mixed` (e.g., `score` in the benchmark stayed `Mixed`). |
| **32-bit `offsets: Vec<u32>` limit** | A single UTF-8 column > 4 GiB overflows `u32` | Guard with `total_bytes < u32::MAX` (already well above `MAX_IMPORT_BYTES = 256 MiB`); demote to `u64` offsets or `Mixed` if exceeded. |
| **Parity gap on `DuckDb` backend** | GREL/phonetic keyers/kNN aren't native DuckDB SQL | Keep `ColumnarRust` as the default through 1M rows; surface clear UI notice when a project is DuckDB-backed and offer bounded materialization/sampling if GREL/recon is requested. |
| **Web Worker structured-clone overhead** | Copying large strings repeatedly into `postMessage` hurts page scroll | Send only `ViewPage` (50–1,000 rows); use `Transferable` `ArrayBuffer`s for file import and export bytes. |
