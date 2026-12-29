//! Offline biblical and classical citation ontology, parser, and normalizer.
//!
//! Uses only open standards and factual public book/structure conventions:
//! - OSIS / USFM 3-character biblical book codes (incl. deuterocanonical/LXX)
//! - CITE Architecture CTS URN syntax (`urn:cts:<ns>:<work>:<passage>`)
//! - Structural parsers for Qumran/DSS sigla, Stephanus/Bekker loci, and
//!   Roman-numeral book/chapter references
//!
//! Deliberately does NOT bundle proprietary abbreviation tables (e.g. SBL
//! Handbook of Style 2nd ed., OCD4, OLD, or TLG canon metadata). Callers who
//! hold a license or local house style may supply an optional custom alias map
//! (`&HashMap<String, String>`) at runtime.
//!
//! Zero external dependencies, zero `unsafe`, zero network calls, `wasm32`-clean.

use std::collections::HashMap;

/// Broad scholarly corpus classification for a parsed canonical citation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CiteTradition {
    HebrewBible,
    Deuterocanonical,
    NewTestament,
    DeadSeaScrolls,
    ClassicalGreek,
    ClassicalLatin,
    CtsUrn,
    Unknown,
}

impl CiteTradition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HebrewBible => "hebrew_bible",
            Self::Deuterocanonical => "deuterocanonical",
            Self::NewTestament => "new_testament",
            Self::DeadSeaScrolls => "dead_sea_scrolls",
            Self::ClassicalGreek => "classical_greek",
            Self::ClassicalLatin => "classical_latin",
            Self::CtsUrn => "cts_urn",
            Self::Unknown => "unknown",
        }
    }
}

/// Canonical book metadata keyed by open OSIS + USFM codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BibleBook {
    pub osis: &'static str,
    pub usfm: &'static str,
    pub name: &'static str,
    pub tradition: CiteTradition,
    pub single_chapter: bool,
    pub aliases: &'static [&'static str],
}

/// Factual canonical book table (66 Protestant + 15 common LXX/deuterocanonical).
/// Aliases are common public English/orthographic prefixes, NOT copied from
/// proprietary journal or handbook abbreviation lists.
pub const BIBLE_BOOKS: &[BibleBook] = &[
    // Hebrew Bible / Old Testament
    BibleBook { osis: "Gen", usfm: "GEN", name: "Genesis", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["genesis", "gen", "ge", "gn"] },
    BibleBook { osis: "Exod", usfm: "EXO", name: "Exodus", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["exodus", "exod", "exo", "ex"] },
    BibleBook { osis: "Lev", usfm: "LEV", name: "Leviticus", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["leviticus", "lev", "le", "lv"] },
    BibleBook { osis: "Num", usfm: "NUM", name: "Numbers", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["numbers", "num", "nu", "nm", "nb"] },
    BibleBook { osis: "Deut", usfm: "DEU", name: "Deuteronomy", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["deuteronomy", "deut", "deu", "de", "dt"] },
    BibleBook { osis: "Josh", usfm: "JOS", name: "Joshua", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["joshua", "josh", "jos", "jsh"] },
    BibleBook { osis: "Judg", usfm: "JDG", name: "Judges", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["judges", "judg", "jdg", "jg", "jdgs"] },
    BibleBook { osis: "Ruth", usfm: "RUT", name: "Ruth", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["ruth", "rut", "rth", "ru"] },
    BibleBook { osis: "1Sam", usfm: "1SA", name: "1 Samuel", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["1samuel", "1sam", "1sa", "1sm"] },
    BibleBook { osis: "2Sam", usfm: "2SA", name: "2 Samuel", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["2samuel", "2sam", "2sa", "2sm"] },
    BibleBook { osis: "1Kgs", usfm: "1KI", name: "1 Kings", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["1kings", "1kgs", "1ki", "1kg"] },
    BibleBook { osis: "2Kgs", usfm: "2KI", name: "2 Kings", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["2kings", "2kgs", "2ki", "2kg"] },
    BibleBook { osis: "1Chr", usfm: "1CH", name: "1 Chronicles", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["1chronicles", "1chr", "1ch", "1chron"] },
    BibleBook { osis: "2Chr", usfm: "2CH", name: "2 Chronicles", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["2chronicles", "2chr", "2ch", "2chron"] },
    BibleBook { osis: "Ezra", usfm: "EZR", name: "Ezra", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["ezra", "ezr"] },
    BibleBook { osis: "Neh", usfm: "NEH", name: "Nehemiah", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["nehemiah", "neh", "ne"] },
    BibleBook { osis: "Esth", usfm: "EST", name: "Esther", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["esther", "esth", "est", "es"] },
    BibleBook { osis: "Job", usfm: "JOB", name: "Job", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["job", "jb"] },
    BibleBook { osis: "Ps", usfm: "PSA", name: "Psalms", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["psalms", "psalm", "psa", "pss", "ps", "psm"] },
    BibleBook { osis: "Prov", usfm: "PRO", name: "Proverbs", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["proverbs", "prov", "pro", "prv", "pr"] },
    BibleBook { osis: "Eccl", usfm: "ECC", name: "Ecclesiastes", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["ecclesiastes", "eccl", "eccles", "ecc", "ec", "qoh", "qoheleth"] },
    BibleBook { osis: "Song", usfm: "SNG", name: "Song of Songs", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["songofsongs", "songofsolomon", "canticles", "song", "sng", "cant", "ss", "sos"] },
    BibleBook { osis: "Isa", usfm: "ISA", name: "Isaiah", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["isaiah", "isa", "is"] },
    BibleBook { osis: "Jer", usfm: "JER", name: "Jeremiah", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["jeremiah", "jer", "je", "jr"] },
    BibleBook { osis: "Lam", usfm: "LAM", name: "Lamentations", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["lamentations", "lam", "la"] },
    BibleBook { osis: "Ezek", usfm: "EZK", name: "Ezekiel", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["ezekiel", "ezek", "ezk", "eze"] },
    BibleBook { osis: "Dan", usfm: "DAN", name: "Daniel", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["daniel", "dan", "da", "dn"] },
    BibleBook { osis: "Hos", usfm: "HOS", name: "Hosea", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["hosea", "hos", "ho"] },
    BibleBook { osis: "Joel", usfm: "JOL", name: "Joel", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["joel", "jol", "jl"] },
    BibleBook { osis: "Amos", usfm: "AMO", name: "Amos", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["amos", "amo", "am"] },
    BibleBook { osis: "Obad", usfm: "OBA", name: "Obadiah", tradition: CiteTradition::HebrewBible, single_chapter: true, aliases: &["obadiah", "obad", "oba", "ob"] },
    BibleBook { osis: "Jonah", usfm: "JON", name: "Jonah", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["jonah", "jon", "jnh"] },
    BibleBook { osis: "Mic", usfm: "MIC", name: "Micah", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["micah", "mic", "mc"] },
    BibleBook { osis: "Nah", usfm: "NAM", name: "Nahum", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["nahum", "nah", "nam", "na"] },
    BibleBook { osis: "Hab", usfm: "HAB", name: "Habakkuk", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["habakkuk", "hab", "hb"] },
    BibleBook { osis: "Zeph", usfm: "ZEP", name: "Zephaniah", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["zephaniah", "zeph", "zep", "zp"] },
    BibleBook { osis: "Hag", usfm: "HAG", name: "Haggai", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["haggai", "hag", "hg"] },
    BibleBook { osis: "Zech", usfm: "ZEC", name: "Zechariah", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["zechariah", "zech", "zec", "zc"] },
    BibleBook { osis: "Mal", usfm: "MAL", name: "Malachi", tradition: CiteTradition::HebrewBible, single_chapter: false, aliases: &["malachi", "mal", "ml"] },
    // Deuterocanonical / LXX
    BibleBook { osis: "Tob", usfm: "TOB", name: "Tobit", tradition: CiteTradition::Deuterocanonical, single_chapter: false, aliases: &["tobit", "tob", "tb"] },
    BibleBook { osis: "Jdt", usfm: "JDT", name: "Judith", tradition: CiteTradition::Deuterocanonical, single_chapter: false, aliases: &["judith", "jdt", "jdth"] },
    BibleBook { osis: "Wis", usfm: "WIS", name: "Wisdom of Solomon", tradition: CiteTradition::Deuterocanonical, single_chapter: false, aliases: &["wisdomofsolomon", "wisdom", "wis", "ws"] },
    BibleBook { osis: "Sir", usfm: "SIR", name: "Sirach", tradition: CiteTradition::Deuterocanonical, single_chapter: false, aliases: &["sirach", "ecclesiasticus", "sir", "bensira"] },
    BibleBook { osis: "Bar", usfm: "BAR", name: "Baruch", tradition: CiteTradition::Deuterocanonical, single_chapter: false, aliases: &["baruch", "bar"] },
    BibleBook { osis: "EpJer", usfm: "LJE", name: "Letter of Jeremiah", tradition: CiteTradition::Deuterocanonical, single_chapter: true, aliases: &["letterofjeremiah", "epistleofjeremiah", "epjer", "lje"] },
    BibleBook { osis: "PrAzar", usfm: "S3Y", name: "Prayer of Azariah", tradition: CiteTradition::Deuterocanonical, single_chapter: true, aliases: &["prayerofazariah", "prazar", "s3y"] },
    BibleBook { osis: "Sus", usfm: "SUS", name: "Susanna", tradition: CiteTradition::Deuterocanonical, single_chapter: true, aliases: &["susanna", "sus"] },
    BibleBook { osis: "Bel", usfm: "BEL", name: "Bel and the Dragon", tradition: CiteTradition::Deuterocanonical, single_chapter: true, aliases: &["belandthedragon", "bel"] },
    BibleBook { osis: "1Macc", usfm: "1MA", name: "1 Maccabees", tradition: CiteTradition::Deuterocanonical, single_chapter: false, aliases: &["1maccabees", "1macc", "1ma", "1mac"] },
    BibleBook { osis: "2Macc", usfm: "2MA", name: "2 Maccabees", tradition: CiteTradition::Deuterocanonical, single_chapter: false, aliases: &["2maccabees", "2macc", "2ma", "2mac"] },
    BibleBook { osis: "3Macc", usfm: "3MA", name: "3 Maccabees", tradition: CiteTradition::Deuterocanonical, single_chapter: false, aliases: &["3maccabees", "3macc", "3ma", "3mac"] },
    BibleBook { osis: "4Macc", usfm: "4MA", name: "4 Maccabees", tradition: CiteTradition::Deuterocanonical, single_chapter: false, aliases: &["4maccabees", "4macc", "4ma", "4mac"] },
    BibleBook { osis: "1Esd", usfm: "1ES", name: "1 Esdras", tradition: CiteTradition::Deuterocanonical, single_chapter: false, aliases: &["1esdras", "1esd", "1es"] },
    BibleBook { osis: "PrMan", usfm: "MAN", name: "Prayer of Manasseh", tradition: CiteTradition::Deuterocanonical, single_chapter: true, aliases: &["prayerofmanasseh", "prman", "man"] },
    // New Testament
    BibleBook { osis: "Matt", usfm: "MAT", name: "Matthew", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["matthew", "matt", "mat", "mt"] },
    BibleBook { osis: "Mark", usfm: "MRK", name: "Mark", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["mark", "mrk", "mk", "mr"] },
    BibleBook { osis: "Luke", usfm: "LUK", name: "Luke", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["luke", "luk", "lk"] },
    BibleBook { osis: "John", usfm: "JHN", name: "John", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["john", "jhn", "jn"] },
    BibleBook { osis: "Acts", usfm: "ACT", name: "Acts", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["acts", "act", "ac"] },
    BibleBook { osis: "Rom", usfm: "ROM", name: "Romans", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["romans", "rom", "ro", "rm"] },
    BibleBook { osis: "1Cor", usfm: "1CO", name: "1 Corinthians", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["1corinthians", "1cor", "1co"] },
    BibleBook { osis: "2Cor", usfm: "2CO", name: "2 Corinthians", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["2corinthians", "2cor", "2co"] },
    BibleBook { osis: "Gal", usfm: "GAL", name: "Galatians", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["galatians", "gal", "ga"] },
    BibleBook { osis: "Eph", usfm: "EPH", name: "Ephesians", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["ephesians", "eph", "ep"] },
    BibleBook { osis: "Phil", usfm: "PHP", name: "Philippians", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["philippians", "phil", "php", "pp"] },
    BibleBook { osis: "Col", usfm: "COL", name: "Colossians", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["colossians", "col", "co"] },
    BibleBook { osis: "1Thess", usfm: "1TH", name: "1 Thessalonians", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["1thessalonians", "1thess", "1thes", "1th"] },
    BibleBook { osis: "2Thess", usfm: "2TH", name: "2 Thessalonians", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["2thessalonians", "2thess", "2thes", "2th"] },
    BibleBook { osis: "1Tim", usfm: "1TI", name: "1 Timothy", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["1timothy", "1tim", "1ti", "1tm"] },
    BibleBook { osis: "2Tim", usfm: "2TI", name: "2 Timothy", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["2timothy", "2tim", "2ti", "2tm"] },
    BibleBook { osis: "Titus", usfm: "TIT", name: "Titus", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["titus", "tit", "ti"] },
    BibleBook { osis: "Phlm", usfm: "PHM", name: "Philemon", tradition: CiteTradition::NewTestament, single_chapter: true, aliases: &["philemon", "phlm", "phm", "philem", "pm"] },
    BibleBook { osis: "Heb", usfm: "HEB", name: "Hebrews", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["hebrews", "heb", "he"] },
    BibleBook { osis: "Jas", usfm: "JAS", name: "James", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["james", "jas", "jm"] },
    BibleBook { osis: "1Pet", usfm: "1PE", name: "1 Peter", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["1peter", "1pet", "1pe", "1pt"] },
    BibleBook { osis: "2Pet", usfm: "2PE", name: "2 Peter", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["2peter", "2pet", "2pe", "2pt"] },
    BibleBook { osis: "1John", usfm: "1JN", name: "1 John", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["1john", "1jhn", "1jn"] },
    BibleBook { osis: "2John", usfm: "2JN", name: "2 John", tradition: CiteTradition::NewTestament, single_chapter: true, aliases: &["2john", "2jhn", "2jn"] },
    BibleBook { osis: "3John", usfm: "3JN", name: "3 John", tradition: CiteTradition::NewTestament, single_chapter: true, aliases: &["3john", "3jhn", "3jn"] },
    BibleBook { osis: "Jude", usfm: "JUD", name: "Jude", tradition: CiteTradition::NewTestament, single_chapter: true, aliases: &["jude", "jud", "jd"] },
    BibleBook { osis: "Rev", usfm: "REV", name: "Revelation", tradition: CiteTradition::NewTestament, single_chapter: false, aliases: &["revelation", "apocalypse", "rev", "re", "rv", "apoc"] },
];

/// Parsed CITE Architecture CTS URN (`urn:cts:<namespace>:<work>[:<passage>[@<subref>]]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CtsUrn {
    pub namespace: String,
    pub work: String,
    pub text_group: String,
    pub work_id: Option<String>,
    pub version: Option<String>,
    pub passage: Option<String>,
    pub subref: Option<String>,
}

impl CtsUrn {
    /// Canonical lowercase-prefix CTS URN string.
    pub fn to_canonical(&self) -> String {
        let mut s = format!("urn:cts:{}:{}", self.namespace, self.work);
        if let Some(p) = &self.passage {
            s.push(':');
            s.push_str(p);
            if let Some(sr) = &self.subref {
                s.push('@');
                s.push_str(sr);
            }
        }
        s
    }
}

/// Parses and validates a CTS URN (open CITE specification).
pub fn parse_cts_urn(raw: &str) -> Option<CtsUrn> {
    let trimmed = raw.trim();
    let rest = if trimmed
        .as_bytes()
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"urn:cts:"))
    {
        &trimmed[8..]
    } else {
        return None;
    };
    let mut parts = rest.split(':');
    let namespace = parts.next()?.trim();
    let work = parts.next()?.trim();
    let passage_part = parts.next();
    if parts.next().is_some() || namespace.is_empty() || work.is_empty() {
        return None;
    }
    // Reject whitespace or control characters inside identifiers.
    if namespace.bytes().any(|b| b <= b' ') || work.bytes().any(|b| b <= b' ') {
        return None;
    }
    let mut w_segs = work.split('.');
    let text_group = w_segs.next()?.to_string();
    let work_id = w_segs.next().filter(|s| !s.is_empty()).map(str::to_string);
    let version = w_segs.next().filter(|s| !s.is_empty()).map(str::to_string);
    if w_segs.next().is_some() || text_group.is_empty() {
        return None;
    }
    let (passage, subref) = match passage_part.map(str::trim).filter(|s| !s.is_empty()) {
        None => (None, None),
        Some(p) => {
            if p.bytes().any(|b| b <= b' ') {
                return None;
            }
            match p.split_once('@') {
                Some((loc, sr)) if !loc.is_empty() && !sr.is_empty() => {
                    (Some(norm_dash_ascii(loc)), Some(sr.to_string()))
                }
                Some(_) => return None,
                None => (Some(norm_dash_ascii(p)), None),
            }
        }
    };
    Some(CtsUrn {
        namespace: namespace.to_string(),
        work: work.to_string(),
        text_group,
        work_id,
        version,
        passage,
        subref,
    })
}

/// Normalizes a CTS URN string (lowercases `urn:cts:` prefix and range dashes).
pub fn normalize_cts_urn(raw: &str) -> Option<String> {
    parse_cts_urn(raw).map(|u| u.to_canonical())
}

/// Normalized biblical citation (OSIS + USFM + human display).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BibleCite {
    pub book: &'static BibleBook,
    pub chapter: Option<u16>,
    pub verse_start: Option<u16>,
    pub chapter_end: Option<u16>,
    pub verse_end: Option<u16>,
    pub versification: Option<String>,
    pub osis: String,
    pub usfm: String,
    pub display: String,
}

/// Normalized classical/Qumran/general ancient-text citation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonicalCite {
    pub tradition: CiteTradition,
    pub work_key: String,
    pub locus: String,
    pub osis: Option<String>,
    pub usfm: Option<String>,
    pub cts_urn: Option<String>,
    pub canonical: String,
}

/// Converts a Roman numeral token (`I`..`MMMCMXCIX`) to `u32`.
pub fn parse_roman_numeral(s: &str) -> Option<u32> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let val_of = |b: u8| -> Option<u32> {
        match b.to_ascii_uppercase() {
            b'I' => Some(1),
            b'V' => Some(5),
            b'X' => Some(10),
            b'L' => Some(50),
            b'C' => Some(100),
            b'D' => Some(500),
            b'M' => Some(1000),
            _ => None,
        }
    };
    let bytes = t.as_bytes();
    let mut total = 0u32;
    let mut i = 0usize;
    while i < bytes.len() {
        let cur = val_of(bytes[i])?;
        if i + 1 < bytes.len() {
            let next = val_of(bytes[i + 1])?;
            if cur < next {
                if !matches!((cur, next), (1, 5 | 10) | (10, 50 | 100) | (100, 500 | 1000)) {
                    return None;
                }
                total = total.checked_add(next - cur)?;
                i += 2;
                continue;
            }
        }
        total = total.checked_add(cur)?;
        i += 1;
    }
    if total == 0 || total > 3999 {
        return None;
    }
    Some(total)
}

fn norm_dash_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\u{2010}'..='\u{2015}' | '\u{2212}' => out.push('-'),
            _ => out.push(ch),
        }
    }
    out
}

fn norm_book_key(raw: &str) -> String {
    let mut s = norm_dash_ascii(raw.trim()).to_ascii_lowercase();
    s = s.replace('.', " ");
    let mut parts: Vec<&str> = s.split_whitespace().collect();
    if let Some(first) = parts.first_mut() {
        *first = match *first {
            "i" | "1st" | "first" => "1",
            "ii" | "2nd" | "second" => "2",
            "iii" | "3rd" | "third" => "3",
            "iv" | "4th" | "fourth" => "4",
            other => other,
        };
    }
    let mut compact = String::new();
    for p in parts {
        for ch in p.chars() {
            if ch.is_ascii_alphanumeric() {
                compact.push(ch);
            }
        }
    }
    compact
}

/// Looks up a [`BibleBook`] by OSIS, USFM, full name, alias, or optional
/// user-supplied custom abbreviation table (e.g. a locally licensed style list).
pub fn lookup_bible_book(
    raw: &str,
    custom_aliases: Option<&HashMap<String, String>>,
) -> Option<&'static BibleBook> {
    let key = norm_book_key(raw);
    if key.is_empty() {
        return None;
    }
    if let Some(map) = custom_aliases {
        if let Some(target) = map.get(&key).or_else(|| map.get(raw.trim())) {
            let tkey = norm_book_key(target);
            if let Some(b) = BIBLE_BOOKS.iter().find(|b| {
                b.osis.eq_ignore_ascii_case(&tkey)
                    || b.usfm.eq_ignore_ascii_case(&tkey)
                    || norm_book_key(b.name) == tkey
            }) {
                return Some(b);
            }
        }
    }
    BIBLE_BOOKS.iter().find(|b| {
        b.osis.eq_ignore_ascii_case(&key)
            || b.usfm.eq_ignore_ascii_case(&key)
            || b.aliases.iter().any(|a| a.eq_ignore_ascii_case(&key))
    })
}

fn split_book_and_ref(raw: &str) -> Option<(&str, &str)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Find first digit that starts the chapter/verse reference (skipping leading "1 "/"II ").
    let mut seen_alpha = false;
    for (idx, ch) in s.char_indices() {
        if ch.is_ascii_alphabetic() {
            seen_alpha = true;
        } else if seen_alpha && ch.is_ascii_digit() {
            let book = s[..idx].trim().trim_end_matches(&['.', ',', ' '][..]);
            let rest = s[idx..].trim();
            return Some((book, rest));
        }
    }
    None
}

fn parse_u16_prefix(s: &str) -> Option<(u16, &str)> {
    let end = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if end == 0 {
        return None;
    }
    let n: u16 = s[..end].parse().ok()?;
    Some((n, &s[end..]))
}

/// Parses a biblical citation (e.g. `"1 Cor. 13:4–7"`, `"I Cor 13.4-7"`,
/// `"Jude 5"`, `"Ps 23:1–6 [LXX]"`) into OSIS, USFM, and display forms.
pub fn parse_bible_cite(
    raw: &str,
    custom_aliases: Option<&HashMap<String, String>>,
) -> Option<BibleCite> {
    let cleaned = norm_dash_ascii(raw.trim());
    let (body, versification) = if let Some((b, tag)) = cleaned.split_once('[') {
        let v = tag.trim_end_matches(']').trim();
        (b.trim(), (!v.is_empty()).then(|| v.to_string()))
    } else {
        (cleaned.as_str(), None)
    };
    let (book_raw, ref_raw) = split_book_and_ref(body)?;
    let book = lookup_bible_book(book_raw, custom_aliases)?;
    let (n1, rest) = parse_u16_prefix(ref_raw)?;
    let rest = rest.trim();

    let (chapter, verse_start, chapter_end, verse_end) = if book.single_chapter && !rest.starts_with(':') && !rest.starts_with('.') {
        if let Some(after_dash) = rest.strip_prefix('-') {
            let (v2, _) = parse_u16_prefix(after_dash.trim())?;
            (Some(1), Some(n1), Some(1), Some(v2))
        } else {
            (Some(1), Some(n1), None, None)
        }
    } else if let Some(after_sep) = rest.strip_prefix(':').or_else(|| rest.strip_prefix('.')) {
        let (v1, rest2) = parse_u16_prefix(after_sep.trim())?;
        let rest2 = rest2.trim();
        if let Some(after_dash) = rest2.strip_prefix('-') {
            let (a, rest3) = parse_u16_prefix(after_dash.trim())?;
            let rest3 = rest3.trim();
            if let Some(after_sep2) = rest3.strip_prefix(':').or_else(|| rest3.strip_prefix('.')) {
                let (v2, _) = parse_u16_prefix(after_sep2.trim())?;
                (Some(n1), Some(v1), Some(a), Some(v2))
            } else {
                (Some(n1), Some(v1), Some(n1), Some(a))
            }
        } else {
            (Some(n1), Some(v1), None, None)
        }
    } else if let Some(after_dash) = rest.strip_prefix('-') {
        let (c2, _) = parse_u16_prefix(after_dash.trim())?;
        (Some(n1), None, Some(c2), None)
    } else {
        (Some(n1), None, None, None)
    };

    let (osis, usfm, display) = match (chapter, verse_start, chapter_end, verse_end) {
        (Some(c1), Some(v1), Some(c2), Some(v2)) if c1 == c2 => (
            format!("{}.{}.{}-{}.{}.{}", book.osis, c1, v1, book.osis, c2, v2),
            format!("{} {c1}:{v1}-{v2}", book.usfm),
            format!("{} {c1}:{v1}-{v2}", book.name),
        ),
        (Some(c1), Some(v1), Some(c2), Some(v2)) => (
            format!("{}.{}.{}-{}.{}.{}", book.osis, c1, v1, book.osis, c2, v2),
            format!("{} {c1}:{v1}-{c2}:{v2}", book.usfm),
            format!("{} {c1}:{v1}-{c2}:{v2}", book.name),
        ),
        (Some(c1), Some(v1), None, None) => (
            format!("{}.{}.{}", book.osis, c1, v1),
            format!("{} {c1}:{v1}", book.usfm),
            format!("{} {c1}:{v1}", book.name),
        ),
        (Some(c1), None, Some(c2), None) => (
            format!("{}.{}-{}.{}", book.osis, c1, book.osis, c2),
            format!("{} {c1}-{c2}", book.usfm),
            format!("{} {c1}-{c2}", book.name),
        ),
        (Some(c1), None, None, None) => (
            format!("{}.{}", book.osis, c1),
            format!("{} {c1}", book.usfm),
            format!("{} {c1}", book.name),
        ),
        _ => return None,
    };

    Some(BibleCite {
        book,
        chapter,
        verse_start,
        chapter_end,
        verse_end,
        versification,
        osis,
        usfm,
        display,
    })
}

/// Validates and normalizes Qumran / Dead Sea Scrolls sigla (e.g. `1QS V, 1–3`,
/// `4Q521 f2ii:12`, `11QT 19:14`).
pub fn parse_dss_siglum(raw: &str) -> Option<CanonicalCite> {
    let cleaned = norm_dash_ascii(raw.trim());
    let mut parts = cleaned.split_whitespace();
    let siglum = parts.next()?;
    let b = siglum.as_bytes();
    let cave_end = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if cave_end == 0 || cave_end > 2 {
        return None;
    }
    let cave: u8 = siglum[..cave_end].parse().ok()?;
    if cave == 0 || cave > 12 || b.get(cave_end) != Some(&b'Q') {
        return None;
    }
    let ms = &siglum[cave_end + 1..];
    if ms.is_empty() || !ms.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'^') {
        return None;
    }
    let raw_locus = parts.collect::<Vec<_>>().join(" ");
    let locus = raw_locus.replace(", ", ":").replace(',', ":");
    let canonical = if locus.is_empty() {
        siglum.to_string()
    } else {
        format!("{siglum} {locus}")
    };
    Some(CanonicalCite {
        tradition: CiteTradition::DeadSeaScrolls,
        work_key: siglum.to_string(),
        locus,
        osis: None,
        usfm: None,
        cts_urn: None,
        canonical,
    })
}

/// Normalizes a classical locus token: converts standalone Roman-numeral book
/// numbers (`"I, 1"` → `"1.1"`), collapses `, `/`.` delimiters to `.`, and
/// preserves Stephanus (`514a`) / Bekker (`1094a1`) suffixes.
pub fn normalize_classical_locus(raw: &str) -> String {
    let cleaned = norm_dash_ascii(raw.trim());
    let mut out = Vec::new();
    for seg in cleaned.split(['.', ',', ':', ';', ' ']) {
        let t = seg.trim();
        if t.is_empty() {
            continue;
        }
        if let Some((a, b)) = t.split_once('-') {
            let na = parse_roman_numeral(a).map_or_else(|| a.to_string(), |n| n.to_string());
            let nb = parse_roman_numeral(b).map_or_else(|| b.to_string(), |n| n.to_string());
            out.push(format!("{na}-{nb}"));
        } else if let Some(n) = parse_roman_numeral(t) {
            out.push(n.to_string());
        } else {
            out.push(t.to_string());
        }
    }
    out.join(".")
}

/// Classifies and normalizes any biblical, Qumran/DSS, CTS URN, or classical
/// author/work citation string into a unified [`CanonicalCite`].
pub fn normalize_canonical_cite(
    raw: &str,
    custom_aliases: Option<&HashMap<String, String>>,
) -> Option<CanonicalCite> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(urn) = parse_cts_urn(s) {
        let canonical = urn.to_canonical();
        return Some(CanonicalCite {
            tradition: CiteTradition::CtsUrn,
            work_key: urn.work,
            locus: urn.passage.unwrap_or_default(),
            osis: None,
            usfm: None,
            cts_urn: Some(canonical.clone()),
            canonical,
        });
    }
    if let Some(bib) = parse_bible_cite(s, custom_aliases) {
        return Some(CanonicalCite {
            tradition: bib.book.tradition,
            work_key: bib.book.osis.to_string(),
            locus: bib.display.split_once(' ').map_or("", |(_, r)| r).to_string(),
            osis: Some(bib.osis),
            usfm: Some(bib.usfm),
            cts_urn: None,
            canonical: bib.display,
        });
    }
    if let Some(dss) = parse_dss_siglum(s) {
        return Some(dss);
    }
    // Generic classical "<Author/Work> <locus>" structural normalization.
    let (work_raw, locus_raw) = split_book_and_ref(s)?;
    let locus = normalize_classical_locus(locus_raw);
    if work_raw.is_empty() || locus.is_empty() {
        return None;
    }
    let work_key = work_raw
        .replace(['.', ','], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let canonical = format!("{work_key} {locus}");
    let tradition = if locus.chars().any(|c| matches!(c, 'a'..='e'))
        && (work_key.to_ascii_lowercase().contains("plato")
            || work_key.to_ascii_lowercase().contains("arist"))
    {
        CiteTradition::ClassicalGreek
    } else {
        CiteTradition::Unknown
    };
    Some(CanonicalCite {
        tradition,
        work_key,
        locus,
        osis: None,
        usfm: None,
        cts_urn: None,
        canonical,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Parses biblical refs with Roman prefix, en-dash, and versification tag.
    #[test]
    fn bible_parse_osis_usfm() {
        let c = parse_bible_cite("I Cor. 13:4–7", None).unwrap();
        assert_eq!(c.osis, "1Cor.13.4-1Cor.13.7");
        assert_eq!(c.usfm, "1CO 13:4-7");
        assert_eq!(c.display, "1 Corinthians 13:4-7");

        let ps = parse_bible_cite("Ps 23:1-6 [LXX]", None).unwrap();
        assert_eq!(ps.osis, "Ps.23.1-Ps.23.6");
        assert_eq!(ps.versification.as_deref(), Some("LXX"));

        let jude = parse_bible_cite("Jude 5", None).unwrap();
        assert_eq!(jude.osis, "Jude.1.5");
        assert_eq!(jude.usfm, "JUD 1:5");
    }

    // Validates user-supplied custom abbreviation override maps.
    #[test]
    fn custom_alias_override() {
        let mut map = HashMap::new();
        map.insert("qoh".to_string(), "Eccl".to_string());
        map.insert("mt".to_string(), "Matt".to_string());
        let c = parse_bible_cite("Qoh. 1:2", Some(&map)).unwrap();
        assert_eq!(c.book.osis, "Eccl");
        assert_eq!(c.osis, "Eccl.1.2");
    }

    // Parses and canonicalizes CTS URNs including passage and subref.
    #[test]
    fn cts_urn_parse_norm() {
        let raw = "URN:CTS:greekLit:tlg0012.tlg001.perseus-grc2:1.1–1.5@μῆνιν";
        let u = parse_cts_urn(raw).unwrap();
        assert_eq!(u.namespace, "greekLit");
        assert_eq!(u.text_group, "tlg0012");
        assert_eq!(u.work_id.as_deref(), Some("tlg001"));
        assert_eq!(u.version.as_deref(), Some("perseus-grc2"));
        assert_eq!(u.passage.as_deref(), Some("1.1-1.5"));
        assert_eq!(u.subref.as_deref(), Some("μῆνιν"));
        assert_eq!(
            u.to_canonical(),
            "urn:cts:greekLit:tlg0012.tlg001.perseus-grc2:1.1-1.5@μῆνιν"
        );
        assert!(parse_cts_urn("urn:bad:foo:bar").is_none());
        assert!(parse_cts_urn("urn:cts:greekLit:bad work:1.1").is_none());
    }

    // Handles Qumran/DSS sigla and classical Roman/Stephanus/Bekker loci.
    #[test]
    fn dss_and_classical_norm() {
        let dss = normalize_canonical_cite("4Q521 f2ii:12", None).unwrap();
        assert_eq!(dss.tradition, CiteTradition::DeadSeaScrolls);
        assert_eq!(dss.canonical, "4Q521 f2ii:12");

        let qumran = normalize_canonical_cite("1QS V, 1–3", None).unwrap();
        assert_eq!(qumran.canonical, "1QS V:1-3");

        assert_eq!(normalize_classical_locus("I, 1–7"), "1.1-7");
        let plato = normalize_canonical_cite("Plato, Resp. 514a", None).unwrap();
        assert_eq!(plato.tradition, CiteTradition::ClassicalGreek);
        assert_eq!(plato.canonical, "Plato Resp 514a");

        assert_eq!(parse_roman_numeral("IV"), Some(4));
        assert_eq!(parse_roman_numeral("IX"), Some(9));
        assert_eq!(parse_roman_numeral("XIV"), Some(14));
        assert_eq!(parse_roman_numeral("CMXCIV"), Some(994));
        assert_eq!(parse_roman_numeral("IC"), None);
    }
}
