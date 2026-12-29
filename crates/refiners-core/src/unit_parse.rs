//! Parsing, conversion, and SI normalization for finite scalar measurements.
//!
//! Unit symbols are case-sensitive. Leading/trailing whitespace and whitespace
//! within a unit are ignored. Length and mass use international definitions;
//! gallons and fluid ounces are US customary units.
//!
//! Canonical SI outputs are metres (`m`), kilograms (`kg`), kelvin (`K`),
//! cubic metres (`m3`), square metres (`m2`), and metres per second
//! (`m/s`).

use crate::error::RefineError;
use crate::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};

/// Category of a supported measurement unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitCategory {
    /// Length, normalized to metres (`m`).
    Length,
    /// Mass, normalized to kilograms (`kg`).
    Mass,
    /// Temperature, normalized to kelvin (`K`).
    Temp,
    /// Volume, normalized to cubic metres (`m3`).
    Volume,
    /// Area, normalized to square metres (`m2`).
    Area,
    /// Speed, normalized to metres per second (`m/s`).
    Speed,
}

/// A finite numeric value paired with its parsed unit and category.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedMeasure {
    /// Numeric component of the measurement.
    pub value: f64,
    /// Trimmed unit spelling preserved from the input.
    pub unit: String,
    /// Category determined by the unit symbol.
    pub category: UnitCategory,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TempScale {
    C,
    F,
    K,
}

#[derive(Clone, Copy, PartialEq)]
enum UnitKind {
    Linear(f64),
    Temp(TempScale),
}

#[derive(Clone, Copy)]
struct UnitDef {
    category: UnitCategory,
    kind: UnitKind,
}

impl UnitDef {
    const fn linear(category: UnitCategory, factor: f64) -> Self {
        Self {
            category,
            kind: UnitKind::Linear(factor),
        }
    }

    const fn temp(scale: TempScale) -> Self {
        Self {
            category: UnitCategory::Temp,
            kind: UnitKind::Temp(scale),
        }
    }
}

/// Looks up a unit, ignoring whitespace but preserving symbol case.
fn unit_def(unit: &str) -> Option<UnitDef> {
    use UnitCategory::{Area, Length, Mass, Speed, Volume};

    let key: String = unit.split_whitespace().collect();
    let def = match key.as_str() {
        "m" => UnitDef::linear(Length, 1.0),
        "cm" => UnitDef::linear(Length, 0.01),
        "mm" => UnitDef::linear(Length, 0.001),
        "km" => UnitDef::linear(Length, 1_000.0),
        "in" => UnitDef::linear(Length, 0.0254),
        "ft" => UnitDef::linear(Length, 0.3048),
        "yd" => UnitDef::linear(Length, 0.9144),
        "mi" => UnitDef::linear(Length, 1_609.344),
        "g" => UnitDef::linear(Mass, 0.001),
        "kg" => UnitDef::linear(Mass, 1.0),
        "mg" => UnitDef::linear(Mass, 0.000_001),
        "lb" => UnitDef::linear(Mass, 0.453_592_37),
        "oz" => UnitDef::linear(Mass, 0.028_349_523_125),
        "C" | "°C" => UnitDef::temp(TempScale::C),
        "F" | "°F" => UnitDef::temp(TempScale::F),
        "K" => UnitDef::temp(TempScale::K),
        "L" => UnitDef::linear(Volume, 0.001),
        "mL" => UnitDef::linear(Volume, 0.000_001),
        "gal" => UnitDef::linear(Volume, 0.003_785_411_784),
        "floz" => UnitDef::linear(Volume, 0.000_029_573_529_562_5),
        "m3" => UnitDef::linear(Volume, 1.0),
        "m2" => UnitDef::linear(Area, 1.0),
        "km2" => UnitDef::linear(Area, 1_000_000.0),
        "ha" => UnitDef::linear(Area, 10_000.0),
        "acre" => UnitDef::linear(Area, 4_046.856_422_4),
        "ft2" => UnitDef::linear(Area, 0.092_903_04),
        "m/s" => UnitDef::linear(Speed, 1.0),
        "km/h" => UnitDef::linear(Speed, 1_000.0 / 3_600.0),
        "mph" => UnitDef::linear(Speed, 0.447_04),
        _ => return None,
    };
    Some(def)
}

fn parse_err(msg: impl Into<String>) -> RefineError {
    RefineError::CsvParse(format!("measure parse error: {}", msg.into()))
}

/// Applies shared import budgets to the physical measure layout.
///
/// Lines count as rows and the widest whitespace-separated line supplies the
/// padded column count, matching importer total-cell accounting.
fn check_measure_budget(raw: &str) -> Result<(), RefineError> {
    if raw.len() > MAX_IMPORT_BYTES {
        return Err(parse_err(format!(
            "input exceeds the byte limit of {MAX_IMPORT_BYTES} (got {})",
            raw.len()
        )));
    }

    let mut rows = 0usize;
    let mut cols = 0usize;
    for line in raw.lines() {
        rows += 1;
        cols = cols.max(line.split_whitespace().count());
    }
    if cols > MAX_COLUMNS {
        return Err(parse_err(format!(
            "input exceeds the columns limit of {MAX_COLUMNS} (got {cols})"
        )));
    }
    if rows > MAX_IMPORT_ROWS {
        return Err(parse_err(format!(
            "input exceeds the rows limit of {MAX_IMPORT_ROWS} (got {rows})"
        )));
    }
    let cells = (rows as u64)
        .checked_mul(cols as u64)
        .ok_or_else(|| parse_err("cell count overflows u64"))?;
    if cells > MAX_TOTAL_CELLS {
        return Err(parse_err(format!(
            "input exceeds the total cells limit of {MAX_TOTAL_CELLS} (got {cells})"
        )));
    }
    Ok(())
}

/// Splits a finite decimal number from its required unit suffix within budget.
fn parse_bounded(raw: &str) -> Result<(f64, &str, UnitDef), RefineError> {
    check_measure_budget(raw)?;
    let txt = raw.trim();
    let bytes = txt.as_bytes();
    let mut idx = 0;

    if idx < bytes.len() && (bytes[idx] == b'+' || bytes[idx] == b'-') {
        idx += 1;
    }

    let mut has_digit = false;
    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
        has_digit = true;
        idx += 1;
    }
    if idx < bytes.len() && bytes[idx] == b'.' {
        idx += 1;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            has_digit = true;
            idx += 1;
        }
    }
    if !has_digit {
        return Err(parse_err("expected a decimal value"));
    }

    // Accept scientific notation without treating a unit's initial e as one.
    if idx < bytes.len() && (bytes[idx] == b'e' || bytes[idx] == b'E') {
        let exp_marker = idx;
        idx += 1;
        if idx < bytes.len() && (bytes[idx] == b'+' || bytes[idx] == b'-') {
            idx += 1;
        }
        let exp_digits = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == exp_digits {
            idx = exp_marker;
        }
    }

    let (num, rest) = txt.split_at(idx);
    let unit = rest.trim();
    if unit.is_empty() {
        return Err(parse_err("missing unit"));
    }
    let value = num
        .parse::<f64>()
        .map_err(|_| parse_err("invalid decimal value"))?;
    if !value.is_finite() {
        return Err(parse_err("numeric value is not finite"));
    }
    let def = unit_def(unit).ok_or_else(|| parse_err("unknown unit"))?;
    Ok((value, unit, def))
}

/// Parses a finite decimal value and a supported unit from `raw`.
///
/// The number and unit may be adjacent or separated by whitespace. Decimal
/// forms such as `.5` and `5.`, explicit signs, and scientific notation are
/// accepted. The returned `unit` preserves the trimmed input spelling.
pub fn parse_measure(raw: &str) -> Option<ParsedMeasure> {
    let (value, unit, def) = parse_bounded(raw).ok()?;
    Some(ParsedMeasure {
        value,
        unit: unit.to_owned(),
        category: def.category,
    })
}

const C_PER_F: f64 = 5.0 / 9.0;
const F_PER_C: f64 = 9.0 / 5.0;

fn c_to_k(value: f64) -> f64 {
    value + 273.15
}

fn f_to_k(value: f64) -> f64 {
    (value + 459.67) * C_PER_F
}

fn convert_temp(value: f64, from: TempScale, to: TempScale) -> f64 {
    use TempScale::{C, F, K};

    match (from, to) {
        (C, F) => value * F_PER_C + 32.0,
        (F, C) => (value - 32.0) * C_PER_F,
        (C, K) => c_to_k(value),
        (K, C) => value - 273.15,
        (F, K) => f_to_k(value),
        (K, F) => value * F_PER_C - 459.67,
        (C, C) | (F, F) | (K, K) => value,
    }
}

/// Converts a finite value between units in the same category.
///
/// Linear conversions use the ratio of their SI factors. Temperature
/// conversions use the exact definitions 0 °C = 273.15 K = 32 °F and
/// 0 K = -459.67 °F. Unknown units, cross-category conversions, non-finite
/// inputs, and non-finite results return `None`.
pub fn convert_measure(value: f64, from_unit: &str, to_unit: &str) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let from = unit_def(from_unit)?;
    let to = unit_def(to_unit)?;
    if from.category != to.category {
        return None;
    }
    // Besides avoiding needless work, this prevents overflow for identical
    // large finite values and treats aliases such as C and °C identically.
    if from.kind == to.kind {
        return Some(value);
    }

    let converted = match (from.kind, to.kind) {
        (UnitKind::Linear(from_factor), UnitKind::Linear(to_factor)) => {
            value * (from_factor / to_factor)
        }
        (UnitKind::Temp(from_scale), UnitKind::Temp(to_scale)) => {
            convert_temp(value, from_scale, to_scale)
        }
        _ => return None,
    };
    if converted.is_finite() {
        Some(converted)
    } else {
        None
    }
}

/// Parses `raw` and normalizes it to its canonical SI value and unit.
///
/// The returned unit is `m` for length, `kg` for mass, `K` for
/// temperature, `m3` for volume, `m2` for area, and `m/s` for speed.
/// Non-finite inputs and normalization results return `None`.
pub fn normalize_measure_to_si(raw: &str) -> Option<(f64, &'static str)> {
    let (value, _, def) = parse_bounded(raw).ok()?;
    let normalized = match def.kind {
        UnitKind::Linear(factor) => value * factor,
        UnitKind::Temp(scale) => match scale {
            TempScale::C => c_to_k(value),
            TempScale::F => f_to_k(value),
            TempScale::K => value,
        },
    };
    if !normalized.is_finite() {
        return None;
    }

    let unit = match def.category {
        UnitCategory::Length => "m",
        UnitCategory::Mass => "kg",
        UnitCategory::Temp => "K",
        UnitCategory::Volume => "m3",
        UnitCategory::Area => "m2",
        UnitCategory::Speed => "m/s",
    };
    Some((normalized, unit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: Option<f64>, expected: f64) {
        let actual = actual.expect("conversion should succeed");
        let tolerance = 1e-10 * expected.abs().max(1.0);
        assert!(
            (actual - expected).abs() <= tolerance,
            "{actual} differs from {expected}"
        );
    }

    fn assert_si(raw: &str, expected: f64, expected_unit: &str) {
        let (actual, unit) = normalize_measure_to_si(raw).expect("SI normalization should succeed");
        assert_eq!(unit, expected_unit);
        assert_close(Some(actual), expected);
    }

    fn assert_category(raws: &[&str], category: UnitCategory) {
        for raw in raws {
            let parsed = parse_measure(raw).unwrap_or_else(|| panic!("failed to parse {raw}"));
            assert_eq!(parsed.value, 1.0, "{raw}");
            assert_eq!(parsed.category, category, "{raw}");
        }
    }

    // Parses signs, decimals, whitespace, and every supported alias.
    #[test]
    fn parses_aliases_and_space() {
        let parsed = parse_measure("   +.5   °C ").unwrap();
        assert_eq!(parsed.value, 0.5);
        assert_eq!(parsed.unit, "°C");
        assert_eq!(parsed.category, UnitCategory::Temp);

        let parsed = parse_measure("-2.25fl oz").unwrap();
        assert_eq!(parsed.value, -2.25);
        assert_eq!(parsed.unit, "fl oz");
        assert_eq!(parsed.category, UnitCategory::Volume);
        assert_eq!(parse_measure("5.m").unwrap().value, 5.0);
        assert_eq!(parse_measure("1e2 cm").unwrap().value, 100.0);

        assert_category(
            &["1m", "1cm", "1mm", "1km", "1in", "1ft", "1yd", "1mi"],
            UnitCategory::Length,
        );
        assert_category(
            &["1g", "1kg", "1mg", "1lb", "1oz"],
            UnitCategory::Mass,
        );
        assert_category(
            &["1C", "1F", "1K", "1°C", "1°F"],
            UnitCategory::Temp,
        );
        assert_category(
            &["1L", "1mL", "1gal", "1fl oz", "1m3"],
            UnitCategory::Volume,
        );
        assert_category(
            &["1m2", "1km2", "1ha", "1acre", "1ft2"],
            UnitCategory::Area,
        );
        assert_category(
            &["1m/s", "1km/h", "1mph"],
            UnitCategory::Speed,
        );
    }

    // Converts linear units and normalizes every non-temperature family.
    #[test]
    fn converts_linear_units() {
        assert_close(convert_measure(1.0, "in", "cm"), 2.54);
        assert_close(convert_measure(1.0, "mi", "km"), 1.609344);
        assert_close(convert_measure(16.0, "oz", "lb"), 1.0);
        assert_close(convert_measure(1.0, "lb", "g"), 453.59237);
        assert_close(convert_measure(1.0, "gal", "L"), 3.785411784);
        assert_close(convert_measure(128.0, "fl oz", "gal"), 1.0);
        assert_close(convert_measure(1.0, "m3", "L"), 1_000.0);
        assert_close(convert_measure(1.0, "acre", "ft2"), 43_560.0);
        assert_close(convert_measure(1.0, "km2", "ha"), 100.0);
        assert_close(convert_measure(36.0, "km/h", "m/s"), 10.0);
        assert_close(convert_measure(60.0, "mph", "m/s"), 26.8224);

        assert_si("2 km", 2_000.0, "m");
        assert_si("500 g", 0.5, "kg");
        assert_si("2 L", 0.002, "m3");
        assert_si("3 ha", 30_000.0, "m2");
        assert_si("36 km/h", 10.0, "m/s");
    }

    // Applies exact Celsius, Fahrenheit, and kelvin offsets.
    #[test]
    fn converts_temperature_offsets() {
        assert_close(convert_measure(0.0, "C", "F"), 32.0);
        assert_close(convert_measure(32.0, "F", "C"), 0.0);
        assert_close(convert_measure(100.0, "C", "°F"), 212.0);
        assert_close(convert_measure(212.0, "°F", "°C"), 100.0);
        assert_close(convert_measure(0.0, "C", "K"), 273.15);
        assert_close(convert_measure(273.15, "K", "C"), 0.0);
        assert_close(convert_measure(0.0, "K", "F"), -459.67);
        assert_close(convert_measure(-459.67, "F", "K"), 0.0);
        assert_close(convert_measure(273.15, "K", "°F"), 32.0);
        assert_eq!(convert_measure(12.5, "C", "°C"), Some(12.5));

        assert_si("0 C", 273.15, "K");
        assert_si("32 F", 273.15, "K");
        assert_si("273.15 K", 273.15, "K");
    }

    // Rejects unknown, cross-category, and non-finite measurements.
    #[test]
    fn rejects_invalid_measures() {
        assert!(parse_measure("1").is_none());
        assert!(parse_measure("m").is_none());
        assert!(parse_measure("1 lightyear").is_none());
        assert!(parse_measure("1 2 m").is_none());
        assert!(parse_measure("NaN m").is_none());
        assert!(parse_measure("inf m").is_none());
        assert!(parse_measure("1e309 m").is_none());

        assert!(convert_measure(1.0, "m", "kg").is_none());
        assert!(convert_measure(1.0, "oz", "fl oz").is_none());
        assert!(convert_measure(1.0, "m", "unknown").is_none());
        assert!(convert_measure(f64::NAN, "m", "cm").is_none());
        assert!(convert_measure(f64::INFINITY, "m", "cm").is_none());
        assert!(convert_measure(f64::NEG_INFINITY, "m", "cm").is_none());
        assert!(convert_measure(f64::MAX, "km", "m").is_none());
        assert!(convert_measure(f64::MAX, "C", "F").is_none());

        assert!(normalize_measure_to_si("1e308 km").is_none());
        assert!(normalize_measure_to_si("NaN m").is_none());
    }
}
