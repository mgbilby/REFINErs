//! Pure-Rust EDTF Level 0/1 and messy historical/genealogical date parser
//! and normalizer.
//!
//! Zero `unsafe`, zero network calls, zero new dependencies, zero recursion,
//! and `wasm32`-clean.

use serde_json::{json, Value};

const MAX_EDTF_INPUT_BYTES: usize = 256;

/// Granularity of a parsed [`EdtfDate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdtfPrecision {
    Year,
    Month,
    Day,
    Decade,
    Century,
    Interval,
    Unknown,
}

impl EdtfPrecision {
    /// Returns the lowercase precision label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Year => "year",
            Self::Month => "month",
            Self::Day => "day",
            Self::Decade => "decade",
            Self::Century => "century",
            Self::Interval => "interval",
            Self::Unknown => "unknown",
        }
    }
}

/// Normalized representation of an EDTF Level 0/1 date or interval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EdtfDate {
    pub normalized: String,
    pub year_min: Option<i32>,
    pub year_max: Option<i32>,
    pub uncertain: bool,
    pub approximate: bool,
    pub open_start: bool,
    pub open_end: bool,
    pub precision: EdtfPrecision,
}

impl EdtfDate {
    /// Serializes this parsed date to JSON (no `serde` derive dep in core).
    pub fn to_json(&self) -> Value {
        json!({
            "normalized": self.normalized,
            "year_min": self.year_min,
            "year_max": self.year_max,
            "uncertain": self.uncertain,
            "approximate": self.approximate,
            "open_start": self.open_start,
            "open_end": self.open_end,
            "precision": self.precision.as_str(),
        })
    }
}

/// Parses an EDTF Level 0/1 expression or common historical/GEDCOM prose
/// date (e.g. `c. 1420`, `ca. 1850?`, `fl. 1420-1450`, `ABT 1850`, `BEF 1900`,
/// `AFT 1820`, `BET 1840 AND 1850`).
pub fn parse_edtf(raw: &str) -> Option<EdtfDate> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_EDTF_INPUT_BYTES {
        return None;
    }

    if let Some(d) = parse_prose_date(trimmed) {
        return Some(d);
    }

    if let Some((left, right)) = trimmed.split_once('/') {
        // Reject multiple slashes.
        if right.contains('/') {
            return None;
        }
        return parse_interval(left.trim(), right.trim());
    }

    parse_single(trimmed)
}

/// Returns the canonical EDTF string if `raw` parses cleanly.
pub fn normalize_edtf(raw: &str) -> Option<String> {
    parse_edtf(raw).map(|d| d.normalized)
}

/// Returns `(year_min, year_max)` when both bounds are known.
pub fn edtf_year_span(raw: &str) -> Option<(i32, i32)> {
    let d = parse_edtf(raw)?;
    Some((d.year_min?, d.year_max?))
}

/// Returns `true` if `raw` is accepted by [`parse_edtf`].
pub fn is_valid_edtf(raw: &str) -> bool {
    parse_edtf(raw).is_some()
}

fn parse_prose_date(s: &str) -> Option<EdtfDate> {
    let upper = s.to_ascii_uppercase();

    // GEDCOM: BET <start> AND <end>
    if let Some(rest) = strip_prefix_ci(s, &upper, "BET ") {
        let rest_upper = rest.to_ascii_uppercase();
        let pos = rest_upper.find(" AND ")?;
        let left = rest[..pos].trim();
        let right = rest[pos + 5..].trim();
        return parse_interval(left, right);
    }

    // GEDCOM: BEF <date> -> ../<date>
    if let Some(rest) = strip_prefix_ci(s, &upper, "BEF ") {
        return parse_interval("..", rest.trim());
    }

    // GEDCOM: AFT <date> -> <date>/..
    if let Some(rest) = strip_prefix_ci(s, &upper, "AFT ") {
        return parse_interval(rest.trim(), "..");
    }

    // GEDCOM: ABT <date> -> <date>~
    if let Some(rest) = strip_prefix_ci(s, &upper, "ABT ") {
        let mut d = parse_single(rest.trim())?;
        d.approximate = true;
        d.normalized = apply_qualifiers(strip_qualifiers_ref(&d.normalized), d.uncertain, true);
        return Some(d);
    }

    // Historical: fl. 1420-1450 or fl. 1420
    for prefix in ["FL. ", "FL "] {
        if let Some(rest) = strip_prefix_ci(s, &upper, prefix) {
            let body = rest.trim();
            if let Some((l, r)) = split_year_dash(body) {
                return parse_interval(l.trim(), r.trim());
            }
            let mut d = parse_single(body)?;
            d.approximate = true;
            d.normalized = apply_qualifiers(strip_qualifiers_ref(&d.normalized), d.uncertain, true);
            return Some(d);
        }
    }

    // Historical: circa / ca. / c.
    for prefix in ["CIRCA ", "CA. ", "CA ", "C. ", "C "] {
        if let Some(rest) = strip_prefix_ci(s, &upper, prefix) {
            let mut d = parse_single(rest.trim())?;
            d.approximate = true;
            d.normalized = apply_qualifiers(strip_qualifiers_ref(&d.normalized), d.uncertain, true);
            return Some(d);
        }
    }

    None
}

fn strip_prefix_ci<'a>(orig: &'a str, upper: &str, prefix_upper: &str) -> Option<&'a str> {
    if upper.starts_with(prefix_upper) {
        orig.get(prefix_upper.len()..)
    } else {
        None
    }
}

fn split_year_dash(s: &str) -> Option<(&str, &str)> {
    // Support ASCII hyphen and Unicode en-dash between positive/masked years.
    if let Some((l, r)) = s.split_once('\u{2013}') {
        return Some((l, r));
    }
    let bytes = s.as_bytes();
    for i in 1..bytes.len() {
        if bytes[i] == b'-' && i + 1 < bytes.len() {
            let left = &s[..i];
            let right = &s[i + 1..];
            // Only split if right side looks like a 4-char year (not a 2-digit month).
            let r_core = strip_qualifiers_ref(right.trim());
            if r_core.len() >= 4 {
                return Some((left, right));
            }
        }
    }
    None
}

fn parse_interval(left: &str, right: &str) -> Option<EdtfDate> {
    let open_start = left == "..";
    let open_end = right == "..";
    if open_start && open_end {
        return None;
    }
    if left.is_empty() || right.is_empty() {
        return None;
    }

    let start_d = if open_start {
        None
    } else {
        Some(parse_single(left)?)
    };
    let end_d = if open_end {
        None
    } else {
        Some(parse_single(right)?)
    };

    if let (Some(a), Some(b)) = (&start_d, &end_d) {
        if let (Some(amin), Some(bmax)) = (a.year_min, b.year_max) {
            if amin > bmax {
                return None;
            }
        }
    }

    let l_norm = start_d
        .as_ref()
        .map_or("..", |d| d.normalized.as_str());
    let r_norm = end_d
        .as_ref()
        .map_or("..", |d| d.normalized.as_str());

    let year_min = start_d.as_ref().and_then(|d| d.year_min);
    let year_max = end_d.as_ref().and_then(|d| d.year_max);
    let uncertain = start_d.as_ref().is_some_and(|d| d.uncertain)
        || end_d.as_ref().is_some_and(|d| d.uncertain);
    let approximate = start_d.as_ref().is_some_and(|d| d.approximate)
        || end_d.as_ref().is_some_and(|d| d.approximate);

    Some(EdtfDate {
        normalized: format!("{l_norm}/{r_norm}"),
        year_min,
        year_max,
        uncertain,
        approximate,
        open_start,
        open_end,
        precision: EdtfPrecision::Interval,
    })
}

fn strip_qualifiers_ref(s: &str) -> &str {
    s.trim_end_matches(['?', '~', '%'])
}

fn apply_qualifiers(core: &str, uncertain: bool, approximate: bool) -> String {
    match (uncertain, approximate) {
        (true, true) => format!("{core}%"),
        (true, false) => format!("{core}?"),
        (false, true) => format!("{core}~"),
        (false, false) => core.to_string(),
    }
}

fn parse_single(raw: &str) -> Option<EdtfDate> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }

    // Parse trailing EDTF Level 1 qualifiers (`?`, `~`, `%`).
    let mut uncertain = false;
    let mut approximate = false;
    let mut end = s.len();
    while end > 0 {
        match s.as_bytes()[end - 1] {
            b'?' => {
                uncertain = true;
                end -= 1;
            }
            b'~' => {
                approximate = true;
                end -= 1;
            }
            b'%' => {
                uncertain = true;
                approximate = true;
                end -= 1;
            }
            _ => break,
        }
    }
    let body = &s[..end];
    if body.is_empty() {
        return None;
    }

    let (neg, rest) = if let Some(r) = body.strip_prefix('-') {
        (true, r)
    } else {
        (false, body)
    };

    let parts: Vec<&str> = rest.split('-').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }

    let year_tok = parts[0];
    if year_tok.len() != 4 {
        return None;
    }
    let year_upper = year_tok.to_ascii_uppercase();

    // Validate digits followed only by trailing 'X' mask characters.
    let mut seen_x = false;
    let mut x_count = 0usize;
    for b in year_upper.bytes() {
        if b == b'X' {
            seen_x = true;
            x_count += 1;
        } else if b.is_ascii_digit() && !seen_x {
            continue;
        } else {
            return None;
        }
    }

    if x_count > 0 {
        if parts.len() > 1 {
            return None;
        }
        let (ymin, ymax, prec) = match x_count {
            4 => (None, None, EdtfPrecision::Unknown),
            3 => {
                let d = (year_upper.as_bytes()[0] - b'0') as i32;
                let lo = d * 1000;
                let hi = lo + 999;
                if neg {
                    (Some(-hi), Some(-lo), EdtfPrecision::Unknown)
                } else {
                    (Some(lo), Some(hi), EdtfPrecision::Unknown)
                }
            }
            2 => {
                let prefix = year_upper[..2].parse::<i32>().ok()?;
                let lo = prefix * 100;
                let hi = lo + 99;
                if neg {
                    (Some(-hi), Some(-lo), EdtfPrecision::Century)
                } else {
                    (Some(lo), Some(hi), EdtfPrecision::Century)
                }
            }
            1 => {
                let prefix = year_upper[..3].parse::<i32>().ok()?;
                let lo = prefix * 10;
                let hi = lo + 9;
                if neg {
                    (Some(-hi), Some(-lo), EdtfPrecision::Decade)
                } else {
                    (Some(lo), Some(hi), EdtfPrecision::Decade)
                }
            }
            _ => return None,
        };
        let core = if neg {
            format!("-{year_upper}")
        } else {
            year_upper
        };
        return Some(EdtfDate {
            normalized: apply_qualifiers(&core, uncertain, approximate),
            year_min: ymin,
            year_max: ymax,
            uncertain,
            approximate,
            open_start: false,
            open_end: false,
            precision: prec,
        });
    }

    let abs_year = year_upper.parse::<i32>().ok()?;
    let signed_year = if neg { -abs_year } else { abs_year };
    let mut core = if neg {
        format!("-{abs_year:04}")
    } else {
        format!("{abs_year:04}")
    };
    let mut precision = EdtfPrecision::Year;

    if parts.len() >= 2 {
        let mon_upper = parts[1].to_ascii_uppercase();
        if mon_upper.len() != 2 {
            return None;
        }
        if mon_upper == "XX" {
            if parts.len() == 3 {
                return None;
            }
            core.push_str("-XX");
            precision = EdtfPrecision::Year;
        } else {
            let m = mon_upper.parse::<u32>().ok()?;
            if !(1..=12).contains(&m) {
                return None;
            }
            core.push_str(&format!("-{m:02}"));
            precision = EdtfPrecision::Month;

            if parts.len() == 3 {
                let day_upper = parts[2].to_ascii_uppercase();
                if day_upper.len() != 2 {
                    return None;
                }
                if day_upper == "XX" {
                    core.push_str("-XX");
                    precision = EdtfPrecision::Month;
                } else {
                    let d = day_upper.parse::<u32>().ok()?;
                    let max_d = days_in_month(signed_year, m);
                    if d < 1 || d > max_d {
                        return None;
                    }
                    core.push_str(&format!("-{d:02}"));
                    precision = EdtfPrecision::Day;
                }
            }
        }
    }

    Some(EdtfDate {
        normalized: apply_qualifiers(&core, uncertain, approximate),
        year_min: Some(signed_year),
        year_max: Some(signed_year),
        uncertain,
        approximate,
        open_start: false,
        open_end: false,
        precision,
    })
}

fn is_leap_year(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(y) => 29,
        2 => 28,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Checks basic ISO dates, BCE years, and invalid day rejection.
    #[test]
    fn edtf_basic_and_bce_dates() {
        let y = parse_edtf("1984").unwrap();
        assert_eq!(y.normalized, "1984");
        assert_eq!(y.precision, EdtfPrecision::Year);
        assert_eq!(edtf_year_span("-0044-03-15"), Some((-44, -44)));
        assert_eq!(normalize_edtf("-0044-03-15").as_deref(), Some("-0044-03-15"));
        assert!(is_valid_edtf("2024-02-29"));
        assert!(!is_valid_edtf("2023-02-29"));
        assert!(!is_valid_edtf("2023-13-01"));
    }

    // Checks X masks for decade/century/unknown and ?, ~, % flags.
    #[test]
    fn edtf_x_masks_and_qualifiers() {
        let dec = parse_edtf("198x~").unwrap();
        assert_eq!(dec.normalized, "198X~");
        assert_eq!(dec.precision, EdtfPrecision::Decade);
        assert_eq!((dec.year_min, dec.year_max), (Some(1980), Some(1989)));
        assert!(dec.approximate && !dec.uncertain);

        let cen = parse_edtf("19XX%").unwrap();
        assert_eq!(cen.normalized, "19XX%");
        assert_eq!(cen.precision, EdtfPrecision::Century);
        assert_eq!((cen.year_min, cen.year_max), (Some(1900), Some(1999)));
        assert!(cen.uncertain && cen.approximate);

        let unk = parse_edtf("XXXX").unwrap();
        assert_eq!(unk.precision, EdtfPrecision::Unknown);
        assert_eq!(edtf_year_span("XXXX"), None);
        assert!(!is_valid_edtf("1X80"));
    }

    // Checks bounded and open-ended EDTF intervals.
    #[test]
    fn edtf_intervals_and_open_ends() {
        let iv = parse_edtf("1964/1984").unwrap();
        assert_eq!(iv.precision, EdtfPrecision::Interval);
        assert_eq!(edtf_year_span("1964/1984"), Some((1964, 1984)));

        let os = parse_edtf("../1900").unwrap();
        assert!(os.open_start && !os.open_end);
        assert_eq!((os.year_min, os.year_max), (None, Some(1900)));

        let oe = parse_edtf("1820/..").unwrap();
        assert!(!oe.open_start && oe.open_end);
        assert_eq!((oe.year_min, oe.year_max), (Some(1820), None));

        assert!(!is_valid_edtf("2000/1990"));
        assert!(!is_valid_edtf("../.."));
    }

    // Checks historical and GEDCOM prose date normalization.
    #[test]
    fn edtf_prose_and_gedcom_forms() {
        assert_eq!(normalize_edtf("c. 1420").as_deref(), Some("1420~"));
        assert_eq!(normalize_edtf("ca. 1850?").as_deref(), Some("1850%"));
        assert_eq!(normalize_edtf("fl. 1420-1450").as_deref(), Some("1420/1450"));
        assert_eq!(normalize_edtf("ABT 1850").as_deref(), Some("1850~"));
        assert_eq!(normalize_edtf("BEF 1900").as_deref(), Some("../1900"));
        assert_eq!(normalize_edtf("AFT 1820").as_deref(), Some("1820/.."));
        assert_eq!(
            normalize_edtf("BET 1840 AND 1850").as_deref(),
            Some("1840/1850")
        );
    }
}
