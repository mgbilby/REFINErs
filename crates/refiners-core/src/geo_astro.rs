//! Pure-Rust geospatial coordinate and astronomical epoch normalization helpers.
//!
//! Zero external dependencies, zero `unsafe`, and `wasm32`-clean.
//!
//! - **Geospatial**: DMS parsing/formatting with strict bounds and rounding
//!   carry, plus swapped latitude/longitude detection.
//! - **Astronomy**: sexagesimal RA/Dec parsing, JD↔MJD conversion, and
//!   proleptic Gregorian Fliegel–Van Flandern JD↔ISO-8601 UTC conversion.

use crate::error::RefineError;

/// Constant offset between Julian Date (JD) and Modified Julian Date (MJD).
pub const MJD_EPOCH_OFFSET: f64 = 2_400_000.5;

/// Classification returned by [`detect_swapped_lat_lon`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwappedCoordCheck {
    /// Both values are finite and satisfy `lat ∈ [-90, 90]`, `lon ∈ [-180, 180]`.
    Valid,
    /// `lat` falls outside `[-90, 90]`, but swapping `(lon, lat)` yields a valid pair.
    LikelySwapped,
    /// Non-finite or out of range even after swapping.
    OutOfRange,
}

fn geo_err(msg: impl Into<String>) -> RefineError {
    RefineError::Expression(msg.into())
}

/// Normalizes `-0.0` to `0.0`.
#[inline]
fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

/// Parses a degrees-minutes-seconds (DMS) coordinate string to decimal degrees.
///
/// Accepts:
/// - Unicode symbols: `DD°MM'SS.s"N/S/E/W` (also `º`, `′`, `″`)
/// - ASCII markers: `DDdMMmSS.ssN/S/E/W`
/// - Whitespace-separated forms: `40 26 46.3 N`, `-40 26 46`, `40 26.5 N`, `51°30'N`
///
/// Rejects non-finite values, conflicting sign + hemisphere letters,
/// minutes or seconds outside `[0, 60)`, and magnitudes outside
/// `[-90, 90]` (for `N`/`S`) or `[-180, 180]` (for `E`/`W` or unmarked).
pub fn parse_dms_to_decimal(input: &str) -> Result<f64, RefineError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(geo_err("DMS coordinate is empty"));
    }

    let (body, hemi) = extract_hemisphere(trimmed)?;

    let mut body = body.trim();
    let explicit_sign = if let Some(rest) = body.strip_prefix('-') {
        body = rest.trim_start();
        Some(-1.0)
    } else if let Some(rest) = body.strip_prefix('+') {
        body = rest.trim_start();
        Some(1.0)
    } else {
        None
    };

    if explicit_sign.is_some() && hemi.is_some() {
        return Err(geo_err(format!(
            "DMS coordinate {input:?} has both an explicit sign and a hemisphere letter"
        )));
    }

    let parts = split_sexagesimal_parts(body, &['°', 'º', 'd', 'D', '\'', '′', 'm', 'M', '"', '″', 's', 'S'])?;
    if parts.is_empty() || parts.len() > 3 {
        return Err(geo_err(format!(
            "DMS coordinate {input:?} must have 1 to 3 numeric components"
        )));
    }

    let deg = parse_nonneg_component(parts[0], "degrees", input)?;
    let min = if parts.len() >= 2 {
        parse_nonneg_component(parts[1], "minutes", input)?
    } else {
        0.0
    };
    let sec = if parts.len() == 3 {
        parse_nonneg_component(parts[2], "seconds", input)?
    } else {
        0.0
    };

    if min >= 60.0 {
        return Err(geo_err(format!(
            "DMS minutes out of range [0, 60): {min}"
        )));
    }
    if sec >= 60.0 {
        return Err(geo_err(format!(
            "DMS seconds out of range [0, 60): {sec}"
        )));
    }

    let mag = deg + min / 60.0 + sec / 3600.0;
    if !mag.is_finite() {
        return Err(geo_err(format!("DMS coordinate {input:?} is not finite")));
    }

    let max_mag = match hemi {
        Some('N' | 'S') => 90.0,
        _ => 180.0,
    };
    if mag > max_mag {
        return Err(geo_err(format!(
            "DMS coordinate {input:?} exceeds range [-{max_mag}, {max_mag}]"
        )));
    }

    let sign = match hemi {
        Some('S' | 'W') => -1.0,
        Some('N' | 'E') => 1.0,
        _ => explicit_sign.unwrap_or(1.0),
    };
    Ok(normalize_zero(mag * sign))
}

/// Formats decimal degrees as `DD°MM'SS[.frac]"N/S/E/W`.
///
/// Validates finiteness and `[-90, 90]` (latitude) or `[-180, 180]`
/// (longitude). Uses integer scaling so rounding carries cleanly
/// across seconds, minutes, and degrees (never emitting `60"` or `60'`).
pub fn format_decimal_to_dms(deg: f64, is_lat: bool, precision: usize) -> Result<String, RefineError> {
    if !deg.is_finite() {
        return Err(geo_err("decimal degree value must be finite"));
    }
    let limit = if is_lat { 90.0 } else { 180.0 };
    if deg.abs() > limit {
        return Err(geo_err(format!(
            "decimal degree value {deg} out of range [-{limit}, {limit}]"
        )));
    }
    let hemi = if is_lat {
        if deg >= 0.0 {
            'N'
        } else {
            'S'
        }
    } else if deg >= 0.0 {
        'E'
    } else {
        'W'
    };

    let prec = precision.min(6);
    let scale = 10u64.pow(prec as u32);
    let total_units = (deg.abs() * 3600.0 * scale as f64).round() as u64;
    let sec_base = 60 * scale;
    let sec_units = total_units % sec_base;
    let total_min = total_units / sec_base;
    let m = total_min % 60;
    let d = total_min / 60;

    if prec == 0 {
        Ok(format!("{d}°{m:02}'{sec_units:02}\"{hemi}"))
    } else {
        let s_whole = sec_units / scale;
        let s_frac = sec_units % scale;
        Ok(format!("{d}°{m:02}'{s_whole:02}.{s_frac:0prec$}\"{hemi}"))
    }
}

/// Checks whether a `(lat, lon)` pair is valid, likely swapped, or out of range.
pub fn detect_swapped_lat_lon(lat: f64, lon: f64) -> SwappedCoordCheck {
    if !lat.is_finite() || !lon.is_finite() {
        return SwappedCoordCheck::OutOfRange;
    }
    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
        SwappedCoordCheck::Valid
    } else if (-90.0..=90.0).contains(&lon) && (-180.0..=180.0).contains(&lat) {
        SwappedCoordCheck::LikelySwapped
    } else {
        SwappedCoordCheck::OutOfRange
    }
}

/// Parses a right ascension sexagesimal string (`HH:MM:SS.ss`,
/// `HHhMMmSS.ss`, or whitespace-separated) to decimal degrees in `[0, 360)`.
pub fn parse_ra_sexagesimal_to_deg(input: &str) -> Result<f64, RefineError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(geo_err("RA coordinate is empty"));
    }
    if trimmed.starts_with('-') || trimmed.starts_with('+') {
        return Err(geo_err(format!(
            "RA coordinate {input:?} must not carry a sign"
        )));
    }
    let parts = split_sexagesimal_parts(trimmed, &[':', 'h', 'H', 'm', 'M', 's', 'S'])?;
    if parts.is_empty() || parts.len() > 3 {
        return Err(geo_err(format!(
            "RA coordinate {input:?} must have 1 to 3 numeric components"
        )));
    }
    let hours = parse_nonneg_component(parts[0], "hours", input)?;
    let minutes = if parts.len() >= 2 {
        parse_nonneg_component(parts[1], "minutes", input)?
    } else {
        0.0
    };
    let seconds = if parts.len() == 3 {
        parse_nonneg_component(parts[2], "seconds", input)?
    } else {
        0.0
    };
    if hours >= 24.0 {
        return Err(geo_err(format!("RA hours out of range [0, 24): {hours}")));
    }
    if minutes >= 60.0 {
        return Err(geo_err(format!(
            "RA minutes out of range [0, 60): {minutes}"
        )));
    }
    if seconds >= 60.0 {
        return Err(geo_err(format!(
            "RA seconds out of range [0, 60): {seconds}"
        )));
    }
    let deg = (hours + minutes / 60.0 + seconds / 3600.0) * 15.0;
    if !deg.is_finite() || deg >= 360.0 {
        return Err(geo_err(format!(
            "RA coordinate {input:?} out of range [0, 360) deg"
        )));
    }
    Ok(normalize_zero(deg))
}

/// Parses a declination sexagesimal string (`±DD:MM:SS.ss`,
/// `±DDdMMmSS.ss`, `±DD°MM'SS.ss"`, or whitespace-separated) to
/// decimal degrees in `[-90, 90]`.
pub fn parse_dec_sexagesimal_to_deg(input: &str) -> Result<f64, RefineError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(geo_err("Dec coordinate is empty"));
    }
    let mut body = trimmed;
    let sign = if let Some(rest) = body.strip_prefix('-') {
        body = rest.trim_start();
        -1.0
    } else if let Some(rest) = body.strip_prefix('+') {
        body = rest.trim_start();
        1.0
    } else {
        1.0
    };
    let parts = split_sexagesimal_parts(
        body,
        &[':', '°', 'º', 'd', 'D', '\'', '′', 'm', 'M', '"', '″', 's', 'S'],
    )?;
    if parts.is_empty() || parts.len() > 3 {
        return Err(geo_err(format!(
            "Dec coordinate {input:?} must have 1 to 3 numeric components"
        )));
    }
    let deg = parse_nonneg_component(parts[0], "degrees", input)?;
    let minutes = if parts.len() >= 2 {
        parse_nonneg_component(parts[1], "minutes", input)?
    } else {
        0.0
    };
    let seconds = if parts.len() == 3 {
        parse_nonneg_component(parts[2], "seconds", input)?
    } else {
        0.0
    };
    if minutes >= 60.0 {
        return Err(geo_err(format!(
            "Dec minutes out of range [0, 60): {minutes}"
        )));
    }
    if seconds >= 60.0 {
        return Err(geo_err(format!(
            "Dec seconds out of range [0, 60): {seconds}"
        )));
    }
    let mag = deg + minutes / 60.0 + seconds / 3600.0;
    if !mag.is_finite() || mag > 90.0 {
        return Err(geo_err(format!(
            "Dec coordinate {input:?} out of range [-90, 90] deg"
        )));
    }
    Ok(normalize_zero(mag * sign))
}

/// Converts a Julian Date (JD) to Modified Julian Date (MJD).
#[inline]
pub fn jd_to_mjd(jd: f64) -> f64 {
    jd - MJD_EPOCH_OFFSET
}

/// Converts a Modified Julian Date (MJD) to Julian Date (JD).
#[inline]
pub fn mjd_to_jd(mjd: f64) -> f64 {
    mjd + MJD_EPOCH_OFFSET
}

/// Converts a Julian Date to an exact proleptic Gregorian ISO-8601 UTC
/// timestamp (`YYYY-MM-DDTHH:MM:SSZ`) via the Fliegel–Van Flandern algorithm.
///
/// Rounds to the nearest whole second and enforces four-digit years (`0000..=9999`).
pub fn jd_to_iso_utc(jd: f64) -> Result<String, RefineError> {
    if !jd.is_finite() {
        return Err(geo_err("Julian Date must be finite"));
    }
    // J2000.0 = JD 2451545.0 -> 2000-01-01T12:00:00Z.
    // Valid 4-digit Gregorian years span roughly JD 1721059.5 .. 5373484.5.
    if !(1_721_059.0..=5_373_485.0).contains(&jd) {
        return Err(geo_err(format!(
            "Julian Date {jd} is outside supported 4-digit Gregorian year range"
        )));
    }
    let shifted = jd + 0.5;
    let day_f = shifted.floor();
    let frac = shifted - day_f;
    let mut jdn = day_f as i64;
    let mut secs = (frac * 86_400.0).round() as i64;
    if secs >= 86_400 {
        secs -= 86_400;
        jdn += 1;
    }

    // Fliegel–Van Flandern JDN -> proleptic Gregorian (Y, M, D).
    let l = jdn + 68_569;
    let n = (4 * l) / 146_097;
    let l = l - (146_097 * n + 3) / 4;
    let i = (4_000 * (l + 1)) / 1_461_001;
    let l = l - (1_461 * i) / 4 + 31;
    let j = (80 * l) / 2_447;
    let day = l - (2_447 * j) / 80;
    let l = j / 11;
    let month = j + 2 - 12 * l;
    let year = 100 * (n - 49) + i + l;

    if !(0..=9999).contains(&year) {
        return Err(geo_err(format!(
            "Julian Date {jd} converts to out-of-range year {year}"
        )));
    }

    let hour = secs / 3_600;
    let minute = (secs % 3_600) / 60;
    let second = secs % 60;
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"
    ))
}

/// Converts an exact ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ`)
/// to a proleptic Gregorian Julian Date via the Fliegel–Van Flandern algorithm.
pub fn iso_utc_to_jd(iso: &str) -> Result<f64, RefineError> {
    let bytes = iso.as_bytes();
    if bytes.len() != 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'Z'
    {
        return Err(RefineError::InvalidDate(iso.to_string()));
    }
    let year = parse_ascii_uint(&bytes[0..4], iso)? as i64;
    let month = parse_ascii_uint(&bytes[5..7], iso)? as i64;
    let day = parse_ascii_uint(&bytes[8..10], iso)? as i64;
    let hour = parse_ascii_uint(&bytes[11..13], iso)? as i64;
    let minute = parse_ascii_uint(&bytes[14..16], iso)? as i64;
    let second = parse_ascii_uint(&bytes[17..19], iso)? as i64;

    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return Err(RefineError::InvalidDate(iso.to_string()));
    }

    let a = (14 - month) / 12;
    let y = year + 4_800 - a;
    let m = month + 12 * a - 3;
    let jdn = day + (153 * m + 2) / 5 + 365 * y + y / 4 - y / 100 + y / 400 - 32_045;
    let day_frac = (hour * 3_600 + minute * 60 + second) as f64 / 86_400.0;
    Ok(jdn as f64 - 0.5 + day_frac)
}

fn parse_ascii_uint(slice: &[u8], full: &str) -> Result<u32, RefineError> {
    let mut val = 0u32;
    for &b in slice {
        if !b.is_ascii_digit() {
            return Err(RefineError::InvalidDate(full.to_string()));
        }
        val = val * 10 + u32::from(b - b'0');
    }
    Ok(val)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn extract_hemisphere(s: &str) -> Result<(&str, Option<char>), RefineError> {
    let last = s.chars().last().unwrap_or('\0');
    let first = s.chars().next().unwrap_or('\0');
    let trail = match last {
        'N' | 'n' => Some('N'),
        'S' | 's' => Some('S'),
        'E' | 'e' => Some('E'),
        'W' | 'w' => Some('W'),
        _ => None,
    };
    let lead = match first {
        'N' | 'n' => Some('N'),
        'S' | 's' => Some('S'),
        'E' | 'e' => Some('E'),
        'W' | 'w' => Some('W'),
        _ => None,
    };
    if let (Some(_), Some(_)) = (lead, trail) {
        if s.chars().count() > 1 {
            return Err(geo_err(format!(
                "DMS coordinate {s:?} has both leading and trailing hemisphere letters"
            )));
        }
    }
    if let Some(h) = trail {
        let end = s.len() - last.len_utf8();
        Ok((&s[..end], Some(h)))
    } else if let Some(h) = lead {
        Ok((&s[first.len_utf8()..], Some(h)))
    } else {
        Ok((s, None))
    }
}

fn split_sexagesimal_parts<'a>(input: &'a str, delims: &[char]) -> Result<Vec<&'a str>, RefineError> {
    let mut parts = Vec::new();
    let mut start: Option<usize> = None;
    for (i, ch) in input.char_indices() {
        if ch.is_whitespace() || delims.contains(&ch) {
            if let Some(s) = start.take() {
                parts.push(&input[s..i]);
            }
        } else if ch.is_ascii_digit() || ch == '.' {
            if start.is_none() {
                start = Some(i);
            }
        } else {
            return Err(geo_err(format!(
                "unexpected character {ch:?} in sexagesimal value {input:?}"
            )));
        }
    }
    if let Some(s) = start {
        parts.push(&input[s..]);
    }
    Ok(parts)
}

fn parse_nonneg_component(part: &str, label: &str, full: &str) -> Result<f64, RefineError> {
    let v: f64 = part
        .parse()
        .map_err(|_| geo_err(format!("invalid {label} {part:?} in {full:?}")))?;
    if !v.is_finite() || v < 0.0 {
        return Err(geo_err(format!("invalid {label} {part:?} in {full:?}")));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    // dms parse supports unicode ascii and whitespace
    #[test]
    fn dms_parse_supp_uni_ascii_and_ws() {
        let ny_lat = parse_dms_to_decimal("40°42'46.08\"N").unwrap();
        assert!((ny_lat - 40.7128).abs() < 1e-6);

        let ny_lon = parse_dms_to_decimal("74d 0m 21.6s W").unwrap();
        assert!((ny_lon + 74.006).abs() < 1e-6);

        let ws = parse_dms_to_decimal("51 30 0 S").unwrap();
        assert!((ws + 51.5).abs() < 1e-9);

        let signed = parse_dms_to_decimal("-33°52'07.68\"").unwrap();
        assert!((signed + 33.8688).abs() < 1e-6);

        let lead = parse_dms_to_decimal("E 139°41'30.12\"").unwrap();
        assert!((lead - 139.6917).abs() < 1e-5);

        assert_eq!(parse_dms_to_decimal("0°0'0\"S").unwrap(), 0.0);
    }

    // dms parse rejects invalid ranges and conflicting signs
    #[test]
    fn dms_parse_rej_inv_ranges_conflicting() {
        assert!(parse_dms_to_decimal("").is_err());
        assert!(parse_dms_to_decimal("40°60'0\"N").is_err());
        assert!(parse_dms_to_decimal("40°10'60\"N").is_err());
        assert!(parse_dms_to_decimal("91°0'0\"N").is_err());
        assert!(parse_dms_to_decimal("181°0'0\"E").is_err());
        assert!(parse_dms_to_decimal("-40°0'0\"S").is_err());
        assert!(parse_dms_to_decimal("10 20 30 40").is_err());
    }

    // dms format validates and carries rounding
    #[test]
    fn dms_fmt_vld_and_carries_rounding() {
        assert_eq!(format_decimal_to_dms(40.7128, true, 2).unwrap(), "40°42'46.08\"N");
        assert_eq!(format_decimal_to_dms(-74.006, false, 1).unwrap(), "74°00'21.6\"W");
        assert_eq!(format_decimal_to_dms(39.9999999, true, 2).unwrap(), "40°00'00.00\"N");
        assert_eq!(format_decimal_to_dms(0.0, true, 0).unwrap(), "0°00'00\"N");
        assert!(format_decimal_to_dms(90.1, true, 2).is_err());
        assert!(format_decimal_to_dms(-180.1, false, 2).is_err());
        assert!(format_decimal_to_dms(f64::NAN, true, 2).is_err());
    }

    // detect swapped lat lon classifies all cases
    #[test]
    fn detect_swapped_lat_lon_classifies_cases() {
        assert_eq!(detect_swapped_lat_lon(40.7, -74.0), SwappedCoordCheck::Valid);
        assert_eq!(detect_swapped_lat_lon(-122.4, 37.8), SwappedCoordCheck::LikelySwapped);
        assert_eq!(detect_swapped_lat_lon(200.0, 10.0), SwappedCoordCheck::OutOfRange);
        assert_eq!(detect_swapped_lat_lon(f64::INFINITY, 0.0), SwappedCoordCheck::OutOfRange);
    }

    // ra and dec sexagesimal parse and validate
    #[test]
    fn ra_and_dec_sexagesimal_parse_and_vld() {
        let ra1 = parse_ra_sexagesimal_to_deg("12:30:00").unwrap();
        assert!((ra1 - 187.5).abs() < 1e-9);
        let ra2 = parse_ra_sexagesimal_to_deg("06h15m30.0s").unwrap();
        assert!((ra2 - 93.875).abs() < 1e-9);
        assert!(parse_ra_sexagesimal_to_deg("24:00:00").is_err());
        assert!(parse_ra_sexagesimal_to_deg("-01:00:00").is_err());
        assert!(parse_ra_sexagesimal_to_deg("12:60:00").is_err());

        let dec1 = parse_dec_sexagesimal_to_deg("+41:16:09").unwrap();
        assert!((dec1 - 41.2691666667).abs() < 1e-6);
        let dec2 = parse_dec_sexagesimal_to_deg("-90:00:00").unwrap();
        assert!((dec2 + 90.0).abs() < 1e-9);
        assert!(parse_dec_sexagesimal_to_deg("-90:00:01").is_err());
        assert!(parse_dec_sexagesimal_to_deg("+10:60:00").is_err());
    }

    #[test]
    fn jd_mjd_and_iso_utc_round_trip() {
        // J2000.0
        let j2000 = 2_451_545.0;
        assert_eq!(jd_to_mjd(j2000), 51_544.5);
        assert_eq!(mjd_to_jd(51_544.5), j2000);
        assert_eq!(jd_to_iso_utc(j2000).unwrap(), "2000-01-01T12:00:00Z");
        assert_eq!(iso_utc_to_jd("2000-01-01T12:00:00Z").unwrap(), j2000);

        // Unix epoch
        let unix = 2_440_587.5;
        assert_eq!(jd_to_iso_utc(unix).unwrap(), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc_to_jd("1970-01-01T00:00:00Z").unwrap(), unix);

        // Leap day 2024-02-29
        let leap_jd = iso_utc_to_jd("2024-02-29T23:59:59Z").unwrap();
        assert_eq!(jd_to_iso_utc(leap_jd).unwrap(), "2024-02-29T23:59:59Z");

        // Invalid ISO / JD values
        assert!(iso_utc_to_jd("2023-02-29T00:00:00Z").is_err());
        assert!(iso_utc_to_jd("2024-01-01 00:00:00Z").is_err());
        assert!(jd_to_iso_utc(f64::NAN).is_err());
        assert!(jd_to_iso_utc(0.0).is_err());
    }
}
