//! VFS registration helper for file sources — unblocks the deferred
//! file-source sampling/import UI flows.
//!
//! The glue's `importFileFromOpfs` registers a single OPFS directory +
//! name; this module generalizes that to arbitrary **nested** OPFS
//! paths via the glue's `registerOpfsFile(opfsPath, vfsPath)`, which
//! walks the path segment by segment and calls the engine's
//! `db.registerFileBuffer(vfsPath, bytes)` — the register-file call
//! validated against the vendored duckdb-wasm bundle
//! (`vendor/duckdb/duckdb-browser.mjs` exposes
//! `async registerFileBuffer(path, buffer)`; the same call the
//! integrated `importFileFromOpfs` already uses).
//!
//! # Validation contract
//!
//! The Rust side is authoritative (the glue re-checks defensively):
//! - `opfs_path` must be a clean relative path: non-empty, no NUL, no
//!   leading/trailing `/`, no empty segments (`//`), no `.`/`..`
//!   segments ([`validate_opfs_path`]).
//! - `vfs_path` must be non-empty and NUL-free ([`validate_vfs_path`]).
//!   The module convention is an absolute path like `/file.csv` (see
//!   `duckdb_vfs_path`), but the engine accepts what it is given, so
//!   the convention is documented rather than enforced.
//! - A missing OPFS directory or file **rejects** (nothing is
//!   created), so a typo surfaces instead of silently registering
//!   nothing.
//!
//! Host targets: both validators are pure and unit-tested; the
//! executors validate then report [`DuckDbError::Unavailable`].
//!
//! # Cleanup
//!
//! [`drop_vfs_file`] is the public, validated counterpart for removing
//! a registered file (the glue's `dropFile` / `bindings::drop_file`
//! already existed for internal best-effort cleanup).

use std::fmt;

use super::DuckDbError;
#[cfg(target_arch = "wasm32")]
use super::bindings;

/// Why a VFS registration request was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VfsError {
    /// A path is empty.
    EmptyPath,
    /// A path contains a NUL byte.
    NulByteInPath,
    /// The OPFS path is not a clean relative path: leading or trailing
    /// `/`, an empty segment (`//`), or a `.`/`..` segment.
    InvalidOpfsPath,
}

impl fmt::Display for VfsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VfsError::EmptyPath => write!(f, "path is empty"),
            VfsError::NulByteInPath => write!(f, "path contains a NUL byte"),
            VfsError::InvalidOpfsPath => write!(
                f,
                "OPFS path must be a clean relative path (no leading/trailing '/', no empty or '.'/'..' segments)"
            ),
        }
    }
}

impl std::error::Error for VfsError {}

/// Validates an OPFS path: relative to the OPFS root, slash-separated,
/// nested directories allowed (e.g. `uploads/batch/file.csv`). Pure,
/// host-tested.
pub fn validate_opfs_path(path: &str) -> Result<(), VfsError> {
    if path.is_empty() {
        return Err(VfsError::EmptyPath);
    }
    if path.contains('\0') {
        return Err(VfsError::NulByteInPath);
    }
    if path.starts_with('/') || path.ends_with('/') {
        return Err(VfsError::InvalidOpfsPath);
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(VfsError::InvalidOpfsPath);
        }
    }
    Ok(())
}

/// Validates a worker-VFS path: non-empty and NUL-free. The module
/// convention is an absolute path like `/file.csv` (see
/// `duckdb_vfs_path`); the engine accepts what it is given, so the
/// convention is documented rather than enforced. Pure, host-tested.
pub fn validate_vfs_path(path: &str) -> Result<(), VfsError> {
    if path.is_empty() {
        return Err(VfsError::EmptyPath);
    }
    if path.contains('\0') {
        return Err(VfsError::NulByteInPath);
    }
    Ok(())
}

/// Maps a validation error into the module's error type (same pattern
/// as the other modules: no dedicated `DuckDbError` variant).
fn plan_err(err: VfsError) -> DuckDbError {
    DuckDbError::Failed(format!("vfs registration failed: {err}"))
}

/// Registers an OPFS file's bytes in the worker VFS under `vfs_path`
/// and returns the byte length registered.
///
/// `opfs_path` is a slash-separated path relative to the OPFS root
/// (nested directories allowed, e.g. `uploads/batch/file.csv`); a
/// missing directory or file rejects — nothing is created.
/// `vfs_path` is the destination in the worker VFS; the module
/// convention is an absolute path like `/file.csv` (see
/// `duckdb_vfs_path`). After registration, file sources can be read
/// with `read_csv`/`read_parquet` (see `sample.rs`) at `vfs_path`.
///
/// Host targets: validates both paths (pure, unit-tested), then
/// reports [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn register_opfs_file(opfs_path: &str, vfs_path: &str) -> Result<usize, DuckDbError> {
    validate_opfs_path(opfs_path).map_err(plan_err)?;
    validate_vfs_path(vfs_path).map_err(plan_err)?;
    bindings::register_opfs_file(opfs_path, vfs_path)
        .await
        .map_err(DuckDbError::Failed)
}

/// Host stub: validates both paths, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn register_opfs_file(opfs_path: &str, vfs_path: &str) -> Result<usize, DuckDbError> {
    validate_opfs_path(opfs_path).map_err(plan_err)?;
    validate_vfs_path(vfs_path).map_err(plan_err)?;
    Err(DuckDbError::Unavailable)
}

/// Drops a file from the worker VFS (cleanup after a file-source
/// import/sampling flow).
///
/// This is the public, validated counterpart to [`register_opfs_file`]:
/// the glue export (`dropFile`) and the bindings wrapper
/// (`bindings::drop_file`) already existed and are used internally as
/// best-effort cleanup; this executor adds path validation, the host
/// stub, and module-level re-export. The engine call is
/// `db.dropFile(vfsPath)`, validated against the vendored duckdb-wasm
/// bundle (`async dropFile(path)`).
///
/// The drop is **strict**: engine errors — including dropping a path
/// that does not exist — surface as [`DuckDbError::Failed`]. Callers
/// doing best-effort cleanup (the pattern used inside the export
/// modules) should ignore the `Err` case, matching the glue's
/// documented semantics.
///
/// Host targets: validates the path (pure, unit-tested), then reports
/// [`DuckDbError::Unavailable`].
#[cfg(target_arch = "wasm32")]
pub async fn drop_vfs_file(vfs_path: &str) -> Result<(), DuckDbError> {
    validate_vfs_path(vfs_path).map_err(plan_err)?;
    bindings::drop_file(vfs_path).await.map_err(DuckDbError::Failed)
}

/// Host stub: validates the path, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn drop_vfs_file(vfs_path: &str) -> Result<(), DuckDbError> {
    validate_vfs_path(vfs_path).map_err(plan_err)?;
    Err(DuckDbError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    // opfs path validation accepts clean relative paths
    #[test]
    fn opfs_path_vld_accepts_clean_relative() {
        assert_eq!(validate_opfs_path("file.csv"), Ok(()));
        assert_eq!(validate_opfs_path("uploads/batch/file.csv"), Ok(()));
        assert_eq!(validate_opfs_path("a/b/c/d.parquet"), Ok(()));
    }

    // opfs path validation rejects unclean paths
    #[test]
    fn opfs_path_vld_rej_unclean_paths() {
        assert_eq!(validate_opfs_path(""), Err(VfsError::EmptyPath));
        assert_eq!(validate_opfs_path("a\0b"), Err(VfsError::NulByteInPath));
        assert_eq!(validate_opfs_path("/abs.csv"), Err(VfsError::InvalidOpfsPath));
        assert_eq!(validate_opfs_path("trail/"), Err(VfsError::InvalidOpfsPath));
        assert_eq!(validate_opfs_path("a//b.csv"), Err(VfsError::InvalidOpfsPath));
        assert_eq!(validate_opfs_path("./x.csv"), Err(VfsError::InvalidOpfsPath));
        assert_eq!(validate_opfs_path("a/../x.csv"), Err(VfsError::InvalidOpfsPath));
        assert_eq!(validate_opfs_path(".."), Err(VfsError::InvalidOpfsPath));
    }

    // vfs path validation rejects only empty and nul
    #[test]
    fn vfs_path_vld_rej_only_emp_and_nul() {
        assert_eq!(validate_vfs_path("/file.csv"), Ok(()));
        // The absolute-path convention is documented, not enforced.
        assert_eq!(validate_vfs_path("file.csv"), Ok(()));
        assert_eq!(validate_vfs_path(""), Err(VfsError::EmptyPath));
        assert_eq!(validate_vfs_path("/a\0b"), Err(VfsError::NulByteInPath));
    }

    #[cfg(not(target_arch = "wasm32"))]
    // host stub validates then reports unavailable
    #[test]
    fn host_stub_vld_then_reports_unavailable() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        // Valid paths report unavailable.
        let mut f = std::pin::pin!(register_opfs_file("uploads/file.csv", "/file.csv"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // An invalid OPFS path fails fast with the planning error.
        let mut f = std::pin::pin!(register_opfs_file("../escape.csv", "/file.csv"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("vfs registration failed"));
                assert!(message.contains("clean relative path"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }

        // An empty VFS path fails fast too.
        let mut f = std::pin::pin!(register_opfs_file("file.csv", ""));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("path is empty"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }

        // drop_vfs_file: valid path reports unavailable; invalid fails fast.
        let mut f = std::pin::pin!(drop_vfs_file("/file.csv"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(drop_vfs_file(""));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("path is empty"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }
}
