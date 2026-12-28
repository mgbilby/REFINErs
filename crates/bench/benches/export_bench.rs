//! Benchmark: `refiners-export` exporters over the generated datasets.
//!
//! Grid construction (generation) happens once per size outside the
//! timed routines. Throughput is reported in rows
//! (`Throughput::Elements`) so sizes are comparable in the report.
//!
//! Covered exporters:
//! - `export_csv` (CSV; TSV is the same code path with `delimiter:
//!   b'\t'` — not benched separately)
//! - `export_json` (pretty-printed JSON)
//! - `export_html` (complete HTML document)
//! - `export_sql` (CREATE TABLE + one INSERT per row)
//! - `export_template` (minijinja, [`EXAMPLE_TEMPLATE`] via
//!   `TemplateExportOptions::default()`)
//! - `export_xlsx` (rust_xlsxwriter workbook)
//! - `export_project_archive` (.tar.gz with grid.json + history.json)
//!
//! Size caveats (documented; adjust if the host has more RAM):
//! - `export_sql` at 1M rows builds a ~100+ MB string of INSERT
//!   statements; linear but heavy — `sample_size(10)` keeps it sane.
//! - `export_template` is benched at 10K only: the exporter's fuel
//!   budget (8M VM instructions) and 16 MiB rendered-output cap bind
//!   before 100K rows for the example template.
//! - `export_xlsx` is benched at 10K/100K only: rust_xlsxwriter's
//!   default (non-constant-memory) mode holds the whole workbook in
//!   memory, which does not fit this host at 1M rows.
//! - `export_project_archive` gzip-compresses the pretty grid JSON;
//!   at 1M rows that is ~100 MB through the encoder per iteration.

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::History;
use refiners_core::{grid_to_ntriples, RdfExportOptions};
use refiners_core::{import_csv, CsvOptions, Grid};
use refiners_export::{
    export_csv, export_html, export_json, export_project_archive, export_sql, export_template,
    export_xlsx, CsvExportOptions, SqlExportOptions, TemplateExportOptions, XlsxExportOptions,
};
use refiners_export::{
    export_marc_alephseq, export_marc_iso2709, export_marc_unimarc, MarcExportOptions,
};
use refiners_export::{export_ods, OdsExportOptions};
use refiners_export::{export_custom_tabular, CustomTabularExportOptions};
use refiners_core::CellValue;
use refiners_core::{grid_to_rdf, RdfSyntax};

fn bench_export(c: &mut Criterion) {
    let mut group = c.benchmark_group("export");
    group.sample_size(10);

    for rows in datagen::SIZES {
        let grid = datagen::generate_grid(rows);
        group.throughput(Throughput::Elements(rows as u64));

        group.bench_with_input(BenchmarkId::new("csv", rows), &grid, |b, g| {
            b.iter(|| export_csv(g, &CsvExportOptions::default()).unwrap())
        });
        group.bench_with_input(BenchmarkId::new("json", rows), &grid, |b, g| {
            b.iter(|| export_json(g, None).unwrap())
        });
        group.bench_with_input(BenchmarkId::new("html", rows), &grid, |b, g| {
            b.iter(|| export_html(g, None))
        });
        group.bench_with_input(BenchmarkId::new("sql", rows), &grid, |b, g| {
            b.iter(|| export_sql(g, &SqlExportOptions::default()).unwrap())
        });
        group.bench_with_input(BenchmarkId::new("project_archive", rows), &grid, |b, g| {
            b.iter(|| export_project_archive(g, &History::new(), None).unwrap())
        });
    }

    // Template export: 10K only (fuel budget + output cap bind earlier;
    // see the module docs).
    {
        let rows = 10_000usize;
        let grid = datagen::generate_grid(rows);
        group.throughput(Throughput::Elements(rows as u64));
        group.bench_with_input(BenchmarkId::new("template", rows), &grid, |b, g| {
            b.iter(|| export_template(g, &TemplateExportOptions::default()).unwrap())
        });
    }

    // XLSX export: 10K/100K only (workbook memory; see the module docs).
    for rows in [10_000usize, 100_000] {
        let grid = datagen::generate_grid(rows);
        group.throughput(Throughput::Elements(rows as u64));
        group.bench_with_input(BenchmarkId::new("xlsx", rows), &grid, |b, g| {
            b.iter(|| export_xlsx(g, &XlsxExportOptions::default()).unwrap())
        });
    }

    // MARC export writers (appended; every existing case above is
    // byte-identical). The exporters reconstruct records from
    // MARC-shaped column names (control columns `001`/`008`, data
    // columns `NNN$x` — see marc_exporter's module docs and
    // classify_column), so the fixture is a MARC-shaped grid built by
    // marc_grid(), not the datagen schema (whose column names would
    // all classify as Skip and export empty records). Scales are
    // record counts: 1K/10K/100K. The fixture carries a `100$a`
    // column (the UNIMARC writer declares the character set there when
    // present) and a `001` nine-digit column (the Aleph sequential
    // writer's record number), plus a blank `650$a` every 7th row to
    // exercise the null-cell path.
    //
    // Closure-capture note (standing pre-report check): loop binding
    // is `records`; no binding is named `a` or `b`; Bencher params
    // stay `b` and are used only as `b.iter(...)`. Ids extend the
    // existing "export" group with distinct labels (marc_iso2709 /
    // marc_unimarc / marc_alephseq) — no collision with csv/json/
    // html/sql/project_archive/template/xlsx.
    for records in [1_000usize, 10_000, 100_000] {
        let grid = marc_grid(records);
        group.throughput(Throughput::Elements(records as u64));
        group.bench_with_input(BenchmarkId::new("marc_iso2709", records), &grid, |b, g| {
            b.iter(|| export_marc_iso2709(g, &MarcExportOptions::default()).unwrap())
        });
        group.bench_with_input(BenchmarkId::new("marc_unimarc", records), &grid, |b, g| {
            b.iter(|| export_marc_unimarc(g, &MarcExportOptions::default()).unwrap())
        });
        group.bench_with_input(BenchmarkId::new("marc_alephseq", records), &grid, |b, g| {
            b.iter(|| export_marc_alephseq(g, &MarcExportOptions::default()).unwrap())
        });
    }

    // RDF N-Triples export (appended; every existing case above is
    // byte-identical). grid_to_ntriples is refiners-core's rdf_export
    // (root re-export), not refiners-export — placed in this file
    // because it is an export-shape bench over the datagen grids and
    // the file already benches mixed-provenance exporters
    // (project_archive uses refiners_core::History). It emits one
    // triple per non-blank cell (~7 per datagen row, ~700 bytes per
    // row), so scales are capped at 10K/100K: 1M rows would build a
    // ~700 MB string per iteration (memory caveat, same pattern as
    // the xlsx/template caps in the module docs). The key column (id)
    // is never blank on datagen data, so the blank-node subject path
    // does not trigger here.
    //
    // Closure-capture note (standing pre-report check): loop binding
    // is `rows`; no binding is named `a` or `b`; Bencher params stay
    // `b` and are used only as `b.iter(...)`. Label rdf_ntriples is
    // distinct from every existing label in the "export" group.
    for rows in [10_000usize, 100_000] {
        let grid = datagen::generate_grid(rows);
        group.throughput(Throughput::Elements(rows as u64));
        group.bench_with_input(BenchmarkId::new("rdf_ntriples", rows), &grid, |b, g| {
            b.iter(|| grid_to_ntriples(g, &RdfExportOptions::default()))
        });
    }

    // ----- export_ods (appended cases; every existing case above is
    // byte-identical) -----
    // refiners-export's ODS exporter (ods_exporter.rs:87). Fixture: a
    // MIXED grid — the datagen schema (numbers, strings, nulls) with
    // the notes column overwritten by alternating booleans via
    // mixed_boolean_grid() (null every 13th row), so the exporter's
    // per-type cell rendering including the office:boolean-value arm
    // is exercised; upstream round-trip tests confirm calamine reads
    // those back as Data::Bool (ods_exporter.rs:314). Scales capped at
    // 10K/100K: the exporter builds the whole content.xml + zip in
    // memory (~700 bytes/row), the same caveat class as the xlsx cap
    // in the module docs.
    //
    // Closure-capture note (standing pre-report check): loop binding
    // is `rows`; no binding is named `a` or `b`; Bencher params stay
    // `b` and are used only as `b.iter(...)`. Label `ods` is distinct
    // from every existing label in the "export" group.
    for rows in [10_000usize, 100_000] {
        let grid = mixed_boolean_grid(rows);
        group.throughput(Throughput::Elements(rows as u64));
        group.bench_with_input(BenchmarkId::new("ods", rows), &grid, |b, g| {
            b.iter(|| export_ods(g, &OdsExportOptions::default()).unwrap())
        });
    }

    // ----- grid_to_rdf per syntax (appended group; every existing
    // case above is byte-identical) -----
    // refiners-core's RDF dispatcher (rdf_export.rs:209): NTriples
    // (direct infallible renderer wrapped in Ok), Turtle (oxttl),
    // RDF/XML (oxrdfxml), JSON-LD (oxjsonld). The existing rdf_ntriples
    // case above benches the direct infallible renderer; this group
    // benches the dispatcher path per syntax — the ntriples row
    // intentionally overlaps it to isolate dispatcher overhead.
    // Output-volume caveat: ~700 bytes/row for NTriples, Turtle
    // comparable, RDF/XML and JSON-LD more verbose per triple, so
    // 100K rows is the practical ceiling on this 7 GB host for all
    // four syntaxes (1M would build multi-hundred-MB strings per
    // iteration).
    //
    // Variable naming (standing checks): the group binding is
    // `rdf_group`, NOT `group` — a shadowing `let mut group` here
    // would silently finish the wrong group. The outer "export" group
    // is finished immediately before this block: benchmark_group
    // takes &mut Criterion, so the outer group's borrow must end
    // before rdf_group is created (E0499 otherwise).
    //
    // Closure-capture note (standing pre-report check): loop bindings
    // are `rows`/`label`/`syntax`; RdfSyntax is Copy (rdf_export.rs:193)
    // so the closure captures it by value safely; no binding is named
    // `a` or `b`; Bencher params stay `b` and are used only as
    // `b.iter(...)`. Labels live in their own "rdf_syntax" group
    // namespace — no collision with the "export" group's labels.
    group.finish();
    {
        let mut rdf_group = c.benchmark_group("rdf_syntax");
        rdf_group.sample_size(10);
        for rows in [10_000usize, 100_000] {
            let grid = datagen::generate_grid(rows);
            rdf_group.throughput(Throughput::Elements(rows as u64));
            for (label, syntax) in [
                ("ntriples", RdfSyntax::NTriples),
                ("turtle", RdfSyntax::Turtle),
                ("rdfxml", RdfSyntax::RdfXml),
                ("jsonld", RdfSyntax::JsonLd),
            ] {
                rdf_group.bench_with_input(BenchmarkId::new(label, rows), &grid, |b, g| {
                    b.iter(|| grid_to_rdf(g, &RdfExportOptions::default(), syntax).unwrap())
                });
            }
        }
        rdf_group.finish();
    }

    // ----- export_custom_tabular (appended group; every existing case
    // above is byte-identical) -----
    // refiners-export's custom tabular exporter (csv_exporter.rs:519) —
    // column subset/order, date-format pattern and formula
    // sanitization layered on the CSV writer — had no bench coverage
    // (parity.md "Unbenched headless surface": custom-tabular
    // exporter). Own bench group.
    // self-contained group placed AFTER rdf_syntax per the follow-up
    // placement preference — the :201 outer-group finish region is NOT
    // touched.
    //
    // Output is CSV-shaped text like export_csv (which runs at 1M), so
    // scales follow the csv case: 10K/100K/1M with default options
    // (delimiter comma, header on, sanitize_formulas on). Honest
    // limitation: the formula-sanitization arm is latent in this
    // fixture — no datagen value starts with =, +, - or @ — noted here
    // rather than claimed as covered.
    //
    // Borrow check (standing checks, E0499 lesson): self-contained
    // block — custom_group is created AND finished inside its `{ }`
    // scope; the outer "export" group finished at :201 and rdf_group
    // finished inside its own block, so no two criterion groups are
    // ever live from the same &mut Criterion.
    //
    // Closure-capture note (standing pre-report check): loop binding
    // is `rows`; no binding is named `a` or `b`; Bencher params stay
    // `b` and are used only as `b.iter(...)`. from_parameter ids inside
    // their own "custom_tabular" group namespace — no collision with
    // the "export" or "rdf_syntax" groups.
    {
        let mut custom_group = c.benchmark_group("custom_tabular");
        custom_group.sample_size(10);
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            custom_group.throughput(Throughput::Elements(rows as u64));
            custom_group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, g| {
                b.iter(|| export_custom_tabular(g, &CustomTabularExportOptions::default()).unwrap())
            });
        }
        custom_group.finish();
    }
}

criterion_group!(benches, bench_export);
criterion_main!(benches);

/// Builds a MARC-shaped grid (appended helper for the MARC export
/// cases): control columns `001`/`008` and data columns `NNN$x`,
/// generated as CSV text and imported with number inference OFF so
/// `001` keeps its leading zeros (the Aleph sequential writer needs
/// one to nine digits per row) and every cell stays a string.
///
/// Column names follow the classifier in marc_exporter
/// (`classify_column`): exactly three digits ordering before `010`
/// are control fields; `NNN$x` (tag at or after `010`) are data-field
/// subfields; consecutive columns sharing a tag gather into one
/// field (`245$a`+`245$b`, `650$a`+`650$x` here).
fn marc_grid(records: usize) -> Grid {
    let mut text = String::with_capacity(records * 128 + 64);
    text.push_str("001,008,010$a,100$a,245$a,245$b,250$a,650$a,650$x,856$u\n");
    for i in 0..records {
        // Blank 650$a every 7th row: null cells produce no subfield.
        let topical = if i % 7 == 6 { "" } else { "Topical term" };
        text.push_str(&format!(
            "{i:09},200101011200000000000000,eng,Author {i},Title {i},Subtitle {i},Edition {i},{topical},Geographic {i},https://ex.org/{i}\n"
        ));
    }
    import_csv(
        &text,
        &CsvOptions {
            infer_numbers: false,
            ..CsvOptions::default()
        },
    )
    .expect("generated MARC CSV must import cleanly")
}

/// Builds a mixed-type grid (appended helper for the export_ods
/// cases): the datagen schema with the notes column overwritten by
/// alternating booleans — null every 13th row — so the ODS exporter's
/// per-type cell rendering, including the office:boolean-value arm,
/// is exercised alongside numbers, strings and nulls.
fn mixed_boolean_grid(rows: usize) -> Grid {
    let mut grid = datagen::generate_grid(rows);
    for i in 0..rows {
        if i % 13 == 0 {
            continue; // leave the cell null — exercises the null path
        }
        grid.row_mut(i)
            .unwrap()
            .get_mut(datagen::COL_NOTES)
            .unwrap()
            .set_value(CellValue::Boolean(i % 2 == 0));
    }
    grid
}
