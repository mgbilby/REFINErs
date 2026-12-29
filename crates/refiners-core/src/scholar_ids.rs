//! Pure-Rust, zero-new-dependency scholarly identifier validators/normalizers
//! and bounded OpenAlex inverted-index abstract reconstruction.
//!
//! Complements `identifiers.rs` (DOI/ISBN/ISSN/ISNI/ROR/LEI),
//! `media_archive.rs` (OpenAlex IDs), and `orcid.rs` (ORCID).
//! Zero `unsafe`, zero network calls, zero recursion, and `wasm32`-clean.

use serde_json::Value;

/// Maximum accepted token position when reconstructing an OpenAlex abstract.
pub const MAX_ABSTRACT_POS: usize = 20_000;

/// Returns `true` if `raw` matches `[oci:]<digits>-<digits>`.
pub fn is_valid_oci(raw: &str) -> bool {
    let s = raw.trim();
    let body = strip_prefix_ascii_ci(s, "oci:").unwrap_or(s);
    let Some((left, right)) = body.split_once('-') else {
        return false;
    };
    !left.is_empty()
        && !right.is_empty()
        && left.bytes().all(|b| b.is_ascii_digit())
        && right.bytes().all(|b| b.is_ascii_digit())
}

/// Returns `true` if `raw` matches `[omid:]<2-3 alpha>/<digits>`.
pub fn is_valid_omid(raw: &str) -> bool {
    let s = raw.trim();
    let body = strip_prefix_ascii_ci(s, "omid:").unwrap_or(s);
    let Some((prefix, digits)) = body.split_once('/') else {
        return false;
    };
    (2..=3).contains(&prefix.len())
        && prefix.bytes().all(|b| b.is_ascii_alphabetic())
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Normalizes a PubMed ID (stripping `pmid:` or PubMed URL prefixes and
/// leading zeros). Rejects empty, non-digit, zero, or >10-digit values.
pub fn normalize_pmid(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    for prefix in [
        "https://pubmed.ncbi.nlm.nih.gov/",
        "http://pubmed.ncbi.nlm.nih.gov/",
        "https://www.ncbi.nlm.nih.gov/pubmed/",
        "http://www.ncbi.nlm.nih.gov/pubmed/",
        "pmid:",
    ] {
        if let Some(rest) = strip_prefix_ascii_ci(s, prefix) {
            s = rest;
            break;
        }
    }
    let s = s.trim_end_matches('/').trim();
    if s.is_empty() || s.len() > 10 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let trimmed = s.trim_start_matches('0');
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_string())
}

/// Returns `true` if `raw` normalizes to a valid PubMed ID.
pub fn is_valid_pmid(raw: &str) -> bool {
    normalize_pmid(raw).is_some()
}

/// Normalizes an arXiv identifier in either modern (`YYMM.NNNN[N][vN]`) or
/// legacy (`cat/YYMMNNN[vN]`) form, stripping `arxiv:` prefixes, URL paths,
/// query/fragment suffixes, and trailing `.pdf`.
pub fn normalize_arxiv(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    for prefix in [
        "https://export.arxiv.org/abs/",
        "https://export.arxiv.org/pdf/",
        "http://export.arxiv.org/abs/",
        "https://arxiv.org/abs/",
        "http://arxiv.org/abs/",
        "https://arxiv.org/pdf/",
        "http://arxiv.org/pdf/",
        "arxiv:",
    ] {
        if let Some(rest) = strip_prefix_ascii_ci(s, prefix) {
            s = rest;
            break;
        }
    }
    if let Some((before, _)) = s.split_once('?') {
        s = before;
    }
    if let Some((before, _)) = s.split_once('#') {
        s = before;
    }
    if s.len() >= 4 && s[s.len() - 4..].eq_ignore_ascii_case(".pdf") {
        s = &s[..s.len() - 4];
    }
    let s = s.trim();
    if s.is_empty() {
        return None;
    }

    // Split optional trailing version suffix `vN` (or `VN`).
    let (core, version) = split_arxiv_version(s)?;

    let normalized_core = if let Some((cat, id)) = core.split_once('/') {
        if id.contains('/') || !is_valid_arxiv_cat(cat) || !is_valid_legacy_arxiv_num(id) {
            return None;
        }
        format!("{}/{id}", cat.to_ascii_lowercase())
    } else if is_valid_modern_arxiv_num(core) {
        core.to_string()
    } else {
        return None;
    };

    match version {
        Some(v) => Some(format!("{normalized_core}v{v}")),
        None => Some(normalized_core),
    }
}

/// Reconstructs plain text from an OpenAlex `abstract_inverted_index` JSON
/// object (`{"word": [pos, ...], ...}`), enforcing [`MAX_ABSTRACT_POS`].
/// Uses the existing `serde_json` dependency in `refiners-core`.
pub fn reconstruct_openalex_abstract(inv_idx_json: &str) -> Option<String> {
    let val: Value = serde_json::from_str(inv_idx_json).ok()?;
    let obj = val.as_object()?;
    if obj.is_empty() {
        return None;
    }

    let mut pairs: Vec<(usize, &str)> = Vec::new();
    let mut max_pos = 0usize;
    for (token, positions) in obj {
        let arr = positions.as_array()?;
        for p in arr {
            let pos = p.as_u64()? as usize;
            if pos > MAX_ABSTRACT_POS {
                return None;
            }
            if pos > max_pos {
                max_pos = pos;
            }
            pairs.push((pos, token.as_str()));
            if pairs.len() > MAX_ABSTRACT_POS + 1 {
                return None;
            }
        }
    }
    if pairs.is_empty() {
        return None;
    }

    let mut slots: Vec<Option<&str>> = vec![None; max_pos + 1];
    for (pos, tok) in pairs {
        slots[pos] = Some(tok);
    }

    let mut out = String::new();
    for tok in slots.into_iter().flatten() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(tok);
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn strip_prefix_ascii_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn split_arxiv_version(s: &str) -> Option<(&str, Option<&str>)> {
    if let Some(pos) = s.rfind(['v', 'V']) {
        let after = &s[pos + 1..];
        let before = &s[..pos];
        // Only treat `v<digits>` after a numeric core as a version tag.
        if !after.is_empty()
            && after.bytes().all(|b| b.is_ascii_digit())
            && !before.is_empty()
            && before.as_bytes()[before.len() - 1].is_ascii_digit()
        {
            if after.bytes().all(|b| b == b'0') {
                return None;
            }
            return Some((before, Some(after)));
        }
    }
    Some((s, None))
}

fn is_valid_yymm(s: &str) -> bool {
    if s.len() != 4 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mm: u32 = match s[2..4].parse() {
        Ok(v) => v,
        Err(_) => return false,
    };
    (1..=12).contains(&mm)
}

fn is_valid_modern_arxiv_num(s: &str) -> bool {
    let Some((yymm, seq)) = s.split_once('.') else {
        return false;
    };
    is_valid_yymm(yymm)
        && (4..=5).contains(&seq.len())
        && seq.bytes().all(|b| b.is_ascii_digit())
}

fn is_valid_legacy_arxiv_num(s: &str) -> bool {
    s.len() == 7 && is_valid_yymm(&s[..4]) && s[4..].bytes().all(|b| b.is_ascii_digit())
}

fn is_valid_arxiv_cat(cat: &str) -> bool {
    if cat.is_empty() {
        return false;
    }
    let mut parts = cat.split('.');
    let archive = parts.next().unwrap_or("");
    if archive.is_empty()
        || !archive
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || b == b'-')
    {
        return false;
    }
    match (parts.next(), parts.next()) {
        (None, None) => true,
        (Some(sub), None) => {
            !sub.is_empty() && sub.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Validates OCI and OMID formats with and without prefixes.
    #[test]
    fn oci_omid_validation() {
        assert!(is_valid_oci("06101801781-06101801782"));
        assert!(is_valid_oci("oci:1234-5678"));
        assert!(!is_valid_oci("oci:1234-"));
        assert!(!is_valid_oci("1234-56-78"));

        assert!(is_valid_omid("br/06101801781"));
        assert!(is_valid_omid("OMID:ra/0610123"));
        assert!(!is_valid_omid("a/123"));
        assert!(!is_valid_omid("abcd/123"));
        assert!(!is_valid_omid("br/abc"));
    }

    // Checks PMID URL/prefix stripping and invalid rejection.
    #[test]
    fn pmid_norm_and_valid() {
        assert_eq!(normalize_pmid("PMID: 0031452104").as_deref(), Some("31452104"));
        assert_eq!(
            normalize_pmid("https://pubmed.ncbi.nlm.nih.gov/31452104/").as_deref(),
            Some("31452104")
        );
        assert!(is_valid_pmid("123456"));
        assert!(!is_valid_pmid("0"));
        assert!(!is_valid_pmid("12345678901"));
        assert!(!is_valid_pmid("abc"));
    }

    // Checks modern and legacy arXiv ID normalization and stripping.
    #[test]
    fn arxiv_modern_and_legacy() {
        assert_eq!(
            normalize_arxiv("https://arxiv.org/pdf/2301.12345V2.pdf").as_deref(),
            Some("2301.12345v2")
        );
        assert_eq!(
            normalize_arxiv("arXiv:1706.03762").as_deref(),
            Some("1706.03762")
        );
        assert_eq!(
            normalize_arxiv("HEP-TH/9901001v1").as_deref(),
            Some("hep-th/9901001v1")
        );
        assert_eq!(
            normalize_arxiv("https://arxiv.org/abs/cs.LG/0601001").as_deref(),
            Some("cs.lg/0601001")
        );
        assert_eq!(normalize_arxiv("2313.12345"), None);
        assert_eq!(normalize_arxiv("2301.12345v0"), None);
    }

    // Verifies OpenAlex inverted-index reconstruction and position cap.
    #[test]
    fn openalex_abstract_reconstruct() {
        let idx = r#"{"Hello":[0],"world":[1,3],"clean":[2]}"#;
        assert_eq!(
            reconstruct_openalex_abstract(idx).as_deref(),
            Some("Hello world clean world")
        );
        let too_big = format!(r#"{{"x":[{}]}}"#, MAX_ABSTRACT_POS + 1);
        assert_eq!(reconstruct_openalex_abstract(&too_big), None);
        assert_eq!(reconstruct_openalex_abstract("{}"), None);
    }
}
