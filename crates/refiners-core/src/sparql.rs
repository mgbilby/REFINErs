//! SPARQL query input: parsing and DuckDB SQL translation.
//!
//! Light-tier scope: SPARQL SELECT queries are parsed into a
//! structured summary and translated to DuckDB SQL over RDF-imported
//! data. No endpoint, no federation ([`SERVICE`] clauses are flagged,
//! never executed), no update queries.
//!
//! Built on the `spargebra` crate (oxigraph ecosystem; MIT OR
//! Apache-2.0, pure Rust, zero `unsafe`, MSRV 1.87; it pins
//! `oxrdf =0.3.6` exactly, matching this crate's oxrdf pin — verified
//! against the vendored 0.4.9 sources).
//!
//! Two kinds of information are recovered:
//! - **AST-derived facts** (projection variables, triple-pattern
//!   counts and shapes, OPTIONAL/FILTER presence, LIMIT/OFFSET,
//!   DISTINCT/REDUCED, ORDER BY) walked from spargebra's
//!   [`Query`]/[`GraphPattern`] algebra.
//! - **Text-level facts** (PREFIX declarations, the `SELECT *`
//!   marker) recovered from the raw query string by the small
//!   documented scanner below, because spargebra resolves prefixes
//!   away during parsing and expands `SELECT *` to the in-scope
//!   variables — neither is retained in the AST.
//!
//! Parse failures surface as [`RefineError::Expression`] with a
//! "SPARQL parse error:" prefix: no dedicated `RefineError` variant
//! exists and error.rs is outside this module's scope (a dedicated
//! variant can be added later if callers need to distinguish them).
//!
//! # SQL translation
//!
//! [`sparql_to_sql`] translates supported SELECT queries into
//! parameterized DuckDB SQL over a **triple table** named
//! [`RDF_TRIPLES_TABLE`] with columns `subject`, `predicate`,
//! `object` (all VARCHAR). The app builds that table from an
//! [`import_rdf`](crate::importer::import_rdf) grid by unpivoting:
//! one row per (grid row, predicate column) whose cell is non-null —
//! (the row's `subject` cell, the predicate column's name — the full
//! predicate IRI, the cell text). Rendering matches the importer
//! exactly: full IRIs for named nodes, labels for blank nodes, bare
//! lexical forms for literals (datatype/language dropped), so query
//! constants bind as plain strings.
//!
//! Supported: plain triple patterns with variables and constants
//! (multi-pattern queries become JOINs on shared variables, disjoint
//! patterns CROSS JOINs), `SELECT *` (via the parser's in-scope
//! expansion), DISTINCT, LIMIT/OFFSET, and ascending ORDER BY on
//! plain variables. Simple sequence paths (`ex:p/ex:q`) and reverse
//! paths (`^ex:p`) are **supported**: spargebra decomposes them into
//! plain triple patterns joined by a generated blank node, and the
//! translator treats pattern blank nodes as anonymous existential
//! join variables (their SPARQL meaning) — the generated labels never
//! appear in the SQL. FILTER, OPTIONAL, and aggregates (COUNT, SUM,
//! AVG, MIN, MAX) with GROUP BY are supported (see sections below). Still
//! rejected with clear errors: UNION, MINUS, GRAPH, VALUES,
//! BIND/projection expressions, non-grouped variables in HAVING,
//! GROUP_CONCAT, SAMPLE and
//! custom aggregates, subselects,
//! SERVICE, FROM dataset clauses, SELECT REDUCED, recursive property
//! paths (`*`, `+`), complex alternatives and zero-or-one inners,
//! zero-or-one with an unbound subject, and property paths inside
//! OPTIONAL or EXISTS patterns (see the property paths section),
//! ORDER BY function calls and non-arithmetic expressions, and empty
//! WHERE clauses. Constants bind
//! as `?` parameters (never interpolated), so query text cannot
//! inject SQL.
//!
//! # FILTER and OPTIONAL
//!
//! [`sparql_to_sql`] also translates FILTER (comparison operators,
//! `regex()`, `BOUND()`, `&&`/`||`/`!`) and OPTIONAL. The translator
//! walks the group tree recursively: required patterns build the FROM
//! chain, OPTIONAL groups become LEFT JOIN items whose conditions all
//! live in the ON clause (constants, filters and links to outer
//! variables — WHERE would silently turn the LEFT JOIN inner), and
//! multi-pattern optional groups become a parenthesized cross product
//! filtered by that ON. Group filters wrap their whole group in
//! spargebra's algebra, so filter expressions are translated after
//! their inner patterns are processed (bindings must exist); a filter
//! inside an OPTIONAL rides in that group's ON, while a top-level
//! FILTER rides in WHERE, where NULL propagation over optional-bound
//! columns discards rows exactly like SPARQL's unbound-variable
//! error. Conditions carry their own params, so bind parameters
//! always stay in SQL text order.
//!
//! # Typed comparisons and ORDER BY DESC
//!
//! Comparison filters apply a numeric coercion rule: when exactly one
//! side is a numeric-literal constant (bare `30` parses as
//! xsd:integer, quoted `"30"` as xsd:string — verified in the
//! vendored parser) and the other is a variable column, the column
//! side is wrapped in `TRY_CAST(… AS DOUBLE)` so numeric filters
//! compare numerically over the all-VARCHAR triple table; non-numeric
//! cells cast to NULL and are filtered out. String constants keep
//! plain string comparison. ORDER BY also supports DESC on plain
//! variables (ascending renders bare).
//!
//! # Aggregates (COUNT with GROUP BY)
//!
//! COUNT(*), COUNT(?v) and COUNT(DISTINCT ?v) with GROUP BY translate
//! with a subquery shape: the inner query is the row-level
//! translation projecting exactly the GROUP BY keys and COUNT
//! argument variables; the outer query renders
//! `SELECT <keys>, COUNT(…) AS <alias> FROM (<inner>)
//! AS "_sparql_inner" GROUP BY <keys>`. spargebra represents both
//! explicit GROUP BY and bare aggregates as a `Group` node (bare
//! aggregates get implicit empty keys), with aggregate aliases as
//! `Extend` nodes above it whose expressions are the generated
//! variables the parser substituted for the aggregates — the
//! translator validates those aliases against the Group's declared
//! aggregates, which is what keeps top-level BIND rejected. SQL
//! COUNT(column) skips NULLs, matching SPARQL's count of bound
//! values (unbound variables render as NULL), and NULL keys group
//! together like SPARQL's unbound key. ORDER BY (keys and aliases
//! only), LIMIT/OFFSET and DISTINCT render outer; HAVING is supported
//! (see below).
//!
//! GROUP BY (expr AS ?var): with a non-variable expression spargebra
//! builds an Extend below the Group, which the translator rejects as
//! a BIND-class expression. With a bare-variable expression
//! (`GROUP BY (?dept AS ?d)`) spargebra's GroupClause grammar drops
//! the AS binding at parse time (verified in the vendored 0.4.9
//! sources), so the query is indistinguishable from `GROUP BY ?dept`;
//! the dropped variable is unobservable unless projected, and
//! projecting it fails loudly at parse time. This upstream
//! normalization is pinned by a test rather than worked around.
//!
//! # SUM, AVG, MIN, MAX
//!
//! SUM(?v), AVG(?v), MIN(?v) and MAX(?v) — each also with
//! DISTINCT ?v — extend the aggregate subquery shape with the same
//! inner-projection rule (the argument variable is projected
//! inner). Because the triple table is all-VARCHAR (the importer
//! drops datatypes), each function carries a documented coercion
//! deviation:
//!
//! - **SUM/AVG** wrap the argument in `TRY_CAST(… AS DOUBLE)` (the
//!   numeric coercion rule). SQL skips NULLs, matching SPARQL's
//!   skipping of unbound values; non-numeric lexical forms also
//!   cast to NULL and are **silently skipped**, where SPARQL would
//!   raise a type error. This keeps dirty data from erroring the
//!   whole query.
//! - **MIN/MAX** compare the raw column **lexicographically**.
//!   SQL ignores NULLs, matching SPARQL's unbound handling, but
//!   numeric lexical forms compare as text (`"9"` sorts after
//!   `"30"`). Numeric-aware MIN/MAX is not expressible without the
//!   datatype information the importer drops; a TRY_CAST variant
//!   was rejected because it would silently NULL-out non-numeric
//!   strings.
//! - **Empty input** (no rows, or all values unbound/non-numeric
//!   for SUM/AVG): all four aggregates return NULL, uniformly.
//!   The SPARQL spec defines SUM of an empty multiset as 0 and
//!   AVG/MIN/MAX of an empty multiset as an error; the uniform
//!   NULL rule is the documented deviation (no COALESCE
//!   special-casing).
//!
//! GROUP_CONCAT, SAMPLE and custom aggregates remain rejected with
//! clear messages, as do non-variable arguments.
//!
//! # ORDER BY expressions
//!
//! ORDER BY supports plain variables and
//! numeric-arithmetic expressions (Add/Subtract/Multiply/Divide/
//! UnaryPlus/UnaryMinus over variables and numeric literals).
//! Function calls, comparisons, boolean operators and constant-only
//! expressions are rejected with clear messages. LIMIT/OFFSET are
//! supported.
//!
//! Ordering semantics over the all-VARCHAR triple table (documented
//! deviations):
//!
//! - **Plain variables order lexicographically** on the raw column —
//!   numeric lexical forms sort as text (`"9"` after `"30"`).
//!   Consistent with MIN/MAX ordering; numeric ordering is
//!   expressed explicitly through arithmetic (e.g. `ORDER BY
//!   (?age + 0)`).
//! - **Arithmetic leaves are TRY_CAST-wrapped** (`TRY_CAST(…
//!   AS DOUBLE)`), using the numeric coercion rule: numeric ordering
//!   never errors on dirty data; non-numeric cells become NULL and
//!   sort with the unbound rows.
//! - **NULL placement follows DuckDB's defaults** (NULLS LAST
//!   ascending, NULLS FIRST descending). SPARQL 1.1 §15.1 orders
//!   unbound lowest, which the defaults do not match — known
//!   deviation, recorded in docs/parity.md.
//! - In aggregate mode, ORDER BY leaves must be GROUP BY keys or
//!   aggregate aliases (validated), resolving to the outer projection
//!   columns; expression params append after the inner query's
//!   params in both modes.
//!
//! # HAVING
//!
//! HAVING translates over the outer (post-GROUP BY) query and renders
//! between GROUP BY and ORDER BY (params ordered inner → HAVING →
//! ORDER BY). Supported: comparisons (=, !=, <, >, <=, >=) and
//! &&/||/! combinations, with leaves that are GROUP BY keys (outer
//! alias columns), declared aggregates referenced by their generated
//! variables (inlined as their SQL fragments — this also covers
//! aggregates that appear only in HAVING, whose arguments are
//! projected inner), or literals. Arithmetic, functions, BOUND and
//! non-grouped variables are rejected with clear messages.
//!
//! Semantic decisions (documented deviations and scoping facts):
//!
//! - **Non-grouped variables are rejected.** Pattern variables that
//!   are not GROUP BY keys are unbound after grouping (a spec error),
//!   and SELECT aliases are scoped *after* HAVING by spargebra's
//!   build order, so `HAVING (?cnt > 1)` arrives as an unresolvable
//!   variable and is rejected too.
//! - **Coercion** adapts the numeric coercion rule: a numeric literal compared
//!   against a column-like side (GROUP BY key, or a MIN/MAX fragment,
//!   which returns VARCHAR) wraps that side in TRY_CAST(… AS DOUBLE);
//!   numeric aggregate fragments (COUNT/SUM/AVG) compare directly.
//!   String literals keep plain comparison — type-mismatched
//!   comparisons (e.g. a string literal against a numeric aggregate)
//!   render plain and may error at execution, as SPARQL type errors
//!   would (lenient numeric coercion).
//! - **HAVING without GROUP BY or aggregates is indistinguishable
//!   from a top-level WHERE filter**: spargebra wraps the HAVING
//!   Filter around the bare WHERE tree, the exact same tree shape,
//!   so both translate as a row filter. Pinned by a test; unavoidable
//!   without text-level parsing.
//!
//! # EXISTS / NOT EXISTS
//!
//! `EXISTS { … }` and `NOT EXISTS { … }` in FILTER translate to
//! correlated subqueries over the triple table:
//! `EXISTS (SELECT 1 FROM rdf_triples AS tN WHERE …)`. `NOT EXISTS`
//! parses as `Not(Exists(…))` and renders as `NOT EXISTS (…)`.
//!
//! - **Binding rule**: variables bound in the enclosing scope at the
//!   FILTER position correlate — every occurrence becomes an equality
//!   condition against the outer home column; all other variables are
//!   existential locals bound within the subquery (first occurrence
//!   defines the local home, repeats become equality conditions).
//!   spargebra hoists group filters around the whole group and the
//!   translator processes inner patterns first, so the binding map at
//!   translation time is exactly the SPARQL in-scope set.
//! - **NOT EXISTS** uses the correlated subquery, not a LEFT JOIN
//!   anti-pattern: the anti-pattern was considered and rejected
//!   because multi-match patterns would multiply outer rows, which
//!   EXISTS semantics forbid.
//! - **Empty pattern** renders `EXISTS (SELECT 1)` with no FROM —
//!   spec-correct, since the empty pattern has exactly one solution.
//! - **Params** ride inside the host condition, so WHERE/ON text
//!   order is preserved automatically; no interaction with HAVING or
//!   ORDER BY param ordering.
//! - **Rejection scope**: inside EXISTS patterns only Bgp/Join triple
//!   patterns are supported — OPTIONAL, FILTER (hence nested EXISTS),
//!   UNION, MINUS, GRAPH, VALUES, SERVICE, BIND, subselects and
//!   aggregates are rejected with clear messages. EXISTS outside
//!   FILTER (HAVING, ORDER BY, SELECT expressions, BIND) remains
//!   rejected; HAVING support is deferred because the having
//!   translator has no access to the alias-allocating translator.
//!
//! # Property paths beyond simple sequences
//!
//! spargebra decomposes plain IRIs, reverse paths and sequences into
//! ordinary triple patterns before translation; the forms that
//! survive as `GraphPattern::Path` nodes are negated property sets,
//! alternatives, zero-or-one, and the recursive operators. The first
//! three are supported in the mandatory flow only:
//!
//! - **Negated property sets** (`!(p1|p2)`) render as one table with
//!   `predicate != ?` per IRI (params in set order).
//! - **Alternatives of plain IRIs** flatten (nested alternatives
//!   included) to a single `predicate IN (?, …)` condition. Alternatives
//!   containing sequences, reverses or other path operators are
//!   rejected; general UNION-based support is deferred with the
//!   recursive operators.
//! - **Zero-or-one** over a plain IRI renders as an OPTIONAL-shaped
//!   LEFT JOIN: the subject must already be bound (correlation
//!   condition in ON) or a constant (param in ON), a preceding pattern
//!   must exist, and an unbound object variable binds via the LEFT
//!   JOIN column — NULL when no edge exists, exactly SPARQL's
//!   unbound. Unbound-subject, blank-node-subject, first-position and
//!   complex-inner forms are rejected with clear messages.
//! - **Zero-or-more / one-or-more are deferred** to a follow-up phase:
//!   they need a `WITH RECURSIVE` CTE prepended to the whole query,
//!   which is invasive to the FROM-chain architecture. Open design
//!   flags for that phase: DuckDB recursive-CTE support (verify at
//!   integration), termination via UNION-distinct dedup (cycle-safe:
//!   distinct (start,node) pairs are finite), a depth/performance
//!   bound for large data, CTE param ordering (CTE params precede all
//!   others in text), and CTE placement in aggregate mode (inside vs
//!   outside the subquery).
//! - Path nodes inside OPTIONAL and EXISTS patterns remain rejected
//!   (mandatory-flow-only support in this phase).
//! - Path predicate params ride in their host conditions, so WHERE/ON
//!   text order is preserved automatically.
//!
//! [`SERVICE`]: https://www.w3.org/TR/sparql11-federated-query/

use crate::error::RefineError;
use spargebra::algebra::{
    AggregateExpression, AggregateFunction, Expression, Function, GraphPattern, OrderExpression,
    PropertyPathExpression,
};
use spargebra::term::{BlankNode, Literal, NamedNodePattern, TermPattern, TriplePattern, Variable};
use spargebra::{Query, SparqlParser};
use std::collections::HashMap;

/// Maximum accepted query text size in bytes. Bounds parser work on
/// user-supplied input (peg grammars can be slow on pathological
/// input); 64 KiB is far beyond any realistic SELECT query.
pub const MAX_SPARQL_QUERY_BYTES: usize = 64 * 1024;

/// The term kinds of one triple pattern, for SQL translation
/// planning (e.g. a variable predicate cannot map to a single SQL
/// column predicate).
#[derive(Clone, Debug, PartialEq)]
pub struct TripleShape {
    /// The subject is a variable.
    pub subject_variable: bool,
    /// The predicate is a variable (vs a constant IRI).
    pub predicate_variable: bool,
    /// The object is a variable.
    pub object_variable: bool,
    /// The object is a literal constant.
    pub object_literal: bool,
}

/// A structured summary of a parsed SPARQL SELECT query.
#[derive(Clone, Debug, PartialEq)]
pub struct SparqlQuerySummary {
    /// Projection variable names in projection order, without the
    /// `?`/`$` sigil (oxrdf stores bare identifiers). For `SELECT *`
    /// spargebra expands the star to the sorted in-scope variables,
    /// so this lists those; see [`SparqlQuerySummary::select_star`].
    pub projection: Vec<String>,
    /// Best-effort text-level flag: the projection was written as
    /// `SELECT *` (optionally with DISTINCT/REDUCED).
    pub select_star: bool,
    /// Number of triple patterns in basic graph patterns.
    pub triple_patterns: usize,
    /// Term kinds of each triple pattern, in pattern order.
    pub triple_shapes: Vec<TripleShape>,
    /// Number of property-path patterns.
    pub path_patterns: usize,
    /// Any OPTIONAL (left join) appears.
    pub has_optional: bool,
    /// Any FILTER appears.
    pub has_filter: bool,
    /// Any FILTER expression calls `regex(...)`.
    pub has_regex_filter: bool,
    /// Any FILTER expression uses a comparison operator (`>`, `>=`,
    /// `<`, `<=` — a range filter).
    pub has_range_filter: bool,
    /// Any ORDER BY appears.
    pub has_order_by: bool,
    /// SELECT DISTINCT.
    pub distinct: bool,
    /// SELECT REDUCED.
    pub reduced: bool,
    /// The LIMIT value, if a LIMIT clause was present.
    pub limit: Option<usize>,
    /// The OFFSET value, if an OFFSET clause with a positive value
    /// was present (`OFFSET 0` reports None — semantically identical
    /// to no OFFSET).
    pub offset: Option<usize>,
    /// A SERVICE (federated query) clause appears. Outside the
    /// light-tier scope: flagged here so the caller / translator can
    /// reject it; never executed by this module.
    pub has_service: bool,
    /// PREFIX declarations recovered from the raw query text as
    /// (name, IRI) pairs in declaration order. Text-level extraction
    /// (see the module docs): spargebra resolves prefixes away during
    /// parsing, so they are not in the AST.
    pub prefixes: Vec<(String, String)>,
}

/// Parses `query` as a SPARQL SELECT query and returns its summary.
///
/// Non-SELECT query forms (CONSTRUCT, DESCRIBE, ASK) are rejected —
/// the light tier is SELECT-only. Update queries (INSERT/DELETE/…)
/// fail at parse time: spargebra parses them through a separate entry
/// point, so they are syntax errors here. Query text longer than
/// [`MAX_SPARQL_QUERY_BYTES`] is rejected before parsing.
pub fn parse_select_query(query: &str) -> Result<SparqlQuerySummary, RefineError> {
    let parsed = parse_query_checked(query)?;
    let peeled = peel_select(&parsed)?;
    let (prefixes, select_star) = scan_prologue(query);
    let mut summary = SparqlQuerySummary {
        projection: peeled.projection,
        select_star,
        triple_patterns: 0,
        triple_shapes: Vec::new(),
        path_patterns: 0,
        has_optional: false,
        has_filter: false,
        has_regex_filter: false,
        has_range_filter: false,
        has_order_by: peeled.order_by.is_some(),
        distinct: peeled.distinct,
        reduced: peeled.reduced,
        limit: peeled.limit,
        offset: peeled.offset,
        has_service: false,
        prefixes,
    };
    walk_pattern(peeled.root, &mut summary);
    Ok(summary)
}

/// Validates the size cap and parses `query`, mapping failures to
/// [`RefineError::Expression`] with a "SPARQL parse error:" prefix.
/// Shared by [`parse_select_query`] and [`sparql_to_sql`].
fn parse_query_checked(query: &str) -> Result<Query, RefineError> {
    if query.len() > MAX_SPARQL_QUERY_BYTES {
        return Err(RefineError::Expression(format!(
            "SPARQL query error: query of {} bytes exceeds the {MAX_SPARQL_QUERY_BYTES}-byte limit",
            query.len()
        )));
    }
    SparqlParser::new()
        .parse_query(query)
        .map_err(|e| RefineError::Expression(format!("SPARQL parse error: {e}")))
}

/// The root solution modifiers peeled off a parsed SELECT query,
/// plus the WHERE-tree root with those modifiers stripped.
struct PeeledSelect<'a> {
    /// The WHERE-tree root (root modifiers stripped).
    root: &'a GraphPattern,
    /// Projection variable names (bare, no sigil).
    projection: Vec<String>,
    distinct: bool,
    reduced: bool,
    limit: Option<usize>,
    offset: Option<usize>,
    order_by: Option<&'a [OrderExpression]>,
    /// A FROM dataset clause was present (rejected by the translator;
    /// not surfaced by the summary struct).
    has_dataset: bool,
}

/// Requires the SELECT form and peels the root solution modifiers in
/// the parser's build order (outermost first: Slice, Distinct/Reduced,
/// Project, OrderBy — spargebra wraps the WHERE tree in exactly that
/// order), so a subselect's own modifiers deeper in the tree are never
/// mistaken for the outer query's. Shared by [`parse_select_query`]
/// and [`sparql_to_sql`].
fn peel_select(query: &Query) -> Result<PeeledSelect<'_>, RefineError> {
    let (pattern, has_dataset) = match query {
        Query::Select {
            pattern, dataset, ..
        } => (pattern, dataset.is_some()),
        Query::Construct { .. } => return Err(non_select_error("CONSTRUCT")),
        Query::Describe { .. } => return Err(non_select_error("DESCRIBE")),
        Query::Ask { .. } => return Err(non_select_error("ASK")),
    };
    let mut peeled = PeeledSelect {
        root: pattern,
        projection: Vec::new(),
        distinct: false,
        reduced: false,
        limit: None,
        offset: None,
        order_by: None,
        has_dataset,
    };
    let mut root = pattern;
    if let GraphPattern::Slice {
        inner,
        start,
        length,
    } = root
    {
        peeled.limit = *length;
        peeled.offset = (*start > 0).then_some(*start);
        root = &**inner;
    }
    if let GraphPattern::Distinct { inner } = root {
        peeled.distinct = true;
        root = &**inner;
    } else if let GraphPattern::Reduced { inner } = root {
        peeled.reduced = true;
        root = &**inner;
    }
    if let GraphPattern::Project { inner, variables } = root {
        peeled.projection = variables
            .iter()
            .map(|v| v.as_str().to_string())
            .collect();
        root = &**inner;
    }
    if let GraphPattern::OrderBy { inner, expression } = root {
        peeled.order_by = Some(expression.as_slice());
        root = &**inner;
    }
    peeled.root = root;
    Ok(peeled)
}

/// Builds the rejection error for a non-SELECT query form.
fn non_select_error(form: &str) -> RefineError {
    RefineError::Expression(format!(
        "SPARQL query error: only SELECT queries are supported, got {form}"
    ))
}

/// Walks the WHERE tree accumulating pattern statistics. Root solution
/// modifiers were already peeled by the caller; modifier nodes nested
/// deeper (subselects) are recursed through without their modifier
/// semantics being recorded.
///
/// The match names every `GraphPattern` variant compiled under
/// spargebra's default features; the cfg-gated `Lateral` variant
/// (feature `sep-0006`, not enabled here) would make this match
/// non-exhaustive and fail compilation loudly if that feature were
/// ever enabled — intended, so the walker gets updated deliberately.
fn walk_pattern(pattern: &GraphPattern, summary: &mut SparqlQuerySummary) {
    match pattern {
        GraphPattern::Bgp { patterns } => {
            for triple in patterns {
                summary.triple_patterns += 1;
                summary.triple_shapes.push(shape_of(triple));
            }
        }
        GraphPattern::Path { .. } => summary.path_patterns += 1,
        GraphPattern::Join { left, right } => {
            walk_pattern(left, summary);
            walk_pattern(right, summary);
        }
        GraphPattern::LeftJoin {
            left,
            right,
            expression,
        } => {
            summary.has_optional = true;
            walk_pattern(left, summary);
            walk_pattern(right, summary);
            if let Some(expr) = expression {
                walk_expression(expr, summary);
            }
        }
        GraphPattern::Filter { expr, inner } => {
            summary.has_filter = true;
            walk_expression(expr, summary);
            walk_pattern(inner, summary);
        }
        GraphPattern::Union { left, right } => {
            walk_pattern(left, summary);
            walk_pattern(right, summary);
        }
        GraphPattern::Graph { inner, .. } => walk_pattern(inner, summary),
        GraphPattern::Extend { inner, .. } => walk_pattern(inner, summary),
        GraphPattern::Minus { left, right } => {
            walk_pattern(left, summary);
            walk_pattern(right, summary);
        }
        GraphPattern::Values { .. } => {}
        GraphPattern::OrderBy { inner, .. } => walk_pattern(inner, summary),
        GraphPattern::Project { inner, .. } => walk_pattern(inner, summary),
        GraphPattern::Distinct { inner } => walk_pattern(inner, summary),
        GraphPattern::Reduced { inner } => walk_pattern(inner, summary),
        GraphPattern::Slice { inner, .. } => walk_pattern(inner, summary),
        GraphPattern::Group { inner, .. } => walk_pattern(inner, summary),
        GraphPattern::Service { inner, .. } => {
            summary.has_service = true;
            walk_pattern(inner, summary);
        }
    }
}

/// Classifies one triple pattern's term kinds.
///
/// Like [`walk_pattern`], this names every `TermPattern` /
/// `NamedNodePattern` variant compiled under default features; the
/// cfg-gated `Triple` variants (feature `sparql-12`) fail compilation
/// loudly if that feature were ever enabled.
fn shape_of(triple: &TriplePattern) -> TripleShape {
    TripleShape {
        subject_variable: matches!(triple.subject, TermPattern::Variable(_)),
        predicate_variable: matches!(triple.predicate, NamedNodePattern::Variable(_)),
        object_variable: matches!(triple.object, TermPattern::Variable(_)),
        object_literal: matches!(triple.object, TermPattern::Literal(_)),
    }
}

/// Walks a FILTER (or OPTIONAL's filter) expression, flagging
/// `regex(...)` calls and comparison operators anywhere in the tree.
///
/// Exhaustive over `Expression`'s 24 variants (none are cfg-gated in
/// spargebra 0.4.9); the `Function` match uses a wildcard because
/// most functions are irrelevant here.
fn walk_expression(expr: &Expression, summary: &mut SparqlQuerySummary) {
    match expr {
        Expression::Greater(a, b)
        | Expression::GreaterOrEqual(a, b)
        | Expression::Less(a, b)
        | Expression::LessOrEqual(a, b) => {
            summary.has_range_filter = true;
            walk_expression(a, summary);
            walk_expression(b, summary);
        }
        Expression::FunctionCall(Function::Regex, args) => {
            summary.has_regex_filter = true;
            for arg in args {
                walk_expression(arg, summary);
            }
        }
        Expression::FunctionCall(_, args) => {
            for arg in args {
                walk_expression(arg, summary);
            }
        }
        Expression::Or(a, b)
        | Expression::And(a, b)
        | Expression::Equal(a, b)
        | Expression::SameTerm(a, b)
        | Expression::Add(a, b)
        | Expression::Subtract(a, b)
        | Expression::Multiply(a, b)
        | Expression::Divide(a, b) => {
            walk_expression(a, summary);
            walk_expression(b, summary);
        }
        Expression::In(a, list) => {
            walk_expression(a, summary);
            for item in list {
                walk_expression(item, summary);
            }
        }
        Expression::UnaryPlus(a) | Expression::UnaryMinus(a) | Expression::Not(a) => {
            walk_expression(a, summary);
        }
        Expression::If(a, b, c) => {
            walk_expression(a, summary);
            walk_expression(b, summary);
            walk_expression(c, summary);
        }
        Expression::Coalesce(list) => {
            for item in list {
                walk_expression(item, summary);
            }
        }
        Expression::Exists(pattern) => walk_pattern(pattern, summary),
        Expression::NamedNode(_)
        | Expression::Literal(_)
        | Expression::Variable(_)
        | Expression::Bound(_) => {}
    }
}

// ----- AST-to-SQL translation --------------------------------------------

/// The name of the triple table the generated SQL queries, with
/// columns `subject`, `predicate`, `object` (all VARCHAR). The app
/// builds it from an [`import_rdf`](crate::importer::import_rdf) grid
/// by unpivoting: one row per (grid row, predicate column) whose cell
/// is non-null — (the row's `subject` cell, the predicate column's
/// name — the full predicate IRI, the cell text). Cell rendering
/// matches the importer exactly (full IRIs, blank-node labels, bare
/// literal lexical forms), so query constants bind as plain strings.
pub const RDF_TRIPLES_TABLE: &str = "rdf_triples";

/// Parameterized SQL generated by [`sparql_to_sql`].
#[derive(Clone, Debug, PartialEq)]
pub struct SparqlSql {
    /// The SQL text. Constants appear as `?` placeholders in `params`
    /// order — never interpolated, so query constants cannot inject
    /// SQL. Identifiers (column aliases) come from validated variable
    /// names and are double-quoted.
    pub sql: String,
    /// Bind parameters in placeholder order. All values are strings:
    /// the triple table is all-VARCHAR.
    pub params: Vec<String>,
}

/// Translates a SPARQL SELECT query into parameterized DuckDB SQL
/// over the [`RDF_TRIPLES_TABLE`] triple table.
///
/// Supported: plain triple patterns with variables and constants
/// (multi-pattern queries become JOINs on shared variables; disjoint
/// patterns become CROSS JOINs — the SPARQL cartesian product),
/// `SELECT *` (via the parser's in-scope expansion), DISTINCT,
/// LIMIT/OFFSET, ORDER BY on plain variables (ascending and
/// descending) and on numeric-arithmetic expressions (every
/// leaf operand TRY_CAST-wrapped — see the module docs), FILTER with comparison operators (`=`, `!=`, `<`,
/// `>`, `<=`, `>=`), `regex()`, `BOUND()`, `EXISTS`/`NOT EXISTS`
/// graph patterns (correlated subqueries; see the module
/// docs), and `&&`/`||`/`!`
/// combinations, and OPTIONAL (LEFT JOIN; multi-pattern optional
/// groups become a parenthesized cross product whose conditions all
/// live in the ON clause — putting them in WHERE would silently turn
/// the LEFT JOIN inner). Aggregates (phases 5-6): COUNT(*),
/// COUNT(?v), SUM(?v), AVG(?v), MIN(?v), MAX(?v) — each also with
/// DISTINCT ?v — with GROUP BY, translated with the
/// subquery shape described below. Simple sequence paths (`ex:p/ex:q`) and
/// reverse paths (`^ex:p`) are supported: spargebra decomposes them
/// into plain triple patterns joined by a generated blank node, and
/// pattern blank nodes are treated as anonymous existential join
/// variables (their SPARQL meaning as non-distinguished variables) —
/// generated labels never appear in the SQL. Further path forms
/// negated property sets (`predicate != ?` per IRI),
/// plain-IRI alternatives (flattened to `predicate IN (?, …)`), and
/// zero-or-one over a plain IRI (OPTIONAL-shaped LEFT JOIN; bound or
/// constant subject only) — see the module docs. Literal constants match
/// the bare lexical form (datatype/language dropped), consistent with
/// the importer's rendering; regex uses DuckDB's RE2 dialect rather
/// than XPath regex.
///
/// Numeric coercion rule: when a comparison has exactly one
/// side that is a numeric-literal constant (xsd:integer/decimal/
/// double and the other integer datatypes — bare `30` parses as
/// xsd:integer, quoted `"30"` as xsd:string) and the other side is a
/// variable column, the column side is wrapped in
/// `TRY_CAST(… AS DOUBLE)` so the comparison is numeric over the
/// all-VARCHAR triple table; non-numeric cells cast to NULL and are
/// filtered out instead of erroring. String constants and
/// constant-vs-constant comparisons keep plain string comparison.
///
/// Filter semantics notes: a top-level FILTER renders in WHERE —
/// references to optional-bound variables propagate NULL, which
/// discards the row exactly like SPARQL's unbound-variable error.
/// A FILTER inside an OPTIONAL group renders in that group's ON
/// clause. An OPTIONAL without any preceding required pattern is
/// rejected (there is no left table to preserve).
///
/// Rejected with clear "SPARQL translate error:" messages: UNION,
/// MINUS, GRAPH, VALUES, BIND/projection expressions, non-grouped
/// variables in HAVING (including SELECT aliases),
/// GROUP_CONCAT, SAMPLE and custom aggregates (plus COUNT(DISTINCT *)
/// and non-variable aggregate arguments), subselects, SERVICE, FROM
/// dataset clauses, SELECT REDUCED, recursive property paths (`*`/`+`),
/// complex alternatives and zero-or-one inners, zero-or-one with an
/// unbound subject or no preceding pattern, and property paths inside
/// OPTIONAL or EXISTS patterns, ORDER BY function calls
/// and non-arithmetic/constant expressions, EXISTS outside FILTER
/// (HAVING, ORDER BY, SELECT expressions) and non-Bgp/Join patterns
/// inside EXISTS (OPTIONAL, FILTER, UNION, …), FILTER functions
/// other than regex(), and empty WHERE clauses.
///
/// Aggregate queries (phases 5-6) use a subquery shape: the inner
/// query is the row-level translation above, projecting exactly the
/// GROUP BY keys and aggregate argument variables; the outer query
/// renders `SELECT <keys>, AGG(...) AS <alias> FROM (<inner>)
/// AS "_sparql_inner" GROUP BY <keys>`. SQL aggregates skip NULLs,
/// which matches SPARQL's treatment of unbound values (unbound
/// variables, including OPTIONAL misses, render as NULL), and NULL
/// GROUP BY keys group together like SPARQL's unbound key. SUM and
/// AVG wrap their argument in TRY_CAST(… AS DOUBLE) and MIN/MAX
/// compare lexicographically — the coercion deviations (including
/// the uniform NULL result on empty input) are documented in the
/// module docs. ORDER BY
/// (keys and aggregate aliases only), LIMIT/OFFSET and DISTINCT
/// render on the outer query; all bind params stay inner. HAVING
/// HAVING renders between GROUP BY and ORDER BY, with params
/// ordered inner → HAVING → ORDER BY. A global COUNT(*) with no keys
/// or arguments
/// projects a dummy `NULL AS "_sparql_row"` inner column so the
/// subquery is valid SQL. A projected variable that
/// no pattern binds translates as `NULL AS "name"` (SPARQL unbound).
/// An OFFSET without LIMIT emits a standalone `OFFSET` clause,
/// assuming DuckDB's PostgreSQL-compatible syntax.
pub fn sparql_to_sql(query: &str) -> Result<SparqlSql, RefineError> {
    let parsed = parse_query_checked(query)?;
    let peeled = peel_select(&parsed)?;
    translate(&peeled)
}

/// The build error for an unsupported query shape.
fn unsupported(what: &str) -> RefineError {
    RefineError::Expression(format!("SPARQL translate error: {what} is not supported yet"))
}

/// A join variable: a named variable or a pattern blank node (an
/// anonymous existential — see [`sparql_to_sql`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum BindKey {
    Var(String),
    Blank(BlankNode),
}

/// Where a join variable's value lives: the alias and column of its
/// first occurrence.
#[derive(Clone, Copy)]
struct Home {
    alias: usize,
    column: &'static str,
}

/// One SQL condition with its bind parameters, so parameters always
/// stay in text order no matter how conditions are grouped into
/// clauses.
struct Cond {
    sql: String,
    params: Vec<String>,
}

#[derive(Default)]
struct ExistsConditions {
    local: Vec<Cond>,
    cross: Vec<Cond>,
}

/// One item of the FROM chain, in algebraic order.
enum FromItem {
    /// The first (required) table of the query.
    Base { alias: usize },
    /// An inner join to a required pattern; an empty `on` renders as
    /// CROSS JOIN (the SPARQL cartesian product).
    Join { alias: usize, on: Vec<Cond> },
    /// A LEFT JOIN to an OPTIONAL group.
    LeftJoin(LeftJoinOut),
}

/// A translated OPTIONAL group: its table source (a parenthesized
/// cross product for multi-pattern groups), its ON conditions
/// (constants, filters and links to outer variables all live here —
/// putting them in WHERE would silently turn the LEFT JOIN inner),
/// and the OPTIONALs nested inside this group.
struct LeftJoinOut {
    source: String,
    on: Vec<Cond>,
    nested: Vec<LeftJoinOut>,
}

/// The recursive group translator. Bindings are shared across
/// required and optional patterns, so optionals join on required
/// variables and vice versa; aliases are allocated in processing
/// order.
#[derive(Default)]
struct Translator {
    bindings: HashMap<BindKey, Home>,
    next_alias: usize,
}

impl Translator {
    /// Allocates the next table alias.
    fn alloc_alias(&mut self) -> usize {
        let alias = self.next_alias;
        self.next_alias += 1;
        alias
    }

    /// Binds one subject/object term: variables and blank nodes become
    /// join keys (first occurrence defines the home column, repeats
    /// become equality conditions), constants become `?` parameters.
    /// `local` collects same-alias repeats and constants; `cross`
    /// collects repeats whose home is a different alias. Callers route
    /// the two lists per mode (required flow: WHERE vs JOIN ON;
    /// optional groups: both into the group's ON).
    fn bind_term(
        &mut self,
        term: &TermPattern,
        alias: usize,
        column: &'static str,
        local: &mut Vec<Cond>,
        cross: &mut Vec<Cond>,
    ) {
        let col_expr = format!("t{alias}.{column}");
        match term {
            TermPattern::Variable(v) => self.bind_key(
                BindKey::Var(v.as_str().to_string()),
                col_expr,
                alias,
                column,
                local,
                cross,
            ),
            TermPattern::BlankNode(b) => self.bind_key(
                BindKey::Blank(b.clone()),
                col_expr,
                alias,
                column,
                local,
                cross,
            ),
            TermPattern::NamedNode(n) => local.push(Cond {
                sql: format!("{col_expr} = ?"),
                params: vec![n.as_str().to_string()],
            }),
            TermPattern::Literal(l) => local.push(Cond {
                sql: format!("{col_expr} = ?"),
                params: vec![l.value().to_string()],
            }),
        }
    }

    /// Binds the predicate term (a variable join key or a constant IRI
    /// parameter).
    fn bind_predicate(
        &mut self,
        pred: &NamedNodePattern,
        alias: usize,
        local: &mut Vec<Cond>,
        cross: &mut Vec<Cond>,
    ) {
        let col_expr = format!("t{alias}.predicate");
        match pred {
            NamedNodePattern::Variable(v) => self.bind_key(
                BindKey::Var(v.as_str().to_string()),
                col_expr,
                alias,
                "predicate",
                local,
                cross,
            ),
            NamedNodePattern::NamedNode(n) => local.push(Cond {
                sql: format!("{col_expr} = ?"),
                params: vec![n.as_str().to_string()],
            }),
        }
    }

    /// Records a join key: first occurrence defines its home column;
    /// repeats become equality conditions — `local` when both sides
    /// are the same table alias, `cross` otherwise.
    fn bind_key(
        &mut self,
        key: BindKey,
        col_expr: String,
        alias: usize,
        column: &'static str,
        local: &mut Vec<Cond>,
        cross: &mut Vec<Cond>,
    ) {
        let existing = self.bindings.get(&key).copied();
        match existing {
            Some(home) => {
                let home_expr = format!("t{}.{}", home.alias, home.column);
                let cond = Cond {
                    sql: format!("{col_expr} = {home_expr}"),
                    params: Vec::new(),
                };
                if home.alias == alias {
                    local.push(cond);
                } else {
                    cross.push(cond);
                }
            }
            None => {
                self.bindings.insert(key, Home { alias, column });
            }
        }
    }

    /// Processes one node of the required (top-level) flow. Filter
    /// nodes process their inner pattern FIRST so the filter expression
    /// sees all bindings (spargebra wraps a group's collected filters
    /// around the whole group, so this is also the semantically correct
    /// order).
    fn process_mandatory_node(
        &mut self,
        node: &GraphPattern,
        items: &mut Vec<FromItem>,
        where_conds: &mut Vec<Cond>,
    ) -> Result<(), RefineError> {
        match node {
            GraphPattern::Bgp { patterns } => {
                for triple in patterns {
                    self.process_mandatory_pattern(triple, items, where_conds);
                }
            }
            GraphPattern::Join { left, right } => {
                self.process_mandatory_node(left, items, where_conds)?;
                self.process_mandatory_node(right, items, where_conds)?;
            }
            GraphPattern::LeftJoin {
                left,
                right,
                expression,
            } => {
                self.process_mandatory_node(left, items, where_conds)?;
                let group = self.process_optional_group(right, expression.as_ref())?;
                items.push(FromItem::LeftJoin(group));
            }
            GraphPattern::Filter { expr, inner } => {
                self.process_mandatory_node(inner, items, where_conds)?;
                let cond = self.translate_filter_expr(expr)?;
                where_conds.push(cond);
            }
            GraphPattern::Path {
                subject,
                path,
                object,
            } => {
                self.process_mandatory_path(subject, path, object, items, where_conds)?;
            }
            other => return Err(unsupported_node(other)),
        }
        Ok(())
    }

    /// Processes one required triple pattern. The first pattern of the
    /// query becomes the FROM base table; later ones become JOIN items
    /// (empty `on` renders as CROSS JOIN). Constants and same-alias
    /// repeats go to WHERE; cross-alias repeats to the JOIN's ON —
    /// standard row-level routing.
    fn process_mandatory_pattern(
        &mut self,
        triple: &TriplePattern,
        items: &mut Vec<FromItem>,
        where_conds: &mut Vec<Cond>,
    ) {
        let alias = self.alloc_alias();
        let mut local: Vec<Cond> = Vec::new();
        let mut cross: Vec<Cond> = Vec::new();
        self.bind_term(&triple.subject, alias, "subject", &mut local, &mut cross);
        self.bind_predicate(&triple.predicate, alias, &mut local, &mut cross);
        self.bind_term(&triple.object, alias, "object", &mut local, &mut cross);
        where_conds.extend(local);
        if items.is_empty() {
            // The first pattern has no earlier aliases, so `cross` is
            // always empty here.
            items.push(FromItem::Base { alias });
        } else {
            items.push(FromItem::Join { alias, on: cross });
        }
    }

    /// Translates a surviving `GraphPattern::Path` node in the
    /// mandatory flow. spargebra decomposes plain IRIs,
    /// reverse paths and sequences into ordinary triple patterns
    /// before this point, so the surviving forms are negated property
    /// sets, alternatives, zero-or-one, and the recursive operators.
    ///
    /// Supported: negated property sets (`predicate != ?` per IRI),
    /// alternatives of plain IRIs (flattened to `predicate IN (?, …)`),
    /// and zero-or-one over a plain IRI (OPTIONAL-shaped LEFT JOIN;
    /// the subject must already be bound or a constant, and a
    /// preceding pattern must exist — the same restriction class as
    /// OPTIONAL without a preceding required pattern). Zero-or-more,
    /// one-or-more, complex alternatives and complex zero-or-one
    /// inners are rejected with clear messages (recursive CTE support
    /// is deferred to a follow-up phase).
    fn process_mandatory_path(
        &mut self,
        subject: &TermPattern,
        path: &PropertyPathExpression,
        object: &TermPattern,
        items: &mut Vec<FromItem>,
        where_conds: &mut Vec<Cond>,
    ) -> Result<(), RefineError> {
        match path {
            PropertyPathExpression::NegatedPropertySet(iris) => {
                let alias = self.alloc_alias();
                let mut local: Vec<Cond> = Vec::new();
                let mut cross: Vec<Cond> = Vec::new();
                self.bind_term(subject, alias, "subject", &mut local, &mut cross);
                self.bind_term(object, alias, "object", &mut local, &mut cross);
                for iri in iris {
                    local.push(Cond {
                        sql: format!("t{alias}.predicate != ?"),
                        params: vec![iri.as_str().to_string()],
                    });
                }
                where_conds.extend(local);
                if items.is_empty() {
                    items.push(FromItem::Base { alias });
                } else {
                    items.push(FromItem::Join { alias, on: cross });
                }
                Ok(())
            }
            PropertyPathExpression::Alternative(..) => {
                let mut iris: Vec<String> = Vec::new();
                flatten_alternative(path, &mut iris)?;
                let alias = self.alloc_alias();
                let mut local: Vec<Cond> = Vec::new();
                let mut cross: Vec<Cond> = Vec::new();
                self.bind_term(subject, alias, "subject", &mut local, &mut cross);
                self.bind_term(object, alias, "object", &mut local, &mut cross);
                let placeholders = vec!["?"; iris.len()].join(", ");
                local.push(Cond {
                    sql: format!("t{alias}.predicate IN ({placeholders})"),
                    params: iris,
                });
                where_conds.extend(local);
                if items.is_empty() {
                    items.push(FromItem::Base { alias });
                } else {
                    items.push(FromItem::Join { alias, on: cross });
                }
                Ok(())
            }
            PropertyPathExpression::ZeroOrOne(inner) => {
                // Only plain-IRI inners are supported; complex inners
                // are deferred with the recursive-path follow-up.
                let PropertyPathExpression::NamedNode(iri) = inner.as_ref() else {
                    return Err(unsupported(
                        "zero-or-one paths over complex path expressions",
                    ));
                };
                // The LEFT JOIN needs a left table, and an unbound
                // subject variable would require all-subjects
                // semantics that don't map onto the FROM chain.
                if items.is_empty() {
                    return Err(unsupported(
                        "zero-or-one path without a preceding required pattern",
                    ));
                }
                let alias = self.alloc_alias();
                let mut on: Vec<Cond> = Vec::new();
                match subject {
                    TermPattern::Variable(v) => {
                        let key = BindKey::Var(v.as_str().to_string());
                        match self.bindings.get(&key).copied() {
                            Some(home) => on.push(Cond {
                                sql: format!(
                                    "t{alias}.subject = t{}.{}",
                                    home.alias, home.column
                                ),
                                params: Vec::new(),
                            }),
                            None => {
                                return Err(unsupported(
                                    "zero-or-one path with an unbound subject variable",
                                ))
                            }
                        }
                    }
                    TermPattern::NamedNode(n) => on.push(Cond {
                        sql: format!("t{alias}.subject = ?"),
                        params: vec![n.as_str().to_string()],
                    }),
                    TermPattern::Literal(l) => on.push(Cond {
                        sql: format!("t{alias}.subject = ?"),
                        params: vec![l.value().to_string()],
                    }),
                    TermPattern::BlankNode(_) => {
                        return Err(unsupported(
                            "zero-or-one path with a blank-node subject",
                        ))
                    }
                }
                on.push(Cond {
                    sql: format!("t{alias}.predicate = ?"),
                    params: vec![iri.as_str().to_string()],
                });
                match object {
                    TermPattern::Variable(v) => {
                        let key = BindKey::Var(v.as_str().to_string());
                        match self.bindings.get(&key).copied() {
                            Some(home) => on.push(Cond {
                                sql: format!(
                                    "t{alias}.object = t{}.{}",
                                    home.alias, home.column
                                ),
                                params: Vec::new(),
                            }),
                            None => {
                                // Unbound object: binds via the LEFT
                                // JOIN column, NULL when no edge
                                // exists — exactly SPARQL's unbound.
                                self.bindings
                                    .insert(key, Home { alias, column: "object" });
                            }
                        }
                    }
                    TermPattern::BlankNode(b) => {
                        let key = BindKey::Blank(b.clone());
                        match self.bindings.get(&key).copied() {
                            Some(home) => on.push(Cond {
                                sql: format!(
                                    "t{alias}.object = t{}.{}",
                                    home.alias, home.column
                                ),
                                params: Vec::new(),
                            }),
                            None => {
                                self.bindings
                                    .insert(key, Home { alias, column: "object" });
                            }
                        }
                    }
                    TermPattern::NamedNode(n) => on.push(Cond {
                        sql: format!("t{alias}.object = ?"),
                        params: vec![n.as_str().to_string()],
                    }),
                    TermPattern::Literal(l) => on.push(Cond {
                        sql: format!("t{alias}.object = ?"),
                        params: vec![l.value().to_string()],
                    }),
                }
                items.push(FromItem::LeftJoin(LeftJoinOut {
                    source: format!("{RDF_TRIPLES_TABLE} AS t{alias}"),
                    on,
                    nested: Vec::new(),
                }));
                Ok(())
            }
            PropertyPathExpression::ZeroOrMore(_) | PropertyPathExpression::OneOrMore(_) => {
                Err(unsupported(
                    "zero-or-more and one-or-more paths (recursive CTE support deferred)",
                ))
            }
            // spargebra decomposes these before a Path node can
            // survive; reject defensively if one ever appears.
            PropertyPathExpression::NamedNode(_)
            | PropertyPathExpression::Reverse(_)
            | PropertyPathExpression::Sequence(..) => {
                Err(unsupported("unexpected simple path form in Path node"))
            }
        }
    }

    /// Processes an OPTIONAL group into a LEFT JOIN clause. All of the
    /// group's conditions — constants, filters, repeats within the
    /// group, and links to outer variables — land in the ON clause:
    /// putting them in WHERE would silently turn the LEFT JOIN inner.
    /// Multi-pattern groups become a parenthesized cross product whose
    /// rows the ON filters (correct, if not the fastest plan).
    fn process_optional_group(
        &mut self,
        right: &GraphPattern,
        expression: Option<&Expression>,
    ) -> Result<LeftJoinOut, RefineError> {
        let mut aliases: Vec<usize> = Vec::new();
        let mut conds: Vec<Cond> = Vec::new();
        let mut nested: Vec<LeftJoinOut> = Vec::new();
        self.process_optional_node(right, &mut aliases, &mut conds, &mut nested)?;
        if let Some(expr) = expression {
            // spargebra extracts an OPTIONAL group's own filter into
            // LeftJoin.expression instead of a Filter node.
            let cond = self.translate_filter_expr(expr)?;
            conds.push(cond);
        }
        let source = match aliases.as_slice() {
            [] => return Err(unsupported("empty OPTIONAL groups")),
            [one] => format!("{RDF_TRIPLES_TABLE} AS t{one}"),
            many => {
                let inner = many
                    .iter()
                    .map(|a| format!("{RDF_TRIPLES_TABLE} AS t{a}"))
                    .collect::<Vec<_>>()
                    .join(" CROSS JOIN ");
                format!("({inner})")
            }
        };
        Ok(LeftJoinOut {
            source,
            on: conds,
            nested,
        })
    }

    /// Processes one node inside an OPTIONAL group. Every condition
    /// routes to the group's ON list (cross-alias repeats first, then
    /// same-alias repeats and constants, per pattern); nested
    /// OPTIONALs become nested LEFT JOIN clauses.
    fn process_optional_node(
        &mut self,
        node: &GraphPattern,
        aliases: &mut Vec<usize>,
        conds: &mut Vec<Cond>,
        nested: &mut Vec<LeftJoinOut>,
    ) -> Result<(), RefineError> {
        match node {
            GraphPattern::Bgp { patterns } => {
                for triple in patterns {
                    let alias = self.alloc_alias();
                    aliases.push(alias);
                    let mut local: Vec<Cond> = Vec::new();
                    let mut cross: Vec<Cond> = Vec::new();
                    self.bind_term(&triple.subject, alias, "subject", &mut local, &mut cross);
                    self.bind_predicate(&triple.predicate, alias, &mut local, &mut cross);
                    self.bind_term(&triple.object, alias, "object", &mut local, &mut cross);
                    conds.extend(cross);
                    conds.extend(local);
                }
            }
            GraphPattern::Join { left, right } => {
                self.process_optional_node(left, aliases, conds, nested)?;
                self.process_optional_node(right, aliases, conds, nested)?;
            }
            GraphPattern::LeftJoin {
                left,
                right,
                expression,
            } => {
                self.process_optional_node(left, aliases, conds, nested)?;
                let group = self.process_optional_group(right, expression.as_ref())?;
                nested.push(group);
            }
            GraphPattern::Filter { expr, inner } => {
                self.process_optional_node(inner, aliases, conds, nested)?;
                let cond = self.translate_filter_expr(expr)?;
                conds.push(cond);
            }
            other => return Err(unsupported_node(other)),
        }
        Ok(())
    }

    /// Translates a FILTER expression to a SQL condition. Supported:
    /// variables (bound → their column; unbound → NULL, which filters
    /// the row exactly like SPARQL's unbound-variable error), literal
    /// and IRI constants (`?` params), the comparison operators
    /// (`=`, `!=`, `<`, `>`, `<=`, `>=`), `&&`/`||`/`!`, `regex()`
    /// (2 or 3 args → DuckDB `regexp_matches`), `BOUND()`, and
    /// `EXISTS`/`NOT EXISTS` graph patterns (correlated
    /// subqueries, see [`Translator::exists_cond`]).
    /// Comparisons are string comparisons over the all-VARCHAR triple
    /// table (documented limitation for numeric filters).
    fn translate_filter_expr(&mut self, expr: &Expression) -> Result<Cond, RefineError> {
        match expr {
            Expression::Variable(v) => {
                let key = BindKey::Var(v.as_str().to_string());
                let sql = match self.bindings.get(&key) {
                    Some(home) => format!("t{}.{}", home.alias, home.column),
                    None => "NULL".to_string(),
                };
                Ok(Cond {
                    sql,
                    params: Vec::new(),
                })
            }
            Expression::Literal(l) => Ok(Cond {
                sql: "?".to_string(),
                params: vec![l.value().to_string()],
            }),
            Expression::NamedNode(n) => Ok(Cond {
                sql: "?".to_string(),
                params: vec![n.as_str().to_string()],
            }),
            Expression::Equal(a, b) => self.comparison_filter(a, b, "="),
            Expression::Less(a, b) => self.comparison_filter(a, b, "<"),
            Expression::Greater(a, b) => self.comparison_filter(a, b, ">"),
            Expression::LessOrEqual(a, b) => self.comparison_filter(a, b, "<="),
            Expression::GreaterOrEqual(a, b) => self.comparison_filter(a, b, ">="),
            Expression::And(a, b) => self.binary_filter(a, b, "AND"),
            Expression::Or(a, b) => self.binary_filter(a, b, "OR"),
            Expression::Not(inner) => match inner.as_ref() {
                // `!=` parses as Not(Equal(a, b)).
                Expression::Equal(a, b) => self.comparison_filter(a, b, "!="),
                // `NOT EXISTS { … }` parses as Not(Exists(…)).
                Expression::Exists(pattern) => self.exists_cond(pattern, true),
                _ => {
                    let c = self.translate_filter_expr(inner)?;
                    Ok(Cond {
                        sql: format!("NOT ({})", c.sql),
                        params: c.params,
                    })
                }
            },
            Expression::Exists(pattern) => self.exists_cond(pattern, false),
            Expression::FunctionCall(Function::Regex, args) => {
                if args.len() != 2 && args.len() != 3 {
                    return Err(unsupported("regex() with other than 2 or 3 arguments"));
                }
                let mut parts: Vec<String> = Vec::new();
                let mut params: Vec<String> = Vec::new();
                for arg in args {
                    let c = self.translate_filter_expr(arg)?;
                    parts.push(c.sql);
                    params.extend(c.params);
                }
                Ok(Cond {
                    sql: format!("regexp_matches({})", parts.join(", ")),
                    params,
                })
            }
            Expression::FunctionCall(_, _) => {
                Err(unsupported("FILTER functions other than regex()"))
            }
            Expression::Bound(v) => {
                let key = BindKey::Var(v.as_str().to_string());
                let sql = match self.bindings.get(&key) {
                    Some(home) => format!("t{}.{} IS NOT NULL", home.alias, home.column),
                    None => "FALSE".to_string(),
                };
                Ok(Cond {
                    sql,
                    params: Vec::new(),
                })
            }
            other => Err(unsupported_filter_form(other)),
        }
    }

    /// Renders one ORDER BY part for a variable: its home column, or
    /// NULL when unbound; `desc` appends the DESC keyword (ascending
    /// is SQL's default and renders bare).
    /// Renders one ORDER BY part for a plain variable: its home
    /// column, or NULL when unbound. Plain variables order
    /// lexicographically over the all-VARCHAR table (the documented
    /// deviation, consistent with MIN/MAX ordering);
    /// numeric ordering is expressed through arithmetic expressions
    /// (see [`Translator::order_expr`]). Direction rendering (bare
    /// ascending, `DESC` descending) goes through [`with_direction`];
    /// NULL placement follows DuckDB's defaults (known deviation,
    /// see the module docs).
    fn order_part(&self, v: &Variable, desc: bool) -> String {
        with_direction(self.order_column(v), desc)
    }

    /// The home column of a variable for ORDER BY, or NULL when
    /// unbound.
    fn order_column(&self, v: &Variable) -> String {
        let key = BindKey::Var(v.as_str().to_string());
        match self.bindings.get(&key) {
            Some(home) => format!("t{}.{}", home.alias, home.column),
            None => "NULL".to_string(),
        }
    }

    /// Translates an ORDER BY arithmetic expression to a SQL value
    /// expression. Only numeric arithmetic (Add/Subtract/Multiply/
    /// Divide/UnaryPlus/UnaryMinus) over variables and numeric
    /// literals is supported; every leaf operand is wrapped in
    /// TRY_CAST(… AS DOUBLE) — the numeric coercion rule over the
    /// all-VARCHAR triple table — so arithmetic never errors on
    /// dirty data. Variable leaves resolve through `resolve` (the
    /// home column in plain queries, the validated outer alias in
    /// aggregate queries). Anything else is rejected with a clear
    /// message.
    fn order_expr(
        &self,
        expr: &Expression,
        resolve: &dyn Fn(&Variable) -> Result<String, RefineError>,
    ) -> Result<Cond, RefineError> {
        match expr {
            Expression::Variable(v) => {
                let column = resolve(v)?;
                Ok(Cond {
                    sql: format!("TRY_CAST({column} AS DOUBLE)"),
                    params: Vec::new(),
                })
            }
            Expression::Literal(l) => {
                if !is_numeric_literal(l) {
                    return Err(unsupported(
                        "ORDER BY arithmetic with a non-numeric literal",
                    ));
                }
                Ok(Cond {
                    sql: String::from("TRY_CAST(? AS DOUBLE)"),
                    params: vec![l.value().to_string()],
                })
            }
            Expression::Add(a, b) => self.order_binary(a, b, "+", resolve),
            Expression::Subtract(a, b) => self.order_binary(a, b, "-", resolve),
            Expression::Multiply(a, b) => self.order_binary(a, b, "*", resolve),
            Expression::Divide(a, b) => self.order_binary(a, b, "/", resolve),
            Expression::UnaryPlus(inner) => {
                let c = self.order_expr(inner, resolve)?;
                Ok(Cond {
                    sql: format!("(+{})", c.sql),
                    params: c.params,
                })
            }
            Expression::UnaryMinus(inner) => {
                let c = self.order_expr(inner, resolve)?;
                Ok(Cond {
                    sql: format!("(-{})", c.sql),
                    params: c.params,
                })
            }
            other => Err(unsupported_order_form(other)),
        }
    }

    /// Translates one binary arithmetic ORDER BY operation,
    /// parenthesized to preserve precedence; params concatenate
    /// left-then-right (text order).
    fn order_binary(
        &self,
        a: &Expression,
        b: &Expression,
        op: &str,
        resolve: &dyn Fn(&Variable) -> Result<String, RefineError>,
    ) -> Result<Cond, RefineError> {
        let l = self.order_expr(a, resolve)?;
        let r = self.order_expr(b, resolve)?;
        let mut params = l.params;
        params.extend(r.params);
        Ok(Cond {
            sql: format!("({} {} {})", l.sql, op, r.sql),
            params,
        })
    }

    /// Translates an EXISTS / NOT EXISTS graph pattern to a
    /// correlated SQL subquery condition. Outer-bound
    /// variables correlate — every occurrence becomes an equality
    /// condition against the outer home column; all other variables
    /// are existential locals bound within the subquery. Constants
    /// become params. Only Bgp/Join triple patterns are supported
    /// inside EXISTS; OPTIONAL, FILTER (hence nested EXISTS), UNION,
    /// MINUS, GRAPH, VALUES, SERVICE, BIND, subselects and aggregates
    /// are rejected with clear messages. An empty pattern renders
    /// `EXISTS (SELECT 1)` — spec-correct, since the empty pattern
    /// has exactly one solution. A LEFT JOIN anti-pattern for NOT
    /// EXISTS was considered and rejected: multi-match patterns would
    /// multiply outer rows, which EXISTS semantics forbid.
    fn exists_cond(
        &mut self,
        pattern: &GraphPattern,
        negated: bool,
    ) -> Result<Cond, RefineError> {
        let mut local: HashMap<BindKey, Home> = HashMap::new();
        let mut items: Vec<FromItem> = Vec::new();
        let mut conds: Vec<Cond> = Vec::new();
        self.exists_node(pattern, &mut local, &mut items, &mut conds)?;
        let mut inner = String::from("SELECT 1");
        let mut params: Vec<String> = Vec::new();
        if !items.is_empty() {
            inner.push_str(" FROM ");
            render_items(&items, &mut inner, &mut params);
            if !conds.is_empty() {
                inner.push_str(" WHERE ");
                render_conds(&conds, &mut inner, &mut params);
            }
        }
        let keyword = if negated { "NOT EXISTS" } else { "EXISTS" };
        Ok(Cond {
            sql: format!("{keyword} ({inner})"),
            params,
        })
    }

    /// Walks one node of an EXISTS pattern. Only Bgp and Join are
    /// supported; everything else is rejected with a clear message.
    fn exists_node(
        &mut self,
        node: &GraphPattern,
        local: &mut HashMap<BindKey, Home>,
        items: &mut Vec<FromItem>,
        conds: &mut Vec<Cond>,
    ) -> Result<(), RefineError> {
        match node {
            GraphPattern::Bgp { patterns } => {
                for triple in patterns {
                    self.exists_pattern(triple, local, items, conds);
                }
                Ok(())
            }
            GraphPattern::Join { left, right } => {
                self.exists_node(left, local, items, conds)?;
                self.exists_node(right, local, items, conds)
            }
            GraphPattern::LeftJoin { .. } => {
                Err(unsupported("OPTIONAL inside EXISTS patterns"))
            }
            GraphPattern::Filter { .. } => {
                Err(unsupported("FILTER inside EXISTS patterns"))
            }
            other => Err(unsupported_node(other)),
        }
    }

    /// Translates one triple pattern inside an EXISTS subquery. The
    /// first pattern becomes the subquery's base table — its
    /// correlation conditions ride in the subquery's WHERE, since a
    /// base table has no ON clause; later patterns become JOINs whose
    /// ON carries the cross-alias conditions.
    fn exists_pattern(
        &mut self,
        triple: &TriplePattern,
        local: &mut HashMap<BindKey, Home>,
        items: &mut Vec<FromItem>,
        conds: &mut Vec<Cond>,
    ) {
        let alias = self.alloc_alias();
        let mut conditions = ExistsConditions::default();
        self.exists_term(&triple.subject, alias, "subject", local, &mut conditions);
        self.exists_predicate(&triple.predicate, alias, local, &mut conditions);
        self.exists_term(&triple.object, alias, "object", local, &mut conditions);
        conds.extend(conditions.local);
        if items.is_empty() {
            conds.extend(conditions.cross);
            items.push(FromItem::Base { alias });
        } else {
            items.push(FromItem::Join {
                alias,
                on: conditions.cross,
            });
        }
    }

    /// Binds one subject/object term inside an EXISTS subquery:
    /// outer-bound variables correlate, others bind exists-locally;
    /// constants become params.
    fn exists_term(
        &self,
        term: &TermPattern,
        alias: usize,
        column: &'static str,
        local: &mut HashMap<BindKey, Home>,
        conditions: &mut ExistsConditions,
    ) {
        let col_expr = format!("t{alias}.{column}");
        match term {
            TermPattern::Variable(v) => self.exists_key(
                BindKey::Var(v.as_str().to_string()),
                col_expr,
                alias,
                column,
                local,
                conditions,
            ),
            TermPattern::BlankNode(b) => self.exists_key(
                BindKey::Blank(b.clone()),
                col_expr,
                alias,
                column,
                local,
                conditions,
            ),
            TermPattern::NamedNode(n) => conditions.local.push(Cond {
                sql: format!("{col_expr} = ?"),
                params: vec![n.as_str().to_string()],
            }),
            TermPattern::Literal(l) => conditions.local.push(Cond {
                sql: format!("{col_expr} = ?"),
                params: vec![l.value().to_string()],
            }),
        }
    }

    /// Binds the predicate term inside an EXISTS subquery.
    fn exists_predicate(
        &self,
        pred: &NamedNodePattern,
        alias: usize,
        local: &mut HashMap<BindKey, Home>,
        conditions: &mut ExistsConditions,
    ) {
        let col_expr = format!("t{alias}.predicate");
        match pred {
            NamedNodePattern::Variable(v) => self.exists_key(
                BindKey::Var(v.as_str().to_string()),
                col_expr,
                alias,
                "predicate",
                local,
                conditions,
            ),
            NamedNodePattern::NamedNode(n) => conditions.local.push(Cond {
                sql: format!("{col_expr} = ?"),
                params: vec![n.as_str().to_string()],
            }),
        }
    }

    /// Records a join key inside an EXISTS subquery. Outer-bound keys
    /// correlate — an equality condition against the outer home
    /// column at every occurrence. Exists-local keys bind on first
    /// occurrence and repeat as equality conditions: `conditions.local`
    /// when both sides share the table alias, `conditions.cross`
    /// otherwise.
    fn exists_key(
        &self,
        key: BindKey,
        col_expr: String,
        alias: usize,
        column: &'static str,
        local: &mut HashMap<BindKey, Home>,
        conditions: &mut ExistsConditions,
    ) {
        if let Some(home) = self.bindings.get(&key) {
            conditions.cross.push(Cond {
                sql: format!("{col_expr} = t{}.{}", home.alias, home.column),
                params: Vec::new(),
            });
            return;
        }
        match local.get(&key).copied() {
            Some(home) => {
                let cond = Cond {
                    sql: format!("{col_expr} = t{}.{}", home.alias, home.column),
                    params: Vec::new(),
                };
                if home.alias == alias {
                    conditions.local.push(cond);
                } else {
                    conditions.cross.push(cond);
                }
            }
            None => {
                local.insert(key, Home { alias, column });
            }
        }
    }

    /// Translates a binary FILTER operation, parenthesized to preserve
    /// precedence; params concatenate left-then-right (text order).
    fn binary_filter(
        &mut self,
        a: &Expression,
        b: &Expression,
        op: &str,
    ) -> Result<Cond, RefineError> {
        let l = self.translate_filter_expr(a)?;
        let r = self.translate_filter_expr(b)?;
        let mut params = l.params;
        params.extend(r.params);
        Ok(Cond {
            sql: format!("({} {} {})", l.sql, op, r.sql),
            params,
        })
    }

    /// Translates a comparison, applying the numeric coercion rule:
    /// when exactly one side is a numeric literal and the other is a
    /// variable column, the column side is wrapped in
    /// `TRY_CAST(… AS DOUBLE)` so the comparison is numeric over the
    /// all-VARCHAR triple table (TRY_CAST yields NULL for non-numeric
    /// cells, which filters them out instead of erroring). String
    /// constants keep plain string comparison; constant-vs-constant
    /// comparisons are left uncast.
    fn comparison_filter(
        &mut self,
        a: &Expression,
        b: &Expression,
        op: &str,
    ) -> Result<Cond, RefineError> {
        let a_numeric = matches!(a, Expression::Literal(l) if is_numeric_literal(l));
        let b_numeric = matches!(b, Expression::Literal(l) if is_numeric_literal(l));
        let cast_a = b_numeric && matches!(a, Expression::Variable(_));
        let cast_b = a_numeric && matches!(b, Expression::Variable(_));
        let mut l = self.translate_filter_expr(a)?;
        let mut r = self.translate_filter_expr(b)?;
        if cast_a {
            l.sql = format!("TRY_CAST({} AS DOUBLE)", l.sql);
        }
        if cast_b {
            r.sql = format!("TRY_CAST({} AS DOUBLE)", r.sql);
        }
        let mut params = l.params;
        params.extend(r.params);
        Ok(Cond {
            sql: format!("({} {} {})", l.sql, op, r.sql),
            params,
        })
    }
}

/// The rejection error for a WHERE-tree node shape the translator does
/// not support. Bgp, Join, LeftJoin and Filter are handled by the
/// processors themselves; everything else lands here.
/// Flattens a nested Alternative of plain NamedNodes into its IRI
/// list (in order); rejects alternatives containing any other path
/// form (sequences, reverses, recursive operators) — general
/// UNION-based alternative support is deferred with the recursive
/// path follow-up.
fn flatten_alternative(
    path: &PropertyPathExpression,
    iris: &mut Vec<String>,
) -> Result<(), RefineError> {
    match path {
        PropertyPathExpression::NamedNode(n) => {
            iris.push(n.as_str().to_string());
            Ok(())
        }
        PropertyPathExpression::Alternative(a, b) => {
            flatten_alternative(a, iris)?;
            flatten_alternative(b, iris)
        }
        _ => Err(unsupported(
            "alternative paths containing sequences, reverses or other path operators",
        )),
    }
}

fn unsupported_node(node: &GraphPattern) -> RefineError {
    match node {
        // Mandatory-flow path forms are handled by
        // process_mandatory_path; this arm fires from the OPTIONAL
        // and EXISTS processors, where paths remain unsupported.
        GraphPattern::Path { .. } => {
            unsupported("property paths inside OPTIONAL or EXISTS patterns")
        }
        GraphPattern::Union { .. } => unsupported("UNION"),
        GraphPattern::Graph { .. } => unsupported("GRAPH clauses"),
        GraphPattern::Extend { .. } => unsupported("BIND and projection expressions"),
        GraphPattern::Minus { .. } => unsupported("MINUS"),
        GraphPattern::Values { .. } => unsupported("VALUES clauses"),
        GraphPattern::OrderBy { .. }
        | GraphPattern::Project { .. }
        | GraphPattern::Distinct { .. }
        | GraphPattern::Reduced { .. }
        | GraphPattern::Slice { .. } => unsupported("subselects"),
        GraphPattern::Group { .. } => unsupported("aggregates and GROUP BY"),
        GraphPattern::Service { .. } => unsupported("SERVICE clauses"),
        // Handled by the processors; unreachable in practice.
        _ => unsupported("this query shape"),
    }
}

/// The rejection error for a FILTER expression form that is not
/// translated.
fn unsupported_filter_form(expr: &Expression) -> RefineError {
    match expr {
        Expression::SameTerm(..) => unsupported("sameTerm() in FILTER"),
        Expression::In(..) => unsupported("IN in FILTER"),
        _ => unsupported("this FILTER expression form"),
    }
}

/// Applies the ORDER BY direction: ascending renders bare (keeping
/// bare), descending appends `DESC`.
/// NULL placement is deliberately left to DuckDB's defaults;
/// SPARQL 1.1 §15.1 orders unbound lowest, which the defaults do
/// not match — known deviation, recorded in docs/parity.md.
fn with_direction(sql: String, desc: bool) -> String {
    if desc {
        format!("{sql} DESC")
    } else {
        sql
    }
}

/// The rejection error for an ORDER BY expression form that is not
/// numeric arithmetic.
fn unsupported_order_form(expr: &Expression) -> RefineError {
    match expr {
        Expression::FunctionCall(..) => {
            unsupported("ORDER BY function calls (numeric arithmetic only)")
        }
        Expression::NamedNode(_) => unsupported("ORDER BY IRI constants"),
        Expression::Exists(..) => unsupported("EXISTS in ORDER BY"),
        _ => unsupported("ORDER BY expressions support numeric arithmetic only"),
    }
}

/// The XSD namespace, prefix of every numeric datatype IRI.
const XSD_NS: &str = "http://www.w3.org/2001/XMLSchema#";

/// Whether a literal carries a numeric XSD datatype. spargebra parses
/// bare numeric literals as typed literals (`30` → xsd:integer,
/// `3.14` → xsd:decimal, `1e5` → xsd:double — verified in the
/// vendored parser), while quoted `"30"` is an xsd:string, so this
/// cleanly separates numeric constants from string constants.
/// NamedNodeRef has no as_str(), so the datatype IRI is rendered once
/// (allocation is irrelevant for a query translator).
fn is_numeric_literal(literal: &Literal) -> bool {
    // NamedNodeRef's Display renders <iri> with angle brackets, which would
    // break the prefix strip — use as_str() for the raw IRI.
    let datatype = literal.datatype();
    let Some(local) = datatype.as_str().strip_prefix(XSD_NS) else {
        return false;
    };
    matches!(
        local,
        "integer"
            | "decimal"
            | "float"
            | "double"
            | "long"
            | "int"
            | "short"
            | "byte"
            | "nonNegativeInteger"
            | "nonPositiveInteger"
            | "negativeInteger"
            | "positiveInteger"
            | "unsignedLong"
            | "unsignedInt"
            | "unsignedShort"
            | "unsignedByte"
    )
}

/// Quotes a SQL identifier (double quotes, embedded quotes doubled).
/// Variable names are validated identifiers, so this is defense in
/// depth.
fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The modifier chain between the peeled projection and the WHERE
/// tree, decomposed by [`split_aggregate_chain`].
enum Chain<'a> {
    /// No GROUP BY node: `where_root` is the WHERE tree itself and
    /// the row-level translation applies unchanged.
    Plain {
        where_root: &'a GraphPattern,
    },
    /// Aggregate mode (a Group node is present — with spargebra that
    /// invariant holds both for explicit GROUP BY and for bare
    /// aggregates, which get an implicit empty-key Group).
    Aggregate {
        spec: AggregateSpec,
        /// The HAVING expression, when a Filter wraps the Group node
        /// directly (spargebra's build_select shape). Extracted here
        /// and translated by [`translate_aggregate`].
        having: Option<&'a Expression>,
        where_root: &'a GraphPattern,
    },
}

/// The validated aggregate layer of a GROUP BY query.
struct AggregateSpec {
    /// GROUP BY key variable names, in declaration order.
    group_vars: Vec<String>,
    /// (alias name, SQL fragment) for each aggregate aliased by a
    /// projection Extend, in alias order.
    aliases: Vec<(String, String)>,
    /// Argument variable names of single-variable aggregates,
    /// deduplicated in declaration order — these must be projected
    /// by the inner query so the outer aggregate can reference them.
    arg_vars: Vec<String>,
    /// Declared aggregates by generated variable: (generated variable
    /// name, SQL fragment, numeric). `numeric` is true for COUNT,
    /// SUM and AVG fragments (which produce numbers) and false for
    /// MIN/MAX fragments (which compare lexicographically over
    /// VARCHAR) — used by the HAVING coercion rule. Aggregates that
    /// appear only in HAVING are included here.
    aggregate_vars: Vec<(String, String, bool)>,
}

/// Decomposes the chain spargebra builds between the peeled
/// projection modifiers and the WHERE tree (verified against the
/// vendored 0.4.9 `build_select`): aggregate-alias Extend nodes,
/// then an optional VALUES join, then an optional HAVING Filter,
/// then the Group node, then the WHERE tree.
///
/// Aggregate aliases are Extend nodes whose expression is the
/// generated variable spargebra substituted for the aggregate at
/// parse time; they are validated against the Group's declared
/// aggregates, which is what keeps top-level BIND rejected (a BIND
/// Extend's variable is never a declared aggregate). HAVING is a
/// Filter wrapping the Group node directly; it is extracted here and
/// translated by [`translate_aggregate`]. WHERE filters live inside
/// the Group and are unaffected.
fn split_aggregate_chain(root: &GraphPattern) -> Result<Chain<'_>, RefineError> {
    let mut node = root;
    let mut extends: Vec<(&Variable, &Variable)> = Vec::new();
    while let GraphPattern::Extend {
        inner,
        variable,
        expression,
    } = node
    {
        let Expression::Variable(gen) = expression else {
            return Err(unsupported("BIND and projection expressions"));
        };
        extends.push((variable, gen));
        node = &**inner;
    }
    // A VALUES clause joins directly above the Group (or above the
    // plain WHERE tree); reject it here so the message stays the
    // VALUES one rather than a confusing BIND error.
    if let GraphPattern::Join { left, right } = node {
        if matches!(&**left, GraphPattern::Values { .. })
            || matches!(&**right, GraphPattern::Values { .. })
        {
            return Err(unsupported("VALUES clauses"));
        }
    }
    // HAVING is a Filter wrapping the Group node directly (verified
    // against spargebra's build_select); extract it for
    // translate_aggregate instead of rejecting. A Filter
    // whose inner is not the Group node is an ordinary WHERE-tree
    // filter — including a HAVING clause on a query with no GROUP BY
    // and no aggregates, which spargebra normalizes to exactly the
    // same tree shape as a top-level WHERE filter (documented
    // upstream normalization, pinned by a test).
    let mut having: Option<&Expression> = None;
    if let GraphPattern::Filter { expr, inner } = node {
        if matches!(&**inner, GraphPattern::Group { .. }) {
            having = Some(expr);
            node = &**inner;
        }
    }
    match node {
        GraphPattern::Group {
            inner,
            variables,
            aggregates,
        } => Ok(Chain::Aggregate {
            spec: build_aggregate_spec(variables, aggregates, &extends)?,
            having,
            where_root: inner,
        }),
        _ => {
            if extends.is_empty() {
                Ok(Chain::Plain { where_root: node })
            } else {
                // Extend nodes above a non-Group root are BIND or
                // projection expressions, not aggregate aliases.
                Err(unsupported("BIND and projection expressions"))
            }
        }
    }
}

/// Validates the Group node's declared aggregates and resolves the
/// peeled alias Extends against them.
fn build_aggregate_spec(
    variables: &[Variable],
    aggregates: &[(Variable, AggregateExpression)],
    extends: &[(&Variable, &Variable)],
) -> Result<AggregateSpec, RefineError> {
    let group_vars: Vec<String> = variables.iter().map(|v| v.as_str().to_string()).collect();
    // Render every declared aggregate up front so unsupported forms
    // fail before any SQL is built. Each entry is (generated
    // variable, SQL fragment, numeric) — numeric is true for COUNT,
    // SUM and AVG fragments, false for the lexicographic MIN/MAX
    // fragments; the HAVING coercion rule relies on it. Aggregates
    // referenced only by HAVING are declared here too (spargebra
    // registers them in the same Group node).
    let mut aggregate_vars: Vec<(String, String, bool)> = Vec::new();
    let mut arg_vars: Vec<String> = Vec::new();
    for (gen, agg) in aggregates {
        let (sql, arg) = aggregate_sql(agg)?;
        let numeric = match agg {
            AggregateExpression::CountSolutions { .. } => true,
            AggregateExpression::FunctionCall { name, .. } => matches!(
                name,
                AggregateFunction::Count | AggregateFunction::Sum | AggregateFunction::Avg
            ),
        };
        if let Some(arg) = arg {
            if !arg_vars.contains(&arg) {
                arg_vars.push(arg);
            }
        }
        aggregate_vars.push((gen.as_str().to_string(), sql, numeric));
    }
    let mut aliases: Vec<(String, String)> = Vec::new();
    for (alias, gen) in extends {
        let Some((_, sql, _)) = aggregate_vars
            .iter()
            .find(|(g, _, _)| g.as_str() == gen.as_str())
        else {
            return Err(unsupported("BIND and projection expressions"));
        };
        aliases.push((alias.as_str().to_string(), sql.clone()));
    }
    Ok(AggregateSpec {
        group_vars,
        aliases,
        arg_vars,
        aggregate_vars,
    })
}

/// Renders one declared aggregate to its SQL fragment, returning the
/// fragment and (for single-variable aggregates) the argument
/// variable name that the inner query must project. Supported:
/// COUNT(*), COUNT(?v), SUM(?v), AVG(?v), MIN(?v), MAX(?v), each
/// also with DISTINCT ?v. SUM and AVG wrap their argument in
/// TRY_CAST(… AS DOUBLE) (the numeric coercion rule over the
/// all-VARCHAR triple table); MIN and MAX compare the raw column
/// lexicographically. Everything else — GROUP_CONCAT, SAMPLE,
/// custom aggregates, COUNT(DISTINCT *), non-variable arguments —
/// is rejected with a clear message. See the module docs for the
/// documented semantic deviations.
fn aggregate_sql(agg: &AggregateExpression) -> Result<(String, Option<String>), RefineError> {
    match agg {
        AggregateExpression::CountSolutions { distinct } => {
            if *distinct {
                // COUNT(DISTINCT *) counts distinct whole solutions;
                // there is no direct SQL form over the projected
                // columns, so it is rejected rather than approximated.
                Err(unsupported("COUNT(DISTINCT *)"))
            } else {
                Ok((String::from("COUNT(*)"), None))
            }
        }
        AggregateExpression::FunctionCall {
            name,
            expr,
            distinct,
        } => {
            // The function and its argument coercion rule. COUNT
            // counts bound values over the raw column; SUM and AVG
            // need numeric values over the all-VARCHAR triple table,
            // so their argument is wrapped in TRY_CAST (the numeric
            // coercion rule); MIN and MAX compare the raw column
            // lexicographically. See the module docs for the
            // documented deviations of each choice.
            let (function, cast) = match name {
                AggregateFunction::Count => ("COUNT", false),
                AggregateFunction::Sum => ("SUM", true),
                AggregateFunction::Avg => ("AVG", true),
                AggregateFunction::Min => ("MIN", false),
                AggregateFunction::Max => ("MAX", false),
                other => {
                    return Err(unsupported(&format!(
                        "aggregate function {}",
                        aggregate_function_name(other)
                    )))
                }
            };
            let Expression::Variable(v) = expr else {
                return Err(unsupported(&format!(
                    "{function} with a non-variable argument"
                )));
            };
            let column = quote_ident(v.as_str());
            let argument = if cast {
                format!("TRY_CAST({column} AS DOUBLE)")
            } else {
                column
            };
            // SQL aggregates skip NULLs, which is exactly SPARQL's
            // treatment of unbound values: unbound variables
            // (including OPTIONAL misses) render as NULL. With the
            // TRY_CAST wrapper, non-numeric lexical forms also
            // become NULL and are skipped — the documented coercion
            // deviation (SPARQL would raise a type error instead).
            let sql = if *distinct {
                format!("{function}(DISTINCT {argument})")
            } else {
                format!("{function}({argument})")
            };
            Ok((sql, Some(v.as_str().to_string())))
        }
    }
}

/// The display name of an aggregate function for error messages.
fn aggregate_function_name(name: &AggregateFunction) -> &'static str {
    match name {
        AggregateFunction::Count => "COUNT",
        AggregateFunction::Sum => "SUM",
        AggregateFunction::Avg => "AVG",
        AggregateFunction::Min => "MIN",
        AggregateFunction::Max => "MAX",
        AggregateFunction::GroupConcat { .. } => "GROUP_CONCAT",
        AggregateFunction::Sample => "SAMPLE",
        AggregateFunction::Custom(_) => "CUSTOM",
    }
}

/// One resolved side of a HAVING comparison: its SQL, whether it
/// produces a numeric value, and its bind params.
struct HavingSide {
    sql: String,
    numeric: bool,
    params: Vec<String>,
}

/// Resolves one side of a HAVING comparison. Variables must be
/// GROUP BY keys (rendered as the outer alias column, VARCHAR) or
/// declared aggregates referenced by their generated variable
/// (rendered as the inline SQL fragment) — anything else, including
/// SELECT aliases (which spargebra scopes after HAVING) and pattern
/// variables that are not grouped, is rejected with a clear message
/// (spec-consistent; see the module docs). Literals render as params.
fn having_side(expr: &Expression, spec: &AggregateSpec) -> Result<HavingSide, RefineError> {
    match expr {
        Expression::Variable(v) => {
            let name = v.as_str();
            if spec.group_vars.iter().any(|g| g.as_str() == name) {
                return Ok(HavingSide {
                    sql: quote_ident(name),
                    numeric: false,
                    params: Vec::new(),
                });
            }
            if let Some((_, fragment, numeric)) = spec
                .aggregate_vars
                .iter()
                .find(|(g, _, _)| g.as_str() == name)
            {
                return Ok(HavingSide {
                    sql: fragment.clone(),
                    numeric: *numeric,
                    params: Vec::new(),
                });
            }
            Err(unsupported(
                "HAVING references a variable that is not a GROUP BY key or aggregate",
            ))
        }
        Expression::Literal(l) => Ok(HavingSide {
            sql: "?".to_string(),
            numeric: is_numeric_literal(l),
            params: vec![l.value().to_string()],
        }),
        other => Err(unsupported_having_form(other)),
    }
}

/// Translates one HAVING comparison, parenthesized, with the numeric
/// coercion rule adapted to the outer query: when exactly one side is
/// a numeric literal and the other is a non-literal, column-like side
/// (a GROUP BY key or a lexicographic MIN/MAX fragment), the
/// column-like side is wrapped in TRY_CAST(… AS DOUBLE). Numeric
/// aggregate fragments (COUNT/SUM/AVG) already produce numbers and
/// are left as-is; string literals keep plain comparison —
/// type-mismatched comparisons may error at execution, as SPARQL
/// type errors would (documented coercion leniency).
fn having_comparison(
    a: &Expression,
    b: &Expression,
    op: &str,
    spec: &AggregateSpec,
) -> Result<Cond, RefineError> {
    let a_literal = matches!(a, Expression::Literal(_));
    let b_literal = matches!(b, Expression::Literal(_));
    let a_numeric_literal = matches!(a, Expression::Literal(l) if is_numeric_literal(l));
    let b_numeric_literal = matches!(b, Expression::Literal(l) if is_numeric_literal(l));
    let mut left = having_side(a, spec)?;
    let mut right = having_side(b, spec)?;
    if b_numeric_literal && !a_literal && !left.numeric {
        left.sql = format!("TRY_CAST({} AS DOUBLE)", left.sql);
    }
    if a_numeric_literal && !b_literal && !right.numeric {
        right.sql = format!("TRY_CAST({} AS DOUBLE)", right.sql);
    }
    let mut params = left.params;
    params.extend(right.params);
    Ok(Cond {
        sql: format!("({} {} {})", left.sql, op, right.sql),
        params,
    })
}

/// Translates a HAVING expression to SQL conditions over the outer
/// (post-GROUP BY) query. Supported: comparisons (=, !=, <, >, <=, >=)
/// and &&/||/! combinations, with leaves that are GROUP BY keys,
/// declared aggregates (by generated variable) or literals.
/// Arithmetic, functions, BOUND and everything else are rejected
/// with clear messages.
fn having_expr(expr: &Expression, spec: &AggregateSpec) -> Result<Cond, RefineError> {
    match expr {
        Expression::Equal(a, b) => having_comparison(a, b, "=", spec),
        Expression::Less(a, b) => having_comparison(a, b, "<", spec),
        Expression::Greater(a, b) => having_comparison(a, b, ">", spec),
        Expression::LessOrEqual(a, b) => having_comparison(a, b, "<=", spec),
        Expression::GreaterOrEqual(a, b) => having_comparison(a, b, ">=", spec),
        Expression::And(a, b) => having_binary(a, b, "AND", spec),
        Expression::Or(a, b) => having_binary(a, b, "OR", spec),
        Expression::Not(inner) => match inner.as_ref() {
            // `!=` parses as Not(Equal(a, b)).
            Expression::Equal(a, b) => having_comparison(a, b, "!=", spec),
            _ => {
                let c = having_expr(inner, spec)?;
                Ok(Cond {
                    sql: format!("NOT ({})", c.sql),
                    params: c.params,
                })
            }
        },
        other => Err(unsupported_having_form(other)),
    }
}

/// Translates one binary HAVING combination, parenthesized to
/// preserve precedence; params concatenate left-then-right (text
/// order).
fn having_binary(
    a: &Expression,
    b: &Expression,
    op: &str,
    spec: &AggregateSpec,
) -> Result<Cond, RefineError> {
    let l = having_expr(a, spec)?;
    let r = having_expr(b, spec)?;
    let mut params = l.params;
    params.extend(r.params);
    Ok(Cond {
        sql: format!("({} {} {})", l.sql, op, r.sql),
        params,
    })
}

/// The rejection error for a HAVING expression form that is not
/// supported.
fn unsupported_having_form(expr: &Expression) -> RefineError {
    match expr {
        Expression::FunctionCall(..) => unsupported("HAVING function calls"),
        Expression::Bound(..) => unsupported("BOUND() in HAVING"),
        Expression::Exists(..) => unsupported("EXISTS in HAVING"),
        Expression::Add(..)
        | Expression::Subtract(..)
        | Expression::Multiply(..)
        | Expression::Divide(..)
        | Expression::UnaryPlus(..)
        | Expression::UnaryMinus(..) => unsupported("arithmetic in HAVING"),
        _ => unsupported("this HAVING expression form"),
    }
}

/// Translates a peeled SELECT query into parameterized SQL.
fn translate(peeled: &PeeledSelect<'_>) -> Result<SparqlSql, RefineError> {
    if peeled.has_dataset {
        return Err(unsupported("FROM dataset clauses"));
    }
    if peeled.reduced {
        return Err(unsupported("SELECT REDUCED"));
    }

    // Decompose the modifier chain between the peeled projection and
    // the WHERE tree. Without a Group node this is the identity, so
    // the row-level path below stays unchanged.
    let (where_root, aggregate) = match split_aggregate_chain(peeled.root)? {
        Chain::Plain { where_root } => (where_root, None),
        Chain::Aggregate {
            spec,
            having,
            where_root,
        } => (where_root, Some((spec, having))),
    };

    // Process the WHERE tree: required patterns build the FROM chain,
    // OPTIONAL groups become LEFT JOIN items, filters become WHERE
    // conditions (required flow) or ON conditions (inside optionals).
    let mut translator = Translator::default();
    let mut items: Vec<FromItem> = Vec::new();
    let mut where_conds: Vec<Cond> = Vec::new();
    translator.process_mandatory_node(where_root, &mut items, &mut where_conds)?;

    match items.first() {
        None => return Err(unsupported("empty WHERE clauses")),
        Some(FromItem::Base { .. }) => {}
        Some(_) => {
            return Err(unsupported(
                "OPTIONAL without a preceding required pattern",
            ))
        }
    }

    if let Some((spec, having)) = aggregate {
        return translate_aggregate(peeled, spec, having, &translator, &items, &where_conds);
    }

    // SELECT clause: each projected variable's home column, aliased to
    // the variable name; unbound variables project as NULL (SPARQL
    // unbound). Variables bound only inside an OPTIONAL render as
    // their LEFT JOIN column, which is NULL when the optional did not
    // match — exactly SPARQL's unbound.
    let mut cols: Vec<String> = Vec::new();
    for name in &peeled.projection {
        match translator.bindings.get(&BindKey::Var(name.clone())) {
            Some(home) => cols.push(format!(
                "t{}.{} AS {}",
                home.alias,
                home.column,
                quote_ident(name)
            )),
            None => cols.push(format!("NULL AS {}", quote_ident(name))),
        }
    }
    if cols.is_empty() {
        return Err(unsupported("empty projections"));
    }

    // ORDER BY: plain variables order lexicographically on their home
    // column; arithmetic expressions order numerically with every
    // leaf operand TRY_CAST-wrapped (the numeric coercion rule).
    // Expression params collect separately and append after the
    // WHERE params, matching placeholder text order.
    let mut order = String::new();
    let mut order_params: Vec<String> = Vec::new();
    if let Some(exprs) = peeled.order_by {
        let mut parts: Vec<String> = Vec::new();
        for e in exprs {
            let (expr, desc) = match e {
                OrderExpression::Asc(inner) => (inner, false),
                OrderExpression::Desc(inner) => (inner, true),
            };
            let part = match expr {
                Expression::Variable(v) => translator.order_part(v, desc),
                Expression::Literal(_) => {
                    return Err(unsupported("ORDER BY constant expressions"))
                }
                _ => {
                    let c = translator.order_expr(expr, &|v| {
                        Ok(translator.order_column(v))
                    })?;
                    order_params.extend(c.params);
                    with_direction(c.sql, desc)
                }
            };
            parts.push(part);
        }
        if !parts.is_empty() {
            order = format!(" ORDER BY {}", parts.join(", "));
        }
    }

    // Assemble: SELECT [DISTINCT] cols FROM … [WHERE …] [ORDER BY …]
    // [LIMIT n] [OFFSET m]. Params collect in text order: ON conditions
    // as their clauses render, then WHERE conditions, then ORDER BY
    // expression params.
    let mut sql = String::from("SELECT ");
    if peeled.distinct {
        sql.push_str("DISTINCT ");
    }
    sql.push_str(&cols.join(", "));
    sql.push(' ');
    let mut params: Vec<String> = Vec::new();
    sql.push_str("FROM ");
    render_items(&items, &mut sql, &mut params);
    if !where_conds.is_empty() {
        sql.push_str(" WHERE ");
        render_conds(&where_conds, &mut sql, &mut params);
    }
    params.extend(order_params);
    sql.push_str(&order);
    if let Some(limit) = peeled.limit {
        sql.push_str(&format!(" LIMIT {limit}"));
    }
    if let Some(offset) = peeled.offset {
        sql.push_str(&format!(" OFFSET {offset}"));
    }
    Ok(SparqlSql { sql, params })
}

/// Translates an aggregate (GROUP BY) query with the approved
/// subquery shape: the inner query is the row-level
/// translation of the WHERE tree, projecting exactly the variables
/// the outer layer needs (GROUP BY keys plus COUNT arguments); the
/// outer query aggregates over it. ORDER BY, LIMIT/OFFSET and
/// DISTINCT apply to the grouped result in SPARQL, so they render on
/// the outer query; all bind params stay in the inner query, keeping
/// text order.
fn translate_aggregate(
    peeled: &PeeledSelect<'_>,
    spec: AggregateSpec,
    having: Option<&Expression>,
    translator: &Translator,
    items: &[FromItem],
    where_conds: &[Cond],
) -> Result<SparqlSql, RefineError> {
    // Inner projection: GROUP BY keys first, then COUNT argument
    // variables, deduplicated. Unbound variables project as NULL
    // (the existing unbound convention), which both GROUP BY (NULLs
    // group together, like SPARQL's unbound key) and COUNT (NULLs
    // are not counted, like SPARQL's unbound values) rely on.
    let mut needed: Vec<String> = spec.group_vars.clone();
    for arg in &spec.arg_vars {
        if !needed.contains(arg) {
            needed.push(arg.clone());
        }
    }
    let mut inner_cols: Vec<String> = Vec::new();
    for name in &needed {
        match translator.bindings.get(&BindKey::Var(name.clone())) {
            Some(home) => inner_cols.push(format!(
                "t{}.{} AS {}",
                home.alias,
                home.column,
                quote_ident(name)
            )),
            None => inner_cols.push(format!("NULL AS {}", quote_ident(name))),
        }
    }
    if inner_cols.is_empty() {
        // A global COUNT(*) with no GROUP BY keys and no arguments
        // needs no inner column, but the subquery must still project
        // at least one.
        inner_cols.push(String::from("NULL AS \"_sparql_row\""));
    }

    // The inner row-level query: no ORDER BY/LIMIT/OFFSET/DISTINCT —
    // those apply post-grouping in SPARQL and render outer.
    let mut inner = String::from("SELECT ");
    inner.push_str(&inner_cols.join(", "));
    inner.push_str(" FROM ");
    let mut params: Vec<String> = Vec::new();
    render_items(items, &mut inner, &mut params);
    if !where_conds.is_empty() {
        inner.push_str(" WHERE ");
        render_conds(where_conds, &mut inner, &mut params);
    }

    // Outer projection: GROUP BY keys render as their inner alias,
    // aggregate aliases as their SQL fragment. The parser guarantees
    // projected variables are one of the two under aggregates; the
    // error arm is defensive.
    let mut cols: Vec<String> = Vec::new();
    for name in &peeled.projection {
        if spec.group_vars.contains(name) {
            cols.push(quote_ident(name));
        } else if let Some((_, fragment)) = spec
            .aliases
            .iter()
            .find(|(alias, _)| alias.as_str() == name.as_str())
        {
            cols.push(format!("{fragment} AS {}", quote_ident(name)));
        } else {
            return Err(unsupported(
                "projection of a non-grouped variable with aggregates",
            ));
        }
    }
    if cols.is_empty() {
        return Err(unsupported("empty projections"));
    }

    let mut sql = String::from("SELECT ");
    if peeled.distinct {
        sql.push_str("DISTINCT ");
    }
    sql.push_str(&cols.join(", "));
    sql.push_str(" FROM (");
    sql.push_str(&inner);
    sql.push_str(") AS \"_sparql_inner\"");
    if !spec.group_vars.is_empty() {
        sql.push_str(" GROUP BY ");
        sql.push_str(
            &spec
                .group_vars
                .iter()
                .map(|v| quote_ident(v))
                .collect::<Vec<_>>()
                .join(", "),
        );
    }

    // HAVING: translated over the outer query and rendered
    // after GROUP BY — or directly after the subquery for global
    // aggregates, which DuckDB accepts as a single implicit group.
    // Params append after the inner query's params and before any
    // ORDER BY params, matching placeholder text order.
    if let Some(expr) = having {
        let cond = having_expr(expr, &spec)?;
        sql.push_str(" HAVING ");
        sql.push_str(&cond.sql);
        params.extend(cond.params);
    }

    // ORDER BY: GROUP BY keys and aggregate aliases only, rendered
    // against the outer projection. Plain variables order
    // lexicographically on the alias; arithmetic expressions order
    // numerically with every leaf TRY_CAST-wrapped and validated
    // against the keys/aliases. Expression params append after the
    // inner query's params, matching placeholder text order.
    if let Some(exprs) = peeled.order_by {
        let mut parts: Vec<String> = Vec::new();
        for e in exprs {
            let (expr, desc) = match e {
                OrderExpression::Asc(inner) => (inner, false),
                OrderExpression::Desc(inner) => (inner, true),
            };
            // The leaf resolver for arithmetic expressions: outer
            // aliases, validated against the GROUP BY keys and
            // aggregate aliases.
            let resolve = |v: &Variable| {
                let name = v.as_str();
                if spec.group_vars.iter().any(|g| g.as_str() == name)
                    || spec.aliases.iter().any(|(a, _)| a.as_str() == name)
                {
                    Ok(quote_ident(name))
                } else {
                    Err(unsupported(
                        "ORDER BY on a non-grouped variable with aggregates",
                    ))
                }
            };
            let part = match expr {
                Expression::Variable(v) => {
                    let name = v.as_str();
                    if !spec.group_vars.iter().any(|g| g.as_str() == name)
                        && !spec.aliases.iter().any(|(a, _)| a.as_str() == name)
                    {
                        return Err(unsupported(
                            "ORDER BY on a non-grouped variable with aggregates",
                        ));
                    }
                    with_direction(quote_ident(name), desc)
                }
                Expression::Literal(_) => {
                    return Err(unsupported("ORDER BY constant expressions"))
                }
                _ => {
                    let c = translator.order_expr(expr, &resolve)?;
                    params.extend(c.params);
                    with_direction(c.sql, desc)
                }
            };
            parts.push(part);
        }
        if !parts.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&parts.join(", "));
        }
    }
    if let Some(limit) = peeled.limit {
        sql.push_str(&format!(" LIMIT {limit}"));
    }
    if let Some(offset) = peeled.offset {
        sql.push_str(&format!(" OFFSET {offset}"));
    }
    Ok(SparqlSql { sql, params })
}

/// Renders the FROM chain. The first item is always a Base (checked by
/// the caller), which renders without a leading keyword.
fn render_items(items: &[FromItem], out: &mut String, params: &mut Vec<String>) {
    for item in items {
        match item {
            FromItem::Base { alias } => {
                out.push_str(&format!("{RDF_TRIPLES_TABLE} AS t{alias}"));
            }
            FromItem::Join { alias, on } => {
                if on.is_empty() {
                    out.push_str(&format!(" CROSS JOIN {RDF_TRIPLES_TABLE} AS t{alias}"));
                } else {
                    out.push_str(&format!(" JOIN {RDF_TRIPLES_TABLE} AS t{alias} ON "));
                    render_conds(on, out, params);
                }
            }
            FromItem::LeftJoin(group) => render_left_join(group, out, params),
        }
    }
}

/// Renders one LEFT JOIN clause and its nested OPTIONALs, in text
/// order. An empty ON renders as `ON TRUE` (a cartesian optional —
/// `ON` with no conditions would be invalid SQL, and CROSS JOIN would
/// wrongly drop preserved rows when the optional table is empty).
fn render_left_join(group: &LeftJoinOut, out: &mut String, params: &mut Vec<String>) {
    out.push_str(" LEFT JOIN ");
    out.push_str(&group.source);
    out.push_str(" ON ");
    if group.on.is_empty() {
        out.push_str("TRUE");
    } else {
        render_conds(&group.on, out, params);
    }
    for nested in &group.nested {
        render_left_join(nested, out, params);
    }
}

/// Renders conditions joined by AND, collecting their params in text
/// order.
fn render_conds(conds: &[Cond], out: &mut String, params: &mut Vec<String>) {
    for (i, cond) in conds.iter().enumerate() {
        if i > 0 {
            out.push_str(" AND ");
        }
        out.push_str(&cond.sql);
        params.extend(cond.params.iter().cloned());
    }
}

/// One token of the prologue scanner.
enum Tok<'a> {
    /// A bare word (keyword, prefixed name, variable, number).
    Word(&'a str),
    /// An IRI reference's content (between `<` and `>`).
    Iri(&'a str),
    /// A single punctuation character.
    Punct(u8),
}

/// Bytes that terminate a bare word. `.` and `:` are deliberately NOT
/// delimiters, so prefixed names (`ex:p`, `ex:`) and decimals stay
/// whole words.
fn is_delimiter(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t'
            | b'\n'
            | b'\r'
            | b'#'
            | b'\''
            | b'"'
            | b'<'
            | b'>'
            | b'{'
            | b'}'
            | b'('
            | b')'
            | b'['
            | b']'
            | b';'
            | b','
            | b'*'
    )
}

/// Skips a string literal starting at `i` (the opening quote),
/// returning the index just past its closing quote. Handles long
/// strings (`'''` / `"""`) and backslash escapes. Unterminated
/// strings run to the end of input (defensive only — the query
/// already parsed successfully when this runs).
fn skip_string(bytes: &[u8], mut i: usize) -> usize {
    let quote = bytes[i];
    let long = i + 2 < bytes.len() && bytes[i + 1] == quote && bytes[i + 2] == quote;
    i += if long { 3 } else { 1 };
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2; // skip the escape and its target
            continue;
        }
        if bytes[i] == quote {
            if long {
                if i + 2 < bytes.len() && bytes[i + 1] == quote && bytes[i + 2] == quote {
                    return i + 3;
                }
                i += 1;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    i
}

/// Tokenizes `text`, skipping whitespace, `#` comments and string
/// literals (which can contain keyword lookalikes).
fn tokenize(text: &str) -> Vec<Tok<'_>> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b'\n' | b'\r' => i += 1,
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'\'' | b'"' => i = skip_string(bytes, i),
            b'<' => {
                let start = i + 1;
                i += 1;
                while i < bytes.len() && bytes[i] != b'>' {
                    i += 1;
                }
                tokens.push(Tok::Iri(&text[start..i]));
                i += 1; // past '>' (or past the end on unterminated input)
            }
            b if is_delimiter(b) => {
                tokens.push(Tok::Punct(b));
                i += 1;
            }
            _ => {
                let start = i;
                while i < bytes.len() && !is_delimiter(bytes[i]) {
                    i += 1;
                }
                tokens.push(Tok::Word(&text[start..i]));
            }
        }
    }
    tokens
}

/// Recovers PREFIX declarations and the `SELECT *` marker from the raw
/// query text. Runs only on queries that already parsed successfully,
/// and is best-effort by construction: it skips comments, string
/// literals and IRI references, so keyword lookalikes inside them
/// cannot false-positive, and only the first SELECT keyword (the outer
/// query form) is examined for the star marker.
fn scan_prologue(query: &str) -> (Vec<(String, String)>, bool) {
    let tokens = tokenize(query);
    let mut prefixes = Vec::new();
    let mut select_star = false;
    let mut select_seen = false;
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            Tok::Word(w) if w.eq_ignore_ascii_case("PREFIX") => {
                // PREFIX name: <iri> — the name may be empty
                // (`PREFIX : <iri>` tokenizes as the word ":").
                if let Some(Tok::Word(name)) = tokens.get(i + 1) {
                    let name = name.strip_suffix(':').unwrap_or(name);
                    if let Some(Tok::Iri(iri)) = tokens.get(i + 2) {
                        prefixes.push((name.to_string(), iri.to_string()));
                        i += 3;
                        continue;
                    }
                }
                i += 1;
            }
            Tok::Word(w) if w.eq_ignore_ascii_case("SELECT") && !select_seen => {
                select_seen = true;
                // SELECT [DISTINCT|REDUCED] * — check the projection marker.
                let mut j = i + 1;
                while let Some(Tok::Word(w)) = tokens.get(j) {
                    if w.eq_ignore_ascii_case("DISTINCT") || w.eq_ignore_ascii_case("REDUCED") {
                        j += 1;
                    } else {
                        break;
                    }
                }
                if matches!(tokens.get(j), Some(Tok::Punct(b'*'))) {
                    select_star = true;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    (prefixes, select_star)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asserts the error is a `RefineError::Expression` whose message
    /// contains `needle`.
    fn assert_sparql_error(result: Result<SparqlQuerySummary, RefineError>, needle: &str) {
        match result {
            Err(RefineError::Expression(msg)) => {
                assert!(
                    msg.contains(needle),
                    "error message {msg:?} should contain {needle:?}"
                );
            }
            other => panic!("expected a SPARQL error containing {needle:?}, got {other:?}"),
        }
    }

    #[test]
    fn simple_select_summary() {
        let summary = parse_select_query("SELECT ?s ?p ?o WHERE { ?s ?p ?o . }").unwrap();
        assert_eq!(summary.projection, vec!["s", "p", "o"]);
        assert!(!summary.select_star);
        assert_eq!(summary.triple_patterns, 1);
        assert_eq!(
            summary.triple_shapes,
            vec![TripleShape {
                subject_variable: true,
                predicate_variable: true,
                object_variable: true,
                object_literal: false,
            }]
        );
        assert_eq!(summary.path_patterns, 0);
        assert!(!summary.has_optional);
        assert!(!summary.has_filter);
        assert!(!summary.has_regex_filter);
        assert!(!summary.has_range_filter);
        assert!(!summary.has_order_by);
        assert!(!summary.distinct);
        assert!(!summary.reduced);
        assert_eq!(summary.limit, None);
        assert_eq!(summary.offset, None);
        assert!(!summary.has_service);
        assert!(summary.prefixes.is_empty());
    }

    #[test]
    fn multiple_triple_patterns_with_constants() {
        let summary = parse_select_query(
            "SELECT ?s WHERE { ?s <http://ex.org/p> ?o . ?s <http://ex.org/q> \"lit\" }",
        )
        .unwrap();
        assert_eq!(summary.projection, vec!["s"]);
        assert_eq!(summary.triple_patterns, 2);
        assert_eq!(
            summary.triple_shapes,
            vec![
                TripleShape {
                    subject_variable: true,
                    predicate_variable: false,
                    object_variable: true,
                    object_literal: false,
                },
                TripleShape {
                    subject_variable: true,
                    predicate_variable: false,
                    object_variable: false,
                    object_literal: true,
                },
            ]
        );
    }

    #[test]
    fn optional_and_regex_filter() {
        let summary = parse_select_query(
            "SELECT ?s WHERE { ?s ?p ?o . OPTIONAL { ?s ?p2 ?o2 } FILTER(regex(?o, \"^A\")) }",
        )
        .unwrap();
        assert!(summary.has_optional);
        assert!(summary.has_filter);
        assert!(summary.has_regex_filter);
        assert!(!summary.has_range_filter);
        // One triple in the required part, one inside the OPTIONAL.
        assert_eq!(summary.triple_patterns, 2);
    }

    #[test]
    fn range_filter() {
        let summary =
            parse_select_query("SELECT ?s ?age WHERE { ?s ?p ?age . FILTER(?age > 30) }").unwrap();
        assert!(summary.has_filter);
        assert!(summary.has_range_filter);
        assert!(!summary.has_regex_filter);
        assert_eq!(summary.projection, vec!["s", "age"]);
        assert_eq!(summary.triple_patterns, 1);
    }

    #[test]
    fn limit_and_offset() {
        let both =
            parse_select_query("SELECT ?s WHERE { ?s ?p ?o } LIMIT 10 OFFSET 5").unwrap();
        assert_eq!(both.limit, Some(10));
        assert_eq!(both.offset, Some(5));

        let limit_only = parse_select_query("SELECT ?s WHERE { ?s ?p ?o } LIMIT 10").unwrap();
        assert_eq!(limit_only.limit, Some(10));
        assert_eq!(limit_only.offset, None);

        let offset_only = parse_select_query("SELECT ?s WHERE { ?s ?p ?o } OFFSET 5").unwrap();
        assert_eq!(offset_only.limit, None);
        assert_eq!(offset_only.offset, Some(5));

        let neither = parse_select_query("SELECT ?s WHERE { ?s ?p ?o }").unwrap();
        assert_eq!(neither.limit, None);
        assert_eq!(neither.offset, None);
    }

    #[test]
    fn prefix_declarations_recovered_from_text() {
        let summary =
            parse_select_query("PREFIX ex: <http://ex.org/> SELECT ?s WHERE { ?s ex:p ?o }")
                .unwrap();
        assert_eq!(
            summary.prefixes,
            vec![("ex".to_string(), "http://ex.org/".to_string())]
        );
        assert_eq!(summary.projection, vec!["s"]);
        // The prefixed name resolved to a constant IRI in the AST.
        assert_eq!(summary.triple_patterns, 1);
        assert!(!summary.triple_shapes[0].predicate_variable);
    }

    #[test]
    fn select_star_expands_to_sorted_in_scope_variables() {
        // spargebra expands SELECT * to the sorted in-scope variables
        // (oxrdf's Variable orders by name), and the text scanner
        // recovers the star marker itself.
        let summary = parse_select_query("SELECT * WHERE { ?s ?p ?o }").unwrap();
        assert!(summary.select_star);
        assert_eq!(summary.projection, vec!["o", "p", "s"]);
        assert_eq!(summary.triple_patterns, 1);
    }

    #[test]
    fn distinct_and_order_by() {
        let summary =
            parse_select_query("SELECT DISTINCT ?s WHERE { ?s ?p ?o } ORDER BY ?s").unwrap();
        assert!(summary.distinct);
        assert!(!summary.reduced);
        assert!(summary.has_order_by);
        assert!(!summary.select_star);
        assert_eq!(summary.projection, vec!["s"]);
    }

    #[test]
    fn property_path_counted_separately() {
        // spargebra normalizes sequence paths (a/b) into two triple patterns
        // joined by a generated blank node (parser.rs
        // add_to_triple_or_path_patterns), so they count as triples, not
        // paths. Only the remaining path forms (alternative, *, +, ?,
        // negated property sets) surface as GraphPattern::Path.
        let summary = parse_select_query(
            "SELECT ?s WHERE { ?s <http://ex.org/p>/<http://ex.org/q> ?o }",
        )
        .unwrap();
        assert_eq!(summary.path_patterns, 0);
        assert_eq!(summary.triple_patterns, 2);

        let summary = parse_select_query(
            "SELECT ?s WHERE { ?s <http://ex.org/p>* ?o }",
        )
        .unwrap();
        assert_eq!(summary.path_patterns, 1);
        assert_eq!(summary.triple_patterns, 0);
    }

    #[test]
    fn service_clause_flagged() {
        let summary = parse_select_query(
            "SELECT ?s WHERE { SERVICE <http://ex.org/sparql> { ?s ?p ?o } }",
        )
        .unwrap();
        assert!(summary.has_service);
        assert_eq!(summary.triple_patterns, 1);
    }

    #[test]
    fn subselect_does_not_confuse_the_outer_projection() {
        let summary = parse_select_query(
            "SELECT ?s WHERE { { SELECT ?x WHERE { ?x ?p ?o } } ?s ?p2 ?x }",
        )
        .unwrap();
        // The outer projection wins; the subselect's ?x is not
        // mistaken for it, and both triple patterns are counted.
        assert_eq!(summary.projection, vec!["s"]);
        assert_eq!(summary.triple_patterns, 2);
    }

    #[test]
    fn invalid_queries_error_cleanly() {
        assert_sparql_error(parse_select_query(""), "SPARQL parse error");
        assert_sparql_error(
            parse_select_query("SELECT ?s WHERE { ?s ?p }"),
            "SPARQL parse error",
        );
        assert_sparql_error(
            parse_select_query("SELECT ?s WHERE { ?s ?p ?o"),
            "SPARQL parse error",
        );
        assert_sparql_error(parse_select_query("THIS IS NOT SPARQL"), "SPARQL parse error");
        // Update queries are a separate grammar entry point.
        assert_sparql_error(
            parse_select_query(
                "INSERT DATA { <http://ex.org/s> <http://ex.org/p> <http://ex.org/o> }",
            ),
            "SPARQL parse error",
        );
    }

    #[test]
    fn non_select_forms_rejected() {
        assert_sparql_error(
            parse_select_query("CONSTRUCT { ?s ?p ?o } WHERE { ?s ?p ?o }"),
            "only SELECT queries are supported, got CONSTRUCT",
        );
        assert_sparql_error(
            parse_select_query("ASK { ?s ?p ?o }"),
            "only SELECT queries are supported, got ASK",
        );
        assert_sparql_error(
            parse_select_query("DESCRIBE ?s WHERE { ?s ?p ?o }"),
            "only SELECT queries are supported, got DESCRIBE",
        );
    }

    #[test]
    fn query_size_cap_enforced() {
        // One byte over the cap: rejected before parsing.
        let mut over = String::from("SELECT ?s WHERE { ?s ?p ?o }");
        over.push_str(&" ".repeat(MAX_SPARQL_QUERY_BYTES));
        assert!(over.len() > MAX_SPARQL_QUERY_BYTES);
        assert_sparql_error(parse_select_query(&over), "exceeds");

        // Exactly at the cap (padded with trailing spaces): accepted.
        let base = "SELECT ?s WHERE { ?s ?p ?o }";
        let at_cap = format!("{base}{}", " ".repeat(MAX_SPARQL_QUERY_BYTES - base.len()));
        assert_eq!(at_cap.len(), MAX_SPARQL_QUERY_BYTES);
        assert!(parse_select_query(&at_cap).is_ok());
    }

    #[test]
    fn scanner_ignores_keywords_in_comments_and_strings() {
        // A comment and a string literal containing PREFIX/SELECT
        // lookalikes must not produce declarations or a star flag.
        let summary = parse_select_query(
            "SELECT ?s WHERE { ?s ?p ?o . # PREFIX fake: <http://fake/>\n FILTER(?o = \"SELECT * PREFIX x: <http://y/>\") }",
        )
        .unwrap();
        assert!(summary.prefixes.is_empty());
        assert!(!summary.select_star);
        assert!(summary.has_filter);
    }

    // ----- SQL translation -----

    /// Asserts the translation error message contains `needle`.
    fn assert_translate_error(result: Result<SparqlSql, RefineError>, needle: &str) {
        match result {
            Err(RefineError::Expression(msg)) => {
                assert!(
                    msg.contains(needle),
                    "error message {msg:?} should contain {needle:?}"
                );
            }
            other => panic!("expected a translate error containing {needle:?}, got {other:?}"),
        }
    }

    #[test]
    fn sql_simple_constant_predicate() {
        let out = sparql_to_sql("SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?o }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t0.object AS \"o\" FROM rdf_triples AS t0 WHERE t0.predicate = ?"
        );
        assert_eq!(out.params, vec!["http://ex.org/p"]);
    }

    #[test]
    fn sql_two_pattern_join() {
        let out = sparql_to_sql(
            "SELECT ?s ?x WHERE { ?s <http://ex.org/p1> ?o . ?o <http://ex.org/p2> ?x }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t1.object AS \"x\" FROM rdf_triples AS t0 JOIN rdf_triples AS t1 ON t1.subject = t0.object WHERE t0.predicate = ? AND t1.predicate = ?"
        );
        assert_eq!(out.params, vec!["http://ex.org/p1", "http://ex.org/p2"]);
    }

    #[test]
    fn sql_variable_predicate_and_literal_object() {
        let out = sparql_to_sql("SELECT ?s ?p WHERE { ?s ?p \"lit\" }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t0.predicate AS \"p\" FROM rdf_triples AS t0 WHERE t0.object = ?"
        );
        assert_eq!(out.params, vec!["lit"]);
    }

    #[test]
    fn sql_same_variable_repeat_within_pattern() {
        let out = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?s }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE t0.object = t0.subject"
        );
        assert!(out.params.is_empty());
    }

    #[test]
    fn sql_disjoint_patterns_cross_join() {
        let out = sparql_to_sql(
            "SELECT ?s ?x WHERE { ?s <http://ex.org/p1> ?o . ?x <http://ex.org/p2> ?y }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t1.subject AS \"x\" FROM rdf_triples AS t0 CROSS JOIN rdf_triples AS t1 WHERE t0.predicate = ? AND t1.predicate = ?"
        );
        assert_eq!(out.params, vec!["http://ex.org/p1", "http://ex.org/p2"]);
    }

    #[test]
    fn sql_sequence_path_decomposes_to_join() {
        // spargebra decomposes ex:p/ex:q into two triple patterns
        // joined by a generated blank node; the translator joins on it
        // as an anonymous variable, and its label never appears.
        let out =
            sparql_to_sql("SELECT ?s ?o WHERE { ?s <http://ex.org/p>/<http://ex.org/q> ?o }")
                .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t1.object AS \"o\" FROM rdf_triples AS t0 JOIN rdf_triples AS t1 ON t1.subject = t0.object WHERE t0.predicate = ? AND t1.predicate = ?"
        );
        assert_eq!(out.params, vec!["http://ex.org/p", "http://ex.org/q"]);
        assert!(!out.sql.contains("_:"));
    }

    #[test]
    fn sql_reverse_path_swaps_ends() {
        // ^ex:p decomposes into a plain triple with subject/object
        // swapped, so ?s lands on the object column and ?o on subject.
        let out = sparql_to_sql("SELECT ?s ?o WHERE { ?s ^<http://ex.org/p> ?o }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.object AS \"s\", t0.subject AS \"o\" FROM rdf_triples AS t0 WHERE t0.predicate = ?"
        );
        assert_eq!(out.params, vec!["http://ex.org/p"]);
    }

    #[test]
    fn sql_distinct_limit_offset() {
        let out =
            sparql_to_sql("SELECT DISTINCT ?s WHERE { ?s ?p ?o } LIMIT 10 OFFSET 5").unwrap();
        assert_eq!(
            out.sql,
            "SELECT DISTINCT t0.subject AS \"s\" FROM rdf_triples AS t0 LIMIT 10 OFFSET 5"
        );
        assert!(out.params.is_empty());
    }

    #[test]
    fn sql_order_by_variable() {
        let out = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o } ORDER BY ?s").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 ORDER BY t0.subject"
        );
    }

    #[test]
    fn sql_select_star_projects_in_scope_variables() {
        // SELECT * expands to the sorted in-scope variables.
        let out = sparql_to_sql("SELECT * WHERE { ?s ?p ?o }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.object AS \"o\", t0.predicate AS \"p\", t0.subject AS \"s\" FROM rdf_triples AS t0"
        );
    }

    #[test]
    fn sql_unbound_projected_variable_is_null() {
        let out = sparql_to_sql("SELECT ?s ?zz WHERE { ?s ?p ?o }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", NULL AS \"zz\" FROM rdf_triples AS t0"
        );
    }

    #[test]
    fn sql_unsupported_shapes_rejected() {
        // FILTER and OPTIONAL are tested in the FILTER/OPTIONAL block below.
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { SERVICE <http://ex.org/sparql> { ?s ?p ?o } }"),
            "SERVICE",
        );
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { { SELECT ?x WHERE { ?x ?p ?o } } ?s ?p2 ?x }"),
            "subselects",
        );
        // Recursive paths (*/+) are unsupported (negated property
        // sets, plain-IRI alternatives and zero-or-one are tested in
        // the property-paths block).
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s <http://ex.org/p>* ?o }"),
            "zero-or-more",
        );
        // ORDER BY DESC on a variable is supported —
        // see sql_order_by_desc below. Arithmetic expression ordering
        // is supported (see the ORDER BY expressions block); function
        // calls in ORDER BY are still rejected:
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o } ORDER BY DESC(STRLEN(?o))"),
            "ORDER BY function calls",
        );
        assert_translate_error(
            sparql_to_sql("SELECT REDUCED ?s WHERE { ?s ?p ?o }"),
            "SELECT REDUCED",
        );
        assert_translate_error(
            sparql_to_sql("SELECT ?s FROM <http://ex.org/g> WHERE { ?s ?p ?o }"),
            "FROM dataset clauses",
        );
        // Empty WHERE: a parse error or the empty-pattern guard.
        assert!(sparql_to_sql("SELECT ?s WHERE { }").is_err());
    }

    // ----- FILTER and OPTIONAL -----

    #[test]
    fn sql_filter_regex() {
        let out = sparql_to_sql(
            "SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?o FILTER(regex(?o, \"^A\")) }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t0.object AS \"o\" FROM rdf_triples AS t0 WHERE t0.predicate = ? AND regexp_matches(t0.object, ?)"
        );
        assert_eq!(out.params, vec!["http://ex.org/p", "^A"]);
    }

    #[test]
    fn sql_filter_comparison() {
        // Bare `30` parses as xsd:integer, so the column side casts.
        let out = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o FILTER(?o > 30) }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE (TRY_CAST(t0.object AS DOUBLE) > ?)"
        );
        assert_eq!(out.params, vec!["30"]);
    }

    #[test]
    fn sql_filter_not_equal() {
        // `!=` parses as Not(Equal(a, b)) and renders as `!=`.
        let out = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o FILTER(?o != \"x\") }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE (t0.object != ?)"
        );
        assert_eq!(out.params, vec!["x"]);
    }

    #[test]
    fn sql_filter_and_combination() {
        // Typed comparison && untyped regex: only the numeric side casts.
        let out = sparql_to_sql(
            "SELECT ?s WHERE { ?s ?p ?o FILTER(?o > 30 && regex(?o, \"^A\")) }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE ((TRY_CAST(t0.object AS DOUBLE) > ?) AND regexp_matches(t0.object, ?))"
        );
        assert_eq!(out.params, vec!["30", "^A"]);
    }

    #[test]
    fn sql_optional_single_pattern() {
        let out = sparql_to_sql(
            "SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?o OPTIONAL { ?s <http://ex.org/p2> ?o2 } }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t0.object AS \"o\" FROM rdf_triples AS t0 LEFT JOIN rdf_triples AS t1 ON t1.subject = t0.subject AND t1.predicate = ? WHERE t0.predicate = ?"
        );
        // ON params come before WHERE params in text order.
        assert_eq!(out.params, vec!["http://ex.org/p2", "http://ex.org/p"]);
    }

    #[test]
    fn sql_optional_with_filter_inside() {
        // The OPTIONAL group's own filter rides in its ON clause.
        let out = sparql_to_sql(
            "SELECT ?s ?o2 WHERE { ?s <http://ex.org/p> ?o OPTIONAL { ?s <http://ex.org/p2> ?o2 FILTER(?o2 != \"x\") } }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t1.object AS \"o2\" FROM rdf_triples AS t0 LEFT JOIN rdf_triples AS t1 ON t1.subject = t0.subject AND t1.predicate = ? AND (t1.object != ?) WHERE t0.predicate = ?"
        );
        assert_eq!(out.params, vec!["http://ex.org/p2", "x", "http://ex.org/p"]);
    }

    #[test]
    fn sql_optional_multi_pattern_parenthesized() {
        let out = sparql_to_sql(
            "SELECT ?s ?o2 ?x WHERE { ?s <http://ex.org/p> ?o OPTIONAL { ?s <http://ex.org/p2> ?o2 . ?o2 <http://ex.org/p3> ?x } }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t1.object AS \"o2\", t2.object AS \"x\" FROM rdf_triples AS t0 LEFT JOIN (rdf_triples AS t1 CROSS JOIN rdf_triples AS t2) ON t1.subject = t0.subject AND t1.predicate = ? AND t2.subject = t1.object AND t2.predicate = ? WHERE t0.predicate = ?"
        );
        assert_eq!(
            out.params,
            vec!["http://ex.org/p2", "http://ex.org/p3", "http://ex.org/p"]
        );
    }

    #[test]
    fn sql_optional_with_bound_filter() {
        // A top-level FILTER over an optional-bound variable rides in
        // WHERE; BOUND() renders as IS NOT NULL.
        let out = sparql_to_sql(
            "SELECT ?s ?o2 WHERE { ?s <http://ex.org/p> ?o OPTIONAL { ?s <http://ex.org/p2> ?o2 } FILTER(BOUND(?o2)) }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t1.object AS \"o2\" FROM rdf_triples AS t0 LEFT JOIN rdf_triples AS t1 ON t1.subject = t0.subject AND t1.predicate = ? WHERE t0.predicate = ? AND t1.object IS NOT NULL"
        );
        assert_eq!(out.params, vec!["http://ex.org/p2", "http://ex.org/p"]);
    }

    // ----- Typed comparisons and ORDER BY DESC -----

    #[test]
    fn sql_filter_numeric_decimal_casts() {
        // 3.14 parses as xsd:decimal → numeric coercion applies.
        let out = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o FILTER(?o < 3.14) }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE (TRY_CAST(t0.object AS DOUBLE) < ?)"
        );
        assert_eq!(out.params, vec!["3.14"]);
    }

    #[test]
    fn sql_filter_string_constant_no_cast() {
        // Quoted \"30\" is an xsd:string → plain string comparison.
        let out = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o FILTER(?o > \"30\") }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE (t0.object > ?)"
        );
        assert_eq!(out.params, vec!["30"]);
    }

    #[test]
    fn sql_filter_numeric_left_operand() {
        // Numeric literal on the left casts the variable side (right).
        let out = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o FILTER(30 < ?o) }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE (? < TRY_CAST(t0.object AS DOUBLE))"
        );
        assert_eq!(out.params, vec!["30"]);
    }

    #[test]
    fn sql_filter_not_equal_numeric() {
        // The Not(Equal) path applies the same coercion rule.
        let out = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o FILTER(?o != 30) }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE (TRY_CAST(t0.object AS DOUBLE) != ?)"
        );
        assert_eq!(out.params, vec!["30"]);
    }

    #[test]
    fn sql_filter_mixed_typed_and_untyped() {
        // && with one typed and one untyped comparison: only the
        // numeric side casts.
        let out = sparql_to_sql(
            "SELECT ?s WHERE { ?s ?p ?o FILTER(?o > 30 && ?p = \"x\") }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE ((TRY_CAST(t0.object AS DOUBLE) > ?) AND (t0.predicate = ?))"
        );
        assert_eq!(out.params, vec!["30", "x"]);
    }

    #[test]
    fn sql_order_by_desc() {
        let out = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o } ORDER BY DESC(?s)").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 ORDER BY t0.subject DESC"
        );
    }

    #[test]
    fn sql_filter_optional_rejections() {
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { { ?s ?p ?o } UNION { ?s ?p2 ?o2 } }"),
            "UNION",
        );
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o MINUS { ?s ?p2 ?o2 } }"),
            "MINUS",
        );
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { GRAPH <http://ex.org/g> { ?s ?p ?o } }"),
            "GRAPH",
        );
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o VALUES ?x { 1 } }"),
            "VALUES",
        );
        assert_translate_error(
            sparql_to_sql("SELECT ?s ?y WHERE { ?s ?p ?o BIND(?o AS ?y) }"),
            "BIND",
        );
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { { SELECT ?x WHERE { ?x ?p ?o } } ?s ?p2 ?x }"),
            "subselects",
        );
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { SERVICE <http://ex.org/sparql> { ?s ?p ?o } }"),
            "SERVICE",
        );
        // Recursive paths (*/+) are unsupported (negated property
        // sets, plain-IRI alternatives and zero-or-one are tested in
        // the property-paths block).
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s <http://ex.org/p>* ?o }"),
            "zero-or-more",
        );
        // Rejections for FILTER/OPTIONAL:
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { OPTIONAL { ?s ?p ?o } }"),
            "OPTIONAL without a preceding required pattern",
        );
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o FILTER(str(?o) = \"x\") }"),
            "FILTER functions other than regex()",
        );
        // Additional rejections (ORDER BY DESC on a variable is
        // supported — see sql_order_by_desc).
        assert_translate_error(
            sparql_to_sql("SELECT REDUCED ?s WHERE { ?s ?p ?o }"),
            "SELECT REDUCED",
        );
        assert_translate_error(
            sparql_to_sql("SELECT ?s FROM <http://ex.org/g> WHERE { ?s ?p ?o }"),
            "FROM dataset clauses",
        );
    }

    // ----- Aggregates (COUNT with GROUP BY) -----

    #[test]
    fn sql_aggregate_global_count_var() {
        // No GROUP BY: spargebra still wraps the WHERE tree in a
        // Group node with empty keys (a global aggregate), so the
        // subquery shape applies and the outer query aggregates over
        // the whole inner result.
        let out = sparql_to_sql("SELECT (COUNT(?o) AS ?c) WHERE { ?s ?p ?o }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT COUNT(\"o\") AS \"c\" FROM (SELECT t0.object AS \"o\" FROM rdf_triples AS t0) AS \"_sparql_inner\""
        );
        assert!(out.params.is_empty());
    }

    #[test]
    fn sql_aggregate_group_by_count() {
        let out = sparql_to_sql(
            "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s <http://ex.org/p> ?dept } GROUP BY ?dept",
        )
        .unwrap();
        // The inner query projects the GROUP BY key and the COUNT
        // argument; the outer query groups and counts over it.
        assert_eq!(
            out.sql,
            "SELECT \"dept\", COUNT(\"s\") AS \"cnt\" FROM (SELECT t0.object AS \"dept\", t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE t0.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\""
        );
        assert_eq!(out.params, vec!["http://ex.org/p"]);
    }

    #[test]
    fn sql_aggregate_global_count_star() {
        // No keys and no arguments: the inner query needs no column,
        // so it projects the documented dummy.
        let out = sparql_to_sql("SELECT (COUNT(*) AS ?c) WHERE { ?s ?p ?o }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT COUNT(*) AS \"c\" FROM (SELECT NULL AS \"_sparql_row\" FROM rdf_triples AS t0) AS \"_sparql_inner\""
        );
        assert!(out.params.is_empty());
    }

    #[test]
    fn sql_aggregate_count_distinct() {
        let out = sparql_to_sql("SELECT (COUNT(DISTINCT ?o) AS ?c) WHERE { ?s ?p ?o }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT COUNT(DISTINCT \"o\") AS \"c\" FROM (SELECT t0.object AS \"o\" FROM rdf_triples AS t0) AS \"_sparql_inner\""
        );
        assert!(out.params.is_empty());
    }

    #[test]
    fn sql_aggregate_count_star_with_group_by() {
        let out = sparql_to_sql(
            "SELECT ?dept (COUNT(*) AS ?cnt) WHERE { ?s <http://ex.org/p> ?dept } GROUP BY ?dept",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", COUNT(*) AS \"cnt\" FROM (SELECT t0.object AS \"dept\" FROM rdf_triples AS t0 WHERE t0.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\""
        );
        assert_eq!(out.params, vec!["http://ex.org/p"]);
    }

    #[test]
    fn sql_aggregate_multiple_aggregates() {
        let out = sparql_to_sql(
            "SELECT ?dept (COUNT(?s) AS ?a) (COUNT(?dept) AS ?b) WHERE { ?s <http://ex.org/p> ?dept } GROUP BY ?dept",
        )
        .unwrap();
        // The COUNT(?dept) argument deduplicates against the GROUP
        // BY key in the inner projection.
        assert_eq!(
            out.sql,
            "SELECT \"dept\", COUNT(\"s\") AS \"a\", COUNT(\"dept\") AS \"b\" FROM (SELECT t0.object AS \"dept\", t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE t0.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\""
        );
        assert_eq!(out.params, vec!["http://ex.org/p"]);
    }

    #[test]
    fn sql_aggregate_multi_key_group_by() {
        let out = sparql_to_sql(
            "SELECT ?dept ?role (COUNT(?s) AS ?cnt) WHERE { ?s <http://ex.org/p> ?dept . ?s <http://ex.org/q> ?role } GROUP BY ?dept ?role",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", \"role\", COUNT(\"s\") AS \"cnt\" FROM (SELECT t0.object AS \"dept\", t1.object AS \"role\", t0.subject AS \"s\" FROM rdf_triples AS t0 JOIN rdf_triples AS t1 ON t1.subject = t0.subject WHERE t0.predicate = ? AND t1.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\", \"role\""
        );
        assert_eq!(out.params, vec!["http://ex.org/p", "http://ex.org/q"]);
    }

    #[test]
    fn sql_aggregate_with_filter() {
        // The WHERE-tree FILTER stays in the inner query; params
        // keep text order.
        let out = sparql_to_sql(
            "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s <http://ex.org/p> ?dept FILTER(?dept = \"x\") } GROUP BY ?dept",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", COUNT(\"s\") AS \"cnt\" FROM (SELECT t0.object AS \"dept\", t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE t0.predicate = ? AND (t0.object = ?)) AS \"_sparql_inner\" GROUP BY \"dept\""
        );
        assert_eq!(out.params, vec!["http://ex.org/p", "x"]);
    }

    #[test]
    fn sql_aggregate_with_optional() {
        // COUNT(?o) over an OPTIONAL-bound variable: the inner
        // projection reads the LEFT JOIN column, which is NULL on a
        // miss — SQL COUNT skips NULLs exactly like SPARQL counts
        // only bound values. ON params precede WHERE params.
        let out = sparql_to_sql(
            "SELECT ?dept (COUNT(?o) AS ?cnt) WHERE { ?s <http://ex.org/p> ?dept OPTIONAL { ?s <http://ex.org/q> ?o } } GROUP BY ?dept",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", COUNT(\"o\") AS \"cnt\" FROM (SELECT t0.object AS \"dept\", t1.object AS \"o\" FROM rdf_triples AS t0 LEFT JOIN rdf_triples AS t1 ON t1.subject = t0.subject AND t1.predicate = ? WHERE t0.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\""
        );
        assert_eq!(out.params, vec!["http://ex.org/q", "http://ex.org/p"]);
    }

    #[test]
    fn sql_aggregate_order_by_and_limit() {
        // ORDER BY, LIMIT and OFFSET apply post-grouping in SPARQL,
        // so they render on the outer query.
        let out = sparql_to_sql(
            "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s <http://ex.org/p> ?dept } GROUP BY ?dept ORDER BY DESC(?cnt) LIMIT 10 OFFSET 5",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", COUNT(\"s\") AS \"cnt\" FROM (SELECT t0.object AS \"dept\", t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE t0.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\" ORDER BY \"cnt\" DESC LIMIT 10 OFFSET 5"
        );
        assert_eq!(out.params, vec!["http://ex.org/p"]);
    }

    #[test]
    fn sql_aggregate_group_by_without_aggregates() {
        // GROUP BY with no aggregates is a dedup by keys; the outer
        // query still uses the subquery shape.
        let out = sparql_to_sql(
            "SELECT ?dept WHERE { ?s <http://ex.org/p> ?dept } GROUP BY ?dept",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\" FROM (SELECT t0.object AS \"dept\" FROM rdf_triples AS t0 WHERE t0.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\""
        );
        assert_eq!(out.params, vec!["http://ex.org/p"]);
    }

    #[test]
    fn sql_aggregate_group_by_bare_var_as_dropped_by_parser() {
        // Upstream normalization, pinned deliberately: for a
        // bare-variable group condition spargebra's GroupClause
        // grammar ignores the AS binding entirely (verified in the
        // vendored 0.4.9 parser: the Expression::Variable branch of
        // the clause mapping never reads the AS variable), so
        // `GROUP BY (?dept AS ?d)` parses exactly like
        // `GROUP BY ?dept` and no Extend node exists for the
        // translator to reject. The dropped binding is unobservable
        // unless projected — and projecting it fails loudly at parse
        // time (second assertion) — so accepting the normalized form
        // is safe. Non-variable expressions (`(?dept + 1 AS ?d)`)
        // do create an Extend below the Group and are rejected as
        // BIND-class (see sql_aggregates_rejections).
        let with_as = sparql_to_sql(
            "SELECT (COUNT(?s) AS ?cnt) WHERE { ?s ?p ?dept } GROUP BY (?dept AS ?d)",
        )
        .unwrap();
        let plain = sparql_to_sql(
            "SELECT (COUNT(?s) AS ?cnt) WHERE { ?s ?p ?dept } GROUP BY ?dept",
        )
        .unwrap();
        assert_eq!(with_as, plain);

        // Projecting the dropped variable is a loud parse error, not
        // a silent wrong result.
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?d (COUNT(?s) AS ?cnt) WHERE { ?s ?p ?dept } GROUP BY (?dept AS ?d)",
            ),
            "unbound",
        );
    }

    #[test]
    fn sql_aggregates_rejections() {
        // HAVING is tested in the HAVING block below; only unsupported
        // HAVING forms are rejected (see sql_having_rejections).
        // Aggregate functions outside the supported set (COUNT,
        // SUM, AVG, MIN, MAX since phases 5-6) are rejected by name.
        assert_translate_error(
            sparql_to_sql("SELECT (GROUP_CONCAT(?o) AS ?c) WHERE { ?s ?p ?o }"),
            "GROUP_CONCAT",
        );
        assert_translate_error(
            sparql_to_sql("SELECT (COUNT(?o + 1) AS ?c) WHERE { ?s ?p ?o }"),
            "non-variable",
        );
        assert_translate_error(
            sparql_to_sql("SELECT (COUNT(DISTINCT *) AS ?c) WHERE { ?s ?p ?o }"),
            "COUNT(DISTINCT *)",
        );
        // ORDER BY must reference a GROUP BY key or an aggregate
        // alias under aggregates.
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s ?p ?dept } GROUP BY ?dept ORDER BY ?s",
            ),
            "non-grouped",
        );
        // GROUP BY (expr AS ?var) with a non-variable expression
        // creates an Extend node below the Group and stays rejected
        // as a BIND-class expression. (With a bare-variable
        // expression spargebra drops the AS binding at parse time —
        // see sql_aggregate_group_by_bare_var_as_dropped_by_parser.)
        assert_translate_error(
            sparql_to_sql(
                "SELECT (COUNT(?s) AS ?cnt) WHERE { ?s ?p ?dept } GROUP BY (?dept + 1 AS ?d)",
            ),
            "BIND",
        );
        // A VALUES clause above the Group keeps its own message.
        assert_translate_error(
            sparql_to_sql("SELECT (COUNT(?o) AS ?c) WHERE { ?s ?p ?o } VALUES ?x { 1 }"),
            "VALUES",
        );
    }

    // ----- SUM, AVG, MIN, MAX -----

    #[test]
    fn sql_aggregate_sum_avg_global() {
        // SUM and AVG wrap their argument in TRY_CAST per the
        // numeric coercion rule over the all-VARCHAR triple table.
        let out =
            sparql_to_sql("SELECT (SUM(?o) AS ?total) (AVG(?o) AS ?mean) WHERE { ?s ?p ?o }")
                .unwrap();
        assert_eq!(
            out.sql,
            "SELECT SUM(TRY_CAST(\"o\" AS DOUBLE)) AS \"total\", AVG(TRY_CAST(\"o\" AS DOUBLE)) AS \"mean\" FROM (SELECT t0.object AS \"o\" FROM rdf_triples AS t0) AS \"_sparql_inner\""
        );
        assert!(out.params.is_empty());
    }

    #[test]
    fn sql_aggregate_min_max_with_group_by() {
        // MIN and MAX compare the raw column lexicographically (the
        // documented deviation: numeric lexical forms compare as
        // text). The argument variable is projected inner.
        let out = sparql_to_sql(
            "SELECT ?dept (MIN(?age) AS ?lo) (MAX(?age) AS ?hi) WHERE { ?s <http://ex.org/p> ?dept . ?s <http://ex.org/age> ?age } GROUP BY ?dept",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", MIN(\"age\") AS \"lo\", MAX(\"age\") AS \"hi\" FROM (SELECT t0.object AS \"dept\", t1.object AS \"age\" FROM rdf_triples AS t0 JOIN rdf_triples AS t1 ON t1.subject = t0.subject WHERE t0.predicate = ? AND t1.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\""
        );
        assert_eq!(out.params, vec!["http://ex.org/p", "http://ex.org/age"]);
    }

    #[test]
    fn sql_aggregate_sum_avg_distinct() {
        let out = sparql_to_sql(
            "SELECT (SUM(DISTINCT ?o) AS ?total) (AVG(DISTINCT ?o) AS ?mean) WHERE { ?s ?p ?o }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT SUM(DISTINCT TRY_CAST(\"o\" AS DOUBLE)) AS \"total\", AVG(DISTINCT TRY_CAST(\"o\" AS DOUBLE)) AS \"mean\" FROM (SELECT t0.object AS \"o\" FROM rdf_triples AS t0) AS \"_sparql_inner\""
        );
        assert!(out.params.is_empty());
    }

    #[test]
    fn sql_aggregate_min_max_distinct() {
        let out = sparql_to_sql(
            "SELECT (MIN(DISTINCT ?o) AS ?lo) (MAX(DISTINCT ?o) AS ?hi) WHERE { ?s ?p ?o }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT MIN(DISTINCT \"o\") AS \"lo\", MAX(DISTINCT \"o\") AS \"hi\" FROM (SELECT t0.object AS \"o\" FROM rdf_triples AS t0) AS \"_sparql_inner\""
        );
        assert!(out.params.is_empty());
    }

    #[test]
    fn sql_aggregate_sum_with_optional() {
        // NULL semantics shape: the OPTIONAL-bound argument reads
        // the LEFT JOIN column, which is NULL on a miss; SQL SUM
        // skips NULLs exactly like SPARQL skips unbound values (and
        // the TRY_CAST wrapper additionally skips non-numeric
        // lexical forms — the documented deviation). ON params
        // precede WHERE params.
        let out = sparql_to_sql(
            "SELECT ?dept (SUM(?o) AS ?total) WHERE { ?s <http://ex.org/p> ?dept OPTIONAL { ?s <http://ex.org/q> ?o } } GROUP BY ?dept",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", SUM(TRY_CAST(\"o\" AS DOUBLE)) AS \"total\" FROM (SELECT t0.object AS \"dept\", t1.object AS \"o\" FROM rdf_triples AS t0 LEFT JOIN rdf_triples AS t1 ON t1.subject = t0.subject AND t1.predicate = ? WHERE t0.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\""
        );
        assert_eq!(out.params, vec!["http://ex.org/q", "http://ex.org/p"]);
    }

    #[test]
    fn sql_aggregate_mixed_count_and_sum() {
        // COUNT keeps the raw column (no cast); SUM casts. One query
        // mixing both exercises the per-function coercion rule.
        let out = sparql_to_sql(
            "SELECT ?dept (COUNT(?s) AS ?cnt) (SUM(?age) AS ?total) WHERE { ?s <http://ex.org/p> ?dept . ?s <http://ex.org/age> ?age } GROUP BY ?dept",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", COUNT(\"s\") AS \"cnt\", SUM(TRY_CAST(\"age\" AS DOUBLE)) AS \"total\" FROM (SELECT t0.object AS \"dept\", t0.subject AS \"s\", t1.object AS \"age\" FROM rdf_triples AS t0 JOIN rdf_triples AS t1 ON t1.subject = t0.subject WHERE t0.predicate = ? AND t1.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\""
        );
        assert_eq!(out.params, vec!["http://ex.org/p", "http://ex.org/age"]);
    }

    #[test]
    fn sql_summary_aggregates_rejections() {
        // SAMPLE remains rejected by name (GROUP_CONCAT is covered
        // in the aggregate rejection block).
        assert_translate_error(
            sparql_to_sql("SELECT (SAMPLE(?o) AS ?c) WHERE { ?s ?p ?o }"),
            "SAMPLE",
        );
        // Non-variable arguments are rejected for every supported
        // function, with the function named in the message.
        assert_translate_error(
            sparql_to_sql("SELECT (SUM(?o + 1) AS ?c) WHERE { ?s ?p ?o }"),
            "SUM with a non-variable argument",
        );
        assert_translate_error(
            sparql_to_sql("SELECT (MIN(?o + 1) AS ?c) WHERE { ?s ?p ?o }"),
            "MIN with a non-variable argument",
        );
    }

    // ----- ORDER BY expressions -----

    #[test]
    fn sql_order_by_arithmetic_desc() {
        // Arithmetic leaves are TRY_CAST-wrapped (the numeric
        // coercion rule); the literal becomes a param appended after
        // the WHERE param (placeholder text order).
        let out = sparql_to_sql(
            "SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?o } ORDER BY DESC(?o + 1)",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t0.object AS \"o\" FROM rdf_triples AS t0 WHERE t0.predicate = ? ORDER BY (TRY_CAST(t0.object AS DOUBLE) + TRY_CAST(? AS DOUBLE)) DESC"
        );
        assert_eq!(out.params, vec!["http://ex.org/p", "1"]);
    }

    #[test]
    fn sql_order_by_arithmetic_multi_key() {
        // A plain variable key stays lexicographic on the raw column
        // (ascending renders bare); the arithmetic key casts. Params:
        // WHERE conditions first, then the ORDER BY literal.
        let out = sparql_to_sql(
            "SELECT ?s ?dept ?age WHERE { ?s <http://ex.org/p> ?dept . ?s <http://ex.org/age> ?age } ORDER BY ?dept DESC(?age * 2)",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t0.object AS \"dept\", t1.object AS \"age\" FROM rdf_triples AS t0 JOIN rdf_triples AS t1 ON t1.subject = t0.subject WHERE t0.predicate = ? AND t1.predicate = ? ORDER BY t0.object, (TRY_CAST(t1.object AS DOUBLE) * TRY_CAST(? AS DOUBLE)) DESC"
        );
        assert_eq!(
            out.params,
            vec!["http://ex.org/p", "http://ex.org/age", "2"]
        );
    }

    #[test]
    fn sql_order_by_unary_minus() {
        let out = sparql_to_sql("SELECT ?o WHERE { ?s ?p ?o } ORDER BY (-?o)").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.object AS \"o\" FROM rdf_triples AS t0 ORDER BY (-TRY_CAST(t0.object AS DOUBLE))"
        );
        assert!(out.params.is_empty());
    }

    #[test]
    fn sql_order_by_unbound_leaf() {
        // An unbound variable leaf resolves to NULL, which the cast
        // wrapper turns into a NULL DOUBLE — rows order together,
        // matching SPARQL's unbound handling.
        let out = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o } ORDER BY (?zz + 1)").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 ORDER BY (TRY_CAST(NULL AS DOUBLE) + TRY_CAST(? AS DOUBLE))"
        );
        assert_eq!(out.params, vec!["1"]);
    }

    #[test]
    fn sql_aggregate_order_by_arithmetic() {
        // Aggregate mode: leaves resolve to the validated outer
        // aliases; params append after the inner query's params.
        let out = sparql_to_sql(
            "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s <http://ex.org/p> ?dept } GROUP BY ?dept ORDER BY DESC(?cnt + 1)",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", COUNT(\"s\") AS \"cnt\" FROM (SELECT t0.object AS \"dept\", t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE t0.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\" ORDER BY (TRY_CAST(\"cnt\" AS DOUBLE) + TRY_CAST(? AS DOUBLE)) DESC"
        );
        assert_eq!(out.params, vec!["http://ex.org/p", "1"]);
    }

    #[test]
    fn sql_order_by_expr_rejections() {
        // Function calls in ORDER BY (numeric arithmetic only).
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o } ORDER BY STRLEN(?o)"),
            "ORDER BY function calls",
        );
        // Non-arithmetic expressions.
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o } ORDER BY (?o > 1)"),
            "numeric arithmetic only",
        );
        // Constant-only ordering is meaningless.
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o } ORDER BY (5)"),
            "ORDER BY constant expressions",
        );
        // Non-numeric literals inside arithmetic.
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o } ORDER BY (?o + \"x\")"),
            "non-numeric literal",
        );
        // Aggregate mode: arithmetic leaves must be keys or aliases.
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s ?p ?dept } GROUP BY ?dept ORDER BY (?s + 1)",
            ),
            "non-grouped",
        );
    }

    // ----- HAVING -----

    #[test]
    fn sql_having_group_key_string() {
        // Rendered as an outer
        // HAVING condition over the group key alias.
        let out = sparql_to_sql(
            "SELECT ?dept WHERE { ?s ?p ?dept } GROUP BY ?dept HAVING (?dept = \"x\")",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\" FROM (SELECT t0.object AS \"dept\" FROM rdf_triples AS t0) AS \"_sparql_inner\" GROUP BY \"dept\" HAVING (\"dept\" = ?)"
        );
        assert_eq!(out.params, vec!["x"]);
    }

    #[test]
    fn sql_having_aggregate() {
        // The HAVING aggregate deduplicates with the SELECT aggregate
        // (same generated variable) and renders as its inline fragment.
        let out = sparql_to_sql(
            "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s ?p ?dept } GROUP BY ?dept HAVING (COUNT(?s) > 1)",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", COUNT(\"s\") AS \"cnt\" FROM (SELECT t0.object AS \"dept\", t0.subject AS \"s\" FROM rdf_triples AS t0) AS \"_sparql_inner\" GROUP BY \"dept\" HAVING (COUNT(\"s\") > ?)"
        );
        assert_eq!(out.params, vec!["1"]);
    }

    #[test]
    fn sql_having_aggregate_only_in_having() {
        // An aggregate referenced only by HAVING is still declared in
        // the Group node; its argument is projected inner and its
        // fragment inlined in the HAVING clause.
        let out = sparql_to_sql(
            "SELECT ?dept WHERE { ?s ?p ?dept } GROUP BY ?dept HAVING (COUNT(?s) > 1)",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\" FROM (SELECT t0.object AS \"dept\", t0.subject AS \"s\" FROM rdf_triples AS t0) AS \"_sparql_inner\" GROUP BY \"dept\" HAVING (COUNT(\"s\") > ?)"
        );
        assert_eq!(out.params, vec!["1"]);
    }

    #[test]
    fn sql_having_group_key_numeric_coercion() {
        // Numeric coercion adapted: numeric literal vs column-like
        // group key wraps the key side in TRY_CAST.
        let out = sparql_to_sql(
            "SELECT ?dept WHERE { ?s ?p ?dept } GROUP BY ?dept HAVING (?dept > 30)",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\" FROM (SELECT t0.object AS \"dept\" FROM rdf_triples AS t0) AS \"_sparql_inner\" GROUP BY \"dept\" HAVING (TRY_CAST(\"dept\" AS DOUBLE) > ?)"
        );
        assert_eq!(out.params, vec!["30"]);
    }

    #[test]
    fn sql_having_min_fragment_column_like() {
        // MIN/MAX fragments produce VARCHAR, so they are column-like
        // for the coercion rule: compared against a numeric literal
        // the whole fragment is TRY_CAST-wrapped.
        let out = sparql_to_sql(
            "SELECT ?dept (MIN(?age) AS ?lo) WHERE { ?s <http://ex.org/p> ?dept . ?s <http://ex.org/age> ?age } GROUP BY ?dept HAVING (MIN(?age) > 30)",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", MIN(\"age\") AS \"lo\" FROM (SELECT t0.object AS \"dept\", t1.object AS \"age\" FROM rdf_triples AS t0 JOIN rdf_triples AS t1 ON t1.subject = t0.subject WHERE t0.predicate = ? AND t1.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\" HAVING (TRY_CAST(MIN(\"age\") AS DOUBLE) > ?)"
        );
        assert_eq!(
            out.params,
            vec!["http://ex.org/p", "http://ex.org/age", "30"]
        );
    }

    #[test]
    fn sql_having_and_param_order() {
        // && combinations parenthesize per side; params run inner →
        // HAVING → ORDER BY, matching placeholder text order.
        let out = sparql_to_sql(
            "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s <http://ex.org/p> ?dept } GROUP BY ?dept HAVING (COUNT(?s) > 1 && ?dept = \"x\") ORDER BY DESC(?cnt + 1)",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT \"dept\", COUNT(\"s\") AS \"cnt\" FROM (SELECT t0.object AS \"dept\", t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE t0.predicate = ?) AS \"_sparql_inner\" GROUP BY \"dept\" HAVING ((COUNT(\"s\") > ?) AND (\"dept\" = ?)) ORDER BY (TRY_CAST(\"cnt\" AS DOUBLE) + TRY_CAST(? AS DOUBLE)) DESC"
        );
        assert_eq!(out.params, vec!["http://ex.org/p", "1", "x", "1"]);
    }

    #[test]
    fn sql_having_global_aggregate() {
        // No GROUP BY keys: HAVING renders directly after the
        // subquery (DuckDB treats the whole result as one group).
        let out = sparql_to_sql(
            "SELECT (COUNT(?s) AS ?cnt) WHERE { ?s ?p ?o } HAVING (COUNT(?s) > 1)",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT COUNT(\"s\") AS \"cnt\" FROM (SELECT t0.subject AS \"s\" FROM rdf_triples AS t0) AS \"_sparql_inner\" HAVING (COUNT(\"s\") > ?)"
        );
        assert_eq!(out.params, vec!["1"]);
    }

    #[test]
    fn sql_having_without_group_by_normalizes_to_row_filter() {
        // Upstream normalization, pinned deliberately: with no GROUP
        // BY and no aggregates, spargebra wraps the HAVING Filter
        // around the bare WHERE tree — the exact same tree shape as a
        // top-level WHERE filter — so the two queries are
        // indistinguishable to any translator and both translate as a
        // row filter. (With GROUP BY or aggregates the Filter wraps
        // the Group node and is translated as HAVING, above.)
        let having = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o } HAVING (?o = \"x\")").unwrap();
        let filter =
            sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o FILTER(?o = \"x\") }").unwrap();
        assert_eq!(having, filter);
        assert_eq!(
            having.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE (t0.object = ?)"
        );
        assert_eq!(having.params, vec!["x"]);
    }

    #[test]
    fn sql_having_rejections() {
        // Pattern variables that are not GROUP BY keys are unbound
        // after grouping — rejected (spec-consistent).
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s ?p ?dept . ?s ?q ?o } GROUP BY ?dept HAVING (?o = \"x\")",
            ),
            "not a GROUP BY key or aggregate",
        );
        // SELECT aliases are scoped after HAVING by spargebra, so
        // they arrive as unresolvable variables and are rejected too.
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s ?p ?dept } GROUP BY ?dept HAVING (?cnt > 1)",
            ),
            "not a GROUP BY key or aggregate",
        );
        // Functions, arithmetic and BOUND stay rejected in HAVING.
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?dept WHERE { ?s ?p ?dept } GROUP BY ?dept HAVING (STRLEN(?dept) > 1)",
            ),
            "HAVING function calls",
        );
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?dept WHERE { ?s ?p ?dept } GROUP BY ?dept HAVING (?dept + 1 > 2)",
            ),
            "arithmetic in HAVING",
        );
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?dept WHERE { ?s ?p ?dept } GROUP BY ?dept HAVING (BOUND(?dept))",
            ),
            "BOUND() in HAVING",
        );
    }

    // ----- EXISTS / NOT EXISTS -----

    #[test]
    fn sql_exists_correlated() {
        // Outer-bound ?s correlates against its outer home column;
        // the constant predicate is a param. Params follow text order:
        // outer WHERE first, then the subquery's.
        let out = sparql_to_sql(
            "SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?o FILTER EXISTS { ?s <http://ex.org/q> ?x } }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t0.object AS \"o\" FROM rdf_triples AS t0 WHERE t0.predicate = ? AND EXISTS (SELECT 1 FROM rdf_triples AS t1 WHERE t1.predicate = ? AND t1.subject = t0.subject)"
        );
        assert_eq!(out.params, vec!["http://ex.org/p", "http://ex.org/q"]);
    }

    #[test]
    fn sql_not_exists() {
        // NOT EXISTS parses as Not(Exists(…)) and renders as a
        // correlated NOT EXISTS subquery — exact semantics, no row
        // multiplication (the LEFT JOIN anti-pattern was considered
        // and rejected; see the module docs).
        let out = sparql_to_sql(
            "SELECT ?s WHERE { ?s ?p ?o FILTER NOT EXISTS { ?s <http://ex.org/q> ?x } }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE NOT EXISTS (SELECT 1 FROM rdf_triples AS t1 WHERE t1.predicate = ? AND t1.subject = t0.subject)"
        );
        assert_eq!(out.params, vec!["http://ex.org/q"]);
    }

    #[test]
    fn sql_exists_multi_pattern() {
        // Multi-pattern EXISTS groups become an inner JOIN chain; the
        // exists-local ?x links the two inner tables.
        let out = sparql_to_sql(
            "SELECT ?s WHERE { ?s ?p ?o FILTER EXISTS { ?s <http://ex.org/q> ?x . ?x <http://ex.org/r> ?y } }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE EXISTS (SELECT 1 FROM rdf_triples AS t1 JOIN rdf_triples AS t2 ON t2.subject = t1.object WHERE t1.predicate = ? AND t1.subject = t0.subject AND t2.predicate = ?)"
        );
        assert_eq!(out.params, vec!["http://ex.org/q", "http://ex.org/r"]);
    }

    #[test]
    fn sql_exists_local_repeat() {
        // ?x is not outer-bound, so it is existential: first occurrence
        // binds locally, the repeat becomes an equality condition
        // within the subquery.
        let out = sparql_to_sql(
            "SELECT ?s WHERE { ?s ?p ?o FILTER EXISTS { ?x <http://ex.org/q> ?x } }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE EXISTS (SELECT 1 FROM rdf_triples AS t1 WHERE t1.predicate = ? AND t1.object = t1.subject)"
        );
        assert_eq!(out.params, vec!["http://ex.org/q"]);
    }

    #[test]
    fn sql_exists_in_optional_on() {
        // EXISTS inside an OPTIONAL group rides in the ON clause.
        // ?o2 sits in the inner SUBJECT position of the EXISTS
        // pattern but its outer home is the OPTIONAL's object column,
        // so the correlation is t2.subject = t1.object (inner
        // position column = outer home column).
        // ON params precede WHERE params in text order.
        let out = sparql_to_sql(
            "SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?o OPTIONAL { ?s <http://ex.org/q> ?o2 FILTER EXISTS { ?o2 <http://ex.org/r> ?y } } }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t0.object AS \"o\" FROM rdf_triples AS t0 LEFT JOIN rdf_triples AS t1 ON t1.subject = t0.subject AND t1.predicate = ? AND EXISTS (SELECT 1 FROM rdf_triples AS t2 WHERE t2.predicate = ? AND t2.subject = t1.object) WHERE t0.predicate = ?"
        );
        assert_eq!(
            out.params,
            vec!["http://ex.org/q", "http://ex.org/r", "http://ex.org/p"]
        );
    }

    #[test]
    fn sql_exists_empty_pattern() {
        // The empty pattern has exactly one solution, so it renders
        // EXISTS (SELECT 1) with no FROM — spec-correct.
        let out = sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o FILTER EXISTS { } }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE EXISTS (SELECT 1)"
        );
        assert!(out.params.is_empty());
    }

    #[test]
    fn sql_exists_rejections() {
        // OPTIONAL, FILTER (hence nested EXISTS) and UNION inside
        // EXISTS patterns are rejected with clear messages.
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?s WHERE { ?s ?p ?o FILTER EXISTS { ?s ?q ?x OPTIONAL { ?x ?r ?y } } }",
            ),
            "OPTIONAL inside EXISTS patterns",
        );
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?s WHERE { ?s ?p ?o FILTER EXISTS { ?s ?q ?x FILTER(?x > 1) } }",
            ),
            "FILTER inside EXISTS patterns",
        );
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?s WHERE { ?s ?p ?o FILTER EXISTS { { ?s ?q ?x } UNION { ?s ?r ?y } } }",
            ),
            "UNION",
        );
        // EXISTS outside FILTER stays rejected: HAVING and ORDER BY.
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s ?p ?dept } GROUP BY ?dept HAVING (EXISTS { ?s ?q ?x })",
            ),
            "EXISTS in HAVING",
        );
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s ?p ?o } ORDER BY (EXISTS { ?s ?q ?x })"),
            "EXISTS in ORDER BY",
        );
    }

    // ----- Property paths beyond simple sequences -----

    #[test]
    fn sql_path_negated_property_set() {
        let out =
            sparql_to_sql("SELECT ?s ?o WHERE { ?s !<http://ex.org/p> ?o }").unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t0.object AS \"o\" FROM rdf_triples AS t0 WHERE t0.predicate != ?"
        );
        assert_eq!(out.params, vec!["http://ex.org/p"]);
    }

    #[test]
    fn sql_path_negated_property_set_multiple() {
        let out = sparql_to_sql(
            "SELECT ?s WHERE { ?s !(<http://ex.org/p1>|<http://ex.org/p2>) ?o }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE t0.predicate != ? AND t0.predicate != ?"
        );
        assert_eq!(out.params, vec!["http://ex.org/p1", "http://ex.org/p2"]);
    }

    #[test]
    fn sql_path_alternative() {
        // Plain-IRI alternatives flatten to a single IN condition.
        let out = sparql_to_sql(
            "SELECT ?s ?o WHERE { ?s (<http://ex.org/p1>|<http://ex.org/p2>) ?o }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t0.object AS \"o\" FROM rdf_triples AS t0 WHERE t0.predicate IN (?, ?)"
        );
        assert_eq!(out.params, vec!["http://ex.org/p1", "http://ex.org/p2"]);
    }

    #[test]
    fn sql_path_alternative_nested() {
        // Nested alternatives flatten in order.
        let out = sparql_to_sql(
            "SELECT ?s WHERE { ?s ((<http://ex.org/p1>|<http://ex.org/p2>)|<http://ex.org/p3>) ?o }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 WHERE t0.predicate IN (?, ?, ?)"
        );
        assert_eq!(
            out.params,
            vec!["http://ex.org/p1", "http://ex.org/p2", "http://ex.org/p3"]
        );
    }

    #[test]
    fn sql_path_zero_or_one() {
        // Bound subject: OPTIONAL-shaped LEFT JOIN; the unbound object
        // variable binds via the LEFT JOIN column (NULL when no edge
        // exists — SPARQL's unbound). ON params precede WHERE params.
        let out = sparql_to_sql(
            "SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?x . ?x <http://ex.org/q>? ?o }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\", t1.object AS \"o\" FROM rdf_triples AS t0 LEFT JOIN rdf_triples AS t1 ON t1.subject = t0.object AND t1.predicate = ? WHERE t0.predicate = ?"
        );
        assert_eq!(out.params, vec!["http://ex.org/q", "http://ex.org/p"]);
    }

    #[test]
    fn sql_path_zero_or_one_constant_object() {
        let out = sparql_to_sql(
            "SELECT ?s WHERE { ?s <http://ex.org/p> ?x . ?x <http://ex.org/q>? <http://ex.org/o> }",
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT t0.subject AS \"s\" FROM rdf_triples AS t0 LEFT JOIN rdf_triples AS t1 ON t1.subject = t0.object AND t1.predicate = ? AND t1.object = ? WHERE t0.predicate = ?"
        );
        assert_eq!(
            out.params,
            vec!["http://ex.org/q", "http://ex.org/o", "http://ex.org/p"]
        );
    }

    #[test]
    fn sql_property_path_rejections() {
        // Recursive operators are deferred to the CTE follow-up phase.
        assert_translate_error(
            sparql_to_sql("SELECT ?s WHERE { ?s <http://ex.org/p>+ ?o }"),
            "zero-or-more",
        );
        // Alternatives containing non-plain path forms.
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?s WHERE { ?s (^<http://ex.org/p>|<http://ex.org/q>) ?o }",
            ),
            "alternative paths containing",
        );
        // Zero-or-one with complex inner expressions.
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?x . ?x (<http://ex.org/q>/<http://ex.org/r>)? ?o }",
            ),
            "complex path expressions",
        );
        // Zero-or-one as the first pattern (no preceding required
        // pattern) and with an unbound subject variable.
        assert_translate_error(
            sparql_to_sql("SELECT ?s ?o WHERE { ?s <http://ex.org/p>? ?o }"),
            "without a preceding required pattern",
        );
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?s ?o WHERE { ?x <http://ex.org/p> ?y . ?s <http://ex.org/q>? ?o }",
            ),
            "unbound subject variable",
        );
        // Paths inside OPTIONAL and EXISTS patterns remain unsupported.
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?s WHERE { ?s ?p ?o OPTIONAL { ?s !<http://ex.org/q> ?x } }",
            ),
            "inside OPTIONAL or EXISTS",
        );
        assert_translate_error(
            sparql_to_sql(
                "SELECT ?s WHERE { ?s ?p ?o FILTER EXISTS { ?s !<http://ex.org/q> ?x } }",
            ),
            "inside OPTIONAL or EXISTS",
        );
    }
}
