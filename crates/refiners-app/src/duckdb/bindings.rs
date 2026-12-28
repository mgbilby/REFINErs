//! wasm32-only wasm-bindgen bindings to the `duckdb-glue.js` ES module.
//!
//! The glue (served from `crates/refiners-web/static/duckdb-glue.js`) owns
//! all DuckDB-WASM instantiation logic — bundle selection, worker
//! startup, connection, batching, prepared statements, the
//! VFS<->OPFS file bridge, and the separate persistent project
//! database instance — and exposes: `init()`, `isAvailable()`,
//! `query(sql)`, `queryBatch(sqlsJson)`, `queryParams(sql, paramsJson)`,
//! `getQueryCount()`, `opfsAvailable()`, `exportFileToOpfs(...)`,
//! `exportFileBytes(vfsPath)`, `importFileFromOpfs(...)`,
//! `registerOpfsFile(opfsPath, vfsPath)`, `dropFile(vfsPath)`,
//! `openPersistentDbForSave(name)`, `openPersistentDbForLoad(name)`,
//! `runPersistent(sql)`, `runPersistentBatch(sqlsJson)` and
//! `closePersistentDb(mode)`, plus the prepared-statement trio
//! `prepareStatement(sql)`, `queryPrepared(id, paramsJson)` and
//! `closePrepared(id)`. Promise-returning
//! functions are awaited here with `js_sys::futures::JsFuture`
//! (available in the `js-sys` version this workspace already depends on,
//! so no additional crate is required).
//!
//! The glue is imported on demand from `duckdb-glue.js` relative to
//! `document.baseURI`. The application therefore boots without the
//! optional accelerator, and the glue's `./vendor/duckdb/` sibling works
//! at the server root or under a mounted subpath. The build must copy the
//! glue and vendor directory into the generated site; see the module docs
//! in `mod.rs`.

use wasm_bindgen::prelude::*;

#[wasm_bindgen(inline_js = r#"
let glue = null;
let gluePromise = null;

function loadGlue() {
  if (glue !== null) {
    return Promise.resolve(glue);
  }
  if (gluePromise === null) {
    const url = new URL('duckdb-glue.js', document.baseURI).href;
    gluePromise = import(url).then((module) => {
      glue = module;
      return module;
    }).catch((error) => {
      gluePromise = null;
      throw error;
    });
  }
  return gluePromise;
}

async function withGlue(call) {
  return call(await loadGlue());
}

export function init() {
  return withGlue((g) => g.init());
}

export function isAvailable() {
  return glue === null ? false : glue.isAvailable();
}

export function query(sql) {
  return withGlue((g) => g.query(sql));
}

export function queryBatch(sqlsJson) {
  return withGlue((g) => g.queryBatch(sqlsJson));
}

export function queryParams(sql, paramsJson) {
  return withGlue((g) => g.queryParams(sql, paramsJson));
}

export function getQueryCount() {
  return glue === null ? 0 : glue.getQueryCount();
}

export function opfsAvailable() {
  return glue === null ? false : glue.opfsAvailable();
}

export function exportFileToOpfs(vfsPath, opfsDir, opfsName) {
  return withGlue((g) => g.exportFileToOpfs(vfsPath, opfsDir, opfsName));
}

export function exportFileBytes(vfsPath) {
  return withGlue((g) => g.exportFileBytes(vfsPath));
}

export function importFileFromOpfs(opfsDir, opfsName, vfsPath) {
  return withGlue((g) => g.importFileFromOpfs(opfsDir, opfsName, vfsPath));
}

export function registerOpfsFile(opfsPath, vfsPath) {
  return withGlue((g) => g.registerOpfsFile(opfsPath, vfsPath));
}

export function dropFile(vfsPath) {
  return withGlue((g) => g.dropFile(vfsPath));
}

export function openPersistentDbForSave(name) {
  return withGlue((g) => g.openPersistentDbForSave(name));
}

export function openPersistentDbForLoad(name) {
  return withGlue((g) => g.openPersistentDbForLoad(name));
}

export function runPersistent(sql) {
  return withGlue((g) => g.runPersistent(sql));
}

export function runPersistentBatch(sqlsJson) {
  return withGlue((g) => g.runPersistentBatch(sqlsJson));
}

export function closePersistentDb(mode) {
  return withGlue((g) => g.closePersistentDb(mode));
}

export function prepareStatement(sql) {
  return withGlue((g) => g.prepareStatement(sql));
}

export function queryPrepared(id, paramsJson) {
  return withGlue((g) => g.queryPrepared(id, paramsJson));
}

export function closePrepared(id) {
  return withGlue((g) => g.closePrepared(id));
}
"#)]
extern "C" {
    /// Instantiates DuckDB-WASM; resolves `true` on success, rejects with
    /// an `Error` on failure (unsupported browser, fetch failure, ...).
    #[wasm_bindgen(js_name = init)]
    fn glue_init() -> js_sys::Promise;

    /// Sticky post-init availability flag.
    #[wasm_bindgen(js_name = isAvailable)]
    fn glue_is_available() -> bool;

    /// Runs one SQL statement; resolves with the result rows as a JSON
    /// array string, rejects with an `Error` on SQL or engine failures.
    #[wasm_bindgen(js_name = query)]
    fn glue_query(sql: &str) -> js_sys::Promise;

    /// Runs many statements in one round-trip. `sqls_json` is a JSON
    /// array of SQL strings; resolves with a JSON array of per-statement
    /// row arrays. All-or-nothing on error.
    #[wasm_bindgen(js_name = queryBatch)]
    fn glue_query_batch(sqls_json: &str) -> js_sys::Promise;

    /// One-shot prepared statement: prepare `sql`, bind the JSON-array
    /// parameters, execute, close. Resolves with the result rows as a
    /// JSON array string.
    #[wasm_bindgen(js_name = queryParams)]
    fn glue_query_params(sql: &str, params_json: &str) -> js_sys::Promise;

    /// Statements executed through the shared connection so far.
    #[wasm_bindgen(js_name = getQueryCount)]
    fn glue_get_query_count() -> f64;

    /// OPFS availability in this browser.
    #[wasm_bindgen(js_name = opfsAvailable)]
    fn glue_opfs_available() -> bool;

    /// Copies a file from DuckDB's worker VFS to OPFS; resolves with the
    /// byte length written.
    #[wasm_bindgen(js_name = exportFileToOpfs)]
    fn glue_export_file_to_opfs(
        vfs_path: &str,
        opfs_dir: &str,
        opfs_name: &str,
    ) -> js_sys::Promise;

    /// Copies a file out of DuckDB's worker VFS; resolves with its bytes
    /// (a Uint8Array) — the download path for generated exports.
    #[wasm_bindgen(js_name = exportFileBytes)]
    fn glue_export_file_bytes(vfs_path: &str) -> js_sys::Promise;

    /// Copies a file from OPFS into DuckDB's worker VFS; resolves with
    /// the byte length registered. Rejects if the OPFS file is missing.
    #[wasm_bindgen(js_name = importFileFromOpfs)]
    fn glue_import_file_from_opfs(
        opfs_dir: &str,
        opfs_name: &str,
        vfs_path: &str,
    ) -> js_sys::Promise;

    /// Registers an OPFS file's bytes in the worker VFS under
    /// `vfs_path`; `opfs_path` is a slash-separated path relative to
    /// the OPFS root (nested directories allowed). Resolves with the
    /// byte length registered; rejects if the OPFS file is missing.
    #[wasm_bindgen(js_name = registerOpfsFile)]
    fn glue_register_opfs_file(opfs_path: &str, vfs_path: &str) -> js_sys::Promise;

    /// Removes a file from DuckDB's worker VFS.
    #[wasm_bindgen(js_name = dropFile)]
    fn glue_drop_file(vfs_path: &str) -> js_sys::Promise;

    /// Opens the separate persistent project database for a save.
    /// Resolves with "opfs"; rejects when native OPFS direct I/O is
    /// unavailable.
    #[wasm_bindgen(js_name = openPersistentDbForSave)]
    fn glue_open_persistent_db_for_save(name: &str) -> js_sys::Promise;

    /// Opens the separate persistent project database for a load.
    /// Rejects when the project file does not exist in OPFS. Resolves
    /// with the mechanism used: "opfs" or "vfs".
    #[wasm_bindgen(js_name = openPersistentDbForLoad)]
    fn glue_open_persistent_db_for_load(name: &str) -> js_sys::Promise;

    /// Runs one statement on the persistent connection; resolves with
    /// the result rows as a JSON array string.
    #[wasm_bindgen(js_name = runPersistent)]
    fn glue_run_persistent(sql: &str) -> js_sys::Promise;

    /// Runs many statements sequentially on the persistent connection;
    /// resolves with a JSON array of per-statement row arrays.
    #[wasm_bindgen(js_name = runPersistentBatch)]
    fn glue_run_persistent_batch(sqls_json: &str) -> js_sys::Promise;

    /// Closes the persistent instance. `mode` is "save-ok",
    /// "save-failed" or "load" (see the glue docs).
    #[wasm_bindgen(js_name = closePersistentDb)]
    fn glue_close_persistent_db(mode: &str) -> js_sys::Promise;

    /// Prepares a statement on the analytics connection; resolves with
    /// the numeric statement id.
    #[wasm_bindgen(js_name = prepareStatement)]
    fn glue_prepare_statement(sql: &str) -> js_sys::Promise;

    /// Runs a prepared statement with JSON-array parameters; resolves
    /// with the result rows as a JSON array string.
    #[wasm_bindgen(js_name = queryPrepared)]
    fn glue_query_prepared(id: u32, params_json: &str) -> js_sys::Promise;

    /// Closes a prepared statement (idempotent in the glue).
    #[wasm_bindgen(js_name = closePrepared)]
    fn glue_close_prepared(id: u32) -> js_sys::Promise;
}

/// Extracts a human-readable message from a rejected promise value:
/// the string itself if it is one, else the `.message` property of an
/// `Error` object, else the debug representation.
fn js_error_message(value: &JsValue) -> String {
    if let Some(s) = value.as_string() {
        return s;
    }
    if let Ok(message) = js_sys::Reflect::get(value, &JsValue::from_str("message")) {
        if let Some(s) = message.as_string() {
            return s;
        }
    }
    format!("{value:?}")
}

/// Awaits a glue promise, mapping rejection to an error message.
async fn settle(promise: js_sys::Promise) -> Result<JsValue, String> {
    js_sys::futures::JsFuture::from(promise)
        .await
        .map_err(|err| js_error_message(&err))
}

pub async fn init() -> Result<(), String> {
    let value = settle(glue_init()).await?;
    if value.as_bool() == Some(true) {
        Ok(())
    } else {
        Err("glue init resolved without confirming availability".to_string())
    }
}

pub fn is_available() -> bool {
    glue_is_available()
}

pub async fn query(sql: &str) -> Result<String, String> {
    let value = settle(glue_query(sql)).await?;
    value
        .as_string()
        .ok_or_else(|| "glue query resolved with a non-string value".to_string())
}

/// Awaits a glue promise that resolves with a JSON string.
async fn settle_json(promise: js_sys::Promise, what: &str) -> Result<String, String> {
    let value = settle(promise).await?;
    value
        .as_string()
        .ok_or_else(|| format!("glue {what} resolved with a non-string value"))
}

/// Awaits a glue promise that resolves with a byte count.
async fn settle_count(promise: js_sys::Promise, what: &str) -> Result<usize, String> {
    let value = settle(promise).await?;
    value
        .as_f64()
        .map(|n| n as usize)
        .ok_or_else(|| format!("glue {what} resolved with a non-number value"))
}

pub async fn query_batch(sqls_json: &str) -> Result<String, String> {
    settle_json(glue_query_batch(sqls_json), "queryBatch").await
}

pub async fn query_params(sql: &str, params_json: &str) -> Result<String, String> {
    settle_json(glue_query_params(sql, params_json), "queryParams").await
}

pub fn query_count() -> u64 {
    glue_get_query_count() as u64
}

pub fn opfs_available() -> bool {
    glue_opfs_available()
}

pub async fn export_file_to_opfs(
    vfs_path: &str,
    opfs_dir: &str,
    opfs_name: &str,
) -> Result<usize, String> {
    settle_count(
        glue_export_file_to_opfs(vfs_path, opfs_dir, opfs_name),
        "exportFileToOpfs",
    )
    .await
}

/// Copies a file out of DuckDB's worker VFS and returns its bytes (the
/// download path for generated exports; no OPFS involved).
pub async fn export_file_bytes(vfs_path: &str) -> Result<Vec<u8>, String> {
    let value = settle(glue_export_file_bytes(vfs_path)).await?;
    let array = value.dyn_into::<js_sys::Uint8Array>().map_err(|_| {
        "glue exportFileBytes resolved with a non-Uint8Array value".to_string()
    })?;
    Ok(array.to_vec())
}

pub async fn import_file_from_opfs(
    opfs_dir: &str,
    opfs_name: &str,
    vfs_path: &str,
) -> Result<usize, String> {
    settle_count(
        glue_import_file_from_opfs(opfs_dir, opfs_name, vfs_path),
        "importFileFromOpfs",
    )
    .await
}

/// Registers an OPFS file's bytes in the worker VFS under `vfs_path`;
/// `opfs_path` is a slash-separated path relative to the OPFS root
/// (nested directories allowed). Returns the byte length registered.
pub async fn register_opfs_file(opfs_path: &str, vfs_path: &str) -> Result<usize, String> {
    settle_count(
        glue_register_opfs_file(opfs_path, vfs_path),
        "registerOpfsFile",
    )
    .await
}

pub async fn drop_file(vfs_path: &str) -> Result<(), String> {
    settle(glue_drop_file(vfs_path)).await.map(|_| ())
}

/// Opens the persistent project database for a save; resolves with
/// "opfs" or rejects when native OPFS direct I/O is unavailable.
pub async fn open_persistent_db_for_save(name: &str) -> Result<String, String> {
    settle_json(
        glue_open_persistent_db_for_save(name),
        "openPersistentDbForSave",
    )
    .await
}

/// Opens the persistent project database for a load; resolves with the
/// mechanism ("opfs" or "vfs"), rejects when the project is missing.
pub async fn open_persistent_db_for_load(name: &str) -> Result<String, String> {
    settle_json(
        glue_open_persistent_db_for_load(name),
        "openPersistentDbForLoad",
    )
    .await
}

/// Runs one statement on the persistent connection.
pub async fn run_persistent(sql: &str) -> Result<String, String> {
    settle_json(glue_run_persistent(sql), "runPersistent").await
}

/// Runs a batch of statements sequentially on the persistent
/// connection.
pub async fn run_persistent_batch(sqls_json: &str) -> Result<String, String> {
    settle_json(glue_run_persistent_batch(sqls_json), "runPersistentBatch").await
}

/// Closes the persistent instance. `mode` is "save-ok", "save-failed"
/// or "load".
pub async fn close_persistent_db(mode: &str) -> Result<(), String> {
    settle(glue_close_persistent_db(mode)).await.map(|_| ())
}

/// Prepares a statement on the analytics connection; resolves with the
/// statement id.
pub async fn prepare_statement(sql: &str) -> Result<u32, String> {
    let value = settle(glue_prepare_statement(sql)).await?;
    value
        .as_f64()
        .map(|n| n as u32)
        .ok_or_else(|| "glue prepareStatement resolved with a non-number value".to_string())
}

/// Runs a prepared statement with JSON-array parameters.
pub async fn query_prepared(id: u32, params_json: &str) -> Result<String, String> {
    settle_json(glue_query_prepared(id, params_json), "queryPrepared").await
}

/// Closes a prepared statement.
pub async fn close_prepared(id: u32) -> Result<(), String> {
    settle(glue_close_prepared(id)).await.map(|_| ())
}
