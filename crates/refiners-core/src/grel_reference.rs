//! GREL function reference.
//!
//! [`GREL_REFERENCE`] is the user-facing reference for every function
//! the GREL engine registers: name, arity, description, example and
//! documented deviations, organized by category. It is maintained by
//! hand from the registrations in [`crate::grel`] and kept in sync by
//! the test at the bottom of this file: adding or removing a
//! registered function requires updating both [`GREL_REFERENCE`] and
//! `REGISTERED_FUNCTIONS`.
//!
//! Scope notes:
//!
//! - 120 registered names are listed (user-facing functions plus the
//!   internal rewriter targets under "Controls"). The engine also
//!   registers twelve internal unit getters (`get$id`, `get$name`,
//!   `get$types`, `get$score`, `get$value`, plus the row-map keys
//!   `get$index`, `get$cell_count`, `get$cells`, `get$columnNames`,
//!   `get$record`, `get$flagged`, `get$starred`) so that property
//!   access off a null field yields null like OpenRefine; those are
//!   null-propagation plumbing, not user-facing functions, and are not
//!   listed.
//! - GREL's controls (`if`, `with`, `forEach`/`map`, `forEachIndex`,
//!   `forRange`, `forNonBlank`, `filter`, `argsToArray`, `and`/`or`, `reduce`) are rewriter constructs,
//!   not registered functions; their internal targets (`grel_if`,
//!   ...) are listed under "Controls". See the [`crate::grel`] module
//!   docs for the full control semantics.
//! - Null and error receiver propagation follows the engine-wide
//!   convention documented in [`crate::grel`]: a null receiver yields
//!   null and an error receiver propagates unchanged, except where a
//!   function's row says otherwise.
//! - String literals: both `"..."` and `'...'` delimiters are accepted
//!   (master parity — OpenRefine's Scanner accepts both). Single-quoted
//!   literals are re-emitted as double-quoted rhai strings with
//!   master's escape rules (\t \n \r \\ explicit, any other \x → x);
//!   double-quoted literals keep rhai's escape semantics, a documented
//!   deviation from master's Scanner rules (see the [`crate::grel`]
//!   module docs).

/// The GREL function reference text (Markdown tables, one row per
/// registered function).
pub const GREL_REFERENCE: &str = r##"# GREL function reference

Every function the REFINErs GREL engine registers, organized by
category. "Deviation" notes mark differences from OpenRefine's GREL.
Unless a row says otherwise, a null receiver yields null and an error
receiver propagates unchanged.

## Controls (internal rewriter targets)

GREL controls take unevaluated arguments, so the rewriter translates
them before evaluation; the registered functions below are the
rewritten forms' targets. Write the GREL forms (`if(...)`,
`forRange(...)`, `match(...)`, `/.../`), not these names directly.

| Function | Arity | Description | Example |
| --- | --- | --- | --- |
| `grel_coerce_bool` | 1 | Target of the `and`/`or` short-circuit rewrite for the third and later arguments: Not.objectToBoolean coercion (null -> false, boolean -> itself, anything else -> true only for the string "true" case-insensitively). | `and(true, true, "true")` |
| `grel_expect_array` | 1 | Target of the `reduce` control rewrite (issue #7565): returns the value if it is an array, otherwise an evaluation error (rhai's for-in would otherwise silently iterate strings/maps). Null and error values are handled by the emission before this helper is reached. | `reduce([1, 2, 3], v, acc, 0, v + acc)` |
| `grel_if` | 3 | Target of the `if(c, a, b)` rewrite. Both branches are evaluated eagerly. Deviation: GREL's `if` is lazy; use rhai's own `if c { a } else { b }` for lazy conditionals. A null condition takes the else branch (matching OpenRefine); an error condition is an evaluation error. | `if(value > 5, "big", "small")` |
| `grel_index` | 2 | Target of the index-bracket rewrite: every `expr[idx]` is emitted as `expr.grel_index(idx)` (see the grel.rs rewriter docs). Array -> element (bounds-checked; negative indices error — rhai native counts from the end), string -> one-character string (bounds-checked), map -> value for the key (missing -> null); every other receiver — in particular INT — is an evaluation error, intercepting rhai's core bit-field indexing (`1[0]` -> true), which cannot be overridden via register_indexer. | `cells["name"]` |
| `grel_is_error` | 1 | Target of the `and`/`or` short-circuit rewrite: true when the value is an error value, so an error in the first argument propagates. | `and(value, true)` |
| `grel_is_non_blank` | 1 | Target of `forNonBlank`: true when the value is not null, not an error and not an empty string (a whitespace-only string IS non-blank). | `forNonBlank(value, v, v, "blank")` |
| `grel_is_null` | 1 | Target of the `and`/`or` short-circuit rewrite: true when the value is null (unit), so a null first argument propagates null. | `and(null, true)` |
| `grel_match` | 2 | Target of `match(...)` calls (renamed because `match` is a rhai keyword). Full-match against a string or `/regex/` pattern; returns an array of capture groups, or null when there is no match. | `match(value, /(\d+)/)` |
| `grel_range` | 3 | Target of `forRange`: yields from, from+step, ... up to (excluding) to. The step must be positive. Deviation: GREL does not validate the step. | `forRange(1, 10, 2, i, i * i)` |
| `grel_regex` | 2 | Target of `/.../` and `/.../i` literals; produces a regex value (type name "regex"), compiled with the `regex` crate at evaluation time. | `value.split(/,/)` |
| `grel_strict_bool` | 1 | Target of the `and`/`or` short-circuit rewrite for the first two arguments: the value must be a boolean, otherwise an evaluation error (master: EvalError "expects two or more bools"). | `and(value > 1, value < 10)` |

## String functions

| Function | Arity | Description | Example |
| --- | --- | --- | --- |
| `chomp` | 2 | Removes the separator suffix when present (StringUtils.removeEnd semantics); a non-suffix separator leaves the string unchanged. | `"barely".chomp("ly")` |
| `cleanColumnName` | 1 | Cleans a column name (issue #1401; no upstream implementation — rules designed here): trims, collapses whitespace runs, drops control characters, keeps Unicode letters/digits plus `-_.`, and turns any other character into a word boundary ("first(name)" → "first name"). Null yields null. The Rust library (`crate::transforms::clean_column_names`) also deduplicates name lists. | `cleanColumnName("  First   Name  ")` |
| `contains` | 2 | True when the string contains the substring. | `value.contains("foo")` |
| `decode` | 2 | Decodes a base16/base32/base32hex/base64/base64url string (Guava BaseEncoding; all padded, including base64url). Mode names are matched case-sensitively, exactly like OpenRefine's switch. Deviation: a null receiver yields null here; OpenRefine errors. | `value.decode("base64")` |
| `encode` | 2 | Encodes to base16/base32/base32hex/base64/base64url (case-sensitive mode names, as in OpenRefine). Deviation: a null receiver yields null here; OpenRefine errors. | `value.encode("base64")` |
| `endsWith` | 2 | True when the string ends with the substring. | `value.endsWith(".jpg")` |
| `escape` | 2 | Escapes per mode: html, xml, csv, url, javascript, plus urlpath, urlform, urlfragment (Guava UrlEscapers, escape only). Modes are case-insensitive (OpenRefine lowercases them). Deviation: the full commons-text HTML 4 entity table is deferred; a null receiver yields null here, OpenRefine returns "". | `value.escape("html")` |
| `find` | 2 | All occurrences of the pattern (a `/regex/` literal, or a plain string matched with overlapping occurrences) as an array of matched strings. Deviation: a null receiver yields null here; OpenRefine returns an empty array. | `value.find(/\d+/)` |
| `indexOf` | 2 | Char index of the first occurrence of the substring, or -1. | `value.indexOf(",")` |
| `lastIndexOf` | 2 | Char index of the last occurrence of the substring, or -1. | `value.lastIndexOf(",")` |
| `length` | 1 | Number of characters of the string (Unicode scalar values); also accepts arrays (element count). Deviation: Java's String.length() counts UTF-16 code units, so a non-BMP character counts once here but twice in OpenRefine. | `value.length()` |
| `md5` | 1 | MD5 hex digest of the receiver's string rendering (RustCrypto `md-5`). Deviation: a null receiver yields null here; OpenRefine throws. | `value.md5()` |
| `normalize` | 1 or 2 | One argument: ASCII folding — strips accents and diacritics to plain ASCII (OpenRefine 3.10+). Two arguments (BEYOND-PARITY addition per OpenRefine issue #7430 — master accepts one argument): `normalize(s, form)` applies the raw Unicode normalization form nfc/nfd/nfkc/nfkd (case-insensitive, via the `unicode-normalization` crate) with NO diacritics filter; an unknown form is an error. | `value.normalize()` |
| `ngram` | 2 | Word n-grams over whitespace tokens, joined with spaces. Quirks ported from NGram.java: n >= the token count returns the original string, n = 0 yields token-count+1 empty strings, n < 0 errors. Deviation: a null receiver yields null here; OpenRefine throws. | `value.ngram(2)` |
| `parseUri` | 1 | Parses a URI into a map of components: scheme, host, port, path, query, authority, fragment, query_params. Ports ParseUri.java, including its quirk of reading query_params out of the fragment's '?' part. Deviation: a null receiver yields null here; OpenRefine errors. | `value.parseUri().host` |
| `partition` | 2 or 3 | Splits around the FIRST occurrence of a string or `/regex/` fragment into [before, match, after]; the optional third argument (omit) drops the match element. | `value.partition("=")` |
| `replace` | 3 | Replaces occurrences of a literal string, or of a `/regex/` (with `$group` references in the replacement). Deviation: a null receiver yields null here; OpenRefine errors. | `value.replace(/\s+/, " ")` |
| `replaceChars` | 3 | commons-lang ReplaceChars: each character in the find string is replaced by the character at the same position in the repl string, and deleted when repl is shorter. | `value.replaceChars("abc", "xyz")` |
| `replaceEach` | 3 | Repeated simultaneous replacement of each search-array element by the corresponding replace-array element (or a single replacement string). Ports commons-lang3 replaceEachRepeatedly, including the quirk of filling the replace array with its last element when it is shorter, and the 6-pass budget that makes oscillating rules an error. Deviation: a null receiver yields null here; OpenRefine errors. | `value.replaceEach(["a", "b"], ["x", "y"])` |
| `rpartition` | 2 or 3 | As `partition`, around the LAST occurrence of the fragment. | `value.rpartition(".")` |
| `sha1` | 1 | SHA-1 hex digest of the receiver's string rendering (RustCrypto `sha1`). Deviation: a null receiver yields null here; OpenRefine throws. | `value.sha1()` |
| `smartSplit` | 1 or 2 | Splits on a delimiter (guessed as tab or comma when omitted) honoring double-quoted sections. Deviation: an approximation of OpenRefine's univocity-based parser; a null receiver yields null here, OpenRefine throws. | `value.smartSplit("\t")` |
| `split` | 2 or 3 | Splits around a literal string or `/regex/` separator; empty segments are dropped unless the optional preserve argument is true. Deviation: a null receiver yields null here; OpenRefine errors. | `value.split(",")` |
| `splitByCharType` | 1 | Maximal runs of UTF-16 code units sharing a Java `Character.getType` category (commons-lang `splitByCharacterType`, via the `unicode-general-category` crate): letter/digit/punctuation runs split apart, and uppercase splits from lowercase ("Hello" → ["H", "ello"]). Empty input yields an empty array; non-string scalars are stringified first. Deviation: a null receiver yields null here; OpenRefine raises an EvalError. | `splitByCharType("abc123Def")` |
| `splitByLengths` | 2 to 4 | One segment per length argument; the remainder is discarded. Deviation: arities 2-4 registered where OpenRefine is variadic; see the impl doc for the char-vs-UTF-16 deviation. | `value.splitByLengths(2, 3)` |
| `startsWith` | 2 | True when the string starts with the substring. | `value.startsWith("Dr.")` |
| `strip` | 1 | Alias of `trim`. | `value.strip()` |
| `substring` | 2 or 3 | Char-index-based substring, from inclusive, to exclusive; negative indices count from the end; out-of-range indices are an evaluation error. | `value.substring(0, 5)` |
| `toLowercase` | 1 | Lowercases the string. (The lowercase 'c' in the name matches OpenRefine.) | `value.toLowercase()` |
| `toTitlecase` | 1 or 2 | Capitalizes the first character of each word and lowercases the rest; words are delimited by whitespace, or by the characters in the optional delimiters argument. | `value.toTitlecase()` |
| `toUppercase` | 1 | Uppercases the string. | `value.toUppercase()` |
| `trim` | 1 | Strips leading and trailing whitespace. | `value.trim()` |
| `unescape` | 2 | Inverse of `escape` for modes html, xml, csv, url, javascript (case-insensitive, as OpenRefine lowercases them). | `value.unescape("html")` |
| `unicode` | 1 | Array of the code points of the receiver's string rendering, one entry per Unicode code point. Deviation (OpenRefine issue #8076): master iterates UTF-16 code units (an astral character yields its code point AND its low-surrogate value); we iterate code points per the issue. | `value.unicode()` |
| `unicodeType` | 1 | Array of the Java `Character.getType` category name per Unicode code point of the receiver's string rendering (via the `unicode-general-category` crate). Deviation (OpenRefine issue #8076): as `unicode`, master iterates UTF-16 units (yielding "surrogate" entries for astral characters); we iterate code points. Non-string scalars are stringified first; a null receiver yields null, as in OpenRefine. | `unicodeType("Ab1!")` |

## Number functions

All accept INT and FLOAT arguments (mixed operand types where binary).
Like `mod`, these do not null-propagate (arithmetic on null is an
evaluation error, matching rhai's native operators) but do propagate
error receivers.

| Function | Arity | Description | Example |
| --- | --- | --- | --- |
| `abs` | 1 | Absolute value. | `value.abs()` |
| `acos` | 1 | Arc cosine (java.lang.Math wrapper; last-ULP libm differences vs Java are possible). | `value.acos()` |
| `asin` | 1 | Arc sine. | `value.asin()` |
| `atan` | 1 | Arc tangent. | `value.atan()` |
| `atan2` | 2 | Arc tangent of y/x, using the signs to pick the quadrant. | `atan2(value, 1)` |
| `ceil` | 1 | Smallest integer >= x, returned as an integer (Java long). | `value.ceil()` |
| `combin` | 2 | Binomial coefficient n choose k (Pascal DP; a "Range limit exceeded" error on overflow, with a size cap where Java OOMs). | `value.combin(2)` |
| `cos` | 1 | Cosine. | `value.cos()` |
| `cosh` | 1 | Hyperbolic cosine. | `value.cosh()` |
| `degrees` | 1 | Converts radians to degrees. | `value.degrees()` |
| `even` | 1 | Rounds UP to the next even integer, returning a number (not a boolean test). | `value.even()` |
| `exp` | 1 | e raised to x. | `value.exp()` |
| `fact` | 1 | Factorial (Java intValue() argument conversion; overflow is an error). | `value.fact()` |
| `factn` | 2 | Step factorial x*(x-step)*... (non-positive steps error where Java stack-overflows). | `value.factn(2)` |
| `floor` | 1 | Largest integer <= x, returned as an integer (Java long). | `value.floor()` |
| `gcd` | 2 | Greatest common divisor (Euclid on doubles). | `value.gcd(12)` |
| `lcm` | 2 | Least common multiple (brute-force search with an iteration cap where Java would loop up to max(a, b) times). | `value.lcm(12)` |
| `ln` | 1 | Natural logarithm. | `value.ln()` |
| `log` | 1 | Base-10 logarithm (one argument, distinct from rhai's native two-argument `log`). | `value.log()` |
| `max` | 2 | Larger of two numbers; propagates NaN like Math.max. | `max(value, 0)` |
| `min` | 2 | Smaller of two numbers; propagates NaN like Math.min. | `min(value, 10)` |
| `mod` | 2 | Remainder; a zero divisor is an evaluation error. | `value.mod(2)` |
| `multinomial` | 1 to 3 | (sum)! / prod(ni)! computed as a product of binomials; negative arguments and long overflow are errors. Deviation: arities 1-3 registered where OpenRefine is variadic. | `multinomial(2, 3, 5)` |
| `odd` | 1 | Rounds UP to the next odd integer, returning a number. | `value.odd()` |
| `pow` | 2 | a raised to the power b. | `value.pow(2)` |
| `quotient` | 2 | a / b truncated toward zero. Deviation (OpenRefine issue #8137): master's Quotient.java uses Math.floor (rounds toward negative infinity); we truncate per the issue. | `value.quotient(2)` |
| `radians` | 1 | Converts degrees to radians. | `value.radians()` |
| `round` | 1 | Java Math.round: half rounds towards positive infinity (round(-2.5) == -2); returns an integer (Java long). | `value.round()` |
| `sin` | 1 | Sine. | `value.sin()` |
| `sinh` | 1 | Hyperbolic sine. | `value.sinh()` |
| `sqrt` | 1 | Square root. Deviation: OpenRefine has no `sqrt` (its docs recommend `pow(x, 0.5)`); this is a convenience. | `value.sqrt()` |
| `tan` | 1 | Tangent. | `value.tan()` |
| `tanh` | 1 | Hyperbolic tangent. | `value.tanh()` |

## Date functions

Dates are second-precision ISO-8601 UTC values. `datePart` and `inc`
match units CASE-SENSITIVELY with exactly OpenRefine's DatePart.java /
Inc.java lists; `diff` and `timeSinceUnixEpochToDate` lowercase the
unit first (as OpenRefine itself does), so those stay
case-insensitive.

| Function | Arity | Description | Example |
| --- | --- | --- | --- |
| `datePart` | 2 | Extracts a date field. Units: year(s), month(s), day(s)/d, hour(s)/h, minute(s)/min, second(s)/sec/s, plus weekday (uppercase English day name), time (epoch milliseconds) and week/w (week of month, weeks starting Sunday, minimal days 1). Sub-second units (milliseconds/ms/S, nanos/nano/n) are recognized but unsupported (second-precision dates) and error — note that in OpenRefine capital S means MILLISECONDS while lowercase s means seconds, so S errors here rather than meaning seconds. Wrong casing is an unknown-unit error, as in OpenRefine. Deviation: a null receiver yields null here; OpenRefine errors. | `value.datePart("year")` |
| `diff` | 2 or 3 | Date form: d1 minus d2 in complete units (ChronoUnit.between semantics). Time-based units truncate the instant difference toward zero; days/weeks/months/years are date-based and ignore the time of day (Jan 31 -> Feb 29 is 0 months). Only the plural unit names (nanos...years) are accepted, case-insensitively. String form (2 args): returns the suffix of s2 after the longest common prefix with s1. Deviation: a null receiver yields null here; OpenRefine errors. | `diff(value, toDate("2020-01-01"), "days")` |
| `inc` | 3 | Adds n units to the date with Java OffsetDateTime.plus semantics (day-of-month clamping on month/year overflow; FLOAT amounts truncate like Java's intValue()); results outside years 0..=9999 are errors. Same case-sensitive unit list as `datePart` minus weekday/time/week. Deviation: a null receiver yields null here; OpenRefine errors. | `value.inc(1, "month")` |
| `timeSinceUnixEpochToDate` | 1 or 2 | Converts epoch seconds (default), millisecond or microsecond values to a date; sub-second precision is truncated. The unit is case-insensitive (OpenRefine lowercases it). Deviation: a null receiver yields null here; OpenRefine errors. | `timeSinceUnixEpochToDate(0)` |
| `toDate` | 1 or 2 | Parses ISO-8601 UTC (YYYY-MM-DDTHH:MM:SSZ), YYYY-MM-DD, or slash dates, validated against the canonical ISO-8601 validator (impossible dates such as February 30 are rejected). The 1-arg form is always month-first (MM/DD/YYYY); the Boolean second argument pins the order (false = DD/MM/YYYY, OpenRefine ToDate.java's month_first flag and the answer to issue #3020) — a failed order is an error, never a per-cell re-guess. Date values pass through unchanged (master's idempotent branch). Unparseable input is an evaluation error. Deviations: GREL's error-value semantics for a failed toDate are deferred (fail-fast here); no format-string arguments, no Long-as-year; 2-digit years parse as literal years, matching master's CalendarParser. | `toDate("2024-03-11")` |

## Type functions

| Function | Arity | Description | Example |
| --- | --- | --- | --- |
| `coalesce` | 2 or 3 | The first non-null argument (an empty string is not null and is returned as-is). | `coalesce(value, "unknown")` |
| `isBlank` | 1 | True when the value is null, an error value, or an empty string — exactly !isNonBlank (master parity: master's isBlank = !ExpressionUtils.isNonBlankData, and IsTest.call tests error values rather than propagating them; a whitespace-only string is NOT blank). | `value.isBlank()` |
| `isEmptyString` | 1 | True only for the empty string (master's IsEmptyString control tests the value: null, numbers, arrays and error values are all false — an error value is tested, not propagated). | `value.isEmptyString()` |
| `isError` | 1 | True when the value is an error value. | `value.isError()` |
| `isNonBlank` | 1 | ExpressionUtils.isNonBlankData (master's IsNonBlank control): not null, not an error, not an empty string — whitespace-only strings ARE non-blank, and so are numbers, booleans, dates, arrays and maps. | `value.isNonBlank()` |
| `isNotNull` | 1 | True for every non-null value INCLUDING error values (master's IsNotNull control tests the value: o != null). | `value.isNotNull()` |
| `isNull` | 1 | True when the value is null. | `value.isNull()` |
| `isNumeric` | 1 | True when the value is a number (INT or FLOAT), or when its string rendering is non-empty and every char is a Unicode decimal digit (master parity: master's IsNumeric applies commons-lang StringUtils.isNumeric to the rendering — Java Character.isDigit = category Nd, so "42" and fullwidth/Arabic-Indic digits are numeric, but "4.2", "+42", " 42" and superscripts are not). | `value.isNumeric()` |
| `toNumber` | 1 | Parses the string rendering as a number (integer or float); unparseable input is an evaluation error. Numbers pass through unchanged. | `value.toNumber()` |
| `toString` | 1 or 2 | Renders the value as a string; null renders as the string "null" (matching OpenRefine, issue #1635). With a date receiver, formats with a java.time pattern subset (letters y M d H m s E, quoted literals, '' an escaped apostrophe anywhere); with a number receiver, a String.format subset (%%, %d, %f, %.Nf with the precision BEFORE the conversion char, half-up ties, plus optional 0/- flags and field width like %02d, %-5d, %08.2f — width capped at 1000, added for issue #4962). See the grel.rs module docs for the exact supported subsets. | `value.toString("yyyy-MM-dd")` |
| `type` | 1 | The type name: "null", "boolean", "number", "string", "date", "error", "regex", "array", "map" (or "unknown"). Deviation: OpenRefine returns "undefined" for null, the Java class name for errors and "java.util.regex.Pattern" for regexes. | `value.type()` |

## Array and map functions

| Function | Arity | Description | Example |
| --- | --- | --- | --- |
| `get` | 2 or 3 | Array element at the index (out-of-range yields null), or map value for the key (missing yields null). String form: `get(s, from)` returns the single character at from (clamped indices; an error when from clamps to the end of the string), `get(s, from, to)` the clamped substring. | `value.get(0)` |
| `hasField` | 2 | True when the value is a map containing the key; false for non-maps and null (as in OpenRefine). | `cell.recon.hasField("match")` |
| `inArray` | 2 | True when the string is an element of the array (no type conversion). | `inArray(cells["tags"], "x")` |
| `join` | 2 or 3 | Joins the array's elements with the separator (numbers render rhai-style: integral floats keep a trailing .0). The optional third argument (BEYOND-PARITY addition per OpenRefine issue #4962 — master's Join takes two arguments) formats EACH element as toString's second argument does (date pattern subset for dates, String.format subset for numbers incl. 0/- flags and width); every element must then be a date or number, and the error names the failing element index. Empty array -> "". | `value.join(", ")` |
| `range` | 1 to 3 | Array of numbers from start to end (exclusive) by step; each argument may be a number or a comma-separated string form ('a', 'a, b', 'a, b, c'). A zero step or wrong direction yields an EMPTY array (canonical Range.java quirk), and the 1-arg form yields an empty array for any integral double (upstream quirk). Ranges yielding more than 100,000 items are an evaluation error (documented deviation; Java would exhaust memory). Does not null-propagate; null and non-numeric args are errors, as in OpenRefine. | `range(1, 10, 2)` |
| `reverse` | 1 | Reversed array. Shadows rhai's mutating built-in and returns a new array. | `value.reverse()` |
| `slice` | 2 or 3 | Array slice; negative indices count from the end; out-of-range is an error. String form: identical to `substring`. | `value.slice(1, 3)` |
| `sort` | 1 | Sorted array with a type-aware total order (numbers numerically, then strings lexically, then dates chronologically, then booleans, then nulls). Deviation: GREL/JVM reject mixed-type comparisons. Shadows rhai's mutating built-in and returns a new array. | `value.sort()` |
| `sum` | 1 | Sum of the numeric elements; non-numeric elements are ignored (as in OpenRefine). | `value.sum()` |
| `uniques` | 1 | Array of the first occurrence of each distinct value. Deviation: the dedup key is (rhai type name, rendered text) because rhai Dynamic has no PartialEq, so numerically equal INT and FLOAT values are distinct. | `value.uniques()` |
| `zip` | 2 or 3 | Array of arrays pairing the i-th elements of the arguments, stopping at the shortest. Deviation: a null receiver yields null here; OpenRefine errors. | `zip(cells["a"], cells["b"])` |

## Clustering functions

These delegate to the clustering engine (crate::cluster); the first
three compute the collision key of the corresponding Keyer variant.

| Function | Arity | Description | Example |
| --- | --- | --- | --- |
| `fingerprint` | 1 | The fingerprint collision key: lowercase, punctuation/control stripped, ASCII-folded, whitespace tokens sorted and deduped. | `value.fingerprint()` |
| `levenshteinDistance` | 2 | Edit distance after OpenRefine's documented preprocessing (trim, punctuation/control removal, whitespace collapsing, lowercasing), returned as a number. | `value.levenshteinDistance("Bob")` |
| `ngramFingerprint` | 2 | The n-gram fingerprint collision key: lowercase, non-alphanumerics removed, character n-grams sorted and deduped, ASCII-folded. | `value.ngramFingerprint(2)` |
| `phonetic` | 2 | Phonetic encoding key; encodings: cologne, daitch-mokotoff, beider-morse, metaphone3 (case-insensitive; unknown names are an evaluation error). | `value.phonetic("cologne")` |

## JSON functions

| Function | Arity | Description | Example |
| --- | --- | --- | --- |
| `jsonize` | 1 | The JSON string representation of the value, in Jackson default-pretty-printer style (arrays inline like "[ 1, 2 ]", objects multi-line with 2-space indent and " : " separators). Dates render as quoted ISO strings, null as "null" (deliberately does NOT null-propagate), non-finite floats as quoted "NaN"/"Infinity"/"-Infinity". Deviations: map keys are sorted (rhai maps are unordered; Jackson keeps insertion order); error/regex values are an evaluation error. | `jsonize(cell.recon)` |
| `parseJson` | 1 | Parses a JSON string into maps, arrays, strings, numbers, booleans and null; malformed JSON is an evaluation error. Deviation: all numbers become FLOAT (Jackson preserves int/long/double node types); non-string receivers are a function-not-found error here (Java toString's them first). | `parseJson("{\"a\": 1}").a` |
| `getFields` | 1 | Array of a map's keys, or the union of the keys of an array's map elements (non-map elements ignored); keys sorted for determinism. Null yields null, an error value propagates, any other receiver is an evaluation error. Designed from OpenRefine issue #2186 (still open upstream — no canonical implementation; sorted keys deviate from Jackson's insertion order). | `getFields(parseJson("{\"a\": 1}")).join(",")` |

## Boolean logic functions

The first two arguments of `and`/`or`/`xor` must be booleans; further
arguments coerce via Not.objectToBoolean (true only for the string
"true"). OpenRefine quirks are ported faithfully.

| Function | Arity | Description | Example |
| --- | --- | --- | --- |
| `all` | 1 | True when EVERY element of the array is truthy (BEYOND-PARITY addition per OpenRefine issue #7636 — master has no any/all). Truthiness is Not.objectToBoolean (null -> false, boolean -> itself, anything else -> true only for the string "true" case-insensitively). Empty array -> true (Python convention). Null receiver -> null. | `all([true, true])` |
| `and` | 2 or more | Boolean AND, SHORT-CIRCUITING in function position (deviation per OpenRefine issues #1145/#2121 — master's And is eager): a false first or second argument decides false without evaluating the rest. First two arguments must be booleans (null first -> null; non-boolean -> error), further arguments coerce via objectToBoolean. Any arity >= 2 (master is variadic). Method-position calls (`x.and(y)`) stay eager. Deviation: a null receiver yields null here, OpenRefine errors. | `and(value > 1, value < 10)` |
| `any` | 1 | True when AT LEAST ONE element of the array is truthy (BEYOND-PARITY addition per OpenRefine issue #7636 — master has no any/all). Truthiness is Not.objectToBoolean. Empty array -> false (Python convention). Null receiver -> null. | `any([true, false])` |
| `not` | 1 | Boolean NOT (coerces via objectToBoolean). Deviation: a null receiver yields null here, OpenRefine errors. | `not(value.isBlank())` |
| `or` | 2 or more | Boolean OR, SHORT-CIRCUITING in function position (deviation per OpenRefine issues #1145/#2121 — master's Or is eager): a true first or second argument decides true without evaluating the rest. Otherwise as `and`. | `or(value < 0, value > 100)` |
| `xor` | 2 or 3 | Boolean XOR of the FIRST TWO arguments only; a third argument is accepted but ignored (OpenRefine quirk, ported faithfully). Deviation: a null receiver yields null here, OpenRefine errors. | `xor(true, false)` |

## Row access functions

| Function | Arity | Description | Example |
| --- | --- | --- | --- |
| `rowAt` | 1 | Read-only cross-row access (BEYOND-PARITY addition per OpenRefine issue #200, open upstream — master has no cross-row access; the issue's suggested `rows[...]` binding was never implemented). Returns the same map as the `row` binding for an arbitrary 0-based row index: `rowAt(i).index`, `.cell_count`, `.cells` (value-mapped, like the `cells` binding), `.columnNames`, `.record`, `.flagged`, `.starred`. Out-of-range indices yield null (chained DOT access off it also yields null; bracket indexing off a null intermediate errors); negative indices are an evaluation error. The engine captures one grid clone per build, only when the expression references `rowAt`. | `rowAt(row.index - 1).cells["name"]` |

## Deferred functions (not registered)

`cross()`, `now()` (needs a host-provided clock), sub-second date
units, `detectLanguage`, `reinterpret` (needs JVM charset
tables), the HTML/XML function families (`parseHtml`, `innerHtml`,
`parseXml`, `select`, `xmlAttr`, `xmlText`, `innerXml`, `ownText`,
`wholeText`, `parent`, `scriptText`), `random`/`randomNumber`
(no deterministic entropy source on wasm), and lazy `if` semantics.
See the grel.rs module docs for the reasons.
"##;

/// The user-facing registered function names, exactly as registered
/// in [`crate::grel`]'s `build_engine` (sorted). Kept in sync with
/// [`GREL_REFERENCE`] by the test below.
#[cfg(test)]
const REGISTERED_FUNCTIONS: &[&str] = &[
    "abs", "acos", "all", "and", "any", "asin", "atan", "atan2", "ceil", "chomp", "cleanColumnName",
    "coalesce", "combin",
    "contains", "cos", "cosh", "datePart", "decode", "degrees", "diff", "encode", "endsWith",
    "escape", "even", "exp", "fact", "factn", "find", "fingerprint", "floor", "gcd", "get",
    "getFields", "grel_coerce_bool", "grel_expect_array", "grel_if", "grel_index", "grel_is_error", "grel_is_non_blank", "grel_is_null",
    "grel_match", "grel_range", "grel_regex", "grel_strict_bool", "hasField",
    "inArray", "inc", "indexOf", "isBlank", "isEmptyString", "isError", "isNonBlank", "isNotNull", "isNull", "isNumeric", "join", "jsonize",
    "lastIndexOf", "lcm", "length", "levenshteinDistance", "ln", "log", "max", "md5", "min",
    "mod", "multinomial", "ngram", "ngramFingerprint", "normalize", "not", "odd", "or",
    "parseJson", "parseUri", "partition", "phonetic", "pow", "quotient", "radians", "range",
    "replace", "replaceChars", "replaceEach", "reverse", "round", "rowAt", "rpartition", "sha1", "sin",
    "sinh", "slice", "smartSplit", "sort", "split", "splitByCharType", "splitByLengths", "sqrt",
    "startsWith",
    "strip", "substring", "sum", "tan", "tanh", "timeSinceUnixEpochToDate", "toDate",
    "toLowercase", "toNumber", "toString", "toTitlecase", "toUppercase", "trim", "type",
    "unescape", "unicode", "unicodeType", "uniques", "xor", "zip",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Extracts the function name of each reference table row (lines
    /// starting with "| `").
    fn documented_names() -> Vec<&'static str> {
        let mut names = Vec::new();
        for line in GREL_REFERENCE.lines() {
            if let Some(rest) = line.strip_prefix("| `") {
                if let Some(end) = rest.find('`') {
                    names.push(&rest[..end]);
                }
            }
        }
        names
    }

    #[test]
    fn reference_covers_exactly_the_registered_functions() {
        let mut documented = documented_names();
        documented.sort_unstable();
        // No duplicate rows.
        let mut dedup = documented.clone();
        dedup.dedup();
        assert_eq!(
            dedup.len(),
            documented.len(),
            "duplicate function rows in GREL_REFERENCE"
        );
        let mut registered = REGISTERED_FUNCTIONS.to_vec();
        registered.sort_unstable();
        assert_eq!(registered.len(), 120, "registered function count changed");
        assert_eq!(
            documented, registered,
            "GREL_REFERENCE and REGISTERED_FUNCTIONS are out of sync"
        );
    }
}
