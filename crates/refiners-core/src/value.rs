//! Cell values: the typed data stored in each cell of the grid.
//!
//! Mirrors OpenRefine's per-cell type system: string, number, boolean,
//! date (ISO-8601 UTC), plus OpenRefine-generated `error` and `null`.
//! `null`, empty string and whitespace-only string are three distinct
//! states; "blank" means null or empty string.

use crate::error::RefineError;
use std::fmt;

/// The value of a single cell.
#[derive(Clone, Debug, PartialEq)]
pub enum CellValue {
    /// OpenRefine `null`: distinct from an empty string.
    Null,
    /// A text value. May be empty or whitespace-only.
    String(String),
    /// A numeric value (IEEE-754 double, as on the JVM).
    Number(f64),
    /// A boolean value.
    Boolean(bool),
    /// A date-time stored as ISO-8601 UTC `YYYY-MM-DDTHH:MM:SSZ`,
    /// exactly as OpenRefine serializes dates.
    Date(String),
    /// An error produced by a failed transformation, storing the message.
    Error(String),
}

impl CellValue {
    pub fn string(s: impl Into<String>) -> Self {
        Self::String(s.into())
    }

    pub fn number(n: f64) -> Self {
        Self::Number(n)
    }

    pub fn boolean(b: bool) -> Self {
        Self::Boolean(b)
    }

    pub fn error(msg: impl Into<String>) -> Self {
        Self::Error(msg.into())
    }

    /// Builds a date cell from an ISO-8601 UTC string, validating the format.
    pub fn date(iso: &str) -> Result<Self, RefineError> {
        validate_iso8601_utc(iso)?;
        Ok(Self::Date(iso.to_string()))
    }

    #[inline]
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    #[inline]
    pub fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }

    /// OpenRefine "blank": null or empty string.
    /// A whitespace-only string is NOT blank.
    #[inline]
    pub fn is_blank(&self) -> bool {
        match self {
            Self::Null => true,
            Self::String(s) => s.is_empty(),
            _ => false,
        }
    }

    /// The OpenRefine type name of this value.
    #[inline]
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::String(_) => "string",
            Self::Number(_) => "number",
            Self::Boolean(_) => "boolean",
            Self::Date(_) => "date",
            Self::Error(_) => "error",
        }
    }

    /// The contained string, if this is a string value.
    #[inline]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }
}

impl fmt::Display for CellValue {
    /// Renders the value as OpenRefine would export it as text:
    /// null as an empty string, errors as their message.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => Ok(()),
            Self::String(s) => f.write_str(s),
            Self::Number(n) => write!(f, "{n}"),
            Self::Boolean(b) => write!(f, "{b}"),
            Self::Date(iso) => f.write_str(iso),
            Self::Error(msg) => f.write_str(msg),
        }
    }
}

/// Validates the strict ISO-8601 UTC form OpenRefine uses for dates:
/// `YYYY-MM-DDTHH:MM:SSZ` (exactly 20 characters).
pub(crate) fn validate_iso8601_utc(iso: &str) -> Result<(), RefineError> {
    fn invalid(iso: &str) -> RefineError {
        RefineError::InvalidDate(iso.to_string())
    }

    let b = iso.as_bytes();
    if b.len() != 20 {
        return Err(invalid(iso));
    }
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' || b[19] != b'Z'
    {
        return Err(invalid(iso));
    }
    let year = parse_uint(b, 0, 4).ok_or_else(|| invalid(iso))?;
    let month = parse_uint(b, 5, 2).ok_or_else(|| invalid(iso))?;
    let day = parse_uint(b, 8, 2).ok_or_else(|| invalid(iso))?;
    let hour = parse_uint(b, 11, 2).ok_or_else(|| invalid(iso))?;
    let minute = parse_uint(b, 14, 2).ok_or_else(|| invalid(iso))?;
    let second = parse_uint(b, 17, 2).ok_or_else(|| invalid(iso))?;

    if !(1..=12).contains(&month) {
        return Err(invalid(iso));
    }
    if day < 1 || day > days_in_month(year, month) {
        return Err(invalid(iso));
    }
    if hour > 23 || minute > 59 || second > 59 {
        return Err(invalid(iso));
    }
    Ok(())
}

fn parse_uint(b: &[u8], start: usize, len: usize) -> Option<u32> {
    let mut v: u32 = 0;
    for &c in &b[start..start + len] {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + u32::from(c - b'0');
    }
    Some(v)
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn is_leap_year(year: u32) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_means_null_or_empty_string_only() {
        assert!(CellValue::Null.is_blank());
        assert!(CellValue::string("").is_blank());
        assert!(!CellValue::string(" ").is_blank());
        assert!(!CellValue::string("x").is_blank());
        assert!(!CellValue::number(0.0).is_blank());
        assert!(!CellValue::boolean(false).is_blank());
        assert!(!CellValue::error("boom").is_blank());
    }

    #[test]
    fn null_is_distinct_from_empty_string() {
        assert_ne!(CellValue::Null, CellValue::string(""));
        assert!(CellValue::Null.is_null());
        assert!(!CellValue::string("").is_null());
    }

    #[test]
    fn type_names_match_openrefine() {
        assert_eq!(CellValue::Null.type_name(), "null");
        assert_eq!(CellValue::string("a").type_name(), "string");
        assert_eq!(CellValue::number(1.0).type_name(), "number");
        assert_eq!(CellValue::boolean(true).type_name(), "boolean");
        assert_eq!(
            CellValue::date("2026-12-20T15:48:18Z").unwrap().type_name(),
            "date"
        );
        assert_eq!(CellValue::error("e").type_name(), "error");
    }

    #[test]
    fn valid_dates_are_accepted() {
        assert!(CellValue::date("2026-12-20T15:48:18Z").is_ok());
        assert!(CellValue::date("2024-02-29T00:00:00Z").is_ok()); // leap year
        assert!(CellValue::date("2000-02-29T23:59:59Z").is_ok()); // 400-year leap
        assert!(CellValue::date("1900-02-28T00:00:00Z").is_ok()); // 1900 not leap
    }

    #[test]
    fn invalid_dates_are_rejected() {
        assert!(CellValue::date("2023-02-29T00:00:00Z").is_err()); // not a leap year
        assert!(CellValue::date("1900-02-29T00:00:00Z").is_err()); // century, not leap
        assert!(CellValue::date("2026-13-01T00:00:00Z").is_err()); // month 13
        assert!(CellValue::date("2026-00-01T00:00:00Z").is_err()); // month 0
        assert!(CellValue::date("2026-04-31T00:00:00Z").is_err()); // April has 30 days
        assert!(CellValue::date("2026-12-20T24:00:00Z").is_err()); // hour 24
        assert!(CellValue::date("2026-12-20T00:60:00Z").is_err()); // minute 60
        assert!(CellValue::date("2026-12-20 15:48:18Z").is_err()); // space, not T
        assert!(CellValue::date("2026-12-20T15:48:18").is_err()); // missing Z
        assert!(CellValue::date("2026-12-20T15:48:18Zextra").is_err()); // too long
        assert!(CellValue::date("abcd-12-20T15:48:18Z").is_err()); // non-digits
        assert!(CellValue::date("").is_err());
    }

    #[test]
    fn display_renders_export_text() {
        assert_eq!(CellValue::Null.to_string(), "");
        assert_eq!(CellValue::string("hi").to_string(), "hi");
        assert_eq!(CellValue::number(3.5).to_string(), "3.5");
        assert_eq!(CellValue::boolean(true).to_string(), "true");
        assert_eq!(
            CellValue::date("2026-12-20T15:48:18Z").unwrap().to_string(),
            "2026-12-20T15:48:18Z"
        );
        assert_eq!(CellValue::error("bad").to_string(), "bad");
    }

    #[test]
    fn as_str_only_for_strings() {
        assert_eq!(CellValue::string("x").as_str(), Some("x"));
        assert_eq!(CellValue::number(1.0).as_str(), None);
        assert_eq!(CellValue::Null.as_str(), None);
    }
}
