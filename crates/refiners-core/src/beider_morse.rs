//! Beider-Morse phonetic matching, ported from Apache Commons Codec's
//! `org.apache.commons.codec.language.bm` package (Apache License 2.0,
//! <https://github.com/apache/commons-codec>), used by the clustering
//! keyers in [`crate::cluster`].
//!
//! Copyright 2002-2026 The Apache Software Foundation.
//! Modified (ported from Java to Rust; see documented deviations below)
//! from Apache Commons Codec `rel/commons-codec-1.23.0`. Full Apache-2.0
//! licence and `NOTICE` text appear in `THIRD-PARTY-NOTICES.md`.
//!
//! # Source version and scope
//!
//! The port targets commons-codec **1.23.0** (`rel/commons-codec-1.23.0`
//! tag; identical to current master for the ported classes) — the
//! commons-codec version OpenRefine bundles (see OpenRefine's
//! `pom.xml`), so the behavior reproduced here is the behavior
//! OpenRefine's `BeiderMorseKeyer` exhibits.
//!
//! Ported classes: `PhoneticEngine` (incl. `PhonemeBuilder` and
//! `RulesApplication`), `Rule` (incl. `Phoneme`, `PhonemeList` and the
//! `RPattern` fast path), `Lang`, `Languages` (incl. `LanguageSet`).
//! The rule data lives in [`crate::bm_rules`], embedded verbatim from
//! the upstream resources.
//!
//! **Scope:** all three name types ([`NameType::Generic`],
//! [`NameType::Ashkenazi`], [`NameType::Sephardic`]) and all three
//! rule types ([`RuleType::Rules`], [`RuleType::Approx`],
//! [`RuleType::Exact`]) are supported — the full `bm` package surface.
//! [`PhoneticEngine::default`] is the configuration OpenRefine's
//! `BeiderMorseKeyer` uses (GENERIC/APPROX/concat, maxPhonemes 20,
//! maxInputLength 666), and [`beider_morse_encode`] mirrors that
//! keyer exactly; the other name/rule types are available through
//! [`PhoneticEngine::new`] for callers that need them (commons-codec
//! exposes them; OpenRefine's UI does not).
//!
//! # Why hand-rolled, and why no regex crate
//!
//! Well-maintained crates are preferred over custom code (see
//! `CONTRIBUTING.md`); no crate implements Beider-Morse, so the
//! algorithm is ported
//! (same rationale as the Cologne/Daitch-Mokotoff ports in
//! [`crate::phonetic`]). The Java originals match rule contexts and
//! language-guessing patterns with `java.util.regex`; this port
//! deliberately does **not** add a regex dependency, for two reasons:
//!
//! 1. commons-codec itself does not use full regex semantics for rule
//!    contexts: `Rule.pattern(String)` first tries a direct-string-op
//!    fast path and only falls back to `Pattern` for shapes it does not
//!    cover. That fast path is reproduced bug-for-bug below (see
//!    [`compile_pattern`]), so a regex crate would only ever handle the
//!    fallback residue.
//! 2. That residue — plus every `*_lang.txt` guessing pattern — uses
//!    a closed, verified subset: literal chars, `[...]`/`[^...]`
//!    classes, and `^`/`$` anchors, with no groups, alternation or
//!    quantifiers (verified against the embedded data when it was
//!    generated). [`MiniRegex`] covers exactly that subset and panics
//!    on anything else, mirroring commons-codec's fail-fast at
//!    class-init for malformed resources. Adding a dependency would
//!    also require a `Cargo.toml` change outside this port's file
//!    ownership.
//!
//! # Reproduced quirks (bug-for-bug with commons-codec 1.23.0)
//!
//! - `Rule.pattern`'s fast path treats any context without `[` as a
//!   literal string. Consequences, reproduced exactly: a left context
//!   of `.` compiles to "input ends with a literal `.`" (not "any
//!   char"), and `(a|b|c)` group contexts compile to literal
//!   prefix/suffix matches that never fire on real input. The Greek and
//!   Cyrillic rules using group contexts are therefore dead rules in
//!   commons-codec 1.23.0, and here too.
//! - `PhoneticEngine`'s generic name prefixes are stored in a Java
//!   `HashSet` and the first prefix (in HashSet iteration order) that
//!   matches wins (GENERIC only; the ASHKENAZI/SEPHARDIC prefix sets
//!   are used solely for `removeAll`, where order is irrelevant).
//!   [`GENERIC_NAME_PREFIXES`] lists them in the JDK iteration order
//!   (computed from `String.hashCode` spread over the 32-bucket table
//!   `new HashSet<>(Arrays.asList(...))` allocates for 14 elements);
//!   only the relative order of `de` vs `de la` is observable, and
//!   `de` comes first.
//! - `PhonemeBuilder` keeps phonemes in insertion order with no
//!   deduplication (Java uses a `LinkedHashSet` over `Phoneme`, which
//!   does not override `equals`); deduplication by phoneme text happens
//!   only in `applyFinalRules` (Java uses a `TreeMap` keyed by the
//!   phoneme-text comparator), which also merges the language sets of
//!   equal-text phonemes.
//!
//! # Documented deviations from the Java original
//!
//! - Characters are Unicode scalar values (`Vec<char>`); the JVM
//!   iterates UTF-16 code units. Identical for BMP characters, which
//!   covers the embedded rule data and realistic inputs.
//! - Lowercasing uses Rust's full Unicode `to_lowercase` rather than
//!   `String.toLowerCase(Locale.ENGLISH)`; they agree for Latin,
//!   Greek, Cyrillic, Hebrew and Arabic text.
//! - Trimming and whitespace splitting use Rust's Unicode-whitespace
//!   `trim`/`split_whitespace` rather than Java's `<= U+0020` trim and
//!   `\s+` split; they agree on ASCII whitespace, which is what the
//!   embedded data and tidied inputs contain.
//! - In [`MiniRegex`], `$` matches only at the very end of the input;
//!   Java's `$` also matches before a final line terminator. Inputs
//!   with a trailing newline are vanishingly rare in cell values.
//! - Inputs longer than `maxInputLength` (666 by default) make
//!   [`PhoneticEngine::encode`] return [`EncodeError::InputTooLong`]
//!   instead of throwing `IllegalArgumentException`.
//! - [`beider_morse_encode`] (the OpenRefine keyer mirror) returns the
//!   input unchanged for over-long inputs: OpenRefine's keyer catches
//!   `EncoderException` and returns the original string, but
//!   commons-codec actually throws the unchecked
//!   `IllegalArgumentException`, which OpenRefine does not catch; this
//!   port chooses the graceful fallback.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

use crate::bm_rules;

/// The default maximum number of phonemes the engine builds
/// (Commons Codec `PhoneticEngine.Builder.MAX_PHONEMES`).
pub(crate) const DEFAULT_MAX_PHONEMES: usize = 20;

/// The default maximum input length (Commons Codec
/// `PhoneticEngine.Builder.MAX_INPUT_LENGTH`).
pub(crate) const DEFAULT_MAX_INPUT_LENGTH: usize = 666;

/// The generic name prefixes, in the JDK `HashSet` iteration order
/// (see the module docs). The engine returns on the first prefix that
/// matches `input.starts_with(prefix + " ")` (GENERIC name type only).
const GENERIC_NAME_PREFIXES: [&str; 14] = [
    "de", "van", "di", "dos", "del", "do", "dal", "della", "du", "des", "von", "dela", "de la", "da",
];

/// The Ashkenazi name prefixes (commons-codec `NAME_PREFIXES`). Used
/// only for word removal (`removeAll`), so the order is irrelevant.
const ASHKENAZI_NAME_PREFIXES: [&str; 6] = ["bar", "ben", "da", "de", "van", "von"];

/// The Sephardic name prefixes (commons-codec `NAME_PREFIXES`). Used
/// only for word removal (`removeAll`), so the order is irrelevant.
const SEPHARDIC_NAME_PREFIXES: [&str; 16] = [
    "al", "el", "da", "dal", "de", "del", "dela", "de la", "della", "des", "di", "do", "dos", "du",
    "van", "von",
];

/// The name type (commons-codec `NameType`): which family of names
/// the engine is optimized for. Selects the embedded resource family
/// (`gen_*` / `ash_*` / `sep_*`), the language-guessing rules and the
/// name-prefix handling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NameType {
    /// Generic names and words (`gen_*` resources).
    Generic,
    /// Ashkenazi family names (`ash_*` resources).
    Ashkenazi,
    /// Sephardic family names (`sep_*` resources).
    Sephardic,
}

impl NameType {
    /// The resource-name prefix (commons-codec `NameType.getName()`).
    fn prefix(self) -> &'static str {
        match self {
            NameType::Generic => "gen",
            NameType::Ashkenazi => "ash",
            NameType::Sephardic => "sep",
        }
    }

    /// The name prefixes removed from the word list for this name
    /// type (commons-codec `NAME_PREFIXES`; GENERIC's are handled
    /// separately in [`GENERIC_NAME_PREFIXES`]).
    fn removed_prefixes(self) -> &'static [&'static str] {
        match self {
            NameType::Generic => &[],
            NameType::Ashkenazi => &ASHKENAZI_NAME_PREFIXES,
            NameType::Sephardic => &SEPHARDIC_NAME_PREFIXES,
        }
    }
}

// ----- LanguageSet (port of Languages.LanguageSet) ----------------------

/// A set of languages, port of `Languages.LanguageSet` with its three
/// implementations: `NO_LANGUAGES`, `ANY_LANGUAGE` and `SomeLanguages`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LanguageSet {
    /// `NO_LANGUAGES`: the empty set.
    NoLanguages,
    /// `ANY_LANGUAGE`: the any/all marker.
    AnyLanguage,
    /// `SomeLanguages`: an explicitly enumerated, non-empty set.
    SomeLanguages(BTreeSet<String>),
}

impl LanguageSet {
    /// Port of `LanguageSet.from(Set)`: an empty set maps to
    /// [`LanguageSet::NoLanguages`].
    pub(crate) fn from_set(set: BTreeSet<String>) -> LanguageSet {
        if set.is_empty() {
            LanguageSet::NoLanguages
        } else {
            LanguageSet::SomeLanguages(set)
        }
    }

    /// Port of `LanguageSet.isEmpty`.
    fn is_empty(&self) -> bool {
        matches!(self, LanguageSet::NoLanguages)
    }

    /// The single language name if this set is a singleton (port of
    /// `isSingleton()` + `getAny()`; `getAny()` throws on non-singletons
    /// in Java, so callers must check `isSingleton` first).
    fn singleton_lang(&self) -> Option<&str> {
        match self {
            LanguageSet::SomeLanguages(set) if set.len() == 1 => {
                set.iter().next().map(String::as_str)
            }
            _ => None,
        }
    }

    /// Port of `LanguageSet.restrictTo`.
    fn restrict_to(&self, other: &LanguageSet) -> LanguageSet {
        match (self, other) {
            (LanguageSet::NoLanguages, _) => LanguageSet::NoLanguages,
            (LanguageSet::AnyLanguage, o) => o.clone(),
            (LanguageSet::SomeLanguages(_), LanguageSet::NoLanguages) => LanguageSet::NoLanguages,
            (LanguageSet::SomeLanguages(a), LanguageSet::AnyLanguage) => {
                LanguageSet::SomeLanguages(a.clone())
            }
            (LanguageSet::SomeLanguages(a), LanguageSet::SomeLanguages(b)) => {
                LanguageSet::from_set(a.intersection(b).cloned().collect())
            }
        }
    }

    /// Port of `LanguageSet.merge` (note the Java asymmetry:
    /// `ANY.merge(x) == x` but `Some.merge(ANY) == ANY`).
    fn merge(&self, other: &LanguageSet) -> LanguageSet {
        match (self, other) {
            (LanguageSet::NoLanguages, o) => o.clone(),
            (LanguageSet::AnyLanguage, o) => o.clone(),
            (LanguageSet::SomeLanguages(a), LanguageSet::NoLanguages) => {
                LanguageSet::SomeLanguages(a.clone())
            }
            (LanguageSet::SomeLanguages(_), LanguageSet::AnyLanguage) => LanguageSet::AnyLanguage,
            (LanguageSet::SomeLanguages(a), LanguageSet::SomeLanguages(b)) => {
                LanguageSet::from_set(a.union(b).cloned().collect())
            }
        }
    }
}

// ----- MiniRegex ---------------------------------------------------------

/// One item of a [`MiniRegex`]: a literal char or a character class.
enum RegexItem {
    Char(char),
    Class { negated: bool, chars: Vec<char> },
}

/// A minimal regex matcher covering exactly the pattern subset used by
/// the embedded bm data: literal chars, `[...]`/`[^...]` classes and
/// `^`/`$` anchors, matched with Java's `Matcher.find()` semantics
/// (unanchored search unless `^`/`$` pin an end). Anything outside the
/// subset panics at compile time — unreachable with the embedded data,
/// which was verified when it was generated; see the module docs.
struct MiniRegex {
    anchored_start: bool,
    anchored_end: bool,
    items: Vec<RegexItem>,
}

impl MiniRegex {
    fn compile(pattern: &str) -> MiniRegex {
        let chars: Vec<char> = pattern.chars().collect();
        let mut idx = 0usize;
        let mut anchored_start = false;
        let mut anchored_end = false;
        if chars.first() == Some(&'^') {
            anchored_start = true;
            idx = 1;
        }
        let mut items = Vec::new();
        while idx < chars.len() {
            let c = chars[idx];
            match c {
                '^' => panic!("unsupported '^' inside bm pattern {pattern:?}"),
                '$' => {
                    if idx == chars.len() - 1 {
                        anchored_end = true;
                        idx += 1;
                    } else {
                        panic!("unsupported '$' inside bm pattern {pattern:?}");
                    }
                }
                '[' => {
                    idx += 1;
                    let mut negated = false;
                    if idx < chars.len() && chars[idx] == '^' {
                        negated = true;
                        idx += 1;
                    }
                    let mut set = Vec::new();
                    while idx < chars.len() && chars[idx] != ']' {
                        if chars[idx] == '[' {
                            panic!("nested '[' in bm pattern {pattern:?}");
                        }
                        set.push(chars[idx]);
                        idx += 1;
                    }
                    assert!(idx < chars.len(), "unbalanced '[' in bm pattern {pattern:?}");
                    idx += 1; // consume ']'
                    items.push(RegexItem::Class {
                        negated,
                        chars: set,
                    });
                }
                '(' | ')' | '|' | '*' | '+' | '?' | '{' | '}' | '\\' | '.' => {
                    panic!("unsupported metacharacter {c:?} in bm pattern {pattern:?}")
                }
                _ => {
                    items.push(RegexItem::Char(c));
                    idx += 1;
                }
            }
        }
        MiniRegex {
            anchored_start,
            anchored_end,
            items,
        }
    }

    /// Java `Matcher.find()` semantics: unanchored search, except that
    /// `^` pins the match to position 0 and `$` pins the end.
    fn is_match(&self, input: &[char]) -> bool {
        if self.anchored_start {
            return self.match_at(input, 0);
        }
        (0..=input.len()).any(|start| self.match_at(input, start))
    }

    fn match_at(&self, input: &[char], start: usize) -> bool {
        let mut pos = start;
        for item in &self.items {
            let Some(&c) = input.get(pos) else {
                return false;
            };
            let ok = match item {
                RegexItem::Char(e) => c == *e,
                RegexItem::Class { negated, chars } => chars.contains(&c) != *negated,
            };
            if !ok {
                return false;
            }
            pos += 1;
        }
        !self.anchored_end || pos == input.len()
    }
}

// ----- RPattern (port of Rule's pattern fast path) -----------------------

/// Port of `Rule.RPattern`: the compiled form of a rule context.
///
/// Variants mirror the direct-string-op fast path of
/// `Rule.pattern(String)`; [`RPattern::Regex`] is the `Pattern`
/// fallback for shapes the fast path does not cover.
enum RPattern {
    /// `ALL_STRINGS_RMATCHER`.
    All,
    /// `input.length() == 0`.
    Empty,
    /// `input.equals(content)`.
    Exact(Vec<char>),
    /// Literal prefix match.
    StartsWith(Vec<char>),
    /// Literal suffix match.
    EndsWith(Vec<char>),
    /// `^[...]`: first char in (or, when negated, not in) the set.
    FirstChar { chars: Vec<char>, should_match: bool },
    /// `[...]$`: last char in (or not in) the set.
    LastChar { chars: Vec<char>, should_match: bool },
    /// `^[...]$`: single char in (or not in) the set.
    SingleChar { chars: Vec<char>, should_match: bool },
    /// The `Pattern.compile(regex)` fallback.
    Regex(MiniRegex),
}

impl RPattern {
    fn is_match(&self, input: &[char]) -> bool {
        match self {
            RPattern::All => true,
            RPattern::Empty => input.is_empty(),
            RPattern::Exact(content) => input == content.as_slice(),
            RPattern::StartsWith(prefix) => {
                input.len() >= prefix.len() && input[..prefix.len()] == prefix[..]
            }
            RPattern::EndsWith(suffix) => {
                input.len() >= suffix.len() && input[input.len() - suffix.len()..] == suffix[..]
            }
            RPattern::FirstChar {
                chars,
                should_match,
            } => !input.is_empty() && chars.contains(&input[0]) == *should_match,
            RPattern::LastChar {
                chars,
                should_match,
            } => !input.is_empty() && chars.contains(&input[input.len() - 1]) == *should_match,
            RPattern::SingleChar {
                chars,
                should_match,
            } => input.len() == 1 && chars.contains(&input[0]) == *should_match,
            RPattern::Regex(re) => re.is_match(input),
        }
    }
}

/// Port of `Rule.pattern(String)`, bug-for-bug: the direct-string-op
/// fast path first, the regex fallback only for shapes it does not
/// cover. Note that the fast path treats contexts without `[` as
/// literal strings — so `.` becomes a literal dot and `(a|b)` group
/// contexts become literal (never-firing) matches; see the module docs.
fn compile_pattern(regex: &str) -> RPattern {
    let starts_with = regex.starts_with('^');
    let ends_with = regex.ends_with('$');
    let after_start = regex.strip_prefix('^').unwrap_or(regex);
    let content = after_start.strip_suffix('$').unwrap_or(after_start);
    let boxes = content.contains('[');
    if !boxes {
        if starts_with && ends_with {
            if content.is_empty() {
                return RPattern::Empty;
            }
            return RPattern::Exact(content.chars().collect());
        }
        if (starts_with || ends_with) && content.is_empty() {
            return RPattern::All;
        }
        if starts_with {
            return RPattern::StartsWith(content.chars().collect());
        }
        if ends_with {
            return RPattern::EndsWith(content.chars().collect());
        }
    } else {
        let starts_with_box = content.starts_with('[');
        let ends_with_box = content.ends_with(']');
        if starts_with_box && ends_with_box {
            // '[' and ']' are ASCII, so byte slicing is char-safe.
            let inner = &content[1..content.len() - 1];
            if !inner.contains('[') {
                let (negate, body) = match inner.strip_prefix('^') {
                    Some(b) => (true, b),
                    None => (false, inner),
                };
                let chars: Vec<char> = body.chars().collect();
                let should_match = !negate;
                if starts_with && ends_with {
                    return RPattern::SingleChar {
                        chars,
                        should_match,
                    };
                }
                if starts_with {
                    return RPattern::FirstChar {
                        chars,
                        should_match,
                    };
                }
                if ends_with {
                    return RPattern::LastChar {
                        chars,
                        should_match,
                    };
                }
            }
        }
    }
    RPattern::Regex(MiniRegex::compile(regex))
}

// ----- Phoneme / PhonemeExpr (port of Rule.Phoneme / PhonemeList) --------

/// A phoneme: text plus the language set it applies to.
#[derive(Clone, Debug)]
struct Phoneme {
    text: String,
    languages: LanguageSet,
}

/// A phoneme expression: a single phoneme or a list of alternatives.
enum PhonemeExpr {
    Single(Phoneme),
    List(Vec<Phoneme>),
}

impl PhonemeExpr {
    fn phonemes(&self) -> &[Phoneme] {
        match self {
            PhonemeExpr::Single(p) => std::slice::from_ref(p),
            PhonemeExpr::List(ps) => ps,
        }
    }
}

/// Port of `Rule.parsePhoneme`.
fn parse_phoneme(ph: &str) -> Phoneme {
    if let Some(open) = ph.find('[') {
        assert!(
            ph.ends_with(']'),
            "Phoneme expression contains a '[' but does not end in ']': {ph:?}"
        );
        let before = &ph[..open];
        // '[' and ']' are ASCII, so byte slicing is char-safe.
        let inner = &ph[open + 1..ph.len() - 1];
        let langs: BTreeSet<String> = java_split(inner, '+').into_iter().collect();
        Phoneme {
            text: before.to_string(),
            languages: LanguageSet::from_set(langs),
        }
    } else {
        Phoneme {
            text: ph.to_string(),
            languages: LanguageSet::AnyLanguage,
        }
    }
}

/// Port of `Rule.parsePhonemeExpr`.
fn parse_phoneme_expr(ph: &str) -> PhonemeExpr {
    if ph.starts_with('(') {
        assert!(
            ph.ends_with(')'),
            "Phoneme starting with '(' must end with ')': {ph:?}"
        );
        // '(' and ')' are ASCII, so byte slicing is char-safe.
        let body = &ph[1..ph.len() - 1];
        let split = java_split(body, '|');
        let mut phs: Vec<Phoneme> = split.iter().map(|p| parse_phoneme(p)).collect();
        let n = split.len();
        // Java: (split.length > 1 && split[0].length() != 0 &&
        // body.startsWith("|")) || (split[last].length() != 0 &&
        // body.endsWith("|"))
        let leading_pipe = n > 1 && !split[0].is_empty() && body.starts_with('|');
        let trailing_pipe = !split[n - 1].is_empty() && body.ends_with('|');
        if leading_pipe || trailing_pipe {
            phs.push(Phoneme {
                text: String::new(),
                languages: LanguageSet::AnyLanguage,
            });
        }
        PhonemeExpr::List(phs)
    } else {
        PhonemeExpr::Single(parse_phoneme(ph))
    }
}

// ----- Rule ---------------------------------------------------------------

/// A phoneme rule: pattern, left/right contexts and the phoneme
/// expression applied on match. Port of `Rule`.
struct Rule {
    pattern: Vec<char>,
    l_context: RPattern,
    r_context: RPattern,
    phoneme: PhonemeExpr,
}

impl Rule {
    /// Port of `Rule(String, String, String, PhonemeExpr)`: the left
    /// context is compiled as `lContext + "$"`, the right context as
    /// `"^" + rContext`.
    fn new(pattern: &str, l_context: &str, r_context: &str, phoneme: PhonemeExpr) -> Rule {
        Rule {
            pattern: pattern.chars().collect(),
            l_context: compile_pattern(&format!("{l_context}$")),
            r_context: compile_pattern(&format!("^{r_context}")),
            phoneme,
        }
    }

    /// Port of `Rule.patternAndContextMatches`.
    fn pattern_and_context_matches(&self, input: &[char], i: usize) -> bool {
        let pattern_len = self.pattern.len();
        let ipl = i + pattern_len;
        if ipl > input.len() {
            // not enough room for the pattern to match
            return false;
        }
        if input[i..ipl] != self.pattern[..] {
            return false;
        }
        if !self.r_context.is_match(&input[ipl..]) {
            return false;
        }
        self.l_context.is_match(&input[..i])
    }
}

// ----- resource parsing ----------------------------------------------------

/// Removes one pair of surrounding double quotes, if present (port of
/// `Rule.stripQuotes`; note it strips one leading and one trailing
/// quote independently and does not process escapes, so the resource
/// line `"\""` yields the two-character pattern `\"`).
fn strip_quotes(s: &str) -> &str {
    let s = s.strip_prefix('"').unwrap_or(s);
    s.strip_suffix('"').unwrap_or(s)
}

/// Splits on a single separator char with Java's `Pattern.split`
/// semantics: trailing empty strings are removed, and splitting an
/// empty input yields one empty string.
fn java_split(s: &str, sep: char) -> Vec<String> {
    if s.is_empty() {
        return vec![String::new()];
    }
    let mut parts: Vec<String> = s.split(sep).map(str::to_string).collect();
    while parts.len() > 1 && parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    parts
}

/// Splits a tidied input into words with Java's
/// `Pattern.compile("\\s+").split` semantics on an already-trimmed
/// string: no leading/trailing empties, and `""` splits to `[""]`.
fn java_split_whitespace(s: &str) -> Vec<String> {
    if s.is_empty() {
        return vec![String::new()];
    }
    s.split_whitespace().map(str::to_string).collect()
}

/// Port of `Rule.parseRules`: parses one rule resource into a map from
/// the pattern's first char to its rules, in file order. `#include`
/// directives are resolved against the embedded resources with Java's
/// `Map.putAll` semantics (the included map replaces same-key lists
/// accumulated so far; later rules append). Malformed embedded data
/// panics, mirroring commons-codec's fail-fast at class-init.
fn parse_rules(text: &str, location: &str) -> HashMap<char, Vec<Rule>> {
    let mut lines: HashMap<char, Vec<Rule>> = HashMap::new();
    let mut in_multiline_comment = false;
    for raw_line in text.lines() {
        if in_multiline_comment {
            if raw_line.ends_with("*/") {
                in_multiline_comment = false;
            }
            continue;
        }
        if raw_line.starts_with("/*") {
            in_multiline_comment = true;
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
        if let Some(incl) = line.strip_prefix("#include") {
            let incl = incl.trim();
            assert!(
                !incl.contains(' '),
                "Malformed import statement {raw_line:?} in {location}"
            );
            let included_text = bm_rules::resource(incl)
                .unwrap_or_else(|| panic!("unknown #include resource {incl:?} in {location}"));
            let included = parse_rules(included_text, incl);
            // Map.putAll semantics: replace same-key lists.
            for (k, v) in included {
                lines.insert(k, v);
            }
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        assert!(
            parts.len() == 4,
            "Malformed rule statement split into {} parts: {raw_line:?} in {location}",
            parts.len()
        );
        let pat = strip_quotes(parts[0]);
        let l_con = strip_quotes(parts[1]);
        let r_con = strip_quotes(parts[2]);
        let ph = parse_phoneme_expr(strip_quotes(parts[3]));
        let rule = Rule::new(pat, l_con, r_con, ph);
        let key = *rule
            .pattern
            .first()
            .unwrap_or_else(|| panic!("empty rule pattern in {location}: {raw_line:?}"));
        lines.entry(key).or_default().push(rule);
    }
    lines
}

/// Port of `Languages.getInstance(String)`: parses a languages resource
/// (one language name per line; `/* ... */` comments; note Java does
/// not strip `//` comments here).
fn parse_languages(text: &str) -> BTreeSet<String> {
    let mut languages = BTreeSet::new();
    let mut in_multiline_comment = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if in_multiline_comment {
            if line.ends_with("*/") {
                in_multiline_comment = false;
            }
            continue;
        }
        if line.starts_with("/*") {
            in_multiline_comment = true;
            continue;
        }
        if !line.is_empty() {
            languages.insert(line.to_string());
        }
    }
    languages
}

// ----- Lang (language guessing) -------------------------------------------

/// One language-guessing rule (port of `Lang.LangRule`).
struct LangRule {
    pattern: MiniRegex,
    languages: BTreeSet<String>,
    accept_on_match: bool,
}

/// Language guessing (port of `Lang`).
struct Lang {
    rules: Vec<LangRule>,
    languages: BTreeSet<String>,
}

impl Lang {
    /// Port of `Lang.loadFromResource`.
    fn parse(text: &str, languages: &BTreeSet<String>) -> Lang {
        let mut rules = Vec::new();
        let mut in_multiline_comment = false;
        for raw_line in text.lines() {
            if in_multiline_comment {
                if raw_line.ends_with("*/") {
                    in_multiline_comment = false;
                }
                continue;
            }
            if raw_line.starts_with("/*") {
                in_multiline_comment = true;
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
            let parts: Vec<&str> = line.split_whitespace().collect();
            assert!(
                parts.len() == 3,
                "Malformed line {raw_line:?} in language resource"
            );
            rules.push(LangRule {
                pattern: MiniRegex::compile(parts[0]),
                languages: java_split(parts[1], '+').into_iter().collect(),
                accept_on_match: parts[2] == "true",
            });
        }
        Lang {
            rules,
            languages: languages.clone(),
        }
    }

    /// Port of `Lang.guessLanguages`: start from all known languages,
    /// then apply each matching rule in file order (accept rules
    /// intersect, reject rules remove); an empty result maps to
    /// [`LanguageSet::AnyLanguage`].
    fn guess_languages(&self, input: &str) -> LanguageSet {
        let text = input.to_lowercase();
        let text_chars: Vec<char> = text.chars().collect();
        let mut langs = self.languages.clone();
        for rule in &self.rules {
            if rule.pattern.is_match(&text_chars) {
                if rule.accept_on_match {
                    langs = langs.intersection(&rule.languages).cloned().collect();
                } else {
                    for lang in &rule.languages {
                        langs.remove(lang);
                    }
                }
            }
        }
        if langs.is_empty() {
            LanguageSet::AnyLanguage
        } else {
            LanguageSet::SomeLanguages(langs)
        }
    }
}

// ----- the parsed tables ---------------------------------------------------

/// The rule types (commons-codec `RuleType`). `Rules` is the internal
/// first-pass rule type (`*_rules_*` resources) and is not a valid
/// engine configuration (commons-codec throws `IllegalArgumentException`
/// for it); [`PhoneticEngine::new`] asserts this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RuleType {
    /// The `RULES` rule type (`*_rules_*` resources), applied in the
    /// engine's first pass. Not a valid engine rule type.
    Rules,
    /// Approximate rules (`*_approx_*` resources), leading to the
    /// largest number of phonetic interpretations.
    Approx,
    /// Exact rules (`*_exact_*` resources), leading to a minimum
    /// number of phonetic interpretations.
    Exact,
}

impl RuleType {
    /// The resource-name infix (commons-codec `RuleType.getName()`).
    fn resource_name(self) -> &'static str {
        match self {
            RuleType::Rules => "rules",
            RuleType::Approx => "approx",
            RuleType::Exact => "exact",
        }
    }
}

/// The parsed tables for one name type (mirrors commons-codec's
/// static initialization of `Rule.RULES`, `Lang.LANGS` and
/// `Languages.LANGUAGES` for that `NameType`).
struct NameTypeTables {
    lang: Lang,
    /// RULES-type rule maps, keyed by language name.
    rules_maps: HashMap<String, HashMap<char, Vec<Rule>>>,
    /// APPROX-type rule maps, keyed by language name plus `"common"`.
    approx_maps: HashMap<String, HashMap<char, Vec<Rule>>>,
    /// EXACT-type rule maps, keyed by language name plus `"common"`.
    exact_maps: HashMap<String, HashMap<char, Vec<Rule>>>,
}

/// All parsed tables, computed once from the embedded resources.
struct BmTables {
    generic: NameTypeTables,
    ashkenazi: NameTypeTables,
    sephardic: NameTypeTables,
}

impl BmTables {
    fn for_name_type(&self, name_type: NameType) -> &NameTypeTables {
        match name_type {
            NameType::Generic => &self.generic,
            NameType::Ashkenazi => &self.ashkenazi,
            NameType::Sephardic => &self.sephardic,
        }
    }
}

/// Loads one name type's tables (port of the per-`NameType` static
/// initialization in `Rule`/`Lang`/`Languages`).
fn load_name_type_tables(name_type: NameType) -> NameTypeTables {
    let prefix = name_type.prefix();
    let languages_resource = format!("{prefix}_languages");
    let languages = parse_languages(
        bm_rules::resource(&languages_resource)
            .unwrap_or_else(|| panic!("missing embedded resource {languages_resource:?}")),
    );
    let lang_resource = format!("{prefix}_lang");
    let lang = Lang::parse(
        bm_rules::resource(&lang_resource)
            .unwrap_or_else(|| panic!("missing embedded resource {lang_resource:?}")),
        &languages,
    );
    let mut rules_maps = HashMap::new();
    let mut approx_maps = HashMap::new();
    let mut exact_maps = HashMap::new();
    for rule_type in [RuleType::Rules, RuleType::Approx, RuleType::Exact] {
        let maps = match rule_type {
            RuleType::Rules => &mut rules_maps,
            RuleType::Approx => &mut approx_maps,
            RuleType::Exact => &mut exact_maps,
        };
        for name in &languages {
            let resource_name = format!("{prefix}_{}_{name}", rule_type.resource_name());
            let text = bm_rules::resource(&resource_name)
                .unwrap_or_else(|| panic!("missing embedded resource {resource_name:?}"));
            maps.insert(name.clone(), parse_rules(text, &resource_name));
        }
        if rule_type != RuleType::Rules {
            // rules common across many (all) languages
            let resource_name = format!("{prefix}_{}_common", rule_type.resource_name());
            let text = bm_rules::resource(&resource_name)
                .unwrap_or_else(|| panic!("missing embedded resource {resource_name:?}"));
            maps.insert("common".to_string(), parse_rules(text, &resource_name));
        }
    }
    NameTypeTables {
        lang,
        rules_maps,
        approx_maps,
        exact_maps,
    }
}

fn tables() -> &'static BmTables {
    static TABLES: OnceLock<BmTables> = OnceLock::new();
    TABLES.get_or_init(|| BmTables {
        generic: load_name_type_tables(NameType::Generic),
        ashkenazi: load_name_type_tables(NameType::Ashkenazi),
        sephardic: load_name_type_tables(NameType::Sephardic),
    })
}

/// Port of `Rule.getInstanceMap(nameType, ruleType, languageSet)`: a
/// singleton language set selects that language's map, any other set
/// selects the `"any"` map.
fn rules_map<'a>(
    tables: &'a BmTables,
    name_type: NameType,
    rule_type: RuleType,
    langs: &LanguageSet,
) -> &'a HashMap<char, Vec<Rule>> {
    let name_tables = tables.for_name_type(name_type);
    let maps = match rule_type {
        RuleType::Rules => &name_tables.rules_maps,
        RuleType::Approx => &name_tables.approx_maps,
        RuleType::Exact => &name_tables.exact_maps,
    };
    let key = langs.singleton_lang().unwrap_or("any");
    maps.get(key).unwrap_or_else(|| {
        panic!(
            "no rules found for {:?}, {:?}, {key:?}",
            name_type, rule_type
        )
    })
}

/// The "common" rule map for a name type + rule type (port of
/// `Rule.getInstanceMap(nameType, ruleType, "common")`). Only valid
/// for APPROX/EXACT (the RULES type has no common map, mirroring
/// commons-codec's static initialization).
fn common_rules_map(
    tables: &BmTables,
    name_type: NameType,
    rule_type: RuleType,
) -> &HashMap<char, Vec<Rule>> {
    let name_tables = tables.for_name_type(name_type);
    let maps = match rule_type {
        RuleType::Approx => &name_tables.approx_maps,
        RuleType::Exact => &name_tables.exact_maps,
        RuleType::Rules => panic!("the RULES rule type has no common map"),
    };
    maps.get("common")
        .unwrap_or_else(|| panic!("no common rules found for {name_type:?}, {rule_type:?}"))
}

// ----- PhonemeBuilder -------------------------------------------------------

/// Manipulates a set of phonemes as they are built up (port of
/// `PhoneticEngine.PhonemeBuilder`). Phonemes are kept in insertion
/// order with no deduplication, mirroring the Java `LinkedHashSet`
/// over `Phoneme` (which does not override `equals`).
struct PhonemeBuilder {
    phonemes: Vec<Phoneme>,
}

impl PhonemeBuilder {
    /// Port of `PhonemeBuilder.empty(languages)`.
    fn empty(languages: LanguageSet) -> PhonemeBuilder {
        PhonemeBuilder {
            phonemes: vec![Phoneme {
                text: String::new(),
                languages,
            }],
        }
    }

    /// Port of `PhonemeBuilder.append`.
    fn append(&mut self, s: &str) {
        for phoneme in &mut self.phonemes {
            phoneme.text.push_str(s);
        }
    }

    /// Port of `PhonemeBuilder.apply`: extends every current phoneme
    /// with every expression alternative whose language set is
    /// compatible, capped at `max_phonemes`.
    fn apply(&mut self, expr: &PhonemeExpr, max_phonemes: usize) {
        let mut new_phonemes: Vec<Phoneme> = Vec::new();
        'expr: for left in &self.phonemes {
            for right in expr.phonemes() {
                let languages = left.languages.restrict_to(&right.languages);
                if !languages.is_empty() {
                    let join = Phoneme {
                        text: format!("{}{}", left.text, right.text),
                        languages,
                    };
                    if new_phonemes.len() < max_phonemes {
                        new_phonemes.push(join);
                        if new_phonemes.len() >= max_phonemes {
                            break 'expr;
                        }
                    }
                }
            }
        }
        self.phonemes = new_phonemes;
    }

    /// Port of `PhonemeBuilder.makeString`: the phoneme texts joined
    /// with `|`.
    fn make_string(&self) -> String {
        self.phonemes
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join("|")
    }
}

// ----- rules application ----------------------------------------------------

/// Port of `PhoneticEngine.RulesApplication.invoke()`: applies the
/// first rule (in list order) whose pattern and contexts match at
/// position `i`; returns the next position and whether a rule matched.
/// When no rule matches, the position advances by one and the character
/// is dropped (callers that need it back, like [`apply_final_rules`],
/// append it themselves).
fn apply_rules_at(
    rules: &HashMap<char, Vec<Rule>>,
    input: &[char],
    builder: &mut PhonemeBuilder,
    i: usize,
    max_phonemes: usize,
) -> (usize, bool) {
    let mut found = false;
    let mut pattern_len = 1usize;
    if let Some(list) = rules.get(&input[i]) {
        for rule in list {
            pattern_len = rule.pattern.len();
            if rule.pattern_and_context_matches(input, i) {
                builder.apply(&rule.phoneme, max_phonemes);
                found = true;
                break;
            }
        }
    }
    if !found {
        pattern_len = 1;
    }
    (i + pattern_len, found)
}

/// Port of `PhoneticEngine.applyFinalRules`: runs the final rules over
/// each phoneme's text, then deduplicates the resulting phonemes by
/// text (Java's `TreeMap` with the phoneme-text comparator), merging
/// the language sets of equal-text phonemes. The result is ordered by
/// phoneme text.
fn apply_final_rules(
    builder: &PhonemeBuilder,
    final_rules: &HashMap<char, Vec<Rule>>,
    max_phonemes: usize,
) -> PhonemeBuilder {
    if final_rules.is_empty() {
        return PhonemeBuilder {
            phonemes: builder.phonemes.clone(),
        };
    }
    let mut phonemes: BTreeMap<String, Phoneme> = BTreeMap::new();
    for phoneme in &builder.phonemes {
        let mut sub_builder = PhonemeBuilder::empty(phoneme.languages.clone());
        let text: Vec<char> = phoneme.text.chars().collect();
        let mut i = 0usize;
        while i < text.len() {
            let (next_i, found) =
                apply_rules_at(final_rules, &text, &mut sub_builder, i, max_phonemes);
            if !found {
                // not found, appending as-is
                sub_builder.append(&text[i].to_string());
            }
            i = next_i;
        }
        for new_phoneme in sub_builder.phonemes {
            // Build the merged phoneme (if the text is already present)
            // while the map borrow is short-lived, then insert; this
            // mirrors Java's containsKey -> remove -> merge -> put.
            let existing = phonemes.get(&new_phoneme.text).map(|old| Phoneme {
                text: old.text.clone(),
                languages: old.languages.merge(&new_phoneme.languages),
            });
            match existing {
                Some(merged) => {
                    phonemes.insert(new_phoneme.text, merged);
                }
                None => {
                    phonemes.insert(new_phoneme.text.clone(), new_phoneme);
                }
            }
        }
    }
    PhonemeBuilder {
        phonemes: phonemes.into_values().collect(),
    }
}

// ----- PhoneticEngine --------------------------------------------------------

/// Why encoding failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EncodeError {
    /// The input is longer than the engine's `maxInputLength`
    /// (Java throws `IllegalArgumentException`).
    InputTooLong {
        /// The configured maximum input length.
        max: usize,
    },
}

/// The Beider-Morse phonetic engine (port of `PhoneticEngine`),
/// restricted to the GENERIC name type with the RULES and APPROX rule
/// types — the configuration OpenRefine uses. See the module docs for
/// the scope and the documented deviations.
pub(crate) struct PhoneticEngine {
    name_type: NameType,
    rule_type: RuleType,
    concat: bool,
    max_phonemes: usize,
    max_input_length: usize,
}

impl PhoneticEngine {
    /// Creates an engine with the given options (port of the
    /// `PhoneticEngine.Builder` setters). `rule_type` must not be
    /// [`RuleType::Rules`] (commons-codec throws
    /// `IllegalArgumentException` for it; this port asserts).
    pub(crate) fn new(
        name_type: NameType,
        rule_type: RuleType,
        concat: bool,
        max_phonemes: usize,
        max_input_length: usize,
    ) -> Self {
        assert!(
            rule_type != RuleType::Rules,
            "rule_type must not be RuleType::Rules"
        );
        PhoneticEngine {
            name_type,
            rule_type,
            concat,
            max_phonemes,
            max_input_length,
        }
    }

    /// Port of `PhoneticEngine.encode(String)`: enforces the input
    /// length limit, guesses the languages, then encodes.
    pub(crate) fn encode(&self, input: &str) -> Result<String, EncodeError> {
        if input.chars().count() > self.max_input_length {
            return Err(EncodeError::InputTooLong {
                max: self.max_input_length,
            });
        }
        let language_set = tables()
            .for_name_type(self.name_type)
            .lang
            .guess_languages(input);
        self.encode_with_languages(input, &language_set)
    }

    /// Port of `PhoneticEngine.encode(String, LanguageSet)`.
    pub(crate) fn encode_with_languages(
        &self,
        input: &str,
        language_set: &LanguageSet,
    ) -> Result<String, EncodeError> {
        let t = tables();
        if input.chars().count() > self.max_input_length {
            return Err(EncodeError::InputTooLong {
                max: self.max_input_length,
            });
        }
        let rules = rules_map(t, self.name_type, RuleType::Rules, language_set);
        // rules common across many (all) languages
        let final_rules1 = common_rules_map(t, self.name_type, self.rule_type);
        // rules that apply to a specific language
        let final_rules2 = rules_map(t, self.name_type, self.rule_type, language_set);

        // tidy the input (lowercase is a locale-dependent operation in
        // Java; see the module docs for the deviation)
        let tidied = input.to_lowercase().replace('-', " ");
        let tidied = tidied.trim();
        let tidied_chars: Vec<char> = tidied.chars().collect();

        // GENERIC special-case handling of word prefixes
        if self.name_type == NameType::Generic {
            let d_quote_prefix: [char; 2] = ['d', '\''];
            if tidied_chars.starts_with(&d_quote_prefix) {
                let remainder = &tidied_chars[d_quote_prefix.len()..];
                let start = last_repeat(remainder, &d_quote_prefix);
                let remainder: String = remainder[start..].iter().collect();
                let combined = format!("d{remainder}");
                return Ok(format!(
                    "({})-({})",
                    self.encode(&remainder)?,
                    self.encode(&combined)?
                ));
            }
            for prefix in GENERIC_NAME_PREFIXES {
                let mut with_space: Vec<char> = prefix.chars().collect();
                with_space.push(' ');
                if tidied_chars.starts_with(&with_space) {
                    let remainder: String = tidied_chars[with_space.len()..].iter().collect();
                    let combined = format!("{prefix}{remainder}");
                    return Ok(format!(
                        "({})-({})",
                        self.encode(&remainder)?,
                        self.encode(&combined)?
                    ));
                }
            }
        }

        let words = java_split_whitespace(tidied);
        // special-case handling of word prefixes based upon the name type
        let mut words2: Vec<String> = match self.name_type {
            NameType::Sephardic => words
                .iter()
                .map(|word| {
                    // Java: QUOTE.split(word, -1) keeps trailing empties;
                    // the last part is kept. Rust's split behaves the same.
                    word.split('\'').next_back().unwrap_or("").to_string()
                })
                .collect(),
            NameType::Ashkenazi | NameType::Generic => words.clone(),
        };
        let removed = self.name_type.removed_prefixes();
        if !removed.is_empty() {
            words2.retain(|word| !removed.contains(&word.as_str()));
        }

        let input_chars: Vec<char> = if self.concat {
            // concat mode enabled
            words2.join(" ").chars().collect()
        } else if words2.len() == 1 {
            // not a multi-word name; Java uses the FIRST ORIGINAL word
            // here (words, not words2) — reproduced bug-for-bug
            words[0].chars().collect()
        } else if !words2.is_empty() {
            // encode each word in a multi-word name separately
            let mut result = String::new();
            for word in &words2 {
                result.push('-');
                result.push_str(&self.encode(word)?);
            }
            // return the result without the leading "-"
            return Ok(result[1..].to_string());
        } else {
            tidied_chars.clone()
        };

        let mut builder = PhonemeBuilder::empty(language_set.clone());
        let mut i = 0usize;
        while i < input_chars.len() {
            let (next_i, _) =
                apply_rules_at(rules, &input_chars, &mut builder, i, self.max_phonemes);
            i = next_i;
        }
        // Apply the general rules, then the language-specific rules
        let builder = apply_final_rules(&builder, final_rules1, self.max_phonemes);
        let builder = apply_final_rules(&builder, final_rules2, self.max_phonemes);
        Ok(builder.make_string())
    }
}

impl Default for PhoneticEngine {
    /// The default engine: GENERIC name type, APPROX rules, concat
    /// enabled, maxPhonemes 20, maxInputLength 666 — the configuration
    /// of commons-codec's `BeiderMorseEncoder` (and thus of
    /// OpenRefine's `BeiderMorseKeyer`).
    fn default() -> Self {
        PhoneticEngine::new(
            NameType::Generic,
            RuleType::Approx,
            true,
            DEFAULT_MAX_PHONEMES,
            DEFAULT_MAX_INPUT_LENGTH,
        )
    }
}

/// Port of `PhoneticEngine.lastRepeat`: the char index past the last
/// occurrence of `prefix` repeated at the start of `source`.
fn last_repeat(source: &[char], prefix: &[char]) -> usize {
    let mut start = 0usize;
    while start + prefix.len() <= source.len() && source[start..start + prefix.len()] == *prefix {
        start += prefix.len();
    }
    start
}

/// Mirrors OpenRefine's `BeiderMorseKeyer`: encodes with the default
/// engine (GENERIC/APPROX/concat, maxPhonemes 20, maxInputLength 666)
/// and keeps only the first `|`-separated phoneme of the result.
/// Over-long inputs yield the input unchanged (see the module docs).
pub(crate) fn beider_morse_encode(value: &str) -> String {
    match PhoneticEngine::default().encode(value) {
        Ok(encoded) => encoded.split('|').next().unwrap_or("").to_string(),
        Err(EncodeError::InputTooLong { .. }) => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    fn engine(concat: bool, max_phonemes: usize) -> PhoneticEngine {
        PhoneticEngine::new(
            NameType::Generic,
            RuleType::Approx,
            concat,
            max_phonemes,
            DEFAULT_MAX_INPUT_LENGTH,
        )
    }

    fn engine_for(
        name_type: NameType,
        rule_type: RuleType,
        concat: bool,
        max_phonemes: usize,
    ) -> PhoneticEngine {
        PhoneticEngine::new(name_type, rule_type, concat, max_phonemes, DEFAULT_MAX_INPUT_LENGTH)
    }

    /// `LanguageSet.contains` semantics (Java: NO_LANGUAGES contains
    /// nothing, ANY_LANGUAGE contains everything).
    fn set_contains(set: &LanguageSet, lang: &str) -> bool {
        match set {
            LanguageSet::NoLanguages => false,
            LanguageSet::AnyLanguage => true,
            LanguageSet::SomeLanguages(s) => s.contains(lang),
        }
    }

    // ----- LanguageSet -------------------------------------------------

    // language set restrict and merge match java
    #[test]
    fn language_set_restrict_merge_match_java() {
        let some = |langs: &[&str]| {
            LanguageSet::from_set(langs.iter().map(|s| s.to_string()).collect())
        };
        let de = some(&["german"]);
        let defr = some(&["german", "french"]);
        // restrictTo
        assert_eq!(de.restrict_to(&LanguageSet::AnyLanguage), de);
        assert_eq!(
            de.restrict_to(&LanguageSet::NoLanguages),
            LanguageSet::NoLanguages
        );
        assert_eq!(
            defr.restrict_to(&de),
            LanguageSet::SomeLanguages(["german".to_string()].into_iter().collect())
        );
        assert_eq!(de.restrict_to(&some(&["french"])), LanguageSet::NoLanguages);
        assert_eq!(LanguageSet::AnyLanguage.restrict_to(&de), de);
        assert_eq!(
            LanguageSet::NoLanguages.restrict_to(&de),
            LanguageSet::NoLanguages
        );
        // merge (Java asymmetry: ANY.merge(x) == x, Some.merge(ANY) == ANY)
        assert_eq!(de.merge(&LanguageSet::NoLanguages), de);
        assert_eq!(de.merge(&LanguageSet::AnyLanguage), LanguageSet::AnyLanguage);
        assert_eq!(LanguageSet::AnyLanguage.merge(&de), de);
        assert_eq!(LanguageSet::NoLanguages.merge(&de), de);
        assert_eq!(
            de.merge(&some(&["french"])),
            LanguageSet::SomeLanguages(
                ["french".to_string(), "german".to_string()]
                    .into_iter()
                    .collect()
            )
        );
        // from_set maps the empty set to NoLanguages
        assert_eq!(
            LanguageSet::from_set(BTreeSet::new()),
            LanguageSet::NoLanguages
        );
        // singleton_lang
        assert_eq!(de.singleton_lang(), Some("german"));
        assert_eq!(defr.singleton_lang(), None);
        assert_eq!(LanguageSet::AnyLanguage.singleton_lang(), None);
    }

    // ----- MiniRegex ----------------------------------------------------

    #[test]
    fn mini_regex_find_semantics() {
        // unanchored search: the pattern is found inside a larger input
        let re = MiniRegex::compile("ceau");
        assert!(re.is_match(&chars("xceau")));
        assert!(re.is_match(&chars("ceau")));
        assert!(!re.is_match(&chars("ceax")));
        // anchors
        let re = MiniRegex::compile("^sch");
        assert!(re.is_match(&chars("schmidt")));
        assert!(!re.is_match(&chars("asch")));
        let re = MiniRegex::compile("eau$");
        assert!(re.is_match(&chars("xeau")));
        assert!(!re.is_match(&chars("eaux")));
        // classes and negated classes
        let re = MiniRegex::compile("[ln]h[ao]$");
        assert!(re.is_match(&chars("lha")));
        assert!(re.is_match(&chars("nho")));
        assert!(!re.is_match(&chars("lhu")));
        assert!(!re.is_match(&chars("xha")));
        let re = MiniRegex::compile("j[^aoeiuy]");
        assert!(re.is_match(&chars("ajx")));
        assert!(!re.is_match(&chars("aje")));
        assert!(!re.is_match(&chars("aj")));
        let re = MiniRegex::compile("gu[ei]");
        assert!(re.is_match(&chars("guei")));
        assert!(!re.is_match(&chars("gua")));
        // a class at the start plus anchors
        let re = MiniRegex::compile("^[aoei]no$");
        assert!(re.is_match(&chars("ano")));
        assert!(!re.is_match(&chars("xano")));
        assert!(!re.is_match(&chars("anox")));
    }

    // ----- compile_pattern (the Rule.pattern fast path) -----------------

    #[test]
    fn fast_path_empty_and_literal_contexts() {
        // lcon "" compiles as "$" -> matches everything; rcon "" as "^".
        assert!(compile_pattern("$").is_match(&chars("abc")));
        assert!(compile_pattern("^").is_match(&chars("abc")));
        assert!(compile_pattern("$").is_match(&[]));
        // lcon "^" compiles as "^$" -> only the empty input.
        assert!(compile_pattern("^$").is_match(&[]));
        assert!(!compile_pattern("^$").is_match(&chars("a")));
        // literal suffix/prefix/exact
        assert!(compile_pattern("e$").is_match(&chars("bae")));
        assert!(!compile_pattern("e$").is_match(&chars("bea")));
        assert!(compile_pattern("^ts$").is_match(&chars("ts")));
        assert!(!compile_pattern("^ts$").is_match(&chars("tsx")));
        assert!(compile_pattern("^c").is_match(&chars("cz")));
        assert!(!compile_pattern("^c").is_match(&chars("az")));
    }

    #[test]
    fn fast_path_box_contexts() {
        // first char in set
        let p = compile_pattern("^[aeiou]");
        assert!(p.is_match(&chars("abc")));
        assert!(!p.is_match(&chars("xbc")));
        assert!(!p.is_match(&[]));
        // last char in set
        let p = compile_pattern("[aeiou]$");
        assert!(p.is_match(&chars("xba")));
        assert!(!p.is_match(&chars("abx")));
        // negated first char
        let p = compile_pattern("^[^aeiou]");
        assert!(p.is_match(&chars("xbc")));
        assert!(!p.is_match(&chars("abc")));
        // single char exact box
        let p = compile_pattern("^[^k]$");
        assert!(p.is_match(&chars("x")));
        assert!(!p.is_match(&chars("k")));
        assert!(!p.is_match(&chars("xy")));
        let p = compile_pattern("^[ln]$");
        assert!(p.is_match(&chars("l")));
        assert!(!p.is_match(&chars("x")));
        assert!(!p.is_match(&chars("ln")));
    }

    // fast path quirks are reproduced bug for bug
    #[test]
    fn fast_path_quirks_reproduced_bug_bug() {
        // A left context of "." compiles as ".$" -> the fast path makes
        // it a LITERAL dot suffix (commons-codec 1.23.0 quirk), not
        // "any char".
        let p = compile_pattern(".$");
        assert!(p.is_match(&chars("a.")));
        assert!(!p.is_match(&chars("ab")));
        // Group contexts compile as literal prefix/suffix matches that
        // never fire on real input.
        let p = compile_pattern("^(ε|ι|η)");
        assert!(p.is_match(&chars("(ε|ι|η)x")));
        assert!(!p.is_match(&chars("εx")));
        let p = compile_pattern("(а|е|о|у)$");
        assert!(p.is_match(&chars("x(а|е|о|у)")));
        assert!(!p.is_match(&chars("xa")));
    }

    #[test]
    fn fast_path_regex_fallback_contexts() {
        // The ten fallback shapes present in the embedded data (seven
        // from the GENERIC resources, three more from the ASHKENAZI/
        // SEPHARDIC/EXACT resources).
        let p = compile_pattern("D[^aeiEIou]$");
        assert!(p.is_match(&chars("aDx")));
        assert!(!p.is_match(&chars("aDa")));
        assert!(!p.is_match(&chars("aD")));
        let p = compile_pattern("a[^aeiouAEIOU]$");
        assert!(p.is_match(&chars("xaZ")));
        assert!(!p.is_match(&chars("xaa")));
        let p = compile_pattern("i[^aeiouAEIOU]$");
        assert!(p.is_match(&chars("xiZ")));
        assert!(!p.is_match(&chars("xia")));
        let p = compile_pattern("^[^aEIeiou]e");
        assert!(p.is_match(&chars("xe")));
        assert!(!p.is_match(&chars("ae")));
        assert!(!p.is_match(&chars("x")));
        let p = compile_pattern("^[^aeiouAEBFIOU]e");
        assert!(p.is_match(&chars("ze")));
        // Classes are case-sensitive (as in Java): uppercase 'B' is in
        // the negated set and excluded, lowercase 'b' is not and matches.
        assert!(!p.is_match(&chars("Be")));
        assert!(p.is_match(&chars("be")));
        let p = compile_pattern("^[^aeiou]e");
        assert!(p.is_match(&chars("qe")));
        assert!(!p.is_match(&chars("oe")));
        let p = compile_pattern("^[ln][BbdfgklmnprsStvzZ]");
        assert!(p.is_match(&chars("lB")));
        assert!(p.is_match(&chars("nz")));
        assert!(!p.is_match(&chars("la")));
        assert!(!p.is_match(&chars("al")));
        // The three shapes added by the ASHKENAZI/SEPHARDIC/EXACT data.
        let p = compile_pattern("^[bdgkpstvzZ]h");
        assert!(p.is_match(&chars("bh")));
        assert!(p.is_match(&chars("Zh")));
        assert!(!p.is_match(&chars("ah")));
        assert!(!p.is_match(&chars("b")));
        let p = compile_pattern("^[bdgkpstvzZ]x");
        assert!(p.is_match(&chars("dx")));
        assert!(!p.is_match(&chars("ax")));
        let p = compile_pattern("^[ln][bdfgklmnprsStvzZ]");
        assert!(p.is_match(&chars("lb")));
        assert!(p.is_match(&chars("nZ")));
        assert!(!p.is_match(&chars("lB"))); // uppercase B is not in this set
        assert!(!p.is_match(&chars("la")));
    }

    // ----- phoneme expression parsing (RuleTest vectors) -----------------

    #[test]
    fn parse_phoneme_expr_sizes_match_rule_test() {
        // Vectors from commons-codec's RuleTest.testParsePhonemeExprLang311.
        assert_eq!(parse_phoneme_expr("()").phonemes().len(), 1);
        assert_eq!(parse_phoneme_expr("(())").phonemes().len(), 1);
        assert_eq!(parse_phoneme_expr("(()|)").phonemes().len(), 2);
        assert_eq!(parse_phoneme_expr("(|())").phonemes().len(), 2);
        assert_eq!(parse_phoneme_expr("(|()|)").phonemes().len(), 3);
    }

    #[test]
    fn parse_phoneme_expr_language_sets() {
        let PhonemeExpr::Single(p) = parse_phoneme_expr("Y[german]") else {
            panic!("expected a single phoneme")
        };
        assert_eq!(p.text, "Y");
        assert!(set_contains(&p.languages, "german"));
        assert!(!set_contains(&p.languages, "french"));

        let PhonemeExpr::Single(p) = parse_phoneme_expr("text") else {
            panic!("expected a single phoneme")
        };
        assert_eq!(p.text, "text");
        assert!(matches!(p.languages, LanguageSet::AnyLanguage));

        // (i|Y[german]|[english]) -> three alternatives
        let PhonemeExpr::List(ps) = parse_phoneme_expr("(i|Y[german]|[english])") else {
            panic!("expected a list")
        };
        assert_eq!(ps.len(), 3);
        assert_eq!(ps[0].text, "i");
        assert!(matches!(ps[0].languages, LanguageSet::AnyLanguage));
        assert_eq!(ps[1].text, "Y");
        assert!(set_contains(&ps[1].languages, "german"));
        assert_eq!(ps[2].text, "");
        assert!(set_contains(&ps[2].languages, "english"));

        // A trailing pipe adds an empty ANY_LANGUAGE phoneme (Java's
        // Pattern.split drops the trailing empty part, then the
        // body-ends-with-pipe condition re-adds one).
        let PhonemeExpr::List(ps) = parse_phoneme_expr("(ova|of[russian]|)") else {
            panic!("expected a list")
        };
        assert_eq!(ps.len(), 3);
        assert_eq!(ps[2].text, "");
        assert!(matches!(ps[2].languages, LanguageSet::AnyLanguage));

        // (i|) -> ["i", ""]
        let PhonemeExpr::List(ps) = parse_phoneme_expr("(i|)") else {
            panic!("expected a list")
        };
        assert_eq!(ps.len(), 2);
        assert_eq!(ps[0].text, "i");
        assert_eq!(ps[1].text, "");
    }

    #[test]
    fn java_split_semantics() {
        assert_eq!(java_split("", '|'), vec!["".to_string()]);
        assert_eq!(java_split("a|", '|'), vec!["a".to_string()]);
        assert_eq!(
            java_split("|a", '|'),
            vec!["".to_string(), "a".to_string()]
        );
        assert_eq!(
            java_split("a||b", '|'),
            vec!["a".to_string(), "".to_string(), "b".to_string()]
        );
        assert_eq!(java_split("a||", '|'), vec!["a".to_string()]);
        assert_eq!(
            java_split("french+portuguese", '+'),
            vec!["french".to_string(), "portuguese".to_string()]
        );
        assert_eq!(java_split_whitespace(""), vec!["".to_string()]);
        assert_eq!(
            java_split_whitespace("a  b"),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn strip_quotes_matches_java() {
        assert_eq!(strip_quotes("\"abc\""), "abc");
        assert_eq!(strip_quotes("abc"), "abc");
        // The resource line `"\""` yields the two-char pattern `\"`
        // (Java strips one leading and one trailing quote, no escapes).
        assert_eq!(strip_quotes("\"\\\"\""), "\\\"");
    }

    // ----- embedded data integrity ----------------------------------------

    // embedded data parses with expected counts
    #[test]
    fn embedded_data_parse_with_exp_cnts() {
        let t = tables();
        let gen = t.for_name_type(NameType::Generic);
        let ash = t.for_name_type(NameType::Ashkenazi);
        let sep = t.for_name_type(NameType::Sephardic);
        // The languages lists: gen 19, ash 11, sep 6.
        assert_eq!(gen.lang.languages.len(), 19);
        assert_eq!(ash.lang.languages.len(), 11);
        assert_eq!(sep.lang.languages.len(), 6);
        // The language-guessing rule counts (gen_lang/ash_lang/sep_lang).
        assert_eq!(gen.lang.rules.len(), 253);
        assert_eq!(ash.lang.rules.len(), 172);
        assert_eq!(sep.lang.rules.len(), 72);
        // Every language has a map for every rule type.
        for (name_tables, expected) in [(gen, 19usize), (ash, 11usize), (sep, 6usize)] {
            assert_eq!(name_tables.lang.languages.len(), expected);
            for name in &name_tables.lang.languages {
                assert!(
                    name_tables.rules_maps.contains_key(name),
                    "missing RULES map for {name}"
                );
                assert!(
                    name_tables.approx_maps.contains_key(name),
                    "missing APPROX map for {name}"
                );
                assert!(
                    name_tables.exact_maps.contains_key(name),
                    "missing EXACT map for {name}"
                );
            }
        }
        let count = |m: &HashMap<char, Vec<Rule>>| m.values().map(|v| v.len()).sum::<usize>();
        // Counts verified against the upstream files when the data was
        // embedded; they guard against data corruption and parser
        // regressions (comment/include handling). "common" maps include
        // the shared `*_exact_approx_common` tables (48 rules each)
        // via `#include` ahead of their own rules.
        assert_eq!(count(&gen.rules_maps["any"]), 274, "gen_rules_any.txt");
        assert_eq!(count(&gen.approx_maps["any"]), 85, "gen_approx_any.txt");
        assert_eq!(count(&gen.approx_maps["common"]), 167 + 48, "gen_approx_common.txt");
        assert_eq!(count(&gen.exact_maps["common"]), 10 + 48, "gen_exact_common.txt");
        assert_eq!(
            gen.rules_maps.values().map(count).sum::<usize>(),
            1545,
            "all gen_rules_*.txt"
        );
        assert_eq!(count(&ash.rules_maps["any"]), 254, "ash_rules_any.txt");
        assert_eq!(count(&ash.approx_maps["common"]), 163 + 48, "ash_approx_common.txt");
        assert_eq!(count(&ash.exact_maps["common"]), 10 + 48, "ash_exact_common.txt");
        assert_eq!(count(&sep.rules_maps["any"]), 112, "sep_rules_any.txt");
        assert_eq!(count(&sep.approx_maps["common"]), 64 + 48, "sep_approx_common.txt");
        assert_eq!(count(&sep.exact_maps["common"]), 8 + 48, "sep_exact_common.txt");
        // The #include really pulled the included rules in: the included
        // `"h" "" "$" ""` rule (right context "$", i.e. only an empty
        // right context matches) must be present under 'h'; gen_approx_
        // common.txt's own "h" rule has an empty right context instead.
        let common = &gen.approx_maps["common"];
        assert!(common.get(&'h').is_some_and(|rules| rules.iter().any(|r| {
            r.pattern == ['h'] && r.l_context.is_match(&[]) && !r.r_context.is_match(&chars("x"))
        })));
    }

    // ----- language guessing (LanguageGuessingTest vectors) --------------

    #[test]
    fn language_guessing_vectors() {
        // Vectors from commons-codec's LanguageGuessingTest (GENERIC).
        let lang = &tables().for_name_type(NameType::Generic).lang;
        for (name, language) in [
            ("Renault", "french"),
            ("Mickiewicz", "polish"),
            ("Thompson", "english"),
            ("Nu\u{00f1}ez", "spanish"),
            ("Carvalho", "portuguese"),
            ("\u{010c}apek", "czech"),
            ("Sjneijder", "dutch"),
            ("Klausewitz", "german"),
            ("K\u{00fc}\u{00e7}\u{00fc}k", "turkish"),
            ("Giacometti", "italian"),
            ("Nagy", "hungarian"),
            ("Ceau\u{015f}escu", "romanian"),
            ("Angelopoulos", "greeklatin"),
            (
                "\u{0391}\u{03b3}\u{03b3}\u{03b5}\u{03bb}\u{03cc}\u{03c0}\u{03bf}\u{03c5}\u{03bb}\u{03bf}\u{03c2}",
                "greek",
            ),
            (
                "\u{041f}\u{0443}\u{0448}\u{043a}\u{0438}\u{043d}",
                "cyrillic",
            ),
            ("\u{05db}\u{05d4}\u{05df}", "hebrew"),
            ("\u{00e1}cz", "any"),
            ("\u{00e1}tz", "any"),
        ] {
            let guesses = lang.guess_languages(name);
            assert!(
                set_contains(&guesses, language),
                "language predicted for {name:?} should contain {language:?}"
            );
        }
    }

    // ----- PhoneticEngine vectors ------------------------------------------
    // Known-answer vectors from commons-codec 1.23.0's
    // PhoneticEngineTest, PhoneticEngineRegressionTest and
    // BeiderMorseEncoderTest (GENERIC name type, APPROX rule type).

    #[test]
    fn encode_regression_vectors_generic_approx() {
        // PhoneticEngineRegressionTest.testCompatibilityWithOriginalVersion
        // and testSolrGENERIC (default maxPhonemes = 20).
        let e = engine(true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode("abram").unwrap(),
            "Ybram|Ybrom|abram|abran|abrom|abron|avram|avrom|obram|obran|obrom|obron|ovram|ovrom"
        );
        assert_eq!(
            e.encode("Bendzin").unwrap(),
            "bndzn|bntsn|bnzn|vndzn|vntsn"
        );
        assert_eq!(
            e.encode("Angelo").unwrap(),
            "YngYlo|Yngilo|agilo|angYlo|angilo|aniilo|anilo|anxilo|anzilo|ogilo|ongYlo|ongilo|oniilo|onilo|onxilo|onzilo"
        );
        // Digits produce no phonemes.
        assert_eq!(e.encode("1234").unwrap(), "");
        assert_eq!(e.encode("").unwrap(), "");
        // concat=false with a single word gives the same result.
        let e = engine(false, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode("Angelo").unwrap(),
            "YngYlo|Yngilo|agilo|angYlo|angilo|aniilo|anilo|anxilo|anzilo|ogilo|ongYlo|ongilo|oniilo|onilo|onxilo|onzilo"
        );
    }

    #[test]
    fn encode_dquote_prefix_vectors() {
        // testSolrGENERIC: "D'Angelo" hits the GENERIC d' handling,
        // which encodes the remainder and the d-merged form and joins
        // them as "(...)-(...)".
        let angelo = "YngYlo|Yngilo|agilo|angYlo|angilo|aniilo|anilo|anxilo|anzilo|ogilo|ongYlo|ongilo|oniilo|onilo|onxilo|onzilo";
        let dangelo = "dYngYlo|dYngilo|dagilo|dangYlo|dangilo|daniilo|danilo|danxilo|danzilo|dogilo|dongYlo|dongilo|doniilo|donilo|donxilo|donzilo";
        let expected = format!("({angelo})-({dangelo})");
        let e = engine(true, DEFAULT_MAX_PHONEMES);
        assert_eq!(e.encode("D'Angelo").unwrap(), expected);
        // The d' early return happens before the concat logic, so
        // concat=false gives the same result.
        let e = engine(false, DEFAULT_MAX_PHONEMES);
        assert_eq!(e.encode("D'Angelo").unwrap(), expected);
    }

    #[test]
    fn encode_dquote_repeat_vector() {
        // BeiderMorseEncoderTest.testDQuoteRepeatLarge, shortened:
        // lastRepeat strips every repeated "d'", so the repeat count
        // does not affect the result.
        let e = engine(true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode("d'd'd'aaa").unwrap(),
            "(D|a|i|o)-(dD|da|di|do)"
        );
        assert_eq!(e.encode("d'aaa").unwrap(), "(D|a|i|o)-(dD|da|di|do)");
    }

    #[test]
    fn encode_generic_name_prefix_vector() {
        // "van helsing" hits the GENERIC prefix handling: the first
        // matching prefix in HashSet order wins ("van" here), and the
        // result joins the remainder and prefix-merged encodings as
        // "(encode(remainder))-(encode(prefix+remainder))".
        let e = engine(true, DEFAULT_MAX_PHONEMES);
        let expected = format!(
            "({})-({})",
            e.encode("helsing").unwrap(),
            e.encode("vanhelsing").unwrap()
        );
        assert_eq!(e.encode("van helsing").unwrap(), expected);
        // "de la"-style input: "de" precedes "de la" in the JDK
        // HashSet iteration order, so "de" wins (see the module docs).
        let expected = format!(
            "({})-({})",
            e.encode("la foo").unwrap(),
            e.encode("dela foo").unwrap()
        );
        assert_eq!(e.encode("de la foo").unwrap(), expected);
    }

    #[test]
    fn encode_max_phonemes_vectors() {
        // PhoneticEngineTest.data (GENERIC/APPROX/concat=true).
        let e = engine(true, 10);
        assert_eq!(
            e.encode("Renault").unwrap(),
            "rinD|rinDlt|rina|rinalt|rino|rinolt|rinu|rinult"
        );
        assert_eq!(
            e.encode("Judenburg").unwrap(),
            "iudnbYrk|iudnbirk|iudnburk|xudnbirk|xudnburk|zudnbirk|zudnburk"
        );
        // PhoneticEngineTest also asserts the same Judenburg output
        // with maxPhonemes = Integer.MAX_VALUE.
        let e = engine(true, usize::MAX);
        assert_eq!(
            e.encode("Judenburg").unwrap(),
            "iudnbYrk|iudnbirk|iudnburk|xudnbirk|xudnburk|zudnbirk|zudnburk"
        );
    }

    // encode with explicit language set vectors
    #[test]
    fn encode_explicit_language_set_vectors() {
        // testSolrGENERIC with languageSet=italian,greek,spanish: a
        // multi-language set selects the "any" rule maps, and the set
        // itself restricts the phoneme branches.
        let langs = LanguageSet::from_set(
            ["italian", "greek", "spanish"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
        );
        let expected = "angilo|anxilo|anzilo|ongilo|onxilo|onzilo";
        let e = engine(true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            expected
        );
        assert_eq!(e.encode_with_languages("1234", &langs).unwrap(), "");
        let e = engine(false, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            expected
        );
        // A singleton set selects that language's own rule maps;
        // "Mickiewicz" guesses polish (a singleton), so both paths
        // agree.
        let polish = LanguageSet::from_set(["polish".to_string()].into_iter().collect());
        let e = engine(true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Mickiewicz", &polish).unwrap(),
            e.encode("Mickiewicz").unwrap()
        );
    }

    #[test]
    fn encode_multiword_concat_modes() {
        // concat=true joins the words with a single space before
        // encoding; concat=false encodes each word separately and
        // joins the results with '-'.
        let e = engine(true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode("abram Bendzin").unwrap(),
            e.encode("abram bendzin").unwrap()
        );
        let e = engine(false, DEFAULT_MAX_PHONEMES);
        let expected = format!(
            "{}-{}",
            engine(true, DEFAULT_MAX_PHONEMES).encode("abram").unwrap(),
            engine(true, DEFAULT_MAX_PHONEMES).encode("Bendzin").unwrap()
        );
        assert_eq!(e.encode("abram Bendzin").unwrap(), expected);
    }

    #[test]
    fn encode_rejects_oversized_input() {
        let e = PhoneticEngine::new(
            NameType::Generic,
            RuleType::Approx,
            true,
            DEFAULT_MAX_PHONEMES,
            3,
        );
        assert_eq!(
            e.encode("aaaa"),
            Err(EncodeError::InputTooLong { max: 3 })
        );
        assert_eq!(
            e.encode_with_languages("aaaa", &LanguageSet::AnyLanguage),
            Err(EncodeError::InputTooLong { max: 3 })
        );
        // At the limit the input encodes normally ("aaa" is the
        // remainder in the d' repeat vector above).
        assert_eq!(e.encode("aaa").unwrap(), "D|a|i|o");
    }

    #[test]
    fn last_repeat_strips_repeated_prefixes() {
        let prefix = chars("d'");
        assert_eq!(last_repeat(&chars("d'd'aaa"), &prefix), 4);
        assert_eq!(last_repeat(&chars("aaa"), &prefix), 0);
        assert_eq!(last_repeat(&chars("d'aaa"), &prefix), 2);
        assert_eq!(last_repeat(&chars("d"), &prefix), 0);
    }

    // ----- other name types and the EXACT rule type -------------------
    // Vectors from commons-codec 1.23.0's PhoneticEngineTest (data and
    // invalidData) and PhoneticEngineRegressionTest (testSolrASHKENAZI,
    // testSolrGENERIC, testSolrSEPHARDIC, testCompatibilityWithOriginal-
    // Version). Note the regression test's first assert in each block
    // runs with the DEFAULT rule type (APPROX).

    // encode phonetic engine test vectors other types
    #[test]
    fn encode_phonetic_engine_test_vectors() {
        // PhoneticEngineTest.data
        let e = engine_for(NameType::Ashkenazi, RuleType::Approx, true, 10);
        assert_eq!(
            e.encode("Renault").unwrap(),
            "rYnDlt|rYnalt|rYnult|rinDlt|rinalt|rinolt|rinult"
        );
        let e = engine_for(NameType::Ashkenazi, RuleType::Approx, true, 1);
        assert_eq!(e.encode("Renault").unwrap(), "rinDlt");
        let e = engine_for(NameType::Sephardic, RuleType::Approx, true, 10);
        assert_eq!(e.encode("Renault").unwrap(), "rinDlt");
        let e = engine_for(NameType::Generic, RuleType::Exact, true, 10);
        assert_eq!(e.encode("SntJohn-Smith").unwrap(), "sntjonsmit");
        assert_eq!(
            e.encode("d'ortley").unwrap(),
            "(ortlaj|ortlej)-(dortlaj|dortlej)"
        );
        let e = engine_for(NameType::Generic, RuleType::Exact, false, 10);
        assert_eq!(
            e.encode("van helsing").unwrap(),
            "(elSink|elsink|helSink|helsink|helzink|xelsink)-(banhelsink|fanhelsink|fanhelzink|vanhelsink|vanhelzink|vanjelsink)"
        );
    }

    // encode phonetic engine test invalid data vectors
    #[test]
    fn encode_phonetic_engine_test_inv_data() {
        // PhoneticEngineTest.invalidData
        let e = engine_for(NameType::Ashkenazi, RuleType::Approx, false, 10);
        assert_eq!(e.encode("bar").unwrap(), "bar|bor|var|vor");
        let e = engine_for(NameType::Sephardic, RuleType::Approx, false, 10);
        assert_eq!(e.encode("al").unwrap(), "|al");
        assert_eq!(e.encode("'''").unwrap(), "");
        let e = engine_for(NameType::Sephardic, RuleType::Approx, false, usize::MAX);
        assert_eq!(e.encode("'''").unwrap(), "");
        let e = engine_for(NameType::Generic, RuleType::Exact, false, 10);
        assert_eq!(e.encode("da").unwrap(), "da|di");
    }

    #[test]
    fn encode_regression_vectors_ashkenazi() {
        // testCompatibilityWithOriginalVersion (ASHKENAZI/APPROX)
        let e = engine_for(NameType::Ashkenazi, RuleType::Approx, true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode("abram").unwrap(),
            "Ybram|Ybrom|abram|abrom|avram|avrom|imbram|imbrom|obram|obrom|ombram|ombrom|ovram|ovrom"
        );
        assert_eq!(
            e.encode("Halpern").unwrap(),
            "YlpYrn|Ylpirn|alpYrn|alpirn|olpYrn|olpirn|xalpirn|xolpirn"
        );
        // testSolrASHKENAZI
        let angelo_approx =
            "YngYlo|Yngilo|angYlo|angilo|anilo|anxilo|anzilo|ongYlo|ongilo|onilo|onxilo|onzilo";
        let e = engine_for(NameType::Ashkenazi, RuleType::Approx, true, DEFAULT_MAX_PHONEMES);
        assert_eq!(e.encode("Angelo").unwrap(), angelo_approx);
        assert_eq!(
            e.encode("D'Angelo").unwrap(),
            "dYngYlo|dYngilo|dangYlo|dangilo|danilo|danxilo|danzilo|dongYlo|dongilo|donilo|donxilo|donzilo"
        );
        assert_eq!(e.encode("1234").unwrap(), "");
        let e = engine_for(NameType::Ashkenazi, RuleType::Approx, false, DEFAULT_MAX_PHONEMES);
        assert_eq!(e.encode("Angelo").unwrap(), angelo_approx);
        assert_eq!(
            e.encode("D'Angelo").unwrap(),
            "dYngYlo|dYngilo|dangYlo|dangilo|danilo|danxilo|danzilo|dongYlo|dongilo|donilo|donxilo|donzilo"
        );
        // ASHKENAZI/EXACT
        let e = engine_for(NameType::Ashkenazi, RuleType::Exact, true, DEFAULT_MAX_PHONEMES);
        assert_eq!(e.encode("Angelo").unwrap(), "andZelo|angelo|anhelo|anxelo");
        assert_eq!(e.encode("D'Angelo").unwrap(), "dandZelo|dangelo|danhelo|danxelo");
        assert_eq!(e.encode("1234").unwrap(), "");
        let e = engine_for(NameType::Ashkenazi, RuleType::Exact, false, DEFAULT_MAX_PHONEMES);
        assert_eq!(e.encode("Angelo").unwrap(), "andZelo|angelo|anhelo|anxelo");
        assert_eq!(e.encode("D'Angelo").unwrap(), "dandZelo|dangelo|danhelo|danxelo");
        // explicit language sets (multi-language sets select the "any" maps)
        let langs = LanguageSet::from_set(
            ["italian", "greek", "spanish"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
        );
        let e = engine_for(NameType::Ashkenazi, RuleType::Approx, true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            "angilo|anxilo|ongilo|onxilo"
        );
        let e = engine_for(NameType::Ashkenazi, RuleType::Approx, false, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            "angilo|anxilo|ongilo|onxilo"
        );
        let e = engine_for(NameType::Ashkenazi, RuleType::Exact, true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            "angelo|anxelo"
        );
        assert_eq!(e.encode_with_languages("1234", &langs).unwrap(), "");
        let e = engine_for(NameType::Ashkenazi, RuleType::Exact, false, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            "angelo|anxelo"
        );
    }

    #[test]
    fn encode_regression_vectors_generic_exact() {
        // testSolrGENERIC with ruleType=EXACT
        let e = engine_for(NameType::Generic, RuleType::Exact, true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode("Angelo").unwrap(),
            "anZelo|andZelo|angelo|anhelo|anjelo|anxelo"
        );
        assert_eq!(
            e.encode("D'Angelo").unwrap(),
            "(anZelo|andZelo|angelo|anhelo|anjelo|anxelo)-(danZelo|dandZelo|dangelo|danhelo|danjelo|danxelo)"
        );
        assert_eq!(e.encode("1234").unwrap(), "");
        let e = engine_for(NameType::Generic, RuleType::Exact, false, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode("Angelo").unwrap(),
            "anZelo|andZelo|angelo|anhelo|anjelo|anxelo"
        );
        assert_eq!(
            e.encode("D'Angelo").unwrap(),
            "(anZelo|andZelo|angelo|anhelo|anjelo|anxelo)-(danZelo|dandZelo|dangelo|danhelo|danjelo|danxelo)"
        );
        let langs = LanguageSet::from_set(
            ["italian", "greek", "spanish"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
        );
        let e = engine_for(NameType::Generic, RuleType::Exact, true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            "andZelo|angelo|anxelo"
        );
        let e = engine_for(NameType::Generic, RuleType::Exact, false, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            "andZelo|angelo|anxelo"
        );
    }

    #[test]
    fn encode_regression_vectors_sephardic() {
        // testSolrSEPHARDIC; the SEPHARDIC word handling splits each
        // word on '\'' and keeps the last part, then removes the
        // Sephardic prefixes.
        let angelo_approx = "anhila|anhilu|anzila|anzilu|nhila|nhilu|nzila|nzilu";
        let e = engine_for(NameType::Sephardic, RuleType::Approx, true, DEFAULT_MAX_PHONEMES);
        assert_eq!(e.encode("Angelo").unwrap(), angelo_approx);
        // concat=true joins words2 ("angelo"), so D'Angelo == Angelo
        assert_eq!(e.encode("D'Angelo").unwrap(), angelo_approx);
        assert_eq!(e.encode("1234").unwrap(), "");
        let e = engine_for(NameType::Sephardic, RuleType::Approx, false, DEFAULT_MAX_PHONEMES);
        assert_eq!(e.encode("Angelo").unwrap(), angelo_approx);
        // concat=false with a single word uses the FIRST ORIGINAL word
        // ("d'angelo", apostrophe included) — reproduced bug-for-bug
        assert_eq!(
            e.encode("D'Angelo").unwrap(),
            "danhila|danhilu|danzila|danzilu|nhila|nhilu|nzila|nzilu"
        );
        // SEPHARDIC/EXACT
        let e = engine_for(NameType::Sephardic, RuleType::Exact, true, DEFAULT_MAX_PHONEMES);
        assert_eq!(e.encode("Angelo").unwrap(), "anZelo|andZelo|anxelo");
        assert_eq!(e.encode("D'Angelo").unwrap(), "anZelo|andZelo|anxelo");
        assert_eq!(e.encode("1234").unwrap(), "");
        let e = engine_for(NameType::Sephardic, RuleType::Exact, false, DEFAULT_MAX_PHONEMES);
        assert_eq!(e.encode("Angelo").unwrap(), "anZelo|andZelo|anxelo");
        assert_eq!(e.encode("D'Angelo").unwrap(), "danZelo|dandZelo|danxelo");
        let langs = LanguageSet::from_set(
            ["italian", "greek", "spanish"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
        );
        let e = engine_for(NameType::Sephardic, RuleType::Exact, true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            "andZelo|anxelo"
        );
        assert_eq!(e.encode_with_languages("1234", &langs).unwrap(), "");
        let e = engine_for(NameType::Sephardic, RuleType::Exact, false, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            "andZelo|anxelo"
        );
        let e = engine_for(NameType::Sephardic, RuleType::Approx, true, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            angelo_approx
        );
        let e = engine_for(NameType::Sephardic, RuleType::Approx, false, DEFAULT_MAX_PHONEMES);
        assert_eq!(
            e.encode_with_languages("Angelo", &langs).unwrap(),
            angelo_approx
        );
    }

    #[test]
    #[should_panic(expected = "rule_type must not be RuleType::Rules")]
    fn new_rejects_the_rules_rule_type() {
        // commons-codec throws IllegalArgumentException for
        // ruleType == RULES; this port asserts.
        let _ = PhoneticEngine::new(
            NameType::Generic,
            RuleType::Rules,
            true,
            DEFAULT_MAX_PHONEMES,
            DEFAULT_MAX_INPUT_LENGTH,
        );
    }

    // ----- the OpenRefine keyer mirror ---------------------------------------

    // beider morse encode mirrors openrefine keyer
    #[test]
    fn beider_morse_encode_mirrors_openrefine() {
        // OpenRefine's BeiderMorseKeyerTest.
        assert_eq!(beider_morse_encode("Alphonse"), "YlfYnzi");
        assert_eq!(beider_morse_encode("\u{00c9}l\u{00e9}onore"), "ilionor");
        assert_eq!(beider_morse_encode(""), "");
        // Only the first |-separated phoneme is kept.
        assert_eq!(beider_morse_encode("Angelo"), "YngYlo");
        assert_eq!(beider_morse_encode("abram"), "Ybram");
        // Over-long inputs fall back to the input unchanged
        // (documented deviation; see the module docs).
        let long = "a".repeat(DEFAULT_MAX_INPUT_LENGTH + 1);
        assert_eq!(beider_morse_encode(&long), long);
    }
}
