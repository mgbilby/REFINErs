//! GREL-on-rhai: a subset of OpenRefine's GREL expression language,
//! hosted on the [`rhai`] scripting engine.
//!
//! # Scope exposed to expressions
//!
//! | Variable      | Type    | Meaning |
//! |---------------|---------|---------|
//! | `value`       | mapped  | The current cell's value (see mapping below) |
//! | `cell`        | map     | `cell.recon` (reconciliation data, see "Reconciliation access"), `cell.value` (the cell's raw value; null for a blank cell), `cell.errorMessage` (the error message for error cells, null otherwise) — master's WrappedCell fields |
//! | `rowIndex`    | INT     | 0-based index of the current row |
//! | `columnName`  | string  | Name of the current column |
//! | `row`         | map     | `row.index` (INT), `row.cell_count` (INT), `row.cells` (same map as `cells`), `row.columnNames` (array of all column names in order), `row.record` (the record containing this row, see "Record access"), `row.flagged`/`row.starred` (booleans, default false) |
//! | `cells`       | map     | Column name -> mapped value of that column's cell in the current row; missing keys evaluate to null. Names that are not valid identifiers (e.g. the full predicate IRIs that `import_rdf` uses as column names) need bracket access: `cells["<name>"]` |
//! | `PI`          | FLOAT   | The mathematical constant π (OpenRefine parser literal) |
//!
//! Beyond the bindings above, the function `rowAt(i)` (OpenRefine
//! issue #200, open upstream — a beyond-parity addition per owner
//! ruling) returns the same map as `row` for an arbitrary 0-based row
//! index, giving read-only cross-row access, e.g.
//! `rowAt(row.index - 1).cells["col"]`. Out-of-range indices yield
//! null (chained dot access off it also yields null via unit
//! getters); negative indices are an evaluation error. See
//! "Deliberate deviations" for the full semantics and performance
//! notes.
//!
//! # CellValue <-> rhai type mapping
//!
//! | CellValue            | rhai type | Notes |
//! |----------------------|-----------|-------|
//! | `Null`               | `()` (unit) | rhai's null |
//! | `String(s)`          | string    | |
//! | `Number(n)`          | FLOAT     | always FLOAT, never INT; integer results (INT) convert back to `Number` |
//! | `Boolean(b)`         | bool      | |
//! | `Date(iso)`          | `GrelDate` custom type | keeps type identity so `type()` can report `"date"`; constructed by date cells and `toDate()` |
//! | `Error(msg)`         | `GrelError` custom type | keeps type identity so `isError()`/`type()` work |
//!
//! **Deviation from the original sprint sketch:** the sketch mapped
//! `Date` and `Error` to plain strings, but the required `type()` and
//! `isError()` functions cannot be implemented over plain strings (an
//! error cell would be indistinguishable from a string cell).
//! Dedicated custom types preserve type identity and round-trip back
//! to `CellValue::Date` / `CellValue::Error`.
//!
//! # String literals
//!
//! Both `"..."` and `'...'` delimiters are accepted (master parity:
//! OpenRefine's Scanner — grel/Scanner.java — accepts both).
//! Double-quoted literals pass through to rhai verbatim, so rhai's
//! escape semantics apply there (`\n \t \r \\ \" \xNN \uNNNN`;
//! unknown escapes are errors, raw newlines are rejected) — a
//! documented deviation from master, whose Scanner maps only
//! `\t \n \r \\` explicitly and turns any other `\x` into `x` (so
//! master's `"\u0041"` is the text `u0041`, not `A`). Single-quoted
//! literals are re-emitted as double-quoted rhai strings with
//! master's escape rules applied, so `'it\'s'`, `'a\nb'` and
//! `'a\qb'` (→ `aqb`) behave exactly as in OpenRefine. Unterminated
//! literals are a parse error in both.
//!
//! # Null and error propagation
//!
//! Functions receiving **null** (unit) in the *receiver* position
//! (the first argument, i.e. `value.trim()`) return null; functions
//! receiving an **error** value in the receiver position propagate
//! that error unchanged. This mirrors GREL. Null in *non-receiver*
//! positions (e.g. `value.contains(null)`) is a function-not-found
//! error — a documented limitation of the overload-based registration.
//! Numeric functions (`mod`) and the arithmetic operators do not
//! null-propagate: arithmetic on null is an evaluation error, matching
//! rhai's native operators.
//!
//! Property access on null follows GREL for the recon bean names and
//! the row-map keys: unit getters (`get$id`, `get$name`, `get$types`,
//! `get$score`, `get$value`, plus `get$index`, `get$cell_count`,
//! `get$cells`, `get$columnNames`, `get$record`, `get$flagged`,
//! `get$starred` for the `row`/`rowAt` map keys) are registered so
//! chained access off a null field — e.g. `cell.recon.match.id` on an
//! unmatched cell, `cells["col"].value` on a blank cell (OpenRefine
//! issue #1036), or `rowAt(99).index` out of range (issue #200) —
//! yields null like OpenRefine instead of rhai's default
//! property-not-found error.
//! Map property access is unaffected (missing map keys already
//! evaluate to null), and property access on non-map non-null values
//! still errors. Other property names on null still error (rhai
//! limitation); bracket indexing off a null intermediate (e.g.
//! `rowAt(99).cells["col"]`) also still errors — only dot access
//! propagates null.
//!
//! # Reconciliation access (`cell.recon.*`)
//!
//! The `cell` variable exposes the current cell's reconciliation data
//! as `cell.recon`, a map mirroring OpenRefine's Recon bean:
//!
//! | Property | Type | Meaning |
//! |----------|------|---------|
//! | `cell.recon.judgment` | string or null | `"none"`/`"matched"`/`"new"`/`"error"` (the JSON spellings); null when the cell has no recon data |
//! | `cell.recon.match` | map or null | the matched candidate: `id`, `name`, `types` (array of strings), `score` (FLOAT); null when unmatched or no recon data |
//! | `cell.recon.candidates` | array | candidate maps (same shape as `match`); empty when there are none |
//! | `cell.recon.service` | string or null | the reconciliation service identifier |
//! | `cell.recon.error` | string or null | the error message for the "error" judgment |
//!
//! Deviations from OpenRefine: (1) OpenRefine carries a Recon object
//! on every cell, so `cell.recon.judgment` is `"none"` for
//! never-reconciled cells; here recon is `Option<Recon>` and a cell
//! with no recon data yields null fields (empty candidates array).
//! (2) `match` is a rhai reserved keyword that cannot follow a dot,
//! so the rewriter turns property-position `.match` into `["match"]`
//! (the map key name is unchanged; `match(...)` calls are still
//! renamed to `grel_match(...)`). (3) Recon features, identifier/
//! schema spaces and judgment metadata are not modeled yet (see
//! recon.rs) and therefore not exposed. (4) Data-extension access
//! (`cell.recon.ext.<property_id>`) is wired into the scope:
//! [`ext_to_dynamic`] maps a cell's
//! [`crate::data_extend::CellExtData`] storage to the `ext` map, so
//! `cell.recon.ext.<property_id>` yields the fetched value or null
//! (an empty map when the cell has no extended data). Extended values
//! are also reachable as ordinary columns via
//! `cells["<target column name>"]` after a data-extension operation is
//! applied.
//!
//! # Record access (`row.record`)
//!
//! `row.record` exposes the record containing the current row,
//! mirroring OpenRefine's `WrappedRow.WrappedRecord` (issue #3577):
//! `row.record.index` (INT), `row.record.fromRowIndex` (INT),
//! `row.record.toRowIndex` (INT, EXCLUSIVE like master — grid::Record's
//! inclusive `to_row_index` is emitted +1), `row.record.rowCount`
//! (INT), and `row.record.cells` — a map from column name to the
//! array of that column's non-blank values across the record's rows
//! (blankness per ExpressionUtils.isNonBlankData: null, error and
//! empty-string values are skipped). DEVIATION: master's
//! `row.record.cells["col"]` yields a list of WrappedCell objects
//! whose `.value` maps over the list; we yield the values directly
//! (consistent with this engine's `cells` binding), so
//! `row.record.cells["col"]` behaves like master's
//! `row.record.cells["col"].value`. Record grouping follows
//! grid::Record, which since the RecordModel parity rewrite matches
//! master's RecordModel range grouping: a new record opens at row 0,
//! at every row whose key-column cell is non-blank, at every
//! fully-blank row (no non-key cell holds data), and at every row
//! before any non-blank key row; a row continues the current record
//! only when its key cell is blank, some non-key cell holds data,
//! and an earlier row had a non-blank key. Blank is master's
//! ExpressionUtils.isNonBlankData negated (null, error, empty
//! string; whitespace-only strings are non-blank). Consequences:
//! each fully-blank row opens its own record, and a single-column
//! grid yields one record per row. The remaining grid.rs deviations
//! (keyed column groups, dependency-based getRecordOfRow membership)
//! are documented in grid.rs. `row.record` inherits this grouping
//! automatically.
//!
//! Also on `row` (WrappedRow fields): `row.cells` (a CellTuple over
//! the current row in master — same object as the top-level `cells`
//! binding, so identical behavior here), `row.columnNames` (every
//! column name in column order, ColumnModel.getColumnNames), and
//! `row.flagged` / `row.starred` (master's public boolean Row fields,
//! default false, surfaced via Row.getField — mirrored by row::Row's
//! flagged/starred state, set_flagged/set_starred).
//!
//! # Controls: `if`, `with`, `forEach`/`map`, `forEachIndex`, `forRange`, `forNonBlank`, `argsToArray`, `and`/`or`, `reduce`
//!
//! GREL controls take unevaluated expressions as arguments, which
//! rhai native functions cannot receive (rhai evaluates arguments
//! eagerly). They are therefore implemented by a rewriter
//! (`rw_ctrl`) that translates GREL control syntax into
//! rhai-native constructs before evaluation:
//!
//! | GREL form | Rewritten to | Semantics |
//! |-----------|--------------|-----------|
//! | `if(c, a, b)` | `({ let __grel_if_cond = (c); if !grel_is_null(__grel_if_cond) && grel_strict_bool(__grel_if_cond) { a } else { b } })` | **lazy short-circuit** via rhai's if-expression: `c` evaluated once; `true` evaluates only `a`, `false` or null (`()`) evaluates only `b`, and any other condition type (including error values) errors via `grel_strict_bool`; the temp name `__grel_if_cond` is reserved (documented collision limitation). Empty arguments or non-3 arities fall back to `grel_if(...)` |
//! | `with(e1, v, e2)` | `({ let v = (e1); (e2) })` (block expression) | `e1` evaluated once, `e2` evaluated with `v` bound; faithful to GREL, and `v` may shadow outer variables |
//! | `forEach(a, v, e)` / `map(a, v, e)` | `(a).map(\|v\| e)` | array of `e` per element; faithful to GREL (`map` is OpenRefine's alias control for `forEach`) |
//! | `filter(a, v, test)` | `(a).filter(\|v\| test)` (rhai's built-in array filter) | keeps the elements whose `test` evaluates to Boolean true, faithful to OpenRefine's Filter control: a non-boolean test result (including null and error values) drops the element silently — rhai's built-in filter treats a non-bool closure result as false (`as_bool().unwrap_or(false)` in packages/array_basic.rs), matching master exactly; an error thrown inside `test` propagates in both; a non-array first argument errors in both. Deviations: an error VALUE as the first argument raises an evaluation error here (master propagates the value; same as our `forEach`); method-position calls are not rewritten |
//! | `forEachIndex(a, i, v, e)` | `(a).map(\|v, i\| e)` | as `forEach` plus the element index |
//! | `forRange(f, t, s, v, e)` | `grel_range(f, t, s).map(\|v\| e)` | `grel_range` yields `f, f+s, ... < t`; step must be positive (deviation: GREL does not validate the step) |
//! | `forNonBlank(o, v, eNB, eB)` | `({ let __grel_nb = (o); if grel_is_non_blank(__grel_nb) { let v = __grel_nb; (eNB) } else { (eB) } })` | `o` evaluated once; if non-blank (not null, not an error, not an empty string — a whitespace-only string IS non-blank), `v` is bound to `o` in `eNB`; otherwise `eB` runs with `v` unbound by this control (an outer binding stays visible). Branches are lazy via rhai's if-expression. The temp name `__grel_nb` is reserved (documented collision limitation) |
//! | `argsToArray(a1, a2, ...)` | `[a1, a2, ...]` (array literal) | the arguments as an array, any arity including zero (OpenRefine's ArgsToArray returns the args array itself; rhai's array literal evaluates elements eagerly left-to-right like GREL evaluates call arguments). Method-position calls (`x.argsToArray(...)`, where OpenRefine prepends the receiver) are NOT rewritten — they surface as a rhai function-not-found error; write `argsToArray(x, ...)` |
//! | `and(a, b, ...)` / `or(a, b, ...)` | nested rhai if-expressions over `grel_is_null`/`grel_is_error`/`grel_strict_bool`/`grel_coerce_bool` (see `emit_bool_chain`) | SHORT-CIRCUIT (deviation per OpenRefine issues #1145/#2121 — master's And/Or are eager): the outcome-deciding side is not evaluated; first arg null -> null, error -> propagates, non-boolean -> error; second arg strict boolean; third+ coerced via Not.objectToBoolean; any arity >= 2. Method-position calls (`x.and(y)`) are NOT rewritten and stay eager |
//! | `reduce(a, v, acc, init, e)` | `({ let __grel_reduce_arr = (a); if grel_is_null(...) { () } else if grel_is_error(...) { ... } else { let acc = (init); for v in grel_expect_array(...) { acc = (e); } acc } })` | BEYOND-PARITY fold per OpenRefine issue #7565 (master has no reduce): `init` evaluated once; per element, `v` = element and `acc` = current accumulator, `e` evaluated and assigned back to `acc`; yields the final accumulator. Empty array -> `init`; null array -> null; error -> propagates; non-array -> error. Method-position calls are NOT rewritten |
//!
//! The rewriter only touches whole-word control names followed by
//! `(` outside string literals, parses argument lists with
//! balanced-paren/bracket/brace tracking, and rewrites arguments
//! recursively, so controls nest. Three-argument `if` rewrites to a
//! lazy rhai if-expression; other non-empty arities (and empty
//! arguments) fall back to `grel_if(...)` so existing arity/syntax
//! errors are preserved. The other controls require their exact arity
//! and an identifier-shaped variable argument — malformed calls are
//! left unrewritten and surface as ordinary rhai errors. It also rewrites
//! the GREL `null` literal to rhai's `()` (rhai reserves the word
//! `null` and cannot parse it; master's Parser maps the identifier
//! `null` to a null LiteralExpr), rewrites
//! `/.../` regex literals (see "Regex literals" below), renames
//! `match(...)` calls to `grel_match(...)` because `match` is a rhai
//! keyword, and rewrites property-position `.match` to `["match"]`
//! because `match` cannot follow a dot in rhai (see "Reconciliation
//! access"). Limitation: `//` comments are not tracked, so a quote
//! character inside a comment can confuse the string tracking.
//!
//! `forEach`/`forEachIndex`/`forRange` produce rhai arrays; since
//! arrays cannot be stored in cells, chain `.join(...)` or index
//! into the result. A null array argument is an evaluation error
//! (GREL also rejects non-array first arguments).
//!
//! # Regex literals
//!
//! `/pattern/` and `/pattern/i` literals are supported, mirroring
//! OpenRefine's Scanner/Parser (verified against the canonical
//! sources). A `/` starts a regex only where OpenRefine's
//! `regexPossible` heuristic allows it: at expression start and
//! after operators, `(`, `[` and `,` — but not after identifiers,
//! numbers, strings, regexes, `)`, `]` or `.`, so division keeps
//! working. Inside a literal, `\` escapes the next character (kept
//! verbatim) and an unescaped `/` closes it; an immediately
//! following `i` sets the case-insensitive flag. Literals are
//! rewritten to `grel_regex("pattern", flag)` calls producing a
//! `GrelRegex` value (type name `"regex"`), compiled with the
//! `regex` crate when evaluated (OpenRefine compiles at parse time;
//! the same error class surfaces either way). `match(...)` calls are
//! renamed to `grel_match(...)` because `match` is a rhai keyword.
//! Functions accepting regexes: `match` (full-match, returns capture
//! groups or null; a plain-string pattern is compiled as a regex
//! too, as in Match.java), `find` (all matches; with a plain string,
//! overlapping occurrences), `split` (regex separator), `replace`
//! (regex find, `$group` references in the replacement) and
//! `partition`/`rpartition` (regex fragment). Documented
//! deviations: the `regex` crate rejects look-around and
//! backreferences that Java supports; its case-insensitive flag is
//! Unicode-aware where Java's CASE_INSENSITIVE is ASCII-only;
//! character classes containing `/` are not tracked (the same
//! limitation exists in OpenRefine's own scanner); an immediately
//! following `i` is always consumed as the flag; zero-width-match
//! edge cases in `split` may differ slightly; replacement `$`
//! syntax differences vs Java (backslash escapes, invalid group
//! references) follow the regex crate.
//!
//! # Dates
//!
//! `toDate(s)` parses ISO-8601 UTC (`YYYY-MM-DDTHH:MM:SSZ`),
//! `YYYY-MM-DD`, and month-first `MM/DD/YYYY`, all validated with the
//! canonical ISO-8601 validator from `value.rs` (impossible dates
//! such as February 30 are rejected). Unparseable input is an
//! evaluation error (fail-fast, consistent with `substring`
//! out-of-range); GREL's error-value semantics for a failed `toDate`
//! are deferred. `toDate(s, month_first)` pins the slash-date order
//! explicitly (false = DD/MM/YYYY) — OpenRefine ToDate.java's
//! Boolean second argument.
//!
//! Audit against OpenRefine master (ToDate.java + CalendarParser,
//! issue #3020): master's 1-arg default is month-first
//! (`month_first = true`), but its CalendarParser fallback chain
//! re-guesses the day/month order per cell when the first number
//! exceeds 12 — the inconsistency #3020 reports ("11/12/2020" →
//! Nov 12 but "13/12/2020" → Dec 13). This engine pins the order
//! per call instead: the 1-arg form is always month-first and a
//! failed order is an error, never a silent per-cell re-guess; the
//! Boolean second argument selects DD/MM/YYYY explicitly, and a
//! pinned order never falls back to the other one (master's empty
//! catch does fall back — documented deviation). Date values pass
//! through `toDate` unchanged, matching master's idempotent
//! OffsetDateTime branch, and two-digit years parse as literal years
//! on both sides (master's ParserState.setYear assigns literally; its
//! CENTURY_OFFSET = 2000 constant is dead code upstream). Still not
//! implemented: format-string/locale arguments, Long-as-year
//! arguments, and CalendarParser's wider pattern variety (month
//! names, weekday names, time zones). `toString(date, pattern)`
//! formatting was audited too: month/weekday name indexing is only
//! reachable with validator-approved months (1..=12), so it cannot
//! panic. `datePart(date, unit)` and `inc(date, n, unit)`
//! match units CASE-SENSITIVELY with exactly OpenRefine's
//! DatePart.java/Inc.java lists (verified against the canonical
//! sources): `year(s)`, `month(s)`, `day(s)`/`d`, `hour(s)`/`h`,
//! `minute(s)`/`min`, `second(s)`/`sec`/`s`, plus `weekday`
//! (uppercase English day name), `time` (epoch milliseconds) and
//! `week`/`w` (week of month, weeks starting Sunday with minimal
//! days 1) for datePart. OpenRefine's sub-second units
//! (`milliseconds`/`ms`/`S`, `nanos`/`nano`/`n`) are recognized but
//! unsupported (second-precision date type) and error — note that in
//! OpenRefine capital `S` means MILLISECONDS while lowercase `s`
//! means seconds, so `S` errors here rather than meaning seconds.
//! Wrong casing (`Year`, `WEEKDAY`) is an unknown-unit error, as in
//! OpenRefine. `inc` adds with Java `OffsetDateTime.plus` semantics
//! (day-of-month clamping on month/year overflow; FLOAT amounts
//! truncate like Java's `intValue()`); results outside years
//! 0..=9999 are errors. `timeSinceUnixEpochToDate(n, unit?)`
//! converts epoch seconds (default), `millisecond` or `microsecond`
//! values to dates; the unit is lowercased by OpenRefine itself, so
//! it stays case-insensitive here; sub-second precision is
//! truncated. `toString(date, pattern)` formats with a java.time
//! pattern subset (letters `y M d H m s E`, quoted literals,
//! `''` an escaped apostrophe anywhere) and `toString(number,
//! format)` with a String.format subset (`%%`, `%d`, `%f`, `%.Nf`
//! with the precision BEFORE the conversion char, half-up ties, plus
//! optional `0`/`-` flags and field width like `%02d` — added for
//! issue #4962) — see the helper doc comments for the exact supported
//! subsets and deviations (English names hardcoded, precision capped
//! at 30, width capped at 1000).
//! `now()` is deferred: reading the system clock panics on the
//! wasm32 target and user expressions are untrusted input, so a
//! host-provided clock would be needed. Dates render as their ISO
//! string via `toString()` and via `+` string concatenation
//! (registered `+` overloads for `GrelDate`).
//!
//! `diff(d1, d2, unit)` on dates is the date branch of
//! strings/Diff.java (the string form `diff(s1, s2)` is under
//! "Additional string functions"): d1 MINUS d2 in complete units,
//! `ChronoUnit.<unit>.between(d2, d1)`. The unit is lowercased by
//! OpenRefine itself (case-insensitive here) and only the plural
//! names `nanos`, `milliseconds`, `seconds`, `minutes`, `hours`,
//! `days`, `weeks`, `months`, `years` are accepted. Time-based units
//! (nanos..hours) truncate the instant difference toward zero;
//! `days`/`weeks`/`months`/`years` are DATE-BASED in java.time
//! (`ChronoUnit.isTimeBased()` is `compareTo(DAYS) < 0`, so DAYS
//! itself is date-based) and ignore the time of day — days counts
//! whole calendar days, weeks is days/7, months uses the JDK's
//! packed-month formula `((prolepticMonth*32 + dayOfMonth)
//! difference)/32` (so Jan 31 → Feb 29 is 0 months), years is
//! months/12; all divisions truncate toward zero like Java's. Results
//! overflowing a Java long are an evaluation error (Diff.java turns
//! the ArithmeticException into an EvalError).
//!
//! # Arrays
//!
//! `sort` (type-aware total order: numbers numerically, then strings
//! lexically, then dates chronologically by ISO string, then booleans,
//! then nulls — a deviation from GREL/JVM, which reject mixed-type
//! comparisons), `reverse`, `uniques` (first-occurrence order;
//! dedup key is (rhai type name, rendered text) because rhai `Dynamic`
//! has no `PartialEq`, so numerically equal INT and FLOAT values are
//! distinct), `get` (array index or map key; out-of-range/missing →
//! null), `slice` (negative indices count from the end; out-of-range
//! is an error). All return new arrays and null-propagate on a null
//! receiver. These shadow rhai's mutating built-in `sort`/`reverse`.
//! `sum(a)` returns the sum of the numeric elements (non-numeric
//! elements are ignored, as in OpenRefine) and `inArray(a, s)` tests
//! string membership without type conversion. `get` and `slice` also
//! accept string receivers: `get(s, from)` returns the single
//! character at `from` (clamped indices, like OpenRefine's Get), and
//! `slice` on strings is identical to `substring`.
//!
//! `range(...)` is strings/Range.java ported in full (verified
//! against the canonical source and RangeTests.java): 1-3 arguments,
//! each a number or a string; strings may hold comma-separated forms
//! ('a', 'a, b', 'a, b, c') and mix with numbers in the 2-arg form.
//! The end is exclusive and the step may be negative for decreasing
//! ranges; a zero step or wrong direction yields an EMPTY array (not
//! an error — canonical createRange). Reproduced upstream quirks: the
//! 1-arg form gives an empty array for any integral double (Range.java
//! never passes the parsed value to createRange), and arguments are
//! int-ranged (Integer.parseInt / intValue). Ranges yielding more
//! than 100,000 items are an evaluation error (Java would exhaust
//! memory allocating — documented deviation). Null and non-numeric
//! args are evaluation errors, as in OpenRefine (range deliberately
//! does not null-propagate). This is separate from the `forRange`
//! control's `grel_range` helper, which keeps its own stricter
//! positive-step semantics.
//!
//! # JSON functions (`jsonize` / `parseJson` / `getFields`)
//!
//! `jsonize(o)` ports Jsonize.java's Jackson
//! `writerWithDefaultPrettyPrinter()` output (vectors verified
//! against JsonizeTests.java): arrays inline ("[ 1, 2 ]", empty
//! "[ ]"), objects multi-line with 2-space indent and " : "
//! separators (empty "{ }"), strings JSON-escaped, INTs plain,
//! FLOATs via ryu (integral floats keep ".0"), non-finite floats as
//! quoted "NaN"/"Infinity"/"-Infinity", null as "null" (jsonize
//! deliberately does NOT null-propagate — Jsonize.java serializes
//! null), dates as quoted ISO strings. Deviations: map keys are
//! sorted (rhai maps are unordered; Jackson keeps insertion order),
//! ryu differs from Java's Double.toString at extreme magnitudes,
//! and error/regex values are an evaluation error.
//! `parseJson(s)` parses with serde_json (ParseJson.java uses
//! Jackson readTree): objects → maps, arrays → arrays, numbers →
//! FLOAT (deviation: Jackson preserves int/long/double node types),
//! malformed JSON → evaluation error, null receiver → null (as in
//! ParseJson.java). Non-string receivers are a function-not-found
//! error here (Java toString's them first — documented deviation).
//! `getFields(o)` answers OpenRefine issue #2186, which is still
//! open upstream (no canonical implementation exists, so the
//! semantics are designed from the issue's requested behavior): a
//! map yields an array of its keys, an array yields the union of
//! the keys of its map elements (non-map elements ignored), null
//! yields null, an error value propagates, and any other receiver
//! is an evaluation error. Keys are sorted for determinism
//! (Jackson-backed maps would keep insertion order — documented
//! deviation).
//!
//! # Math and operators
//!
//! Arithmetic/comparison operators are rhai-native and work on the
//! FLOAT mapping, including mixed INT/FLOAT operands; INT results
//! convert back to `CellValue::Number`. rhai natively supports
//! string↔number concatenation with `+` (GREL semantics), rendering
//! floats rhai-style (integral floats keep a trailing `.0`, like the
//! JVM). `mod(a, b)` is registered for INT/FLOAT operand combinations
//! (method form `value.mod(2)` works); a zero divisor is an
//! evaluation error. The GREL math functions `abs`, `round`, `floor`,
//! `ceil`, `min`, `max`, `pow`, `sqrt`, `log` (base 10), `ln` and
//! `exp` follow OpenRefine's Java implementations: `floor`/`ceil`/
//! `round` return Java longs (INT), `round` rounds half towards
//! positive infinity like `Math.round`, `min`/`max` are binary and
//! propagate NaN like `Math.min`/`Math.max`, and `log` is base 10
//! (one argument, distinct from rhai's native two-argument `log`).
//! `sqrt` is a convenience — OpenRefine itself has no `sqrt` (its
//! docs recommend `pow(x, 0.5)`). Like `mod`, these functions do not
//! null-propagate but do propagate error receivers; registering them
//! shadows rhai's native functions of the same name and signature,
//! which is intended. Number rendering in `join`/`toString` follows
//! rhai's `Dynamic` display (integral floats render as `30.0`).
//! Further functions follow their canonical Java sources:
//! `sin`/`cos`/`tan`/`asin`/`acos`/`atan`/`atan2`/`sinh`/`cosh`/
//! `tanh`/`degrees`/`radians` (java.lang.Math wrappers; last-ULP
//! libm differences vs Java are possible), `even`/`odd` (round UP to
//! the next even/odd integer, returning a number — not boolean
//! tests), `quotient` (a/b truncated toward zero — deviation per
//! OpenRefine issue #8137; master uses Math.floor), `gcd` (Euclid on doubles),
//! `lcm` (brute-force search with an iteration cap where Java would
//! loop up to max(a,b) times), `fact`/`factn` (factorial with Java
//! intValue() conversion and overflow errors; non-positive steps
//! error where Java stack-overflows), `combin` (Pascal DP with
//! "Range limit exceeded" on overflow and a size cap where Java
//! OOMs), and `multinomial` (Multinomial.java: (sum)!/prod(ni)!
//! computed as a product of binomials — mathematically identical to
//! Java's BigInteger factorial division — with Java's intValue()
//! argument conversion, an error for negative args (Guava's
//! factorial rejects them), and an overflow error when the result
//! exceeds a long; arities 1-3 registered where Java is variadic —
//! documented deviation). `PI` is available as a constant
//! (OpenRefine parser literal).
//!
//! # Clustering functions
//!
//! `fingerprint()`, `ngramFingerprint(n)`, `phonetic(encoding)` and
//! `levenshteinDistance(a, b)` delegate to the clustering engine
//! ([`crate::cluster`]): the first three compute the collision key of
//! the [`crate::cluster::Keyer`] variants, `phonetic` accepts the
//! encoding names `cologne`, `daitch-mokotoff`, `beider-morse` and
//! `metaphone3` (case-insensitive;
//! unknown names are an evaluation error), and `levenshteinDistance`
//! returns the edit distance after OpenRefine's documented
//! preprocessing (trim, punctuation/control removal, whitespace
//! collapsing, lowercasing) as a number. All follow the standard
//! null/error receiver-propagation overloads.
//!
//! # On-error policies for column transforms
//!
//! [`transform_column`] fails fast on the first cell whose expression
//! errors. [`transform_column_with_options`] accepts a
//! [`TransformOptions`] whose [`OnError`] policy mirrors the
//! OpenRefine Transform dialog's "On error" choices: keep the
//! original value, store an error cell with the evaluation message,
//! or store a blank (null) cell. The default ([`OnError::FailFast`])
//! reproduces [`transform_column`]'s behavior exactly, including its
//! error messages. A cell "fails" both when evaluation raises and
//! when the result cannot be stored in a cell (e.g. an array).
//!
//! # Additional string functions
//!
//! Beyond the trim/case/contains/split/substring/replace core,
//! the library includes `chomp`, `lastIndexOf`, `replaceChars`,
//! `diff` (string form; the date form is under "Dates"), `ngram`
//! (word n-grams over whitespace tokens, with NGram.java's quirks:
//! n >= the token count returns the original string, n = 0 yields
//! token-count+1 empty strings, n < 0 errors), `splitByLengths`
//! (one segment per length argument, remainder discarded — see
//! `split_by_lengths_impl` for the char-vs-UTF-16 and arity
//! deviations), `escape` (modes "html", "xml", "csv", "url",
//! "javascript", "urlpath", "urlform", "urlfragment" — the last
//! three are Guava UrlEscapers and exist on escape only, like
//! canonical Unescape.java) and `unescape` (modes "html", "xml",
//! "csv", "url", "javascript"), `normalize` (OpenRefine 3.10+ ASCII
//! folding; the two-argument `normalize(s, form)` form selector is a
//! beyond-parity addition per issue #7430 — see "Deliberate
//! deviations"), `cleanColumnName` (issue #1401 column-name cleaner,
//! delegating to [`crate::transforms::clean_column_name`]),
//! `toNumber`, and the string forms of `get`/`slice`.
//! `smartSplit(s, sep?)` splits on a delimiter (guessed as tab or
//! comma when omitted) honoring double-quoted sections — an
//! approximation of OpenRefine's univocity-based parser (see
//! `smart_split_impl` for the supported subset and deviations).
//! `partition`/`rpartition(s, frag, omit?)` split around the first/
//! last occurrence of a string or regex fragment.
//! `replaceEach(s, searchArray, replaceArrayOrString)` follows
//! OpenRefine's ReplaceEach + commons-lang3 3.22.0
//! `replaceEachRepeatedly` semantics, including the quirk of filling
//! the whole replace array with its last element when it is shorter
//! than the search array, and the 6-pass budget that makes
//! oscillating or self-replacing rules an error (convergence is
//! detected by "no replacement performed", matching Java's
//! reference equality). `parseUri(s)` parses a URI into a map of
//! its components (scheme, host, port, path, query, authority,
//! fragment, query_params), mirroring OpenRefine's ParseUri.java —
//! including its quirk of reading query_params out of the
//! fragment's '?' part rather than the real query; hand-rolled over
//! java.net.URI semantics (see `parse_uri_impl` for the whitelist,
//! decoding and error-convention deviations). `md5(o)`/`sha1(o)` hash the string rendering
//! of the receiver (RustCrypto `md-5`/`sha1` crates), and
//! `encode(s, mode)`/`decode(s, mode)` implement Guava's BaseEncoding
//! modes base16/base32/base32hex/base64/base64url (all padded,
//! including base64url) via the `data-encoding` crate; mode names
//! are matched CASE-SENSITIVELY, exactly like OpenRefine's switch
//! (unlike escape/unescape modes, which OpenRefine itself lowercases
//! — Escape.java calls toLowerCase() — so those remain
//! case-insensitive here deliberately). `unicode(s)` returns one
//! entry per Unicode code point and `unicodeType(s)` the Java
//! `Character.getType` category name per code point — DEVIATION
//! (OpenRefine issue #8076): master iterates UTF-16 code units
//! (Unicode.java's codePointAt loop yields an astral character's
//! code point AND its low-surrogate value); per the issue we
//! iterate code points, so an astral character yields exactly one
//! entry. `splitByCharType(s)` still splits into maximal
//! same-category runs of UTF-16 units (commons-lang
//! `splitByCharacterType`, which keeps a surrogate pair in one
//! run) — both backed by the `unicode-general-category` crate's
//! Unicode tables,
//! `find`/`match` accept regex literals (see "Regex
//! literals"), `zip(a, b, ...)` pairs array elements,
//! `hasField(o, name)` tests map key membership (false for
//! non-maps and null, as in OpenRefine), and `and`/`or`/`not`/`xor`
//! are the booleans/And.java family — first two arguments must be
//! booleans, further arguments coerce via Not.objectToBoolean
//! (true only for the string "true"), and `xor` uses only its
//! first two arguments (OpenRefine quirks, ported faithfully; see
//! the registrations for the arity deviation). `and`/`or` in
//! FUNCTION position short-circuit (DEVIATION per OpenRefine issues
//! #1145/#2121 — master's And/Or are eager): the outcome-deciding
//! side is not evaluated, any arity >= 2 is accepted, and
//! method-position calls (`x.and(y)`) stay eager (rewriter
//! limitation). The GREL `null` literal is rewritten to rhai's `()`
//! (rhai reserves the word `null`). See the
//! registrations in `build_engine` and the helper functions for
//! each function's exact semantics and documented deviations from
//! OpenRefine (which delegates to commons-text, commons-lang,
//! commons-codec, Guava and the JDK).
//!
//! # Null-receiver deviations from OpenRefine
//!
//! The engine-wide convention (see "Null and error propagation"
//! above) returns null for a null receiver. OpenRefine instead
//! raises an error for a null receiver in these functions, so they
//! deviate: `md5`, `sha1`, `smartSplit` (NullPointerException in
//! Java), `encode`, `decode`, `replaceEach`, `split` (both string
//! and regex forms), `replace` (both forms), `datePart`, `inc`,
//! `zip`, `timeSinceUnixEpochToDate`, `diff` (date form), `ngram`
//! (NullPointerException in Java), `splitByCharType` (EvalError in
//! Java) and `and`/`or`/`not`/`xor` and
//! `parseUri` (EvalError in Java). Two more deviations in the
//! other direction: `find` with a null receiver returns an empty
//! array in OpenRefine but null here, and `escape` with a null
//! receiver returns "" in OpenRefine (it substitutes "") but null
//! here. `unicode`, `partition`/`rpartition` and `hasField` return
//! null/false for a null receiver in OpenRefine too, so they match.
//! `type()` also
//! deviates by design: OpenRefine returns "undefined" for null, the
//! Java class name for errors and "java.util.regex.Pattern" for
//! regexes; this engine returns "null", "error" and "regex".
//!
//! # Edge-case audit findings
//!
//! A final audit (null/error receiver propagation, panic review,
//! error messages) found and fixed two parity gaps, both covered by
//! the receiver-propagation tests at the bottom of this file:
//!
//! - `toString(null)` returns the string `"null"`, matching
//!   OpenRefine's ToString (OpenRefine issue #1635). `dynamic_to_text` still renders unit as "" for
//!   `join`/`sort`/`uniques` internals — OpenRefine's null-element
//!   rendering in those is unverified (open finding).
//! - `if(null, a, b)` now takes the else branch via a unit-condition
//!   `grel_if` overload, matching OpenRefine's falsy-null condition.
//!   An error condition still surfaces as an evaluation error
//!   (OpenRefine's exact error-condition semantics unverified; open
//!   finding), and the two-argument `toString` on null errors.
//!
//! The panic review found no user-reachable panics: the engine code
//! contains no `unwrap`/`expect`/`panic`, all string slicing is
//! either bounds-checked (`substring`, `get`, `slice`,
//! `splitByLengths`), derived from `find`/regex match offsets (always
//! char boundaries), or applied to ISO-8601 strings re-validated
//! against the fixed 20-byte ASCII form first (`datePart`, `inc`,
//! `diff`, `toString` date patterns); numeric impls avoid debug-mode
//! overflow panics via i128 arithmetic (`inc`), checked/saturating/
//! wrapping operations (`range`, `mod`, `combin`, `splitByLengths`)
//! and explicit overflow errors (`fact`, `multinomial`, `diff`).
//! Error messages name the offending value, indices or unit, so they
//! are actionable; the weakest messages are rhai's own
//! function-not-found errors for the documented non-propagating
//! functions (e.g. `null.abs()`).
//!
//! # Deliberate deviations from OpenRefine master
//!
//! Tracked per issue so the parity map stays honest about intent vs
//! drift (owner policy: beyond-parity improvements are in scope by
//! design, including on the function surface). Every bullet cites the
//! issue number (or the master source where no issue exists), master's
//! behavior, and ours. Master behavior verified against the canonical
//! Java sources on master:
//!
//! - `quotient` truncates a/b toward zero; master's Quotient.java
//!   uses `Math.floor` (rounds toward negative infinity, so
//!   quotient(-7, 2) = -4 there). Per OpenRefine issue #8137.
//! - `unicode`/`unicodeType` iterate Unicode code points (one entry
//!   per character); master's Unicode.java/UnicodeType.java iterate
//!   UTF-16 code units (an astral character yields its code point
//!   AND its low-surrogate value). Per issue #8076.
//!   `splitByCharType` still segments by UTF-16 units
//!   (commons-lang), unchanged.
//! - `and`/`or` short-circuit in function position (the
//!   outcome-deciding side is not evaluated) and accept arity two or
//!   more; master's And.java/Or.java are eager plain functions capped
//!   by our registered overloads at three. Per issues #1145/#2121.
//!   Method-position calls (`x.and(y)`) stay eager (rewriter limitation).
//! - `any(array)`/`all(array)` do not exist in master at all; added
//!   per issue #7636 (Python-style: any([]) = false, all([]) = true,
//!   elements coerced via Not.objectToBoolean, null receiver ->
//!   null).
//! - `normalize(s, form)` accepts a second argument selecting the
//!   Unicode normalization form (nfc/nfd/nfkc/nfkd, case-insensitive,
//!   raw — no diacritics filter); master's Normalize.java accepts
//!   exactly one argument. Per issue #7430. Backed by the
//!   `unicode-normalization` crate.
//! - The GREL `null` literal is rewritten to rhai's `()`; master's
//!   Parser.java maps the identifier `null` to a null LiteralExpr,
//!   while rhai reserves the word and cannot parse it (parity gap
//!   closure; no upstream issue).
//! - Binding shape: master's `cells`/`row.cells` are a CellTuple
//!   (column name -> WrappedCell object with `.value`/`.recon`/
//!   `.errorMessage` fields) and `cell` is a WrappedCell; this
//!   engine's `cells`/`row.cells` map column names to the mapped
//!   VALUES directly and `cell` is a map with `recon`/`value`/
//!   `errorMessage` keys (documented design).
//!   Consequences: `cells["col"].value` on a NON-blank cell errors
//!   here (`.value` on a plain scalar has no getter) where master
//!   returns the value — issue #1036 family; `cells["col"].recon`
//!   is unavailable here. The cell-object binding (WrappedCell-shaped
//!   maps) is queued as a parity candidate.
//! - `cells["col"].value` on a blank or missing column yields null
//!   (get$value unit getter), matching master's CellTuple +
//!   FieldAccessorExpr null propagation (issue #1036). Per owner
//!   ruling, no identity get$value is registered on scalars (that
//!   would make `"literal".value` return the literal where master's
//!   FieldAccessorExpr returns null for non-HasFields targets).
//! - `cell` binding presence: master's ExpressionUtils.bind REMOVES
//!   the `cell` (and `value`) bindings for a blank cell, and an
//!   unbound variable evaluates to null (VariableExpr returns
//!   bindings.get); we bind the `cell` map whenever the row has the
//!   cell, with `value` null for blank cells — the same net result
//!   for `.value` access.
//! - `row.record` exposes master's WrappedRecord fields (see
//!   "Record access"); per issue #3577, with the documented `cells`
//!   shape deviation (values directly instead of WrappedCell lists).
//!   Record grouping now matches master's RecordModel range grouping
//!   (grid.rs RecordModel parity rewrite: new record at row 0, at
//!   non-blank key cells, at fully-blank rows, and before any
//!   non-blank key row; single-column grids yield one record per
//!   row); the remaining grid.rs deviations (keyed column groups,
//!   dependency-based getRecordOfRow membership) are documented
//!   there.
//! - Index brackets `expr[idx]` are rewritten to `.grel_index(idx)`
//!   method calls (see rewrite_range) so GREL indexing semantics
//!   apply to every receiver type: arrays yield the element, strings
//!   a one-character string, maps the value for the key (missing ->
//!   null); every other receiver — in particular INT — is an
//!   evaluation error. This intercepts rhai's CORE bit-field indexing
//!   on INT (`1[0]` -> true), which the core evaluator applies before
//!   function resolution and which register_indexer refuses for INT
//!   (verified against rhai 1.27.0 eval/indexing.rs); GREL has no
//!   bit-field semantics (main-session ruling). Deviations from rhai
//!   native indexing, all in the stricter direction (no upstream
//!   issue): negative indices are an error (rhai counts from the
//!   end); string indexing yields a one-character string (rhai
//!   yields a char); range indices (`a[1..3]`) and index assignment
//!   (`a[0] = v`) rewrite to method calls and error (rhai native
//!   supports both); a `[` after the `in` keyword stays an array
//!   literal.
//! - `rowAt(i)` does not exist in master at all (issue #200, open
//!   since 2010; the issue's suggested `rows[rowIndex-1]` binding was
//!   never implemented upstream); provided as a beyond-parity, read-only
//!   cross-row access. `rowAt(i)` returns the same
//!   map as the `row` binding for an arbitrary 0-based row index
//!   (value-mapped `cells`, migrating with the queued cell-object
//!   binding candidate). Out-of-range indices yield null — chained
//!   DOT access off it propagates null via the row-map unit getters,
//!   while bracket indexing off a null intermediate still errors
//!   (via the grel_index null-receiver overload; consistent with the
//!   rest of the engine);
//!   negative indices are an evaluation error. Performance: the
//!   engine captures one `Arc<Grid>` clone per engine build, and only
//!   when the rewritten expression references `rowAt`, so per-row
//!   `eval` loops (fetch-url planning calls `eval` once per row) do
//!   not clone the grid for expressions that never call it; a per-row
//!   loop whose expression DOES call `rowAt` would clone per call (no
//!   such flow exists today). The new unit getters also make dot
//!   access on null for these seven key names yield null engine-wide
//!   — toward master's null
//!   propagation.
//! - `reduce(a, v, acc, init, e)` does not exist in master at all
//!   (issue #7565, open; the master controls directory has no
//!   Reduce); added as a beyond-parity fold control — semantics
//!   designed here: init once, per-element expression assigned back
//!   to the accumulator, empty array -> init, null array -> null,
//!   non-array -> error. Method-position calls are not rewritten.
//! - Scientific/exponential number literals (`1e5`, `1.5e-3`, `1E5`,
//!   `1e+5`): master's Scanner has no exponent support (issue #6384,
//!   open); we support them via rhai's native float literals — the
//!   rewriter's number and identifier scans reassemble exponent
//!   literals verbatim, so rhai parses them natively as FLOAT.
//! - `join(a, sep, format)` accepts an optional third argument that
//!   formats each element as toString's second argument does; master's
//!   Join.java accepts exactly two arguments (issue #4962, open).
//!   Every element must be a date or number when a format is given
//!   (the same restriction as toString's two-argument form, which
//!   master's ToString.java also enforces). The number format subset
//!   was extended with `0`/`-` flags and field width (e.g. `%02d`,
//!   `%-5d`, `%08.2f`; width capped at 1000) so the issue's example
//!   works — this extension applies to toString's two-argument form
//!   as well (shared parser).
//! - Syntax-error surface (issues #2507/#169, both open upstream):
//!   master's lazy parser silently accepts malformed expressions —
//!   trailing garbage after a complete expression is ignored (#169),
//!   mis-indexed arrays evaluate to null, unbound variables yield
//!   `[null]`, empty indexes yield null (#2507). Our rhai-hosted engine
//!   parses eagerly and completely, so all of those ALREADY error
//!   (pinned by the syntax_error_surface_issues_2507_169 test) —
//!   stricter than master, matching the issues' expected behavior.
//!   Remaining differences: error message texts are rhai's
//!   ("Syntax error: ...", position-annotated) rather than master's
//!   parser messages, and mis-typed indexes (`1['a']`,
//!   `[1['a','b','c']]`, `1[]`) error at EVALUATION (function
//!   resolution on the rewritten `.grel_index(...)` call) rather
//!   than at parse time. Index brackets are rewritten to
//!   `.grel_index(idx)` method calls (see rewrite_range), so `1[0]`
//!   raises an evaluation error ("non-indexable receiver") instead
//!   of hitting rhai's CORE bit-field indexing on INT — which the
//!   core evaluator applies before function resolution and which
//!   register_indexer refuses for INT (panics; verified against
//!   rhai 1.27.0 eval/indexing.rs). GREL has no bit-field semantics.
//!
//! # Deferred GREL features
//!
//! `cross()`; `facetCount` (needs the `project` binding — master's
//! FacetCount.call reads `bindings.get("project")` and uses column
//! precomputes plus the browsing Engine; our GREL scope has no project
//! object); `now()` (needs a host-provided clock — see Dates);
//! GREL date units
//! milliseconds/nanoseconds (second-precision date type); date
//! parsing with explicit format strings (day-first ordering is
//! supported via `toDate(s, false)` — see Dates);
//! string functions `detectLanguage`,
//! `reinterpret` (needs the project-metadata binding for the
//! 2-arg form plus JVM charset tables for the encoding
//! conversion);
//! the full commons-text HTML 4 entity-mapping table on escape;
//! univocity's exact edge-case behavior in `smartSplit` (per-column
//! length limit, characters after closing quotes); the full
//! java.time/String.format pattern languages in two-argument
//! `toString`; the HTML/XML function families (`parseHtml` and
//! `innerHtml` need a jsoup-equivalent lenient HTML5 parser — no
//! maintained Rust crate matches jsoup's error recovery; the XML
//! family — `parseXml`, `select`, `xmlAttr`, `xmlText`, `innerXml`,
//! `ownText`, `wholeText`, `parent`, `scriptText` — needs an XML
//! node type that can live in a rhai `Dynamic`: roxmltree nodes
//! borrow their document, so an `Rc<Document>` + node-id wrapper
//! would be required, plus an XPath engine for `select`, which
//! roxmltree does not provide); `randomNumber` (both arities;
//! OpenRefine uses ThreadLocalRandom — non-deterministic, and wasm
//! has no entropy source without host JS interop, while a
//! fixed-seed PRNG would deviate by being deterministic; deferred
//! like `now()`, which needs a host-provided clock); arities of
//! `xor`/`splitByLengths`/`ngram`/`multinomial` beyond
//! the registered ones (OpenRefine is variadic; function-position
//! `and`/`or` now accept any arity >= 2 via the short-circuit
//! rewriter); recon features and
//! judgment metadata on `cell.recon.*` (not modeled in recon.rs
//! yet); and lazy `if` semantics.
//!
//! # Resource limits (guards against untrusted expressions)
//!
//! Expressions are untrusted input, so the engine is bounded:
//!
//! - rhai limits are set in `build_engine`: at most 1,000,000
//!   operations per evaluation, 1 MiB per string, 100,000 array
//!   entries, 10,000 map entries, 64 call levels and expression
//!   depths of 64 (32 inside functions). Exceeding any limit is an
//!   evaluation error, surfaced as [`RefineError::Expression`].
//! - `forRange` refuses ranges yielding more than 100,000 items
//!   before allocating (matching the array-size limit).
//! - The control rewriter (`rw_ctrl`) rejects expressions
//!   over 10,000 chars or with control nesting deeper than 64
//!   levels, so recursive rewriting cannot overflow the stack.
//! - `lcm` caps its brute-force search at 1,000,000 iterations,
//!   `fact`/`factn` cap the factor count at 100,000, and `combin`
//!   caps the Pascal table at 1,000,000 cells — where OpenRefine
//!   would hang, stack-overflow or OOM, this engine returns an
//!   evaluation error instead (documented deviations).
//! - Regex literals are compiled with the `regex` crate, which
//!   matches via finite automata in linear time, so adversarial
//!   patterns cannot cause catastrophic backtracking (ReDoS);
//!   pattern size is additionally bounded by the expression size
//!   cap above.
//! - `rowAt` bounds-checks its index (negative -> evaluation error,
//!   out-of-range -> null) before any grid access; the captured grid
//!   clone happens at most once per engine build and only for
//!   expressions that reference `rowAt`.

use crate::data_extend::CellExtData;
use crate::error::RefineError;
use crate::grid::{Grid, Record};
use crate::join::CrossLookupRegistry;
use crate::recon::{Recon, ReconCandidate};
use crate::row::Row;
use crate::value::CellValue;
use rhai::{Array, Dynamic, Engine, Map, Scope, AST, FLOAT, INT};
use unicode_general_category::{get_general_category, GeneralCategory};

/// A date cell value exposed to expressions, keeping its type identity
/// (see the module docs for why this is not a plain string).
#[derive(Clone, Debug)]
struct GrelDate(String);

/// An error cell value exposed to expressions, keeping its type
/// identity so `isError()` and `type()` can recognize it.
#[derive(Clone, Debug)]
struct GrelError(String);

/// A GREL regex literal (`/pattern/` or `/pattern/i`) exposed to
/// expressions, keeping its type identity so the functions that
/// accept regexes (match/find/split/replace/partition/rpartition)
/// can be overloaded on it — mirroring how OpenRefine passes
/// java.util.regex.Pattern values around.
#[derive(Clone, Debug)]
struct GrelRegex {
    /// The pattern source as written between the slashes.
    source: String,
    /// The trailing `i` flag of the literal.
    case_insensitive: bool,
    /// The compiled pattern (validated when the literal is
    /// evaluated; OpenRefine compiles at parse time — the same error
    /// class surfaces either way, as RefineError::Expression).
    compiled: regex::Regex,
}

/// What happens when a transform expression fails on a cell,
/// mirroring the "On error" choices of OpenRefine's Transform...
/// dialog (which the common-transforms menu also uses with
/// "keep original").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnError {
    /// Abort the whole transformation with the evaluation error.
    ///
    /// This is the default and reproduces [`transform_column`]'s
    /// historical behavior exactly, including its error messages.
    #[default]
    FailFast,
    /// Keep the cell's original value.
    KeepOriginal,
    /// Store an error cell holding the evaluation message.
    StoreError,
    /// Store a blank (null) cell.
    StoreBlank,
}

/// Options for [`transform_column_with_options`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransformOptions {
    /// What to do when the expression fails on a cell. Defaults to
    /// [`OnError::FailFast`], which reproduces [`transform_column`]'s
    /// behavior exactly.
    pub on_error: OnError,
}

/// Maximum number of items `forRange` will generate (matches the
/// engine's array-size limit).
const MAX_RANGE_ITEMS: INT = 100_000;
/// Maximum expression size, in chars, accepted by the control
/// rewriter.
const MAX_EXPR_CHARS: usize = 10_000;
/// Maximum nesting depth of controls rewritten by
/// [`rw_ctrl`].
const MAX_CONTROL_DEPTH: usize = 64;

/// Evaluates one GREL expression in the context of the cell at
/// (`row`, `col`) of `grid`, returning the resulting cell value.
///
/// Bounds-checked: out-of-range `row`/`col` yield
/// [`RefineError::RowIndexOutOfBounds`] /
/// [`RefineError::ColumnIndexOutOfBounds`]. Parse and evaluation
/// failures yield [`RefineError::Expression`]. Results that cannot be
/// stored in a cell (arrays, maps) also yield
/// [`RefineError::Expression`].
pub fn eval(expr: &str, grid: &Grid, row: usize, col: usize) -> Result<CellValue, RefineError> {
    eval_inner(expr, grid, row, col, None)
}

/// Evaluates one GREL expression with a caller-supplied
/// [`CrossLookupRegistry`] so `cross(val, proj, col)` can query other
/// registered projects using [`crate::join::CrossLookupIndex`].
pub fn eval_with_cross(
    expr: &str,
    grid: &Grid,
    row: usize,
    col: usize,
    reg: &CrossLookupRegistry,
) -> Result<CellValue, RefineError> {
    eval_inner(expr, grid, row, col, Some(reg))
}

fn eval_inner(
    expr: &str,
    grid: &Grid,
    row: usize,
    col: usize,
    cross_reg: Option<&CrossLookupRegistry>,
) -> Result<CellValue, RefineError> {
    let rewritten = rw_ctrl(expr)?;
    let needs = analyze_scope_needs(&rewritten);
    let (records, row_record_indices) = if needs.needs_records() {
        (grid.records(), grid.row_record_indices())
    } else {
        (Vec::new(), Vec::new())
    };
    let capture = if needs.needs_row_at { Some(grid) } else { None };
    let active_reg = if needs.needs_cross { cross_reg } else { None };
    let self_grid = if needs.needs_cross { Some(grid) } else { None };
    let engine = build_engine(
        capture,
        &records,
        &row_record_indices,
        needs.needs_record,
        active_reg,
        self_grid,
    );
    let mut scope = build_scope_with_records(
        grid,
        row,
        col,
        &records,
        &row_record_indices,
        needs.needs_record,
    )?;
    eval_rewritten(&engine, &mut scope, &rewritten)
}

/// Static summary of which scope bindings and grid captures a rewritten
/// expression may reference. Skipping unused bindings avoids allocating
/// per-row `Map`/`Array` structures and record metadata for simple
/// expressions such as `value.trim()`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ScopeNeeds {
    needs_value: bool,
    needs_cell: bool,
    needs_row_index: bool,
    needs_column_name: bool,
    needs_pi: bool,
    needs_row: bool,
    needs_cells: bool,
    needs_row_at: bool,
    needs_record: bool,
    needs_cross: bool,
}

impl ScopeNeeds {
    /// Whether the expression may read the record model (`row.record`,
    /// `row.recordIndex`, or `rowAt(i).record`).
    fn needs_records(self) -> bool {
        self.needs_row || self.needs_row_at || self.needs_record
    }
}

/// Scans a rewritten expression for references to top-level scope
/// bindings, `rowAt`, `record`, and `cross`, skipping double-quoted
/// string literals and dot-accessed property names (e.g. `obj.value`
/// or `cells["row"]`). `record` and `cross` are matched both top-level
/// and after `.` so `row.record.cells`, `rowAt(i).record`, and
/// `value.cross(...)` are detected while `row.recordIndex` leaves
/// `needs_record` false.
///
/// Backtick strings are intentionally not skipped so identifiers inside
/// Rhai `${...}` interpolations are still discovered. False positives
/// (such as shadowed locals or comments) are harmless — they only
/// populate an unused binding.
fn analyze_scope_needs(rewritten: &str) -> ScopeNeeds {
    let mut needs = ScopeNeeds::default();
    let bytes = rewritten.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut after_dot = false;

    while i < len {
        let b = bytes[i];
        if b == b'"' {
            // Skip double-quoted string literal (honoring backslash escapes).
            i += 1;
            while i < len {
                let c = bytes[i];
                i += 1;
                if c == b'\\' && i < len {
                    i += 1;
                } else if c == b'"' {
                    break;
                }
            }
            after_dot = false;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &bytes[start..i];
            match ident {
                b"record" => needs.needs_record = true,
                b"cross" => needs.needs_cross = true,
                _ => {}
            }
            // Dot-accessed property names (e.g. `cell.value`, `obj.row`)
            // are not top-level scope variable references.
            if !after_dot {
                match ident {
                    b"value" => needs.needs_value = true,
                    b"cell" => needs.needs_cell = true,
                    b"rowIndex" => needs.needs_row_index = true,
                    b"columnName" => needs.needs_column_name = true,
                    b"PI" => needs.needs_pi = true,
                    b"row" => needs.needs_row = true,
                    b"cells" => needs.needs_cells = true,
                    b"rowAt" => needs.needs_row_at = true,
                    _ => {}
                }
            }
            after_dot = false;
            continue;
        }
        if b == b'.' {
            // Range operators (`..` / `..=`) do not introduce a property access.
            if i + 1 < len && bytes[i + 1] == b'.' {
                i += 2;
                after_dot = false;
                continue;
            }
            after_dot = true;
            i += 1;
            continue;
        }
        if !b.is_ascii_whitespace() {
            after_dot = false;
        }
        i += 1;
    }

    needs
}

/// Rewrites GREL controls and validates expression syntax by compiling
/// the Rhai AST only — without constructing the full function registry,
/// touching a grid, or evaluating any rows.
pub fn validate_syntax(expr: &str) -> Result<(), RefineError> {
    if parse_fast_expr(expr).is_some() {
        return Ok(());
    }
    let rewritten = rw_ctrl(expr)?;
    let mut engine = Engine::new();
    // Lazy 3-arg `if(...)` expands to a block-scoped `let` + `if`/`else`
    // (~9–10 parser depth units per level); MAX_CONTROL_DEPTH (64) still
    // rejects deeply nested controls before compilation.
    engine.set_max_expr_depths(128, 32);
    engine
        .compile(&rewritten)
        .map(|_| ())
        .map_err(|e| RefineError::Expression(e.to_string()))
}

/// Evaluates `expr` for every row of `grid` in the context of column
/// `col`, returning the new cell values (the grid itself is not
/// modified).
///
/// **On-error policy: fail fast** ([`OnError::FailFast`]). The first
/// row whose evaluation fails aborts the whole transformation with
/// [`RefineError::Expression`] (the message names the row). Use
/// [`transform_column_with_options`] to choose OpenRefine's other
/// on-error behaviors (keep original value / store error / store
/// blank).
pub fn transform_column(
    grid: &Grid,
    col: usize,
    expr: &str,
) -> Result<Vec<CellValue>, RefineError> {
    transform_column_with_options(grid, col, expr, &TransformOptions::default())
}

/// Like [`transform_column`], but with a choice of what happens when
/// the expression fails on a cell (see [`OnError`]).
///
/// A cell "fails" both when evaluation raises an error and when the
/// result cannot be stored in a cell (e.g. an array). Bounds errors
/// (bad column, bad row) always abort regardless of policy. With
/// [`OnError::StoreError`] the stored message is the raw evaluation
/// error, without the row prefix that fail-fast adds.
pub fn transform_column_with_options(
    grid: &Grid,
    col: usize,
    expr: &str,
    options: &TransformOptions,
) -> Result<Vec<CellValue>, RefineError> {
    preview_col_inner(grid, col, expr, options, grid.len(), None)
}

/// Like [`transform_column_with_options`], with a caller-supplied
/// [`CrossLookupRegistry`] so `cross(val, proj, col)` can query other
/// registered projects with cached lookup indices.
pub fn transform_column_with_cross(
    grid: &Grid,
    col: usize,
    expr: &str,
    options: &TransformOptions,
    reg: &CrossLookupRegistry,
) -> Result<Vec<CellValue>, RefineError> {
    preview_col_inner(grid, col, expr, options, grid.len(), Some(reg))
}

/// Like [`transform_column_with_options`], but returns only the
/// `(row_idx, new_value)` pairs where the evaluated value differs from
/// the existing cell value (`new_value != old_value`).
///
/// For canonical `FastExpr` forms, unchanged cells are detected
/// directly on borrowed cell values and skipped with zero allocation
/// (and `"value"` returns `Ok(Vec::new())` in O(1)). Bounds errors and
/// invalid control syntax are still reported up front.
pub fn transform_column_diff_with_options(
    grid: &Grid,
    col: usize,
    expr: &str,
    options: &TransformOptions,
) -> Result<Vec<(usize, CellValue)>, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    if let Some(fast) = resolve_fast_expr(expr, grid) {
        if matches!(fast, ResolvedFastExpr::Value) || grid.is_empty() {
            return Ok(Vec::new());
        }
        let changes = match fast {
            ResolvedFastExpr::Value => Vec::new(),
            ResolvedFastExpr::Trim => {
                fast_diff_scan(grid, col, width, expr, options.on_error, |_, cur| {
                    Ok(diff_trim(cur))
                })?
            }
            ResolvedFastExpr::ToLowercase => {
                fast_diff_scan(grid, col, width, expr, options.on_error, |_, cur| {
                    Ok(diff_lower(cur))
                })?
            }
            ResolvedFastExpr::ToUppercase => {
                fast_diff_scan(grid, col, width, expr, options.on_error, |_, cur| {
                    Ok(diff_upper(cur))
                })?
            }
            ResolvedFastExpr::TrimLowercase => {
                fast_diff_scan(grid, col, width, expr, options.on_error, |_, cur| {
                    Ok(diff_trim_lower(cur))
                })?
            }
            ResolvedFastExpr::TrimUppercase => {
                fast_diff_scan(grid, col, width, expr, options.on_error, |_, cur| {
                    Ok(diff_trim_upper(cur))
                })?
            }
            ResolvedFastExpr::IfBlank(literal) => {
                fast_diff_scan(grid, col, width, expr, options.on_error, |_, cur| {
                    Ok(diff_if_blank(cur, literal))
                })?
            }
            ResolvedFastExpr::IsBlank => {
                fast_diff_scan(grid, col, width, expr, options.on_error, |_, cur| {
                    Ok(diff_is_blank(cur))
                })?
            }
            ResolvedFastExpr::CellsGet(target_col) => {
                fast_diff_scan(grid, col, width, expr, options.on_error, |row_ref, cur| {
                    diff_cells_get(row_ref, cur, target_col, width)
                })?
            }
            ResolvedFastExpr::CellsGetValue(target_col) => {
                fast_diff_scan(grid, col, width, expr, options.on_error, |row_ref, cur| {
                    diff_cells_get_val(row_ref, cur, target_col, width)
                })?
            }
            ResolvedFastExpr::If(cond, then_br, else_br) => {
                fast_diff_scan(grid, col, width, expr, options.on_error, |_, cur| {
                    Ok(diff_fast_if(cond, then_br, else_br, cur))
                })?
            }
        };
        return Ok(changes);
    }
    let rewritten = rw_ctrl(expr)?;
    if grid.is_empty() {
        return Ok(Vec::new());
    }

    let needs = analyze_scope_needs(&rewritten);
    let (records, row_record_indices) = if needs.needs_records() {
        (grid.records(), grid.row_record_indices())
    } else {
        (Vec::new(), Vec::new())
    };
    let capture = if needs.needs_row_at { Some(grid) } else { None };
    let self_grid = if needs.needs_cross { Some(grid) } else { None };
    let engine = build_engine(
        capture,
        &records,
        &row_record_indices,
        needs.needs_record,
        None,
        self_grid,
    );
    let ast = match engine.compile(&rewritten) {
        Ok(ast) => ast,
        Err(e) => {
            let msg = e.to_string();
            let mut changes = Vec::new();
            for (row, row_ref) in grid.rows().iter().enumerate() {
                let value = apply_cell_failure(
                    grid,
                    row,
                    col,
                    options.on_error,
                    CellFailure::Eval(msg.clone()),
                )?;
                let current = row_ref
                    .get(col)
                    .map(|c| c.value())
                    .unwrap_or(&CellValue::Null);
                if &value != current {
                    changes.push((row, value));
                }
            }
            return Ok(changes);
        }
    };
    let column_name_val = if needs.needs_column_name {
        Some(Dynamic::from(grid.column_model().name(col)?.to_string()))
    } else {
        None
    };

    let mut scope = Scope::new();
    let mut changes = Vec::new();
    for (row, row_ref) in grid.rows().iter().enumerate() {
        populate_scope(
            &mut scope,
            grid,
            row,
            col,
            &records,
            &row_record_indices,
            needs,
            column_name_val.as_ref(),
        )?;
        let value = match eval_cell_ast(&engine, &mut scope, &ast) {
            Ok(value) => value,
            Err(failure) => apply_cell_failure(grid, row, col, options.on_error, failure)?,
        };
        let current = row_ref
            .get(col)
            .map(|c| c.value())
            .unwrap_or(&CellValue::Null);
        if &value != current {
            changes.push((row, value));
        }
    }
    Ok(changes)
}

/// Compiles `expr` once and evaluates only rows `0..grid.len().min(limit)`
/// of column `col`, keeping the full grid context for `cells`, `row`,
/// and `rowAt` (and the record model when referenced).
///
/// The on-error policy matches [`transform_column_with_options`],
/// including compile errors: under [`OnError::FailFast`] the first
/// evaluated row reports the parse error, while
/// [`OnError::KeepOriginal`], [`OnError::StoreError`], and
/// [`OnError::StoreBlank`] degrade per row. If `limit == 0` or the
/// grid is empty, control rewriting still runs and `Ok(Vec::new())` is
/// returned without evaluating any rows.
pub fn preview_column_with_options(
    grid: &Grid,
    col: usize,
    expr: &str,
    options: &TransformOptions,
    limit: usize,
) -> Result<Vec<CellValue>, RefineError> {
    preview_col_inner(grid, col, expr, options, limit, None)
}

fn preview_col_inner(
    grid: &Grid,
    col: usize,
    expr: &str,
    options: &TransformOptions,
    limit: usize,
    cross_reg: Option<&CrossLookupRegistry>,
) -> Result<Vec<CellValue>, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    let count = grid.len().min(limit);
    if let Some(fast) = resolve_fast_expr(expr, grid) {
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut fallback: Option<CompiledRhaiTransform> = None;
        let mut values = Vec::with_capacity(count);
        for (row, row_ref) in grid.rows()[..count].iter().enumerate() {
            let value = match eval_fast_cell(fast, row_ref, col, width)? {
                Some(value) => value,
                None => eval_with_fallback(
                    &mut fallback,
                    expr,
                    grid,
                    row,
                    col,
                    options.on_error,
                )?,
            };
            values.push(value);
        }
        return Ok(values);
    }
    let rewritten = rw_ctrl(expr)?;
    if count == 0 {
        return Ok(Vec::new());
    }

    let needs = analyze_scope_needs(&rewritten);
    // The record model is O(rows); compute it once only when `row`,
    // `record`, or `rowAt` may actually read it.
    let (records, row_record_indices) = if needs.needs_records() {
        (grid.records(), grid.row_record_indices())
    } else {
        (Vec::new(), Vec::new())
    };
    let capture = if needs.needs_row_at { Some(grid) } else { None };
    let active_reg = if needs.needs_cross { cross_reg } else { None };
    let self_grid = if needs.needs_cross { Some(grid) } else { None };
    let engine = build_engine(
        capture,
        &records,
        &row_record_indices,
        needs.needs_record,
        active_reg,
        self_grid,
    );
    let ast = match engine.compile(&rewritten) {
        Ok(ast) => ast,
        Err(e) => {
            let msg = e.to_string();
            let mut values = Vec::with_capacity(count);
            for row in 0..count {
                values.push(apply_cell_failure(
                    grid,
                    row,
                    col,
                    options.on_error,
                    CellFailure::Eval(msg.clone()),
                )?);
            }
            return Ok(values);
        }
    };
    let column_name_val = if needs.needs_column_name {
        Some(Dynamic::from(grid.column_model().name(col)?.to_string()))
    } else {
        None
    };

    let mut scope = Scope::new();
    let mut values = Vec::with_capacity(count);
    for row in 0..count {
        populate_scope(
            &mut scope,
            grid,
            row,
            col,
            &records,
            &row_record_indices,
            needs,
            column_name_val.as_ref(),
        )?;
        match eval_cell_ast(&engine, &mut scope, &ast) {
            Ok(value) => values.push(value),
            Err(failure) => {
                values.push(apply_cell_failure(grid, row, col, options.on_error, failure)?);
            }
        }
    }
    Ok(values)
}

/// Evaluates a GREL expression on only the given rows of `col`,
/// returning one `(row, value)` pair per row, in the order given.
///
/// This is the row-subset counterpart of
/// [`transform_column_with_options`], used by facet-driven mass edits
/// ([`crate::transforms::transform_matching_rows`]): like
/// OpenRefine's facet-filtered transforms, rows outside the subset
/// are never evaluated, so an expression that fails on a
/// non-matching row does not abort a fail-fast transform. The
/// on-error policy applies to the evaluated rows exactly as in
/// [`transform_column_with_options`]; the expression rewriting,
/// compiled AST, engine, scope buffer, and (when needed) record model
/// are computed once and shared across the subset, and record-mode
/// scope (`row.record…`) works unchanged (record scope is
/// mode-independent in this engine).
///
/// Row indices are validated up front, so an out-of-range index
/// fails before any evaluation. `rows` should hold distinct indices;
/// the facet-selection callers produce them in grid order.
pub fn transform_rows_with_options(
    grid: &Grid,
    rows: &[usize],
    col: usize,
    expr: &str,
    options: &TransformOptions,
) -> Result<Vec<(usize, CellValue)>, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    for &row in rows {
        if row >= grid.len() {
            return Err(RefineError::RowIndexOutOfBounds {
                index: row,
                len: grid.len(),
            });
        }
    }
    if let Some(fast) = resolve_fast_expr(expr, grid) {
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let mut fallback: Option<CompiledRhaiTransform> = None;
        let mut values = Vec::with_capacity(rows.len());
        for &row in rows {
            let value = match eval_fast_cell(fast, grid.row(row)?, col, width)? {
                Some(value) => value,
                None => eval_with_fallback(
                    &mut fallback,
                    expr,
                    grid,
                    row,
                    col,
                    options.on_error,
                )?,
            };
            values.push((row, value));
        }
        return Ok(values);
    }
    let rewritten = rw_ctrl(expr)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let needs = analyze_scope_needs(&rewritten);
    // Same sharing as preview_column_with_options: compute the record
    // model once only when `row` or `rowAt` may read it.
    let (records, row_record_indices) = if needs.needs_records() {
        (grid.records(), grid.row_record_indices())
    } else {
        (Vec::new(), Vec::new())
    };
    let capture = if needs.needs_row_at { Some(grid) } else { None };
    let self_grid = if needs.needs_cross { Some(grid) } else { None };
    let engine = build_engine(
        capture,
        &records,
        &row_record_indices,
        needs.needs_record,
        None,
        self_grid,
    );
    let ast = match engine.compile(&rewritten) {
        Ok(ast) => ast,
        Err(e) => {
            let msg = e.to_string();
            let mut values = Vec::with_capacity(rows.len());
            for &row in rows {
                let value = apply_cell_failure(
                    grid,
                    row,
                    col,
                    options.on_error,
                    CellFailure::Eval(msg.clone()),
                )?;
                values.push((row, value));
            }
            return Ok(values);
        }
    };
    let column_name_val = if needs.needs_column_name {
        Some(Dynamic::from(grid.column_model().name(col)?.to_string()))
    } else {
        None
    };

    let mut scope = Scope::new();
    let mut values = Vec::with_capacity(rows.len());
    for &row in rows {
        populate_scope(
            &mut scope,
            grid,
            row,
            col,
            &records,
            &row_record_indices,
            needs,
            column_name_val.as_ref(),
        )?;
        match eval_cell_ast(&engine, &mut scope, &ast) {
            Ok(value) => values.push((row, value)),
            Err(failure) => {
                let value = apply_cell_failure(grid, row, col, options.on_error, failure)?;
                values.push((row, value));
            }
        }
    }
    Ok(values)
}

/// Comparison operator supported by [`FastCond`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FastCmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Pure-Rust condition supported by the zero-VM `if(cond, then, else)` path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FastCond<'a> {
    IsBlank,
    IsNonBlank,
    EqStr(&'a str),
    NeStr(&'a str),
    LenCmp(FastCmp, i64),
    /// Numeric literal stored via `f64::to_bits` so `FastCond` keeps `Eq`.
    NumCmp(FastCmp, u64),
    Bool(bool),
    Null,
}

/// Pure-Rust branch expression supported by the zero-VM `if(cond, then, else)` path.
/// Only the taken branch is evaluated, preserving exact lazy short-circuiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FastBranch<'a> {
    Value,
    Str(&'a str),
    Bool(bool),
    Null,
    Int(i64),
    Trim,
    ToLowercase,
    ToUppercase,
    TrimLowercase,
    TrimUppercase,
    IsBlank,
    IsNonBlank,
    Length,
    Substring(i64, Option<i64>),
}

/// Canonical spreadsheet expressions that can bypass Rhai AST
/// compilation, `Scope` construction, and VM interpretation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FastExpr<'a> {
    Value,
    Trim,
    ToLowercase,
    ToUppercase,
    TrimLowercase,
    TrimUppercase,
    IfBlank(&'a str),
    IsBlank,
    CellsGet(&'a str),
    CellsGetValue(&'a str),
    If(FastCond<'a>, FastBranch<'a>, FastBranch<'a>),
}

/// A [`FastExpr`] with column names already resolved against the
/// grid's column model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResolvedFastExpr<'a> {
    Value,
    Trim,
    ToLowercase,
    ToUppercase,
    TrimLowercase,
    TrimUppercase,
    IfBlank(&'a str),
    IsBlank,
    CellsGet(usize),
    CellsGetValue(usize),
    If(FastCond<'a>, FastBranch<'a>, FastBranch<'a>),
}

/// Parses a leading unescaped single- or double-quoted string literal
/// (rejecting backslashes and ASCII control characters `< 0x20`),
/// returning `(contents, remaining)`.
fn parse_simple_quoted(s: &str) -> Option<(&str, &str)> {
    let quote = match s.as_bytes().first()? {
        b'"' => '"',
        b'\'' => '\'',
        _ => return None,
    };
    let after_open = &s[1..];
    let close = after_open.find(quote)?;
    let inner = &after_open[..close];
    if inner.bytes().any(|b| b == b'\\' || b < 0x20) {
        return None;
    }
    Some((inner, &after_open[close + 1..]))
}

/// Splits an argument list into exactly 3 non-empty top-level comma-separated
/// slices, tracking balanced parentheses and simple quoted literals (rejecting
/// backslashes and ASCII control chars inside quotes).
fn split_three_args(s: &str) -> Option<(&str, &str, &str)> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut commas = [0usize; 2];
    let mut cnt = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if b == b'\\' || b < 0x20 {
                return None;
            }
            if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1)?;
            }
            b',' if depth == 0 => {
                if cnt >= 2 {
                    return None;
                }
                commas[cnt] = idx;
                cnt += 1;
            }
            _ => {}
        }
    }
    if quote.is_some() || depth != 0 || cnt != 2 {
        return None;
    }
    let a = s[..commas[0]].trim();
    let b = s[commas[0] + 1..commas[1]].trim();
    let c = s[commas[1] + 1..].trim();
    if a.is_empty() || b.is_empty() || c.is_empty() {
        return None;
    }
    Some((a, b, c))
}

fn parse_fast_cmp(s: &str) -> Option<(FastCmp, &str)> {
    let s = s.trim_start();
    if let Some(r) = s.strip_prefix("==") {
        Some((FastCmp::Eq, r.trim_start()))
    } else if let Some(r) = s.strip_prefix("!=") {
        Some((FastCmp::Ne, r.trim_start()))
    } else if let Some(r) = s.strip_prefix("<=") {
        Some((FastCmp::Le, r.trim_start()))
    } else if let Some(r) = s.strip_prefix(">=") {
        Some((FastCmp::Ge, r.trim_start()))
    } else if let Some(r) = s.strip_prefix('<') {
        Some((FastCmp::Lt, r.trim_start()))
    } else if let Some(r) = s.strip_prefix('>') {
        Some((FastCmp::Gt, r.trim_start()))
    } else {
        None
    }
}

fn flip_cmp(op: FastCmp) -> FastCmp {
    match op {
        FastCmp::Eq => FastCmp::Eq,
        FastCmp::Ne => FastCmp::Ne,
        FastCmp::Lt => FastCmp::Gt,
        FastCmp::Le => FastCmp::Ge,
        FastCmp::Gt => FastCmp::Lt,
        FastCmp::Ge => FastCmp::Le,
    }
}

fn parse_fast_int(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() || s.starts_with('+') {
        return None;
    }
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok()
}

fn parse_fast_num(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() || s.starts_with('+') {
        return None;
    }
    let body = s.strip_prefix('-').unwrap_or(s);
    if body.is_empty() || body.starts_with('.') || body.ends_with('.') {
        return None;
    }
    let mut dot = false;
    for &b in body.as_bytes() {
        if b == b'.' {
            if dot {
                return None;
            }
            dot = true;
        } else if !b.is_ascii_digit() {
            return None;
        }
    }
    let val = s.parse::<f64>().ok()?;
    val.is_finite().then_some(val)
}

fn parse_fast_cond(s: &str) -> Option<FastCond<'_>> {
    match s {
        "isBlank(value)" | "value.isBlank()" => return Some(FastCond::IsBlank),
        "isNonBlank(value)" | "value.isNonBlank()" => return Some(FastCond::IsNonBlank),
        "true" => return Some(FastCond::Bool(true)),
        "false" => return Some(FastCond::Bool(false)),
        "null" => return Some(FastCond::Null),
        _ => {}
    }
    if let Some(rest) = s.strip_prefix("value") {
        if let Some(after_len) = rest
            .strip_prefix(".length()")
            .map(str::trim_start)
        {
            let (op, rhs) = parse_fast_cmp(after_len)?;
            return Some(FastCond::LenCmp(op, parse_fast_int(rhs)?));
        }
        let first = rest.as_bytes().first().copied()?;
        if matches!(first, b' ' | b'\t' | b'=' | b'!' | b'<' | b'>') {
            let (op, rhs) = parse_fast_cmp(rest)?;
            if matches!(op, FastCmp::Eq | FastCmp::Ne) {
                if let Some((lit, rem)) = parse_simple_quoted(rhs) {
                    if rem.is_empty() {
                        return Some(if op == FastCmp::Eq {
                            FastCond::EqStr(lit)
                        } else {
                            FastCond::NeStr(lit)
                        });
                    }
                    return None;
                }
            }
            let num = parse_fast_num(rhs)?;
            return Some(FastCond::NumCmp(op, num.to_bits()));
        }
    }
    if let Some(rest) = s.strip_prefix("length(value)") {
        let (op, rhs) = parse_fast_cmp(rest)?;
        return Some(FastCond::LenCmp(op, parse_fast_int(rhs)?));
    }
    if let Some((lit, rest)) = parse_simple_quoted(s) {
        let (op, rhs) = parse_fast_cmp(rest)?;
        if rhs == "value" && matches!(op, FastCmp::Eq | FastCmp::Ne) {
            return Some(if op == FastCmp::Eq {
                FastCond::EqStr(lit)
            } else {
                FastCond::NeStr(lit)
            });
        }
        return None;
    }
    for op_str in ["==", "!=", "<=", ">=", "<", ">"] {
        if let Some(idx) = s.find(op_str) {
            let lhs = s[..idx].trim();
            let rhs = s[idx + op_str.len()..].trim();
            if rhs == "value" {
                let (op, _) = parse_fast_cmp(op_str)?;
                let num = parse_fast_num(lhs)?;
                return Some(FastCond::NumCmp(flip_cmp(op), num.to_bits()));
            }
        }
    }
    None
}

fn parse_substring_args(s: &str) -> Option<(i64, Option<i64>)> {
    if let Some((a, b)) = s.split_once(',') {
        Some((parse_fast_int(a)?, Some(parse_fast_int(b)?)))
    } else {
        Some((parse_fast_int(s)?, None))
    }
}

fn parse_fast_branch(s: &str) -> Option<FastBranch<'_>> {
    match s {
        "value" => return Some(FastBranch::Value),
        "true" => return Some(FastBranch::Bool(true)),
        "false" => return Some(FastBranch::Bool(false)),
        "null" => return Some(FastBranch::Null),
        "value.trim()" => return Some(FastBranch::Trim),
        "value.toLowercase()" => return Some(FastBranch::ToLowercase),
        "value.toUppercase()" => return Some(FastBranch::ToUppercase),
        "value.trim().toLowercase()" => return Some(FastBranch::TrimLowercase),
        "value.trim().toUppercase()" => return Some(FastBranch::TrimUppercase),
        "isBlank(value)" | "value.isBlank()" => return Some(FastBranch::IsBlank),
        "isNonBlank(value)" | "value.isNonBlank()" => return Some(FastBranch::IsNonBlank),
        "length(value)" | "value.length()" => return Some(FastBranch::Length),
        _ => {}
    }
    if let Some((lit, rem)) = parse_simple_quoted(s) {
        if rem.is_empty() {
            return Some(FastBranch::Str(lit));
        }
        return None;
    }
    if let Some(rest) = s
        .strip_prefix("value.substring(")
        .and_then(|r| r.strip_suffix(')'))
    {
        let (from, to) = parse_substring_args(rest)?;
        return Some(FastBranch::Substring(from, to));
    }
    if let Some(rest) = s
        .strip_prefix("substring(value,")
        .and_then(|r| r.strip_suffix(')'))
    {
        let (from, to) = parse_substring_args(rest)?;
        return Some(FastBranch::Substring(from, to));
    }
    if let Some(n) = parse_fast_int(s) {
        return Some(FastBranch::Int(n));
    }
    None
}

fn parse_if_fast(s: &str) -> Option<FastExpr<'_>> {
    let body = s.strip_prefix("if(")?.strip_suffix(')')?;
    // Preserve exact rejection of leading whitespace after `if(`.
    if body.starts_with(char::is_whitespace) {
        return None;
    }
    let (cond_s, then_s, else_s) = split_three_args(body)?;
    let cond = parse_fast_cond(cond_s)?;
    let then_br = parse_fast_branch(then_s)?;
    let else_br = parse_fast_branch(else_s)?;
    Some(FastExpr::If(cond, then_br, else_br))
}

/// Recognizes exact canonical expressions eligible for the pure-Rust
/// VM bypass. Any non-matching syntax, whitespace edge case, escape
/// sequence, control character, or oversized input returns `None` so
/// the caller falls back to `rw_ctrl` + Rhai.
fn parse_fast_expr(expr: &str) -> Option<FastExpr<'_>> {
    if expr.len() > MAX_EXPR_CHARS {
        return None;
    }
    let s = expr.trim();
    match s {
        "value" => return Some(FastExpr::Value),
        "value.trim()" => return Some(FastExpr::Trim),
        "value.toLowercase()" => return Some(FastExpr::ToLowercase),
        "value.toUppercase()" => return Some(FastExpr::ToUppercase),
        "value.trim().toLowercase()" => return Some(FastExpr::TrimLowercase),
        "value.trim().toUppercase()" => return Some(FastExpr::TrimUppercase),
        "isBlank(value)" | "value.isBlank()" => return Some(FastExpr::IsBlank),
        _ => {}
    }
    if let Some(rest) = s
        .strip_prefix("if(isBlank(value),")
        .or_else(|| s.strip_prefix("if(value.isBlank(),"))
    {
        let rest_sp = rest.trim_start_matches(' ');
        if let Some((lit, after_lit)) = parse_simple_quoted(rest_sp) {
            if let Some(after_comma) = after_lit.strip_prefix(',') {
                if after_comma.trim_start_matches(' ') == "value)" {
                    return Some(FastExpr::IfBlank(lit));
                }
            }
        }
    }
    if s.starts_with("if(") {
        return parse_if_fast(s);
    }
    if let Some(rest) = s.strip_prefix("cells[") {
        let (col_name, rest) = parse_simple_quoted(rest)?;
        return match rest {
            "]" => Some(FastExpr::CellsGet(col_name)),
            "].value" => Some(FastExpr::CellsGetValue(col_name)),
            _ => None,
        };
    }
    None
}

/// Parses `expr` as a [`FastExpr`] and resolves column-lookup names
/// once up front against `grid.column_model()`. Missing columns return
/// `None` so the expression falls back to Rhai.
fn resolve_fast_expr<'a>(expr: &'a str, grid: &Grid) -> Option<ResolvedFastExpr<'a>> {
    match parse_fast_expr(expr)? {
        FastExpr::Value => Some(ResolvedFastExpr::Value),
        FastExpr::Trim => Some(ResolvedFastExpr::Trim),
        FastExpr::ToLowercase => Some(ResolvedFastExpr::ToLowercase),
        FastExpr::ToUppercase => Some(ResolvedFastExpr::ToUppercase),
        FastExpr::TrimLowercase => Some(ResolvedFastExpr::TrimLowercase),
        FastExpr::TrimUppercase => Some(ResolvedFastExpr::TrimUppercase),
        FastExpr::IfBlank(lit) => Some(ResolvedFastExpr::IfBlank(lit)),
        FastExpr::IsBlank => Some(ResolvedFastExpr::IsBlank),
        FastExpr::CellsGet(col_name) => {
            let target = grid.column_model().names().iter().position(|n| n == col_name)?;
            Some(ResolvedFastExpr::CellsGet(target))
        }
        FastExpr::CellsGetValue(col_name) => {
            let target = grid.column_model().names().iter().position(|n| n == col_name)?;
            Some(ResolvedFastExpr::CellsGetValue(target))
        }
        FastExpr::If(cond, then_br, else_br) => Some(ResolvedFastExpr::If(cond, then_br, else_br)),
    }
}

/// Exact ASCII subset of Unicode `White_Space` (U+0009..=U+000D,
/// including vertical tab U+000B, and U+0020).
#[inline]
fn is_ascii_grel_whitespace(b: u8) -> bool {
    b == b' ' || (0x09..=0x0D).contains(&b)
}

/// Byte-level ASCII trim fast path that delegates to `str::trim()` if
/// the leading or trailing remaining byte is non-ASCII, preserving
/// exact Rust/GREL Unicode whitespace semantics.
#[inline]
fn fast_trim_slice(s: &str) -> &str {
    let bytes = s.as_bytes();
    if let (Some(&first), Some(&last)) = (bytes.first(), bytes.last()) {
        if first > b' ' && last > b' ' && (first | last) < 0x80 {
            return s;
        }
    } else {
        return s;
    }
    let mut start = 0;
    while start < bytes.len() && is_ascii_grel_whitespace(bytes[start]) {
        start += 1;
    }
    let mut end = bytes.len();
    while end > start && is_ascii_grel_whitespace(bytes[end - 1]) {
        end -= 1;
    }
    let trimmed = &s[start..end];
    if start < end && (bytes[start] | bytes[end - 1]) & 0x80 != 0 {
        trimmed.trim()
    } else {
        trimmed
    }
}

/// Outcome of a single-pass ASCII case scan that also checks for non-ASCII bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaseScan {
    Unchanged,
    AsciiNeedsConvert,
    NonAscii,
}

/// Single-pass branchless scan checking both ASCII-ness and uppercase ASCII bytes.
#[inline]
fn scan_lower(s: &str) -> CaseScan {
    let mut or_all = 0u8;
    let mut needs = false;
    for &b in s.as_bytes() {
        or_all |= b;
        needs |= b.is_ascii_uppercase();
    }
    if or_all & 0x80 != 0 {
        CaseScan::NonAscii
    } else if needs {
        CaseScan::AsciiNeedsConvert
    } else {
        CaseScan::Unchanged
    }
}

/// Single-pass branchless scan checking both ASCII-ness and lowercase ASCII bytes.
#[inline]
fn scan_upper(s: &str) -> CaseScan {
    let mut or_all = 0u8;
    let mut needs = false;
    for &b in s.as_bytes() {
        or_all |= b;
        needs |= b.is_ascii_lowercase();
    }
    if or_all & 0x80 != 0 {
        CaseScan::NonAscii
    } else if needs {
        CaseScan::AsciiNeedsConvert
    } else {
        CaseScan::Unchanged
    }
}

#[inline]
fn is_lower_unicode(s: &str) -> bool {
    s.chars().all(|c| {
        let mut it = c.to_lowercase();
        it.next() == Some(c) && it.next().is_none()
    })
}

#[inline]
fn is_upper_unicode(s: &str) -> bool {
    s.chars().all(|c| {
        let mut it = c.to_uppercase();
        it.next() == Some(c) && it.next().is_none()
    })
}

/// Returns `true` when `s.to_lowercase()` is guaranteed to equal `s`.
/// Uses a single-pass ASCII byte scan and a conservative per-char check
/// for non-ASCII strings (including Greek sigma `Σ` and titlecase chars).
#[cfg(test)]
#[inline]
fn is_already_lowercase(s: &str) -> bool {
    match scan_lower(s) {
        CaseScan::Unchanged => true,
        CaseScan::AsciiNeedsConvert => false,
        CaseScan::NonAscii => is_lower_unicode(s),
    }
}

/// Returns `true` when `s.to_uppercase()` is guaranteed to equal `s`.
/// Uses a single-pass ASCII byte scan and a conservative per-char check
/// for non-ASCII strings.
#[cfg(test)]
#[inline]
fn is_already_uppercase(s: &str) -> bool {
    match scan_upper(s) {
        CaseScan::Unchanged => true,
        CaseScan::AsciiNeedsConvert => false,
        CaseScan::NonAscii => is_upper_unicode(s),
    }
}

/// ASCII fast path for `str::to_lowercase()` with full Unicode
/// fallback for non-ASCII strings.
#[cfg(test)]
#[inline]
fn fast_to_lowercase(s: &str) -> String {
    if s.is_ascii() {
        s.to_ascii_lowercase()
    } else {
        s.to_lowercase()
    }
}

/// ASCII fast path for `str::to_uppercase()` with full Unicode
/// fallback for non-ASCII strings.
#[cfg(test)]
#[inline]
fn fast_to_uppercase(s: &str) -> String {
    if s.is_ascii() {
        s.to_ascii_uppercase()
    } else {
        s.to_uppercase()
    }
}

/// Evaluates one row under a [`ResolvedFastExpr`].
///
/// Returns:
/// - `Ok(Some(value))` when handled with exact Rhai parity.
/// - `Ok(None)` when the cell's value triggers an error path in Rhai
///   (e.g. `trim()` on a `Number`/`Boolean`/`Date`, or `cells["c"].value`
///   on a non-null scalar), signaling the caller to invoke the lazy
///   Rhai fallback so error messages and `OnError` behavior are exact.
/// - `Err(e)` for structural bounds errors.
fn eval_fast_cell(
    fast: ResolvedFastExpr<'_>,
    row_ref: &Row,
    col: usize,
    width: usize,
) -> Result<Option<CellValue>, RefineError> {
    let current = row_ref
        .get(col)
        .ok_or(RefineError::ColumnIndexOutOfBounds { index: col, len: width })?
        .value();

    match fast {
        ResolvedFastExpr::Value => Ok(Some(current.clone())),
        ResolvedFastExpr::Trim => match current {
            CellValue::String(s) => {
                let trimmed = fast_trim_slice(s);
                if trimmed.len() == s.len() {
                    Ok(Some(CellValue::String(s.clone())))
                } else {
                    Ok(Some(CellValue::String(trimmed.to_string())))
                }
            }
            CellValue::Null | CellValue::Error(_) => Ok(Some(current.clone())),
            CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) => Ok(None),
        },
        ResolvedFastExpr::ToLowercase => match current {
            CellValue::String(s) => match scan_lower(s) {
                CaseScan::Unchanged => Ok(Some(CellValue::String(s.clone()))),
                CaseScan::AsciiNeedsConvert => Ok(Some(CellValue::String(s.to_ascii_lowercase()))),
                CaseScan::NonAscii => {
                    if is_lower_unicode(s) {
                        Ok(Some(CellValue::String(s.clone())))
                    } else {
                        Ok(Some(CellValue::String(s.to_lowercase())))
                    }
                }
            },
            CellValue::Null | CellValue::Error(_) => Ok(Some(current.clone())),
            CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) => Ok(None),
        },
        ResolvedFastExpr::ToUppercase => match current {
            CellValue::String(s) => match scan_upper(s) {
                CaseScan::Unchanged => Ok(Some(CellValue::String(s.clone()))),
                CaseScan::AsciiNeedsConvert => Ok(Some(CellValue::String(s.to_ascii_uppercase()))),
                CaseScan::NonAscii => {
                    if is_upper_unicode(s) {
                        Ok(Some(CellValue::String(s.clone())))
                    } else {
                        Ok(Some(CellValue::String(s.to_uppercase())))
                    }
                }
            },
            CellValue::Null | CellValue::Error(_) => Ok(Some(current.clone())),
            CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) => Ok(None),
        },
        ResolvedFastExpr::TrimLowercase => match current {
            CellValue::String(s) => {
                let trimmed = fast_trim_slice(s);
                let was_trimmed = trimmed.len() != s.len();
                match scan_lower(trimmed) {
                    CaseScan::Unchanged => {
                        if was_trimmed {
                            Ok(Some(CellValue::String(trimmed.to_owned())))
                        } else {
                            Ok(Some(CellValue::String(s.clone())))
                        }
                    }
                    CaseScan::AsciiNeedsConvert => {
                        Ok(Some(CellValue::String(trimmed.to_ascii_lowercase())))
                    }
                    CaseScan::NonAscii => {
                        if !was_trimmed && is_lower_unicode(trimmed) {
                            Ok(Some(CellValue::String(s.clone())))
                        } else {
                            Ok(Some(CellValue::String(trimmed.to_lowercase())))
                        }
                    }
                }
            }
            CellValue::Null | CellValue::Error(_) => Ok(Some(current.clone())),
            CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) => Ok(None),
        },
        ResolvedFastExpr::TrimUppercase => match current {
            CellValue::String(s) => {
                let trimmed = fast_trim_slice(s);
                let was_trimmed = trimmed.len() != s.len();
                match scan_upper(trimmed) {
                    CaseScan::Unchanged => {
                        if was_trimmed {
                            Ok(Some(CellValue::String(trimmed.to_owned())))
                        } else {
                            Ok(Some(CellValue::String(s.clone())))
                        }
                    }
                    CaseScan::AsciiNeedsConvert => {
                        Ok(Some(CellValue::String(trimmed.to_ascii_uppercase())))
                    }
                    CaseScan::NonAscii => {
                        if !was_trimmed && is_upper_unicode(trimmed) {
                            Ok(Some(CellValue::String(s.clone())))
                        } else {
                            Ok(Some(CellValue::String(trimmed.to_uppercase())))
                        }
                    }
                }
            }
            CellValue::Null | CellValue::Error(_) => Ok(Some(current.clone())),
            CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) => Ok(None),
        },
        ResolvedFastExpr::IfBlank(literal) => match current {
            CellValue::Null | CellValue::Error(_) => {
                Ok(Some(CellValue::String(literal.to_string())))
            }
            CellValue::String(s) if s.is_empty() => {
                Ok(Some(CellValue::String(literal.to_string())))
            }
            _ => Ok(Some(current.clone())),
        },
        ResolvedFastExpr::IsBlank => Ok(Some(CellValue::Boolean(matches!(
            current,
            CellValue::Null | CellValue::Error(_)
        ) || matches!(current, CellValue::String(s) if s.is_empty())))),
        ResolvedFastExpr::CellsGet(target_col) => {
            if row_ref.len() < width {
                return Err(RefineError::ColumnIndexOutOfBounds {
                    index: row_ref.len(),
                    len: width,
                });
            }
            let target = row_ref
                .get(target_col)
                .ok_or(RefineError::ColumnIndexOutOfBounds {
                    index: target_col,
                    len: width,
                })?
                .value();
            Ok(Some(target.clone()))
        }
        ResolvedFastExpr::CellsGetValue(target_col) => {
            if row_ref.len() < width {
                return Err(RefineError::ColumnIndexOutOfBounds {
                    index: row_ref.len(),
                    len: width,
                });
            }
            let target = row_ref
                .get(target_col)
                .ok_or(RefineError::ColumnIndexOutOfBounds {
                    index: target_col,
                    len: width,
                })?
                .value();
            if matches!(target, CellValue::Null) {
                Ok(Some(CellValue::Null))
            } else {
                Ok(None)
            }
        }
        ResolvedFastExpr::If(cond, then_br, else_br) => {
            let branch = match eval_fast_cond(cond, current) {
                Some(true) => then_br,
                Some(false) => else_br,
                None => return Ok(None),
            };
            Ok(eval_fast_branch(branch, current))
        }
    }
}

#[inline]
fn cell_is_blank(val: &CellValue) -> bool {
    matches!(val, CellValue::Null | CellValue::Error(_))
        || matches!(val, CellValue::String(s) if s.is_empty())
}

#[inline]
fn cmp_i64(op: FastCmp, lhs: i64, rhs: i64) -> bool {
    match op {
        FastCmp::Eq => lhs == rhs,
        FastCmp::Ne => lhs != rhs,
        FastCmp::Lt => lhs < rhs,
        FastCmp::Le => lhs <= rhs,
        FastCmp::Gt => lhs > rhs,
        FastCmp::Ge => lhs >= rhs,
    }
}

#[inline]
fn cmp_f64(op: FastCmp, lhs: f64, rhs: f64) -> bool {
    match op {
        FastCmp::Eq => lhs == rhs,
        FastCmp::Ne => lhs != rhs,
        FastCmp::Lt => lhs < rhs,
        FastCmp::Le => lhs <= rhs,
        FastCmp::Gt => lhs > rhs,
        FastCmp::Ge => lhs >= rhs,
    }
}

#[inline]
fn eval_fast_cond(cond: FastCond<'_>, cur: &CellValue) -> Option<bool> {
    match cond {
        FastCond::IsBlank => Some(cell_is_blank(cur)),
        FastCond::IsNonBlank => Some(!cell_is_blank(cur)),
        FastCond::EqStr(lit) => Some(matches!(cur, CellValue::String(s) if s == lit)),
        FastCond::NeStr(lit) => Some(!matches!(cur, CellValue::String(s) if s == lit)),
        FastCond::LenCmp(op, rhs) => match cur {
            CellValue::String(s) => {
                let len = if s.is_ascii() {
                    s.len() as i64
                } else {
                    s.chars().count() as i64
                };
                Some(cmp_i64(op, len, rhs))
            }
            _ => None,
        },
        FastCond::NumCmp(op, bits) => match cur {
            CellValue::Number(n) => Some(cmp_f64(op, *n, f64::from_bits(bits))),
            _ => None,
        },
        FastCond::Bool(b) => Some(b),
        FastCond::Null => Some(false),
    }
}

#[inline]
fn eval_fast_branch(branch: FastBranch<'_>, cur: &CellValue) -> Option<CellValue> {
    match branch {
        FastBranch::Value => Some(cur.clone()),
        FastBranch::Str(lit) => Some(CellValue::String(lit.to_owned())),
        FastBranch::Bool(b) => Some(CellValue::Boolean(b)),
        FastBranch::Null => Some(CellValue::Null),
        FastBranch::Int(n) => Some(CellValue::Number(n as f64)),
        FastBranch::Trim => match cur {
            CellValue::String(s) => {
                let trimmed = fast_trim_slice(s);
                if trimmed.len() == s.len() {
                    Some(CellValue::String(s.clone()))
                } else {
                    Some(CellValue::String(trimmed.to_owned()))
                }
            }
            CellValue::Null | CellValue::Error(_) => Some(cur.clone()),
            _ => None,
        },
        FastBranch::ToLowercase => match cur {
            CellValue::String(s) => match scan_lower(s) {
                CaseScan::Unchanged => Some(CellValue::String(s.clone())),
                CaseScan::AsciiNeedsConvert => Some(CellValue::String(s.to_ascii_lowercase())),
                CaseScan::NonAscii => {
                    if is_lower_unicode(s) {
                        Some(CellValue::String(s.clone()))
                    } else {
                        Some(CellValue::String(s.to_lowercase()))
                    }
                }
            },
            CellValue::Null | CellValue::Error(_) => Some(cur.clone()),
            _ => None,
        },
        FastBranch::ToUppercase => match cur {
            CellValue::String(s) => match scan_upper(s) {
                CaseScan::Unchanged => Some(CellValue::String(s.clone())),
                CaseScan::AsciiNeedsConvert => Some(CellValue::String(s.to_ascii_uppercase())),
                CaseScan::NonAscii => {
                    if is_upper_unicode(s) {
                        Some(CellValue::String(s.clone()))
                    } else {
                        Some(CellValue::String(s.to_uppercase()))
                    }
                }
            },
            CellValue::Null | CellValue::Error(_) => Some(cur.clone()),
            _ => None,
        },
        FastBranch::TrimLowercase => match diff_trim_lower(cur) {
            FastDiffResult::Unchanged => Some(cur.clone()),
            FastDiffResult::Changed(v) => Some(v),
            FastDiffResult::Fallback => None,
        },
        FastBranch::TrimUppercase => match diff_trim_upper(cur) {
            FastDiffResult::Unchanged => Some(cur.clone()),
            FastDiffResult::Changed(v) => Some(v),
            FastDiffResult::Fallback => None,
        },
        FastBranch::IsBlank => Some(CellValue::Boolean(cell_is_blank(cur))),
        FastBranch::IsNonBlank => Some(CellValue::Boolean(!cell_is_blank(cur))),
        FastBranch::Length => match cur {
            CellValue::String(s) => {
                let len = if s.is_ascii() {
                    s.len() as f64
                } else {
                    s.chars().count() as f64
                };
                Some(CellValue::Number(len))
            }
            CellValue::Null | CellValue::Error(_) => Some(cur.clone()),
            _ => None,
        },
        FastBranch::Substring(from, to) => match cur {
            CellValue::String(s) => substring_impl(s, from, to).ok().map(CellValue::String),
            CellValue::Null | CellValue::Error(_) => Some(cur.clone()),
            _ => None,
        },
    }
}

#[inline]
fn diff_fast_branch(branch: FastBranch<'_>, cur: &CellValue) -> FastDiffResult {
    match branch {
        FastBranch::Value => FastDiffResult::Unchanged,
        FastBranch::Str(lit) => {
            if matches!(cur, CellValue::String(s) if s == lit) {
                FastDiffResult::Unchanged
            } else {
                FastDiffResult::Changed(CellValue::String(lit.to_owned()))
            }
        }
        FastBranch::Bool(b) => {
            if matches!(cur, CellValue::Boolean(v) if *v == b) {
                FastDiffResult::Unchanged
            } else {
                FastDiffResult::Changed(CellValue::Boolean(b))
            }
        }
        FastBranch::Null => {
            if matches!(cur, CellValue::Null) {
                FastDiffResult::Unchanged
            } else {
                FastDiffResult::Changed(CellValue::Null)
            }
        }
        FastBranch::Int(n) => {
            let f = n as f64;
            if matches!(cur, CellValue::Number(v) if *v == f) {
                FastDiffResult::Unchanged
            } else {
                FastDiffResult::Changed(CellValue::Number(f))
            }
        }
        FastBranch::Trim => diff_trim(cur),
        FastBranch::ToLowercase => diff_lower(cur),
        FastBranch::ToUppercase => diff_upper(cur),
        FastBranch::TrimLowercase => diff_trim_lower(cur),
        FastBranch::TrimUppercase => diff_trim_upper(cur),
        FastBranch::IsBlank => diff_is_blank(cur),
        FastBranch::IsNonBlank => {
            let nb = !cell_is_blank(cur);
            if matches!(cur, CellValue::Boolean(b) if *b == nb) {
                FastDiffResult::Unchanged
            } else {
                FastDiffResult::Changed(CellValue::Boolean(nb))
            }
        }
        FastBranch::Length => match cur {
            CellValue::String(s) => {
                let len = if s.is_ascii() {
                    s.len() as f64
                } else {
                    s.chars().count() as f64
                };
                FastDiffResult::Changed(CellValue::Number(len))
            }
            CellValue::Null | CellValue::Error(_) => FastDiffResult::Unchanged,
            _ => FastDiffResult::Fallback,
        },
        FastBranch::Substring(from, to) => match cur {
            CellValue::String(s) => match substring_impl(s, from, to) {
                Ok(out) if out == *s => FastDiffResult::Unchanged,
                Ok(out) => FastDiffResult::Changed(CellValue::String(out)),
                Err(_) => FastDiffResult::Fallback,
            },
            CellValue::Null | CellValue::Error(_) => FastDiffResult::Unchanged,
            _ => FastDiffResult::Fallback,
        },
    }
}

#[inline]
fn diff_fast_if(
    cond: FastCond<'_>,
    then_br: FastBranch<'_>,
    else_br: FastBranch<'_>,
    cur: &CellValue,
) -> FastDiffResult {
    match eval_fast_cond(cond, cur) {
        Some(true) => diff_fast_branch(then_br, cur),
        Some(false) => diff_fast_branch(else_br, cur),
        None => FastDiffResult::Fallback,
    }
}

/// Outcome of evaluating one row under [`eval_fast_cell_diff`].
enum FastDiffResult {
    /// Resulting cell value equals the existing cell value; skip without allocating.
    Unchanged,
    /// Resulting cell value differs from the existing cell value.
    Changed(CellValue),
    /// Cell triggers an error path in Rhai and must use the lazy fallback.
    Fallback,
}

#[inline]
fn diff_trim(current: &CellValue) -> FastDiffResult {
    match current {
        CellValue::String(s) => {
            let trimmed = fast_trim_slice(s);
            if trimmed.len() == s.len() {
                FastDiffResult::Unchanged
            } else {
                FastDiffResult::Changed(CellValue::String(trimmed.to_owned()))
            }
        }
        CellValue::Null | CellValue::Error(_) => FastDiffResult::Unchanged,
        CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) => {
            FastDiffResult::Fallback
        }
    }
}

#[inline]
fn diff_lower(current: &CellValue) -> FastDiffResult {
    match current {
        CellValue::String(s) => match scan_lower(s) {
            CaseScan::Unchanged => FastDiffResult::Unchanged,
            CaseScan::AsciiNeedsConvert => {
                FastDiffResult::Changed(CellValue::String(s.to_ascii_lowercase()))
            }
            CaseScan::NonAscii => {
                if is_lower_unicode(s) {
                    FastDiffResult::Unchanged
                } else {
                    let lower = s.to_lowercase();
                    if lower == *s {
                        FastDiffResult::Unchanged
                    } else {
                        FastDiffResult::Changed(CellValue::String(lower))
                    }
                }
            }
        },
        CellValue::Null | CellValue::Error(_) => FastDiffResult::Unchanged,
        CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) => {
            FastDiffResult::Fallback
        }
    }
}

#[inline]
fn diff_upper(current: &CellValue) -> FastDiffResult {
    match current {
        CellValue::String(s) => match scan_upper(s) {
            CaseScan::Unchanged => FastDiffResult::Unchanged,
            CaseScan::AsciiNeedsConvert => {
                FastDiffResult::Changed(CellValue::String(s.to_ascii_uppercase()))
            }
            CaseScan::NonAscii => {
                if is_upper_unicode(s) {
                    FastDiffResult::Unchanged
                } else {
                    let upper = s.to_uppercase();
                    if upper == *s {
                        FastDiffResult::Unchanged
                    } else {
                        FastDiffResult::Changed(CellValue::String(upper))
                    }
                }
            }
        },
        CellValue::Null | CellValue::Error(_) => FastDiffResult::Unchanged,
        CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) => {
            FastDiffResult::Fallback
        }
    }
}

#[inline]
fn diff_trim_lower(current: &CellValue) -> FastDiffResult {
    match current {
        CellValue::String(s) => {
            let trimmed = fast_trim_slice(s);
            let was_trimmed = trimmed.len() != s.len();
            match scan_lower(trimmed) {
                CaseScan::Unchanged => {
                    if was_trimmed {
                        FastDiffResult::Changed(CellValue::String(trimmed.to_owned()))
                    } else {
                        FastDiffResult::Unchanged
                    }
                }
                CaseScan::AsciiNeedsConvert => {
                    FastDiffResult::Changed(CellValue::String(trimmed.to_ascii_lowercase()))
                }
                CaseScan::NonAscii => {
                    if !was_trimmed && is_lower_unicode(trimmed) {
                        FastDiffResult::Unchanged
                    } else {
                        let lower = trimmed.to_lowercase();
                        if !was_trimmed && lower == *s {
                            FastDiffResult::Unchanged
                        } else {
                            FastDiffResult::Changed(CellValue::String(lower))
                        }
                    }
                }
            }
        }
        CellValue::Null | CellValue::Error(_) => FastDiffResult::Unchanged,
        CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) => {
            FastDiffResult::Fallback
        }
    }
}

#[inline]
fn diff_trim_upper(current: &CellValue) -> FastDiffResult {
    match current {
        CellValue::String(s) => {
            let trimmed = fast_trim_slice(s);
            let was_trimmed = trimmed.len() != s.len();
            match scan_upper(trimmed) {
                CaseScan::Unchanged => {
                    if was_trimmed {
                        FastDiffResult::Changed(CellValue::String(trimmed.to_owned()))
                    } else {
                        FastDiffResult::Unchanged
                    }
                }
                CaseScan::AsciiNeedsConvert => {
                    FastDiffResult::Changed(CellValue::String(trimmed.to_ascii_uppercase()))
                }
                CaseScan::NonAscii => {
                    if !was_trimmed && is_upper_unicode(trimmed) {
                        FastDiffResult::Unchanged
                    } else {
                        let upper = trimmed.to_uppercase();
                        if !was_trimmed && upper == *s {
                            FastDiffResult::Unchanged
                        } else {
                            FastDiffResult::Changed(CellValue::String(upper))
                        }
                    }
                }
            }
        }
        CellValue::Null | CellValue::Error(_) => FastDiffResult::Unchanged,
        CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) => {
            FastDiffResult::Fallback
        }
    }
}

#[inline]
fn diff_if_blank(current: &CellValue, literal: &str) -> FastDiffResult {
    match current {
        CellValue::Null | CellValue::Error(_) => {
            FastDiffResult::Changed(CellValue::String(literal.to_owned()))
        }
        CellValue::String(s) if s.is_empty() => {
            if literal.is_empty() {
                FastDiffResult::Unchanged
            } else {
                FastDiffResult::Changed(CellValue::String(literal.to_owned()))
            }
        }
        _ => FastDiffResult::Unchanged,
    }
}

#[inline]
fn diff_is_blank(current: &CellValue) -> FastDiffResult {
    let blank = matches!(current, CellValue::Null | CellValue::Error(_))
        || matches!(current, CellValue::String(s) if s.is_empty());
    if matches!(current, CellValue::Boolean(b) if *b == blank) {
        FastDiffResult::Unchanged
    } else {
        FastDiffResult::Changed(CellValue::Boolean(blank))
    }
}

#[inline]
fn diff_cells_get(
    row_ref: &Row,
    current: &CellValue,
    target_col: usize,
    width: usize,
) -> Result<FastDiffResult, RefineError> {
    if row_ref.len() < width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: row_ref.len(),
            len: width,
        });
    }
    let target = row_ref
        .get(target_col)
        .ok_or(RefineError::ColumnIndexOutOfBounds {
            index: target_col,
            len: width,
        })?
        .value();
    if target == current {
        Ok(FastDiffResult::Unchanged)
    } else {
        Ok(FastDiffResult::Changed(target.clone()))
    }
}

#[inline]
fn diff_cells_get_val(
    row_ref: &Row,
    current: &CellValue,
    target_col: usize,
    width: usize,
) -> Result<FastDiffResult, RefineError> {
    if row_ref.len() < width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: row_ref.len(),
            len: width,
        });
    }
    let target = row_ref
        .get(target_col)
        .ok_or(RefineError::ColumnIndexOutOfBounds {
            index: target_col,
            len: width,
        })?
        .value();
    if matches!(target, CellValue::Null) {
        if matches!(current, CellValue::Null) {
            Ok(FastDiffResult::Unchanged)
        } else {
            Ok(FastDiffResult::Changed(CellValue::Null))
        }
    } else {
        Ok(FastDiffResult::Fallback)
    }
}

/// Runs a monomorphized zero-allocation diff loop over `grid.rows()`,
/// initializing `changes` and the Rhai fallback lazily.
#[inline]
fn fast_diff_scan(
    grid: &Grid,
    col: usize,
    width: usize,
    expr: &str,
    on_error: OnError,
    mut f: impl FnMut(&Row, &CellValue) -> Result<FastDiffResult, RefineError>,
) -> Result<Vec<(usize, CellValue)>, RefineError> {
    let mut fallback: Option<CompiledRhaiTransform> = None;
    let mut changes = Vec::new();
    for (row, row_ref) in grid.rows().iter().enumerate() {
        let current = row_ref
            .get(col)
            .ok_or(RefineError::ColumnIndexOutOfBounds { index: col, len: width })?
            .value();
        match f(row_ref, current)? {
            FastDiffResult::Unchanged => {}
            FastDiffResult::Changed(value) => changes.push((row, value)),
            FastDiffResult::Fallback => {
                let value =
                    eval_with_fallback(&mut fallback, expr, grid, row, col, on_error)?;
                if &value != current {
                    changes.push((row, value));
                }
            }
        }
    }
    Ok(changes)
}

/// Zero-allocation diff evaluator for [`ResolvedFastExpr`]: checks
/// unchanged predicates directly on borrowed cell values before
/// allocating a new `String` or cloning a `CellValue`.
#[inline]
#[allow(dead_code)]
fn eval_fast_cell_diff(
    fast: ResolvedFastExpr<'_>,
    row_ref: &Row,
    col: usize,
    width: usize,
) -> Result<FastDiffResult, RefineError> {
    let current = row_ref
        .get(col)
        .ok_or(RefineError::ColumnIndexOutOfBounds { index: col, len: width })?
        .value();

    match fast {
        ResolvedFastExpr::Value => Ok(FastDiffResult::Unchanged),
        ResolvedFastExpr::Trim => Ok(diff_trim(current)),
        ResolvedFastExpr::ToLowercase => Ok(diff_lower(current)),
        ResolvedFastExpr::ToUppercase => Ok(diff_upper(current)),
        ResolvedFastExpr::TrimLowercase => Ok(diff_trim_lower(current)),
        ResolvedFastExpr::TrimUppercase => Ok(diff_trim_upper(current)),
        ResolvedFastExpr::IfBlank(literal) => Ok(diff_if_blank(current, literal)),
        ResolvedFastExpr::IsBlank => Ok(diff_is_blank(current)),
        ResolvedFastExpr::CellsGet(target_col) => {
            diff_cells_get(row_ref, current, target_col, width)
        }
        ResolvedFastExpr::CellsGetValue(target_col) => {
            diff_cells_get_val(row_ref, current, target_col, width)
        }
        ResolvedFastExpr::If(cond, then_br, else_br) => {
            Ok(diff_fast_if(cond, then_br, else_br, current))
        }
    }
}

/// Precompiled Rhai state constructed lazily when a [`FastExpr`] row
/// requires exact Rhai fallback evaluation.
struct CompiledRhaiTransform {
    needs: ScopeNeeds,
    records: Vec<Record>,
    row_record_indices: Vec<usize>,
    engine: Engine,
    ast: Result<AST, String>,
    column_name_val: Option<Dynamic>,
    scope: Scope<'static>,
}

impl CompiledRhaiTransform {
    fn compile(grid: &Grid, col: usize, rewritten: &str) -> Result<Self, RefineError> {
        let needs = analyze_scope_needs(rewritten);
        let (records, row_record_indices) = if needs.needs_records() {
            (grid.records(), grid.row_record_indices())
        } else {
            (Vec::new(), Vec::new())
        };
        let capture = if needs.needs_row_at { Some(grid) } else { None };
        let self_grid = if needs.needs_cross { Some(grid) } else { None };
        let engine = build_engine(
            capture,
            &records,
            &row_record_indices,
            needs.needs_record,
            None,
            self_grid,
        );
        let ast = engine.compile(rewritten).map_err(|e| e.to_string());
        let column_name_val = if needs.needs_column_name && ast.is_ok() {
            Some(Dynamic::from(grid.column_model().name(col)?.to_string()))
        } else {
            None
        };
        Ok(Self {
            needs,
            records,
            row_record_indices,
            engine,
            ast,
            column_name_val,
            scope: Scope::new(),
        })
    }

    fn eval_row(
        &mut self,
        grid: &Grid,
        row: usize,
        col: usize,
        on_error: OnError,
    ) -> Result<CellValue, RefineError> {
        let ast = match &self.ast {
            Ok(ast) => ast,
            Err(msg) => {
                return apply_cell_failure(
                    grid,
                    row,
                    col,
                    on_error,
                    CellFailure::Eval(msg.clone()),
                );
            }
        };
        populate_scope(
            &mut self.scope,
            grid,
            row,
            col,
            &self.records,
            &self.row_record_indices,
            self.needs,
            self.column_name_val.as_ref(),
        )?;
        match eval_cell_ast(&self.engine, &mut self.scope, ast) {
            Ok(value) => Ok(value),
            Err(failure) => apply_cell_failure(grid, row, col, on_error, failure),
        }
    }
}

/// Lazily initializes `fallback` on first use and evaluates `row`
/// through Rhai with exact `on_error` handling.
fn eval_with_fallback(
    fallback: &mut Option<CompiledRhaiTransform>,
    expr: &str,
    grid: &Grid,
    row: usize,
    col: usize,
    on_error: OnError,
) -> Result<CellValue, RefineError> {
    if fallback.is_none() {
        let rewritten = rw_ctrl(expr)?;
        *fallback = Some(CompiledRhaiTransform::compile(grid, col, &rewritten)?);
    }
    match fallback {
        Some(compiled) => compiled.eval_row(grid, row, col, on_error),
        None => Err(RefineError::Expression("missing fallback evaluator".into())),
    }
}

/// Returns the original cell value at (`row`, `col`), or `Null` if the
/// cell slot is absent.
fn original_cell_value(grid: &Grid, row: usize, col: usize) -> Result<CellValue, RefineError> {
    Ok(grid
        .row(row)?
        .get(col)
        .map(|c| c.value().clone())
        .unwrap_or(CellValue::Null))
}

/// Maps a [`CellFailure`] to a resulting cell value (or fail-fast
/// error) according to `on_error`.
fn apply_cell_failure(
    grid: &Grid,
    row: usize,
    col: usize,
    on_error: OnError,
    failure: CellFailure,
) -> Result<CellValue, RefineError> {
    match on_error {
        OnError::FailFast => Err(failure.into_fail_fast(row)),
        OnError::KeepOriginal => original_cell_value(grid, row, col),
        OnError::StoreError => Ok(CellValue::Error(failure.message().to_string())),
        OnError::StoreBlank => Ok(CellValue::Null),
    }
}

/// A per-cell transform failure. The distinction between evaluation
/// errors and unstoreable results is kept because fail-fast messages
/// differ between them (evaluation errors name the row, unstoreable
/// results do not), so the default policy reproduces
/// [`transform_column`]'s historical error messages exactly.
enum CellFailure {
    /// The expression raised an evaluation error.
    Eval(String),
    /// The expression evaluated, but its result cannot be stored in
    /// a cell.
    Unstoreable(String),
}

impl CellFailure {
    /// The raw error message, without any row context.
    fn message(&self) -> &str {
        match self {
            Self::Eval(m) | Self::Unstoreable(m) => m,
        }
    }

    /// The fail-fast error for row `row`: evaluation errors name the
    /// row, unstoreable results do not (historical behavior).
    fn into_fail_fast(self, row: usize) -> RefineError {
        match self {
            Self::Eval(m) => RefineError::Expression(format!("row {row}: {m}")),
            Self::Unstoreable(m) => RefineError::Expression(m),
        }
    }
}

/// Evaluates one precompiled AST against a prepared scope, mapping both
/// failure kinds into [`CellFailure`].
fn eval_cell_ast(engine: &Engine, scope: &mut Scope, ast: &AST) -> Result<CellValue, CellFailure> {
    let result: Dynamic = engine
        .eval_ast_with_scope(scope, ast)
        .map_err(|e| CellFailure::Eval(e.to_string()))?;
    dynamic_to_cell(result).map_err(|e| match e {
        RefineError::Expression(m) => CellFailure::Unstoreable(m),
        other => CellFailure::Unstoreable(other.to_string()),
    })
}

/// Evaluates an already-rewritten expression against a prepared
/// scope.
fn eval_rewritten(
    engine: &Engine,
    scope: &mut Scope,
    rewritten: &str,
) -> Result<CellValue, RefineError> {
    let result: Dynamic = engine
        .eval_with_scope(scope, rewritten)
        .map_err(|e| RefineError::Expression(e.to_string()))?;
    dynamic_to_cell(result)
}

/// Clears and repopulates a reused [`Scope`] for the cell at
/// (`row`, `col`), pushing only the bindings indicated by `needs`.
///
/// Using `scope.clear()` retains the scope's backing allocations while
/// discarding any locals introduced by top-level `let` statements or
/// mutations from the previous row. `records` and `row_record_indices`
/// may be empty when `needs.needs_records()` is `false`; when
/// `needs.needs_row` is `true` they must come from the same `grid`.
/// `column_name_val` must be `Some` when `needs.needs_column_name` is
/// `true`.
#[allow(clippy::too_many_arguments)]
fn populate_scope(
    scope: &mut Scope<'_>,
    grid: &Grid,
    row: usize,
    col: usize,
    records: &[Record],
    row_record_indices: &[usize],
    needs: ScopeNeeds,
    column_name_val: Option<&Dynamic>,
) -> Result<(), RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    let row_ref = grid.row(row)?;
    let cell_obj = row_ref
        .get(col)
        .ok_or(RefineError::ColumnIndexOutOfBounds { index: col, len: width })?;

    scope.clear();
    if needs.needs_value {
        scope.push("value", cell_to_dynamic(cell_obj.value()));
    }
    if needs.needs_cell {
        let mut cell_map = Map::new();
        cell_map.insert(
            "recon".into(),
            recon_to_dynamic(cell_obj.recon(), cell_obj.ext_data()),
        );
        cell_map.insert("value".into(), cell_to_dynamic(cell_obj.value()));
        cell_map.insert(
            "errorMessage".into(),
            match cell_obj.value() {
                CellValue::Error(msg) => Dynamic::from(msg.clone()),
                _ => Dynamic::UNIT,
            },
        );
        scope.push("cell", cell_map);
    }
    if needs.needs_row_index {
        scope.push("rowIndex", row as INT);
    }
    if let Some(col_name) = column_name_val {
        scope.push("columnName", col_name.clone());
    }
    if needs.needs_pi {
        scope.push_constant("PI", std::f64::consts::PI);
    }
    if needs.needs_cells || needs.needs_row {
        let cells = cells_map_for(grid, row_ref)?;
        if needs.needs_row {
            let row_map = row_map_for(
                grid,
                row,
                row_ref,
                &cells,
                records,
                row_record_indices,
                needs.needs_record,
            )?;
            scope.push("row", row_map);
        }
        if needs.needs_cells {
            scope.push("cells", cells);
        }
    }
    Ok(())
}

/// Builds the variable scope for the cell at (`row`, `col`) with a
/// precomputed record model (see [`Grid::records`] /
/// [`Grid::row_record_indices`]). When `records` is empty (expression
/// does not reference `row` / `record` / `rowAt`), `row` is skipped.
/// `inc_rec_cells` gates materializing `row.record.cells`.
fn build_scope_with_records<'a>(
    grid: &'a Grid,
    row: usize,
    col: usize,
    records: &[Record],
    row_record_indices: &[usize],
    inc_rec_cells: bool,
) -> Result<Scope<'a>, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    let row_ref = grid.row(row)?;
    let column_name = grid.column_model().name(col)?;

    let cell_at = |i: usize| -> Result<Dynamic, RefineError> {
        row_ref
            .get(i)
            .map(|c| cell_to_dynamic(c.value()))
            .ok_or(RefineError::ColumnIndexOutOfBounds { index: i, len: width })
    };

    let mut scope = Scope::new();
    scope.push("value", cell_at(col)?);
    // `cell` exposes the current cell's reconciliation data as
    // `cell.recon.*` (OpenRefine's recon bean access); see
    // recon_to_dynamic. (The `value` push above already
    // bounds-checked `col` against this row.)
    if let Some(cell_obj) = row_ref.get(col) {
        let mut cell_map = Map::new();
        cell_map.insert("recon".into(), recon_to_dynamic(cell_obj.recon(), cell_obj.ext_data()));
        // `cell.value` / `cell.errorMessage` — master's WrappedCell
        // delegates to Cell.getField: "value" is the raw value (null
        // for a blank cell) and "errorMessage" is the EvalError
        // message for error values, null otherwise
        // (Cell.getErrorMessage). DEVIATION: master unbinds `cell`
        // entirely for a blank cell (ExpressionUtils.bind removes it;
        // an unbound variable evaluates to null via VariableExpr),
        // while we bind the map whenever the row has the cell, with
        // value null for blank cells — the same net result for
        // .value access (see "Deliberate deviations").
        cell_map.insert("value".into(), cell_to_dynamic(cell_obj.value()));
        cell_map.insert(
            "errorMessage".into(),
            match cell_obj.value() {
                CellValue::Error(msg) => Dynamic::from(msg.clone()),
                _ => Dynamic::UNIT,
            },
        );
        scope.push("cell", cell_map);
    }
    scope.push("rowIndex", row as INT);
    scope.push("columnName", column_name.to_string());
    // PI is a parser-level literal in OpenRefine (Parser.java maps
    // the identifier PI to Math.PI); a constant serves the same role.
    scope.push_constant("PI", std::f64::consts::PI);

    // `cells` — column name -> mapped value of that column's cell in
    // the current row (built first so `row.cells` can share it; see
    // the module docs for the value-mapped shape deviation from
    // master's CellTuple).
    let cells = cells_map_for(grid, row_ref)?;
    if !records.is_empty() && row < row_record_indices.len() {
        let row_map = row_map_for(
            grid,
            row,
            row_ref,
            &cells,
            records,
            row_record_indices,
            inc_rec_cells,
        )?;
        scope.push("row", row_map);
    }

    scope.push("cells", cells);
    Ok(scope)
}

/// Builds the `cells` map for one row: column name -> mapped value of
/// that column's cell (the value-mapped shape; see the module docs).
/// Shared by `build_scope_with_records` (the `cells` binding and
/// `row.cells`) and `rowAt` (issue #200). A row shorter than the
/// column model is a bounds error, exactly as before the extraction.
fn cells_map_for(grid: &Grid, row_ref: &Row) -> Result<Map, RefineError> {
    let width = grid.column_model().len();
    let mut cells = Map::new();
    for (i, name) in grid.column_model().names().iter().enumerate() {
        let value = row_ref
            .get(i)
            .map(|c| cell_to_dynamic(c.value()))
            .ok_or(RefineError::ColumnIndexOutOfBounds { index: i, len: width })?;
        cells.insert(name.as_str().into(), value);
    }
    Ok(cells)
}

/// Materializes `row.record.cells`: column name -> array of non-blank
/// values across the record's rows.
fn rec_cells_map(grid: &Grid, record: &Record) -> Result<Map, RefineError> {
    let mut rec_cells = Map::new();
    for (i, name) in grid.column_model().names().iter().enumerate() {
        let mut vals = Array::new();
        for r in record.from_row_index..=record.to_row_index {
            let rec_row = grid.row(r)?;
            if let Some(cell) = rec_row.get(i) {
                if cell_value_non_blank(cell.value()) {
                    vals.push(cell_to_dynamic(cell.value()));
                }
            }
        }
        rec_cells.insert(name.as_str().into(), Dynamic::from_array(vals));
    }
    Ok(rec_cells)
}

/// Builds the `row` map for one row — the shape `row`, `rowAt(i)`
/// (issue #200), and `cross()` expose: index, cell_count, cells,
/// columnNames, recordIndex, record, flagged, starred.
/// `row.record.cells` is only materialized when `inc_rec_cells` is
/// `true` so expressions that only read `row.index`, `row.recordIndex`,
/// or `row.cells` pay zero record-cell allocation overhead.
fn row_map_for(
    grid: &Grid,
    row: usize,
    row_ref: &Row,
    cells: &Map,
    records: &[Record],
    row_record_indices: &[usize],
    inc_rec_cells: bool,
) -> Result<Map, RefineError> {
    let mut row_map = Map::new();
    row_map.insert("index".into(), Dynamic::from(row as INT));
    row_map.insert("cell_count".into(), Dynamic::from(row_ref.len() as INT));
    // `row.cells` — master's WrappedRow.getField("cells") returns a
    // CellTuple over the current row, the same object as the
    // top-level `cells` binding, so it behaves identically to
    // `cells` here (same value-mapped shape deviation).
    row_map.insert("cells".into(), Dynamic::from_map(cells.clone()));
    // `row.columnNames` — master's WrappedRow.getField("columnNames")
    // returns project.columnModel.getColumnNames(): every column name
    // in column order (ColumnModel.generateMaps).
    row_map.insert(
        "columnNames".into(),
        Dynamic::from_array(
            grid.column_model()
                .names()
                .iter()
                .map(|n| Dynamic::from(n.clone()))
                .collect(),
        ),
    );
    // `row.recordIndex` & `row.record` — OpenRefine's
    // WrappedRow.WrappedRecord (issue #3577): master's toRowIndex is
    // EXCLUSIVE; grid::Record's to_row_index is INCLUSIVE, so
    // toRowIndex is emitted as to_row_index + 1. `row.record.cells` is
    // populated lazily only when `inc_rec_cells` is true.
    let record = &records[row_record_indices[row]];
    row_map.insert("recordIndex".into(), Dynamic::from(record.index as INT));
    let mut record_map = Map::new();
    record_map.insert("index".into(), Dynamic::from(record.index as INT));
    record_map.insert(
        "fromRowIndex".into(),
        Dynamic::from(record.from_row_index as INT),
    );
    record_map.insert(
        "toRowIndex".into(),
        Dynamic::from(record.to_row_index as INT + 1),
    );
    record_map.insert("rowCount".into(), Dynamic::from(record.row_count() as INT));
    if inc_rec_cells {
        record_map.insert(
            "cells".into(),
            Dynamic::from_map(rec_cells_map(grid, record)?),
        );
    }
    row_map.insert("record".into(), Dynamic::from_map(record_map));
    // `row.flagged` / `row.starred` — master's Row.getField surfaces
    // the public boolean flagged/starred fields (default false,
    // Row.java); row::Row mirrors them (flagged()/starred()
    // accessors, set_flagged/set_starred).
    row_map.insert("flagged".into(), Dynamic::from(row_ref.flagged()));
    row_map.insert("starred".into(), Dynamic::from(row_ref.starred()));
    Ok(row_map)
}

/// Maps a [`RefineError`] to a rhai evaluation error (the registered
/// functions' error type).
fn refine_to_eval_err(e: RefineError) -> Box<rhai::EvalAltResult> {
    e.to_string().into()
}

/// Implements `rowAt(i)` (issue #200): the [`row_map_for`] map for an
/// arbitrary 0-based row index. Out-of-range indices yield null
/// (rhai's unit); negative indices are an evaluation error with an
/// actionable message; a positive index too large for `usize`
/// (32-bit wasm) is simply out of range. Read-only by construction:
/// the returned map holds owned `Dynamic` copies, so mutating it
/// cannot affect the grid.
fn row_at_impl(
    grid: &Grid,
    records: &[Record],
    row_record_indices: &[usize],
    index: INT,
    inc_rec_cells: bool,
) -> Result<Dynamic, Box<rhai::EvalAltResult>> {
    let row = match usize::try_from(index) {
        Ok(row) => row,
        Err(_) if index < 0 => {
            return Err(format!(
                "rowAt: row index must be non-negative (0-based), got {index}"
            )
            .into());
        }
        // Positive but unrepresentable on this target: far out of range.
        Err(_) => return Ok(Dynamic::UNIT),
    };
    if row >= grid.len() {
        return Ok(Dynamic::UNIT);
    }
    let row_ref = grid.row(row).map_err(refine_to_eval_err)?;
    let cells = cells_map_for(grid, row_ref).map_err(refine_to_eval_err)?;
    let map = row_map_for(
        grid,
        row,
        row_ref,
        &cells,
        records,
        row_record_indices,
        inc_rec_cells,
    )
    .map_err(refine_to_eval_err)?;
    Ok(Dynamic::from_map(map))
}

fn err_cross_no_reg() -> Box<rhai::EvalAltResult> {
    "cross: no project lookup registry attached (use eval_with_cross or transform_column_with_cross)"
        .into()
}

/// Implements `cross(val, proj, col)` using an optional external
/// [`CrossLookupRegistry`] and an optional current-grid self-join registry.
/// Accepts either a scalar value or a `cell` map, returns read-only row
/// maps matching `row`/`rowAt`, propagates `GrelError`, and returns an
/// empty array for null keys or misses.
fn cross_impl(
    ext_reg: Option<&CrossLookupRegistry>,
    self_reg: Option<&CrossLookupRegistry>,
    val: Dynamic,
    proj: &str,
    col: &str,
    inc_rec_cells: bool,
) -> Result<Dynamic, Box<rhai::EvalAltResult>> {
    let val = if let Some(map) = val.clone().try_cast::<Map>() {
        match map.get("value") {
            Some(inner) => inner.clone(),
            None => {
                return Err(refine_to_eval_err(RefineError::Expression(
                    "cross: map argument must be a cell with a 'value' field".to_string(),
                )));
            }
        }
    } else {
        val
    };
    if val.is::<GrelError>() {
        return Ok(val);
    }
    if val.is_unit() {
        return Ok(Dynamic::from_array(Array::new()));
    }
    let reg = if proj.is_empty() {
        self_reg.ok_or_else(err_cross_no_reg)?
    } else {
        ext_reg.ok_or_else(err_cross_no_reg)?
    };
    let key = dynamic_to_cell(val).map_err(refine_to_eval_err)?;
    let (grid, idxs, (recs, row_rec_idxs)) = reg
        .lookup_with_records(proj, col, &key)
        .map_err(refine_to_eval_err)?;
    let mut out = Array::with_capacity(idxs.len());
    for row_idx in idxs {
        let row_ref = grid.row(row_idx).map_err(refine_to_eval_err)?;
        let cells = cells_map_for(&grid, row_ref).map_err(refine_to_eval_err)?;
        let map = row_map_for(
            &grid,
            row_idx,
            row_ref,
            &cells,
            &recs,
            &row_rec_idxs,
            inc_rec_cells,
        )
        .map_err(refine_to_eval_err)?;
        out.push(Dynamic::from_map(map));
    }
    Ok(Dynamic::from_array(out))
}

/// Maps a cell value to its rhai representation (see module docs).
fn cell_to_dynamic(value: &CellValue) -> Dynamic {
    match value {
        CellValue::Null => Dynamic::UNIT,
        CellValue::String(s) => Dynamic::from(s.clone()),
        CellValue::Number(n) => Dynamic::from(*n),
        CellValue::Boolean(b) => Dynamic::from(*b),
        CellValue::Date(iso) => Dynamic::from(GrelDate(iso.clone())),
        CellValue::Error(msg) => Dynamic::from(GrelError(msg.clone())),
    }
}

/// ExpressionUtils.isNonBlankData for cell values, used by the
/// `row.record.cells` construction: null, error and empty-string
/// values are blank; every other value (numbers, booleans, dates,
/// non-empty strings — including whitespace-only strings) is
/// non-blank.
fn cell_value_non_blank(value: &CellValue) -> bool {
    !matches!(value, CellValue::Null | CellValue::Error(_))
        && !matches!(value, CellValue::String(s) if s.is_empty())
}

/// Maps a recon candidate to a rhai map with the bean properties
/// OpenRefine exposes in GREL (`cell.recon.match.id`, `.name`,
/// `.types`, `.score` — ReconCandidate's getters).
fn recon_candidate_to_dynamic(c: &ReconCandidate) -> Dynamic {
    let mut m = Map::new();
    m.insert("id".into(), Dynamic::from(c.id.clone()));
    m.insert("name".into(), Dynamic::from(c.name.clone()));
    let types: Array = c.types.iter().map(|t| Dynamic::from(t.clone())).collect();
    m.insert("types".into(), Dynamic::from_array(types));
    m.insert("score".into(), Dynamic::from(c.score as FLOAT));
    Dynamic::from_map(m)
}

/// Maps a cell's recon data to the `cell.recon` map exposed to
/// expressions. OpenRefine carries a Recon object on every cell, so
/// `cell.recon.judgment` is "none" for unreconciled cells; here recon
/// is `Option<Recon>`, and a cell with no recon data at all yields a
/// map whose fields are null/empty (judgment, match, service, error
/// null; candidates an empty array) so that direct property access
/// never fails. When recon data exists the fields mirror OpenRefine:
/// judgment ("none"/"matched"/"new"/"error", the JSON spellings),
/// match (the matched candidate map or null), candidates (array of
/// candidate maps), service and error. Chained access off a null
/// field (e.g. `cell.recon.match.id` on an unmatched cell) yields
/// null via the unit getters registered in build_engine, matching
/// OpenRefine's null propagation; `.match` itself is rewritten to
/// `["match"]` because `match` is a rhai reserved keyword that cannot
/// follow a dot (see rewrite_range).
fn recon_to_dynamic(recon: Option<&Recon>, ext: Option<&CellExtData>) -> Dynamic {
    let mut m = Map::new();
    match recon {
        Some(r) => {
            m.insert("judgment".into(), Dynamic::from(r.judgment.as_str().to_owned()));
            m.insert(
                "match".into(),
                match &r.matched {
                    Some(c) => recon_candidate_to_dynamic(c),
                    None => Dynamic::UNIT,
                },
            );
            let candidates: Array = r.candidates.iter().map(recon_candidate_to_dynamic).collect();
            m.insert("candidates".into(), Dynamic::from_array(candidates));
            m.insert("service".into(), Dynamic::from(r.service.clone()));
            m.insert(
                "error".into(),
                match &r.error {
                    Some(e) => Dynamic::from(e.clone()),
                    None => Dynamic::UNIT,
                },
            );
        }
        None => {
            m.insert("judgment".into(), Dynamic::UNIT);
            m.insert("match".into(), Dynamic::UNIT);
            m.insert("candidates".into(), Dynamic::from_array(Array::new()));
            m.insert("service".into(), Dynamic::UNIT);
            m.insert("error".into(), Dynamic::UNIT);
        }
    }
    m.insert("ext".into(), ext_to_dynamic(ext));
    Dynamic::from_map(m)
}

/// Maps a cell's extended data to the `cell.recon.ext` map exposed
/// to expressions: property id -> mapped value (the same mapping
/// `cells` uses). A cell with no extended data yields an empty map,
/// so `cell.recon.ext.<property_id>` evaluates to null for missing
/// ids (rhai map semantics) instead of erroring.
///
/// Wired into `build_scope_with_records` via `recon_to_dynamic`, which inserts
/// the `"ext"` key into the recon map for every cell.
pub fn ext_to_dynamic(ext: Option<&CellExtData>) -> Dynamic {
    let mut m = Map::new();
    if let Some(ext) = ext {
        for (id, value) in ext.iter() {
            m.insert(id.into(), cell_to_dynamic(value));
        }
    }
    Dynamic::from_map(m)
}

/// Maps an rhai result back to a cell value. Arrays, maps and other
/// rhai-only types cannot be stored in a cell and are rejected.
fn dynamic_to_cell(d: Dynamic) -> Result<CellValue, RefineError> {
    if d.is_unit() {
        return Ok(CellValue::Null);
    }
    if d.is::<String>() {
        return Ok(CellValue::String(d.cast::<String>()));
    }
    if d.is::<rhai::ImmutableString>() {
        return Ok(CellValue::String(d.cast::<rhai::ImmutableString>().to_string()));
    }
    if d.is::<FLOAT>() {
        return Ok(CellValue::Number(d.cast::<FLOAT>()));
    }
    if d.is::<INT>() {
        return Ok(CellValue::Number(d.cast::<INT>() as f64));
    }
    if d.is::<bool>() {
        return Ok(CellValue::Boolean(d.cast::<bool>()));
    }
    if d.is::<GrelDate>() {
        // GrelDate values originate from Date cells or from toDate(),
        // which validates through the canonical ISO-8601 validator.
        return Ok(CellValue::Date(d.cast::<GrelDate>().0));
    }
    if d.is::<GrelError>() {
        return Ok(CellValue::Error(d.cast::<GrelError>().0));
    }
    Err(RefineError::Expression(format!(
        "expression returned a value of type '{}' which cannot be stored in a cell",
        d.type_name()
    )))
}

/// Extracts a string from a Dynamic holding an rhai string.
fn as_string(v: &Dynamic) -> Option<String> {
    if v.is::<String>() {
        Some(v.clone().cast::<String>())
    } else if v.is::<rhai::ImmutableString>() {
        Some(v.clone().cast::<rhai::ImmutableString>().to_string())
    } else {
        None
    }
}

/// Renders any Dynamic as text (used by `join` and `toString`).
///
/// Null renders as the empty string (the export-text convention);
/// dates render as their ISO string; errors as their message;
/// everything else uses rhai's `Dynamic` display, which renders
/// strings raw and floats rhai-style (integral floats keep a
/// trailing `.0`, like the JVM).
fn dynamic_to_text(d: &Dynamic) -> String {
    if d.is_unit() {
        String::new()
    } else if d.is::<GrelDate>() {
        d.clone().cast::<GrelDate>().0
    } else if d.is::<GrelError>() {
        d.clone().cast::<GrelError>().0
    } else if d.is::<GrelRegex>() {
        // Render like the literal source: /pattern/ or /pattern/i.
        let r = d.clone().cast::<GrelRegex>();
        format!(
            "/{}/{}",
            r.source,
            if r.case_insensitive { "i" } else { "" }
        )
    } else {
        d.to_string()
    }
}

/// The GREL type name of a Dynamic (mirrors `CellValue::type_name`).
fn type_name_of(v: &Dynamic) -> &'static str {
    if v.is_unit() {
        "null"
    } else if v.is::<GrelError>() {
        "error"
    } else if v.is::<GrelDate>() {
        "date"
    } else if v.is::<GrelRegex>() {
        "regex"
    } else if v.is::<bool>() {
        "boolean"
    } else if v.is::<INT>() || v.is::<FLOAT>() {
        "number"
    } else if v.is::<String>() || v.is::<rhai::ImmutableString>() {
        "string"
    } else if v.is_array() {
        "array"
    } else if v.is_map() {
        "map"
    } else {
        "unknown"
    }
}

/// Builds the rhai engine with the registered GREL function subset.
///
/// Every string function is registered with three receiver overloads:
/// the string implementation, a null-propagation overload (receiver
/// `()` returns `()`), and an error-propagation overload (receiver
/// `GrelError` returns itself). Concrete receiver types are used
/// (rather than a single `Dynamic` parameter) because concrete
/// registrations reliably shadow rhai's built-in functions of the
/// same name, and because wrong argument types then fail with a clear
/// function-not-found error.
///
/// `grid` is the `rowAt` capture (issue #200): `Some` registers
/// `rowAt` backed by one `Arc` clone of the grid plus the record
/// model; `None` skips the registration (and the clone) entirely —
/// see [`row_at_capture`]. `records` and `row_record_indices` must
/// come from the same grid as `grid`.
fn build_engine(
    grid: Option<&Grid>,
    records: &[Record],
    row_record_indices: &[usize],
    inc_rec_cells: bool,
    cross_reg: Option<&CrossLookupRegistry>,
    self_grid: Option<&Grid>,
) -> Engine {
    let mut engine = Engine::new();

    // Resource limits for untrusted expressions (see module docs).
    // Verified against the vendored rhai 1.27.0 sources
    // (src/api/limits.rs); all setters are available under rhai's
    // default features. Exceeding a limit is an evaluation error.
    engine.set_max_operations(1_000_000);
    engine.set_max_string_size(1 << 20); // 1 MiB per string, in bytes
    engine.set_max_array_size(100_000);
    engine.set_max_map_size(10_000);
    engine.set_max_call_levels(64);
    // Lazy 3-arg `if(...)` expands to a block-scoped `let` + `if`/`else`
    // (~9–10 parser depth units per level); MAX_CONTROL_DEPTH (64) still
    // rejects deeply nested controls before compilation.
    engine.set_max_expr_depths(128, 32);

    engine.register_type_with_name::<GrelDate>("GrelDate");
    engine.register_type_with_name::<GrelError>("GrelError");
    engine.register_type_with_name::<GrelRegex>("GrelRegex");

    // Backing function for /pattern/ and /pattern/i literals, which
    // the control rewriter emits as grel_regex("pattern", flag)
    // calls (see rewrite_range and the module docs). Compiles and
    // validates the pattern; a bad pattern is an evaluation error.
    engine.register_fn(
        "grel_regex",
        |source: &str, case_insensitive: bool| -> Result<GrelRegex, Box<rhai::EvalAltResult>> {
            grel_regex_impl(source, case_insensitive)
        },
    );

    // Backing function for index brackets, which the control
    // rewriter emits as `.grel_index(idx)` method calls (see
    // rewrite_range): GREL indexing semantics for every receiver
    // type. Array -> the element (bounds-checked; negative indices
    // are an error — rhai native counts from the end, a documented
    // stricter deviation), string -> a one-character string
    // (bounds-checked), map -> the value for the key (missing ->
    // null, as native). Every other receiver type is an evaluation
    // error — in particular INT, where rhai's CORE evaluator would
    // otherwise apply bit-field indexing before function resolution
    // (`1[0]` -> true; register_indexer panics for INT, so the
    // rewriter-level interception is the only fix).
    engine.register_fn(
        "grel_index",
        |arr: Array, idx: INT| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            grel_index_array_impl(&arr, idx)
        },
    );
    engine.register_fn(
        "grel_index",
        |s: &str, idx: INT| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            grel_index_str_impl(s, idx)
        },
    );
    engine.register_fn("grel_index", |map: Map, key: &str| -> Dynamic {
        map.get(key).cloned().unwrap_or(Dynamic::UNIT)
    });
    // Non-indexable receivers: an actionable evaluation error
    // instead of rhai's native behavior or a bare function-not-found.
    engine.register_fn(
        "grel_index",
        |_v: INT, _i: INT| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            Err(grel_non_indexable("number"))
        },
    );
    engine.register_fn(
        "grel_index",
        |_v: INT, _i: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            Err(grel_non_indexable("number"))
        },
    );
    engine.register_fn(
        "grel_index",
        |_v: FLOAT, _i: INT| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            Err(grel_non_indexable("number"))
        },
    );
    engine.register_fn(
        "grel_index",
        |_v: FLOAT, _i: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            Err(grel_non_indexable("number"))
        },
    );
    engine.register_fn(
        "grel_index",
        |_v: bool, _i: INT| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            Err(grel_non_indexable("boolean"))
        },
    );
    engine.register_fn(
        "grel_index",
        |_v: bool, _i: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            Err(grel_non_indexable("boolean"))
        },
    );
    engine.register_fn(
        "grel_index",
        |_v: (), _i: INT| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            Err(grel_non_indexable("null"))
        },
    );
    engine.register_fn(
        "grel_index",
        |_v: (), _i: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            Err(grel_non_indexable("null"))
        },
    );
    engine.register_fn(
        "grel_index",
        |_v: GrelDate, _i: INT| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            Err(grel_non_indexable("date"))
        },
    );
    engine.register_fn(
        "grel_index",
        |_v: GrelError, _i: INT| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            Err(grel_non_indexable("error"))
        },
    );
    engine.register_fn(
        "grel_index",
        |_v: GrelRegex, _i: INT| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            Err(grel_non_indexable("regex"))
        },
    );

    // GREL propagates null through property access (in OpenRefine,
    // null.anything is null); rhai errors on property access to ()
    // unless a getter is registered for it. Register unit getters
    // for the recon candidate bean names so chained access off a
    // null field — e.g. cell.recon.match.id on an unmatched cell —
    // yields null like OpenRefine. Map property access is unaffected
    // (maps take the index path, missing keys already yield null),
    // and non-map non-null targets still error. (`match` itself
    // cannot follow a dot in rhai — the rewriter turns .match into
    // ["match"] — so no get$match is reachable or needed.)
    // `value` was added for OpenRefine issue #1036: master's
    // CellTuple yields null for a blank cell (and for an unknown
    // column) and FieldAccessorExpr maps field access on null to
    // null, so cells["col"].value on a blank or missing column is
    // null there; without a get$value unit getter rhai raised a
    // function-not-found error here. Field access on NON-null
    // scalars still errors (documented deviation, rooted in the
    // cells-maps-to-values design — see the module docs).
    for prop in ["id", "name", "types", "score", "value"] {
        engine.register_fn(format!("get${prop}"), |_v: ()| -> Dynamic { Dynamic::UNIT });
    }

    // Unit getters for the `row`/`rowAt` map keys (issue #200):
    // chained DOT access off an out-of-range `rowAt` result (null)
    // yields null like OpenRefine's null propagation instead of a
    // property-not-found error. Map receivers are unaffected (rhai
    // routes map property access through indexing, not getters), and
    // bracket indexing off a null intermediate still errors.
    for prop in [
        "index",
        "cell_count",
        "cells",
        "columnNames",
        "record",
        "recordIndex",
        "flagged",
        "starred",
    ] {
        engine.register_fn(format!("get${prop}"), |_v: ()| -> Dynamic { Dynamic::UNIT });
    }

    // `rowAt(i)` — read-only cross-row access (OpenRefine issue
    // #200, open upstream; beyond-parity addition).
    // Returns the same map as the `row` binding for an arbitrary
    // 0-based row index; out-of-range yields null, negative indices
    // are an evaluation error. The capture is one Arc<Grid> clone per
    // engine build, paid only when the expression references `rowAt`;
    // `row.record.cells` is materialized only when `inc_rec_cells` is
    // true.
    if let Some(grid) = grid {
        let grid = std::sync::Arc::new(grid.clone());
        let records = std::sync::Arc::new(records.to_vec());
        let row_record_indices = std::sync::Arc::new(row_record_indices.to_vec());
        engine.register_fn(
            "rowAt",
            move |index: INT| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
                row_at_impl(
                    grid.as_ref(),
                    records.as_slice(),
                    row_record_indices.as_slice(),
                    index,
                    inc_rec_cells,
                )
            },
        );
    }

    // `cross(val, proj, col)` — cross-project or current-grid self-join hash
    // lookup. Empty or omitted `proj` resolves against `self_grid` (matching
    // OpenRefine's Cross.java); non-empty `proj` requires `cross_reg`.
    if cross_reg.is_some() || self_grid.is_some() {
        let ext_reg = cross_reg.map(|r| std::sync::Arc::new(r.clone()));
        let self_reg = self_grid.map(|g| {
            let mut sr = CrossLookupRegistry::new();
            sr.register_self(std::sync::Arc::new(g.clone()));
            std::sync::Arc::new(sr)
        });
        let ext2 = ext_reg.clone();
        let self2 = self_reg.clone();
        let self1 = self_reg.clone();
        engine.register_fn(
            "cross",
            move |val: Dynamic, proj: &str, col: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
                cross_impl(ext_reg.as_deref(), self_reg.as_deref(), val, proj, col, inc_rec_cells)
            },
        );
        engine.register_fn(
            "cross",
            move |val: Dynamic, proj: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
                cross_impl(ext2.as_deref(), self2.as_deref(), val, proj, "", inc_rec_cells)
            },
        );
        engine.register_fn(
            "cross",
            move |val: Dynamic| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
                cross_impl(None, self1.as_deref(), val, "", "", inc_rec_cells)
            },
        );
    } else {
        engine.register_fn(
            "cross",
            |_val: Dynamic, _proj: &str, _col: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
                Err(err_cross_no_reg())
            },
        );
        engine.register_fn(
            "cross",
            |_val: Dynamic, _proj: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
                Err(err_cross_no_reg())
            },
        );
        engine.register_fn(
            "cross",
            |_val: Dynamic| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
                Err(err_cross_no_reg())
            },
        );
    }

    // --- string functions: receiver-only -------------------------------
    engine.register_fn("trim", |s: &str| s.trim().to_string());
    engine.register_fn("trim", |_v: ()| {});
    engine.register_fn("trim", |e: GrelError| e);

    // `strip` is identical to `trim` in GREL.
    engine.register_fn("strip", |s: &str| s.trim().to_string());
    engine.register_fn("strip", |_v: ()| {});
    engine.register_fn("strip", |e: GrelError| e);

    engine.register_fn("toUppercase", |s: &str| s.to_uppercase());
    engine.register_fn("toUppercase", |_v: ()| {});
    engine.register_fn("toUppercase", |e: GrelError| e);

    engine.register_fn("toLowercase", |s: &str| s.to_lowercase());
    engine.register_fn("toLowercase", |_v: ()| {});
    engine.register_fn("toLowercase", |e: GrelError| e);

    engine.register_fn("toTitlecase", |s: &str| titlecase(s, None));
    engine.register_fn("toTitlecase", |s: &str, delimiters: &str| {
        titlecase(s, Some(delimiters))
    });
    engine.register_fn("toTitlecase", |_v: ()| {});
    engine.register_fn("toTitlecase", |_v: (), _d: &str| {});
    engine.register_fn("toTitlecase", |e: GrelError| e);
    engine.register_fn("toTitlecase", |e: GrelError, _d: &str| e);

    engine.register_fn("length", |s: &str| -> INT { s.chars().count() as INT });
    engine.register_fn("length", |a: Array| -> INT { a.len() as INT });
    engine.register_fn("length", |_v: ()| {});
    engine.register_fn("length", |e: GrelError| e);

    // --- string functions: receiver + one argument ----------------------
    engine.register_fn("contains", |s: &str, sub: &str| s.contains(sub));
    engine.register_fn("contains", |_v: (), _sub: &str| {});
    engine.register_fn("contains", |e: GrelError, _sub: &str| e);

    engine.register_fn("startsWith", |s: &str, sub: &str| s.starts_with(sub));
    engine.register_fn("startsWith", |_v: (), _sub: &str| {});
    engine.register_fn("startsWith", |e: GrelError, _sub: &str| e);

    engine.register_fn("endsWith", |s: &str, sub: &str| s.ends_with(sub));
    engine.register_fn("endsWith", |_v: (), _sub: &str| {});
    engine.register_fn("endsWith", |e: GrelError, _sub: &str| e);

    engine.register_fn("indexOf", |s: &str, sub: &str| -> INT {
        match s.find(sub) {
            // Char index (not byte index), matching substring().
            Some(byte) => s[..byte].chars().count() as INT,
            None => -1,
        }
    });
    engine.register_fn("indexOf", |_v: (), _sub: &str| {});
    engine.register_fn("indexOf", |e: GrelError, _sub: &str| e);

    engine.register_fn("split", |s: &str, sep: &str| -> Array { split_impl(s, sep, false) });
    engine.register_fn("split", |s: &str, sep: &str, preserve: bool| -> Array {
        split_impl(s, sep, preserve)
    });
    engine.register_fn("split", |_v: (), _sep: &str| {});
    engine.register_fn("split", |_v: (), _sep: &str, _p: bool| {});
    engine.register_fn("split", |e: GrelError, _sep: &str| e);
    engine.register_fn("split", |e: GrelError, _sep: &str, _p: bool| e);

    // GREL splitByLengths(s, n1, n2, ...) — SplitByLengths.java:
    // exactly one segment per length argument; each length is
    // clamped so segments never run past the end of the string,
    // non-positive lengths yield empty segments, and the uncovered
    // remainder of the string is DISCARDED (verified against the
    // canonical source). Java indexes in UTF-16 code units; like
    // substring_impl this port indexes in chars (they differ only
    // for astral characters — documented deviation). Java accepts
    // any number of lengths and treats non-number length arguments
    // as empty segments; this port registers one to three integer
    // lengths (other arities/types are a function-not-found error —
    // documented deviation). See split_by_lengths_impl.
    engine.register_fn("splitByLengths", |s: &str, a: INT| -> Array {
        split_by_lengths_impl(s, &[a])
    });
    engine.register_fn("splitByLengths", |s: &str, a: INT, b: INT| -> Array {
        split_by_lengths_impl(s, &[a, b])
    });
    engine.register_fn(
        "splitByLengths",
        |s: &str, a: INT, b: INT, c: INT| -> Array { split_by_lengths_impl(s, &[a, b, c]) },
    );
    engine.register_fn("splitByLengths", |_v: (), _a: INT| {});
    engine.register_fn("splitByLengths", |_v: (), _a: INT, _b: INT| {});
    engine.register_fn("splitByLengths", |_v: (), _a: INT, _b: INT, _c: INT| {});
    engine.register_fn("splitByLengths", |e: GrelError, _a: INT| e);
    engine.register_fn("splitByLengths", |e: GrelError, _a: INT, _b: INT| e);
    engine.register_fn("splitByLengths", |e: GrelError, _a: INT, _b: INT, _c: INT| e);

    engine.register_fn("substring", |s: &str, from: INT| -> Result<String, Box<rhai::EvalAltResult>> {
        substring_impl(s, from, None)
    });
    engine.register_fn(
        "substring",
        |s: &str, from: INT, to: INT| -> Result<String, Box<rhai::EvalAltResult>> {
            substring_impl(s, from, Some(to))
        },
    );
    engine.register_fn("substring", |_v: (), _from: INT| {});
    engine.register_fn("substring", |_v: (), _from: INT, _to: INT| {});
    engine.register_fn("substring", |e: GrelError, _from: INT| e);
    engine.register_fn("substring", |e: GrelError, _from: INT, _to: INT| e);

    // --- string functions: receiver + two arguments ---------------------
    // GREL replace() replaces ALL occurrences (literal find string;
    // regex patterns are deferred).
    engine.register_fn("replace", |s: &str, find: &str, repl: &str| s.replace(find, repl));
    engine.register_fn("replace", |_v: (), _f: &str, _r: &str| {});
    engine.register_fn("replace", |e: GrelError, _f: &str, _r: &str| e);

    // GREL chomp(s, sep): removes sep from the end of s if present,
    // otherwise returns s unchanged.
    engine.register_fn("chomp", |s: &str, sep: &str| -> String {
        s.strip_suffix(sep).unwrap_or(s).to_string()
    });
    engine.register_fn("chomp", |_v: (), _sep: &str| {});
    engine.register_fn("chomp", |e: GrelError, _sep: &str| e);

    // GREL lastIndexOf(s, sub): char index of the last occurrence of
    // sub, or -1 (an empty sub matches at the end, as in Java).
    engine.register_fn("lastIndexOf", |s: &str, sub: &str| -> INT {
        last_index_of_impl(s, sub)
    });
    engine.register_fn("lastIndexOf", |_v: (), _sub: &str| {});
    engine.register_fn("lastIndexOf", |e: GrelError, _sub: &str| e);

    // GREL replaceChars(s, find, replace): char-by-char translation
    // (commons-lang StringUtils.replaceChars semantics; see the
    // helper for the deletion rule).
    engine.register_fn("replaceChars", |s: &str, find: &str, repl: &str| -> String {
        replace_chars_impl(s, find, repl)
    });
    engine.register_fn("replaceChars", |_v: (), _f: &str, _r: &str| {});
    engine.register_fn("replaceChars", |e: GrelError, _f: &str, _r: &str| e);

    // GREL diff(s1, s2) on strings: the remainder of s2 starting at
    // the first character where it differs from s1 (commons-lang
    // StringUtils.difference).
    engine.register_fn("diff", |a: &str, b: &str| -> String { diff_impl(a, b) });
    engine.register_fn("diff", |_v: (), _b: &str| {});
    engine.register_fn("diff", |e: GrelError, _b: &str| e);

    // GREL diff(d1, d2, unit) on dates — the date branch of
    // strings/Diff.java (verified against the canonical source):
    // ChronoUnit.<unit>.between(d2, d1), i.e. d1 MINUS d2 in complete
    // units. The unit is lowercased by OpenRefine itself (so matching
    // is case-insensitive here too) and only the plural names nanos,
    // milliseconds, seconds, minutes, hours, days, weeks, months,
    // years are accepted. Time-based units (nanos..hours) truncate
    // the instant difference toward zero; days/weeks/months/years are
    // DATE-BASED in java.time (ChronoUnit.isTimeBased() is
    // compareTo(DAYS) < 0, so DAYS itself is date-based) and ignore
    // the time of day entirely. See diff_date_impl.
    engine.register_fn(
        "diff",
        |a: GrelDate, b: GrelDate, unit: &str| -> Result<INT, Box<rhai::EvalAltResult>> {
            diff_date_impl(&a.0, &b.0, unit)
        },
    );
    engine.register_fn("diff", |_v: (), _b: GrelDate, _u: &str| {});
    engine.register_fn("diff", |e: GrelError, _b: GrelDate, _u: &str| e);

    // GREL escape(s, mode) / unescape(s, mode). Supported modes
    // (case-insensitive): "html", "xml", "csv", "url", "javascript";
    // an unknown mode is an evaluation error. See escape_impl /
    // unescape_impl for the documented deviations from commons-text.
    engine.register_fn(
        "escape",
        |s: &str, mode: &str| -> Result<String, Box<rhai::EvalAltResult>> { escape_impl(s, mode) },
    );
    engine.register_fn("escape", |_v: (), _m: &str| {});
    engine.register_fn("escape", |e: GrelError, _m: &str| e);

    engine.register_fn(
        "unescape",
        |s: &str, mode: &str| -> Result<String, Box<rhai::EvalAltResult>> {
            unescape_impl(s, mode)
        },
    );
    engine.register_fn("unescape", |_v: (), _m: &str| {});
    engine.register_fn("unescape", |e: GrelError, _m: &str| e);

    // GREL normalize(s) (OpenRefine 3.10+): NFKD with combining
    // diacritical marks, modifier letters and modifier symbols
    // removed. Implemented with a generated table over the Latin
    // ranges; see normalize_impl for the documented scope.
    engine.register_fn("normalize", |s: &str| -> String { normalize_impl(s) });
    engine.register_fn("normalize", |_v: ()| {});
    engine.register_fn("normalize", |e: GrelError| e);

    // normalize(s, form) — OpenRefine issue #7430 (open upstream;
    // master's Normalize.java accepts exactly ONE argument).
    // BEYOND-PARITY addition per the owner's policy: a second
    // parameter selecting the Unicode normalization form — "nfc",
    // "nfd", "nfkc" or "nfkd", matched case-insensitively as the
    // issue proposes — via the `unicode-normalization` crate.
    // Unlike the one-argument form, the two-argument form
    // applies NO diacritics filter: it is the raw Unicode
    // normalization. The one-argument form is unchanged. An unknown
    // form is an evaluation error; a null receiver yields null.
    engine.register_fn(
        "normalize",
        |s: &str, form: &str| -> Result<String, Box<rhai::EvalAltResult>> {
            normalize_form_impl(s, form)
        },
    );
    engine.register_fn("normalize", |_v: (), _f: &str| {});
    engine.register_fn("normalize", |e: GrelError, _f: &str| e);

    // GREL cleanColumnName(s): the column-name cleaner from
    // crate::transforms (OpenRefine issue #1401 — upstream has no
    // implementation; the cleaning rules are documented on
    // clean_column_name). Exposed as a GREL function so expressions
    // can clean name-like strings; the app layer uses the same Rust
    // function (clean_column_names) for actual column renames.
    engine.register_fn("cleanColumnName", |s: &str| -> String {
        crate::transforms::clean_column_name(s)
    });
    engine.register_fn("cleanColumnName", |_v: ()| {});
    engine.register_fn("cleanColumnName", |e: GrelError| e);

    // GREL parseUri(s): parses a URI into a map of its components —
    // scheme, host, port (INT, -1 when absent), path, query,
    // authority, fragment, query_params — mirroring OpenRefine's
    // ParseUri.java, including its quirk of reading query_params
    // out of the fragment's '?' part rather than the real query.
    // Hand-rolled (see parse_uri_impl for why not the url crate)
    // with documented deviations; an invalid URI is an evaluation
    // error (Java: an EvalError value).
    engine.register_fn("parseUri", |s: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
        parse_uri_impl(s)
    });
    engine.register_fn("parseUri", |_v: ()| {});
    engine.register_fn("parseUri", |e: GrelError| e);

    // GREL toNumber(o): numbers pass through unchanged; strings parse
    // as an integer when they contain no '.' (Java Long semantics,
    // kept as INT so they render without a trailing .0) and as a
    // double otherwise; unparseable strings are an evaluation error.
    engine.register_fn(
        "toNumber",
        |s: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> { to_number_impl(s) },
    );
    engine.register_fn("toNumber", |n: INT| -> Dynamic { Dynamic::from(n) });
    engine.register_fn("toNumber", |n: FLOAT| -> Dynamic { Dynamic::from(n) });
    engine.register_fn("toNumber", |_v: ()| {});
    engine.register_fn("toNumber", |e: GrelError| e);

    // GREL smartSplit(s, sep?): splits on a delimiter, honoring
    // double-quoted sections. Delimiter: `sep` when given
    // (multi-character allowed), else a tab when s contains one,
    // else a comma. See smart_split_impl for the supported subset
    // and documented deviations from OpenRefine's univocity parser.
    engine.register_fn(
        "smartSplit",
        |s: &str| -> Result<Array, Box<rhai::EvalAltResult>> { smart_split_impl(s, None) },
    );
    engine.register_fn(
        "smartSplit",
        |s: &str, sep: &str| -> Result<Array, Box<rhai::EvalAltResult>> {
            smart_split_impl(s, Some(sep))
        },
    );
    engine.register_fn("smartSplit", |_v: ()| {});
    engine.register_fn("smartSplit", |_v: (), _sep: &str| {});
    engine.register_fn("smartSplit", |e: GrelError| e);
    engine.register_fn("smartSplit", |e: GrelError, _sep: &str| e);

    // GREL partition(s, fragment, omitFragment?) / rpartition: splits
    // around the first (last) occurrence of a string fragment.
    // Regex fragments are deferred (OpenRefine also accepts a regex
    // Pattern here). Returns a 3-element (or 2-element when omitting)
    // array; see partition_impl.
    engine.register_fn(
        "partition",
        |s: &str, frag: &str| -> Array { partition_impl(s, frag, false, false) },
    );
    engine.register_fn(
        "partition",
        |s: &str, frag: &str, omit: bool| -> Array { partition_impl(s, frag, omit, false) },
    );
    engine.register_fn("partition", |_v: (), _f: &str| {});
    engine.register_fn("partition", |_v: (), _f: &str, _o: bool| {});
    engine.register_fn("partition", |e: GrelError, _f: &str| e);
    engine.register_fn("partition", |e: GrelError, _f: &str, _o: bool| e);
    engine.register_fn(
        "rpartition",
        |s: &str, frag: &str| -> Array { partition_impl(s, frag, false, true) },
    );
    engine.register_fn(
        "rpartition",
        |s: &str, frag: &str, omit: bool| -> Array { partition_impl(s, frag, omit, true) },
    );
    engine.register_fn("rpartition", |_v: (), _f: &str| {});
    engine.register_fn("rpartition", |_v: (), _f: &str, _o: bool| {});
    engine.register_fn("rpartition", |e: GrelError, _f: &str| e);
    engine.register_fn("rpartition", |e: GrelError, _f: &str, _o: bool| e);

    // GREL replaceEach(s, searchArray, replaceArrayOrString): repeated
    // simultaneous replacement, following commons-lang3
    // StringUtils.replaceEachRepeatedly as wrapped by OpenRefine's
    // ReplaceEach (including its quirk of filling the WHOLE replace
    // array with the last element when it is shorter than the search
    // array). See replace_each_impl.
    engine.register_fn(
        "replaceEach",
        |s: &str, search: Array, replace: Array| -> Result<String, Box<rhai::EvalAltResult>> {
            replace_each_impl(s, &search, Some(&replace), None)
        },
    );
    engine.register_fn(
        "replaceEach",
        |s: &str, search: Array, replace: &str| -> Result<String, Box<rhai::EvalAltResult>> {
            replace_each_impl(s, &search, None, Some(replace))
        },
    );
    engine.register_fn("replaceEach", |_v: (), _s: Array, _r: Array| {});
    engine.register_fn("replaceEach", |_v: (), _s: Array, _r: &str| {});
    engine.register_fn("replaceEach", |e: GrelError, _s: Array, _r: Array| e);
    engine.register_fn("replaceEach", |e: GrelError, _s: Array, _r: &str| e);

    // --- regex-accepting functions (regex literals) ---------------------
    // GREL match(s, p): FULL-match semantics (Java Matcher.matches());
    // returns an array of the capture groups, or null when the whole
    // string does not match. A plain-string pattern is compiled as a
    // regex too, exactly like OpenRefine's Match.java. NOTE: `match`
    // is a rhai keyword, so the rewriter renames match(...) calls to
    // grel_match(...) (see rewrite_range).
    engine.register_fn(
        "grel_match",
        |s: &str, p: GrelRegex| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            match_impl(s, &p.source, p.case_insensitive)
        },
    );
    engine.register_fn(
        "grel_match",
        |s: &str, p: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> { match_impl(s, p, false) },
    );
    engine.register_fn("grel_match", |_v: (), _p: GrelRegex| {});
    engine.register_fn("grel_match", |_v: (), _p: &str| {});
    engine.register_fn("grel_match", |e: GrelError, _p: GrelRegex| e);
    engine.register_fn("grel_match", |e: GrelError, _p: &str| e);

    // GREL find(s, p): with a regex, all non-overlapping matches
    // (Java Matcher.find() loop); with a plain string, every
    // (possibly overlapping) occurrence, returning the search string
    // itself per occurrence — Find.java advances the index by one
    // char, so overlaps count.
    engine.register_fn(
        "find",
        |s: &str, p: GrelRegex| -> Array { find_regex_impl(s, &p.compiled) },
    );
    engine.register_fn(
        "find",
        |s: &str, p: &str| -> Result<Array, Box<rhai::EvalAltResult>> { find_string_impl(s, p) },
    );
    engine.register_fn("find", |_v: (), _p: GrelRegex| {});
    engine.register_fn("find", |_v: (), _p: &str| {});
    engine.register_fn("find", |e: GrelError, _p: GrelRegex| e);
    engine.register_fn("find", |e: GrelError, _p: &str| e);

    // GREL split(s, regex, preserve?) — Split.java's Pattern branch:
    // trailing empty tokens are discarded (Java's limit=0 split) and
    // empty tokens are filtered out unless preserve is set.
    engine.register_fn(
        "split",
        |s: &str, sep: GrelRegex| -> Array { split_regex_impl(s, &sep.compiled, false) },
    );
    engine.register_fn(
        "split",
        |s: &str, sep: GrelRegex, preserve: bool| -> Array {
            split_regex_impl(s, &sep.compiled, preserve)
        },
    );
    engine.register_fn("split", |_v: (), _sep: GrelRegex| {});
    engine.register_fn("split", |_v: (), _sep: GrelRegex, _p: bool| {});
    engine.register_fn("split", |e: GrelError, _sep: GrelRegex| e);
    engine.register_fn("split", |e: GrelError, _sep: GrelRegex, _p: bool| e);

    // GREL replace(s, regex, replacement) — Replace.java's Pattern
    // branch: Matcher.replaceAll with $group references in the
    // replacement (see replace_regex_impl for documented syntax
    // differences vs Java).
    engine.register_fn(
        "replace",
        |s: &str, find: GrelRegex, repl: &str| -> String {
            replace_regex_impl(s, &find.compiled, repl)
        },
    );
    engine.register_fn("replace", |_v: (), _f: GrelRegex, _r: &str| {});
    engine.register_fn("replace", |e: GrelError, _f: GrelRegex, _r: &str| e);

    // GREL partition/rpartition with a regex fragment — Partition.java
    // / RPartition.java's Pattern branch: the first (last)
    // matcher.find() span splits the string, with the same array
    // shapes as the string-fragment form.
    engine.register_fn(
        "partition",
        |s: &str, frag: GrelRegex| -> Array { partition_regex_impl(s, &frag.compiled, false, false) },
    );
    engine.register_fn(
        "partition",
        |s: &str, frag: GrelRegex, omit: bool| -> Array {
            partition_regex_impl(s, &frag.compiled, omit, false)
        },
    );
    engine.register_fn("partition", |_v: (), _f: GrelRegex| {});
    engine.register_fn("partition", |_v: (), _f: GrelRegex, _o: bool| {});
    engine.register_fn("partition", |e: GrelError, _f: GrelRegex| e);
    engine.register_fn("partition", |e: GrelError, _f: GrelRegex, _o: bool| e);
    engine.register_fn(
        "rpartition",
        |s: &str, frag: GrelRegex| -> Array { partition_regex_impl(s, &frag.compiled, false, true) },
    );
    engine.register_fn(
        "rpartition",
        |s: &str, frag: GrelRegex, omit: bool| -> Array {
            partition_regex_impl(s, &frag.compiled, omit, true)
        },
    );
    engine.register_fn("rpartition", |_v: (), _f: GrelRegex| {});
    engine.register_fn("rpartition", |_v: (), _f: GrelRegex, _o: bool| {});
    engine.register_fn("rpartition", |e: GrelError, _f: GrelRegex| e);
    engine.register_fn("rpartition", |e: GrelError, _f: GrelRegex, _o: bool| e);

    // GREL unicode(s) — one entry per Unicode code point of the
    // string rendering of the receiver. DEVIATION (OpenRefine issue
    // #8076): master's Unicode.java iterates UTF-16 indices (an
    // astral character yields its full code point at the
    // high-surrogate index AND the low-surrogate value at the next
    // index); per the issue we iterate code points (see
    // unicode_impl). Null receiver returns null, as in OpenRefine.
    engine.register_fn("unicode", |s: &str| -> Array { unicode_impl(s) });
    engine.register_fn("unicode", |n: INT| -> Array { unicode_impl(&n.to_string()) });
    engine.register_fn("unicode", |n: FLOAT| -> Array {
        unicode_impl(&dynamic_to_text(&Dynamic::from(n)))
    });
    engine.register_fn("unicode", |b: bool| -> Array {
        unicode_impl(if b { "true" } else { "false" })
    });
    engine.register_fn("unicode", |d: GrelDate| -> Array { unicode_impl(&d.0) });
    engine.register_fn("unicode", |_v: ()| {});
    engine.register_fn("unicode", |e: GrelError| e);

    // GREL unicodeType(s) — one entry per Unicode code point, each
    // the Java Character.getType name (see unicode_type_impl).
    // DEVIATION (OpenRefine issue #8076): master's UnicodeType.java
    // iterates UTF-16 code units (surrogate-pair quirk); per the
    // issue we iterate code points. Non-string scalars are
    // stringified first, as in OpenRefine; a null receiver returns
    // null, as in OpenRefine.
    engine.register_fn("unicodeType", |s: &str| -> Array { unicode_type_impl(s) });
    engine.register_fn("unicodeType", |n: INT| -> Array {
        unicode_type_impl(&n.to_string())
    });
    engine.register_fn("unicodeType", |n: FLOAT| -> Array {
        unicode_type_impl(&dynamic_to_text(&Dynamic::from(n)))
    });
    engine.register_fn("unicodeType", |b: bool| -> Array {
        unicode_type_impl(if b { "true" } else { "false" })
    });
    engine.register_fn("unicodeType", |d: GrelDate| -> Array { unicode_type_impl(&d.0) });
    engine.register_fn("unicodeType", |_v: ()| {});
    engine.register_fn("unicodeType", |e: GrelError| e);

    // GREL splitByCharType(s) — SplitByCharType.java delegates to
    // commons-lang3 StringUtils.splitByCharacterType: maximal runs of
    // UTF-16 code units sharing a Character.getType category (see
    // split_by_char_type_impl). Non-string scalars are stringified
    // first, as in OpenRefine. A null receiver returns null here;
    // OpenRefine raises an EvalError (documented deviation).
    engine.register_fn("splitByCharType", |s: &str| -> Array {
        split_by_char_type_impl(s)
    });
    engine.register_fn("splitByCharType", |n: INT| -> Array {
        split_by_char_type_impl(&n.to_string())
    });
    engine.register_fn("splitByCharType", |n: FLOAT| -> Array {
        split_by_char_type_impl(&dynamic_to_text(&Dynamic::from(n)))
    });
    engine.register_fn("splitByCharType", |b: bool| -> Array {
        split_by_char_type_impl(if b { "true" } else { "false" })
    });
    engine.register_fn("splitByCharType", |d: GrelDate| -> Array {
        split_by_char_type_impl(&d.0)
    });
    engine.register_fn("splitByCharType", |_v: ()| {});
    engine.register_fn("splitByCharType", |e: GrelError| e);

    // GREL zip(a, b, ...) — Zip.java: an array of arrays pairing the
    // i-th elements, stopping at the shortest input. Registered for
    // two and three array arguments (OpenRefine accepts any number
    // >= 2; other arities are a function-not-found error here).
    engine.register_fn("zip", |a: Array, b: Array| -> Array { zip_impl(&[a, b]) });
    engine.register_fn("zip", |a: Array, b: Array, c: Array| -> Array {
        zip_impl(&[a, b, c])
    });
    engine.register_fn("zip", |_v: (), _b: Array| {});
    engine.register_fn("zip", |_v: (), _b: Array, _c: Array| {});
    engine.register_fn("zip", |e: GrelError, _b: Array| e);
    engine.register_fn("zip", |e: GrelError, _b: Array, _c: Array| e);

    // GREL timeSinceUnixEpochToDate(n, unit?) — converts epoch
    // seconds (default), milliseconds or microseconds to a date.
    // The unit name is lowercased by OpenRefine itself
    // (TimeSinceUnixEpochToDate.java calls toLowerCase()), so it
    // stays case-insensitive here deliberately. Sub-second precision
    // is truncated (this date type has second precision). Java
    // casts the argument to long, so only integer receivers are
    // accepted (a FLOAT receiver is a function-not-found error here,
    // where Java throws ClassCastException — same error class).
    engine.register_fn(
        "timeSinceUnixEpochToDate",
        |n: INT| -> Result<GrelDate, Box<rhai::EvalAltResult>> { time_since_impl(n, None) },
    );
    engine.register_fn(
        "timeSinceUnixEpochToDate",
        |n: INT, unit: &str| -> Result<GrelDate, Box<rhai::EvalAltResult>> {
            time_since_impl(n, Some(unit))
        },
    );
    engine.register_fn("timeSinceUnixEpochToDate", |_v: ()| {});
    engine.register_fn("timeSinceUnixEpochToDate", |_v: (), _u: &str| {});
    engine.register_fn("timeSinceUnixEpochToDate", |e: GrelError| e);
    engine.register_fn("timeSinceUnixEpochToDate", |e: GrelError, _u: &str| e);

    // --- hashing and encoding (md-5 / sha1 / data-encoding crates) ------
    // GREL md5(o) / sha1(o): lowercase hex digests of the string
    // rendering of o (OpenRefine hashes o.toString(); strings hash
    // their own bytes). Null and error receivers follow the standard
    // overloads below.
    engine.register_fn("md5", |s: &str| -> String { md5_hex(s.as_bytes()) });
    engine.register_fn("md5", |n: INT| -> String { md5_hex(n.to_string().as_bytes()) });
    engine.register_fn("md5", |n: FLOAT| -> String {
        md5_hex(dynamic_to_text(&Dynamic::from(n)).as_bytes())
    });
    engine.register_fn("md5", |b: bool| -> String {
        md5_hex(if b { b"true".as_slice() } else { b"false".as_slice() })
    });
    engine.register_fn("md5", |d: GrelDate| -> String { md5_hex(d.0.as_bytes()) });
    engine.register_fn("md5", |_v: ()| {});
    engine.register_fn("md5", |e: GrelError| e);
    engine.register_fn("sha1", |s: &str| -> String { sha1_hex(s.as_bytes()) });
    engine.register_fn("sha1", |n: INT| -> String { sha1_hex(n.to_string().as_bytes()) });
    engine.register_fn("sha1", |n: FLOAT| -> String {
        sha1_hex(dynamic_to_text(&Dynamic::from(n)).as_bytes())
    });
    engine.register_fn("sha1", |b: bool| -> String {
        sha1_hex(if b { b"true".as_slice() } else { b"false".as_slice() })
    });
    engine.register_fn("sha1", |d: GrelDate| -> String { sha1_hex(d.0.as_bytes()) });
    engine.register_fn("sha1", |_v: ()| {});
    engine.register_fn("sha1", |e: GrelError| e);

    // GREL encode(s, encoding) / decode(s, encoding): Guava
    // BaseEncoding modes base16, base32, base32hex, base64, base64url
    // (all padded, as in Guava — including base64url, which keeps '='
    // padding). Mode names are matched CASE-SENSITIVELY, exactly like
    // OpenRefine's switch (verified against the canonical
    // Encode.java/Decode.java). Decoding malformed input is an
    // evaluation error (data-encoding is strict; minor leniency
    // differences vs Guava are possible). Note: unlike these modes,
    // escape/unescape modes ARE lowercased by OpenRefine itself
    // (Escape.java calls toLowerCase()), so those stay
    // case-insensitive here deliberately.
    engine.register_fn(
        "encode",
        |s: &str, encoding: &str| -> Result<String, Box<rhai::EvalAltResult>> {
            encode_impl(s, encoding)
        },
    );
    engine.register_fn("encode", |_v: (), _e: &str| {});
    engine.register_fn("encode", |e: GrelError, _encoding: &str| e);
    engine.register_fn(
        "decode",
        |s: &str, encoding: &str| -> Result<String, Box<rhai::EvalAltResult>> {
            decode_impl(s, encoding)
        },
    );
    engine.register_fn("decode", |_v: (), _e: &str| {});
    engine.register_fn("decode", |e: GrelError, _encoding: &str| e);

    // --- array functions ------------------------------------------------
    engine.register_fn("join", |a: Array, sep: &str| -> String {
        a.iter().map(dynamic_to_text).collect::<Vec<_>>().join(sep)
    });
    engine.register_fn("join", |_v: (), _sep: &str| {});
    engine.register_fn("join", |e: GrelError, _sep: &str| e);

    // join(a, sep, format) — OpenRefine issue #4962 (open upstream;
    // master's Join accepts exactly two arguments). BEYOND-PARITY
    // addition per owner policy: the optional third argument formats
    // EACH element exactly as the second argument of toString does
    // (to_string_with_format: the java.time pattern subset for dates,
    // the String.format subset for numbers — including the 0/- flags
    // and width added for this issue, e.g. the issue's example
    // [1,2,3].join(":", "%02d") -> "01:02:03"), then joins with sep.
    // Every element must be a date or a number when a format is
    // given — the same restriction as toString's two-argument form,
    // which master also enforces with an EvalError (ToString.java).
    // Empty array -> ""; null receiver -> null; error value
    // propagates.
    engine.register_fn(
        "join",
        |a: Array, sep: &str, format: &str| -> Result<String, Box<rhai::EvalAltResult>> {
            join_with_format_impl(&a, sep, format)
        },
    );
    engine.register_fn("join", |_v: (), _sep: &str, _f: &str| {});
    engine.register_fn("join", |e: GrelError, _sep: &str, _f: &str| e);

    // `sort` returns a new sorted array (GREL semantics) and shadows
    // rhai's mutating built-in `sort`; same for `reverse`.
    engine.register_fn("sort", |a: Array| -> Array {
        let mut v = a;
        v.sort_by(compare_dynamic);
        v
    });
    engine.register_fn("sort", |_v: ()| {});
    engine.register_fn("sort", |e: GrelError| e);

    engine.register_fn("reverse", |a: Array| -> Array {
        a.iter().rev().cloned().collect()
    });
    engine.register_fn("reverse", |_v: ()| {});
    engine.register_fn("reverse", |e: GrelError| e);

    engine.register_fn("uniques", |a: Array| -> Array { uniques_impl(&a) });
    engine.register_fn("uniques", |_v: ()| {});
    engine.register_fn("uniques", |e: GrelError| e);

    // any(array) / all(array) — OpenRefine issue #7636 (open
    // upstream; master has NO Any/All function). BEYOND-PARITY
    // addition per the owner's beyond-parity policy. Python-style:
    // `any` is true when at least one element is truthy, `all` when
    // every element is truthy, where truthiness is
    // Not.objectToBoolean (null -> false, boolean -> itself,
    // anything else -> true only for the string "true"
    // case-insensitively) — the same coercion `and`/`or` apply to
    // their third and later arguments. Empty array: any([]) = false,
    // all([]) = true (the Python convention the issue proposes).
    // A null receiver yields null (engine-wide convention); an error
    // value propagates; a non-array receiver is a function-not-found
    // error. (rhai's own built-in `all` takes a filter closure — a
    // different arity — so the one-argument overload coexists with
    // it; rhai has no built-in `any`.)
    engine.register_fn("any", |a: Array| -> bool {
        a.iter().any(object_to_boolean)
    });
    engine.register_fn("any", |_v: ()| {});
    engine.register_fn("any", |e: GrelError| e);
    engine.register_fn("all", |a: Array| -> bool {
        a.iter().all(object_to_boolean)
    });
    engine.register_fn("all", |_v: ()| {});
    engine.register_fn("all", |e: GrelError| e);

    // `get`: array index or map key; out-of-range/missing -> null.
    engine.register_fn("get", |a: Array, i: INT| -> Dynamic {
        if i < 0 {
            Dynamic::UNIT
        } else {
            a.get(i as usize).cloned().unwrap_or(Dynamic::UNIT)
        }
    });
    engine.register_fn("get", |m: Map, key: &str| -> Dynamic {
        m.get(key).cloned().unwrap_or(Dynamic::UNIT)
    });
    engine.register_fn("get", |_v: (), _i: INT| {});
    engine.register_fn("get", |_v: (), _k: &str| {});
    engine.register_fn("get", |e: GrelError, _i: INT| e);
    engine.register_fn("get", |e: GrelError, _k: &str| e);

    // GREL hasField(o, name) — HasField.java: true when o is a map
    // containing the key (OpenRefine checks HasFields beans and
    // Jackson ObjectNodes); false for anything else, INCLUDING null
    // (verified against the canonical source — null is false, not an
    // error), so this takes a Dynamic rather than null-propagating.
    engine.register_fn("hasField", |v: Dynamic, name: &str| -> bool {
        v.is_map() && v.clone().cast::<Map>().contains_key(name)
    });

    // GREL jsonize(o) / parseJson(s) — Jsonize.java / ParseJson.java.
    // jsonize takes a Dynamic so null serializes as the string "null"
    // exactly like Jsonize.java (Jackson writeValueAsString(null))
    // — it deliberately does NOT null-propagate. See jsonize_impl for
    // the ported Jackson default-pretty-printer format and its
    // documented deviations, and parse_json_impl for the serde_json
    // based parser.
    engine.register_fn("jsonize", |v: Dynamic| -> Result<String, Box<rhai::EvalAltResult>> {
        jsonize_impl(&v)
    });
    engine.register_fn("parseJson", |s: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
        parse_json_impl(s)
    });
    // ParseJson.java returns null for a null argument.
    engine.register_fn("parseJson", |_v: ()| {});
    engine.register_fn("parseJson", |e: GrelError| e);

    // GREL getFields(o) — requested by OpenRefine issue #2186, which
    // is still open upstream (OpenRefine master has no
    // implementation), so the semantics are designed from the
    // issue's requested behavior; see get_fields_impl. The receiver
    // is Dynamic (like jsonize) so null and error values are handled
    // inside the impl.
    engine.register_fn("getFields", |v: Dynamic| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
        get_fields_impl(&v)
    });

    engine.register_fn("slice", |a: Array, from: INT| -> Result<Array, Box<rhai::EvalAltResult>> {
        slice_impl(&a, from, None)
    });
    engine.register_fn(
        "slice",
        |a: Array, from: INT, to: INT| -> Result<Array, Box<rhai::EvalAltResult>> {
            slice_impl(&a, from, Some(to))
        },
    );
    engine.register_fn("slice", |_v: (), _f: INT| {});
    engine.register_fn("slice", |_v: (), _f: INT, _t: INT| {});
    engine.register_fn("slice", |e: GrelError, _f: INT| e);
    engine.register_fn("slice", |e: GrelError, _f: INT, _t: INT| e);

    // GREL get(s, from) / get(s, from, to) on strings: like
    // substring, but the two-argument form returns the single
    // character at `from`. Indices clamp into range like
    // OpenRefine's Get.java (negative counts from the end), except
    // the single-character form at/past the end, which is an
    // evaluation error (Java's substring(start, start + 1) throws).
    // Null/error receivers with INT arguments are already covered by
    // the array overloads registered above.
    engine.register_fn(
        "get",
        |s: &str, from: INT| -> Result<String, Box<rhai::EvalAltResult>> {
            get_string_impl(s, from, None)
        },
    );
    engine.register_fn(
        "get",
        |s: &str, from: INT, to: INT| -> Result<String, Box<rhai::EvalAltResult>> {
            get_string_impl(s, from, Some(to))
        },
    );
    engine.register_fn("get", |_v: (), _f: INT, _t: INT| {});
    engine.register_fn("get", |e: GrelError, _f: INT, _t: INT| e);

    // GREL slice(s, from, to) on strings is identical to substring.
    // Null/error receivers are already covered by the array
    // overloads above (same argument types).
    engine.register_fn(
        "slice",
        |s: &str, from: INT| -> Result<String, Box<rhai::EvalAltResult>> {
            substring_impl(s, from, None)
        },
    );
    engine.register_fn(
        "slice",
        |s: &str, from: INT, to: INT| -> Result<String, Box<rhai::EvalAltResult>> {
            substring_impl(s, from, Some(to))
        },
    );

    // GREL sum(a): the sum of the numbers in the array; non-numeric
    // elements are ignored (OpenRefine's Sum).
    engine.register_fn("sum", |a: Array| -> FLOAT { sum_impl(&a) });
    engine.register_fn("sum", |_v: ()| {});
    engine.register_fn("sum", |e: GrelError| e);

    // GREL inArray(a, s): whether the array contains the string s.
    // No type conversion: [1, 2, 3].inArray("3") is false (OpenRefine
    // requires the searched value to be a string and compares with
    // Java equals).
    engine.register_fn("inArray", |a: Array, s: &str| -> bool {
        a.iter().any(|d| as_string(d).as_deref() == Some(s))
    });
    engine.register_fn("inArray", |_v: (), _s: &str| {});
    engine.register_fn("inArray", |e: GrelError, _s: &str| e);

    // --- date functions -------------------------------------------------
    engine.register_fn("toDate", |s: &str| -> Result<GrelDate, Box<rhai::EvalAltResult>> {
        parse_date(s)
    });
    // GREL toDate(s, month_first): pins the slash-date field order —
    // OpenRefine ToDate.java's Boolean second argument and the
    // maintainers' recommended answer to issue #3020. true = MM/DD/YYYY
    // (the 1-arg default), false = DD/MM/YYYY. A failed order is an
    // error; the order is never re-guessed per cell.
    engine.register_fn(
        "toDate",
        |s: &str, month_first: bool| -> Result<GrelDate, Box<rhai::EvalAltResult>> {
            parse_date_with_order(s, month_first)
        },
    );
    engine.register_fn("toDate", |_v: (), _m: bool| {});
    engine.register_fn("toDate", |e: GrelError, _m: bool| e);
    // Master ToDate.java returns date values unchanged ("if arg0
    // instanceof OffsetDateTime return arg0"), ignoring any further
    // arguments; these overloads mirror that idempotent passthrough.
    engine.register_fn("toDate", |d: GrelDate| -> GrelDate { d });
    engine.register_fn("toDate", |d: GrelDate, _m: bool| -> GrelDate { d });
    engine.register_fn("toDate", |_v: ()| {});
    engine.register_fn("toDate", |e: GrelError| e);

    engine.register_fn(
        "datePart",
        |d: GrelDate, unit: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            date_part(&d.0, unit)
        },
    );
    engine.register_fn("datePart", |_v: (), _u: &str| {});
    engine.register_fn("datePart", |e: GrelError, _u: &str| e);

    // GREL inc(date, amount, unit): date arithmetic with Java
    // OffsetDateTime semantics (day-of-month clamping on
    // month/year overflow). See inc_impl. FLOAT amounts truncate
    // toward zero like Java's intValue().
    engine.register_fn(
        "inc",
        |d: GrelDate, n: INT, unit: &str| -> Result<GrelDate, Box<rhai::EvalAltResult>> {
            inc_impl(&d.0, n, unit)
        },
    );
    engine.register_fn(
        "inc",
        |d: GrelDate, n: FLOAT, unit: &str| -> Result<GrelDate, Box<rhai::EvalAltResult>> {
            inc_impl(&d.0, n as INT, unit)
        },
    );
    engine.register_fn("inc", |_v: (), _n: INT, _u: &str| {});
    engine.register_fn("inc", |_v: (), _n: FLOAT, _u: &str| {});
    engine.register_fn("inc", |e: GrelError, _n: INT, _u: &str| e);
    engine.register_fn("inc", |e: GrelError, _n: FLOAT, _u: &str| e);

    // Date <-> string concatenation (rhai natively supports
    // string <-> number concatenation, but not custom types).
    engine.register_fn("+", |s: &str, d: GrelDate| format!("{s}{}", d.0));
    engine.register_fn("+", |d: GrelDate, s: &str| format!("{}{s}", d.0));

    // --- math ------------------------------------------------------------
    // `mod` for the INT/FLOAT operand combinations; a zero divisor is
    // an evaluation error. Null receivers are not overloaded: arithmetic
    // on null is an error, matching rhai's native operators.
    engine.register_fn("mod", |a: INT, b: INT| -> Result<INT, Box<rhai::EvalAltResult>> {
        if b == 0 {
            Err("mod: divisor is zero".into())
        } else {
            Ok(a.wrapping_rem(b))
        }
    });
    engine.register_fn("mod", |a: FLOAT, b: FLOAT| -> Result<FLOAT, Box<rhai::EvalAltResult>> {
        if b == 0.0 {
            Err("mod: divisor is zero".into())
        } else {
            Ok(a % b)
        }
    });
    engine.register_fn("mod", |a: INT, b: FLOAT| -> Result<FLOAT, Box<rhai::EvalAltResult>> {
        if b == 0.0 {
            Err("mod: divisor is zero".into())
        } else {
            Ok((a as FLOAT) % b)
        }
    });
    engine.register_fn("mod", |a: FLOAT, b: INT| -> Result<FLOAT, Box<rhai::EvalAltResult>> {
        if b == 0 {
            Err("mod: divisor is zero".into())
        } else {
            Ok(a % (b as FLOAT))
        }
    });
    engine.register_fn("mod", |e: GrelError, _b: INT| e);
    engine.register_fn("mod", |e: GrelError, _b: FLOAT| e);

    // GREL math functions, following OpenRefine's Java
    // implementations (see the helpers for the exact semantics):
    // abs/exp/ln/log/pow work on doubles; floor/ceil/round return
    // Java longs (INT here); round rounds half towards positive
    // infinity like Math.round; min/max are binary and propagate
    // NaN like Math.min/Math.max; log is base 10. Like `mod`, these
    // do not null-propagate (arithmetic on null is an error) but
    // error receivers propagate. Registering these shadows rhai's
    // native functions of the same name and signature, which is
    // intended: the GREL semantics above take precedence.
    engine.register_fn("abs", |x: INT| -> FLOAT { (x as FLOAT).abs() });
    engine.register_fn("abs", |x: FLOAT| -> FLOAT { x.abs() });
    engine.register_fn("abs", |e: GrelError| e);

    engine.register_fn("round", |x: INT| -> INT { x });
    engine.register_fn("round", |x: FLOAT| -> INT { java_round(x) });
    engine.register_fn("round", |e: GrelError| e);

    engine.register_fn("floor", |x: INT| -> INT { x });
    engine.register_fn("floor", |x: FLOAT| -> INT { x.floor() as INT });
    engine.register_fn("floor", |e: GrelError| e);

    // GREL's name is `ceil` (rhai's native function is `ceiling`).
    engine.register_fn("ceil", |x: INT| -> INT { x });
    engine.register_fn("ceil", |x: FLOAT| -> INT { x.ceil() as INT });
    engine.register_fn("ceil", |e: GrelError| e);

    engine.register_fn("min", |a: INT, b: INT| -> FLOAT { java_min(a as FLOAT, b as FLOAT) });
    engine.register_fn("min", |a: INT, b: FLOAT| -> FLOAT { java_min(a as FLOAT, b) });
    engine.register_fn("min", |a: FLOAT, b: INT| -> FLOAT { java_min(a, b as FLOAT) });
    engine.register_fn("min", |a: FLOAT, b: FLOAT| -> FLOAT { java_min(a, b) });
    engine.register_fn("min", |e: GrelError, _b: INT| e);
    engine.register_fn("min", |e: GrelError, _b: FLOAT| e);

    engine.register_fn("max", |a: INT, b: INT| -> FLOAT { java_max(a as FLOAT, b as FLOAT) });
    engine.register_fn("max", |a: INT, b: FLOAT| -> FLOAT { java_max(a as FLOAT, b) });
    engine.register_fn("max", |a: FLOAT, b: INT| -> FLOAT { java_max(a, b as FLOAT) });
    engine.register_fn("max", |a: FLOAT, b: FLOAT| -> FLOAT { java_max(a, b) });
    engine.register_fn("max", |e: GrelError, _b: INT| e);
    engine.register_fn("max", |e: GrelError, _b: FLOAT| e);

    engine.register_fn("pow", |a: INT, b: INT| -> FLOAT { (a as FLOAT).powf(b as FLOAT) });
    engine.register_fn("pow", |a: INT, b: FLOAT| -> FLOAT { (a as FLOAT).powf(b) });
    engine.register_fn("pow", |a: FLOAT, b: INT| -> FLOAT { a.powf(b as FLOAT) });
    engine.register_fn("pow", |a: FLOAT, b: FLOAT| -> FLOAT { a.powf(b) });
    engine.register_fn("pow", |e: GrelError, _b: INT| e);
    engine.register_fn("pow", |e: GrelError, _b: FLOAT| e);

    // OpenRefine has no sqrt (its docs recommend pow(x, 0.5)); it is
    // registered here as a convenience matching rhai's native sqrt.
    engine.register_fn("sqrt", |x: INT| -> FLOAT { (x as FLOAT).sqrt() });
    engine.register_fn("sqrt", |x: FLOAT| -> FLOAT { x.sqrt() });
    engine.register_fn("sqrt", |e: GrelError| e);

    // GREL log(n) is base 10 (Java Math.log10), one argument —
    // distinct from rhai's native two-argument log(x, base).
    engine.register_fn("log", |x: INT| -> FLOAT { (x as FLOAT).log10() });
    engine.register_fn("log", |x: FLOAT| -> FLOAT { x.log10() });
    engine.register_fn("log", |e: GrelError| e);

    engine.register_fn("ln", |x: INT| -> FLOAT { (x as FLOAT).ln() });
    engine.register_fn("ln", |x: FLOAT| -> FLOAT { x.ln() });
    engine.register_fn("ln", |e: GrelError| e);

    engine.register_fn("exp", |x: INT| -> FLOAT { (x as FLOAT).exp() });
    engine.register_fn("exp", |x: FLOAT| -> FLOAT { x.exp() });
    engine.register_fn("exp", |e: GrelError| e);

    // Trigonometric and related functions, following OpenRefine's
    // thin wrappers over java.lang.Math (verified against the
    // canonical sources: Sin/Cos/Tan/ASin/ACos/ATan/ATan2/Sinh/Cosh/
    // Tanh/Degrees/Radians.java). Like the math functions above they
    // do not null-propagate but propagate error receivers. Rust's
    // f64 methods call the system libm where Java uses fdlibm, so
    // last-ULP differences are possible (documented).
    engine.register_fn("sin", |x: INT| -> FLOAT { (x as FLOAT).sin() });
    engine.register_fn("sin", |x: FLOAT| -> FLOAT { x.sin() });
    engine.register_fn("sin", |e: GrelError| e);
    engine.register_fn("cos", |x: INT| -> FLOAT { (x as FLOAT).cos() });
    engine.register_fn("cos", |x: FLOAT| -> FLOAT { x.cos() });
    engine.register_fn("cos", |e: GrelError| e);
    engine.register_fn("tan", |x: INT| -> FLOAT { (x as FLOAT).tan() });
    engine.register_fn("tan", |x: FLOAT| -> FLOAT { x.tan() });
    engine.register_fn("tan", |e: GrelError| e);
    engine.register_fn("asin", |x: INT| -> FLOAT { (x as FLOAT).asin() });
    engine.register_fn("asin", |x: FLOAT| -> FLOAT { x.asin() });
    engine.register_fn("asin", |e: GrelError| e);
    engine.register_fn("acos", |x: INT| -> FLOAT { (x as FLOAT).acos() });
    engine.register_fn("acos", |x: FLOAT| -> FLOAT { x.acos() });
    engine.register_fn("acos", |e: GrelError| e);
    engine.register_fn("atan", |x: INT| -> FLOAT { (x as FLOAT).atan() });
    engine.register_fn("atan", |x: FLOAT| -> FLOAT { x.atan() });
    engine.register_fn("atan", |e: GrelError| e);
    engine.register_fn("atan2", |y: INT, x: INT| -> FLOAT {
        (y as FLOAT).atan2(x as FLOAT)
    });
    engine.register_fn("atan2", |y: INT, x: FLOAT| -> FLOAT { (y as FLOAT).atan2(x) });
    engine.register_fn("atan2", |y: FLOAT, x: INT| -> FLOAT { y.atan2(x as FLOAT) });
    engine.register_fn("atan2", |y: FLOAT, x: FLOAT| -> FLOAT { y.atan2(x) });
    engine.register_fn("atan2", |e: GrelError, _x: INT| e);
    engine.register_fn("atan2", |e: GrelError, _x: FLOAT| e);
    engine.register_fn("sinh", |x: INT| -> FLOAT { (x as FLOAT).sinh() });
    engine.register_fn("sinh", |x: FLOAT| -> FLOAT { x.sinh() });
    engine.register_fn("sinh", |e: GrelError| e);
    engine.register_fn("cosh", |x: INT| -> FLOAT { (x as FLOAT).cosh() });
    engine.register_fn("cosh", |x: FLOAT| -> FLOAT { x.cosh() });
    engine.register_fn("cosh", |e: GrelError| e);
    engine.register_fn("tanh", |x: INT| -> FLOAT { (x as FLOAT).tanh() });
    engine.register_fn("tanh", |x: FLOAT| -> FLOAT { x.tanh() });
    engine.register_fn("tanh", |e: GrelError| e);
    engine.register_fn("degrees", |x: INT| -> FLOAT { (x as FLOAT).to_degrees() });
    engine.register_fn("degrees", |x: FLOAT| -> FLOAT { x.to_degrees() });
    engine.register_fn("degrees", |e: GrelError| e);
    engine.register_fn("radians", |x: INT| -> FLOAT { (x as FLOAT).to_radians() });
    engine.register_fn("radians", |x: FLOAT| -> FLOAT { x.to_radians() });
    engine.register_fn("radians", |e: GrelError| e);

    // even(x)/odd(x) round UP to the next even/odd integer, returning
    // a double — Even.java/Odd.java roundUpToEven/roundUpToOdd
    // (verified against the canonical sources; they are NOT boolean
    // tests).
    engine.register_fn("even", |x: INT| -> FLOAT { even_impl(x as FLOAT) });
    engine.register_fn("even", |x: FLOAT| -> FLOAT { even_impl(x) });
    engine.register_fn("even", |e: GrelError| e);
    engine.register_fn("odd", |x: INT| -> FLOAT { odd_impl(x as FLOAT) });
    engine.register_fn("odd", |x: FLOAT| -> FLOAT { odd_impl(x) });
    engine.register_fn("odd", |e: GrelError| e);

    // quotient(a, b) truncates a / b toward zero as a double.
    // DEVIATION (OpenRefine issue #8137): master's Quotient.java uses
    // Math.floor(a / b), which rounds toward negative infinity
    // (quotient(-7, 2) = -4 there); per the issue we truncate toward
    // zero (quotient(-7, 2) = -3), matching the documented "integer
    // portion of a division (truncated, not rounded)". Division by
    // zero still yields Infinity, as in Java double division (trunc
    // of an infinity is that infinity; trunc of NaN is NaN).
    engine.register_fn("quotient", |a: INT, b: INT| -> FLOAT {
        ((a as FLOAT) / (b as FLOAT)).trunc()
    });
    engine.register_fn("quotient", |a: INT, b: FLOAT| -> FLOAT { ((a as FLOAT) / b).trunc() });
    engine.register_fn("quotient", |a: FLOAT, b: INT| -> FLOAT { (a / (b as FLOAT)).trunc() });
    engine.register_fn("quotient", |a: FLOAT, b: FLOAT| -> FLOAT { (a / b).trunc() });
    engine.register_fn("quotient", |e: GrelError, _b: INT| e);
    engine.register_fn("quotient", |e: GrelError, _b: FLOAT| e);

    // gcd(a, b) — GreatestCommonDenominator.java's recursive
    // `b == 0 ? a : GCD(b, a % b)` on doubles, ported iteratively.
    engine.register_fn("gcd", |a: INT, b: INT| -> FLOAT { gcd_impl(a as FLOAT, b as FLOAT) });
    engine.register_fn("gcd", |a: INT, b: FLOAT| -> FLOAT { gcd_impl(a as FLOAT, b) });
    engine.register_fn("gcd", |a: FLOAT, b: INT| -> FLOAT { gcd_impl(a, b as FLOAT) });
    engine.register_fn("gcd", |a: FLOAT, b: FLOAT| -> FLOAT { gcd_impl(a, b) });
    engine.register_fn("gcd", |e: GrelError, _b: INT| e);
    engine.register_fn("gcd", |e: GrelError, _b: FLOAT| e);

    // lcm(a, b) — LeastCommonMultiple.java's brute-force search,
    // ported with an iteration cap (Java loops up to max(a, b)
    // times; beyond the cap we return an evaluation error instead of
    // hanging — documented deviation).
    engine.register_fn(
        "lcm",
        |a: INT, b: INT| -> Result<FLOAT, Box<rhai::EvalAltResult>> {
            lcm_impl(a as FLOAT, b as FLOAT)
        },
    );
    engine.register_fn(
        "lcm",
        |a: INT, b: FLOAT| -> Result<FLOAT, Box<rhai::EvalAltResult>> { lcm_impl(a as FLOAT, b) },
    );
    engine.register_fn(
        "lcm",
        |a: FLOAT, b: INT| -> Result<FLOAT, Box<rhai::EvalAltResult>> { lcm_impl(a, b as FLOAT) },
    );
    engine.register_fn(
        "lcm",
        |a: FLOAT, b: FLOAT| -> Result<FLOAT, Box<rhai::EvalAltResult>> { lcm_impl(a, b) },
    );
    engine.register_fn("lcm", |e: GrelError, _b: INT| e);
    engine.register_fn("lcm", |e: GrelError, _b: FLOAT| e);

    // fact(n) / factn(n, step) — Fact.java / FactN.java's recursive
    // factorial with Java intValue() argument conversion, ported
    // iteratively with the same overflow error. Non-positive steps
    // stack-overflow in OpenRefine; we return an evaluation error
    // (documented deviation).
    engine.register_fn(
        "fact",
        |x: INT| -> Result<INT, Box<rhai::EvalAltResult>> {
            factorial_impl(java_int_value_int(x), 1)
        },
    );
    engine.register_fn(
        "fact",
        |x: FLOAT| -> Result<INT, Box<rhai::EvalAltResult>> {
            factorial_impl(java_int_value_float(x), 1)
        },
    );
    engine.register_fn("fact", |e: GrelError| e);
    engine.register_fn(
        "factn",
        |x: INT, step: INT| -> Result<INT, Box<rhai::EvalAltResult>> {
            factorial_impl(java_int_value_int(x), java_int_value_int(step))
        },
    );
    engine.register_fn(
        "factn",
        |x: INT, step: FLOAT| -> Result<INT, Box<rhai::EvalAltResult>> {
            factorial_impl(java_int_value_int(x), java_int_value_float(step))
        },
    );
    engine.register_fn(
        "factn",
        |x: FLOAT, step: INT| -> Result<INT, Box<rhai::EvalAltResult>> {
            factorial_impl(java_int_value_float(x), java_int_value_int(step))
        },
    );
    engine.register_fn(
        "factn",
        |x: FLOAT, step: FLOAT| -> Result<INT, Box<rhai::EvalAltResult>> {
            factorial_impl(java_int_value_float(x), java_int_value_float(step))
        },
    );
    engine.register_fn("factn", |e: GrelError, _s: INT| e);
    engine.register_fn("factn", |e: GrelError, _s: FLOAT| e);

    // combin(n, k) — Combin.java's Pascal-triangle DP with its
    // "Range limit exceeded" overflow error, ported with two rows
    // and a size cap (Java allocates the full (n+1)x(k+1) table and
    // OOMs on huge inputs; we error instead — documented).
    engine.register_fn(
        "combin",
        |n: INT, k: INT| -> Result<INT, Box<rhai::EvalAltResult>> {
            combin_impl(java_int_value_int(n), java_int_value_int(k))
        },
    );
    engine.register_fn(
        "combin",
        |n: INT, k: FLOAT| -> Result<INT, Box<rhai::EvalAltResult>> {
            combin_impl(java_int_value_int(n), java_int_value_float(k))
        },
    );
    engine.register_fn(
        "combin",
        |n: FLOAT, k: INT| -> Result<INT, Box<rhai::EvalAltResult>> {
            combin_impl(java_int_value_float(n), java_int_value_int(k))
        },
    );
    engine.register_fn(
        "combin",
        |n: FLOAT, k: FLOAT| -> Result<INT, Box<rhai::EvalAltResult>> {
            combin_impl(java_int_value_float(n), java_int_value_float(k))
        },
    );
    engine.register_fn("combin", |e: GrelError, _k: INT| e);
    engine.register_fn("combin", |e: GrelError, _k: FLOAT| e);

    // GREL multinomial(n1, n2, ...) — math/Multinomial.java: the
    // multinomial coefficient (sum)! / prod(ni)!, computed by Java
    // with BigInteger factorials and an ArithmeticException when the
    // result exceeds a long. Arguments go through Number.intValue()
    // and must be numbers (null and other types are evaluation
    // errors, as in OpenRefine — this deliberately does not
    // null-propagate). Arities 1-3 are registered (OpenRefine is
    // variadic — documented deviation). See multinomial_impl.
    engine.register_fn(
        "multinomial",
        |a: Dynamic| -> Result<INT, Box<rhai::EvalAltResult>> { multinomial_impl(&[a]) },
    );
    engine.register_fn(
        "multinomial",
        |a: Dynamic, b: Dynamic| -> Result<INT, Box<rhai::EvalAltResult>> {
            multinomial_impl(&[a, b])
        },
    );
    engine.register_fn(
        "multinomial",
        |a: Dynamic, b: Dynamic, c: Dynamic| -> Result<INT, Box<rhai::EvalAltResult>> {
            multinomial_impl(&[a, b, c])
        },
    );

    // --- type checks (accept any type, hence Dynamic parameters) --------
    // Master parity (main-session ruling on the gap-audit finding):
    // master's isBlank = !ExpressionUtils.isNonBlankData, so an ERROR
    // value IS blank there (IsTest.call tests the error value rather
    // than propagating it). isBlank is now exactly !isNonBlank.
    engine.register_fn("isBlank", |v: Dynamic| -> bool {
        v.is_unit() || v.is::<GrelError>() || as_string(&v).is_some_and(|s| s.is_empty())
    });
    engine.register_fn("isNull", |v: Dynamic| v.is_unit());
    // Master parity (main-session ruling on the gap-audit finding):
    // master's IsNumeric.test returns true for Numbers, otherwise
    // applies commons-lang StringUtils.isNumeric to the value's string
    // rendering — true iff the rendering is non-empty and every char
    // is a Unicode DECIMAL digit (Java Character.isDigit = general
    // category Nd; no sign, no decimal point, no whitespace). Boolean,
    // null, date, regex, array and map renderings contain non-digits
    // and are false; an error value's message is all-digits only in
    // pathological cases and is treated as false here.
    engine.register_fn("isNumeric", |v: Dynamic| -> bool {
        if v.is::<INT>() || v.is::<FLOAT>() {
            return true;
        }
        as_string(&v).is_some_and(|s| {
            !s.is_empty()
                && s.chars()
                    .all(|c| get_general_category(c) == GeneralCategory::DecimalNumber)
        })
    });
    engine.register_fn("isError", |v: Dynamic| v.is::<GrelError>());
    // OpenRefine's remaining IsTest controls (isBlank/isError/isNull/
    // isNumeric are registered above). Each takes one expression and
    // tests the VALUE — master's IsTest.call even catches evaluation
    // exceptions into an EvalError and tests that, so an error value
    // is tested rather than propagated. Semantics verified against
    // the master sources (grel/controls/):
    // - isEmptyString (IsEmptyString.test): true only for the empty
    //   string; null, errors, numbers, arrays → false.
    // - isNonBlank (IsNonBlank.test = ExpressionUtils.isNonBlankData):
    //   not null, not an error, not an empty string — whitespace-only
    //   strings ARE non-blank, and so are numbers, booleans, dates,
    //   arrays and maps.
    // - isNotNull (IsNotNull.test = o != null): true for every
    //   non-null value INCLUDING error values.
    engine.register_fn("isEmptyString", |v: Dynamic| -> bool {
        as_string(&v).is_some_and(|s| s.is_empty())
    });
    engine.register_fn("isNonBlank", |v: Dynamic| -> bool {
        !v.is_unit() && !v.is::<GrelError>() && !as_string(&v).is_some_and(|s| s.is_empty())
    });
    engine.register_fn("isNotNull", |v: Dynamic| -> bool { !v.is_unit() });
    engine.register_fn("type", |v: Dynamic| -> String { type_name_of(&v).to_string() });

    // --- misc ------------------------------------------------------------
    // GREL coalesce() returns the first non-NULL argument (an empty
    // string is not null and is therefore returned as-is).
    engine.register_fn("coalesce", |a: Dynamic, b: Dynamic| -> Dynamic {
        if a.is_unit() {
            b
        } else {
            a
        }
    });
    engine.register_fn("coalesce", |a: Dynamic, b: Dynamic, c: Dynamic| -> Dynamic {
        if !a.is_unit() {
            a
        } else if !b.is_unit() {
            b
        } else {
            c
        }
    });

    // GREL and/or/not/xor — booleans/And.java, Or.java, Not.java,
    // Xor.java (verified against the canonical sources). The first
    // two arguments of and/or/xor must be booleans (anything else is
    // an evaluation error, as in OpenRefine); further arguments are
    // coerced with Not.objectToBoolean (null -> false, boolean ->
    // itself, anything else -> Boolean.parseBoolean(toString), i.e.
    // true only for "true" case-insensitively — so and(true, true, 1)
    // is false, an OpenRefine quirk ported faithfully). Xor uses only
    // its first two arguments (another OpenRefine quirk). Arities
    // above three are a function-not-found error here (OpenRefine
    // accepts any number >= 2) — documented deviation.
    engine.register_fn("not", |b: bool| -> bool { !b });
    engine.register_fn("not", |_v: ()| {});
    engine.register_fn("not", |e: GrelError| e);
    engine.register_fn("and", |a: bool, b: bool| -> bool { a && b });
    engine.register_fn("and", |a: bool, b: bool, c: Dynamic| -> bool {
        a && b && object_to_boolean(&c)
    });
    engine.register_fn("and", |_v: (), _b: bool| {});
    engine.register_fn("and", |_v: (), _b: bool, _c: Dynamic| {});
    engine.register_fn("and", |e: GrelError, _b: bool| e);
    engine.register_fn("and", |e: GrelError, _b: bool, _c: Dynamic| e);
    engine.register_fn("or", |a: bool, b: bool| -> bool { a || b });
    engine.register_fn("or", |a: bool, b: bool, c: Dynamic| -> bool {
        a || b || object_to_boolean(&c)
    });
    engine.register_fn("or", |_v: (), _b: bool| {});
    engine.register_fn("or", |_v: (), _b: bool, _c: Dynamic| {});
    engine.register_fn("or", |e: GrelError, _b: bool| e);
    engine.register_fn("or", |e: GrelError, _b: bool, _c: Dynamic| e);
    engine.register_fn("xor", |a: bool, b: bool| -> bool { a ^ b });
    engine.register_fn("xor", |a: bool, b: bool, _c: Dynamic| -> bool { a ^ b });
    engine.register_fn("xor", |_v: (), _b: bool| {});
    engine.register_fn("xor", |_v: (), _b: bool, _c: Dynamic| {});
    engine.register_fn("xor", |e: GrelError, _b: bool| e);
    engine.register_fn("xor", |e: GrelError, _b: bool, _c: Dynamic| e);

    // GREL's eager if helper: kept registered for direct calls and as the
    // fallback target for wrong-arity/empty-arg `if(...)` calls. Normal
    // 3-argument `if(cond, a, b)` calls are rewritten to a lazy rhai
    // if-expression in `emit_control`.
    engine.register_fn("grel_if", |cond: bool, a: Dynamic, b: Dynamic| -> Dynamic {
        if cond {
            a
        } else {
            b
        }
    });
    // A null condition takes the else branch, matching OpenRefine's if
    // control (a null condition is falsy; GREL Controls wiki). An
    // error condition still surfaces as an evaluation error
    // (documented audit finding: OpenRefine's exact error-condition
    // semantics are unverified).
    engine.register_fn("grel_if", |_cond: (), _a: Dynamic, b: Dynamic| -> Dynamic { b });

    // Blank test backing the forNonBlank control rewrite. Mirrors
    // OpenRefine's ExpressionUtils.isNonBlankData: null and error values
    // are blank, an empty string is blank, a whitespace-only string is
    // NOT blank, and every other value (numbers, booleans, dates,
    // arrays) is non-blank.
    engine.register_fn("grel_is_non_blank", |v: Dynamic| -> bool {
        if v.is::<()>() || v.is::<GrelError>() {
            false
        } else if v.is::<rhai::ImmutableString>() {
            !v.cast::<rhai::ImmutableString>().is_empty()
        } else if v.is::<String>() {
            !v.cast::<String>().is_empty()
        } else {
            true
        }
    });

    // Null test backing the and/or short-circuit rewrites (rhai has
    // no inline unit test; `null` is a reserved word there, so the
    // rewriter emits `()` for GREL's null literal).
    engine.register_fn("grel_is_null", |v: Dynamic| -> bool { v.is::<()>() });

    // Error-value test backing the and/or short-circuit rewrites: an
    // error value in the first argument propagates, exactly like the
    // registered GrelError overloads do.
    engine.register_fn("grel_is_error", |v: Dynamic| -> bool { v.is::<GrelError>() });

    // Strict boolean extraction backing the and/or short-circuit
    // rewrites: OpenRefine's And/Or require their first two arguments
    // to be Booleans (EvalError otherwise), so a null or non-boolean
    // value in those positions is an evaluation error here too.
    engine.register_fn(
        "grel_strict_bool",
        |v: Dynamic| -> Result<bool, Box<rhai::EvalAltResult>> {
            if v.is::<bool>() {
                Ok(v.clone().cast::<bool>())
            } else {
                Err(format!("expected a boolean, got {}", v.type_name()).into())
            }
        },
    );

    // Boolean coercion backing the and/or short-circuit rewrites for
    // the third and later arguments, matching Not.objectToBoolean
    // (OpenRefine coerces every argument after the first two).
    engine.register_fn("grel_coerce_bool", |v: Dynamic| -> bool {
        object_to_boolean(&v)
    });

    // Array validation backing the reduce control rewrite (issue
    // #7565): the first argument must be an array — rhai's for-in
    // would otherwise silently iterate strings, maps or ranges. Null
    // and error values are handled by the emission before this helper
    // is reached.
    engine.register_fn(
        "grel_expect_array",
        |v: Dynamic| -> Result<Array, Box<rhai::EvalAltResult>> {
            if v.is::<Array>() {
                Ok(v.clone().cast::<Array>())
            } else {
                Err(format!("reduce: first argument must be an array, got {}", v.type_name()).into())
            }
        },
    );

    // Range generator backing the forRange control rewrite:
    // yields from, from+step, ... while < to (exclusive end, as GREL
    // documents). Step must be positive. The item count is capped
    // before any allocation (resource-exhaustion guard; matches the
    // engine's array-size limit).
    engine.register_fn(
        "grel_range",
        |from: INT, to: INT, step: INT| -> Result<Array, Box<rhai::EvalAltResult>> {
            if step <= 0 {
                return Err(format!("forRange: step must be positive, got {step}").into());
            }
            // ceil((to - from) / step) computed in i128 so extreme
            // INT endpoints cannot overflow.
            let span = (to as i128) - (from as i128);
            let count: i128 = if span <= 0 {
                0
            } else {
                (span + (step as i128) - 1) / (step as i128)
            };
            if count > MAX_RANGE_ITEMS as i128 {
                return Err(format!(
                    "forRange: range yields {count} items, exceeding the limit of {MAX_RANGE_ITEMS}"
                )
                .into());
            }
            let mut arr = Array::new();
            let mut cur = from;
            while cur < to {
                arr.push(Dynamic::from(cur));
                match cur.checked_add(step) {
                    Some(next) => cur = next,
                    None => break,
                }
            }
            Ok(arr)
        },
    );

    // GREL range(...) — strings/Range.java, ported in full including
    // its string argument forms ('a', 'a, b', 'a, b, c' and mixed
    // string/number combinations; verified against the canonical
    // source and RangeTests.java). Arguments are Dynamics because
    // OpenRefine accepts numbers and strings in any combination;
    // null and non-numeric/non-string args are evaluation errors,
    // as in OpenRefine (this deliberately does not null-propagate).
    // Note: createRange returns an EMPTY array for a zero step or
    // wrong direction (not an error), and the 1-arg form has an
    // upstream quirk where any integral double yields an empty
    // array — both reproduced faithfully; see range_impl.
    // INT-specific overloads are registered first so they override
    // rhai's built-in `range` (which returns an iterable StepRange
    // and errors on zero step) for integer literal arguments.
    engine.register_fn("range", |a: INT| -> Result<Array, Box<rhai::EvalAltResult>> {
        range_impl(&[Dynamic::from(a)])
    });
    engine.register_fn(
        "range",
        |a: INT, b: INT| -> Result<Array, Box<rhai::EvalAltResult>> {
            range_impl(&[Dynamic::from(a), Dynamic::from(b)])
        },
    );
    engine.register_fn(
        "range",
        |a: INT, b: INT, c: INT| -> Result<Array, Box<rhai::EvalAltResult>> {
            range_impl(&[Dynamic::from(a), Dynamic::from(b), Dynamic::from(c)])
        },
    );
    engine.register_fn("range", |a: Dynamic| -> Result<Array, Box<rhai::EvalAltResult>> {
        range_impl(&[a])
    });
    engine.register_fn(
        "range",
        |a: Dynamic, b: Dynamic| -> Result<Array, Box<rhai::EvalAltResult>> { range_impl(&[a, b]) },
    );
    engine.register_fn(
        "range",
        |a: Dynamic, b: Dynamic, c: Dynamic| -> Result<Array, Box<rhai::EvalAltResult>> {
            range_impl(&[a, b, c])
        },
    );

    // GREL toString(o): renders any value as text (null -> "").
    // GREL toString(o): OpenRefine's ToString renders null as the
    // string "null" (OpenRefine issue #1635), so the unit case is
    // special-cased here. dynamic_to_text keeps rendering unit as ""
    // for join/sort/uniques internals, where OpenRefine's null-element
    // rendering is unverified (documented audit finding).
    engine.register_fn("toString", |v: Dynamic| -> String {
        if v.is_unit() {
            "null".to_string()
        } else {
            dynamic_to_text(&v)
        }
    });

    // GREL toString(o, format): OpenRefine's 2-arg ToString — dates
    // format with a java.time pattern subset (letters y M d H m s E,
    // quoted literals), numbers with a String.format subset (%%, %d,
    // %f, %.Nf, plus optional 0/- flags and field width like %02d —
    // added for issue #4962). Anything else is an evaluation error.
    // See to_string_with_format for the supported subset and
    // deviations.
    engine.register_fn(
        "toString",
        |v: Dynamic, format: &str| -> Result<String, Box<rhai::EvalAltResult>> {
            to_string_with_format(&v, format)
        },
    );

    // --- clustering functions (delegate to crate::cluster) -------------
    // GREL fingerprint(): the token-sort fingerprint key
    // (order-insensitive: "Cruise, Tom" and "Tom Cruise" share a key).
    engine.register_fn("fingerprint", |s: &str| {
        crate::cluster::Keyer::Fingerprint.key(s)
    });
    engine.register_fn("fingerprint", |_v: ()| {});
    engine.register_fn("fingerprint", |e: GrelError| e);

    // GREL ngramFingerprint(s, n): the n-gram fingerprint key; n is
    // clamped to >= 1 by the keyer (negative n counts as 0 -> 1).
    engine.register_fn("ngramFingerprint", |s: &str, n: INT| {
        crate::cluster::Keyer::NGramFingerprint(n.max(0) as usize).key(s)
    });
    engine.register_fn("ngramFingerprint", |_v: (), _n: INT| {});
    engine.register_fn("ngramFingerprint", |e: GrelError, _n: INT| e);

    // GREL ngram(s, n) — NGram.java: word n-grams over whitespace
    // tokens (commons-lang StringUtils.split: whitespace-separated,
    // empty tokens removed, "" yields no tokens — verified against
    // commons-lang3 3.22.0). n >= the token count returns the
    // ORIGINAL string as a single-element array; n = 0 yields
    // token-count+1 empty strings and n < 0 is an error (Java throws
    // NegativeArraySizeException) — all ported faithfully. See
    // ngram_impl. The argument goes through Java's Number.intValue()
    // conversion like Fact.java does.
    engine.register_fn(
        "ngram",
        |s: &str, n: INT| -> Result<Array, Box<rhai::EvalAltResult>> {
            ngram_impl(s, java_int_value_int(n))
        },
    );
    engine.register_fn(
        "ngram",
        |s: &str, n: FLOAT| -> Result<Array, Box<rhai::EvalAltResult>> {
            ngram_impl(s, java_int_value_float(n))
        },
    );
    engine.register_fn("ngram", |_v: (), _n: INT| {});
    engine.register_fn("ngram", |_v: (), _n: FLOAT| {});
    engine.register_fn("ngram", |e: GrelError, _n: INT| e);
    engine.register_fn("ngram", |e: GrelError, _n: FLOAT| e);

    // GREL phonetic(s, encoding): a phonetic collision key. Accepted
    // encodings (case-insensitive): "cologne", "daitch-mokotoff",
    // "beider-morse", "metaphone3". An unknown encoding name is an
    // evaluation error.
    engine.register_fn(
        "phonetic",
        |s: &str, encoding: &str| -> Result<String, Box<rhai::EvalAltResult>> {
            match crate::cluster::Keyer::from_phonetic_name(encoding) {
                Some(keyer) => Ok(keyer.key(s)),
                None => Err(format!(
                    "phonetic: unknown encoding '{encoding}' (accepted: cologne, daitch-mokotoff, beider-morse, metaphone3)"
                )
                .into()),
            }
        },
    );
    engine.register_fn("phonetic", |_v: (), _e: &str| {});
    engine.register_fn("phonetic", |e: GrelError, _encoding: &str| e);

    // GREL levenshteinDistance(a, b): the edit distance after
    // OpenRefine's documented preprocessing of both inputs.
    engine.register_fn("levenshteinDistance", |a: &str, b: &str| -> FLOAT {
        crate::cluster::levenshtein_distance(a, b) as FLOAT
    });
    engine.register_fn("levenshteinDistance", |_v: (), _b: &str| {});
    engine.register_fn("levenshteinDistance", |e: GrelError, _b: &str| e);

    engine
}

/// GREL `toTitlecase`: capitalizes the first letter of each word and
/// lowercases the rest. Words are separated by whitespace by default,
/// or by any of the given delimiter characters.
fn titlecase(s: &str, delimiters: Option<&str>) -> String {
    let is_delim = |c: char| match delimiters {
        Some(ds) => ds.contains(c),
        None => c.is_whitespace(),
    };
    let mut out = String::with_capacity(s.len());
    let mut capitalize_next = true;
    for c in s.chars() {
        if capitalize_next && !is_delim(c) {
            out.extend(c.to_uppercase());
            capitalize_next = false;
        } else {
            out.extend(c.to_lowercase());
        }
        if is_delim(c) {
            capitalize_next = true;
        }
    }
    out
}

/// GREL `split`: splits on a literal separator. Empty segments are
/// dropped unless `preserve` is true (GREL's preserveTokens option,
/// default false).
fn split_impl(s: &str, sep: &str, preserve: bool) -> Array {
    s.split(sep)
        .filter(|part| preserve || !part.is_empty())
        .map(|part| Dynamic::from(part.to_string()))
        .collect()
}

/// GREL `substring`: char-index based (Unicode-safe), end-exclusive,
/// with negative indices counting from the end. Out-of-range indices
/// are an evaluation error.
fn substring_impl(
    s: &str,
    from: INT,
    to: Option<INT>,
) -> Result<String, Box<rhai::EvalAltResult>> {
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len() as INT;
    let norm = |i: INT| -> INT {
        if i < 0 {
            len + i
        } else {
            i
        }
    };
    let from = norm(from);
    let to = norm(to.unwrap_or(len));
    if from < 0 || to > len || from > to {
        return Err(format!(
            "substring indices {from}..{to} out of range for a string of length {len}"
        )
        .into());
    }
    Ok(chars[from as usize..to as usize].iter().collect())
}

/// GREL `toDate`: parses a string into a date. Accepted formats, in
/// order: ISO-8601 UTC (`YYYY-MM-DDTHH:MM:SSZ`), `YYYY-MM-DD`, and
/// month-first `MM/DD/YYYY`. Every candidate is validated with the
/// canonical ISO-8601 validator from `value.rs`, so impossible dates
/// (February 30, month 13, ...) are rejected. Unparseable input is an
/// evaluation error.
fn parse_date(s: &str) -> Result<GrelDate, Box<rhai::EvalAltResult>> {
    parse_date_with_order(s, true)
}

/// `month_first` pins the slash-date field order: `MM/DD/YYYY` when
/// true (the default, matching OpenRefine ToDate.java's
/// `month_first = true` default), `DD/MM/YYYY` when false. ISO forms
/// are unambiguous and ignore the flag. Unlike OpenRefine's
/// CalendarParser fallback chain (issue #3020), a failed order is an
/// error — the order is pinned per call, never re-guessed per cell.
fn parse_date_with_order(s: &str, month_first: bool) -> Result<GrelDate, Box<rhai::EvalAltResult>> {
    let s = s.trim();
    if crate::value::validate_iso8601_utc(s).is_ok() {
        return Ok(GrelDate(s.to_string()));
    }
    // YYYY-MM-DD (date only, midnight UTC).
    if is_iso_date_only(s) {
        let candidate = format!("{s}T00:00:00Z");
        if crate::value::validate_iso8601_utc(&candidate).is_ok() {
            return Ok(GrelDate(candidate));
        }
    }
    // Slash dates in the pinned order; the validator rejects bad
    // month/day/year combinations.
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() == 3 {
        if let (Ok(first), Ok(second), Ok(year)) = (
            parts[0].parse::<u32>(),
            parts[1].parse::<u32>(),
            parts[2].parse::<u32>(),
        ) {
            let (month, day) = if month_first {
                (first, second)
            } else {
                (second, first)
            };
            let candidate = format!("{year:04}-{month:02}-{day:02}T00:00:00Z");
            if crate::value::validate_iso8601_utc(&candidate).is_ok() {
                return Ok(GrelDate(candidate));
            }
        }
    }
    let order = if month_first { "MM/DD/YYYY" } else { "DD/MM/YYYY" };
    Err(format!(
        "toDate: cannot parse '{s}' as a date (accepted formats: ISO-8601 UTC, YYYY-MM-DD, {order})"
    )
    .into())
}

/// Whether `s` has the shape `YYYY-MM-DD` (digits and dashes only;
/// calendar validity is checked separately by the validator).
fn is_iso_date_only(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, &c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// GREL `datePart`: extracts a component from a date. The date must
/// be a valid ISO-8601 UTC string (guaranteed for GrelDate values
/// from cells and toDate(), re-validated here defensively). Units
/// are matched CASE-SENSITIVELY with exactly OpenRefine's
/// DatePart.java lists (verified against the canonical source):
/// year(s), month(s), day(s)/d, hour(s)/h, minute(s)/min,
/// second(s)/sec/s, weekday (uppercase English day name, e.g.
/// "SUNDAY"), time (epoch milliseconds), week(s)/w (week of month,
/// weeks starting Sunday with minimal days 1). OpenRefine's
/// sub-second units — milliseconds/ms/S and nanos/nano/n — are
/// recognized but unsupported here (this date type has second
/// precision) and produce an evaluation error; note that in
/// OpenRefine the capital "S" means MILLISECONDS while lowercase
/// "s" means seconds, so "S" errors here rather than silently
/// meaning seconds. Any other casing ("Year", "WEEKDAY", ...) is
/// an unknown-unit error, as in OpenRefine. Returns an INT for
/// numeric units and a string for weekday.
fn date_part(iso: &str, unit: &str) -> Result<Dynamic, Box<rhai::EvalAltResult>> {
    if crate::value::validate_iso8601_utc(iso).is_err() {
        return Err(format!("datePart: '{iso}' is not a valid ISO-8601 UTC date").into());
    }
    // Fixed positions in the validated `YYYY-MM-DDTHH:MM:SSZ` form.
    let num = |start: usize, len: usize| -> INT { iso[start..start + len].parse().unwrap_or(0) };
    let int = |n: INT| -> Result<Dynamic, Box<rhai::EvalAltResult>> { Ok(Dynamic::from(n)) };
    match unit {
        "year" | "years" => int(num(0, 4)),
        "month" | "months" => int(num(5, 2)),
        "day" | "days" | "d" => int(num(8, 2)),
        "hour" | "hours" | "h" => int(num(11, 2)),
        "minute" | "minutes" | "min" => int(num(14, 2)),
        "second" | "seconds" | "sec" | "s" => int(num(17, 2)),
        "weekday" => {
            let days = days_from_civil(num(0, 4), num(5, 2), num(8, 2));
            Ok(Dynamic::from(weekday_name_upper(days).to_string()))
        }
        "time" => int(epoch_millis(iso)),
        "week" | "weeks" | "w" => {
            let (y, m, d) = (num(0, 4), num(5, 2), num(8, 2));
            int(week_of_month(y, m, d))
        }
        // OpenRefine units this engine cannot represent (second
        // precision): recognized so the error message is accurate.
        "milliseconds" | "ms" | "S" | "nanos" | "nano" | "n" => Err(format!(
            "datePart: unit '{unit}' is not supported (dates have second precision)"
        )
        .into()),
        other => Err(format!(
            "datePart: unknown time unit '{other}' (accepted: year, month, day, hour, minute, second, weekday, time, week; units are case-sensitive)"
        )
        .into()),
    }
}

/// Days since 1970-01-01 for a proleptic-Gregorian civil date,
/// Howard Hinnant's days_from_civil (public domain). `m` is 1-12,
/// `d` is 1-31; out-of-range fields are not validated here (callers
/// validate first).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400; // [0, 399]
    let mp = if m > 2 { m - 3 } else { m + 9 }; // Mar=0 .. Feb=11
    let doy = (153 * mp + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146097 + doe - 719468
}

/// Inverse of [`days_from_civil`] (Howard Hinnant's civil_from_days,
/// public domain). Returns (year, month 1-12, day 1-31).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Weekday index with 0 = Sunday (1970-01-01, day 0, was a
/// Thursday = 4).
fn weekday_sunday0(days: i64) -> i64 {
    (days + 4).rem_euclid(7)
}

/// Uppercase English weekday name, matching Java's
/// `DayOfWeek.name()` (OpenRefine's datePart("weekday")).
fn weekday_name_upper(days: i64) -> &'static str {
    const NAMES: [&str; 7] = [
        "SUNDAY",
        "MONDAY",
        "TUESDAY",
        "WEDNESDAY",
        "THURSDAY",
        "FRIDAY",
        "SATURDAY",
    ];
    NAMES[weekday_sunday0(days) as usize]
}

/// Week of month with weeks starting on Sunday and minimal days in
/// the first week = 1 (OpenRefine's `WeekFields.of(SUNDAY, 1)`).
fn week_of_month(y: i64, m: i64, d: i64) -> INT {
    let first_dow = weekday_sunday0(days_from_civil(y, m, 1));
    ((d + first_dow - 1) / 7 + 1) as INT
}

/// Epoch milliseconds of a validated `YYYY-MM-DDTHH:MM:SSZ` string.
fn epoch_millis(iso: &str) -> INT {
    let num = |start: usize, len: usize| -> i64 { iso[start..start + len].parse().unwrap_or(0) };
    let days = days_from_civil(num(0, 4), num(5, 2), num(8, 2));
    let secs = num(11, 2) * 3600 + num(14, 2) * 60 + num(17, 2);
    (days * 86_400 + secs) * 1000
}

/// Days in a month of the proleptic Gregorian calendar (local copy;
/// `crate::value`'s equivalent is private to that module).
fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// GREL `inc(date, number, unit)`: adds an amount to a date
/// (OpenRefine's Inc.java, `date.plus(amount.intValue(), unit)`).
/// Units are matched CASE-SENSITIVELY with exactly OpenRefine's
/// getField lists (verified against the canonical source): year(s),
/// month(s), week(s)/w, day(s)/d, hour(s)/h, minute(s)/min,
/// second(s)/sec/s. OpenRefine's sub-second units — milliseconds/
/// ms/S and nanos/nano/n — are recognized but unsupported (second
/// precision) and error; in OpenRefine capital "S" means
/// MILLISECONDS, so it errors here rather than meaning seconds.
/// Month and year arithmetic clamps the day of month like Java's
/// OffsetDateTime (Jan 31 + 1 month -> Feb 28/29). The amount is
/// truncated toward zero like Java's `intValue()`; results outside
/// years 0..=9999 are an evaluation error.
fn inc_impl(iso: &str, amount: INT, unit: &str) -> Result<GrelDate, Box<rhai::EvalAltResult>> {
    if crate::value::validate_iso8601_utc(iso).is_err() {
        return Err(format!("inc: '{iso}' is not a valid ISO-8601 UTC date").into());
    }
    let num = |start: usize, len: usize| -> i64 { iso[start..start + len].parse().unwrap_or(0) };
    let (y, mo, d) = (num(0, 4), num(5, 2), num(8, 2));
    let (h, mi, s) = (num(11, 2), num(14, 2), num(17, 2));
    let amount = amount as i128;
    let tod = (h * 3600 + mi * 60 + s) as i128;
    let base_days = days_from_civil(y, mo, d) as i128;
    // All arithmetic in i128 so extreme user amounts cannot overflow.
    // Year/month arms range-check the target year BEFORE calling
    // days_from_civil (which works in i64 and would overflow for
    // extreme years).
    let out_of_range = || -> Box<rhai::EvalAltResult> {
        "inc: result is outside the representable range (years 0..=9999)".into()
    };
    let (days, secs): (i128, i128) = match unit {
        "year" | "years" => {
            let ny = y as i128 + amount;
            if !(0..=9999).contains(&ny) {
                return Err(out_of_range());
            }
            let nd = (d as i128).min(days_in_month(ny as i64, mo) as i128);
            (days_from_civil(ny as i64, mo, nd as i64) as i128, tod)
        }
        "month" | "months" => {
            let total = y as i128 * 12 + (mo as i128 - 1) + amount;
            let ny = total.div_euclid(12);
            let nm = total.rem_euclid(12) + 1;
            if !(0..=9999).contains(&ny) {
                return Err(out_of_range());
            }
            let nd = (d as i128).min(days_in_month(ny as i64, nm as i64) as i128);
            (days_from_civil(ny as i64, nm as i64, nd as i64) as i128, tod)
        }
        "week" | "weeks" | "w" => (base_days + amount * 7, tod),
        "day" | "days" | "d" => (base_days + amount, tod),
        "hour" | "hours" | "h" => (base_days, tod + amount * 3600),
        "minute" | "minutes" | "min" => (base_days, tod + amount * 60),
        "second" | "seconds" | "sec" | "s" => (base_days, tod + amount),
        // OpenRefine units this engine cannot represent (second
        // precision): recognized so the error message is accurate.
        "milliseconds" | "ms" | "S" | "nanos" | "nano" | "n" => {
            return Err(format!(
                "inc: unit '{unit}' is not supported (dates have second precision)"
            )
            .into())
        }
        other => {
            return Err(format!(
                "inc: unknown time unit '{other}' (accepted: year, month, week, day, hour, minute, second; units are case-sensitive)"
            )
            .into())
        }
    };
    // Normalize seconds into days.
    let days = days + secs.div_euclid(86_400);
    let secs = secs.rem_euclid(86_400);
    // Range-check before casting back to i64: the ISO form requires
    // exactly four year digits (years 0..=9999).
    let min_days = days_from_civil(0, 1, 1) as i128;
    let max_days = days_from_civil(9999, 12, 31) as i128;
    if days < min_days || days > max_days {
        return Err(out_of_range());
    }
    let (ny, nm, nd) = civil_from_days(days as i64);
    let (nh, nmi, ns) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    let candidate = format!("{ny:04}-{nm:02}-{nd:02}T{nh:02}:{nmi:02}:{ns:02}Z");
    // Defensive re-validation (also rejects e.g. negative years that
    // would format with a sign).
    if crate::value::validate_iso8601_utc(&candidate).is_err() {
        return Err(format!("inc: result '{candidate}' is not a valid ISO-8601 UTC date").into());
    }
    Ok(GrelDate(candidate))
}

// --- toString(o, format) helpers ----------------------------------------

const MONTH_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MONTH_FULL: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
/// Weekday names indexed by [`weekday_sunday0`] (0 = Sunday).
const DAY_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const DAY_FULL: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// OpenRefine ToString's two-argument form: dates format with a
/// java.time `DateTimeFormatter` pattern subset, numbers with a
/// `String.format` subset; any other receiver type is an evaluation
/// error (as in OpenRefine).
fn to_string_with_format(v: &Dynamic, format: &str) -> Result<String, Box<rhai::EvalAltResult>> {
    if v.is::<GrelDate>() {
        format_date_pattern(&v.clone().cast::<GrelDate>().0, format)
    } else if v.is::<INT>() || v.is::<FLOAT>() {
        format_number(v, format)
    } else {
        Err("toString: the two-argument form requires a date or number value".into())
    }
}

/// `join(a, sep, format)` (OpenRefine issue #4962 — BEYOND-PARITY
/// addition; master's Join accepts two arguments): formats each
/// element exactly as toString's two-argument form does
/// (to_string_with_format) and joins the results with `sep`. Every
/// element must be a date or a number when a format is given (the
/// same restriction as toString's two-argument form, which master
/// also enforces with an EvalError). The error names the failing
/// element index so it is actionable.
fn join_with_format_impl(
    a: &Array,
    sep: &str,
    format: &str,
) -> Result<String, Box<rhai::EvalAltResult>> {
    let mut parts: Vec<String> = Vec::with_capacity(a.len());
    for (i, item) in a.iter().enumerate() {
        let s = to_string_with_format(item, format).map_err(|e| -> Box<rhai::EvalAltResult> {
            format!("join: element {i}: {e}").into()
        })?;
        parts.push(s);
    }
    Ok(parts.join(sep))
}

/// Formats a validated ISO-8601 UTC date with a subset of
/// java.time's `DateTimeFormatter.ofPattern` letters: `y` (year;
/// width 2 = two-digit, else zero-padded to width), `M` (month;
/// width 3 = short name, >= 4 = full name), `d`, `H`, `m`, `s`
/// (zero-padded to width when width >= 2), `E` (weekday name;
/// width <= 3 short, >= 4 full). Single quotes delimit literal
/// text (`''` is an escaped quote). Names are hardcoded English
/// (Java uses the default locale); unsupported pattern letters are
/// an evaluation error (Java throws IllegalArgumentException, which
/// OpenRefine surfaces as an error).
fn format_date_pattern(iso: &str, pattern: &str) -> Result<String, Box<rhai::EvalAltResult>> {
    if crate::value::validate_iso8601_utc(iso).is_err() {
        return Err(format!("toString: '{iso}' is not a valid ISO-8601 UTC date").into());
    }
    let num = |start: usize, len: usize| -> i64 { iso[start..start + len].parse().unwrap_or(0) };
    let (y, mo, d) = (num(0, 4), num(5, 2), num(8, 2));
    let (h, mi, s) = (num(11, 2), num(14, 2), num(17, 2));
    let days = days_from_civil(y, mo, d);
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            // Two adjacent quotes are an escaped literal apostrophe
            // (java.time: '' outputs a single ' inside or outside a
            // quoted literal); a lone quote opens a quoted literal.
            if i + 1 < chars.len() && chars[i + 1] == '\'' {
                out.push('\'');
                i += 2;
                continue;
            }
            // Quoted literal.
            i += 1;
            loop {
                if i >= chars.len() {
                    return Err("toString: unterminated quote in date format pattern".into());
                }
                if chars[i] == '\'' {
                    if i + 1 < chars.len() && chars[i + 1] == '\'' {
                        out.push('\'');
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    out.push(chars[i]);
                    i += 1;
                }
            }
            continue;
        }
        if c.is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i] == c {
                i += 1;
            }
            let width = i - start;
            match c {
                'y' => {
                    if width == 2 {
                        out.push_str(&format!("{:02}", y.rem_euclid(100)));
                    } else if width == 1 {
                        out.push_str(&y.to_string());
                    } else {
                        out.push_str(&format!("{y:0width$}"));
                    }
                }
                'M' => match width {
                    1 => out.push_str(&mo.to_string()),
                    2 => out.push_str(&format!("{mo:02}")),
                    3 => out.push_str(MONTH_SHORT[(mo - 1) as usize]),
                    _ => out.push_str(MONTH_FULL[(mo - 1) as usize]),
                },
                'd' => push_padded(&mut out, d, width),
                'H' => push_padded(&mut out, h, width),
                'm' => push_padded(&mut out, mi, width),
                's' => push_padded(&mut out, s, width),
                'E' => {
                    let idx = weekday_sunday0(days) as usize;
                    if width <= 3 {
                        out.push_str(DAY_SHORT[idx]);
                    } else {
                        out.push_str(DAY_FULL[idx]);
                    }
                }
                other => {
                    return Err(format!(
                        "toString: unsupported date pattern letter '{other}' (supported: y M d H m s E)"
                    )
                    .into())
                }
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    Ok(out)
}

/// Appends `n` zero-padded to `width` digits (no padding when
/// width <= 1), matching DateTimeFormatter's numeric fields.
fn push_padded(out: &mut String, n: i64, width: usize) {
    if width <= 1 {
        out.push_str(&n.to_string());
    } else {
        out.push_str(&format!("{n:0width$}"));
    }
}

/// Formats a number with a subset of Java's `String.format`
/// conversions: `%%`, `%d` (integers only — Java rejects non-integral
/// numbers for %d), `%f` (default precision 6) and `%.Nf`, each with
/// optional `0`/`-` flags and field width (e.g. `%02d`, `%-5d`,
/// `%08.2f`) — the flags/width support was added for OpenRefine issue
/// #4962 (join format specifications). Unsupported conversions
/// (%s/%x/%e/..., other flags) are an evaluation error. Precision is
/// capped at 30 and width at 1000 (resource guards; Java supports
/// arbitrary values via BigDecimal/large allocations — documented
/// deviations).
fn format_number(v: &Dynamic, format: &str) -> Result<String, Box<rhai::EvalAltResult>> {
    let is_int = v.is::<INT>();
    let x: FLOAT = if is_int {
        v.clone().cast::<INT>() as FLOAT
    } else {
        v.clone().cast::<FLOAT>()
    };
    let chars: Vec<char> = format.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        i += 1;
        if i >= chars.len() {
            return Err("toString: incomplete '%' conversion in number format".into());
        }
        // Optional flags (subset of Java's): '0' zero-pads to the
        // field width, '-' left-aligns. Java throws on '0' without a
        // width and on '0' combined with '-'.
        let mut zero_pad = false;
        let mut left_align = false;
        while i < chars.len() && (chars[i] == '0' || chars[i] == '-') {
            if chars[i] == '0' {
                zero_pad = true;
            } else {
                left_align = true;
            }
            i += 1;
        }
        if zero_pad && left_align {
            return Err(
                "toString: the '0' and '-' flags are mutually exclusive in number formats".into(),
            );
        }
        // Optional field width (capped as a resource guard; Java would
        // attempt the allocation).
        let mut width: Option<usize> = None;
        let width_start = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if width_start < i {
            let digits: String = chars[width_start..i].iter().collect();
            match digits.parse::<u32>() {
                Ok(w) if (1..=1000).contains(&w) => width = Some(w as usize),
                Ok(_) => {
                    return Err(
                        "toString: width must be between 1 and 1000 in number formats".into()
                    );
                }
                Err(_) => return Err("toString: invalid width in number format".into()),
            }
        }
        if (zero_pad || left_align) && width.is_none() {
            return Err("toString: the '0'/'-' flags require a width in number formats".into());
        }
        // Optional precision comes BEFORE the conversion char in Java
        // (%.2f), not after it (%f.2).
        let mut prec: Option<usize> = None;
        if i < chars.len() && chars[i] == '.' {
            i += 1;
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if start == i {
                return Err("toString: expected precision digits after '.' in number format".into());
            }
            let digits: String = chars[start..i].iter().collect();
            match digits.parse::<u32>() {
                Ok(p) if p <= 30 => prec = Some(p as usize),
                Ok(_) => {
                    return Err("toString: precision above 30 is not supported".into());
                }
                Err(_) => {
                    return Err("toString: invalid precision in number format".into());
                }
            }
        }
        if i >= chars.len() {
            return Err("toString: incomplete '%' conversion in number format".into());
        }
        match chars[i] {
            '%' => {
                if prec.is_some() || width.is_some() || zero_pad || left_align {
                    return Err("toString: %% takes no flags, width or precision".into());
                }
                out.push('%');
                i += 1;
            }
            'd' => {
                if prec.is_some() {
                    return Err("toString: %d takes no precision".into());
                }
                if !is_int {
                    return Err(
                        "toString: %d requires an integer value (Java's String.format rejects non-integral numbers for %d)"
                            .into(),
                    );
                }
                let s = v.clone().cast::<INT>().to_string();
                out.push_str(&pad_width(&s, width, zero_pad, left_align));
                i += 1;
            }
            'f' => {
                let s = format_fixed(x, prec.unwrap_or(6));
                out.push_str(&pad_width(&s, width, zero_pad, left_align));
                i += 1;
            }
            other => {
                return Err(format!(
                    "toString: unsupported format conversion '%{other}' (supported: %d, %f, %.Nf, %% with optional 0/- flags and width, e.g. %02d, %-5d, %08.2f)"
                )
                .into())
            }
        }
    }
    Ok(out)
}

/// Pads a formatted number to `width` per Java's String.format: with
/// the '0' flag, zeros are inserted after any leading sign; otherwise
/// spaces pad on the left (right-aligned), or on the right with the
/// '-' flag (left-aligned). No truncation when the value is already
/// wider than the field. NaN/infinity renderings ("NaN",
/// "Infinity", "-Infinity") are space-padded even with the '0' flag,
/// matching Java (which ignores zero-padding for non-finite values).
fn pad_width(s: &str, width: Option<usize>, zero_pad: bool, left_align: bool) -> String {
    let w = match width {
        Some(w) => w,
        None => return s.to_string(),
    };
    let len = s.chars().count();
    if len >= w {
        return s.to_string();
    }
    let pad = w - len;
    if left_align {
        return format!("{}{}", s, " ".repeat(pad));
    }
    let numeric = s.starts_with('-') || s.chars().next().is_some_and(|c| c.is_ascii_digit());
    if zero_pad && numeric {
        if let Some(rest) = s.strip_prefix('-') {
            return format!("-{}{}", "0".repeat(pad), rest);
        }
        return format!("{}{}", "0".repeat(pad), s);
    }
    format!("{}{}", " ".repeat(pad), s)
}

/// Fixed-notation formatting like Java's `%f` family: `prec` digits
/// after the point, rounding half away from zero on exact ties
/// (Java's String.format uses HALF_UP on the exact decimal value of
/// the double; pre-scaling by a power of ten and using f64::round
/// reproduces that for ties, with binary floating point making
/// exact ties rare — a documented deviation). NaN and infinities
/// render as Java does ("NaN", "Infinity", "-Infinity").
fn format_fixed(x: FLOAT, prec: usize) -> String {
    if x.is_nan() {
        return "NaN".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    let scale = 10f64.powi(prec as i32);
    let scaled = x * scale;
    if scaled.is_finite() {
        let rounded = scaled.round() / scale;
        format!("{rounded:.prec$}")
    } else {
        // |x| too large for pre-scaling; Rust's formatter is
        // correctly rounded, so format directly.
        format!("{x:.prec$}")
    }
}

// --- smartSplit / partition / replaceEach helpers -----------------------

/// Whether `pat` matches `chars` at `pos`.
fn matches_at(chars: &[char], pos: usize, pat: &[char]) -> bool {
    pos + pat.len() <= chars.len() && chars[pos..pos + pat.len()] == *pat
}

/// GREL smartSplit(s, sep?): splits `s` on a delimiter while
/// honoring double-quoted sections, approximating OpenRefine's
/// SmartSplit (univocity CsvParser.parseLine with default format,
/// ignoreLeading/TrailingWhitespaces disabled). Delimiter: `sep`
/// when given (multi-character allowed), else a tab when `s`
/// contains one, else a comma. Supported subset: a field starting
/// with `"` is quoted (the closing `"` ends the quoted section and
/// `""` inside quotes is an escaped quote); whitespace is
/// preserved. Documented deviations: characters between a closing
/// quote and the next delimiter are appended literally; an
/// unterminated quote consumes the rest of the string; a quote not
/// at field start is literal; empty input yields one empty field;
/// an empty separator is an error; univocity's per-column length
/// limit and regex separators are not implemented.
fn smart_split_impl(s: &str, sep: Option<&str>) -> Result<Array, Box<rhai::EvalAltResult>> {
    let delim: &str = match sep {
        Some(d) => {
            if d.is_empty() {
                return Err("smartSplit: separator must not be empty".into());
            }
            d
        }
        None => {
            if s.contains('\t') {
                "\t"
            } else {
                ","
            }
        }
    };
    let chars: Vec<char> = s.chars().collect();
    let dchars: Vec<char> = delim.chars().collect();
    let n = chars.len();
    let mut fields: Vec<String> = Vec::new();
    let mut i = 0usize;
    loop {
        let mut field = String::new();
        if i < n && chars[i] == '"' {
            // Quoted field.
            i += 1;
            while i < n {
                if chars[i] == '"' {
                    if i + 1 < n && chars[i + 1] == '"' {
                        field.push('"');
                        i += 2;
                    } else {
                        i += 1; // closing quote
                        break;
                    }
                } else {
                    field.push(chars[i]);
                    i += 1;
                }
            }
            // Characters after the closing quote up to the delimiter
            // are appended literally (documented approximation).
            while i < n && !matches_at(&chars, i, &dchars) {
                field.push(chars[i]);
                i += 1;
            }
        } else {
            while i < n && !matches_at(&chars, i, &dchars) {
                field.push(chars[i]);
                i += 1;
            }
        }
        fields.push(field);
        if i >= n {
            break;
        }
        i += dchars.len(); // skip the delimiter
        if i >= n {
            // Trailing delimiter produces a final empty field.
            fields.push(String::new());
            break;
        }
    }
    Ok(fields.into_iter().map(Dynamic::from).collect())
}

/// GREL partition(s, fragment, omitFragment?) / rpartition: splits
/// `s` around the first (last) occurrence of a string fragment,
/// following OpenRefine's Partition.java / RPartition.java. With
/// `omit` the fragment itself is left out (2-element array);
/// otherwise a 3-element array [before, fragment, after] is
/// returned. When the fragment is not found the result is
/// [s, ""] (omit) or [s, "", ""] — matching Java, including the
/// empty-fragment edge (partition("") -> ["", "", s],
/// rpartition("") -> [s, "", ""]). The regex-fragment form lives in
/// [`partition_regex_impl`].
fn partition_impl(s: &str, frag: &str, omit: bool, from_end: bool) -> Array {
    let m = if from_end {
        s.match_indices(frag).last()
    } else {
        s.match_indices(frag).next()
    };
    let parts: Vec<String> = match m {
        Some((from, matched)) => {
            let to = from + matched.len();
            if omit {
                vec![s[..from].to_string(), s[to..].to_string()]
            } else {
                vec![
                    s[..from].to_string(),
                    s[from..to].to_string(),
                    s[to..].to_string(),
                ]
            }
        }
        None => {
            if omit {
                vec![s.to_string(), String::new()]
            } else {
                vec![s.to_string(), String::new(), String::new()]
            }
        }
    };
    parts.into_iter().map(Dynamic::from).collect()
}

// --- regex literal helpers ------------------------------------------------

/// Compiles a regex literal source into a [`GrelRegex`]. Validation
/// happens when the literal is evaluated (OpenRefine compiles at
/// parse time; the same error class surfaces either way, as
/// [`RefineError::Expression`]). The `regex` crate rejects
/// look-around and backreferences, which Java supports — a
/// documented deviation.
fn grel_regex_impl(
    source: &str,
    case_insensitive: bool,
) -> Result<GrelRegex, Box<rhai::EvalAltResult>> {
    let compiled = crate::grid::build_regex(source, case_insensitive)
        .map_err(|e| -> Box<rhai::EvalAltResult> {
            format!("bad regular expression /{source}/: {e}").into()
        })?;
    Ok(GrelRegex {
        source: source.to_string(),
        case_insensitive,
        compiled,
    })
}

/// The evaluation error for a non-indexable `grel_index` receiver
/// (GREL has no bit-field or from-end indexing; see rewrite_range).
fn grel_non_indexable(type_name: &str) -> Box<rhai::EvalAltResult> {
    format!("grel_index: non-indexable receiver of type '{type_name}'").into()
}

/// Array receiver for `grel_index`: the element at `idx`.
/// Bounds-checked: negative indices and indices >= length are an
/// evaluation error. Deviation from rhai native indexing (stricter
/// stance): rhai counts negative indices from the end; GREL/master
/// has no from-end indexing, so they error here.
fn grel_index_array_impl(arr: &Array, idx: INT) -> Result<Dynamic, Box<rhai::EvalAltResult>> {
    let len = arr.len() as INT;
    if idx < 0 || idx >= len {
        return Err(format!("grel_index: array index {idx} out of bounds (length {len})").into());
    }
    Ok(arr[idx as usize].clone())
}

/// String receiver for `grel_index`: the one-character string at
/// `idx` (char-based, like `substring`). Bounds-checked; negative
/// indices are an error (rhai native counts from the end).
/// Deviation: rhai native yields a `char` value; we yield a
/// one-character string, consistent with `get(s, from)` and
/// master's charAt returning a string.
fn grel_index_str_impl(s: &str, idx: INT) -> Result<Dynamic, Box<rhai::EvalAltResult>> {
    let len = s.chars().count() as INT;
    if idx < 0 || idx >= len {
        return Err(format!("grel_index: string index {idx} out of bounds (length {len})").into());
    }
    match s.chars().nth(idx as usize) {
        Some(ch) => Ok(Dynamic::from(ch.to_string())),
        None => Err(
            format!("grel_index: string index {idx} out of bounds (length {len})").into(),
        ),
    }
}

/// If a regex literal starts at `open` (chars[open] == '/'), returns
/// (position after the literal, body, case_insensitive); otherwise
/// None (unterminated). Mirrors OpenRefine's Scanner: a backslash
/// escapes the next char (both kept verbatim in the body), an
/// unescaped '/' closes the literal, and an immediately following
/// 'i' sets the case-insensitive flag. Character classes containing
/// '/' are NOT tracked — the same limitation as OpenRefine's
/// scanner.
fn scan_regex_literal(chars: &[char], open: usize, end: usize) -> Option<(usize, String, bool)> {
    let mut body = String::new();
    let mut j = open + 1;
    while j < end {
        let c = chars[j];
        if c == '\\' {
            body.push(c);
            if j + 1 < end {
                body.push(chars[j + 1]);
                j += 2;
            } else {
                j += 1;
            }
            continue;
        }
        if c == '/' {
            let mut k = j + 1;
            let mut case_insensitive = false;
            if k < end && chars[k] == 'i' {
                case_insensitive = true;
                k += 1;
            }
            return Some((k, body, case_insensitive));
        }
        body.push(c);
        j += 1;
    }
    None
}

/// Escapes a regex body for embedding in a double-quoted rhai string
/// literal. Only backslash and double-quote are escaped so the
/// body's own regex escapes (e.g. `\d`) survive verbatim.
fn escape_rhai_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(c),
        }
    }
    out
}

/// Whether a '/' at the next position would start a regex literal,
/// given the last significant character — mirrors the regexPossible
/// argument of OpenRefine's Parser/Scanner: possible at expression
/// start and after operators, '(', '[' and ','; not possible after
/// identifiers, numbers, strings, regexes, ')', ']' or '.'. Returns
/// None for characters that leave the state unchanged (whitespace).
fn regex_possible_after(c: char) -> Option<bool> {
    match c {
        ')' | ']' | '}' | '.' => Some(false),
        '(' | '[' | ',' | '+' | '-' | '*' | '%' | '<' | '>' | '=' | '!' | '&' | '|' | '^'
        | '?' | ':' | ';' => Some(true),
        _ => None,
    }
}

/// GREL match(s, p): FULL-match semantics (Java Matcher.matches()).
/// Returns an array of the capture groups (1..=groupCount) when the
/// whole string matches, or null when it does not; a group that did
/// not participate yields null, as in Java. The pattern is anchored
/// with a non-capturing wrapper so group numbering is preserved.
fn match_impl(
    s: &str,
    source: &str,
    case_insensitive: bool,
) -> Result<Dynamic, Box<rhai::EvalAltResult>> {
    let anchored = format!("\\A(?:{})\\z", source);
    let re = crate::grid::build_regex(&anchored, case_insensitive)
        .map_err(|e| -> Box<rhai::EvalAltResult> {
            format!("bad regular expression /{source}/: {e}").into()
        })?;
    match re.captures(s) {
        None => Ok(Dynamic::UNIT),
        Some(caps) => {
            let mut arr = Array::new();
            for i in 1..caps.len() {
                match caps.get(i) {
                    Some(m) => arr.push(Dynamic::from(m.as_str().to_string())),
                    None => arr.push(Dynamic::UNIT),
                }
            }
            Ok(Dynamic::from_array(arr))
        }
    }
}

/// GREL find(s, regex): all non-overlapping matches (group 0 each),
/// following Find.java's Matcher.find() loop.
fn find_regex_impl(s: &str, re: &regex::Regex) -> Array {
    re.find_iter(s)
        .map(|m| Dynamic::from(m.as_str().to_string()))
        .collect()
}

/// GREL find(s, string): every occurrence, returning the search
/// string itself per occurrence. Find.java advances the index by ONE
/// char after each match, so overlapping occurrences count (e.g.
/// find("aaa", "aa") yields two matches). An empty search string
/// loops forever in OpenRefine (String.indexOf("", i) never returns
/// -1); this port returns an evaluation error instead.
fn find_string_impl(s: &str, p: &str) -> Result<Array, Box<rhai::EvalAltResult>> {
    if p.is_empty() {
        return Err("find: empty search string (OpenRefine loops forever on this input)".into());
    }
    let mut arr = Array::new();
    let mut from = 0usize;
    loop {
        if from > s.len() {
            break;
        }
        let Some(rel) = s[from..].find(p) else {
            break;
        };
        arr.push(Dynamic::from(p.to_string()));
        from += rel + 1;
        // Advance to the next char boundary (Java advances one
        // UTF-16 code unit; byte-wise +1 could split a char here).
        while from < s.len() && !s.is_char_boundary(from) {
            from += 1;
        }
    }
    Ok(arr)
}

/// GREL split(s, regex, preserve?) — Split.java's Pattern branch:
/// Java's limit=0 split discards trailing empty tokens, and
/// OpenRefine filters empty tokens out unless preserve is set.
fn split_regex_impl(s: &str, re: &regex::Regex, preserve: bool) -> Array {
    let mut parts: Vec<&str> = re.split(s).collect();
    while matches!(parts.last(), Some(last) if last.is_empty()) {
        parts.pop();
    }
    if !preserve {
        parts.retain(|p| !p.is_empty());
    }
    parts
        .into_iter()
        .map(|p| Dynamic::from(p.to_string()))
        .collect()
}

/// GREL replace(s, regex, replacement) — Replace.java's Pattern
/// branch: Matcher.replaceAll. The replacement supports $group
/// references; the regex crate uses the same $1/${name} syntax.
/// Documented deviations: Java also treats backslash as an escape in
/// replacements and throws on invalid group references, where the
/// regex crate copies them literally.
fn replace_regex_impl(s: &str, re: &regex::Regex, repl: &str) -> String {
    re.replace_all(s, repl).into_owned()
}

/// GREL partition/rpartition with a regex fragment — Partition.java's
/// Pattern branch: the first (last) match span splits the string,
/// with the same array shapes as the string-fragment form
/// ([before, fragment, after], or 2 elements when omitting;
/// [s, "", ""] / [s, ""] when not found).
fn partition_regex_impl(s: &str, re: &regex::Regex, omit: bool, from_end: bool) -> Array {
    let m = if from_end {
        re.find_iter(s).last()
    } else {
        re.find(s)
    };
    let parts: Vec<String> = match m {
        Some(m) => {
            let (from, to) = (m.start(), m.end());
            if omit {
                vec![s[..from].to_string(), s[to..].to_string()]
            } else {
                vec![
                    s[..from].to_string(),
                    s[from..to].to_string(),
                    s[to..].to_string(),
                ]
            }
        }
        None => {
            if omit {
                vec![s.to_string(), String::new()]
            } else {
                vec![s.to_string(), String::new(), String::new()]
            }
        }
    };
    parts.into_iter().map(Dynamic::from).collect()
}

// --- additional math / array / date helpers (batch 3) ---------------------

/// Even.java roundUpToEven: ceil(x), then +1 if the result is odd.
/// Returns a double — these are rounding functions, not boolean tests.
fn even_impl(x: FLOAT) -> FLOAT {
    let t = x.ceil();
    if t % 2.0 == 0.0 {
        t
    } else {
        t + 1.0
    }
}

/// Odd.java roundUpToOdd: ceil(x), then +1 if the result is even.
fn odd_impl(x: FLOAT) -> FLOAT {
    let t = x.ceil();
    if t % 2.0 == 0.0 {
        t + 1.0
    } else {
        t
    }
}

/// GreatestCommonDenominator.java: `b == 0 ? a : GCD(b, a % b)` on
/// doubles, ported iteratively (Rust's f64 % has Java's fmod
/// semantics, including signs and NaN).
fn gcd_impl(a: FLOAT, b: FLOAT) -> FLOAT {
    let (mut a, mut b) = (a, b);
    while b != 0.0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a
}

/// LeastCommonMultiple.java's brute force: the smallest multiple of
/// the larger value divisible by the smaller, else larger*smaller.
/// Ported with an iteration cap — Java loops up to max(a, b) times
/// (effectively hanging on huge inputs); beyond the cap we return an
/// evaluation error (documented deviation).
fn lcm_impl(a: FLOAT, b: FLOAT) -> Result<FLOAT, Box<rhai::EvalAltResult>> {
    const MAX_ITERATIONS: u64 = 1_000_000;
    let (larger, smaller) = if b > a { (b, a) } else { (a, b) };
    let mut i = 1.0f64;
    let mut iterations = 0u64;
    while i <= larger {
        if (larger * i) % smaller == 0.0 {
            return Ok(larger * i);
        }
        i += 1.0;
        iterations += 1;
        if iterations > MAX_ITERATIONS {
            return Err(format!(
                "lcm: search exceeded {MAX_ITERATIONS} iterations (OpenRefine loops up to max(a, b) times)"
            )
            .into());
        }
    }
    Ok(larger * smaller)
}

/// Java Number.intValue() for a Long: narrows to 32 bits with
/// wraparound.
fn java_int_value_int(n: INT) -> i64 {
    n as i32 as i64
}

/// Java Number.intValue() for a Double: NaN -> 0, saturates to the
/// int range, truncates toward zero.
fn java_int_value_float(n: FLOAT) -> i64 {
    if n.is_nan() {
        0
    } else if n >= i32::MAX as FLOAT {
        i32::MAX as i64
    } else if n <= i32::MIN as FLOAT {
        i32::MIN as i64
    } else {
        n as i64
    }
}

/// FactN.java factorial(i, step): i < 0 is an error, i <= 1 is 1,
/// otherwise i * factorial(i - step, step) with an overflow error.
/// Ported iteratively, multiplying from the smallest factor up so the
/// partial products match Java's recursion order. Non-positive steps
/// recurse forever in OpenRefine (StackOverflowError); we error
/// (documented deviation).
fn factorial_impl(n: i64, step: i64) -> Result<INT, Box<rhai::EvalAltResult>> {
    if step <= 0 {
        return Err(
            "factn: step must be positive (OpenRefine stack-overflows on non-positive steps)"
                .into(),
        );
    }
    if n < 0 {
        return Err("fact: can't compute the factorial of a negative number".into());
    }
    // Collect the factors (n, n-step, ... while > 1), then multiply
    // from the smallest up, matching Java's recursion order. The
    // factor count is capped: Java recurses once per factor and
    // dies with StackOverflowError on deep inputs, where this
    // iterative port would otherwise run out of memory (documented
    // deviation).
    const MAX_FACTORS: usize = 100_000;
    let mut factors: Vec<i64> = Vec::new();
    let mut i = n;
    while i > 1 {
        factors.push(i);
        if factors.len() > MAX_FACTORS {
            return Err(
                "fact: recursion too deep (OpenRefine stack-overflows on this input)".into(),
            );
        }
        i -= step;
        if i < 0 {
            return Err("fact: can't compute the factorial of a negative number".into());
        }
    }
    let mut result: i128 = 1;
    for &f in factors.iter().rev() {
        result *= f as i128;
        if result > INT::MAX as i128 {
            return Err("fact: integer overflow computing factorial".into());
        }
    }
    Ok(result as INT)
}

/// Combin.java combination(n, k): Pascal-triangle DP returning
/// binomial[n][k], with Java's "Range limit exceeded" error when the
/// wrapped long turns negative. Ported with two rows and a cell cap
/// (Java allocates the full (n+1)x(k+1) table and OOMs on huge
/// inputs; we error — documented deviation).
fn combin_impl(n: i64, k: i64) -> Result<INT, Box<rhai::EvalAltResult>> {
    if n < 0 || k < 0 {
        return Err("combin: negative arguments (Java throws NegativeArraySizeException)".into());
    }
    // Cap check on the i64 values (u128 math cannot overflow) BEFORE
    // casting to usize: the cast truncates on 32-bit targets such as
    // wasm32, and the (n+1)*(k+1) product can overflow u64.
    const MAX_CELLS: u128 = 1_000_000;
    if (n as u128 + 1) * (k as u128 + 1) > MAX_CELLS {
        return Err("combin: range limit exceeded (table too large)".into());
    }
    // After the cap both n and k are below 1_000_000, so the usize
    // casts are exact on every target.
    let (n, k) = (n as usize, k as usize);
    // binomial[i][0] = 1; binomial[0][j] = 0 for j >= 1.
    let mut prev: Vec<i64> = vec![0; k + 1];
    prev[0] = 1;
    for _i in 1..=n {
        let mut cur: Vec<i64> = vec![0; k + 1];
        cur[0] = 1;
        for j in 1..=k {
            let v = prev[j - 1].wrapping_add(prev[j]);
            if v < 0 {
                return Err("combin: range limit exceeded".into());
            }
            cur[j] = v;
        }
        prev = cur;
    }
    Ok(prev[k])
}

/// Unicode.java returns one entry per UTF-16 code unit: its
/// `codePointAt` loop yields an astral character's full code point
/// at the lead-surrogate index AND the low-surrogate value at the
/// trail index. DEVIATION (OpenRefine issue #8076): we iterate
/// Unicode code points (Rust `chars`) instead, so an astral
/// character yields exactly one entry — the issue's requested
/// behavior; master still has the UTF-16 quirk. (Rust strings
/// cannot hold unpaired surrogates, so that Java edge case cannot
/// arise here.)
fn unicode_impl(s: &str) -> Array {
    s.chars().map(|c| Dynamic::from(c as u32 as INT)).collect()
}

/// Maps a Unicode general category to the name Java's
/// UnicodeType.java prints for the corresponding
/// `Character.getType` constant (e.g. UppercaseLetter →
/// "uppercase letter", OpenPunctuation → "start punctuation").
/// The enum is non-exhaustive, so the wildcard arm maps future
/// variants to Java's "unknown" default.
fn category_name(category: GeneralCategory) -> &'static str {
    match category {
        GeneralCategory::UppercaseLetter => "uppercase letter",
        GeneralCategory::LowercaseLetter => "lowercase letter",
        GeneralCategory::TitlecaseLetter => "titlecase letter",
        GeneralCategory::ModifierLetter => "modifier letter",
        GeneralCategory::OtherLetter => "other letter",
        GeneralCategory::NonspacingMark => "non spacing mark",
        GeneralCategory::EnclosingMark => "enclosing mark",
        GeneralCategory::SpacingMark => "combining spacing mark",
        GeneralCategory::DecimalNumber => "decimal digit number",
        GeneralCategory::LetterNumber => "letter number",
        GeneralCategory::OtherNumber => "other number",
        GeneralCategory::SpaceSeparator => "space separator",
        GeneralCategory::LineSeparator => "line separator",
        GeneralCategory::ParagraphSeparator => "paragraph separator",
        GeneralCategory::Control => "control",
        GeneralCategory::Format => "format",
        GeneralCategory::PrivateUse => "private use",
        GeneralCategory::Surrogate => "surrogate",
        GeneralCategory::DashPunctuation => "dash punctuation",
        GeneralCategory::OpenPunctuation => "start punctuation",
        GeneralCategory::ClosePunctuation => "end punctuation",
        GeneralCategory::ConnectorPunctuation => "connector punctuation",
        GeneralCategory::OtherPunctuation => "other punctuation",
        GeneralCategory::MathSymbol => "math symbol",
        GeneralCategory::CurrencySymbol => "currency symbol",
        GeneralCategory::ModifierSymbol => "modifier symbol",
        GeneralCategory::OtherSymbol => "other symbol",
        GeneralCategory::InitialPunctuation => "initial quote punctuation",
        GeneralCategory::FinalPunctuation => "final quote punctuation",
        GeneralCategory::Unassigned => "unassigned",
        _ => "unknown",
    }
}

/// The general category of one UTF-16 code unit, mirroring Java's
/// `Character.getType(char)`: surrogate units (lead or trail) are
/// `Surrogate`; every other unit is a valid scalar value whose
/// category comes from the Unicode tables.
fn utf16_unit_category(unit: u16) -> GeneralCategory {
    if (0xD800..0xE000).contains(&unit) {
        GeneralCategory::Surrogate
    } else {
        // Non-surrogate u16 values are always valid scalar values.
        get_general_category(char::from_u32(unit as u32).unwrap_or(char::REPLACEMENT_CHARACTER))
    }
}

/// GREL `unicodeType(s)` — UnicodeType.java has the same UTF-16
/// `codePointAt` loop as Unicode.java (an astral character yields
/// its own category at the lead-surrogate index and "surrogate" at
/// the trail index). DEVIATION (OpenRefine issue #8076): like
/// `unicode_impl`, we iterate Unicode code points, so an astral
/// character yields exactly one category entry.
/// `split_by_char_type_impl` below deliberately still segments by
/// UTF-16 units (commons-lang).
fn unicode_type_impl(s: &str) -> Array {
    s.chars()
        .map(|c| Dynamic::from(category_name(get_general_category(c)).to_string()))
        .collect()
}

/// GREL `splitByCharType(s)` — SplitByCharType.java delegates to
/// commons-lang3 `StringUtils.splitByCharacterType`: maximal runs of
/// UTF-16 code units sharing a `Character.getType` category. Empty
/// input yields an empty array (commons-lang). Segmentation is by
/// UTF-16 units, so an astral character forms a run of two
/// surrogate-category units, exactly like Java; runs are rebuilt
/// with `from_utf16_lossy`, which recombines pairs losslessly (a
/// pair always shares the Surrogate category, so runs never split
/// one).
fn split_by_char_type_impl(s: &str) -> Array {
    let units: Vec<u16> = s.encode_utf16().collect();
    if units.is_empty() {
        return Array::new();
    }
    let mut arr = Array::new();
    let mut start = 0usize;
    let mut current = utf16_unit_category(units[0]);
    for pos in 1..units.len() {
        let category = utf16_unit_category(units[pos]);
        if category != current {
            arr.push(Dynamic::from(String::from_utf16_lossy(
                &units[start..pos],
            )));
            start = pos;
            current = category;
        }
    }
    arr.push(Dynamic::from(String::from_utf16_lossy(&units[start..])));
    arr
}

/// Zip.java: an array of arrays pairing the i-th elements, stopping
/// at the shortest input.
fn zip_impl(arrays: &[Array]) -> Array {
    let min_len = arrays.iter().map(|a| a.len()).min().unwrap_or(0);
    let mut out = Array::with_capacity(min_len);
    for i in 0..min_len {
        let row: Array = arrays.iter().map(|a| a[i].clone()).collect();
        out.push(Dynamic::from_array(row));
    }
    out
}

/// TimeSinceUnixEpochToDate.java: epoch seconds (default),
/// milliseconds or microseconds to a date. The unit is lowercased by
/// OpenRefine itself, so matching here is case-insensitive too.
/// Sub-second precision is truncated (second-precision date type);
/// results outside years 0..=9999 are an error.
fn time_since_impl(epoch: INT, unit: Option<&str>) -> Result<GrelDate, Box<rhai::EvalAltResult>> {
    let nanos_per_unit: i128 = match unit {
        None => 1_000_000_000,
        Some(u) => match u.to_ascii_lowercase().as_str() {
            "second" => 1_000_000_000,
            "millisecond" => 1_000_000,
            "microsecond" => 1_000,
            other => {
                return Err(format!(
                    "timeSinceUnixEpochToDate: unknown unit '{other}' (accepted: second, millisecond, microsecond)"
                )
                .into())
            }
        },
    };
    let nanos = (epoch as i128) * nanos_per_unit;
    let secs = nanos.div_euclid(1_000_000_000);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let min_days = days_from_civil(0, 1, 1) as i128;
    let max_days = days_from_civil(9999, 12, 31) as i128;
    if days < min_days || days > max_days {
        return Err(
            "timeSinceUnixEpochToDate: result is outside the representable range (years 0..=9999)"
                .into(),
        );
    }
    let (y, mo, d) = civil_from_days(days as i64);
    let (h, mi, s) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    let candidate = format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z");
    if crate::value::validate_iso8601_utc(&candidate).is_err() {
        return Err(format!(
            "timeSinceUnixEpochToDate: result '{candidate}' is not a valid ISO-8601 UTC date"
        )
        .into());
    }
    Ok(GrelDate(candidate))
}

/// GREL replaceEach(s, searchArray, replaceArrayOrString), following
/// OpenRefine's ReplaceEach.java, which delegates to commons-lang3
/// `StringUtils.replaceEachRepeatedly` (3.22.0 semantics, the
/// version OpenRefine depends on):
/// - elements of both arrays are rendered with OpenRefine's
///   `StringUtils.toString` (null -> "", numbers Java-style, dates
///   ISO) — [`dynamic_to_text`] matches for scalars;
/// - a single string replace argument acts as a one-element array;
/// - if the replace array is shorter than the search array, the
///   WHOLE replace array is filled with its last element (verified
///   against OpenRefine's ReplaceEachTest); if it is longer, an
///   error; an empty replace array with a non-empty search array
///   throws in Java (index -1) and is an error here too;
/// - replacement repeats until a pass performs no replacement, at
///   most 6 passes (commons-lang3 DEFAULT_TTL = 5); because Java
///   detects convergence by reference equality, a pass that
///   replaces text with an identical string still counts as a
///   replacement, so self-replacing rules exhaust the budget and
///   error out.
fn replace_each_impl(
    s: &str,
    search: &Array,
    replace_arr: Option<&Array>,
    replace_str: Option<&str>,
) -> Result<String, Box<rhai::EvalAltResult>> {
    let search_list: Vec<String> = search.iter().map(dynamic_to_text).collect();
    let mut replace_list: Vec<String> = match (replace_arr, replace_str) {
        (Some(arr), None) => arr.iter().map(dynamic_to_text).collect(),
        (None, Some(st)) => vec![st.to_string()],
        _ => return Err("replaceEach: invalid replacement argument".into()),
    };
    if search_list.len() < replace_list.len() {
        return Err("replaceEach: the replace array must not be longer than the search array".into());
    }
    if search_list.len() != replace_list.len() {
        let Some(last) = replace_list.last().cloned() else {
            return Err("replaceEach: empty replace array with non-empty search array".into());
        };
        replace_list = vec![last; search_list.len()];
    }
    replace_each_repeatedly(s, &search_list, &replace_list)
}

/// One pass of commons-lang3's `replaceEachOnce` (3.22.0). Returns
/// None when no replacement was performed — the Java code returns
/// the input reference in that case, which
/// `replaceEachRepeatedly` relies on (reference equality) to detect
/// convergence. Rules with an empty search string are skipped; a
/// rule that stops matching is dead for the rest of the pass; among
/// simultaneous earliest matches the lowest rule index wins; each
/// rescan searches the original text from the current position.
fn replace_each_once(text: &str, search: &[String], replace: &[String]) -> Option<String> {
    if text.is_empty() || search.is_empty() || replace.is_empty() {
        return None;
    }
    let n = search.len();
    debug_assert_eq!(n, replace.len());
    let mut dead = vec![false; n];
    let mut text_index: Option<usize> = None;
    let mut replace_index = 0usize;
    for (i, rule) in search.iter().enumerate() {
        if rule.is_empty() {
            continue;
        }
        match text.find(rule.as_str()) {
            None => dead[i] = true,
            Some(p) => {
                if text_index.is_none_or(|t| p < t) {
                    text_index = Some(p);
                    replace_index = i;
                }
            }
        }
    }
    let mut ti = text_index?;
    let mut start = 0usize;
    let mut out = String::with_capacity(text.len());
    loop {
        out.push_str(&text[start..ti]);
        out.push_str(&replace[replace_index]);
        start = ti + search[replace_index].len();
        text_index = None;
        for (i, rule) in search.iter().enumerate() {
            if dead[i] || rule.is_empty() {
                continue;
            }
            match text[start..].find(rule.as_str()).map(|p| p + start) {
                None => dead[i] = true,
                Some(p) => {
                    if text_index.is_none_or(|t| p < t) {
                        text_index = Some(p);
                        replace_index = i;
                    }
                }
            }
        }
        match text_index {
            Some(next) => ti = next,
            None => break,
        }
    }
    out.push_str(&text[start..]);
    Some(out)
}

/// commons-lang3 3.22.0 `replaceEachRepeatedly`: repeats single
/// passes until one performs no replacement (convergence), at most
/// DEFAULT_TTL + 1 = 6 passes; exhausting the budget is an error
/// (Java throws IllegalStateException, which OpenRefine surfaces as
/// an evaluation error).
fn replace_each_repeatedly(
    text: &str,
    search: &[String],
    replace: &[String],
) -> Result<String, Box<rhai::EvalAltResult>> {
    const DEFAULT_TTL: usize = 5;
    let mut result = text.to_string();
    for _ in 0..=DEFAULT_TTL {
        match replace_each_once(&result, search, replace) {
            None => return Ok(result),
            Some(next) => result = next,
        }
    }
    Err("replaceEach: aborting to protect against endless replacement loops (the output of one pass is the input of another)".into())
}

// --- hashing and encoding helpers ---------------------------------------

/// Lowercase hex rendering of a digest (hand-rolled to avoid an
/// extra dependency for a trivial formatting task).
fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

/// MD5 digest as lowercase hex (RustCrypto `md-5` crate, the
/// maintained pure-Rust implementation in the RustCrypto/hashes
/// ecosystem; chosen over hand-rolling per project policy).
fn md5_hex(bytes: &[u8]) -> String {
    use md5::Digest;
    to_hex(&md5::Md5::digest(bytes))
}

/// SHA-1 digest as lowercase hex (RustCrypto `sha1` crate, same
/// ecosystem and API shape as `md-5`).
fn sha1_hex(bytes: &[u8]) -> String {
    use sha1::Digest;
    to_hex(&sha1::Sha1::digest(bytes))
}

/// Looks up a Guava `BaseEncoding` mode by name, mapped to the
/// `data-encoding` crate's constants (maintained, pure Rust,
/// no-std capable). All five modes are padded, matching Guava —
/// including base64url, which keeps '=' padding. Mode names are
/// matched CASE-SENSITIVELY, exactly like OpenRefine's
/// Encode.java/Decode.java switch (verified against the canonical
/// sources): "BASE64" is an unknown-encoding error, not base64.
fn encoding_by_name(name: &str) -> Result<data_encoding::Encoding, Box<rhai::EvalAltResult>> {
    match name {
        "base16" => Ok(data_encoding::HEXUPPER),
        "base32" => Ok(data_encoding::BASE32),
        "base32hex" => Ok(data_encoding::BASE32HEX),
        "base64" => Ok(data_encoding::BASE64),
        "base64url" => Ok(data_encoding::BASE64URL),
        other => Err(format!(
            "unknown encoding '{other}' (accepted: base16, base32, base32hex, base64, base64url; mode names are case-sensitive)"
        )
        .into()),
    }
}

/// GREL encode(s, encoding): Guava BaseEncoding modes over the
/// string's UTF-8 bytes.
fn encode_impl(s: &str, encoding: &str) -> Result<String, Box<rhai::EvalAltResult>> {
    Ok(encoding_by_name(encoding)?.encode(s.as_bytes()))
}

/// GREL decode(s, encoding): the inverse of [`encode_impl`].
/// Malformed input is an evaluation error (Guava throws
/// DecodingException; data-encoding is similarly strict, though
/// minor leniency differences are possible — documented). The
/// decoded bytes are rendered as UTF-8 with replacement of malformed
/// sequences, matching Java's `new String(bytes)`.
fn decode_impl(s: &str, encoding: &str) -> Result<String, Box<rhai::EvalAltResult>> {
    let enc = encoding_by_name(encoding)?;
    let bytes = enc.decode(s.as_bytes()).map_err(|e| -> Box<rhai::EvalAltResult> {
        format!("decode: invalid {encoding} input: {e}").into()
    })?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Total order used by `sort`: numbers numerically, then strings
/// lexically, then dates (ISO strings sort chronologically), then
/// booleans (false < true), then nulls, then anything else. Mixed
/// types are ordered by rank rather than rejected (deviation from
/// GREL/JVM, documented in the module docs).
fn compare_dynamic(a: &Dynamic, b: &Dynamic) -> std::cmp::Ordering {
    fn rank(d: &Dynamic) -> u8 {
        if d.is_unit() {
            4
        } else if d.is::<INT>() || d.is::<FLOAT>() {
            0
        } else if d.is::<String>() || d.is::<rhai::ImmutableString>() {
            1
        } else if d.is::<GrelDate>() {
            2
        } else if d.is::<bool>() {
            3
        } else {
            5
        }
    }
    let (ra, rb) = (rank(a), rank(b));
    if ra != rb {
        return ra.cmp(&rb);
    }
    match ra {
        0 => {
            let fa = if a.is::<INT>() {
                a.clone().cast::<INT>() as FLOAT
            } else {
                a.clone().cast::<FLOAT>()
            };
            let fb = if b.is::<INT>() {
                b.clone().cast::<INT>() as FLOAT
            } else {
                b.clone().cast::<FLOAT>()
            };
            fa.partial_cmp(&fb).unwrap_or(std::cmp::Ordering::Equal)
        }
        1 | 2 => dynamic_to_text(a).cmp(&dynamic_to_text(b)),
        3 => a.clone().cast::<bool>().cmp(&b.clone().cast::<bool>()),
        _ => std::cmp::Ordering::Equal,
    }
}

/// GREL `uniques`: removes duplicates, keeping first-occurrence
/// order. rhai `Dynamic` has no `PartialEq`, so the dedup key is
/// (rhai type name, rendered text): numerically equal INT and FLOAT
/// values are therefore distinct (documented deviation).
fn uniques_impl(a: &Array) -> Array {
    let mut seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
    let mut out = Array::new();
    for item in a.iter() {
        let key = (item.type_name().to_string(), dynamic_to_text(item));
        if seen.insert(key) {
            out.push(item.clone());
        }
    }
    out
}

/// GREL `slice` on arrays: end-exclusive sub-array with negative
/// indices counting from the end (same index rules as `substring`).
/// Out-of-range indices are an evaluation error.
fn slice_impl(
    a: &Array,
    from: INT,
    to: Option<INT>,
) -> Result<Array, Box<rhai::EvalAltResult>> {
    let len = a.len() as INT;
    let norm = |i: INT| -> INT {
        if i < 0 {
            len + i
        } else {
            i
        }
    };
    let from = norm(from);
    let to = norm(to.unwrap_or(len));
    if from < 0 || to > len || from > to {
        return Err(
            format!("slice indices {from}..{to} out of range for an array of length {len}").into(),
        );
    }
    Ok(a[from as usize..to as usize].to_vec())
}

/// GREL `lastIndexOf`: char index of the last occurrence of `sub`
/// in `s`, or -1. An empty `sub` matches at the end (Java's
/// String.lastIndexOf("") returns the string length).
fn last_index_of_impl(s: &str, sub: &str) -> INT {
    match s.match_indices(sub).last() {
        Some((byte, _)) => s[..byte].chars().count() as INT,
        None => -1,
    }
}

/// GREL `replaceChars`: replaces each character of `s` found in
/// `find` with the character at the same index in `replace`.
/// Mirrors Apache commons-lang StringUtils.replaceChars (which
/// OpenRefine delegates to): an empty `find` returns `s` unchanged,
/// and a character whose index in `find` lies beyond the end of
/// `replace` is deleted.
fn replace_chars_impl(s: &str, find: &str, replace: &str) -> String {
    if find.is_empty() {
        return s.to_string();
    }
    let find_chars: Vec<char> = find.chars().collect();
    let replace_chars: Vec<char> = replace.chars().collect();
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match find_chars.iter().position(|&f| f == c) {
            Some(i) if i < replace_chars.len() => out.push(replace_chars[i]),
            Some(_) => {} // beyond the end of `replace`: deleted
            None => out.push(c),
        }
    }
    out
}

/// GREL `diff(s1, s2)` on strings: the remainder of `s2` starting at
/// the first character where it differs from `s1` (commons-lang
/// StringUtils.difference, which OpenRefine delegates to). Identical
/// strings, and a `s2` that is a prefix of `s1`, yield "".
fn diff_impl(a: &str, b: &str) -> String {
    let mut common = 0;
    for (ca, cb) in a.chars().zip(b.chars()) {
        if ca != cb {
            break;
        }
        common += ca.len_utf8();
    }
    b[common..].to_string()
}

/// GREL `diff(d1, d2, unit)` on dates — the date branch of
/// strings/Diff.java, which computes `ChronoUnit.<unit>.between(d2,
/// d1)` (d1 minus d2). Semantics verified against the canonical
/// Diff.java and the JDK sources (LocalDate/LocalDateTime/
/// OffsetDateTime.until, ChronoUnit):
/// - The unit is lowercased by OpenRefine itself, so matching here
///   is case-insensitive; only the plural names nanos, milliseconds,
///   seconds, minutes, hours, days, weeks, months, years are
///   accepted (singular "day" is an unknown-unit error, as in
///   OpenRefine).
/// - Time-based units (nanos..hours; ChronoUnit.isTimeBased() is
///   `compareTo(DAYS) < 0`) truncate the INSTANT difference toward
///   zero — the JDK's LocalDateTime.until time branch reduces to
///   exactly `trunc(totalNanos / nanosPerUnit)`. Our dates have
///   second precision, so the sub-second part is always zero.
/// - days/weeks/months/years are DATE-BASED (DAYS is not time-based
///   in java.time): the time of day is ignored. days = whole
///   calendar days between the local dates; weeks = days / 7;
///   months = the JDK's packed-month formula
///   `((prolepticMonth*32 + dayOfMonth) difference) / 32`;
///   years = months / 12. All divisions truncate toward zero, as
///   Java's long division does.
/// - Results that overflow a Java long are an evaluation error
///   (Diff.java turns the ArithmeticException into an EvalError).
///   One ultra-edge deviation: Java's final `amount + timePart`
///   addition can silently wrap where this port errors.
fn diff_date_impl(d1: &str, d2: &str, unit: &str) -> Result<INT, Box<rhai::EvalAltResult>> {
    // GrelDate values are validated ISO-8601 UTC strings; re-validate
    // defensively, as date_part does.
    for (label, iso) in [("first", d1), ("second", d2)] {
        if crate::value::validate_iso8601_utc(iso).is_err() {
            return Err(
                format!("diff: {label} argument '{iso}' is not a valid ISO-8601 UTC date").into(),
            );
        }
    }
    // Fixed positions in the validated `YYYY-MM-DDTHH:MM:SSZ` form.
    let num = |iso: &str, start: usize, len: usize| -> i64 {
        iso[start..start + len].parse().unwrap_or(0)
    };
    // (days since epoch, second of day, proleptic month, day of month)
    let parts = |iso: &str| -> (i64, i64, i64, i64) {
        let (y, mo, d) = (num(iso, 0, 4), num(iso, 5, 2), num(iso, 8, 2));
        let days = days_from_civil(y, mo, d);
        let tod = num(iso, 11, 2) * 3600 + num(iso, 14, 2) * 60 + num(iso, 17, 2);
        (days, tod, y * 12 + (mo - 1), d)
    };
    let (days1, tod1, pm1, dom1) = parts(d1);
    let (days2, tod2, pm2, dom2) = parts(d2);
    // Instant difference in seconds (both dates are UTC).
    let secs: i128 = (days1 as i128 - days2 as i128) * 86_400 + (tod1 as i128 - tod2 as i128);
    let unit_l = unit.to_ascii_lowercase();
    let result: i128 = match unit_l.as_str() {
        // Time-based units: truncation toward zero of the instant
        // difference (Rust's integer division truncates toward zero,
        // like Java's).
        "nanos" => secs * 1_000_000_000,
        "milliseconds" => secs * 1_000,
        "seconds" => secs,
        "minutes" => secs / 60,
        "hours" => secs / 3_600,
        // Date-based units: the time of day is ignored entirely.
        "days" => (days1 - days2) as i128,
        "weeks" => ((days1 - days2) / 7) as i128,
        "months" => {
            let packed1 = pm1 * 32 + dom1;
            let packed2 = pm2 * 32 + dom2;
            ((packed1 - packed2) / 32) as i128
        }
        "years" => {
            let packed1 = pm1 * 32 + dom1;
            let packed2 = pm2 * 32 + dom2;
            (((packed1 - packed2) / 32) / 12) as i128
        }
        other => {
            return Err(format!(
                "diff: unknown time unit '{other}' (accepted: nanos, milliseconds, seconds, minutes, hours, days, weeks, months, years; case-insensitive)"
            )
            .into())
        }
    };
    // Java long overflow (ArithmeticException in Diff.java) is an
    // evaluation error here too.
    if result < INT::MIN as i128 || result > INT::MAX as i128 {
        return Err(format!(
            "diff: result for unit '{unit_l}' overflows a 64-bit integer"
        )
        .into());
    }
    Ok(result as INT)
}

/// GREL `ngram(s, n)` — NGram.java: word n-grams over whitespace
/// tokens. The token count comes from commons-lang
/// StringUtils.split (whitespace-separated, empty tokens removed;
/// "" yields an empty array — verified against commons-lang3
/// 3.22.0; Rust's split_whitespace is used, which differs from
/// Java's Character.isWhitespace on a few code points such as
/// U+00A0 — documented approximation). Ported quirks: n >= the
/// token count returns the ORIGINAL string as a single-element
/// array; n = 0 yields token-count+1 empty strings; n < 0 is an
/// error (Java's `new String[count]` throws
/// NegativeArraySizeException).
fn ngram_impl(s: &str, count: i64) -> Result<Array, Box<rhai::EvalAltResult>> {
    if count < 0 {
        return Err("ngram: negative n (Java throws NegativeArraySizeException)".into());
    }
    let tokens: Vec<&str> = s.split_whitespace().collect();
    let count = count as usize;
    if count >= tokens.len() {
        return Ok(vec![Dynamic::from(s.to_owned())]);
    }
    let len = tokens.len() - count + 1;
    let mut out = Array::with_capacity(len);
    for i in 0..len {
        out.push(Dynamic::from(tokens[i..i + count].join(" ")));
    }
    Ok(out)
}

/// Not.objectToBoolean (booleans/Not.java): null -> false, boolean
/// -> itself, anything else -> Boolean.parseBoolean(o.toString()),
/// which is true only for the string "true" (case-insensitive).
fn object_to_boolean(d: &Dynamic) -> bool {
    if d.is_unit() {
        false
    } else if d.is::<bool>() {
        d.clone().cast::<bool>()
    } else {
        dynamic_to_text(d).eq_ignore_ascii_case("true")
    }
}

/// GREL `splitByLengths(s, n1, n2, ...)` — SplitByLengths.java:
/// exactly one segment per length argument. Each length is clamped
/// (`min(s.length(), lastIndex + max(0, n))`), so segments never run
/// past the end of the string, non-positive lengths yield empty
/// segments, and the uncovered remainder of the string is discarded.
/// Java indexes in UTF-16 code units; like substring_impl this port
/// indexes in chars (they differ only for astral characters).
fn split_by_lengths_impl(s: &str, lengths: &[INT]) -> Array {
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len() as INT;
    let mut out = Array::with_capacity(lengths.len());
    let mut last: INT = 0;
    for &n in lengths {
        let next = if n > 0 { last.saturating_add(n).min(len) } else { last };
        out.push(Dynamic::from(
            chars[last as usize..next as usize].iter().collect::<String>(),
        ));
        last = next;
    }
    out
}

// --- JSON functions (jsonize / parseJson) --------------------------------

/// GREL jsonize(o) — Jsonize.java serializes with Jackson's
/// `writerWithDefaultPrettyPrinter()`. This ports that format
/// (vectors verified against OpenRefine's JsonizeTests.java):
/// - arrays are inline: "[ 1, 2 ]", empty "[ ]";
/// - objects are multi-line with a 2-space indent per level and
///   " : " between key and value: "{\n  \"a\" : 1\n}", empty "{ }";
/// - strings are JSON-escaped (short escapes for \b \t \n \f \r
///   \" \\, other control chars < 0x20 as \u00XX uppercase hex,
///   non-ASCII passed through raw);
/// - INTs render plain; FLOATs render via ryu (serde_json), which
///   keeps the trailing ".0" of integral floats like Jackson's
///   Double serialization — deviation: Java's Double.toString uses
///   scientific notation for extreme magnitudes where ryu does not;
/// - non-finite floats render as quoted "NaN" / "Infinity" /
///   "-Infinity" (Jackson's default QUOTE_NON_NUMERIC_NUMBERS);
/// - null renders as "null" (Jsonize.java serializes null rather
///   than erroring, so jsonize deliberately does NOT null-propagate);
/// - dates render as quoted ISO strings;
/// - error and regex values are an evaluation error (Jackson would
///   serialize those beans — documented deviation);
/// - map keys are sorted for deterministic output (rhai maps are
///   unordered; Jackson preserves insertion order — documented
///   deviation).
fn jsonize_impl(d: &Dynamic) -> Result<String, Box<rhai::EvalAltResult>> {
    let mut out = String::new();
    jsonize_value(d, 0, &mut out)?;
    Ok(out)
}

/// Writes one value in Jackson's default pretty-printer format.
/// `level` is the object-nesting depth (Jackson's `_nesting`, which
/// only objects increment — arrays are inline).
fn jsonize_value(d: &Dynamic, level: usize, out: &mut String) -> Result<(), Box<rhai::EvalAltResult>> {
    if d.is_unit() {
        out.push_str("null");
    } else if d.is::<bool>() {
        out.push_str(if d.clone().cast::<bool>() { "true" } else { "false" });
    } else if d.is::<INT>() {
        out.push_str(&d.clone().cast::<INT>().to_string());
    } else if d.is::<FLOAT>() {
        let f = d.clone().cast::<FLOAT>();
        if f.is_finite() {
            // ryu keeps the trailing ".0" of integral floats, like
            // Jackson's Double serialization.
            match serde_json::Number::from_f64(f) {
                Some(n) => out.push_str(&n.to_string()),
                None => out.push_str("null"),
            }
        } else if f.is_nan() {
            out.push_str("\"NaN\"");
        } else if f > 0.0 {
            out.push_str("\"Infinity\"");
        } else {
            out.push_str("\"-Infinity\"");
        }
    } else if let Some(s) = as_string(d) {
        jsonize_string(&s, out);
    } else if d.is::<GrelDate>() {
        jsonize_string(&d.clone().cast::<GrelDate>().0, out);
    } else if d.is::<GrelError>() || d.is::<GrelRegex>() {
        return Err(
            "jsonize: cannot serialize error or regex values (documented deviation from Jackson)"
                .into(),
        );
    } else if d.is_array() {
        let arr = d.clone().cast::<Array>();
        if arr.is_empty() {
            out.push_str("[ ]");
        } else {
            out.push_str("[ ");
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                jsonize_value(item, level, out)?;
            }
            out.push_str(" ]");
        }
    } else if d.is_map() {
        let map = d.clone().cast::<Map>();
        if map.is_empty() {
            out.push_str("{ }");
        } else {
            // Sorted keys for deterministic output (documented
            // deviation from Jackson's insertion order).
            let mut keys: Vec<rhai::ImmutableString> = map.keys().map(|k| k.as_str().into()).collect();
            keys.sort_by(|a, b| a.as_str().cmp(b.as_str()));
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push('\n');
                out.push_str(&"  ".repeat(level + 1));
                jsonize_string(k.as_str(), out);
                out.push_str(" : ");
                if let Some(v) = map.get(k.as_str()) {
                    jsonize_value(v, level + 1, out)?;
                }
            }
            out.push('\n');
            out.push_str(&"  ".repeat(level));
            out.push('}');
        }
    } else {
        return Err(format!("jsonize: cannot serialize values of type '{}'", d.type_name()).into());
    }
    Ok(())
}

/// JSON string escaping as Jackson does it by default: short
/// escapes for the classic control characters, \u00XX (uppercase
/// hex) for other chars below 0x20, everything else raw.
fn jsonize_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// GREL parseJson(s) — ParseJson.java parses with Jackson's
/// readTree; this port uses serde_json. Objects become maps, arrays
/// become arrays, strings become strings, booleans become bools,
/// null becomes null, and numbers become FLOAT (deviation: Jackson
/// preserves int/long/double node types; this engine's number
/// mapping is FLOAT, so integral JSON numbers render with a trailing
/// ".0" when joined). Malformed JSON is an evaluation error, as in
/// ParseJson.java (which returns an EvalError on IOException).
/// Depth beyond serde_json's recursion limit (128) is an error.
fn parse_json_impl(s: &str) -> Result<Dynamic, Box<rhai::EvalAltResult>> {
    let value: serde_json::Value = serde_json::from_str(s)
        .map_err(|e| -> Box<rhai::EvalAltResult> { format!("parseJson: invalid JSON: {e}").into() })?;
    Ok(json_to_dynamic(&value))
}

/// Converts a serde_json value to a rhai Dynamic (see
/// parse_json_impl for the number-mapping deviation).
fn json_to_dynamic(v: &serde_json::Value) -> Dynamic {
    match v {
        serde_json::Value::Null => Dynamic::UNIT,
        serde_json::Value::Bool(b) => Dynamic::from(*b),
        serde_json::Value::Number(n) => {
            Dynamic::from(n.as_f64().unwrap_or(f64::NAN) as FLOAT)
        }
        serde_json::Value::String(s) => Dynamic::from(s.clone()),
        serde_json::Value::Array(items) => {
            Dynamic::from_array(items.iter().map(json_to_dynamic).collect())
        }
        serde_json::Value::Object(obj) => {
            let mut m = Map::new();
            for (k, val) in obj {
                m.insert(k.as_str().into(), json_to_dynamic(val));
            }
            Dynamic::from_map(m)
        }
    }
}

/// GREL `getFields(o)` — requested by OpenRefine issue #2186, which
/// is still open upstream (OpenRefine master has no canonical
/// implementation), so the semantics are designed from the issue's
/// requested behavior:
///
/// - a map yields an array of its keys;
/// - an array yields the union of the keys of its map elements
///   (non-map elements are ignored);
/// - null yields null (the engine-wide convention) and an error
///   value propagates unchanged;
/// - any other receiver is an evaluation error.
///
/// Keys are returned in sorted order for determinism (rhai maps are
/// BTreeMaps, but the array union needs an explicit sort anyway;
/// Jackson-backed maps in OpenRefine would keep insertion order —
/// documented deviation).
fn get_fields_impl(v: &Dynamic) -> Result<Dynamic, Box<rhai::EvalAltResult>> {
    if v.is_unit() {
        return Ok(Dynamic::UNIT);
    }
    if v.is::<GrelError>() {
        return Ok(v.clone());
    }
    let mut keys: Vec<rhai::ImmutableString> = Vec::new();
    if v.is_map() {
        let map = v.clone().cast::<Map>();
        keys.extend(map.keys().map(|k| k.as_str().into()));
    } else if v.is_array() {
        let arr = v.clone().cast::<Array>();
        for item in arr.iter() {
            if item.is_map() {
                let map = item.clone().cast::<Map>();
                keys.extend(map.keys().map(|k| k.as_str().into()));
            }
        }
    } else {
        return Err("getFields: requires a map or an array of maps".into());
    }
    keys.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    keys.dedup();
    Ok(Dynamic::from_array(
        keys.iter()
            .map(|k| Dynamic::from(k.as_str().to_string()))
            .collect::<Array>(),
    ))
}

// --- parseUri (strings/ParseUri.java) --------------------------------------

/// Parses a URI string into its components, mirroring OpenRefine's
/// ParseUri.java (which parses with `new URL(s)` + `url.toURI()`
/// and returns a JSON object). Returns a map with the keys
/// `scheme`, `host`, `port` (INT, -1 when absent), `path`, `query`,
/// `authority`, `fragment` and `query_params` (a map) — including
/// ParseUri's quirk of reading `query_params` out of the fragment's
/// '?' part rather than the real query.
///
/// Hand-rolled rather than via the `url` crate: java.net.URI follows
/// RFC 2396 (case-preserving components, percent-decoding getters,
/// no WHATWG normalization such as host lowercasing or punycode),
/// which the WHATWG-based `url` crate does not match, and the
/// fragment/query_params quirks need hand-rolling anyway.
///
/// Documented deviations from OpenRefine:
/// - java.net.URL accepts only protocols with a JVM handler
///   (http, https, ftp, file, jar, jrt); the same whitelist is
///   enforced here (Java: MalformedURLException).
/// - java.net.URI's strict server-authority validation (which makes
///   getHost() return null for e.g. underscored hosts) is not
///   replicated; the host is reported as written.
/// - OpenRefine returns an EvalError value for invalid URIs and
///   crashes with an uncaught ArrayIndexOutOfBoundsException on
///   malformed query_param pairs; both are evaluation errors here
///   (the engine convention, as in toDate/parseJson).
/// - Opaque URIs (scheme-specific part not starting with '/') report
///   a null path/authority/host, as java.net.URI does.
fn parse_uri_impl(s: &str) -> Result<Dynamic, Box<rhai::EvalAltResult>> {
    // java.net.URI rejects RFC 2396 "excluded" characters anywhere
    // unescaped (url.toURI() throws URISyntaxException).
    if s.chars().any(|c| {
        c.is_control() || matches!(c, ' ' | '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`')
    }) {
        return Err(format!("parseUri: invalid URI '{s}': illegal character").into());
    }
    // Scheme. java.net.URL requires a protocol with a known handler
    // and lowercases it; toURI carries the lowercase scheme over.
    let colon = s.find(':').ok_or_else(|| -> Box<rhai::EvalAltResult> {
        format!("parseUri: invalid URI '{s}': no protocol").into()
    })?;
    let scheme_raw = &s[..colon];
    if scheme_raw.is_empty()
        || !scheme_raw.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        || !scheme_raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return Err(format!("parseUri: invalid URI '{s}': bad scheme").into());
    }
    let scheme = scheme_raw.to_ascii_lowercase();
    // The JDK's built-in protocol handlers (java.net.URL throws
    // MalformedURLException for anything else).
    if !matches!(scheme.as_str(), "http" | "https" | "ftp" | "file" | "jar" | "jrt") {
        return Err(
            format!("parseUri: invalid URI '{s}': unknown protocol '{scheme_raw}'").into(),
        );
    }
    let rest = &s[colon + 1..];
    // Component split, mirroring java.net.URI: the fragment after
    // the first '#', the query after the first '?' before it, then
    // authority and path.
    let (before_frag, fragment_raw) = match rest.find('#') {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    let (before_query, query_raw) = match before_frag.find('?') {
        Some(i) => (&before_frag[..i], Some(&before_frag[i + 1..])),
        None => (before_frag, None),
    };
    let (authority_raw, path_raw) = if let Some(after) = before_query.strip_prefix("//") {
        match after.find('/') {
            Some(i) => (Some(&after[..i]), Some(&after[i..])),
            None => (Some(after), Some("")),
        }
    } else if before_query.starts_with('/') {
        (None, Some(before_query))
    } else {
        // Opaque URI (including an empty scheme-specific part):
        // java.net.URI reports a null path/authority/host.
        (None, None)
    };
    // Authority -> host and port. java.net.URI treats an authority
    // with a non-numeric port as registry-based (null host, port
    // -1); userinfo (up to the last '@') is stripped from the host
    // but kept in the authority.
    let mut host: Option<String> = None;
    let mut port: INT = -1;
    let mut authority: Option<String> = None;
    if let Some(auth_raw) = authority_raw {
        authority = Some(percent_decode_uri(auth_raw)?);
        let hostport = match auth_raw.rfind('@') {
            Some(i) => &auth_raw[i + 1..],
            None => auth_raw,
        };
        let parsed = if hostport.starts_with('[') {
            // IPv6 literal: host up to the closing ']', port after.
            match hostport.find(']') {
                Some(i) => {
                    let h = &hostport[..=i];
                    match hostport[i + 1..].strip_prefix(':') {
                        Some(p) => parse_uri_port(p).map(|n| (h, n)),
                        None => Some((h, -1)),
                    }
                }
                None => None,
            }
        } else {
            match hostport.rfind(':') {
                Some(i) => parse_uri_port(&hostport[i + 1..]).map(|n| (&hostport[..i], n)),
                None => Some((hostport, -1)),
            }
        };
        if let Some((h, p)) = parsed {
            host = Some(h.to_string());
            port = p;
        }
    }
    // ParseUri.java quirk: the DECODED fragment is split on '?';
    // the part before it is the reported fragment and the part
    // after it becomes the query_params source (the real query is
    // NOT parsed into query_params). Java's String.split drops
    // trailing empty fields; a fragment like "a?" or "?" leaves too
    // few parts and Java crashes with an uncaught
    // ArrayIndexOutOfBoundsException — an evaluation error here.
    let mut fragment = String::new();
    let mut qp = String::new();
    if let Some(frag_raw) = fragment_raw {
        let decoded = percent_decode_uri(frag_raw)?;
        if decoded.contains('?') {
            let parts = java_split(&decoded, '?');
            if parts.len() < 2 {
                return Err(format!(
                    "parseUri: malformed fragment in '{s}' (java throws ArrayIndexOutOfBoundsException here)"
                )
                .into());
            }
            fragment = parts[0].to_string();
            qp = parts[1].to_string();
        } else {
            fragment = decoded;
        }
    }
    // query_params: '&'-separated pairs, each split on '=' (Java
    // keeps only the first two fields; a pair without '=' crashes
    // Java with an uncaught ArrayIndexOutOfBoundsException — an
    // evaluation error here).
    let mut query_params = Map::new();
    if !qp.is_empty() {
        for pair in java_split(&qp, '&') {
            let kv = java_split(pair, '=');
            if kv.len() < 2 {
                return Err(format!(
                    "parseUri: malformed query parameter '{pair}' in '{s}' (java throws ArrayIndexOutOfBoundsException here)"
                )
                .into());
            }
            query_params.insert(kv[0].into(), Dynamic::from(kv[1].to_string()));
        }
    }
    let mut m = Map::new();
    m.insert("scheme".into(), Dynamic::from(scheme));
    m.insert(
        "host".into(),
        match host {
            Some(h) => Dynamic::from(h),
            None => Dynamic::UNIT,
        },
    );
    m.insert("port".into(), Dynamic::from(port));
    m.insert(
        "path".into(),
        match path_raw {
            Some(p) => Dynamic::from(percent_decode_uri(p)?),
            None => Dynamic::UNIT,
        },
    );
    m.insert(
        "query".into(),
        match query_raw {
            Some(q) => Dynamic::from(percent_decode_uri(q)?),
            None => Dynamic::UNIT,
        },
    );
    m.insert(
        "authority".into(),
        match authority {
            Some(a) => Dynamic::from(a),
            None => Dynamic::UNIT,
        },
    );
    // An absent fragment reports "" (ParseUri.java initializes it
    // so), not null.
    m.insert("fragment".into(), Dynamic::from(fragment));
    m.insert("query_params".into(), Dynamic::from_map(query_params));
    Ok(Dynamic::from_map(m))
}

/// Parses a URI port like java.net.URI's server-authority parsing:
/// digits only, as a Java int; anything else (empty, signs,
/// overflow) makes the authority registry-based (None).
fn parse_uri_port(p: &str) -> Option<INT> {
    if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    p.parse::<i32>().ok().map(|n| n as INT)
}

/// Percent-decodes a URI component like java.net.URI's decoded
/// getters (getPath/getQuery/getFragment/getAuthority): %XX
/// sequences decode as UTF-8 bytes; unlike URLDecoder (unescape's
/// "url" mode) '+' is NOT turned into a space. A malformed escape
/// pair or invalid UTF-8 is an evaluation error (Java throws
/// URISyntaxException).
fn percent_decode_uri(s: &str) -> Result<String, Box<rhai::EvalAltResult>> {
    if !s.contains('%') {
        return Ok(s.to_string());
    }
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(format!("parseUri: malformed % sequence in '{s}'").into());
            }
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            match (hi, lo) {
                (Some(hi), Some(lo)) => {
                    out.push((hi * 16 + lo) as u8);
                    i += 3;
                }
                _ => return Err(format!("parseUri: malformed % sequence in '{s}'").into()),
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|e| -> Box<rhai::EvalAltResult> {
        format!("parseUri: invalid UTF-8 escape in '{s}': {e}").into()
    })
}

/// Java's String.split with a single-character literal pattern and
/// limit 0: trailing empty fields are discarded, leading and middle
/// empties are kept, and an input without the separator yields the
/// whole input as a single field (so "" -> [""]) — mirroring
/// [`java_split_comma`] for other separators.
fn java_split(s: &str, sep: char) -> Vec<&str> {
    if !s.contains(sep) {
        return vec![s];
    }
    let mut parts: Vec<&str> = s.split(sep).collect();
    while matches!(parts.last(), Some(last) if last.is_empty()) {
        parts.pop();
    }
    parts
}

// --- range (strings/Range.java) ------------------------------------------

/// The EvalError message Range.java uses for malformed arguments
/// (EvalErrorMessage.expects_one_string_in_form_abc).
fn range_format_error() -> Box<rhai::EvalAltResult> {
    "range: expects a string of the form 'a, b, c' or integers a, b, c where a and b are the start and end of the range respectively and c is the step (increment)".into()
}

/// Java's String.split(",") with limit 0: trailing empty fields are
/// discarded, but an input containing no comma at all yields the
/// whole input as a single field (so "" -> [""]).
fn java_split_comma(s: &str) -> Vec<&str> {
    if !s.contains(',') {
        return vec![s];
    }
    let mut parts: Vec<&str> = s.split(',').collect();
    while matches!(parts.last(), Some(last) if last.is_empty()) {
        parts.pop();
    }
    parts
}

/// Range.java's String.valueOf(arg) after its integral-double
/// conversion, trimmed like Guava's CharMatcher.whitespace()
/// .trimFrom (approximated with str::trim). Null renders as "null"
/// like Java's String.valueOf(null); integral doubles render as
/// their intValue() like Range.java's conversion.
fn range_arg_stringified(d: &Dynamic) -> String {
    if d.is_unit() {
        return "null".to_string();
    }
    if d.is::<FLOAT>() {
        let f = d.clone().cast::<FLOAT>();
        if f.is_finite() && f.fract() == 0.0 {
            // ((Double) arg).intValue(); java_int_value_float
            // already clamps to the int range like Java.
            return java_int_value_float(f).to_string();
        }
    }
    dynamic_to_text(d).trim().to_string()
}

/// Range.java's createRange(start, stop, step): a wrong-direction or
/// zero step yields an EMPTY array (not an error — verified against
/// the canonical source and RangeTests.java, e.g. range(1, 5, 0) and
/// range(5, 1, 1) are both []). The end is exclusive: rangeSize =
/// ceil(|start - stop| / |step|) and element i is start + step * i.
/// Sizes beyond MAX_RANGE_ITEMS are an evaluation error (Java would
/// attempt the allocation and exhaust memory — documented
/// deviation). Arguments are int-ranged upstream (parseInt /
/// intValue), and the direction check keeps every element within
/// [min(start, stop), max(start, stop)], so the i64 arithmetic
/// cannot overflow.
fn create_range_impl(start: i64, stop: i64, step: i64) -> Result<Array, Box<rhai::EvalAltResult>> {
    if (start > stop && step > 0) || (start < stop && step < 0) || step == 0 {
        return Ok(Array::new());
    }
    let size = (((start - stop) as f64).abs() / (step as f64).abs()).ceil();
    if size > MAX_RANGE_ITEMS as f64 {
        return Err(format!(
            "range: range yields more than {MAX_RANGE_ITEMS} items (Java would exhaust memory allocating the array)"
        )
        .into());
    }
    let mut arr = Array::with_capacity(size as usize);
    for i in 0..(size as i64) {
        arr.push(Dynamic::from(start + step * i));
    }
    Ok(arr)
}

/// GREL range(...) — strings/Range.java, dispatched on arity like
/// the canonical call() (1-3 args; other arities are a
/// function-not-found error here where Java returns an EvalError —
/// same error class).
fn range_impl(args: &[Dynamic]) -> Result<Array, Box<rhai::EvalAltResult>> {
    match args.len() {
        1 => range_one_arg(&args[0]),
        2 => range_two_args(&args[0], &args[1]),
        3 => range_three_args(&args[0], &args[1], &args[2]),
        _ => Err(range_format_error()),
    }
}

/// Range.java's 1-argument form: a string 'a', 'a, b' or 'a, b, c'
/// (comma-separated, whitespace-trimmed, trailing comma an error),
/// an integral double (which — reproducing an upstream bug — yields
/// an EMPTY array because the parsed value is never passed to
/// createRange), or any other value parsed with
/// Integer.parseInt(String.valueOf(arg)) as the range end with
/// start 0 and step 1. Null is an error, as in OpenRefine.
fn range_one_arg(d: &Dynamic) -> Result<Array, Box<rhai::EvalAltResult>> {
    if let Some(s) = as_string(d) {
        let trimmed = s.trim();
        if trimmed.ends_with(',') {
            return Err("range: expects the last character not to be a comma".into());
        }
        let parts = java_split_comma(trimmed);
        let parsed: Result<Vec<i32>, std::num::ParseIntError> =
            parts.iter().map(|p| p.trim().parse::<i32>()).collect();
        match parsed {
            Ok(v) => match v.len() {
                1 => return create_range_impl(0, v[0] as i64, 1),
                2 => return create_range_impl(v[0] as i64, v[1] as i64, 1),
                3 => return create_range_impl(v[0] as i64, v[1] as i64, v[2] as i64),
                // 4+ parts: Java falls through to the generic
                // parseInt(String.valueOf(arg)) path below, which
                // fails on the commas.
                _ => {}
            },
            Err(_) => return Err(range_format_error()),
        }
    }
    // Integral double: Range.java assigns the intValue but calls
    // createRange with rangeEnd still 0, so any integral double
    // yields an empty array (reproduced upstream bug).
    if d.is::<FLOAT>() {
        let f = d.clone().cast::<FLOAT>();
        if f.is_finite() && f.fract() == 0.0 {
            return create_range_impl(0, 0, 1);
        }
    }
    // Any other non-null value: Integer.parseInt(String.valueOf(arg))
    // as the range end, start 0, step 1.
    if !d.is_unit() {
        return match range_arg_stringified(d).parse::<i32>() {
            Ok(end) => create_range_impl(0, end as i64, 1),
            Err(_) => Err(range_format_error()),
        };
    }
    Err(range_format_error())
}

/// Range.java's 2-argument form: null args are errors; integral
/// doubles convert via intValue first; stringified args ending in a
/// comma are errors; when either arg is a string, the comma-split
/// parts of both args are combined (2 parts -> start/end with step
/// 1, 3 parts -> start/end/step, anything else an error); with two
/// non-string args both are parsed as integers.
fn range_two_args(a: &Dynamic, b: &Dynamic) -> Result<Array, Box<rhai::EvalAltResult>> {
    if a.is_unit() || b.is_unit() {
        return Err(range_format_error());
    }
    let has_string = as_string(a).is_some() || as_string(b).is_some();
    let sa = range_arg_stringified(a);
    let sb = range_arg_stringified(b);
    if sa.ends_with(',') || sb.ends_with(',') {
        return Err("range: expects the last character not to be a comma".into());
    }
    let mut first = sa.clone();
    let mut second = sb.clone();
    let mut third = String::new();
    let mut has_two = !has_string;
    let mut has_three = false;
    if has_string {
        let fa = java_split_comma(&sa);
        let fb = java_split_comma(&sb);
        match fa.len() + fb.len() {
            3 => {
                has_three = true;
                if fa.len() == 1 {
                    if fb.len() < 2 {
                        return Err(range_format_error());
                    }
                    second = fb[0].trim().to_string();
                    third = fb[1].trim().to_string();
                } else {
                    if fa.len() < 2 || fb.is_empty() {
                        return Err(range_format_error());
                    }
                    first = fa[0].trim().to_string();
                    second = fa[1].trim().to_string();
                    third = fb[0].trim().to_string();
                }
            }
            2 => has_two = true,
            _ => {}
        }
    }
    if has_two {
        let start = first.parse::<i32>().map_err(|_| range_format_error())?;
        let end = second.parse::<i32>().map_err(|_| range_format_error())?;
        return create_range_impl(start as i64, end as i64, 1);
    }
    if has_three {
        let start = first.parse::<i32>().map_err(|_| range_format_error())?;
        let end = second.parse::<i32>().map_err(|_| range_format_error())?;
        let step = third.parse::<i32>().map_err(|_| range_format_error())?;
        return create_range_impl(start as i64, end as i64, step as i64);
    }
    Err(range_format_error())
}

/// Range.java's 3-argument form: each arg is stringified (integral
/// doubles via intValue first, null as "null") and parsed with
/// Integer.parseInt; any failure is an evaluation error. Strings
/// containing commas fail the parse, as in OpenRefine.
fn range_three_args(
    a: &Dynamic,
    b: &Dynamic,
    c: &Dynamic,
) -> Result<Array, Box<rhai::EvalAltResult>> {
    let start = range_arg_stringified(a)
        .parse::<i32>()
        .map_err(|_| range_format_error())?;
    let end = range_arg_stringified(b)
        .parse::<i32>()
        .map_err(|_| range_format_error())?;
    let step = range_arg_stringified(c)
        .parse::<i32>()
        .map_err(|_| range_format_error())?;
    create_range_impl(start as i64, end as i64, step as i64)
}

// --- multinomial (math/Multinomial.java) ----------------------------------

/// GREL multinomial(n1, n2, ...) — math/Multinomial.java: the
/// multinomial coefficient (sum)! / prod(ni)!. Java computes it
/// with BigInteger factorials and throws ArithmeticException when
/// the result exceeds Long.MAX_VALUE; arguments go through
/// Number.intValue() and must be numbers (Guava's factorial rejects
/// negatives with IllegalArgumentException). This port computes the
/// coefficient as a product of binomials — C(sum, n1) * C(sum - n1,
/// n2) * ... — which is mathematically identical, using the
/// symmetry C(n, k) == C(n, n - k) so no intermediate exceeds the
/// final result; erroring as soon as a partial result exceeds
/// INT::MAX is therefore equivalent to Java's final check and
/// keeps the i128 intermediates bounded.
fn multinomial_impl(args: &[Dynamic]) -> Result<INT, Box<rhai::EvalAltResult>> {
    const LIMIT: i128 = INT::MAX as i128;
    let mut nums: Vec<i64> = Vec::with_capacity(args.len());
    let mut sum: i64 = 0;
    for (i, a) in args.iter().enumerate() {
        let n = if a.is::<INT>() {
            java_int_value_int(a.clone().cast::<INT>())
        } else if a.is::<FLOAT>() {
            java_int_value_float(a.clone().cast::<FLOAT>())
        } else {
            return Err(format!("multinomial: parameter {} must be a number", i + 1).into());
        };
        if n < 0 {
            return Err(
                "multinomial: negative argument (Guava's factorial rejects negatives)".into(),
            );
        }
        nums.push(n);
        sum += n;
    }
    let mut result: i128 = 1;
    let mut remaining = sum;
    for &n in &nums {
        let k = n.min(remaining - n);
        let mut c: i128 = 1;
        for j in 1..=k {
            // c == C(remaining, j - 1); the division is exact.
            c = c * (remaining - j + 1) as i128 / j as i128;
            if c > LIMIT {
                return Err("multinomial: integer overflow computing multinomial".into());
            }
        }
        result *= c;
        if result > LIMIT {
            return Err("multinomial: integer overflow computing multinomial".into());
        }
        remaining -= n;
    }
    Ok(result as INT)
}

/// GREL `escape(s, mode)`. Supported modes (case-insensitive):
/// "html", "xml", "csv", "url", "javascript", "urlpath", "urlform",
/// "urlfragment"; an unknown mode is an evaluation error.
/// Deviations from OpenRefine (which delegates to
/// commons-text, Guava and URLEncoder):
/// - "html" escapes only & < > " (commons-text escapeHtml4 also maps
///   characters that have HTML 4 entity names, e.g. é -> &eacute;;
///   that table is deferred);
/// - "url" is Java URLEncoder form encoding (space -> '+');
/// - "urlpath" / "urlform" / "urlfragment" are Guava's UrlEscapers
///   (see the helpers below); canonical Unescape.java has no such
///   modes, so they exist on escape only.
fn escape_impl(s: &str, mode: &str) -> Result<String, Box<rhai::EvalAltResult>> {
    match mode.to_ascii_lowercase().as_str() {
        "html" => Ok(escape_html(s)),
        "xml" => Ok(escape_xml(s)),
        "csv" => Ok(escape_csv(s)),
        "url" => Ok(escape_url(s)),
        "javascript" => Ok(escape_javascript(s)),
        // Guava's UrlEscapers modes (Escape.java); canonical
        // Unescape.java has no such modes, so they are escape-only.
        "urlpath" => Ok(escape_url_path_segment(s).replace("%2F", "/")),
        "urlform" => Ok(guava_percent_escape(s, "-_.*", true)),
        "urlfragment" => Ok(escape_url_fragment(s)),
        other => Err(format!(
            "escape: unrecognized mode '{other}' (accepted: html, xml, csv, url, javascript, urlpath, urlform, urlfragment)"
        )
        .into()),
    }
}

/// GREL `unescape(s, mode)`. Supported modes (case-insensitive):
/// "html", "xml", "csv", "url", "javascript"; an unknown mode is an
/// evaluation error. See the individual helpers for the documented
/// deviations from commons-text.
fn unescape_impl(s: &str, mode: &str) -> Result<String, Box<rhai::EvalAltResult>> {
    match mode.to_ascii_lowercase().as_str() {
        "html" => Ok(unescape_html_entities(s)),
        "xml" => Ok(unescape_xml(s)),
        "csv" => Ok(unescape_csv(s)),
        "url" => unescape_url(s),
        "javascript" => Ok(unescape_javascript(s)),
        other => Err(format!(
            "unescape: unrecognized mode '{other}' (accepted: html, xml, csv, url, javascript)"
        )
        .into()),
    }
}

/// escape "html": & < > " become entities. (commons-text
/// escapeHtml4 additionally maps characters with HTML 4 entity
/// names; deferred, see escape_impl.)
fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// escape "xml": the five predefined XML entities.
fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// escape "csv" (commons-text escapeCsv): wraps the value in double
/// quotes if it contains a comma, quote, CR or LF, doubling
/// internal quotes.
fn escape_csv(s: &str) -> String {
    if s.chars().any(|c| matches!(c, ',' | '"' | '\n' | '\r')) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// escape "url": Java URLEncoder.encode(s, "UTF-8") — alphanumerics
/// and "-_." and "*" are kept, space becomes '+', everything else
/// becomes %XX (uppercase hex) of its UTF-8 bytes.
fn escape_url(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Guava's PercentEscaper (UrlEscapers): alphanumerics and the
/// characters in `safe` are kept, space becomes '+' when
/// `plus_for_space` (otherwise %20), and everything else becomes
/// %XX (uppercase hex) of its UTF-8 bytes. Verified against
/// google/guava's UrlEscapers.java.
fn guava_percent_escape(s: &str, safe: &str, plus_for_space: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => out.push(b as char),
            b' ' if plus_for_space => out.push('+'),
            _ if b.is_ascii() && safe.contains(b as char) => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// escape "urlpath": Guava's urlPathSegmentEscaper — safe characters
/// are alphanumerics and "-._~!$'()*,;&=@:+", space becomes %20 —
/// with Escape.java's post-step of turning %2F back into "/" so
/// slashes survive (a literal "%2F" in the input becomes "%252F"
/// and is not affected).
fn escape_url_path_segment(s: &str) -> String {
    guava_percent_escape(s, "-._~!$'()*,;&=@:+", false).replace("%2F", "/")
}

/// escape "urlfragment": Guava's urlFragmentEscaper — like the path
/// segment escaper but "/" and "?" are also safe.
fn escape_url_fragment(s: &str) -> String {
    guava_percent_escape(s, "-._~!$'()*,;&=@:+/?", false)
}

/// escape "javascript" (commons-text escapeEcmaScript): escapes
/// ' " \ and /, the control characters \b \t \n \f \r, and every
/// character outside 0x20..=0x7F as \uXXXX (lowercase hex;
/// characters beyond the BMP as a UTF-16 surrogate pair, like
/// Java).
fn escape_javascript(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\'' => out.push_str("\\'"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' => out.push_str("\\/"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7f => {
                let mut buf = [0u16; 2];
                for &u in c.encode_utf16(&mut buf).iter() {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// Decodes HTML entities in `s`: the named HTML 4.01 entity set
/// (plus `&apos;`, which HTML 4.0 lacks but real-world data uses —
/// a documented deviation from commons-text unescapeHtml4, which
/// leaves `&apos;` untouched) and numeric references (`&#65;`,
/// `&#x41;`). Unknown or malformed references are left unchanged,
/// as commons-text does.
///
/// Shared with the common-transforms library (`crate::transforms`)
/// so the "Unescape HTML" one-click transform and GREL's
/// `unescape(s, "html")` behave identically.
pub(crate) fn unescape_html_entities(s: &str) -> String {
    /// Longest accepted reference body (entity names are at most
    /// 8 chars in HTML 4.01; numeric references are shorter).
    const MAX_REFERENCE_LEN: usize = 32;
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let after_amp = &rest[1..];
        let consumed = match after_amp.find(';') {
            Some(semi) if semi <= MAX_REFERENCE_LEN => {
                let body = &after_amp[..semi];
                let decoded = if body.starts_with('#') {
                    parse_numeric_reference(body)
                } else if !body.is_empty() && body.chars().all(|c| c.is_ascii_alphanumeric()) {
                    named_entity(body)
                } else {
                    None
                };
                match decoded {
                    Some(c) => {
                        out.push(c);
                        semi + 2 // '&' + body + ';'
                    }
                    None => {
                        out.push('&');
                        1
                    }
                }
            }
            _ => {
                out.push('&');
                1
            }
        };
        rest = &rest[consumed..];
    }
    out.push_str(rest);
    out
}

/// Parses the body of a numeric character reference (`#65`, `#x41`,
/// `#X41`) to its char.
fn parse_numeric_reference(body: &str) -> Option<char> {
    let hex = body.strip_prefix('#')?;
    let (digits, radix) = match hex.strip_prefix('x').or_else(|| hex.strip_prefix('X')) {
        Some(h) => (h, 16),
        None => (hex, 10),
    };
    if digits.is_empty() {
        return None;
    }
    u32::from_str_radix(digits, radix).ok().and_then(char::from_u32)
}

/// The named HTML 4.01 entity set (plus `apos`), as used by
/// [`unescape_html_entities`].
fn named_entity(name: &str) -> Option<char> {
    match name {
        "quot" => Some('\u{22}'),
        "amp" => Some('\u{26}'),
        "apos" => Some('\u{27}'),
        "lt" => Some('\u{3c}'),
        "gt" => Some('\u{3e}'),
        "nbsp" => Some('\u{a0}'),
        "iexcl" => Some('\u{a1}'),
        "cent" => Some('\u{a2}'),
        "pound" => Some('\u{a3}'),
        "curren" => Some('\u{a4}'),
        "yen" => Some('\u{a5}'),
        "brvbar" => Some('\u{a6}'),
        "sect" => Some('\u{a7}'),
        "uml" => Some('\u{a8}'),
        "copy" => Some('\u{a9}'),
        "ordf" => Some('\u{aa}'),
        "laquo" => Some('\u{ab}'),
        "not" => Some('\u{ac}'),
        "shy" => Some('\u{ad}'),
        "reg" => Some('\u{ae}'),
        "macr" => Some('\u{af}'),
        "deg" => Some('\u{b0}'),
        "plusmn" => Some('\u{b1}'),
        "sup2" => Some('\u{b2}'),
        "sup3" => Some('\u{b3}'),
        "acute" => Some('\u{b4}'),
        "micro" => Some('\u{b5}'),
        "para" => Some('\u{b6}'),
        "middot" => Some('\u{b7}'),
        "cedil" => Some('\u{b8}'),
        "sup1" => Some('\u{b9}'),
        "ordm" => Some('\u{ba}'),
        "raquo" => Some('\u{bb}'),
        "frac14" => Some('\u{bc}'),
        "frac12" => Some('\u{bd}'),
        "frac34" => Some('\u{be}'),
        "iquest" => Some('\u{bf}'),
        "Agrave" => Some('\u{c0}'),
        "Aacute" => Some('\u{c1}'),
        "Acirc" => Some('\u{c2}'),
        "Atilde" => Some('\u{c3}'),
        "Auml" => Some('\u{c4}'),
        "Aring" => Some('\u{c5}'),
        "AElig" => Some('\u{c6}'),
        "Ccedil" => Some('\u{c7}'),
        "Egrave" => Some('\u{c8}'),
        "Eacute" => Some('\u{c9}'),
        "Ecirc" => Some('\u{ca}'),
        "Euml" => Some('\u{cb}'),
        "Igrave" => Some('\u{cc}'),
        "Iacute" => Some('\u{cd}'),
        "Icirc" => Some('\u{ce}'),
        "Iuml" => Some('\u{cf}'),
        "ETH" => Some('\u{d0}'),
        "Ntilde" => Some('\u{d1}'),
        "Ograve" => Some('\u{d2}'),
        "Oacute" => Some('\u{d3}'),
        "Ocirc" => Some('\u{d4}'),
        "Otilde" => Some('\u{d5}'),
        "Ouml" => Some('\u{d6}'),
        "times" => Some('\u{d7}'),
        "Oslash" => Some('\u{d8}'),
        "Ugrave" => Some('\u{d9}'),
        "Uacute" => Some('\u{da}'),
        "Ucirc" => Some('\u{db}'),
        "Uuml" => Some('\u{dc}'),
        "Yacute" => Some('\u{dd}'),
        "THORN" => Some('\u{de}'),
        "szlig" => Some('\u{df}'),
        "agrave" => Some('\u{e0}'),
        "aacute" => Some('\u{e1}'),
        "acirc" => Some('\u{e2}'),
        "atilde" => Some('\u{e3}'),
        "auml" => Some('\u{e4}'),
        "aring" => Some('\u{e5}'),
        "aelig" => Some('\u{e6}'),
        "ccedil" => Some('\u{e7}'),
        "egrave" => Some('\u{e8}'),
        "eacute" => Some('\u{e9}'),
        "ecirc" => Some('\u{ea}'),
        "euml" => Some('\u{eb}'),
        "igrave" => Some('\u{ec}'),
        "iacute" => Some('\u{ed}'),
        "icirc" => Some('\u{ee}'),
        "iuml" => Some('\u{ef}'),
        "eth" => Some('\u{f0}'),
        "ntilde" => Some('\u{f1}'),
        "ograve" => Some('\u{f2}'),
        "oacute" => Some('\u{f3}'),
        "ocirc" => Some('\u{f4}'),
        "otilde" => Some('\u{f5}'),
        "ouml" => Some('\u{f6}'),
        "divide" => Some('\u{f7}'),
        "oslash" => Some('\u{f8}'),
        "ugrave" => Some('\u{f9}'),
        "uacute" => Some('\u{fa}'),
        "ucirc" => Some('\u{fb}'),
        "uuml" => Some('\u{fc}'),
        "yacute" => Some('\u{fd}'),
        "thorn" => Some('\u{fe}'),
        "yuml" => Some('\u{ff}'),
        "OElig" => Some('\u{152}'),
        "oelig" => Some('\u{153}'),
        "Scaron" => Some('\u{160}'),
        "scaron" => Some('\u{161}'),
        "Yuml" => Some('\u{178}'),
        "fnof" => Some('\u{192}'),
        "circ" => Some('\u{2c6}'),
        "tilde" => Some('\u{2dc}'),
        "Alpha" => Some('\u{391}'),
        "Beta" => Some('\u{392}'),
        "Gamma" => Some('\u{393}'),
        "Delta" => Some('\u{394}'),
        "Epsilon" => Some('\u{395}'),
        "Zeta" => Some('\u{396}'),
        "Eta" => Some('\u{397}'),
        "Theta" => Some('\u{398}'),
        "Iota" => Some('\u{399}'),
        "Kappa" => Some('\u{39a}'),
        "Lambda" => Some('\u{39b}'),
        "Mu" => Some('\u{39c}'),
        "Nu" => Some('\u{39d}'),
        "Xi" => Some('\u{39e}'),
        "Omicron" => Some('\u{39f}'),
        "Pi" => Some('\u{3a0}'),
        "Rho" => Some('\u{3a1}'),
        "Sigma" => Some('\u{3a3}'),
        "Tau" => Some('\u{3a4}'),
        "Upsilon" => Some('\u{3a5}'),
        "Phi" => Some('\u{3a6}'),
        "Chi" => Some('\u{3a7}'),
        "Psi" => Some('\u{3a8}'),
        "Omega" => Some('\u{3a9}'),
        "alpha" => Some('\u{3b1}'),
        "beta" => Some('\u{3b2}'),
        "gamma" => Some('\u{3b3}'),
        "delta" => Some('\u{3b4}'),
        "epsilon" => Some('\u{3b5}'),
        "zeta" => Some('\u{3b6}'),
        "eta" => Some('\u{3b7}'),
        "theta" => Some('\u{3b8}'),
        "iota" => Some('\u{3b9}'),
        "kappa" => Some('\u{3ba}'),
        "lambda" => Some('\u{3bb}'),
        "mu" => Some('\u{3bc}'),
        "nu" => Some('\u{3bd}'),
        "xi" => Some('\u{3be}'),
        "omicron" => Some('\u{3bf}'),
        "pi" => Some('\u{3c0}'),
        "rho" => Some('\u{3c1}'),
        "sigmaf" => Some('\u{3c2}'),
        "sigma" => Some('\u{3c3}'),
        "tau" => Some('\u{3c4}'),
        "upsilon" => Some('\u{3c5}'),
        "phi" => Some('\u{3c6}'),
        "chi" => Some('\u{3c7}'),
        "psi" => Some('\u{3c8}'),
        "omega" => Some('\u{3c9}'),
        "thetasym" => Some('\u{3d1}'),
        "upsih" => Some('\u{3d2}'),
        "piv" => Some('\u{3d6}'),
        "ensp" => Some('\u{2002}'),
        "emsp" => Some('\u{2003}'),
        "thinsp" => Some('\u{2009}'),
        "zwnj" => Some('\u{200c}'),
        "zwj" => Some('\u{200d}'),
        "lrm" => Some('\u{200e}'),
        "rlm" => Some('\u{200f}'),
        "ndash" => Some('\u{2013}'),
        "mdash" => Some('\u{2014}'),
        "lsquo" => Some('\u{2018}'),
        "rsquo" => Some('\u{2019}'),
        "sbquo" => Some('\u{201a}'),
        "ldquo" => Some('\u{201c}'),
        "rdquo" => Some('\u{201d}'),
        "bdquo" => Some('\u{201e}'),
        "dagger" => Some('\u{2020}'),
        "Dagger" => Some('\u{2021}'),
        "bull" => Some('\u{2022}'),
        "hellip" => Some('\u{2026}'),
        "permil" => Some('\u{2030}'),
        "prime" => Some('\u{2032}'),
        "Prime" => Some('\u{2033}'),
        "lsaquo" => Some('\u{2039}'),
        "rsaquo" => Some('\u{203a}'),
        "oline" => Some('\u{203e}'),
        "frasl" => Some('\u{2044}'),
        "euro" => Some('\u{20ac}'),
        "image" => Some('\u{2111}'),
        "weierp" => Some('\u{2118}'),
        "real" => Some('\u{211c}'),
        "trade" => Some('\u{2122}'),
        "alefsym" => Some('\u{2135}'),
        "larr" => Some('\u{2190}'),
        "uarr" => Some('\u{2191}'),
        "rarr" => Some('\u{2192}'),
        "darr" => Some('\u{2193}'),
        "harr" => Some('\u{2194}'),
        "crarr" => Some('\u{21b5}'),
        "lArr" => Some('\u{21d0}'),
        "uArr" => Some('\u{21d1}'),
        "rArr" => Some('\u{21d2}'),
        "dArr" => Some('\u{21d3}'),
        "hArr" => Some('\u{21d4}'),
        "forall" => Some('\u{2200}'),
        "part" => Some('\u{2202}'),
        "exist" => Some('\u{2203}'),
        "empty" => Some('\u{2205}'),
        "nabla" => Some('\u{2207}'),
        "isin" => Some('\u{2208}'),
        "notin" => Some('\u{2209}'),
        "ni" => Some('\u{220b}'),
        "prod" => Some('\u{220f}'),
        "sum" => Some('\u{2211}'),
        "minus" => Some('\u{2212}'),
        "lowast" => Some('\u{2217}'),
        "radic" => Some('\u{221a}'),
        "prop" => Some('\u{221d}'),
        "infin" => Some('\u{221e}'),
        "ang" => Some('\u{2220}'),
        "and" => Some('\u{2227}'),
        "or" => Some('\u{2228}'),
        "cap" => Some('\u{2229}'),
        "cup" => Some('\u{222a}'),
        "int" => Some('\u{222b}'),
        "there4" => Some('\u{2234}'),
        "sim" => Some('\u{223c}'),
        "cong" => Some('\u{2245}'),
        "asymp" => Some('\u{2248}'),
        "ne" => Some('\u{2260}'),
        "equiv" => Some('\u{2261}'),
        "le" => Some('\u{2264}'),
        "ge" => Some('\u{2265}'),
        "sub" => Some('\u{2282}'),
        "sup" => Some('\u{2283}'),
        "nsub" => Some('\u{2284}'),
        "sube" => Some('\u{2286}'),
        "supe" => Some('\u{2287}'),
        "oplus" => Some('\u{2295}'),
        "otimes" => Some('\u{2297}'),
        "perp" => Some('\u{22a5}'),
        "sdot" => Some('\u{22c5}'),
        "lceil" => Some('\u{2308}'),
        "rceil" => Some('\u{2309}'),
        "lfloor" => Some('\u{230a}'),
        "rfloor" => Some('\u{230b}'),
        "lang" => Some('\u{2329}'),
        "rang" => Some('\u{232a}'),
        "loz" => Some('\u{25ca}'),
        "spades" => Some('\u{2660}'),
        "clubs" => Some('\u{2663}'),
        "hearts" => Some('\u{2665}'),
        "diams" => Some('\u{2666}'),
        _ => None,
    }
}

/// unescape "xml" (commons-text unescapeXml): the five predefined
/// entities plus numeric character references.
fn unescape_xml(s: &str) -> String {
    const MAX_REFERENCE_LEN: usize = 8;
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let after_amp = &rest[1..];
        let consumed = match after_amp.find(';') {
            Some(semi) if semi <= MAX_REFERENCE_LEN => {
                let body = &after_amp[..semi];
                let decoded = match body {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => parse_numeric_reference(body),
                };
                match decoded {
                    Some(c) => {
                        out.push(c);
                        semi + 2
                    }
                    None => {
                        out.push('&');
                        1
                    }
                }
            }
            _ => {
                out.push('&');
                1
            }
        };
        rest = &rest[consumed..];
    }
    out.push_str(rest);
    out
}

/// unescape "csv" (commons-text unescapeCsv): removes one pair of
/// enclosing double quotes if present and undoubles internal
/// quotes.
fn unescape_csv(s: &str) -> String {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s[1..s.len() - 1].replace("\"\"", "\"")
    } else {
        s.to_string()
    }
}

/// unescape "url": Java URLDecoder.decode(s, "UTF-8") — '+' becomes
/// a space and %XX sequences decode as UTF-8 bytes. A malformed %
/// sequence is an evaluation error (Java throws
/// IllegalArgumentException).
fn unescape_url(s: &str) -> Result<String, Box<rhai::EvalAltResult>> {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err(format!(
                        "unescape: malformed % sequence at byte {i} in url mode"
                    )
                    .into());
                }
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                match (hi, lo) {
                    (Some(hi), Some(lo)) => {
                        out.push((hi * 16 + lo) as u8);
                        i += 3;
                    }
                    _ => {
                        return Err(format!(
                            "unescape: malformed % sequence at byte {i} in url mode"
                        )
                        .into())
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|e| -> Box<rhai::EvalAltResult> {
        format!("unescape: invalid UTF-8 in url mode: {e}").into()
    })
}

/// unescape "javascript" (approximates commons-text
/// unescapeEcmaScript): reverses [`escape_javascript`] — the named
/// escapes plus \uXXXX, recombining UTF-16 surrogate pairs.
/// Unrecognized escape sequences are left unchanged.
fn unescape_javascript(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' || i + 1 >= chars.len() {
            out.push(c);
            i += 1;
            continue;
        }
        let next = chars[i + 1];
        let simple = match next {
            '\\' => Some('\\'),
            '\'' => Some('\''),
            '"' => Some('"'),
            '/' => Some('/'),
            'b' => Some('\u{8}'),
            't' => Some('\t'),
            'n' => Some('\n'),
            'f' => Some('\u{c}'),
            'r' => Some('\r'),
            _ => None,
        };
        if let Some(d) = simple {
            out.push(d);
            i += 2;
            continue;
        }
        if next == 'u' && i + 6 <= chars.len() {
            let hex: String = chars[i + 2..i + 6].iter().collect();
            if let Ok(u) = u32::from_str_radix(&hex, 16) {
                // A high surrogate followed by \uDC00..\uDFFF
                // recombines into one char.
                if (0xD800..0xDC00).contains(&u)
                    && i + 12 <= chars.len()
                    && chars[i + 6] == '\\'
                    && chars[i + 7] == 'u'
                {
                    let hex2: String = chars[i + 8..i + 12].iter().collect();
                    if let Ok(v) = u32::from_str_radix(&hex2, 16) {
                        if (0xDC00..0xE000).contains(&v) {
                            let cp = 0x10000 + ((u - 0xD800) << 10) + (v - 0xDC00);
                            out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                            i += 12;
                            continue;
                        }
                    }
                }
                out.push(char::from_u32(u).unwrap_or('\u{FFFD}'));
                i += 6;
                continue;
            }
        }
        // Unrecognized escape: keep both characters.
        out.push(c);
        out.push(next);
        i += 2;
    }
    out
}

/// GREL `normalize(s)` (OpenRefine 3.10+): NFKD normalization with
/// combining diacritical marks (U+0300..U+036F), modifier letters
/// (Lm) and modifier symbols (Sk) removed — OpenRefine's
/// Normalize.java applies exactly this filter to `Normalizer`'s
/// NFKD output.
///
/// Hand-rolled rather than via the `unicode-normalization` crate:
/// that crate is not a dependency of refiners-core and the mapping is
/// a pure function of the Unicode database, so a generated table
/// keeps the dependency tree unchanged (see `CONTRIBUTING.md`).
/// The table covers the Latin ranges where diacritic folding
/// matters (Latin-1 Supplement, Latin Extended-A, Latin Extended
/// Additional, and the Latin ligatures U+FB00..U+FB06); it was
/// generated from the Unicode NFKD data with the same filter
/// OpenRefine applies. Characters outside those ranges pass through
/// unchanged, and characters whose NFKD form has no decomposition
/// (æ, ø, ł, ß, ...) also pass through — matching OpenRefine, whose
/// normalize() does not fold them either.
fn normalize_impl(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let folded = match c {
        '\u{c0}'..='\u{c5}' => Some("A"),
        '\u{c7}' => Some("C"),
        '\u{c8}'..='\u{cb}' => Some("E"),
        '\u{cc}'..='\u{cf}' => Some("I"),
        '\u{d1}' => Some("N"),
        '\u{d2}'..='\u{d6}' => Some("O"),
        '\u{d9}'..='\u{dc}' => Some("U"),
        '\u{dd}' => Some("Y"),
        '\u{e0}'..='\u{e5}' => Some("a"),
        '\u{e7}' => Some("c"),
        '\u{e8}'..='\u{eb}' => Some("e"),
        '\u{ec}'..='\u{ef}' => Some("i"),
        '\u{f1}' => Some("n"),
        '\u{f2}'..='\u{f6}' => Some("o"),
        '\u{f9}'..='\u{fc}' => Some("u"),
        '\u{fd}' => Some("y"),
        '\u{ff}' => Some("y"),
        '\u{100}' => Some("A"),
        '\u{101}' => Some("a"),
        '\u{102}' => Some("A"),
        '\u{103}' => Some("a"),
        '\u{104}' => Some("A"),
        '\u{105}' => Some("a"),
        '\u{106}' => Some("C"),
        '\u{107}' => Some("c"),
        '\u{108}' => Some("C"),
        '\u{109}' => Some("c"),
        '\u{10a}' => Some("C"),
        '\u{10b}' => Some("c"),
        '\u{10c}' => Some("C"),
        '\u{10d}' => Some("c"),
        '\u{10e}' => Some("D"),
        '\u{10f}' => Some("d"),
        '\u{112}' => Some("E"),
        '\u{113}' => Some("e"),
        '\u{114}' => Some("E"),
        '\u{115}' => Some("e"),
        '\u{116}' => Some("E"),
        '\u{117}' => Some("e"),
        '\u{118}' => Some("E"),
        '\u{119}' => Some("e"),
        '\u{11a}' => Some("E"),
        '\u{11b}' => Some("e"),
        '\u{11c}' => Some("G"),
        '\u{11d}' => Some("g"),
        '\u{11e}' => Some("G"),
        '\u{11f}' => Some("g"),
        '\u{120}' => Some("G"),
        '\u{121}' => Some("g"),
        '\u{122}' => Some("G"),
        '\u{123}' => Some("g"),
        '\u{124}' => Some("H"),
        '\u{125}' => Some("h"),
        '\u{128}' => Some("I"),
        '\u{129}' => Some("i"),
        '\u{12a}' => Some("I"),
        '\u{12b}' => Some("i"),
        '\u{12c}' => Some("I"),
        '\u{12d}' => Some("i"),
        '\u{12e}' => Some("I"),
        '\u{12f}' => Some("i"),
        '\u{130}' => Some("I"),
        '\u{132}' => Some("IJ"),
        '\u{133}' => Some("ij"),
        '\u{134}' => Some("J"),
        '\u{135}' => Some("j"),
        '\u{136}' => Some("K"),
        '\u{137}' => Some("k"),
        '\u{139}' => Some("L"),
        '\u{13a}' => Some("l"),
        '\u{13b}' => Some("L"),
        '\u{13c}' => Some("l"),
        '\u{13d}' => Some("L"),
        '\u{13e}' => Some("l"),
        '\u{13f}' => Some("L\u{b7}"),
        '\u{140}' => Some("l\u{b7}"),
        '\u{143}' => Some("N"),
        '\u{144}' => Some("n"),
        '\u{145}' => Some("N"),
        '\u{146}' => Some("n"),
        '\u{147}' => Some("N"),
        '\u{148}'..='\u{149}' => Some("n"),
        '\u{14c}' => Some("O"),
        '\u{14d}' => Some("o"),
        '\u{14e}' => Some("O"),
        '\u{14f}' => Some("o"),
        '\u{150}' => Some("O"),
        '\u{151}' => Some("o"),
        '\u{154}' => Some("R"),
        '\u{155}' => Some("r"),
        '\u{156}' => Some("R"),
        '\u{157}' => Some("r"),
        '\u{158}' => Some("R"),
        '\u{159}' => Some("r"),
        '\u{15a}' => Some("S"),
        '\u{15b}' => Some("s"),
        '\u{15c}' => Some("S"),
        '\u{15d}' => Some("s"),
        '\u{15e}' => Some("S"),
        '\u{15f}' => Some("s"),
        '\u{160}' => Some("S"),
        '\u{161}' => Some("s"),
        '\u{162}' => Some("T"),
        '\u{163}' => Some("t"),
        '\u{164}' => Some("T"),
        '\u{165}' => Some("t"),
        '\u{168}' => Some("U"),
        '\u{169}' => Some("u"),
        '\u{16a}' => Some("U"),
        '\u{16b}' => Some("u"),
        '\u{16c}' => Some("U"),
        '\u{16d}' => Some("u"),
        '\u{16e}' => Some("U"),
        '\u{16f}' => Some("u"),
        '\u{170}' => Some("U"),
        '\u{171}' => Some("u"),
        '\u{172}' => Some("U"),
        '\u{173}' => Some("u"),
        '\u{174}' => Some("W"),
        '\u{175}' => Some("w"),
        '\u{176}' => Some("Y"),
        '\u{177}' => Some("y"),
        '\u{178}' => Some("Y"),
        '\u{179}' => Some("Z"),
        '\u{17a}' => Some("z"),
        '\u{17b}' => Some("Z"),
        '\u{17c}' => Some("z"),
        '\u{17d}' => Some("Z"),
        '\u{17e}' => Some("z"),
        '\u{17f}' => Some("s"),
        '\u{1e00}' => Some("A"),
        '\u{1e01}' => Some("a"),
        '\u{1e02}' => Some("B"),
        '\u{1e03}' => Some("b"),
        '\u{1e04}' => Some("B"),
        '\u{1e05}' => Some("b"),
        '\u{1e06}' => Some("B"),
        '\u{1e07}' => Some("b"),
        '\u{1e08}' => Some("C"),
        '\u{1e09}' => Some("c"),
        '\u{1e0a}' => Some("D"),
        '\u{1e0b}' => Some("d"),
        '\u{1e0c}' => Some("D"),
        '\u{1e0d}' => Some("d"),
        '\u{1e0e}' => Some("D"),
        '\u{1e0f}' => Some("d"),
        '\u{1e10}' => Some("D"),
        '\u{1e11}' => Some("d"),
        '\u{1e12}' => Some("D"),
        '\u{1e13}' => Some("d"),
        '\u{1e14}' => Some("E"),
        '\u{1e15}' => Some("e"),
        '\u{1e16}' => Some("E"),
        '\u{1e17}' => Some("e"),
        '\u{1e18}' => Some("E"),
        '\u{1e19}' => Some("e"),
        '\u{1e1a}' => Some("E"),
        '\u{1e1b}' => Some("e"),
        '\u{1e1c}' => Some("E"),
        '\u{1e1d}' => Some("e"),
        '\u{1e1e}' => Some("F"),
        '\u{1e1f}' => Some("f"),
        '\u{1e20}' => Some("G"),
        '\u{1e21}' => Some("g"),
        '\u{1e22}' => Some("H"),
        '\u{1e23}' => Some("h"),
        '\u{1e24}' => Some("H"),
        '\u{1e25}' => Some("h"),
        '\u{1e26}' => Some("H"),
        '\u{1e27}' => Some("h"),
        '\u{1e28}' => Some("H"),
        '\u{1e29}' => Some("h"),
        '\u{1e2a}' => Some("H"),
        '\u{1e2b}' => Some("h"),
        '\u{1e2c}' => Some("I"),
        '\u{1e2d}' => Some("i"),
        '\u{1e2e}' => Some("I"),
        '\u{1e2f}' => Some("i"),
        '\u{1e30}' => Some("K"),
        '\u{1e31}' => Some("k"),
        '\u{1e32}' => Some("K"),
        '\u{1e33}' => Some("k"),
        '\u{1e34}' => Some("K"),
        '\u{1e35}' => Some("k"),
        '\u{1e36}' => Some("L"),
        '\u{1e37}' => Some("l"),
        '\u{1e38}' => Some("L"),
        '\u{1e39}' => Some("l"),
        '\u{1e3a}' => Some("L"),
        '\u{1e3b}' => Some("l"),
        '\u{1e3c}' => Some("L"),
        '\u{1e3d}' => Some("l"),
        '\u{1e3e}' => Some("M"),
        '\u{1e3f}' => Some("m"),
        '\u{1e40}' => Some("M"),
        '\u{1e41}' => Some("m"),
        '\u{1e42}' => Some("M"),
        '\u{1e43}' => Some("m"),
        '\u{1e44}' => Some("N"),
        '\u{1e45}' => Some("n"),
        '\u{1e46}' => Some("N"),
        '\u{1e47}' => Some("n"),
        '\u{1e48}' => Some("N"),
        '\u{1e49}' => Some("n"),
        '\u{1e4a}' => Some("N"),
        '\u{1e4b}' => Some("n"),
        '\u{1e4c}' => Some("O"),
        '\u{1e4d}' => Some("o"),
        '\u{1e4e}' => Some("O"),
        '\u{1e4f}' => Some("o"),
        '\u{1e50}' => Some("O"),
        '\u{1e51}' => Some("o"),
        '\u{1e52}' => Some("O"),
        '\u{1e53}' => Some("o"),
        '\u{1e54}' => Some("P"),
        '\u{1e55}' => Some("p"),
        '\u{1e56}' => Some("P"),
        '\u{1e57}' => Some("p"),
        '\u{1e58}' => Some("R"),
        '\u{1e59}' => Some("r"),
        '\u{1e5a}' => Some("R"),
        '\u{1e5b}' => Some("r"),
        '\u{1e5c}' => Some("R"),
        '\u{1e5d}' => Some("r"),
        '\u{1e5e}' => Some("R"),
        '\u{1e5f}' => Some("r"),
        '\u{1e60}' => Some("S"),
        '\u{1e61}' => Some("s"),
        '\u{1e62}' => Some("S"),
        '\u{1e63}' => Some("s"),
        '\u{1e64}' => Some("S"),
        '\u{1e65}' => Some("s"),
        '\u{1e66}' => Some("S"),
        '\u{1e67}' => Some("s"),
        '\u{1e68}' => Some("S"),
        '\u{1e69}' => Some("s"),
        '\u{1e6a}' => Some("T"),
        '\u{1e6b}' => Some("t"),
        '\u{1e6c}' => Some("T"),
        '\u{1e6d}' => Some("t"),
        '\u{1e6e}' => Some("T"),
        '\u{1e6f}' => Some("t"),
        '\u{1e70}' => Some("T"),
        '\u{1e71}' => Some("t"),
        '\u{1e72}' => Some("U"),
        '\u{1e73}' => Some("u"),
        '\u{1e74}' => Some("U"),
        '\u{1e75}' => Some("u"),
        '\u{1e76}' => Some("U"),
        '\u{1e77}' => Some("u"),
        '\u{1e78}' => Some("U"),
        '\u{1e79}' => Some("u"),
        '\u{1e7a}' => Some("U"),
        '\u{1e7b}' => Some("u"),
        '\u{1e7c}' => Some("V"),
        '\u{1e7d}' => Some("v"),
        '\u{1e7e}' => Some("V"),
        '\u{1e7f}' => Some("v"),
        '\u{1e80}' => Some("W"),
        '\u{1e81}' => Some("w"),
        '\u{1e82}' => Some("W"),
        '\u{1e83}' => Some("w"),
        '\u{1e84}' => Some("W"),
        '\u{1e85}' => Some("w"),
        '\u{1e86}' => Some("W"),
        '\u{1e87}' => Some("w"),
        '\u{1e88}' => Some("W"),
        '\u{1e89}' => Some("w"),
        '\u{1e8a}' => Some("X"),
        '\u{1e8b}' => Some("x"),
        '\u{1e8c}' => Some("X"),
        '\u{1e8d}' => Some("x"),
        '\u{1e8e}' => Some("Y"),
        '\u{1e8f}' => Some("y"),
        '\u{1e90}' => Some("Z"),
        '\u{1e91}' => Some("z"),
        '\u{1e92}' => Some("Z"),
        '\u{1e93}' => Some("z"),
        '\u{1e94}' => Some("Z"),
        '\u{1e95}' => Some("z"),
        '\u{1e96}' => Some("h"),
        '\u{1e97}' => Some("t"),
        '\u{1e98}' => Some("w"),
        '\u{1e99}' => Some("y"),
        '\u{1e9a}' => Some("a"),
        '\u{1e9b}' => Some("s"),
        '\u{1ea0}' => Some("A"),
        '\u{1ea1}' => Some("a"),
        '\u{1ea2}' => Some("A"),
        '\u{1ea3}' => Some("a"),
        '\u{1ea4}' => Some("A"),
        '\u{1ea5}' => Some("a"),
        '\u{1ea6}' => Some("A"),
        '\u{1ea7}' => Some("a"),
        '\u{1ea8}' => Some("A"),
        '\u{1ea9}' => Some("a"),
        '\u{1eaa}' => Some("A"),
        '\u{1eab}' => Some("a"),
        '\u{1eac}' => Some("A"),
        '\u{1ead}' => Some("a"),
        '\u{1eae}' => Some("A"),
        '\u{1eaf}' => Some("a"),
        '\u{1eb0}' => Some("A"),
        '\u{1eb1}' => Some("a"),
        '\u{1eb2}' => Some("A"),
        '\u{1eb3}' => Some("a"),
        '\u{1eb4}' => Some("A"),
        '\u{1eb5}' => Some("a"),
        '\u{1eb6}' => Some("A"),
        '\u{1eb7}' => Some("a"),
        '\u{1eb8}' => Some("E"),
        '\u{1eb9}' => Some("e"),
        '\u{1eba}' => Some("E"),
        '\u{1ebb}' => Some("e"),
        '\u{1ebc}' => Some("E"),
        '\u{1ebd}' => Some("e"),
        '\u{1ebe}' => Some("E"),
        '\u{1ebf}' => Some("e"),
        '\u{1ec0}' => Some("E"),
        '\u{1ec1}' => Some("e"),
        '\u{1ec2}' => Some("E"),
        '\u{1ec3}' => Some("e"),
        '\u{1ec4}' => Some("E"),
        '\u{1ec5}' => Some("e"),
        '\u{1ec6}' => Some("E"),
        '\u{1ec7}' => Some("e"),
        '\u{1ec8}' => Some("I"),
        '\u{1ec9}' => Some("i"),
        '\u{1eca}' => Some("I"),
        '\u{1ecb}' => Some("i"),
        '\u{1ecc}' => Some("O"),
        '\u{1ecd}' => Some("o"),
        '\u{1ece}' => Some("O"),
        '\u{1ecf}' => Some("o"),
        '\u{1ed0}' => Some("O"),
        '\u{1ed1}' => Some("o"),
        '\u{1ed2}' => Some("O"),
        '\u{1ed3}' => Some("o"),
        '\u{1ed4}' => Some("O"),
        '\u{1ed5}' => Some("o"),
        '\u{1ed6}' => Some("O"),
        '\u{1ed7}' => Some("o"),
        '\u{1ed8}' => Some("O"),
        '\u{1ed9}' => Some("o"),
        '\u{1eda}' => Some("O"),
        '\u{1edb}' => Some("o"),
        '\u{1edc}' => Some("O"),
        '\u{1edd}' => Some("o"),
        '\u{1ede}' => Some("O"),
        '\u{1edf}' => Some("o"),
        '\u{1ee0}' => Some("O"),
        '\u{1ee1}' => Some("o"),
        '\u{1ee2}' => Some("O"),
        '\u{1ee3}' => Some("o"),
        '\u{1ee4}' => Some("U"),
        '\u{1ee5}' => Some("u"),
        '\u{1ee6}' => Some("U"),
        '\u{1ee7}' => Some("u"),
        '\u{1ee8}' => Some("U"),
        '\u{1ee9}' => Some("u"),
        '\u{1eea}' => Some("U"),
        '\u{1eeb}' => Some("u"),
        '\u{1eec}' => Some("U"),
        '\u{1eed}' => Some("u"),
        '\u{1eee}' => Some("U"),
        '\u{1eef}' => Some("u"),
        '\u{1ef0}' => Some("U"),
        '\u{1ef1}' => Some("u"),
        '\u{1ef2}' => Some("Y"),
        '\u{1ef3}' => Some("y"),
        '\u{1ef4}' => Some("Y"),
        '\u{1ef5}' => Some("y"),
        '\u{1ef6}' => Some("Y"),
        '\u{1ef7}' => Some("y"),
        '\u{1ef8}' => Some("Y"),
        '\u{1ef9}' => Some("y"),
        '\u{fb00}' => Some("ff"),
        '\u{fb01}' => Some("fi"),
        '\u{fb02}' => Some("fl"),
        '\u{fb03}' => Some("ffi"),
        '\u{fb04}' => Some("ffl"),
        '\u{fb05}'..='\u{fb06}' => Some("st"),
            _ => None,
        };
        match folded {
            Some(f) => out.push_str(f),
            None => out.push(c),
        }
    }
    out
}

/// `normalize(s, form)` (OpenRefine issue #7430 — BEYOND-PARITY
/// addition; master's Normalize.java accepts one argument): the raw
/// Unicode normalization form — "nfc", "nfd", "nfkc" or "nfkd",
/// matched case-insensitively as the issue proposes — with NO
/// diacritics filter (unlike the one-argument `normalize`, which
/// keeps OpenRefine's homegrown NFKD + combining-mark filter).
/// Backed by the `unicode-normalization` crate (the trait is implemented
/// directly for `&str`). An unknown form is an evaluation error.
fn normalize_form_impl(s: &str, form: &str) -> Result<String, Box<rhai::EvalAltResult>> {
    use unicode_normalization::UnicodeNormalization;
    match form.to_ascii_lowercase().as_str() {
        "nfc" => Ok(s.nfc().collect()),
        "nfd" => Ok(s.nfd().collect()),
        "nfkc" => Ok(s.nfkc().collect()),
        "nfkd" => Ok(s.nfkd().collect()),
        other => Err(format!(
            "normalize: unknown form \"{other}\" (expected nfc, nfd, nfkc or nfkd)"
        )
        .into()),
    }
}

/// GREL `toNumber(s)`: mirrors OpenRefine's ToNumber.java — a
/// string without '.' is parsed as a Java long (returned as INT so
/// it renders without a trailing .0), otherwise as a Java double
/// (which trims surrounding whitespace). Unparseable input is an
/// evaluation error. Deviations: Rust's float parser does not
/// accept Java's hex-float spelling.
fn to_number_impl(s: &str) -> Result<Dynamic, Box<rhai::EvalAltResult>> {
    if !s.is_empty() {
        if !s.contains('.') {
            if let Ok(n) = s.parse::<INT>() {
                return Ok(Dynamic::from(n));
            }
        }
        if let Ok(n) = s.trim().parse::<FLOAT>() {
            return Ok(Dynamic::from(n));
        }
    }
    Err(format!("toNumber: cannot parse '{s}' as a number").into())
}

/// GREL `get` on strings, mirroring OpenRefine's Get.java: indices
/// are char-based, negative counts from the end, and both ends
/// clamp into range instead of erroring. The two-argument form
/// returns the single character at `from`; like Java's
/// `s.substring(start, start + 1)`, that is an evaluation error
/// when `from` clamps to the end of the string. The three-argument
/// form returns the clamped substring (never errors).
fn get_string_impl(
    s: &str,
    from: INT,
    to: Option<INT>,
) -> Result<String, Box<rhai::EvalAltResult>> {
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len() as INT;
    let norm = |i: INT| -> INT {
        if i < 0 {
            len + i
        } else {
            i
        }
    };
    let start = norm(from).clamp(0, len);
    match to {
        Some(to) => {
            let end = norm(to).clamp(start, len);
            Ok(chars[start as usize..end as usize].iter().collect())
        }
        None => {
            if start >= len {
                return Err(
                    format!("get: index {from} out of range for a string of length {len}").into(),
                );
            }
            Ok(chars[start as usize..start as usize + 1].iter().collect())
        }
    }
}

/// Java Math.round(double): half rounds towards positive infinity
/// (round(-2.5) == -2, unlike Rust's f64::round which rounds half
/// away from zero). Returns a Java long; the `as` cast saturates
/// and maps NaN to 0, exactly like the Java long cast.
fn java_round(x: FLOAT) -> INT {
    (x + 0.5).floor() as INT
}

/// Java Math.min(double, double): NaN in either operand yields NaN
/// (Rust's f64::min ignores NaN), otherwise the smaller, with
/// f64::min's correct signed-zero handling.
fn java_min(a: FLOAT, b: FLOAT) -> FLOAT {
    if a.is_nan() || b.is_nan() {
        FLOAT::NAN
    } else {
        a.min(b)
    }
}

/// Java Math.max(double, double): see [`java_min`].
fn java_max(a: FLOAT, b: FLOAT) -> FLOAT {
    if a.is_nan() || b.is_nan() {
        FLOAT::NAN
    } else {
        a.max(b)
    }
}

/// GREL `sum(a)`: the sum of the numeric elements of the array;
/// non-numeric elements are ignored (OpenRefine's Sum iterates the
/// array adding only `Number` instances).
fn sum_impl(a: &Array) -> FLOAT {
    a.iter()
        .map(|d| {
            if d.is::<INT>() {
                d.clone().cast::<INT>() as FLOAT
            } else if d.is::<FLOAT>() {
                d.clone().cast::<FLOAT>()
            } else {
                0.0
            }
        })
        .sum()
}

/// Rewrites GREL control forms into rhai-native constructs (see the
/// module docs for the translation table and semantic notes).
///
/// The scanner copies string literals verbatim, and when it finds a
/// whole-word control name (`if`, `with`, `forEach`, `forEachIndex`,
/// `forRange`, `forNonBlank`) followed by `(`, it parses the argument list with
/// balanced paren/bracket/brace tracking, rewrites each argument
/// recursively (so controls nest), and emits the rhai form. Calls
/// that do not match a known shape (wrong arity, non-identifier
/// variable argument) are left unrewritten so rhai reports a natural
/// error. `//` comments are not tracked (see module docs).
///
/// Resource guards: expressions over [`MAX_EXPR_CHARS`] chars or with
/// control nesting deeper than [`MAX_CONTROL_DEPTH`] are rejected
/// with [`RefineError::Expression`], so the recursion below cannot
/// overflow the stack on adversarial input.
fn rw_ctrl(expr: &str) -> Result<String, RefineError> {
    rewrite_controls_at_depth(expr, 0)
}

fn rewrite_controls_at_depth(expr: &str, depth: usize) -> Result<String, RefineError> {
    if depth > MAX_CONTROL_DEPTH {
        return Err(RefineError::Expression(format!(
            "expression exceeds the maximum control nesting depth of {MAX_CONTROL_DEPTH}"
        )));
    }
    let chars: Vec<char> = expr.chars().collect();
    if chars.len() > MAX_EXPR_CHARS {
        return Err(RefineError::Expression(format!(
            "expression exceeds the maximum size of {MAX_EXPR_CHARS} characters"
        )));
    }
    rewrite_range(&chars, 0, chars.len(), depth)
}

fn rewrite_range(
    chars: &[char],
    start: usize,
    end: usize,
    depth: usize,
) -> Result<String, RefineError> {
    let mut out = String::with_capacity(end - start);
    let mut i = start;
    // Whether a '/' at the next position would start a regex literal.
    // Mirrors the regexPossible argument of OpenRefine's
    // Parser/Scanner: true at expression start and after operators,
    // '(', '[' and ','; false after identifiers, numbers, strings,
    // regexes, ')', ']' and '.' (so division keeps working).
    let mut regex_possible = true;
    while i < end {
        let c = chars[i];
        // String literal. Double-quoted strings are copied verbatim,
        // honoring backslash escapes (rhai's escape semantics apply —
        // see the module docs for the deviation from master's escape
        // rules). Single-quoted strings are master-parity —
        // OpenRefine's Scanner (grel/Scanner.java) accepts both
        // delimiters — but rhai has no single-quoted literals, so they
        // are re-emitted as double-quoted strings: the body is
        // unescaped per master's rules (\t \n \r \\ map explicitly,
        // any other \x yields x) and re-escaped for rhai (" -> \", \\
        // -> \\\\, tab/newline/CR -> \t \n \r; rhai rejects raw
        // newlines in double-quoted strings). An unterminated literal
        // still errors (rhai reports the unterminated string; master:
        // "String not properly closed").
        if c == '"' || c == '\'' {
            let quote = c;
            if quote == '"' {
                out.push(c);
                i += 1;
                while i < end {
                    let c = chars[i];
                    out.push(c);
                    i += 1;
                    if c == '\\' && i < end {
                        out.push(chars[i]);
                        i += 1;
                    } else if c == quote {
                        break;
                    }
                }
            } else {
                out.push('"');
                i += 1;
                while i < end {
                    let c = chars[i];
                    i += 1;
                    if c == quote {
                        out.push('"');
                        break;
                    }
                    if c == '\\' && i < end {
                        // Master's escape rules (Scanner.java): \t \n \r
                        // and \\ map explicitly; any other \x yields x.
                        let c2 = chars[i];
                        i += 1;
                        match c2 {
                            't' => out.push_str("\\t"),
                            'n' => out.push_str("\\n"),
                            'r' => out.push_str("\\r"),
                            '\\' => out.push_str("\\\\"),
                            '"' => out.push_str("\\\""),
                            '\n' => out.push_str("\\n"),
                            '\r' => out.push_str("\\r"),
                            '\t' => out.push_str("\\t"),
                            other => out.push(other),
                        }
                    } else {
                        match c {
                            '"' => out.push_str("\\\""),
                            '\\' => out.push_str("\\\\"),
                            '\n' => out.push_str("\\n"),
                            '\r' => out.push_str("\\r"),
                            '\t' => out.push_str("\\t"),
                            other => out.push(other),
                        }
                    }
                }
            }
            regex_possible = false;
            continue;
        }
        // Regex literal: '/' when a regex is possible here. Emitted
        // as a grel_regex("body", flag) call; the body is escaped for
        // embedding in a rhai string literal. Unterminated literals
        // fall through and are copied as an ordinary '/', so rhai
        // reports the parse error (OpenRefine raises "Regex not
        // properly closed" at parse time).
        if c == '/' && regex_possible {
            if let Some((after, body, case_insensitive)) = scan_regex_literal(chars, i, end) {
                out.push_str("grel_regex(\"");
                out.push_str(&escape_rhai_string(&body));
                out.push_str(if case_insensitive {
                    "\", true)"
                } else {
                    "\", false)"
                });
                i = after;
                regex_possible = false;
                continue;
            }
        }
        // Number literal: consume digits and dots so a following '/'
        // is treated as division. Exponent literals (1e5, 1.5e-3 —
        // issue #6384) need no special handling: the scan stops at
        // 'e'/'E' and the identifier scan below re-emits the exponent
        // part verbatim, so rhai's native float tokenizer (which
        // accepts exponents) parses the reassembled literal.
        if c.is_ascii_digit() {
            while i < end && (chars[i].is_ascii_digit() || chars[i] == '.') {
                out.push(chars[i]);
                i += 1;
            }
            regex_possible = false;
            continue;
        }
        // Identifier: maybe a control call.
        if c.is_ascii_alphabetic() || c == '_' {
            let ident_start = i;
            while i < end && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let ident: String = chars[ident_start..i].iter().collect();
            let mut j = i;
            while j < end && chars[j].is_whitespace() {
                j += 1;
            }
            if j < end && chars[j] == '(' && is_control(&ident) {
                // Method-position controls are left for rhai: the
                // receiver expression cannot be captured here, so
                // they surface as ordinary rhai method calls, which
                // hit the registered (eager) functions. For `if`,
                // leaving `x.if(...)` untouched prevents emitting
                // invalid `x.({ ... })` syntax. For and/or that means
                // method-position calls (x.and(y)) stay eager — the
                // short-circuit rewrite applies to function-position
                // calls only; for reduce it means x.reduce(...) is not
                // rewritten (use the function form). Documented
                // limitation, like argsToArray's.
                if (ident == "if"
                    || ident == "argsToArray"
                    || ident == "and"
                    || ident == "or"
                    || ident == "reduce")
                    && out.ends_with('.')
                {
                    out.push_str(&ident);
                    i = j;
                    continue;
                }
                if let Some((args, close)) = parse_args(chars, j, end) {
                    let mut rewritten: Vec<String> = Vec::with_capacity(args.len());
                    for arg in &args {
                        rewritten.push(rewrite_controls_at_depth(arg, depth + 1)?);
                    }
                    if let Some(replacement) = emit_control(&ident, &rewritten) {
                        out.push_str(&replacement);
                        i = close + 1;
                        regex_possible = false;
                        continue;
                    }
                }
            }
            // `match` is a rhai keyword, so GREL's match(...) function
            // calls are renamed to grel_match(...) (both the plain and
            // the method-call form); the arguments are scanned normally
            // afterwards, so regex literals and nested controls inside
            // them still work.
            if j < end && chars[j] == '(' && ident == "match" {
                out.push_str("grel_match");
                i = j;
                continue;
            }
            // `match` is also a rhai reserved keyword that is not
            // allowed after a dot, so property access (OpenRefine's
            // cell.recon.match) is rewritten to an index expression,
            // which parses in every position and keeps the map key
            // name identical. The preceding '.' is popped so the
            // result is `recon["match"]` not `recon.["match"]`.
            if ident == "match" && out.ends_with('.') {
                out.pop();
                out.push_str("[\"match\"]");
                regex_possible = false;
                continue;
            }
            // GREL's `null` literal (master's Parser maps the
            // identifier `null` to a null LiteralExpr). rhai reserves
            // the word `null` and cannot parse it, so the rewriter
            // emits rhai's unit literal `()`. Not rewritten after a
            // dot, so a property named `null` stays a property access.
            if ident == "null" && !out.ends_with('.') {
                out.push_str("()");
                regex_possible = false;
                continue;
            }
            out.push_str(&ident);
            // `in` is an operator keyword: an array literal can
            // follow it (`x in [1, 2]`), so a '[' right after `in`
            // is not an index bracket.
            regex_possible = ident == "in";
            continue;
        }
        // Index bracket vs array literal: '[' is an index bracket
        // exactly when the previous token can end an expression — the
        // same positions where a '/' would be division
        // (regex_possible == false); array literals sit in prefix
        // position (regex_possible == true). Index expressions are
        // rewritten to `.grel_index(idx)` method calls so that GREL
        // indexing semantics apply to every receiver type — in
        // particular so that INT receivers raise an evaluation error
        // instead of hitting rhai's CORE bit-field indexing
        // (`1[0]` -> true), which the core evaluator applies before
        // function resolution and which register_indexer refuses for
        // INT (verified against rhai 1.27.0 eval/indexing.rs; GREL
        // has no bit-field semantics). The receiver stays in place
        // (method-call form), so no receiver-start tracking is
        // needed; rhai's tokenizer accepts the dot after any primary,
        // including numeric literals (`1.grel_index(0)` lexes as
        // INT(1) + '.' + identifier: a period followed by an
        // alphabetic char is not a float). The index content is
        // recursively rewritten (nested controls, regex literals and
        // nested index brackets inside it keep working).
        if c == '[' && !regex_possible && !out.ends_with('.') {
            if let Some((inner, close)) = parse_index(chars, i, end) {
                let rewritten_inner = rewrite_controls_at_depth(&inner, depth + 1)?;
                out.push_str(".grel_index(");
                out.push_str(&rewritten_inner);
                out.push(')');
                i = close + 1;
                regex_possible = false;
                continue;
            }
            // Unbalanced brackets: fall through and copy the '['
            // verbatim, so rhai reports the parse error as before.
        }
        out.push(c);
        if c == '/' {
            // Division operator (a regex was not possible here, or the
            // literal was unterminated).
            regex_possible = true;
        } else if let Some(p) = regex_possible_after(c) {
            regex_possible = p;
        }
        i += 1;
    }
    Ok(out)
}

fn is_control(ident: &str) -> bool {
    matches!(
        ident,
        "if" | "with" | "forEach" | "map" | "forEachIndex" | "forRange" | "forNonBlank" | "filter"
            | "argsToArray" | "and" | "or" | "reduce"
    )
}

/// Parses the argument list of a call whose `(` is at `open`.
/// Returns the raw argument substrings and the position of the
/// matching `)`, or None if the parens are unbalanced/mismatched.
/// Commas split arguments only at depth 1; strings are skipped.
fn parse_args(chars: &[char], open: usize, end: usize) -> Option<(Vec<String>, usize)> {
    let mut depth = 0i32;
    let mut args: Vec<String> = Vec::new();
    let mut arg_start = open + 1;
    let mut i = open;
    let mut in_string: Option<char> = None;
    // Same regexPossible heuristic as rewrite_range, so regex
    // literals containing parens, brackets or commas inside control
    // arguments do not unbalance the argument splitting.
    let mut regex_possible = true;
    while i < end {
        let c = chars[i];
        if let Some(q) = in_string {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == q {
                in_string = None;
                regex_possible = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' | '\'' => {
                in_string = Some(c);
                i += 1;
            }
            '(' | '[' | '{' => {
                depth += 1;
                regex_possible = true;
                i += 1;
            }
            '/' if regex_possible => {
                if let Some((after, _body, _ci)) = scan_regex_literal(chars, i, end) {
                    i = after;
                    regex_possible = false;
                } else {
                    // Unterminated: treat as a division operator.
                    regex_possible = true;
                    i += 1;
                }
            }
            c if c.is_ascii_alphanumeric() || c == '_' => {
                // Identifier or number run: a following '/' is division.
                regex_possible = false;
                i += 1;
            }
            ')' | ']' | '}' => {
                depth -= 1;
                regex_possible = false;
                if depth == 0 {
                    if c != ')' {
                        return None;
                    }
                    args.push(chars[arg_start..i].iter().collect());
                    return Some((args, i));
                }
                i += 1;
            }
            ',' if depth == 1 => {
                args.push(chars[arg_start..i].iter().collect());
                arg_start = i + 1;
                regex_possible = true;
                i += 1;
            }
            ',' => {
                regex_possible = true;
                i += 1;
            }
            '.' => {
                regex_possible = false;
                i += 1;
            }
            '+' | '-' | '*' | '%' | '<' | '>' | '=' | '!' | '&' | '|' | '^' | '?' | ':' | ';' => {
                regex_possible = true;
                i += 1;
            }
            '/' => {
                // Division operator (a regex was not possible here).
                regex_possible = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// Parses the index expression of an index bracket whose `[` is at
/// `open`. Returns the raw inner substring and the position of the
/// matching `]`, or None if the brackets are unbalanced/mismatched.
/// Nested brackets of any kind deepen the nesting; strings and regex
/// literals are skipped with the same heuristics as [`parse_args`],
/// so brackets inside them do not close the index early.
fn parse_index(chars: &[char], open: usize, end: usize) -> Option<(String, usize)> {
    let mut depth = 0i32;
    let mut i = open;
    let mut in_string: Option<char> = None;
    // Same regexPossible heuristic as parse_args, so regex literals
    // containing brackets inside an index expression do not close it
    // early.
    let mut regex_possible = true;
    while i < end {
        let c = chars[i];
        if let Some(q) = in_string {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == q {
                in_string = None;
                regex_possible = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' | '\'' => {
                in_string = Some(c);
                i += 1;
            }
            '(' | '[' | '{' => {
                depth += 1;
                regex_possible = true;
                i += 1;
            }
            '/' if regex_possible => {
                if let Some((after, _body, _ci)) = scan_regex_literal(chars, i, end) {
                    i = after;
                    regex_possible = false;
                } else {
                    // Unterminated: treat as a division operator.
                    regex_possible = true;
                    i += 1;
                }
            }
            c if c.is_ascii_alphanumeric() || c == '_' => {
                // Identifier or number run: a following '/' is division.
                regex_possible = false;
                i += 1;
            }
            ')' | ']' | '}' => {
                depth -= 1;
                regex_possible = false;
                if depth == 0 {
                    if c != ']' {
                        return None;
                    }
                    return Some((chars[open + 1..i].iter().collect(), i));
                }
                i += 1;
            }
            ',' => {
                regex_possible = true;
                i += 1;
            }
            '.' => {
                regex_possible = false;
                i += 1;
            }
            '+' | '-' | '*' | '%' | '<' | '>' | '=' | '!' | '&' | '|' | '^' | '?' | ':' | ';' => {
                regex_possible = true;
                i += 1;
            }
            '/' => {
                // Division operator (a regex was not possible here).
                regex_possible = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// Emits the rhai form of a control call from its (already
/// rewritten) arguments, or None if the shape is not supported.
fn emit_control(ident: &str, args: &[String]) -> Option<String> {
    let arg = |i: usize| args[i].trim().to_string();
    let is_ident = |s: &str| {
        let s = s.trim();
        !s.is_empty()
            && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    match ident {
        // Three-argument `if(cond, then, else)` rewrites to a lazy rhai
        // if-expression so the unchosen branch is never evaluated.
        // Truthiness matches `grel_if` exactly: `true` takes `then`,
        // `false` or null (`()`) takes `else`, and any other condition
        // type (including `GrelError`, strings, numbers, arrays) errors
        // via `grel_strict_bool`. Binding `cond` once to the reserved
        // temp `__grel_if_cond` avoids re-evaluation, and rhai's
        // short-circuiting `&&` keeps null away from `grel_strict_bool`.
        // Empty arguments or non-3 arities fall back to `grel_if(...)`
        // so existing arity/syntax error behavior is preserved.
        "if" if args.len() == 3 && !args.iter().any(|a| a.trim().is_empty()) => Some(format!(
            "({{ let __grel_if_cond = ({}); if !grel_is_null(__grel_if_cond) && grel_strict_bool(__grel_if_cond) {{ {} }} else {{ {} }} }})",
            arg(0),
            arg(1),
            arg(2)
        )),
        "if" if !args.is_empty() => {
            let joined = args
                .iter()
                .map(|a| a.trim())
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!("grel_if({joined})"))
        }
        // `argsToArray(a1, a2, ...)` returns its arguments as an
        // array (OpenRefine's ArgsToArray returns the args array
        // itself, at any arity including zero). rhai's array literal
        // evaluates its elements eagerly left-to-right, exactly like
        // GREL evaluates call arguments, so the call rewrites to
        // `[...]`. (An empty argument list parses as one empty
        // argument, which trims away, so `argsToArray()` correctly
        // becomes `[]`.)
        "argsToArray" => {
            let joined = args
                .iter()
                .map(|a| a.trim())
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!("[{joined}]"))
        }
        "with" if args.len() == 3 && is_ident(&args[1]) => Some(format!(
            "({{ let {} = ({}); ({}) }})",
            args[1].trim(),
            arg(0),
            arg(2)
        )),
        "forEach" if args.len() == 3 && is_ident(&args[1]) => Some(format!(
            "({}).map(|{}| {})",
            arg(0),
            args[1].trim(),
            arg(2)
        )),
        // `map` is OpenRefine's alias control for forEach
        // (ControlFunctionRegistry registers both to ForEach).
        "map" if args.len() == 3 && is_ident(&args[1]) => Some(format!(
            "({}).map(|{}| {})",
            arg(0),
            args[1].trim(),
            arg(2)
        )),
        // `filter(a, v, test)` — OpenRefine's Filter control: keep the
        // elements whose test expression evaluates to Boolean true.
        // Master drops an element silently when the test result is not
        // a boolean true (including error values and nulls);
        // rhai's built-in array filter matches this exactly — a
        // non-bool closure result is treated as false
        // (as_bool().unwrap_or(false) in rhai 1.27.0
        // packages/array_basic.rs) — so the emission is a plain method
        // call like forEach's map, with no helper function. An error
        // THROWN inside the test propagates in both (master's
        // args[2].evaluate is not wrapped either). A non-array first
        // argument is an error in both (master: EvalError "expects
        // first arg array"; ours: function-not-found on the receiver
        // type). Deviation: master propagates an error VALUE given as
        // the first argument; we raise an evaluation error instead
        // (the same behavior as our forEach). Method-position calls
        // (`x.filter(v, test)`) are NOT rewritten (the receiver cannot
        // be captured here) — same limitation as the other controls.
        "filter" if args.len() == 3 && is_ident(&args[1]) => Some(format!(
            "({}).filter(|{}| {})",
            arg(0),
            args[1].trim(),
            arg(2)
        )),
        "forEachIndex" if args.len() == 4 && is_ident(&args[1]) && is_ident(&args[2]) => {
            // GREL: forEachIndex(array, indexVar, valueVar, expr);
            // rhai map closures take (value, index).
            Some(format!(
                "({}).map(|{}, {}| {})",
                arg(0),
                args[2].trim(),
                args[1].trim(),
                arg(3)
            ))
        }
        // forNonBlank(o, v, eNonBlank, eBlank): OpenRefine ForNonBlank —
        // evaluate o ONCE; if it is non-blank (ExpressionUtils.isNonBlankData:
        // not null, not an error, not an empty string — note a
        // whitespace-only string IS non-blank, and so are all numbers,
        // booleans, dates and arrays), bind v to o and evaluate eNonBlank;
        // otherwise evaluate eBlank with v NOT bound by this control (an
        // outer binding of the same name stays visible). Emitted as a rhai
        // if-expression (IF_EXPR is enabled by default): branches are lazy
        // and `let` bindings inside them do not leak (scope is rewound).
        // The temp name is reserved; a user variable with the same name in
        // o/eNonBlank/eBlank would be shadowed (documented limitation).
        "forNonBlank" if args.len() == 4 && is_ident(&args[1]) => Some(format!(
            "({{ let __grel_nb = ({}); if grel_is_non_blank(__grel_nb) {{ let {} = __grel_nb; ({}) }} else {{ ({}) }} }})",
            arg(0),
            args[1].trim(),
            arg(2),
            arg(3)
        )),
        "forRange" if args.len() == 5 && is_ident(&args[3]) => Some(format!(
            "grel_range({}, {}, {}).map(|{}| {})",
            arg(0),
            arg(1),
            arg(2),
            args[3].trim(),
            arg(4)
        )),
        // and/or short-circuit (OpenRefine issues #1145/#2121):
        // master's And/Or are eager plain functions, so
        // and(false, error) errors there; per the issues the
        // outcome-deciding side must not evaluate the failing side.
        // Emitted as nested rhai if-expressions (lazy branches, the
        // forNonBlank pattern) — see emit_bool_chain for the exact
        // semantics. Any arity >= 2 is accepted (master is variadic;
        // this also closes the documented arity deviation for
        // function-position calls). Method-position calls stay eager
        // (see rewrite_range). Temp names __grel_andN/__grel_orN are
        // reserved (documented collision limitation).
        "and" | "or" if args.len() >= 2 => Some(emit_bool_chain(ident, args)),
        // reduce(array, v, acc, init, expr) — OpenRefine issue #7565
        // (open upstream; master has NO reduce control — the controls
        // directory lists only Filter/ForEach/ForEachIndex/ForNonBlank/
        // ForRange/If/With and the Is* predicates). BEYOND-PARITY
        // addition per owner policy; fold semantics designed here:
        // evaluate `init` once as the accumulator; for each element in
        // order bind `v` to the element and `acc` to the current
        // accumulator, evaluate `expr`, and assign the result back to
        // `acc`; yield the final accumulator. Empty array -> `init`
        // (fold identity, matching rhai's own built-in reduce).
        // Null array -> null and error value -> propagates (engine-wide
        // convention); a non-array first argument is an evaluation
        // error via grel_expect_array (rhai's for-in would otherwise
        // silently iterate strings/maps). Emitted as a rhai block with
        // a for-in loop, so the per-element expression is lazy (the
        // forEach pattern). The temp name __grel_reduce_arr is reserved
        // (documented collision limitation); the user-chosen `v`/`acc`
        // names are emitted directly, like `with`/`forEach`.
        // Method-position calls are not rewritten (see rewrite_range).
        "reduce" if args.len() == 5 && is_ident(&args[1]) && is_ident(&args[2]) => Some(format!(
            "({{ let __grel_reduce_arr = ({}); if grel_is_null(__grel_reduce_arr) {{ () }} else if grel_is_error(__grel_reduce_arr) {{ __grel_reduce_arr }} else {{ let {} = ({}); for {} in grel_expect_array(__grel_reduce_arr) {{ {} = ({}); }} {} }} }})",
            arg(0),
            args[2].trim(),
            arg(3),
            args[1].trim(),
            args[2].trim(),
            arg(4),
            args[2].trim()
        )),
        _ => None,
    }
}

/// Emits the lazy short-circuit chain for a function-position
/// `and`/`or` call (OpenRefine issues #1145/#2121 — a DEVIATION from
/// master, whose And/Or evaluate all arguments eagerly). `args` are
/// the already-rewritten argument expressions, at least two.
///
/// Semantics, matching the registered eager overloads except for the
/// short-circuit itself:
/// - first argument: null -> null (engine-wide null convention);
///   error value -> propagates; non-boolean -> evaluation error via
///   `grel_strict_bool` (master: EvalError "expects two or more
///   bools");
/// - `and`: a false first or second argument decides false without
///   evaluating the rest; `or`: a true one decides true;
/// - the second argument is strict (boolean or error), the third and
///   later are coerced via `grel_coerce_bool` (Not.objectToBoolean),
///   exactly like master, which requires the first two arguments to
///   be Boolean and coerces the rest;
/// - the fall-through value is true for `and`, false for `or`.
fn emit_bool_chain(ident: &str, args: &[String]) -> String {
    let is_and = ident == "and";
    let (decide, fallthrough) = if is_and {
        ("false", "true")
    } else {
        ("true", "false")
    };
    let mut out = String::from("({ ");
    for (i, a) in args.iter().enumerate() {
        let temp = format!("__grel_{}{}", ident, i);
        out.push_str(&format!("let {} = ({}); ", temp, a.trim()));
        if i == 0 {
            out.push_str(&format!(
                "if grel_is_null({t}) {{ () }} else if grel_is_error({t}) {{ {t} }} else if ",
                t = temp
            ));
        } else {
            out.push_str("if ");
        }
        let cond = match (is_and, i <= 1) {
            (true, true) => format!("!grel_strict_bool({})", temp),
            (false, true) => format!("grel_strict_bool({})", temp),
            (true, false) => format!("!grel_coerce_bool({})", temp),
            (false, false) => format!("grel_coerce_bool({})", temp),
        };
        out.push_str(&format!("{} {{ {} }} else {{ ", cond, decide));
    }
    out.push_str(fallthrough);
    for _ in args.iter() {
        out.push_str(" }");
    }
    out.push_str(" })");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::Cell;
    use crate::column::ColumnModel;
    use crate::recon::{Recon, ReconCandidate, ReconJudgment};
    use crate::row::Row;

    /// A small grid:
    ///   name    | age  | city
    ///   " Alice"| 30.0 | "Paris"
    ///   "Bob"   | 25.0 | null
    ///   null    | null | "Lyon"
    fn sample_grid() -> Grid {
        let cm = ColumnModel::new(vec![
            "name".to_string(),
            "age".to_string(),
            "city".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string(" Alice"),
                CellValue::number(30.0),
                CellValue::string("Paris"),
            ]),
            Row::from_values(vec![
                CellValue::string("Bob"),
                CellValue::number(25.0),
                CellValue::Null,
            ]),
            Row::from_values(vec![
                CellValue::Null,
                CellValue::Null,
                CellValue::string("Lyon"),
            ]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    fn eval_on(expr: &str, row: usize, col: usize) -> Result<CellValue, RefineError> {
        eval(expr, &sample_grid(), row, col)
    }

    /// A grid whose first cell carries recon data (judgment
    /// "matched", one matched candidate, two candidates) and whose
    /// second cell has no recon data at all.
    fn recon_grid() -> Grid {
        let cm = ColumnModel::new(vec!["name".to_string(), "alt".to_string()]).unwrap();
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Douglas Adams".to_string(),
            types: vec!["Q5".to_string()],
            score: 87.5,
        };
        let mut matched = Cell::new(CellValue::string("Douglas Adams"));
        matched.set_recon(Some(Recon {
            judgment: ReconJudgment::Matched,
            matched: Some(candidate.clone()),
            candidates: vec![
                candidate,
                ReconCandidate {
                    id: "Q43".to_string(),
                    name: "Douglas Adams (disambiguation)".to_string(),
                    types: Vec::new(),
                    score: 12.0,
                },
            ],
            service: "https://wikidata.reconci.link/en/api".to_string(),
            error: None,
        }));
        let plain = Cell::new(CellValue::string("Bob"));
        Grid::with_rows(cm, vec![Row::new(vec![matched, plain])]).unwrap()
    }

    // cell recon access exposes judgment match and candidates
    #[test]
    fn cell_recon_access_exposes_judgment_match() {
        let g = recon_grid();
        // Matched cell: full recon bean access (OpenRefine's
        // cell.recon.* properties).
        assert_eq!(
            eval("cell.recon.judgment", &g, 0, 0).unwrap(),
            CellValue::string("matched")
        );
        assert_eq!(
            eval("cell.recon.match.id", &g, 0, 0).unwrap(),
            CellValue::string("Q42")
        );
        assert_eq!(
            eval("cell.recon.match.name", &g, 0, 0).unwrap(),
            CellValue::string("Douglas Adams")
        );
        assert_eq!(
            eval("cell.recon.match.score", &g, 0, 0).unwrap(),
            CellValue::number(87.5)
        );
        assert_eq!(
            eval("cell.recon.match.types[0]", &g, 0, 0).unwrap(),
            CellValue::string("Q5")
        );
        assert_eq!(
            eval("cell.recon.service", &g, 0, 0).unwrap(),
            CellValue::string("https://wikidata.reconci.link/en/api")
        );
        assert_eq!(
            eval("cell.recon.candidates.length()", &g, 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        assert_eq!(
            eval("cell.recon.candidates[1].id", &g, 0, 0).unwrap(),
            CellValue::string("Q43")
        );
        assert_eq!(
            eval("isNull(cell.recon.error)", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("isNull(cell.recon.match)", &g, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval("type(cell.recon)", &g, 0, 0).unwrap(),
            CellValue::string("map")
        );
        // Plain cell (no recon data): null/empty fields.
        assert_eq!(eval("cell.recon.judgment", &g, 0, 1).unwrap(), CellValue::Null);
        assert_eq!(
            eval("isNull(cell.recon.match)", &g, 0, 1).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(eval("cell.recon.service", &g, 0, 1).unwrap(), CellValue::Null);
        assert_eq!(eval("cell.recon.error", &g, 0, 1).unwrap(), CellValue::Null);
        assert_eq!(
            eval("cell.recon.candidates.length()", &g, 0, 1).unwrap(),
            CellValue::number(0.0)
        );
        // Chained access off the null match yields null (unit
        // getters), matching OpenRefine's null propagation.
        assert_eq!(eval("cell.recon.match.id", &g, 0, 1).unwrap(), CellValue::Null);
        assert_eq!(eval("cell.recon.match.name", &g, 0, 1).unwrap(), CellValue::Null);
        assert_eq!(eval("cell.recon.match.score", &g, 0, 1).unwrap(), CellValue::Null);
        // The rewriter turns property-position .match into ["match"]
        // (match is a rhai reserved keyword that cannot follow a
        // dot), while match(...) calls are still renamed.
        assert_eq!(
            rw_ctrl("cell.recon.match.id").unwrap(),
            "cell.recon[\"match\"].id"
        );
        assert_eq!(
            rw_ctrl("cell.recon.match").unwrap(),
            "cell.recon[\"match\"]"
        );
        assert_eq!(
            rw_ctrl("match(value, /a/)").unwrap(),
            "grel_match(value, grel_regex(\"a\", false))"
        );
        assert_eq!(
            rw_ctrl("value.match(/a/)").unwrap(),
            "value.grel_match(grel_regex(\"a\", false))"
        );
    }

    #[test]
    fn value_variable_returns_the_current_cell() {
        assert_eq!(eval_on("value", 0, 0).unwrap(), CellValue::string(" Alice"));
        assert_eq!(eval_on("value", 0, 1).unwrap(), CellValue::number(30.0));
        assert_eq!(eval_on("value", 1, 2).unwrap(), CellValue::Null);
    }

    #[test]
    fn method_call_syntax_works() {
        assert_eq!(eval_on("value.trim()", 0, 0).unwrap(), CellValue::string("Alice"));
        assert_eq!(
            eval_on("\"  hi  \".trim()", 0, 0).unwrap(),
            CellValue::string("hi")
        );
        // Full function form works too.
        assert_eq!(eval_on("trim(value)", 0, 0).unwrap(), CellValue::string("Alice"));
    }

    #[test]
    fn case_functions() {
        assert_eq!(
            eval_on("value.toUppercase()", 1, 0).unwrap(),
            CellValue::string("BOB")
        );
        assert_eq!(
            eval_on("value.toLowercase()", 0, 2).unwrap(),
            CellValue::string("paris")
        );
        assert_eq!(
            eval_on("\"once upon a midnight DREARY\".toTitlecase()", 0, 0).unwrap(),
            CellValue::string("Once Upon A Midnight Dreary")
        );
        assert_eq!(
            eval_on("\"jean-michel jarre\".toTitlecase(\" -\")", 0, 0).unwrap(),
            CellValue::string("Jean-Michel Jarre")
        );
    }

    #[test]
    fn length_on_strings_and_arrays() {
        assert_eq!(eval_on("value.length()", 1, 0).unwrap(), CellValue::number(3.0));
        // Char count, not byte count.
        assert_eq!(eval_on("\"héllo\".length()", 0, 0).unwrap(), CellValue::number(5.0));
        assert_eq!(
            eval_on("\"a,b,c\".split(\",\").length()", 0, 0).unwrap(),
            CellValue::number(3.0)
        );
    }

    #[test]
    fn contains_starts_ends_with() {
        assert_eq!(
            eval_on("value.contains(\"ar\")", 0, 2).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("value.contains(\"xx\")", 0, 2).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("value.startsWith(\"Pa\")", 0, 2).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("value.endsWith(\"ris\")", 0, 2).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("value.endsWith(\"Pa\")", 0, 2).unwrap(),
            CellValue::Boolean(false)
        );
    }

    #[test]
    fn replace_replaces_all_occurrences() {
        assert_eq!(
            eval_on("\"moos and moon\".replace(\"oo\", \"ee\")", 0, 0).unwrap(),
            CellValue::string("mees and meen")
        );
    }

    // split drops empty segments unless preserved
    #[test]
    fn split_drops_emp_segments_unless_keep() {
        // Default: empty segments dropped (GREL preserveTokens=false).
        assert_eq!(
            eval_on("\"a,,b,\".split(\",\").join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a|b")
        );
        // preserveTokens=true keeps them.
        assert_eq!(
            eval_on("\"a,,b,\".split(\",\", true).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a||b|")
        );
        // Indexing into the resulting array.
        assert_eq!(
            eval_on("\"a,b,c\".split(\",\")[1]", 0, 0).unwrap(),
            CellValue::string("b")
        );
    }

    #[test]
    fn join_renders_mixed_arrays() {
        assert_eq!(
            eval_on("[\"and\", \"or\", \"not\"].join(\"/\")", 0, 0).unwrap(),
            CellValue::string("and/or/not")
        );
        assert_eq!(
            eval_on("[1, 2.5, true].join(\"-\")", 0, 0).unwrap(),
            CellValue::string("1-2.5-true")
        );
    }

    // substring basic range and negative indices
    #[test]
    fn substring_basic_range_and_negative_idxs() {
        assert_eq!(
            eval_on("\"profound\".substring(3)", 0, 0).unwrap(),
            CellValue::string("found")
        );
        assert_eq!(
            eval_on("\"profound\".substring(2, 4)", 0, 0).unwrap(),
            CellValue::string("of")
        );
        // Negative indices count from the end.
        assert_eq!(
            eval_on("\"profound\".substring(0, -1)", 0, 0).unwrap(),
            CellValue::string("profoun")
        );
        // Char-based, so multibyte chars count once.
        assert_eq!(
            eval_on("\"héllo\".substring(1, 3)", 0, 0).unwrap(),
            CellValue::string("él")
        );
    }

    // substring out of range is an expression error
    #[test]
    fn substring_out_of_range_is_an_expr_err() {
        assert!(matches!(
            eval_on("\"abc\".substring(10)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert!(matches!(
            eval_on("\"abc\".substring(2, 1)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    #[test]
    fn index_of_returns_char_index_or_minus_one() {
        assert_eq!(
            eval_on("\"internationalization\".indexOf(\"nation\")", 0, 0).unwrap(),
            CellValue::number(5.0)
        );
        assert_eq!(
            eval_on("\"internationalization\".indexOf(\"world\")", 0, 0).unwrap(),
            CellValue::number(-1.0)
        );
        // Char index, not byte index: é is one char but two bytes.
        assert_eq!(
            eval_on("\"héllo\".indexOf(\"l\")", 0, 0).unwrap(),
            CellValue::number(2.0)
        );
    }

    #[test]
    fn type_checks_on_cell_values() {
        // null cell
        assert_eq!(eval_on("isNull(value)", 1, 2).unwrap(), CellValue::Boolean(true));
        assert_eq!(eval_on("isBlank(value)", 1, 2).unwrap(), CellValue::Boolean(true));
        assert_eq!(eval_on("type(value)", 1, 2).unwrap(), CellValue::string("null"));
        // number cell
        assert_eq!(eval_on("isNumeric(value)", 0, 1).unwrap(), CellValue::Boolean(true));
        assert_eq!(eval_on("isNull(value)", 0, 1).unwrap(), CellValue::Boolean(false));
        assert_eq!(eval_on("type(value)", 0, 1).unwrap(), CellValue::string("number"));
        // string cell
        assert_eq!(eval_on("type(value)", 0, 0).unwrap(), CellValue::string("string"));
        assert_eq!(eval_on("isBlank(value)", 0, 0).unwrap(), CellValue::Boolean(false));
        // empty string is blank but not null
        assert_eq!(eval_on("isBlank(\"\")", 0, 0).unwrap(), CellValue::Boolean(true));
        assert_eq!(eval_on("isNull(\"\")", 0, 0).unwrap(), CellValue::Boolean(false));
        // whitespace-only string is NOT blank
        assert_eq!(eval_on("isBlank(\" \")", 0, 0).unwrap(), CellValue::Boolean(false));
        // literals
        assert_eq!(eval_on("isNumeric(42)", 0, 0).unwrap(), CellValue::Boolean(true));
        // Master parity (main-session ruling): master's IsNumeric falls
        // back to commons-lang StringUtils.isNumeric on the string
        // rendering, so a digit string IS numeric there.
        assert_eq!(eval_on("isNumeric(\"42\")", 0, 0).unwrap(), CellValue::Boolean(true));
        assert_eq!(eval_on("type(true)", 0, 0).unwrap(), CellValue::string("boolean"));
        assert_eq!(eval_on("isError(value)", 0, 0).unwrap(), CellValue::Boolean(false));
    }

    #[test]
    fn error_and_date_cells_keep_type_identity() {
        let cm = ColumnModel::new(vec!["d".to_string(), "e".to_string()]).unwrap();
        let rows = vec![Row::from_values(vec![
            CellValue::date("2026-12-20T15:48:18Z").unwrap(),
            CellValue::error("boom"),
        ])];
        let grid = Grid::with_rows(cm, rows).unwrap();

        // Dates round-trip and report their type.
        assert_eq!(
            eval("value", &grid, 0, 0).unwrap(),
            CellValue::date("2026-12-20T15:48:18Z").unwrap()
        );
        assert_eq!(
            eval("type(value)", &grid, 0, 0).unwrap(),
            CellValue::string("date")
        );
        // Errors round-trip, are detectable, and propagate through functions.
        assert_eq!(
            eval("value", &grid, 0, 1).unwrap(),
            CellValue::error("boom")
        );
        assert_eq!(
            eval("isError(value)", &grid, 0, 1).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("type(value)", &grid, 0, 1).unwrap(),
            CellValue::string("error")
        );
        assert_eq!(
            eval("value.trim()", &grid, 0, 1).unwrap(),
            CellValue::error("boom")
        );
        assert_eq!(
            eval("isError(value.trim())", &grid, 0, 1).unwrap(),
            CellValue::Boolean(true)
        );
    }

    #[test]
    fn null_propagates_through_functions() {
        // Row 2 has null name/age cells.
        assert_eq!(eval_on("value.trim()", 2, 0).unwrap(), CellValue::Null);
        assert_eq!(eval_on("value.length()", 2, 0).unwrap(), CellValue::Null);
        assert_eq!(eval_on("value.contains(\"x\")", 2, 0).unwrap(), CellValue::Null);
        assert_eq!(eval_on("value.toUppercase()", 2, 0).unwrap(), CellValue::Null);
        assert_eq!(eval_on("value.split(\",\")", 2, 0).unwrap(), CellValue::Null);
        assert_eq!(eval_on("value.substring(0)", 2, 0).unwrap(), CellValue::Null);
    }

    #[test]
    fn coalesce_returns_first_non_null() {
        // null cell -> fallback
        assert_eq!(
            eval_on("coalesce(value, \"default\")", 1, 2).unwrap(),
            CellValue::string("default")
        );
        // non-null cell -> the value itself
        assert_eq!(
            eval_on("coalesce(value, \"default\")", 0, 2).unwrap(),
            CellValue::string("Paris")
        );
        // An empty string is NOT null, so it is returned as-is.
        assert_eq!(
            eval_on("coalesce(\"\", \"x\")", 0, 0).unwrap(),
            CellValue::string("")
        );
        // Three-argument form.
        assert_eq!(
            eval_on("coalesce(value, value, \"third\")", 2, 0).unwrap(),
            CellValue::string("third")
        );
    }

    #[test]
    fn if_function_form_selects_branches() {
        assert_eq!(
            eval_on("if(value > 28, \"big\", \"small\")", 0, 1).unwrap(),
            CellValue::string("big")
        );
        assert_eq!(
            eval_on("if(value > 28, \"big\", \"small\")", 1, 1).unwrap(),
            CellValue::string("small")
        );
        // Nested if.
        assert_eq!(
            eval_on("if(value > 28, \"old\", if(value > 20, \"mid\", \"young\"))", 1, 1).unwrap(),
            CellValue::string("mid")
        );
        // Whitespace between `if` and `(` is normalized.
        assert_eq!(
            eval_on("if (true, \"a\", \"b\")", 0, 0).unwrap(),
            CellValue::string("a")
        );
    }

    // if rewrite skips string literals and longer identifiers
    #[test]
    fn if_rewrite_skips_txt_literals_longer_ids() {
        // "if(" inside a string literal must not be rewritten.
        assert_eq!(
            eval_on("\"if(x)\".length()", 0, 0).unwrap(),
            CellValue::number(5.0)
        );
        assert_eq!(
            eval_on("\"it if (x)\".length()", 0, 0).unwrap(),
            CellValue::number(9.0)
        );
        // Unit tests of the rewriter itself.
        assert_eq!(rw_ctrl("if(a, b)").unwrap(), "grel_if(a, b)");
        assert_eq!(rw_ctrl("if (a, b)").unwrap(), "grel_if(a, b)");
        assert_eq!(rw_ctrl("notify(a)").unwrap(), "notify(a)");
        assert_eq!(rw_ctrl("\"if(a)\"").unwrap(), "\"if(a)\"");
        assert_eq!(rw_ctrl("x.if").unwrap(), "x.if");
        assert_eq!(
            rw_ctrl("if(a, \"if(b)\", if(c, d, e))").unwrap(),
            "({ let __grel_if_cond = (a); if !grel_is_null(__grel_if_cond) && grel_strict_bool(__grel_if_cond) { \"if(b)\" } else { ({ let __grel_if_cond = (c); if !grel_is_null(__grel_if_cond) && grel_strict_bool(__grel_if_cond) { d } else { e } }) } })"
        );
        // Identifiers ending in `if` and method-position `.if(` stay untouched.
        assert_eq!(rw_ctrl("elif(a, b, c)").unwrap(), "elif(a, b, c)");
        assert_eq!(rw_ctrl("my_if(a, b, c)").unwrap(), "my_if(a, b, c)");
        assert_eq!(rw_ctrl("x.if(a, b, c)").unwrap(), "x.if(a, b, c)");
        // Wrong arity and empty arguments keep the grel_if fallback.
        assert_eq!(
            rw_ctrl("if(a, b, c, d)").unwrap(),
            "grel_if(a, b, c, d)"
        );
        assert_eq!(
            rw_ctrl("if(true, , \"b\")").unwrap(),
            "grel_if(true, , \"b\")"
        );
    }

    #[test]
    fn if_short_circuits_unchosen_branch() {
        // Unchosen branch must never evaluate or trigger runtime errors.
        assert_eq!(
            eval_on(r#"if(true, "ok", 1 / 0)"#, 0, 0).unwrap(),
            CellValue::string("ok")
        );
        assert_eq!(
            eval_on(r#"if(false, 1 / 0, "ok")"#, 0, 0).unwrap(),
            CellValue::string("ok")
        );
        assert_eq!(
            eval_on(r#"if(true, "ok", value.substring(100))"#, 0, 0).unwrap(),
            CellValue::string("ok")
        );
        assert_eq!(
            eval_on(r#"if(false, toDate("not-a-date"), "ok")"#, 0, 0).unwrap(),
            CellValue::string("ok")
        );
        assert_eq!(
            eval_on(r#"if(true, "ok", "abc".find(/[/))"#, 0, 0).unwrap(),
            CellValue::string("ok")
        );
        assert_eq!(
            eval_on(r#"if(false, "abc".match(/[/), "ok")"#, 0, 0).unwrap(),
            CellValue::string("ok")
        );
        assert_eq!(
            eval_on(r#"if(null, 1 / 0, "ok")"#, 0, 0).unwrap(),
            CellValue::string("ok")
        );
        // The chosen branch still evaluates and surfaces errors.
        assert!(eval_on(r#"if(true, 1 / 0, "ok")"#, 0, 0).is_err());
        assert!(eval_on(r#"if(false, "ok", 1 / 0)"#, 0, 0).is_err());
        // Expression, chaining, indexing, null, and argument positions.
        assert_eq!(
            eval_on(r#"if(true, "a", 1 / 0) + "!""#, 0, 0).unwrap(),
            CellValue::string("a!")
        );
        assert_eq!(
            eval_on(r#"if(false, 1 / 0, " a ").trim()"#, 0, 0).unwrap(),
            CellValue::string("a")
        );
        assert_eq!(
            eval_on(r#"if(true, [1, 2], 1 / 0).join(",")"#, 0, 0).unwrap(),
            CellValue::string("1,2")
        );
        assert_eq!(
            eval_on(r#"if(true, [10, 20], 1 / 0)[1]"#, 0, 0).unwrap(),
            CellValue::number(20.0)
        );
        assert_eq!(eval_on("if(true, null, 1 / 0)", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(eval_on("if(false, 1 / 0, null)", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(
            eval_on(r#"argsToArray(if(true, 1, 1 / 0), if(false, 1 / 0, 2)).join(",")"#, 0, 0)
                .unwrap(),
            CellValue::string("1,2")
        );
    }

    // if handles nesting strings regexes and truthiness parity
    #[test]
    fn if_hnd_nesting_txts_regexes_truthiness() {
        // Nested if(...) in condition, then, and else branches.
        assert_eq!(
            eval_on(
                r#"if(if(true, true, 1 / 0), if(false, 1 / 0, "yes"), 1 / 0)"#,
                0,
                0
            )
            .unwrap(),
            CellValue::string("yes")
        );
        assert_eq!(
            eval_on(
                r#"if(if(false, 1 / 0, false), 1 / 0, if(true, "nested-else", 1 / 0))"#,
                0,
                0
            )
            .unwrap(),
            CellValue::string("nested-else")
        );
        assert_eq!(
            eval_on(
                r#"if(if(null, 1 / 0, false), 1 / 0, "null-cond")"#,
                0,
                0
            )
            .unwrap(),
            CellValue::string("null-cond")
        );
        // Strings (with escapes, "if(", and commas) and regexes with commas.
        assert_eq!(
            eval_on(r#"if(true, "if(a, b, c), ok", 1 / 0)"#, 0, 0).unwrap(),
            CellValue::string("if(a, b, c), ok")
        );
        assert_eq!(
            eval_on(r#"if(false, 1 / 0, "a\"b,c")"#, 0, 0).unwrap(),
            CellValue::string("a\"b,c")
        );
        assert_eq!(
            eval_on(r#"if(true, 'it\'s, "if(x,y,z)"', 1 / 0)"#, 0, 0).unwrap(),
            CellValue::string("it's, \"if(x,y,z)\"")
        );
        assert_eq!(
            eval_on(r#"if(true, "end\\", 1 / 0)"#, 0, 0).unwrap(),
            CellValue::string("end\\")
        );
        assert_eq!(
            eval_on(r#"if("a,b".find(/a,b/).length() > 0, "matched", 1 / 0)"#, 0, 0).unwrap(),
            CellValue::string("matched")
        );
        assert_eq!(
            eval_on(r#"if(false, 1 / 0, "a,b".replace(/a,b/, "z"))"#, 0, 0).unwrap(),
            CellValue::string("z")
        );
        // Truthiness parity with grel_if: only bool and null are accepted.
        for bad_cond in [r#""true""#, "1", "0", r#""""#, "[]"] {
            assert!(
                eval_on(&format!(r#"if({bad_cond}, "a", "b")"#), 0, 0).is_err(),
                "expected non-boolean condition {bad_cond} to error"
            );
        }
        // Wrong arity, empty arg, and method-position calls still error.
        assert!(eval_on(r#"if(true, "a")"#, 0, 0).is_err());
        assert!(eval_on(r#"if(true, "a", "b", "c")"#, 0, 0).is_err());
        assert!(eval_on("if()", 0, 0).is_err());
        assert!(eval_on(r#"if(true, , "b")"#, 0, 0).is_err());
        assert!(eval_on("value.if(true, 1, 2)", 0, 0).is_err());
    }

    // if lazy evaluation works across eval entry points
    #[test]
    fn if_lazy_evaluation_works_across_eval() {
        let g = Grid::with_rows(
            ColumnModel::new(vec!["s".to_string()]).unwrap(),
            vec![
                Row::from_values(vec![CellValue::string("skip")]),
                Row::from_values(vec![CellValue::string("0123456789abc")]),
            ],
        )
        .unwrap();
        let expr = r#"if(value == "skip", "none", value.substring(10))"#;
        let opts = TransformOptions::default();
        assert!(validate_syntax(expr).is_ok());
        assert_eq!(
            preview_column_with_options(&g, 0, expr, &opts, 1).unwrap(),
            vec![CellValue::string("none")]
        );
        assert_eq!(
            transform_column_with_options(&g, 0, expr, &opts).unwrap(),
            vec![CellValue::string("none"), CellValue::string("abc")]
        );
        assert_eq!(
            transform_rows_with_options(&g, &[0, 1], 0, expr, &opts).unwrap(),
            vec![
                (0, CellValue::string("none")),
                (1, CellValue::string("abc")),
            ]
        );
    }

    #[test]
    fn row_and_cells_variables() {
        assert_eq!(eval_on("rowIndex", 1, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("columnName", 0, 1).unwrap(), CellValue::string("age"));
        assert_eq!(eval_on("row.index", 2, 0).unwrap(), CellValue::number(2.0));
        assert_eq!(eval_on("row.cell_count", 0, 0).unwrap(), CellValue::number(3.0));
        assert_eq!(
            eval_on("cells[\"name\"].trim()", 0, 0).unwrap(),
            CellValue::string("Alice")
        );
        assert_eq!(
            eval_on("cells[\"age\"] + 1.0", 0, 0).unwrap(),
            CellValue::number(31.0)
        );
        // Missing keys evaluate to null.
        assert_eq!(eval_on("cells[\"nope\"]", 0, 0).unwrap(), CellValue::Null);
        // Cross-column expression.
        assert_eq!(
            eval_on("cells[\"name\"].trim() + \" (\" + cells[\"city\"] + \")\"", 0, 0).unwrap(),
            CellValue::string("Alice (Paris)")
        );
    }

    #[test]
    fn transform_column_maps_every_row() {
        let grid = sample_grid();
        let before = grid.clone();
        let values = transform_column(&grid, 0, "value.trim().toUppercase()").unwrap();
        assert_eq!(
            values,
            vec![
                CellValue::string("ALICE"),
                CellValue::string("BOB"),
                CellValue::Null, // null propagates
            ]
        );
        // The grid itself is not modified.
        assert_eq!(grid, before);
    }

    // transform column fails fast with row context
    #[test]
    fn xform_col_fails_fast_with_row_context() {
        let grid = sample_grid();
        // Row 0's name is 6 chars; substring(10) fails on row 0.
        let err = transform_column(&grid, 0, "value.substring(10)").unwrap_err();
        match err {
            RefineError::Expression(msg) => assert!(msg.contains("row 0"), "{msg}"),
            other => panic!("expected Expression error, got {other:?}"),
        }
    }

    #[test]
    fn transform_column_rejects_bad_column() {
        let grid = sample_grid();
        assert!(matches!(
            transform_column(&grid, 99, "value").unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 3 }
        ));
    }

    #[test]
    fn syntax_errors_are_expression_errors() {
        assert!(matches!(
            eval_on("value.", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert!(matches!(
            eval_on("value.trim(", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    #[test]
    fn unknown_function_is_an_expression_error() {
        assert!(matches!(
            eval_on("nosuchfn(value)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    // wrong argument type is an expression error
    #[test]
    fn wrong_argument_type_is_an_expr_err() {
        assert!(matches!(
            eval_on("(42).trim()", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert!(matches!(
            eval_on("value.contains(42)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        // Null in a non-receiver position is a function-not-found error.
        assert!(matches!(
            eval_on("value.contains(cells[\"nope\"])", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    // out of range row and column are bounds errors
    #[test]
    fn out_of_range_row_and_col_are_bounds_errs() {
        let grid = sample_grid();
        assert!(matches!(
            eval("value", &grid, 99, 0).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 99, len: 3 }
        ));
        assert!(matches!(
            eval("value", &grid, 0, 99).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 3 }
        ));
    }

    #[test]
    fn array_results_cannot_be_stored_in_cells() {
        assert!(matches!(
            eval_on("\"a,b\".split(\",\")", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    #[test]
    fn arithmetic_and_comparison_on_numbers() {
        assert_eq!(eval_on("value + 1.0", 0, 1).unwrap(), CellValue::number(31.0));
        assert_eq!(eval_on("value * 2", 0, 1).unwrap(), CellValue::number(60.0));
        assert_eq!(
            eval_on("if(value >= 30, \"high\", \"low\")", 0, 1).unwrap(),
            CellValue::string("high")
        );
    }

    // ----- Sprint 4b: controls -------------------------------------

    #[test]
    fn with_binds_a_variable_for_the_body() {
        assert_eq!(eval_on("with(21, x, x * 2)", 0, 0).unwrap(), CellValue::number(42.0));
        // The bound variable can shadow outer variables.
        assert_eq!(
            eval_on("with(\"inner\", value, value)", 0, 0).unwrap(),
            CellValue::string("inner")
        );
        // The body sees the outer scope.
        assert_eq!(
            eval_on("with(cells[\"age\"], a, a + 1)", 0, 0).unwrap(),
            CellValue::number(31.0)
        );
        // Nested with.
        assert_eq!(
            eval_on("with(1, x, with(2, y, x + y))", 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        // Method call chained onto the parenthesized block result.
        assert_eq!(
            eval_on("with(\" x \", v, v).trim()", 0, 0).unwrap(),
            CellValue::string("x")
        );
        // Null propagates through the binding.
        assert_eq!(
            eval_on("with(cells[\"nope\"], v, isNull(v))", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
    }

    #[test]
    fn for_each_maps_over_arrays() {
        // GREL form; result is an array, so join it to store it.
        assert_eq!(
            eval_on("forEach(\"a, b ,c\".split(\",\"), v, v.trim()).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a|b|c")
        );
        // The body sees the outer scope. (rhai renders integral floats
        // with a trailing .0, like the JVM.)
        assert_eq!(
            eval_on("forEach([1, 2], v, v + cells[\"age\"]).join(\",\")", 0, 0).unwrap(),
            CellValue::string("31.0,32.0")
        );
        // Indexing into the result array.
        assert_eq!(
            eval_on("forEach([10, 20], v, v * 2)[1]", 0, 0).unwrap(),
            CellValue::number(40.0)
        );
        // Null array argument is an evaluation error.
        assert!(matches!(
            eval_on("forEach(cells[\"nope\"], v, v)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    #[test]
    fn for_each_index_exposes_the_index() {
        assert_eq!(
            eval_on("forEachIndex([\"a\", \"b\", \"c\"], i, v, v + i).join(\",\")", 0, 0).unwrap(),
            CellValue::string("a0,b1,c2")
        );
    }

    #[test]
    fn for_range_iterates_with_step() {
        assert_eq!(
            eval_on("forRange(0, 5, 1, v, v * 2).join(\",\")", 0, 0).unwrap(),
            CellValue::string("0,2,4,6,8")
        );
        assert_eq!(
            eval_on("forRange(1, 10, 3, v, v).join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,4,7")
        );
        // Exclusive end: from >= to yields an empty array.
        assert_eq!(
            eval_on("forRange(5, 0, 1, v, v).join(\",\")", 0, 0).unwrap(),
            CellValue::string("")
        );
        // Non-positive step is an evaluation error.
        assert!(matches!(
            eval_on("forRange(0, 5, 0, v, v)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert!(matches!(
            eval_on("forRange(0, 5, -1, v, v)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    #[test]
    fn malformed_controls_surface_as_errors() {
        // Wrong arity for with: left unrewritten, rhai reports it.
        assert!(matches!(
            eval_on("with(1, 2)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        // Non-identifier variable argument: left unrewritten.
        assert!(matches!(
            eval_on("with(1, 2, 3)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        // forEach over a non-array.
        assert!(matches!(
            eval_on("forEach(\"abc\", v, v)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    #[test]
    fn control_rewriter_unit_tests() {
        assert_eq!(
            rw_ctrl("with(value, v, v.trim())").unwrap(),
            "({ let v = (value); (v.trim()) })"
        );
        assert_eq!(
            rw_ctrl("forEach(value.split(\",\"), v, v.trim())").unwrap(),
            "(value.split(\",\")).map(|v| v.trim())"
        );
        assert_eq!(
            rw_ctrl("forEachIndex(a, i, v, v + i)").unwrap(),
            "(a).map(|v, i| v + i)"
        );
        assert_eq!(
            rw_ctrl("forRange(0, 10, 2, v, v * 2)").unwrap(),
            "grel_range(0, 10, 2).map(|v| v * 2)"
        );
        // Nesting: arguments are rewritten recursively.
        assert_eq!(
            rw_ctrl("with(x, a, forEach(y, b, b + a))").unwrap(),
            "({ let a = (x); ((y).map(|b| b + a)) })"
        );
        // Strings and longer identifiers are untouched.
        assert_eq!(
            rw_ctrl("\"with(a, b, c)\"").unwrap(),
            "\"with(a, b, c)\""
        );
        assert_eq!(rw_ctrl("notify(a)").unwrap(), "notify(a)");
        // Malformed calls are left unrewritten.
        assert_eq!(rw_ctrl("with(1, 2)").unwrap(), "with(1, 2)");
        assert_eq!(rw_ctrl("forEach(a, 1, b)").unwrap(), "forEach(a, 1, b)");
    }

    // ----- resource limits -------------------------------------------

    #[test]
    fn deeply_nested_controls_are_rejected() {
        // 70 nested ifs exceed MAX_CONTROL_DEPTH (64).
        let mut expr = "1".to_string();
        for _ in 0..70 {
            expr = format!("if(true, {expr}, 0)");
        }
        assert!(matches!(
            eval_on(&expr, 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        // Nesting within the limit still evaluates.
        let mut ok = "1".to_string();
        for _ in 0..10 {
            ok = format!("if(true, {ok}, 0)");
        }
        assert_eq!(eval_on(&ok, 0, 0).unwrap(), CellValue::number(1.0));
        // The rewriter itself reports the depth error.
        assert!(matches!(
            rw_ctrl(&expr).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    #[test]
    fn oversized_expressions_are_rejected() {
        // Over MAX_EXPR_CHARS (10_000) chars.
        let big = format!("\"{}\"", "a".repeat(MAX_EXPR_CHARS + 1));
        assert!(matches!(
            eval_on(&big, 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert!(matches!(
            rw_ctrl(&big).unwrap_err(),
            RefineError::Expression(_)
        ));
        // At the limit it still works.
        let at_limit = format!("\"{}\"", "a".repeat(MAX_EXPR_CHARS - 2));
        assert!(rw_ctrl(&at_limit).is_ok());
    }

    #[test]
    fn for_range_is_capped_before_allocation() {
        // A huge range is refused with a clear error instead of
        // allocating (and the error surfaces as Expression).
        assert!(matches!(
            eval_on("forRange(0, 1000000, 1, v, v).join(\",\")", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        // Extreme endpoints cannot overflow the count computation
        // (the span exceeds i64::MAX; it is computed in i128).
        assert!(matches!(
            eval_on(
                "forRange(-9000000000000000000, 9000000000000000000, 1, v, v)",
                0,
                0
            )
            .unwrap_err(),
            RefineError::Expression(_)
        ));
        // A range at the cap still works.
        assert_eq!(
            eval_on("forRange(0, 100000, 1, v, v).length()", 0, 0).unwrap(),
            CellValue::number(100_000.0)
        );
    }

    // runaway expressions hit the operation limit
    #[test]
    fn runaway_exprs_hit_the_op_limit() {
        // An infinite loop is stopped by the engine's operation cap
        // (rhai counts one operation per statement/expression) and
        // surfaces as an evaluation error.
        assert!(matches!(
            eval_on("let x = 0; while true { x += 1; }", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    // ----- clustering functions ----------------------------------------

    #[test]
    fn fingerprint_function_matches_the_keyer() {
        assert_eq!(
            eval_on("\"Cruise, Tom\".fingerprint()", 0, 0).unwrap(),
            CellValue::string("cruise tom")
        );
        assert_eq!(
            eval_on("\"Tom Cruise\".fingerprint()", 0, 0).unwrap(),
            CellValue::string("cruise tom")
        );
        // Function-call form and cell receiver.
        assert_eq!(
            eval_on("fingerprint(value)", 0, 0).unwrap(),
            CellValue::string("alice")
        );
        // Null and error receivers propagate.
        assert_eq!(
            eval_on("cells[\"nope\"].fingerprint()", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.fingerprint()", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    // ngram fingerprint function matches the keyer
    #[test]
    fn ngram_fingerprint_function_match_keyer() {
        assert_eq!(
            eval_on("\"Paris\".ngramFingerprint(2)", 0, 0).unwrap(),
            CellValue::string("arispari")
        );
        assert_eq!(
            eval_on("ngramFingerprint(\"banana\", 2)", 0, 0).unwrap(),
            CellValue::string("anbana")
        );
        // n is clamped to >= 1 (0 and negative count as 1).
        assert_eq!(
            eval_on("\"ab\".ngramFingerprint(0)", 0, 0).unwrap(),
            CellValue::string("ab")
        );
        // #6839 flow-through: a string shorter than n falls back to
        // the whole string as its own single gram (the cluster.rs
        // keyer fix; this function delegates to the same keyer), so
        // short strings no longer collide on an empty key.
        assert_eq!(
            eval_on("\"ab\".ngramFingerprint(3)", 0, 0).unwrap(),
            CellValue::string("ab")
        );
        assert_eq!(
            eval_on("cells[\"nope\"].ngramFingerprint(2)", 0, 0).unwrap(),
            CellValue::Null
        );
    }

    #[test]
    fn phonetic_function_maps_encoding_names() {
        assert_eq!(
            eval_on("\"Meier\".phonetic(\"cologne\")", 0, 0).unwrap(),
            CellValue::string("67")
        );
        assert_eq!(
            eval_on("\"Meyer\".phonetic(\"COLOGNE\")", 0, 0).unwrap(),
            CellValue::string("67")
        );
        assert_eq!(
            eval_on("\"AUERBACH\".phonetic(\"daitch-mokotoff\")", 0, 0).unwrap(),
            CellValue::string("097400")
        );
        // Function-call form.
        assert_eq!(
            eval_on("phonetic(\"schmidt\", \"cologne\")", 0, 0).unwrap(),
            CellValue::string("862")
        );
        // Unknown encoding names are evaluation errors.
        assert!(matches!(
            eval_on("\"x\".phonetic(\"soundex\")", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        // "beider-morse" is supported (Keyer::BeiderMorse).
        assert_eq!(
            eval_on("\"x\".phonetic(\"beider-morse\")", 0, 0).unwrap(),
            CellValue::string(crate::cluster::Keyer::BeiderMorse.key("x"))
        );
        // "metaphone3" is supported (Keyer::Metaphone3); the expectation
        // is computed from the keyer itself, mirroring the beider-morse
        // pin above.
        assert_eq!(
            eval_on("\"Meier\".phonetic(\"metaphone3\")", 0, 0).unwrap(),
            CellValue::string(crate::cluster::Keyer::Metaphone3.key("Meier"))
        );
        // Null and error receivers propagate.
        assert_eq!(
            eval_on("cells[\"nope\"].phonetic(\"cologne\")", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.phonetic(\"cologne\")", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    // levenshtein distance function returns the edit count
    #[test]
    fn levenshtein_distance_function_ret_edit() {
        // OpenRefine's documented example.
        assert_eq!(
            eval_on("levenshteinDistance(\"New York\", \"newyork\")", 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        assert_eq!(
            eval_on("\"kitten\".levenshteinDistance(\"sitting\")", 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        assert_eq!(
            eval_on("levenshteinDistance(\"abc\", \"abc\")", 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        // Null receiver propagates.
        assert_eq!(
            eval_on("cells[\"nope\"].levenshteinDistance(\"x\")", 0, 0).unwrap(),
            CellValue::Null
        );
    }

    // ----- Sprint 4b: dates ----------------------------------------

    /// Grid with a date cell and an error cell (row 0: date, error).
    fn date_grid() -> Grid {
        let cm = ColumnModel::new(vec!["d".to_string(), "e".to_string()]).unwrap();
        let rows = vec![Row::from_values(vec![
            CellValue::date("2026-12-20T15:48:18Z").unwrap(),
            CellValue::error("boom"),
        ])];
        Grid::with_rows(cm, rows).unwrap()
    }

    #[test]
    fn to_date_parses_the_documented_formats() {
        let g = sample_grid();
        // ISO-8601 UTC passes through unchanged.
        assert_eq!(
            eval("toDate(\"2026-12-20T15:48:18Z\")", &g, 0, 0).unwrap(),
            CellValue::date("2026-12-20T15:48:18Z").unwrap()
        );
        // Date-only becomes midnight UTC.
        assert_eq!(
            eval("toDate(\"2026-12-20\")", &g, 0, 0).unwrap(),
            CellValue::date("2026-12-20T00:00:00Z").unwrap()
        );
        // Month-first MM/DD/YYYY.
        assert_eq!(
            eval("toDate(\"12/20/2026\")", &g, 0, 0).unwrap(),
            CellValue::date("2026-12-20T00:00:00Z").unwrap()
        );
        // Method-call form.
        assert_eq!(
            eval("\"2026-12-20\".toDate()", &g, 0, 0).unwrap(),
            CellValue::date("2026-12-20T00:00:00Z").unwrap()
        );
        // The result keeps date type identity.
        assert_eq!(
            eval("type(toDate(\"2026-12-20\"))", &g, 0, 0).unwrap(),
            CellValue::string("date")
        );
        // Null receiver propagates.
        assert_eq!(
            eval("cells[\"nope\"].toDate()", &g, 0, 0).unwrap(),
            CellValue::Null
        );
        // Non-padded slash dates parse (fields are numbers, not
        // fixed-width text).
        assert_eq!(
            eval("toDate(\"1/2/2026\")", &g, 0, 0).unwrap(),
            CellValue::date("2026-01-02T00:00:00Z").unwrap()
        );
        // Surrounding whitespace is trimmed.
        assert_eq!(
            eval("toDate(\"  12/20/2026  \")", &g, 0, 0).unwrap(),
            CellValue::date("2026-12-20T00:00:00Z").unwrap()
        );
        // Leap-year edge cases (Gregorian 4/100/400 rule): 2024 and
        // 2000 (divisible by 400) have a February 29.
        assert_eq!(
            eval("toDate(\"02/29/2024\")", &g, 0, 0).unwrap(),
            CellValue::date("2024-02-29T00:00:00Z").unwrap()
        );
        assert_eq!(
            eval("toDate(\"02/29/2000\")", &g, 0, 0).unwrap(),
            CellValue::date("2000-02-29T00:00:00Z").unwrap()
        );
        // Two-digit years parse as literal years — this MATCHES
        // master: CalendarParser's ParserState.setYear assigns the
        // value literally (its CENTURY_OFFSET = 2000 constant is dead
        // code upstream), so there is no pivot on either side.
        assert_eq!(
            eval("toDate(\"12/20/26\")", &g, 0, 0).unwrap(),
            CellValue::date("0026-12-20T00:00:00Z").unwrap()
        );
        // Date values pass through toDate unchanged, matching master
        // ToDate.java's idempotent OffsetDateTime branch (further
        // arguments are ignored there too).
        let dg = date_grid();
        assert_eq!(
            eval("value.toDate()", &dg, 0, 0).unwrap(),
            CellValue::date("2026-12-20T15:48:18Z").unwrap()
        );
        assert_eq!(
            eval("toDate(value, false)", &dg, 0, 0).unwrap(),
            CellValue::date("2026-12-20T15:48:18Z").unwrap()
        );
    }

    // to date month position is pinned per call
    #[test]
    fn date_month_position_pinned_per_call() {
        let g = sample_grid();
        // Issue #3020 scenario: the month position must not switch
        // per cell. The 1-arg form is always month-first, so
        // "11/12/2020" parses as November 12 while "13/12/2020"
        // errors — never a silent day-first re-guess like
        // OpenRefine's CalendarParser fallback chain.
        assert_eq!(
            eval("toDate(\"11/12/2020\")", &g, 0, 0).unwrap(),
            CellValue::date("2020-11-12T00:00:00Z").unwrap()
        );
        assert!(eval("toDate(\"13/12/2020\")", &g, 0, 0).is_err());
        // The Boolean second argument pins the order (OpenRefine
        // ToDate.java's month_first flag): day-first parses both
        // cells consistently as December dates.
        assert_eq!(
            eval("toDate(\"11/12/2020\", false)", &g, 0, 0).unwrap(),
            CellValue::date("2020-12-11T00:00:00Z").unwrap()
        );
        assert_eq!(
            eval("toDate(\"13/12/2020\", false)", &g, 0, 0).unwrap(),
            CellValue::date("2020-12-13T00:00:00Z").unwrap()
        );
        // Month-first pinned explicitly behaves like the default.
        assert!(eval("toDate(\"13/12/2020\", true)", &g, 0, 0).is_err());
        assert_eq!(
            eval("toDate(\"11/12/2020\", true)", &g, 0, 0).unwrap(),
            CellValue::date("2020-11-12T00:00:00Z").unwrap()
        );
        // ISO forms are unambiguous and ignore the flag.
        assert_eq!(
            eval("toDate(\"2020-12-11\", false)", &g, 0, 0).unwrap(),
            CellValue::date("2020-12-11T00:00:00Z").unwrap()
        );
        // A pinned order never falls back to the other one.
        assert!(eval("toDate(\"12/20/2026\", false)", &g, 0, 0).is_err());
        // Null receiver with the flag still yields null.
        assert_eq!(
            eval("toDate(cells[\"nope\"], false)", &g, 0, 0).unwrap(),
            CellValue::Null
        );
    }

    #[test]
    fn to_date_rejects_invalid_input() {
        let g = sample_grid();
        for bad in [
            "\"hello\"",
            "\"2026-02-30\"",   // impossible day (validator)
            "\"2026-13-01\"",   // month 13
            "\"2026-00-10\"",   // month 0
            "\"2026-10-00\"",   // day 0
            "\"13/01/2026\"",   // month 13 in MM/DD/YYYY
            "\"00/10/2026\"",   // month 0 in MM/DD/YYYY
            "\"10/00/2026\"",   // day 0
            "\"10/32/2026\"",   // day 32
            "\"04/31/2026\"",   // April has 30 days
            "\"02/29/2023\"",   // February 29 in a non-leap year
            "\"02/29/1900\"",   // century year not divisible by 400
            "\"2026/12/20\"",   // wrong separator order
            "\"20-12-2026\"",   // DD-MM-YYYY is not accepted
        ] {
            let expr = format!("toDate({bad})");
            assert!(
                matches!(eval(&expr, &g, 0, 0).unwrap_err(), RefineError::Expression(_)),
                "expected Expression error for {expr}"
            );
        }
    }

    #[test]
    fn date_part_extracts_components() {
        let g = date_grid();
        assert_eq!(eval("value.datePart(\"year\")", &g, 0, 0).unwrap(), CellValue::number(2026.0));
        assert_eq!(eval("value.datePart(\"month\")", &g, 0, 0).unwrap(), CellValue::number(12.0));
        assert_eq!(eval("value.datePart(\"day\")", &g, 0, 0).unwrap(), CellValue::number(20.0));
        assert_eq!(eval("value.datePart(\"hour\")", &g, 0, 0).unwrap(), CellValue::number(15.0));
        assert_eq!(eval("value.datePart(\"minute\")", &g, 0, 0).unwrap(), CellValue::number(48.0));
        assert_eq!(eval("value.datePart(\"second\")", &g, 0, 0).unwrap(), CellValue::number(18.0));
        // Plural forms and function-call form.
        assert_eq!(eval("datePart(value, \"years\")", &g, 0, 0).unwrap(), CellValue::number(2026.0));
        // Works on toDate() results too.
        assert_eq!(
            eval("toDate(\"2026-12-20\").datePart(\"day\")", &g, 0, 0).unwrap(),
            CellValue::number(20.0)
        );
        // Unknown unit and null receiver.
        assert!(matches!(
            eval("value.datePart(\"fortnight\")", &g, 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        let g2 = sample_grid();
        assert_eq!(
            eval("cells[\"nope\"].datePart(\"year\")", &g2, 0, 0).unwrap(),
            CellValue::Null
        );
    }

    #[test]
    fn dates_render_as_iso_strings() {
        let g = date_grid();
        // toString (method and function form).
        assert_eq!(
            eval("value.toString()", &g, 0, 0).unwrap(),
            CellValue::string("2026-12-20T15:48:18Z")
        );
        assert_eq!(
            eval("toString(value)", &g, 0, 0).unwrap(),
            CellValue::string("2026-12-20T15:48:18Z")
        );
        // String concatenation with dates, both directions.
        assert_eq!(
            eval("\"date: \" + value", &g, 0, 0).unwrap(),
            CellValue::string("date: 2026-12-20T15:48:18Z")
        );
        assert_eq!(
            eval("value + \"!\"", &g, 0, 0).unwrap(),
            CellValue::string("2026-12-20T15:48:18Z!")
        );
        // toString on other types. Null renders as the string "null",
        // matching OpenRefine's ToString (OpenRefine issue #1635).
        let g2 = sample_grid();
        assert_eq!(
            eval("toString(())", &g2, 0, 0).unwrap(),
            CellValue::string("null")
        );
        assert_eq!(
            eval("toString(value)", &g2, 0, 1).unwrap(),
            CellValue::string("30.0")
        );
    }

    // ----- Sprint 4b: arrays ---------------------------------------

    #[test]
    fn sort_orders_by_type_aware_total_order() {
        // Numbers numerically.
        assert_eq!(
            eval_on("[3, 1, 2].sort().join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,2,3")
        );
        assert_eq!(
            eval_on("[10, 9, 100].sort().join(\",\")", 0, 0).unwrap(),
            CellValue::string("9,10,100")
        );
        // Strings lexically; function-call form.
        assert_eq!(
            eval_on("sort([\"b\", \"a\", \"c\"]).join(\"\")", 0, 0).unwrap(),
            CellValue::string("abc")
        );
        // Mixed types: numbers before strings (documented total order).
        assert_eq!(
            eval_on("[\"a\", 2.5, 1].sort().join(\"-\")", 0, 0).unwrap(),
            CellValue::string("1-2.5-a")
        );
        // Nulls sort last and render as empty text.
        assert_eq!(
            eval_on("[2, cells[\"nope\"], 1].sort().join(\"-\")", 0, 0).unwrap(),
            CellValue::string("1-2-")
        );
        // Null receiver propagates; returns a new array (input unchanged).
        assert_eq!(eval_on("cells[\"nope\"].sort()", 0, 0).unwrap(), CellValue::Null);
    }

    #[test]
    fn reverse_reverses_arrays() {
        assert_eq!(
            eval_on("[1, 2, 3].reverse().join(\",\")", 0, 0).unwrap(),
            CellValue::string("3,2,1")
        );
        assert_eq!(eval_on("cells[\"nope\"].reverse()", 0, 0).unwrap(), CellValue::Null);
    }

    // uniques dedupes keeping first occurrence order
    #[test]
    fn uniques_dedupes_keeping_first_occurrence() {
        assert_eq!(
            eval_on("[1, 2, 1, 3, 2].uniques().join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,2,3")
        );
        // Case-sensitive for strings.
        assert_eq!(
            eval_on("[\"a\", \"A\", \"a\"].uniques().join(\",\")", 0, 0).unwrap(),
            CellValue::string("a,A")
        );
        // INT and FLOAT are distinct dedup keys (documented).
        assert_eq!(
            eval_on("[1, 1.0].uniques().length()", 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        assert_eq!(eval_on("cells[\"nope\"].uniques()", 0, 0).unwrap(), CellValue::Null);
    }

    #[test]
    fn get_reads_array_indices_and_map_keys() {
        assert_eq!(eval_on("[\"a\", \"b\"].get(1)", 0, 0).unwrap(), CellValue::string("b"));
        // Out of range and negative indices yield null.
        assert_eq!(eval_on("[\"a\"].get(5)", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(eval_on("[\"a\"].get(-1)", 0, 0).unwrap(), CellValue::Null);
        // Map form over the cells variable.
        assert_eq!(
            eval_on("cells.get(\"name\")", 0, 0).unwrap(),
            CellValue::string(" Alice")
        );
        assert_eq!(eval_on("cells.get(\"nope\")", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(eval_on("cells[\"nope\"].get(0)", 0, 0).unwrap(), CellValue::Null);
    }

    #[test]
    fn slice_takes_sub_arrays() {
        assert_eq!(
            eval_on("[\"a\", \"b\", \"c\", \"d\"].slice(1, 3).join(\",\")", 0, 0).unwrap(),
            CellValue::string("b,c")
        );
        assert_eq!(
            eval_on("[\"a\", \"b\", \"c\", \"d\"].slice(2).join(\",\")", 0, 0).unwrap(),
            CellValue::string("c,d")
        );
        // Negative indices count from the end.
        assert_eq!(
            eval_on("[\"a\", \"b\", \"c\", \"d\"].slice(0, -1).join(\",\")", 0, 0).unwrap(),
            CellValue::string("a,b,c")
        );
        // Out of range is an evaluation error; null receiver propagates.
        assert!(matches!(
            eval_on("[1, 2].slice(5)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert_eq!(eval_on("cells[\"nope\"].slice(0)", 0, 0).unwrap(), CellValue::Null);
    }

    // ----- Sprint 4b: math ------------------------------------------

    #[test]
    fn mod_supports_int_float_and_method_forms() {
        assert_eq!(eval_on("mod(7, 3)", 0, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("7.mod(3)", 0, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("mod(7.5, 2)", 0, 0).unwrap(), CellValue::number(1.5));
        assert_eq!(eval_on("mod(7, 2.0)", 0, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("mod(7.5, 2.0)", 0, 0).unwrap(), CellValue::number(1.5));
        // Method form on a cell value.
        assert_eq!(eval_on("value.mod(7)", 0, 1).unwrap(), CellValue::number(2.0));
        // Zero divisor is an evaluation error.
        assert!(matches!(
            eval_on("mod(7, 0)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert!(matches!(
            eval_on("mod(7.5, 0.0)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    #[test]
    fn operators_work_with_the_float_mapping() {
        // FLOAT op INT and INT op FLOAT both promote.
        assert_eq!(eval_on("value + 1", 0, 1).unwrap(), CellValue::number(31.0));
        assert_eq!(eval_on("value - 1", 0, 1).unwrap(), CellValue::number(29.0));
        assert_eq!(eval_on("value * 2", 0, 1).unwrap(), CellValue::number(60.0));
        assert_eq!(eval_on("value / 2", 0, 1).unwrap(), CellValue::number(15.0));
        assert_eq!(eval_on("1 + value", 0, 1).unwrap(), CellValue::number(31.0));
        // INT results convert back to Number.
        assert_eq!(eval_on("rowIndex + 1", 1, 0).unwrap(), CellValue::number(2.0));
        assert_eq!(eval_on("rowIndex * 2", 1, 0).unwrap(), CellValue::number(2.0));
        // Comparisons yield booleans.
        assert_eq!(eval_on("value > 10", 0, 1).unwrap(), CellValue::Boolean(true));
        assert_eq!(eval_on("value == 30.0", 0, 1).unwrap(), CellValue::Boolean(true));
        // Native string <-> number concatenation (GREL semantics).
        assert_eq!(
            eval_on("\"n=\" + value", 0, 1).unwrap(),
            CellValue::string("n=30.0")
        );
        assert_eq!(
            eval_on("value + \"!\"", 0, 0).unwrap(),
            CellValue::string(" Alice!")
        );
        // Arithmetic on null is an evaluation error (native operators).
        assert!(matches!(
            eval_on("value + 1", 2, 1).unwrap_err(),
            RefineError::Expression(_)
        ));
    }

    #[test]
    fn transform_column_with_new_functions() {
        let grid = sample_grid();
        // toDate over a column of date-only strings.
        let cm = ColumnModel::new(vec!["d".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("2026-01-15")]),
            Row::from_values(vec![CellValue::string("02/20/2026")]),
        ];
        let date_strings = Grid::with_rows(cm, rows).unwrap();
        let values = transform_column(&date_strings, 0, "toDate(value)").unwrap();
        assert_eq!(
            values,
            vec![
                CellValue::date("2026-01-15T00:00:00Z").unwrap(),
                CellValue::date("2026-02-20T00:00:00Z").unwrap(),
            ]
        );
        // forRange + join over rows.
        let values = transform_column(&grid, 1, "forRange(0, rowIndex + 1, 1, v, v).join(\",\")").unwrap();
        assert_eq!(
            values,
            vec![
                CellValue::string("0"),
                CellValue::string("0,1"),
                CellValue::string("0,1,2"),
            ]
        );
    }

    // ----- on-error policies ------------------------------------------

    // transform on error fail fast is the default
    #[test]
    fn xform_on_err_fail_fast_is_the_dfl() {
        let grid = sample_grid();
        // Row 0's name is 6 chars, so substring(10) fails on row 0.
        let err = transform_column_with_options(
            &grid,
            0,
            "value.substring(10)",
            &TransformOptions::default(),
        )
        .unwrap_err();
        match &err {
            RefineError::Expression(msg) => assert!(msg.contains("row 0"), "{msg}"),
            other => panic!("expected Expression error, got {other:?}"),
        }
        // The default options reproduce transform_column exactly.
        let direct = transform_column(&grid, 0, "value.substring(10)").unwrap_err();
        assert_eq!(direct, err);
        // An explicit FailFast policy behaves the same.
        let explicit = transform_column_with_options(
            &grid,
            0,
            "value.substring(10)",
            &TransformOptions { on_error: OnError::FailFast },
        )
        .unwrap_err();
        assert_eq!(explicit, err);
    }

    #[test]
    fn transform_on_error_keep_original() {
        let grid = sample_grid();
        let options = TransformOptions { on_error: OnError::KeepOriginal };
        let values =
            transform_column_with_options(&grid, 0, "value.substring(10)", &options).unwrap();
        assert_eq!(
            values,
            vec![
                CellValue::string(" Alice"), // row 0 failed -> original kept
                CellValue::string("Bob"),    // row 1 failed -> original kept
                CellValue::Null,             // row 2: null propagates, no error
            ]
        );
    }

    #[test]
    fn transform_on_error_store_error() {
        let grid = sample_grid();
        let options = TransformOptions { on_error: OnError::StoreError };
        let values =
            transform_column_with_options(&grid, 0, "value.substring(10)", &options).unwrap();
        assert_eq!(values.len(), 3);
        // The stored message is the raw error, without a row prefix.
        assert!(matches!(&values[0], CellValue::Error(m) if m.contains("out of range") && !m.contains("row 0")));
        assert!(matches!(&values[1], CellValue::Error(m) if m.contains("out of range")));
        assert_eq!(values[2], CellValue::Null);
    }

    #[test]
    fn transform_on_error_store_blank() {
        let grid = sample_grid();
        let options = TransformOptions { on_error: OnError::StoreBlank };
        let values =
            transform_column_with_options(&grid, 0, "value.substring(10)", &options).unwrap();
        assert_eq!(values, vec![CellValue::Null, CellValue::Null, CellValue::Null]);
    }

    // transform on error policies only affect failing rows
    #[test]
    fn xform_err_policies_affect_failing_rows() {
        // Rows 0 and 2 parse as dates, row 1 does not.
        let cm = ColumnModel::new(vec!["d".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("2026-01-15")]),
            Row::from_values(vec![CellValue::string("not a date")]),
            Row::from_values(vec![CellValue::string("02/20/2026")]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();
        let options = TransformOptions { on_error: OnError::KeepOriginal };
        let values = transform_column_with_options(&grid, 0, "toDate(value)", &options).unwrap();
        assert_eq!(
            values,
            vec![
                CellValue::date("2026-01-15T00:00:00Z").unwrap(),
                CellValue::string("not a date"),
                CellValue::date("2026-02-20T00:00:00Z").unwrap(),
            ]
        );
    }

    // transform on error applies to unstorable results
    #[test]
    fn xform_err_applies_unstorable_results() {
        let grid = sample_grid();
        // split returns an array, which cannot be stored in a cell.
        let options = TransformOptions { on_error: OnError::StoreBlank };
        let values =
            transform_column_with_options(&grid, 0, "value.split(\" \")", &options).unwrap();
        assert_eq!(values, vec![CellValue::Null, CellValue::Null, CellValue::Null]);
        // Fail fast keeps the historical bare message (no row prefix)
        // for results that cannot be stored in a cell.
        let err = transform_column_with_options(
            &grid,
            0,
            "value.split(\" \")",
            &TransformOptions::default(),
        )
        .unwrap_err();
        match err {
            RefineError::Expression(msg) => assert!(!msg.contains("row 0"), "{msg}"),
            other => panic!("expected Expression error, got {other:?}"),
        }
    }

    // ----- expanded function library -----------------------------------

    /// Asserts the expression evaluates to a number approximately
    /// equal to `expected` (for transcendental functions whose last
    /// ulp is not guaranteed).
    fn eval_approx(expr: &str, expected: f64) {
        match eval_on(expr, 0, 0).unwrap() {
            CellValue::Number(n) => {
                assert!((n - expected).abs() < 1e-9, "expected {expected}, got {n}")
            }
            other => panic!("expected a number for {expr}, got {other:?}"),
        }
    }

    #[test]
    fn chomp_removes_a_trailing_separator() {
        // OpenRefine's documented examples.
        assert_eq!(
            eval_on("\"barely\".chomp(\"ly\")", 0, 0).unwrap(),
            CellValue::string("bare")
        );
        assert_eq!(
            eval_on("\"bare\".chomp(\"ly\")", 0, 0).unwrap(),
            CellValue::string("bare")
        );
        // removeEnd semantics (Chomp.java uses StringUtils.removeEnd):
        // a separator that is not a suffix leaves the string unchanged.
        assert_eq!(
            eval_on("\"barely\".chomp(\"rly\")", 0, 0).unwrap(),
            CellValue::string("barely")
        );
        // Null and error receivers propagate.
        assert_eq!(
            eval_on("cells[\"nope\"].chomp(\"x\")", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.chomp(\"x\")", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    // last index of returns char index of last occurrence
    #[test]
    fn last_idx_ret_char_idx_last_occurrence() {
        // OpenRefine's documented example.
        assert_eq!(
            eval_on("\"parallel\".lastIndexOf(\"a\")", 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        assert_eq!(
            eval_on("\"parallel\".lastIndexOf(\"z\")", 0, 0).unwrap(),
            CellValue::number(-1.0)
        );
        // Char index, not byte index: é is one char but two bytes.
        assert_eq!(
            eval_on("\"héllo héllo\".lastIndexOf(\"l\")", 0, 0).unwrap(),
            CellValue::number(9.0)
        );
        // An empty needle matches at the end (Java semantics).
        assert_eq!(
            eval_on("\"abc\".lastIndexOf(\"\")", 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        assert_eq!(
            eval_on("cells[\"nope\"].lastIndexOf(\"x\")", 0, 0).unwrap(),
            CellValue::Null
        );
    }

    // replace chars translates character by character
    #[test]
    fn repl_chars_translates_ch_by_ch() {
        // OpenRefine's documented example.
        assert_eq!(
            eval_on(
                "\"Téxt thát was optícálly recógnízéd\".replaceChars(\"áéíóú\", \"aeiou\")",
                0,
                0
            )
            .unwrap(),
            CellValue::string("Text that was optically recognized")
        );
        // A find character beyond the end of replace is deleted
        // (commons-lang semantics).
        assert_eq!(
            eval_on("\"hello\".replaceChars(\"ho\", \"H\")", 0, 0).unwrap(),
            CellValue::string("Hell")
        );
        // An empty find leaves the string unchanged.
        assert_eq!(
            eval_on("\"abc\".replaceChars(\"\", \"x\")", 0, 0).unwrap(),
            CellValue::string("abc")
        );
        assert_eq!(
            eval_on("cells[\"nope\"].replaceChars(\"a\", \"b\")", 0, 0).unwrap(),
            CellValue::Null
        );
    }

    #[test]
    fn diff_returns_the_differing_remainder() {
        // OpenRefine's documented example.
        assert_eq!(
            eval_on("\"cacti\".diff(\"cactus\")", 0, 0).unwrap(),
            CellValue::string("us")
        );
        assert_eq!(
            eval_on("\"cactus\".diff(\"cacti\")", 0, 0).unwrap(),
            CellValue::string("i")
        );
        assert_eq!(
            eval_on("\"abc\".diff(\"abc\")", 0, 0).unwrap(),
            CellValue::string("")
        );
        assert_eq!(
            eval_on("\"ab\".diff(\"abc\")", 0, 0).unwrap(),
            CellValue::string("c")
        );
        // A s2 that is a prefix of s1 yields "".
        assert_eq!(
            eval_on("\"abc\".diff(\"ab\")", 0, 0).unwrap(),
            CellValue::string("")
        );
        // Multibyte characters compare as chars.
        assert_eq!(
            eval_on("\"héllo\".diff(\"héllo world\")", 0, 0).unwrap(),
            CellValue::string(" world")
        );
        assert_eq!(
            eval_on("cells[\"nope\"].diff(\"x\")", 0, 0).unwrap(),
            CellValue::Null
        );
    }

    // diff date form matches java chrono unit semantics
    #[test]
    fn diff_date_form_match_java_chrono_unit() {
        let d = |s: &str| format!("toDate(\"{s}\")");
        // diff(d1, d2, unit) = d1 MINUS d2 (ChronoUnit.between(d2, d1)).
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"seconds\")", d("2026-12-20T15:48:18Z"), d("2026-12-20T15:48:00Z")), 0, 0).unwrap(),
            CellValue::number(18.0)
        );
        // Negative differences.
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"seconds\")", d("2026-12-20T15:48:00Z"), d("2026-12-20T15:48:18Z")), 0, 0).unwrap(),
            CellValue::number(-18.0)
        );
        // Time-based units truncate the instant difference toward
        // zero: -30 minutes is 0 hours, not -1.
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"hours\")", d("2026-12-20T00:30:00Z"), d("2026-12-20T01:00:00Z")), 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"minutes\")", d("2026-12-20T00:30:00Z"), d("2026-12-20T01:00:00Z")), 0, 0).unwrap(),
            CellValue::number(-30.0)
        );
        // Cross-day instant difference.
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"hours\")", d("2020-01-02T01:00:00Z"), d("2020-01-01T23:00:00Z")), 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        // DAYS is date-based in java.time: the time of day is
        // ignored, so a 2-hour instant difference across midnight is
        // 1 day.
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"days\")", d("2020-01-02T01:00:00Z"), d("2020-01-01T23:00:00Z")), 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"days\")", d("2026-12-20T15:48:18Z"), d("2026-12-19T15:48:18Z")), 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        // Weeks truncate toward zero.
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"weeks\")", d("2026-12-20T00:00:00Z"), d("2026-12-06T00:00:00Z")), 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"weeks\")", d("2026-12-16T00:00:00Z"), d("2026-12-06T00:00:00Z")), 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"weeks\")", d("2026-12-06T00:00:00Z"), d("2026-12-16T00:00:00Z")), 0, 0).unwrap(),
            CellValue::number(-1.0)
        );
        // Months use the JDK packed-month formula: Jan 31 -> Feb 29
        // (leap year) is 0 complete months, Jan 31 -> Mar 1 is 1.
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"months\")", d("2020-02-29T00:00:00Z"), d("2020-01-31T00:00:00Z")), 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"months\")", d("2020-03-01T00:00:00Z"), d("2020-01-31T00:00:00Z")), 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"months\")", d("2020-01-31T00:00:00Z"), d("2020-03-01T00:00:00Z")), 0, 0).unwrap(),
            CellValue::number(-1.0)
        );
        // Years = months / 12, truncating toward zero.
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"years\")", d("2026-12-20T00:00:00Z"), d("2020-12-20T00:00:00Z")), 0, 0).unwrap(),
            CellValue::number(6.0)
        );
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"years\")", d("2026-01-01T00:00:00Z"), d("2020-12-31T00:00:00Z")), 0, 0).unwrap(),
            CellValue::number(5.0)
        );
        // Milliseconds and nanos (second-precision dates: exact
        // multiples).
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"milliseconds\")", d("2026-12-20T15:48:18Z"), d("2026-12-20T15:48:00Z")), 0, 0).unwrap(),
            CellValue::number(18_000.0)
        );
        // The unit is lowercased by OpenRefine itself.
        assert_eq!(
            eval_on(&format!("diff({}, {}, \"DAYS\")", d("2026-12-20T00:00:00Z"), d("2026-12-19T00:00:00Z")), 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        // Singular and unknown units are errors, as in OpenRefine.
        assert!(eval_on(&format!("diff({}, {}, \"day\")", d("2026-12-20T00:00:00Z"), d("2026-12-19T00:00:00Z")), 0, 0).is_err());
        assert!(eval_on(&format!("diff({}, {}, \"fortnights\")", d("2026-12-20T00:00:00Z"), d("2026-12-19T00:00:00Z")), 0, 0).is_err());
        // Java long overflow (nanos across millennia) is an error.
        assert!(eval_on(&format!("diff({}, {}, \"nanos\")", d("9999-12-31T23:59:59Z"), d("0001-01-01T00:00:00Z")), 0, 0).is_err());
        // Two-argument date diff is not a thing in OpenRefine either
        // (EvalError there, function-not-found here).
        assert!(eval_on(&format!("diff({}, {})", d("2026-12-20T00:00:00Z"), d("2026-12-19T00:00:00Z")), 0, 0).is_err());
        // Null receiver propagates null (OpenRefine errors — see the
        // module docs' deviations list).
        assert_eq!(
            eval_on(&format!("cells[\"nope\"].diff({}, \"days\")", d("2026-12-20T00:00:00Z")), 0, 0).unwrap(),
            CellValue::Null
        );
    }

    #[test]
    fn ngram_matches_java_word_ngrams() {
        // Word n-grams over whitespace tokens (NGram.java).
        assert_eq!(
            eval_on("\"a b c d\".ngram(2).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a b|b c|c d")
        );
        assert_eq!(
            eval_on("\"a b c\".ngram(1).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a|b|c")
        );
        // Repeated whitespace collapses (StringUtils.split removes
        // empty tokens).
        assert_eq!(
            eval_on("\"a  b\".ngram(1).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a|b")
        );
        // n >= the token count returns the ORIGINAL string as a
        // single-element array (NGram.java quirk).
        assert_eq!(
            eval_on("\"a b\".ngram(2).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a b")
        );
        assert_eq!(
            eval_on("\"a b\".ngram(5).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a b")
        );
        // n = 0 yields token-count+1 empty strings (ported quirk).
        assert_eq!(
            eval_on("\"a b\".ngram(0).length()", 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        // Empty input: no tokens, so any n >= 0 returns [""].
        assert_eq!(
            eval_on("\"\".ngram(2).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("")
        );
        // Negative n is an error (Java: NegativeArraySizeException).
        assert!(eval_on("\"a b\".ngram(-1)", 0, 0).is_err());
        // FLOAT n goes through Java's intValue() conversion.
        assert_eq!(
            eval_on("\"a b c\".ngram(2.0).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a b|b c")
        );
        // Null receiver propagates null (Java NPEs — documented
        // deviation).
        assert_eq!(eval_on("cells[\"nope\"].ngram(2)", 0, 0).unwrap(), CellValue::Null);
    }

    #[test]
    fn boolean_functions_match_java() {
        // not (Not.java).
        assert_eq!(eval_on("not(true)", 0, 0).unwrap(), CellValue::Boolean(false));
        assert_eq!(eval_on("not(false)", 0, 0).unwrap(), CellValue::Boolean(true));
        // and/or (And.java / Or.java): first two args must be
        // booleans.
        assert_eq!(eval_on("and(true, true)", 0, 0).unwrap(), CellValue::Boolean(true));
        assert_eq!(eval_on("and(true, false)", 0, 0).unwrap(), CellValue::Boolean(false));
        assert_eq!(eval_on("or(false, false)", 0, 0).unwrap(), CellValue::Boolean(false));
        assert_eq!(eval_on("or(false, true)", 0, 0).unwrap(), CellValue::Boolean(true));
        assert!(eval_on("and(1, true)", 0, 0).is_err());
        // or(true, 1) short-circuits per OpenRefine issue #2121: a
        // true first condition decides true without evaluating (or
        // type-checking) the second side — master errors here because
        // its Or is eager. (DEVIATION from master, per the issue.)
        assert_eq!(
            eval_on("or(true, 1)", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Further args are coerced with Not.objectToBoolean:
        // parseBoolean(toString), true only for "true".
        assert_eq!(
            eval_on("and(true, true, \"true\")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // The OpenRefine quirk: a number coerces to false.
        assert_eq!(
            eval_on("and(true, true, 1)", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("or(false, false, \"TRUE\")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // null coerces to false (objectToBoolean(null) = false).
        assert_eq!(
            eval_on("and(true, true, cells[\"nope\"])", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // xor uses only its first two arguments (Xor.java quirk).
        assert_eq!(eval_on("xor(true, false)", 0, 0).unwrap(), CellValue::Boolean(true));
        assert_eq!(eval_on("xor(true, true)", 0, 0).unwrap(), CellValue::Boolean(false));
        assert_eq!(
            eval_on("xor(true, false, 99)", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Arities above three now work in function position: the
        // short-circuit rewriter accepts any arity >= 2, matching
        // OpenRefine's variadic And/Or (closing the documented
        // deviation there; method-position calls still cap at the
        // registered three).
        assert_eq!(
            eval_on("and(true, true, true, true)", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Null receiver propagates null (Java EvalErrors — documented
        // deviation).
        assert_eq!(eval_on("cells[\"nope\"].not()", 0, 0).unwrap(), CellValue::Null);
    }

    // and or short circuit per issues 1145 2121
    #[test]
    fn or_short_circuit_per_issues_1145_2121() {
        let g = sample_grid();
        // DEVIATION from master (issues #1145/#2121): master's And/Or
        // are eager, so the failing side is always evaluated; here the
        // outcome-deciding side is not.
        // and(false, error) is false without evaluating the error side.
        assert_eq!(
            eval("and(false, 1 / 0 > 2)", &g, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // or(true, error) is true without evaluating the error side.
        assert_eq!(
            eval("or(true, 1 / 0 > 2)", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // The non-deciding side still evaluates: and(true, error) and
        // or(false, error) surface the error, as before.
        assert!(eval("and(true, 1 / 0 > 2)", &g, 0, 0).is_err());
        assert!(eval("or(false, 1 / 0 > 2)", &g, 0, 0).is_err());
        // Short-circuit applies at any arity >= 2.
        assert_eq!(
            eval("and(false, 1 / 0, 1 / 0)", &g, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval("or(false, false, false, true)", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Null first argument still propagates null (engine-wide
        // convention); the null literal is rewritten to rhai's ().
        assert_eq!(eval("and(null, true)", &g, 0, 0).unwrap(), CellValue::Null);
        assert_eq!(eval("or(null, false)", &g, 0, 0).unwrap(), CellValue::Null);
        assert_eq!(eval("null", &g, 0, 0).unwrap(), CellValue::Null);
        // A null SECOND argument is still an error (strict boolean,
        // like master's EvalError).
        assert!(eval("and(true, null)", &g, 0, 0).is_err());
        // A non-boolean first argument is still an error.
        assert!(eval("and(1, true)", &g, 0, 0).is_err());
        // An error VALUE in the first argument propagates, like the
        // registered GrelError overloads (date_grid's (0,1) cell is an
        // error cell).
        let dg = date_grid();
        assert_eq!(
            eval("and(value, true)", &dg, 0, 1).unwrap(),
            CellValue::error("boom")
        );
        assert_eq!(
            eval("or(value, false)", &dg, 0, 1).unwrap(),
            CellValue::error("boom")
        );
        // Method-position calls stay eager (rewriter limitation,
        // documented): the failing side is evaluated.
        assert!(eval("(false).and(1 / 0 > 2)", &g, 0, 0).is_err());
        // Rewriter output shape (function position rewrites, method
        // position and property access do not).
        assert_eq!(
            rw_ctrl("and(a, b)").unwrap(),
            "({ let __grel_and0 = (a); if grel_is_null(__grel_and0) { () } else if grel_is_error(__grel_and0) { __grel_and0 } else if !grel_strict_bool(__grel_and0) { false } else { let __grel_and1 = (b); if !grel_strict_bool(__grel_and1) { false } else { true } } })"
        );
        assert_eq!(rw_ctrl("x.and(y)").unwrap(), "x.and(y)");
        assert_eq!(rw_ctrl("null").unwrap(), "()");
        assert_eq!(rw_ctrl("a.null").unwrap(), "a.null");
    }

    #[test]
    fn reduce_fold_control_issue_7565() {
        let g = sample_grid();
        // BEYOND-PARITY addition per OpenRefine issue #7565 (master has
        // no reduce): fold an array with a user expression. Semantics
        // designed here (see the emit_control arm): init evaluated
        // once, per-element expression assigned back to the accumulator.
        // The issue's example returns 6.
        assert_eq!(
            eval("reduce([1, 2, 3], v, acc, 0, v + acc)", &g, 0, 0).unwrap(),
            CellValue::number(6.0)
        );
        // Empty array -> the initial value (fold identity).
        assert_eq!(
            eval("reduce([], v, acc, 42, v + acc)", &g, 0, 0).unwrap(),
            CellValue::number(42.0)
        );
        // String accumulation.
        assert_eq!(
            eval(
                "reduce([\"a\", \"b\", \"c\"], v, acc, \"\", acc + v)",
                &g,
                0,
                0
            )
            .unwrap(),
            CellValue::string("abc")
        );
        // Left-fold order (subtraction is not commutative):
        // ((0 - 1) - 2) - 3 = -6.
        assert_eq!(
            eval("reduce([1, 2, 3], v, acc, 0, acc - v)", &g, 0, 0).unwrap(),
            CellValue::number(-6.0)
        );
        // The accumulator expression can reference outer bindings.
        assert_eq!(
            eval(
                "with(10, base, reduce([1, 2], v, acc, base, acc + v))",
                &g,
                0,
                0
            )
            .unwrap(),
            CellValue::number(13.0)
        );
        // Null array -> null (engine-wide convention); an error value
        // propagates (date_grid's (0,1) cell).
        assert_eq!(
            eval("reduce(cells[\"nope\"], v, acc, 0, v + acc)", &g, 0, 0).unwrap(),
            CellValue::Null
        );
        let dg = date_grid();
        assert_eq!(
            eval("reduce(value, v, acc, 0, v + acc)", &dg, 0, 1).unwrap(),
            CellValue::error("boom")
        );
        // A non-array first argument is an evaluation error (rhai's
        // for-in would otherwise silently iterate strings).
        assert!(eval("reduce(42, v, acc, 0, v + acc)", &g, 0, 0).is_err());
        assert!(eval("reduce(\"abc\", v, acc, \"\", acc + v)", &g, 0, 0).is_err());
        // An error inside the accumulator expression propagates.
        assert!(eval("reduce([1, 2], v, acc, 0, acc + (1 / 0))", &g, 0, 0).is_err());
        // Wrong arity / non-identifier variable names are left
        // unrewritten and surface as rhai errors.
        assert!(eval("reduce([1, 2], v, acc, 0)", &g, 0, 0).is_err());
        assert!(eval("reduce([1, 2], 1, acc, 0, v + acc)", &g, 0, 0).is_err());
        // Rewriter output shape (function position rewrites; method
        // position does not).
        assert_eq!(
            rw_ctrl("reduce(a, v, acc, 0, v + acc)").unwrap(),
            "({ let __grel_reduce_arr = (a); if grel_is_null(__grel_reduce_arr) { () } else if grel_is_error(__grel_reduce_arr) { __grel_reduce_arr } else { let acc = (0); for v in grel_expect_array(__grel_reduce_arr) { acc = (v + acc); } acc } })"
        );
        assert_eq!(
            rw_ctrl("x.reduce(v, acc, 0, e)").unwrap(),
            "x.reduce(v, acc, 0, e)"
        );
    }

    // scientific notation number literals issue 6384
    #[test]
    fn scientific_notation_num_literals_issue() {
        // OpenRefine issue #6384 (open upstream): master's Scanner has
        // no exponent support. BEYOND-PARITY support here comes free
        // from rhai's native float literals (tokenizer accepts e/E
        // with an optional sign and digits), because the rewriter's
        // number scan (digits+dots) followed by its identifier scan
        // (e/E + digits) reassembles exponent literals VERBATIM —
        // verified by the rw_ctrl assertions below. These
        // tests pin the behavior; all expectations use exactly
        // representable binary values to avoid float-rounding flakes.
        assert_eq!(eval_on("1e5", 0, 0).unwrap(), CellValue::number(100000.0));
        assert_eq!(eval_on("1.5e-3", 0, 0).unwrap(), CellValue::number(0.0015));
        assert_eq!(eval_on("1E5", 0, 0).unwrap(), CellValue::number(100000.0));
        assert_eq!(eval_on("1e+5", 0, 0).unwrap(), CellValue::number(100000.0));
        assert_eq!(eval_on("-2.5e2", 0, 0).unwrap(), CellValue::number(-250.0));
        // Arithmetic and comparison with exponent literals; division
        // after an exponent literal still lexes as division (the
        // identifier scan leaves regex_possible false).
        assert_eq!(eval_on("1e5 + 1", 0, 0).unwrap(), CellValue::number(100001.0));
        assert_eq!(eval_on("1e5 / 2", 0, 0).unwrap(), CellValue::number(50000.0));
        assert_eq!(eval_on("2 * 1e3", 0, 0).unwrap(), CellValue::number(2000.0));
        assert_eq!(eval_on("1.5e1 * 2e1", 0, 0).unwrap(), CellValue::number(300.0));
        assert_eq!(eval_on("1e5 == 100000", 0, 0).unwrap(), CellValue::Boolean(true));
        assert_eq!(eval_on("1e-3 < 0.01", 0, 0).unwrap(), CellValue::Boolean(true));
        // Inside control arguments.
        assert_eq!(
            eval_on("with(1e5, v, v > 1000)", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("forEach([1e2, 2e2], v, v / 1e2).join(\",\")", 0, 0).unwrap(),
            CellValue::string("1.0,2.0")
        );
        // The rewriter passes exponent literals through verbatim.
        assert_eq!(
            rw_ctrl("1.5e-3 + 1E5").unwrap(),
            "1.5e-3 + 1E5"
        );
        assert_eq!(rw_ctrl("1e5 / 2").unwrap(), "1e5 / 2");
        assert_eq!(rw_ctrl("2 * 1e3").unwrap(), "2 * 1e3");
    }

    // join with format specification issue 4962
    #[test]
    fn join_with_fmt_specification_issue_4962() {
        let g = sample_grid();
        // BEYOND-PARITY addition per OpenRefine issue #4962 (master's
        // Join takes exactly two arguments): the optional third
        // argument formats each element as toString's second argument
        // does. The issue's flagship example (zero-padded width —
        // flags/width were added to the number format subset for
        // this):
        assert_eq!(
            eval("[1, 2, 3].join(\":\", \"%02d\")", &g, 0, 0).unwrap(),
            CellValue::string("01:02:03")
        );
        // Plain conversion forms still work.
        assert_eq!(
            eval("[1, 2, 3].join(\"-\", \"%d\")", &g, 0, 0).unwrap(),
            CellValue::string("1-2-3")
        );
        assert_eq!(
            eval("[1.25, 2.5].join(\", \", \"%.1f\")", &g, 0, 0).unwrap(),
            CellValue::string("1.3, 2.5")
        );
        // Date elements format with the java.time pattern subset.
        let dg = date_grid();
        assert_eq!(
            eval("[value, value].join(\"-\", \"yyyy/MM/dd\")", &dg, 0, 0).unwrap(),
            CellValue::string("2026/12/20-2026/12/20")
        );
        // Width and alignment flags (shared with toString's number
        // format subset): space-pad default, '-' left-aligns, '0'
        // zero-pads after any sign.
        assert_eq!(
            eval("toString(42, \"%5d\")", &g, 0, 0).unwrap(),
            CellValue::string("   42")
        );
        assert_eq!(
            eval("toString(42, \"%-5d\")", &g, 0, 0).unwrap(),
            CellValue::string("42   ")
        );
        assert_eq!(
            eval("toString(-5, \"%03d\")", &g, 0, 0).unwrap(),
            CellValue::string("-05")
        );
        assert_eq!(
            eval("toString(3.14159, \"%08.2f\")", &g, 0, 0).unwrap(),
            CellValue::string("00003.14")
        );
        assert_eq!(
            eval("toString(5, \"%02d\")", &g, 0, 0).unwrap(),
            CellValue::string("05")
        );
        // Every element must be a date or a number when a format is
        // given (the same restriction as toString's two-argument
        // form, which master also enforces); the error names the
        // element index.
        assert!(eval("[1, \"a\"].join(\",\", \"%d\")", &g, 0, 0).is_err());
        // Empty array -> ""; null receiver -> null; error receiver
        // propagates.
        assert_eq!(
            eval("[].join(\",\", \"%d\")", &g, 0, 0).unwrap(),
            CellValue::string("")
        );
        assert_eq!(
            eval("cells[\"nope\"].join(\",\", \"%d\")", &g, 0, 0).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            eval("value.join(\",\", \"%d\")", &dg, 0, 1).unwrap(),
            CellValue::error("boom")
        );
        // Flag misuse is an error (Java also rejects these).
        assert!(eval("toString(5, \"%0d\")", &g, 0, 0).is_err());
        assert!(eval("toString(5, \"%0-5d\")", &g, 0, 0).is_err());
        assert!(eval("toString(5, \"%-d\")", &g, 0, 0).is_err());
        assert!(eval("toString(5, \"%1001d\")", &g, 0, 0).is_err());
    }

    #[test]
    fn syntax_error_surface_issues_2507_169() {
        // VERIFY-FIRST claim for OpenRefine issues #2507/#169 (both
        // open upstream): master's lazy parser silently accepts
        // malformed expressions — trailing garbage after a complete
        // expression is ignored (#169), mis-indexed arrays evaluate to
        // null, unbound variables yield [null], empty/mis-typed indexes
        // yield null (#2507). Our rhai-hosted engine parses eagerly and
        // completely, so every example below ALREADY errors — mostly at
        // parse time with rhai's "Syntax error: ..." messages. These
        // pinning tests are the claim evidence (claim-skip: no code
        // change); remaining differences from master are documented in
        // the module docs deviations section.
        let g = sample_grid();
        let malformed = [
            // #2507 examples (master: silent nulls / ignored tails).
            "[1['a','b','c']]", // master: [null]; ours: evaluation error (non-indexable INT receiver)
            "['a','b','c']3]",  // master: ignores trailing 3]; ours: syntax error
            "[a]",              // master: [null]; ours: unbound-variable error
            "1[]",              // master: null; ours: evaluation error (empty index -> grel_index arity)
            "1['a']",           // master: null; ours: evaluation error (non-indexable INT receiver)
            // #169 example (master: ignores trailing characters).
            "value.endsWith(\"ROAD\")))))*&(%!#(&)@",
            // Generic malformed input.
            "\"unterminated",       // unterminated string literal
            "(1 + 2",               // unbalanced parens
            "forEach([1, 2], v, v", // unbalanced control args (left unrewritten)
            "1 +",                  // dangling operator
            "1 +* 2",               // bad operator sequence
            "/unterminated",        // unterminated regex literal (falls through to rhai)
        ];
        for expr in malformed {
            let err = eval(expr, &g, 0, 0).unwrap_err();
            let msg = err.to_string();
            assert!(!msg.is_empty(), "empty error message for {expr:?}");
        }
        // Bit-field leak fix (main-session ruling): index brackets
        // are rewritten to `.grel_index(idx)` method calls (see
        // rewrite_range), so `1[0]` raises an evaluation error via
        // the INT receiver overload instead of hitting rhai's core
        // bit-field indexing (which the core evaluator applies
        // before function resolution and which register_indexer
        // refuses for INT). GREL has no bit-field semantics.
        match eval("1[0]", &g, 0, 0) {
            Err(RefineError::Expression(m)) => {
                assert!(m.contains("non-indexable"), "message was: {m}")
            }
            other => panic!("expected an expression error, got {other:?}"),
        }
        // Parse failures surface rhai's "Syntax error: ..." messages
        // (EvalAltResult::ErrorParsing Display), wrapped by our
        // RefineError::Expression display.
        let msg = eval("\"unterminated", &g, 0, 0).unwrap_err().to_string();
        assert!(msg.contains("Syntax error"), "message was: {msg}");
        let msg = eval("(1 + 2", &g, 0, 0).unwrap_err().to_string();
        assert!(msg.contains("Syntax error"), "message was: {msg}");
        // Resource guards reject adversarial input with our own
        // errors (expression size cap; control-depth cap is covered by
        // the existing rewriter tests).
        let big = "1+".repeat(6000); // 12_000 chars > MAX_EXPR_CHARS (10_000)
        assert!(eval(&big, &g, 0, 0).is_err());
    }

    #[test]
    fn any_all_arrays_issue_7636() {
        let g = sample_grid();
        // BEYOND-PARITY addition per OpenRefine issue #7636 (master
        // has no any/all): Python-style any/all over arrays.
        assert_eq!(
            eval("any([true, false, false])", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("any([false, false])", &g, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval("all([true, true])", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("all([true, false])", &g, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // Empty-array behavior (the Python convention the issue
        // proposes): any([]) = false, all([]) = true.
        assert_eq!(eval("any([])", &g, 0, 0).unwrap(), CellValue::Boolean(false));
        assert_eq!(eval("all([])", &g, 0, 0).unwrap(), CellValue::Boolean(true));
        // Elements are coerced via Not.objectToBoolean, like and/or's
        // third and later arguments: numbers and non-"true" strings
        // are false, the string "true" (any case) is true.
        assert_eq!(
            eval("any([0, \"true\"])", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("all([1, \"true\"])", &g, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval("all([\"TRUE\", true])", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Null receiver yields null (engine-wide convention).
        assert_eq!(eval("any(cells[\"nope\"])", &g, 0, 0).unwrap(), CellValue::Null);
        assert_eq!(eval("all(null)", &g, 0, 0).unwrap(), CellValue::Null);
        // An error value propagates (date_grid's (0,1) cell).
        let dg = date_grid();
        assert_eq!(
            eval("any(value)", &dg, 0, 1).unwrap(),
            CellValue::error("boom")
        );
        // A non-array receiver is a function-not-found error.
        assert!(eval("any(1)", &g, 0, 0).is_err());
    }

    // cells value access on null cell issue 1036
    #[test]
    fn cells_val_access_on_null_cell_issue_1036() {
        let g = sample_grid();
        // OpenRefine issue #1036: master returns null for
        // cells["col"].value on a blank cell (CellTuple yields null
        // for a blank cell; FieldAccessorExpr maps field access on
        // null to null).
        // Row 1 has a null city cell; row 2 a null name cell.
        assert_eq!(
            eval("cells[\"city\"].value", &g, 1, 0).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            eval("cells[\"name\"].value", &g, 2, 0).unwrap(),
            CellValue::Null
        );
        // A missing column yields null too (master: CellTuple returns
        // null for an unknown column, then null field access).
        assert_eq!(
            eval("cells[\"nope\"].value", &g, 0, 0).unwrap(),
            CellValue::Null
        );
        // The null literal (rewritten to rhai's ()) propagates
        // through .value as well.
        assert_eq!(eval("null.value", &g, 0, 0).unwrap(), CellValue::Null);
        // Documented deviation (rooted in the cells-maps-to-values
        // design): on a NON-blank cell master returns the value
        // (WrappedCell.value), while field access on our plain scalar
        // still has no getter and errors.
        assert!(eval("cells[\"name\"].value", &g, 0, 0).is_err());
    }

    #[test]
    fn row_record_access_issue_3577() {
        let g = sample_grid();
        // sample_grid's key column is "name": row 0 opens record 0,
        // row 1 (non-blank key) opens record 1, row 2 (blank key)
        // continues record 1 — so rows 1-2 form one record.
        assert_eq!(
            eval("row.record.index", &g, 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        assert_eq!(
            eval("row.record.index", &g, 1, 0).unwrap(),
            CellValue::number(1.0)
        );
        assert_eq!(
            eval("row.record.index", &g, 2, 0).unwrap(),
            CellValue::number(1.0)
        );
        assert_eq!(
            eval("row.record.fromRowIndex", &g, 2, 0).unwrap(),
            CellValue::number(1.0)
        );
        // Master's toRowIndex is EXCLUSIVE; grid::Record's
        // to_row_index is inclusive, emitted +1 here.
        assert_eq!(
            eval("row.record.toRowIndex", &g, 2, 0).unwrap(),
            CellValue::number(3.0)
        );
        assert_eq!(
            eval("row.record.rowCount", &g, 2, 0).unwrap(),
            CellValue::number(2.0)
        );
        assert_eq!(
            eval("row.record.rowCount", &g, 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        // row.record.cells["col"] yields the non-blank values across
        // the record's rows (master's RecordCells yields WrappedCell
        // objects whose .value maps over the list; we yield values
        // directly — documented deviation). Record 1 = rows 1-2:
        // name has "Bob" (row 2's is null), city has "Lyon" (row 1's
        // is null), age has 25.0.
        assert_eq!(
            eval("row.record.cells[\"name\"].join(\"|\")", &g, 2, 0).unwrap(),
            CellValue::string("Bob")
        );
        assert_eq!(
            eval("row.record.cells[\"city\"].join(\"|\")", &g, 1, 0).unwrap(),
            CellValue::string("Lyon")
        );
        assert_eq!(
            eval("row.record.cells[\"age\"].join(\"|\")", &g, 2, 0).unwrap(),
            CellValue::string("25.0")
        );
        // The issue's use case: iterate over a record's values.
        assert_eq!(
            eval(
                "forEach(row.record.cells[\"city\"], v, v + \"!\").join(\",\")",
                &g,
                1,
                0
            )
            .unwrap(),
            CellValue::string("Lyon!")
        );
        // An unknown column yields null (missing map key), like
        // master's RecordCells returning null for an unknown column.
        assert_eq!(
            eval("row.record.cells[\"nope\"]", &g, 0, 0).unwrap(),
            CellValue::Null
        );
        // Row 0 is its own single-row record.
        assert_eq!(
            eval("row.record.cells[\"name\"].join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string(" Alice")
        );
    }

    // row cells column names and cell value fields
    #[test]
    fn row_cells_col_names_and_cell_val_fields() {
        let g = sample_grid();
        // `row.cells` behaves exactly like the top-level `cells`
        // binding (master: WrappedRow.getField("cells") returns a
        // CellTuple over the current row, the same object as `cells`).
        assert_eq!(
            eval("row.cells[\"name\"]", &g, 0, 0).unwrap(),
            CellValue::string(" Alice")
        );
        assert_eq!(
            eval("row.cells[\"name\"].trim()", &g, 0, 0).unwrap(),
            CellValue::string("Alice")
        );
        assert_eq!(
            eval("row.cells[\"city\"]", &g, 1, 0).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            eval("row.cells[\"nope\"]", &g, 0, 0).unwrap(),
            CellValue::Null
        );
        // `row.columnNames` — every column name in column order
        // (master: ColumnModel.getColumnNames).
        assert_eq!(
            eval("row.columnNames.join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("name|age|city")
        );
        assert_eq!(
            eval("row.columnNames.length()", &g, 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        // `cell.value` — the current cell's raw value (master:
        // Cell.getField("value")); null for a blank cell (master
        // unbinds `cell` there, which evaluates to null).
        assert_eq!(
            eval("cell.value", &g, 0, 0).unwrap(),
            CellValue::string(" Alice")
        );
        assert_eq!(eval("cell.value", &g, 1, 2).unwrap(), CellValue::Null);
        // An error cell's value propagates as the error value, like
        // the `value` binding.
        let dg = date_grid();
        assert_eq!(
            eval("cell.value", &dg, 0, 1).unwrap(),
            CellValue::error("boom")
        );
        // `cell.errorMessage` — the EvalError message for error
        // values, null otherwise (master: Cell.getErrorMessage).
        assert_eq!(
            eval("cell.errorMessage", &dg, 0, 1).unwrap(),
            CellValue::string("boom")
        );
        assert_eq!(
            eval("cell.errorMessage", &g, 0, 0).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            eval("cell.errorMessage", &g, 1, 2).unwrap(),
            CellValue::Null
        );
        // cell.recon still works alongside the new fields.
        assert_eq!(
            eval("cell.recon.judgment", &g, 0, 0).unwrap(),
            CellValue::Null
        );
    }

    // row flagged starred and master record grouping
    #[test]
    fn row_flagged_starred_master_rec_grouping() {
        // `row.flagged` / `row.starred` — master's public boolean Row
        // fields (default false), mirrored by row::Row.
        let g = sample_grid();
        assert_eq!(
            eval("row.flagged", &g, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval("row.starred", &g, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // Key column is "k" (index 0). Grouping per the grid.rs
        // RecordModel parity rewrite (master-matched): row0 "a" opens
        // rec0; row1 fully blank opens rec1; row2 (blank key, non-key
        // data "y", earlier non-blank key) continues rec1; row3 "b"
        // opens rec2; row4 fully blank opens rec3.
        let mut rows = vec![
            Row::from_values(vec![CellValue::string("a"), CellValue::string("x")]),
            Row::from_values(vec![CellValue::Null, CellValue::Null]),
            Row::from_values(vec![CellValue::Null, CellValue::string("y")]),
            Row::from_values(vec![CellValue::string("b"), CellValue::Null]),
            Row::from_values(vec![CellValue::Null, CellValue::Null]),
        ];
        rows[0].set_flagged(true);
        rows[3].set_starred(true);
        let cm = ColumnModel::new(vec!["k".to_string(), "c".to_string()]).unwrap();
        let g2 = Grid::with_rows(cm, rows).unwrap();
        assert_eq!(
            eval("row.flagged", &g2, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("row.flagged", &g2, 1, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval("row.starred", &g2, 3, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("row.starred", &g2, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        for (row, expected) in [(0, 0.0), (1, 1.0), (2, 1.0), (3, 2.0), (4, 3.0)] {
            assert_eq!(
                eval("row.record.index", &g2, row, 0).unwrap(),
                CellValue::number(expected),
                "row {row} record index"
            );
        }
        assert_eq!(
            eval("row.record.rowCount", &g2, 2, 0).unwrap(),
            CellValue::number(2.0)
        );
        // row.record.cells inherits the grouping: rec1 = rows 1-2 and
        // column c holds "y" only (row1's cell is blank).
        assert_eq!(
            eval("row.record.cells[\"c\"].join(\"|\")", &g2, 2, 0).unwrap(),
            CellValue::string("y")
        );
        // Single-column grid: one record per row (the root keyed group
        // has no dependent cells, so no row can continue another).
        let cm1 = ColumnModel::new(vec!["k".to_string()]).unwrap();
        let g3 = Grid::with_rows(
            cm1,
            vec![
                Row::from_values(vec![CellValue::string("a")]),
                Row::from_values(vec![CellValue::Null]),
                Row::from_values(vec![CellValue::Null]),
            ],
        )
        .unwrap();
        for (row, expected) in [(0, 0.0), (1, 1.0), (2, 2.0)] {
            assert_eq!(
                eval("row.record.index", &g3, row, 0).unwrap(),
                CellValue::number(expected),
                "single-column row {row} record index"
            );
        }
        assert_eq!(
            eval("row.record.rowCount", &g3, 1, 0).unwrap(),
            CellValue::number(1.0)
        );
    }

    // row at returns the row map for an arbitrary row
    #[test]
    fn row_at_ret_row_map_arbitrary_row() {
        // Issue #200 (beyond-parity, owner-approved design): read-only
        // cross-row access. sample_grid: name/age/city; rows:
        // (" Alice", 30, "Paris"), ("Bob", 25, null), (null, null, "Lyon").
        // Cross-row cell access from a different row's context.
        assert_eq!(
            eval_on("rowAt(0).cells[\"name\"]", 2, 0).unwrap(),
            CellValue::string(" Alice")
        );
        assert_eq!(
            eval_on("rowAt(2).cells[\"city\"]", 0, 0).unwrap(),
            CellValue::string("Lyon")
        );
        // Blank cells map to null like the `cells` binding.
        assert_eq!(
            eval_on("rowAt(1).cells[\"city\"]", 0, 0).unwrap(),
            CellValue::Null
        );
        // The scalar row-map fields.
        assert_eq!(
            eval_on("rowAt(1).index", 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        assert_eq!(
            eval_on("rowAt(0).cell_count", 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        assert_eq!(
            eval_on("rowAt(0).columnNames[1]", 0, 0).unwrap(),
            CellValue::string("age")
        );
        assert_eq!(
            eval_on("rowAt(0).flagged", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("rowAt(0).starred", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // Self-reference and relative access.
        assert_eq!(
            eval_on("rowAt(row.index).cells[\"name\"]", 1, 0).unwrap(),
            CellValue::string("Bob")
        );
        assert_eq!(
            eval_on("rowAt(row.index - 1).cells[\"name\"]", 1, 0).unwrap(),
            CellValue::string(" Alice")
        );
        // flagged/starred travel with the row map.
        let mut rows = vec![
            Row::from_values(vec![CellValue::string("a")]),
            Row::from_values(vec![CellValue::string("b")]),
        ];
        rows[1].set_flagged(true);
        rows[1].set_starred(true);
        let cm = ColumnModel::new(vec!["k".to_string()]).unwrap();
        let g = Grid::with_rows(cm, rows).unwrap();
        assert_eq!(
            eval("rowAt(1).flagged", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("rowAt(1).starred", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("rowAt(0).flagged", &g, 1, 0).unwrap(),
            CellValue::Boolean(false)
        );
    }

    // row at record access matches the row binding
    #[test]
    fn row_at_rec_access_match_the_row_binding() {
        // Same grid shape as the row.flagged/starred grouping test:
        // key column "k"; grouping indices [0, 1, 1, 2, 3].
        let rows = vec![
            Row::from_values(vec![CellValue::string("a"), CellValue::string("x")]),
            Row::from_values(vec![CellValue::Null, CellValue::Null]),
            Row::from_values(vec![CellValue::Null, CellValue::string("y")]),
            Row::from_values(vec![CellValue::string("b"), CellValue::Null]),
            Row::from_values(vec![CellValue::Null, CellValue::Null]),
        ];
        let cm = ColumnModel::new(vec!["k".to_string(), "c".to_string()]).unwrap();
        let g = Grid::with_rows(cm, rows).unwrap();
        // rowAt(i).record is the same record map row.record exposes.
        for (row, expected) in [(0, 0.0), (1, 1.0), (2, 1.0), (3, 2.0), (4, 3.0)] {
            assert_eq!(
                eval(&format!("rowAt({row}).record.index"), &g, 0, 0).unwrap(),
                CellValue::number(expected),
                "rowAt({row}) record index"
            );
        }
        assert_eq!(
            eval("rowAt(2).record.rowCount", &g, 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        assert_eq!(
            eval("rowAt(2).record.fromRowIndex", &g, 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        // toRowIndex is emitted exclusive (master semantics).
        assert_eq!(
            eval("rowAt(2).record.toRowIndex", &g, 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        // record.cells inherits the grouping: rec1 = rows 1-2, column
        // c holds "y" only (row 1's cell is blank).
        assert_eq!(
            eval("rowAt(2).record.cells[\"c\"].join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("y")
        );
        // rowAt(row.index).record matches row.record for the current row.
        assert_eq!(
            eval(
                "rowAt(row.index).record.index == row.record.index",
                &g,
                2,
                0
            )
            .unwrap(),
            CellValue::Boolean(true)
        );
    }

    // row at out of range yields null and negative indices error
    #[test]
    fn row_at_out_range_yields_null_negative() {
        // Out of range -> null (rhai unit), like a missing map key.
        assert_eq!(eval_on("rowAt(99)", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(
            eval_on("isNull(rowAt(99))", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // sample_grid has 3 rows (0..=2): the boundary index is out.
        assert_eq!(eval_on("rowAt(3)", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(
            eval_on("rowAt(2).index", 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        // Chained DOT access off the null result propagates null via
        // the row-map unit getters.
        assert_eq!(eval_on("rowAt(99).index", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(eval_on("rowAt(99).cells", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(eval_on("rowAt(99).record", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(
            eval_on("rowAt(99).flagged", 0, 0).unwrap(),
            CellValue::Null
        );
        // Negative indices are an evaluation error with an actionable
        // message.
        match eval_on("rowAt(-1)", 0, 0) {
            Err(RefineError::Expression(m)) => {
                assert!(m.contains("non-negative"), "message was: {m}")
            }
            other => panic!("expected an expression error, got {other:?}"),
        }
    }

    // row at works in transforms without mutating the grid
    #[test]
    fn row_at_works_xforms_wo_mutating_grid() {
        let g = sample_grid();
        let before = g.clone();
        // Every row reads row 0's name — the perf-relevant shape: one
        // engine (one grid capture) shared by all per-row scopes.
        let values = transform_column(&g, 1, "rowAt(0).cells[\"name\"]").unwrap();
        assert_eq!(values.len(), 3);
        for v in &values {
            assert_eq!(v, &CellValue::string(" Alice"));
        }
        // Read-only by construction: the grid is untouched.
        assert_eq!(g, before);
        // A string literal mentioning rowAt triggers the (harmless)
        // capture — the detection is a plain substring search — but
        // evaluates normally.
        let values2 = transform_column(&g, 1, "\"rowAt\"").unwrap();
        assert_eq!(values2[0], CellValue::string("rowAt"));
    }

    // index brackets use grel semantics not rhai core
    #[test]
    fn idx_brackets_use_grel_semantics_not_rhai() {
        // Main-session ruling (bit-field leak): index brackets rewrite
        // to `.grel_index(idx)` method calls (see rewrite_range), so
        // rhai's core bit-field indexing on INT never applies.
        let g = sample_grid();
        // INT/FLOAT/bool receivers error instead of bit-field indexing.
        assert!(eval("1[0]", &g, 0, 0).is_err());
        assert!(eval("rowIndex[0]", &g, 0, 0).is_err());
        assert!(eval("1.5[0]", &g, 0, 0).is_err());
        assert!(eval("true[0]", &g, 0, 0).is_err());
        // Array receivers: element access, bounds-checked.
        assert_eq!(
            eval("[10, 20, 30][1]", &g, 0, 0).unwrap(),
            CellValue::number(20.0)
        );
        assert!(eval("[10, 20][5]", &g, 0, 0).is_err());
        // Negative indices are an error (rhai native counts from the
        // end — documented stricter deviation).
        assert!(eval("[10, 20][-1]", &g, 0, 0).is_err());
        // String receivers: a one-character string, bounds-checked.
        assert_eq!(
            eval("\"abc\"[1]", &g, 0, 0).unwrap(),
            CellValue::string("b")
        );
        assert!(eval("\"abc\"[3]", &g, 0, 0).is_err());
        assert!(eval("\"abc\"[-1]", &g, 0, 0).is_err());
        // Map receivers: value for the key, missing -> null (as before).
        assert_eq!(
            eval("cells[\"name\"]", &g, 0, 0).unwrap(),
            CellValue::string(" Alice")
        );
        assert_eq!(eval("cells[\"nope\"]", &g, 0, 0).unwrap(), CellValue::Null);
        // Chained and nested indices.
        assert_eq!(
            eval("[[1, 2], [3, 4]][1][0]", &g, 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        assert_eq!(
            eval("cells[\"city\"][0]", &g, 0, 0).unwrap(),
            CellValue::string("P")
        );
        // Index brackets after controls and calls bind to the result.
        assert_eq!(
            eval("forEach([10, 20], v, v * 2)[1]", &g, 0, 0).unwrap(),
            CellValue::number(40.0)
        );
        // Rewriter shape: array literals in prefix position are not
        // rewritten; index brackets are; `[` after `in` stays a literal.
        assert_eq!(
            rw_ctrl("[1, 2][0]").unwrap(),
            "[1, 2].grel_index(0)"
        );
        assert_eq!(
            rw_ctrl("cells[\"a\"]").unwrap(),
            "cells.grel_index(\"a\")"
        );
        assert_eq!(rw_ctrl("x in [1, 2]").unwrap(), "x in [1, 2]");
        assert_eq!(
            rw_ctrl("a[0][1]").unwrap(),
            "a.grel_index(0).grel_index(1)"
        );
    }

    #[test]
    fn filter_control_matches_master_semantics() {
        // OpenRefine's Filter control (grel/controls/Filter.java):
        // filter(a, v, test) keeps the elements whose test evaluates
        // to Boolean true; anything else drops the element silently.
        let g = sample_grid();
        // Basic filtering; the result keeps the original elements.
        assert_eq!(
            eval("filter([1, 2, 3, 4], v, v > 2).length()", &g, 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        assert_eq!(
            eval("filter([1, 2, 3, 4], v, v > 2)[0]", &g, 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        // A non-boolean test result drops the element silently
        // (master: r instanceof Boolean && r == true; rhai's built-in
        // filter treats a non-bool closure result as false via
        // as_bool().unwrap_or(false)).
        assert_eq!(
            eval("filter([1, 2], v, v).length()", &g, 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        assert_eq!(
            eval("filter([1, 2], v, null).length()", &g, 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        // Empty array -> empty array.
        assert_eq!(
            eval("filter([], v, true).length()", &g, 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        // An error VALUE as the test result drops the element (master:
        // an EvalError is not a Boolean). Grid whose cell holds an
        // error value.
        let cm = ColumnModel::new(vec!["e".to_string()]).unwrap();
        let ge = Grid::with_rows(
            cm,
            vec![Row::from_values(vec![CellValue::Error("boom".to_string())])],
        )
        .unwrap();
        assert_eq!(
            eval("filter([1, 2], v, value).length()", &ge, 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        // An error THROWN inside the test propagates (master's
        // args[2].evaluate is not wrapped either).
        assert!(eval("filter([1, 2], v, 1 / 0)", &g, 0, 0).is_err());
        // A non-array first argument is an error in both (master:
        // EvalError "expects first arg array").
        assert!(eval("filter(\"abc\", v, true)", &g, 0, 0).is_err());
        assert!(eval("filter(null, v, true)", &g, 0, 0).is_err());
        // Arity and variable-argument validation: not rewritten, rhai
        // reports the error (master: checkArguments error).
        assert!(eval("filter([1], v)", &g, 0, 0).is_err());
        assert!(eval("filter([1], 1, true)", &g, 0, 0).is_err());
        // Rewriter shape; method-position calls are not rewritten
        // (documented limitation, like the other controls).
        assert_eq!(
            rw_ctrl("filter(a, v, v > 1)").unwrap(),
            "(a).filter(|v| v > 1)"
        );
        assert_eq!(
            rw_ctrl("x.filter(v, v)").unwrap(),
            "x.filter(v, v)"
        );
    }

    #[test]
    fn is_test_controls_match_master() {
        // OpenRefine's IsTest controls (grel/controls/IsTest.java and
        // subclasses): one argument, and the VALUE is tested — master's
        // IsTest.call even catches evaluation exceptions into an
        // EvalError and tests that, so an error value is tested rather
        // than propagated.
        // isEmptyString (IsEmptyString.test): true only for the empty
        // string; null, numbers, errors → false.
        assert_eq!(
            eval_on("isEmptyString(\"\")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("isEmptyString(\" \")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isEmptyString(null)", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isEmptyString(5)", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // isNonBlank (IsNonBlank.test = ExpressionUtils.isNonBlankData):
        // not null, not an error, not an empty string; whitespace-only
        // strings and all other types ARE non-blank.
        assert_eq!(
            eval_on("isNonBlank(null)", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isNonBlank(\"\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isNonBlank(\" \")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("isNonBlank(0)", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("isNonBlank([1])", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("isNonBlank(value)", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // isNotNull (IsNotNull.test = o != null): true for every
        // non-null value INCLUDING error values.
        assert_eq!(
            eval_on("isNotNull(null)", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isNotNull(\"\")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("isNotNull(0)", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Error values are tested, not propagated.
        let cm = ColumnModel::new(vec!["e".to_string()]).unwrap();
        let ge = Grid::with_rows(
            cm,
            vec![Row::from_values(vec![CellValue::Error("boom".to_string())])],
        )
        .unwrap();
        assert_eq!(
            eval("isEmptyString(value)", &ge, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval("isNonBlank(value)", &ge, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval("isNotNull(value)", &ge, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Method-position calls work (plain registered functions).
        assert_eq!(
            eval_on("\"\".isEmptyString()", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
    }

    #[test]
    fn is_blank_and_is_numeric_master_parity() {
        // Main-session rulings on the gap-audit findings: isBlank and
        // isNumeric now match master (IsBlank.test = !isNonBlankData;
        // IsNumeric.test = Number || StringUtils.isNumeric(rendering)).
        // isBlank is now exactly !isNonBlank, including for error
        // values (master tests the error value, it does not propagate
        // it). Grid whose cell holds an error value.
        let cm = ColumnModel::new(vec!["e".to_string()]).unwrap();
        let ge = Grid::with_rows(
            cm,
            vec![Row::from_values(vec![CellValue::Error("boom".to_string())])],
        )
        .unwrap();
        assert_eq!(
            eval("isBlank(value)", &ge, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("isNonBlank(value)", &ge, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // isBlank == !isNonBlank across the value kinds.
        for expr in ["null", "\"\"", "\" \"", "0", "true", "[1]", "\"abc\""] {
            let blank = eval_on(&format!("isBlank({expr})"), 0, 0).unwrap();
            let non_blank = match eval_on(&format!("isNonBlank({expr})"), 0, 0).unwrap() {
                CellValue::Boolean(b) => b,
                other => panic!("isNonBlank({expr}) returned {other:?}"),
            };
            assert_eq!(
                blank,
                CellValue::Boolean(!non_blank),
                "isBlank({expr}) != !isNonBlank({expr})"
            );
        }
        // isNumeric edge cases, pinned to master's StringUtils.isNumeric
        // semantics (Unicode decimal digits only — Java Character.isDigit
        // = general category Nd): no sign, no decimal point, no
        // whitespace, non-empty.
        assert_eq!(
            eval_on("isNumeric(\"42\")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("isNumeric(\"4.2\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isNumeric(\"+42\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isNumeric(\"-42\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isNumeric(\"\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isNumeric(\" 42\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isNumeric(\"42 \")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isNumeric(\"42a\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // Unicode decimal digits (category Nd) ARE digits for
        // Character.isDigit: fullwidth and Arabic-Indic digits count.
        assert_eq!(
            eval_on("isNumeric(\"\u{FF14}\u{FF12}\")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("isNumeric(\"\u{0664}\u{0662}\")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // ...but other numeric categories (No: superscript two) are NOT
        // Java digits.
        assert_eq!(
            eval_on("isNumeric(\"\u{00B2}\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // Non-string renderings contain non-digits.
        assert_eq!(
            eval_on("isNumeric(true)", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isNumeric(null)", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("isNumeric(4.2)", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("isNumeric(value)", &ge, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
    }

    // beyond parity functions match documented intent
    #[test]
    fn beyond_parity_functions_match_documented() {
        // Audit of the beyond-parity surface (no master to copy):
        // each function pinned against its documented intent in
        // grel_reference.rs / the module docs.
        let g = audit_grid(); // (0,0) null, (1,0) error "boom", (2,0) "x"

        // --- sqrt (convenience; OpenRefine has none) -------------------
        eval_approx("sqrt(2)", std::f64::consts::SQRT_2);
        assert_eq!(eval_on("sqrt(0)", 0, 0).unwrap(), CellValue::number(0.0));
        assert_eq!(eval_on("sqrt(9)", 0, 0).unwrap(), CellValue::number(3.0));
        // Negative input yields NaN, as Java Math.sqrt does.
        match eval_on("sqrt(-4)", 0, 0).unwrap() {
            CellValue::Number(n) => assert!(n.is_nan(), "sqrt(-4) = {n}"),
            other => panic!("sqrt(-4) returned {other:?}"),
        }
        // Numeric functions do not null-propagate (documented
        // engine-wide convention): null and string receivers error.
        assert!(eval_on("sqrt(null)", 0, 0).is_err());
        assert!(eval_on("sqrt(\"x\")", 0, 0).is_err());
        // An error receiver propagates (standard overload).
        assert_eq!(
            eval("sqrt(value)", &g, 1, 0).unwrap(),
            CellValue::Error("boom".to_string())
        );

        // --- all / any (issue #7636; truthiness = Not.objectToBoolean) --
        // Empty array: all -> true, any -> false (Python convention).
        assert_eq!(eval_on("all([])", 0, 0).unwrap(), CellValue::Boolean(true));
        assert_eq!(eval_on("any([])", 0, 0).unwrap(), CellValue::Boolean(false));
        // Truthiness coercion: null -> false, boolean -> itself,
        // anything else -> true only for the string "true"
        // (case-insensitively).
        assert_eq!(
            eval_on("all([true, \"true\"])", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("all([true, \"TRUE\"])", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("all([true, 1])", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("all([null])", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("any([0, \"true\"])", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("any([null, false])", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // Null receiver -> null; error receiver propagates; non-array
        // receiver is a function-not-found error.
        assert_eq!(eval_on("all(null)", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(eval_on("any(null)", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(
            eval("all(value)", &g, 1, 0).unwrap(),
            CellValue::Error("boom".to_string())
        );
        assert!(eval_on("all(5)", 0, 0).is_err());
        assert!(eval_on("any(\"x\")", 0, 0).is_err());

        // --- cleanColumnName (issue #1401; rules in transforms.rs) ------
        // The library-level rules are pinned in transforms.rs tests;
        // here the GREL delegation plus edges that travel through rhai
        // string literals.
        assert_eq!(
            eval_on("cleanColumnName(\"a\u{1F600}b\")", 0, 0).unwrap(),
            CellValue::string("a b")
        );
        assert_eq!(
            eval_on("cleanColumnName(\"a!!!b\")", 0, 0).unwrap(),
            CellValue::string("a b")
        );
        assert_eq!(
            eval_on("cleanColumnName(\"!!!\")", 0, 0).unwrap(),
            CellValue::string("")
        );
        assert_eq!(
            eval_on("cleanColumnName(\"col2\")", 0, 0).unwrap(),
            CellValue::string("col2")
        );
        assert_eq!(
            eval_on("cleanColumnName(\"caf\u{00E9}\")", 0, 0).unwrap(),
            CellValue::string("caf\u{00E9}")
        );

        // --- getFields (issue #2186) ------------------------------------
        // Keys sort by code point (uppercase before lowercase).
        assert_eq!(
            eval_on(
                "getFields(parseJson(\"{\\\"b\\\":1,\\\"A\\\":2,\\\"a\\\":3}\")).join(\",\")",
                0,
                0
            )
            .unwrap(),
            CellValue::string("A,a,b")
        );
        // Nested arrays are not maps and are ignored.
        assert_eq!(
            eval_on(
                "getFields(parseJson(\"[[1],{\\\"a\\\":1}]\")).join(\",\")",
                0,
                0
            )
            .unwrap(),
            CellValue::string("a")
        );
        assert_eq!(
            eval_on("getFields(parseJson(\"[{},{}]\")).length()", 0, 0).unwrap(),
            CellValue::number(0.0)
        );

        // --- rowAt (issue #200) ------------------------------------------
        // Out-of-range and negative already pinned; a non-INT index is a
        // function-not-found error (the registered arity is INT).
        assert!(eval_on("rowAt(0.5)", 0, 0).is_err());

        // --- grel_* internal rewriter targets (direct calls) -------------
        // grel_range: step must be positive; from >= to yields empty;
        // the item count is capped before allocation.
        assert!(eval_on("grel_range(1, 10, 0)", 0, 0).is_err());
        assert!(eval_on("grel_range(1, 10, -1)", 0, 0).is_err());
        assert!(eval_on("grel_range(0, 100001, 1)", 0, 0).is_err());
        assert_eq!(
            eval_on("grel_range(5, 1, 1).length()", 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        assert_eq!(
            eval_on("grel_range(1, 4, 1).join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,2,3")
        );
        // grel_expect_array: arrays pass through, everything else errors.
        assert_eq!(
            eval_on("grel_expect_array([1, 2]).length()", 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        assert!(eval_on("grel_expect_array(5)", 0, 0).is_err());
        assert!(eval_on("grel_expect_array(\"x\")", 0, 0).is_err());
        // grel_strict_bool: booleans pass, everything else errors.
        assert_eq!(
            eval_on("grel_strict_bool(true)", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert!(eval_on("grel_strict_bool(1)", 0, 0).is_err());
        assert!(eval_on("grel_strict_bool(null)", 0, 0).is_err());
        // grel_coerce_bool = object_to_boolean.
        assert_eq!(
            eval_on("grel_coerce_bool(null)", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("grel_coerce_bool(\"true\")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("grel_coerce_bool(\"TRUE\")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("grel_coerce_bool(\"yes\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("grel_coerce_bool(1)", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // grel_is_null / grel_is_error / grel_is_non_blank.
        assert_eq!(
            eval_on("grel_is_null(null)", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("grel_is_null(0)", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval("grel_is_error(value)", &g, 1, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("grel_is_error(0)", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("grel_is_non_blank(\"\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("grel_is_non_blank(\" \")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("grel_is_non_blank(value)", &g, 1, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // grel_if: condition selects; a null condition takes the else
        // branch; an error condition is an evaluation error (documented
        // audit finding); wrong arity errors.
        assert_eq!(
            eval_on("grel_if(true, 1, 2)", 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        assert_eq!(
            eval_on("grel_if(false, 1, 2)", 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        assert_eq!(
            eval_on("grel_if(null, 1, 2)", 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        assert!(eval("grel_if(value, 1, 2)", &g, 1, 0).is_err());
        assert!(eval_on("grel_if(true, 1)", 0, 0).is_err());
    }

    #[test]
    fn single_quoted_strings_match_master() {
        // Master parity (main-session ruling): OpenRefine's Scanner
        // (grel/Scanner.java) accepts both '...' and "..." delimiters;
        // the rewriter re-emits single-quoted literals as double-quoted
        // rhai strings, applying master's escape rules (\t \n \r \\
        // map explicitly, any other \x yields x).
        // Plain and empty single-quoted strings.
        assert_eq!(
            eval_on("'hello'", 0, 0).unwrap(),
            CellValue::string("hello")
        );
        assert_eq!(eval_on("''", 0, 0).unwrap(), CellValue::string(""));
        assert_eq!(
            eval_on("isEmptyString('')", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Embedded double quote (raw in the single-quoted body).
        assert_eq!(
            eval_on("'say \"hi\"'", 0, 0).unwrap(),
            CellValue::string("say \"hi\"")
        );
        // \' escape -> ' (master: any other \x yields x).
        assert_eq!(
            eval_on("'it\\'s'", 0, 0).unwrap(),
            CellValue::string("it's")
        );
        // \n and \t escapes -> newline and tab.
        assert_eq!(
            eval_on("'a\\nb\\tc'", 0, 0).unwrap(),
            CellValue::string("a\nb\tc")
        );
        // Unknown escape \q -> q (master); rhai would reject \q in a
        // double-quoted literal, which is why the rewriter translates.
        assert_eq!(
            eval_on("'a\\qb'", 0, 0).unwrap(),
            CellValue::string("aqb")
        );
        // \\ escape -> a single backslash.
        assert_eq!(
            eval_on("'a\\\\b'", 0, 0).unwrap(),
            CellValue::string("a\\b")
        );
        // State interactions: a slash inside single quotes is string
        // content, not a regex; a bracket after the string is an index
        // (the grel_index rewrite); concatenation of two converted
        // strings works.
        assert_eq!(
            eval_on("'a/b'.length()", 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        assert_eq!(
            eval_on("'abc'[1]", 0, 0).unwrap(),
            CellValue::string("b")
        );
        assert_eq!(
            eval_on("'ab' + 'cd'", 0, 0).unwrap(),
            CellValue::string("abcd")
        );
        // Inside control arguments (parse_args string tracking plus
        // the recursive rewrite of each argument).
        assert_eq!(
            eval_on("if(true, 'a', 'b')", 0, 0).unwrap(),
            CellValue::string("a")
        );
        assert_eq!(
            eval_on("forEach(['a', 'b'], v, v + '!').join('|')", 0, 0).unwrap(),
            CellValue::string("a!|b!")
        );
        // Unterminated single-quoted string is an error (master:
        // "String not properly closed").
        assert!(eval_on("'abc", 0, 0).is_err());
        // Rewriter shape.
        assert_eq!(rw_ctrl("'a\\nb'").unwrap(), "\"a\\nb\"");
        assert_eq!(rw_ctrl("'it\\'s'").unwrap(), "\"it's\"");
    }

    // split by lengths and has field match java
    #[test]
    fn split_by_lens_and_has_field_match_java() {
        // splitByLengths (SplitByLengths.java): one segment per
        // length; the uncovered remainder is DISCARDED.
        assert_eq!(
            eval_on("\"abcdef\".splitByLengths(2).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("ab")
        );
        assert_eq!(
            eval_on("\"abcdef\".splitByLengths(2, 2).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("ab|cd")
        );
        assert_eq!(
            eval_on("\"abcdef\".splitByLengths(2, 2, 2).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("ab|cd|ef")
        );
        // Lengths are clamped to the string end.
        assert_eq!(
            eval_on("\"abc\".splitByLengths(2, 5).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("ab|c")
        );
        // Non-positive lengths yield empty segments.
        assert_eq!(
            eval_on("\"abc\".splitByLengths(-1, 2).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("|ab")
        );
        assert_eq!(
            eval_on("\"abc\".splitByLengths(0, 2).join(\"|\")", 0, 0).unwrap(),
            CellValue::string("|ab")
        );
        // Null receiver propagates null.
        assert_eq!(
            eval_on("cells[\"nope\"].splitByLengths(2)", 0, 0).unwrap(),
            CellValue::Null
        );
        // hasField (HasField.java): true for maps containing the
        // key, false for everything else INCLUDING null.
        let g = recon_grid();
        assert_eq!(
            eval("hasField(cell.recon, \"judgment\")", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("hasField(cell.recon, \"nope\")", &g, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval("hasField(cells, \"name\")", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("hasField(row, \"index\")", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval("hasField(value, \"x\")", &g, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval("hasField(cells[\"nope\"], \"x\")", &g, 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
    }

    #[test]
    fn jsonize_matches_jackson_pretty_printer() {
        // Vectors from OpenRefine's JsonizeTests.java (unit is written
        // as () here because null is not a rhai literal).
        assert_eq!(eval_on("jsonize([])", 0, 0).unwrap(), CellValue::string("[ ]"));
        assert_eq!(
            eval_on("jsonize([4, \"hello\", true, 0.01, ()])", 0, 0).unwrap(),
            CellValue::string("[ 4, \"hello\", true, 0.01, null ]")
        );
        assert_eq!(
            eval_on(
                "jsonize([[\"OpenRefine\", 12], [13, 4.6], [\"data\", \"mining\"]])",
                0,
                0
            )
            .unwrap(),
            CellValue::string("[ [ \"OpenRefine\", 12 ], [ 13, 4.6 ], [ \"data\", \"mining\" ] ]")
        );
        // Scalars.
        assert_eq!(eval_on("jsonize(\"hi\")", 0, 0).unwrap(), CellValue::string("\"hi\""));
        assert_eq!(eval_on("jsonize(42)", 0, 0).unwrap(), CellValue::string("42"));
        assert_eq!(eval_on("jsonize(4.5)", 0, 0).unwrap(), CellValue::string("4.5"));
        // Integral floats keep the trailing .0 (ryu, like Jackson's
        // Double serialization and this engine's float rendering).
        assert_eq!(eval_on("jsonize(4.0)", 0, 0).unwrap(), CellValue::string("4.0"));
        assert_eq!(eval_on("jsonize(true)", 0, 0).unwrap(), CellValue::string("true"));
        // Null serializes as "null" — Jsonize.java does not error on
        // null, so jsonize deliberately does not null-propagate.
        assert_eq!(
            eval_on("jsonize(cells[\"nope\"])", 0, 0).unwrap(),
            CellValue::string("null")
        );
        // Dates render as quoted ISO strings.
        let dg = date_grid();
        assert_eq!(
            eval("jsonize(value)", &dg, 0, 0).unwrap(),
            CellValue::string("\"2026-12-20T15:48:18Z\"")
        );
        // String escaping: quote, backslash, newline.
        assert_eq!(
            eval_on("jsonize(\"a\\\"b\\\\c\\nd\")", 0, 0).unwrap(),
            CellValue::string("\"a\\\"b\\\\c\\nd\"")
        );
        // Objects: multi-line, 2-space indent, " : " separator, keys
        // sorted for determinism (documented deviation). The recon map
        // always carries an "ext" key (empty map when no extended data).
        let g = recon_grid();
        assert_eq!(
            eval("jsonize(cell.recon)", &g, 0, 1).unwrap(),
            CellValue::string(
                "{\n  \"candidates\" : [ ],\n  \"error\" : null,\n  \"ext\" : { },\n  \"judgment\" : null,\n  \"match\" : null,\n  \"service\" : null\n}"
            )
        );
        assert_eq!(
            eval("jsonize(cell.recon.match)", &g, 0, 0).unwrap(),
            CellValue::string(
                "{\n  \"id\" : \"Q42\",\n  \"name\" : \"Douglas Adams\",\n  \"score\" : 87.5,\n  \"types\" : [ \"Q5\" ]\n}"
            )
        );
        // The full matched recon map nests objects inside arrays.
        match eval("jsonize(cell.recon)", &g, 0, 0).unwrap() {
            CellValue::String(s) => {
                assert!(s.starts_with('{'));
                assert!(s.contains("\"judgment\" : \"matched\""), "{s}");
                assert!(s.contains("\"id\" : \"Q42\""), "{s}");
                assert!(s.contains("[ {"), "{s}");
            }
            other => panic!("unexpected {other:?}"),
        }
        // Error values are an evaluation error (documented deviation).
        assert!(eval("jsonize(value)", &dg, 0, 1).is_err());
        // No args is a function-not-found error (Java: EvalError).
        assert!(eval_on("jsonize()", 0, 0).is_err());
    }

    #[test]
    fn parse_json_parses_into_rhai_values() {
        // Scalars; numbers map to FLOAT (documented deviation from
        // Jackson's int/long/double node types).
        assert_eq!(eval_on("parseJson(\"42\")", 0, 0).unwrap(), CellValue::number(42.0));
        assert_eq!(eval_on("parseJson(\"4.5\")", 0, 0).unwrap(), CellValue::number(4.5));
        assert_eq!(
            eval_on("parseJson(\"\\\"hi\\\"\")", 0, 0).unwrap(),
            CellValue::string("hi")
        );
        assert_eq!(eval_on("parseJson(\"true\")", 0, 0).unwrap(), CellValue::Boolean(true));
        assert_eq!(eval_on("parseJson(\"null\")", 0, 0).unwrap(), CellValue::Null);
        // Objects become maps; property access and missing keys.
        assert_eq!(
            eval_on("parseJson(\"{\\\"a\\\": 1, \\\"b\\\": \\\"x\\\"}\").a", 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        assert_eq!(
            eval_on("parseJson(\"{\\\"a\\\": 1}\").b", 0, 0).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            eval_on("type(parseJson(\"{\\\"a\\\":1}\"))", 0, 0).unwrap(),
            CellValue::string("map")
        );
        // Arrays; integral numbers render with a trailing .0 when
        // joined (FLOAT mapping + this engine's float rendering).
        assert_eq!(
            eval_on("parseJson(\"[1, 2, 3]\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("1.0,2.0,3.0")
        );
        assert_eq!(
            eval_on("parseJson(\"[1, 2, 3]\").length()", 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        assert_eq!(
            eval_on("type(parseJson(\"[1]\"))", 0, 0).unwrap(),
            CellValue::string("array")
        );
        // Nested structures.
        assert_eq!(
            eval_on("parseJson(\"{\\\"a\\\": [1, {\\\"b\\\": 2}]}\").a[1].b", 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        // Round-trip through jsonize.
        assert_eq!(
            eval_on("jsonize(parseJson(\"[1, \\\"a\\\", true]\"))", 0, 0).unwrap(),
            CellValue::string("[ 1.0, \"a\", true ]")
        );
        // Malformed JSON is an evaluation error.
        assert!(eval_on("parseJson(\"{bad\")", 0, 0).is_err());
        assert!(eval_on("parseJson(\"\")", 0, 0).is_err());
        assert!(eval_on("parseJson(\"[1,\")", 0, 0).is_err());
        // Null receiver yields null, as ParseJson.java does.
        assert_eq!(
            eval_on("cells[\"nope\"].parseJson()", 0, 0).unwrap(),
            CellValue::Null
        );
        // Non-string receivers are a function-not-found error here
        // (Java toString's them first — documented deviation).
        assert!(eval_on("parseJson(42)", 0, 0).is_err());
    }

    #[test]
    fn range_matches_openrefine_range_tests() {
        // Vectors ported from OpenRefine's RangeTests.java; arrays are
        // joined for compact assertions (elements are INTs).
        // 1-arg string forms.
        assert_eq!(eval_on("range(\"3\").join(\",\")", 0, 0).unwrap(), CellValue::string("0,1,2"));
        assert_eq!(
            eval_on("range(\" 3  \").join(\",\")", 0, 0).unwrap(),
            CellValue::string("0,1,2")
        );
        assert_eq!(
            eval_on("range(\"1, 5\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,2,3,4")
        );
        assert_eq!(
            eval_on("range(\"   1   ,5\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,2,3,4")
        );
        assert_eq!(
            eval_on("range(\"1, 5, 2\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,3")
        );
        assert_eq!(
            eval_on("range(\"5, 1, -1\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("5,4,3,2")
        );
        assert_eq!(
            eval_on("range(\"5, 1, -2\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("5,3")
        );
        // Equal endpoints and wrong direction are EMPTY arrays.
        assert_eq!(eval_on("range(\"1, 1\").join(\",\")", 0, 0).unwrap(), CellValue::string(""));
        assert_eq!(eval_on("range(\"5, 1\").join(\",\")", 0, 0).unwrap(), CellValue::string(""));
        // Zero step is an EMPTY array, not an error (canonical
        // createRange — note this contradicts the intuitive reading).
        assert_eq!(
            eval_on("range(\"1, 5, 0\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("")
        );
        assert_eq!(eval_on("range(1, 5, 0).join(\",\")", 0, 0).unwrap(), CellValue::string(""));
        assert_eq!(eval_on("range(5, 1, 1).join(\",\")", 0, 0).unwrap(), CellValue::string(""));
        assert_eq!(
            eval_on("range(\"1, 5, -1\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("")
        );
        // 1-arg numbers; range(0) is empty.
        assert_eq!(eval_on("range(0).join(\",\")", 0, 0).unwrap(), CellValue::string(""));
        assert_eq!(
            eval_on("range(5).join(\",\")", 0, 0).unwrap(),
            CellValue::string("0,1,2,3,4")
        );
        // 1-arg integral double: upstream quirk — empty array (the
        // parsed value is never passed to createRange in Range.java).
        assert_eq!(eval_on("range(5.0).join(\",\")", 0, 0).unwrap(), CellValue::string(""));
        // 2-arg forms, including mixed string/number combinations.
        assert_eq!(
            eval_on("range(1, 5).join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,2,3,4")
        );
        assert_eq!(
            eval_on("range(\"1\", \"5\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,2,3,4")
        );
        assert_eq!(
            eval_on("range(1, \"5\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,2,3,4")
        );
        assert_eq!(
            eval_on("range(\"1\", 5).join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,2,3,4")
        );
        assert_eq!(
            eval_on("range(\"1, 5\", 2).join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,3")
        );
        assert_eq!(
            eval_on("range(1, \"5, 2\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,3")
        );
        assert_eq!(
            eval_on("range(\"-1\", \"5, 2\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("-1,1,3")
        );
        assert_eq!(
            eval_on("range(\"1\", \"-5, -2\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,-1,-3")
        );
        assert_eq!(
            eval_on("range(\"-1\", \"5, 10\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("-1")
        );
        assert_eq!(
            eval_on("range(\"1\", \"-5, -10\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("1")
        );
        assert_eq!(
            eval_on("range(-1, 5).join(\",\")", 0, 0).unwrap(),
            CellValue::string("-1,0,1,2,3,4")
        );
        assert_eq!(eval_on("range(5, 1).join(\",\")", 0, 0).unwrap(), CellValue::string(""));
        assert_eq!(
            eval_on("range(\"-1\", \"1\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("-1,0")
        );
        // Integral doubles in the 2-arg form convert via intValue
        // (unlike the 1-arg quirk).
        assert_eq!(
            eval_on("range(1.0, 5.0).join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,2,3,4")
        );
        // 2-arg combined-string forms.
        assert_eq!(
            eval_on("range(\"-1, 5\", \"1\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("-1,0,1,2,3,4")
        );
        assert_eq!(
            eval_on("range(\"1, -5\", \"-1\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,0,-1,-2,-3,-4")
        );
        assert_eq!(
            eval_on("range(\"-1, 5\", \"0\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("")
        );
        // 3-arg forms.
        assert_eq!(
            eval_on("range(1, 5, 1).join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,2,3,4")
        );
        assert_eq!(
            eval_on("range(1, 5, 2).join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,3")
        );
        assert_eq!(
            eval_on("range(5, 1, -1).join(\",\")", 0, 0).unwrap(),
            CellValue::string("5,4,3,2")
        );
        assert_eq!(
            eval_on("range(5, 1, -2).join(\",\")", 0, 0).unwrap(),
            CellValue::string("5,3")
        );
        assert_eq!(
            eval_on("range(\"1\", \"5\", \"2\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("1,3")
        );
        assert_eq!(
            eval_on("range(\"5\", 1, -2).join(\",\")", 0, 0).unwrap(),
            CellValue::string("5,3")
        );
        assert_eq!(
            eval_on("range(1, 5, \"-2\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("")
        );
        assert_eq!(
            eval_on("range(\"-1\", \"5\", \"1\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("-1,0,1,2,3,4")
        );
        // The size cap is an evaluation error (Java would OOM).
        assert!(eval_on("range(0, 200000)", 0, 0).is_err());
        // Invalid arguments are evaluation errors (RangeTests.java).
        for expr in [
            "range()",
            "range(\"\")",
            "range(\"1, 2, 3, 4\")",
            "range(\"1, 2, 3\", \"4\")",
            "range(\"1\", \"2, 3, 4\")",
            "range(\"1, 2\", \"3\", \"4\")",
            "range(1, 2, 3, 4)",
            "range(\"null\")",
            "range(\"a\")",
            "range(\"1,\")",
            "range(\",\")",
            "range(\",2\")",
            "range(\"1.5\")",
            "range(\",12.3, 2\")",
            "range(\"1\", \"\")",
            "range(\"\", \"1\")",
            "range(\"1,\", \"2\")",
            "range(\"1\", \"2,\")",
            "range(\"1.5\", \"3\")",
            "range(\"1\", \"3.5\")",
            "range(\"\", \"\", \"\")",
            "range(\"1\", \"\", \"\")",
            "range(\"1\", \"2\", \"\")",
            "range(\"1,\", \"2\", \"1\")",
            "range(\"1\", \"2\", \"1,\")",
            "range(\"1.5\", \"3\", \"1\")",
            "range(1.2)",
            "range(1.2, 4.5)",
            "range(1.2, 5, 3)",
            "range(1, \"\")",
            "range(\"\", 1)",
            "range(1, \"a\")",
            "range(\"a\", 1)",
            "range(1.5, \"2\", 1)",
            "range(cells[\"nope\"])",
            "range(cells[\"nope\"], 5)",
        ] {
            assert!(eval_on(expr, 0, 0).is_err(), "expected error for {expr}");
        }
    }

    #[test]
    fn multinomial_matches_java_semantics() {
        // multinomial(n) == n!/n! == 1.
        assert_eq!(eval_on("multinomial(5)", 0, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("multinomial(0)", 0, 0).unwrap(), CellValue::number(1.0));
        // multinomial(a, b) == binomial(a + b, a).
        assert_eq!(eval_on("multinomial(2, 3)", 0, 0).unwrap(), CellValue::number(10.0));
        assert_eq!(eval_on("multinomial(3, 2)", 0, 0).unwrap(), CellValue::number(10.0));
        assert_eq!(eval_on("multinomial(1, 1)", 0, 0).unwrap(), CellValue::number(2.0));
        // 6! / (1! 2! 3!) = 60.
        assert_eq!(eval_on("multinomial(1, 2, 3)", 0, 0).unwrap(), CellValue::number(60.0));
        // FLOAT args go through Java's intValue() (truncation).
        assert_eq!(
            eval_on("multinomial(2.0, 3.0)", 0, 0).unwrap(),
            CellValue::number(10.0)
        );
        assert_eq!(
            eval_on("multinomial(2.9, 3.1)", 0, 0).unwrap(),
            CellValue::number(10.0)
        );
        // C(40, 20) = 137846528820 fits a long exactly.
        assert_eq!(
            eval_on("multinomial(20, 20)", 0, 0).unwrap(),
            CellValue::number(137846528820.0)
        );
        // Results beyond Long.MAX_VALUE are an error (Java throws
        // ArithmeticException).
        assert!(eval_on("multinomial(40, 40)", 0, 0).is_err());
        assert!(eval_on("multinomial(100, 100)", 0, 0).is_err());
        // Negative args error (Guava's factorial rejects them).
        assert!(eval_on("multinomial(-1, 2)", 0, 0).is_err());
        // Non-number args error (Java: EvalError naming the param).
        assert!(eval_on("multinomial(2, \"x\")", 0, 0).is_err());
        assert!(eval_on("multinomial(cells[\"nope\"])", 0, 0).is_err());
        // 0 args and 4+ args are function-not-found here (Java:
        // EvalError for 0 args; variadic beyond — documented
        // deviation).
        assert!(eval_on("multinomial()", 0, 0).is_err());
        assert!(eval_on("multinomial(1, 1, 1, 1)", 0, 0).is_err());
    }

    #[test]
    fn escape_and_unescape_html() {
        assert_eq!(
            eval_on(r#""a < b & \"c\"".escape("html")"#, 0, 0).unwrap(),
            CellValue::string("a &lt; b &amp; &quot;c&quot;")
        );
        assert_eq!(
            eval_on(r#""a &lt; b &amp; &quot;c&quot;".unescape("html")"#, 0, 0).unwrap(),
            CellValue::string("a < b & \"c\"")
        );
        // Named and numeric entities, including multibyte characters.
        assert_eq!(
            eval_on(r#""&eacute;&nbsp;&#65;&#x42;".unescape("html")"#, 0, 0).unwrap(),
            CellValue::string("é\u{a0}AB")
        );
        // Unknown entities and unterminated references pass through.
        assert_eq!(
            eval_on(r#""&nope; &amp".unescape("html")"#, 0, 0).unwrap(),
            CellValue::string("&nope; &amp")
        );
        // Mode names are case-insensitive; unknown modes error.
        assert_eq!(
            eval_on(r#""<".escape("HTML")"#, 0, 0).unwrap(),
            CellValue::string("&lt;")
        );
        assert!(matches!(
            eval_on(r#""x".escape("yaml")"#, 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert!(matches!(
            eval_on(r#""x".unescape("yaml")"#, 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        // Null and error receivers propagate.
        assert_eq!(
            eval_on("cells[\"nope\"].escape(\"html\")", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.unescape(\"html\")", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    #[test]
    fn escape_and_unescape_other_modes() {
        // xml escapes the five predefined entities.
        assert_eq!(
            eval_on(r#""a < b & 'c'".escape("xml")"#, 0, 0).unwrap(),
            CellValue::string("a &lt; b &amp; &apos;c&apos;")
        );
        assert_eq!(
            eval_on(r#""&lt;&gt;&amp;&quot;&apos;&#65;".unescape("xml")"#, 0, 0).unwrap(),
            CellValue::string("<>&\"'A")
        );
        // csv quotes only when needed and undoubles internal quotes.
        assert_eq!(
            eval_on(r#""a,b".escape("csv")"#, 0, 0).unwrap(),
            CellValue::string("\"a,b\"")
        );
        assert_eq!(
            eval_on(r#""ab".escape("csv")"#, 0, 0).unwrap(),
            CellValue::string("ab")
        );
        assert_eq!(
            eval_on(r#""say \"hi\"".escape("csv")"#, 0, 0).unwrap(),
            CellValue::string("\"say \"\"hi\"\"\"")
        );
        assert_eq!(
            eval_on(r#""\"a,b\"".unescape("csv")"#, 0, 0).unwrap(),
            CellValue::string("a,b")
        );
        // url: form encoding (space -> '+') and decoding.
        assert_eq!(
            eval_on(r#""a b&c=d".escape("url")"#, 0, 0).unwrap(),
            CellValue::string("a+b%26c%3Dd")
        );
        assert_eq!(
            eval_on(r#""a+b%26c%3Dd".unescape("url")"#, 0, 0).unwrap(),
            CellValue::string("a b&c=d")
        );
        // Multibyte characters percent-encode as UTF-8 bytes.
        assert_eq!(
            eval_on(r#""é".escape("url")"#, 0, 0).unwrap(),
            CellValue::string("%C3%A9")
        );
        // A malformed % sequence is an evaluation error.
        assert!(matches!(
            eval_on(r#""100%".unescape("url")"#, 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        // javascript: named escapes and \uXXXX.
        assert_eq!(
            eval_on(r#""a'b\"c\\d/e\nf".escape("javascript")"#, 0, 0).unwrap(),
            CellValue::string(r#"a\'b\"c\\d\/e\nf"#)
        );
        assert_eq!(
            eval_on(r#""a\\'b\\u00e9c".unescape("javascript")"#, 0, 0).unwrap(),
            CellValue::string("a'béc")
        );
        // Characters beyond the BMP escape as a surrogate pair and
        // recombine on unescape.
        assert_eq!(
            eval_on(r#""😀".escape("javascript")"#, 0, 0).unwrap(),
            CellValue::string(r#"\ud83d\ude00"#)
        );
        assert_eq!(
            eval_on(r#""\\uD83D\\uDE00".unescape("javascript")"#, 0, 0).unwrap(),
            CellValue::string("😀")
        );
    }

    #[test]
    fn normalize_folds_diacritics_to_ascii() {
        assert_eq!(
            eval_on("\"Émile Zolá\".normalize()", 0, 0).unwrap(),
            CellValue::string("Emile Zola")
        );
        // Vietnamese (Latin Extended Additional).
        assert_eq!(
            eval_on("\"Nguyễn Văn\".normalize()", 0, 0).unwrap(),
            CellValue::string("Nguyen Van")
        );
        // Ligatures and compatibility forms fold.
        assert_eq!(
            eval_on("\"\u{fb01}le\".normalize()", 0, 0).unwrap(),
            CellValue::string("file")
        );
        assert_eq!(
            eval_on("\"\u{132}\".normalize()", 0, 0).unwrap(),
            CellValue::string("IJ")
        );
        // Characters without a decomposition pass through unchanged,
        // exactly like OpenRefine's NFKD-based normalize.
        assert_eq!(
            eval_on("\"æ ø ß\".normalize()", 0, 0).unwrap(),
            CellValue::string("æ ø ß")
        );
        // Null and error receivers propagate.
        assert_eq!(
            eval_on("cells[\"nope\"].normalize()", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.normalize()", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    #[test]
    fn normalize_with_form_parameter_issue_7430() {
        let g = sample_grid();
        // BEYOND-PARITY addition per OpenRefine issue #7430 (master's
        // normalize takes exactly one argument): raw Unicode
        // normalization forms via the unicode-normalization crate,
        // with NO diacritics filter (unlike the one-arg form).
        // NFC composes: "e" + U+0301 combining acute -> U+00E9.
        assert_eq!(
            eval("\"e\u{301}\".normalize(\"nfc\")", &g, 0, 0).unwrap(),
            CellValue::string("\u{e9}")
        );
        // NFD decomposes: U+00E9 -> "e" + U+0301 (the combining mark
        // is KEPT — no filter, unlike normalize("...")).
        assert_eq!(
            eval("\"\u{e9}\".normalize(\"nfd\")", &g, 0, 0).unwrap(),
            CellValue::string("e\u{301}")
        );
        // NFKC compatibility-composes: U+FB01 (fi ligature) -> "fi".
        assert_eq!(
            eval("\"\u{fb01}\".normalize(\"nfkc\")", &g, 0, 0).unwrap(),
            CellValue::string("fi")
        );
        // NFKD compatibility-decomposes: U+2460 (circled digit one)
        // -> "1".
        assert_eq!(
            eval("\"\u{2460}\".normalize(\"nfkd\")", &g, 0, 0).unwrap(),
            CellValue::string("1")
        );
        // Form names are case-insensitive (as the issue proposes).
        assert_eq!(
            eval("\"e\u{301}\".normalize(\"NFC\")", &g, 0, 0).unwrap(),
            CellValue::string("\u{e9}")
        );
        // An unknown form is an evaluation error.
        assert!(eval("\"x\".normalize(\"nfcx\")", &g, 0, 0).is_err());
        // Null receiver yields null; an error value propagates.
        assert_eq!(
            eval("normalize(null, \"nfc\")", &g, 0, 0).unwrap(),
            CellValue::Null
        );
        let dg = date_grid();
        assert_eq!(
            eval("value.normalize(\"nfd\")", &dg, 0, 1).unwrap(),
            CellValue::error("boom")
        );
        // The one-argument form is unchanged (backward compatible).
        assert_eq!(
            eval("\"\u{e9}\".normalize()", &g, 0, 0).unwrap(),
            CellValue::string("e")
        );
    }

    #[test]
    fn to_number_parses_strings() {
        // Integral strings parse as integers (Java Long semantics).
        assert_eq!(
            eval_on("\"42\".toNumber()", 0, 0).unwrap(),
            CellValue::number(42.0)
        );
        assert_eq!(
            eval_on("\"4.5\".toNumber()", 0, 0).unwrap(),
            CellValue::number(4.5)
        );
        // Java's double parser trims surrounding whitespace.
        assert_eq!(
            eval_on("\" 42 \".toNumber()", 0, 0).unwrap(),
            CellValue::number(42.0)
        );
        // Numbers pass through unchanged.
        assert_eq!(
            eval_on("value.toNumber()", 0, 1).unwrap(),
            CellValue::number(30.0)
        );
        assert_eq!(eval_on("toNumber(7)", 0, 0).unwrap(), CellValue::number(7.0));
        // Unparseable input is an evaluation error.
        assert!(matches!(
            eval_on("\"abc\".toNumber()", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert!(matches!(
            eval_on("\"\".toNumber()", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        // Null and error receivers propagate.
        assert_eq!(
            eval_on("cells[\"nope\"].toNumber()", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.toNumber()", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    #[test]
    fn get_and_slice_on_strings() {
        // get(s, from) returns the single character at from.
        assert_eq!(
            eval_on("\"profound\".get(3)", 0, 0).unwrap(),
            CellValue::string("f")
        );
        // Negative indices count from the end.
        assert_eq!(
            eval_on("\"profound\".get(-1)", 0, 0).unwrap(),
            CellValue::string("d")
        );
        // get(s, from, to) is a clamped substring.
        assert_eq!(
            eval_on("\"profound\".get(2, 4)", 0, 0).unwrap(),
            CellValue::string("of")
        );
        // Indices clamp instead of erroring (OpenRefine Get.java).
        assert_eq!(
            eval_on("\"abc\".get(2, 99)", 0, 0).unwrap(),
            CellValue::string("c")
        );
        assert_eq!(
            eval_on("\"abc\".get(-99, 1)", 0, 0).unwrap(),
            CellValue::string("a")
        );
        // The single-character form at/past the end is an error
        // (Java's substring(start, start + 1) throws).
        assert!(matches!(
            eval_on("\"abc\".get(3)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        assert!(matches!(
            eval_on("\"abc\".get(99)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        // slice on strings is identical to substring.
        assert_eq!(
            eval_on("\"profound\".slice(3)", 0, 0).unwrap(),
            CellValue::string("found")
        );
        assert_eq!(
            eval_on("\"profound\".slice(2, 4)", 0, 0).unwrap(),
            CellValue::string("of")
        );
        assert!(matches!(
            eval_on("\"abc\".slice(10)", 0, 0).unwrap_err(),
            RefineError::Expression(_)
        ));
        // Null receivers propagate through the new overloads.
        assert_eq!(eval_on("cells[\"nope\"].get(0)", 0, 0).unwrap(), CellValue::Null);
        assert_eq!(
            eval_on("cells[\"nope\"].get(0, 1)", 0, 0).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            eval_on("cells[\"nope\"].slice(0)", 0, 0).unwrap(),
            CellValue::Null
        );
        // Array and map get still work.
        assert_eq!(
            eval_on("[\"a\", \"b\"].get(1)", 0, 0).unwrap(),
            CellValue::string("b")
        );
        assert_eq!(
            eval_on("cells.get(\"name\")", 0, 0).unwrap(),
            CellValue::string(" Alice")
        );
    }

    // abs round floor ceil follow java semantics
    #[test]
    fn abs_round_floor_ceil_follow_java() {
        assert_eq!(eval_on("abs(-3)", 0, 0).unwrap(), CellValue::number(3.0));
        assert_eq!(eval_on("abs(-3.5)", 0, 0).unwrap(), CellValue::number(3.5));
        assert_eq!(eval_on("value.abs()", 0, 1).unwrap(), CellValue::number(30.0));
        // Java Math.round: half towards positive infinity.
        assert_eq!(eval_on("round(3.7)", 0, 0).unwrap(), CellValue::number(4.0));
        assert_eq!(eval_on("round(-3.7)", 0, 0).unwrap(), CellValue::number(-4.0));
        assert_eq!(eval_on("round(2.5)", 0, 0).unwrap(), CellValue::number(3.0));
        assert_eq!(eval_on("round(-2.5)", 0, 0).unwrap(), CellValue::number(-2.0));
        assert_eq!(eval_on("round(3)", 0, 0).unwrap(), CellValue::number(3.0));
        // floor/ceil return Java longs.
        assert_eq!(eval_on("floor(3.7)", 0, 0).unwrap(), CellValue::number(3.0));
        assert_eq!(eval_on("floor(-3.7)", 0, 0).unwrap(), CellValue::number(-4.0));
        assert_eq!(eval_on("ceil(3.7)", 0, 0).unwrap(), CellValue::number(4.0));
        assert_eq!(eval_on("ceil(-3.7)", 0, 0).unwrap(), CellValue::number(-3.0));
        assert_eq!(eval_on("floor(3)", 0, 0).unwrap(), CellValue::number(3.0));
        // Error receivers propagate.
        let g = date_grid();
        assert_eq!(eval("value.abs()", &g, 0, 1).unwrap(), CellValue::error("boom"));
        assert_eq!(
            eval("value.round()", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    #[test]
    fn min_max_are_binary_and_nan_propagating() {
        assert_eq!(eval_on("min(3, 1)", 0, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("max(3, 1)", 0, 0).unwrap(), CellValue::number(3.0));
        assert_eq!(eval_on("min(3.5, 1)", 0, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("max(3, 1.5)", 0, 0).unwrap(), CellValue::number(3.0));
        assert_eq!(
            eval_on("min(value, 25)", 0, 1).unwrap(),
            CellValue::number(25.0)
        );
        // Java Math.min/Math.max propagate NaN (Rust's f64::min
        // would ignore it).
        match eval_on("min(0.0 / 0.0, 1)", 0, 0).unwrap() {
            CellValue::Number(n) => assert!(n.is_nan(), "expected NaN, got {n}"),
            other => panic!("expected a number, got {other:?}"),
        }
        match eval_on("max(1, 0.0 / 0.0)", 0, 0).unwrap() {
            CellValue::Number(n) => assert!(n.is_nan(), "expected NaN, got {n}"),
            other => panic!("expected a number, got {other:?}"),
        }
        // Error receivers propagate.
        let g = date_grid();
        assert_eq!(
            eval("value.min(1)", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    #[test]
    fn pow_sqrt_log_ln_exp() {
        // OpenRefine's documented examples.
        eval_approx("pow(2, 3)", 8.0);
        eval_approx("pow(3, 2)", 9.0);
        eval_approx("pow(2, 0.5)", std::f64::consts::SQRT_2);
        assert_eq!(eval_on("sqrt(16)", 0, 0).unwrap(), CellValue::number(4.0));
        assert_eq!(
            eval_on("sqrt(2.25)", 0, 0).unwrap(),
            CellValue::number(1.5)
        );
        // log is base 10, ln is natural (OpenRefine's Log/Ln).
        eval_approx("log(100)", 2.0);
        assert_eq!(eval_on("ln(1)", 0, 0).unwrap(), CellValue::number(0.0));
        assert_eq!(eval_on("exp(0)", 0, 0).unwrap(), CellValue::number(1.0));
        eval_approx("exp(1)", std::f64::consts::E);
        // Method form on cell values (row 0, column 1 holds the number
        // 30; OpenRefine's Pow requires Number arguments, so the string
        // cell at column 0 would be an evaluation error there too).
        match eval_on("value.pow(2)", 0, 1).unwrap() {
            CellValue::Number(n) => assert!((n - 900.0).abs() < 1e-9, "got {n}"),
            other => panic!("expected a number, got {other:?}"),
        }
        // Error receivers propagate.
        let g = date_grid();
        assert_eq!(
            eval("value.sqrt()", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
        assert_eq!(
            eval("value.log()", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    #[test]
    fn sum_and_in_array() {
        // OpenRefine's documented example.
        assert_eq!(
            eval_on("[2, 1, 0, 3].sum()", 0, 0).unwrap(),
            CellValue::number(6.0)
        );
        // Non-numeric elements are ignored (OpenRefine's Sum).
        assert_eq!(
            eval_on("[\"a\", 1, true, 2.5].sum()", 0, 0).unwrap(),
            CellValue::number(3.5)
        );
        assert_eq!(eval_on("[].sum()", 0, 0).unwrap(), CellValue::number(0.0));
        assert_eq!(
            eval_on("cells[\"nope\"].sum()", 0, 0).unwrap(),
            CellValue::Null
        );
        // inArray: string membership, no type conversion.
        assert_eq!(
            eval_on("[\"a\", \"b\"].inArray(\"b\")", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            eval_on("[\"a\", \"b\"].inArray(\"c\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        // No type conversion: the number 3 does not match "3".
        assert_eq!(
            eval_on("[1, 2, 3].inArray(\"3\")", 0, 0).unwrap(),
            CellValue::Boolean(false)
        );
        assert_eq!(
            eval_on("cells[\"nope\"].inArray(\"x\")", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.inArray(\"x\")", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    // ----- Batch 2: forNonBlank control -----------------------------------

    // for non blank rewriter emits lazy if expression
    #[test]
    fn non_blank_rewriter_emits_lazy_if_expr() {
        assert_eq!(
            rw_ctrl("forNonBlank(a, v, x, y)").unwrap(),
            "({ let __grel_nb = (a); if grel_is_non_blank(__grel_nb) { let v = __grel_nb; (x) } else { (y) } })"
        );
        // Malformed shapes (wrong arity, non-identifier variable) are
        // left unrewritten so rhai reports a natural error.
        assert_eq!(
            rw_ctrl("forNonBlank(a, 1, x, y)").unwrap(),
            "forNonBlank(a, 1, x, y)"
        );
        assert_eq!(
            rw_ctrl("forNonBlank(a, v, x)").unwrap(),
            "forNonBlank(a, v, x)"
        );
    }

    #[test]
    fn for_non_blank_binds_only_when_non_blank() {
        // Non-blank string: v is bound to o.
        assert_eq!(
            eval_on("forNonBlank(\"x\", v, v + \"!\", \"blank\")", 0, 0).unwrap(),
            CellValue::string("x!")
        );
        // Empty string is blank.
        assert_eq!(
            eval_on("forNonBlank(\"\", v, v + \"!\", \"blank\")", 0, 0).unwrap(),
            CellValue::string("blank")
        );
        // A whitespace-only string is NOT blank (isNonBlankData checks
        // length, not trim) — verified against ExpressionUtils.
        assert_eq!(
            eval_on("forNonBlank(\"  \", v, \"nb\", \"b\")", 0, 0).unwrap(),
            CellValue::string("nb")
        );
        // Numbers (including 0) are non-blank.
        assert_eq!(
            eval_on("forNonBlank(0, v, v + 1, \"blank\")", 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        // Null is blank.
        assert_eq!(
            eval_on("forNonBlank(cells[\"nope\"], v, \"nb\", \"b\")", 0, 0).unwrap(),
            CellValue::string("b")
        );
        // Error values are blank.
        let g = date_grid();
        assert_eq!(
            eval("forNonBlank(value, v, \"nb\", \"b\")", &g, 0, 1).unwrap(),
            CellValue::string("b")
        );
        // The else branch does not see the control's binding; an outer
        // binding of the same name stays visible in both branches.
        assert_eq!(
            eval_on("with(\"outer\", v, forNonBlank(\"inner\", v, v, v))", 0, 0).unwrap(),
            CellValue::string("inner")
        );
        assert_eq!(
            eval_on("with(\"outer\", v, forNonBlank(\"\", v, \"nb\", v))", 0, 0).unwrap(),
            CellValue::string("outer")
        );
        // Malformed calls are evaluation errors.
        assert!(eval_on("forNonBlank(\"x\", 1, \"a\", \"b\")", 0, 0).is_err());
        assert!(eval_on("forNonBlank(\"x\", v, \"a\")", 0, 0).is_err());
    }

    // ----- Batch 2: smartSplit --------------------------------------------

    // smart split guesses and honors separators
    #[test]
    fn smart_split_guesses_and_honors_seps() {
        // Comma guess (OpenRefine SmartSplitTests).
        assert_eq!(
            eval_on(
                "\"teststring1,teststring2,teststring3,teststring4\".smartSplit().join(\"|\")",
                0,
                0
            )
            .unwrap(),
            CellValue::string("teststring1|teststring2|teststring3|teststring4")
        );
        // Tab guess wins when the string contains a tab.
        assert_eq!(
            eval_on("\"a\\tb\\tc\".smartSplit().join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a|b|c")
        );
        // Explicit single-char, space and multi-char separators.
        assert_eq!(
            eval_on("\"a#b#c\".smartSplit(\"#\").join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a|b|c")
        );
        assert_eq!(
            eval_on("\"a b c\".smartSplit(\" \").join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a|b|c")
        );
        assert_eq!(
            eval_on(
                "\"teststring1#@$teststring2#@$teststring3#@$teststring4\".smartSplit(\"#@$\").join(\"|\")",
                0,
                0
            )
            .unwrap(),
            CellValue::string("teststring1|teststring2|teststring3|teststring4")
        );
    }

    #[test]
    fn smart_split_honors_quoted_sections() {
        // A quoted section may contain the delimiter.
        assert_eq!(
            eval_on("\"a,\\\"b,c\\\",d\".smartSplit(\",\").join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a|b,c|d")
        );
        // "" inside quotes is an escaped quote.
        assert_eq!(
            eval_on("\"\\\"a\\\"\\\"b\\\",c\".smartSplit(\",\").join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a\"b|c")
        );
        // Whitespace is preserved (no trimming).
        assert_eq!(
            eval_on("\" a , b \".smartSplit(\",\").join(\"|\")", 0, 0).unwrap(),
            CellValue::string(" a | b ")
        );
        // Empty separator errors; null and error receivers follow the
        // standard overloads.
        assert!(eval_on("\"a,b\".smartSplit(\"\")", 0, 0).is_err());
        assert_eq!(
            eval_on("cells[\"nope\"].smartSplit()", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.smartSplit()", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    // ----- Batch 2: partition / rpartition --------------------------------

    #[test]
    fn partition_splits_around_first_occurrence() {
        // OpenRefine docs example.
        assert_eq!(
            eval_on("\"internationalization\".partition(\"nation\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("inter,nation,alization")
        );
        assert_eq!(
            eval_on("\"internationalization\".partition(\"nation\", true).join(\",\")", 0, 0).unwrap(),
            CellValue::string("inter,alization")
        );
        // Not found: [s, "", ""] or [s, ""] when omitting.
        assert_eq!(
            eval_on("\"abc\".partition(\"x\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("abc,,")
        );
        assert_eq!(
            eval_on("\"abc\".partition(\"x\", true).join(\",\")", 0, 0).unwrap(),
            CellValue::string("abc,")
        );
        // Empty fragment: indexOf("") == 0.
        assert_eq!(
            eval_on("\"abc\".partition(\"\").join(\",\")", 0, 0).unwrap(),
            CellValue::string(",,abc")
        );
        // Null and error receivers.
        assert_eq!(
            eval_on("cells[\"nope\"].partition(\"x\")", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.partition(\"x\")", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    #[test]
    fn rpartition_splits_around_last_occurrence() {
        // OpenRefine docs example.
        assert_eq!(
            eval_on("\"parallel\".rpartition(\"a\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("par,a,llel")
        );
        assert_eq!(
            eval_on("\"parallel\".rpartition(\"z\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("parallel,,")
        );
        // Empty fragment: lastIndexOf("") == len.
        assert_eq!(
            eval_on("\"abc\".rpartition(\"\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("abc,,")
        );
    }

    // ----- Batch 2: replaceEach -------------------------------------------

    // replace each matches openrefine test vectors
    #[test]
    fn repl_each_match_openrefine_test_vectors() {
        // All expected values verified against OpenRefine's
        // ReplaceEachTest (canonical GitHub sources).
        assert_eq!(
            eval_on(
                "\"abcdefghijklmnopqrstuvwxyz\".replaceEach([\"a\",\"e\",\"i\",\"o\",\"u\"], \"A\")",
                0,
                0
            )
            .unwrap(),
            CellValue::string("AbcdAfghAjklmnApqrstAvwxyz")
        );
        assert_eq!(
            eval_on(
                "\"abcdefghijklmnopqrstuvwxyz\".replaceEach([\"a\",\"e\",\"i\",\"o\",\"u\"], [\"A\"])",
                0,
                0
            )
            .unwrap(),
            CellValue::string("AbcdAfghAjklmnApqrstAvwxyz")
        );
        assert_eq!(
            eval_on(
                "\"abcdefghijklmnopqrstuvwxyz\".replaceEach([\"a\",\"e\",\"i\",\"o\",\"u\"], [\"A\",\"E\",\"I\",\"O\",\"U\"])",
                0,
                0
            )
            .unwrap(),
            CellValue::string("AbcdEfghIjklmnOpqrstUvwxyz")
        );
        // Shorter replace array: the WHOLE array is filled with its
        // last element (OpenRefine quirk, verified in ReplaceEachTest).
        assert_eq!(
            eval_on(
                "\"abcdefghijklmnopqrstuvwxyz\".replaceEach([\"a\",\"e\",\"i\",\"o\",\"u\"], [\"A\",\"E\",\"I\"])",
                0,
                0
            )
            .unwrap(),
            CellValue::string("IbcdIfghIjklmnIpqrstIvwxyz")
        );
        // Docs example.
        assert_eq!(
            eval_on(
                "\"The cow jumps over the moon and moos\".replaceEach([\"th\",\"moo\"],[\"ex\",\"mee\"])",
                0,
                0
            )
            .unwrap(),
            CellValue::string("The cow jumps over exe meen and mees")
        );
        // Number elements render Java-style.
        assert_eq!(
            eval_on("\"123456789\".replaceEach([1,2,3],[6,7,8])", 0, 0).unwrap(),
            CellValue::string("678456789")
        );
        assert_eq!(
            eval_on("\"1.52.53.5456789\".replaceEach([1.5,2.5,3.5],[6.0,7.0,8.0])", 0, 0).unwrap(),
            CellValue::string("6.07.08.0456789")
        );
        // Null elements render as "".
        assert_eq!(
            eval_on(
                "\"abcdefg\".replaceEach([\"a\",\"b\",\"c\"],[\"A\",\"\",cells[\"nope\"]])",
                0,
                0
            )
            .unwrap(),
            CellValue::string("Adefg")
        );
    }

    #[test]
    fn replace_each_repeats_until_convergence() {
        // commons-lang3 javadoc examples: repeated replacement.
        assert_eq!(
            eval_on("\"abcde\".replaceEach([\"ab\",\"d\"],[\"d\",\"t\"])", 0, 0).unwrap(),
            CellValue::string("tcte")
        );
        assert_eq!(
            eval_on("\"abcde\".replaceEach([\"ab\",\"d\"],[\"w\",\"t\"])", 0, 0).unwrap(),
            CellValue::string("wcte")
        );
        // Oscillating rules exhaust the 6-pass budget -> error.
        assert!(eval_on("\"abcde\".replaceEach([\"ab\",\"d\"],[\"d\",\"ab\"])", 0, 0).is_err());
        // A self-replacement still counts as a replacement (Java
        // detects convergence by reference equality), so it also
        // exhausts the budget and errors.
        assert!(eval_on("\"a\".replaceEach([\"a\"],[\"a\"])", 0, 0).is_err());
        // Replace array longer than search array -> error.
        assert!(eval_on("\"abc\".replaceEach([\"a\"],[\"A\",\"B\"])", 0, 0).is_err());
        // Empty replace array with non-empty search -> error.
        assert!(eval_on("\"abc\".replaceEach([\"a\"],[])", 0, 0).is_err());
        // Earliest match wins; ties go to the lowest rule index.
        assert_eq!(
            eval_on("\"aba\".replaceEach([\"a\",\"ab\"],[\"X\",\"Y\"])", 0, 0).unwrap(),
            CellValue::string("XbX")
        );
        // Null and error receivers.
        assert_eq!(
            eval_on("cells[\"nope\"].replaceEach([\"a\"],[\"b\"])", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.replaceEach([\"a\"],[\"b\"])", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    // ----- Batch 2: date functions ----------------------------------------

    #[test]
    fn date_part_supports_openrefine_units() {
        let g = date_grid();
        // 2026-12-20 is a Sunday; weekday names are uppercase like
        // Java's DayOfWeek.name().
        assert_eq!(
            eval("value.datePart(\"weekday\")", &g, 0, 0).unwrap(),
            CellValue::string("SUNDAY")
        );
        assert_eq!(
            eval("toDate(\"1970-01-01\").datePart(\"weekday\")", &g, 0, 0).unwrap(),
            CellValue::string("THURSDAY")
        );
        // Epoch millis.
        assert_eq!(
            eval("value.datePart(\"time\")", &g, 0, 0).unwrap(),
            CellValue::number(1797781698000.0)
        );
        assert_eq!(
            eval("toDate(\"1970-01-01T00:00:00Z\").datePart(\"time\")", &g, 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        assert_eq!(
            eval("toDate(\"2000-02-29T12:00:00Z\").datePart(\"time\")", &g, 0, 0).unwrap(),
            CellValue::number(951825600000.0)
        );
        // Week of month (weeks start Sunday, minimal days 1).
        assert_eq!(
            eval("value.datePart(\"week\")", &g, 0, 0).unwrap(),
            CellValue::number(4.0)
        );
        assert_eq!(
            eval("toDate(\"2026-12-01\").datePart(\"week\")", &g, 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        assert_eq!(
            eval("toDate(\"2026-12-06\").datePart(\"week\")", &g, 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        assert_eq!(
            eval("toDate(\"2026-01-01\").datePart(\"week\")", &g, 0, 0).unwrap(),
            CellValue::number(1.0)
        );
        assert_eq!(
            eval("toDate(\"2026-01-04\").datePart(\"week\")", &g, 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        // Short unit forms.
        assert_eq!(
            eval("value.datePart(\"h\")", &g, 0, 0).unwrap(),
            CellValue::number(15.0)
        );
        assert_eq!(
            eval("value.datePart(\"min\")", &g, 0, 0).unwrap(),
            CellValue::number(48.0)
        );
        assert_eq!(
            eval("value.datePart(\"sec\")", &g, 0, 0).unwrap(),
            CellValue::number(18.0)
        );
        assert_eq!(
            eval("value.datePart(\"d\")", &g, 0, 0).unwrap(),
            CellValue::number(20.0)
        );
        // Sub-second units are unsupported (second precision). In
        // OpenRefine the capital "S" means MILLISECONDS (lowercase
        // "s" means seconds), so "S" errors here rather than silently
        // meaning seconds; units are matched case-sensitively, exactly
        // like DatePart.java.
        assert!(eval("value.datePart(\"ms\")", &g, 0, 0).is_err());
        assert!(eval("value.datePart(\"milliseconds\")", &g, 0, 0).is_err());
        assert!(eval("value.datePart(\"S\")", &g, 0, 0).is_err());
        assert!(eval("value.datePart(\"nanos\")", &g, 0, 0).is_err());
        assert!(eval("value.datePart(\"n\")", &g, 0, 0).is_err());
        // Lowercase "s" is seconds, as in OpenRefine.
        assert_eq!(
            eval("value.datePart(\"s\")", &g, 0, 0).unwrap(),
            CellValue::number(18.0)
        );
        // Wrong casing is an unknown-unit error, as in OpenRefine.
        assert!(eval("value.datePart(\"Year\")", &g, 0, 0).is_err());
        assert!(eval("value.datePart(\"WEEKDAY\")", &g, 0, 0).is_err());
        assert!(eval("value.datePart(\"Hours\")", &g, 0, 0).is_err());
    }

    #[test]
    fn inc_adds_with_java_clamping_semantics() {
        let g = date_grid();
        let d = |s: &str| CellValue::date(s).unwrap();
        assert_eq!(
            eval("value.inc(2, \"hours\")", &g, 0, 0).unwrap(),
            d("2026-12-20T17:48:18Z")
        );
        assert_eq!(
            eval("value.inc(1, \"days\")", &g, 0, 0).unwrap(),
            d("2026-12-21T15:48:18Z")
        );
        assert_eq!(
            eval("value.inc(1, \"weeks\")", &g, 0, 0).unwrap(),
            d("2026-12-27T15:48:18Z")
        );
        assert_eq!(
            eval("value.inc(-1, \"months\")", &g, 0, 0).unwrap(),
            d("2026-11-20T15:48:18Z")
        );
        assert_eq!(
            eval("value.inc(1, \"years\")", &g, 0, 0).unwrap(),
            d("2027-12-20T15:48:18Z")
        );
        // Short forms.
        assert_eq!(
            eval("value.inc(1, \"d\")", &g, 0, 0).unwrap(),
            d("2026-12-21T15:48:18Z")
        );
        assert_eq!(
            eval("value.inc(1, \"w\")", &g, 0, 0).unwrap(),
            d("2026-12-27T15:48:18Z")
        );
        assert_eq!(
            eval("value.inc(1, \"h\")", &g, 0, 0).unwrap(),
            d("2026-12-20T16:48:18Z")
        );
        // Day-of-month clamping on month/year overflow (Java
        // OffsetDateTime.plus semantics, not overflow).
        assert_eq!(
            eval("toDate(\"2026-01-31\").inc(1, \"months\")", &g, 0, 0).unwrap(),
            d("2026-02-28T00:00:00Z")
        );
        assert_eq!(
            eval("toDate(\"2024-01-31\").inc(1, \"months\")", &g, 0, 0).unwrap(),
            d("2024-02-29T00:00:00Z")
        );
        assert_eq!(
            eval("toDate(\"2024-02-29\").inc(1, \"years\")", &g, 0, 0).unwrap(),
            d("2025-02-28T00:00:00Z")
        );
        // Time-of-day rollover and negative amounts across the epoch.
        assert_eq!(
            eval("toDate(\"2026-12-20T23:30:00Z\").inc(2, \"hours\")", &g, 0, 0).unwrap(),
            d("2026-12-21T01:30:00Z")
        );
        assert_eq!(
            eval("toDate(\"1970-01-01T00:00:00Z\").inc(-1, \"seconds\")", &g, 0, 0).unwrap(),
            d("1969-12-31T23:59:59Z")
        );
        assert_eq!(
            eval("toDate(\"2026-12-20T00:00:00Z\").inc(-90, \"minutes\")", &g, 0, 0).unwrap(),
            d("2026-12-19T22:30:00Z")
        );
        // FLOAT amounts truncate toward zero like Java's intValue().
        assert_eq!(
            eval("value.inc(1.9, \"days\")", &g, 0, 0).unwrap(),
            d("2026-12-21T15:48:18Z")
        );
        // Unknown units, unsupported sub-second units, out-of-range
        // results, and null/error receivers.
        assert!(eval("value.inc(1, \"fortnights\")", &g, 0, 0).is_err());
        assert!(eval("value.inc(1, \"ms\")", &g, 0, 0).is_err());
        // Sub-second units error; capital "S" means milliseconds in
        // OpenRefine, so it errors here too (units are
        // case-sensitive, exactly like Inc.java's getField).
        assert!(eval("value.inc(1, \"S\")", &g, 0, 0).is_err());
        assert!(eval("value.inc(1, \"nanos\")", &g, 0, 0).is_err());
        // Wrong casing is an unknown-unit error, as in OpenRefine.
        assert!(eval("value.inc(1, \"Hours\")", &g, 0, 0).is_err());
        assert!(eval("value.inc(1, \"DAYS\")", &g, 0, 0).is_err());
        assert!(eval("value.inc(1000000, \"years\")", &g, 0, 0).is_err());
        assert!(eval("toDate(\"9999-12-31\").inc(1, \"days\")", &g, 0, 0).is_err());
        assert_eq!(
            eval("cells[\"nope\"].inc(1, \"days\")", &g, 0, 0).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            eval("value.inc(1, \"days\")", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    // to string with format formats dates and numbers
    #[test]
    fn to_txt_with_fmt_fmts_dates_and_nums() {
        let g = date_grid();
        // Date patterns (java.time DateTimeFormatter subset).
        assert_eq!(
            eval("value.toString(\"yyyy-MM-dd\")", &g, 0, 0).unwrap(),
            CellValue::string("2026-12-20")
        );
        assert_eq!(
            eval("value.toString(\"MMM-dd-yyyy\")", &g, 0, 0).unwrap(),
            CellValue::string("Dec-20-2026")
        );
        assert_eq!(
            eval("value.toString(\"EEEE, MMMM d, yyyy\")", &g, 0, 0).unwrap(),
            CellValue::string("Sunday, December 20, 2026")
        );
        assert_eq!(
            eval("value.toString(\"yy/MM/dd\")", &g, 0, 0).unwrap(),
            CellValue::string("26/12/20")
        );
        assert_eq!(
            eval("value.toString(\"yyyy 'year' MM\")", &g, 0, 0).unwrap(),
            CellValue::string("2026 year 12")
        );
        assert_eq!(
            eval("value.toString(\"yyyy '' MM\")", &g, 0, 0).unwrap(),
            CellValue::string("2026 ' 12")
        );
        // Unsupported pattern letters and unterminated quotes error.
        assert!(eval("value.toString(\"yyyy-QQ\")", &g, 0, 0).is_err());
        assert!(eval("value.toString(\"yyyy '\")", &g, 0, 0).is_err());
        // Number formats (String.format subset); the %.0f examples
        // are from the OpenRefine docs.
        assert_eq!(
            eval_on("toString(3.2, \"%.0f\")", 0, 0).unwrap(),
            CellValue::string("3")
        );
        assert_eq!(
            eval_on("toString(0.8, \"%.0f\")", 0, 0).unwrap(),
            CellValue::string("1")
        );
        assert_eq!(
            eval_on("toString(0.15, \"%.0f\")", 0, 0).unwrap(),
            CellValue::string("0")
        );
        assert_eq!(
            eval_on("toString(100.0, \"%.0f\")", 0, 0).unwrap(),
            CellValue::string("100")
        );
        assert_eq!(
            eval_on("toString(3.14159, \"%.2f\")", 0, 0).unwrap(),
            CellValue::string("3.14")
        );
        // HALF_UP ties (Java semantics, not banker's rounding).
        assert_eq!(
            eval_on("toString(2.5, \"%.0f\")", 0, 0).unwrap(),
            CellValue::string("3")
        );
        assert_eq!(
            eval_on("toString(0.5, \"%.0f\")", 0, 0).unwrap(),
            CellValue::string("1")
        );
        assert_eq!(
            eval_on("toString(-2.5, \"%.0f\")", 0, 0).unwrap(),
            CellValue::string("-3")
        );
        assert_eq!(
            eval_on("toString(42, \"%d\")", 0, 0).unwrap(),
            CellValue::string("42")
        );
        assert_eq!(
            eval_on("toString(1.5, \"%% %f\")", 0, 0).unwrap(),
            CellValue::string("% 1.500000")
        );
        // %d rejects non-integral numbers (Java behavior); other
        // receiver types, conversions and precisions error.
        assert!(eval_on("toString(3.2, \"%d\")", 0, 0).is_err());
        assert!(eval_on("toString(\"abc\", \"%d\")", 0, 0).is_err());
        assert!(eval_on("toString(1.5, \"%s\")", 0, 0).is_err());
        assert!(eval_on("toString(1.5, \"%.40f\")", 0, 0).is_err());
    }

    // ----- Batch 2: md5 / sha1 --------------------------------------------

    #[test]
    fn md5_and_sha1_match_known_vectors() {
        // Well-known digest vectors.
        assert_eq!(
            eval_on("\"\".md5()", 0, 0).unwrap(),
            CellValue::string("d41d8cd98f00b204e9800998ecf8427e")
        );
        assert_eq!(
            eval_on("\"abc\".md5()", 0, 0).unwrap(),
            CellValue::string("900150983cd24fb0d6963f7d28e17f72")
        );
        assert_eq!(
            eval_on("\"\".sha1()", 0, 0).unwrap(),
            CellValue::string("da39a3ee5e6b4b0d3255bfef95601890afd80709")
        );
        assert_eq!(
            eval_on("\"abc\".sha1()", 0, 0).unwrap(),
            CellValue::string("a9993e364706816aba3e25717850c26c9cd0d89d")
        );
        // OpenRefine docs examples.
        assert_eq!(
            eval_on("\"internationalization\".md5()", 0, 0).unwrap(),
            CellValue::string("2c55a1626e31b4e373ceedaa9adc12a3")
        );
        assert_eq!(
            eval_on("\"internationalization\".sha1()", 0, 0).unwrap(),
            CellValue::string("cd05286ee0ff8a830dbdc0c24f1cb68b83b0ef36")
        );
        // Non-string receivers hash their string rendering (Java's
        // o.toString()).
        assert_eq!(
            eval_on("toNumber(\"42\").md5()", 0, 0).unwrap(),
            CellValue::string("a1d0c6e83f027327d8461063f4ac58a6")
        );
        assert_eq!(
            eval_on("toNumber(\"42\").sha1()", 0, 0).unwrap(),
            CellValue::string("92cfceb39d57d914ed8b14d0e37643de0797ae56")
        );
        // Integral floats keep the trailing .0 like the JVM.
        assert_eq!(
            eval_on("value.md5()", 0, 1).unwrap(),
            CellValue::string("5ba1de412e01037f8843d097dcfaf28a")
        );
        // Booleans and dates.
        assert_eq!(
            eval_on("(1 < 2).md5()", 0, 0).unwrap(),
            CellValue::string("b326b5062b2f0e69046810717534cb09")
        );
        let g = date_grid();
        assert_eq!(
            eval("value.md5()", &g, 0, 0).unwrap(),
            CellValue::string("3b3ec00f5cc4a02f6dbe24018a4aaa9c")
        );
        assert_eq!(
            eval("value.sha1()", &g, 0, 0).unwrap(),
            CellValue::string("30c08a678ec5373a26334067c32caf210153d6c6")
        );
        // Null and error receivers.
        assert_eq!(
            eval_on("cells[\"nope\"].md5()", 0, 0).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            eval("value.md5()", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    // ----- Batch 2: encode / decode ---------------------------------------

    #[test]
    fn encode_matches_openrefine_test_vectors() {
        // All values verified against OpenRefine's EncodeTest.
        assert_eq!(
            eval_on("\"abc\".encode(\"base16\")", 0, 0).unwrap(),
            CellValue::string("616263")
        );
        assert_eq!(
            eval_on("\"a\\n\\r\\nb\".encode(\"base16\")", 0, 0).unwrap(),
            CellValue::string("610A0D0A62")
        );
        assert_eq!(
            eval_on("\"abc\".encode(\"base32\")", 0, 0).unwrap(),
            CellValue::string("MFRGG===")
        );
        assert_eq!(
            eval_on("\"a\\n\\r\\nb\".encode(\"base32\")", 0, 0).unwrap(),
            CellValue::string("MEFA2CTC")
        );
        assert_eq!(
            eval_on("\"abc\".encode(\"base32hex\")", 0, 0).unwrap(),
            CellValue::string("C5H66===")
        );
        assert_eq!(
            eval_on("\"a\\n\\r\\nb\".encode(\"base32hex\")", 0, 0).unwrap(),
            CellValue::string("C450Q2J2")
        );
        assert_eq!(
            eval_on("\"abc\".encode(\"base64\")", 0, 0).unwrap(),
            CellValue::string("YWJj")
        );
        assert_eq!(
            eval_on("\"a\\n\\r\\nb\".encode(\"base64\")", 0, 0).unwrap(),
            CellValue::string("YQoNCmI=")
        );
        assert_eq!(
            eval_on("\"abc\".encode(\"base64url\")", 0, 0).unwrap(),
            CellValue::string("YWJj")
        );
        // base64url substitutes -_ for +/ but keeps '=' padding
        // (Guava semantics, verified against Guava's BaseEncoding).
        assert_eq!(
            eval_on("\"~~~\".encode(\"base64\")", 0, 0).unwrap(),
            CellValue::string("fn5+")
        );
        assert_eq!(
            eval_on("\"~~~\".encode(\"base64url\")", 0, 0).unwrap(),
            CellValue::string("fn5-")
        );
        // Mode names are case-sensitive, exactly like OpenRefine's
        // switch: "BASE64" is an unknown-encoding error.
        assert!(eval_on("\"abc\".encode(\"BASE64\")", 0, 0).is_err());
        assert!(eval_on("\"YWJj\".decode(\"Base64\")", 0, 0).is_err());
        // Unknown modes error.
        assert!(eval_on("\"abc\".encode(\"base85\")", 0, 0).is_err());
    }

    #[test]
    fn decode_inverts_encode() {
        assert_eq!(
            eval_on("\"616263\".decode(\"base16\")", 0, 0).unwrap(),
            CellValue::string("abc")
        );
        assert_eq!(
            eval_on("\"MFRGG===\".decode(\"base32\")", 0, 0).unwrap(),
            CellValue::string("abc")
        );
        assert_eq!(
            eval_on("\"C5H66===\".decode(\"base32hex\")", 0, 0).unwrap(),
            CellValue::string("abc")
        );
        assert_eq!(
            eval_on("\"YWJj\".decode(\"base64\")", 0, 0).unwrap(),
            CellValue::string("abc")
        );
        assert_eq!(
            eval_on("\"YQoNCmI=\".decode(\"base64url\")", 0, 0).unwrap(),
            CellValue::string("a\n\r\nb")
        );
        assert_eq!(
            eval_on("\"fn5-\".decode(\"base64url\")", 0, 0).unwrap(),
            CellValue::string("~~~")
        );
        // Round-trip through both functions.
        assert_eq!(
            eval_on("\"hello world\".encode(\"base64\").decode(\"base64\")", 0, 0).unwrap(),
            CellValue::string("hello world")
        );
        // Malformed input and unknown modes error.
        assert!(eval_on("\"!!!\".decode(\"base64\")", 0, 0).is_err());
        assert!(eval_on("\"ZZ\".decode(\"base16\")", 0, 0).is_err());
        assert!(eval_on("\"abc\".decode(\"nope\")", 0, 0).is_err());
        // Null and error receivers.
        assert_eq!(
            eval_on("cells[\"nope\"].encode(\"base64\")", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.decode(\"base64\")", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    // ----- Batch 2: helper unit tests -------------------------------------

    #[test]
    fn civil_date_math_round_trips() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10957);
        assert_eq!(days_from_civil(2000, 2, 29), 11016);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11016), (2000, 2, 29));
        assert_eq!(
            civil_from_days(days_from_civil(2026, 12, 20)),
            (2026, 12, 20)
        );
        // Negative days (before the epoch).
        assert_eq!(
            civil_from_days(days_from_civil(1969, 12, 31)),
            (1969, 12, 31)
        );
        // 1970-01-01 was a Thursday (= 4 with 0 = Sunday).
        assert_eq!(weekday_sunday0(0), 4);
        assert_eq!(weekday_name_upper(0), "THURSDAY");
        assert_eq!(
            weekday_name_upper(days_from_civil(2026, 12, 20)),
            "SUNDAY"
        );
    }

    // week of month and epoch millis match java
    #[test]
    fn week_month_epoch_millis_match_java() {
        assert_eq!(week_of_month(2026, 12, 20), 4);
        assert_eq!(week_of_month(2026, 12, 1), 1);
        assert_eq!(week_of_month(2026, 12, 6), 2);
        assert_eq!(week_of_month(2026, 1, 1), 1);
        assert_eq!(week_of_month(2026, 1, 4), 2);
        assert_eq!(epoch_millis("1970-01-01T00:00:00Z"), 0);
        assert_eq!(epoch_millis("2000-02-29T12:00:00Z"), 951825600000);
        assert_eq!(epoch_millis("2026-12-20T15:48:18Z"), 1797781698000);
    }

    #[test]
    fn format_fixed_rounds_half_away_from_zero() {
        assert_eq!(format_fixed(0.5, 0), "1");
        assert_eq!(format_fixed(2.5, 0), "3");
        assert_eq!(format_fixed(-2.5, 0), "-3");
        assert_eq!(format_fixed(0.15, 0), "0");
        assert_eq!(format_fixed(3.125, 2), "3.13");
        assert_eq!(format_fixed(1.5, 6), "1.500000");
        assert_eq!(format_fixed(FLOAT::NAN, 2), "NaN");
        assert_eq!(format_fixed(FLOAT::INFINITY, 2), "Infinity");
        assert_eq!(format_fixed(FLOAT::NEG_INFINITY, 2), "-Infinity");
    }

    // format date pattern supports the documented subset
    #[test]
    fn fmt_date_pattern_supp_documented_subset() {
        let iso = "2026-12-20T15:48:18Z";
        assert_eq!(format_date_pattern(iso, "yyyy-MM-dd").unwrap(), "2026-12-20");
        assert_eq!(format_date_pattern(iso, "MMM-dd-yyyy").unwrap(), "Dec-20-2026");
        assert_eq!(
            format_date_pattern(iso, "EEEE, MMMM d, yyyy").unwrap(),
            "Sunday, December 20, 2026"
        );
        assert_eq!(format_date_pattern(iso, "yy/MM/dd").unwrap(), "26/12/20");
        assert_eq!(
            format_date_pattern(iso, "yyyy 'year' MM").unwrap(),
            "2026 year 12"
        );
        assert_eq!(format_date_pattern(iso, "H:m:s").unwrap(), "15:48:18");
        assert!(format_date_pattern(iso, "yyyy-QQ").is_err());
        assert!(format_date_pattern(iso, "yyyy '").is_err());
    }

    #[test]
    fn replace_each_once_single_pass_semantics() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // A single pass does not repeat (commons-lang3 javadoc).
        assert_eq!(
            replace_each_once("abcde", &s(&["ab", "d"]), &s(&["w", "t"])),
            Some("wcte".to_string())
        );
        assert_eq!(
            replace_each_once("abcde", &s(&["ab", "d"]), &s(&["d", "t"])),
            Some("dcte".to_string())
        );
        // No match -> None (the Java code returns the input reference,
        // which replaceEachRepeatedly relies on for convergence).
        assert_eq!(replace_each_once("abcde", &s(&["x"]), &s(&["y"])), None);
        // Empty search strings are skipped.
        assert_eq!(
            replace_each_once("abc", &s(&["", "b"]), &s(&["X", "Y"])),
            Some("aYc".to_string())
        );
        // A self-replacement still reports a performed replacement.
        assert_eq!(
            replace_each_once("a", &s(&["a"]), &s(&["a"])),
            Some("a".to_string())
        );
    }

    // replace each repeatedly converges or errors
    #[test]
    fn repl_each_repeatedly_converges_or_errs() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            replace_each_repeatedly("abcde", &s(&["ab", "d"]), &s(&["d", "t"])).unwrap(),
            "tcte"
        );
        assert!(replace_each_repeatedly("abcde", &s(&["ab", "d"]), &s(&["d", "ab"])).is_err());
        assert!(replace_each_repeatedly("a", &s(&["a"]), &s(&["a"])).is_err());
        // No rules -> unchanged.
        assert_eq!(
            replace_each_repeatedly("abc", &s(&[]), &s(&[])).unwrap(),
            "abc"
        );
    }

    // smart split impl handles quotes and delimiters
    #[test]
    fn smart_split_impl_hnd_quotes_and_delims() {
        let join = |a: Array| {
            a.iter()
                .map(dynamic_to_text)
                .collect::<Vec<_>>()
                .join("|")
        };
        assert_eq!(join(smart_split_impl("a,b,c", None).unwrap()), "a|b|c");
        assert_eq!(join(smart_split_impl("a\tb", None).unwrap()), "a|b");
        assert_eq!(join(smart_split_impl("a#b", Some("#")).unwrap()), "a|b");
        assert_eq!(
            join(smart_split_impl("a,\"b,c\",d", Some(",")).unwrap()),
            "a|b,c|d"
        );
        assert_eq!(
            join(smart_split_impl("\"a\"\"b\",c", Some(",")).unwrap()),
            "a\"b|c"
        );
        // Empty input yields one empty field; a trailing delimiter
        // yields a final empty field.
        assert_eq!(join(smart_split_impl("", None).unwrap()), "");
        assert_eq!(join(smart_split_impl("a,", Some(",")).unwrap()), "a|");
        assert!(smart_split_impl("a,b", Some("")).is_err());
    }

    #[test]
    fn partition_impl_matches_java_edges() {
        let join = |a: Array| {
            a.iter()
                .map(dynamic_to_text)
                .collect::<Vec<_>>()
                .join(",")
        };
        assert_eq!(
            join(partition_impl("internationalization", "nation", false, false)),
            "inter,nation,alization"
        );
        assert_eq!(
            join(partition_impl("internationalization", "nation", true, false)),
            "inter,alization"
        );
        assert_eq!(join(partition_impl("abc", "x", false, false)), "abc,,");
        assert_eq!(join(partition_impl("abc", "x", true, false)), "abc,");
        assert_eq!(join(partition_impl("abc", "", false, false)), ",,abc");
        assert_eq!(join(partition_impl("parallel", "a", false, true)), "par,a,llel");
        assert_eq!(join(partition_impl("abc", "", false, true)), "abc,,");
    }

    // hex and digest helpers match known vectors
    #[test]
    fn hex_digest_helpers_match_known_vectors() {
        assert_eq!(to_hex(&[0x01, 0xab, 0xff]), "01abff");
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn encoding_helpers_round_trip() {
        assert_eq!(encode_impl("abc", "base64").unwrap(), "YWJj");
        assert_eq!(decode_impl("YWJj", "base64").unwrap(), "abc");
        assert_eq!(encode_impl("abc", "base16").unwrap(), "616263");
        assert_eq!(decode_impl("616263", "base16").unwrap(), "abc");
        assert_eq!(encode_impl("~~~", "base64url").unwrap(), "fn5-");
        assert_eq!(decode_impl("fn5-", "base64url").unwrap(), "~~~");
        assert!(encode_impl("abc", "nope").is_err());
        assert!(decode_impl("!!!", "base64").is_err());
    }

    // ----- Batch 3: regex literals ---------------------------------------

    #[test]
    fn regex_literals_are_rewritten() {
        assert_eq!(
            rw_ctrl("/a+b/").unwrap(),
            "grel_regex(\"a+b\", false)"
        );
        // Escaped slash stays verbatim in the body; trailing i is the
        // case-insensitive flag.
        assert_eq!(
            rw_ctrl("/a\\/b/i").unwrap(),
            "grel_regex(\"a\\\\/b\", true)"
        );
        // Division is untouched.
        assert_eq!(rw_ctrl("a / b").unwrap(), "a / b");
        assert_eq!(rw_ctrl("10 / 2").unwrap(), "10 / 2");
        assert_eq!(rw_ctrl("value / 2").unwrap(), "value / 2");
        assert_eq!(rw_ctrl("(a + b) / c").unwrap(), "(a + b) / c");
        // match(...) is renamed because match is a rhai keyword.
        assert_eq!(
            rw_ctrl("match(value, /a/)").unwrap(),
            "grel_match(value, grel_regex(\"a\", false))"
        );
        assert_eq!(
            rw_ctrl("value.match(/a/)").unwrap(),
            "value.grel_match(grel_regex(\"a\", false))"
        );
        // Strings are untouched.
        assert_eq!(rw_ctrl("\"a/b\"").unwrap(), "\"a/b\"");
        // Unterminated regex falls through unchanged.
        assert_eq!(rw_ctrl("/ abc").unwrap(), "/ abc");
    }

    #[test]
    fn regex_division_disambiguation() {
        // Division chains keep working (regex is not possible after
        // numbers, identifiers, ')' or ']').
        assert_eq!(eval_on("100 / 10 / 2", 0, 0).unwrap(), CellValue::number(5.0));
        assert_eq!(eval_on("value / 2 / 3", 0, 1).unwrap(), CellValue::number(5.0));
        assert_eq!(eval_on("6/2", 0, 0).unwrap(), CellValue::number(3.0));
        assert_eq!(eval_on("value/2", 0, 1).unwrap(), CellValue::number(15.0));
        // Division after operators and parenthesised expressions.
        assert_eq!(eval_on("(30 + 30) / 4", 0, 0).unwrap(), CellValue::number(15.0));
        assert_eq!(eval_on("10 - 6 / 2", 0, 0).unwrap(), CellValue::number(7.0));
        assert_eq!(eval_on("2.0 * 3 / 4", 0, 0).unwrap(), CellValue::number(1.5));
        // A '/' after a number is always division, even when it
        // looks like a regex start (OpenRefine's heuristic agrees,
        // so both raise a parse error here).
        assert!(eval_on("2 /a/", 0, 0).is_err());
        // Regex literals at expression start, after '(', after '[',
        // after '=' (operator) and after ','.
        assert_eq!(eval_on("type(/a+/)", 0, 0).unwrap(), CellValue::string("regex"));
        assert_eq!(eval_on("type((/a+/))", 0, 0).unwrap(), CellValue::string("regex"));
        assert_eq!(eval_on("type([/a/][0])", 0, 0).unwrap(), CellValue::string("regex"));
        assert_eq!(
            eval_on("let r = /a+/; type(r)", 0, 0).unwrap(),
            CellValue::string("regex")
        );
        assert_eq!(
            eval_on("type(coalesce(/a/, /b/))", 0, 0).unwrap(),
            CellValue::string("regex")
        );
        // Rewriter-level checks for operator and comma positions.
        assert_eq!(
            rw_ctrl("1 + /a/").unwrap(),
            "1 + grel_regex(\"a\", false)"
        );
        assert_eq!(
            rw_ctrl("foo(/a/, /b/)").unwrap(),
            "foo(grel_regex(\"a\", false), grel_regex(\"b\", false))"
        );
        assert_eq!(rw_ctrl("6 / 2 / 3").unwrap(), "6 / 2 / 3");
        // Escaped slashes stay verbatim in the body and match a
        // literal '/'.
        assert_eq!(
            eval_on("find(\"a/b\", /a\\/b/).join(\",\")", 0, 0).unwrap(),
            CellValue::string("a/b")
        );
        // An escaped slash inside a character class works.
        assert_eq!(
            eval_on("find(\"a/b\", /[\\/]/).join(\",\")", 0, 0).unwrap(),
            CellValue::string("/")
        );
        // An UNescaped slash inside a character class closes the
        // literal early — the same limitation OpenRefine's own
        // scanner has, so both raise a parse error.
        assert!(eval_on("type(/[/]/)", 0, 0).is_err());
        // The trailing i flag is case-insensitive matching; without
        // it the same pattern does not match.
        assert_eq!(
            eval_on("find(\"xxABCxx\", /abc/i).join(\",\")", 0, 0).unwrap(),
            CellValue::string("ABC")
        );
        assert_eq!(
            eval_on("find(\"xxABCxx\", /abc/).join(\",\")", 0, 0).unwrap(),
            CellValue::string("")
        );
    }

    #[test]
    fn match_function_full_match_semantics() {
        // Full match with capture groups (Java Matcher.matches()).
        assert_eq!(
            eval_on("\"abc123\".match(/([a-z]+)(\\d+)/).join(\",\")", 0, 0).unwrap(),
            CellValue::string("abc,123")
        );
        // A plain-string pattern is compiled as a regex too
        // (Match.java compiles String arguments).
        assert_eq!(
            eval_on("\"abc123\".match(\"([a-z]+)(\\\\d+)\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("abc,123")
        );
        // No full match -> null (not a partial match).
        assert_eq!(
            eval_on("\"abc123\".match(/(\\d+)/)", 0, 0).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            eval_on("\"abc\".match(/b/)", 0, 0).unwrap(),
            CellValue::Null
        );
        // Case-insensitive flag.
        assert_eq!(
            eval_on("\"ABC\".match(/(abc)/i).join(\",\")", 0, 0).unwrap(),
            CellValue::string("ABC")
        );
        // Bad patterns are evaluation errors.
        assert!(eval_on("\"a\".match(/(+/))", 0, 0).is_err());
        assert!(eval_on("\"a\".match(\"(+\")", 0, 0).is_err());
        // Null and error receivers.
        assert_eq!(
            eval_on("cells[\"nope\"].match(/a/)", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.match(/a/)", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    #[test]
    fn find_function_regex_and_string() {
        assert_eq!(
            eval_on("\"abc\".find(/[a-z]/).join(\",\")", 0, 0).unwrap(),
            CellValue::string("a,b,c")
        );
        // Case-insensitive flag returns the matched text.
        assert_eq!(
            eval_on("\"ABC\".find(/abc/i).join(\",\")", 0, 0).unwrap(),
            CellValue::string("ABC")
        );
        // Plain string: overlapping occurrences count (Find.java
        // advances the index by one char).
        assert_eq!(
            eval_on("\"aaa\".find(\"aa\").join(\",\")", 0, 0).unwrap(),
            CellValue::string("aa,aa")
        );
        // No matches -> empty array.
        assert_eq!(
            eval_on("\"abc\".find(/\\d/).join(\",\")", 0, 0).unwrap(),
            CellValue::string("")
        );
        // Empty search string errors (OpenRefine loops forever on
        // this input; we error instead — documented deviation).
        assert!(eval_on("\"abc\".find(\"\")", 0, 0).is_err());
        // Null and error receivers.
        assert_eq!(
            eval_on("cells[\"nope\"].find(/a/)", 0, 0).unwrap(),
            CellValue::Null
        );
        let g = date_grid();
        assert_eq!(
            eval("value.find(/a/)", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    #[test]
    fn split_and_replace_with_regex() {
        assert_eq!(
            eval_on("\"a1b2c3\".split(/\\d/).join(\",\")", 0, 0).unwrap(),
            CellValue::string("a,b,c")
        );
        // Leading empty token: filtered unless preserve is set.
        assert_eq!(
            eval_on("\"1a\".split(/\\d/).join(\",\")", 0, 0).unwrap(),
            CellValue::string("a")
        );
        assert_eq!(
            eval_on("\"1a\".split(/\\d/, true).join(\",\")", 0, 0).unwrap(),
            CellValue::string(",a")
        );
        // Trailing empty tokens are always discarded (Java limit=0
        // split semantics).
        assert_eq!(
            eval_on("\"a1\".split(/\\d/, true).join(\",\")", 0, 0).unwrap(),
            CellValue::string("a")
        );
        // replace with a $group reference in the replacement.
        assert_eq!(
            eval_on("\"abc123def\".replace(/(\\d+)/, \"[$1]\")", 0, 0).unwrap(),
            CellValue::string("abc[123]def")
        );
        // String separator behavior is unchanged.
        assert_eq!(
            eval_on("\"a,b,c\".split(\",\").join(\"|\")", 0, 0).unwrap(),
            CellValue::string("a|b|c")
        );
        assert_eq!(
            eval_on("\"a,b,c\".replace(\",\", \";\")", 0, 0).unwrap(),
            CellValue::string("a;b;c")
        );
    }

    #[test]
    fn partition_with_regex_fragment() {
        assert_eq!(
            eval_on(
                "\"internationalization\".partition(/nation/).join(\",\")",
                0,
                0
            )
            .unwrap(),
            CellValue::string("inter,nation,alization")
        );
        assert_eq!(
            eval_on(
                "\"internationalization\".partition(/nation/, true).join(\",\")",
                0,
                0
            )
            .unwrap(),
            CellValue::string("inter,alization")
        );
        assert_eq!(
            eval_on("\"parallel\".rpartition(/a/).join(\",\")", 0, 0).unwrap(),
            CellValue::string("par,a,llel")
        );
        // Not found.
        assert_eq!(
            eval_on("\"abc\".partition(/z/).join(\",\")", 0, 0).unwrap(),
            CellValue::string("abc,,")
        );
        // A regex containing parens inside a control argument does not
        // break argument splitting.
        assert_eq!(
            eval_on("if(\"abc\".find(/(b)/).length() > 0, \"yes\", \"no\")", 0, 0).unwrap(),
            CellValue::string("yes")
        );
        // Regex inside a control argument.
        assert_eq!(
            eval_on(
                "forEach([\"a1\", \"b2\"], v, v.find(/\\d/).join(\"\")).join(\",\")",
                0,
                0
            )
            .unwrap(),
            CellValue::string("1,2")
        );
        // Division still works after the rewriter changes.
        assert_eq!(eval_on("10 / 2", 0, 0).unwrap(), CellValue::number(5.0));
        assert_eq!(eval_on("value / 2", 0, 1).unwrap(), CellValue::number(15.0));
        // Regex values render as their literal source and report a
        // type name.
        assert_eq!(
            eval_on("type(/a+/)", 0, 0).unwrap(),
            CellValue::string("regex")
        );
        assert_eq!(
            eval_on("toString(/a+/i)", 0, 0).unwrap(),
            CellValue::string("/a+/i")
        );
    }

    #[test]
    fn regex_scanner_and_find_helpers() {
        let chars: Vec<char> = "/a\\/b/i rest".chars().collect();
        let (after, body, ci) = scan_regex_literal(&chars, 0, chars.len()).unwrap();
        assert_eq!(body, "a\\/b");
        assert!(ci);
        assert_eq!(after, 7);
        // Unterminated literal.
        let chars2: Vec<char> = "/abc".chars().collect();
        assert!(scan_regex_literal(&chars2, 0, chars2.len()).is_none());
        // Overlapping string find (Java advances one char).
        let arr = find_string_impl("aaa", "aa").unwrap();
        assert_eq!(arr.len(), 2);
        assert!(find_string_impl("abc", "").is_err());
        // Escaping keeps regex escapes verbatim.
        assert_eq!(escape_rhai_string("a\\d\"b"), "a\\\\d\\\"b");
    }

    #[test]
    fn match_impl_full_match_and_groups() {
        // Full match with groups.
        let d = match_impl("abc123", "([a-z]+)(\\d+)", false).unwrap();
        let arr = d.cast::<Array>();
        assert_eq!(arr.len(), 2);
        assert_eq!(dynamic_to_text(&arr[0]), "abc");
        assert_eq!(dynamic_to_text(&arr[1]), "123");
        // No full match -> unit (null).
        assert!(match_impl("abc123", "(\\d+)", false).unwrap().is_unit());
        // Non-participating group -> null element (Java group(i)).
        let d = match_impl("b", "(a)|(b)", false).unwrap();
        let arr = d.cast::<Array>();
        assert_eq!(arr.len(), 2);
        assert!(arr[0].is_unit());
        assert_eq!(dynamic_to_text(&arr[1]), "b");
        // Bad pattern errors.
        assert!(match_impl("a", "(+", false).is_err());
        // Case-insensitive full match.
        let d = match_impl("ABC", "(abc)", true).unwrap();
        let arr = d.cast::<Array>();
        assert_eq!(dynamic_to_text(&arr[0]), "ABC");
    }

    // ----- Batch 3: additional functions ---------------------------------

    #[test]
    fn trig_and_angle_functions() {
        // Exact values.
        assert_eq!(eval_on("sin(0)", 0, 0).unwrap(), CellValue::number(0.0));
        assert_eq!(eval_on("cos(0)", 0, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("tan(0)", 0, 0).unwrap(), CellValue::number(0.0));
        assert_eq!(eval_on("sinh(0)", 0, 0).unwrap(), CellValue::number(0.0));
        assert_eq!(eval_on("cosh(0)", 0, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("tanh(0)", 0, 0).unwrap(), CellValue::number(0.0));
        assert_eq!(eval_on("acos(1)", 0, 0).unwrap(), CellValue::number(0.0));
        // Approximate values (last-ULP libm differences vs Java are
        // possible — documented).
        let approx = |expr: &str, expected: FLOAT| match eval_on(expr, 0, 0).unwrap() {
            CellValue::Number(n) => {
                assert!((n - expected).abs() < 1e-12, "{expr} = {n}, expected {expected}")
            }
            other => panic!("{expr} returned {other:?}"),
        };
        approx("asin(1)", std::f64::consts::FRAC_PI_2);
        approx("atan(1)", std::f64::consts::FRAC_PI_4);
        approx("atan2(1, 1)", std::f64::consts::FRAC_PI_4);
        approx("sin(PI / 2)", 1.0);
        approx("degrees(PI)", 180.0);
        approx("radians(180)", std::f64::consts::PI);
        // PI is available as a constant (OpenRefine parser literal).
        assert_eq!(
            eval_on("PI > 3.14", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Error receivers propagate; null receivers are errors (the
        // math-function convention: no null overloads).
        let g = date_grid();
        assert_eq!(
            eval("value.sin()", &g, 0, 1).unwrap(),
            CellValue::error("boom")
        );
        assert!(eval_on("cells[\"nope\"].sin()", 0, 0).is_err());
    }

    #[test]
    fn even_odd_quotient_gcd_lcm() {
        // even/odd round UP to the next even/odd integer (Even.java /
        // Odd.java), returning a number.
        assert_eq!(eval_on("even(3)", 0, 0).unwrap(), CellValue::number(4.0));
        assert_eq!(eval_on("even(4)", 0, 0).unwrap(), CellValue::number(4.0));
        assert_eq!(eval_on("even(3.2)", 0, 0).unwrap(), CellValue::number(4.0));
        assert_eq!(eval_on("odd(3)", 0, 0).unwrap(), CellValue::number(3.0));
        assert_eq!(eval_on("odd(4)", 0, 0).unwrap(), CellValue::number(5.0));
        assert_eq!(eval_on("odd(3.2)", 0, 0).unwrap(), CellValue::number(5.0));
        // quotient truncates a / b toward zero (deviation per
        // OpenRefine issue #8137; master uses Math.floor).
        assert_eq!(eval_on("quotient(7, 2)", 0, 0).unwrap(), CellValue::number(3.0));
        assert_eq!(eval_on("quotient(-7, 2)", 0, 0).unwrap(), CellValue::number(-3.0));
        assert_eq!(eval_on("quotient(7, -2)", 0, 0).unwrap(), CellValue::number(-3.0));
        assert_eq!(eval_on("quotient(-7, -2)", 0, 0).unwrap(), CellValue::number(3.0));
        // FLOAT overloads truncate too: trunc(-3.75) = -3, not -4.
        assert_eq!(eval_on("quotient(-7.5, 2)", 0, 0).unwrap(), CellValue::number(-3.0));
        assert_eq!(eval_on("quotient(7.5, -2)", 0, 0).unwrap(), CellValue::number(-3.0));
        assert_eq!(
            eval_on("quotient(-7.5, -2.0)", 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        // gcd (Euclid on doubles).
        assert_eq!(eval_on("gcd(12, 18)", 0, 0).unwrap(), CellValue::number(6.0));
        assert_eq!(eval_on("gcd(7, 0)", 0, 0).unwrap(), CellValue::number(7.0));
        // lcm (brute-force search as in LeastCommonMultiple.java).
        assert_eq!(eval_on("lcm(4, 6)", 0, 0).unwrap(), CellValue::number(12.0));
        assert_eq!(eval_on("lcm(0, 5)", 0, 0).unwrap(), CellValue::number(0.0));
        assert_eq!(eval_on("lcm(2.5, 3)", 0, 0).unwrap(), CellValue::number(7.5));
    }

    #[test]
    fn fact_factn_combin() {
        assert_eq!(eval_on("fact(0)", 0, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("fact(1)", 0, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("fact(5)", 0, 0).unwrap(), CellValue::number(120.0));
        assert_eq!(eval_on("fact(20)", 0, 0).unwrap(), CellValue::number(2432902008176640000.0));
        // Overflow is an error (Java throws ArithmeticException).
        assert!(eval_on("fact(21)", 0, 0).is_err());
        // Negative input errors.
        assert!(eval_on("fact(-3)", 0, 0).is_err());
        // factn with a step (double factorial etc.).
        assert_eq!(eval_on("factn(5, 2)", 0, 0).unwrap(), CellValue::number(15.0));
        assert_eq!(eval_on("factn(6, 3)", 0, 0).unwrap(), CellValue::number(18.0));
        // Non-positive step errors (OpenRefine stack-overflows).
        assert!(eval_on("factn(5, 0)", 0, 0).is_err());
        // Step larger than n errors (Java recurses into a negative).
        assert!(eval_on("factn(5, 10)", 0, 0).is_err());
        // FLOAT arguments truncate like Java's intValue().
        assert_eq!(eval_on("fact(5.9)", 0, 0).unwrap(), CellValue::number(120.0));
        // combin (Pascal DP).
        assert_eq!(eval_on("combin(5, 2)", 0, 0).unwrap(), CellValue::number(10.0));
        assert_eq!(eval_on("combin(0, 0)", 0, 0).unwrap(), CellValue::number(1.0));
        assert_eq!(eval_on("combin(3, 5)", 0, 0).unwrap(), CellValue::number(0.0));
        assert_eq!(
            eval_on("combin(66, 33)", 0, 0).unwrap(),
            CellValue::number(7219428434016265740.0)
        );
        // Overflow errors (Java throws "Range limit exceeded").
        assert!(eval_on("combin(67, 33)", 0, 0).is_err());
        assert!(eval_on("combin(-1, 2)", 0, 0).is_err());
    }

    #[test]
    fn unicode_zip_time_since() {
        // unicode: one entry per code point (deviation per issue
        // #8076; master iterates UTF-16 indices).
        assert_eq!(
            eval_on("\"AB\".unicode().join(\",\")", 0, 0).unwrap(),
            CellValue::string("65,66")
        );
        assert_eq!(
            eval_on("\"é\".unicode().join(\",\")", 0, 0).unwrap(),
            CellValue::string("233")
        );
        // Astral characters yield one entry per code point (deviation
        // per OpenRefine issue #8076; master yields the code point AND
        // the low-surrogate value at the next UTF-16 index).
        assert_eq!(
            eval_on("\"😀\".unicode().join(\",\")", 0, 0).unwrap(),
            CellValue::string("128512")
        );
        assert_eq!(
            eval_on("\"a😀b\".unicode().join(\",\")", 0, 0).unwrap(),
            CellValue::string("97,128512,98")
        );
        // CJK Ext B (U+20000), also outside the BMP.
        assert_eq!(
            eval_on("\"𠀀\".unicode().join(\",\")", 0, 0).unwrap(),
            CellValue::string("131072")
        );
        // Number receiver renders first (Java o.toString()).
        assert_eq!(
            eval_on("unicode(123).join(\",\")", 0, 0).unwrap(),
            CellValue::string("49,50,51")
        );
        // Null receiver returns null, as in OpenRefine.
        assert_eq!(
            eval_on("cells[\"nope\"].unicode()", 0, 0).unwrap(),
            CellValue::Null
        );
        // zip pairs elements, stopping at the shortest input.
        assert_eq!(
            eval_on("zip([1, 2, 3], [\"a\", \"b\"]).map(|r| r.join(\"-\")).join(\",\")", 0, 0)
                .unwrap(),
            CellValue::string("1-a,2-b")
        );
        assert_eq!(
            eval_on(
                "zip([1, 2], [\"a\", \"b\"], [true, false]).map(|r| r.join(\"-\")).join(\",\")",
                0,
                0
            )
            .unwrap(),
            CellValue::string("1-a-true,2-b-false")
        );
        // timeSinceUnixEpochToDate.
        let d = |s: &str| CellValue::date(s).unwrap();
        let g = sample_grid();
        assert_eq!(
            eval("timeSinceUnixEpochToDate(0)", &g, 0, 0).unwrap(),
            d("1970-01-01T00:00:00Z")
        );
        assert_eq!(
            eval("timeSinceUnixEpochToDate(951825600)", &g, 0, 0).unwrap(),
            d("2000-02-29T12:00:00Z")
        );
        assert_eq!(
            eval("timeSinceUnixEpochToDate(1797781698000, \"millisecond\")", &g, 0, 0).unwrap(),
            d("2026-12-20T15:48:18Z")
        );
        assert_eq!(
            eval("timeSinceUnixEpochToDate(1797781698, \"SECOND\")", &g, 0, 0).unwrap(),
            d("2026-12-20T15:48:18Z")
        );
        // Unit names are lowercased by OpenRefine itself, so they stay
        // case-insensitive here.
        assert!(eval("timeSinceUnixEpochToDate(0, \"fortnight\")", &g, 0, 0).is_err());
        // Out-of-range results error.
        assert!(eval("timeSinceUnixEpochToDate(999999999999999)", &g, 0, 0).is_err());
        // The map control alias behaves like forEach.
        assert_eq!(
            eval_on("map([1, 2, 3], v, v * 2).join(\",\")", 0, 0).unwrap(),
            CellValue::string("2,4,6")
        );
    }

    #[test]
    fn task3_helpers() {
        assert_eq!(even_impl(3.0), 4.0);
        assert_eq!(even_impl(-3.0), -2.0);
        assert_eq!(odd_impl(4.0), 5.0);
        assert_eq!(gcd_impl(12.0, 18.0), 6.0);
        assert_eq!(gcd_impl(0.0, 5.0), 5.0);
        assert_eq!(lcm_impl(4.0, 6.0).unwrap(), 12.0);
        assert_eq!(lcm_impl(0.0, 0.0).unwrap(), 0.0);
        assert_eq!(java_int_value_int(5), 5);
        assert_eq!(java_int_value_float(5.9), 5);
        assert_eq!(java_int_value_float(FLOAT::NAN), 0);
        assert_eq!(java_int_value_float(1e30), i32::MAX as i64);
        assert_eq!(factorial_impl(5, 1).unwrap(), 120);
        assert_eq!(factorial_impl(5, 2).unwrap(), 15);
        assert!(factorial_impl(21, 1).is_err());
        assert!(factorial_impl(-1, 1).is_err());
        assert!(factorial_impl(5, 0).is_err());
        assert_eq!(combin_impl(5, 2).unwrap(), 10);
        assert_eq!(combin_impl(3, 5).unwrap(), 0);
        assert!(combin_impl(67, 33).is_err());
        assert!(combin_impl(-1, 2).is_err());
        let u = unicode_impl("A😀");
        assert_eq!(u.len(), 2);
        assert_eq!(dynamic_to_text(&u[0]), "65");
        assert_eq!(dynamic_to_text(&u[1]), "128512");
        let z = zip_impl(&[
            vec![Dynamic::from(1 as INT), Dynamic::from(2 as INT)],
            vec![Dynamic::from("a"), Dynamic::from("b")],
        ]);
        assert_eq!(z.len(), 2);
        assert_eq!(
            time_since_impl(0, None).unwrap().0,
            "1970-01-01T00:00:00Z"
        );
        assert_eq!(
            time_since_impl(-1, Some("millisecond")).unwrap().0,
            "1969-12-31T23:59:59Z"
        );
        assert!(time_since_impl(0, Some("fortnight")).is_err());
    }

    // ext to dynamic maps property ids to values
    #[test]
    fn ext_to_dynamic_maps_property_ids_to_vals() {
        let mut ext = CellExtData::new();
        ext.insert("P569", CellValue::string("1950-03-11"));
        ext.insert("P19", CellValue::number(42.0));

        let d = ext_to_dynamic(Some(&ext));
        assert!(d.is::<Map>());
        let m = d.cast::<Map>();
        assert_eq!(m.len(), 2);
        assert_eq!(
            as_string(m.get("P569").unwrap()),
            Some("1950-03-11".to_string())
        );
        // Numbers map to FLOAT, like cell values do everywhere else.
        let n = m.get("P19").unwrap();
        assert!(n.is::<FLOAT>());
        assert_eq!(n.clone().cast::<FLOAT>(), 42.0);

        // No extended data: an empty map, so any property access
        // evaluates to null rather than erroring.
        let d = ext_to_dynamic(None);
        assert!(d.is::<Map>());
        assert!(d.cast::<Map>().is_empty());
    }

    // ext map property access yields null for missing ids
    #[test]
    fn ext_map_property_access_yields_null_miss() {
        let mut ext = CellExtData::new();
        ext.insert("P569", CellValue::string("1950-03-11"));
        let mut scope = Scope::new();
        scope.push("ext", ext_to_dynamic(Some(&ext)));
        scope.push("noext", ext_to_dynamic(None));
        // No grid capture: this expression never calls rowAt.
        let engine = build_engine(None, &[], &[], false, None, None);

        let hit: Dynamic = engine
            .eval_with_scope(&mut scope, r#"ext["P569"]"#)
            .unwrap();
        assert_eq!(as_string(&hit), Some("1950-03-11".to_string()));

        // Missing ids evaluate to null (rhai map semantics; the
        // engine does not set fail_on_invalid_map_property), by index
        // and by dot access, with and without extended data.
        let miss: Dynamic = engine.eval_with_scope(&mut scope, "ext.P19").unwrap();
        assert!(miss.is_unit());
        let miss2: Dynamic = engine
            .eval_with_scope(&mut scope, r#"noext["P569"]"#)
            .unwrap();
        assert!(miss2.is_unit());
        let miss3: Dynamic = engine.eval_with_scope(&mut scope, "noext.P569").unwrap();
        assert!(miss3.is_unit());
    }

    // args to array collects arguments into an array
    #[test]
    fn args_array_collects_arguments_array() {
        // The rewriter emits a plain array literal.
        assert_eq!(rw_ctrl("argsToArray(1, 2)").unwrap(), "[1, 2]");
        assert_eq!(rw_ctrl("argsToArray()").unwrap(), "[]");
        // Any arity, including zero; elements evaluate eagerly.
        assert_eq!(
            eval_on("argsToArray(1, 2, 3).length()", 0, 0).unwrap(),
            CellValue::number(3.0)
        );
        assert_eq!(
            eval_on("argsToArray().length()", 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        assert_eq!(
            eval_on("argsToArray(\"a\", \"b\")[0]", 0, 0).unwrap(),
            CellValue::string("a")
        );
        assert_eq!(
            eval_on("argsToArray(\"a\", \"b\")[1]", 0, 0).unwrap(),
            CellValue::string("b")
        );
        // Mixed types pass through untouched.
        assert_eq!(
            eval_on("argsToArray(1, \"x\", true)[2]", 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Nested controls inside the arguments are rewritten too.
        assert_eq!(
            eval_on("argsToArray(if(true, 1, 2), 3).length()", 0, 0).unwrap(),
            CellValue::number(2.0)
        );
        // Method position is not rewritten (documented limitation:
        // OpenRefine would prepend the receiver as the first
        // element) — a rhai function-not-found error.
        assert!(eval_on("value.argsToArray(1)", 0, 0).is_err());
    }

    // parse uri matches the canonical java test vector
    #[test]
    fn parse_uri_match_canonical_java_test() {
        // OpenRefine's ParseUriTest sampleUri.
        let u = "https://www.openrefine.org:80/documentation#download?format=xml&os=mac";
        let q = |key: &str| format!("parseUri(\"{u}\").{key}");
        assert_eq!(eval_on(&q("scheme"), 0, 0).unwrap(), CellValue::string("https"));
        assert_eq!(
            eval_on(&q("host"), 0, 0).unwrap(),
            CellValue::string("www.openrefine.org")
        );
        assert_eq!(eval_on(&q("port"), 0, 0).unwrap(), CellValue::number(80.0));
        assert_eq!(
            eval_on(&q("path"), 0, 0).unwrap(),
            CellValue::string("/documentation")
        );
        assert_eq!(
            eval_on(&q("fragment"), 0, 0).unwrap(),
            CellValue::string("download")
        );
        assert_eq!(
            eval_on(&q("authority"), 0, 0).unwrap(),
            CellValue::string("www.openrefine.org:80")
        );
        // No real query in this URI (the '?' is inside the fragment).
        assert_eq!(eval_on(&q("query"), 0, 0).unwrap(), CellValue::Null);
        // query_params come out of the fragment's '?' part (the
        // ParseUri.java quirk), not out of the real query.
        assert_eq!(
            eval_on(&q("query_params.format"), 0, 0).unwrap(),
            CellValue::string("xml")
        );
        assert_eq!(
            eval_on(&q("query_params.os"), 0, 0).unwrap(),
            CellValue::string("mac")
        );
        assert_eq!(
            eval_on(&q("query_params.missing"), 0, 0).unwrap(),
            CellValue::Null
        );
    }

    #[test]
    fn parse_uri_handles_common_forms() {
        // A real query (before the fragment) lands in `query` only.
        assert_eq!(
            eval_on("parseUri(\"http://example.com/p?a=1&b=2\").query", 0, 0).unwrap(),
            CellValue::string("a=1&b=2")
        );
        // ...and NOT into query_params (the ParseUri.java quirk).
        assert_eq!(
            eval_on("parseUri(\"http://example.com/p?a=1\").query_params.a", 0, 0).unwrap(),
            CellValue::Null
        );
        // No port -> -1 (java.net.URI.getPort); no fragment -> "".
        assert_eq!(
            eval_on("parseUri(\"http://example.com/p\").port", 0, 0).unwrap(),
            CellValue::number(-1.0)
        );
        assert_eq!(
            eval_on("parseUri(\"http://example.com/p\").fragment", 0, 0).unwrap(),
            CellValue::string("")
        );
        // The scheme is lowercased (java.net.URL normalizes the
        // protocol before toURI).
        assert_eq!(
            eval_on("parseUri(\"HTTP://EXAMPLE.COM/P\").scheme", 0, 0).unwrap(),
            CellValue::string("http")
        );
        // file: with no authority -> null host/authority.
        assert_eq!(
            eval_on("parseUri(\"file:/etc/passwd\").path", 0, 0).unwrap(),
            CellValue::string("/etc/passwd")
        );
        assert_eq!(
            eval_on("parseUri(\"file:/etc/passwd\").host", 0, 0).unwrap(),
            CellValue::Null
        );
        // Percent-escapes decode in path/query/fragment (java.net.URI's
        // decoded getters); '+' is NOT a space (not URLDecoder).
        assert_eq!(
            eval_on("parseUri(\"http://x.com/a%20b+c\").path", 0, 0).unwrap(),
            CellValue::string("/a b+c")
        );
        // userinfo is stripped from the host but kept in authority.
        assert_eq!(
            eval_on("parseUri(\"http://user@example.com:8080/p\").host", 0, 0).unwrap(),
            CellValue::string("example.com")
        );
        assert_eq!(
            eval_on("parseUri(\"http://user@example.com:8080/p\").authority", 0, 0).unwrap(),
            CellValue::string("user@example.com:8080")
        );
        // A non-numeric port makes the authority registry-based in
        // java.net.URI: null host, port -1.
        assert_eq!(
            eval_on("parseUri(\"http://example.com:abc/p\").host", 0, 0).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            eval_on("parseUri(\"http://example.com:abc/p\").port", 0, 0).unwrap(),
            CellValue::number(-1.0)
        );
    }

    #[test]
    fn parse_uri_rejects_invalid_input() {
        // No protocol (Java: MalformedURLException -> EvalError value;
        // here an evaluation error — documented deviation).
        assert!(eval_on("parseUri(\"sampleUri\")", 0, 0).is_err());
        // Unknown protocol handler (the JVM has none for webcal).
        assert!(eval_on("parseUri(\"webcal://example.com/x\")", 0, 0).is_err());
        // Illegal character (Java: URISyntaxException from toURI).
        assert!(eval_on("parseUri(\"http://exa mple.com/\")", 0, 0).is_err());
        // Malformed escape pair.
        assert!(eval_on("parseUri(\"http://x.com/%zz\")", 0, 0).is_err());
        // Malformed query param in the fragment (Java crashes with an
        // uncaught ArrayIndexOutOfBoundsException; we error instead).
        assert!(eval_on("parseUri(\"http://x.com/#f?a\")", 0, 0).is_err());
        // Wrong arity / non-string argument: function-not-found
        // (Java: EvalError).
        assert!(eval_on("parseUri()", 0, 0).is_err());
        assert!(eval_on("parseUri(1)", 0, 0).is_err());
        // Null receiver -> null (engine-wide convention; Java returns
        // an EvalError — listed in the module docs deviations).
        // () is the rhai unit literal (null is a reserved keyword).
        assert_eq!(eval_on("parseUri(())", 0, 0).unwrap(), CellValue::Null);
    }

    /// A grid whose first cell carries extended data (three
    /// properties: a string, a number and a boolean) and whose
    /// second cell carries none.
    fn ext_grid() -> Grid {
        let cm = ColumnModel::new(vec!["name".to_string(), "alt".to_string()]).unwrap();
        let mut with_ext = Cell::new(CellValue::string("Douglas Adams"));
        let mut ext = CellExtData::new();
        ext.insert("P569", CellValue::string("1952-03-11"));
        ext.insert("P31", CellValue::number(5.0));
        ext.insert("P21", CellValue::boolean(true));
        with_ext.set_ext_data(Some(ext));
        let plain = Cell::new(CellValue::string("Bob"));
        Grid::with_rows(cm, vec![Row::new(vec![with_ext, plain])]).unwrap()
    }

    #[test]
    fn cell_recon_ext_exposes_extended_data() {
        let g = ext_grid();
        // Cell with ext data: property access returns the value,
        // with the same CellValue -> rhai mapping as `cells`.
        assert_eq!(
            eval("cell.recon.ext.P569", &g, 0, 0).unwrap(),
            CellValue::string("1952-03-11")
        );
        assert_eq!(
            eval("cell.recon.ext.P31", &g, 0, 0).unwrap(),
            CellValue::number(5.0)
        );
        assert_eq!(
            eval("cell.recon.ext.P21", &g, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Bracket access works too (required for property ids that
        // are not valid identifiers).
        assert_eq!(
            eval("cell.recon.ext[\"P569\"]", &g, 0, 0).unwrap(),
            CellValue::string("1952-03-11")
        );
        // Chained access for a missing id -> null (rhai map
        // semantics), on a cell that HAS extended data.
        assert_eq!(
            eval("cell.recon.ext.P999", &g, 0, 0).unwrap(),
            CellValue::Null
        );
        // Cell without ext data: the ext map is empty, so every id
        // evaluates to null rather than erroring.
        assert_eq!(
            eval("cell.recon.ext.P569", &g, 0, 1).unwrap(),
            CellValue::Null
        );
        assert_eq!(
            eval("cell.recon.ext[\"P569\"]", &g, 0, 1).unwrap(),
            CellValue::Null
        );
        // The ext map itself jsonizes: `{ }` for the plain cell,
        // sorted keys in Jackson's pretty format for the populated
        // one (see jsonize_value).
        assert_eq!(
            eval("jsonize(cell.recon.ext)", &g, 0, 1).unwrap(),
            CellValue::string("{ }")
        );
        assert_eq!(
            eval("jsonize(cell.recon.ext)", &g, 0, 0).unwrap(),
            CellValue::string(
                "{\n  \"P21\" : true,\n  \"P31\" : 5.0,\n  \"P569\" : \"1952-03-11\"\n}"
            )
        );
        // jsonize(cell.recon) carries the ext key with its entries
        // (the exact nested format is pinned by the equality above;
        // the plain cell's empty ext map is covered by the jsonize
        // test).
        match eval("jsonize(cell.recon)", &g, 0, 0).unwrap() {
            CellValue::String(s) => {
                assert!(s.contains("ext"), "{s}");
                assert!(s.contains("P569"), "{s}");
                assert!(s.contains("1952-03-11"), "{s}");
                assert!(s.contains("P31"), "{s}");
                assert!(s.contains("5.0"), "{s}");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn strip_is_the_trim_alias() {
        // `strip` is registered as GREL's trim alias (there is no
        // canonical Strip.java; OpenRefine maps the name to Trim).
        assert_eq!(
            eval_on("strip(\"  x  \")", 0, 0).unwrap(),
            CellValue::string("x")
        );
        assert_eq!(eval_on("strip(\"\")", 0, 0).unwrap(), CellValue::string(""));
        // sample_grid's (0,0) is " Alice".
        assert_eq!(
            eval_on("strip(value)", 0, 0).unwrap(),
            eval_on("trim(value)", 0, 0).unwrap()
        );
        assert_eq!(
            eval_on("strip(value)", 0, 0).unwrap(),
            CellValue::string("Alice")
        );
        // Null receiver -> null; an error receiver propagates the
        // error value (date_grid's (0,1) is an error cell).
        assert_eq!(eval_on("strip(())", 0, 0).unwrap(), CellValue::Null);
        let dg = date_grid();
        assert_eq!(
            eval("strip(value)", &dg, 0, 1).unwrap(),
            CellValue::error("boom")
        );
    }

    #[test]
    fn escape_url_path_form_fragment_modes() {
        // "urlform" is Guava's urlFormParameterEscaper, identical to
        // URLEncoder ("url" mode): alphanumerics and "-_.*" are
        // kept, space becomes '+'.
        assert_eq!(
            eval_on("escape(\"a b&c=d\", \"urlform\")", 0, 0).unwrap(),
            CellValue::string("a+b%26c%3Dd")
        );
        assert_eq!(
            eval_on("escape(\"a b~\", \"url\")", 0, 0).unwrap(),
            eval_on("escape(\"a b~\", \"urlform\")", 0, 0).unwrap()
        );
        // "~" is not in the form safe set.
        assert_eq!(
            eval_on("escape(\"~\", \"urlform\")", 0, 0).unwrap(),
            CellValue::string("%7E")
        );
        // "urlpath": Guava's urlPathSegmentEscaper plus Escape.java's
        // %2F -> "/" post-step, so slashes survive.
        assert_eq!(
            eval_on("escape(\"a/b c\", \"urlpath\")", 0, 0).unwrap(),
            CellValue::string("a/b%20c")
        );
        // A literal "%2F" in the input escapes to "%252F" and is not
        // touched by the post-step.
        assert_eq!(
            eval_on("escape(\"%2F\", \"urlpath\")", 0, 0).unwrap(),
            CellValue::string("%252F")
        );
        // Path-segment safe characters pass through; "?" and "#" do
        // not.
        assert_eq!(
            eval_on("escape(\"~!*'()\", \"urlpath\")", 0, 0).unwrap(),
            CellValue::string("~!*'()")
        );
        assert_eq!(
            eval_on("escape(\"a?b#c\", \"urlpath\")", 0, 0).unwrap(),
            CellValue::string("a%3Fb%23c")
        );
        // "urlfragment" additionally keeps "/" and "?".
        assert_eq!(
            eval_on("escape(\"a/b?c d\", \"urlfragment\")", 0, 0).unwrap(),
            CellValue::string("a/b?c%20d")
        );
        assert_eq!(
            eval_on("escape(\"#\", \"urlfragment\")", 0, 0).unwrap(),
            CellValue::string("%23")
        );
        // Non-ASCII characters escape as their UTF-8 bytes.
        assert_eq!(
            eval_on("escape(\"é\", \"urlpath\")", 0, 0).unwrap(),
            CellValue::string("%C3%A9")
        );
        // Modes are case-insensitive.
        assert_eq!(
            eval_on("escape(\"a b\", \"URLPATH\")", 0, 0).unwrap(),
            CellValue::string("a%20b")
        );
    }

    // ----- Edge-case audit (null/error receiver propagation) --------

    /// A one-column grid for the receiver-propagation audit: row 0
    /// holds null, row 1 an error value, row 2 a plain string.
    fn audit_grid() -> Grid {
        Grid::with_rows(
            ColumnModel::new(vec!["name".to_string()]).unwrap(),
            vec![
                Row::from_values(vec![CellValue::Null]),
                Row::from_values(vec![CellValue::Error("boom".to_string())]),
                Row::from_values(vec![CellValue::string("x")]),
            ],
        )
        .unwrap()
    }

    // null receiver yields null across the library
    #[test]
    fn null_receiver_yields_null_across_library() {
        let g = audit_grid();
        // Every function with a unit-receiver overload — the
        // engine-wide convention, verified against the registrations
        // in build_engine.
        let exprs = [
            "value.trim()",
            "value.strip()",
            "value.toUppercase()",
            "value.toLowercase()",
            "value.toTitlecase()",
            "value.length()",
            "value.contains(\"x\")",
            "value.startsWith(\"x\")",
            "value.endsWith(\"x\")",
            "value.indexOf(\"x\")",
            "value.lastIndexOf(\"x\")",
            "value.split(\",\")",
            "value.substring(0, 1)",
            "value.replace(\"a\", \"b\")",
            "value.chomp(\"x\")",
            "value.replaceChars(\"a\", \"b\")",
            "value.replaceEach([\"a\"], [\"b\"])",
            "value.escape(\"html\")",
            "value.unescape(\"html\")",
            "value.normalize()",
            "value.smartSplit()",
            "value.partition(\"x\")",
            "value.rpartition(\"x\")",
            "value.parseUri()",
            "value.unicode()",
            "value.find(\"x\")",
            "match(value, \"x\")",
            "value.md5()",
            "value.sha1()",
            "value.encode(\"base64\")",
            "value.decode(\"base64\")",
            "value.fingerprint()",
            "value.ngramFingerprint(2)",
            "value.phonetic(\"cologne\")",
            "value.levenshteinDistance(\"x\")",
            "value.ngram(2)",
            "value.splitByLengths(2)",
            "value.toNumber()",
            "value.diff(\"x\")",
            "value.datePart(\"year\")",
            "value.inc(1, \"day\")",
            "value.toDate()",
            "value.timeSinceUnixEpochToDate()",
            "value.join(\",\")",
            "value.sort()",
            "value.reverse()",
            "value.uniques()",
            "value.sum()",
            "value.get(0)",
            "value.get(0, 1)",
            "value.slice(0, 1)",
            "value.inArray(\"x\")",
            "value.zip([1])",
            "parseJson(value)",
            "getFields(value)",
            "cleanColumnName(value)",
            "not(value)",
            "and(value, true)",
            "or(value, false)",
            "xor(value, true)",
        ];
        for expr in exprs {
            assert_eq!(
                eval(expr, &g, 0, 0).unwrap(),
                CellValue::Null,
                "expression {expr:?} must yield null for a null receiver"
            );
        }
    }

    // null receiver special cases match the documented convention
    #[test]
    fn null_receiver_special_cases_match() {
        let g = audit_grid();
        // Dynamic-receiver functions that answer about null directly.
        assert_eq!(eval("isBlank(value)", &g, 0, 0).unwrap(), CellValue::boolean(true));
        assert_eq!(eval("isNull(value)", &g, 0, 0).unwrap(), CellValue::boolean(true));
        assert_eq!(eval("isError(value)", &g, 0, 0).unwrap(), CellValue::boolean(false));
        assert_eq!(
            eval("isNumeric(value)", &g, 0, 0).unwrap(),
            CellValue::boolean(false)
        );
        assert_eq!(eval("type(value)", &g, 0, 0).unwrap(), CellValue::string("null"));
        assert_eq!(
            eval("hasField(value, \"x\")", &g, 0, 0).unwrap(),
            CellValue::boolean(false)
        );
        // jsonize serializes null as the string "null" (Jsonize.java).
        assert_eq!(
            eval("jsonize(value)", &g, 0, 0).unwrap(),
            CellValue::string("null")
        );
        // toString renders null as "null" (OpenRefine issue #1635).
        assert_eq!(
            eval("toString(value)", &g, 0, 0).unwrap(),
            CellValue::string("null")
        );
        // coalesce skips null; a null if-condition takes the else
        // branch (OpenRefine semantics); forNonBlank treats null as
        // blank.
        assert_eq!(
            eval("coalesce(value, \"fallback\")", &g, 0, 0).unwrap(),
            CellValue::string("fallback")
        );
        assert_eq!(
            eval("if(value, \"a\", \"b\")", &g, 0, 0).unwrap(),
            CellValue::string("b")
        );
        assert_eq!(
            eval("forNonBlank(value, v, v, \"blank\")", &g, 0, 0).unwrap(),
            CellValue::string("blank")
        );
    }

    // documented non propagating functions error on null
    #[test]
    fn documented_non_propagating_functions_err() {
        let g = audit_grid();
        // Numeric functions, mod, range and multinomial deliberately
        // do not null-propagate (see the module docs): a null receiver
        // or argument is an evaluation error.
        let exprs = [
            "value.abs()",
            "value.round()",
            "value.floor()",
            "value.ceil()",
            "value.mod(2)",
            "value.pow(2)",
            "value.sqrt()",
            "value.log()",
            "value.min(1)",
            "value.gcd(2)",
            "value.fact()",
            "value.combin(2)",
            "value.even()",
            "value.quotient(2)",
            "range(value)",
            "multinomial(value)",
        ];
        for expr in exprs {
            assert!(
                eval(expr, &g, 0, 0).is_err(),
                "expression {expr:?} must error for a null receiver"
            );
        }
    }

    // error receiver propagates across the library
    #[test]
    fn err_receiver_propagates_across_library() {
        let g = audit_grid();
        // Error values propagate unchanged through functions with
        // GrelError overloads.
        assert_eq!(
            eval("value.trim()", &g, 1, 0).unwrap(),
            CellValue::Error("boom".to_string())
        );
        assert_eq!(
            eval("value.abs()", &g, 1, 0).unwrap(),
            CellValue::Error("boom".to_string())
        );
        assert_eq!(
            eval("value.md5()", &g, 1, 0).unwrap(),
            CellValue::Error("boom".to_string())
        );
        // ...and are visible to the type functions.
        assert_eq!(eval("isError(value)", &g, 1, 0).unwrap(), CellValue::boolean(true));
        assert_eq!(eval("type(value)", &g, 1, 0).unwrap(), CellValue::string("error"));
        // jsonize refuses error values (documented), and an error
        // if-condition surfaces as an evaluation error (documented
        // audit finding).
        assert!(eval("jsonize(value)", &g, 1, 0).is_err());
        assert!(eval("if(value, \"a\", \"b\")", &g, 1, 0).is_err());
        // Sanity: the plain-string row evaluates normally.
        assert_eq!(
            eval("value.trim()", &g, 2, 0).unwrap(),
            CellValue::string("x")
        );
    }

    // get fields extracts keys from maps and arrays
    #[test]
    fn get_fields_extracts_keys_maps_arrays() {
        let g = audit_grid();
        // A map yields its keys, sorted for determinism.
        assert_eq!(
            eval(
                "getFields(parseJson(\"{\\\"b\\\": 1, \\\"a\\\": 2}\")).join(\",\")",
                &g,
                2,
                0
            )
            .unwrap(),
            CellValue::string("a,b")
        );
        // An array yields the union of its map elements' keys
        // (deduplicated, sorted); non-map elements are ignored.
        assert_eq!(
            eval(
                "getFields(parseJson(\"[{\\\"x\\\": 1}, {\\\"y\\\": 2, \\\"x\\\": 3}, 42]\")).join(\",\")",
                &g,
                2,
                0
            )
            .unwrap(),
            CellValue::string("x,y")
        );
        // An empty map yields an empty array.
        assert_eq!(
            eval("getFields(parseJson(\"{}\")).length()", &g, 2, 0).unwrap(),
            CellValue::number(0.0)
        );
        // The recon map exposes its field names (all six keys are
        // present even when the cell has no recon data).
        assert_eq!(
            eval("getFields(cell.recon).join(\",\")", &g, 2, 0).unwrap(),
            CellValue::string("candidates,error,ext,judgment,match,service")
        );
        // Null yields null; an error value propagates; scalars error.
        assert_eq!(eval("getFields(value)", &g, 0, 0).unwrap(), CellValue::Null);
        assert_eq!(
            eval("getFields(value)", &g, 1, 0).unwrap(),
            CellValue::Error("boom".to_string())
        );
        assert!(eval("getFields(\"x\")", &g, 2, 0).is_err());
        assert!(eval("getFields(42)", &g, 2, 0).is_err());
    }

    #[test]
    fn clean_column_name_grel_function() {
        let g = sample_grid();
        assert_eq!(
            eval("cleanColumnName(\"  First   Name  \")", &g, 0, 0).unwrap(),
            CellValue::string("First Name")
        );
        assert_eq!(
            eval("cleanColumnName(\"first(name)\")", &g, 0, 0).unwrap(),
            CellValue::string("first name")
        );
        // Method-call form.
        assert_eq!(
            eval("\" a  b \".cleanColumnName()", &g, 0, 0).unwrap(),
            CellValue::string("a b")
        );
        // Null receiver yields null (standard overload).
        assert_eq!(
            eval("cleanColumnName(cells[\"nope\"])", &g, 0, 0).unwrap(),
            CellValue::Null
        );
    }

    // unicode type reports java category names per code point
    #[test]
    fn uni_type_reports_java_category_names_per() {
        let g = sample_grid();
        // One entry per Unicode code point, with Java Character.getType
        // names (UnicodeType.java's translateType table).
        assert_eq!(
            eval("unicodeType(\"Ab1!\").join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string(
                "uppercase letter|lowercase letter|decimal digit number|other punctuation"
            )
        );
        assert_eq!(
            eval("unicodeType(\" \").join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("space separator")
        );
        assert_eq!(
            eval("unicodeType(\"中\").join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("other letter")
        );
        // Astral characters yield one entry per code point (deviation
        // per OpenRefine issue #8076; master yields the code point's
        // category at the lead-surrogate index and "surrogate" at the
        // trail index).
        assert_eq!(
            eval("unicodeType(\"😀\").join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("other symbol")
        );
        assert_eq!(
            eval("unicodeType(\"a😀b\").join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("lowercase letter|other symbol|lowercase letter")
        );
        // CJK Ext B (U+20000, category Lo).
        assert_eq!(
            eval("unicodeType(\"𠀀\").join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("other letter")
        );
        // Non-string scalars are stringified first, as in OpenRefine.
        assert_eq!(
            eval("unicodeType(42).join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("decimal digit number|decimal digit number")
        );
        // Null receiver returns null, as in OpenRefine.
        assert_eq!(
            eval("unicodeType(cells[\"nope\"])", &g, 0, 0).unwrap(),
            CellValue::Null
        );
    }

    // split by char type groups runs by category
    #[test]
    fn split_char_type_groups_runs_category() {
        let g = sample_grid();
        // Letter/digit/letter runs (commons-lang splitByCharacterType).
        assert_eq!(
            eval("splitByCharType(\"abc123Def\").join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("abc|123|D|ef")
        );
        // Uppercase and lowercase are different categories, so the
        // capital splits off from the following lowercase run.
        assert_eq!(
            eval("splitByCharType(\"Hello\").join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("H|ello")
        );
        // Empty input yields an empty array (commons-lang).
        assert_eq!(
            eval("splitByCharType(\"\").length()", &g, 0, 0).unwrap(),
            CellValue::number(0.0)
        );
        // Astral characters segment as surrogate-pair runs (UTF-16
        // units, like Java) and recombine losslessly.
        assert_eq!(
            eval("splitByCharType(\"a😀b\").join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("a|😀|b")
        );
        // Non-string scalars are stringified first, as in OpenRefine.
        assert_eq!(
            eval("splitByCharType(42).join(\"|\")", &g, 0, 0).unwrap(),
            CellValue::string("42")
        );
        // Null receiver returns null here; OpenRefine raises an
        // EvalError (documented deviation).
        assert_eq!(
            eval("splitByCharType(cells[\"nope\"])", &g, 0, 0).unwrap(),
            CellValue::Null
        );
    }

    // ----- AST reuse, scope pruning, validate_syntax, preview ---------

    // validate syntax accepts valid grel and rejects invalid syntax
    #[test]
    fn vld_syntax_accepts_valid_grel_rej_inv() {
        for expr in [
            "value.trim().toLowercase()",
            "if(isBlank(value), \"x\", cells[\"city\"])",
            "rowAt(0).cells[\"name\"]",
            "with(value, v, v.trim())",
            "value.match(/foo/i)",
            "cell.recon.match.id",
            "null",
        ] {
            assert!(validate_syntax(expr).is_ok(), "expected valid syntax: {expr}");
        }

        for expr in ["value.trim(", "1 + * 2", "[1, 2"] {
            assert!(
                matches!(validate_syntax(expr), Err(RefineError::Expression(_))),
                "expected syntax error: {expr}"
            );
        }

        let huge = format!("value{}", " ".repeat(MAX_EXPR_CHARS));
        assert!(matches!(
            validate_syntax(&huge),
            Err(RefineError::Expression(_))
        ));
    }

    // preview column with options respects limit and keeps full grid context
    #[test]
    fn prv_col_w_opts_respects_limit_keeps_full() {
        let grid = sample_grid();
        let default_opts = TransformOptions::default();

        assert_eq!(
            preview_column_with_options(&grid, 0, "value.trim()", &default_opts, 0).unwrap(),
            Vec::<CellValue>::new()
        );
        assert_eq!(
            preview_column_with_options(&grid, 0, "value.trim()", &default_opts, 2).unwrap(),
            vec![CellValue::string("Alice"), CellValue::string("Bob")]
        );
        assert_eq!(
            preview_column_with_options(&grid, 0, "value.trim()", &default_opts, 10).unwrap(),
            vec![
                CellValue::string("Alice"),
                CellValue::string("Bob"),
                CellValue::Null,
            ]
        );
        // Full grid context is preserved for rowAt even when limit < grid.len().
        assert_eq!(
            preview_column_with_options(&grid, 0, "rowAt(2).cells[\"city\"]", &default_opts, 1)
                .unwrap(),
            vec![CellValue::string("Lyon")]
        );
        assert!(matches!(
            preview_column_with_options(&grid, 9, "value", &default_opts, 1),
            Err(RefineError::ColumnIndexOutOfBounds { index: 9, len: 3 })
        ));
        let keep = TransformOptions {
            on_error: OnError::KeepOriginal,
        };
        assert_eq!(
            preview_column_with_options(&grid, 0, "value.substring(10)", &keep, 1).unwrap(),
            vec![CellValue::string(" Alice")]
        );
        let err = preview_column_with_options(&grid, 0, "value.substring(10)", &default_opts, 1)
            .unwrap_err();
        assert!(matches!(err, RefineError::Expression(m) if m.contains("row 0")));
    }

    // analyze scope needs prunes unused bindings
    #[test]
    fn analyze_scope_needs_prunes_unused() {
        assert_eq!(
            analyze_scope_needs("value.trim()"),
            ScopeNeeds {
                needs_value: true,
                ..ScopeNeeds::default()
            }
        );
        assert_eq!(
            analyze_scope_needs("cells.grel_index(\"row\").value"),
            ScopeNeeds {
                needs_cells: true,
                ..ScopeNeeds::default()
            }
        );
        let row_needs = analyze_scope_needs("row.cells.grel_index(\"city\")");
        assert_eq!(
            row_needs,
            ScopeNeeds {
                needs_row: true,
                ..ScopeNeeds::default()
            }
        );
        assert!(row_needs.needs_records());

        let row_at_needs = analyze_scope_needs("rowAt(0).cells.grel_index(\"name\")");
        assert_eq!(
            row_at_needs,
            ScopeNeeds {
                needs_row_at: true,
                ..ScopeNeeds::default()
            }
        );
        assert!(row_at_needs.needs_records());

        assert_eq!(
            analyze_scope_needs("rowAt(row.index - 1)"),
            ScopeNeeds {
                needs_row: true,
                needs_row_at: true,
                ..ScopeNeeds::default()
            }
        );
        assert_eq!(
            analyze_scope_needs("0..rowIndex"),
            ScopeNeeds {
                needs_row_index: true,
                ..ScopeNeeds::default()
            }
        );
        assert_eq!(
            analyze_scope_needs("\"rowAt cells row cell value\""),
            ScopeNeeds::default()
        );
        assert_eq!(
            analyze_scope_needs("cell.recon.id"),
            ScopeNeeds {
                needs_cell: true,
                ..ScopeNeeds::default()
            }
        );
        assert_eq!(
            analyze_scope_needs("columnName"),
            ScopeNeeds {
                needs_column_name: true,
                ..ScopeNeeds::default()
            }
        );
        assert_eq!(
            analyze_scope_needs("PI"),
            ScopeNeeds {
                needs_pi: true,
                ..ScopeNeeds::default()
            }
        );
        assert!(analyze_scope_needs("`${cells.grel_index(\"city\")}`").needs_cells);
    }

    // ast reuse matches eval and isolates scope between rows
    #[test]
    fn ast_reuse_match_eval_isolates_scope_btw() {
        let grid = sample_grid();
        let opts = TransformOptions::default();
        for expr in [
            "value.trim()",
            "cells[\"city\"]",
            "row.index + \":\" + row.columnNames[0]",
            "if row.index > 0 { rowAt(row.index - 1).cells[\"name\"] } else { \"first\" }",
            "columnName + \":\" + rowIndex",
            "cell.value",
            "PI",
        ] {
            let expected: Vec<CellValue> = (0..grid.len())
                .map(|r| eval(expr, &grid, r, 0).unwrap())
                .collect();
            let actual = transform_column_with_options(&grid, 0, expr, &opts).unwrap();
            assert_eq!(actual, expected, "mismatch for expression: {expr}");
        }

        // Top-level `let` in one row must not leak into the reused scope.
        assert_eq!(
            transform_column_with_options(&grid, 0, "let x = rowIndex; x", &opts).unwrap(),
            vec![
                CellValue::number(0.0),
                CellValue::number(1.0),
                CellValue::number(2.0),
            ]
        );
        assert_eq!(
            transform_rows_with_options(&grid, &[2, 0], 0, "cells[\"city\"]", &opts).unwrap(),
            vec![
                (2, CellValue::string("Lyon")),
                (0, CellValue::string("Paris")),
            ]
        );
    }

    #[test]
    fn compile_error_honors_on_error_policies() {
        let grid = sample_grid();
        let expr = "value.trim(";

        let fail_fast = transform_column_with_options(
            &grid,
            0,
            expr,
            &TransformOptions {
                on_error: OnError::FailFast,
            },
        )
        .unwrap_err();
        assert!(matches!(fail_fast, RefineError::Expression(m) if m.contains("row 0")));

        let keep = TransformOptions {
            on_error: OnError::KeepOriginal,
        };
        assert_eq!(
            transform_column_with_options(&grid, 0, expr, &keep).unwrap(),
            vec![
                CellValue::string(" Alice"),
                CellValue::string("Bob"),
                CellValue::Null,
            ]
        );

        let stored = transform_column_with_options(
            &grid,
            0,
            expr,
            &TransformOptions {
                on_error: OnError::StoreError,
            },
        )
        .unwrap();
        assert_eq!(stored.len(), 3);
        assert!(stored.iter().all(|v| matches!(v, CellValue::Error(_))));

        assert_eq!(
            transform_column_with_options(
                &grid,
                0,
                expr,
                &TransformOptions {
                    on_error: OnError::StoreBlank,
                },
            )
            .unwrap(),
            vec![CellValue::Null, CellValue::Null, CellValue::Null]
        );

        assert_eq!(
            preview_column_with_options(&grid, 0, expr, &keep, 2).unwrap(),
            vec![CellValue::string(" Alice"), CellValue::string("Bob")]
        );
        assert_eq!(
            transform_rows_with_options(&grid, &[2, 0], 0, expr, &keep).unwrap(),
            vec![(2, CellValue::Null), (0, CellValue::string(" Alice"))]
        );
        let row_fail_fast = transform_rows_with_options(
            &grid,
            &[2, 0],
            0,
            expr,
            &TransformOptions {
                on_error: OnError::FailFast,
            },
        )
        .unwrap_err();
        assert!(matches!(row_fail_fast, RefineError::Expression(m) if m.contains("row 2")));
    }

    fn force_rhai_preview(
        grid: &Grid,
        col: usize,
        expr: &str,
        on_error: OnError,
        limit: usize,
    ) -> Result<Vec<CellValue>, RefineError> {
        let count = grid.len().min(limit);
        let rewritten = rw_ctrl(expr)?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut compiled = CompiledRhaiTransform::compile(grid, col, &rewritten)?;
        let mut values = Vec::with_capacity(count);
        for row in 0..count {
            values.push(compiled.eval_row(grid, row, col, on_error)?);
        }
        Ok(values)
    }

    fn force_rhai_rows(
        grid: &Grid,
        rows: &[usize],
        col: usize,
        expr: &str,
        on_error: OnError,
    ) -> Result<Vec<(usize, CellValue)>, RefineError> {
        let rewritten = rw_ctrl(expr)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let mut compiled = CompiledRhaiTransform::compile(grid, col, &rewritten)?;
        let mut values = Vec::with_capacity(rows.len());
        for &row in rows {
            let value = compiled.eval_row(grid, row, col, on_error)?;
            values.push((row, value));
        }
        Ok(values)
    }

    fn assert_same_result<T: PartialEq + std::fmt::Debug>(
        actual: Result<T, RefineError>,
        expected: Result<T, RefineError>,
        ctx: &str,
    ) {
        match (actual, expected) {
            (Ok(a), Ok(e)) => assert_eq!(a, e, "{ctx}"),
            (Err(a), Err(e)) => assert_eq!(a.to_string(), e.to_string(), "{ctx}"),
            (a, e) => panic!("{ctx}: mismatch between actual {a:?} and expected {e:?}"),
        }
    }

    fn mixed_types_grid() -> Grid {
        let cm = ColumnModel::new(vec!["val".to_string(), "other".to_string()]).unwrap();
        let date = CellValue::date("2024-06-15T12:30:00Z").unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("  Alice  "), CellValue::Null]),
            Row::from_values(vec![CellValue::string(""), CellValue::string("Paris")]),
            Row::from_values(vec![CellValue::string("   "), CellValue::Null]),
            Row::from_values(vec![
                CellValue::string(" \x0B\u{00A0}hi\u{00A0} "),
                CellValue::number(7.5),
            ]),
            Row::from_values(vec![CellValue::string("  CAFÉ  "), CellValue::boolean(false)]),
            Row::from_values(vec![CellValue::string("  straße  "), date.clone()]),
            Row::from_values(vec![CellValue::Null, CellValue::error("other boom")]),
            Row::from_values(vec![CellValue::error("boom"), CellValue::Null]),
            Row::from_values(vec![CellValue::number(42.5), CellValue::string("Lyon")]),
            Row::from_values(vec![CellValue::boolean(true), CellValue::Null]),
            Row::from_values(vec![date, CellValue::string("Berlin")]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    // fast expr parser matches canonical and rejects others
    #[test]
    fn fast_expr_parser_match_canonical_rej() {
        assert_eq!(parse_fast_expr("value"), Some(FastExpr::Value));
        assert_eq!(parse_fast_expr("  value  "), Some(FastExpr::Value));
        assert_eq!(parse_fast_expr("value.trim()"), Some(FastExpr::Trim));
        assert_eq!(
            parse_fast_expr("value.toLowercase()"),
            Some(FastExpr::ToLowercase)
        );
        assert_eq!(
            parse_fast_expr("value.toUppercase()"),
            Some(FastExpr::ToUppercase)
        );
        assert_eq!(
            parse_fast_expr("value.trim().toLowercase()"),
            Some(FastExpr::TrimLowercase)
        );
        assert_eq!(
            parse_fast_expr("value.trim().toUppercase()"),
            Some(FastExpr::TrimUppercase)
        );
        assert_eq!(
            parse_fast_expr("if(isBlank(value), \"N/A\", value)"),
            Some(FastExpr::IfBlank("N/A"))
        );
        assert_eq!(
            parse_fast_expr("if(isBlank(value),\"\",value)"),
            Some(FastExpr::IfBlank(""))
        );
        assert_eq!(
            parse_fast_expr("if(isBlank(value), 'it\"s', value)"),
            Some(FastExpr::IfBlank("it\"s"))
        );
        assert_eq!(
            parse_fast_expr("if(isBlank(value), \"it's\", value)"),
            Some(FastExpr::IfBlank("it's"))
        );
        assert_eq!(
            parse_fast_expr("if(value.isBlank(), \"N/A\", value)"),
            Some(FastExpr::IfBlank("N/A"))
        );
        assert_eq!(
            parse_fast_expr("if(value.isBlank(), 'it\"s', value)"),
            Some(FastExpr::IfBlank("it\"s"))
        );
        assert_eq!(parse_fast_expr("isBlank(value)"), Some(FastExpr::IsBlank));
        assert_eq!(parse_fast_expr("value.isBlank()"), Some(FastExpr::IsBlank));
        assert_eq!(
            parse_fast_expr("cells[\"city\"]"),
            Some(FastExpr::CellsGet("city"))
        );
        assert_eq!(
            parse_fast_expr("cells['city']"),
            Some(FastExpr::CellsGet("city"))
        );
        assert_eq!(
            parse_fast_expr("cells[\"city\"].value"),
            Some(FastExpr::CellsGetValue("city"))
        );
        assert_eq!(
            parse_fast_expr("cells['first name'].value"),
            Some(FastExpr::CellsGetValue("first name"))
        );

        let rejected = [
            "value.trim() + \"x\"",
            "value.trim(1)",
            "value.strip()",
            "value.toLowercase().trim()",
            "value .trim()",
            "if(isBlank(value), \"a\\\"b\", value)",
            "if(isBlank(value), 'a\\'b', value)",
            "if(isBlank(value), \"a\\nb\", value)",
            "if(isBlank(value), \"a\nb\", value)",
            "if(isBlank(value), \"x\" + \"y\", value)",
            "if( isBlank(value), \"x\", value)",
            "if(value == \"a\", value.substring(1, 2, 3), value)",
            "if(value == \"a\", error(\"boom\"), value)",
            "if(value == \"a\", value.trim(), \"b\", \"c\")",
            "if(value == \"a\", , value)",
            "if(value == \"a\", \"x\", value) + \"y\"",
            "isBlank(value, 1)",
            "value.isBlank(1)",
            "cells[\"a\" + \"b\"]",
            "cells[\"a\\\"b\"]",
            "cells[\"city\"].trim()",
            "cells[0]",
            "cells[ \"city\" ]",
            "row.cells[\"city\"]",
        ];
        for expr in rejected {
            assert_eq!(parse_fast_expr(expr), None, "should reject {expr:?}");
        }

        let oversized = format!("if(isBlank(value), \"{}\", value)", "x".repeat(MAX_EXPR_CHARS));
        assert_eq!(parse_fast_expr(&oversized), None);
    }

    // fast trim and case match stdlib including unicode and vtab
    #[test]
    fn fast_trim_case_match_stdlib_including() {
        let samples = [
            "",
            "   ",
            "\t\x0B\x0C\r\n",
            "\u{00A0}  hi \u{2003}",
            "\u{00A0}",
            "  hello\u{00A0}",
            "\u{00A0}hello  ",
            "  Alice  ",
            "CAFÉ",
            "  straße  ",
            "  ASCII 123  ",
        ];
        for s in samples {
            assert_eq!(fast_trim_slice(s), s.trim(), "trim mismatch for {s:?}");
            assert_eq!(
                fast_to_lowercase(s),
                s.to_lowercase(),
                "lowercase mismatch for {s:?}"
            );
            assert_eq!(
                fast_to_uppercase(s),
                s.to_uppercase(),
                "uppercase mismatch for {s:?}"
            );
        }
    }

    // fast expr matches rhai across all cell types and on error policies
    #[test]
    fn fast_expr_match_rhai_across_cell_types() {
        let grid = mixed_types_grid();
        let exprs = [
            "value",
            "value.trim()",
            "value.toLowercase()",
            "value.toUppercase()",
            "value.trim().toLowercase()",
            "value.trim().toUppercase()",
            "if(isBlank(value), \"FALLBACK\", value)",
            "if(isBlank(value), 'it\"s', value)",
            "if(isBlank(value), \"it's\", value)",
            "if(value.isBlank(), \"FALLBACK\", value)",
            "if(value.isBlank(), 'it\"s', value)",
            "isBlank(value)",
            "value.isBlank()",
            "cells[\"other\"]",
            "cells[\"other\"].value",
            "cells[\"missing\"]",
            "cells[\"missing\"].value",
        ];
        let policies = [
            OnError::FailFast,
            OnError::KeepOriginal,
            OnError::StoreError,
            OnError::StoreBlank,
        ];
        let row_subset = [10, 0, 2, 6, 7, 8, 9];

        for expr in exprs {
            assert!(validate_syntax(expr).is_ok(), "validate_syntax for {expr:?}");
            assert_eq!(
                resolve_fast_expr(expr, &grid).is_some(),
                !expr.contains("missing"),
                "resolve_fast_expr presence for {expr:?}"
            );
            for on_error in policies {
                let opts = TransformOptions { on_error };
                assert_same_result(
                    transform_column_with_options(&grid, 0, expr, &opts),
                    force_rhai_preview(&grid, 0, expr, on_error, grid.len()),
                    &format!("transform {expr} {on_error:?}"),
                );
                for limit in [0, 5, 100] {
                    assert_same_result(
                        preview_column_with_options(&grid, 0, expr, &opts, limit),
                        force_rhai_preview(&grid, 0, expr, on_error, limit),
                        &format!("preview({limit}) {expr} {on_error:?}"),
                    );
                }
                assert_same_result(
                    transform_rows_with_options(&grid, &[], 0, expr, &opts),
                    force_rhai_rows(&grid, &[], 0, expr, on_error),
                    &format!("rows([]) {expr} {on_error:?}"),
                );
                assert_same_result(
                    transform_rows_with_options(&grid, &row_subset, 0, expr, &opts),
                    force_rhai_rows(&grid, &row_subset, 0, expr, on_error),
                    &format!("rows(subset) {expr} {on_error:?}"),
                );
            }
        }

        // Verify isBlank parity explicitly: Null, Error, and "" take the fallback,
        // while whitespace-only strings and non-string scalars stay untouched.
        let replaced = transform_column_with_options(
            &grid,
            0,
            "if(isBlank(value), \"FALLBACK\", value)",
            &TransformOptions::default(),
        )
        .unwrap();
        assert_eq!(replaced[0], CellValue::string("  Alice  "));
        assert_eq!(replaced[1], CellValue::string("FALLBACK"));
        assert_eq!(replaced[2], CellValue::string("   "));
        assert_eq!(replaced[6], CellValue::string("FALLBACK"));
        assert_eq!(replaced[7], CellValue::string("FALLBACK"));
        assert_eq!(replaced[8], CellValue::number(42.5));
        assert_eq!(replaced[9], CellValue::boolean(true));

        let flags = transform_column_with_options(
            &grid,
            0,
            "isBlank(value)",
            &TransformOptions::default(),
        )
        .unwrap();
        assert_eq!(flags[0], CellValue::boolean(false));
        assert_eq!(flags[1], CellValue::boolean(true));
        assert_eq!(flags[2], CellValue::boolean(false));
        assert_eq!(flags[6], CellValue::boolean(true));
        assert_eq!(flags[7], CellValue::boolean(true));
        assert_eq!(flags[8], CellValue::boolean(false));
        assert_eq!(flags[9], CellValue::boolean(false));
    }

    // fast expr matches eval without fallback on text null error grid
    #[test]
    fn fast_expr_match_eval_wo_fb_text_null_err() {
        let cm = ColumnModel::new(vec!["text".to_string(), "blank_col".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("  Alice  "), CellValue::Null]),
            Row::from_values(vec![CellValue::string(""), CellValue::Null]),
            Row::from_values(vec![CellValue::string("   "), CellValue::Null]),
            Row::from_values(vec![CellValue::string("  CAFÉ  "), CellValue::Null]),
            Row::from_values(vec![CellValue::string("  straße  "), CellValue::Null]),
            Row::from_values(vec![CellValue::Null, CellValue::Null]),
            Row::from_values(vec![CellValue::error("boom"), CellValue::Null]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();
        let opts = TransformOptions {
            on_error: OnError::FailFast,
        };
        let exprs = [
            "value",
            "value.trim()",
            "value.toLowercase()",
            "value.toUppercase()",
            "value.trim().toLowercase()",
            "value.trim().toUppercase()",
            "if(isBlank(value), \"X\", value)",
            "if(value.isBlank(), \"X\", value)",
            "isBlank(value)",
            "value.isBlank()",
            "cells[\"blank_col\"]",
            "cells[\"blank_col\"].value",
        ];
        for expr in exprs {
            let actual = transform_column_with_options(&grid, 0, expr, &opts).unwrap();
            let expected: Vec<CellValue> = (0..grid.len())
                .map(|row| eval(expr, &grid, row, 0).unwrap())
                .collect();
            assert_eq!(actual, expected, "eval mismatch for {expr}");
        }
    }

    // fast case predicates match stdlib including unicode specials
    #[test]
    fn fast_case_predicates_match_stdlib() {
        let samples = [
            "",
            "   ",
            "abc123!?",
            "ABC123!?",
            "Alice",
            "alice",
            "ALICE",
            "café",
            "CAFÉ",
            "straße",
            "STRASSE",
            "\u{0130}", // İ -> i\u{0307}
            "\u{01C5}", // ǅ (titlecase)
            "\u{03A3}", // Σ (Greek capital sigma)
            "\u{03C2}", // ς (Greek final sigma)
            "\u{0391}\u{03A3}", // ΑΣ -> ας
        ];
        for s in samples {
            if is_already_lowercase(s) {
                assert_eq!(s.to_lowercase(), s, "false-positive lowercase for {s:?}");
            }
            if is_already_uppercase(s) {
                assert_eq!(s.to_uppercase(), s, "false-positive uppercase for {s:?}");
            }
        }
        assert!(is_already_lowercase("already lower 123"));
        assert!(!is_already_lowercase("Has Upper"));
        assert!(is_already_uppercase("ALREADY UPPER 123"));
        assert!(!is_already_uppercase("has lower"));
    }

    // transform column diff matches filtered transform column across policies
    #[test]
    fn xform_col_diff_match_filt_xform_col() {
        let grid = mixed_types_grid();
        let exprs = [
            "value",
            "value.trim()",
            "value.toLowercase()",
            "value.toUppercase()",
            "value.trim().toLowercase()",
            "value.trim().toUppercase()",
            "if(isBlank(value), \"FALLBACK\", value)",
            "if(isBlank(value), \"\", value)",
            "if(value.isBlank(), \"FALLBACK\", value)",
            "isBlank(value)",
            "value.isBlank()",
            "cells[\"other\"]",
            "cells[\"other\"].value",
            "cells[\"val\"]",
            "cells[\"missing\"]",
            "value + \"!\"",
            "value.trim(",
        ];
        let policies = [
            OnError::FailFast,
            OnError::KeepOriginal,
            OnError::StoreError,
            OnError::StoreBlank,
        ];
        for expr in exprs {
            for on_error in policies {
                let opts = TransformOptions { on_error };
                let actual = transform_column_diff_with_options(&grid, 0, expr, &opts);
                let expected = transform_column_with_options(&grid, 0, expr, &opts).map(|vals| {
                    vals.into_iter()
                        .enumerate()
                        .filter(|(row, new_val)| {
                            let old_val = grid
                                .row(*row)
                                .unwrap()
                                .get(0)
                                .map(|c| c.value())
                                .unwrap_or(&CellValue::Null);
                            new_val != old_val
                        })
                        .collect::<Vec<_>>()
                });
                assert_same_result(actual, expected, &format!("diff {expr} {on_error:?}"));
            }
        }
        assert_eq!(
            transform_column_diff_with_options(&grid, 0, "value", &TransformOptions::default())
                .unwrap(),
            Vec::new()
        );
    }

    // fast if lazy matches rhai across cell types and on-error policies
    #[test]
    fn fast_if_lazy_match_rhai_all_types() {
        let grid = mixed_types_grid();
        let exprs = [
            "if(value == \"___never___\", value.substring(99), value)",
            "if(value != \"___never___\", value, value.substring(99))",
            "if(\"  Alice  \" == value, \"HIT\", value)",
            "if(value == 'a,b', 'c,d', value)",
            "if(isBlank(value), \"x\", \"y\")",
            "if(value.isBlank(), \"x\", \"y\")",
            "if(isNonBlank(value), value.trim(), \"EMPTY\")",
            "if(value.isNonBlank(), value.trim().toLowercase(), null)",
            "if(value.length() > 3, value.substring(0, 2), value)",
            "if(length(value) >= 5, value.toUppercase(), \"short\")",
            "if(value.length() == 0, \"EMPTY\", length(value))",
            "if(value > 10, \"BIG\", value)",
            "if(10 <= value, 1, 0)",
            "if(value == 42.5, true, false)",
            "if(true, \"ok\", value.substring(99))",
            "if(false, value.substring(99), \"fallback\")",
            "if(null, value.substring(99), \"from_null\")",
            "if(value == \"___never___\", substring(value, 99), value.trim())",
            "if(value == \"___never___\", value.substring(99), value.isBlank())",
            "if(value == \"___never___\", value.substring(99), value.isNonBlank())",
            "if(value == \"___never___\", value.substring(99), value.trim().toUppercase())",
        ];
        let policies = [
            OnError::FailFast,
            OnError::KeepOriginal,
            OnError::StoreError,
            OnError::StoreBlank,
        ];
        for expr in exprs {
            assert!(
                matches!(parse_fast_expr(expr), Some(FastExpr::If(..))),
                "expected FastExpr::If for {expr:?}"
            );
            assert!(validate_syntax(expr).is_ok(), "validate_syntax for {expr:?}");
            for on_error in policies {
                let opts = TransformOptions { on_error };
                assert_same_result(
                    transform_column_with_options(&grid, 0, expr, &opts),
                    force_rhai_preview(&grid, 0, expr, on_error, grid.len()),
                    &format!("if transform {expr} {on_error:?}"),
                );
                let actual_diff = transform_column_diff_with_options(&grid, 0, expr, &opts);
                let expected_diff =
                    force_rhai_preview(&grid, 0, expr, on_error, grid.len()).map(|vals| {
                        vals.into_iter()
                            .enumerate()
                            .filter(|(row, new_val)| {
                                let old_val = grid
                                    .row(*row)
                                    .unwrap()
                                    .get(0)
                                    .map(|c| c.value())
                                    .unwrap_or(&CellValue::Null);
                                new_val != old_val
                            })
                            .collect::<Vec<_>>()
                    });
                assert_same_result(
                    actual_diff,
                    expected_diff,
                    &format!("if diff {expr} {on_error:?}"),
                );
            }
        }
    }

    // row.recordIndex and lazy record.cells group multi-row records
    #[test]
    fn row_rec_idx_and_lazy_rec_cells() {
        let cm = ColumnModel::new(vec!["id".into(), "tag".into(), "note".into()]).unwrap();
        let grid = Grid::with_rows(
            cm,
            vec![
                Row::from_values(vec![
                    CellValue::string("R0"),
                    CellValue::string("a"),
                    CellValue::string(""),
                ]),
                Row::from_values(vec![
                    CellValue::Null,
                    CellValue::string("b"),
                    CellValue::string(" "),
                ]),
                Row::from_values(vec![
                    CellValue::Null,
                    CellValue::Error("bad".into()),
                    CellValue::string("ok"),
                ]),
                Row::from_values(vec![
                    CellValue::Null,
                    CellValue::Null,
                    CellValue::Null,
                ]),
                Row::from_values(vec![
                    CellValue::string("R2"),
                    CellValue::string("z"),
                    CellValue::Null,
                ]),
            ],
        )
        .unwrap();

        let opts = TransformOptions::default();
        // Record 0 = rows 0..3, Record 1 = blank row 3, Record 2 = row 4.
        let rec_idxs = transform_column_with_options(&grid, 0, "row.recordIndex", &opts).unwrap();
        assert_eq!(
            rec_idxs,
            vec![
                CellValue::Number(0.0),
                CellValue::Number(0.0),
                CellValue::Number(0.0),
                CellValue::Number(1.0),
                CellValue::Number(2.0),
            ]
        );
        // recordIndex matches row.record.index and rowAt(i).recordIndex.
        for r in 0..grid.len() {
            let ri = eval("row.recordIndex", &grid, r, 0).unwrap();
            assert_eq!(ri, eval("row.record.index", &grid, r, 0).unwrap());
            assert_eq!(
                ri,
                eval(&format!("rowAt({r}).recordIndex"), &grid, 0, 0).unwrap()
            );
        }
        // Out-of-range rowAt yields null via get$recordIndex unit getter.
        assert_eq!(eval("rowAt(99).recordIndex", &grid, 0, 0).unwrap(), CellValue::Null);

        // When only row.recordIndex is referenced, record.cells is omitted lazily.
        assert_eq!(
            eval("hasField(row.record, \"cells\")", &grid, 0, 0).unwrap(),
            CellValue::Boolean(true)
        );
        // Blank (null, "", error) skipped; whitespace-only " " kept.
        assert_eq!(
            eval("row.record.cells[\"tag\"].join(\"|\")", &grid, 1, 0).unwrap(),
            CellValue::string("a|b")
        );
        assert_eq!(
            eval("row.record.cells[\"note\"].join(\"|\")", &grid, 2, 0).unwrap(),
            CellValue::string(" |ok")
        );
        // Separate record is isolated.
        assert_eq!(
            eval("row.record.cells[\"tag\"].join(\"|\")", &grid, 4, 0).unwrap(),
            CellValue::string("z")
        );
        // Works identically across preview, subset transform, and diff.
        assert_eq!(
            preview_column_with_options(&grid, 0, "row.record.cells[\"tag\"].join(\",\")", &opts, 2)
                .unwrap(),
            vec![CellValue::string("a,b"), CellValue::string("a,b")]
        );
        assert_eq!(
            transform_rows_with_options(&grid, &[1, 4], 0, "row.recordIndex", &opts).unwrap(),
            vec![(1, CellValue::Number(0.0)), (4, CellValue::Number(2.0))]
        );
        let diff = transform_column_diff_with_options(&grid, 0, "row.recordIndex", &opts).unwrap();
        assert_eq!(diff.len(), 5);
    }

    // ScopeNeeds detects record and cross without slowing row.recordIndex
    #[test]
    fn scope_needs_rec_and_cross_flags() {
        let rec_idx = analyze_scope_needs("row.recordIndex");
        assert!(rec_idx.needs_row);
        assert!(!rec_idx.needs_record);
        assert!(rec_idx.needs_records());

        let rec_cells = analyze_scope_needs("row.record.cells.grel_index(\"tag\")");
        assert!(rec_cells.needs_row);
        assert!(rec_cells.needs_record);
        assert!(rec_cells.needs_records());

        let row_at_rec = analyze_scope_needs("rowAt(0).record.cells.grel_index(\"tag\")");
        assert!(row_at_rec.needs_row_at);
        assert!(row_at_rec.needs_record);

        let quoted = analyze_scope_needs("cells.grel_index(\"record\")");
        assert!(quoted.needs_cells);
        assert!(!quoted.needs_record);
        assert!(!quoted.needs_records());

        assert!(analyze_scope_needs("value.cross(\"P\", \"k\")").needs_cross);
        assert!(analyze_scope_needs("cross(value, \"P\", \"k\")").needs_cross);
        assert!(!analyze_scope_needs("\"cross record\"").needs_cross);
        assert!(!analyze_scope_needs("\"cross record\"").needs_record);
    }

    // FastExpr remains active for canonical trims and cell lookups
    #[test]
    fn fast_expr_not_regressed_by_rec() {
        assert_eq!(parse_fast_expr("value.trim()"), Some(FastExpr::Trim));
        assert_eq!(parse_fast_expr("value.recordIndex"), None);
        assert_eq!(parse_fast_expr("row.recordIndex"), None);
        let grid = sample_grid();
        let trimmed = transform_column(&grid, 0, "value.trim()").unwrap();
        assert_eq!(trimmed[0], CellValue::string("Alice"));
    }

    // cross() supports hit, multi-match, miss, null, types, and errors
    #[test]
    fn cross_eval_hit_multi_miss_and_err() {
        let books_cm = ColumnModel::new(vec!["author_id".into(), "title".into()]).unwrap();
        let books = Grid::with_rows(
            books_cm,
            vec![
                Row::from_values(vec![CellValue::Number(1.0), CellValue::string("B1")]),
                Row::from_values(vec![CellValue::Number(2.0), CellValue::string("B2")]),
                Row::from_values(vec![CellValue::Number(99.0), CellValue::string("B3")]),
                Row::from_values(vec![CellValue::Null, CellValue::string("B4")]),
                Row::from_values(vec![CellValue::string("1"), CellValue::string("B5")]),
                Row::from_values(vec![CellValue::Number(-0.0), CellValue::string("B6")]),
            ],
        )
        .unwrap();

        let authors_cm = ColumnModel::new(vec!["id".into(), "name".into()]).unwrap();
        let authors = Grid::with_rows(
            authors_cm,
            vec![
                Row::from_values(vec![CellValue::Number(1.0), CellValue::string("Ada")]),
                Row::from_values(vec![CellValue::Number(1.0), CellValue::string("Alan")]),
                Row::from_values(vec![CellValue::Number(2.0), CellValue::string("Grace")]),
                Row::from_values(vec![CellValue::Number(0.0), CellValue::string("Zero")]),
            ],
        )
        .unwrap();

        let mut reg = CrossLookupRegistry::new();
        reg.register("Authors", authors);

        // Single match hit (function and method syntax).
        assert_eq!(
            eval_with_cross(
                "cross(value, \"Authors\", \"id\")[0].cells[\"name\"]",
                &books,
                1,
                0,
                &reg
            )
            .unwrap(),
            CellValue::string("Grace")
        );
        assert_eq!(
            eval_with_cross(
                "value.cross(\"Authors\", \"id\")[0].cells[\"name\"]",
                &books,
                1,
                0,
                &reg
            )
            .unwrap(),
            CellValue::string("Grace")
        );
        // 2-arg form defaults to target project's key column ("id").
        assert_eq!(
            eval_with_cross("cross(value, \"Authors\")[0].cells[\"name\"]", &books, 1, 0, &reg)
                .unwrap(),
            CellValue::string("Grace")
        );
        // Multi-match returns all matching rows in order.
        assert_eq!(
            eval_with_cross(
                "forEach(cross(value, \"Authors\", \"id\"), r, r.cells[\"name\"]).join(\"|\")",
                &books,
                0,
                0,
                &reg
            )
            .unwrap(),
            CellValue::string("Ada|Alan")
        );
        // Record access on crossed row works when `record` is referenced.
        assert_eq!(
            eval_with_cross(
                "cross(value, \"Authors\", \"id\")[0].record.cells[\"name\"].join(\"|\")",
                &books,
                1,
                0,
                &reg
            )
            .unwrap(),
            CellValue::string("Grace")
        );
        // Miss and null key return empty arrays.
        assert_eq!(
            eval_with_cross("cross(value, \"Authors\", \"id\").len()", &books, 2, 0, &reg)
                .unwrap(),
            CellValue::Number(0.0)
        );
        assert_eq!(
            eval_with_cross("cross(value, \"Authors\", \"id\").len()", &books, 3, 0, &reg)
                .unwrap(),
            CellValue::Number(0.0)
        );
        // Strict key typing: "1" != 1.0, while -0.0 == 0.0.
        assert_eq!(
            eval_with_cross("cross(value, \"Authors\", \"id\").len()", &books, 4, 0, &reg)
                .unwrap(),
            CellValue::Number(0.0)
        );
        assert_eq!(
            eval_with_cross(
                "cross(value, \"Authors\", \"id\")[0].cells[\"name\"]",
                &books,
                5,
                0,
                &reg
            )
            .unwrap(),
            CellValue::string("Zero")
        );
        // Missing project and missing column return clear errors.
        let err = eval_with_cross("cross(value, \"Missing\", \"id\")", &books, 0, 0, &reg)
            .unwrap_err();
        assert!(matches!(err, RefineError::Expression(m) if m.contains("Missing")));
        let err = eval_with_cross("cross(value, \"Authors\", \"nope\")", &books, 0, 0, &reg)
            .unwrap_err();
        assert!(matches!(err, RefineError::Expression(m) if m.contains("nope")));
    }

    // transform_column_with_cross works and plain eval reports no registry
    #[test]
    fn cross_xform_and_no_reg_error() {
        let left_cm = ColumnModel::new(vec!["k".into()]).unwrap();
        let left = Grid::with_rows(
            left_cm,
            vec![
                Row::from_values(vec![CellValue::string("a")]),
                Row::from_values(vec![CellValue::string("b")]),
            ],
        )
        .unwrap();
        let right_cm = ColumnModel::new(vec!["k".into(), "v".into()]).unwrap();
        let right = Grid::with_rows(
            right_cm,
            vec![Row::from_values(vec![
                CellValue::string("a"),
                CellValue::string("hit"),
            ])],
        )
        .unwrap();

        let mut reg = CrossLookupRegistry::new();
        reg.register("Right", right);

        let opts = TransformOptions::default();
        let vals = transform_column_with_cross(
            &left,
            0,
            "forEach(cross(value, \"Right\", \"k\"), r, r.cells[\"v\"]).join(\",\")",
            &opts,
            &reg,
        )
        .unwrap();
        assert_eq!(vals, vec![CellValue::string("hit"), CellValue::string("")]);

        // Plain eval without a registry produces an actionable error.
        let err = eval("cross(value, \"Right\", \"k\")", &left, 0, 0).unwrap_err();
        assert!(
            matches!(&err, RefineError::Expression(m) if m.contains("no project lookup registry")),
            "unexpected error: {err:?}"
        );
    }

    // Tests cross() current-grid self-join and cell-map unwrapping.
    #[test]
    fn cross_self_join_and_cell_map() {
        let cm = ColumnModel::new(vec!["k".into(), "lbl".into()]).unwrap();
        let grid = Grid::with_rows(
            cm,
            vec![
                Row::from_values(vec![CellValue::string("a"), CellValue::string("first")]),
                Row::from_values(vec![CellValue::string("a"), CellValue::string("second")]),
                Row::from_values(vec![CellValue::string("b"), CellValue::string("solo")]),
            ],
        )
        .unwrap();

        // 1-arg self-join works without an external registry.
        assert_eq!(
            eval(
                "forEach(cross(value), r, r.cells[\"lbl\"]).join(\"|\")",
                &grid,
                0,
                0
            )
            .unwrap(),
            CellValue::string("first|second")
        );
        // Empty project name self-joins on an explicit column.
        assert_eq!(
            eval(
                "cross(value, \"\", \"lbl\")[0].cells[\"k\"]",
                &grid,
                2,
                1
            )
            .unwrap(),
            CellValue::string("b")
        );
        // cell map unwraps .value just like OpenRefine's WrappedCell.
        assert_eq!(
            eval(
                "forEach(cross(cell, \"\", \"k\"), r, r.cells[\"lbl\"]).join(\"|\")",
                &grid,
                0,
                0
            )
            .unwrap(),
            CellValue::string("first|second")
        );
    }
}


