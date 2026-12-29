//! File System Access API project export/import (wasm32) with host
//! stubs and host-testable filename logic.
//!
//! # Browser compatibility — read before wiring
//!
//! `showOpenFilePicker` / `showSaveFilePicker` are **Chromium-only**
//! (Chrome/Edge 86+); Firefox and Safari do not implement them. Every
//! call site must therefore check [`fs_access_available`] and fall
//! back to the Blob-download / file-input pattern (see
//! refiners-app's export panel and header buttons). The pickers also
//! require a user gesture and a secure context.
//!
//! # Why the picker calls go through `js_sys::Reflect`
//!
//! web-sys 0.3.107 gates every `show*FilePicker` method behind
//! `--cfg=web_sys_unstable_apis`, which would require a workspace-wide
//! RUSTFLAGS change for two calls. Instead the two picker entry points
//! are invoked through `js_sys::Reflect` (a few lines, documented
//! here), while everything after the pickers — file handles, writable
//! streams, `File`/`Blob` reads — uses the stable web-sys bindings.
//! All other File System Access methods used here
//! (`create_writable`, `get_file`, `write`, `close`, `name`, `text`)
//! are stable in web-sys and need no cfg flag.
//!
//! # Cancel semantics
//!
//! Both pickers reject with an `AbortError` DOMException when the user
//! cancels. [`load_project_from_file`] maps that to `Ok(None)`;
//! [`save_project_to_file`] maps it to `Ok(false)` (distinguishing
//! "written" from "cancelled" for the UI status line). Real errors
//! (permission denied, security errors) are `Err` with the DOMException
//! message.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsValue;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_futures::JsFuture;

/// True when the browser exposes the File System Access pickers
/// (Chromium). Host targets always report false.
#[cfg(target_arch = "wasm32")]
pub fn fs_access_available() -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    ["showOpenFilePicker", "showSaveFilePicker"]
        .iter()
        .all(|name| {
            js_sys::Reflect::get(window.as_ref(), &JsValue::from_str(name))
                .map(|v| v.is_function())
                .unwrap_or(false)
        })
}

/// Host stub: no File System Access outside the browser.
#[cfg(not(target_arch = "wasm32"))]
pub fn fs_access_available() -> bool {
    false
}

/// Pure check: is this DOMException `name` a user cancel (`AbortError`)?
pub fn is_cancel_name(name: &str) -> bool {
    name == "AbortError"
}

/// Pure check: does the file name look like a JSON project file
/// (case-insensitive `.json` suffix)?
pub fn has_project_extension(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".json")
}

/// Pure filename sanitization for picker suggestions and downloads:
/// path separators and characters invalid on common filesystems are
/// replaced with `_`, control characters too, leading/trailing dots
/// and spaces are trimmed (Windows forbids them), the result is
/// capped at 120 chars, and a `.json` extension is ensured. Empty
/// input falls back to `project.json`.
pub fn sanitize_filename(suggested: &str) -> String {
    let cleaned: String = suggested
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == ' ');
    let base = if trimmed.is_empty() { "project" } else { trimmed };
    let mut name: String = base.chars().take(120).collect();
    if !has_project_extension(&name) {
        name.push_str(".json");
    }
    name
}

/// Extracts a human-readable message from a JS error value, preferring
/// the DOMException `message` property.
#[cfg(target_arch = "wasm32")]
fn js_value_message(err: &JsValue) -> String {
    js_sys::Reflect::get(err, &JsValue::from_str("message"))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| format!("{err:?}"))
}

/// True when the JS error is a user cancel (AbortError DOMException).
#[cfg(target_arch = "wasm32")]
fn is_cancel_error(err: &JsValue) -> bool {
    js_sys::Reflect::get(err, &JsValue::from_str("name"))
        .ok()
        .and_then(|v| v.as_string())
        .map(|name| is_cancel_name(&name))
        .unwrap_or(false)
}

/// Looks up a picker function on the window (see the module docs for
/// why this goes through Reflect instead of web-sys methods).
#[cfg(target_arch = "wasm32")]
fn picker_function(window: &web_sys::Window, name: &str) -> Result<js_sys::Function, String> {
    let value = js_sys::Reflect::get(window.as_ref(), &JsValue::from_str(name))
        .map_err(|e| format!("accessing window.{name}: {}", js_value_message(&e)))?;
    if !value.is_function() {
        return Err(format!("window.{name} is not a function"));
    }
    value
        .dyn_into::<js_sys::Function>()
        .map_err(|_| format!("window.{name} is not a function"))
}

/// Calls a picker function with the given arguments (empty for the
/// open picker) via `Reflect::apply`. Arguments are passed as plain
/// `JsValue`s because js-sys 0.3.107's `Array`/`Function` APIs are
/// generic and exact `JsValue` types keep the inference unambiguous.
#[cfg(target_arch = "wasm32")]
fn call_picker(
    picker: &js_sys::Function,
    window: &web_sys::Window,
    args: &js_sys::Array,
    name: &str,
) -> Result<JsValue, String> {
    js_sys::Reflect::apply(picker, window.as_ref(), args)
        .map_err(|e| format!("{name}: {}", js_value_message(&e)))
}

/// Saves `json` to a user-chosen file via the save-file picker.
///
/// Returns `Ok(true)` when the file was written, `Ok(false)` when the
/// user cancelled the dialog, and `Err` with a clear message on real
/// failures. The suggested name is sanitized ([`sanitize_filename`]).
///
/// wasm32 only; the host stub reports unavailable. (Signature note:
/// the bool distinguishes written from cancelled for the UI status
/// line — a plain `Result<(), String>` cannot.)
#[cfg(target_arch = "wasm32")]
pub async fn save_project_to_file(json: &str, suggested_name: &str) -> Result<bool, String> {
    let window = web_sys::window().ok_or_else(|| "no browser window".to_string())?;
    let picker = picker_function(&window, "showSaveFilePicker")?;
    let options = js_sys::Object::new();
    let name = sanitize_filename(suggested_name);
    js_sys::Reflect::set(
        &options,
        &JsValue::from_str("suggestedName"),
        &JsValue::from_str(&name),
    )
    .map_err(|e| format!("setting suggestedName: {}", js_value_message(&e)))?;
    let options_value: JsValue = options.into();
    let args = js_sys::Array::new();
    args.push(&options_value);
    let result = call_picker(&picker, &window, &args, "showSaveFilePicker")?;
    let promise: js_sys::Promise = result
        .dyn_into()
        .map_err(|_| "showSaveFilePicker did not return a promise".to_string())?;
    let handle: web_sys::FileSystemFileHandle = match JsFuture::from(promise).await {
        Ok(value) => value
            .dyn_into()
            .map_err(|_| "picker did not resolve to a file handle".to_string())?,
        Err(e) => {
            if is_cancel_error(&e) {
                return Ok(false);
            }
            return Err(format!("save picker failed: {}", js_value_message(&e)));
        }
    };
    let stream: web_sys::FileSystemWritableFileStream =
        JsFuture::from(handle.create_writable())
            .await
            .map_err(|e| format!("createWritable failed: {}", js_value_message(&e)))?
            .dyn_into()
            .map_err(|_| "createWritable did not resolve to a writable stream".to_string())?;
    let write_promise = stream
        .write_with_str(json)
        .map_err(|e| format!("write failed: {}", js_value_message(&e)))?;
    JsFuture::from(write_promise)
        .await
        .map_err(|e| format!("write failed: {}", js_value_message(&e)))?;
    JsFuture::from(stream.close())
        .await
        .map_err(|e| format!("close failed: {}", js_value_message(&e)))?;
    Ok(true)
}

/// Host stub: File System Access exists only in the browser.
#[cfg(not(target_arch = "wasm32"))]
pub async fn save_project_to_file(_json: &str, _suggested_name: &str) -> Result<bool, String> {
    Err("file system access is unavailable on this target (browser wasm32 only)".to_string())
}

/// Opens a user-chosen project file via the open-file picker and
/// returns its text.
///
/// Returns `Ok(Some(text))` on success, `Ok(None)` when the user
/// cancelled, and `Err` on real failures — including a picked file
/// whose name lacks the `.json` extension ([`has_project_extension`]).
///
/// wasm32 only; the host stub reports unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn load_project_from_file() -> Result<Option<String>, String> {
    let window = web_sys::window().ok_or_else(|| "no browser window".to_string())?;
    let picker = picker_function(&window, "showOpenFilePicker")?;
    let args = js_sys::Array::new();
    let result = call_picker(&picker, &window, &args, "showOpenFilePicker")?;
    let promise: js_sys::Promise = result
        .dyn_into()
        .map_err(|_| "showOpenFilePicker did not return a promise".to_string())?;
    let handles: js_sys::Array = match JsFuture::from(promise).await {
        Ok(value) => value
            .dyn_into()
            .map_err(|_| "picker did not resolve to a handle list".to_string())?,
        Err(e) => {
            if is_cancel_error(&e) {
                return Ok(None);
            }
            return Err(format!("open picker failed: {}", js_value_message(&e)));
        }
    };
    if handles.length() == 0 {
        return Ok(None);
    }
    let handle: web_sys::FileSystemFileHandle = handles
        .get(0)
        .dyn_into()
        .map_err(|_| "picker did not resolve to a file handle".to_string())?;
    let name = handle.name();
    if !has_project_extension(&name) {
        return Err(format!(
            "'{name}' is not a .json project file — choose a project export"
        ));
    }
    let file: web_sys::File = JsFuture::from(handle.get_file())
        .await
        .map_err(|e| format!("reading the picked file failed: {}", js_value_message(&e)))?
        .dyn_into()
        .map_err(|_| "getFile did not resolve to a File".to_string())?;
    let value = JsFuture::from(file.text())
        .await
        .map_err(|e| format!("reading the file text failed: {}", js_value_message(&e)))?;
    let text = value
        .as_string()
        .ok_or_else(|| "file content is not text".to_string())?;
    Ok(Some(text))
}

/// Host stub: File System Access exists only in the browser.
#[cfg(not(target_arch = "wasm32"))]
pub async fn load_project_from_file() -> Result<Option<String>, String> {
    Err("file system access is unavailable on this target (browser wasm32 only)".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_names_are_recognized() {
        assert!(is_cancel_name("AbortError"));
        assert!(!is_cancel_name("NotFoundError"));
        assert!(!is_cancel_name("SecurityError"));
        assert!(!is_cancel_name(""));
    }

    // project extension check is case insensitive
    #[test]
    fn project_extension_check_is_ci() {
        assert!(has_project_extension("project.json"));
        assert!(has_project_extension("Project.JSON"));
        assert!(has_project_extension("a.b.json"));
        assert!(!has_project_extension("project.csv"));
        assert!(!has_project_extension("json"));
        assert!(!has_project_extension("project.json.txt"));
        assert!(!has_project_extension(""));
    }

    #[test]
    fn sanitize_filename_keeps_clean_names() {
        assert_eq!(
            sanitize_filename("refiners-project.json"),
            "refiners-project.json"
        );
        assert_eq!(sanitize_filename("my data.json"), "my data.json");
    }

    // sanitize filename strips paths and invalid characters
    #[test]
    fn sanitize_filename_strips_paths_inv_chs() {
        let name = sanitize_filename("../../etc/passwd");
        assert!(!name.contains('/'), "unexpected: {name}");
        assert!(!name.contains('\\'), "unexpected: {name}");
        assert!(!name.starts_with('.'), "unexpected: {name}");
        assert!(has_project_extension(&name), "unexpected: {name}");

        let name = sanitize_filename("a/b\\c:d*e?f\"g<h>i|j");
        assert_eq!(name, "a_b_c_d_e_f_g_h_i_j.json");
    }

    // sanitize filename handles empty and extensionless input
    #[test]
    fn sanitize_filename_hnd_emp_extensionless() {
        assert_eq!(sanitize_filename(""), "project.json");
        assert_eq!(sanitize_filename("   "), "project.json");
        assert_eq!(sanitize_filename("..."), "project.json");
        assert_eq!(sanitize_filename("my-project"), "my-project.json");
        assert_eq!(sanitize_filename("trailing."), "trailing.json");
    }

    // sanitize filename caps length and keeps extension
    #[test]
    fn sanitize_filename_caps_len_and_keeps_ext() {
        let long = format!("{}.json", "a".repeat(200));
        let name = sanitize_filename(&long);
        assert!(name.len() <= 125, "unexpected length: {}", name.len());
        assert!(has_project_extension(&name), "unexpected: {name}");
        // A long name without extension still gains one after capping.
        let long = "b".repeat(200);
        let name = sanitize_filename(&long);
        assert!(name.len() <= 125, "unexpected length: {}", name.len());
        assert!(has_project_extension(&name), "unexpected: {name}");
    }

    // sanitize filename replaces control characters
    #[test]
    fn sanitize_filename_repl_control_chs() {
        let name = sanitize_filename("a\tb\nc");
        assert!(!name.chars().any(|c| c.is_control()), "unexpected: {name}");
        assert!(has_project_extension(&name));
    }

    #[test]
    fn sanitize_filename_traces_dot_only_inputs() {
        // Documents the exact transformation for dot-only inputs.
        assert_eq!(sanitize_filename(".."), "project.json");
        assert_eq!(sanitize_filename(".hidden"), "hidden.json");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn host_stubs_report_unavailable() {
        use std::task::{Context, Poll, Waker};

        fn block_on<F: std::future::Future>(future: F) -> F::Output {
            let mut cx = Context::from_waker(Waker::noop());
            let mut future = std::pin::pin!(future);
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(output) => output,
                Poll::Pending => panic!("stub futures are always ready"),
            }
        }

        assert!(!fs_access_available());
        let err = block_on(save_project_to_file("{}", "project.json")).unwrap_err();
        assert!(err.contains("unavailable"), "unexpected: {err}");
        let err = block_on(load_project_from_file()).unwrap_err();
        assert!(err.contains("unavailable"), "unexpected: {err}");
    }
}
