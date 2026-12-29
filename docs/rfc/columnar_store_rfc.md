# RFC: Columnar Copy-on-Write Store & Unified `DataBackend`

- **Status:** Draft (Phase 3 Architecture Scaffold)
- **Scaffold code:** [`crates/refiners-core/src/column_store.rs`](../../crates/refiners-core/src/column_store.rs)
- **Plan reference:** [`docs/optimize_plan.md`](../optimize_plan.md) §4 (Phase 3)
- **Scope note:** No builds, tests, or runtime benchmarks were executed for this scaffold; all byte figures below are **computed ABI struct-layout estimates**, not runtime-measured RSS numbers.

---

## 1. Motivation & Context

REFINErs currently stores every dataset in `Grid` ([`crates/refiners-core/src/grid.rs:45-49`](../../crates/refiners-core/src/grid.rs)), a row-oriented `Vec<Row>` where every `Cell` ([`crates/refiners-core/src/cell.rs:18-22`](../../crates/refiners-core/src/cell.rs)) embeds `Option<Recon>` and `Option<CellExtData>` inline.

At 100K–1M rows, this causes four compounding bottlenecks:
1. **Metadata bloat on every unreconciled cell:** Most datasets reconcile 0–1 columns, yet every cell in every column pays the inline size of `Option<Recon>` and `Option<CellExtData>`.
2. **Deep-clone amplification:** Cloning a `Grid` for snapshots, undo/redo, or DuckDB search clones all rows and cells — even when only one column changed.
3. **Fragmented heap & cache-hostile scans:** `Vec<Row>` allocates one `Vec<Cell>` per row (100K–1M separate allocations). Column scans (`text_facet`, `numeric_facet`, `sorted_row_indices`) stride across full rows instead of reading contiguous buffers.
4. **Rust↔JS↔DuckDB copy tax:** In Search (`crates/refiners-app/src/app.rs:5866-5914`), REFINErs clones the Rust `Grid` and serializes every row into DuckDB-WASM on the fly via `load_grid_batched`, negating DuckDB's query speedup.

---

## 2. Memory Layout Analysis *(Computed Estimates — Not Runtime-Measured)*

> [!NOTE]
> All sizes below are **computed from field definitions assuming standard Rust ABI layout (field reordering + null-pointer niche optimization)** and represent **inline struct array overhead only**. Heap-allocated UTF-8 string bytes, `Vec` over-allocation slack, and allocator metadata are **excluded** because string payload bytes are identical between both representations. Confirm exact sizes with `std::mem::size_of` once builds are enabled.

### 2.1 Struct Size Estimates

| Type | Field breakdown | `x86_64` (64-bit) est. | `wasm32` (32-bit) est. |
|---|---|---:|---:|
| `String` / `Vec<T>` | `(ptr, len, cap)` | 24 B | 12 B |
| `CellValue` | 6 variants; max payload `String` + `f64` (align 8) + discriminant | 32 B | 16 B |
| `ReconCandidate` | `id: String`, `name: String`, `types: Vec<String>`, `score: f64` | 80 B | 48 B |
| `Option<ReconCandidate>` | Niche in `id: String` | 80 B | 48 B |
| `Option<Recon>` | `matched`, `candidates`, `service`, `error`, `judgment` (niche in `service`) | 160 B | 88 B |
| `Option<CellExtData>` | `entries: Vec<(String, CellValue)>` (niche in `Vec`) | 24 B | 12 B |
| **`Cell`** | `value` + `Option<Recon>` + `Option<CellExtData>` | **216 B** | **120 B** |
| **`Row`** | `cells: Vec<Cell>` + `flagged: bool` + `starred: bool` (+ padding) | **32 B** | **16 B** |

### 2.2 Total Inline Array Footprint (8 Columns, Unreconciled Dataset)

Assumes **6 homogeneous string columns + 2 homogeneous numeric columns** (matching typical tabular benchmarks like `city`, `name`, `age`, etc.), with empty `BTreeMap` side tables in `ColumnStore`. Also shows the worst-case all-`Mixed(Vec<CellValue>)` column layout.

#### `x86_64` (64-bit)

| Layout | 8 cols × 100K rows | 8 cols × 1M rows | Relative to `Grid` | Heap allocations for table |
|---|---:|---:|---:|---:|
| Current `Grid` (`Vec<Row>` / `Vec<Cell>`) | **176.0 MB** | **1,760.0 MB** | 1.0× | `rows + 1` (100K+1 / 1M+1) |
| `ColumnStore` (all `Mixed(Vec<CellValue>)`) | 25.7 MB | 257.0 MB | **6.8× smaller** | `cols + 1` (9) |
| `ColumnStore` (6 `Strings` + 2 `Numbers`) | **16.1 MB** | **161.0 MB** | **10.9× smaller** | `cols + 1` (9) |

#### `wasm32` (32-bit browser target)

| Layout | 8 cols × 100K rows | 8 cols × 1M rows | Relative to `Grid` | Heap allocations for table |
|---|---:|---:|---:|---:|
| Current `Grid` (`Vec<Row>` / `Vec<Cell>`) | **97.6 MB** | **976.0 MB** | 1.0× | `rows + 1` (100K+1 / 1M+1) |
| `ColumnStore` (all `Mixed(Vec<CellValue>)`) | 12.9 MB | 129.0 MB | **7.6× smaller** | `cols + 1` (9) |
| `ColumnStore` (6 `Strings` + 2 `Numbers`) | **8.9 MB** | **89.0 MB** | **11.0× smaller** | `cols + 1` (9) |

**Key takeaway:** On `wasm32`, 1M rows × 8 columns in the current `Grid` burns nearly **1 GB just in inline struct slots** *before* storing a single string character or making a single clone. With `ColumnStore`, the same inline footprint drops to **~89 MB** (or **~129 MB** worst-case mixed), leaving ample headroom for string payloads, undo history, and UI state inside browser WASM memory limits.

### 2.3 Sparse Metadata Overhead

In `ColumnStore`, `Recon` and `CellExtData` live in `BTreeMap<usize, Recon>` and `BTreeMap<usize, CellExtData>` per column inside `ColumnData`:
- **0 reconciled cells:** 0 heap entries (only empty map headers — ~24 B per column, not per cell).
- **100% reconciled single column:** Only the reconciled column populates its `BTreeMap`; the other 7 columns still pay zero per-cell metadata bytes.
- **Follow-up optimization (if >25% of a column is reconciled):** Swap `BTreeMap<usize, Recon>` for a flat sorted `Vec<(u32, Box<Recon>)>` or dense `Option<Vec<Option<Box<Recon>>>>` behind `ColumnData` without changing any public API.

---

## 3. Copy-on-Write (`Arc<ColumnData>`) Mechanics

```text
Snapshot A: [ Arc(col0_v1), Arc(col1_v1), Arc(col2_v1) ]  row_flags_A: Vec<u8> (1 B/row)
                                │             │
Snapshot B: [ Arc(col0_v2), ────┘             └──────── ]  row_flags_B: Vec<u8> (1 B/row)
                  ▲
                  └─ Only col0 cloned via Arc::make_mut during replace_column_values(0, ...)
```

- **Snapshot (`ColumnStore::snapshot`):** Clones `cols` `Arc` pointers (`O(cols)`) and `row_flags` (`1 byte × row_count` — e.g., 100 KB for 100K rows, 1 MB for 1M rows).
- **Single-column transform (`replace_column_values`):**
  1. Validates column index and row count.
  2. Counts changed cells directly against `ColumnValues` *before* calling `Arc::make_mut`.
  3. **No-op fast path (`changed == 0`):** Returns `Ok(0)` immediately without detaching or cloning the `Arc`.
  4. **Mutating path (`changed > 0`):** Calls `Arc::make_mut(&mut self.columns[col])`, cloning `ColumnData` only if refcount > 1, and leaves every other column's `Arc` pointer shared (`Arc::ptr_eq` remains `true`).
  5. Preserves sparse `recon` and `ext_data` side tables, matching `Cell::set_value` semantics.
- **Undo/Redo:** A history snapshot before/after a single-column transform retains only **one** replaced column buffer rather than duplicating all columns. (For sparse cell edits affecting only a handful of rows, `History` should continue recording compact `CellChange` deltas rather than replacing full column buffers.)
- **Future enhancement:** Wrapping `row_flags: Arc<Vec<u8>>` (or a packed bitset `Arc<Vec<u64>>`, 2 bits per row = **250 KB at 1M rows**) makes `snapshot()` strictly **O(cols)** with zero row-proportional copies.

---

## 4. `DataBackend` Trait Contract: `ColumnarRust` vs `DuckDb`

Defined in [`crates/refiners-core/src/column_store.rs`](../../crates/refiners-core/src/column_store.rs):

```rust
pub trait DataBackend {
    fn kind(&self) -> BackendKind;
    fn row_count(&self) -> usize;
    fn col_count(&self) -> usize;
    fn column_names(&self) -> &[String];
    fn mode(&self) -> GridMode;
    fn fetch_page(&self, offset: usize, limit: usize, sort: &[SortKey]) -> Result<RowPage, RefineError>;
    fn text_facet(&self, col: usize, limit: Option<usize>) -> Result<Vec<(String, usize)>, RefineError>;
    fn numeric_facet(&self, col: usize, buckets: usize) -> Result<NumericFacetStats, RefineError>;
    fn export_bytes(&self, format: BackendExportFormat) -> Result<Vec<u8>, RefineError>;
}
```

### Routing Policy (Eliminating the Rust↔JS↔Worker Copy Tax)

| Scenario | Backend | Data owner | How operations execute |
|---|---|---|---|
| Default interactive browser session (10K–1M rows, CSV/TSV/JSON/XLSX/ODS/etc., full GREL + recon + undo/redo) | **`BackendKind::ColumnarRust`** | Pure-Rust `ColumnStore` (in dedicated Web Worker) | Direct contiguous columnar scans; returns only paged `RowPage` and compact facet summaries to UI thread |
| Parquet / DuckDB files, HTTP range-request Parquet, or >500K-row CSV/NDJSON | **`BackendKind::DuckDb`** | DuckDB-WASM (or native DuckDB on `refiners-srv`) | Dataset **stays inside DuckDB**; never materialized as a full Rust `Grid`. Pushes down SQL: `GROUP BY ... ORDER BY count DESC LIMIT N` (text facet), `MIN/MAX/AVG` + histogram SQL (numeric facet), `ORDER BY ... LIMIT 50 OFFSET M` (`fetch_page`), and `COPY TO (...)` (`export_bytes`) |

**Hard rule:** Never call `load_grid_batched` per search/query on a dataset owned by `ColumnarRust`. Either run the operation natively on `ColumnStore` in the Worker, or import the file directly into DuckDB from the start so both import and query stay in one engine.

---

## 5. Web Worker Message-Passing Protocol Sketch

To keep the browser main/UI thread at 60 fps during 100K–1M row imports, transforms, facets, and sorts, `ColumnStore` (and `History`) should move into a dedicated WASM Web Worker communicating via typed request/response messages keyed by `(req_id, grid_rev)`.

### UI → Worker Requests

```ts
type WorkerRequest =
  | { reqId: number; kind: "import"; format: string; buffer: ArrayBuffer } // transferable!
  | { reqId: number; kind: "fetchPage"; gridRev: number; offset: number; limit: number; sort: SortKey[]; filter?: FilterSpec }
  | { reqId: number; kind: "textFacet"; gridRev: number; col: number; limit?: number }
  | { reqId: number; kind: "numericFacet"; gridRev: number; col: number; buckets: number }
  | { reqId: number; kind: "previewExpr"; gridRev: number; col: number; expr: string; limit: number }
  | { reqId: number; kind: "transformColumn"; gridRev: number; col: number; expr: string; onError: string }
  | { reqId: number; kind: "undo" | "redo"; gridRev: number }
  | { reqId: number; kind: "export"; gridRev: number; format: "csv" | "tsv" | "json" | "ndjson" | "parquet" };
```

### Worker → UI Responses

```ts
type WorkerResponse =
  | { reqId: number; kind: "gridMeta"; gridRev: number; rowCount: number; colCount: number; columnNames: string[]; mode: "rows" | "records" }
  | { reqId: number; kind: "page"; gridRev: number; offset: number; totalRows: number; rows: CellDto[][]; rowFlags: Uint8Array } // transferable buffer!
  | { reqId: number; kind: "textFacet"; gridRev: number; col: number; items: [string, number][] }
  | { reqId: number; kind: "numericFacet"; gridRev: number; col: number; stats: NumericFacetStats }
  | { reqId: number; kind: "preview"; gridRev: number; values: CellDto[] }
  | { reqId: number; kind: "exportBytes"; gridRev: number; mime: string; bytes: ArrayBuffer } // transferable!
  | { reqId: number; kind: "error"; message: string };
```

### Transferable Buffer Rules
- **Imports:** Transfer the uploaded `File.arrayBuffer()` directly to the Worker (`postMessage(msg, [buffer])`) — zero copy from main thread to Worker.
- **Row pages:** Transfer `rowFlags.buffer` and optionally Arrow IPC / compact binary cell frames (`Uint8Array` + `Int32Array` offsets) when page size grows beyond ~50 rows. For standard 50-row pages, even structured-cloned `CellDto` arrays are only ~50 × 8 = 400 cells (~microseconds).
- **Exports:** Transfer the output `ArrayBuffer` back to the main thread once to construct a `Blob` download URL.
- **Stale-response dropping:** The UI tracks the latest `grid_rev` and ignores any facet/preview/page response whose `gridRev` is behind the active revision (plus optional `AbortController`/cancellation token for long regex/GREL runs).

---

## 6. API Incompatibilities in Existing `Grid`

Replacing `Grid`'s internal `rows: Vec<Row>` with `ColumnStore` breaks methods that hand out contiguous slices or mutable references to materialized `Row` / `Cell` structs.

### Existing `Grid` Methods That Cannot Survive Unchanged

| Existing signature (`crates/refiners-core/src/grid.rs`) | Observed call-site counts (`crates/`) | Why incompatible with `ColumnStore` | Replacement path |
|---|---:|---|---|
| `pub fn rows(&self) -> &[Row]` (`grid.rs:95`) | **~220** (top: `history.rs` 48, `transforms.rs` 25, `grid.rs` 21, `data_protection.rs` 18, `facet.rs` 13, `importer.rs` 12, `sort.rs` 10, `refiners-web/lib.rs` 10) | `Row` structs do not exist contiguously in memory; returning `&[Row]` requires materializing every row | Replace with `col_values(col)`, `cell_value(row, col)`, `str_at(row, col)`, `fetch_page(...)`, or row-view iterators |
| `pub fn row(&self, index: usize) -> Result<&Row, RefineError>` (`grid.rs:116`) | **~640** (top: `importer.rs` 200, `state.rs` 155, `history.rs` 70, `fill.rs` 24, `join.rs` 24, `cast.rs` 23, `split.rs` 21) | No owned `Row` object exists to borrow for `&Row` | Return a lightweight `RowRef<'_>` view struct or `(row, col)` cell accessors |
| `pub fn row_mut(&mut self, index: usize) -> Result<&mut Row, RefineError>` (`grid.rs:127`) | **~95** (top: `history.rs` 25, `state.rs` 19, `refiners-web/lib.rs` 8, `fill.rs` 7, `archive_exporter.rs` 6) | Cannot hand out `&mut Row` spanning separate CoW `Arc<ColumnData>` buffers | Replace with explicit CoW mutators: `set_cell_value(row, col, val)`, `set_recon(row, col, rc)`, `set_ext_data(row, col, ext)`, `set_row_flagged(row, flag)`, `set_row_starred(row, flag)`, and `replace_column_values(col, vals)` |
| `pub fn with_rows(column_model: ColumnModel, rows: Vec<Row>)` (`grid.rs:62`) | **~130** (top: `state.rs` 31, `transforms.rs` 17, `grid.rs` 16, `grel.rs` 15, `history.rs` 8, `arrow_ipc.rs` 7) | Importers/tests build `Vec<Row>` instead of column buffers | Keep as compatibility constructor (converts via `ColumnStore::from_grid`-style transpose) while migrating importers directly to column builders |
| `pub fn push_row(&mut self, row: Row)` (`grid.rs:135`) | Used during incremental row building | Appending one row triggers writes across all column `Arc`s | Provide a dedicated `ColumnStoreBuilder` (or `push_rows_batch`) for importers |
| `pub fn insert_column_cells(..., cells: Vec<Cell>)` (`grid.rs:220`) | Used by `RemoveColumns` undo | `Cell` bundles `value`, `recon`, and `ext_data` inline | Add `insert_column_data(index, name, Arc<ColumnData>)` — O(cols) pointer insert for undo/redo! |

> **Note on `rows_mut()`:** `Grid` does **not** currently expose `pub fn rows_mut(&mut self) -> &mut [Row]` — all mutable row access goes through `row_mut(index: usize)` (`grid.rs:127`), `push_row`, `truncate_rows`, and column structural methods. Do **not** add `rows_mut()` during migration.

*(Call-site counts above come from `rg -c` over `crates/`, including unit tests inside those modules.)*

---

## 7. Migration Roadmap & Lifting `IMPORT_ROW_BUDGET`

Currently `IMPORT_ROW_BUDGET` is pinned at `500_000` in [`crates/refiners-app/src/state.rs:142`](../../crates/refiners-app/src/state.rs). Raising it to **`1_000_000+`** should happen **only after** Steps 1–4 below are complete and verified on both `vm1` and `vm2`.

1. **Step 1 — Wire module & run parity tests (low risk, zero behavior change)**
   - Add `pub mod column_store;` and re-exports to `crates/refiners-core/src/lib.rs`.
   - Run `column_store::tests` plus a `std::mem::size_of` test confirming actual `x86_64` and `wasm32` struct sizes against Section 2 estimates.
   - Benchmark `ColumnStore` vs `Grid` at 100K and 1M rows (clone, `text_facet`, `numeric_facet`, `sorted_row_indices`, single-column transform).

2. **Step 2 — Introduce `DataBackend` handle in `refiners-app`**
   - Hold an `Arc<ColumnStore>` (or `Box<dyn DataBackend>`) alongside/behind `grid_rev: u64`.
   - Route `FacetPanel`, `GridView` pagination, and `sort` through `DataBackend::{text_facet, numeric_facet, fetch_page}`.
   - Implement `DuckDbBackend: DataBackend` wrapping existing `crates/refiners-app/src/duckdb/*` SQL pushdown helpers for Parquet / DuckDB / >500K-row CSV imports so they never call `load_grid_batched` or materialize a full Rust `Grid`.

3. **Step 3 — Direct columnar import + Web Worker offload**
   - Build a `ColumnStoreBuilder` inside `importer.rs` so CSV/TSV/Parquet/Arrow IPC populate `ColumnValues::{Strings, Numbers, Mixed}` directly without constructing intermediate `Vec<Row>` / `Vec<Cell>`.
   - Move `ColumnStore` + `History` into the dedicated WASM Web Worker using the Section 5 protocol.
   - Migrate hot `refiners-core` modules first (`facet.rs`, `sort.rs`, `grel.rs` column transforms, `transforms.rs`, `profiling.rs`, `cluster.rs`), leaving cold paths on `RowRef` / compatibility helpers temporarily.

4. **Step 4 — Migrate remaining `Grid` call sites & remove `Vec<Row>` backing**
   - Replace `row_mut` / `rows()` in `history.rs`, `state.rs`, `refiners-export`, `refiners-srv`, and `refiners-web`.
   - Change `Operation::RemoveColumns` undo to store `Arc<ColumnData>` (O(1) restore).
   - Switch `row_flags` to `Arc<Vec<u8>>` (or 2-bit-per-row bitset) so `snapshot()` is strictly O(cols).

5. **Step 5 — Raise `IMPORT_ROW_BUDGET` from `500_000` to `1_000_000+`**
   - Gate the bump on:
     - `ColumnStore` active as the primary browser store (inline overhead ~89–129 MB at 1M rows on `wasm32` instead of ~976 MB).
     - Worker offload active (no main-thread freeze during 1M import/facet/transform).
     - `DuckDbBackend` handling >500K-row CSV/Parquet files when DuckDB-WASM is selected/enabled.
     - End-to-end 1M-row browser benchmark passing without OOM in Chromium (`vm1` and `vm2`).
