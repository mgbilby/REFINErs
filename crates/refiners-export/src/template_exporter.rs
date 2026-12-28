//! Templating export powered by [minijinja](https://crates.io/crates/minijinja)
//! (Jinja2 syntax).
//!
//! # Syntax mapping from OpenRefine's templating exporter
//!
//! OpenRefine's templating exporter applies a *row template* to every
//! row, wrapped by a prefix and a suffix, and evaluates `{{GREL}}`
//! expressions and `${column}` references inside it. minijinja has no
//! GREL, so the mapping is:
//!
//! | OpenRefine templating exporter | minijinja template |
//! |---|---|
//! | prefix + row template + suffix | one template; the row template becomes the body of `{% for row in rows %}…{% endfor %}` |
//! | `${column name}` | `{{ row["column name"] }}` (or `{{ row.columnname }}` when the name is a valid identifier) |
//! | `{{GREL expression}}` | Jinja2 expressions over the row map; GREL itself is not evaluated inside templates (precompute columns with refiners-core's GREL engine if needed) |
//! | per-row position | `loop.index` / `loop.index0` inside the `for` loop |
//!
//! # Context
//!
//! * `rows` — array of maps, column name → cell value. Cell values map
//!   as follows: null → none, string → string, number → number,
//!   boolean → boolean, date → the ISO-8601 UTC string, error → a map
//!   `{"error": "<message>"}` (the same shape as the JSON exporter).
//!   Note minijinja prints values Python-style: booleans render as
//!   `True`/`False` and none renders as `None`.
//!   With [`TemplateExportOptions::skip_blank`] set, blank cells (null
//!   or empty string — [`CellValue::is_blank`]) are omitted from the
//!   row map entirely (the column key is absent, so `row[col] is
//!   defined` is false), and rows whose cells are all blank are
//!   dropped from `rows` (#1870).
//! * `columns` — array of column names, in grid order.
//! * `row_count` — number of exported rows (after blank-row dropping
//!   when `skip_blank` is set).
//!
//! # Escaping
//!
//! Escaping is format-aware via [`TemplateExportOptions::html`]: with
//! `html: true` values print with minijinja's `AutoEscape::Html`
//! (`<`, `>`, `&`, `"`, `'`, `/` are escaped); with the default
//! `html: false` output is plain text with no auto-escaping, matching
//! OpenRefine, whose templating exporter emits raw text. The `e` /
//! `escape` and `safe` filters are always available for explicit
//! control.
//!
//! # Resource budgets (DoS guards)
//!
//! Templates are untrusted input (they can be pasted into the UI), so
//! rendering is bounded:
//!
//! * [`MAX_TEMPLATE_BYTES`] caps the template source size.
//! * [`MAX_OUTPUT_BYTES`] caps the rendered output size. The cap
//!   binds DURING rendering: output streams through a capped writer
//!   (`CappedWriter`, private to this module) via minijinja's
//!   `render_captured_to`, which
//!   aborts the render as soon as a write would exceed the limit —
//!   the offending chunk is rejected before it is copied, so a
//!   runaway template cannot make the exporter materialize more than
//!   the cap before failing. Block-capture constructs that would buffer
//!   output inside the engine beyond this writer are rejected at parse
//!   time by both validation and export.
//! * [`RENDER_FUEL_BUDGET`] is the minijinja *fuel* budget for one
//!   render (requires the crate's `fuel` feature): every VM
//!   instruction costs one fuel and every output byte costs 1/64 fuel,
//!   so runaway loops (`{% for %}` over large ranges) fail with an
//!   "engine ran out of fuel" error instead of freezing the tab.
//!   Fuel charges output bytes only AFTER they are written, so on its
//!   own it would permit up to ~512 MiB of output materialization
//!   (8M fuel × 64 bytes) before tripping — which is why the output
//!   cap is enforced during rendering rather than afterwards. Capture
//!   buffering is prevented separately by parse-time rejection.
//!
//! The environment is built with [`minijinja::Environment::empty`]
//! plus an explicit allowlist (the `e`/`escape`/`safe` filters and the
//! `none`/`defined`/`undefined` tests) instead of `Environment::new()`,
//! whose defaults load every builtin filter, test and global function
//! (`range`, `dict`, `lipsum`, …) — unnecessary surface for a data
//! exporter. Templates using non-allowlisted builtins fail with an
//! unknown-filter/function error.
//!
//! # Example
//!
//! ```text
//! {% for row in rows %}{{ loop.index }}. {% for col in columns %}{{ row[col] }}{% if not loop.last %}, {% endif %}{% endfor %}
//! {% endfor %}
//! ```
//!
//! The same template is available as [`EXAMPLE_TEMPLATE`].


use refiners_core::{CellValue, Grid};

use crate::error::ExportError;
use crate::selected_rows;

/// A generic example template: one line per row, listing every column
/// value in grid order.
pub const EXAMPLE_TEMPLATE: &str = "{% for row in rows %}{{ loop.index }}. {% for col in columns %}{{ row[col] }}{% if not loop.last %}, {% endif %}{% endfor %}\n{% endfor %}";

/// Maximum accepted template source size, in bytes (64 KiB).
pub const MAX_TEMPLATE_BYTES: usize = 64 * 1024;
/// Maximum rendered output size, in bytes (16 MiB).
pub const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// Fuel budget for a single render: roughly 8M VM instructions (each
/// instruction costs one fuel) or 512 MiB of output-byte charges,
/// whichever is hit first. Fuel charges output bytes only after they
/// are written, so on its own it would permit ~512 MiB of
/// materialization before tripping; the output cap
/// ([`MAX_OUTPUT_BYTES`]) is therefore enforced during rendering via
/// a capped writer and binds first for direct output. The budget stops
/// runaway loops and bounds total render work; block-capture buffering
/// is rejected separately at parse time. Raise this if legitimate large
/// exports need more.
pub const RENDER_FUEL_BUDGET: u64 = 8_000_000;

/// Options for [`export_template`].
#[derive(Clone, Debug)]
pub struct TemplateExportOptions<'a> {
    /// The minijinja template source. Capped at [`MAX_TEMPLATE_BYTES`].
    pub template: &'a str,
    /// Subset of row indices to export, in the given order.
    /// `None` exports all rows.
    pub rows: Option<&'a [usize]>,
    /// Render with HTML auto-escaping (`AutoEscape::Html`). Defaults to
    /// `false`: plain-text output with no auto-escaping, matching
    /// OpenRefine's raw-text templating exporter.
    pub html: bool,
    /// Exclude blank values when rendering (#1870). Blank means
    /// [`CellValue::is_blank`]: null or an empty string. When set,
    /// blank cells are omitted from each row map (the column key is
    /// absent, so templates can test `row[col] is defined`), and rows
    /// whose cells are all blank are dropped from `rows` and
    /// `row_count`. Defaults to `false`, which keeps the output
    /// byte-identical to earlier versions.
    pub skip_blank: bool,
}

impl<'a> Default for TemplateExportOptions<'a> {
    fn default() -> Self {
        Self {
            template: EXAMPLE_TEMPLATE,
            rows: None,
            html: false,
            skip_blank: false,
        }
    }
}

/// Converts a cell value to a minijinja value (see module docs).
fn cell_to_value(value: &CellValue) -> minijinja::Value {
    match value {
        CellValue::Null => minijinja::Value::from(()),
        CellValue::String(s) => minijinja::Value::from(s.as_str()),
        CellValue::Number(n) => minijinja::Value::from(*n),
        CellValue::Boolean(b) => minijinja::Value::from(*b),
        CellValue::Date(iso) => minijinja::Value::from(iso.as_str()),
        CellValue::Error(msg) => minijinja::Value::from_pairs(vec![(
            "error".to_string(),
            minijinja::Value::from(msg.as_str()),
        )]),
    }
}

/// Builds the rendering environment: empty base plus an explicit
/// allowlist of filters/tests, format-aware auto-escaping, strict
/// undefined behavior and the fuel budget (see the module docs).
fn build_environment(html: bool) -> minijinja::Environment<'static> {
    let mut env = minijinja::Environment::empty();
    env.set_auto_escape_callback(move |_| {
        if html {
            minijinja::AutoEscape::Html
        } else {
            minijinja::AutoEscape::None
        }
    });
    env.set_undefined_behavior(minijinja::UndefinedBehavior::Strict);
    // Allowlist: only what the exporter documents. Everything else
    // (range, dict, upper, …) is rejected as unknown.
    env.add_filter("escape", minijinja::filters::escape);
    env.add_filter("e", minijinja::filters::escape);
    env.add_filter("safe", minijinja::filters::safe);
    env.add_test("none", minijinja::tests::is_none);
    env.add_test("defined", minijinja::tests::is_defined);
    env.add_test("undefined", minijinja::tests::is_undefined);
    env.set_fuel(Some(RENDER_FUEL_BUDGET));
    env
}

/// A writer that aborts a render once the output would exceed `limit`
/// bytes, rejecting the offending chunk BEFORE copying it — so the
/// buffered output never grows past the limit. Used with
/// minijinja's `render_captured_to`, which forwards each output write
/// as one `write_all` call and aborts the render when the writer
/// errors (re-thrown as a `WriteFailure`), instead of materializing
/// the full output and checking the limit afterwards (which the fuel
/// budget alone would allow up to ~512 MiB of).
///
use crate::capped::CappedWriter;

fn capture_construct_error(construct: &str) -> ExportError {
    ExportError::Template(minijinja::Error::new(
        minijinja::ErrorKind::InvalidOperation,
        format!(
            "template uses {construct}, which buffers rendered output inside the engine beyond the {MAX_OUTPUT_BYTES}-byte output cap; block-capture constructs are not allowed in export templates"
        ),
    ))
}

fn check_stmt(stmt: &minijinja::machinery::ast::Stmt) -> Result<(), ExportError> {
    use minijinja::machinery::ast::Stmt;
    match stmt {
        Stmt::Template(t) => check_stmts(&t.children),
        Stmt::ForLoop(f) => {
            if f.recursive {
                return Err(capture_construct_error("a recursive for-loop"));
            }
            check_stmts(&f.body)?;
            check_stmts(&f.else_body)
        }
        Stmt::IfCond(c) => {
            check_stmts(&c.true_body)?;
            check_stmts(&c.false_body)
        }
        Stmt::WithBlock(w) => check_stmts(&w.body),
        Stmt::AutoEscape(a) => check_stmts(&a.body),
        Stmt::SetBlock(_) => Err(capture_construct_error("a set block capture")),
        Stmt::FilterBlock(_) => Err(capture_construct_error("a filter block")),
        Stmt::Block(_) => Err(capture_construct_error("a block tag")),
        Stmt::Macro(_) => Err(capture_construct_error("a macro definition")),
        Stmt::CallBlock(_) => Err(capture_construct_error("a call block")),
        Stmt::EmitExpr(_) | Stmt::EmitRaw(_) | Stmt::Set(_) | Stmt::Do(_) | Stmt::Import(_)
        | Stmt::FromImport(_) | Stmt::Extends(_) | Stmt::Include(_) => Ok(()),
    }
}

fn check_stmts(stmts: &[minijinja::machinery::ast::Stmt]) -> Result<(), ExportError> {
    for stmt in stmts {
        check_stmt(stmt)?;
    }
    Ok(())
}

fn reject_capture_constructs(
    source: &str,
    env: &minijinja::Environment<'_>,
) -> Result<(), ExportError> {
    let stmt = minijinja::machinery::parse(source, "<template>", env.syntax().clone())?;
    check_stmt(&stmt)
}

/// Renders `opts.template` against the grid (or the given row subset)
/// and returns the rendered text, subject to the module's resource
/// budgets.
pub fn export_template(
    grid: &Grid,
    opts: &TemplateExportOptions,
) -> Result<String, ExportError> {
    if opts.template.len() > MAX_TEMPLATE_BYTES {
        return Err(ExportError::Template(minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            format!(
                "template source exceeds the {MAX_TEMPLATE_BYTES}-byte limit"
            ),
        )));
    }

    let env = build_environment(opts.html);
    reject_capture_constructs(opts.template, &env)?;

    let selected = selected_rows(grid, opts.rows)?;
    let names = grid.column_model().names();

    // #1870: with skip_blank, rows whose cells are all blank are
    // dropped and blank cells are omitted from the row maps. With it
    // unset the filters are no-ops, so the output stays byte-identical.
    let row_values: Vec<minijinja::Value> = selected
        .iter()
        .filter(|row| {
            !opts.skip_blank || row.cells().iter().any(|c| !c.value().is_blank())
        })
        .map(|row| {
            let pairs: Vec<(String, minijinja::Value)> = names
                .iter()
                .zip(row.cells())
                .filter(|(_, cell)| !opts.skip_blank || !cell.value().is_blank())
                .map(|(name, cell)| (name.clone(), cell_to_value(cell.value())))
                .collect();
            minijinja::Value::from_pairs(pairs)
        })
        .collect();

    let columns = minijinja::Value::from(
        names
            .iter()
            .map(|n| minijinja::Value::from(n.as_str()))
            .collect::<Vec<_>>(),
    );

    let row_count = row_values.len();
    let context = minijinja::Value::from_pairs(vec![
        ("rows".to_string(), minijinja::Value::from(row_values)),
        ("columns".to_string(), columns),
        (
            "row_count".to_string(),
            minijinja::Value::from(row_count),
        ),
    ]);

    let template = env.template_from_str(opts.template)?;
    let mut writer = CappedWriter::new(Vec::new(), MAX_OUTPUT_BYTES);
    // Render through the capped writer so the output limit binds
    // DURING rendering: minijinja forwards each output write as one
    // write_all call and aborts the render when the writer errors,
    // instead of materializing the full output first (which the fuel
    // budget alone would allow up to ~512 MiB of).
    let rendered = template.render_captured_to(context, &mut writer);
    if writer.tripped() {
        // The capped writer aborted the render at the output limit;
        // report the same error the post-hoc check used to produce.
        return Err(ExportError::Template(minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            format!("rendered output exceeds the {MAX_OUTPUT_BYTES}-byte limit"),
        )));
    }
    rendered?;
    Ok(String::from_utf8(writer.into_inner())?)
}

/// Validates `source` as a template for [`export_template`] without
/// rendering it: enforces the [`MAX_TEMPLATE_BYTES`] cap and parses +
/// compiles the source with the same environment (filter/test
/// allowlist, strict undefined) used for rendering, so syntax errors,
/// unclosed tags and malformed expressions are reported up front.
///
/// Not checked here (minijinja resolves these at render time): unknown
/// filters/functions/tests and undefined variables — those still
/// surface as render errors on export.
pub fn validate_template(source: &str) -> Result<(), ExportError> {
    if source.len() > MAX_TEMPLATE_BYTES {
        return Err(ExportError::Template(minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            format!(
                "template source exceeds the {MAX_TEMPLATE_BYTES}-byte limit"
            ),
        )));
    }
    // Auto-escaping does not affect parsing; build the plain-text
    // environment so validation matches the default export options.
    let env = build_environment(false);
    reject_capture_constructs(source, &env)?;
    env.template_from_str(source)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::{CellValue, Grid};

    fn name_age_grid() -> Grid {
        grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(30.5)],
                vec![CellValue::string("Bob"), CellValue::number(25.5)],
            ],
        )
    }

    /// Renders with default options (plain text, all rows).
    fn render(g: &Grid, template: &str) -> Result<String, ExportError> {
        export_template(
            g,
            &TemplateExportOptions {
                template,
                ..Default::default()
            },
        )
    }

    #[test]
    fn renders_row_loop_with_column_access() {
        let g = name_age_grid();
        let out = render(
            &g,
            "{% for row in rows %}{{ row[\"name\"] }}={{ row[\"age\"] }};{% endfor %}",
        )
        .unwrap();
        assert_eq!(out, "Alice=30.5;Bob=25.5;");
    }

    #[test]
    fn example_template_renders_generic_rows() {
        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::string("y")]],
        );
        let out = render(&g, EXAMPLE_TEMPLATE).unwrap();
        assert_eq!(out, "1. x, y\n");
    }

    #[test]
    fn row_count_and_columns_are_exposed() {
        let g = name_age_grid();
        let out = render(&g, "{{ row_count }}:{{ columns[0] }}-{{ columns[1] }}").unwrap();
        assert_eq!(out, "2:name-age");
    }

    #[test]
    fn plain_text_output_is_not_escaped_by_default() {
        let g = grid(&["html"], vec![vec![CellValue::string("<b>x</b>")]]);
        let out = render(&g, "{% for row in rows %}{{ row[\"html\"] }}{% endfor %}").unwrap();
        assert_eq!(out, "<b>x</b>");
    }

    #[test]
    fn html_option_escapes_markup() {
        let g = grid(&["html"], vec![vec![CellValue::string("<b>x</b>")]]);
        let out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{% for row in rows %}{{ row[\"html\"] }}{% endfor %}",
                html: true,
                ..Default::default()
            },
        )
        .unwrap();
        // minijinja's Html escape table (v_htmlescape feature off):
        // < > & " ' / → &lt; &gt; &amp; &quot; &#x27; &#x2f;
        assert_eq!(out, "&lt;b&gt;x&lt;&#x2f;b&gt;");
    }

    #[test]
    fn escape_filter_is_available_in_both_modes() {
        let g = grid(&["html"], vec![vec![CellValue::string("<b>x</b>")]]);
        let out = render(&g, "{{ rows[0][\"html\"] | e }}").unwrap();
        assert_eq!(out, "&lt;b&gt;x&lt;&#x2f;b&gt;");
    }

    #[test]
    fn non_allowlisted_builtins_are_rejected() {
        let g = name_age_grid();
        // `upper` was a default builtin filter; the allowlist drops it.
        assert!(matches!(
            render(&g, "{{ rows[0][\"name\"] | upper }}"),
            Err(ExportError::Template(_))
        ));
        // `range` was a default global function.
        assert!(matches!(
            render(&g, "{% for i in range(10) %}{{ i }}{% endfor %}"),
            Err(ExportError::Template(_))
        ));
    }

    #[test]
    fn null_tests_as_none_and_errors_are_maps() {
        let g = grid(
            &["z", "e"],
            vec![vec![CellValue::Null, CellValue::error("boom")]],
        );
        let out = render(
            &g,
            "{% for row in rows %}{{ row[\"z\"] is none }}|{{ row[\"e\"][\"error\"] }}{% endfor %}",
        )
        .unwrap();
        // minijinja prints booleans Python-style ("True"/"False").
        assert_eq!(out, "True|boom");
    }

    #[test]
    fn unknown_variables_are_errors() {
        let g = name_age_grid();
        assert!(matches!(
            render(&g, "{{ nope }}"),
            Err(ExportError::Template(_))
        ));
        assert!(matches!(
            render(&g, "{% for row in rows %}{{ row[\"nosuchcol\"] }}{% endfor %}"),
            Err(ExportError::Template(_))
        ));
    }

    #[test]
    fn invalid_template_syntax_is_an_error() {
        let g = name_age_grid();
        assert!(matches!(
            render(&g, "{% for row in rows %"),
            Err(ExportError::Template(_))
        ));
    }

    #[test]
    fn row_subset_is_honored() {
        let g = name_age_grid();
        let out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{% for row in rows %}{{ row[\"name\"] }};{% endfor %}",
                rows: Some(&[1]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(out, "Bob;");
    }

    /// A grid with a null cell, an empty-string cell, an all-blank row
    /// and fully non-blank rows (#1870 test shape).
    fn blank_grid() -> Grid {
        grid(
            &["name", "note"],
            vec![
                vec![CellValue::string("Alice"), CellValue::Null],
                vec![CellValue::string("Bob"), CellValue::string("")],
                vec![CellValue::Null, CellValue::string("")],
                vec![CellValue::string("Carol"), CellValue::string("hi")],
            ],
        )
    }

    #[test]
    fn skip_blank_omits_null_and_empty_string_cells() {
        // #1870: with skip_blank, blank cells are absent from the row
        // map, so `is defined` tests distinguish them; non-blank cells
        // render exactly as before.
        let g = blank_grid();
        let out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{% for row in rows %}{{ row[\"name\"] }}:{{ row[\"note\"] is defined }};{% endfor %}",
                skip_blank: true,
                ..Default::default()
            },
        )
        .unwrap();
        // Alice's note is null (omitted), Bob's is an empty string
        // (omitted), Carol's is present. The all-blank row is dropped.
        // minijinja renders booleans Python-style (True/False).
        assert_eq!(out, "Alice:False;Bob:False;Carol:True;");
    }

    #[test]
    fn skip_blank_drops_all_blank_rows_and_counts_the_rest() {
        let g = blank_grid();
        let out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{{ row_count }}:{% for row in rows %}{{ row[\"name\"] }};{% endfor %}",
                skip_blank: true,
                ..Default::default()
            },
        )
        .unwrap();
        // The all-blank row (null + empty string) is dropped; the
        // remaining three rows are counted.
        assert_eq!(out, "3:Alice;Bob;Carol;");
    }

    #[test]
    fn skip_blank_unset_keeps_output_byte_identical() {
        // Default off: blank cells render as before (null → None,
        // empty string → ""), all rows present.
        let g = blank_grid();
        let out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{{ row_count }}:{% for row in rows %}{{ row[\"name\"] }}|{{ row[\"note\"] }};{% endfor %}",
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(out, "4:Alice|None;Bob|;None|;Carol|hi;");
    }

    #[test]
    fn out_of_bounds_row_index_is_an_error() {
        let g = name_age_grid();
        assert!(matches!(
            export_template(
                &g,
                &TemplateExportOptions {
                    template: "{{ row_count }}",
                    rows: Some(&[9]),
                    ..Default::default()
                }
            ),
            Err(ExportError::Core(_))
        ));
    }

    // ---- resource budgets ----

    #[test]
    fn oversized_template_source_is_rejected() {
        let g = name_age_grid();
        let big = "x".repeat(MAX_TEMPLATE_BYTES + 1);
        let err = render(&g, &big).unwrap_err();
        assert!(
            err.to_string().contains("template source"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn oversized_rendered_output_is_rejected() {
        let g = grid(
            &["big"],
            vec![vec![CellValue::string("y".repeat(MAX_OUTPUT_BYTES + 1))]],
        );
        let err = render(&g, "{{ rows[0][\"big\"] }}").unwrap_err();
        assert!(
            err.to_string().contains("output"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn capped_writer_rejects_over_limit_writes_before_copying() {
        let mut w = CappedWriter::new(Vec::new(), 4);
        assert_eq!(std::io::Write::write(&mut w, b"abc").unwrap(), 3);
        // A write that would exceed the limit is rejected WITHOUT
        // being copied, and trips the writer permanently.
        assert!(std::io::Write::write(&mut w, b"de").is_err());
        assert!(w.tripped());
        assert_eq!(w.into_inner(), b"abc");
        let mut w2 = CappedWriter::new(Vec::new(), 4);
        assert!(std::io::Write::write(&mut w2, b"abcde").is_err());
        // Once tripped, even a write that would fit fails.
        assert!(std::io::Write::write(&mut w2, b"").is_err());
        // An exact-limit write is accepted and does not trip.
        let mut exact = CappedWriter::new(Vec::new(), 4);
        assert_eq!(std::io::Write::write(&mut exact, b"abcd").unwrap(), 4);
        assert!(!exact.tripped());
        assert_eq!(exact.into_inner(), b"abcd");
    }

    #[test]
    fn output_cap_binds_during_rendering_before_fuel_exhaustion() {
        // Repro for the post-materialization cap gap: one write just
        // over the output cap, then a loop that would exhaust the
        // fuel budget. Before the capped writer, the over-cap write
        // was fully materialized and the render failed LATER with the
        // out-of-fuel error; now the cap trips on the first write and
        // the error is the output-limit error. (17 MiB: over the
        // 16 MiB cap, far under the ~512 MiB fuel byte-charge bound.)
        let rows: Vec<Vec<CellValue>> = (0..200)
            .map(|i| {
                if i == 0 {
                    vec![CellValue::string("y".repeat(MAX_OUTPUT_BYTES + 1024 * 1024))]
                } else {
                    vec![CellValue::string("x")]
                }
            })
            .collect();
        let g = grid(&["big"], rows);
        let err = render(
            &g,
            "{{ rows[0][\"big\"] }}{% for a in rows %}{% for b in rows %}{% for c in rows %}{{ c }}{% endfor %}{% endfor %}{% endfor %}",
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("output"),
            "the output cap should bind before fuel exhaustion, got: {err}"
        );
    }

    #[test]
    fn runaway_loops_exhaust_the_fuel_budget() {
        // 200 rows with three nested loops: 8M inner iterations, far
        // beyond the fuel budget, so the render must fail with the
        // out-of-fuel error instead of running (near-)forever.
        let rows: Vec<Vec<CellValue>> = (0..200).map(|_| vec![CellValue::string("x")]).collect();
        let g = grid(&["a"], rows);
        let err = render(
            &g,
            "{% for a in rows %}{% for b in rows %}{% for c in rows %}{{ c }}{% endfor %}{% endfor %}{% endfor %}",
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("fuel"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn validate_template_accepts_the_example_and_allowlisted_constructs() {
        assert!(validate_template(EXAMPLE_TEMPLATE).is_ok());
        assert!(validate_template("{{ rows[0][\"name\"] | e }}").is_ok());
        assert!(validate_template("{% if row_count is defined %}{{ row_count }}{% endif %}").is_ok());
        assert!(validate_template("").is_ok());
    }

    #[test]
    fn validate_template_rejects_syntax_errors() {
        // Unclosed tag.
        let err = validate_template("{% for row in rows %}").unwrap_err();
        assert!(matches!(err, ExportError::Template(_)));
        // Unclosed variable tag.
        assert!(validate_template("{{ row").is_err());
    }

    #[test]
    fn validate_template_is_parse_level_filter_errors_surface_at_render() {
        // minijinja resolves filters at VM runtime, so a non-allowlisted
        // filter parses fine but fails when rendered. Validation is
        // parse-level; the render error is unchanged.
        let source = "{{ rows | upper }}";
        assert!(validate_template(source).is_ok());
        let g = name_age_grid();
        let err = render(&g, source).unwrap_err();
        assert!(
            err.to_string().contains("unknown"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn validate_template_enforces_the_size_cap() {
        let big = "x".repeat(MAX_TEMPLATE_BYTES + 1);
        let err = validate_template(&big).unwrap_err();
        assert!(
            err.to_string().contains("limit"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn capture_bypass_is_rejected_before_rendering() {
        let g = grid(
            &["big"],
            vec![vec![CellValue::string(
                "y".repeat(MAX_OUTPUT_BYTES + 1024 * 1024),
            )]],
        );
        let source = "{% set x %}{{ rows[0][\"big\"] }}{% endset %}ok";
        let export_err = render(&g, source).unwrap_err();
        let validation_err = validate_template(source).unwrap_err();
        assert!(export_err.to_string().contains("block-capture"));
        assert!(validation_err.to_string().contains("block-capture"));
    }

    #[test]
    fn capture_constructs_are_rejected_in_nested_positions() {
        let cases = [
            "{% filter e %}x{% endfilter %}",
            "{% macro m() %}x{% endmacro %}{{ m() }}",
            "{% call m() %}x{% endcall %}",
            "{% block b %}x{% endblock %}",
            "{% for r in rows recursive %}{{ loop(rows) }}{% endfor %}",
            "{% if true %}{% set x %}y{% endset %}{% endif %}",
            "{% for r in rows %}{% set x %}y{% endset %}{% endfor %}",
        ];
        for source in cases {
            assert!(validate_template(source).is_err(), "{source}");
            assert!(render(&name_age_grid(), source).is_err(), "{source}");
        }
    }

    #[test]
    fn assignment_set_remains_allowed_and_output_capped() {
        let g = name_age_grid();
        assert_eq!(render(&g, "{% set x = 1 %}{{ x }}").unwrap(), "1");
        assert!(validate_template("{% set x = rows[0] %}{{ x }}").is_ok());

        let big = grid(
            &["big"],
            vec![vec![CellValue::string(
                "y".repeat(MAX_OUTPUT_BYTES + 1024 * 1024),
            )]],
        );
        let err = render(&big, "{% set x = rows[0][\"big\"] %}{{ x }}").unwrap_err();
        assert!(err.to_string().contains("output"));
    }
}
