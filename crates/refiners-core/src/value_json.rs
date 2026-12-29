//! JSON serialization for cell values: the canonical [`CellValue`]
//! <-> `serde_json::Value` mapping shared across crates.
//!
//! # Mapping
//!
//! | CellValue      | JSON             | Notes                                   |
//! |----------------|------------------|-----------------------------------------|
//! | `Null`         | `null`           |                                         |
//! | `String(s)`    | string           |                                         |
//! | `Number(n)`    | number           | non-finite (NaN, ±∞) becomes `null`     |
//! | `Boolean(b)`   | boolean          |                                         |
//! | `Date(iso)`    | string           | the ISO-8601 string; no type tag        |
//! | `Error(msg)`   | `{"error": msg}` | sole-key object                         |
//!
//! The mapping mirrors refiners-export's `value_to_json`
//! (json_exporter.rs, `pub(crate)` in that crate) exactly.
//!
//! # Round-trip limitations (documented)
//!
//! - Dates come back as plain strings: [`json_to_value`] has no type
//!   tag to recognize them by — the same limitation as the grid JSON
//!   format.
//! - Non-finite numbers become `null` on the way out and stay `null`.
//! - The `{"error": msg}` encoding is ambiguous with real data: an
//!   object whose sole key is "error" with a string value decodes to
//!   [`CellValue::Error`].
//!
//! # Consumers
//!
//! [`crate::data_extend`] uses these functions for
//! [`crate::data_extend::CellExtData`]'s JSON shape. refiners-export's `value_to_json` and archive_exporter
//! duplicate this mapping and should eventually delegate here
//! (main-session action; until then the mappings must be kept in sync
//! manually). importer.rs's `json_scalar_to_cell` is a different,
//! options-driven mapping for text import and intentionally stays
//! separate.

use crate::error::RefineError;
use crate::value::CellValue;

/// The canonical [`CellValue`] -> JSON mapping (see the module docs
/// for the table and the round-trip limitations).
pub fn value_to_json(value: &CellValue) -> serde_json::Value {
    match value {
        CellValue::Null => serde_json::Value::Null,
        CellValue::String(s) => serde_json::Value::String(s.clone()),
        CellValue::Number(n) => serde_json::Number::from_f64(*n)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        CellValue::Boolean(b) => serde_json::Value::Bool(*b),
        CellValue::Date(iso) => serde_json::Value::String(iso.clone()),
        CellValue::Error(msg) => {
            let mut obj = serde_json::Map::with_capacity(1);
            obj.insert(
                "error".to_string(),
                serde_json::Value::String(msg.clone()),
            );
            serde_json::Value::Object(obj)
        }
    }
}

/// The inverse of [`value_to_json`]. JSON shapes that cannot be
/// stored in a cell (arrays, objects other than the `{"error": ...}`
/// encoding) are a [`RefineError::Expression`].
pub fn json_to_value(json: &serde_json::Value) -> Result<CellValue, RefineError> {
    match json {
        serde_json::Value::Null => Ok(CellValue::Null),
        serde_json::Value::Bool(b) => Ok(CellValue::Boolean(*b)),
        serde_json::Value::Number(n) => Ok(n
            .as_f64()
            .map(CellValue::Number)
            .unwrap_or(CellValue::Null)),
        serde_json::Value::String(s) => Ok(CellValue::String(s.clone())),
        serde_json::Value::Object(obj) => {
            if obj.len() == 1 {
                if let Some(serde_json::Value::String(msg)) = obj.get("error") {
                    return Ok(CellValue::Error(msg.clone()));
                }
            }
            Err(RefineError::Expression(
                "JSON object values other than {\"error\": ...} cannot be stored in a cell"
                    .to_string(),
            ))
        }
        serde_json::Value::Array(_) => Err(RefineError::Expression(
            "JSON array values cannot be stored in a cell".to_string(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_to_json_maps_every_variant() {
        assert_eq!(value_to_json(&CellValue::Null), serde_json::Value::Null);
        assert_eq!(
            value_to_json(&CellValue::string("x")),
            serde_json::json!("x")
        );
        assert_eq!(
            value_to_json(&CellValue::number(5.0)),
            serde_json::json!(5.0)
        );
        // Non-finite numbers become null.
        assert_eq!(
            value_to_json(&CellValue::number(f64::NAN)),
            serde_json::Value::Null
        );
        assert_eq!(
            value_to_json(&CellValue::number(f64::INFINITY)),
            serde_json::Value::Null
        );
        assert_eq!(
            value_to_json(&CellValue::boolean(true)),
            serde_json::json!(true)
        );
        assert_eq!(
            value_to_json(&CellValue::date("2026-01-02T03:04:05Z").unwrap()),
            serde_json::json!("2026-01-02T03:04:05Z")
        );
        assert_eq!(
            value_to_json(&CellValue::error("boom")),
            serde_json::json!({"error": "boom"})
        );
    }

    #[test]
    fn json_to_value_maps_every_shape() {
        assert_eq!(
            json_to_value(&serde_json::Value::Null).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            json_to_value(&serde_json::json!(true)).unwrap(),
            CellValue::boolean(true)
        );
        // Float and integer JSON numbers both become Number(f64).
        assert_eq!(
            json_to_value(&serde_json::json!(5.0)).unwrap(),
            CellValue::number(5.0)
        );
        assert_eq!(
            json_to_value(&serde_json::json!(5)).unwrap(),
            CellValue::number(5.0)
        );
        assert_eq!(
            json_to_value(&serde_json::json!("x")).unwrap(),
            CellValue::string("x")
        );
        assert_eq!(
            json_to_value(&serde_json::json!({"error": "boom"})).unwrap(),
            CellValue::error("boom")
        );
        // Shapes that cannot be stored in a cell are rejected.
        assert!(json_to_value(&serde_json::json!([1])).is_err());
        assert!(json_to_value(&serde_json::json!({"x": 1})).is_err());
        // The error encoding must be a sole string-valued "error" key.
        assert!(json_to_value(&serde_json::json!({"error": 1})).is_err());
        assert!(json_to_value(&serde_json::json!({"error": "a", "x": 1})).is_err());
    }

    // round trip is exact for storable variants
    #[test]
    fn rt_is_exact_for_storable_variants() {
        for v in [
            CellValue::Null,
            CellValue::string("hello"),
            CellValue::string(""),
            CellValue::number(5.0),
            CellValue::number(-3.25),
            CellValue::boolean(true),
            CellValue::boolean(false),
            CellValue::error("boom"),
        ] {
            assert_eq!(
                json_to_value(&value_to_json(&v)).unwrap(),
                v,
                "round trip of {v:?}"
            );
        }
    }

    #[test]
    fn round_trip_limitations_are_documented() {
        // Dates come back as plain strings (no type tag in the shape).
        let d = CellValue::date("2026-01-02T03:04:05Z").unwrap();
        assert_eq!(
            json_to_value(&value_to_json(&d)).unwrap(),
            CellValue::string("2026-01-02T03:04:05Z")
        );
        // Non-finite numbers become null and stay null.
        assert_eq!(
            json_to_value(&value_to_json(&CellValue::number(f64::NAN))).unwrap(),
            CellValue::Null
        );
    }
}
