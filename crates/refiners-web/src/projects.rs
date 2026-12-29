//! Named-project management over OPFS (Origin Private File System).
//!
//! # Storage layout
//!
//! A project named `N` is two files in the OPFS root:
//!
//! - `N.json` — the grid, byte-identical to the file export shape
//!   (`crate::grid_json` / `crate::parse_grid`).
//! - a history sidecar: `history.json` for the project named `project`
//!   (the default current-session pair written by the wasm32-gated
//!   `save_project_opfs` / `save_history_opfs` wrappers), and
//!   `N.history.json` for every other name.
//!
//! Two more sidecars follow the same pattern:
//!
//! - a facet-labels sidecar (`facet_labels.json` for `project`,
//!   `N.facet_labels.json` otherwise — see [`facet_labels_file_name`]),
//!   holding the app layer's custom facet value labels (#1011).
//! - `settings.json` — the small app-settings document (see
//!   [`load_settings`]), excluded from project listing like the
//!   sidecars.
//! - `export_templates.json` — the saved export templates document
//!   (#468, see [`load_templates`]), excluded from project listing and
//!   reserved as a project name like the sidecars.
//!
//! DuckDB-persisted projects (`N.duckdb`, written by the app layer's
//! duckdb persistence module) are recognized minimally here
//! ([`is_duckdb_file_name`]) so the raw root listing
//! ([`list_root_files`]) can surface them; the rich recognition and
//! display formatting stay app-side (dependency runs app→web only).
//!
//! Listing shows every `.json` root file except the sidecars, settings
//! and the export-templates document, so the default current-session
//! pair appears as the project `project` and stays fully compatible
//! with the header's OPFS save/load buttons.
//!
//! # Why raw web-sys instead of the `opfs` crate
//!
//! The `opfs` crate (used by `lib.rs`'s current-session wrappers) exposes
//! directory iteration as a `futures` `Stream` (which would add a
//! `futures-util` dependency) and its file handles do not expose
//! `lastModified`. The few calls needed here — `getDirectory`, `entries`,
//! `getFileHandle`, `removeEntry`, `getFile`, `createWritable` — are all
//! stable web-sys bindings over the same OPFS root
//! (`navigator.storage.getDirectory()`), so this module uses web-sys
//! directly and sees exactly the same files as the `opfs`-crate wrappers.
//!
//! # Browser support
//!
//! OPFS root access and directory iteration ship in current Chrome, Edge,
//! Firefox, and Safari. All functions are wasm32-only in behavior; host
//! targets get stubs reporting unavailable (same pattern as the other
//! wasm-only modules). The pure name/format logic is host-tested.

/// A saved project as listed in the project panel.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectInfo {
    /// Display name (grid file name without the `.json` suffix).
    pub name: String,
    /// Grid file size in bytes.
    pub size_bytes: u64,
    /// `File.lastModified` of the grid file (ms since the epoch).
    pub saved_at_ms: f64,
}

/// A raw OPFS root file entry: the file name plus its metadata, before
/// any project-format recognition. The app layer composes these with
/// its own listing rules (JSON projects via [`is_project_file`],
/// DuckDB projects via its persistence module's helpers).
#[derive(Clone, Debug, PartialEq)]
pub struct OpfsFileEntry {
    /// The root file name, e.g. `foo.json` or `foo.duckdb`.
    pub file_name: String,
    /// File size in bytes.
    pub size_bytes: u64,
    /// `File.lastModified` (ms since the epoch).
    pub saved_at_ms: f64,
}

/// A loaded project: the grid JSON plus the history sidecar when one
/// exists (older or grid-only projects load with `history_json: None`).
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedProject {
    /// The grid file contents (a [`crate::parse_grid`]-compatible JSON
    /// document).
    pub grid_json: String,
    /// The history sidecar contents when present and readable.
    pub history_json: Option<String>,
}

/// Maximum length of a project name (characters, after normalization).
pub const MAX_PROJECT_NAME_LEN: usize = 64;

/// The OPFS root file holding the app settings document (a flat JSON
/// object of string keys to string values; see [`settings_from_json`]).
/// Excluded from project listing and reserved as a project name so a
/// project grid file can never collide with it.
pub const SETTINGS_FILE: &str = "settings.json";

/// Maximum byte size of the settings document.
pub const MAX_SETTINGS_BYTES: usize = 64 * 1024;

/// Maximum number of keys in the settings document.
pub const MAX_SETTINGS_KEYS: usize = 64;

/// The OPFS root file holding the saved export templates (#468 —
/// beyond-parity extension; OpenRefine master has no multi-template
/// save/load). Excluded from project listing and reserved as a project
/// name so a project grid file can never collide with it.
pub const TEMPLATES_FILE: &str = "export_templates.json";

/// Maximum number of saved templates.
pub const MAX_TEMPLATES: usize = 32;
/// Maximum byte length of one template name.
pub const MAX_TEMPLATE_NAME_BYTES: usize = 64;
/// Maximum byte length of one template source (mirrors the templating
/// exporter's source cap).
pub const MAX_TEMPLATE_SOURCE_BYTES: usize = 64 * 1024;
/// Maximum total byte size of the templates document.
pub const MAX_TEMPLATES_BYTES: usize = 1024 * 1024;

/// Validates and normalizes a project name for save-as / rename.
///
/// Returns the normalized display name (no `.json` suffix; a suffix the
/// user typed is stripped case-insensitively). Rejects empty names, path
/// separators and control characters, leading dots, names reserved for
/// sidecar and settings files (`history`, `*.history`, `facet_labels`,
/// `*.facet_labels`, `settings`, `export_templates`), and names longer
/// than [`MAX_PROJECT_NAME_LEN`].
pub fn validate_project_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    let lower = trimmed.to_lowercase();
    let stripped = if lower.ends_with(".json") {
        &trimmed[..trimmed.len() - ".json".len()]
    } else {
        trimmed
    };
    if stripped.is_empty() {
        return Err("project name must not be empty".to_string());
    }
    if stripped
        .chars()
        .any(|c| c == '/' || c == '\\' || c.is_control())
    {
        return Err(
            "project name must not contain path separators or control characters".to_string(),
        );
    }
    if stripped.starts_with('.') {
        return Err("project name must not start with a dot".to_string());
    }
    if stripped == "history"
        || stripped.ends_with(".history")
        || stripped == "facet_labels"
        || stripped.ends_with(".facet_labels")
        || stripped == "settings"
        || stripped == "export_templates"
    {
        return Err(format!(
            "'{stripped}' is reserved for sidecar or settings files"
        ));
    }
    if stripped.chars().count() > MAX_PROJECT_NAME_LEN {
        return Err(format!(
            "project name must be at most {MAX_PROJECT_NAME_LEN} characters"
        ));
    }
    Ok(stripped.to_string())
}

/// The OPFS root file name holding a project's grid.
pub fn project_file_name(name: &str) -> String {
    format!("{name}.json")
}

/// The OPFS root file name holding a project's history sidecar.
///
/// The project named `project` is the default current-session pair written
/// by the wasm32-gated `save_project_opfs` / `save_history_opfs` wrappers,
/// whose sidecar is the plain `history.json`; every other project uses
/// `<name>.history.json`.
pub fn history_file_name(name: &str) -> String {
    if name == "project" {
        "history.json".to_string()
    } else {
        format!("{name}.history.json")
    }
}

/// The OPFS root file name holding a project's facet-labels sidecar
/// (#1011).
///
/// The project named `project` (the default current-session pair) keeps
/// the global file name `facet_labels.json`; every other project uses
/// `<name>.facet_labels.json`. Loading falls back to the global file
/// when a project's own sidecar is absent (backward compatibility with
/// older saves); the next save writes the per-project file, migrating
/// the labels.
pub fn facet_labels_file_name(name: &str) -> String {
    if name == "project" {
        "facet_labels.json".to_string()
    } else {
        format!("{name}.facet_labels.json")
    }
}

/// The OPFS root file name of a DuckDB-persisted project.
///
/// Minimal recognition only: the app layer's duckdb persistence module
/// owns the full name validation (dependency runs app→web only).
pub fn duckdb_file_name(name: &str) -> String {
    format!("{name}.duckdb")
}

/// Validates a root-level OPFS file name (no directories): non-empty,
/// no path separators, no NUL byte. Shared by `write_opfs_bytes` and
/// `delete_opfs_file` (internal upload files); pure and host-tested.
pub fn validate_root_file_name(file_name: &str) -> Result<(), String> {
    if file_name.is_empty()
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.contains('\0')
    {
        return Err(format!("'{file_name}' is not a valid OPFS root file name"));
    }
    Ok(())
}

/// Whether an OPFS root entry file name looks like a DuckDB-persisted
/// project file (`.duckdb` suffix with a plausible base name).
///
/// Deliberately minimal — suffix, non-empty base, no path separators or
/// control characters, no leading dot, length cap. The app layer
/// re-validates with its persistence module's full rules when composing
/// listings and when loading; this check only keeps obviously foreign
/// files out of the raw listing and guards the delete helper.
pub fn is_duckdb_file_name(file_name: &str) -> bool {
    const SUFFIX: &str = ".duckdb";
    if file_name.len() <= SUFFIX.len() {
        return false;
    }
    let (base, suffix) = file_name.split_at(file_name.len() - SUFFIX.len());
    if !suffix.eq_ignore_ascii_case(SUFFIX) {
        return false;
    }
    !base.is_empty()
        && !base.starts_with('.')
        && !base
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control())
        && base.chars().count() <= MAX_PROJECT_NAME_LEN
}

/// Whether an OPFS root entry file name is a listable project grid file
/// (`.json`, excluding `history.json` and `*.history.json`
/// sidecars, the facet-labels sidecars, the settings file, and the
/// export-templates file).
pub fn is_project_file(file_name: &str) -> bool {
    file_name.ends_with(".json")
        && !file_name.starts_with('.')
        && file_name != "history.json"
        && !file_name.ends_with(".history.json")
        && file_name != SETTINGS_FILE
        && file_name != TEMPLATES_FILE
        && file_name != "facet_labels.json"
        && !file_name.ends_with(".facet_labels.json")
}

/// The display name of a project grid file (strips the `.json` suffix).
pub fn project_display_name(file_name: &str) -> String {
    file_name
        .strip_suffix(".json")
        .unwrap_or(file_name)
        .to_string()
}

/// Formats a `File.lastModified` value (ms since the epoch) as
/// `YYYY-MM-DD HH:MM:SS UTC`. Negative or non-finite values (no meaningful
/// mtime) render as `unknown`.
pub fn format_saved_at(ms: f64) -> String {
    if !ms.is_finite() || ms < 0.0 {
        return "unknown".to_string();
    }
    let secs = (ms / 1000.0) as u64;
    let days = (secs / 86_400) as i64;
    let secs_of_day = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        secs_of_day / 3600,
        (secs_of_day / 60) % 60,
        secs_of_day % 60
    )
}

/// Days since 1970-01-01 → (year, month, day), proleptic Gregorian.
/// Howard Hinnant's `civil_from_days` algorithm (public domain); the
/// era division is pre-adjusted for Rust's truncating integer division.
/// Hand-rolled because the workspace carries no date/time dependency and
/// a civil-date conversion is ~15 lines.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// One-line display of a project for the panel list: name, humanized
/// size, and save time.
pub fn format_project_info(info: &ProjectInfo) -> String {
    format!(
        "{} — {}, saved {}",
        info.name,
        crate::quota::format_bytes(info.size_bytes),
        format_saved_at(info.saved_at_ms)
    )
}

// ---------------------------------------------------------------------------
// App settings document (settings.json): a flat JSON object of string
// keys to string values, persisted in the OPFS root so UI preferences
// (e.g. the storage-format toggle) survive reloads. Kept here rather
// than in a new module because the OPFS helpers below already exist;
// the codec is pure and host-tested.
// ---------------------------------------------------------------------------

/// Serializes a settings map to its JSON document shape.
pub fn settings_to_json(settings: &std::collections::BTreeMap<String, String>) -> String {
    let obj: serde_json::Map<String, serde_json::Value> = settings
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
        .collect();
    serde_json::Value::Object(obj).to_string()
}

/// Parses a settings document. The input is untrusted (OPFS-loaded):
/// non-JSON, non-object shapes, non-string values, oversized documents
/// and too many keys are rejected with a clear error.
pub fn settings_from_json(
    json: &str,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    if json.len() > MAX_SETTINGS_BYTES {
        return Err(format!(
            "settings document is {} bytes, exceeding the {MAX_SETTINGS_BYTES}-byte budget",
            json.len()
        ));
    }
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("settings: invalid JSON: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "settings: top level is not an object".to_string())?;
    if obj.len() > MAX_SETTINGS_KEYS {
        return Err(format!(
            "settings: {} keys exceed the {MAX_SETTINGS_KEYS}-key budget",
            obj.len()
        ));
    }
    let mut out = std::collections::BTreeMap::new();
    for (key, value) in obj {
        let text = value
            .as_str()
            .ok_or_else(|| format!("settings: value for '{key}' is not a string"))?;
        out.insert(key.clone(), text.to_string());
    }
    Ok(out)
}

/// Serializes the saved-templates map (template name → minijinja
/// source) to its JSON shape: a flat object. Deterministic key order
/// (BTreeMap) keeps the file stable across saves.
pub fn templates_to_json(templates: &std::collections::BTreeMap<String, String>) -> String {
    let obj: serde_json::Map<String, serde_json::Value> = templates
        .iter()
        .map(|(name, source)| (name.clone(), serde_json::Value::String(source.clone())))
        .collect();
    serde_json::Value::Object(obj).to_string()
}

/// Parses a templates document (the output shape of
/// [`templates_to_json`]). OPFS content is untrusted: budgets on the
/// document size, template count, name length and per-source length,
/// and every value must be a string.
pub fn templates_from_json(
    json: &str,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    if json.len() > MAX_TEMPLATES_BYTES {
        return Err(format!(
            "templates document is {} bytes, exceeding the {MAX_TEMPLATES_BYTES}-byte budget",
            json.len()
        ));
    }
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("templates: invalid JSON: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "templates: top level is not an object".to_string())?;
    if obj.len() > MAX_TEMPLATES {
        return Err(format!(
            "templates: {} entries exceed the {MAX_TEMPLATES}-template budget",
            obj.len()
        ));
    }
    let mut out = std::collections::BTreeMap::new();
    for (name, value) in obj {
        if name.is_empty() {
            return Err("templates: empty template name".to_string());
        }
        if name.len() > MAX_TEMPLATE_NAME_BYTES {
            return Err(format!(
                "templates: name '{name}' exceeds the {MAX_TEMPLATE_NAME_BYTES}-byte budget"
            ));
        }
        let source = value
            .as_str()
            .ok_or_else(|| format!("templates: source for '{name}' is not a string"))?;
        if source.len() > MAX_TEMPLATE_SOURCE_BYTES {
            return Err(format!(
                "templates: source for '{name}' exceeds the {MAX_TEMPLATE_SOURCE_BYTES}-byte budget"
            ));
        }
        out.insert(name.clone(), source.to_string());
    }
    Ok(out)
}

#[cfg(target_arch = "wasm32")]
mod wasm_impl {
    use super::*;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    /// Formats a JS error value as `context: Name: message` (falling back
    /// to the debug representation when the value has neither property).
    fn js_err(context: &str, err: JsValue) -> String {
        let name = js_error_name(&err);
        let message = js_sys::Reflect::get(&err, &JsValue::from_str("message"))
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        if name.is_empty() && message.is_empty() {
            format!("{context}: {err:?}")
        } else if message.is_empty() {
            format!("{context}: {name}")
        } else {
            format!("{context}: {name}: {message}")
        }
    }

    /// The DOMException `name` of a JS error value ("" when absent).
    fn js_error_name(err: &JsValue) -> String {
        js_sys::Reflect::get(err, &JsValue::from_str("name"))
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default()
    }

    /// The OPFS root directory handle (`navigator.storage.getDirectory()`)
    /// — the same root the `opfs`-crate wrappers in `lib.rs` use.
    async fn opfs_root() -> Result<web_sys::FileSystemDirectoryHandle, String> {
        let window = web_sys::window().ok_or_else(|| "no browser window".to_string())?;
        let value = JsFuture::from(window.navigator().storage().get_directory())
            .await
            .map_err(|e| js_err("OPFS unavailable", e))?;
        value
            .dyn_into::<web_sys::FileSystemDirectoryHandle>()
            .map_err(|_| "OPFS root is not a directory handle".to_string())
    }

    /// Reads a UTF-8 text file from the OPFS root. `Ok(None)` when the
    /// file does not exist (`NotFoundError`); other failures are `Err`.
    async fn try_read_text_file(
        dir: &web_sys::FileSystemDirectoryHandle,
        name: &str,
    ) -> Result<Option<String>, String> {
        let handle_value = match JsFuture::from(dir.get_file_handle(name)).await {
            Ok(v) => v,
            Err(e) => {
                if js_error_name(&e) == "NotFoundError" {
                    return Ok(None);
                }
                return Err(js_err(&format!("cannot open '{name}'"), e));
            }
        };
        let handle: web_sys::FileSystemFileHandle = handle_value
            .dyn_into()
            .map_err(|_| format!("'{name}' is not a file"))?;
        let file: web_sys::File = JsFuture::from(handle.get_file())
            .await
            .map_err(|e| js_err(&format!("cannot read '{name}'"), e))?
            .dyn_into()
            .map_err(|_| format!("'{name}' did not resolve to a File"))?;
        let text = JsFuture::from(file.text())
            .await
            .map_err(|e| js_err(&format!("cannot read '{name}'"), e))?;
        text.as_string()
            .map(Some)
            .ok_or_else(|| format!("'{name}' is not valid UTF-8 text"))
    }

    /// Writes (creating or truncating) a UTF-8 text file in the OPFS root.
    async fn write_text_file(
        dir: &web_sys::FileSystemDirectoryHandle,
        name: &str,
        text: &str,
    ) -> Result<(), String> {
        let options = web_sys::FileSystemGetFileOptions::new();
        options.set_create(true);
        let handle: web_sys::FileSystemFileHandle =
            JsFuture::from(dir.get_file_handle_with_options(name, &options))
                .await
                .map_err(|e| js_err(&format!("cannot create '{name}'"), e))?
                .dyn_into()
                .map_err(|_| format!("'{name}' is not a file"))?;
        let stream: web_sys::FileSystemWritableFileStream =
            JsFuture::from(handle.create_writable())
                .await
                .map_err(|e| js_err(&format!("cannot write '{name}'"), e))?
                .dyn_into()
                .map_err(|_| format!("'{name}' did not resolve to a writable stream"))?;
        let write = stream
            .write_with_str(text)
            .map_err(|e| js_err(&format!("cannot write '{name}'"), e))?;
        JsFuture::from(write)
            .await
            .map_err(|e| js_err(&format!("cannot write '{name}'"), e))?;
        // `close` comes from the `WritableStream` superclass (deref).
        JsFuture::from(stream.close())
            .await
            .map_err(|e| js_err(&format!("cannot close '{name}'"), e))?;
        Ok(())
    }

    /// Lists every file in the OPFS root with its metadata, sorted by
    /// file name. Recognition (which files are projects, sidecars or
    /// foreign files) is the caller's job — see [`is_project_file`],
    /// [`is_duckdb_file_name`] and the app layer's listing composition.
    pub async fn list_root_files() -> Result<Vec<OpfsFileEntry>, String> {
        let dir = opfs_root().await?;
        let iter = dir.entries();
        let mut files = Vec::new();
        loop {
            // `AsyncIterator::next` is catch-style: it returns a
            // `Result<Promise, JsValue>`; the promise resolves to an
            // object with `done` / `value` properties (read via Reflect
            // to avoid depending on js-sys's generic `IteratorNext`).
            let promise = iter
                .next()
                .map_err(|e| js_err("directory iteration failed", e))?;
            let next = JsFuture::from(promise)
                .await
                .map_err(|e| js_err("directory iteration failed", e))?;
            let done = js_sys::Reflect::get(&next, &JsValue::from_str("done"))
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if done {
                break;
            }
            let entry = js_sys::Reflect::get(&next, &JsValue::from_str("value"))
                .map_err(|e| js_err("directory entry has no value", e))?;
            // `entries()` yields `[name, handle]` pairs.
            let pair: js_sys::Array = entry
                .dyn_into()
                .map_err(|_| "directory entry is not a [name, handle] pair".to_string())?;
            let file_name = pair.get(0).as_string().unwrap_or_default();
            let handle: web_sys::FileSystemHandle = pair
                .get(1)
                .dyn_into()
                .map_err(|_| format!("entry '{file_name}' has no handle"))?;
            if handle.kind() != web_sys::FileSystemHandleKind::File {
                continue; // skip subdirectories
            }
            let file_handle: web_sys::FileSystemFileHandle = handle
                .dyn_into()
                .map_err(|_| format!("entry '{file_name}' is not a file handle"))?;
            let file: web_sys::File = JsFuture::from(file_handle.get_file())
                .await
                .map_err(|e| js_err(&format!("cannot stat '{file_name}'"), e))?
                .dyn_into()
                .map_err(|_| format!("'{file_name}' did not resolve to a File"))?;
            files.push(OpfsFileEntry {
                file_name,
                size_bytes: file.size() as u64,
                saved_at_ms: file.last_modified(),
            });
        }
        files.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        Ok(files)
    }

    /// Lists the saved JSON projects in the OPFS root, sorted by name.
    /// Derived from [`list_root_files`] so the iteration logic lives in
    /// exactly one place.
    pub async fn list_projects() -> Result<Vec<ProjectInfo>, String> {
        let files = list_root_files().await?;
        Ok(files
            .iter()
            .filter(|f| is_project_file(&f.file_name))
            .map(|f| ProjectInfo {
                name: project_display_name(&f.file_name),
                size_bytes: f.size_bytes,
                saved_at_ms: f.saved_at_ms,
            })
            .collect())
    }

    /// Loads a project's grid JSON plus its history sidecar when present.
    /// `Ok(None)` when no project with that name exists. A missing or
    /// unreadable sidecar never blocks the grid load (same policy as the
    /// app's OPFS load handler).
    pub async fn load_project(name: &str) -> Result<Option<LoadedProject>, String> {
        let name = validate_project_name(name)?;
        let dir = opfs_root().await?;
        let Some(grid_json) = try_read_text_file(&dir, &project_file_name(&name)).await? else {
            return Ok(None);
        };
        let history_json =
            try_read_text_file(&dir, &history_file_name(&name))
                .await
                .unwrap_or_default();
        Ok(Some(LoadedProject {
            grid_json,
            history_json,
        }))
    }

    /// Saves the current grid + history as a named project (save-as).
    /// Guards the write with the quota pre-check; if the sidecar write
    /// fails after the grid file was written, the error is still
    /// surfaced so the caller can report the partial save.
    pub async fn save_project(
        name: &str,
        grid_json: &str,
        history_json: &str,
    ) -> Result<(), String> {
        let name = validate_project_name(name)?;
        crate::quota::ensure_space(grid_json.len() + history_json.len()).await?;
        let dir = opfs_root().await?;
        write_text_file(&dir, &project_file_name(&name), grid_json).await?;
        write_text_file(&dir, &history_file_name(&name), history_json).await?;
        Ok(())
    }

    /// Whether a root-level file exists, without reading its contents
    /// (works for binary files like `.duckdb`). Best-effort: any
    /// lookup error other than success reads as "absent", which is the
    /// safe failure mode for the sidecar-sharing guards below (keeping
    /// a sidecar is always safer than deleting one still in use).
    async fn opfs_file_exists(
        dir: &web_sys::FileSystemDirectoryHandle,
        file_name: &str,
    ) -> bool {
        let options = web_sys::FileSystemGetFileOptions::new();
        options.set_create(false);
        JsFuture::from(dir.get_file_handle_with_options(file_name, &options))
            .await
            .is_ok()
    }

    /// Deletes a project's grid file and, best-effort, its history and
    /// facet-labels sidecars (missing sidecars are expected for
    /// grid-only projects and must not fail the delete). The
    /// facet-labels sidecar is shared per project NAME across storage
    /// formats, so it is only removed when no same-named DuckDB project
    /// still needs it.
    pub async fn delete_project(name: &str) -> Result<(), String> {
        let name = validate_project_name(name)?;
        let dir = opfs_root().await?;
        let grid_file = project_file_name(&name);
        if let Err(e) = JsFuture::from(dir.remove_entry(&grid_file)).await {
            if js_error_name(&e) == "NotFoundError" {
                return Err(format!("project '{name}' does not exist"));
            }
            return Err(js_err(&format!("cannot delete '{grid_file}'"), e));
        }
        let _ = JsFuture::from(dir.remove_entry(&history_file_name(&name))).await;
        if !opfs_file_exists(&dir, &duckdb_file_name(&name)).await {
            let _ = JsFuture::from(dir.remove_entry(&facet_labels_file_name(&name))).await;
        }
        Ok(())
    }

    /// Deletes a DuckDB-persisted project file (`<name>.duckdb`).
    ///
    /// Minimal recognition only: the file name must pass
    /// [`is_duckdb_file_name`]; the app layer's persistence module owns
    /// the full name rules. Best-effort removal of the project's
    /// facet-labels sidecar as well (the DuckDB file itself carries
    /// grid + history; labels live in the JSON sidecar).
    pub async fn delete_duckdb_project(name: &str) -> Result<(), String> {
        let file_name = duckdb_file_name(name.trim());
        if !is_duckdb_file_name(&file_name) {
            return Err(format!("'{name}' is not a valid DuckDB project name"));
        }
        let dir = opfs_root().await?;
        if let Err(e) = JsFuture::from(dir.remove_entry(&file_name)).await {
            if js_error_name(&e) == "NotFoundError" {
                return Err(format!("project '{name}' does not exist"));
            }
            return Err(js_err(&format!("cannot delete '{file_name}'"), e));
        }
        // The labels sidecar name follows the JSON project rules; a
        // DuckDB project name that is invalid there simply has no
        // sidecar to remove (best-effort anyway). The sidecar is shared
        // per project name across storage formats, so it is only
        // removed when no same-named JSON project still needs it.
        if let Ok(normalized) = validate_project_name(name) {
            if !opfs_file_exists(&dir, &project_file_name(&normalized)).await {
                let _ =
                    JsFuture::from(dir.remove_entry(&facet_labels_file_name(&normalized))).await;
            }
        }
        Ok(())
    }

    /// Reads raw bytes from a binary OPFS file (such as `.duckdb`).
    /// Returns `Ok(None)` on `NotFoundError`.
    async fn try_read_binary_file(
        dir: &web_sys::FileSystemDirectoryHandle,
        name: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        let handle_value = match JsFuture::from(dir.get_file_handle(name)).await {
            Ok(v) => v,
            Err(e) => {
                if js_error_name(&e) == "NotFoundError" {
                    return Ok(None);
                }
                return Err(js_err(&format!("cannot open '{name}'"), e));
            }
        };
        let handle: web_sys::FileSystemFileHandle = handle_value
            .dyn_into()
            .map_err(|_| format!("'{name}' is not a file"))?;
        let file: web_sys::File = JsFuture::from(handle.get_file())
            .await
            .map_err(|e| js_err(&format!("cannot read '{name}'"), e))?
            .dyn_into()
            .map_err(|_| format!("'{name}' did not resolve to a File"))?;
        let size = file.size() as usize;
        if size > refiners_core::importer::MAX_IMPORT_BYTES {
            return Err(format!(
                "'{name}' is {size} bytes, exceeding the {}-byte budget",
                refiners_core::importer::MAX_IMPORT_BYTES
            ));
        }
        let buf = JsFuture::from(file.array_buffer())
            .await
            .map_err(|e| js_err(&format!("cannot read '{name}' bytes"), e))?;
        Ok(Some(js_sys::Uint8Array::new(&buf).to_vec()))
    }

    /// Renames a DuckDB-persisted project (`<old>.duckdb` -> `<new>.duckdb`),
    /// mirroring [`rename_project`]: validates both names, checks the target
    /// does not exist, reads the source bytes and optional `facet_labels`
    /// sidecar before writing anything, checks storage quota, writes the new
    /// files, and only then removes the old `.duckdb` file (and old sidecar
    /// when no same-named JSON project still uses it).
    pub async fn rename_duckdb_project(old_name: &str, new_name: &str) -> Result<(), String> {
        let old_trimmed = old_name.trim();
        let new_trimmed = new_name.trim();
        let old_file = duckdb_file_name(old_trimmed);
        let new_file = duckdb_file_name(new_trimmed);
        if !is_duckdb_file_name(&old_file) {
            return Err(format!("'{old_name}' is not a valid DuckDB project name"));
        }
        if !is_duckdb_file_name(&new_file) {
            return Err(format!("'{new_name}' is not a valid DuckDB project name"));
        }
        if old_trimmed == new_trimmed {
            return Err("the new name matches the current name".to_string());
        }
        let dir = opfs_root().await?;
        if opfs_file_exists(&dir, &new_file).await {
            return Err(format!("a DuckDB project named '{new_trimmed}' already exists"));
        }
        let Some(bytes) = try_read_binary_file(&dir, &old_file).await? else {
            return Err(format!("project '{old_trimmed}' does not exist"));
        };
        let old_norm = validate_project_name(old_trimmed).ok();
        let new_norm = validate_project_name(new_trimmed).ok();
        let labels_json = if let Some(ref old_n) = old_norm {
            try_read_text_file(&dir, &facet_labels_file_name(old_n))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        let labels_len = labels_json.as_deref().map_or(0, str::len);
        crate::quota::ensure_space(bytes.len().saturating_add(labels_len)).await?;
        write_opfs_bytes(&new_file, &bytes).await?;
        if let (Some(sidecar), Some(ref new_n)) = (&labels_json, &new_norm) {
            write_text_file(&dir, &facet_labels_file_name(new_n), sidecar).await?;
        }
        delete_duckdb_project(old_trimmed).await?;
        Ok(())
    }

    /// Renames a project: reads the grid (and sidecars when present),
    /// writes them under the new name, then deletes the old files. The
    /// source is read fully before anything is written, and the old
    /// files are removed only after the new ones are safely written.
    /// Fails when the source does not exist or the target name is taken.
    pub async fn rename_project(old_name: &str, new_name: &str) -> Result<(), String> {
        let old = validate_project_name(old_name)?;
        let new = validate_project_name(new_name)?;
        if old == new {
            return Err("the new name matches the current name".to_string());
        }
        let dir = opfs_root().await?;
        if try_read_text_file(&dir, &project_file_name(&new))
            .await?
            .is_some()
        {
            return Err(format!("a project named '{new}' already exists"));
        }
        let Some(grid_json) = try_read_text_file(&dir, &project_file_name(&old)).await? else {
            return Err(format!("project '{old}' does not exist"));
        };
        let history_json = try_read_text_file(&dir, &history_file_name(&old))
            .await
            .ok()
            .flatten();
        let labels_json = try_read_text_file(&dir, &facet_labels_file_name(&old))
            .await
            .ok()
            .flatten();
        crate::quota::ensure_space(
            grid_json.len()
                + history_json.as_deref().map_or(0, str::len)
                + labels_json.as_deref().map_or(0, str::len),
        )
        .await?;
        write_text_file(&dir, &project_file_name(&new), &grid_json).await?;
        if let Some(sidecar) = &history_json {
            write_text_file(&dir, &history_file_name(&new), sidecar).await?;
        }
        if let Some(sidecar) = &labels_json {
            write_text_file(&dir, &facet_labels_file_name(&new), sidecar).await?;
        }
        delete_project(&old).await?;
        Ok(())
    }

    /// Duplicates a JSON project under a new name (#7633): reads the
    /// grid and its history/facet-label sidecars, writes them under the
    /// target name, and keeps the source intact. Fails when the source
    /// does not exist or the target name is taken.
    ///
    /// Beyond-parity extension: OpenRefine master has no
    /// duplicate-project action (#7633 is an open request). DuckDB
    /// projects are not supported — their files are binary and the
    /// web-layer copy helpers are text-only.
    pub async fn duplicate_project(source: &str, new_name: &str) -> Result<(), String> {
        let old = validate_project_name(source)?;
        let new = validate_project_name(new_name)?;
        if old == new {
            return Err("the new name matches the source name".to_string());
        }
        let dir = opfs_root().await?;
        if try_read_text_file(&dir, &project_file_name(&new))
            .await?
            .is_some()
        {
            return Err(format!("a project named '{new}' already exists"));
        }
        let Some(grid_json) = try_read_text_file(&dir, &project_file_name(&old)).await? else {
            return Err(format!("project '{old}' does not exist"));
        };
        let history_json = try_read_text_file(&dir, &history_file_name(&old))
            .await
            .ok()
            .flatten();
        let labels_json = try_read_text_file(&dir, &facet_labels_file_name(&old))
            .await
            .ok()
            .flatten();
        crate::quota::ensure_space(
            grid_json.len()
                + history_json.as_deref().map_or(0, str::len)
                + labels_json.as_deref().map_or(0, str::len),
        )
        .await?;
        write_text_file(&dir, &project_file_name(&new), &grid_json).await?;
        if let Some(sidecar) = &history_json {
            write_text_file(&dir, &history_file_name(&new), sidecar).await?;
        }
        if let Some(sidecar) = &labels_json {
            write_text_file(&dir, &facet_labels_file_name(&new), sidecar).await?;
        }
        Ok(())
    }

    /// Writes bytes to a file in the OPFS root (#705 upload path for
    /// file-source sampling). Root-level names only (no '/'), non-empty,
    /// NUL-free, within the import byte budget; the storage quota is
    /// checked first. Dot-prefixed names are recommended for internal
    /// files so they never list as projects ([`is_project_file`]).
    pub async fn write_opfs_bytes(file_name: &str, bytes: &[u8]) -> Result<(), String> {
        validate_root_file_name(file_name)?;
        if bytes.len() > refiners_core::importer::MAX_IMPORT_BYTES {
            return Err(format!(
                "refusing to write {} bytes: exceeds the byte budget",
                bytes.len()
            ));
        }
        crate::quota::ensure_space(bytes.len()).await?;
        let dir = opfs_root().await?;
        let options = web_sys::FileSystemGetFileOptions::new();
        options.set_create(true);
        let handle: web_sys::FileSystemFileHandle =
            JsFuture::from(dir.get_file_handle_with_options(file_name, &options))
                .await
                .map_err(|e| js_err(&format!("cannot create '{file_name}'"), e))?
                .dyn_into()
                .map_err(|_| format!("'{file_name}' is not a file"))?;
        let stream: web_sys::FileSystemWritableFileStream =
            JsFuture::from(handle.create_writable())
                .await
                .map_err(|e| js_err(&format!("cannot write '{file_name}'"), e))?
                .dyn_into()
                .map_err(|_| format!("'{file_name}' did not resolve to a writable stream"))?;
        let write = stream
            .write_with_u8_array(bytes)
            .map_err(|e| js_err(&format!("cannot write '{file_name}'"), e))?;
        JsFuture::from(write)
            .await
            .map_err(|e| js_err(&format!("cannot write '{file_name}'"), e))?;
        JsFuture::from(stream.close())
            .await
            .map_err(|e| js_err(&format!("cannot close '{file_name}'"), e))?;
        Ok(())
    }

    /// Deletes a root-level OPFS file by name — the counterpart of
    /// [`write_opfs_bytes`] for internal upload files (sampling and
    /// engine-import uploads), so those flows do not leak invisible
    /// dot-files into the OPFS root. Idempotent: a missing file is
    /// `Ok(())`, so best-effort cleanup call sites need no existence
    /// check. Same name rules as [`write_opfs_bytes`].
    pub async fn delete_opfs_file(file_name: &str) -> Result<(), String> {
        validate_root_file_name(file_name)?;
        let dir = opfs_root().await?;
        if let Err(e) = JsFuture::from(dir.remove_entry(file_name)).await {
            if js_error_name(&e) == "NotFoundError" {
                return Ok(());
            }
            return Err(js_err(&format!("cannot delete '{file_name}'"), e));
        }
        Ok(())
    }

    /// Loads the app settings document from `settings.json` in the OPFS
    /// root. Returns an empty map when no settings file exists yet;
    /// an invalid document is an error (the caller decides whether to
    /// fall back to defaults).
    pub async fn load_settings() -> Result<std::collections::BTreeMap<String, String>, String> {
        let dir = opfs_root().await?;
        match try_read_text_file(&dir, SETTINGS_FILE).await? {
            Some(json) => settings_from_json(&json),
            None => Ok(std::collections::BTreeMap::new()),
        }
    }

    /// Saves the app settings document to `settings.json` in the OPFS
    /// root, replacing any previous document.
    pub async fn save_settings(
        settings: &std::collections::BTreeMap<String, String>,
    ) -> Result<(), String> {
        let json = settings_to_json(settings);
        if json.len() > MAX_SETTINGS_BYTES {
            return Err(format!(
                "settings document is {} bytes, exceeding the {MAX_SETTINGS_BYTES}-byte budget",
                json.len()
            ));
        }
        crate::quota::ensure_space(json.len()).await?;
        let dir = opfs_root().await?;
        write_text_file(&dir, SETTINGS_FILE, &json).await
    }

    /// Loads the saved export templates from `export_templates.json` in
    /// the OPFS root. Returns an empty map when no file exists yet; an
    /// invalid document is an error (the caller decides whether to fall
    /// back to an empty list).
    pub async fn load_templates() -> Result<std::collections::BTreeMap<String, String>, String> {
        let dir = opfs_root().await?;
        match try_read_text_file(&dir, TEMPLATES_FILE).await? {
            Some(json) => templates_from_json(&json),
            None => Ok(std::collections::BTreeMap::new()),
        }
    }

    /// Saves the export templates to `export_templates.json` in the OPFS
    /// root, replacing any previous document.
    pub async fn save_templates(
        templates: &std::collections::BTreeMap<String, String>,
    ) -> Result<(), String> {
        let json = templates_to_json(templates);
        if json.len() > MAX_TEMPLATES_BYTES {
            return Err(format!(
                "templates document is {} bytes, exceeding the {MAX_TEMPLATES_BYTES}-byte budget",
                json.len()
            ));
        }
        crate::quota::ensure_space(json.len()).await?;
        let dir = opfs_root().await?;
        write_text_file(&dir, TEMPLATES_FILE, &json).await
    }
}

#[cfg(target_arch = "wasm32")]
pub use wasm_impl::{
    delete_duckdb_project, delete_opfs_file, delete_project, duplicate_project, list_projects,
    list_root_files, load_project, load_settings, load_templates, rename_duckdb_project,
    rename_project, save_project, save_settings, save_templates, write_opfs_bytes,
};

#[cfg(not(target_arch = "wasm32"))]
fn unavailable() -> String {
    "project management is unavailable on this target (browser wasm32 only)".to_string()
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn list_projects() -> Result<Vec<ProjectInfo>, String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn list_root_files() -> Result<Vec<OpfsFileEntry>, String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn load_project(_name: &str) -> Result<Option<LoadedProject>, String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn save_project(_name: &str, _grid_json: &str, _history_json: &str) -> Result<(), String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn delete_project(_name: &str) -> Result<(), String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn rename_project(_old_name: &str, _new_name: &str) -> Result<(), String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn delete_duckdb_project(_name: &str) -> Result<(), String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn rename_duckdb_project(_old_name: &str, _new_name: &str) -> Result<(), String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn duplicate_project(_source: &str, _new_name: &str) -> Result<(), String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn write_opfs_bytes(_file_name: &str, _bytes: &[u8]) -> Result<(), String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn delete_opfs_file(_file_name: &str) -> Result<(), String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn load_settings() -> Result<std::collections::BTreeMap<String, String>, String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn save_settings(
    _settings: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn load_templates() -> Result<std::collections::BTreeMap<String, String>, String> {
    Err(unavailable())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn save_templates(
    _templates: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    Err(unavailable())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_accepts_plain_names() {
        assert_eq!(validate_project_name("foo").unwrap(), "foo");
        assert_eq!(validate_project_name("  foo  ").unwrap(), "foo");
        assert_eq!(validate_project_name("project").unwrap(), "project");
        assert_eq!(validate_project_name("my project 2").unwrap(), "my project 2");
    }

    // validate strips typed extension case insensitively
    #[test]
    fn vld_strips_typed_ext_case_insensitively() {
        assert_eq!(validate_project_name("foo.json").unwrap(), "foo");
        assert_eq!(validate_project_name("Foo.JSON").unwrap(), "Foo");
    }

    #[test]
    fn validate_rejects_bad_names() {
        let too_long = "a".repeat(MAX_PROJECT_NAME_LEN + 1);
        for bad in [
            "",
            "   ",
            "a/b",
            "a\\b",
            ".hidden",
            "history",
            "foo.history",
            "foo.history.json",
            "facet_labels",
            "facet_labels.json",
            "foo.facet_labels",
            "foo.facet_labels.json",
            "settings",
            "settings.json",
            "tab\tchar",
            too_long.as_str(),
        ] {
            assert!(
                validate_project_name(bad).is_err(),
                "expected rejection of {bad:?}"
            );
        }
        assert!(validate_project_name(&"a".repeat(MAX_PROJECT_NAME_LEN)).is_ok());
    }

    #[test]
    fn file_name_mapping() {
        assert_eq!(project_file_name("foo"), "foo.json");
        // Default current-session pair keeps its standard sidecar names.
        assert_eq!(history_file_name("project"), "history.json");
        assert_eq!(history_file_name("foo"), "foo.history.json");
        assert_eq!(facet_labels_file_name("project"), "facet_labels.json");
        assert_eq!(facet_labels_file_name("foo"), "foo.facet_labels.json");
        assert_eq!(duckdb_file_name("foo"), "foo.duckdb");
    }

    #[test]
    fn project_file_filtering() {
        assert!(is_project_file("project.json"));
        assert!(is_project_file("foo.json"));
        assert!(!is_project_file("history.json"));
        assert!(!is_project_file("foo.history.json"));
        // Sidecars and settings never list as projects.
        assert!(!is_project_file("facet_labels.json"));
        assert!(!is_project_file("foo.facet_labels.json"));
        assert!(!is_project_file(SETTINGS_FILE));
        // Dotfiles never list (project names cannot start with a dot,
        // so this cannot hide a real project; internal uploads use
        // dot-prefixed names).
        assert!(!is_project_file(".sample-upload.csv"));
        assert!(!is_project_file(".hidden.json"));
        assert!(!is_project_file("notes.txt"));
        assert!(!is_project_file("json"));
        assert_eq!(project_display_name("foo.json"), "foo");
        assert_eq!(project_display_name("weird"), "weird");
    }

    #[test]
    fn root_file_name_validation() {
        assert!(validate_root_file_name("upload.csv").is_ok());
        assert!(validate_root_file_name(".sample-upload.csv").is_ok());
        assert!(validate_root_file_name("a.b.c.json").is_ok());
        // Rejections: empty, path separators, NUL.
        assert!(validate_root_file_name("").is_err());
        assert!(validate_root_file_name("dir/file.csv").is_err());
        assert!(validate_root_file_name("dir\\file.csv").is_err());
        assert!(validate_root_file_name("a\0b").is_err());
    }

    #[test]
    fn duckdb_file_name_recognition_is_minimal() {
        assert!(is_duckdb_file_name("foo.duckdb"));
        assert!(is_duckdb_file_name("foo.DUCKDB"));
        assert!(is_duckdb_file_name("my project 2.duckdb"));
        assert!(!is_duckdb_file_name("foo.json"));
        assert!(!is_duckdb_file_name(".duckdb"));
        assert!(!is_duckdb_file_name("duckdb"));
        assert!(!is_duckdb_file_name(".hidden.duckdb"));
        assert!(!is_duckdb_file_name("a/b.duckdb"));
        assert!(!is_duckdb_file_name("a\\b.duckdb"));
        let too_long = format!("{}.duckdb", "a".repeat(MAX_PROJECT_NAME_LEN + 1));
        assert!(!is_duckdb_file_name(&too_long));
        assert!(is_duckdb_file_name(&format!(
            "{}.duckdb",
            "a".repeat(MAX_PROJECT_NAME_LEN)
        )));
    }

    #[test]
    fn settings_codec_round_trips_and_validates() {
        let mut settings = std::collections::BTreeMap::new();
        settings.insert("storage_format".to_string(), "duckdb".to_string());
        settings.insert("other".to_string(), "value with \"quotes\"".to_string());
        let json = settings_to_json(&settings);
        let parsed = settings_from_json(&json).unwrap();
        assert_eq!(parsed, settings);

        // Empty document round-trips.
        let empty = std::collections::BTreeMap::new();
        assert_eq!(settings_from_json(&settings_to_json(&empty)).unwrap(), empty);

        // Untrusted input rejections.
        assert!(settings_from_json("not json").is_err());
        assert!(settings_from_json("[]").is_err());
        assert!(settings_from_json("{\"k\": 42}").is_err());
        assert!(settings_from_json("{\"k\": null}").is_err());
        let too_many: String = (0..MAX_SETTINGS_KEYS + 1)
            .map(|i| format!("\"k{i}\":\"v\""))
            .collect::<Vec<_>>()
            .join(",");
        assert!(settings_from_json(&format!("{{{too_many}}}")).is_err());
        let oversized = "x".repeat(MAX_SETTINGS_BYTES + 1);
        assert!(settings_from_json(&oversized).is_err());
    }

    // templates codec round trips and validates
    #[test]
    fn tmpls_codec_round_trips_and_vld() {
        let mut templates = std::collections::BTreeMap::new();
        templates.insert(
            "rows as list".to_string(),
            "<ul>{% for row in rows %}<li>{{ row[0] }}</li>{% endfor %}</ul>".to_string(),
        );
        templates.insert("plain".to_string(), "{{ cells[0] }}".to_string());
        let json = templates_to_json(&templates);
        assert_eq!(templates_from_json(&json).unwrap(), templates);

        // Empty document round-trips.
        let empty = std::collections::BTreeMap::new();
        assert_eq!(templates_from_json(&templates_to_json(&empty)).unwrap(), empty);

        // Untrusted input rejections.
        assert!(templates_from_json("not json").is_err());
        assert!(templates_from_json("[]").is_err());
        assert!(templates_from_json("{\"\": \"source\"}").is_err());
        assert!(templates_from_json("{\"k\": 42}").is_err());
        assert!(templates_from_json("{\"k\": null}").is_err());
        // Name over the byte budget.
        let long_name = "n".repeat(MAX_TEMPLATE_NAME_BYTES + 1);
        assert!(templates_from_json(&format!("{{\"{long_name}\":\"s\"}}")).is_err());
        // Source over the byte budget.
        let long_source = "x".repeat(MAX_TEMPLATE_SOURCE_BYTES + 1);
        assert!(templates_from_json(&templates_to_json(
            &std::collections::BTreeMap::from([("k".to_string(), long_source)])
        ))
        .is_err());
        // Too many templates.
        let too_many: String = (0..MAX_TEMPLATES + 1)
            .map(|i| format!("\"t{i}\":\"v\""))
            .collect::<Vec<_>>()
            .join(",");
        assert!(templates_from_json(&format!("{{{too_many}}}")).is_err());
        // Document over the byte budget.
        let oversized = "x".repeat(MAX_TEMPLATES_BYTES + 1);
        assert!(templates_from_json(&oversized).is_err());
    }

    // templates file is not a project and its name is reserved
    #[test]
    fn tmpls_file_not_proj_name_reserved() {
        assert!(!is_project_file(TEMPLATES_FILE));
        assert!(validate_project_name("export_templates").is_err());
        assert!(validate_project_name("export_templates.json").is_err());
        // The reserved-name check is exact: similarly named projects stay
        // valid.
        assert!(validate_project_name("export_templates_v2").is_ok());
    }

    #[test]
    fn saved_at_formatting() {
        assert_eq!(format_saved_at(0.0), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_saved_at(86_400_000.0), "1970-01-02 00:00:00 UTC");
        assert_eq!(
            format_saved_at(1_700_000_000_000.0),
            "2023-11-14 22:13:20 UTC"
        );
        // Leap day survives the civil-from-days conversion.
        assert_eq!(
            format_saved_at(951_782_400_000.0),
            "2000-02-29 00:00:00 UTC"
        );
        assert_eq!(format_saved_at(-5.0), "unknown");
        assert_eq!(format_saved_at(f64::NAN), "unknown");
        assert_eq!(format_saved_at(f64::INFINITY), "unknown");
    }

    #[test]
    fn civil_from_days_matches_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(1), (1970, 1, 2));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1)); // 2024-01-01
        assert_eq!(civil_from_days(11_016), (2000, 2, 29)); // leap day
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(-719_162), (1, 1, 1)); // 0001-01-01
    }

    #[test]
    fn project_info_display() {
        let info = ProjectInfo {
            name: "foo".to_string(),
            size_bytes: 2048,
            saved_at_ms: 1_700_000_000_000.0,
        };
        let line = format_project_info(&info);
        assert!(line.contains("foo"), "unexpected: {line}");
        assert!(line.contains("2.0 KiB"), "unexpected: {line}");
        assert!(line.contains("2023-11-14 22:13:20 UTC"), "unexpected: {line}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn host_stubs_report_unavailable() {
        // Same noop-waker block_on pattern as fs_access's stub test (the
        // stub futures are always ready; no async runtime is needed).
        use std::task::{Context, Poll, Waker};

        fn block_on<F: std::future::Future>(future: F) -> F::Output {
            let mut cx = Context::from_waker(Waker::noop());
            let mut future = std::pin::pin!(future);
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(output) => output,
                Poll::Pending => panic!("stub futures are always ready"),
            }
        }

        assert!(block_on(list_projects()).unwrap_err().contains("unavailable"));
        assert!(block_on(load_project("foo"))
            .unwrap_err()
            .contains("unavailable"));
        assert!(block_on(save_project("foo", "{}", "{}"))
            .unwrap_err()
            .contains("unavailable"));
        assert!(block_on(delete_project("foo"))
            .unwrap_err()
            .contains("unavailable"));
        assert!(block_on(rename_project("foo", "bar"))
            .unwrap_err()
            .contains("unavailable"));
        assert!(block_on(list_root_files()).unwrap_err().contains("unavailable"));
        assert!(block_on(delete_duckdb_project("foo"))
            .unwrap_err()
            .contains("unavailable"));
        assert!(block_on(duplicate_project("foo", "bar"))
            .unwrap_err()
            .contains("unavailable"));
        assert!(block_on(write_opfs_bytes("upload.csv", b"a,b"))
            .unwrap_err()
            .contains("unavailable"));
        assert!(block_on(delete_opfs_file("upload.csv"))
            .unwrap_err()
            .contains("unavailable"));
        assert!(block_on(load_settings()).unwrap_err().contains("unavailable"));
        let settings = std::collections::BTreeMap::new();
        assert!(block_on(save_settings(&settings))
            .unwrap_err()
            .contains("unavailable"));
        assert!(block_on(load_templates()).unwrap_err().contains("unavailable"));
        assert!(block_on(save_templates(&settings))
            .unwrap_err()
            .contains("unavailable"));
    }
}
