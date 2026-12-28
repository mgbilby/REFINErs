//! Progress reporting for long-running operations (#4236).
//!
//! Long operations (multi-file imports, archive imports, large CSV
//! parses, reconciliation round-trips) accept an optional progress
//! callback so a UI can render a progress bar. The core stays
//! UI-agnostic: it merely calls the callback between units of work.
//!
//! # The callback contract
//!
//! - The callback is `FnMut(Progress)` — a plain closure, no async,
//!   no locking; the caller owns it and decides what to do (render,
//!   log, ignore).
//! - `Progress::total` is `0` when the total is not known up front;
//!   renderers should show an indeterminate indicator in that case.
//! - Reporting is best-effort and coarse by design: callbacks fire
//!   between units of work (per record, per file), never inside a
//!   unit, and an operation never fails because of a callback.
//! - Operations expose the callback through `*_with_progress`
//!   variants that take `Option<ProgressCallback>`; the plain
//!   entry points delegate with `None`, so existing call sites are
//!   unaffected.
//!
//! # Where it is wired
//!
//! - [`crate::importer::import_csv_with_progress`]: per record, as
//!   the record's byte offset out of the input length.
//! - [`crate::importer::import_multiple_with_progress`]: per file
//!   (and therefore per archive entry via
//!   [`crate::importer::import_archive_with_progress`]).
//!
//! Follow-ups (documented at the call sites): per-record progress in
//! the other single-file importers, per-entry progress during archive
//! extraction, and chunked reconcile/data-extension requests (which
//! need `batchSize` chunking first — a single POST has no meaningful
//! intermediate progress).

/// The progress of a long-running operation: `done` units completed
/// out of `total` (`0` = total unknown).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Units of work completed so far.
    pub done: u64,
    /// Total units of work, or `0` when unknown up front.
    pub total: u64,
}

impl Progress {
    /// Builds a progress value.
    pub fn new(done: u64, total: u64) -> Self {
        Self { done, total }
    }

    /// The completed fraction in `0.0..=1.0`, or `None` when the
    /// total is unknown (`0`).
    pub fn fraction(&self) -> Option<f64> {
        if self.total == 0 {
            None
        } else {
            Some((self.done as f64 / self.total as f64).min(1.0))
        }
    }
}

/// The optional progress callback accepted by the `*_with_progress`
/// operation variants: `None` disables reporting.
pub type ProgressCallback<'a> = Option<&'a mut dyn FnMut(Progress)>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fraction_is_none_when_total_is_unknown() {
        assert_eq!(Progress::new(5, 0).fraction(), None);
        assert_eq!(Progress::new(0, 0).fraction(), None);
    }

    #[test]
    fn fraction_is_clamped_and_computed() {
        assert_eq!(Progress::new(1, 4).fraction(), Some(0.25));
        assert_eq!(Progress::new(4, 4).fraction(), Some(1.0));
        // Done beyond total (defensive) clamps to 1.0.
        assert_eq!(Progress::new(5, 4).fraction(), Some(1.0));
    }
}
