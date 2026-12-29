//! Statement-store-style signed JSON envelopes for sharing lightweight
//! curation artifacts (`OperationRecipe` pipelines, reconciliation
//! judgments, peer-review scores, and immutable bundle references).
//!
//! Transport-agnostic (local HTTP, `atproto`, SimpleX, or file drop).
//! Zero network calls, zero blockchain dependencies, zero `unsafe`, and
//! `wasm32`-clean. Intentionally bounded to `256 KiB` so relays never
//! carry mutable 100K–1M-row tables.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde_json::{Map, Value};
use zeroize::Zeroize;

use crate::bundle_manifest::blake2b_256_hex;
use crate::error::RefineError;
use crate::grel::OnError;
use crate::history::OperationRecipe;

pub const ENVELOPE_SCHEMA_V1: &str = "refiners.stmt.v1";
pub const MAX_ENVELOPE_BYTES: usize = 256 * 1024;
pub const MAX_RECIPES_PER_ENVELOPE: usize = 256;
pub const MAX_JUDGMENTS_PER_ENVELOPE: usize = 1_000;
pub const MAX_REVIEWS_PER_ENVELOPE: usize = 1_000;
const DOMAIN_SEP: &[u8] = b"REFINErs-stmt-v1\0";
const MAX_FIELD_BYTES: usize = 512;

/// One signed reconciliation judgment on a cell value.
#[derive(Clone, Debug, PartialEq)]
pub struct StmtReconJudgment {
    pub cell_hash: String,
    pub match_id: Option<String>,
    pub match_name: Option<String>,
    pub judgment: String,
    pub confidence: Option<f64>,
}

/// One peer-review / quality score entry (normalized `0.0..=1.0`).
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewScore {
    pub subject_ref: String,
    pub rubric: String,
    pub score: f64,
    pub note: Option<String>,
}

/// Lightweight signed payload carried inside a [`SignedStmtEnvelope`].
#[derive(Clone, Debug, PartialEq)]
pub enum StmtPayload {
    RecipePipeline {
        name: String,
        description: Option<String>,
        steps: Vec<OperationRecipe>,
    },
    ReconJudgments {
        service_id: Option<String>,
        column_name: String,
        judgments: Vec<StmtReconJudgment>,
    },
    PeerReview {
        target_hash: String,
        scores: Vec<ReviewScore>,
    },
    BundleRef {
        root_hash: String,
        title: Option<String>,
        entry_count: usize,
        locator: Option<String>,
    },
}

/// Unsigned canonical body of a statement envelope.
#[derive(Clone, Debug, PartialEq)]
pub struct StmtBody {
    pub schema: String,
    pub id: String,
    pub issuer: String,
    pub issued_at: String,
    pub expires_at: Option<String>,
    pub transport_hint: Option<String>,
    pub payload: StmtPayload,
}

/// Ed25519-signed statement envelope verifiable offline with zero network.
#[derive(Clone, Debug, PartialEq)]
pub struct SignedStmtEnvelope {
    pub body: StmtBody,
    pub pubkey_hex: String,
    pub sig_hex: String,
}

/// Generates a fresh 32-byte Ed25519 signing seed using OS/Web CSPRNG.
pub fn generate_signing_key() -> Result<[u8; 32], RefineError> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed)
        .map_err(|e| RefineError::CsvParse(format!("csprng error: {e}")))?;
    Ok(seed)
}

/// Derives the lowercase hex Ed25519 public key from a 32-byte seed.
pub fn pubkey_hex_from_seed(seed: &[u8; 32]) -> String {
    let sk = SigningKey::from_bytes(seed);
    data_encoding::HEXLOWER.encode(sk.verifying_key().as_bytes())
}

fn on_err_str(on_err: OnError) -> &'static str {
    match on_err {
        OnError::KeepOriginal => "keep-original",
        OnError::StoreBlank => "store-blank",
        OnError::StoreError => "store-error",
        OnError::FailFast => "fail-fast",
    }
}

fn parse_on_err(raw: &str) -> Result<OnError, RefineError> {
    match raw {
        "keep-original" => Ok(OnError::KeepOriginal),
        "store-blank" => Ok(OnError::StoreBlank),
        "store-error" => Ok(OnError::StoreError),
        "fail-fast" => Ok(OnError::FailFast),
        _ => Err(RefineError::CsvParse(format!(
            "unknown on_error policy: {raw}"
        ))),
    }
}

fn vld_short(s: &str, label: &str, allow_empty: bool) -> Result<(), RefineError> {
    if (!allow_empty && s.is_empty()) || s.len() > MAX_FIELD_BYTES || s.as_bytes().contains(&0) {
        return Err(RefineError::CsvParse(format!(
            "{label} invalid or exceeds {MAX_FIELD_BYTES} bytes"
        )));
    }
    Ok(())
}

fn vld_opt_short(opt: Option<&str>, label: &str) -> Result<(), RefineError> {
    if let Some(s) = opt {
        vld_short(s, label, false)?;
    }
    Ok(())
}

fn vld_hex_len(raw: &str, expected: usize, label: &str) -> Result<(), RefineError> {
    if raw.len() != expected
        || !raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(RefineError::CsvParse(format!(
            "{label} must be {expected} lowercase hex chars"
        )));
    }
    Ok(())
}

fn vld_unit_score(score: f64, label: &str) -> Result<(), RefineError> {
    if !score.is_finite() || !(0.0..=1.0).contains(&score) {
        return Err(RefineError::CsvParse(format!(
            "{label} must be a finite number in 0.0..=1.0"
        )));
    }
    Ok(())
}

fn vld_payload(payload: &StmtPayload) -> Result<(), RefineError> {
    match payload {
        StmtPayload::RecipePipeline {
            name,
            description,
            steps,
        } => {
            vld_short(name, "recipe name", false)?;
            vld_opt_short(description.as_deref(), "recipe description")?;
            if steps.is_empty() || steps.len() > MAX_RECIPES_PER_ENVELOPE {
                return Err(RefineError::CsvParse(format!(
                    "recipe steps must be 1..={MAX_RECIPES_PER_ENVELOPE}"
                )));
            }
            for step in steps {
                match step {
                    OperationRecipe::TextTransform { col_name, expr, .. } => {
                        vld_short(col_name, "col_name", false)?;
                        if expr.is_empty() || expr.len() > 8 * 1024 || expr.as_bytes().contains(&0) {
                            return Err(RefineError::CsvParse(
                                "recipe expr invalid or exceeds 8 KiB".to_string(),
                            ));
                        }
                    }
                    OperationRecipe::AddColumn {
                        source_col_name,
                        name,
                        expr,
                        ..
                    } => {
                        vld_short(source_col_name, "source_col_name", false)?;
                        vld_short(name, "new column name", false)?;
                        if expr.is_empty() || expr.len() > 8 * 1024 || expr.as_bytes().contains(&0) {
                            return Err(RefineError::CsvParse(
                                "recipe expr invalid or exceeds 8 KiB".to_string(),
                            ));
                        }
                    }
                }
            }
        }
        StmtPayload::ReconJudgments {
            service_id,
            column_name,
            judgments,
        } => {
            vld_opt_short(service_id.as_deref(), "service_id")?;
            vld_short(column_name, "column_name", false)?;
            if judgments.len() > MAX_JUDGMENTS_PER_ENVELOPE {
                return Err(RefineError::CsvParse(format!(
                    "judgments exceed {MAX_JUDGMENTS_PER_ENVELOPE}"
                )));
            }
            for j in judgments {
                vld_hex_len(&j.cell_hash, 64, "cell_hash")?;
                vld_opt_short(j.match_id.as_deref(), "match_id")?;
                vld_opt_short(j.match_name.as_deref(), "match_name")?;
                if !matches!(j.judgment.as_str(), "matched" | "new" | "none") {
                    return Err(RefineError::CsvParse(format!(
                        "invalid judgment '{}'",
                        j.judgment
                    )));
                }
                if let Some(c) = j.confidence {
                    vld_unit_score(c, "confidence")?;
                }
            }
        }
        StmtPayload::PeerReview {
            target_hash,
            scores,
        } => {
            vld_hex_len(target_hash, 64, "target_hash")?;
            if scores.is_empty() || scores.len() > MAX_REVIEWS_PER_ENVELOPE {
                return Err(RefineError::CsvParse(format!(
                    "review scores must be 1..={MAX_REVIEWS_PER_ENVELOPE}"
                )));
            }
            for s in scores {
                vld_short(&s.subject_ref, "subject_ref", false)?;
                vld_short(&s.rubric, "rubric", false)?;
                vld_unit_score(s.score, "review score")?;
                vld_opt_short(s.note.as_deref(), "review note")?;
            }
        }
        StmtPayload::BundleRef {
            root_hash,
            title,
            entry_count: _,
            locator,
        } => {
            vld_hex_len(root_hash, 64, "root_hash")?;
            vld_opt_short(title.as_deref(), "bundle title")?;
            vld_opt_short(locator.as_deref(), "bundle locator")?;
        }
    }
    Ok(())
}

fn payload_to_json(payload: &StmtPayload) -> Value {
    let mut m = Map::new();
    match payload {
        StmtPayload::RecipePipeline {
            name,
            description,
            steps,
        } => {
            m.insert("kind".to_string(), Value::from("recipe_pipeline"));
            m.insert("name".to_string(), Value::from(name.clone()));
            if let Some(desc) = description {
                m.insert("description".to_string(), Value::from(desc.clone()));
            }
            let arr = steps
                .iter()
                .map(|step| {
                    let mut sm = Map::new();
                    match step {
                        OperationRecipe::TextTransform {
                            col_name,
                            expr,
                            on_error,
                        } => {
                            sm.insert("op".to_string(), Value::from("text-transform"));
                            sm.insert("col_name".to_string(), Value::from(col_name.clone()));
                            sm.insert("expr".to_string(), Value::from(expr.clone()));
                            sm.insert("on_error".to_string(), Value::from(on_err_str(*on_error)));
                        }
                        OperationRecipe::AddColumn {
                            source_col_name,
                            name,
                            expr,
                            on_error,
                        } => {
                            sm.insert("op".to_string(), Value::from("add-column"));
                            sm.insert(
                                "source_col_name".to_string(),
                                Value::from(source_col_name.clone()),
                            );
                            sm.insert("name".to_string(), Value::from(name.clone()));
                            sm.insert("expr".to_string(), Value::from(expr.clone()));
                            sm.insert("on_error".to_string(), Value::from(on_err_str(*on_error)));
                        }
                    }
                    Value::Object(sm)
                })
                .collect();
            m.insert("steps".to_string(), Value::Array(arr));
        }
        StmtPayload::ReconJudgments {
            service_id,
            column_name,
            judgments,
        } => {
            m.insert("kind".to_string(), Value::from("recon_judgments"));
            if let Some(sid) = service_id {
                m.insert("service_id".to_string(), Value::from(sid.clone()));
            }
            m.insert("column_name".to_string(), Value::from(column_name.clone()));
            let arr = judgments
                .iter()
                .map(|j| {
                    let mut jm = Map::new();
                    jm.insert("cell_hash".to_string(), Value::from(j.cell_hash.clone()));
                    if let Some(id) = &j.match_id {
                        jm.insert("match_id".to_string(), Value::from(id.clone()));
                    }
                    if let Some(nm) = &j.match_name {
                        jm.insert("match_name".to_string(), Value::from(nm.clone()));
                    }
                    jm.insert("judgment".to_string(), Value::from(j.judgment.clone()));
                    if let Some(c) = j.confidence {
                        jm.insert("confidence".to_string(), Value::from(c));
                    }
                    Value::Object(jm)
                })
                .collect();
            m.insert("judgments".to_string(), Value::Array(arr));
        }
        StmtPayload::PeerReview {
            target_hash,
            scores,
        } => {
            m.insert("kind".to_string(), Value::from("peer_review"));
            m.insert("target_hash".to_string(), Value::from(target_hash.clone()));
            let arr = scores
                .iter()
                .map(|s| {
                    let mut rm = Map::new();
                    rm.insert("subject_ref".to_string(), Value::from(s.subject_ref.clone()));
                    rm.insert("rubric".to_string(), Value::from(s.rubric.clone()));
                    rm.insert("score".to_string(), Value::from(s.score));
                    if let Some(note) = &s.note {
                        rm.insert("note".to_string(), Value::from(note.clone()));
                    }
                    Value::Object(rm)
                })
                .collect();
            m.insert("scores".to_string(), Value::Array(arr));
        }
        StmtPayload::BundleRef {
            root_hash,
            title,
            entry_count,
            locator,
        } => {
            m.insert("kind".to_string(), Value::from("bundle_ref"));
            m.insert("root_hash".to_string(), Value::from(root_hash.clone()));
            if let Some(t) = title {
                m.insert("title".to_string(), Value::from(t.clone()));
            }
            m.insert("entry_count".to_string(), Value::from(*entry_count as u64));
            if let Some(loc) = locator {
                m.insert("locator".to_string(), Value::from(loc.clone()));
            }
        }
    }
    Value::Object(m)
}

fn body_signing_bytes(body: &StmtBody, include_id: bool) -> Result<Vec<u8>, RefineError> {
    let mut m = Map::new();
    m.insert("schema".to_string(), Value::from(body.schema.clone()));
    if include_id {
        m.insert("id".to_string(), Value::from(body.id.clone()));
    }
    m.insert("issuer".to_string(), Value::from(body.issuer.clone()));
    m.insert("issued_at".to_string(), Value::from(body.issued_at.clone()));
    if let Some(exp) = &body.expires_at {
        m.insert("expires_at".to_string(), Value::from(exp.clone()));
    }
    if let Some(th) = &body.transport_hint {
        m.insert("transport_hint".to_string(), Value::from(th.clone()));
    }
    m.insert("payload".to_string(), payload_to_json(&body.payload));
    let json = serde_json::to_vec(&Value::Object(m))
        .map_err(|e| RefineError::CsvParse(format!("envelope encode: {e}")))?;
    let mut buf = Vec::with_capacity(DOMAIN_SEP.len() + json.len());
    buf.extend_from_slice(DOMAIN_SEP);
    buf.extend_from_slice(&json);
    Ok(buf)
}

/// Signs a lightweight statement payload into a self-verifying [`SignedStmtEnvelope`].
pub fn sign_envelope(
    seed: &[u8; 32],
    issuer: Option<&str>,
    issued_at: &str,
    expires_at: Option<&str>,
    transport_hint: Option<&str>,
    payload: StmtPayload,
) -> Result<SignedStmtEnvelope, RefineError> {
    vld_short(issued_at, "issued_at", false)?;
    vld_opt_short(expires_at, "expires_at")?;
    vld_opt_short(transport_hint, "transport_hint")?;
    vld_payload(&payload)?;

    let mut key_bytes = *seed;
    let sk = SigningKey::from_bytes(&key_bytes);
    key_bytes.zeroize();
    let pubkey_hex = data_encoding::HEXLOWER.encode(sk.verifying_key().as_bytes());
    let issuer_str = match issuer {
        Some(custom) => {
            vld_short(custom, "issuer", false)?;
            custom.to_string()
        }
        None => format!("ed25519:{pubkey_hex}"),
    };

    let mut body = StmtBody {
        schema: ENVELOPE_SCHEMA_V1.to_string(),
        id: String::new(),
        issuer: issuer_str,
        issued_at: issued_at.to_string(),
        expires_at: expires_at.map(ToOwned::to_owned),
        transport_hint: transport_hint.map(ToOwned::to_owned),
        payload,
    };
    let id_bytes = body_signing_bytes(&body, false)?;
    body.id = blake2b_256_hex(&id_bytes);
    let sign_bytes = body_signing_bytes(&body, true)?;
    let sig: Signature = sk.sign(&sign_bytes);
    let sig_hex = data_encoding::HEXLOWER.encode(&sig.to_bytes());
    let env = SignedStmtEnvelope {
        body,
        pubkey_hex,
        sig_hex,
    };
    let encoded = envelope_to_json(&env)?;
    if encoded.len() > MAX_ENVELOPE_BYTES {
        return Err(RefineError::CsvParse(format!(
            "signed envelope exceeds {MAX_ENVELOPE_BYTES}-byte limit"
        )));
    }
    Ok(env)
}

/// Parses a strict RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS[.frac](Z|±HH:MM)`)
/// into Unix epoch seconds without external dependencies (`wasm32`-clean).
fn parse_rfc3339_unix(s: &str, field: &str) -> Result<i64, RefineError> {
    let err = || RefineError::CsvParse(format!("invalid RFC 3339 timestamp in '{field}': {s:?}"));
    let b = s.as_bytes();
    if b.len() < 20 {
        return Err(err());
    }
    let digits = |slice: &[u8]| -> Option<u32> {
        let mut val: u32 = 0;
        for &c in slice {
            if !c.is_ascii_digit() {
                return None;
            }
            val = val.checked_mul(10)?.checked_add((c - b'0') as u32)?;
        }
        Some(val)
    };
    if b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't')
        || b[13] != b':'
        || b[16] != b':'
    {
        return Err(err());
    }
    let year = digits(&b[0..4]).ok_or_else(err)? as i64;
    let month = digits(&b[5..7]).ok_or_else(err)?;
    let day = digits(&b[8..10]).ok_or_else(err)?;
    let hour = digits(&b[11..13]).ok_or_else(err)?;
    let minute = digits(&b[14..16]).ok_or_else(err)?;
    let second = digits(&b[17..19]).ok_or_else(err)?;
    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return Err(err());
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return Err(err()),
    };
    if day < 1 || day > max_day {
        return Err(err());
    }
    let mut pos = 19;
    if b.get(pos) == Some(&b'.') {
        pos += 1;
        let frac_start = pos;
        while pos < b.len() && b[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos == frac_start {
            return Err(err());
        }
    }
    let tz = &b[pos..];
    let offset_secs: i64 = match tz {
        [b'Z'] | [b'z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
            let tz_h = digits(&[*h1, *h2]).ok_or_else(err)?;
            let tz_m = digits(&[*m1, *m2]).ok_or_else(err)?;
            if tz_h > 23 || tz_m > 59 {
                return Err(err());
            }
            let mag = (tz_h as i64) * 3600 + (tz_m as i64) * 60;
            if *sign == b'+' {
                mag
            } else {
                -mag
            }
        }
        _ => return Err(err()),
    };
    let days = days_from_civil(year, month, day);
    let secs = days
        .checked_mul(86_400)
        .and_then(|d| d.checked_add((hour as i64) * 3600 + (minute as i64) * 60 + second as i64))
        .and_then(|t| t.checked_sub(offset_secs))
        .ok_or_else(err)?;
    Ok(secs)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Verifies schema, payload bounds, RFC 3339 timestamp syntax, content-addressed
/// `id`, and strict Ed25519 signature (structural + cryptographic integrity only).
///
/// Callers that must enforce issuer binding (`ed25519:<pubkey_hex>`), not-before
/// (`issued_at <= now_unix`), or expiration (`now_unix < expires_at`) should use
/// [`verify_envelope_at`].
pub fn verify_envelope(env: &SignedStmtEnvelope) -> Result<(), RefineError> {
    if env.body.schema != ENVELOPE_SCHEMA_V1 {
        return Err(RefineError::CsvParse(format!(
            "unsupported envelope schema: {}",
            env.body.schema
        )));
    }
    vld_short(&env.body.issuer, "issuer", false)?;
    vld_short(&env.body.issued_at, "issued_at", false)?;
    parse_rfc3339_unix(&env.body.issued_at, "issued_at")?;
    vld_opt_short(env.body.expires_at.as_deref(), "expires_at")?;
    if let Some(exp) = env.body.expires_at.as_deref() {
        parse_rfc3339_unix(exp, "expires_at")?;
    }
    vld_opt_short(env.body.transport_hint.as_deref(), "transport_hint")?;
    vld_hex_len(&env.body.id, 64, "envelope id")?;
    vld_hex_len(&env.pubkey_hex, 64, "pubkey_hex")?;
    vld_hex_len(&env.sig_hex, 128, "sig_hex")?;
    vld_payload(&env.body.payload)?;

    let expected_id = blake2b_256_hex(&body_signing_bytes(&env.body, false)?);
    if expected_id != env.body.id {
        return Err(RefineError::CsvParse(
            "envelope id mismatch (body tampered)".to_string(),
        ));
    }

    let pk_vec = data_encoding::HEXLOWER
        .decode(env.pubkey_hex.as_bytes())
        .map_err(|e| RefineError::CsvParse(format!("invalid pubkey hex: {e}")))?;
    let pk_arr: [u8; 32] = pk_vec
        .try_into()
        .map_err(|_| RefineError::CsvParse("pubkey must be 32 bytes".to_string()))?;
    let vk = VerifyingKey::from_bytes(&pk_arr)
        .map_err(|e| RefineError::CsvParse(format!("invalid ed25519 pubkey: {e}")))?;

    let sig_vec = data_encoding::HEXLOWER
        .decode(env.sig_hex.as_bytes())
        .map_err(|e| RefineError::CsvParse(format!("invalid signature hex: {e}")))?;
    let sig_arr: [u8; 64] = sig_vec
        .try_into()
        .map_err(|_| RefineError::CsvParse("signature must be 64 bytes".to_string()))?;
    let sig = Signature::from_bytes(&sig_arr);

    let sign_bytes = body_signing_bytes(&env.body, true)?;
    vk.verify_strict(&sign_bytes, &sig)
        .map_err(|_| RefineError::CsvParse("ed25519 signature verification failed".to_string()))
}

/// Verifies strict signature and structural integrity via [`verify_envelope`],
/// optionally requires `ed25519:<pubkey_hex>` issuer binding, and checks
/// `issued_at <= now_unix` and (when present) `now_unix < expires_at`.
pub fn verify_envelope_at(
    env: &SignedStmtEnvelope,
    now_unix: i64,
    require_issuer_match: bool,
) -> Result<(), RefineError> {
    verify_envelope(env)?;
    if require_issuer_match && !issuer_matches_pubkey(env) {
        return Err(RefineError::CsvParse(
            "envelope issuer does not match signing pubkey".to_string(),
        ));
    }
    let issued = parse_rfc3339_unix(&env.body.issued_at, "issued_at")?;
    if issued > now_unix {
        return Err(RefineError::CsvParse(
            "envelope issued_at is in the future".to_string(),
        ));
    }
    if let Some(exp) = env.body.expires_at.as_deref() {
        let expires = parse_rfc3339_unix(exp, "expires_at")?;
        if expires <= issued {
            return Err(RefineError::CsvParse(
                "envelope expires_at must be after issued_at".to_string(),
            ));
        }
        if now_unix >= expires {
            return Err(RefineError::CsvParse("envelope has expired".to_string()));
        }
    }
    Ok(())
}

/// Checks if `ed25519:<hex>` issuers match the envelope's signing public key.
pub fn issuer_matches_pubkey(env: &SignedStmtEnvelope) -> bool {
    match env.body.issuer.strip_prefix("ed25519:") {
        Some(hex) => hex == env.pubkey_hex,
        None => false,
    }
}

/// Serializes a [`SignedStmtEnvelope`] to canonical JSON.
pub fn envelope_to_json(env: &SignedStmtEnvelope) -> Result<String, RefineError> {
    let mut body = Map::new();
    body.insert("schema".to_string(), Value::from(env.body.schema.clone()));
    body.insert("id".to_string(), Value::from(env.body.id.clone()));
    body.insert("issuer".to_string(), Value::from(env.body.issuer.clone()));
    body.insert("issued_at".to_string(), Value::from(env.body.issued_at.clone()));
    if let Some(exp) = &env.body.expires_at {
        body.insert("expires_at".to_string(), Value::from(exp.clone()));
    }
    if let Some(th) = &env.body.transport_hint {
        body.insert("transport_hint".to_string(), Value::from(th.clone()));
    }
    body.insert("payload".to_string(), payload_to_json(&env.body.payload));

    let mut root = Map::new();
    root.insert("body".to_string(), Value::Object(body));
    root.insert("pubkey_hex".to_string(), Value::from(env.pubkey_hex.clone()));
    root.insert("sig_hex".to_string(), Value::from(env.sig_hex.clone()));
    let raw = serde_json::to_string(&Value::Object(root))
        .map_err(|e| RefineError::CsvParse(format!("envelope json encode: {e}")))?;
    if raw.len() > MAX_ENVELOPE_BYTES {
        return Err(RefineError::CsvParse(format!(
            "signed envelope exceeds {MAX_ENVELOPE_BYTES}-byte limit"
        )));
    }
    Ok(raw)
}

fn req_s<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, RefineError> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| RefineError::CsvParse(format!("envelope missing string '{key}'")))
}

fn opt_s(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, RefineError> {
    obj.get(key)
        .map(|v| {
            v.as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| RefineError::CsvParse(format!("'{key}' must be a string")))
        })
        .transpose()
}

fn rej_extra(obj: &Map<String, Value>, allowed: &[&str], label: &str) -> Result<(), RefineError> {
    for k in obj.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(RefineError::CsvParse(format!(
                "unknown {label} field: {k}"
            )));
        }
    }
    Ok(())
}

fn parse_payload(val: &Value) -> Result<StmtPayload, RefineError> {
    let po = val
        .as_object()
        .ok_or_else(|| RefineError::CsvParse("payload must be a JSON object".to_string()))?;
    match req_s(po, "kind")? {
        "recipe_pipeline" => {
            rej_extra(po, &["kind", "name", "description", "steps"], "recipe payload")?;
            let arr = po
                .get("steps")
                .and_then(Value::as_array)
                .ok_or_else(|| RefineError::CsvParse("missing recipe 'steps'".to_string()))?;
            if arr.len() > MAX_RECIPES_PER_ENVELOPE {
                return Err(RefineError::CsvParse("too many recipe steps".to_string()));
            }
            let mut steps = Vec::with_capacity(arr.len());
            for item in arr {
                let so = item
                    .as_object()
                    .ok_or_else(|| RefineError::CsvParse("step must be object".to_string()))?;
                match req_s(so, "op")? {
                    "text-transform" => {
                        rej_extra(so, &["op", "col_name", "expr", "on_error"], "text-transform")?;
                        steps.push(OperationRecipe::TextTransform {
                            col_name: req_s(so, "col_name")?.to_string(),
                            expr: req_s(so, "expr")?.to_string(),
                            on_error: parse_on_err(req_s(so, "on_error")?)?,
                        });
                    }
                    "add-column" => {
                        rej_extra(
                            so,
                            &["op", "source_col_name", "name", "expr", "on_error"],
                            "add-column",
                        )?;
                        steps.push(OperationRecipe::AddColumn {
                            source_col_name: req_s(so, "source_col_name")?.to_string(),
                            name: req_s(so, "name")?.to_string(),
                            expr: req_s(so, "expr")?.to_string(),
                            on_error: parse_on_err(req_s(so, "on_error")?)?,
                        });
                    }
                    other => {
                        return Err(RefineError::CsvParse(format!(
                            "unknown recipe op: {other}"
                        )));
                    }
                }
            }
            Ok(StmtPayload::RecipePipeline {
                name: req_s(po, "name")?.to_string(),
                description: opt_s(po, "description")?,
                steps,
            })
        }
        "recon_judgments" => {
            rej_extra(
                po,
                &["kind", "service_id", "column_name", "judgments"],
                "recon payload",
            )?;
            let arr = po
                .get("judgments")
                .and_then(Value::as_array)
                .ok_or_else(|| RefineError::CsvParse("missing 'judgments'".to_string()))?;
            if arr.len() > MAX_JUDGMENTS_PER_ENVELOPE {
                return Err(RefineError::CsvParse("too many judgments".to_string()));
            }
            let mut judgments = Vec::with_capacity(arr.len());
            for item in arr {
                let jo = item
                    .as_object()
                    .ok_or_else(|| RefineError::CsvParse("judgment must be object".to_string()))?;
                rej_extra(
                    jo,
                    &["cell_hash", "match_id", "match_name", "judgment", "confidence"],
                    "judgment",
                )?;
                let confidence = jo
                    .get("confidence")
                    .map(|v| {
                        v.as_f64().ok_or_else(|| {
                            RefineError::CsvParse("confidence must be a number".to_string())
                        })
                    })
                    .transpose()?;
                judgments.push(StmtReconJudgment {
                    cell_hash: req_s(jo, "cell_hash")?.to_string(),
                    match_id: opt_s(jo, "match_id")?,
                    match_name: opt_s(jo, "match_name")?,
                    judgment: req_s(jo, "judgment")?.to_string(),
                    confidence,
                });
            }
            Ok(StmtPayload::ReconJudgments {
                service_id: opt_s(po, "service_id")?,
                column_name: req_s(po, "column_name")?.to_string(),
                judgments,
            })
        }
        "peer_review" => {
            rej_extra(po, &["kind", "target_hash", "scores"], "peer_review payload")?;
            let arr = po
                .get("scores")
                .and_then(Value::as_array)
                .ok_or_else(|| RefineError::CsvParse("missing 'scores'".to_string()))?;
            if arr.len() > MAX_REVIEWS_PER_ENVELOPE {
                return Err(RefineError::CsvParse("too many review scores".to_string()));
            }
            let mut scores = Vec::with_capacity(arr.len());
            for item in arr {
                let ro = item
                    .as_object()
                    .ok_or_else(|| RefineError::CsvParse("score must be object".to_string()))?;
                rej_extra(ro, &["subject_ref", "rubric", "score", "note"], "score")?;
                let score = ro
                    .get("score")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| RefineError::CsvParse("score must be a number".to_string()))?;
                scores.push(ReviewScore {
                    subject_ref: req_s(ro, "subject_ref")?.to_string(),
                    rubric: req_s(ro, "rubric")?.to_string(),
                    score,
                    note: opt_s(ro, "note")?,
                });
            }
            Ok(StmtPayload::PeerReview {
                target_hash: req_s(po, "target_hash")?.to_string(),
                scores,
            })
        }
        "bundle_ref" => {
            rej_extra(
                po,
                &["kind", "root_hash", "title", "entry_count", "locator"],
                "bundle_ref payload",
            )?;
            let entry_count = po
                .get("entry_count")
                .and_then(Value::as_u64)
                .ok_or_else(|| RefineError::CsvParse("missing 'entry_count'".to_string()))?;
            let entry_count = usize::try_from(entry_count)
                .map_err(|_| RefineError::CsvParse("entry_count overflow".to_string()))?;
            Ok(StmtPayload::BundleRef {
                root_hash: req_s(po, "root_hash")?.to_string(),
                title: opt_s(po, "title")?,
                entry_count,
                locator: opt_s(po, "locator")?,
            })
        }
        other => Err(RefineError::CsvParse(format!(
            "unknown statement payload kind: {other}"
        ))),
    }
}

/// Parses and cryptographically verifies a [`SignedStmtEnvelope`] from JSON.
pub fn envelope_from_json(raw: &str) -> Result<SignedStmtEnvelope, RefineError> {
    if raw.len() > MAX_ENVELOPE_BYTES {
        return Err(RefineError::CsvParse(format!(
            "signed envelope exceeds {MAX_ENVELOPE_BYTES}-byte limit"
        )));
    }
    let val: Value = serde_json::from_str(raw)
        .map_err(|e| RefineError::CsvParse(format!("envelope json parse: {e}")))?;
    let root = val
        .as_object()
        .ok_or_else(|| RefineError::CsvParse("envelope must be a JSON object".to_string()))?;
    rej_extra(root, &["body", "pubkey_hex", "sig_hex"], "envelope")?;
    let bo = root
        .get("body")
        .and_then(Value::as_object)
        .ok_or_else(|| RefineError::CsvParse("envelope missing 'body'".to_string()))?;
    rej_extra(
        bo,
        &[
            "schema",
            "id",
            "issuer",
            "issued_at",
            "expires_at",
            "transport_hint",
            "payload",
        ],
        "envelope body",
    )?;
    let pval = bo
        .get("payload")
        .ok_or_else(|| RefineError::CsvParse("envelope body missing 'payload'".to_string()))?;
    let env = SignedStmtEnvelope {
        body: StmtBody {
            schema: req_s(bo, "schema")?.to_string(),
            id: req_s(bo, "id")?.to_string(),
            issuer: req_s(bo, "issuer")?.to_string(),
            issued_at: req_s(bo, "issued_at")?.to_string(),
            expires_at: opt_s(bo, "expires_at")?,
            transport_hint: opt_s(bo, "transport_hint")?,
            payload: parse_payload(pval)?,
        },
        pubkey_hex: req_s(root, "pubkey_hex")?.to_string(),
        sig_hex: req_s(root, "sig_hex")?.to_string(),
    };
    verify_envelope(&env)?;
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_seed() -> [u8; 32] {
        let mut s = [0u8; 32];
        for (i, b) in s.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(17).wrapping_add(3);
        }
        s
    }

    // signed recipe pipeline round trips and verifies offline
    #[test]
    fn recipe_env_sign_verify_roundtrip() {
        let seed = test_seed();
        let payload = StmtPayload::RecipePipeline {
            name: "Clean authors".to_string(),
            description: Some("Trim and normalize".to_string()),
            steps: vec![
                OperationRecipe::TextTransform {
                    col_name: "author".to_string(),
                    expr: "value.trim()".to_string(),
                    on_error: OnError::KeepOriginal,
                },
                OperationRecipe::AddColumn {
                    source_col_name: "author".to_string(),
                    name: "author_norm".to_string(),
                    expr: "value.toLowercase()".to_string(),
                    on_error: OnError::StoreBlank,
                },
            ],
        };
        let env = sign_envelope(
            &seed,
            None,
            "2026-12-29T10:00:00Z",
            None,
            Some("local-http"),
            payload,
        )
        .unwrap();
        assert!(issuer_matches_pubkey(&env));
        let json = envelope_to_json(&env).unwrap();
        let parsed = envelope_from_json(&json).unwrap();
        assert_eq!(parsed, env);
    }

    // recon peer review and bundle ref envelopes verify cleanly
    #[test]
    fn recon_review_bundle_envs_verify() {
        let seed = test_seed();
        let h = blake2b_256_hex(b"cell-value");
        for (hint, payload) in [
            (
                "atproto",
                StmtPayload::ReconJudgments {
                    service_id: Some("wikidata".to_string()),
                    column_name: "entity".to_string(),
                    judgments: vec![StmtReconJudgment {
                        cell_hash: h.clone(),
                        match_id: Some("Q42".to_string()),
                        match_name: Some("Douglas Adams".to_string()),
                        judgment: "matched".to_string(),
                        confidence: Some(0.95),
                    }],
                },
            ),
            (
                "simplex",
                StmtPayload::PeerReview {
                    target_hash: h.clone(),
                    scores: vec![ReviewScore {
                        subject_ref: "row:0".to_string(),
                        rubric: "accuracy".to_string(),
                        score: 0.9,
                        note: Some("verified".to_string()),
                    }],
                },
            ),
            (
                "local-http",
                StmtPayload::BundleRef {
                    root_hash: h,
                    title: Some("Dataset v1".to_string()),
                    entry_count: 2,
                    locator: Some("file://bundle.json".to_string()),
                },
            ),
        ] {
            let env = sign_envelope(
                &seed,
                Some("did:plc:curator123"),
                "2026-12-29T10:00:00Z",
                Some("2027-01-12T10:00:00Z"),
                Some(hint),
                payload,
            )
            .unwrap();
            assert!(!issuer_matches_pubkey(&env));
            let parsed = envelope_from_json(&envelope_to_json(&env).unwrap()).unwrap();
            assert_eq!(parsed.body.id, env.body.id);
        }
    }

    // tampered body signature or unknown json key fails verification
    #[test]
    fn env_rejects_tamper_and_bad_scores() {
        let seed = test_seed();
        let env = sign_envelope(
            &seed,
            None,
            "2026-12-29T10:00:00Z",
            None,
            None,
            StmtPayload::RecipePipeline {
                name: "r".to_string(),
                description: None,
                steps: vec![OperationRecipe::TextTransform {
                    col_name: "c".to_string(),
                    expr: "value.trim()".to_string(),
                    on_error: OnError::KeepOriginal,
                }],
            },
        )
        .unwrap();
        let json = envelope_to_json(&env).unwrap();
        assert!(envelope_from_json(&json.replace("trim()", "toUppercase()")).is_err());
        assert!(envelope_from_json(&json.replace("\"pubkey_hex\"", "\"extra\":1,\"pubkey_hex\"")).is_err());

        let mut bad_sig = env.clone();
        bad_sig.sig_hex = "0".repeat(128);
        assert!(verify_envelope(&bad_sig).is_err());

        let h = blake2b_256_hex(b"target");
        assert!(sign_envelope(
            &seed,
            None,
            "2026-12-29T10:00:00Z",
            None,
            None,
            StmtPayload::PeerReview {
                target_hash: h,
                scores: vec![ReviewScore {
                    subject_ref: "row:0".to_string(),
                    rubric: "accuracy".to_string(),
                    score: 1.5,
                    note: None,
                }],
            },
        )
        .is_err());
    }

    // verify_envelope_at checks expiry future issuer match and rfc3339 syntax
    #[test]
    fn verify_env_at_expiry_issuer_ts() {
        let seed = test_seed();
        let issued_ts = parse_rfc3339_unix("2026-12-29T10:00:00Z", "issued_at").unwrap();
        let exp_ts = parse_rfc3339_unix("2026-12-29T12:00:00Z", "expires_at").unwrap();
        assert_eq!(exp_ts - issued_ts, 7_200);
        // Timezone offset and leap day parsing.
        assert_eq!(
            parse_rfc3339_unix("2026-12-29T12:00:00+02:00", "t").unwrap(),
            issued_ts
        );
        assert!(parse_rfc3339_unix("2024-02-29T00:00:00Z", "t").is_ok());
        assert!(parse_rfc3339_unix("2025-02-29T00:00:00Z", "t").is_err());
        assert!(parse_rfc3339_unix("not-a-timestamp", "t").is_err());

        let payload = StmtPayload::RecipePipeline {
            name: "r".to_string(),
            description: None,
            steps: vec![OperationRecipe::TextTransform {
                col_name: "c".to_string(),
                expr: "value.trim()".to_string(),
                on_error: OnError::KeepOriginal,
            }],
        };
        let env = sign_envelope(
            &seed,
            None,
            "2026-12-29T10:00:00Z",
            Some("2026-12-29T12:00:00Z"),
            None,
            payload.clone(),
        )
        .unwrap();
        assert!(verify_envelope_at(&env, issued_ts, true).is_ok());
        assert!(verify_envelope_at(&env, exp_ts - 1, true).is_ok());
        assert!(verify_envelope_at(&env, issued_ts - 1, true).is_err());
        assert!(verify_envelope_at(&env, exp_ts, true).is_err());

        let mismatched = sign_envelope(
            &seed,
            Some("did:plc:other"),
            "2026-12-29T10:00:00Z",
            Some("2026-12-29T12:00:00Z"),
            None,
            payload.clone(),
        )
        .unwrap();
        assert!(verify_envelope(&mismatched).is_ok());
        assert!(verify_envelope_at(&mismatched, issued_ts, false).is_ok());
        assert!(verify_envelope_at(&mismatched, issued_ts, true).is_err());

        let bad_ts = sign_envelope(
            &seed,
            None,
            "2026-99-99T00:00:00Z",
            None,
            None,
            payload,
        )
        .unwrap();
        assert!(verify_envelope(&bad_ts).is_err());
        assert!(verify_envelope_at(&bad_ts, issued_ts, true).is_err());
    }
}
