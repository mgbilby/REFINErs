//! RDF export mapping and N-Triples rendering (#4518).
//!
//! The grid-to-RDF mapping lives here in the core so the importers
//! and the exporters share one definition; refiners-export's
//! `rdf_exporter` renders it (or calls [`grid_to_ntriples`]
//! directly). This batch implements the N-Triples syntax only — the
//! simplest RDF serialization — as a pure `Grid -> String` function.
//!
//! # The mapping (shared contract with [`crate::importer::import_rdf`])
//!
//! One triple per cell, row-major (rows in order, columns in order
//! within a row):
//!
//! | RDF term | Mapping |
//! |---|---|
//! | subject | the row's **key column** cell (the column model's key
//!   index), rendered as text and appended to
//!   [`RdfExportOptions::subject_prefix`], IRI-escaped; a row whose
//!   key cell is blank gets a blank-node subject `_:row{N}` (N = the
//!   0-based row index) so no data is silently dropped |
//! | predicate | the column name appended to
//!   [`RdfExportOptions::predicate_prefix`], IRI-escaped — **all**
//!   columns emit triples, including the key column (its triple is
//!   redundant with the subject but keeps the mapping total) |
//! | object | the cell's rendered text (the same rendering the CSV/
//!   JSON exporters use) as a **plain string literal**, N-Triples
//!   escaped |
//!
//! Cells that are blank (null or empty string) or errors emit **no**
//! triple. Documented deviations from a fully-typed mapping: no
//! datatype inference (numbers and booleans are plain literals — this
//! avoids f64 lexical-space questions in xsd:decimal/double), no
//! language tags, and recon/ext data are not exported.
//!
//! The mapping is deliberately close to the RDF importer's inverse
//! ([`crate::importer::import_rdf`]: one row per subject, one column
//! per predicate, object text in cells), but a round-trip is not
//! identity: the importer keys columns by full predicate URI and
//! treats the subject as a separate key column.
//!
//! `subject_prefix` / `predicate_prefix` are caller configuration and
//! must be valid IRI prefixes (they are wrapped in `<>` verbatim);
//! the default prefixes are placeholders meant to be replaced.
//!
//! # Serializer-based writers (Turtle, RDF/XML, JSON-LD)
//!
//! [`grid_to_turtle`], [`grid_to_rdfxml`] and [`grid_to_jsonld`]
//! render the same mapping through the oxigraph-ecosystem
//! serializers (`oxttl`, `oxrdfxml`, `oxjsonld`), and [`grid_to_rdf`]
//! dispatches on an [`RdfSyntax`]. Unlike [`grid_to_ntriples`] they
//! return `Result`: IRI validation and serializer I/O failures
//! surface as [`RefineError::Expression`] with an
//! `RDF export error:` prefix.
//!
//! **Escaping divergence (deliberate):** the direct N-Triples
//! renderer escapes IRI-unsafe characters as `\uXXXX` escapes inside
//! `<>`. Those escapes are N-Triples *syntax*, not IRI text, so they
//! cannot be handed to the serializers' validated `NamedNode`
//! constructors. The serializer-based writers instead percent-encode
//! unsafe characters (and `%` itself, plus `[` `]` which RFC 3987
//! only allows in IP-literal hosts) in the appended key-cell /
//! column-name text, keeping RFC 3987 `ucschar` non-ASCII raw. The
//! two paths therefore render the same logical mapping but
//! byte-different IRIs for inputs containing unsafe characters;
//! unifying them is an owner decision and [`grid_to_ntriples`] is
//! intentionally not migrated.
//!
//! RDF/XML cannot represent a predicate whose IRI splits into an
//! empty XML-name local part (e.g. a digit-leading column name under
//! the default prefix): the serializer would emit an invalid element
//! name without erroring, so [`grid_to_rdfxml`] pre-validates every
//! predicate IRI (mirroring the serializer's private split) and
//! fails loud. JSON-LD buffers the whole document in memory until
//! the serializer finishes; very large grids should prefer the
//! N-Triples or Turtle paths.

use std::fmt::Write as _;

use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;
use oxrdf::{BlankNode, Literal, NamedNode, NamedOrBlankNode, Triple};

/// Options controlling the RDF renderers ([`grid_to_ntriples`],
/// [`grid_to_turtle`], [`grid_to_rdfxml`], [`grid_to_jsonld`] and
/// through them [`grid_to_rdf`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RdfExportOptions {
    /// IRI prefix for row subjects; the escaped key-cell text is
    /// appended to it. Default `http://example.org/resource/`.
    pub subject_prefix: String,
    /// IRI prefix for predicates; the escaped column name is appended
    /// to it. Default `http://example.org/property/`.
    pub predicate_prefix: String,
}

impl Default for RdfExportOptions {
    fn default() -> Self {
        Self {
            subject_prefix: "http://example.org/resource/".to_string(),
            predicate_prefix: "http://example.org/property/".to_string(),
        }
    }
}

/// Borrows a cell's rendered text without allocating for `String`,
/// `Date`, `Error`, or `Boolean`; numbers format into `num_buf`.
fn cell_display<'a>(value: &'a CellValue, num_buf: &'a mut String) -> &'a str {
    match value {
        CellValue::Null => "",
        CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => s.as_str(),
        CellValue::Boolean(b) => {
            if *b {
                "true"
            } else {
                "false"
            }
        }
        CellValue::Number(n) => {
            num_buf.clear();
            let _ = write!(num_buf, "{n}");
            num_buf.as_str()
        }
    }
}

/// Renders the grid as N-Triples according to the module-doc mapping:
/// one triple per non-blank, non-error cell, one line per triple,
/// each line terminated by `\n`. An empty grid (or a grid with no
/// emittable cells) renders as an empty string.
pub fn grid_to_ntriples(grid: &Grid, options: &RdfExportOptions) -> String {
    let key_col = grid.column_model().key_column_index();
    let names = grid.column_model().names();

    // Pre-escape predicate IRIs once across all rows.
    let predicates: Vec<String> = names
        .iter()
        .map(|name| {
            let mut p = String::with_capacity(options.predicate_prefix.len() + name.len() + 2);
            p.push('<');
            p.push_str(&options.predicate_prefix);
            push_escape_iri(&mut p, name);
            p.push('>');
            p
        })
        .collect();

    let est = grid
        .len()
        .saturating_mul(names.len())
        .saturating_mul(80);
    let mut out = String::with_capacity(est);
    let mut subject_buf = String::with_capacity(options.subject_prefix.len() + 48);
    let mut num_buf = String::with_capacity(32);

    for (row_index, row) in grid.rows().iter().enumerate() {
        // The subject: the key cell's text under the subject prefix,
        // or a blank node when the key cell is blank.
        let key_value = row.get(key_col).expect("row width invariant").value();
        subject_buf.clear();
        if key_value.is_blank() {
            let _ = write!(subject_buf, "_:row{row_index}");
        } else {
            let key_text = cell_display(key_value, &mut num_buf);
            subject_buf.push('<');
            subject_buf.push_str(&options.subject_prefix);
            push_escape_iri(&mut subject_buf, key_text);
            subject_buf.push('>');
        }
        for (col_index, cell) in row.cells().iter().enumerate() {
            let value = cell.value();
            // Blank and error cells emit no triple.
            if value.is_blank() || value.is_error() {
                continue;
            }
            let text = cell_display(value, &mut num_buf);
            out.push_str(&subject_buf);
            out.push(' ');
            out.push_str(&predicates[col_index]);
            out.push_str(" \"");
            push_escape_literal(&mut out, text);
            out.push_str("\".\n");
        }
    }
    out
}

/// Appends an N-Triples IRI-escaped string directly into `out`
/// (inside `<>`): ASCII alphanumerics and RFC 3987 unreserved/sub-delim
/// punctuation are kept, everything else becomes `\uXXXX` (or
/// `\UXXXXXXXX` for astral characters).
fn push_escape_iri(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            'A'..='Z' | 'a'..='z' | '0'..='9' => out.push(ch),
            '-' | '.' | '_' | '~' | ':' | '/' | '?' | '#' | '[' | ']' | '@' | '!' | '$' | '&'
            | '\'' | '(' | ')' | '*' | '+' | ',' | ';' | '=' | '%' => out.push(ch),
            c if (c as u32) < 0x10000 => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => {
                let _ = write!(out, "\\U{:08X}", c as u32);
            }
        }
    }
}

/// Appends an N-Triples plain-literal-escaped string directly into `out`
/// (inside `""`): `\`, `"`, newline, carriage return and tab get their
/// short escapes, other control characters become `\u00XX`; non-ASCII
/// text is kept raw (N-Triples is UTF-8).
fn push_escape_literal(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) == 0x7F => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
}

/// RDF serialization syntaxes accepted by [`grid_to_rdf`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RdfSyntax {
    /// N-Triples, rendered by the direct [`grid_to_ntriples`]
    /// (infallible; the dispatcher wraps it in `Ok`).
    NTriples,
    /// Turtle, rendered by `oxttl::TurtleSerializer`.
    Turtle,
    /// RDF/XML, rendered by `oxrdfxml::RdfXmlSerializer`.
    RdfXml,
    /// JSON-LD, rendered by `oxjsonld::JsonLdSerializer`.
    JsonLd,
}

/// Renders the grid in `syntax` according to the module-doc mapping,
/// dispatching to [`grid_to_ntriples`], [`grid_to_turtle`],
/// [`grid_to_rdfxml`] or [`grid_to_jsonld`].
pub fn grid_to_rdf(
    grid: &Grid,
    options: &RdfExportOptions,
    syntax: RdfSyntax,
) -> Result<String, RefineError> {
    match syntax {
        RdfSyntax::NTriples => Ok(grid_to_ntriples(grid, options)),
        RdfSyntax::Turtle => grid_to_turtle(grid, options),
        RdfSyntax::RdfXml => grid_to_rdfxml(grid, options),
        RdfSyntax::JsonLd => grid_to_jsonld(grid, options),
    }
}

/// Renders the grid as Turtle according to the module-doc mapping.
///
/// Full `<IRI>` forms are emitted (no prefix compression), so the
/// output parses back to exactly the triple stream of
/// `grid_triple_stream`. IRI validation and serializer failures
/// are reported as [`RefineError::Expression`] with an
/// `RDF export error:` prefix.
pub fn grid_to_turtle(
    grid: &Grid,
    options: &RdfExportOptions,
) -> Result<String, RefineError> {
    let triples = grid_triple_stream(grid, options)?;
    let mut serializer = oxttl::TurtleSerializer::new().for_writer(Vec::new());
    for triple in &triples {
        serializer
            .serialize_triple(triple)
            .map_err(rdf_export_error)?;
    }
    let bytes = serializer.finish().map_err(rdf_export_error)?;
    String::from_utf8(bytes).map_err(rdf_export_error)
}

/// Renders the grid as RDF/XML according to the module-doc mapping.
///
/// Every predicate IRI is pre-validated before serialization: RDF/XML
/// element names must be XML names, and a predicate IRI whose local
/// part (per the serializer's own split rule) is empty — e.g. a
/// digit-leading column name — cannot be represented. Such grids
/// fail loud with [`RefineError::Expression`] instead of silently
/// producing malformed XML. Serializer failures (including reserved
/// RDF syntax terms used as predicates) map to the same error.
pub fn grid_to_rdfxml(
    grid: &Grid,
    options: &RdfExportOptions,
) -> Result<String, RefineError> {
    let triples = grid_triple_stream(grid, options)?;
    validate_rdfxml_predicates(&triples)?;
    let mut serializer = oxrdfxml::RdfXmlSerializer::new().for_writer(Vec::new());
    for triple in &triples {
        serializer
            .serialize_triple(triple)
            .map_err(rdf_export_error)?;
    }
    let bytes = serializer.finish().map_err(rdf_export_error)?;
    String::from_utf8(bytes).map_err(rdf_export_error)
}

/// Renders the grid as JSON-LD according to the module-doc mapping
/// (all triples in the default graph).
///
/// The `oxjsonld` serializer buffers the whole document in memory
/// until it finishes, so peak memory is proportional to the output
/// size; very large grids should prefer [`grid_to_turtle`] or
/// [`grid_to_ntriples`].
pub fn grid_to_jsonld(
    grid: &Grid,
    options: &RdfExportOptions,
) -> Result<String, RefineError> {
    let triples = grid_triple_stream(grid, options)?;
    let mut serializer = oxjsonld::JsonLdSerializer::new().for_writer(Vec::new());
    for triple in &triples {
        serializer
            .serialize_quad(triple.as_ref().in_graph(oxrdf::GraphNameRef::DefaultGraph))
            .map_err(rdf_export_error)?;
    }
    let bytes = serializer.finish().map_err(rdf_export_error)?;
    String::from_utf8(bytes).map_err(rdf_export_error)
}

/// Maps any RDF-export failure to the crate error type, with the
/// `RDF export error:` prefix distinguishing this module's failures
/// from expression-evaluation failures that share the variant.
fn rdf_export_error(error: impl std::fmt::Display) -> RefineError {
    RefineError::Expression(format!("RDF export error: {error}"))
}

/// Builds the owned triple stream shared by the serializer-based
/// writers: the module-doc mapping walked row-major, yielding one
/// [`Triple`] per non-blank, non-error cell (the key column included).
///
/// Subjects are `NamedNode`s under `subject_prefix` (blank key cells
/// become `_:row{N}` blank nodes), predicates are `NamedNode`s under
/// `predicate_prefix`, and objects are plain string literals (the
/// `xsd:string` typed form, which oxrdf normalizes to a simple
/// literal — the same term the parsers produce for `"text"`).
/// Appended text is sanitized with [`push_sanitized_iri_text`]; invalid
/// prefixes or unsanitizable input surface as
/// [`RefineError::Expression`].
fn grid_triple_stream(
    grid: &Grid,
    options: &RdfExportOptions,
) -> Result<Vec<Triple>, RefineError> {
    let key_col = grid.column_model().key_column_index();
    let names = grid.column_model().names();

    // Pre-build validated predicate NamedNodes once across all rows.
    let mut predicates: Vec<NamedNode> = Vec::with_capacity(names.len());
    let mut iri_buf = String::with_capacity(options.predicate_prefix.len() + 64);
    for name in names {
        iri_buf.clear();
        iri_buf.push_str(&options.predicate_prefix);
        push_sanitized_iri_text(&mut iri_buf, name);
        predicates.push(NamedNode::new(iri_buf.as_str()).map_err(rdf_export_error)?);
    }

    let mut triples = Vec::with_capacity(grid.len().saturating_mul(names.len()));
    let mut num_buf = String::with_capacity(32);
    for (row_index, row) in grid.rows().iter().enumerate() {
        // The subject: the key cell's text under the subject prefix,
        // or a blank node when the key cell is blank.
        let key_value = row.get(key_col).expect("row width invariant").value();
        let subject: NamedOrBlankNode = if key_value.is_blank() {
            iri_buf.clear();
            let _ = write!(iri_buf, "row{row_index}");
            BlankNode::new(iri_buf.as_str())
                .map_err(rdf_export_error)?
                .into()
        } else {
            let key_text = cell_display(key_value, &mut num_buf);
            iri_buf.clear();
            iri_buf.push_str(&options.subject_prefix);
            push_sanitized_iri_text(&mut iri_buf, key_text);
            NamedNode::new(iri_buf.as_str())
                .map_err(rdf_export_error)?
                .into()
        };
        for (col_index, cell) in row.cells().iter().enumerate() {
            let value = cell.value();
            // Blank and error cells emit no triple.
            if value.is_blank() || value.is_error() {
                continue;
            }
            let text = cell_display(value, &mut num_buf);
            let object = Literal::new_typed_literal(text, oxrdf::vocab::xsd::STRING);
            triples.push(Triple::new(
                subject.clone(),
                predicates[col_index].clone(),
                object,
            ));
        }
    }
    Ok(triples)
}

/// Appends RFC 3987-sanitized IRI text directly into `out`,
/// percent-encoding invalid UTF-8 bytes without per-byte `format!`.
fn push_sanitized_iri_text(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            'A'..='Z' | 'a'..='z' | '0'..='9' => out.push(ch),
            '-' | '.' | '_' | '~' | '!' | '$' | '&' | '\'' | '(' | ')' | '*' | '+' | ',' | ';'
            | '=' | ':' | '@' | '/' | '?' | '#' => out.push(ch),
            c if is_ucschar(c) => out.push(c),
            c => {
                let mut buf = [0u8; 4];
                for byte in c.encode_utf8(&mut buf).as_bytes() {
                    let _ = write!(out, "%{byte:02X}");
                }
            }
        }
    }
}

/// RFC 3987 `ucschar`: the non-ASCII ranges valid raw in an IRI.
fn is_ucschar(c: char) -> bool {
    matches!(
        c as u32,
        0xA0..=0xD7FF
            | 0xF900..=0xFDCF
            | 0xFDF0..=0xFFEF
            | 0x10000..=0x1FFFD
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
            | 0x40000..=0x4FFFD
            | 0x50000..=0x5FFFD
            | 0x60000..=0x6FFFD
            | 0x70000..=0x7FFFD
            | 0x80000..=0x8FFFD
            | 0x90000..=0x9FFFD
            | 0xA0000..=0xAFFFD
            | 0xB0000..=0xBFFFD
            | 0xC0000..=0xCFFFD
            | 0xD0000..=0xDFFFD
            | 0xE1000..=0xEFFFD
    )
}

/// Pre-validation for [`grid_to_rdfxml`]: every predicate IRI must
/// split (by the serializer's own rule, mirrored in
/// [`rdfxml_split_iri`]) into a non-empty XML-name local part.
/// Hand-rolled because `oxrdfxml`'s split is private; the XML name
/// character classes mirror the XML 1.0 specification exactly.
fn validate_rdfxml_predicates(triples: &[Triple]) -> Result<(), RefineError> {
    for triple in triples {
        let iri = triple.predicate.as_str();
        if rdfxml_split_iri(iri).1.is_empty() {
            return Err(RefineError::Expression(format!(
                "RDF export error: predicate IRI <{iri}> has no XML-name local part and cannot be represented in RDF/XML"
            )));
        }
    }
    Ok(())
}

/// Mirror of `oxrdfxml`'s private `split_iri`: splits an IRI into
/// (namespace, local name) at the last character that is not an XML
/// name character (or is `:`), then at the next XML name-start
/// character. The local part is always a valid XML name when
/// non-empty (it starts with a name-start character and contains
/// only name characters), so emptiness is the failure condition.
fn rdfxml_split_iri(iri: &str) -> (&str, &str) {
    match iri.rfind(|c| !is_xml_name_char(c) || c == ':') {
        Some(position_base) => {
            match iri[position_base..].find(|c| is_xml_name_start_char(c) && c != ':') {
                Some(position_add) => (
                    &iri[..position_base + position_add],
                    &iri[position_base + position_add..],
                ),
                None => (iri, ""),
            }
        }
        None => (iri, ""),
    }
}

/// XML 1.0 `NameStartChar` (mirrors `oxrdfxml`'s private table).
fn is_xml_name_start_char(c: char) -> bool {
    matches!(
        c,
        ':' | 'A'..='Z'
            | '_'
            | 'a'..='z'
            | '\u{00C0}'..='\u{00D6}'
            | '\u{00D8}'..='\u{00F6}'
            | '\u{00F8}'..='\u{02FF}'
            | '\u{0370}'..='\u{037D}'
            | '\u{037F}'..='\u{1FFF}'
            | '\u{200C}'..='\u{200D}'
            | '\u{2070}'..='\u{218F}'
            | '\u{2C00}'..='\u{2FEF}'
            | '\u{3001}'..='\u{D7FF}'
            | '\u{F900}'..='\u{FDCF}'
            | '\u{FDF0}'..='\u{FFFD}'
            | '\u{10000}'..='\u{EFFFF}'
    )
}

/// XML 1.0 `NameChar` (mirrors `oxrdfxml`'s private table).
fn is_xml_name_char(c: char) -> bool {
    is_xml_name_start_char(c)
        || matches!(
            c,
            '-' | '.' | '0'..='9' | '\u{B7}' | '\u{0300}'..='\u{036F}' | '\u{203F}'..='\u{2040}'
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::importer::{import_rdf, RdfFormat, RdfOptions};
    use crate::row::Row;
    use crate::value::CellValue;
    use oxrdf::{NamedOrBlankNode, Term};
    use std::collections::HashSet;

    fn grid(cols: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(cols.iter().map(|s| s.to_string()).collect()).unwrap();
        let rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    // basic mapping one triple per non blank cell
    #[test]
    fn basic_mapping_one_triple_per_non_blank() {
        let g = grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(30.0)],
                vec![CellValue::string("Bob"), CellValue::Null],
            ],
        );
        let out = grid_to_ntriples(&g, &RdfExportOptions::default());
        // Row-major, column order within a row; the key column (name)
        // emits its own triple too; Bob's null age emits nothing.
        assert_eq!(
            out,
            concat!(
                "<http://example.org/resource/Alice> <http://example.org/property/name> \"Alice\".\n",
                "<http://example.org/resource/Alice> <http://example.org/property/age> \"30\".\n",
                "<http://example.org/resource/Bob> <http://example.org/property/name> \"Bob\".\n",
            )
        );
    }

    #[test]
    fn blank_key_cells_get_blank_node_subjects() {
        let g = grid(
            &["key", "v"],
            vec![
                vec![CellValue::Null, CellValue::string("a")],
                vec![CellValue::string(""), CellValue::string("b")],
                vec![CellValue::string("k"), CellValue::string("c")],
            ],
        );
        let out = grid_to_ntriples(&g, &RdfExportOptions::default());
        assert_eq!(
            out,
            concat!(
                "_:row0 <http://example.org/property/v> \"a\".\n",
                "_:row1 <http://example.org/property/v> \"b\".\n",
                "<http://example.org/resource/k> <http://example.org/property/key> \"k\".\n",
                "<http://example.org/resource/k> <http://example.org/property/v> \"c\".\n",
            )
        );
    }

    #[test]
    fn literals_and_iris_are_escaped() {
        let g = grid(
            &["co l", "q"],
            vec![vec![
                CellValue::string("a\"b\\c\nd"),
                CellValue::string("caf\u{e9}"),
            ]],
        );
        let out = grid_to_ntriples(&g, &RdfExportOptions::default());
        // The key cell contains a quote, backslash and newline: the
        // subject IRI escapes them (space-free here), and the literal
        // uses the short escapes. The column name's space becomes
        // \u0020 in the predicate IRI. Non-ASCII stays raw in
        // literals.
        assert_eq!(
            out,
            concat!(
                "<http://example.org/resource/a\\u0022b\\u005Cc\\u000Ad> <http://example.org/property/co\\u0020l> \"a\\\"b\\\\c\\nd\".\n",
                "<http://example.org/resource/a\\u0022b\\u005Cc\\u000Ad> <http://example.org/property/q> \"caf\u{e9}\".\n",
            )
        );
    }

    // error and empty string cells emit no triple
    #[test]
    fn err_and_emp_txt_cells_emit_no_triple() {
        let g = grid(
            &["k", "v"],
            vec![vec![
                CellValue::string("k"),
                CellValue::error("boom"),
            ]],
        );
        let mut g2 = g.clone();
        g2.row_mut(0)
            .unwrap()
            .get_mut(1)
            .unwrap()
            .set_value(CellValue::string(""));
        // Only the key column's own triple is emitted in both cases.
        let expected =
            "<http://example.org/resource/k> <http://example.org/property/k> \"k\".\n";
        assert_eq!(grid_to_ntriples(&g, &RdfExportOptions::default()), expected);
        assert_eq!(grid_to_ntriples(&g2, &RdfExportOptions::default()), expected);
    }

    #[test]
    fn empty_grid_renders_empty() {
        let g = grid(&["a"], vec![]);
        assert_eq!(grid_to_ntriples(&g, &RdfExportOptions::default()), "");
    }

    #[test]
    fn custom_prefixes_are_used_verbatim() {
        let g = grid(&["k"], vec![vec![CellValue::string("x")]]);
        let options = RdfExportOptions {
            subject_prefix: "http://data.example/id/".to_string(),
            predicate_prefix: "http://data.example/prop/".to_string(),
        };
        assert_eq!(
            grid_to_ntriples(&g, &options),
            "<http://data.example/id/x> <http://data.example/prop/k> \"x\".\n"
        );
    }

    // ----- Serializer-based writers ------------------------------------

    fn nn(iri: &str) -> NamedNode {
        NamedNode::new(iri).unwrap()
    }

    fn named(iri: &str) -> NamedOrBlankNode {
        nn(iri).into()
    }

    fn lit(value: &str) -> Term {
        Literal::new_simple_literal(value).into()
    }

    fn parse_turtle(text: &str) -> HashSet<Triple> {
        oxttl::TurtleParser::new()
            .for_slice(text.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
            .into_iter()
            .collect()
    }

    fn parse_rdfxml(text: &str) -> HashSet<Triple> {
        oxrdfxml::RdfXmlParser::new()
            .for_slice(text.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
            .into_iter()
            .collect()
    }

    fn parse_jsonld(text: &str) -> HashSet<Triple> {
        oxjsonld::JsonLdParser::new()
            .for_slice(text.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
            .into_iter()
            .map(|quad| Triple {
                subject: quad.subject,
                predicate: quad.predicate,
                object: quad.object,
            })
            .collect()
    }

    /// The Alice/Bob fixture shared by the parse-back tests: two
    /// rows, one null cell, single-value cells only.
    fn alice_bob_grid() -> Grid {
        grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(30.0)],
                vec![CellValue::string("Bob"), CellValue::Null],
            ],
        )
    }

    fn alice_bob_triples() -> HashSet<Triple> {
        [
            Triple::new(
                named("http://example.org/resource/Alice"),
                nn("http://example.org/property/name"),
                lit("Alice"),
            ),
            Triple::new(
                named("http://example.org/resource/Alice"),
                nn("http://example.org/property/age"),
                lit("30"),
            ),
            Triple::new(
                named("http://example.org/resource/Bob"),
                nn("http://example.org/property/name"),
                lit("Bob"),
            ),
        ]
        .into_iter()
        .collect()
    }

    #[test]
    fn turtle_parse_back_triple_set_equality() {
        let out = grid_to_turtle(&alice_bob_grid(), &RdfExportOptions::default()).unwrap();
        assert_eq!(parse_turtle(&out), alice_bob_triples());
    }

    #[test]
    fn rdfxml_parse_back_triple_set_equality() {
        let out = grid_to_rdfxml(&alice_bob_grid(), &RdfExportOptions::default()).unwrap();
        assert_eq!(parse_rdfxml(&out), alice_bob_triples());
    }

    #[test]
    fn jsonld_parse_back_triple_set_equality() {
        let out = grid_to_jsonld(&alice_bob_grid(), &RdfExportOptions::default()).unwrap();
        assert_eq!(parse_jsonld(&out), alice_bob_triples());
    }

    // turtle and rdfxml parse to the same triple set
    #[test]
    fn turtle_rdfxml_parse_same_triple_set() {
        let g = alice_bob_grid();
        let options = RdfExportOptions::default();
        assert_eq!(
            parse_turtle(&grid_to_turtle(&g, &options).unwrap()),
            parse_rdfxml(&grid_to_rdfxml(&g, &options).unwrap())
        );
    }

    // blank key rows round trip as blank subjects in all formats
    #[test]
    fn blank_key_rows_rt_blank_subjects_fmts() {
        let g = grid(
            &["k", "v"],
            vec![
                vec![CellValue::Null, CellValue::string("a")],
                vec![CellValue::string("k2"), CellValue::string("b")],
            ],
        );
        let options = RdfExportOptions::default();
        let expected_named: HashSet<Triple> = [
            Triple::new(
                named("http://example.org/resource/k2"),
                nn("http://example.org/property/k"),
                lit("k2"),
            ),
            Triple::new(
                named("http://example.org/resource/k2"),
                nn("http://example.org/property/v"),
                lit("b"),
            ),
        ]
        .into_iter()
        .collect();
        // Blank-node labels are document-scoped and may be relabeled
        // on parse, so blank subjects are asserted by count and the
        // named-subject triples by exact set equality.
        let cases: [(&str, HashSet<Triple>); 3] = [
            ("turtle", parse_turtle(&grid_to_turtle(&g, &options).unwrap())),
            ("rdfxml", parse_rdfxml(&grid_to_rdfxml(&g, &options).unwrap())),
            ("jsonld", parse_jsonld(&grid_to_jsonld(&g, &options).unwrap())),
        ];
        for (format, parsed) in cases {
            let blank_count = parsed
                .iter()
                .filter(|t| matches!(&t.subject, NamedOrBlankNode::BlankNode(_)))
                .count();
            assert_eq!(blank_count, 1, "{format}: blank-subject triple count");
            let named_set: HashSet<Triple> = parsed
                .iter()
                .filter(|t| matches!(&t.subject, NamedOrBlankNode::NamedNode(_)))
                .cloned()
                .collect();
            assert_eq!(named_set, expected_named, "{format}: named-subject triples");
        }
    }

    // serializer paths percent encode unsafe iri text
    #[test]
    fn serializer_paths_percent_encode_unsafe() {
        // Key cell `a"b` -> %22; column "co l" -> %20; column "100%"
        // -> %25 (the percent sign itself is encoded); column
        // "a[b" -> %5B (brackets are only valid in IP-literal hosts,
        // which oxiri enforces); column "café" keeps its non-ASCII
        // raw (RFC 3987 ucschar).
        let g = grid(
            &["co l", "100%", "a[b", "caf\u{e9}"],
            vec![vec![
                CellValue::string("a\"b"),
                CellValue::string("v1"),
                CellValue::string("v2"),
                CellValue::string("v3"),
            ]],
        );
        let out = grid_to_turtle(&g, &RdfExportOptions::default()).unwrap();
        let expected: HashSet<Triple> = [
            Triple::new(
                named("http://example.org/resource/a%22b"),
                nn("http://example.org/property/co%20l"),
                lit("a\"b"),
            ),
            Triple::new(
                named("http://example.org/resource/a%22b"),
                nn("http://example.org/property/100%25"),
                lit("v1"),
            ),
            Triple::new(
                named("http://example.org/resource/a%22b"),
                nn("http://example.org/property/a%5Bb"),
                lit("v2"),
            ),
            Triple::new(
                named("http://example.org/resource/a%22b"),
                nn("http://example.org/property/caf\u{e9}"),
                lit("v3"),
            ),
        ]
        .into_iter()
        .collect();
        assert_eq!(parse_turtle(&out), expected);
    }

    // rdfxml rejects predicates without an xml name local part
    #[test]
    fn rdfxml_rej_predicates_wo_xml_name_local() {
        // A digit-leading column name leaves the serializer's IRI
        // split with an empty local part; without pre-validation the
        // serializer would emit an invalid element name silently.
        let g = grid(
            &["k", "123"],
            vec![vec![CellValue::string("x"), CellValue::string("y")]],
        );
        let err = grid_to_rdfxml(&g, &RdfExportOptions::default()).unwrap_err();
        assert!(
            err.to_string().contains("RDF export error"),
            "unexpected error: {err}"
        );

        // A space-containing name is percent-encoded and splits
        // cleanly, so it round-trips.
        let g2 = grid(
            &["k", "co l"],
            vec![vec![CellValue::string("x"), CellValue::string("y")]],
        );
        let out = grid_to_rdfxml(&g2, &RdfExportOptions::default()).unwrap();
        let expected: HashSet<Triple> = [
            Triple::new(
                named("http://example.org/resource/x"),
                nn("http://example.org/property/k"),
                lit("x"),
            ),
            Triple::new(
                named("http://example.org/resource/x"),
                nn("http://example.org/property/co%20l"),
                lit("y"),
            ),
        ]
        .into_iter()
        .collect();
        assert_eq!(parse_rdfxml(&out), expected);
    }

    #[test]
    fn dispatcher_matches_the_direct_renderers() {
        let g = grid(&["k"], vec![vec![CellValue::string("x")]]);
        let options = RdfExportOptions::default();
        assert_eq!(
            grid_to_rdf(&g, &options, RdfSyntax::NTriples).unwrap(),
            grid_to_ntriples(&g, &options)
        );
        assert_eq!(
            grid_to_rdf(&g, &options, RdfSyntax::Turtle).unwrap(),
            grid_to_turtle(&g, &options).unwrap()
        );
        assert_eq!(
            grid_to_rdf(&g, &options, RdfSyntax::RdfXml).unwrap(),
            grid_to_rdfxml(&g, &options).unwrap()
        );
        assert_eq!(
            grid_to_rdf(&g, &options, RdfSyntax::JsonLd).unwrap(),
            grid_to_jsonld(&g, &options).unwrap()
        );
    }

    // empty grid renders empty documents in all formats
    #[test]
    fn emp_grid_renders_emp_docs_in_all_fmts() {
        let g = grid(&["a"], vec![]);
        let options = RdfExportOptions::default();
        assert!(parse_turtle(&grid_to_turtle(&g, &options).unwrap()).is_empty());
        assert!(parse_rdfxml(&grid_to_rdfxml(&g, &options).unwrap()).is_empty());
        assert!(parse_jsonld(&grid_to_jsonld(&g, &options).unwrap()).is_empty());
    }

    // turtle export reimports through import rdf
    #[test]
    fn turtle_expt_reimports_through_imp_rdf() {
        let g = grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(30.0)],
                vec![CellValue::string("Bob"), CellValue::number(25.0)],
            ],
        );
        let out = grid_to_turtle(&g, &RdfExportOptions::default()).unwrap();
        let imported = import_rdf(
            &out,
            &RdfOptions {
                format: RdfFormat::Turtle,
                ..RdfOptions::default()
            },
        )
        .unwrap();
        // The importer keys columns by full predicate IRI with a
        // separate subject column, so the round-trip is not identity
        // (documented in the module docs); the subject values,
        // predicate column names and cell texts must survive.
        assert_eq!(
            imported.column_model().names(),
            &[
                "subject".to_string(),
                "http://example.org/property/name".to_string(),
                "http://example.org/property/age".to_string(),
            ]
        );
        assert_eq!(imported.len(), 2);
        let row0 = imported.row(0).unwrap();
        assert_eq!(
            row0.get(0).unwrap().value(),
            &CellValue::string("http://example.org/resource/Alice")
        );
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::string("30"));
        let row1 = imported.row(1).unwrap();
        assert_eq!(
            row1.get(0).unwrap().value(),
            &CellValue::string("http://example.org/resource/Bob")
        );
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::string("25"));
    }
}
