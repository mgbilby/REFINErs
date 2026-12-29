//! Phonetic key-algorithm ports from Apache Commons Codec (Apache
//! License 2.0, <https://github.com/apache/commons-codec>), used by the
//! clustering keyers in [`crate::cluster`].
//!
//! Copyright 2002-2026 The Apache Software Foundation.
//! Modified (ported from Java to Rust) from Apache Commons Codec
//! `rel/commons-codec-1.23.0`. Full Apache-2.0 licence and `NOTICE`
//! text appear in `THIRD-PARTY-NOTICES.md`.
//!
//! # Why hand-rolled ports
//!
//! Well-maintained crates are preferred over custom code (see
//! `CONTRIBUTING.md`). The `cologne_phonetics` crate has only an
//! unmaintained 0.1.0 release, and no crate covers Daitch-Mokotoff or
//! Beider-Morse at all. The algorithms are
//! therefore ported in this crate directly from the Java reference
//! implementations (Cologne and Daitch-Mokotoff here, Beider-Morse in
//! `crate::beider_morse`), with the rule data embedded verbatim (see
//! `crate::dm_rules` and `crate::bm_rules`) so behavior can be checked
//! against the upstream test vectors.
//!
//! # Cologne phonetics ([`cologne_phonetic`])
//!
//! Port of `org.apache.commons.codec.language.ColognePhonetic`
//! (Kölner Phonetik, Hans Joachim Postel 1969): uppercase (German
//! rules, so `ß` becomes `SS`), map Ä/Ö/Ü to A/O/U, then replace
//! letters by their phonetic code in one pass with context rules
//! (e.g. C before A/H/K/L/O/Q/R/U/X at onset is `4`, otherwise `8`;
//! X is `48` unless after C/K/Q), collapsing consecutive equal codes
//! and dropping `0` codes except at the start. Non A-Z characters are
//! skipped without updating the previous-character context.
//!
//! Documented deviations from the Java original:
//! - Uppercasing is per-char (`char::to_uppercase`, Unicode full
//!   mapping) rather than `String.toUpperCase(Locale.GERMAN)`; the
//!   two agree for German text including `ß` -> `SS`.
//! - Characters are Unicode scalar values; the JVM iterates UTF-16
//!   code units (identical for BMP characters).
//!
//! # Daitch-Mokotoff Soundex ([`daitch_mokotoff_encode`])
//!
//! Port of `org.apache.commons.codec.language.DaitchMokotoffSoundex`:
//! cleanup (drop non-letters, lowercase, ASCII-fold via the embedded
//! folding table), then apply the longest-matching rule at each
//! position (rules are the embedded `crate::dm_rules::DM_RULES`
//! table, sorted by pattern length descending), choosing the
//! replacement by context (start of word / before a vowel / default).
//! Codes are truncated to 6 digits and padded with `0`. Branching
//! rules (multi-replacement columns) yield several codes.
//!
//! - [`daitch_mokotoff_encode`] is the non-branching variant returning
//!   the first code — this mirrors OpenRefine's `DaitchMokotoffKeyer`
//!   (`encoder.encode(string)`). The branching variant (all codes
//!   joined with `|`, Commons Codec's `soundex(String)`) is available
//!   as the private `dm_soundex(source, true)` and is exercised by
//!   the inline tests.
//!
//! Documented deviations from the Java original:
//! - Lowercasing uses the first char of Rust's full `to_lowercase`
//!   mapping, approximating Java's simple 1:1 `Character.toLowerCase`
//!   (they differ only for rare chars such as `İ`).
//! - "Is a letter" uses Rust's `char::is_alphabetic` (Unicode
//!   Alphabetic property) instead of Java's `Character.isLetter`
//!   (Unicode Letter category); they differ only for a few combining
//!   marks.
//! - Malformed rule-table lines are skipped rather than throwing; the
//!   embedded table is well-formed, so this is unreachable in
//!   practice.
//! - Characters are Unicode scalar values, not UTF-16 code units.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The Daitch-Mokotoff code length (Commons Codec `MAX_LENGTH`).
const DM_MAX_LENGTH: usize = 6;

// ----- Cologne phonetics ------------------------------------------------

/// Encodes `text` into its Cologne phonetic (Kölner Phonetik) code.
///
/// Port of Commons Codec's `ColognePhonetic.colognePhonetic`; see the
/// module docs for the algorithm and the documented deviations.
pub(crate) fn cologne_phonetic(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(64));
    cologne_phonetic_into(text, &mut out);
    out
}

/// Minimal byte-output sink shared by [`cologne_phonetic_into`] (`String`)
/// and [`cologne_phonetic_bytes_into`] (`Vec<u8>`) so both paths share the
/// exact same logic without duplicating state-machine code or using `unsafe`.
trait CologneSink {
    fn clear(&mut self);
    fn push_ascii_digit(&mut self, b: u8);
}

impl CologneSink for String {
    #[inline]
    fn clear(&mut self) {
        String::clear(self);
    }

    #[inline]
    fn push_ascii_digit(&mut self, b: u8) {
        self.push(b as char);
    }
}

impl CologneSink for Vec<u8> {
    #[inline]
    fn clear(&mut self) {
        Vec::clear(self);
    }

    #[inline]
    fn push_ascii_digit(&mut self, b: u8) {
        self.push(b);
    }
}

/// Encodes `text` into `out` (cleared first), avoiding per-call `Vec<char>`
/// and `String` allocations when callers reuse a scratch buffer.
pub(crate) fn cologne_phonetic_into(text: &str, out: &mut String) {
    cologne_phonetic_sink(text, out);
}

/// Byte-buffer counterpart of [`cologne_phonetic_into`]. Cologne codes are
/// strictly ASCII digits (`b'0'..=b'8'`), so writing directly into a reusable
/// `Vec<u8>` skips UTF-8 push checks in tight clustering loops.
pub(crate) fn cologne_phonetic_bytes_into(text: &str, out: &mut Vec<u8>) {
    cologne_phonetic_sink(text, out);
}

fn cologne_phonetic_sink(text: &str, out: &mut impl CologneSink) {
    const IGNORE: u8 = b'-';
    out.clear();
    let bytes = text.as_bytes();
    let n = bytes.len();
    if n == 0 {
        return;
    }

    let mut last_code = b'/';
    let mut last_char = IGNORE;
    let mut has_output = false;

    // Single-pass ASCII fast path: cache the lookahead uppercase byte instead
    // of scanning `text.is_ascii()` upfront and uppercasing every byte twice.
    if bytes[0] < 0x80 {
        let mut chr = bytes[0].to_ascii_uppercase();
        let mut all_ascii = true;
        for i in 0..n {
            let next_char = if i + 1 < n {
                let nb = bytes[i + 1];
                if nb >= 0x80 {
                    all_ascii = false;
                    break;
                }
                nb.to_ascii_uppercase()
            } else {
                IGNORE
            };
            if chr.is_ascii_uppercase() {
                cologne_step(
                    out,
                    &mut last_code,
                    &mut last_char,
                    &mut has_output,
                    chr,
                    next_char,
                );
            }
            chr = next_char;
        }
        if all_ascii {
            return;
        }
        // Non-ASCII byte encountered mid-string: restart on the streaming
        // Unicode path so lookahead across multi-char expansions stays exact.
        out.clear();
        last_code = b'/';
        last_char = IGNORE;
        has_output = false;
    }

    // Streaming Unicode path: uppercase and fold capital umlauts with
    // one-char lookahead, avoiding any intermediate `Vec<char>` allocation.
    let mut it = text
        .chars()
        .flat_map(|c| c.to_uppercase())
        .map(|u| match u {
            '\u{00C4}' => 'A',
            '\u{00DC}' => 'U',
            '\u{00D6}' => 'O',
            other => other,
        });
    let mut cur = it.next();
    while let Some(chr) = cur {
        let next_opt = it.next();
        cur = next_opt;
        // Characters outside A-Z are ignored without updating
        // last_char (mirrors the Java `continue`).
        if !chr.is_ascii_uppercase() {
            continue;
        }
        let next_char = match next_opt {
            Some(c) if c.is_ascii_uppercase() => c as u8,
            _ => IGNORE,
        };
        cologne_step(
            out,
            &mut last_code,
            &mut last_char,
            &mut has_output,
            chr as u8,
            next_char,
        );
    }
}

/// Processes one ASCII uppercase byte `chr` with lookahead `next_char`
/// (ASCII uppercase or `b'-'`), mirroring the Java if/else chain exactly.
#[inline]
fn cologne_step(
    out: &mut impl CologneSink,
    last_code: &mut u8,
    last_char: &mut u8,
    has_output: &mut bool,
    chr: u8,
    next_char: u8,
) {
    match chr {
        b'A' | b'E' | b'I' | b'J' | b'O' | b'U' | b'Y' => {
            cologne_put(out, last_code, has_output, b'0')
        }
        b'B' => cologne_put(out, last_code, has_output, b'1'),
        b'P' if next_char != b'H' => cologne_put(out, last_code, has_output, b'1'),
        b'D' | b'T' if !matches!(next_char, b'C' | b'S' | b'Z') => {
            cologne_put(out, last_code, has_output, b'2')
        }
        b'F' | b'P' | b'V' | b'W' => cologne_put(out, last_code, has_output, b'3'),
        b'G' | b'K' | b'Q' => cologne_put(out, last_code, has_output, b'4'),
        b'X' if !matches!(*last_char, b'C' | b'K' | b'Q') => {
            cologne_put(out, last_code, has_output, b'4');
            cologne_put(out, last_code, has_output, b'8');
        }
        b'S' | b'Z' => cologne_put(out, last_code, has_output, b'8'),
        b'C' => {
            if !*has_output {
                if matches!(
                    next_char,
                    b'A' | b'H' | b'K' | b'L' | b'O' | b'Q' | b'R' | b'U' | b'X'
                ) {
                    cologne_put(out, last_code, has_output, b'4');
                } else {
                    cologne_put(out, last_code, has_output, b'8');
                }
            } else if matches!(*last_char, b'S' | b'Z')
                || !matches!(next_char, b'A' | b'H' | b'K' | b'O' | b'Q' | b'U' | b'X')
            {
                cologne_put(out, last_code, has_output, b'8');
            } else {
                cologne_put(out, last_code, has_output, b'4');
            }
        }
        b'D' | b'T' | b'X' => cologne_put(out, last_code, has_output, b'8'),
        b'R' => cologne_put(out, last_code, has_output, b'7'),
        b'L' => cologne_put(out, last_code, has_output, b'5'),
        b'M' | b'N' => cologne_put(out, last_code, has_output, b'6'),
        b'H' => cologne_put(out, last_code, has_output, b'-'),
        _ => {}
    }
    *last_char = chr;
}

/// Stores one code, mirroring `CologneOutputBuffer.put`: ignored
/// codes are never stored; a code equal to the previous code is not
/// stored; `0` is stored only as the first entry; `last_code` tracks
/// only stored non-`0` codes.
#[inline]
fn cologne_put(out: &mut impl CologneSink, last_code: &mut u8, has_output: &mut bool, code: u8) {
    let accept = code != b'-';
    let non_z = code != b'0';
    if accept && *last_code != code && (non_z || !*has_output) {
        out.push_ascii_digit(code);
        *has_output = true;
    }
    if non_z && accept {
        *last_code = code;
    }
}

// ----- Daitch-Mokotoff Soundex -------------------------------------------

/// One DM rule: a pattern plus the replacement alternatives for the
/// three contexts (start of word, before a vowel, default).
struct DmRule {
    pattern: Vec<char>,
    at_start: Vec<String>,
    before_vowel: Vec<String>,
    default: Vec<String>,
}

impl DmRule {
    /// The replacements for this rule in `context` (the input from the
    /// match position onward); `at_start` selects the start-of-word
    /// column, otherwise the column depends on whether the character
    /// following the pattern is a vowel.
    fn replacements<'a>(&'a self, context: &[char], at_start: bool) -> &'a [String] {
        if at_start {
            return &self.at_start;
        }
        let next = self.pattern.len();
        let next_is_vowel =
            next < context.len() && matches!(context[next], 'a' | 'e' | 'i' | 'o' | 'u');
        if next_is_vowel {
            &self.before_vowel
        } else {
            &self.default
        }
    }
}

/// The parsed rule table and folding map.
struct DmTables {
    rules: HashMap<char, Vec<DmRule>>,
    foldings: HashMap<char, char>,
}

/// The parsed tables, computed once from the embedded rule text.
fn dm_tables() -> &'static DmTables {
    static TABLES: OnceLock<DmTables> = OnceLock::new();
    TABLES.get_or_init(|| parse_dm_rules(crate::dm_rules::DM_RULES))
}

/// One encoding branch: the code built so far plus the last
/// replacement applied (used to suppress adjacent duplicate codes).
#[derive(Clone, Default)]
struct DmBranch {
    builder: String,
    last_replacement: Option<String>,
}

impl DmBranch {
    /// Applies one replacement, mirroring `Branch.processNextReplacement`:
    /// the replacement is appended unless it is a suffix of the previous
    /// replacement (adjacent duplicate codes collapse) or `force`
    /// overrides that (the special mn/nm rule); the code is truncated
    /// to [`DM_MAX_LENGTH`] digits. Replacements are ASCII digits, so
    /// byte length equals char count.
    fn process(&mut self, replacement: &str, force: bool) {
        let append = match &self.last_replacement {
            None => true,
            Some(last) => !last.ends_with(replacement),
        } || force;
        if append && self.builder.len() < DM_MAX_LENGTH {
            self.builder.push_str(replacement);
            if self.builder.len() > DM_MAX_LENGTH {
                self.builder.truncate(DM_MAX_LENGTH);
            }
        }
        self.last_replacement = Some(replacement.to_string());
    }

    /// Pads the code with `0` to [`DM_MAX_LENGTH`] digits.
    fn finish(&mut self) {
        while self.builder.len() < DM_MAX_LENGTH {
            self.builder.push('0');
        }
    }
}

/// Encodes `source` with the Daitch-Mokotoff Soundex algorithm,
/// non-branching: returns the first code. This mirrors OpenRefine's
/// `DaitchMokotoffKeyer` (Commons Codec's `encode(String)`).
pub(crate) fn daitch_mokotoff_encode(source: &str) -> String {
    dm_soundex(source, false)
        .into_iter()
        .next()
        .unwrap_or_default()
}

/// The DM Soundex algorithm proper (port of the private
/// `DaitchMokotoffSoundex.soundex(String, boolean)`).
fn dm_soundex(source: &str, branching: bool) -> Vec<String> {
    let tables = dm_tables();
    let input = dm_cleanup(source, &tables.foldings);
    let mut current: Vec<DmBranch> = vec![DmBranch::default()];
    // None mirrors the Java NUL sentinel ("at start of word").
    let mut last_char: Option<char> = None;
    let n = input.len();
    let mut index = 0usize;
    while index < n {
        let ch = input[index];
        let Some(rules) = tables.rules.get(&ch) else {
            // No rules for this char: skipped without updating
            // last_char (mirrors the Java `continue`).
            index += 1;
            continue;
        };
        let context = &input[index..];
        for rule in rules {
            if !dm_starts_with(context, &rule.pattern) {
                continue;
            }
            let at_start = last_char.is_none();
            let replacements = rule.replacements(context, at_start);
            // Special rule: occurrences of mn or nm are treated
            // differently (force the append).
            let force = matches!((last_char, ch), (Some('m'), 'n') | (Some('n'), 'm'));
            if replacements.is_empty() {
                // Unreachable with the embedded table (Java would
                // produce no branches when branching); skip safely.
                index += rule.pattern.len() - 1;
                break;
            }
            if branching {
                let branching_required = replacements.len() > 1;
                let mut next: Vec<DmBranch> = Vec::new();
                for branch in &current {
                    if branching_required {
                        // Multiple replacements: always create a new
                        // branch per replacement (Java createBranch).
                        for repl in replacements {
                            let mut nb = branch.clone();
                            nb.process(repl, force);
                            next.push(nb);
                        }
                    } else {
                        let mut nb = branch.clone();
                        nb.process(&replacements[0], force);
                        next.push(nb);
                    }
                }
                // Java rebuilds a LinkedHashSet keyed by branch text:
                // dedupe equal codes, keeping first-occurrence order.
                dm_dedup(&mut next);
                current = next;
            } else {
                // Non-branching: a single branch, first replacement
                // only (the Java inner `break`).
                current[0].process(&replacements[0], force);
            }
            index += rule.pattern.len() - 1;
            break;
        }
        last_char = Some(ch);
        index += 1;
    }
    for branch in &mut current {
        branch.finish();
    }
    current.into_iter().map(|b| b.builder).collect()
}

/// Dedupes branches by their current code text, keeping the first
/// occurrence (LinkedHashSet semantics with Branch.equals by text).
fn dm_dedup(branches: &mut Vec<DmBranch>) {
    let mut seen = std::collections::HashSet::new();
    branches.retain(|b| seen.insert(b.builder.clone()));
}

/// Whether `context` starts with `pattern` (char-wise).
fn dm_starts_with(context: &[char], pattern: &[char]) -> bool {
    context.len() >= pattern.len() && context[..pattern.len()] == pattern[..]
}

/// DM cleanup: drop whitespace and non-letters, lowercase, then apply
/// the ASCII foldings (mirrors `DaitchMokotoffSoundex.cleanup` with
/// folding enabled).
fn dm_cleanup(input: &str, foldings: &HashMap<char, char>) -> Vec<char> {
    let mut out = Vec::with_capacity(input.len());
    for ch in input.chars() {
        if ch.is_whitespace() || !ch.is_alphabetic() {
            continue;
        }
        // Java uses Character.toLowerCase (simple 1:1 mapping); the
        // first char of Rust's full mapping approximates it (see
        // module docs).
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        out.push(foldings.get(&lower).copied().unwrap_or(lower));
    }
    out
}

/// Parses the embedded DM rule table (port of
/// `DaitchMokotoffSoundex.parseRules`): `/*` starts a multi-line
/// comment ended by a line ending in `*/`, `//` starts an end-of-line
/// comment, `x=y` lines are foldings, and other lines are four
/// whitespace-separated quoted columns. Rule lists are sorted by
/// pattern length descending (stable).
fn parse_dm_rules(text: &str) -> DmTables {
    let mut rules: HashMap<char, Vec<DmRule>> = HashMap::new();
    let mut foldings: HashMap<char, char> = HashMap::new();
    let mut in_comment = false;
    for raw_line in text.lines() {
        if in_comment {
            if raw_line.ends_with("*/") {
                in_comment = false;
            }
            continue;
        }
        if raw_line.starts_with("/*") {
            in_comment = true;
            continue;
        }
        let line = match raw_line.find("//") {
            Some(i) => &raw_line[..i],
            None => raw_line,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.contains('=') {
            // Folding: exactly two single characters.
            let parts: Vec<&str> = line.split('=').collect();
            if parts.len() == 2 {
                let mut left = parts[0].chars();
                let mut right = parts[1].chars();
                if let (Some(a), Some(b)) = (left.next(), right.next()) {
                    if left.next().is_none() && right.next().is_none() {
                        foldings.insert(a, b);
                    }
                }
            }
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 4 {
            // Malformed; unreachable with the embedded table (Java
            // throws here).
            continue;
        }
        let pattern: Vec<char> = strip_quotes(parts[0]).chars().collect();
        if pattern.is_empty() {
            continue;
        }
        let key = pattern[0];
        rules.entry(key).or_default().push(DmRule {
            pattern,
            at_start: java_split_pipe(strip_quotes(parts[1])),
            before_vowel: java_split_pipe(strip_quotes(parts[2])),
            default: java_split_pipe(strip_quotes(parts[3])),
        });
    }
    for list in rules.values_mut() {
        list.sort_by_key(|rule| std::cmp::Reverse(rule.pattern.len()));
    }
    DmTables { rules, foldings }
}

/// Removes one pair of surrounding double quotes, if present.
fn strip_quotes(s: &str) -> &str {
    let s = s.strip_prefix('"').unwrap_or(s);
    s.strip_suffix('"').unwrap_or(s)
}

/// Splits on `|` with Java's `Pattern.split` semantics: trailing empty
/// strings are removed, and an empty input yields one empty string.
/// (Java can return an empty array for input `"|"`; that case is
/// unreachable with the embedded table, and this port keeps at least
/// one element so callers never index blindly.)
fn java_split_pipe(s: &str) -> Vec<String> {
    if s.is_empty() {
        return vec![String::new()];
    }
    let mut parts: Vec<String> = s.split('|').map(str::to_string).collect();
    while parts.len() > 1 && parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The branching variant (Commons Codec's `soundex(String)`): all
    /// codes joined with `|`.
    fn soundex(source: &str) -> String {
        dm_soundex(source, true).join("|")
    }

    // ----- Cologne phonetics ------------------------------------------
    // Known-answer vectors from Apache Commons Codec's
    // ColognePhoneticTest (src/test/java/org/apache/commons/codec/
    // language/ColognePhoneticTest.java).

    #[test]
    fn cologne_basic_encoding_vectors() {
        assert_eq!(cologne_phonetic("Aabjoe"), "01");
        assert_eq!(cologne_phonetic("Aaclan"), "0856");
        assert_eq!(cologne_phonetic("Aychlmajr"), "04567"); // CODEC-122
    }

    #[test]
    fn cologne_edge_case_vectors() {
        for (source, expected) in [
            ("a", "0"),
            ("e", "0"),
            ("i", "0"),
            ("o", "0"),
            ("u", "0"),
            ("\u{00E4}", "0"), // a-umlaut
            ("\u{00F6}", "0"), // o-umlaut
            ("\u{00FC}", "0"), // u-umlaut
            ("\u{00DF}", "8"), // sharp s (uppercases to SS)
            ("aa", "0"),
            ("ha", "0"),
            ("h", ""),
            ("aha", "0"),
            ("b", "1"),
            ("p", "1"),
            ("ph", "3"),
            ("f", "3"),
            ("v", "3"),
            ("w", "3"),
            ("g", "4"),
            ("k", "4"),
            ("q", "4"),
            ("x", "48"),
            ("ax", "048"),
            ("cx", "48"),
            ("l", "5"),
            ("cl", "45"),
            ("acl", "085"),
            ("mn", "6"),
            ("{mn}", "6"), // chars above Z are ignored
            ("r", "7"),
        ] {
            assert_eq!(cologne_phonetic(source), expected, "source: {source:?}");
        }
    }

    #[test]
    fn cologne_example_vectors() {
        for (source, expected) in [
            ("m\u{00DC}ller", "657"),
            ("m\u{00FC}ller", "657"),
            ("schmidt", "862"),
            ("schneider", "8627"),
            ("fischer", "387"),
            ("weber", "317"),
            ("wagner", "3467"),
            ("becker", "147"),
            ("hoffmann", "036"),
            ("sch\u{00C4}fer", "837"),
            ("sch\u{00E4}fer", "837"),
            ("Breschnew", "17863"),
            ("Wikipedia", "3412"),
            ("peter", "127"),
            ("pharma", "376"),
            ("m\u{00F6}nchengladbach", "64645214"),
            ("deutsch", "28"),
            ("deutz", "28"),
            ("hamburg", "06174"),
            ("hannover", "0637"),
            ("christstollen", "478256"),
            ("Xanthippe", "48621"),
            ("Zacharias", "8478"),
            ("Holzbau", "0581"),
            ("matsch", "68"),
            ("matz", "68"),
            ("Arbeitsamt", "071862"),
            ("Eberhard", "0172"),
            ("Eberhardt", "0172"),
            ("Celsius", "858"),
            ("Ace", "08"),
            ("shch", "84"),  // CODEC-254
            ("xch", "484"),  // CODEC-255
            ("heithabu", "021"),
        ] {
            assert_eq!(cologne_phonetic(source), expected, "source: {source:?}");
        }
    }

    #[test]
    fn cologne_hyphen_and_variation_vectors() {
        // Müller-Lüdenscheidt (from the algorithm documentation).
        assert_eq!(cologne_phonetic("bergisch-gladbach"), "174845214");
        assert_eq!(
            cologne_phonetic("M\u{00FC}ller-L\u{00FC}denscheidt"),
            "65752682"
        );
        // Special chars between same letters do not change the code.
        for variant in ["Test test", "Testtest", "Test-test", "TesT#Test", "TesT?test"] {
            assert_eq!(cologne_phonetic(variant), "28282", "variant: {variant:?}");
        }
        for variant in ["mella", "milah", "moulla", "mellah", "muehle", "mule"] {
            assert_eq!(cologne_phonetic(variant), "65", "variant: {variant:?}");
        }
        for variant in ["Meier", "Maier", "Mair", "Meyer", "Meyr", "Mejer", "Major"] {
            assert_eq!(cologne_phonetic(variant), "67", "variant: {variant:?}");
        }
    }

    #[test]
    fn cologne_encode_equal_pairs() {
        // Pairs the Commons Codec test asserts encode equally.
        for (a, b) in [
            ("Muller", "M\u{00FC}ller"),
            ("Meyer", "Mayr"),
            ("house", "House"),
            ("Haus", "house"),
            ("ganz", "Gans"),
            ("ganz", "G\u{00E4}nse"),
            ("Miyagi", "Miyako"),
        ] {
            assert_eq!(cologne_phonetic(a), cologne_phonetic(b), "{a:?} vs {b:?}");
        }
    }

    #[test]
    fn cologne_into_reuses_buffer_and_matches_unicode_expansions() {
        let mut buf = String::from("stale_prefix_must_be_cleared");
        let mut byte_buf = b"stale_prefix_must_be_cleared".to_vec();
        for (source, expected) in [
            ("", ""),
            ("h", ""),
            ("hc", "8"),
            ("hca", "4"),
            ("A\u{00DF}", "08"),
            ("P\u{00DF}", "18"),
            ("T\u{00DF}", "8"), // TSS -> 8, 8 (deduped), 8 (deduped)
            ("D\u{00C4}", "2"), // DA -> 2, trailing 0 dropped
            ("\u{FB02}o", "35"), // ﬂo -> FLO -> 3, 5, trailing 0 dropped
            ("\u{FB01}sch", "38"), // ﬁ -> FI
            ("M\u{00FC}ller-L\u{00FC}denscheidt", "65752682"),
            ("123 !?", ""),
            ("a!b", "01"),
            ("p!h", "1"), // punctuation between P and H stays in lookahead
            ("c!a", "8"), // non-A-Z next char makes C onset '8'; trailing 0 dropped
            ("x\u{00E9}z", "48"),
            ("c\u{00E9}", "8"),
            ("s\u{00DF}c", "8"),
            ("k\u{00DF}x", "4848"), // KSSX -> 4, 8, 8(dup), 48 (X after S)
            ("\u{00E4}bc", "018"), // non-ASCII at byte 0
            ("abc\u{00DF}", "018"), // non-ASCII at final byte
        ] {
            cologne_phonetic_into(source, &mut buf);
            cologne_phonetic_bytes_into(source, &mut byte_buf);
            assert_eq!(buf, expected, "cologne_phonetic_into({source:?})");
            assert_eq!(
                byte_buf.as_slice(),
                expected.as_bytes(),
                "cologne_phonetic_bytes_into({source:?})"
            );
            assert_eq!(cologne_phonetic(source), expected, "cologne_phonetic({source:?})");
        }
    }

    // ----- Daitch-Mokotoff Soundex --------------------------------------
    // Known-answer vectors from Apache Commons Codec's
    // DaitchMokotoffSoundexTest.

    #[test]
    fn dm_encode_basic_vectors_non_branching() {
        // encode() = non-branching first code (OpenRefine's keyer).
        for (source, expected) in [
            ("AUERBACH", "097400"),
            ("OHRBACH", "097400"),
            ("LIPSHITZ", "874400"),
            ("LIPPSZYC", "874400"),
            ("LEWINSKY", "876450"),
            ("LEVINSKI", "876450"),
            ("SZLAMAWICZ", "486740"),
            ("SHLAMOVITZ", "486740"),
        ] {
            assert_eq!(daitch_mokotoff_encode(source), expected, "source: {source:?}");
        }
    }

    #[test]
    fn dm_soundex_basic_vectors_branching() {
        // Examples from jewishgen.org via the Commons Codec test.
        for (source, expected) in [
            ("GOLDEN", "583600"),
            ("Alpert", "087930"),
            ("Breuer", "791900"),
            ("Haber", "579000"),
            ("Mannheim", "665600"),
            ("Mintz", "664000"),
            ("Topf", "370000"),
            ("Kleinmann", "586660"),
            ("Ben Aron", "769600"),
            ("AUERBACH", "097400|097500"),
            ("OHRBACH", "097400|097500"),
            ("LIPSHITZ", "874400"),
            ("LIPPSZYC", "874400|874500"),
            ("LEWINSKY", "876450"),
            ("LEVINSKI", "876450"),
            ("SZLAMAWICZ", "486740"),
            ("SHLAMOVITZ", "486740"),
        ] {
            assert_eq!(soundex(source), expected, "source: {source:?}");
        }
    }

    #[test]
    fn dm_soundex_more_branching_vectors() {
        // Examples from avotaynu.com and Wikipedia via the test.
        for (source, expected) in [
            ("Ceniow", "467000|567000"),
            ("Tsenyuv", "467000"),
            ("Holubica", "587400|587500"),
            ("Golubitsa", "587400"),
            ("Przemysl", "746480|794648"),
            ("Pshemeshil", "746480"),
            (
                "Rosochowaciec",
                "944744|944745|944754|944755|945744|945745|945754|945755",
            ),
            ("Rosokhovatsets", "945744"),
            ("Peters", "734000|739400"),
            ("Peterson", "734600|739460"),
            ("Moskowitz", "645740"),
            ("Moskovitz", "645740"),
            ("Jackson", "154600|145460|454600|445460"),
        ] {
            assert_eq!(soundex(source), expected, "source: {source:?}");
        }
        // Hyphenated / joined variants encode identically.
        let jackson_jackson =
            "154654|154645|154644|145465|145464|454654|454645|454644|445465|445464";
        for variant in [
            "Jackson-Jackson",
            "Jackson--Jackson",
            "Jackson\u{2014}Jackson",
            "Jackson_Jackson",
            "Jackson$Jackson",
            "JacksonJackson",
        ] {
            assert_eq!(
                soundex(variant),
                jackson_jackson,
                "variant: {variant:?}"
            );
        }
    }

    #[test]
    fn dm_adjacent_codes_collapse() {
        // From the Commons Codec testAdjacentCodes.
        assert_eq!(soundex("AKSSOL"), "054800");
        assert_eq!(
            soundex("GERSCHFELD"),
            "547830|545783|594783|594578"
        );
    }

    #[test]
    fn dm_accented_character_folding() {
        assert_eq!(soundex("Stra\u{00DF}burg"), "294795");
        assert_eq!(soundex("Strasburg"), "294795");
        assert_eq!(soundex("\u{00C9}regon"), "095600");
        assert_eq!(soundex("Eregon"), "095600");
    }

    #[test]
    fn dm_ignores_non_letters_and_apostrophes() {
        for variant in [
            "OBrien", "'OBrien", "O'Brien", "OB'rien", "OBr'ien", "OBri'en", "OBrie'n", "OBrien'",
        ] {
            assert_eq!(daitch_mokotoff_encode(variant), "079600", "variant: {variant:?}");
        }
        for variant in [
            "KINGSMITH",
            "-KINGSMITH",
            "K-INGSMITH",
            "KI-NGSMITH",
            "KIN-GSMITH",
            "KING-SMITH",
            "KINGS-MITH",
            "KINGSM-ITH",
            "KINGSMI-TH",
            "KINGSMIT-H",
            "KINGSMITH-",
        ] {
            assert_eq!(daitch_mokotoff_encode(variant), "565463", "variant: {variant:?}");
        }
        assert_eq!(
            daitch_mokotoff_encode(" \t\n\r Washington \t\n\r "),
            "746536"
        );
        assert_eq!(daitch_mokotoff_encode("Washington"), "746536");
    }

    #[test]
    fn dm_special_romanian_characters() {
        assert_eq!(soundex("\u{0163}amas"), "364000|464000"); // t-cedilla
        assert_eq!(soundex("\u{021B}amas"), "364000|464000"); // t-comma
    }

    #[test]
    fn dm_empty_and_unmapped_input() {
        assert_eq!(daitch_mokotoff_encode(""), "000000");
        assert_eq!(daitch_mokotoff_encode("123 !?"), "000000");
    }
}
