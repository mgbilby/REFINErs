//! OPFS quota management for the browser persistence layer.
//!
//! Browsers cap origin-private storage per origin; when the cap is hit,
//! OPFS writes fail with a `QuotaExceededError` that surfaces as a
//! confusing generic error. This module checks the quota *before*
//! large writes so the UI can show a clear message instead.
//!
//! - [`check_quota`] reads `navigator.storage.estimate()` (wasm32) and
//!   returns a [`QuotaInfo`] snapshot; on host targets it is a stub
//!   that reports unavailable (same pattern as the other wasm-only
//!   modules).
//! - [`ensure_space`] is the pre-write guard wired into the OPFS save
//!   functions: it returns `Err` with a clear message only when the
//!   quota is known and insufficient. If the estimate itself fails,
//!   the write is allowed to proceed — the browser remains the final
//!   arbiter and a failed estimate must never block a save.
//! - [`percent_used`], [`check_space`], [`format_bytes`] and
//!   [`format_quota`] are pure functions, unit-tested on the host.
//!
//! Browser support: `StorageManager.estimate()` is widely available
//! (all modern browsers); the numbers are estimates and may lag
//! behind actual usage.

use std::fmt::Write as _;

/// A snapshot of the origin's storage quota.
#[derive(Clone, Debug, PartialEq)]
pub struct QuotaInfo {
    /// Bytes currently used by the origin (estimate).
    pub usage: u64,
    /// Bytes available to the origin (estimate); 0 when unknown.
    pub quota: u64,
    /// `usage / quota * 100`; 0 when the quota is unknown.
    pub percent_used: f64,
}

/// Pure percent calculation. A zero quota means "unknown" and yields
/// 0 rather than dividing by zero.
pub fn percent_used(usage: u64, quota: u64) -> f64 {
    if quota == 0 {
        0.0
    } else {
        usage as f64 / quota as f64 * 100.0
    }
}

/// Pure pre-write space check. Returns `Err` with a clear message when
/// `additional` bytes would exceed the known quota. A zero quota means
/// "unknown" and never blocks the write.
pub fn check_space(usage: u64, quota: u64, additional: u64) -> Result<(), String> {
    if quota == 0 {
        return Ok(());
    }
    // Compare additional against remaining quota (not usage+additional
    // against quota) so saturating arithmetic cannot mask an overflow:
    // usage=u64::MAX, additional=1 must still fail.
    let remaining = quota.saturating_sub(usage);
    if additional > remaining {
        return Err(format!(
            "insufficient browser storage quota: {} of {} bytes used, {} more requested — \
             delete old projects or export them to files first",
            format_bytes(usage),
            format_bytes(quota),
            format_bytes(additional)
        ));
    }
    Ok(())
}

/// Pure byte-count formatting (B / KiB / MiB / GiB, one decimal).
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KIB * KIB * KIB {
        format!("{:.1} GiB", b / (KIB * KIB * KIB))
    } else if b >= KIB * KIB {
        format!("{:.1} MiB", b / (KIB * KIB))
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Pure quota display line for the app status bar.
pub fn format_quota(info: &QuotaInfo) -> String {
    let mut line = String::new();
    write!(
        line,
        "OPFS quota: {} of {} used ({:.1}%)",
        format_bytes(info.usage),
        format_bytes(info.quota),
        info.percent_used
    )
    .expect("writing to String cannot fail");
    line
}

/// Builds a quota snapshot from the optional numeric fields in the
/// browser's `StorageEstimate` dictionary. Negative and non-finite values
/// are treated as unknown rather than trusted as byte counts.
#[cfg(any(target_arch = "wasm32", test))]
fn quota_info_from_estimate(usage: Option<f64>, quota: Option<f64>) -> QuotaInfo {
    let usage = usage.filter(|value| value.is_finite() && *value > 0.0);
    let quota = quota.filter(|value| value.is_finite() && *value > 0.0);
    let usage = usage.map(|value| value as u64).unwrap_or(0);
    let quota = quota.map(|value| value as u64).unwrap_or(0);
    QuotaInfo {
        usage,
        quota,
        percent_used: percent_used(usage, quota),
    }
}

/// Reads the origin's storage quota via `navigator.storage.estimate()`.
///
/// wasm32 only; the host stub reports unavailable.
#[cfg(target_arch = "wasm32")]
pub async fn check_quota() -> Result<QuotaInfo, String> {
    use wasm_bindgen_futures::JsFuture;

    let window = web_sys::window().ok_or_else(|| "no browser window".to_string())?;
    let storage = window.navigator().storage();
    let promise = storage
        .estimate()
        .map_err(|e| format!("storage estimate failed: {e:?}"))?;
    let value = JsFuture::from(promise)
        .await
        .map_err(|e| format!("storage estimate failed: {e:?}"))?;
    // StorageEstimate is a dictionary returned as a plain JS object, not
    // a constructible class, so a checked JsCast would reject valid input.
    let usage = js_sys::Reflect::get(&value, &wasm_bindgen::JsValue::from_str("usage"))
        .map_err(|e| format!("storage estimate usage failed: {e:?}"))?
        .as_f64();
    let quota = js_sys::Reflect::get(&value, &wasm_bindgen::JsValue::from_str("quota"))
        .map_err(|e| format!("storage estimate quota failed: {e:?}"))?
        .as_f64();
    Ok(quota_info_from_estimate(usage, quota))
}

/// Host stub: quota estimates exist only in the browser.
#[cfg(not(target_arch = "wasm32"))]
pub async fn check_quota() -> Result<QuotaInfo, String> {
    Err("quota estimate is unavailable on this target (browser wasm32 only)".to_string())
}

/// Pre-write quota guard wired into the OPFS save functions.
///
/// Returns `Err` only when the quota is known and `additional` bytes
/// would exceed it. If the estimate itself is unavailable, the write
/// proceeds (the browser remains the final arbiter; a failed estimate
/// must never block a save). The host stub is a no-op: OPFS saves are
/// wasm-only anyway.
#[cfg(target_arch = "wasm32")]
pub async fn ensure_space(additional: usize) -> Result<(), String> {
    match check_quota().await {
        Ok(info) => check_space(info.usage, info.quota, additional as u64),
        Err(_) => Ok(()),
    }
}

/// Host stub: no OPFS on host targets, nothing to check.
#[cfg(not(target_arch = "wasm32"))]
pub async fn ensure_space(_additional: usize) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // percent used handles zero quota and normal cases
    #[test]
    fn percent_used_hnd_zero_quota_normal_cases() {
        assert_eq!(percent_used(0, 0), 0.0);
        assert_eq!(percent_used(500, 0), 0.0);
        assert_eq!(percent_used(0, 1000), 0.0);
        assert_eq!(percent_used(250, 1000), 25.0);
        assert_eq!(percent_used(1000, 1000), 100.0);
        // Over-usage is reported honestly rather than clamped.
        assert!(percent_used(1500, 1000) > 100.0);
    }

    #[test]
    fn check_space_allows_writes_within_quota() {
        assert!(check_space(0, 0, 1024).is_ok()); // unknown quota never blocks
        assert!(check_space(100, 1000, 500).is_ok());
        assert!(check_space(100, 1000, 900).is_ok()); // exactly at the cap
        assert!(check_space(0, 1000, 0).is_ok());
    }

    // check space rejects over quota writes with clear message
    #[test]
    fn check_space_rej_over_quota_writes_clear() {
        let err = check_space(900, 1000, 200).unwrap_err();
        assert!(err.contains("insufficient"), "unexpected: {err}");
        assert!(err.contains("900 B"), "unexpected: {err}");
        // Saturating add: no overflow panic on huge values.
        assert!(check_space(u64::MAX, u64::MAX, 1).is_err());
    }

    #[test]
    fn format_bytes_scales_through_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MiB");
        assert_eq!(format_bytes(1024 * 1024 * 1024), "1.0 GiB");
        assert_eq!(format_bytes(5 * 1024 * 1024 * 1024), "5.0 GiB");
    }

    #[test]
    fn format_quota_renders_the_status_line() {
        let info = QuotaInfo {
            usage: 1536,
            quota: 1024 * 1024,
            percent_used: percent_used(1536, 1024 * 1024),
        };
        let line = format_quota(&info);
        assert!(line.contains("OPFS quota:"), "unexpected: {line}");
        assert!(line.contains("1.5 KiB of 1.0 MiB used"), "unexpected: {line}");
        assert!(line.contains("0.1%"), "unexpected: {line}");

        // The rendered percent matches the pure calculation (1/3 → 33.3%).
        let info = QuotaInfo {
            usage: 1,
            quota: 3,
            percent_used: percent_used(1, 3),
        };
        assert!(format_quota(&info).contains("33.3%"));
    }

    // estimate fields are sanitized before becoming byte counts
    #[test]
    fn estimate_fields_sanitized_pre_becoming() {
        let info = quota_info_from_estimate(Some(1536.0), Some(4096.0));
        assert_eq!(info.usage, 1536);
        assert_eq!(info.quota, 4096);
        assert_eq!(info.percent_used, 37.5);

        let info = quota_info_from_estimate(Some(-1.0), Some(f64::NAN));
        assert_eq!(info.usage, 0);
        assert_eq!(info.quota, 0);
        assert_eq!(info.percent_used, 0.0);

        let info = quota_info_from_estimate(None, Some(f64::INFINITY));
        assert_eq!(info.usage, 0);
        assert_eq!(info.quota, 0);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn host_stubs_report_unavailable_and_noop() {
        use std::task::{Context, Poll, Waker};

        fn block_on<F: std::future::Future>(future: F) -> F::Output {
            let mut cx = Context::from_waker(Waker::noop());
            let mut future = std::pin::pin!(future);
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(output) => output,
                Poll::Pending => panic!("stub futures are always ready"),
            }
        }

        let err = block_on(check_quota()).unwrap_err();
        assert!(err.contains("unavailable"), "unexpected: {err}");
        // The ensure_space host stub is a no-op so host callers never block.
        assert!(block_on(ensure_space(1024)).is_ok());
    }
}
