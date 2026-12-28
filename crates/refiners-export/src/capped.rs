//! Shared output-cap writer for the collecting exporter signatures.
//!
//! Every collecting exporter (`export_sql`, `export_csv`,
//! `export_json`, …) delegates to an additive `export_*_to_writer`
//! API through a `CappedWriter` at [`MAX_EXPORT_OUTPUT_BYTES`], so
//! the output cap binds DURING generation instead of after the full
//! output has been materialized. The `*_to_writer` APIs themselves
//! are sink-agnostic. `CappedWriter` is currently crate-internal
//! (`pub(crate)`): external callers compose their own limit with
//! their own writer implementation, or use the collecting signatures
//! at [`MAX_EXPORT_OUTPUT_BYTES`]. Exposing `CappedWriter` publicly
//! so external callers can wrap their sink at any size is prepared
//! as a separate minimal patch, pending ruling.
//!
//! # Cap values (target-aware)
//!
//! **128 MiB on wasm32 (browser), 1 GiB on native targets** (4×
//! `refiners-core`'s `MAX_IMPORT_BYTES` of 256 MiB).
//!
//! The cap is a denial-of-service guard, not a functional limit: it
//! covers every format's amplification within the import budgets
//! (CSV quoting at most doubles text; SQL repeats the column list per
//! row; HTML adds markup per cell; JSON pretty-printing overhead)
//! while stopping multiplicative blowup — the pre-streaming JSON
//! exporter held a DOM of every row, which could reach multiple GiB
//! on a max-budget grid. Exports over the cap fail with
//! [`ExportError::OutputLimit`] instead of succeeding after a huge
//! allocation.
//!
//! # Uncapped and separately capped paths
//!
//! Paths outside the shared collecting-signature cap: the template
//! exporter uses a stricter 16 MiB output cap (`CappedWriter`), and
//! infallible collecting wrappers such as `export_html` and direct
//! `export_*_to_writer` sinks remain uncapped (prefer the fallible
//! `try_export_*` variants when enforcing output bounds).
//!
//! Near-cap browser workloads (the ~100 MB 1M-row class sits close to
//! the 128 MiB wasm32 cap) should confirm that legitimate exports pass
//! and over-cap exports return [`ExportError::OutputLimit`].

use std::io;

use crate::error::ExportError;

/// Maximum output size for the collecting exporter signatures on
/// wasm32 (browser targets): 128 MiB. See the module docs for the
/// full policy and uncapped fallback paths.
#[cfg(target_arch = "wasm32")]
pub const MAX_EXPORT_OUTPUT_BYTES: usize = 128 * 1024 * 1024;
/// Maximum output size for the collecting exporter signatures on
/// native targets: 1 GiB (4× refiners-core's `MAX_IMPORT_BYTES` of
/// 256 MiB), per the same target-aware cap ruling. See the module
/// docs for the full policy.
#[cfg(not(target_arch = "wasm32"))]
pub const MAX_EXPORT_OUTPUT_BYTES: usize = 1024 * 1024 * 1024;

/// A writer that aborts the stream once the total bytes written would
/// exceed `limit`, rejecting each offending chunk BEFORE forwarding
/// it — so the inner sink never grows past the limit. Once tripped,
/// every later write fails too.
pub(crate) struct CappedWriter<W: io::Write> {
    inner: W,
    limit: usize,
    written: usize,
    tripped: bool,
}

impl<W: io::Write> CappedWriter<W> {
    pub(crate) fn new(inner: W, limit: usize) -> Self {
        Self {
            inner,
            limit,
            written: 0,
            tripped: false,
        }
    }

    /// Whether a write has been rejected for exceeding the limit.
    pub(crate) fn tripped(&self) -> bool {
        self.tripped
    }

    /// Bytes accepted so far (never exceeds the limit).
    #[allow(dead_code)] // used by tests and the archive entry buffers
    pub(crate) fn written(&self) -> usize {
        self.written
    }

    pub(crate) fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: io::Write> io::Write for CappedWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.tripped || self.written.saturating_add(data.len()) > self.limit {
            self.tripped = true;
            return Err(io::Error::other(format!(
                "export output exceeds the {}-byte limit",
                self.limit
            )));
        }
        self.inner.write_all(data)?;
        self.written += data.len();
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Runs `f` against a fresh [`CappedWriter`] over a `Vec<u8>` at
/// [`MAX_EXPORT_OUTPUT_BYTES`] and returns the collected bytes.
///
/// This is the delegation pattern shared by every collecting exporter
/// signature: if the cap tripped, the precise
/// [`ExportError::OutputLimit`] is returned (checked before `f`'s own
/// error, which would otherwise surface as a generic I/O or
/// format error wrapping the cap message); any other error from `f`
/// propagates unchanged.
pub(crate) fn collect_capped(
    f: impl FnOnce(&mut dyn io::Write) -> Result<(), ExportError>,
) -> Result<Vec<u8>, ExportError> {
    collect_capped_with_limit(f, MAX_EXPORT_OUTPUT_BYTES)
}

/// [`collect_capped`] with an explicit limit — the form the per-entry
/// buffers and the tests use, so the cap-trip path is exercisable
/// without allocating the default cap (target-aware: 128 MiB on
/// wasm32, 1 GiB on native).
pub(crate) fn collect_capped_with_limit(
    f: impl FnOnce(&mut dyn io::Write) -> Result<(), ExportError>,
    limit: usize,
) -> Result<Vec<u8>, ExportError> {
    let mut w = CappedWriter::new(Vec::new(), limit);
    let result = f(&mut w);
    if w.tripped() {
        return Err(ExportError::OutputLimit { limit });
    }
    result?;
    Ok(w.into_inner())
}

/// Like [`collect_capped`], but `f` reports whether it wrote an entry
/// at all: `Ok(false)` (nothing written) maps to `Ok(None)`. Used for
/// optional archive entries such as `ext_data.json`.
pub(crate) fn collect_capped_opt(
    f: impl FnOnce(&mut dyn io::Write) -> Result<bool, ExportError>,
) -> Result<Option<Vec<u8>>, ExportError> {
    let mut w = CappedWriter::new(Vec::new(), MAX_EXPORT_OUTPUT_BYTES);
    let result = f(&mut w);
    if w.tripped() {
        return Err(ExportError::OutputLimit {
            limit: MAX_EXPORT_OUTPUT_BYTES,
        });
    }
    let wrote = result?;
    Ok(if wrote { Some(w.into_inner()) } else { None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_over_limit_writes_before_forwarding() {
        let mut w = CappedWriter::new(Vec::new(), 4);
        assert_eq!(io::Write::write(&mut w, b"abc").unwrap(), 3);
        // Over-limit chunk: rejected without reaching the inner sink.
        assert!(io::Write::write(&mut w, b"de").is_err());
        assert!(w.tripped());
        assert_eq!(w.written(), 3);
        assert_eq!(w.into_inner(), b"abc".to_vec());
    }

    #[test]
    fn once_tripped_every_later_write_fails() {
        let mut w = CappedWriter::new(Vec::new(), 4);
        assert!(io::Write::write(&mut w, b"abcde").is_err());
        assert!(w.tripped());
        // Even a write that would fit now fails.
        assert!(io::Write::write(&mut w, b"").is_err());
        assert_eq!(w.written(), 0);
    }

    #[test]
    fn exact_limit_writes_are_accepted() {
        let mut w = CappedWriter::new(Vec::new(), 4);
        assert_eq!(io::Write::write(&mut w, b"abcd").unwrap(), 4);
        assert!(!w.tripped());
        assert_eq!(w.written(), 4);
        assert_eq!(w.into_inner(), b"abcd".to_vec());
    }

    #[test]
    fn collect_capped_returns_bytes_under_the_cap() {
        let bytes = collect_capped(|w| {
            io::Write::write_all(w, b"hello")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(bytes, b"hello".to_vec());
    }

    #[test]
    fn collect_capped_propagates_errors_and_cap_trips() {
        // Cap trip at a small limit: precise OutputLimit error naming
        // the limit that tripped.
        let err = collect_capped_with_limit(
            |w| {
                io::Write::write_all(w, b"abcdef")?;
                Ok(())
            },
            4,
        )
        .unwrap_err();
        assert!(matches!(err, ExportError::OutputLimit { limit: 4 }));
        // Non-cap error propagates unchanged.
        let err = collect_capped(|_w| Err(ExportError::Sql("boom".to_string()))).unwrap_err();
        assert!(matches!(err, ExportError::Sql(_)));
    }
}
