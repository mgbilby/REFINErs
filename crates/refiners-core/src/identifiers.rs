//! Pure-Rust offline identifier validators/normalizers and affiliation splitter.
//!
//! Zero external dependencies, zero `unsafe`, and `wasm32`-clean.
//! Covers bibliographic IDs (DOI, ISBN-10/13, ISSN), institutional IDs
//! (ISNI, ROR, LEI) plus heuristic affiliation parsing, and employee/HR
//! primitives (basic email validation and E.164 phone normalization).

/// Strips a matching ASCII case-insensitive prefix from `s`.
fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        return Some(&s[prefix.len()..]);
    }
    None
}

fn strip_any_prefix_ignore_ascii_case<'a>(s: &'a str, prefixes: &[&str]) -> &'a str {
    for prefix in prefixes {
        if let Some(rest) = strip_prefix_ignore_ascii_case(s, prefix) {
            return rest;
        }
    }
    s
}

/// Removes ASCII spaces and hyphens from `s`.
fn strip_spaces_and_hyphens(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch != ' ' && ch != '-' {
            out.push(ch);
        }
    }
    out
}

// ----- Bibliographic identifiers ------------------------------------------

/// Normalizes and validates a DOI, returning the lowercased bare
/// `10.<>=4 digits>[.<digits>]*/<suffix>` form.
///
/// Strips `https://doi.org/`, `http://doi.org/`, `https://dx.doi.org/`,
/// `http://dx.doi.org/`, and `doi:` prefixes (case-insensitively).
pub fn normalize_doi(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let stripped = strip_any_prefix_ignore_ascii_case(
        trimmed,
        &[
            "https://dx.doi.org/",
            "http://dx.doi.org/",
            "https://doi.org/",
            "http://doi.org/",
            "doi:",
        ],
    )
    .trim();

    let after_ten = stripped.strip_prefix("10.")?;
    let (registrant, suffix) = after_ten.split_once('/')?;
    if suffix.is_empty() || suffix.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
        return None;
    }

    let mut segs = registrant.split('.');
    let first = segs.next()?;
    if first.len() < 4 || !first.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    for seg in segs {
        if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }

    Some(stripped.to_ascii_lowercase())
}

/// Returns `true` when `input` is a syntactically valid DOI (with or without
/// a `doi:` / `doi.org` prefix).
pub fn is_valid_doi(input: &str) -> bool {
    normalize_doi(input).is_some()
}

/// Validates and normalizes an ISBN-10 (MOD 11, incl. `X`) or ISBN-13
/// (EAN-13 MOD 10), stripping ASCII spaces and hyphens.
pub fn normalize_isbn(input: &str) -> Option<String> {
    let compact = strip_spaces_and_hyphens(input.trim());
    match compact.len() {
        10 => {
            let bytes = compact.as_bytes();
            let mut sum = 0u32;
            for (i, &b) in bytes.iter().enumerate() {
                let digit = if i == 9 && matches!(b, b'X' | b'x') {
                    10
                } else if b.is_ascii_digit() {
                    u32::from(b - b'0')
                } else {
                    return None;
                };
                sum += digit * (10 - i as u32);
            }
            if sum.is_multiple_of(11) {
                Some(compact.to_ascii_uppercase())
            } else {
                None
            }
        }
        13 => {
            let bytes = compact.as_bytes();
            if !bytes.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let sum: u32 = bytes
                .iter()
                .enumerate()
                .map(|(i, &b)| u32::from(b - b'0') * if i.is_multiple_of(2) { 1 } else { 3 })
                .sum();
            if sum.is_multiple_of(10) {
                Some(compact)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Returns `true` when `input` is a valid ISBN-10 or ISBN-13.
pub fn is_valid_isbn(input: &str) -> bool {
    normalize_isbn(input).is_some()
}

/// Converts a valid ISBN-10 to its canonical ISBN-13 (`978` prefix +
/// recomputed EAN-13 check digit). Returns `None` for invalid input or
/// inputs that are already ISBN-13.
pub fn isbn10_to_isbn13(input: &str) -> Option<String> {
    let norm = normalize_isbn(input)?;
    if norm.len() != 10 {
        return None;
    }
    let body = format!("978{}", &norm[..9]);
    let sum: u32 = body
        .bytes()
        .enumerate()
        .map(|(i, b)| u32::from(b - b'0') * if i.is_multiple_of(2) { 1 } else { 3 })
        .sum();
    let check = (10 - (sum % 10)) % 10;
    Some(format!("{body}{check}"))
}

/// Validates and normalizes an ISSN (MOD 11, incl. `X`), returning the
/// canonical `XXXX-XXXX` form.
pub fn normalize_issn(input: &str) -> Option<String> {
    let compact = strip_spaces_and_hyphens(input.trim());
    if compact.len() != 8 {
        return None;
    }
    let bytes = compact.as_bytes();
    let mut sum = 0u32;
    for (i, &b) in bytes.iter().enumerate() {
        let digit = if i == 7 && matches!(b, b'X' | b'x') {
            10
        } else if b.is_ascii_digit() {
            u32::from(b - b'0')
        } else {
            return None;
        };
        sum += digit * (8 - i as u32);
    }
    if !sum.is_multiple_of(11) {
        return None;
    }
    let upper = compact.to_ascii_uppercase();
    Some(format!("{}-{}", &upper[..4], &upper[4..]))
}

/// Returns `true` when `input` is a valid ISSN.
pub fn is_valid_issn(input: &str) -> bool {
    normalize_issn(input).is_some()
}

// ----- Institutional affiliation identifiers ------------------------------

/// Validates and normalizes an ISNI (ISO 7064 MOD 11-2 check digit).
///
/// Strips `isni.org` / `isni:` prefixes, spaces, and hyphens, returning
/// the canonical `"XXXX XXXX XXXX XXXX"` form (uppercase `X`).
pub fn normalize_isni(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let stripped = strip_any_prefix_ignore_ascii_case(
        trimmed,
        &[
            "https://www.isni.org/isni/",
            "http://www.isni.org/isni/",
            "https://isni.org/isni/",
            "http://isni.org/isni/",
            "isni:",
        ],
    );
    let compact = strip_spaces_and_hyphens(stripped.trim());
    if compact.len() != 16 {
        return None;
    }
    let bytes = compact.as_bytes();
    let mut total = 0u32;
    for &b in &bytes[..15] {
        if !b.is_ascii_digit() {
            return None;
        }
        total = (total + u32::from(b - b'0')) * 2;
    }
    let remainder = total % 11;
    let check = (12 - remainder) % 11;
    let expected = if check == 10 { b'X' } else { b'0' + check as u8 };
    if bytes[15].to_ascii_uppercase() != expected {
        return None;
    }
    let upper = compact.to_ascii_uppercase();
    Some(format!(
        "{} {} {} {}",
        &upper[0..4],
        &upper[4..8],
        &upper[8..12],
        &upper[12..16]
    ))
}

/// Returns `true` when `input` is a valid ISNI.
pub fn is_valid_isni(input: &str) -> bool {
    normalize_isni(input).is_some()
}

/// Validates and normalizes a ROR identifier (Crockford-style Base32
/// `0[a-hj-km-np-tv-z0-9]{6}[0-9]{2}` with ISO 7064 MOD 97-10 check digits).
///
/// Strips `https://ror.org/`, `http://ror.org/`, and `ror:` prefixes and
/// returns the lowercased 9-character bare ID (e.g. `"05dxps055"`).
pub fn normalize_ror(input: &str) -> Option<String> {
    const ROR_ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
    let trimmed = input.trim();
    let stripped = strip_any_prefix_ignore_ascii_case(
        trimmed,
        &["https://ror.org/", "http://ror.org/", "ror:"],
    )
    .trim()
    .to_ascii_lowercase();
    let bytes = stripped.as_bytes();
    if bytes.len() != 9 || bytes[0] != b'0' {
        return None;
    }
    if !bytes[7].is_ascii_digit() || !bytes[8].is_ascii_digit() {
        return None;
    }

    let mut value = 0u64;
    for &b in &bytes[..7] {
        let pos = ROR_ALPHABET.iter().position(|&c| c == b)? as u64;
        value = value.checked_mul(32)?.checked_add(pos)?;
    }
    let expected = 98 - ((value * 100) % 97);
    let actual = u64::from(bytes[7] - b'0') * 10 + u64::from(bytes[8] - b'0');
    if actual != expected {
        return None;
    }
    Some(stripped)
}

/// Returns `true` when `input` is a valid ROR identifier.
pub fn is_valid_ror(input: &str) -> bool {
    normalize_ror(input).is_some()
}

/// Validates and normalizes a Legal Entity Identifier (ISO 17442:
/// 20 uppercase ASCII alphanumeric characters, MOD 97-10 remainder == 1).
pub fn normalize_lei(input: &str) -> Option<String> {
    let compact = strip_spaces_and_hyphens(input.trim()).to_ascii_uppercase();
    let bytes = compact.as_bytes();
    if bytes.len() != 20 {
        return None;
    }
    if !bytes[18].is_ascii_digit() || !bytes[19].is_ascii_digit() {
        return None;
    }
    let mut rem = 0u32;
    for &b in bytes {
        if b.is_ascii_digit() {
            rem = (rem * 10 + u32::from(b - b'0')) % 97;
        } else if b.is_ascii_uppercase() {
            let v = u32::from(b - b'A') + 10;
            rem = (rem * 100 + v) % 97;
        } else {
            return None;
        }
    }
    if rem == 1 {
        Some(compact)
    } else {
        None
    }
}

/// Returns `true` when `input` is a valid ISO 17442 LEI.
pub fn is_valid_lei(input: &str) -> bool {
    normalize_lei(input).is_some()
}

/// Result of [`parse_affiliation`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedAffiliation {
    pub department: Option<String>,
    pub institution: Option<String>,
    pub city: Option<String>,
    pub postcode: Option<String>,
    pub country: Option<String>,
    /// Original input preserved verbatim.
    pub raw: String,
}

fn is_department_segment(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    [
        "department",
        "dept",
        "faculty",
        "division",
        "laboratory",
        "lab ",
        "center for",
        "centre for",
        "school of",
        "institute of",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn is_institution_segment(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    [
        "university",
        "univ.",
        "college",
        "institute",
        "hospital",
        "foundation",
        "academy",
        "museum",
        "library",
        "polytechnic",
        "school",
        "cnrs",
        "eth ",
        "mit",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn looks_like_postcode(s: &str) -> bool {
    let t = s.trim();
    (3..=12).contains(&t.len())
        && t.bytes().any(|b| b.is_ascii_digit())
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-'))
}

fn extract_trailing_postcode(segment: &str) -> (Option<String>, Option<String>) {
    let trimmed = segment.trim();
    if looks_like_postcode(trimmed) {
        return (None, Some(trimmed.to_string()));
    }
    if let Some((head, tail)) = trimmed.rsplit_once(' ') {
        if looks_like_postcode(tail) && !head.trim().is_empty() {
            return (Some(head.trim().to_string()), Some(tail.trim().to_string()));
        }
    }
    (Some(trimmed.to_string()), None)
}

/// Deterministically splits a comma/semicolon-separated affiliation string
/// into heuristic components while preserving `raw` verbatim.
pub fn parse_affiliation(input: &str) -> ParsedAffiliation {
    let mut parsed = ParsedAffiliation {
        department: None,
        institution: None,
        city: None,
        postcode: None,
        country: None,
        raw: input.to_string(),
    };

    let mut parts: Vec<&str> = input
        .split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return parsed;
    }

    // Pop trailing country when at least two segments exist and it does not
    // look like a postcode, department, or institution.
    if parts.len() >= 2 {
        let last = parts[parts.len() - 1];
        if !looks_like_postcode(last) && !is_department_segment(last) && !is_institution_segment(last)
        {
            parsed.country = Some(parts.pop().expect("non-empty").to_string());
        }
    }

    // Assign department / institution / city / postcode from remaining segments.
    for seg in parts {
        if parsed.department.is_none() && is_department_segment(seg) {
            parsed.department = Some(seg.to_string());
            continue;
        }
        if parsed.institution.is_none() && is_institution_segment(seg) {
            parsed.institution = Some(seg.to_string());
            continue;
        }
        if parsed.postcode.is_none() && looks_like_postcode(seg) {
            parsed.postcode = Some(seg.to_string());
            continue;
        }
        let (rest, pc) = extract_trailing_postcode(seg);
        if parsed.postcode.is_none() {
            if let Some(code) = pc {
                parsed.postcode = Some(code);
            }
        }
        if let Some(text) = rest {
            if parsed.institution.is_none() {
                parsed.institution = Some(text);
            } else if parsed.city.is_none() {
                parsed.city = Some(text);
            }
        }
    }

    parsed
}

// ----- Employee / HR primitives -------------------------------------------

/// Basic RFC-inspired email syntax check:
/// - Total length `<= 254` bytes, no ASCII whitespace or control chars
/// - Exactly one `@`
/// - Non-empty local part (`<= 64` bytes, no leading/trailing `.` or `..`)
/// - Domain contains `.`, labels `1..=63` ASCII alphanumeric/hyphen chars
///   (no leading/trailing `-`), and TLD has `>= 2` ASCII alphabetic chars.
pub fn is_valid_email_basic(input: &str) -> bool {
    if input.is_empty() || input.len() > 254 {
        return false;
    }
    if input
        .bytes()
        .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return false;
    }
    let Some((local, domain)) = input.split_once('@') else {
        return false;
    };
    if domain.contains('@') || local.is_empty() || local.len() > 64 {
        return false;
    }
    if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return false;
    }
    if !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
    {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return false;
        }
    }
    let tld = labels[labels.len() - 1];
    tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic())
}

/// Normalizes an international phone number to E.164 (`+[1-9][0-9]{6,14}`).
///
/// Strips spaces, hyphens, parentheses, and dots, and converts a leading
/// `00` international dialing prefix to `+`.
pub fn normalize_e164_phone(input: &str) -> Option<String> {
    let mut compact = String::with_capacity(input.len());
    for ch in input.trim().chars() {
        if matches!(ch, ' ' | '-' | '(' | ')' | '.') {
            continue;
        }
        compact.push(ch);
    }
    let normalized = if let Some(rest) = compact.strip_prefix("00") {
        format!("+{rest}")
    } else {
        compact
    };
    let rest = normalized.strip_prefix('+')?;
    if !(7..=15).contains(&rest.len()) {
        return None;
    }
    let bytes = rest.as_bytes();
    if !matches!(bytes[0], b'1'..=b'9') || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doi_normalization_and_validation() {
        assert_eq!(
            normalize_doi("https://doi.org/10.1038/Nature12345"),
            Some("10.1038/nature12345".to_string())
        );
        assert_eq!(
            normalize_doi("http://dx.doi.org/10.1000/182"),
            Some("10.1000/182".to_string())
        );
        assert_eq!(
            normalize_doi("DOI:10.5555/12345678"),
            Some("10.5555/12345678".to_string())
        );
        assert!(is_valid_doi("10.1000.12/abc"));
        assert!(!is_valid_doi("10.123/abc"));
        assert!(!is_valid_doi("10.1000/"));
        assert!(!is_valid_doi("10.1000/has space"));
        assert!(!is_valid_doi("not-a-doi"));
    }

    #[test]
    fn isbn_validation_and_conversion() {
        assert_eq!(
            normalize_isbn("0-306-40615-2"),
            Some("0306406152".to_string())
        );
        assert_eq!(
            normalize_isbn("0-8044-2957-x"),
            Some("080442957X".to_string())
        );
        assert_eq!(
            normalize_isbn("978-0-306-40615-7"),
            Some("9780306406157".to_string())
        );
        assert!(!is_valid_isbn("0-306-40615-3"));
        assert!(!is_valid_isbn("978-0-306-40615-8"));
        assert_eq!(
            isbn10_to_isbn13("0-306-40615-2"),
            Some("9780306406157".to_string())
        );
        assert_eq!(
            isbn10_to_isbn13("0-8044-2957-X"),
            Some("9780804429573".to_string())
        );
        assert_eq!(isbn10_to_isbn13("9780306406157"), None);
    }

    #[test]
    fn issn_validation_incl_x() {
        assert_eq!(normalize_issn("0317-8471"), Some("0317-8471".to_string()));
        assert_eq!(normalize_issn("2434 561x"), Some("2434-561X".to_string()));
        assert!(!is_valid_issn("0317-8472"));
        assert!(!is_valid_issn("0317-847"));
    }

    #[test]
    fn isni_ror_and_lei_validation() {
        assert_eq!(
            normalize_isni("https://isni.org/isni/0000000121032683"),
            Some("0000 0001 2103 2683".to_string())
        );
        assert_eq!(
            normalize_isni("0000-0001-2146-438x"),
            Some("0000 0001 2146 438X".to_string())
        );
        assert!(!is_valid_isni("0000 0001 2103 2684"));

        assert_eq!(
            normalize_ror("https://ror.org/05dxps055"),
            Some("05dxps055".to_string())
        );
        assert!(is_valid_ror("03yrm5c26"));
        assert!(is_valid_ror("042nb2s44"));
        assert!(!is_valid_ror("05dxps056"));
        assert!(!is_valid_ror("15dxps055"));

        assert_eq!(
            normalize_lei("5493006mhb84dd0zwv18"),
            Some("5493006MHB84DD0ZWV18".to_string())
        );
        assert!(is_valid_lei("HWUPKR0MPOU8FGXBT394"));
        assert!(!is_valid_lei("5493006MHB84DD0ZWV19"));
    }

    // parse affiliation splits components and preserves raw
    #[test]
    fn parse_affiliation_splits_components_keep() {
        let raw = "Department of Computer Science, Harvard University, Cambridge 02138, USA";
        let parsed = parse_affiliation(raw);
        assert_eq!(parsed.raw, raw);
        assert_eq!(
            parsed.department.as_deref(),
            Some("Department of Computer Science")
        );
        assert_eq!(parsed.institution.as_deref(), Some("Harvard University"));
        assert_eq!(parsed.city.as_deref(), Some("Cambridge"));
        assert_eq!(parsed.postcode.as_deref(), Some("02138"));
        assert_eq!(parsed.country.as_deref(), Some("USA"));
    }

    #[test]
    fn email_and_e164_phone_edge_cases() {
        assert!(is_valid_email_basic("alice.smith+tag@example.org"));
        assert!(!is_valid_email_basic(""));
        assert!(!is_valid_email_basic("alice@localhost"));
        assert!(!is_valid_email_basic("alice@@example.org"));
        assert!(!is_valid_email_basic(".alice@example.org"));
        assert!(!is_valid_email_basic("alice@example.123"));
        assert!(!is_valid_email_basic("alice smith@example.org"));
        assert!(!is_valid_email_basic("alice@-example.org"));

        assert_eq!(
            normalize_e164_phone("+1 (415) 555-0199"),
            Some("+14155550199".to_string())
        );
        assert_eq!(
            normalize_e164_phone("00 44 20.7946.0958"),
            Some("+442079460958".to_string())
        );
        assert_eq!(normalize_e164_phone("+0123456789"), None);
        assert_eq!(normalize_e164_phone("415-555-0199"), None);
        assert_eq!(normalize_e164_phone("+123456"), None);
        assert_eq!(normalize_e164_phone("+1234567890123456"), None);
    }
}
