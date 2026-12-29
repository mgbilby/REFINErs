//! Bounded, pure-Rust importers for ARFF, GeoJSON, VCF, and GFF3.
//!
//! All parsers are offline and `wasm32`-clean. Parse, construction, and
//! budget failures use [`RefineError::CsvParse`]. Input bytes, rows,
//! columns, and the checked-u64 padded cell count are bounded before grid
//! allocation whenever the format makes that possible.
//!
//! ARFF relation metadata is validated but not emitted as a column;
//! attribute names are the columns. Declared numeric/real/integer values
//! become finite numbers, other values remain strings, and unquoted `?`
//! or empty fields are null. Short rows are padded; wide rows are errors.
//!
//! GeoJSON emits `id`, `geom_type`, `wkt`, `lon`, and `lat`, followed by
//! the sorted union of property names; collisions with those base names are
//! rejected. JSON scalars retain their types; arrays/objects become bounded
//! compact JSON strings. Geometry conversion supports the six coordinate
//! geometry types and GeometryCollection. Positions need at least two
//! elements: the first two must be finite WGS84 lon/lat numbers; altitude
//! and additional elements are ignored, and WKT remains two-dimensional.
//! Each WKT and the aggregate WKT size are capped at [`MAX_IMPORT_BYTES`]
//! bytes; each geometry is capped at [`MAX_TOTAL_CELLS`] positions and
//! collections at eight nesting levels. `lon`/`lat` are the vertex mean
//! (null for null/empty geometry). Unsupported types, bad positions, and
//! malformed nesting are errors.
//!
//! VCF keeps the tab header names (including `#CHROM`) and row order;
//! POS/QUAL are finite numbers and empty/`.` fields are null. GFF3 emits
//! the nine standard lowercase core columns plus `ID`, `Name`, and `Parent`.
//! Start/end/score are finite numbers, `.`/empty fields are null, and
//! attribute keys/values are percent-decoded. FASTA content is ignored.
//! Valid schema-only inputs, including an empty FeatureCollection or GFF3
//! without feature rows, return zero-row grids.

use std::collections::{BTreeSet, HashSet};

use serde_json::Value;

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

const ARFF: &str = "ARFF";
const GEOJSON: &str = "GeoJSON";
const VCF: &str = "VCF";
const GFF3: &str = "GFF3";
const GEO_BASE_COLS: [&str; 5] = ["id", "geom_type", "wkt", "lon", "lat"];
const GFF_COLS: [&str; 12] = [
    "seqid",
    "source",
    "type",
    "start",
    "end",
    "score",
    "strand",
    "phase",
    "attributes",
    "ID",
    "Name",
    "Parent",
];
/// Maximum nested GeometryCollection levels accepted by the WKT writer.
const MAX_GEO_DEPTH: usize = 8;
/// Maximum positions written for one geometry.
const MAX_GEO_COORDS: usize = MAX_TOTAL_CELLS as usize;
/// Maximum UTF-8 bytes in one generated WKT value.
const MAX_WKT_BYTES: usize = MAX_IMPORT_BYTES;

fn err(fmt: &str, msg: impl std::fmt::Display) -> RefineError {
    RefineError::CsvParse(format!("{fmt} error: {msg}"))
}

fn check_bytes(fmt: &str, input: &str) -> Result<(), RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(err(
            fmt,
            format!(
                "input exceeds the byte limit of {MAX_IMPORT_BYTES} (got {})",
                input.len()
            ),
        ));
    }
    Ok(())
}

fn check_budget(fmt: &str, rows: usize, cols: usize) -> Result<(), RefineError> {
    if cols > MAX_COLUMNS {
        return Err(err(
            fmt,
            format!("import exceeds the columns limit of {MAX_COLUMNS} (got {cols})"),
        ));
    }
    if rows > MAX_IMPORT_ROWS {
        return Err(err(
            fmt,
            format!("import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {rows})"),
        ));
    }
    let row_count = u64::try_from(rows).map_err(|_| err(fmt, "row count does not fit u64"))?;
    let col_count = u64::try_from(cols).map_err(|_| err(fmt, "column count does not fit u64"))?;
    let cells = row_count
        .checked_mul(col_count)
        .ok_or_else(|| err(fmt, "cell count overflows u64"))?;
    if cells > MAX_TOTAL_CELLS {
        return Err(err(
            fmt,
            format!("import exceeds the total cells limit of {MAX_TOTAL_CELLS} (got {cells})"),
        ));
    }
    Ok(())
}

fn make_grid(fmt: &str, cols: Vec<String>, rows: Vec<Row>) -> Result<Grid, RefineError> {
    check_budget(fmt, rows.len(), cols.len())?;
    let model = ColumnModel::new(cols).map_err(|e| err(fmt, e))?;
    Grid::with_rows(model, rows).map_err(|e| err(fmt, e))
}

fn strip_bom(input: &str) -> &str {
    input.strip_prefix('\u{feff}').unwrap_or(input)
}

fn text_cell(raw: &str, dot_null: bool) -> CellValue {
    if raw.is_empty() || (dot_null && raw == ".") {
        CellValue::Null
    } else {
        CellValue::String(raw.to_string())
    }
}

fn opt_text(txt: Option<String>) -> CellValue {
    match txt {
        Some(txt) => text_cell(&txt, true),
        None => CellValue::Null,
    }
}

fn num_cell(
    raw: &str,
    fmt: &str,
    line: usize,
    col: &str,
    dot_null: bool,
) -> Result<CellValue, RefineError> {
    if raw.is_empty() || (dot_null && raw == ".") {
        return Ok(CellValue::Null);
    }
    let num = raw
        .parse::<f64>()
        .map_err(|_| err(fmt, format!("line {line}: invalid {col} number")))?;
    if !num.is_finite() {
        return Err(err(fmt, format!("line {line}: non-finite {col} number")));
    }
    Ok(CellValue::Number(num))
}

fn tab_fields<'a>(line: &'a str, fmt: &str, max: usize) -> Result<Vec<&'a str>, RefineError> {
    let mut fields = Vec::new();
    for field in line.split('\t') {
        if fields.len() >= max {
            return Err(err(
                fmt,
                format!("too many tab fields (maximum {max})"),
            ));
        }
        fields.push(field);
    }
    Ok(fields)
}

// ----- ARFF ---------------------------------------------------------------

#[derive(Clone, Copy)]
enum ArffKind {
    Number,
    Text,
}

struct ArffAttr {
    name: String,
    kind: ArffKind,
}

struct ArffField {
    txt: String,
    quoted: bool,
}

fn unescape_char(ch: char) -> char {
    match ch {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        _ => ch,
    }
}

fn parse_quoted(txt: &str) -> Result<(String, usize), RefineError> {
    let mut iter = txt.char_indices().peekable();
    let Some((_, quote)) = iter.next() else {
        return Err(err(ARFF, "empty quoted value"));
    };
    if quote != '\'' && quote != '"' {
        return Err(err(ARFF, "expected a quoted value"));
    }
    let mut out = String::new();
    let mut escaped = false;
    while let Some((idx, ch)) = iter.next() {
        if escaped {
            out.push(unescape_char(ch));
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == quote {
            if iter.peek().map(|(_, next)| *next) == Some(quote) {
                iter.next();
                out.push(quote);
            } else {
                return Ok((out, idx + ch.len_utf8()));
            }
        } else {
            out.push(ch);
        }
    }
    Err(err(ARFF, "unclosed quoted value or trailing escape"))
}

fn unescape_arff(txt: &str) -> Result<String, RefineError> {
    let mut iter = txt.chars();
    let mut out = String::new();
    while let Some(ch) = iter.next() {
        if ch == '\\' {
            let next = iter
                .next()
                .ok_or_else(|| err(ARFF, "trailing escape in unquoted value"))?;
            out.push(unescape_char(next));
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

fn arff_content(line: &str) -> Result<&str, RefineError> {
    let mut iter = line.char_indices().peekable();
    let mut quote = None;
    let mut escaped = false;
    while let Some((idx, ch)) = iter.next() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                if iter.peek().map(|(_, next)| *next) == Some(q) {
                    iter.next();
                } else {
                    quote = None;
                }
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '%' => return Ok(&line[..idx]),
            _ => {}
        }
    }
    if escaped || quote.is_some() {
        Err(err(ARFF, "unclosed quote or trailing escape"))
    } else {
        Ok(line)
    }
}

fn split_arff_fields(line: &str, max: usize) -> Result<Vec<&str>, RefineError> {
    let mut fields = Vec::new();
    let mut start = 0usize;
    let mut quote = None;
    let mut escaped = false;
    let mut iter = line.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                if iter.peek().map(|(_, next)| *next) == Some(q) {
                    iter.next();
                } else {
                    quote = None;
                }
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            ',' => {
                if fields.len() >= max {
                    return Err(err(ARFF, format!("too many data fields (maximum {max})")));
                }
                fields.push(&line[start..idx]);
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    if escaped || quote.is_some() {
        return Err(err(ARFF, "unclosed quote or trailing escape"));
    }
    if fields.len() >= max {
        return Err(err(ARFF, format!("too many data fields (maximum {max})")));
    }
    fields.push(&line[start..]);
    Ok(fields)
}

fn parse_arff_field(raw: &str) -> Result<ArffField, RefineError> {
    let txt = raw.trim();
    if txt.is_empty() {
        return Ok(ArffField {
            txt: String::new(),
            quoted: false,
        });
    }
    if txt.starts_with('\'') || txt.starts_with('"') {
        let (value, used) = parse_quoted(txt)?;
        if !txt[used..].trim().is_empty() {
            return Err(err(ARFF, "characters after a quoted value"));
        }
        return Ok(ArffField {
            txt: value,
            quoted: true,
        });
    }
    if txt.contains('\'') || txt.contains('"') {
        return Err(err(ARFF, "quote in an unquoted value"));
    }
    Ok(ArffField {
        txt: unescape_arff(txt)?,
        quoted: false,
    })
}

fn arff_token(txt: &str) -> Result<(String, &str), RefineError> {
    let txt = txt.trim_start();
    if txt.is_empty() {
        return Err(err(ARFF, "missing attribute name"));
    }
    if txt.starts_with('\'') || txt.starts_with('"') {
        let (name, used) = parse_quoted(txt)?;
        return Ok((name, &txt[used..]));
    }
    let mut end = txt.len();
    let mut escaped = false;
    for (idx, ch) in txt.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch.is_whitespace() {
            end = idx;
            break;
        }
    }
    if escaped {
        return Err(err(ARFF, "trailing escape in attribute name"));
    }
    let name = unescape_arff(&txt[..end])?;
    Ok((name, &txt[end..]))
}

fn arff_kind(txt: &str) -> Result<ArffKind, RefineError> {
    let txt = txt.trim();
    if txt.is_empty() {
        return Err(err(ARFF, "missing attribute type"));
    }
    if txt.starts_with('{') {
        if !txt.ends_with('}') {
            return Err(err(ARFF, "unclosed nominal attribute type"));
        }
        return Ok(ArffKind::Text);
    }
    let mut parts = txt.split_whitespace();
    let first = parts.next().unwrap_or("");
    if ["numeric", "real", "integer"]
        .iter()
        .any(|kind| first.eq_ignore_ascii_case(kind))
    {
        if parts.next().is_some() {
            return Err(err(ARFF, "invalid numeric attribute type"));
        }
        Ok(ArffKind::Number)
    } else {
        Ok(ArffKind::Text)
    }
}

fn arff_cell(field: ArffField, kind: ArffKind) -> Result<CellValue, RefineError> {
    if !field.quoted && (field.txt == "?" || field.txt.is_empty()) {
        return Ok(CellValue::Null);
    }
    match kind {
        ArffKind::Text => Ok(CellValue::String(field.txt)),
        ArffKind::Number => {
            let num = field
                .txt
                .parse::<f64>()
                .map_err(|_| err(ARFF, "invalid numeric attribute value"))?;
            if !num.is_finite() {
                return Err(err(ARFF, "non-finite numeric attribute value"));
            }
            Ok(CellValue::Number(num))
        }
    }
}

/// Imports Weka ARFF relation/attribute/data text into a [`Grid`].
pub fn import_arff(input: &str) -> Result<Grid, RefineError> {
    check_bytes(ARFF, input)?;
    let text = strip_bom(input);
    let mut attrs: Vec<ArffAttr> = Vec::new();
    let mut names = HashSet::new();
    let mut relation_seen = false;
    let mut data_seen = false;
    let mut rows = Vec::new();

    for (line_idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let content = arff_content(line)
            .map_err(|_| err(ARFF, format!("line {}: unclosed quote or escape", line_idx + 1)))?;
        let trimmed = content.trim();
        if trimmed.is_empty() {
            continue;
        }

        if !data_seen && trimmed.starts_with('@') {
            let directive = trimmed[1..].trim_start();
            let split = directive
                .find(char::is_whitespace)
                .unwrap_or(directive.len());
            let key = &directive[..split];
            let rest = directive[split..].trim();
            if key.eq_ignore_ascii_case("relation") {
                if relation_seen {
                    return Err(err(ARFF, "duplicate @relation directive"));
                }
                let relation = parse_arff_field(rest)?;
                if relation.txt.is_empty() {
                    return Err(err(ARFF, "empty @relation name"));
                }
                relation_seen = true;
                continue;
            }
            if key.eq_ignore_ascii_case("attribute") {
                let (name, rest) = arff_token(rest)?;
                if name.is_empty() {
                    return Err(err(ARFF, "empty @attribute name"));
                }
                if attrs.len() >= MAX_COLUMNS {
                    return Err(err(
                        ARFF,
                        format!("import exceeds the columns limit of {MAX_COLUMNS}"),
                    ));
                }
                if !names.insert(name.clone()) {
                    return Err(err(ARFF, format!("duplicate attribute name: {name}")));
                }
                let kind = arff_kind(rest)?;
                attrs.push(ArffAttr { name, kind });
                continue;
            }
            if key.eq_ignore_ascii_case("data") {
                if !rest.is_empty() {
                    return Err(err(ARFF, "unexpected text after @data"));
                }
                if !relation_seen {
                    return Err(err(ARFF, "@data before @relation"));
                }
                if attrs.is_empty() {
                    return Err(err(ARFF, "@data requires at least one @attribute"));
                }
                data_seen = true;
                continue;
            }
            return Err(err(ARFF, format!("unknown directive: @{key}")));
        }

        if !data_seen {
            return Err(err(
                ARFF,
                format!("line {}: expected @relation, @attribute, or @data", line_idx + 1),
            ));
        }
        let row_count = rows.len() + 1;
        check_budget(ARFF, row_count, attrs.len())?;
        let fields = split_arff_fields(content, attrs.len())?;
        let mut vals = Vec::with_capacity(attrs.len());
        for (idx, attr) in attrs.iter().enumerate() {
            match fields.get(idx) {
                Some(raw) => vals.push(arff_cell(parse_arff_field(raw)?, attr.kind)?),
                None => vals.push(CellValue::Null),
            }
        }
        rows.push(Row::from_values(vals));
    }

    if !relation_seen {
        return Err(err(ARFF, "missing @relation directive"));
    }
    if !data_seen {
        return Err(err(ARFF, "missing @data directive"));
    }
    let cols = attrs.into_iter().map(|attr| attr.name).collect();
    make_grid(ARFF, cols, rows)
}

// ----- GeoJSON ------------------------------------------------------------

struct WktBuilder {
    txt: String,
    coords: usize,
    sum_lon: f64,
    sum_lat: f64,
}

impl WktBuilder {
    fn new() -> Self {
        Self {
            txt: String::new(),
            coords: 0,
            sum_lon: 0.0,
            sum_lat: 0.0,
        }
    }

    fn push(&mut self, txt: &str) -> Result<(), RefineError> {
        let len = self
            .txt
            .len()
            .checked_add(txt.len())
            .ok_or_else(|| err(GEOJSON, "WKT byte count overflows usize"))?;
        if len > MAX_WKT_BYTES {
            return Err(err(
                GEOJSON,
                format!("WKT exceeds the byte limit of {MAX_WKT_BYTES}"),
            ));
        }
        self.txt.push_str(txt);
        Ok(())
    }

    fn add_position(&mut self, value: &Value) -> Result<(), RefineError> {
        let (lon, lat) = geo_position(value)?;
        let coords = self
            .coords
            .checked_add(1)
            .ok_or_else(|| err(GEOJSON, "geometry coordinate count overflows usize"))?;
        if coords > MAX_GEO_COORDS {
            return Err(err(
                GEOJSON,
                format!("geometry exceeds the coordinate limit of {MAX_GEO_COORDS}"),
            ));
        }
        let sum_lon = self.sum_lon + lon;
        let sum_lat = self.sum_lat + lat;
        if !sum_lon.is_finite() || !sum_lat.is_finite() {
            return Err(err(GEOJSON, "geometry centroid is not finite"));
        }
        self.coords = coords;
        self.sum_lon = sum_lon;
        self.sum_lat = sum_lat;
        self.push(&lon.to_string())?;
        self.push(" ")?;
        self.push(&lat.to_string())
    }

    fn center(&self) -> Result<Option<(f64, f64)>, RefineError> {
        if self.coords == 0 {
            return Ok(None);
        }
        let lon = self.sum_lon / self.coords as f64;
        let lat = self.sum_lat / self.coords as f64;
        if !lon.is_finite() || !lat.is_finite() {
            return Err(err(GEOJSON, "geometry centroid is not finite"));
        }
        Ok(Some((lon, lat)))
    }
}

fn geo_position(value: &Value) -> Result<(f64, f64), RefineError> {
    let pos = value
        .as_array()
        .ok_or_else(|| err(GEOJSON, "geometry position must be an array"))?;
    if pos.len() < 2 {
        return Err(err(
            GEOJSON,
            "geometry position needs at least two elements",
        ));
    }
    let lon = pos
        .first()
        .and_then(Value::as_f64)
        .filter(|num| num.is_finite())
        .ok_or_else(|| err(GEOJSON, "longitude must be a finite number"))?;
    let lat = pos
        .get(1)
        .and_then(Value::as_f64)
        .filter(|num| num.is_finite())
        .ok_or_else(|| err(GEOJSON, "latitude must be a finite number"))?;
    if !(-180.0..=180.0).contains(&lon) || !(-90.0..=90.0).contains(&lat) {
        return Err(err(GEOJSON, "geometry position is outside WGS84 bounds"));
    }
    Ok((lon, lat))
}

fn geo_coords<'a>(
    obj: &'a serde_json::Map<String, Value>,
    kind: &str,
) -> Result<&'a Value, RefineError> {
    obj.get("coordinates")
        .ok_or_else(|| err(GEOJSON, format!("{kind} geometry is missing coordinates")))
}

fn write_positions(
    out: &mut WktBuilder,
    value: &Value,
    min_len: usize,
    wrap: bool,
) -> Result<(), RefineError> {
    let positions = value
        .as_array()
        .ok_or_else(|| err(GEOJSON, "coordinates must be an array"))?;
    if positions.len() < min_len {
        return Err(err(
            GEOJSON,
            format!("coordinate array has fewer than {min_len} positions"),
        ));
    }
    if positions.len() > MAX_GEO_COORDS {
        return Err(err(
            GEOJSON,
            format!("geometry exceeds the coordinate limit of {MAX_GEO_COORDS}"),
        ));
    }
    for (idx, position) in positions.iter().enumerate() {
        if idx > 0 {
            out.push(", ")?;
        }
        if wrap {
            out.push("(")?;
        }
        out.add_position(position)?;
        if wrap {
            out.push(")")?;
        }
    }
    Ok(())
}

fn write_line(out: &mut WktBuilder, value: &Value) -> Result<(), RefineError> {
    out.push("(")?;
    write_positions(out, value, 2, false)?;
    out.push(")")
}

fn write_ring(out: &mut WktBuilder, value: &Value) -> Result<(), RefineError> {
    let ring = value
        .as_array()
        .ok_or_else(|| err(GEOJSON, "polygon ring must be an array"))?;
    if ring.len() < 4 {
        return Err(err(GEOJSON, "polygon ring needs at least four positions"));
    }
    let first = ring
        .first()
        .ok_or_else(|| err(GEOJSON, "polygon ring is empty"))?;
    let last = ring
        .last()
        .ok_or_else(|| err(GEOJSON, "polygon ring is empty"))?;
    let (first_lon, first_lat) = geo_position(first)?;
    let (last_lon, last_lat) = geo_position(last)?;
    if first_lon != last_lon || first_lat != last_lat {
        return Err(err(GEOJSON, "polygon ring is not closed"));
    }
    out.push("(")?;
    write_positions(out, value, 4, false)?;
    out.push(")")
}

fn write_polygon_body(out: &mut WktBuilder, value: &Value) -> Result<(), RefineError> {
    let rings = value
        .as_array()
        .ok_or_else(|| err(GEOJSON, "polygon coordinates must be an array"))?;
    if rings.is_empty() {
        return Err(err(GEOJSON, "polygon has no rings"));
    }
    for (idx, ring) in rings.iter().enumerate() {
        if idx > 0 {
            out.push(", ")?;
        }
        write_ring(out, ring)?;
    }
    Ok(())
}

fn write_geometry(out: &mut WktBuilder, value: &Value, depth: usize) -> Result<(), RefineError> {
    if depth >= MAX_GEO_DEPTH {
        return Err(err(
            GEOJSON,
            format!("geometry nesting exceeds the depth limit of {MAX_GEO_DEPTH}"),
        ));
    }
    let obj = value
        .as_object()
        .ok_or_else(|| err(GEOJSON, "geometry must be an object or null"))?;
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| err(GEOJSON, "geometry type must be a string"))?;
    match kind {
        "Point" => {
            out.push("POINT (")?;
            out.add_position(geo_coords(obj, kind)?)?;
            out.push(")")?;
        }
        "MultiPoint" => {
            out.push("MULTIPOINT (")?;
            write_positions(out, geo_coords(obj, kind)?, 1, true)?;
            out.push(")")?;
        }
        "LineString" => {
            out.push("LINESTRING (")?;
            write_positions(out, geo_coords(obj, kind)?, 2, false)?;
            out.push(")")?;
        }
        "MultiLineString" => {
            let lines = geo_coords(obj, kind)?
                .as_array()
                .ok_or_else(|| err(GEOJSON, "MultiLineString coordinates must be an array"))?;
            if lines.is_empty() {
                return Err(err(GEOJSON, "MultiLineString has no lines"));
            }
            out.push("MULTILINESTRING (")?;
            for (idx, line) in lines.iter().enumerate() {
                if idx > 0 {
                    out.push(", ")?;
                }
                write_line(out, line)?;
            }
            out.push(")")?;
        }
        "Polygon" => {
            out.push("POLYGON (")?;
            write_polygon_body(out, geo_coords(obj, kind)?)?;
            out.push(")")?;
        }
        "MultiPolygon" => {
            let polygons = geo_coords(obj, kind)?
                .as_array()
                .ok_or_else(|| err(GEOJSON, "MultiPolygon coordinates must be an array"))?;
            if polygons.is_empty() {
                return Err(err(GEOJSON, "MultiPolygon has no polygons"));
            }
            out.push("MULTIPOLYGON (")?;
            for (idx, polygon) in polygons.iter().enumerate() {
                if idx > 0 {
                    out.push(", ")?;
                }
                out.push("(")?;
                write_polygon_body(out, polygon)?;
                out.push(")")?;
            }
            out.push(")")?;
        }
        "GeometryCollection" => {
            let geometries = obj
                .get("geometries")
                .and_then(Value::as_array)
                .ok_or_else(|| err(GEOJSON, "GeometryCollection requires a geometries array"))?;
            if geometries.is_empty() {
                out.push("GEOMETRYCOLLECTION EMPTY")?;
            } else {
                out.push("GEOMETRYCOLLECTION (")?;
                for (idx, geometry) in geometries.iter().enumerate() {
                    if idx > 0 {
                        out.push(", ")?;
                    }
                    write_geometry(out, geometry, depth + 1)?;
                }
                out.push(")")?;
            }
        }
        _ => return Err(err(GEOJSON, format!("unsupported geometry type: {kind}"))),
    }
    Ok(())
}

fn geometry_cells(
    value: &Value,
) -> Result<(CellValue, CellValue, CellValue, CellValue), RefineError> {
    if value.is_null() {
        return Ok((
            CellValue::Null,
            CellValue::Null,
            CellValue::Null,
            CellValue::Null,
        ));
    }
    let obj = value
        .as_object()
        .ok_or_else(|| err(GEOJSON, "feature geometry must be an object or null"))?;
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| err(GEOJSON, "geometry type must be a string"))?
        .to_string();
    let mut out = WktBuilder::new();
    write_geometry(&mut out, value, 0)?;
    let center = out.center()?;
    let (lon, lat) = match center {
        Some((lon, lat)) => (CellValue::Number(lon), CellValue::Number(lat)),
        None => (CellValue::Null, CellValue::Null),
    };
    Ok((
        CellValue::String(kind),
        CellValue::String(out.txt),
        lon,
        lat,
    ))
}

struct JsonBuf {
    bytes: Vec<u8>,
}

impl std::io::Write for JsonBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let len = self
            .bytes
            .len()
            .checked_add(buf.len())
            .ok_or_else(|| std::io::Error::other("JSON byte count overflow"))?;
        if len > MAX_IMPORT_BYTES {
            return Err(std::io::Error::other("JSON cell exceeds the byte limit"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn json_cell(value: &Value) -> Result<CellValue, RefineError> {
    match value {
        Value::Null => Ok(CellValue::Null),
        Value::Bool(value) => Ok(CellValue::Boolean(*value)),
        Value::Number(value) => match value.as_f64() {
            Some(num) if num.is_finite() => Ok(CellValue::Number(num)),
            _ => Ok(CellValue::String(value.to_string())),
        },
        Value::String(value) => Ok(CellValue::String(value.clone())),
        Value::Array(_) | Value::Object(_) => {
            let mut buf = JsonBuf { bytes: Vec::new() };
            serde_json::to_writer(&mut buf, value).map_err(|e| err(GEOJSON, e))?;
            let txt = String::from_utf8(buf.bytes).map_err(|e| err(GEOJSON, e))?;
            Ok(CellValue::String(txt))
        }
    }
}

fn feature_obj(value: &Value, idx: usize) -> Result<&serde_json::Map<String, Value>, RefineError> {
    let obj = value
        .as_object()
        .ok_or_else(|| err(GEOJSON, format!("feature {idx} is not an object")))?;
    match obj.get("type").and_then(Value::as_str) {
        Some("Feature") => Ok(obj),
        _ => Err(err(
            GEOJSON,
            format!("feature {idx} has a missing or invalid type"),
        )),
    }
}

fn feature_props(
    obj: &serde_json::Map<String, Value>,
    idx: usize,
) -> Result<Option<&serde_json::Map<String, Value>>, RefineError> {
    match obj.get("properties") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(props)) => Ok(Some(props)),
        Some(_) => Err(err(
            GEOJSON,
            format!("feature {idx} properties must be an object or null"),
        )),
    }
}

/// Imports a serde_json GeoJSON FeatureCollection into a [`Grid`].
pub fn import_geojson(input: &str) -> Result<Grid, RefineError> {
    check_bytes(GEOJSON, input)?;
    let root: Value = serde_json::from_str(strip_bom(input).trim())
        .map_err(|e| err(GEOJSON, e))?;
    let root_obj = root
        .as_object()
        .ok_or_else(|| err(GEOJSON, "root must be a FeatureCollection object"))?;
    if root_obj.get("type").and_then(Value::as_str) != Some("FeatureCollection") {
        return Err(err(GEOJSON, "root type must be FeatureCollection"));
    }
    let features = root_obj
        .get("features")
        .and_then(Value::as_array)
        .ok_or_else(|| err(GEOJSON, "FeatureCollection requires a features array"))?;
    check_budget(GEOJSON, features.len(), GEO_BASE_COLS.len())?;

    let mut prop_names = BTreeSet::new();
    for (idx, feature) in features.iter().enumerate() {
        let obj = feature_obj(feature, idx)?;
        let props = feature_props(obj, idx)?;
        if let Some(props) = props {
            for name in props.keys() {
                if name.is_empty() {
                    return Err(err(GEOJSON, "property names must not be empty"));
                }
                if GEO_BASE_COLS.contains(&name.as_str()) {
                    return Err(err(
                        GEOJSON,
                        format!("property name collides with a base column: {name}"),
                    ));
                }
                if !prop_names.contains(name.as_str()) {
                    let next = prop_names.len() + 1;
                    let cols = GEO_BASE_COLS.len() + next;
                    check_budget(GEOJSON, features.len(), cols)?;
                    prop_names.insert(name.clone());
                }
            }
        }
    }

    let col_count = GEO_BASE_COLS.len() + prop_names.len();
    check_budget(GEOJSON, features.len(), col_count)?;
    let mut cols = Vec::with_capacity(col_count);
    cols.extend(GEO_BASE_COLS.iter().map(|name| (*name).to_string()));
    cols.extend(prop_names.iter().cloned());

    let mut rows = Vec::new();
    let mut wkt_bytes = 0u64;
    for (idx, feature) in features.iter().enumerate() {
        let row_count = rows.len() + 1;
        check_budget(GEOJSON, row_count, col_count)?;
        let obj = feature_obj(feature, idx)?;
        let id = match obj.get("id") {
            Some(value) => json_cell(value)?,
            None => CellValue::Null,
        };
        let geometry = obj
            .get("geometry")
            .ok_or_else(|| err(GEOJSON, format!("feature {idx} is missing geometry")))?;
        let (geom_type, wkt, lon, lat) = geometry_cells(geometry)?;
        if let CellValue::String(txt) = &wkt {
            let added = u64::try_from(txt.len())
                .map_err(|_| err(GEOJSON, "WKT byte count does not fit u64"))?;
            wkt_bytes = wkt_bytes
                .checked_add(added)
                .ok_or_else(|| err(GEOJSON, "aggregate WKT byte count overflows u64"))?;
            if wkt_bytes > MAX_IMPORT_BYTES as u64 {
                return Err(err(
                    GEOJSON,
                    format!("aggregate WKT exceeds the byte limit of {MAX_IMPORT_BYTES}"),
                ));
            }
        }
        let mut vals = Vec::with_capacity(col_count);
        vals.push(id);
        vals.push(geom_type);
        vals.push(wkt);
        vals.push(lon);
        vals.push(lat);
        let props = feature_props(obj, idx)?;
        for name in &prop_names {
            match props.and_then(|props| props.get(name)) {
                Some(value) => vals.push(json_cell(value)?),
                None => vals.push(CellValue::Null),
            }
        }
        rows.push(Row::from_values(vals));
    }
    make_grid(GEOJSON, cols, rows)
}

// ----- VCF ----------------------------------------------------------------

/// Imports VCF meta/header/tab rows into a [`Grid`].
pub fn import_vcf(input: &str) -> Result<Grid, RefineError> {
    check_bytes(VCF, input)?;
    let text = strip_bom(input);
    let mut cols: Vec<String> = Vec::new();
    let mut header_seen = false;
    let mut rows = Vec::new();

    for (line_idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let line_no = line_idx + 1;
        if line.trim().is_empty() || line.starts_with("##") {
            continue;
        }
        if !header_seen {
            let fields = tab_fields(line, VCF, MAX_COLUMNS)?;
            if fields.len() < 8 {
                return Err(err(VCF, format!("line {line_no}: incomplete #CHROM header")));
            }
            let mut names = Vec::with_capacity(fields.len());
            for (idx, field) in fields.iter().enumerate() {
                let name = field.trim();
                if name.is_empty() {
                    return Err(err(VCF, format!("line {line_no}: empty header name")));
                }
                if idx == 0 && name != "#CHROM" {
                    return Err(err(VCF, format!("line {line_no}: expected #CHROM header")));
                }
                names.push(name.to_string());
            }
            check_budget(VCF, 0, names.len())?;
            cols = names;
            header_seen = true;
            continue;
        }
        if line.starts_with('#') {
            return Err(err(VCF, format!("line {line_no}: unexpected comment")));
        }

        let row_count = rows.len() + 1;
        check_budget(VCF, row_count, cols.len())?;
        let fields = tab_fields(line, VCF, cols.len())?;
        if fields.len() != cols.len() {
            return Err(err(
                VCF,
                format!(
                    "line {line_no}: expected {} tab fields, got {}",
                    cols.len(),
                    fields.len()
                ),
            ));
        }
        let mut vals = Vec::with_capacity(cols.len());
        for (idx, raw) in fields.iter().enumerate() {
            if idx == 1 || idx == 5 {
                let name = cols.get(idx).map_or("column", String::as_str);
                vals.push(num_cell(raw, VCF, line_no, name, true)?);
            } else {
                vals.push(text_cell(raw, true));
            }
        }
        rows.push(Row::from_values(vals));
    }

    if !header_seen {
        return Err(err(VCF, "missing #CHROM header"));
    }
    make_grid(VCF, cols, rows)
}

// ----- GFF3 ---------------------------------------------------------------

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(txt: &str) -> Result<String, RefineError> {
    let bytes = txt.as_bytes();
    let mut out = Vec::new();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'%' {
            let high = bytes
                .get(idx + 1)
                .copied()
                .and_then(hex_val)
                .ok_or_else(|| err(GFF3, "invalid percent escape in attributes"))?;
            let low = bytes
                .get(idx + 2)
                .copied()
                .and_then(hex_val)
                .ok_or_else(|| err(GFF3, "invalid percent escape in attributes"))?;
            out.push(high * 16 + low);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8(out).map_err(|_| err(GFF3, "attribute escape is not valid UTF-8"))
}

type GffAttrs = (Option<String>, Option<String>, Option<String>);

fn parse_gff_attrs(raw: &str, line: usize) -> Result<GffAttrs, RefineError> {
    let mut id = None;
    let mut name = None;
    let mut parent = None;
    if raw.is_empty() || raw == "." {
        return Ok((id, name, parent));
    }
    for part in raw.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (key, value) = part.split_once('=').ok_or_else(|| {
            err(GFF3, format!("line {line}: attribute is missing '='"))
        })?;
        let key = percent_decode(key.trim())?;
        let value = percent_decode(value.trim())?;
        if key.is_empty() {
            return Err(err(GFF3, format!("line {line}: empty attribute key")));
        }
        match key.as_str() {
            "ID" => id = Some(value),
            "Name" => name = Some(value),
            "Parent" => parent = Some(value),
            _ => {}
        }
    }
    Ok((id, name, parent))
}

/// Imports GFF3 feature rows and ID/Name/Parent attributes into a [`Grid`].
pub fn import_gff3(input: &str) -> Result<Grid, RefineError> {
    check_bytes(GFF3, input)?;
    let text = strip_bom(input);
    let mut rows = Vec::new();
    for (line_idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let line_no = line_idx + 1;
        let trimmed = line.trim_start();
        if trimmed == "##FASTA"
            || trimmed.starts_with("##FASTA ")
            || trimmed.starts_with("##FASTA\t")
        {
            break;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let row_count = rows.len() + 1;
        check_budget(GFF3, row_count, GFF_COLS.len())?;
        let fields = tab_fields(line, GFF3, 9)?;
        if fields.len() != 9 {
            return Err(err(
                GFF3,
                format!("line {line_no}: expected 9 tab fields, got {}", fields.len()),
            ));
        }
        let mut vals = Vec::with_capacity(GFF_COLS.len());
        for (idx, raw) in fields.iter().enumerate() {
            if idx == 3 || idx == 4 || idx == 5 {
                let name = GFF_COLS.get(idx).copied().unwrap_or("column");
                vals.push(num_cell(raw, GFF3, line_no, name, true)?);
            } else {
                vals.push(text_cell(raw, true));
            }
        }
        let raw_attrs = fields
            .get(8)
            .copied()
            .ok_or_else(|| err(GFF3, format!("line {line_no}: missing attributes")))?;
        let (id, name, parent) = parse_gff_attrs(raw_attrs, line_no)?;
        vals.push(opt_text(id));
        vals.push(opt_text(name));
        vals.push(opt_text(parent));
        rows.push(Row::from_values(vals));
    }
    let cols = GFF_COLS.iter().map(|name| (*name).to_string()).collect();
    make_grid(GFF3, cols, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers ARFF quoting, comments, numeric values, and null sentinels.
    #[test]
    fn arff_quotes_and_nulls() {
        let src = "@relation 'demo relation'\n% comment\n@attribute 'full name' string\n@attribute age numeric\n@data\n'Alice, A.', 42 % inline\n\"Bob % B\", ?\n";
        let grid = import_arff(src).unwrap();
        assert_eq!(grid.rows().len(), 2);
        assert_eq!(grid.column_model().names()[0], "full name");
        assert_eq!(
            grid.rows()[0].get(0).unwrap().value(),
            &CellValue::String("Alice, A.".to_string())
        );
        assert_eq!(
            grid.rows()[0].get(1).unwrap().value(),
            &CellValue::Number(42.0)
        );
        assert_eq!(grid.rows()[1].get(1).unwrap().value(), &CellValue::Null);
        assert!(import_arff("@relation x\n@attribute a string\n@data\n\"open\n").is_err());
    }

    // Covers GeoJSON sorted properties, altitude, typed values, WKT, and bad geometry.
    #[test]
    fn geojson_sorted_props() {
        let src = r#"{"type":"FeatureCollection","features":[{"type":"Feature","id":"a","geometry":{"type":"Point","coordinates":[10,20,305.5,7]},"properties":{"z":null,"a":true,"n":2.5}},{"type":"Feature","id":2,"geometry":null,"properties":{"a":false,"extra":"x"}}]}"#;
        let grid = import_geojson(src).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "id".to_string(),
                "geom_type".to_string(),
                "wkt".to_string(),
                "lon".to_string(),
                "lat".to_string(),
                "a".to_string(),
                "extra".to_string(),
                "n".to_string(),
                "z".to_string(),
            ]
        );
        assert_eq!(
            grid.rows()[0].get(2).unwrap().value(),
            &CellValue::String("POINT (10 20)".to_string())
        );
        assert_eq!(
            grid.rows()[0].get(3).unwrap().value(),
            &CellValue::Number(10.0)
        );
        assert_eq!(
            grid.rows()[0].get(4).unwrap().value(),
            &CellValue::Number(20.0)
        );
        assert_eq!(
            grid.rows()[0].get(5).unwrap().value(),
            &CellValue::Boolean(true)
        );
        assert_eq!(grid.rows()[0].get(8).unwrap().value(), &CellValue::Null);
        assert_eq!(grid.rows()[1].get(7).unwrap().value(), &CellValue::Null);
        assert!(import_geojson(r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[1]},"properties":{}}]}"#).is_err());
    }

    // Covers VCF meta skipping, tab widths, numeric cells, and null dots.
    #[test]
    fn vcf_tabs_and_nulls() {
        let src = "##fileformat=VCFv4.2\n#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\nchr1\t1\t.\tA\tC\t.\tPASS\t.\nchr2\t2\trs1\tG\tT\t9.5\tq10\t.\n";
        let grid = import_vcf(src).unwrap();
        assert_eq!(grid.column_model().names()[0], "#CHROM");
        assert_eq!(grid.rows().len(), 2);
        assert_eq!(grid.rows()[0].get(2).unwrap().value(), &CellValue::Null);
        assert_eq!(grid.rows()[0].get(5).unwrap().value(), &CellValue::Null);
        assert_eq!(
            grid.rows()[1].get(5).unwrap().value(),
            &CellValue::Number(9.5)
        );
        assert!(import_vcf("#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\nchr1\t1\n").is_err());
    }

    // Covers GFF3 attributes, FASTA skipping, nulls, and malformed rows.
    #[test]
    fn gff3_attrs_and_malformed() {
        let src = "##gff-version 3\n# comment\nchr1\tsrc\tgene\t1\t100\t.\t+\t.\tID=g1;Name=Gene%20One;Parent=p1\n##FASTA\n>chr1\nAAAA\n";
        let grid = import_gff3(src).unwrap();
        assert_eq!(grid.rows().len(), 1);
        assert_eq!(grid.column_model().names().len(), 12);
        assert_eq!(
            grid.rows()[0].get(10).unwrap().value(),
            &CellValue::String("Gene One".to_string())
        );
        assert_eq!(grid.rows()[0].get(5).unwrap().value(), &CellValue::Null);
        assert!(import_gff3("chr1\tbad\n").is_err());
        assert!(import_gff3("chr1\ts\tgene\t1\t2\t.\t+\t.\tID\n").is_err());
    }
}
