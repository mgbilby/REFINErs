//! Benchmark: `refiners_core` importers on the generated synthetic
//! datasets.
//!
//! - `import_csv` (existing): 10K / 100K / 1M data rows.
//! - `import_json` / `import_xml` / `import_fixed_width` (extended):
//!   10K / 100K rows. The JSON, XML and fixed-width texts are derived
//!   from the same generated grid (`datagen::generate_json` /
//!   `generate_xml` / `generate_fixed_width`), so every format runs
//!   over identical row content. These formats top out at 100K rows
//!   because their parse trees are memory-heavy (a 1M-row JSON value
//!   tree would not fit comfortably in this machine's 7 GB RAM
//!   alongside criterion).
//! - `import_multiple` (extended): 10K / 100K / 1M rows split across
//!   four CSV part-files with a provenance column.
//!
//! All format text is generated once per size outside the timed
//! routine; only parsing + grid construction is timed. Throughput is
//! reported in bytes so sizes are comparable in the criterion report.
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench import_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::{
    import_csv, import_fixed_width, import_json, import_multiple, import_xml, CsvOptions,
    FixedWidthOptions, ImportFormat, JsonOptions, MultiFileOptions, XmlOptions,
};
use refiners_core::{
    import_rdf, import_sql, import_xls, RdfFormat, RdfOptions, SqlOptions, XlsOptions,
};
use refiners_export::{export_xlsx, XlsxExportOptions};
use refiners_core::{CellValue, Grid};

fn bench_import(c: &mut Criterion) {
    let mut group = c.benchmark_group("import_csv");
    // Large inputs: keep the sample count modest so the 1M-row benches
    // finish in reasonable time. Raise for final numbers.
    group.sample_size(10);
    for rows in datagen::SIZES {
        let csv = datagen::generate_csv(rows);
        group.throughput(Throughput::Bytes(csv.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(rows), &csv, |b, csv| {
            b.iter(|| import_csv(csv, &CsvOptions::default()).unwrap())
        });
    }
    group.finish();
}

fn bench_import_formats(c: &mut Criterion) {
    // Tree-parsing formats: 10K / 100K only (see the module docs).
    const TREE_SIZES: [usize; 2] = [10_000, 100_000];

    let mut group = c.benchmark_group("import_json");
    group.sample_size(10);
    for rows in TREE_SIZES {
        let text = datagen::generate_json(rows);
        group.throughput(Throughput::Bytes(text.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(rows), &text, |b, text| {
            b.iter(|| import_json(text, &JsonOptions::default()).unwrap())
        });
    }
    group.finish();

    let mut group = c.benchmark_group("import_xml");
    group.sample_size(10);
    for rows in TREE_SIZES {
        let text = datagen::generate_xml(rows);
        group.throughput(Throughput::Bytes(text.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(rows), &text, |b, text| {
            b.iter(|| import_xml(text, &XmlOptions::default()).unwrap())
        });
    }
    group.finish();

    let mut group = c.benchmark_group("import_fixed_width");
    group.sample_size(10);
    for rows in TREE_SIZES {
        let (text, widths) = datagen::generate_fixed_width(rows);
        let options = FixedWidthOptions {
            column_widths: widths,
            trim_strings: true,
            skip_lines: 1, // the derived text carries a header line
            ..Default::default()
        };
        group.throughput(Throughput::Bytes(text.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(rows), &text, |b, text| {
            b.iter(|| import_fixed_width(text, &options).unwrap())
        });
    }
    group.finish();

    // Multi-file: the dataset split across four CSV part-files, merged
    // with a `_source` provenance column.
    let mut group = c.benchmark_group("import_multiple");
    group.sample_size(10);
    const PARTS: usize = 4;
    for rows in datagen::SIZES {
        let texts: Vec<String> = (0..PARTS)
            .map(|_| datagen::generate_csv(rows / PARTS))
            .collect();
        let names: Vec<String> = (0..PARTS).map(|i| format!("part{i}.csv")).collect();
        let files: Vec<(&str, &str, ImportFormat)> = names
            .iter()
            .zip(texts.iter())
            .map(|(name, text)| {
                (
                    name.as_str(),
                    text.as_str(),
                    ImportFormat::Csv(CsvOptions::default()),
                )
            })
            .collect();
        let options = MultiFileOptions {
            add_provenance_column: true,
        };
        let total_bytes: usize = texts.iter().map(|t| t.len()).sum();
        group.throughput(Throughput::Bytes(total_bytes as u64));
        group.bench_with_input(BenchmarkId::from_parameter(rows), &files, |b, files| {
            b.iter(|| import_multiple(files, &options).unwrap())
        });
    }
    group.finish();

    // ----- Format-gap cases (appended inside bench_import_formats; every
    // existing case above is byte-identical) -----
    // import_xls (calamine auto-detect), import_rdf (N-Triples) and
    // import_sql (SQL dump) had no bench coverage. ODS is SKIPPED:
    // import_xls would read it, but building an .ods fixture needs a
    // zip+XML writer and no existing bench dependency provides one —
    // flagged as not cheap, per the batch instruction.
    //
    // Closure-capture note (standing pre-report check): loop bindings
    // are `rows`/`triples`/`subjects`/`i`/`text`/`bytes`/`options`;
    // no binding is named `a` or `b`; Bencher params stay `b` and are
    // used only as `b.iter(...)`. Benchmark-id uniqueness: each case
    // uses its own group name (import_xls / import_rdf_ntriples /
    // import_sql_dump) with from_parameter sizes — no collision with
    // each other or with the existing groups above.

    // import_xls: fixture = our own exporter's output
    // (refiners_export::export_xlsx — already a direct bench dependency,
    // so no new deps), read back through calamine. Round-trip fixture;
    // the exporter writes the header row, aligning with
    // XlsOptions::default()'s header_rows = 1.
    {
        let mut group = c.benchmark_group("import_xls");
        group.sample_size(10);
        for rows in [10_000usize, 100_000] {
            let grid = datagen::generate_grid(rows);
            let bytes =
                export_xlsx(&grid, &XlsxExportOptions::default()).expect("grid must export to xlsx");
            group.throughput(Throughput::Elements(rows as u64));
            group.bench_with_input(BenchmarkId::from_parameter(rows), &bytes, |b, bytes| {
                b.iter(|| import_xls(bytes, &XlsOptions::default()).unwrap())
            });
        }
        group.finish();
    }

    // import_rdf: hand-built N-Triples mirroring the core test shape
    // (`<subj> <pred> "literal" .`). format must be set explicitly —
    // RdfOptions::default() is Turtle. Two triples per subject (name +
    // city predicates) → rows = triples / 2; columns = subject + one
    // per predicate; all values strings (no number inference).
    {
        let mut group = c.benchmark_group("import_rdf_ntriples");
        group.sample_size(10);
        for triples in [10_000usize, 100_000] {
            let subjects = triples / 2;
            let mut text = String::with_capacity(triples * 64);
            for i in 0..subjects {
                text.push_str(&format!(
                    "<http://bench.example/s{i}> <http://bench.example/p/name> \"name {i}\" .\n"
                ));
                text.push_str(&format!(
                    "<http://bench.example/s{i}> <http://bench.example/p/city> \"city {i}\" .\n"
                ));
            }
            let options = RdfOptions {
                format: RdfFormat::NTriples,
                ..RdfOptions::default()
            };
            group.throughput(Throughput::Elements(triples as u64));
            group.bench_with_input(BenchmarkId::from_parameter(triples), &text, |b, text| {
                b.iter(|| import_rdf(text, &options).unwrap())
            });
        }
        group.finish();
    }

    // import_sql: hand-built dump mirroring the core test shape
    // (CREATE TABLE + one INSERT per row, Generic dialect default).
    // Literal mapping exercised: numbers, single-quoted strings, and
    // NULL (every 10th row's city).
    {
        let mut group = c.benchmark_group("import_sql_dump");
        group.sample_size(10);
        for rows in [10_000usize, 100_000] {
            let mut text = String::with_capacity(rows * 48 + 64);
            text.push_str("CREATE TABLE t (id INTEGER, name TEXT, city TEXT);\n");
            for i in 0..rows {
                if i % 10 == 9 {
                    text.push_str(&format!("INSERT INTO t VALUES ({i}, 'name {i}', NULL);\n"));
                } else {
                    text.push_str(&format!(
                        "INSERT INTO t VALUES ({i}, 'name {i}', 'city {i}');\n"
                    ));
                }
            }
            group.throughput(Throughput::Elements(rows as u64));
            group.bench_with_input(BenchmarkId::from_parameter(rows), &text, |b, text| {
                b.iter(|| import_sql(text, &SqlOptions::default()).unwrap())
            });
        }
        group.finish();
    }

    // import_ods: hand-rolled minimal ODS fixture (stored zip; writer
    // at the bottom of this file). SUPERSEDES the skip note in the
    // format-gap comment above — no bench dependency provides a zip
    // writer, so this file carries a minimal one (no new deps).
    // RUN-UNVALIDATED: the owner deferral forbids benchmark runs, so
    // calamine's acceptance of the fixture rests on a desk check
    // against the ODF 1.2 package spec, not on an actual import run;
    // if the milestone run rejects it, the import_xls panic message
    // identifies the rejection and the fixture is the thing to fix.
    // Mirrors the import_xls group's scales and throughput mode.
    {
        let mut group = c.benchmark_group("import_ods");
        group.sample_size(10);
        for rows in [10_000usize, 100_000] {
            let grid = datagen::generate_grid(rows);
            let bytes = build_ods_fixture(&grid);
            group.throughput(Throughput::Elements(rows as u64));
            group.bench_with_input(BenchmarkId::from_parameter(rows), &bytes, |b, bytes| {
                b.iter(|| import_xls(bytes, &XlsOptions::default()).unwrap())
            });
        }
        group.finish();
    }
}

criterion_group!(benches, bench_import, bench_import_formats);
criterion_main!(benches);

// ----- Minimal hand-rolled ODS fixture writer (appended) -----
//
// No bench dependency provides a zip writer, so this file carries a
// minimal one: stored (uncompressed) entries, fixed DOS timestamp,
// CRC-32 per entry. calamine reads stored entries fine.
//
// The writer emits number cells as office:value-type="float" (calamine
// Data::Float -> CellValue::Number), boolean cells as
// office:value-type="boolean", everything else as string cells, and
// null cells as empty <table:table-cell/> (Data::Empty -> Null).
// Date/Error cells degrade to their text — this is a parse-throughput
// fixture, not a round-trip equality check (same property as the
// import_xls case's export_xlsx round-trip).

/// CRC-32 (IEEE 802.3, the zip variant): reflected polynomial
/// 0xEDB88320, init 0xFFFFFFFF, final xor 0xFFFFFFFF.
fn crc32_ieee(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, entry) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
        *entry = c;
    }
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc = table[((crc ^ u32::from(byte)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// Appends one stored (uncompressed) zip entry: local file header +
/// name + data to `out`, and the matching central-directory record to
/// `central`. `offset` is the entry's local-header offset within `out`.
fn push_zip_entry(out: &mut Vec<u8>, central: &mut Vec<u8>, name: &str, data: &[u8], offset: u32) {
    let crc = crc32_ieee(data);
    let size = data.len() as u32;
    let name_bytes = name.as_bytes();
    let name_len = name_bytes.len() as u16;
    // Fixed DOS timestamp: 1980-01-01 00:00:00 (date 0x21, time 0).
    let dos_time: u16 = 0;
    let dos_date: u16 = 0x21;

    // Local file header.
    out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes()); // version needed
    out.extend_from_slice(&0u16.to_le_bytes()); // flags
    out.extend_from_slice(&0u16.to_le_bytes()); // method: stored
    out.extend_from_slice(&dos_time.to_le_bytes());
    out.extend_from_slice(&dos_date.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes()); // compressed size
    out.extend_from_slice(&size.to_le_bytes()); // uncompressed size
    out.extend_from_slice(&name_len.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // extra len
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(data);

    // Central directory record.
    central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
    central.extend_from_slice(&20u16.to_le_bytes()); // version made by
    central.extend_from_slice(&20u16.to_le_bytes()); // version needed
    central.extend_from_slice(&0u16.to_le_bytes()); // flags
    central.extend_from_slice(&0u16.to_le_bytes()); // method
    central.extend_from_slice(&dos_time.to_le_bytes());
    central.extend_from_slice(&dos_date.to_le_bytes());
    central.extend_from_slice(&crc.to_le_bytes());
    central.extend_from_slice(&size.to_le_bytes());
    central.extend_from_slice(&size.to_le_bytes());
    central.extend_from_slice(&name_len.to_le_bytes());
    central.extend_from_slice(&0u16.to_le_bytes()); // extra len
    central.extend_from_slice(&0u16.to_le_bytes()); // comment len
    central.extend_from_slice(&0u16.to_le_bytes()); // disk number
    central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
    central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
    central.extend_from_slice(&offset.to_le_bytes());
    central.extend_from_slice(name_bytes);
}

/// Escapes the XML text-content specials.
fn push_xml_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

/// Appends one table row. Each cell is (kind, text) where kind is
/// "float", "boolean", "string" or "" (empty cell).
fn push_ods_row<'a>(out: &mut String, cells: impl Iterator<Item = (&'a str, String)>) {
    out.push_str("<table:table-row>");
    for (kind, text) in cells {
        match kind {
            "" => out.push_str("<table:table-cell/>"),
            "float" => {
                out.push_str("<table:table-cell office:value-type=\"float\" office:value=\"");
                push_xml_escaped(out, &text);
                out.push_str("\"><text:p>");
                push_xml_escaped(out, &text);
                out.push_str("</text:p></table:table-cell>");
            }
            "boolean" => {
                // calamine reads booleans from office:boolean-value, NOT
                // office:value (verified against the vendored calamine
                // 0.40.0 sources, src/ods.rs: office:value is parsed as
                // Float, so the old shared arm's office:value="true" would
                // fail the whole import with a ParseFloat error; "true"/"false"
                // lowercase is accepted for office:boolean-value). Latent
                // until now: datagen grids contain no boolean cells, so no
                // fixture ever exercised this arm.
                out.push_str("<table:table-cell office:value-type=\"boolean\" office:boolean-value=\"");
                push_xml_escaped(out, &text);
                out.push_str("\"><text:p>");
                push_xml_escaped(out, &text);
                out.push_str("</text:p></table:table-cell>");
            }
            _ => {
                out.push_str("<table:table-cell office:value-type=\"string\"><text:p>");
                push_xml_escaped(out, &text);
                out.push_str("</text:p></table:table-cell>");
            }
        }
    }
    out.push_str("</table:table-row>");
}

/// Builds a minimal single-sheet ODS package (stored zip) whose first
/// row is the grid's header row and whose data rows mirror the grid.
fn build_ods_fixture(grid: &Grid) -> Vec<u8> {
    let mut content = String::with_capacity(grid.len() * 128 + 1024);
    content.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    content.push_str("<office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" office:version=\"1.2\"><office:body><office:spreadsheet><table:table table:name=\"Sheet1\">");
    push_ods_row(
        &mut content,
        grid.column_model()
            .names()
            .iter()
            .map(|name| ("string", name.clone())),
    );
    for row in grid.rows() {
        push_ods_row(
            &mut content,
            row.cells().iter().map(|cell| match cell.value() {
                CellValue::Null => ("", String::new()),
                CellValue::Number(n) => ("float", n.to_string()),
                CellValue::Boolean(v) => ("boolean", v.to_string()),
                CellValue::String(s) => ("string", s.clone()),
                CellValue::Date(iso) => ("string", iso.clone()),
                CellValue::Error(msg) => ("string", msg.clone()),
            }),
        );
    }
    content.push_str("</table:table></office:spreadsheet></office:body></office:document-content>");

    let manifest = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.2\"><manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"application/vnd.oasis.opendocument.spreadsheet\"/><manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/></manifest:manifest>";

    // ODF requires the mimetype part first and stored uncompressed.
    let entries: [(&str, &[u8]); 3] = [
        ("mimetype", b"application/vnd.oasis.opendocument.spreadsheet"),
        ("content.xml", content.as_bytes()),
        ("META-INF/manifest.xml", manifest.as_bytes()),
    ];
    let mut out: Vec<u8> = Vec::with_capacity(content.len() + 1024);
    let mut central: Vec<u8> = Vec::new();
    let mut offset: u32 = 0;
    for (name, data) in entries {
        push_zip_entry(&mut out, &mut central, name, data, offset);
        offset = out.len() as u32;
    }
    let central_offset = out.len() as u32;
    let central_size = central.len() as u32;
    let entry_count = entries.len() as u16;
    out.extend_from_slice(&central);
    // End of central directory record.
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // this disk
    out.extend_from_slice(&0u16.to_le_bytes()); // central-dir disk
    out.extend_from_slice(&entry_count.to_le_bytes());
    out.extend_from_slice(&entry_count.to_le_bytes());
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out
}
