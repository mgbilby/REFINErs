//! Deterministic synthetic dataset generator, shared by all benchmark
//! targets and mirrored byte-for-byte by `scripts/generate_datasets.sh`
//! (awk). Both sides of the benchmark comparison — the REFINErs criterion
//! benches and the OpenRefine HTTP driver — therefore run on identical
//! CSV data.
//!
//! # Why a hand-rolled PRNG
//!
//! The generator uses the Park-Miller MINSTD LCG
// (`state = (48271 * state) mod 2147483647`, seed `123456789`) instead of
//! the `rand` crate for two reasons: (1) the sequence must be reproducible
//! **identically in awk** (whose numbers are IEEE doubles, so only
//! products below 2^53 stay exact — 48271 * 2^31 ≈ 1.0e14 qualifies),
//! which no Rust crate can guarantee across languages; (2) it is five
//! lines of code. All indexing is done with integer modulo on the raw
//! state, so no floating-point formatting is involved anywhere and the
//! awk and Rust outputs are bit-identical.
//!
//! # Dataset spec (keep in sync with scripts/generate_datasets.sh)
//!
//! - Header: `id,name,email,city,age,score,joined,notes` (8 columns).
//! - PRNG: Park-Miller MINSTD, seed 123456789; **five draws per row**,
//!   taken in the order `s1, s2, s3, s4, s5`.
//! - Row `i` (1-based):
//!   - `id` = `i`.
//!   - `name` = `FIRST[s1 % 40] + " " + LAST[(s1 / 40) % 40]`
//!     (integer division), then:
//!     - if `i % 17 == 0`: blank (`""`) — the else-branch is skipped;
//!     - else if `i % 13 == 0`: padded to `"  " + name + " "`;
//!     - then if `i % 11 == 0` (and non-blank): uppercased.
//!   - `email` = `"user" + i + "@example.com"`, blank if `i % 37 == 0`.
//!   - `city` = `CITIES[s2 % 12]`, blank if `i % 29 == 0`.
//!   - `age` = `18 + (s3 % 73)` (integer 18..=90), blank if `i % 19 == 0`.
//!   - `score` = `cents / 100` + `"."` + two-digit `cents % 100` where
//!     `cents = s4 % 10000`; the string `"N/A"` if `i % 23 == 0`.
//!   - `joined` = `YYYY-MM-DD` with `YYYY = 2020 + i % 5`,
//!     `MM = 1 + i % 12`, `DD = 1 + i % 28`.
//!   - `notes` = `NOTES[s5 % 16]`, blank if `i % 31 == 0`.
//! - No field ever contains a comma, quote or newline, so no CSV quoting
//!   is produced by either generator.
//!
//! The data deliberately exercises the messy-data paths: duplicate names
//! (40x40 name space over up to 1M rows), blank cells in every column,
//! whitespace-padded and uppercased name variants, a non-numeric `"N/A"`
//! in the numeric `score` column, and ISO date strings.

use refiners_core::{import_csv, CsvOptions, Grid};

/// Column names of the generated datasets, in order.
pub const COLUMNS: [&str; 8] = [
    "id", "name", "email", "city", "age", "score", "joined", "notes",
];

pub const COL_ID: usize = 0;
pub const COL_NAME: usize = 1;
pub const COL_EMAIL: usize = 2;
pub const COL_CITY: usize = 3;
pub const COL_AGE: usize = 4;
pub const COL_SCORE: usize = 5;
pub const COL_JOINED: usize = 6;
pub const COL_NOTES: usize = 7;

/// The dataset sizes benchmarked everywhere (rows of data, excluding the
/// header line).
pub const SIZES: [usize; 3] = [10_000, 100_000, 1_000_000];

const SEED: u64 = 123_456_789;
const MODULUS: u64 = 2_147_483_647;
const MULTIPLIER: u64 = 48_271;

const FIRST: [&str; 40] = [
    "james", "mary", "robert", "patricia", "john", "jennifer", "michael", "lindsey", "david",
    "elizabeth", "william", "barbara", "richard", "susan", "joseph", "jessica", "thomas", "sarah",
    "charles", "karen", "christopher", "lisa", "daniel", "nancy", "matthew", "betty", "anthony",
    "margaret", "mark", "sandra", "donald", "ashley", "steven", "kimberly", "paul", "emily",
    "andrew", "donna", "joshua", "michelle",
];

const LAST: [&str; 40] = [
    "smith", "johnson", "williams", "brown", "jones", "garcia", "miller", "davis", "rodriguez",
    "martinez", "hernandez", "lopez", "gonzalez", "wilson", "anderson", "thomas", "taylor", "moore",
    "jackson", "martin", "lee", "perez", "thompson", "white", "harris", "sanchez", "clark",
    "ramirez", "lewis", "robinson", "walker", "young", "allen", "king", "wright", "scott",
    "torres", "nguyen", "hill", "flores",
];

const CITIES: [&str; 12] = [
    "new york",
    "los angeles",
    "chicago",
    "houston",
    "phoenix",
    "philadelphia",
    "san antonio",
    "san diego",
    "dallas",
    "austin",
    "seattle",
    "denver",
];

const NOTES: [&str; 16] = [
    "ok",
    "needs review",
    "duplicate",
    "call back",
    "urgent",
    "paid",
    "pending",
    "shipped",
    "returned",
    "vip",
    "new",
    "legacy",
    "test",
    "sample",
    "archive",
    "misc",
];

/// The Park-Miller MINSTD generator. All outputs are in `1..MODULUS`.
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        assert!(seed >= 1 && seed < MODULUS, "Park-Miller seed out of range");
        Self { state: seed }
    }

    /// Advances the state and returns it (the raw state is used directly
    /// for modulo indexing, exactly like the awk generator).
    pub fn next(&mut self) -> u64 {
        self.state = (MULTIPLIER * self.state) % MODULUS;
        self.state
    }
}

/// Generates the full CSV text (header + `rows` data rows) for a dataset
/// of `rows` data rows. Byte-identical to the awk generator in
/// `scripts/generate_datasets.sh`.
pub fn generate_csv(rows: usize) -> String {
    let mut out = String::with_capacity(rows.saturating_mul(96) + 64);
    out.push_str("id,name,email,city,age,score,joined,notes\n");
    let mut rng = Rng::new(SEED);
    for i in 1..=rows as u64 {
        // Five draws per row, in the documented order.
        let s1 = rng.next();
        let s2 = rng.next();
        let s3 = rng.next();
        let s4 = rng.next();
        let s5 = rng.next();

        // name
        let first = FIRST[(s1 % FIRST.len() as u64) as usize];
        let last = LAST[((s1 / FIRST.len() as u64) % LAST.len() as u64) as usize];
        let mut name = format!("{first} {last}");
        if i % 17 == 0 {
            name.clear();
        } else {
            if i % 13 == 0 {
                name = format!("  {name} ");
            }
            if i % 11 == 0 {
                name = name.to_uppercase();
            }
        }

        // email
        let email = if i % 37 == 0 {
            String::new()
        } else {
            format!("user{i}@example.com")
        };

        // city
        let city = if i % 29 == 0 {
            ""
        } else {
            CITIES[(s2 % CITIES.len() as u64) as usize]
        };

        // age
        let age = if i % 19 == 0 {
            String::new()
        } else {
            (18 + s3 % 73).to_string()
        };

        // score
        let cents = s4 % 10_000;
        let score = if i % 23 == 0 {
            "N/A".to_string()
        } else {
            format!("{}.{:02}", cents / 100, cents % 100)
        };

        // joined
        let joined = format!(
            "{:04}-{:02}-{:02}",
            2020 + i % 5,
            1 + i % 12,
            1 + i % 28
        );

        // notes
        let notes = if i % 31 == 0 {
            ""
        } else {
            NOTES[(s5 % NOTES.len() as u64) as usize]
        };

        out.push_str(&format!(
            "{i},{name},{email},{city},{age},{score},{joined},{notes}\n"
        ));
    }
    out
}

/// Generates the CSV text and imports it into a [`Grid`] with
/// [`CsvOptions::default`] (header row, comma delimiter, number
/// inference on) — the same options the import benchmarks time.
///
/// Setup cost (generation + import) is not part of any timed routine;
/// call this outside the benchmark loop.
pub fn generate_grid(rows: usize) -> Grid {
    import_csv(&generate_csv(rows), &CsvOptions::default())
        .expect("generated CSV must import cleanly with default options")
}

// ----- Derived formats (import_bench extension) -----
//
// The generators below derive JSON / XML / fixed-width text from the
// SAME generated grid ([`generate_grid`]) — no new PRNG data is
// invented, so every format benchmark runs over identical row content.
// They are not mirrored by `scripts/generate_datasets.sh` (which only
// covers the CSV text); they exist purely for the criterion benches.

use refiners_core::{Cell, CellValue};

/// The rendered text of a cell (the same rendering the CSV generator
/// wrote and `text_facet` counts).
fn cell_text(cell: &Cell) -> String {
    cell.value().to_string()
}

/// Appends `s` to `out` as a JSON string literal, with escaping.
fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// JSON text derived from the generated grid: a root array of objects
/// keyed by the dataset column names. Null cells become JSON null,
/// finite Number cells JSON numbers, everything else a JSON string.
/// Imports cleanly with [`JsonOptions::default`] (root array supplies
/// the rows).
pub fn generate_json(rows: usize) -> String {
    let grid = generate_grid(rows);
    let names = grid.column_model().names().to_vec();
    let mut out = String::with_capacity(rows.saturating_mul(128) + 8);
    out.push('[');
    for (i, row) in grid.rows().iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('{');
        for (c, name) in names.iter().enumerate() {
            if c > 0 {
                out.push(',');
            }
            push_json_string(&mut out, name);
            out.push(':');
            let cell = row.get(c).expect("row width invariant");
            match cell.value() {
                CellValue::Null => out.push_str("null"),
                CellValue::Number(n) if n.is_finite() => out.push_str(&n.to_string()),
                other => push_json_string(&mut out, &other.to_string()),
            }
        }
        out.push('}');
    }
    out.push(']');
    out
}

/// Appends `s` to `out` with the XML predefined entities escaped.
fn push_escaped_xml(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
}

/// XML text derived from the generated grid: `<rows>` containing one
/// `<row>` per data row, each with one element per dataset column
/// (tag = column name; null cells render as empty elements). Imports
/// cleanly with [`XmlOptions::default`]'s heuristic (root children all
/// share the `row` tag).
pub fn generate_xml(rows: usize) -> String {
    let grid = generate_grid(rows);
    let names = grid.column_model().names().to_vec();
    let mut out = String::with_capacity(rows.saturating_mul(160) + 16);
    out.push_str("<rows>\n");
    for row in grid.rows() {
        out.push_str("<row>");
        for (c, name) in names.iter().enumerate() {
            let cell = row.get(c).expect("row width invariant");
            out.push('<');
            out.push_str(name);
            out.push('>');
            if !matches!(cell.value(), CellValue::Null) {
                push_escaped_xml(&mut out, &cell_text(cell));
            }
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
        out.push_str("</row>\n");
    }
    out.push_str("</rows>\n");
    out
}

/// Appends one fixed-width line: each cell left-aligned and padded
/// with spaces to its column width.
fn push_fixed_line(out: &mut String, cells: &[String], widths: &[usize]) {
    for (text, w) in cells.iter().zip(widths.iter()) {
        out.push_str(text);
        for _ in text.chars().count()..*w {
            out.push(' ');
        }
    }
    out.push('\n');
}

/// Fixed-width text derived from the generated grid, plus the column
/// widths to pass as [`FixedWidthOptions::column_widths`]. Each column
/// is padded to its widest value (header included) plus two spaces; a
/// header line is emitted first (skip it with `skip_lines: 1`).
pub fn generate_fixed_width(rows: usize) -> (String, Vec<usize>) {
    let grid = generate_grid(rows);
    let names = grid.column_model().names().to_vec();
    let mut widths: Vec<usize> = names.iter().map(|n| n.chars().count() + 2).collect();
    for row in grid.rows() {
        for (c, w) in widths.iter_mut().enumerate() {
            let len = cell_text(row.get(c).expect("row width invariant"))
                .chars()
                .count();
            *w = (*w).max(len + 2);
        }
    }
    let row_width: usize = widths.iter().sum();
    let mut out = String::with_capacity((rows + 1) * (row_width + 1));
    let header: Vec<String> = names.to_vec();
    push_fixed_line(&mut out, &header, &widths);
    for row in grid.rows() {
        let cells: Vec<String> = (0..names.len())
            .map(|c| cell_text(row.get(c).expect("row width invariant")))
            .collect();
        push_fixed_line(&mut out, &cells, &widths);
    }
    (out, widths)
}

// ----- MARC fixtures (marc_bench) -----
//
// Hand-rolled ISO 2709 / MARCXML / MARC-in-JSON writers mirroring the
// vendored `marcrs` 0.1.1 writers structure-for-structure
// (iso2709.rs `write_record_with` UTF-8 path, marcxml.rs
// `write_record`/`write_collection`, marcjson.rs
// `write_record`/`write_collection`). `marcrs` is a refiners-core
// dependency but deliberately NOT a refine-bench dependency (adding it
// would be a new bench-crate dependency);
// these mirrors were verified without compiling: an awk replica of the
// writer round-tripped through an awk replica of `parse_record`, the
// reader replica was checked against marcrs's own hardcoded ISO 2709
// test literal, and the gzip wrapper below was verified with the
// system `gzip -t`/`-d`. Fixture values are plain ASCII, so the NFC
// normalization marcrs applies is the identity here.
//
// Like the derived-format generators above, these are criterion-only:
// `scripts/generate_datasets.sh` mirrors only the CSV text.

/// The fixture record leader (24 bytes; the record-length and
/// base-address positions are recomputed on write, as marcrs does).
const MARC_LEADER: &str = "00000nam a2200000 a 4500";

const MARC_LEADER_LEN: usize = 24;
const MARC_FIELD_TERMINATOR: u8 = 0x1E;
const MARC_SUBFIELD_DELIMITER: u8 = 0x1F;
const MARC_RECORD_TERMINATOR: u8 = 0x1D;

/// Zero-pads `value` to `width` decimal digits and appends it
/// (mirrors marcrs's `push_number`).
fn push_padded_number(out: &mut Vec<u8>, value: usize, width: usize) {
    let text = value.to_string();
    for _ in text.len()..width {
        out.push(b'0');
    }
    out.extend_from_slice(text.as_bytes());
}

/// Appends one ISO 2709 directory entry: tag (3) + field length (4,
/// including the field terminator) + start offset (5, relative to the
/// base address).
fn push_directory_entry(directory: &mut Vec<u8>, tag: &str, length: usize, start: usize) {
    directory.extend_from_slice(tag.as_bytes());
    push_padded_number(directory, length, 4);
    push_padded_number(directory, start, 5);
}

/// Appends one fixture record as ISO 2709 (UTF-8), mirroring
/// `marcrs::iso2709::write_record_with`'s UTF-8 path: field data plus
/// a 0x1E terminator each, a 12-bytes-per-field directory closed by
/// its own 0x1E, and a leader whose record-length (0..5), encoding
/// (9, `a` = UTF-8) and base-address (12..17) positions are recomputed
/// from the bytes actually written. The record ends with 0x1D.
///
/// Fixture shape (4 imported columns): `001` control field, `245`
/// data field (indicators 1/0, subfields `a` title + `c` author) and
/// `650` data field (blank indicators, subfield `a` subject).
fn push_marc_iso2709_record(out: &mut Vec<u8>, index: usize) {
    let control = format!("ocm{index:07}");
    let title = format!("Title {index}");
    let author = format!("Anon. {index}");
    let subject = format!("Subject {index}");

    let mut body: Vec<u8> = Vec::new();
    let mut directory: Vec<u8> = Vec::new();

    // 001 control field.
    let start = body.len();
    body.extend_from_slice(control.as_bytes());
    body.push(MARC_FIELD_TERMINATOR);
    push_directory_entry(&mut directory, "001", body.len() - start, start);

    // 245 data field, indicators 1/0, subfields a + c.
    let start = body.len();
    body.push(b'1');
    body.push(b'0');
    body.push(MARC_SUBFIELD_DELIMITER);
    body.push(b'a');
    body.extend_from_slice(title.as_bytes());
    body.push(MARC_SUBFIELD_DELIMITER);
    body.push(b'c');
    body.extend_from_slice(author.as_bytes());
    body.push(MARC_FIELD_TERMINATOR);
    push_directory_entry(&mut directory, "245", body.len() - start, start);

    // 650 data field, blank indicators, subfield a.
    let start = body.len();
    body.push(b' ');
    body.push(b' ');
    body.push(MARC_SUBFIELD_DELIMITER);
    body.push(b'a');
    body.extend_from_slice(subject.as_bytes());
    body.push(MARC_FIELD_TERMINATOR);
    push_directory_entry(&mut directory, "650", body.len() - start, start);

    directory.push(MARC_FIELD_TERMINATOR);
    let base = MARC_LEADER_LEN + directory.len();
    let total = base + body.len() + 1;

    let mut leader: Vec<u8> = MARC_LEADER.bytes().collect();
    leader.resize(MARC_LEADER_LEN, b' ');
    let mut number = Vec::new();
    push_padded_number(&mut number, total, 5);
    leader[0..5].copy_from_slice(&number);
    leader[9] = b'a'; // UTF-8 (marcrs: MARC-8 writes a blank here)
    number.clear();
    push_padded_number(&mut number, base, 5);
    leader[12..17].copy_from_slice(&number);

    out.extend_from_slice(&leader);
    out.extend_from_slice(&directory);
    out.extend_from_slice(&body);
    out.push(MARC_RECORD_TERMINATOR);
}

/// ISO 2709 bytes for `records` fixture records, concatenated (each
/// record terminated by 0x1D) — the streaming shape `import_marc`
/// reads with `MarcFormat::Iso2709`.
pub fn generate_marc_iso2709(records: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(records.saturating_mul(128));
    for index in 1..=records {
        push_marc_iso2709_record(&mut out, index);
    }
    out
}

/// MARCXML (Library of Congress slim schema) text for `records`
/// fixture records — the whole-document shape `import_marc` reads
/// with `MarcFormat::MarcXml`. Mirrors `marcrs::marcxml`'s
/// `write_collection`/`write_record` element structure (same fixture
/// fields as [`generate_marc_iso2709`]).
pub fn generate_marc_xml(records: usize) -> String {
    let mut out = String::with_capacity(records.saturating_mul(256) + 64);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<collection xmlns=\"http://www.loc.gov/MARC21/slim\">\n");
    for index in 1..=records {
        out.push_str("<record>\n  <leader>");
        out.push_str(MARC_LEADER);
        out.push_str("</leader>\n  <controlfield tag=\"001\">");
        out.push_str(&format!("ocm{index:07}"));
        out.push_str("</controlfield>\n  <datafield tag=\"245\" ind1=\"1\" ind2=\"0\">\n    <subfield code=\"a\">");
        out.push_str(&format!("Title {index}"));
        out.push_str("</subfield>\n    <subfield code=\"c\">");
        out.push_str(&format!("Anon. {index}"));
        out.push_str("</subfield>\n  </datafield>\n  <datafield tag=\"650\" ind1=\" \" ind2=\" \">\n    <subfield code=\"a\">");
        out.push_str(&format!("Subject {index}"));
        out.push_str("</subfield>\n  </datafield>\n</record>\n");
    }
    out.push_str("</collection>\n");
    out
}

/// MARC-in-JSON text for `records` fixture records — a top-level array
/// of record objects, the whole-document shape `import_marc` reads
/// with `MarcFormat::MarcJson`. Mirrors `marcrs::marcjson`'s
/// `write_collection`/`write_record` shape (same fixture fields as
/// [`generate_marc_iso2709`]).
pub fn generate_marc_json(records: usize) -> String {
    let mut out = String::with_capacity(records.saturating_mul(256) + 8);
    out.push_str("[\n");
    for index in 1..=records {
        if index > 1 {
            out.push_str(",\n");
        }
        out.push_str("{\"leader\":");
        push_json_string(&mut out, MARC_LEADER);
        out.push_str(",\"fields\":[{\"001\":");
        push_json_string(&mut out, &format!("ocm{index:07}"));
        out.push_str("},{\"245\":{\"ind1\":\"1\",\"ind2\":\"0\",\"subfields\":[{\"a\":");
        push_json_string(&mut out, &format!("Title {index}"));
        out.push_str("},{\"c\":");
        push_json_string(&mut out, &format!("Anon. {index}"));
        out.push_str("}]}},{\"650\":{\"ind1\":\" \",\"ind2\":\" \",\"subfields\":[{\"a\":");
        push_json_string(&mut out, &format!("Subject {index}"));
        out.push_str("}]}}]}");
    }
    out.push_str("\n]\n");
    out
}

/// IEEE CRC-32 (reflected, polynomial 0xEDB88320) — the gzip trailer
/// checksum. Bitwise rather than table-driven: fixtures are built once
/// outside the timed loops, so the slower bit loop is irrelevant.
/// Verified against the standard check value CRC-32("123456789") =
/// 0xCBF43926.
fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Wraps `data` in a gzip member built from STORED (uncompressed)
/// deflate blocks — RFC 1951 stored blocks inside the RFC 1952 header
/// and trailer. Hand-rolled instead of `flate2` because refine-bench
/// deliberately carries no compression dependency (flagged to the
/// Note: `flate2::write::GzEncoder` can replace this function
/// if the owner prefers). Stored blocks are valid deflate, so any
/// decoder — including the bounded `flate2::read::MultiGzDecoder`
/// `import_marc` uses for `.mrc.gz` inputs — reads the result.
/// Deterministic (zero mtime, OS=3); verified with the system
/// `gzip -t`/`-d` round-trip, including multi-block payloads.
pub fn gzip_store(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 65_535 * 5 + 18);
    // Header: magic, CM=deflate, FLG=0, MTIME=0, XFL=0, OS=3 (Unix).
    out.extend_from_slice(&[0x1F, 0x8B, 0x08, 0x00, 0, 0, 0, 0, 0, 3]);
    let mut pos = 0;
    loop {
        let end = (pos + 65_535).min(data.len());
        let chunk = &data[pos..end];
        let final_block = end == data.len();
        // BFINAL in bit 0, BTYPE=00 (stored); the remaining 5 bits of
        // the header byte are padding, so the block starts aligned.
        out.push(if final_block { 0x01 } else { 0x00 });
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
        pos = end;
        if final_block {
            break;
        }
    }
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

// ----- Project-archive grid JSON (project_json_bench) -----

/// The generated grid with every third row flagged and every fifth
/// row starred — the reserved row-metadata state
/// (`Row::set_flagged`/`Row::set_starred`) that the JSON exporter
/// emits as extra row-object keys and `parse_project_grid_json`
/// strips back out.
pub fn generate_flagged_grid(rows: usize) -> Grid {
    let mut grid = generate_grid(rows);
    for i in 0..grid.len() {
        let row = grid.row_mut(i).expect("row index invariant");
        if i % 3 == 0 {
            row.set_flagged(true);
        }
        if i % 5 == 0 {
            row.set_starred(true);
        }
    }
    grid
}

/// Project-archive `grid.json` text for `rows` rows of the generated
/// grid, with every third row flagged and every fifth row starred —
/// exercising the reserved row-metadata keys (`flagged`/`starred`)
/// that `parse_project_grid_json` strips from the column model and
/// applies to the rows. Serialized with `refiners_export::export_json`,
/// the exporter whose output shape the parser consumes (bare values,
/// `{"v","r"}` recon wrappers, reserved keys only when true).
pub fn generate_project_grid_json(rows: usize) -> String {
    let grid = generate_flagged_grid(rows);
    refiners_export::export_json(&grid, None).expect("generated grid must export cleanly")
}

// ----- Surname vector (keyer_bench) -----
//
// A hand-built base of German surnames (umlaut-heavy, the cases the
// Cologne and Beider-Morse keyers exist for) plus international
// diacritic cases, expanded deterministically to any count: every
// seventh entry becomes a hyphenated double name. Criterion-only like
// the other derived generators.

/// Base surnames for [`generate_surnames`]: German umlaut cases first,
/// then international diacritic cases.
const BASE_SURNAMES: [&str; 80] = [
    "Müller", "Schmidt", "Schneider", "Fischer", "Weber", "Meyer", "Wagner", "Becker",
    "Schulz", "Hoffmann", "Koch", "Richter", "Klein", "Wolf", "Neumann", "Schwarz",
    "Zimmermann", "Braun", "Krüger", "Hofmann", "Hartmann", "Lange", "Schmitt", "Werner",
    "Schmitz", "Krause", "Meier", "Lehmann", "Schmid", "Schulze", "Maier", "Köhler",
    "Herrmann", "König", "Walter", "Mayer", "Huber", "Kaiser", "Fuchs", "Peters",
    "Lang", "Scholz", "Möller", "Weiß", "Jung", "Hahn", "Schubert", "Vogel",
    "Friedrich", "Keller", "Günther", "Frank", "Berger", "Winkler", "Roth", "Beck",
    "Lorenz", "Baumann", "Franke", "Albrecht", "Schuster", "Simon", "Ludwig", "Böhm",
    "García", "François", "Dvořák", "Němec", "Łukasik", "Živković", "Jónsdóttir",
    "Sørensen", "Muñoz", "Pérez", "Gonçalves", "Björk", "Šimůnek", "Černý", "Håkansson",
    "Østberg",
];

/// `count` deterministic surnames drawn from [`BASE_SURNAMES`]; every
/// seventh entry is a hyphenated double name (the second component
/// offset by one so no entry pairs a name with itself).
pub fn generate_surnames(count: usize) -> Vec<String> {
    (0..count)
        .map(|i| {
            let first = BASE_SURNAMES[i % BASE_SURNAMES.len()];
            if i % 7 == 0 {
                format!("{first}-{}", BASE_SURNAMES[(i / 7 + 1) % BASE_SURNAMES.len()])
            } else {
                first.to_string()
            }
        })
        .collect()
}
