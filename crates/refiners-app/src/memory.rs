pub const WASM_MEMORY_BUDGET_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryInfo {
    pub current_bytes: u64,
    pub budget_bytes: u64,
}

impl MemoryInfo {
    pub fn percent_used(&self) -> f64 {
        if self.budget_bytes == 0 {
            0.0
        } else {
            self.current_bytes as f64 / self.budget_bytes as f64 * 100.0
        }
    }
}

pub fn format_memory_info(info: &MemoryInfo) -> String {
    format!(
        "WASM {:>8} / {} ({:.1}%)",
        refiners_web::quota::format_bytes(info.current_bytes),
        refiners_web::quota::format_bytes(info.budget_bytes),
        info.percent_used()
    )
}

#[cfg(target_arch = "wasm32")]
pub fn memory_info() -> Result<MemoryInfo, String> {
    use wasm_bindgen::JsCast;

    let memory = wasm_bindgen::memory()
        .dyn_into::<js_sys::WebAssembly::Memory>()
        .map_err(|_| "WebAssembly.Memory is unavailable".to_string())?;
    let buffer = memory
        .buffer()
        .dyn_into::<js_sys::ArrayBuffer>()
        .map_err(|_| "WebAssembly memory buffer is unavailable".to_string())?;
    Ok(MemoryInfo {
        current_bytes: u64::from(buffer.byte_length()),
        budget_bytes: WASM_MEMORY_BUDGET_BYTES,
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn memory_info() -> Result<MemoryInfo, String> {
    Err("WebAssembly memory is only available in the browser".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    // memory percentage and format use the accepted budget
    #[test]
    fn memory_percentage_fmt_use_accepted() {
        let info = MemoryInfo {
            current_bytes: 32 * 1024 * 1024,
            budget_bytes: WASM_MEMORY_BUDGET_BYTES,
        };
        assert_eq!(info.percent_used(), 25.0);
        let formatted = format_memory_info(&info);
        assert!(formatted.contains("WASM"));
        assert!(formatted.contains("25.0%"));
        assert!(formatted.contains("128"));
    }

    #[test]
    fn zero_budget_does_not_divide_by_zero() {
        let info = MemoryInfo {
            current_bytes: 1,
            budget_bytes: 0,
        };
        assert_eq!(info.percent_used(), 0.0);
    }
}
