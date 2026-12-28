// duckdb-glue.js — REFINErs DuckDB-WASM loader.
//
// Plain ES module, no dependencies, no bundler, no import map required.
// Instantiates the vendored DuckDB-WASM browser distribution in
// ./vendor/duckdb/ (pinned versions and provenance: vendor/duckdb/VERSION)
// and exposes a small async API consumed by the Rust wasm bindings in
// crates/refiners-app/src/duckdb/:
//
//   init()        -> Promise<boolean>  instantiate DuckDB (idempotent;
//                                      rejects with an Error on failure,
//                                      and may be retried afterwards)
//   isAvailable() -> boolean           sticky post-init availability
//   query(sql)    -> Promise<string>   result rows as a JSON array string
//
// Batching / prepared statements / counters:
//   queryBatch(sqlsJson)      -> Promise<string>  run many statements in one
//                                                round-trip; resolves with a
//                                                JSON array of per-statement
//                                                row arrays (all-or-nothing:
//                                                one failure rejects the batch)
//   queryParams(sql, paramsJson) -> Promise<string>  one-shot prepared
//                                                statement (prepare, bind
//                                                JSON params, execute, close)
//   getQueryCount() -> number         statements executed through the shared
//                                      connection (connection-reuse evidence)
//   prepareStatement(sql) -> Promise<number>   prepare once on the analytics
//                                      connection; resolves with the statement id
//   queryPrepared(id, paramsJson) -> Promise<string>  run a prepared statement
//                                      with JSON-array parameters
//   closePrepared(id) -> Promise<void>         release a prepared statement
//                                      (idempotent)
//
// File bridge (DuckDB worker VFS <-> OPFS / page):
//   opfsAvailable() -> boolean
//   exportFileToOpfs(vfsPath, opfsDir, opfsName) -> Promise<number>  bytes
//   exportFileBytes(vfsPath) -> Promise<Uint8Array>  file bytes, for
//                                      browser downloads (no OPFS needed)
//   importFileFromOpfs(opfsDir, opfsName, vfsPath) -> Promise<number>  bytes
//   registerOpfsFile(opfsPath, vfsPath) -> Promise<number>  bytes;
//                                      nested OPFS paths, generalizes
//                                      importFileFromOpfs
//   dropFile(vfsPath) -> Promise<void>
//
// Persistent project database (SEPARATE instance from the analytics
// one above — the analytics connection is never touched):
//   openPersistentDbForSave(name) -> Promise<string>  'opfs' (required)
//   openPersistentDbForLoad(name) -> Promise<string>  'opfs' | 'vfs'
//                                                    (rejects 'project not found: …')
//   runPersistent(sql) -> Promise<string>             rows JSON
//   runPersistentBatch(sqlsJson) -> Promise<string>   per-statement rows JSON
//   closePersistentDb(mode) -> Promise<void>          mode: 'save-ok' | 'save-failed' | 'load'
//
// Mechanism detection is encapsulated here so the Rust side stays
// mechanism-agnostic (see persistence.rs module docs). 'opfs' = database
// opened natively on an opfs:// path with direct I/O; 'vfs' = read-only
// load fallback with OPFS bytes registered in the worker VFS. Saves
// require native OPFS.
//
// All file functions auto-init like query() and reject with an Error when
// DuckDB or OPFS is unavailable, or when the OPFS file/directory is missing.
//
// Bundle selection follows the duckdb-wasm documentation: the COI
// (cross-origin isolated, threaded) bundle is used when the page is served
// with COOP/COEP headers (crossOriginIsolated) and the browser supports
// wasm SIMD + threads + exception handling; otherwise the EH
// (exception-handling) bundle is used. The legacy MVP bundle is deliberately
// not vendored (see vendor/duckdb/VERSION), so browsers without wasm
// exception handling get a clear "unavailable" rejection from init()
// instead of a runtime failure — the module is an optional accelerator.
//
// Nothing here is fetched at page load: this module imports only the 32 KB
// duckdb-browser.mjs entry; the selected ~34 MB .wasm binary is fetched by
// the worker when init() runs, and only the variant the browser actually
// uses.
//
// Security: SQL passed to query() is expected to be constructed by
// application code, not raw user input (see the module docs in
// crates/refiners-app/src/duckdb/mod.rs). The glue forwards SQL to DuckDB
// verbatim — it does not evaluate, interpolate, or transform it.

import * as duckdb from './vendor/duckdb/duckdb-browser.mjs';

// Resolve vendored files relative to this module's own URL so the glue
// works under any mount prefix, not just the server root.
const VENDOR_DIR = new URL('./vendor/duckdb/', import.meta.url);

function vendorUrl(file) {
  return new URL(file, VENDOR_DIR).href;
}

// Bundle descriptors in the shape duckdb.selectBundle() expects.
// The mvp entry is deliberately absent (see vendor/duckdb/VERSION).
const BUNDLES = {
  eh: {
    mainModule: vendorUrl('duckdb-eh.wasm'),
    mainWorker: vendorUrl('duckdb-browser-eh.worker.js'),
  },
  coi: {
    mainModule: vendorUrl('duckdb-coi.wasm'),
    mainWorker: vendorUrl('duckdb-browser-coi.worker.js'),
    pthreadWorker: vendorUrl('duckdb-browser-coi.pthread.worker.js'),
  },
};

let db = null;
let connection = null;
let initPromise = null;
let available = false;
// Statements executed through the shared connection — evidence that all
// query paths reuse one AsyncDuckDB + one connection for the session.
let queryCount = 0;

export function isAvailable() {
  return available;
}

export function init() {
  if (initPromise === null) {
    initPromise = instantiate().catch((err) => {
      // Allow a later retry (e.g. after a transient fetch failure);
      // a browser that simply lacks support will keep rejecting.
      initPromise = null;
      throw err;
    });
  }
  return initPromise;
}

async function instantiate() {
  let bundle;
  try {
    bundle = await duckdb.selectBundle(BUNDLES);
  } catch (err) {
    // selectBundle() falls through to the (absent) mvp entry when the
    // browser lacks wasm exception handling, which throws here. Map that
    // to a clear "unavailable" error.
    throw new Error(
      'DuckDB-WASM is unavailable in this browser: no vendored bundle matches ' +
      '(wasm exception handling is required; the legacy mvp bundle is not vendored)'
    );
  }
  if (!bundle || !bundle.mainModule || !bundle.mainWorker) {
    throw new Error('DuckDB-WASM bundle selection returned no usable bundle');
  }

  // The vendored worker scripts are self-contained classic scripts.
  const worker = new Worker(bundle.mainWorker);
  try {
    // VoidLogger keeps the console clean; switch to
    // new duckdb.ConsoleLogger() when debugging instantiation issues.
    const database = new duckdb.AsyncDuckDB(new duckdb.VoidLogger(), worker);
    await database.instantiate(bundle.mainModule, bundle.pthreadWorker ?? null);
    const conn = await database.connect();
    db = database;
    connection = conn;
    available = true;
    return true;
  } catch (err) {
    worker.terminate();
    throw err;
  }
}

export async function query(sql) {
  if (!available) {
    await init();
  }
  if (!available || connection === null) {
    throw new Error('DuckDB-WASM is unavailable');
  }
  const result = await connection.query(sql);
  queryCount += 1;
  return rowsToJson(result);
}

// apache-arrow rows are struct proxies; toJSON() gives plain objects.
function rowsToJson(result) {
  const rows = result.toArray().map((row) => row.toJSON());
  return JSON.stringify(rows, jsonReplacer);
}

// Run many statements in one Rust<->JS round-trip. The worker still
// executes them serially, but message latency is amortized. All-or-nothing:
// if any statement fails, the batch rejects (the worker may still have
// executed the earlier statements — callers that need atomicity must use
// transactions in the SQL itself).
export async function queryBatch(sqlsJson) {
  if (!available) {
    await init();
  }
  if (!available || connection === null) {
    throw new Error('DuckDB-WASM is unavailable');
  }
  const sqls = JSON.parse(sqlsJson);
  if (!Array.isArray(sqls) || sqls.some((s) => typeof s !== 'string')) {
    throw new Error('queryBatch expects a JSON array of SQL strings');
  }
  // Sequential, not Promise.all: load plans depend on statement order
  // (DDL before INSERTs), and a single connection serializes work in
  // submission order only when submissions themselves are ordered.
  const results = [];
  for (const sql of sqls) {
    results.push(await connection.query(sql));
  }
  queryCount += sqls.length;
  return JSON.stringify(
    results.map((result) => result.toArray().map((row) => row.toJSON())),
    jsonReplacer
  );
}

// One-shot prepared statement: prepare, bind the JSON parameters, execute,
// close. Parameters arrive as JSON values (null/boolean/number/string), so
// integers beyond 2^53 lose precision — the literal-SQL path remains the
// default for exact 64-bit values.
export async function queryParams(sql, paramsJson) {
  if (!available) {
    await init();
  }
  if (!available || connection === null) {
    throw new Error('DuckDB-WASM is unavailable');
  }
  const params = JSON.parse(paramsJson);
  if (!Array.isArray(params)) {
    throw new Error('queryParams expects a JSON array of parameters');
  }
  const stmt = await connection.prepare(sql);
  try {
    const result = await stmt.query(...params);
    queryCount += 1;
    return rowsToJson(result);
  } finally {
    await stmt.close();
  }
}

// Number of statements executed through the shared connection so far.
export function getQueryCount() {
  return queryCount;
}

// ---------------------------------------------------------------------------
// Prepared statements (analytics connection): prepare once, run many times
// with different parameters, close when done. Verified supported in the
// vendored bundle (CREATE_PREPARED / RUN_PREPARED / CLOSE_PREPARED messages
// and duckdb_web_prepared_create/run/close wasm exports). See prepared.rs
// for the Rust API and the workload-analysis helpers that identify repeated
// query shapes worth preparing.
// ---------------------------------------------------------------------------

const preparedStatements = new Map(); // id -> statement object
let nextPreparedStatementId = 1;

// Prepares `sql` on the analytics connection; resolves with the numeric
// statement id. Auto-initializes like query().
export async function prepareStatement(sql) {
  if (!available) {
    await init();
  }
  if (!available || connection === null) {
    throw new Error('DuckDB-WASM is unavailable');
  }
  const stmt = await connection.prepare(sql);
  const id = nextPreparedStatementId++;
  preparedStatements.set(id, stmt);
  return id;
}

// Runs a prepared statement with JSON-array parameters (bound
// positionally, same conventions as queryParams); resolves with the
// result rows as a JSON array string. Rejects for unknown ids.
export async function queryPrepared(id, paramsJson) {
  const stmt = preparedStatements.get(id);
  if (!stmt) {
    throw new Error(`unknown prepared statement id: ${id}`);
  }
  const params = JSON.parse(paramsJson);
  if (!Array.isArray(params)) {
    throw new Error('queryPrepared expects a JSON array of parameters');
  }
  const result = await stmt.query(...params);
  queryCount += 1;
  return rowsToJson(result);
}

// Closes a prepared statement and forgets it. Idempotent: unknown ids
// are ignored so cleanup paths cannot fail.
export async function closePrepared(id) {
  const stmt = preparedStatements.get(id);
  if (!stmt) {
    return;
  }
  preparedStatements.delete(id);
  await stmt.close();
}

// OPFS (Origin Private File System) availability.
export function opfsAvailable() {
  return (
    typeof navigator !== 'undefined' &&
    !!navigator.storage &&
    typeof navigator.storage.getDirectory === 'function'
  );
}

// Copy a file out of DuckDB's worker-local virtual filesystem into OPFS.
// Resolves with the byte length written.
export async function exportFileToOpfs(vfsPath, opfsDir, opfsName) {
  if (!available) {
    await init();
  }
  if (!available || db === null) {
    throw new Error('DuckDB-WASM is unavailable');
  }
  if (!opfsAvailable()) {
    throw new Error('OPFS is unavailable in this browser');
  }
  const bytes = await db.copyFileToBuffer(vfsPath);
  const root = await navigator.storage.getDirectory();
  const dir = await root.getDirectoryHandle(opfsDir, { create: true });
  const handle = await dir.getFileHandle(opfsName, { create: true });
  const writable = await handle.createWritable();
  await writable.write(bytes);
  await writable.close();
  return bytes.length;
}

// Copy a file out of DuckDB's worker-local virtual filesystem and
// resolve with its bytes (a Uint8Array) — the download path for
// generated exports (CSV/TSV, compressed or not). Unlike
// exportFileToOpfs this needs no OPFS: the caller (Rust via
// wasm-bindgen, or the page) turns the bytes into a browser download.
export async function exportFileBytes(vfsPath) {
  if (!available) {
    await init();
  }
  if (!available || db === null) {
    throw new Error('DuckDB-WASM is unavailable');
  }
  return await db.copyFileToBuffer(vfsPath);
}

// Copy a file from OPFS into DuckDB's worker-local virtual filesystem.
// Rejects if the OPFS directory or file does not exist. Resolves with the
// byte length registered.
export async function importFileFromOpfs(opfsDir, opfsName, vfsPath) {
  if (!available) {
    await init();
  }
  if (!available || db === null) {
    throw new Error('DuckDB-WASM is unavailable');
  }
  if (!opfsAvailable()) {
    throw new Error('OPFS is unavailable in this browser');
  }
  const root = await navigator.storage.getDirectory();
  // No { create: true }: a missing directory or file must surface as an
  // error (NotFoundError) rather than silently creating empty state.
  const dir = await root.getDirectoryHandle(opfsDir);
  const handle = await dir.getFileHandle(opfsName);
  const file = await handle.getFile();
  const bytes = new Uint8Array(await file.arrayBuffer());
  await db.registerFileBuffer(vfsPath, bytes);
  return bytes.length;
}

// Register an OPFS file's bytes in DuckDB's worker-local virtual
// filesystem under `vfsPath`. `opfsPath` is a slash-separated path
// relative to the OPFS root; nested directories are walked one segment
// at a time. Missing directories or files reject (no { create: true }),
// so a typo surfaces instead of silently registering nothing. Resolves
// with the byte length registered. This generalizes importFileFromOpfs
// (single directory + name) to arbitrary nested paths — the
// file-source registration path for sampling/import UI flows. The
// engine call is db.registerFileBuffer(vfsPath, bytes); the Rust side
// (vfs.rs) validates both paths before this runs and is authoritative.
export async function registerOpfsFile(opfsPath, vfsPath) {
  if (!available) {
    await init();
  }
  if (!available || db === null) {
    throw new Error('DuckDB-WASM is unavailable');
  }
  if (!opfsAvailable()) {
    throw new Error('OPFS is unavailable in this browser');
  }
  const segments = opfsPath.split('/').filter((s) => s.length > 0);
  if (segments.length === 0) {
    throw new Error('OPFS path is empty');
  }
  const root = await navigator.storage.getDirectory();
  let dir = root;
  for (const segment of segments.slice(0, -1)) {
    dir = await dir.getDirectoryHandle(segment);
  }
  const handle = await dir.getFileHandle(segments[segments.length - 1]);
  const file = await handle.getFile();
  const bytes = new Uint8Array(await file.arrayBuffer());
  await db.registerFileBuffer(vfsPath, bytes);
  return bytes.length;
}

// Remove a file from DuckDB's virtual filesystem (cleanup after export /
// before re-import). Rejects if the file does not exist; callers treating
// this as best-effort cleanup should ignore the rejection.
export async function dropFile(vfsPath) {
  if (!available) {
    await init();
  }
  if (!available || db === null) {
    throw new Error('DuckDB-WASM is unavailable');
  }
  await db.dropFile(vfsPath);
}

// JSON.stringify throws on BigInt, and apache-arrow represents 64-bit
// integers as BigInt. Convert to a number when exactly representable,
// otherwise to a decimal string so no precision is silently lost.
function jsonReplacer(_key, value) {
  if (typeof value === 'bigint') {
    const asNumber = Number(value);
    return Number.isSafeInteger(asNumber) ? asNumber : value.toString();
  }
  return value;
}

// ---------------------------------------------------------------------------
// Persistent project database — a SEPARATE AsyncDuckDB instance (own
// worker) used only by save_project_db / load_project_db. The analytics
// instance above is never touched. Mechanism detection lives here so
// the Rust side stays mechanism-agnostic.
//
// 'opfs': db.open({ path: 'opfs://<name>.duckdb', opfs:
//   { fileHandling: 'auto' } }) — the worker's OPEN handler prepares an
//   OPFS file handle for opfs:// paths and uses direct I/O. DuckDB owns
//   the file, WAL and durability. Saves require this native path.
// 'vfs' (load fallback): if the native read-only open throws, the OPFS
//   bytes are registered in the worker VFS before opening. DuckDB-WASM
//   cannot export its database file from the VFS with copyFileToBuffer,
//   so this fallback is deliberately not used for saves.
// ---------------------------------------------------------------------------

let persistentDb = null;
let persistentConn = null;
let persistentWorker = null;
let persistentFileName = null;
let persistentMechanism = null; // 'opfs' | 'vfs'

async function createPersistentInstance() {
  // Persistent OPFS file handles require the single-threaded EH worker.
  // Analytics retains its dynamic COI/EH selection above.
  const bundle = BUNDLES.eh;
  if (!bundle || !bundle.mainModule || !bundle.mainWorker) {
    throw new Error('DuckDB-WASM bundle selection returned no usable bundle');
  }
  const worker = new Worker(bundle.mainWorker);
  try {
    const database = new duckdb.AsyncDuckDB(new duckdb.VoidLogger(), worker);
    await database.instantiate(bundle.mainModule, bundle.pthreadWorker ?? null);
    return { database, worker };
  } catch (err) {
    worker.terminate();
    throw err;
  }
}

function resetPersistentState() {
  persistentDb = null;
  persistentConn = null;
  persistentWorker = null;
  persistentFileName = null;
  persistentMechanism = null;
}

// Opens (creating if needed) the persistent database for a SAVE.
// Resolves with 'opfs'. Rejects when native OPFS direct I/O is
// unavailable.
export async function openPersistentDbForSave(name) {
  if (persistentDb !== null) {
    throw new Error('a persistent database is already open');
  }
  const fileName = `${name}.duckdb`;
  const instance = await createPersistentInstance();
  try {
    await instance.database.open({
      path: `opfs://${fileName}`,
      accessMode: duckdb.DuckDBAccessMode.READ_WRITE,
      opfs: { fileHandling: 'auto' },
    });
  } catch (err) {
    instance.worker.terminate();
    throw err;
  }
  persistentMechanism = 'opfs';
  persistentDb = instance.database;
  persistentWorker = instance.worker;
  persistentFileName = fileName;
  try {
    persistentConn = await persistentDb.connect();
  } catch (err) {
    const worker = persistentWorker;
    resetPersistentState();
    worker.terminate();
    throw err;
  }
  return persistentMechanism;
}

// Opens the persistent database for a LOAD. Rejects with
// 'project not found: <name>' when the OPFS file does not exist.
// Resolves with the mechanism used: 'opfs' or 'vfs'.
export async function openPersistentDbForLoad(name) {
  if (persistentDb !== null) {
    throw new Error('a persistent database is already open');
  }
  const fileName = `${name}.duckdb`;
  // The project must exist in OPFS — checked from the page, which can
  // list the OPFS root (a native open would silently create an empty
  // database for a missing file).
  const root = await navigator.storage.getDirectory();
  let handle;
  try {
    handle = await root.getFileHandle(fileName);
  } catch (err) {
    throw new Error(`project not found: ${name}`);
  }
  let instance = null;
  try {
    instance = await createPersistentInstance();
    await instance.database.open({
      path: `opfs://${fileName}`,
      accessMode: duckdb.DuckDBAccessMode.READ_ONLY,
      opfs: { fileHandling: 'auto' },
    });
    persistentMechanism = 'opfs';
  } catch (err) {
    // Fallback: copy the OPFS file into the worker VFS, then open it
    // there. registerFileBuffer must run BEFORE open.
    if (instance !== null) {
      instance.worker.terminate();
    }
    instance = await createPersistentInstance();
    try {
      const file = await handle.getFile();
      const bytes = new Uint8Array(await file.arrayBuffer());
      await instance.database.registerFileBuffer(`/${fileName}`, bytes);
      await instance.database.open({
        path: `/${fileName}`,
        accessMode: duckdb.DuckDBAccessMode.READ_ONLY,
      });
    } catch (err2) {
      instance.worker.terminate();
      throw err2;
    }
    persistentMechanism = 'vfs';
  }
  persistentDb = instance.database;
  persistentWorker = instance.worker;
  persistentFileName = fileName;
  try {
    persistentConn = await persistentDb.connect();
  } catch (err) {
    const worker = persistentWorker;
    resetPersistentState();
    worker.terminate();
    throw err;
  }
  return persistentMechanism;
}

// Runs one statement on the persistent connection; resolves with the
// result rows as a JSON array string.
export async function runPersistent(sql) {
  if (persistentConn === null) {
    throw new Error('no persistent database is open');
  }
  const result = await persistentConn.query(sql);
  return rowsToJson(result);
}

// Runs many statements sequentially on the persistent connection (same
// ordering discipline as queryBatch); resolves with a JSON array of
// per-statement row arrays.
export async function runPersistentBatch(sqlsJson) {
  if (persistentConn === null) {
    throw new Error('no persistent database is open');
  }
  const sqls = JSON.parse(sqlsJson);
  if (!Array.isArray(sqls) || sqls.some((s) => typeof s !== 'string')) {
    throw new Error('runPersistentBatch expects a JSON array of SQL strings');
  }
  const results = [];
  for (const sql of sqls) {
    results.push(await persistentConn.query(sql));
  }
  return JSON.stringify(
    results.map((result) => result.toArray().map((row) => row.toJSON())),
    jsonReplacer
  );
}

// Closes the persistent instance. `mode`:
//   'save-ok'     — CHECKPOINT and flush the native OPFS database.
//   'save-failed' — abort: best-effort ROLLBACK so a failed save never
//                   leaves a half-written project file, then close
//                   without persisting.
//   'load'        — plain close (read-only use).
// Always terminates the worker and resets state; a VFS load copy is
// dropped either way.
export async function closePersistentDb(mode) {
  if (persistentDb === null) {
    return;
  }
  const db = persistentDb;
  const conn = persistentConn;
  const worker = persistentWorker;
  const fileName = persistentFileName;
  const mechanism = persistentMechanism;
  resetPersistentState();
  try {
    if (mode === 'save-ok') {
      // Flush committed transactions from the WAL into the main OPFS
      // database file before closing the connection.
      await conn.query('CHECKPOINT');
      await db.flushFiles();
    } else if (mode === 'save-failed') {
      // Best-effort rollback of the open transaction (no-op when none
      // is active); the OPFS file is left untouched.
      try {
        await conn.query('ROLLBACK');
      } catch (err) {
        // No active transaction — nothing to roll back.
      }
    }
    await conn.close();
    if (mechanism === 'vfs') {
      try {
        await db.dropFile(`/${fileName}`);
      } catch (err) {
        // Best-effort cleanup only.
      }
    }
  } finally {
    worker.terminate();
  }
}
