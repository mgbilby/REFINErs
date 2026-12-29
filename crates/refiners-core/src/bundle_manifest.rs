//! Bulletin-style Blake2b-256 content-addressed manifests for immutable
//! Parquet, recipe-pipeline, and snapshot bundles (local/offline only).
//!
//! Zero network calls, zero blockchain dependencies, zero `unsafe`, and
//! `wasm32`-clean. Inspired by Polkadot Bulletin Chain's Blake2b-256
//! chunked manifest model so immutable bundles stay independently
//! verifiable across local disk, HTTP mirrors, or future relays.

use blake2::{Blake2b, Digest};
use serde_json::{Map, Value};

use crate::error::RefineError;

type Blake2b256 = Blake2b<blake2::digest::consts::U32>;

pub const MANIFEST_SCHEMA_V1: &str = "refiners.bundle.v1";
pub const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_MANIFEST_ENTRIES: usize = 4_096;
pub const MAX_MANIFEST_CHUNKS: usize = 16_384;
pub const DEFAULT_CHUNK_SIZE: usize = 1024 * 1024;
const MAX_NAME_BYTES: usize = 256;
const MAX_META_BYTES: usize = 512;

/// Logical kind of an immutable artifact referenced inside a bundle manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ArtifactKind {
    Parquet,
    RecipePipeline,
    Snapshot,
    Archive,
    StatementEnvelope,
    Other,
}

impl ArtifactKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Parquet => "parquet",
            Self::RecipePipeline => "recipe_pipeline",
            Self::Snapshot => "snapshot",
            Self::Archive => "archive",
            Self::StatementEnvelope => "statement_envelope",
            Self::Other => "other",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, RefineError> {
        match raw {
            "parquet" => Ok(Self::Parquet),
            "recipe_pipeline" => Ok(Self::RecipePipeline),
            "snapshot" => Ok(Self::Snapshot),
            "archive" => Ok(Self::Archive),
            "statement_envelope" => Ok(Self::StatementEnvelope),
            "other" => Ok(Self::Other),
            _ => Err(RefineError::CsvParse(format!(
                "unknown bundle artifact kind: {raw}"
            ))),
        }
    }
}

/// Content-addressed descriptor for one fixed-size slice of an artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkRef {
    pub index: usize,
    pub offset: u64,
    pub size: u64,
    pub blake2b_256: String,
}

/// Content-addressed descriptor for one immutable artifact in a bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestEntry {
    pub name: String,
    pub kind: ArtifactKind,
    pub total_bytes: u64,
    pub blake2b_256: String,
    pub media_type: Option<String>,
    pub chunks: Vec<ChunkRef>,
}

/// Self-verifying manifest referencing one or more immutable artifacts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleManifest {
    pub schema: String,
    pub bundle_id: String,
    pub title: Option<String>,
    pub created_at: Option<String>,
    pub entries: Vec<ManifestEntry>,
    pub root_hash: String,
}

/// Computes the raw 32-byte Blake2b-256 digest of `data`.
pub fn blake2b_256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Blake2b256::new();
    hasher.update(data);
    let out = hasher.finalize();
    let mut digest = [0u8; 32];
    digest.copy_from_slice(&out);
    digest
}

/// Computes the lowercase 64-character hex Blake2b-256 digest of `data`.
pub fn blake2b_256_hex(data: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&blake2b_256_bytes(data))
}

/// Formats a compact self-describing Blake2b-256 content identifier.
pub fn blake2b_256_cid(data: &[u8]) -> String {
    format!("b2b-256:{}", blake2b_256_hex(data))
}

fn vld_hex_64(raw: &str, label: &str) -> Result<(), RefineError> {
    if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(RefineError::CsvParse(format!(
            "{label} must be 64 lowercase hex chars"
        )));
    }
    Ok(())
}

fn vld_entry_name(name: &str) -> Result<(), RefineError> {
    if name.is_empty() || name.len() > MAX_NAME_BYTES {
        return Err(RefineError::CsvParse(
            "bundle entry name must be 1..=256 bytes".to_string(),
        ));
    }
    if name.as_bytes().contains(&0) || name.starts_with('/') || name.starts_with('\\') {
        return Err(RefineError::CsvParse(
            "bundle entry name must be a safe relative path".to_string(),
        ));
    }
    if name.contains('\\') || name.contains(':') {
        return Err(RefineError::CsvParse(
            "bundle entry name contains disallowed separator".to_string(),
        ));
    }
    for seg in name.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(RefineError::CsvParse(
                "bundle entry name contains invalid path segment".to_string(),
            ));
        }
    }
    Ok(())
}

fn vld_opt_meta(val: Option<&str>, label: &str) -> Result<(), RefineError> {
    if let Some(s) = val {
        if s.len() > MAX_META_BYTES || s.as_bytes().contains(&0) {
            return Err(RefineError::CsvParse(format!(
                "{label} exceeds {MAX_META_BYTES} bytes or contains NUL"
            )));
        }
    }
    Ok(())
}

fn calc_root_hash(entries: &[ManifestEntry]) -> String {
    let mut rows: Vec<(&str, &str, u64, &str)> = entries
        .iter()
        .map(|e| (e.kind.as_str(), e.name.as_str(), e.total_bytes, e.blake2b_256.as_str()))
        .collect();
    rows.sort_unstable();
    let mut hasher = Blake2b256::new();
    hasher.update(b"REFINErs-bundle-v1\0");
    for (kind, name, sz, hash) in rows {
        hasher.update(kind.as_bytes());
        hasher.update(b"\t");
        hasher.update(name.as_bytes());
        hasher.update(b"\t");
        hasher.update(sz.to_string().as_bytes());
        hasher.update(b"\t");
        hasher.update(hash.as_bytes());
        hasher.update(b"\n");
    }
    let out = hasher.finalize();
    data_encoding::HEXLOWER.encode(&out)
}

/// Splits `data` into Blake2b-256 content-addressed chunks and returns its entry.
pub fn chunk_artifact(
    name: &str,
    kind: ArtifactKind,
    data: &[u8],
    chunk_size: usize,
    media_type: Option<&str>,
) -> Result<ManifestEntry, RefineError> {
    vld_entry_name(name)?;
    vld_opt_meta(media_type, "media_type")?;
    if chunk_size == 0 {
        return Err(RefineError::CsvParse(
            "chunk_size must be at least 1 byte".to_string(),
        ));
    }
    let total_chunks = if data.is_empty() {
        0
    } else {
        data.len().div_ceil(chunk_size)
    };
    if total_chunks > MAX_MANIFEST_CHUNKS {
        return Err(RefineError::CsvParse(format!(
            "artifact exceeds {MAX_MANIFEST_CHUNKS}-chunk limit"
        )));
    }
    let mut chunks = Vec::with_capacity(total_chunks);
    for (idx, slice) in data.chunks(chunk_size).enumerate() {
        let offset = (idx as u64)
            .checked_mul(chunk_size as u64)
            .ok_or_else(|| RefineError::CsvParse("chunk offset overflow".to_string()))?;
        chunks.push(ChunkRef {
            index: idx,
            offset,
            size: slice.len() as u64,
            blake2b_256: blake2b_256_hex(slice),
        });
    }
    Ok(ManifestEntry {
        name: name.to_string(),
        kind,
        total_bytes: data.len() as u64,
        blake2b_256: blake2b_256_hex(data),
        media_type: media_type.map(ToOwned::to_owned),
        chunks,
    })
}

/// Verifies `data` matches `entry`'s total size, overall digest, and every chunk digest.
pub fn verify_artifact(entry: &ManifestEntry, data: &[u8]) -> Result<(), RefineError> {
    vld_entry_name(&entry.name)?;
    vld_hex_64(&entry.blake2b_256, "entry blake2b_256")?;
    if entry.chunks.len() > MAX_MANIFEST_CHUNKS {
        return Err(RefineError::CsvParse(
            "entry chunk count exceeds limit".to_string(),
        ));
    }
    if data.len() as u64 != entry.total_bytes {
        return Err(RefineError::CsvParse(format!(
            "artifact '{}' size mismatch: expected {}, got {}",
            entry.name,
            entry.total_bytes,
            data.len()
        )));
    }
    let actual_digest = blake2b_256_hex(data);
    if actual_digest != entry.blake2b_256 {
        return Err(RefineError::CsvParse(format!(
            "artifact '{}' blake2b-256 mismatch",
            entry.name
        )));
    }
    let mut cursor = 0u64;
    for (idx, chunk) in entry.chunks.iter().enumerate() {
        vld_hex_64(&chunk.blake2b_256, "chunk blake2b_256")?;
        if chunk.index != idx || chunk.offset != cursor {
            return Err(RefineError::CsvParse(format!(
                "artifact '{}' chunk {idx} index/offset mismatch",
                entry.name
            )));
        }
        let end = cursor
            .checked_add(chunk.size)
            .ok_or_else(|| RefineError::CsvParse("chunk range overflow".to_string()))?;
        if end > entry.total_bytes {
            return Err(RefineError::CsvParse(format!(
                "artifact '{}' chunk {idx} exceeds total_bytes",
                entry.name
            )));
        }
        let slice = &data[cursor as usize..end as usize];
        if blake2b_256_hex(slice) != chunk.blake2b_256 {
            return Err(RefineError::CsvParse(format!(
                "artifact '{}' chunk {idx} digest mismatch",
                entry.name
            )));
        }
        cursor = end;
    }
    if !entry.chunks.is_empty() && cursor != entry.total_bytes {
        return Err(RefineError::CsvParse(format!(
            "artifact '{}' chunks do not cover full payload",
            entry.name
        )));
    }
    Ok(())
}

/// Validates entries and builds a canonical self-verifying [`BundleManifest`].
pub fn build_manifest(
    title: Option<&str>,
    created_at: Option<&str>,
    mut entries: Vec<ManifestEntry>,
) -> Result<BundleManifest, RefineError> {
    vld_opt_meta(title, "title")?;
    vld_opt_meta(created_at, "created_at")?;
    if entries.len() > MAX_MANIFEST_ENTRIES {
        return Err(RefineError::CsvParse(format!(
            "bundle exceeds {MAX_MANIFEST_ENTRIES}-entry limit"
        )));
    }
    let mut total_chunks = 0usize;
    let mut seen = std::collections::BTreeSet::new();
    for entry in &entries {
        vld_entry_name(&entry.name)?;
        vld_opt_meta(entry.media_type.as_deref(), "media_type")?;
        vld_hex_64(&entry.blake2b_256, "entry blake2b_256")?;
        if !seen.insert(entry.name.as_str()) {
            return Err(RefineError::CsvParse(format!(
                "duplicate bundle entry name: {}",
                entry.name
            )));
        }
        total_chunks = total_chunks
            .checked_add(entry.chunks.len())
            .ok_or_else(|| RefineError::CsvParse("chunk count overflow".to_string()))?;
        if total_chunks > MAX_MANIFEST_CHUNKS {
            return Err(RefineError::CsvParse(format!(
                "bundle exceeds {MAX_MANIFEST_CHUNKS}-chunk limit"
            )));
        }
        let mut cursor = 0u64;
        for (idx, chunk) in entry.chunks.iter().enumerate() {
            vld_hex_64(&chunk.blake2b_256, "chunk blake2b_256")?;
            if chunk.index != idx || chunk.offset != cursor {
                return Err(RefineError::CsvParse(format!(
                    "entry '{}' chunk {idx} index/offset invalid",
                    entry.name
                )));
            }
            cursor = cursor
                .checked_add(chunk.size)
                .ok_or_else(|| RefineError::CsvParse("chunk offset overflow".to_string()))?;
        }
        if !entry.chunks.is_empty() && cursor != entry.total_bytes {
            return Err(RefineError::CsvParse(format!(
                "entry '{}' chunk sizes sum to {cursor}, expected {}",
                entry.name, entry.total_bytes
            )));
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let root_hash = calc_root_hash(&entries);
    let bundle_id = format!("b2b-256:{root_hash}");
    Ok(BundleManifest {
        schema: MANIFEST_SCHEMA_V1.to_string(),
        bundle_id,
        title: title.map(ToOwned::to_owned),
        created_at: created_at.map(ToOwned::to_owned),
        entries,
        root_hash,
    })
}

/// Serializes a [`BundleManifest`] to deterministic canonical JSON.
pub fn manifest_to_json(manifest: &BundleManifest) -> Result<String, RefineError> {
    let mut entries_json = Vec::with_capacity(manifest.entries.len());
    for entry in &manifest.entries {
        let mut chunks_json = Vec::with_capacity(entry.chunks.len());
        for chunk in &entry.chunks {
            let mut cm = Map::new();
            cm.insert("index".to_string(), Value::from(chunk.index as u64));
            cm.insert("offset".to_string(), Value::from(chunk.offset));
            cm.insert("size".to_string(), Value::from(chunk.size));
            cm.insert("blake2b_256".to_string(), Value::from(chunk.blake2b_256.clone()));
            chunks_json.push(Value::Object(cm));
        }
        let mut em = Map::new();
        em.insert("name".to_string(), Value::from(entry.name.clone()));
        em.insert("kind".to_string(), Value::from(entry.kind.as_str()));
        em.insert("total_bytes".to_string(), Value::from(entry.total_bytes));
        em.insert("blake2b_256".to_string(), Value::from(entry.blake2b_256.clone()));
        if let Some(mt) = &entry.media_type {
            em.insert("media_type".to_string(), Value::from(mt.clone()));
        }
        em.insert("chunks".to_string(), Value::Array(chunks_json));
        entries_json.push(Value::Object(em));
    }
    let mut root = Map::new();
    root.insert("schema".to_string(), Value::from(manifest.schema.clone()));
    root.insert("bundle_id".to_string(), Value::from(manifest.bundle_id.clone()));
    if let Some(title) = &manifest.title {
        root.insert("title".to_string(), Value::from(title.clone()));
    }
    if let Some(created_at) = &manifest.created_at {
        root.insert("created_at".to_string(), Value::from(created_at.clone()));
    }
    root.insert("root_hash".to_string(), Value::from(manifest.root_hash.clone()));
    root.insert("entries".to_string(), Value::Array(entries_json));
    let raw = serde_json::to_string(&Value::Object(root))
        .map_err(|e| RefineError::CsvParse(format!("manifest json encode: {e}")))?;
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err(RefineError::CsvParse(format!(
            "manifest JSON exceeds {MAX_MANIFEST_BYTES}-byte limit"
        )));
    }
    Ok(raw)
}

fn req_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, RefineError> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| RefineError::CsvParse(format!("manifest missing string field '{key}'")))
}

fn req_u64(obj: &Map<String, Value>, key: &str) -> Result<u64, RefineError> {
    obj.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| RefineError::CsvParse(format!("manifest missing integer field '{key}'")))
}

fn rej_unknown_keys(obj: &Map<String, Value>, allowed: &[&str], label: &str) -> Result<(), RefineError> {
    for k in obj.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(RefineError::CsvParse(format!(
                "unknown {label} field: {k}"
            )));
        }
    }
    Ok(())
}

/// Parses and integrity-checks a JSON [`BundleManifest`], rejecting tampered hashes.
pub fn manifest_from_json(raw: &str) -> Result<BundleManifest, RefineError> {
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err(RefineError::CsvParse(format!(
            "manifest JSON exceeds {MAX_MANIFEST_BYTES}-byte limit"
        )));
    }
    let val: Value = serde_json::from_str(raw)
        .map_err(|e| RefineError::CsvParse(format!("manifest json parse: {e}")))?;
    let obj = val
        .as_object()
        .ok_or_else(|| RefineError::CsvParse("manifest must be a JSON object".to_string()))?;
    rej_unknown_keys(
        obj,
        &["schema", "bundle_id", "title", "created_at", "root_hash", "entries"],
        "manifest",
    )?;
    let schema = req_str(obj, "schema")?;
    if schema != MANIFEST_SCHEMA_V1 {
        return Err(RefineError::CsvParse(format!(
            "unsupported manifest schema: {schema}"
        )));
    }
    let declared_root = req_str(obj, "root_hash")?;
    let declared_id = req_str(obj, "bundle_id")?;
    vld_hex_64(declared_root, "root_hash")?;
    let title = obj.get("title").map(|v| {
        v.as_str()
            .ok_or_else(|| RefineError::CsvParse("title must be a string".to_string()))
    }).transpose()?;
    let created_at = obj.get("created_at").map(|v| {
        v.as_str()
            .ok_or_else(|| RefineError::CsvParse("created_at must be a string".to_string()))
    }).transpose()?;
    let arr = obj
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| RefineError::CsvParse("manifest missing 'entries' array".to_string()))?;
    if arr.len() > MAX_MANIFEST_ENTRIES {
        return Err(RefineError::CsvParse(format!(
            "manifest exceeds {MAX_MANIFEST_ENTRIES}-entry limit"
        )));
    }
    let mut entries = Vec::with_capacity(arr.len());
    for item in arr {
        let eo = item
            .as_object()
            .ok_or_else(|| RefineError::CsvParse("manifest entry must be an object".to_string()))?;
        rej_unknown_keys(
            eo,
            &["name", "kind", "total_bytes", "blake2b_256", "media_type", "chunks"],
            "manifest entry",
        )?;
        let media_type = eo
            .get("media_type")
            .map(|v| {
                v.as_str().ok_or_else(|| {
                    RefineError::CsvParse("media_type must be a string".to_string())
                })
            })
            .transpose()?
            .map(ToOwned::to_owned);
        let chunk_arr = eo
            .get("chunks")
            .and_then(Value::as_array)
            .ok_or_else(|| RefineError::CsvParse("entry missing 'chunks' array".to_string()))?;
        if chunk_arr.len() > MAX_MANIFEST_CHUNKS {
            return Err(RefineError::CsvParse(format!(
                "entry exceeds {MAX_MANIFEST_CHUNKS}-chunk limit"
            )));
        }
        let mut chunks = Vec::with_capacity(chunk_arr.len());
        for cval in chunk_arr {
            let co = cval
                .as_object()
                .ok_or_else(|| RefineError::CsvParse("chunk must be an object".to_string()))?;
            rej_unknown_keys(co, &["index", "offset", "size", "blake2b_256"], "chunk")?;
            let index = usize::try_from(req_u64(co, "index")?)
                .map_err(|_| RefineError::CsvParse("chunk index overflow".to_string()))?;
            chunks.push(ChunkRef {
                index,
                offset: req_u64(co, "offset")?,
                size: req_u64(co, "size")?,
                blake2b_256: req_str(co, "blake2b_256")?.to_string(),
            });
        }
        entries.push(ManifestEntry {
            name: req_str(eo, "name")?.to_string(),
            kind: ArtifactKind::parse(req_str(eo, "kind")?)?,
            total_bytes: req_u64(eo, "total_bytes")?,
            blake2b_256: req_str(eo, "blake2b_256")?.to_string(),
            media_type,
            chunks,
        });
    }
    let built = build_manifest(title, created_at, entries)?;
    if built.root_hash != declared_root || built.bundle_id != declared_id {
        return Err(RefineError::CsvParse(
            "manifest root_hash/bundle_id verification failed".to_string(),
        ));
    }
    Ok(built)
}

#[cfg(test)]
mod tests {
    use super::*;

    // blake2b-256 matches rfc 7693 test vectors
    #[test]
    fn blake2b_rfc7693_vectors() {
        assert_eq!(
            blake2b_256_hex(b""),
            "0e5751c026e543b2e8ab2eb06099daa1d1e5df47778f7787faab45cdf12fe3a8"
        );
        assert_eq!(
            blake2b_256_hex(b"abc"),
            "bddd813c634239723171ef3fee98579b94964e3bb1cb3e427262c8c068d52319"
        );
        assert!(blake2b_256_cid(b"abc").starts_with("b2b-256:bddd813c"));
    }

    // chunk and verify round trip catches single byte tampering
    #[test]
    fn chunk_and_verify_tamper_check() {
        let mut data = b"alpha-beta-gamma-delta".to_vec();
        let entry = chunk_artifact(
            "snapshots/data.parquet",
            ArtifactKind::Parquet,
            &data,
            8,
            Some("application/vnd.apache.parquet"),
        )
        .unwrap();
        assert_eq!(entry.chunks.len(), 3);
        assert!(verify_artifact(&entry, &data).is_ok());

        data[9] ^= 0x01;
        assert!(verify_artifact(&entry, &data).is_err());
        assert!(verify_artifact(&entry, &data[..10]).is_err());
    }

    // manifest root hash is order independent and rejects traversal
    #[test]
    fn manifest_order_inv_and_safe_paths() {
        let e1 = chunk_artifact("recipes/clean.json", ArtifactKind::RecipePipeline, b"{}", 64, None)
            .unwrap();
        let e2 = chunk_artifact("data/part.parquet", ArtifactKind::Parquet, b"PQ1", 64, None)
            .unwrap();
        let m1 = build_manifest(Some("demo"), Some("2026-12-29T00:00:00Z"), vec![e1.clone(), e2.clone()])
            .unwrap();
        let m2 = build_manifest(Some("demo"), Some("2026-12-29T00:00:00Z"), vec![e2, e1])
            .unwrap();
        assert_eq!(m1.root_hash, m2.root_hash);
        assert_eq!(m1.bundle_id, m2.bundle_id);

        assert!(chunk_artifact("../evil.parquet", ArtifactKind::Parquet, b"x", 64, None).is_err());
        assert!(chunk_artifact("/abs.parquet", ArtifactKind::Parquet, b"x", 64, None).is_err());
        assert!(chunk_artifact("a", ArtifactKind::Parquet, b"x", 0, None).is_err());
    }

    // manifest json round trip rejects tampered root and unknown keys
    #[test]
    fn manifest_json_roundtrip_and_tamper() {
        let e = chunk_artifact("recipes/r1.json", ArtifactKind::RecipePipeline, b"[]", 64, None)
            .unwrap();
        let m = build_manifest(Some("bundle"), None, vec![e]).unwrap();
        let json = manifest_to_json(&m).unwrap();
        let parsed = manifest_from_json(&json).unwrap();
        assert_eq!(parsed, m);

        let tampered = json.replace(&m.root_hash, &"0".repeat(64));
        assert!(manifest_from_json(&tampered).is_err());

        let unknown = json.replace("\"entries\"", "\"extra\":1,\"entries\"");
        assert!(manifest_from_json(&unknown).is_err());
    }
}
