//! Pure-Rust, zero-new-dependency URL-hash permalink state codec for sharing
//! and restoring project view state (no network calls, zero `unsafe`,
//! `wasm32`-clean).

use crate::error::RefineError;

/// Maximum serialized byte length for a view permalink hash fragment.
pub const MAX_HASH_BYTES: usize = 2048;

/// Serializable view state encoded into `#k=v&...` URL hash fragments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewPermalink {
    pub project: Option<String>,
    pub tab: Option<String>,
    pub facet_col: Option<usize>,
    pub sort_col: Option<usize>,
    pub sort_desc: bool,
    pub page: usize,
    pub persona: Option<String>,
    pub mode: Option<String>,
}

fn pct_encode(raw: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(raw.len());
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn pct_decode(raw: &str) -> Result<String, RefineError> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(RefineError::Expression(
                    "truncated percent-escape in view hash".to_string(),
                ));
            }
            let hi = hex_val(bytes[i + 1]).ok_or_else(|| {
                RefineError::Expression("invalid percent-escape in view hash".to_string())
            })?;
            let lo = hex_val(bytes[i + 2]).ok_or_else(|| {
                RefineError::Expression("invalid percent-escape in view hash".to_string())
            })?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out)
        .map_err(|_| RefineError::Expression("invalid UTF-8 in view hash".to_string()))
}

/// Encodes `state` into a deterministic, sorted `#k=v&...` hash fragment
/// bounded to [`MAX_HASH_BYTES`]. Default values (`sort_desc = false`,
/// `page = 0`) and `None` fields are omitted for compact permalinks.
pub fn encode_view_hash(state: &ViewPermalink) -> String {
    let mut pairs: Vec<(&'static str, String)> = Vec::new();
    if let Some(v) = state.facet_col {
        pairs.push(("facet_col", v.to_string()));
    }
    if let Some(ref v) = state.mode {
        pairs.push(("mode", pct_encode(v)));
    }
    if state.page > 0 {
        pairs.push(("page", state.page.to_string()));
    }
    if let Some(ref v) = state.persona {
        pairs.push(("persona", pct_encode(v)));
    }
    if let Some(ref v) = state.project {
        pairs.push(("project", pct_encode(v)));
    }
    if let Some(v) = state.sort_col {
        pairs.push(("sort_col", v.to_string()));
    }
    if state.sort_desc {
        pairs.push(("sort_desc", "1".to_string()));
    }
    if let Some(ref v) = state.tab {
        pairs.push(("tab", pct_encode(v)));
    }

    let mut out = String::from("#");
    for (i, (k, v)) in pairs.into_iter().enumerate() {
        let sep_len = usize::from(i > 0);
        let add_len = sep_len + k.len() + 1 + v.len();
        if out.len() + add_len > MAX_HASH_BYTES {
            break;
        }
        if i > 0 {
            out.push('&');
        }
        out.push_str(k);
        out.push('=');
        out.push_str(&v);
    }
    out
}

/// Decodes a `#k=v&...` (or bare `k=v&...`) view hash fragment into a
/// [`ViewPermalink`]. Rejects oversize inputs, malformed percent-encoding, and
/// invalid integers/booleans while ignoring unknown keys for forward
/// compatibility.
pub fn decode_view_hash(hash: &str) -> Result<ViewPermalink, RefineError> {
    if hash.len() > MAX_HASH_BYTES {
        return Err(RefineError::Expression(format!(
            "view hash exceeds {MAX_HASH_BYTES} bytes"
        )));
    }
    let body = hash.strip_prefix('#').unwrap_or(hash);
    let mut state = ViewPermalink::default();
    if body.is_empty() {
        return Ok(state);
    }

    for seg in body.split('&') {
        if seg.is_empty() {
            continue;
        }
        let Some((raw_k, raw_v)) = seg.split_once('=') else {
            return Err(RefineError::Expression(format!(
                "missing '=' in view hash segment {seg:?}"
            )));
        };
        let key = pct_decode(raw_k)?;
        let val = pct_decode(raw_v)?;
        match key.as_str() {
            "project" => state.project = Some(val),
            "tab" => state.tab = Some(val),
            "persona" => state.persona = Some(val),
            "mode" => state.mode = Some(val),
            "facet_col" => {
                state.facet_col = Some(val.parse::<usize>().map_err(|_| {
                    RefineError::Expression(format!("invalid facet_col: {val:?}"))
                })?);
            }
            "sort_col" => {
                state.sort_col = Some(val.parse::<usize>().map_err(|_| {
                    RefineError::Expression(format!("invalid sort_col: {val:?}"))
                })?);
            }
            "page" => {
                state.page = val
                    .parse::<usize>()
                    .map_err(|_| RefineError::Expression(format!("invalid page: {val:?}")))?;
            }
            "sort_desc" => {
                state.sort_desc = match val.as_str() {
                    "1" | "true" => true,
                    "0" | "false" => false,
                    _ => {
                        return Err(RefineError::Expression(format!(
                            "invalid sort_desc: {val:?}"
                        )));
                    }
                };
            }
            _ => {
                // Ignore unknown keys for forward compatibility.
            }
        }
    }

    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Checks deterministic full and minimal permalink round-trips.
    #[test]
    fn hash_roundtrip_full_and_min() {
        let full = ViewPermalink {
            project: Some("demo".to_string()),
            tab: Some("grid".to_string()),
            facet_col: Some(2),
            sort_col: Some(1),
            sort_desc: true,
            page: 4,
            persona: Some("analyst".to_string()),
            mode: Some("guided".to_string()),
        };
        let encoded = encode_view_hash(&full);
        assert!(encoded.starts_with("#facet_col=2&mode=guided&"));
        assert_eq!(decode_view_hash(&encoded).unwrap(), full);

        let min = ViewPermalink::default();
        assert_eq!(encode_view_hash(&min), "#");
        assert_eq!(decode_view_hash("#").unwrap(), min);
        assert_eq!(decode_view_hash("").unwrap(), min);
    }

    // Verifies UTF-8 and delimiter percent-encoding round-trip.
    #[test]
    fn hash_percent_esc_utf8() {
        let st = ViewPermalink {
            project: Some("café & tea=1".to_string()),
            ..ViewPermalink::default()
        };
        let enc = encode_view_hash(&st);
        assert!(enc.contains("%C3%A9"));
        assert!(enc.contains("%26"));
        assert!(enc.contains("%3D"));
        assert_eq!(decode_view_hash(&enc).unwrap(), st);
    }

    // Rejects oversize hashes, broken escapes, and invalid numbers.
    #[test]
    fn hash_rejects_oversize_and_bad() {
        let huge = format!("#project={}", "a".repeat(MAX_HASH_BYTES + 10));
        assert!(decode_view_hash(&huge).is_err());
        assert!(decode_view_hash("#project=%2").is_err());
        assert!(decode_view_hash("#project=%ZZ").is_err());
        assert!(decode_view_hash("#page=abc").is_err());
        assert!(decode_view_hash("#sort_desc=maybe").is_err());
        assert!(decode_view_hash("#no_equals").is_err());
    }

    // Ignores unrecognized keys for forward compatibility.
    #[test]
    fn hash_ignores_unknown_keys() {
        let parsed = decode_view_hash("#future_flag=1&project=ok&unknown=val").unwrap();
        assert_eq!(parsed.project.as_deref(), Some("ok"));
        assert_eq!(parsed.page, 0);
    }
}
