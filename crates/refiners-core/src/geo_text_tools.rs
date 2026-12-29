//! Offline utility engines inspired by popular MIT/BSD OpenRefine extensions:
//! - Geo: Haversine distance, WKT centroid, and zero-dep GeoJSON export
//! - Free-text extraction: emails, URLs, DOIs, hex colors, `extract_host`
//! - Botany/taxonomy: binomial scientific name cleaner (`RBGKew`-style concept)
//! - Clinical format validators (syntax/check-digit only; zero code tables):
//!   ICD-10, LOINC, and NPI (Luhn with 80840 prefix)
//!
//! Zero external dependencies, zero `unsafe`, zero network calls, `wasm32`-clean.

use crate::identifiers::normalize_doi;
use crate::{CellValue, Grid, RefineError};
use serde_json::{json, Value};

const EARTH_RADIUS_KM: f64 = 6371.0088;

/// Great-circle Haversine distance in kilometers between two WGS84 points.
pub fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> Option<f64> {
    if !lat1.is_finite() || !lon1.is_finite() || !lat2.is_finite() || !lon2.is_finite() {
        return None;
    }
    if !(-90.0..=90.0).contains(&lat1)
        || !(-90.0..=90.0).contains(&lat2)
        || !(-180.0..=180.0).contains(&lon1)
        || !(-180.0..=180.0).contains(&lon2)
    {
        return None;
    }
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().min(1.0).asin();
    Some(EARTH_RADIUS_KM * c)
}

fn parse_lon_lat_pair(s: &str) -> Option<(f64, f64)> {
    let mut parts = s.split_whitespace();
    let x: f64 = parts.next()?.parse().ok()?;
    let y: f64 = parts.next()?.parse().ok()?;
    if x.is_finite() && y.is_finite() {
        Some((x, y))
    } else {
        None
    }
}

/// Computes a simple vertex-mean centroid `(lon, lat)` for WKT `POINT`,
/// `LINESTRING`, or outer-ring `POLYGON`.
pub fn wkt_centroid(raw: &str) -> Option<(f64, f64)> {
    let s = raw.trim();
    let upper = s.to_ascii_uppercase();
    let inner = s.split_once('(')?.1.trim();
    if upper.starts_with("POINT") {
        let body = inner.strip_suffix(')')?.trim();
        return parse_lon_lat_pair(body);
    }
    if upper.starts_with("LINESTRING") {
        let body = inner.strip_suffix(')')?;
        return avg_coords(body);
    }
    if upper.starts_with("POLYGON") {
        let outer = inner.strip_prefix('(')?.split(')').next()?;
        return avg_coords(outer);
    }
    None
}

fn avg_coords(coord_list: &str) -> Option<(f64, f64)> {
    let mut sx = 0.0;
    let mut sy = 0.0;
    let mut n = 0usize;
    for item in coord_list.split(',') {
        let (x, y) = parse_lon_lat_pair(item.trim())?;
        sx += x;
        sy += y;
        n += 1;
    }
    if n == 0 {
        None
    } else {
        Some((sx / n as f64, sy / n as f64))
    }
}

/// Exports a [`Grid`] to a GeoJSON `FeatureCollection` using `lat_col`/`lon_col`.
pub fn grid_to_geojson(
    grid: &Grid,
    lat_col: usize,
    lon_col: usize,
    prop_cols: &[usize],
) -> Result<String, RefineError> {
    let width = grid.column_model().len();
    if lat_col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: lat_col, len: width });
    }
    if lon_col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: lon_col, len: width });
    }
    let names = grid.column_model().names();
    let mut features = Vec::new();
    for row in grid.rows() {
        let lat = cell_f64(row.get(lat_col).map(|c| c.value()));
        let lon = cell_f64(row.get(lon_col).map(|c| c.value()));
        let (Some(lat), Some(lon)) = (lat, lon) else {
            continue;
        };
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            continue;
        }
        let mut props = serde_json::Map::new();
        for &pc in prop_cols {
            if let Some(name) = names.get(pc) {
                let v = match row.get(pc).map(|c| c.value()) {
                    Some(CellValue::String(s)) => Value::String(s.clone()),
                    Some(CellValue::Number(n)) if n.is_finite() => json!(n),
                    Some(CellValue::Boolean(b)) => Value::Bool(*b),
                    Some(CellValue::Date(s)) => Value::String(s.clone()),
                    _ => Value::Null,
                };
                props.insert(name.clone(), v);
            }
        }
        features.push(json!({
            "type": "Feature",
            "geometry": { "type": "Point", "coordinates": [lon, lat] },
            "properties": props,
        }));
    }
    let fc = json!({
        "type": "FeatureCollection",
        "features": features,
    });
    serde_json::to_string(&fc).map_err(|e| RefineError::CsvParse(format!("geojson error: {e}")))
}

fn cell_f64(val: Option<&CellValue>) -> Option<f64> {
    match val {
        Some(CellValue::Number(n)) if n.is_finite() => Some(*n),
        Some(CellValue::String(s)) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    }
}

/// Extracts the host (without scheme, path, query, or port) from an HTTP(S) URL.
pub fn extract_host(raw: &str) -> Option<String> {
    let s = raw.trim();
    let rest = s
        .as_bytes()
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case(b"https://"))
        .map(|_| &s[8..])
        .or_else(|| {
            s.as_bytes()
                .get(..7)
                .filter(|p| p.eq_ignore_ascii_case(b"http://"))
                .map(|_| &s[7..])
        })?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = if let Some(after) = host_port.strip_prefix('[') {
        after.split(']').next()?
    } else {
        host_port.split(':').next()?
    };
    let host = host.trim().to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// Extracts `#rgb` / `#rrggbb` / `#rrggbbaa` hex color tokens (lowercased).
pub fn extract_hex_colors(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i + 1;
            let end = bytes[start..]
                .iter()
                .take_while(|b| b.is_ascii_hexdigit())
                .count();
            let next_ok = bytes
                .get(start + end)
                .is_none_or(|b| !b.is_ascii_alphanumeric());
            if next_ok && matches!(end, 3 | 6 | 8) {
                let hex = text[start..start + end].to_ascii_lowercase();
                out.push(format!("#{hex}"));
                i = start + end;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Extracts basic email addresses from free text.
pub fn extract_emails(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in text.split_whitespace() {
        let cleaned = tok.trim_matches(|c: char| matches!(c, '<' | '>' | '(' | ')' | ',' | ';' | '"' | '\'' | '.'));
        if let Some((local, dom)) = cleaned.split_once('@') {
            if !local.is_empty()
                && !dom.is_empty()
                && !dom.contains('@')
                && dom.contains('.')
                && !dom.starts_with('.')
                && !dom.ends_with('.')
            {
                out.push(cleaned.to_string());
            }
        }
    }
    out
}

/// Extracts `http://` / `https://` URLs from free text.
pub fn extract_urls(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in text.split_whitespace() {
        let cleaned = tok.trim_matches(|c: char| {
            matches!(c, '<' | '>' | '(' | ')' | '[' | ']' | ',' | ';' | '"' | '\'' | '.')
        });
        let is_http = cleaned
            .as_bytes()
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
            || cleaned
                .as_bytes()
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"https://"));
        if is_http && extract_host(cleaned).is_some() {
            out.push(cleaned.to_string());
        }
    }
    out
}

/// Extracts normalized DOIs from free text using [`normalize_doi`].
pub fn extract_dois(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in text.split_whitespace() {
        let cleaned = tok
            .trim_matches(|c: char| matches!(c, '<' | '>' | '(' | ')' | '[' | ']' | ',' | ';' | '"' | '\''))
            .trim_end_matches('.');
        if let Some(doi) = normalize_doi(cleaned) {
            out.push(doi);
        }
    }
    out
}

/// Parsed botanical/zoological binomial scientific name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BinomialName {
    pub genus: String,
    pub species: String,
    pub rank: Option<String>,
    pub infraspecific: Option<String>,
    pub canonical: String,
    pub authorship: Option<String>,
}

/// Normalizes a scientific binomial/trinomial name (genus capitalized,
/// specific/infraspecific epithet lowercased, authorship separated).
pub fn parse_binomial_name(raw: &str) -> Option<BinomialName> {
    let toks: Vec<&str> = raw.split_whitespace().collect();
    if toks.len() < 2 {
        return None;
    }
    let g_raw = toks[0].trim_matches(|c: char| !c.is_alphabetic());
    let s_raw = toks[1].trim_matches(|c: char| !c.is_alphabetic());
    if g_raw.is_empty() || s_raw.is_empty() {
        return None;
    }
    let mut g_chars = g_raw.chars();
    let genus = format!(
        "{}{}",
        g_chars.next()?.to_uppercase(),
        g_chars.as_str().to_lowercase()
    );
    let species = s_raw.to_lowercase();
    let mut idx = 2usize;
    let mut rank = None;
    let mut infraspecific = None;
    if let Some(r_tok) = toks.get(idx) {
        let r_low = r_tok.trim_end_matches('.').to_ascii_lowercase();
        if matches!(r_low.as_str(), "subsp" | "ssp" | "var" | "f" | "forma") {
            if let Some(epi) = toks.get(idx + 1) {
                let epi_clean = epi.trim_matches(|c: char| !c.is_alphabetic()).to_lowercase();
                if !epi_clean.is_empty() {
                    rank = Some(format!("{r_low}."));
                    infraspecific = Some(epi_clean);
                    idx += 2;
                }
            }
        }
    }
    let canonical = match (&rank, &infraspecific) {
        (Some(r), Some(inf)) => format!("{genus} {species} {r} {inf}"),
        _ => format!("{genus} {species}"),
    };
    let authorship = (idx < toks.len()).then(|| toks[idx..].join(" "));
    Some(BinomialName {
        genus,
        species,
        rank,
        infraspecific,
        canonical,
        authorship,
    })
}

/// Validates ICD-10-CM/WHO code syntax (letter + 2 digits + optional `.` + 1–4 alnum).
/// Syntax check only — no copyrighted ICD descriptions bundled.
pub fn is_valid_icd10(raw: &str) -> bool {
    let s = raw.trim().to_ascii_uppercase();
    let b = s.as_bytes();
    if b.len() < 3 || b.len() > 8 {
        return false;
    }
    if !b[0].is_ascii_alphabetic() || !b[1].is_ascii_digit() || !b[2].is_ascii_digit() {
        return false;
    }
    if b.len() == 3 {
        return true;
    }
    if b[3] != b'.' || b.len() == 4 {
        return false;
    }
    b[4..].iter().all(|c| c.is_ascii_alphanumeric())
}

/// Validates LOINC code syntax and MOD-10 check digit (`digits-check`).
pub fn is_valid_loinc(raw: &str) -> bool {
    let s = raw.trim();
    let Some((num, chk)) = s.split_once('-') else {
        return false;
    };
    if num.is_empty() || num.len() > 7 || !num.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if chk.len() != 1 || !chk.as_bytes()[0].is_ascii_digit() {
        return false;
    }
    luhn_valid(num, (chk.as_bytes()[0] - b'0') as u32)
}

/// Validates US National Provider Identifier (10 digits, Luhn with `80840` prefix).
pub fn is_valid_npi(raw: &str) -> bool {
    let s = raw.trim();
    if s.len() != 10 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let body = format!("80840{}", &s[..9]);
    let chk = (s.as_bytes()[9] - b'0') as u32;
    luhn_valid(&body, chk)
}

fn luhn_valid(digits: &str, check: u32) -> bool {
    let mut sum = 0u32;
    for (idx, b) in digits.bytes().rev().enumerate() {
        let mut d = (b - b'0') as u32;
        if idx % 2 == 0 {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
    }
    (10 - (sum % 10)) % 10 == check
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cell, ColumnModel, Row};

    // Checks Haversine distance, WKT centroids, and GeoJSON export.
    #[test]
    fn geo_haversine_wkt_geojson() {
        let d = haversine_km(0.0, 0.0, 0.0, 1.0).unwrap();
        assert!((d - 111.195).abs() < 0.2);
        assert_eq!(wkt_centroid("POINT (-73.98 40.75)"), Some((-73.98, 40.75)));
        assert_eq!(
            wkt_centroid("POLYGON ((0 0, 2 0, 2 2, 0 2, 0 0))"),
            Some((0.8, 0.8))
        );
        let cols = ColumnModel::new(vec!["name".into(), "lat".into(), "lon".into()]).unwrap();
        let grid = Grid::with_rows(
            cols,
            vec![Row::new(vec![
                Cell::new(CellValue::string("Site A")),
                Cell::new(CellValue::Number(35.0)),
                Cell::new(CellValue::Number(-80.0)),
            ])],
        )
        .unwrap();
        let gj: Value =
            serde_json::from_str(&grid_to_geojson(&grid, 1, 2, &[0]).unwrap()).unwrap();
        assert_eq!(gj["type"], "FeatureCollection");
        assert_eq!(gj["features"][0]["geometry"]["coordinates"], json!([-80.0, 35.0]));
    }

    // Checks host, hex color, email, URL, and DOI free-text extraction.
    #[test]
    fn free_text_extractors() {
        assert_eq!(extract_host("https://Sub.Example.org:8443/a?b=1"), Some("sub.example.org".into()));
        assert_eq!(extract_hex_colors("fg #0AF bg #112233, not #12345"), vec!["#0af", "#112233"]);
        assert_eq!(extract_emails("Ping <ada@example.org>."), vec!["ada@example.org"]);
        assert_eq!(extract_urls("See (https://example.org/x)."), vec!["https://example.org/x"]);
        assert_eq!(extract_dois("Ref: https://doi.org/10.1000/XYZ123."), vec!["10.1000/xyz123"]);
    }

    // Checks taxonomy binomial cleaning and clinical syntax validators.
    #[test]
    fn binomial_and_clinical_checks() {
        let b = parse_binomial_name("quercus ALBA var. latiloba (L., 1753)").unwrap();
        assert_eq!(b.canonical, "Quercus alba var. latiloba");
        assert_eq!(b.authorship.as_deref(), Some("(L., 1753)"));

        assert!(is_valid_icd10("J45.909"));
        assert!(!is_valid_icd10("J45."));
        assert!(is_valid_loinc("2345-7"));
        assert!(!is_valid_loinc("2345-8"));
        assert!(is_valid_npi("1234567893"));
        assert!(!is_valid_npi("1234567894"));
    }
}
