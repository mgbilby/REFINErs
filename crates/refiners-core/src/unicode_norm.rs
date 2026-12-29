//! Unicode normalization detection and column transforms (NFC, NFD, NFKC, NFKD).
//!
//! Multilingual and humanities datasets often mix precomposed (NFC, e.g.
//! `U+00E9` `é`), decomposed (NFD, e.g. `e` + `U+0301`), compatibility forms
//! (NFKC/NFKD, e.g. ligature `ﬁ`, fullwidth `Ａ`, superscript `²`), and
//! internally mixed strings within the same column. That breaks grouping,
//! deduplication, sorting, joins, and string comparisons even when cells look
//! visually identical.
//!
//! Built directly on the existing `unicode-normalization` 0.1 dependency:
//! pure Rust, zero `unsafe`, zero new dependencies, and `wasm32`-clean.

use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;
use unicode_normalization::{
    is_nfc, is_nfc_stream_safe, is_nfd, is_nfd_stream_safe, is_nfkc, is_nfkd, UnicodeNormalization,
};

/// Unicode normalization form (canonical and compatibility subtypes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NormForm {
    /// Canonical Decomposition, followed by Canonical Composition.
    Nfc,
    /// Canonical Decomposition.
    Nfd,
    /// Compatibility Decomposition, followed by Canonical Composition.
    Nfkc,
    /// Compatibility Decomposition.
    Nfkd,
}

impl NormForm {
    /// All four Unicode normalization forms.
    pub const ALL: [NormForm; 4] = [
        NormForm::Nfc,
        NormForm::Nfd,
        NormForm::Nfkc,
        NormForm::Nfkd,
    ];

    /// Parses a case-insensitive form name (`"nfc"`, `"nfd"`, `"nfkc"`, `"nfkd"`).
    pub fn parse(raw: &str) -> Result<Self, RefineError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "nfc" => Ok(NormForm::Nfc),
            "nfd" => Ok(NormForm::Nfd),
            "nfkc" => Ok(NormForm::Nfkc),
            "nfkd" => Ok(NormForm::Nfkd),
            other => Err(RefineError::Expression(format!(
                "unknown Unicode normalization form {other:?} (expected nfc, nfd, nfkc, or nfkd)"
            ))),
        }
    }

    /// Lowercase identifier string (`"nfc"`, `"nfd"`, `"nfkc"`, `"nfkd"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            NormForm::Nfc => "nfc",
            NormForm::Nfd => "nfd",
            NormForm::Nfkc => "nfkc",
            NormForm::Nfkd => "nfkd",
        }
    }

    /// Uppercase display label (`"NFC"`, `"NFD"`, `"NFKC"`, `"NFKD"`).
    pub const fn label(self) -> &'static str {
        match self {
            NormForm::Nfc => "NFC",
            NormForm::Nfd => "NFD",
            NormForm::Nfkc => "NFKC",
            NormForm::Nfkd => "NFKD",
        }
    }

    /// Applies this normalization form to `s` and returns the normalized string.
    pub fn apply(self, s: &str) -> String {
        if s.is_ascii() {
            return s.to_string();
        }
        match self {
            NormForm::Nfc => s.nfc().collect(),
            NormForm::Nfd => s.nfd().collect(),
            NormForm::Nfkc => s.nfkc().collect(),
            NormForm::Nfkd => s.nfkd().collect(),
        }
    }

    /// Returns `true` when `s` is already normalized in this form.
    pub fn is_normalized(self, s: &str) -> bool {
        if s.is_ascii() {
            return true;
        }
        match self {
            NormForm::Nfc => is_nfc(s),
            NormForm::Nfd => is_nfd(s),
            NormForm::Nfkc => is_nfkc(s),
            NormForm::Nfkd => is_nfkd(s),
        }
    }
}

/// Column-level normalization homogeneity classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NormStatus {
    /// No non-blank string cells in the column.
    Empty,
    /// All non-blank string cells are pure ASCII (trivially valid in all forms).
    AsciiOnly,
    /// Every non-ASCII string cell conforms to a single normalization form.
    Single(NormForm),
    /// Non-ASCII cells span multiple forms or contain unnormalized/mixed strings.
    Mixed,
}

impl NormStatus {
    /// Whether the column mixes normalization forms or contains unnormalized text.
    pub const fn is_mixed(self) -> bool {
        matches!(self, NormStatus::Mixed)
    }
}

/// Per-column Unicode normalization profile across canonical and compatibility forms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColNormProfile {
    /// Column name.
    pub name: String,
    /// Column index.
    pub index: usize,
    /// Total rows inspected.
    pub total_rows: usize,
    /// Blank / null / empty-string cells skipped.
    pub blank_cnt: usize,
    /// Non-string (number, boolean, date, error) cells skipped.
    pub non_str_cnt: usize,
    /// Pure-ASCII non-blank string cells (valid in all four forms).
    pub ascii_cnt: usize,
    /// Non-ASCII string cells containing at least one code point >= U+0080.
    pub non_ascii_cnt: usize,
    /// Non-ASCII cells valid in NFC only (not NFD).
    pub nfc_only_cnt: usize,
    /// Non-ASCII cells valid in NFD only (not NFC).
    pub nfd_only_cnt: usize,
    /// Non-ASCII cells valid in both NFC and NFD (no combining/composable diffs).
    pub canon_both_cnt: usize,
    /// Non-ASCII cells valid in neither NFC nor NFD (mixed within the same cell).
    pub canon_neither_cnt: usize,
    /// Non-ASCII cells valid in NFKC only (not NFKD).
    pub nfkc_only_cnt: usize,
    /// Non-ASCII cells valid in NFKD only (not NFKC).
    pub nfkd_only_cnt: usize,
    /// Non-ASCII cells valid in both NFKC and NFKD.
    pub compat_both_cnt: usize,
    /// Non-ASCII cells valid in neither NFKC nor NFKD.
    pub compat_neither_cnt: usize,
    /// Non-ASCII cells that change under compatibility folding (NFKC != NFC).
    pub compat_diff_cnt: usize,
    /// Non-ASCII cells failing Unicode Stream-Safe NFC (UAX #15 §12).
    pub non_stream_safe_nfc_cnt: usize,
    /// Non-ASCII cells failing Unicode Stream-Safe NFD (UAX #15 §12).
    pub non_stream_safe_nfd_cnt: usize,
    /// Canonical classification (`NFC` vs `NFD` vs `Mixed`).
    pub canon_status: NormStatus,
    /// Compatibility classification (`NFKC` vs `NFKD` vs `Mixed`).
    pub compat_status: NormStatus,
}

impl ColNormProfile {
    /// Returns `true` when either canonical or compatibility forms are mixed.
    pub fn has_mixed(&self) -> bool {
        self.canon_status.is_mixed() || self.compat_status.is_mixed()
    }

    /// Returns a concise human-readable badge describing the column's form.
    pub fn badge(&self) -> String {
        match self.canon_status {
            NormStatus::Empty => "Empty".to_string(),
            NormStatus::AsciiOnly => "ASCII".to_string(),
            NormStatus::Single(form) => {
                if self.compat_diff_cnt > 0 {
                    format!("{} (compat)", form.label())
                } else {
                    match self.compat_status {
                        NormStatus::Single(NormForm::Nfkc) if form == NormForm::Nfc => {
                            if self.nfc_only_cnt > 0 {
                                "NFC/NFKC".to_string()
                            } else {
                                "NFC (both)".to_string()
                            }
                        }
                        NormStatus::Single(NormForm::Nfkd) if form == NormForm::Nfd => {
                            "NFD/NFKD".to_string()
                        }
                        _ => form.label().to_string(),
                    }
                }
            }
            NormStatus::Mixed => {
                if self.canon_neither_cnt > 0 && self.nfc_only_cnt == 0 && self.nfd_only_cnt == 0 {
                    "Mixed (cell-level)".to_string()
                } else if self.nfc_only_cnt > 0 && self.nfd_only_cnt > 0 {
                    if self.canon_neither_cnt > 0 {
                        "Mixed (NFC/NFD/unnorm)".to_string()
                    } else {
                        "Mixed (NFC/NFD)".to_string()
                    }
                } else {
                    "Mixed (NFC/unnorm)".to_string()
                }
            }
        }
    }

    /// Returns a detailed count breakdown suitable for tooltips or API summaries.
    pub fn detail(&self) -> String {
        if self.non_ascii_cnt == 0 {
            return match self.canon_status {
                NormStatus::Empty => "No non-blank string cells".to_string(),
                _ => format!("{} pure-ASCII string cell(s)", self.ascii_cnt),
            };
        }
        let mut parts = vec![
            format!("non-ASCII: {}", self.non_ascii_cnt),
            format!("NFC-only: {}", self.nfc_only_cnt),
            format!("NFD-only: {}", self.nfd_only_cnt),
        ];
        if self.canon_both_cnt > 0 {
            parts.push(format!("both: {}", self.canon_both_cnt));
        }
        if self.canon_neither_cnt > 0 {
            parts.push(format!("neither: {}", self.canon_neither_cnt));
        }
        if self.compat_diff_cnt > 0 {
            parts.push(format!("compat-diff: {}", self.compat_diff_cnt));
        }
        if self.non_stream_safe_nfc_cnt > 0 || self.non_stream_safe_nfd_cnt > 0 {
            parts.push(format!(
                "non-stream-safe: {}/{}",
                self.non_stream_safe_nfc_cnt, self.non_stream_safe_nfd_cnt
            ));
        }
        if self.ascii_cnt > 0 {
            parts.push(format!("ASCII: {}", self.ascii_cnt));
        }
        parts.join(", ")
    }
}

fn classify_pair(
    only_a: usize,
    only_b: usize,
    both: usize,
    neither: usize,
    form_a: NormForm,
    form_b: NormForm,
    ascii_cnt: usize,
) -> NormStatus {
    let non_ascii = only_a + only_b + both + neither;
    if non_ascii == 0 {
        return if ascii_cnt > 0 {
            NormStatus::AsciiOnly
        } else {
            NormStatus::Empty
        };
    }
    if neither > 0 || (only_a > 0 && only_b > 0) {
        NormStatus::Mixed
    } else if only_a > 0 {
        NormStatus::Single(form_a)
    } else if only_b > 0 {
        NormStatus::Single(form_b)
    } else {
        // Every non-ASCII cell is already invariant under both forms (e.g. CJK ideographs, emoji).
        NormStatus::Single(form_a)
    }
}

/// Profiles Unicode normalization forms (NFC, NFD, NFKC, NFKD, and stream-safe
/// status) for a single column in `grid`.
pub fn profile_col_unicode(grid: &Grid, col: usize) -> Result<ColNormProfile, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    let name = grid.column_model().name(col)?.to_string();
    let mut prof = ColNormProfile {
        name,
        index: col,
        total_rows: grid.len(),
        blank_cnt: 0,
        non_str_cnt: 0,
        ascii_cnt: 0,
        non_ascii_cnt: 0,
        nfc_only_cnt: 0,
        nfd_only_cnt: 0,
        canon_both_cnt: 0,
        canon_neither_cnt: 0,
        nfkc_only_cnt: 0,
        nfkd_only_cnt: 0,
        compat_both_cnt: 0,
        compat_neither_cnt: 0,
        compat_diff_cnt: 0,
        non_stream_safe_nfc_cnt: 0,
        non_stream_safe_nfd_cnt: 0,
        canon_status: NormStatus::Empty,
        compat_status: NormStatus::Empty,
    };

    for row in grid.rows() {
        let Some(cell) = row.get(col) else {
            prof.blank_cnt += 1;
            continue;
        };
        match cell.value() {
            CellValue::Null => prof.blank_cnt += 1,
            CellValue::String(s) if s.is_empty() => prof.blank_cnt += 1,
            CellValue::String(s) if s.is_ascii() => prof.ascii_cnt += 1,
            CellValue::String(s) => {
                prof.non_ascii_cnt += 1;
                let nfc = is_nfc(s);
                let nfd = is_nfd(s);
                match (nfc, nfd) {
                    (true, false) => prof.nfc_only_cnt += 1,
                    (false, true) => prof.nfd_only_cnt += 1,
                    (true, true) => prof.canon_both_cnt += 1,
                    (false, false) => prof.canon_neither_cnt += 1,
                }
                let nfkc = is_nfkc(s);
                let nfkd = is_nfkd(s);
                match (nfkc, nfkd) {
                    (true, false) => prof.nfkc_only_cnt += 1,
                    (false, true) => prof.nfkd_only_cnt += 1,
                    (true, true) => prof.compat_both_cnt += 1,
                    (false, false) => prof.compat_neither_cnt += 1,
                }
                // Detect compatibility characters (e.g. ligatures, fullwidth, superscripts).
                if (nfc && !nfkc) || (nfd && !nfkd) || (!nfc && !nfd && !nfkc && !nfkd && !s.nfc().eq(s.nfkc())) {
                    prof.compat_diff_cnt += 1;
                }
                if !is_nfc_stream_safe(s) {
                    prof.non_stream_safe_nfc_cnt += 1;
                }
                if !is_nfd_stream_safe(s) {
                    prof.non_stream_safe_nfd_cnt += 1;
                }
            }
            CellValue::Number(_) | CellValue::Boolean(_) | CellValue::Date(_) | CellValue::Error(_) => {
                prof.non_str_cnt += 1;
            }
        }
    }

    prof.canon_status = classify_pair(
        prof.nfc_only_cnt,
        prof.nfd_only_cnt,
        prof.canon_both_cnt,
        prof.canon_neither_cnt,
        NormForm::Nfc,
        NormForm::Nfd,
        prof.ascii_cnt,
    );
    prof.compat_status = classify_pair(
        prof.nfkc_only_cnt,
        prof.nfkd_only_cnt,
        prof.compat_both_cnt,
        prof.compat_neither_cnt,
        NormForm::Nfkc,
        NormForm::Nfkd,
        prof.ascii_cnt,
    );
    Ok(prof)
}

/// Profiles Unicode normalization across every column in `grid`.
pub fn profile_all_cols_unicode(grid: &Grid) -> Vec<ColNormProfile> {
    (0..grid.column_model().len())
        .filter_map(|col| profile_col_unicode(grid, col).ok())
        .collect()
}

/// Computes normalized column values in `form` together with the count of
/// string cells that actually changed (non-string cells are passed through).
pub fn normalize_col_unicode(
    grid: &Grid,
    col: usize,
    form: NormForm,
) -> Result<(Vec<CellValue>, usize), RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    let mut out = Vec::with_capacity(grid.len());
    let mut changed = 0usize;
    for row in grid.rows() {
        let val = row.get(col).map(|c| c.value()).unwrap_or(&CellValue::Null);
        match val {
            CellValue::String(s) if !s.is_ascii() && !form.is_normalized(s) => {
                out.push(CellValue::String(form.apply(s)));
                changed += 1;
            }
            other => out.push(other.clone()),
        }
    }
    Ok((out, changed))
}

/// Family of typographic / Unicode characters eligible for normative substitution.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CharSubFamily {
    /// Apostrophe & single-quote variants (`'`, `‘`, `’`, `‚`, `‛`, `ʼ`, `ʹ`, `′`, `＇`).
    Apostrophe,
    /// Double-quote variants (`"`, `“`, `”`, `„`, `‟`, `«`, `»`, `″`, `＂`).
    DoubleQuote,
    /// Hyphen, dash & minus variants (`-`, `‐`, `‑`, `‒`, `–`, `—`, `―`, `−`, `－`).
    Dash,
    /// Unicode space variants (`NBSP`, narrow NBSP, thin/en/em/figure/ideographic spaces).
    Space,
    /// Invisible/zero-width/soft-hyphen/BOM characters (`ZWSP`, `ZWNJ`, `ZWJ`, `SHY`, `WJ`, `BOM`).
    Invisible,
    /// Three-dot ASCII ellipsis (`...`) vs horizontal ellipsis (`…`, U+2026).
    Ellipsis,
}

impl CharSubFamily {
    /// All six substitution families in UI display order.
    pub const ALL: [CharSubFamily; 6] = [
        CharSubFamily::Apostrophe,
        CharSubFamily::DoubleQuote,
        CharSubFamily::Dash,
        CharSubFamily::Space,
        CharSubFamily::Invisible,
        CharSubFamily::Ellipsis,
    ];

    /// Stable lowercase identifier for UI selects and serialization.
    pub const fn as_str(self) -> &'static str {
        match self {
            CharSubFamily::Apostrophe => "apostrophe",
            CharSubFamily::DoubleQuote => "double_quote",
            CharSubFamily::Dash => "dash",
            CharSubFamily::Space => "space",
            CharSubFamily::Invisible => "invisible",
            CharSubFamily::Ellipsis => "ellipsis",
        }
    }

    /// Concise display label for UI selects.
    pub const fn label(self) -> &'static str {
        match self {
            CharSubFamily::Apostrophe => "Apostrophe",
            CharSubFamily::DoubleQuote => "Double quote",
            CharSubFamily::Dash => "Dash",
            CharSubFamily::Space => "Space",
            CharSubFamily::Invisible => "Invisible",
            CharSubFamily::Ellipsis => "Ellipsis",
        }
    }

    /// Parses a family identifier produced by [`Self::as_str`].
    pub fn parse(raw: &str) -> Result<Self, RefineError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "apostrophe" => Ok(CharSubFamily::Apostrophe),
            "double_quote" | "doublequote" => Ok(CharSubFamily::DoubleQuote),
            "dash" => Ok(CharSubFamily::Dash),
            "space" => Ok(CharSubFamily::Space),
            "invisible" => Ok(CharSubFamily::Invisible),
            "ellipsis" => Ok(CharSubFamily::Ellipsis),
            other => Err(RefineError::Expression(format!(
                "unknown character substitution family {other:?}"
            ))),
        }
    }

    /// Source characters scanned for each family (excluding `Ellipsis`, handled by sequence).
    pub const fn variants(self) -> &'static [char] {
        match self {
            CharSubFamily::Apostrophe => &[
                '\'', '\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}', '\u{02BC}', '\u{02B9}',
                '\u{2032}', '\u{FF07}',
            ],
            CharSubFamily::DoubleQuote => &[
                '"', '\u{201C}', '\u{201D}', '\u{201E}', '\u{201F}', '\u{00AB}', '\u{00BB}',
                '\u{2033}', '\u{FF02}',
            ],
            CharSubFamily::Dash => &[
                '-', '\u{2010}', '\u{2011}', '\u{2012}', '\u{2013}', '\u{2014}', '\u{2015}',
                '\u{2212}', '\u{FF0D}',
            ],
            CharSubFamily::Space => &[
                '\u{00A0}', '\u{202F}', '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}', '\u{2004}',
                '\u{2005}', '\u{2006}', '\u{2007}', '\u{2008}', '\u{2009}', '\u{200A}', '\u{205F}',
                '\u{3000}',
            ],
            CharSubFamily::Invisible => &[
                '\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{00AD}', '\u{FEFF}',
            ],
            CharSubFamily::Ellipsis => &['\u{2026}'],
        }
    }

    /// Preset normative replacement targets for UI palettes: `(label, replacement)`.
    pub const fn presets(self) -> &'static [(&'static str, &'static str)] {
        match self {
            CharSubFamily::Apostrophe => &[
                ("Straight (')", "'"),
                ("Curly right (’)", "\u{2019}"),
                ("Modifier letter (ʼ)", "\u{02BC}"),
                ("Prime (′)", "\u{2032}"),
            ],
            CharSubFamily::DoubleQuote => &[
                ("Straight (\")", "\""),
                ("Curly right (”)", "\u{201D}"),
                ("Curly left (“)", "\u{201C}"),
                ("Guillemet left («)", "\u{00AB}"),
                ("Guillemet right (»)", "\u{00BB}"),
            ],
            CharSubFamily::Dash => &[
                ("Hyphen-minus (-)", "-"),
                ("En dash (–)", "\u{2013}"),
                ("Em dash (—)", "\u{2014}"),
                ("Minus sign (−)", "\u{2212}"),
            ],
            CharSubFamily::Space => &[
                ("ASCII space (U+0020)", " "),
                ("Non-breaking space (U+00A0)", "\u{00A0}"),
                ("Narrow NBSP (U+202F)", "\u{202F}"),
            ],
            CharSubFamily::Invisible => &[("Strip invisible chars", "")],
            CharSubFamily::Ellipsis => &[
                ("Three dots (...)", "..."),
                ("Ellipsis (…)", "\u{2026}"),
            ],
        }
    }
}

/// Paired open/close double-quote styles for normative typography palettes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuotePairStyle {
    /// Straight ASCII `"..."`.
    Straight,
    /// Typographic English `“...”`.
    CurlyEn,
    /// French guillemets `«...»`.
    Guillemet,
    /// German / Polish low-high `„...”`.
    LowHigh,
    /// CJK corner brackets `「...」`.
    CornerCjk,
}

impl QuotePairStyle {
    /// All five paired quote styles in UI display order.
    pub const ALL: [QuotePairStyle; 5] = [
        QuotePairStyle::CurlyEn,
        QuotePairStyle::Guillemet,
        QuotePairStyle::LowHigh,
        QuotePairStyle::CornerCjk,
        QuotePairStyle::Straight,
    ];

    /// Stable lowercase identifier for UI selects.
    pub const fn as_str(self) -> &'static str {
        match self {
            QuotePairStyle::Straight => "straight",
            QuotePairStyle::CurlyEn => "curly_en",
            QuotePairStyle::Guillemet => "guillemet",
            QuotePairStyle::LowHigh => "low_high",
            QuotePairStyle::CornerCjk => "corner_cjk",
        }
    }

    /// Concise display label for UI selects.
    pub const fn label(self) -> &'static str {
        match self {
            QuotePairStyle::CurlyEn => "Curly “…”",
            QuotePairStyle::Guillemet => "Guillemet «…»",
            QuotePairStyle::LowHigh => "Low-high „…”",
            QuotePairStyle::CornerCjk => "CJK 「…」",
            QuotePairStyle::Straight => "Straight \"",
        }
    }

    /// Parses a paired quote style identifier produced by [`Self::as_str`].
    pub fn parse(raw: &str) -> Result<Self, RefineError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "straight" => Ok(QuotePairStyle::Straight),
            "curly_en" | "curly" => Ok(QuotePairStyle::CurlyEn),
            "guillemet" => Ok(QuotePairStyle::Guillemet),
            "low_high" | "lowhigh" => Ok(QuotePairStyle::LowHigh),
            "corner_cjk" | "cjk" => Ok(QuotePairStyle::CornerCjk),
            other => Err(RefineError::Expression(format!(
                "unknown paired quote style {other:?}"
            ))),
        }
    }

    /// Returns `(open, close)` delimiter pair.
    pub const fn delimiters(self) -> (char, char) {
        match self {
            QuotePairStyle::Straight => ('"', '"'),
            QuotePairStyle::CurlyEn => ('\u{201C}', '\u{201D}'),
            QuotePairStyle::Guillemet => ('\u{00AB}', '\u{00BB}'),
            QuotePairStyle::LowHigh => ('\u{201E}', '\u{201C}'),
            QuotePairStyle::CornerCjk => ('\u{300C}', '\u{300D}'),
        }
    }
}

/// Detected variant counts for one substitution family inside a column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharSubProfile {
    /// Family inspected.
    pub family: CharSubFamily,
    /// Distinct variant code points (or `"..."`) observed and their occurrences.
    pub counts: Vec<(String, usize)>,
    /// True when more than one distinct variant appears in the column.
    pub is_mixed: bool,
}

/// Profiles which variant characters of `family` appear in `col` of `grid`.
pub fn profile_col_char_subs(
    grid: &Grid,
    col: usize,
    family: CharSubFamily,
) -> Result<CharSubProfile, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    let variants = family.variants();
    let mut map: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for row in grid.rows() {
        let Some(CellValue::String(s)) = row.get(col).map(|c| c.value()) else {
            continue;
        };
        if family == CharSubFamily::Ellipsis {
            let ascii_cnt = s.matches("...").count();
            if ascii_cnt > 0 {
                *map.entry("...".to_string()).or_insert(0) += ascii_cnt;
            }
            let uni_cnt = s.chars().filter(|&c| c == '\u{2026}').count();
            if uni_cnt > 0 {
                *map.entry("\u{2026}".to_string()).or_insert(0) += uni_cnt;
            }
        } else {
            for ch in s.chars() {
                if variants.contains(&ch) {
                    *map.entry(ch.to_string()).or_insert(0) += 1;
                }
            }
        }
    }
    let is_mixed = map.len() > 1;
    let counts = map.into_iter().collect();
    Ok(CharSubProfile {
        family,
        counts,
        is_mixed,
    })
}

/// Replaces every variant in `family` with `replacement` across `col`, returning
/// `(new_values, changed_cell_count)`.
pub fn apply_char_sub_col(
    grid: &Grid,
    col: usize,
    family: CharSubFamily,
    replacement: &str,
) -> Result<(Vec<CellValue>, usize), RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    let variants = family.variants();
    let mut out = Vec::with_capacity(grid.len());
    let mut changed = 0usize;
    for row in grid.rows() {
        let val = row.get(col).map(|c| c.value()).unwrap_or(&CellValue::Null);
        match val {
            CellValue::String(s) => {
                let next = if family == CharSubFamily::Ellipsis {
                    let s1 = s.replace("...", replacement);
                    s1.replace('\u{2026}', replacement)
                } else {
                    let mut buf = String::with_capacity(s.len());
                    for ch in s.chars() {
                        if variants.contains(&ch) {
                            buf.push_str(replacement);
                        } else {
                            buf.push(ch);
                        }
                    }
                    buf
                };
                if next != *s {
                    changed += 1;
                    out.push(CellValue::String(next));
                } else {
                    out.push(val.clone());
                }
            }
            other => out.push(other.clone()),
        }
    }
    Ok((out, changed))
}

/// Normalizes double-quote characters inside `s` to paired open/close delimiters
/// (toggling open/close on straight `"` and mapping known open/close quotes).
pub fn apply_paired_quotes(s: &str, style: QuotePairStyle) -> String {
    let (open_ch, close_ch) = style.delimiters();
    let mut out = String::with_capacity(s.len());
    let mut expect_open = true;
    for ch in s.chars() {
        match ch {
            '"' | '\u{FF02}' | '\u{2033}' => {
                out.push(if expect_open { open_ch } else { close_ch });
                expect_open = !expect_open;
            }
            '\u{201C}' | '\u{201E}' | '\u{201F}' | '\u{00AB}' | '\u{300C}' => {
                out.push(open_ch);
                expect_open = false;
            }
            '\u{201D}' | '\u{00BB}' | '\u{300D}' => {
                out.push(close_ch);
                expect_open = true;
            }
            other => out.push(other),
        }
    }
    out
}

/// Applies [`apply_paired_quotes`] across `col` in `grid`, returning
/// `(new_values, changed_cell_count)`.
pub fn apply_paired_quotes_col(
    grid: &Grid,
    col: usize,
    style: QuotePairStyle,
) -> Result<(Vec<CellValue>, usize), RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    let mut out = Vec::with_capacity(grid.len());
    let mut changed = 0usize;
    for row in grid.rows() {
        let val = row.get(col).map(|c| c.value()).unwrap_or(&CellValue::Null);
        match val {
            CellValue::String(s) => {
                let next = apply_paired_quotes(s, style);
                if next != *s {
                    changed += 1;
                    out.push(CellValue::String(next));
                } else {
                    out.push(val.clone());
                }
            }
            other => out.push(other.clone()),
        }
    }
    Ok((out, changed))
}

// ---------------------------------------------------------------------------
// Declarative character policy translation tables
// ---------------------------------------------------------------------------

const MAX_POLICY_RULES: usize = 4096;
const MAX_POLICY_BYTES: usize = 256 * 1024;
const MAX_POLICY_NAME_LEN: usize = 128;
const MAX_SUB_VALUE_LEN: usize = 64;
const MAX_NOTE_LEN: usize = 256;
const MAX_SAMPLE_OFFENDERS: usize = 12;

/// One pre-authorized single-pass character substitution rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharSubRule {
    /// Source scalar value to match.
    pub from: char,
    /// Replacement string (empty string strips `from`).
    pub to: String,
    /// Short rationale or editorial note.
    pub note: String,
}

impl CharSubRule {
    /// Constructs a substitution rule from owned/borrowed text.
    pub fn new(from: char, to: impl Into<String>, note: impl Into<String>) -> Self {
        Self {
            from,
            to: to.into(),
            note: note.into(),
        }
    }
}

/// Declarative character policy describing accepted ranges, forbidden code
/// points, pre-authorized substitutions, and an optional trailing Unicode
/// normalization pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharPolicy {
    /// Human-readable policy name.
    pub name: String,
    /// Inclusive accepted scalar-value ranges; empty accepts all except `forbidden`.
    pub accepted_ranges: Vec<(char, char)>,
    /// Code points flagged during audit without mutating the grid.
    pub forbidden: Vec<char>,
    /// Pre-authorized ordered single-pass substitutions (first match per `char` wins).
    pub substitutions: Vec<CharSubRule>,
    /// Optional canonical or compatibility normalization applied before
    /// substitutions so explicit substitution targets (such as Unicode NFC
    /// singleton exclusions `U+037E` and `U+0387`) are preserved verbatim.
    pub norm_form: Option<NormForm>,
}

/// Built-in domain presets for [`CharPolicy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CharPolicyPreset {
    /// Classical Greek: flags ASCII `;` and `·`, maps them to `;` (`U+037E`) and `·` (`U+0387`), NFC.
    ClassicalGreek,
    /// Modern Latin: flags Greek question mark `U+037E` and invisibles, maps `;` → `;`, strips invisibles, NFC.
    ModernLatin,
    /// TEI Diplomatic: flags `ZWSP`/`BOM`/`SHY`, accepts Latin/Greek/Hebrew/Combining marks, NFC.
    TeiDiplomatic,
    /// Library Catalog: flags controls/invisibles, normalizes quotes/dashes to ASCII, NFC.
    LibraryCatalog,
    /// Strict ASCII: accepts printable ASCII + `\t`/`\n`/`\r`, flags non-ASCII, maps common punctuation to ASCII.
    StrictAscii,
}

impl CharPolicyPreset {
    /// All built-in presets in UI display order.
    pub const ALL: [CharPolicyPreset; 5] = [
        CharPolicyPreset::ClassicalGreek,
        CharPolicyPreset::ModernLatin,
        CharPolicyPreset::TeiDiplomatic,
        CharPolicyPreset::LibraryCatalog,
        CharPolicyPreset::StrictAscii,
    ];

    /// Stable lowercase identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            CharPolicyPreset::ClassicalGreek => "classical_greek",
            CharPolicyPreset::ModernLatin => "modern_latin",
            CharPolicyPreset::TeiDiplomatic => "tei_diplomatic",
            CharPolicyPreset::LibraryCatalog => "library_catalog",
            CharPolicyPreset::StrictAscii => "strict_ascii",
        }
    }

    /// Display label for UI controls.
    pub const fn label(self) -> &'static str {
        match self {
            CharPolicyPreset::ClassicalGreek => "Classical Greek",
            CharPolicyPreset::ModernLatin => "Modern Latin",
            CharPolicyPreset::TeiDiplomatic => "TEI Diplomatic",
            CharPolicyPreset::LibraryCatalog => "Library Catalog",
            CharPolicyPreset::StrictAscii => "Strict ASCII",
        }
    }

    /// Concise tooltip description summarizing the preset rules.
    pub const fn description(self) -> &'static str {
        match self {
            CharPolicyPreset::ClassicalGreek => {
                "Flags ASCII ';' (U+003B) and '·' (U+00B7); maps to ';' (U+037E) and '·' (U+0387) + NFC"
            }
            CharPolicyPreset::ModernLatin => {
                "Flags Greek question mark (U+037E) and invisibles; maps U+037E to ';' and strips invisibles + NFC"
            }
            CharPolicyPreset::TeiDiplomatic => {
                "Flags ZWSP/BOM/SHY; accepts Latin, Greek, Hebrew, and combining marks + NFC (non-destructive)"
            }
            CharPolicyPreset::LibraryCatalog => {
                "Flags controls and invisibles; maps curly quotes/dashes/NBSP to ASCII and strips invisibles + NFC"
            }
            CharPolicyPreset::StrictAscii => {
                "Accepts printable ASCII + tab/newline; flags non-ASCII and maps common punctuation/spaces to ASCII"
            }
        }
    }

    /// Parses a preset identifier produced by [`Self::as_str`].
    pub fn parse(raw: &str) -> Result<Self, RefineError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "classical_greek" | "classicalgreek" => Ok(CharPolicyPreset::ClassicalGreek),
            "modern_latin" | "modernlatin" => Ok(CharPolicyPreset::ModernLatin),
            "tei_diplomatic" | "teidiplomatic" => Ok(CharPolicyPreset::TeiDiplomatic),
            "library_catalog" | "librarycatalog" => Ok(CharPolicyPreset::LibraryCatalog),
            "strict_ascii" | "strictascii" => Ok(CharPolicyPreset::StrictAscii),
            other => Err(RefineError::Expression(format!(
                "unknown character policy preset {other:?}"
            ))),
        }
    }
}

impl CharPolicy {
    /// Builds a built-in domain preset policy.
    pub fn from_preset(preset: CharPolicyPreset) -> Self {
        match preset {
            CharPolicyPreset::ClassicalGreek => Self {
                name: preset.label().to_string(),
                accepted_ranges: Vec::new(),
                forbidden: vec![';', '\u{00B7}'],
                substitutions: vec![
                    CharSubRule::new(';', "\u{037E}", "Greek question mark (erotimatiko)"),
                    CharSubRule::new('\u{00B7}', "\u{0387}", "Greek ano teleia"),
                ],
                norm_form: Some(NormForm::Nfc),
            },
            CharPolicyPreset::ModernLatin => Self {
                name: preset.label().to_string(),
                accepted_ranges: Vec::new(),
                forbidden: vec![
                    '\u{037E}', '\u{200B}', '\u{200C}', '\u{200D}', '\u{FEFF}', '\u{00AD}',
                ],
                substitutions: vec![
                    CharSubRule::new('\u{037E}', ";", "ASCII semicolon"),
                    CharSubRule::new('\u{200B}', "", "Strip ZWSP"),
                    CharSubRule::new('\u{200C}', "", "Strip ZWNJ"),
                    CharSubRule::new('\u{200D}', "", "Strip ZWJ"),
                    CharSubRule::new('\u{FEFF}', "", "Strip BOM"),
                    CharSubRule::new('\u{00AD}', "", "Strip soft hyphen"),
                ],
                norm_form: Some(NormForm::Nfc),
            },
            CharPolicyPreset::TeiDiplomatic => Self {
                name: preset.label().to_string(),
                accepted_ranges: vec![
                    ('\t', '\t'),
                    ('\n', '\n'),
                    ('\r', '\r'),
                    ('\x20', '\x7E'),
                    ('\u{00A0}', '\u{00AC}'),
                    ('\u{00AE}', '\u{024F}'),
                    ('\u{0300}', '\u{036F}'),
                    ('\u{0370}', '\u{03FF}'),
                    ('\u{0591}', '\u{05FF}'),
                    ('\u{1E00}', '\u{1EFF}'),
                    ('\u{1F00}', '\u{1FFF}'),
                    ('\u{2010}', '\u{2027}'),
                    ('\u{2030}', '\u{205E}'),
                ],
                forbidden: vec!['\u{200B}', '\u{FEFF}', '\u{00AD}'],
                substitutions: Vec::new(),
                norm_form: Some(NormForm::Nfc),
            },
            CharPolicyPreset::LibraryCatalog => {
                let mut forbidden: Vec<char> = ('\x00'..='\x08').collect();
                forbidden.push('\x0B');
                forbidden.push('\x0C');
                forbidden.extend('\x0E'..='\x1F');
                forbidden.push('\x7F');
                forbidden.extend([
                    '\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{00AD}', '\u{FEFF}',
                ]);
                Self {
                    name: preset.label().to_string(),
                    accepted_ranges: Vec::new(),
                    forbidden,
                    substitutions: vec![
                        CharSubRule::new('\u{2018}', "'", "Straight apostrophe"),
                        CharSubRule::new('\u{2019}', "'", "Straight apostrophe"),
                        CharSubRule::new('\u{201A}', "'", "Straight apostrophe"),
                        CharSubRule::new('\u{201B}', "'", "Straight apostrophe"),
                        CharSubRule::new('\u{02BC}', "'", "Straight apostrophe"),
                        CharSubRule::new('\u{201C}', "\"", "Straight double quote"),
                        CharSubRule::new('\u{201D}', "\"", "Straight double quote"),
                        CharSubRule::new('\u{201E}', "\"", "Straight double quote"),
                        CharSubRule::new('\u{201F}', "\"", "Straight double quote"),
                        CharSubRule::new('\u{00AB}', "\"", "Straight double quote"),
                        CharSubRule::new('\u{00BB}', "\"", "Straight double quote"),
                        CharSubRule::new('\u{2010}', "-", "Hyphen-minus"),
                        CharSubRule::new('\u{2011}', "-", "Hyphen-minus"),
                        CharSubRule::new('\u{2012}', "-", "Hyphen-minus"),
                        CharSubRule::new('\u{2013}', "-", "Hyphen-minus"),
                        CharSubRule::new('\u{2014}', "-", "Hyphen-minus"),
                        CharSubRule::new('\u{2015}', "-", "Hyphen-minus"),
                        CharSubRule::new('\u{2212}', "-", "Hyphen-minus"),
                        CharSubRule::new('\u{00A0}', " ", "ASCII space"),
                        CharSubRule::new('\u{200B}', "", "Strip ZWSP"),
                        CharSubRule::new('\u{200C}', "", "Strip ZWNJ"),
                        CharSubRule::new('\u{200D}', "", "Strip ZWJ"),
                        CharSubRule::new('\u{2060}', "", "Strip word joiner"),
                        CharSubRule::new('\u{00AD}', "", "Strip soft hyphen"),
                        CharSubRule::new('\u{FEFF}', "", "Strip BOM"),
                    ],
                    norm_form: Some(NormForm::Nfc),
                }
            }
            CharPolicyPreset::StrictAscii => Self {
                name: preset.label().to_string(),
                accepted_ranges: vec![('\t', '\t'), ('\n', '\n'), ('\r', '\r'), ('\x20', '\x7E')],
                forbidden: Vec::new(),
                substitutions: vec![
                    CharSubRule::new('\u{2018}', "'", "ASCII apostrophe"),
                    CharSubRule::new('\u{2019}', "'", "ASCII apostrophe"),
                    CharSubRule::new('\u{201A}', "'", "ASCII apostrophe"),
                    CharSubRule::new('\u{201B}', "'", "ASCII apostrophe"),
                    CharSubRule::new('\u{02BC}', "'", "ASCII apostrophe"),
                    CharSubRule::new('\u{201C}', "\"", "ASCII double quote"),
                    CharSubRule::new('\u{201D}', "\"", "ASCII double quote"),
                    CharSubRule::new('\u{201E}', "\"", "ASCII double quote"),
                    CharSubRule::new('\u{201F}', "\"", "ASCII double quote"),
                    CharSubRule::new('\u{00AB}', "\"", "ASCII double quote"),
                    CharSubRule::new('\u{00BB}', "\"", "ASCII double quote"),
                    CharSubRule::new('\u{2010}', "-", "ASCII hyphen-minus"),
                    CharSubRule::new('\u{2011}', "-", "ASCII hyphen-minus"),
                    CharSubRule::new('\u{2012}', "-", "ASCII hyphen-minus"),
                    CharSubRule::new('\u{2013}', "-", "ASCII hyphen-minus"),
                    CharSubRule::new('\u{2014}', "-", "ASCII hyphen-minus"),
                    CharSubRule::new('\u{2015}', "-", "ASCII hyphen-minus"),
                    CharSubRule::new('\u{2212}', "-", "ASCII hyphen-minus"),
                    CharSubRule::new('\u{00A0}', " ", "ASCII space"),
                    CharSubRule::new('\u{202F}', " ", "ASCII space"),
                    CharSubRule::new('\u{2002}', " ", "ASCII space"),
                    CharSubRule::new('\u{2003}', " ", "ASCII space"),
                    CharSubRule::new('\u{2009}', " ", "ASCII space"),
                    CharSubRule::new('\u{3000}', " ", "ASCII space"),
                    CharSubRule::new('\u{2026}', "...", "ASCII ellipsis"),
                    CharSubRule::new('\u{037E}', ";", "ASCII semicolon"),
                    CharSubRule::new('\u{0387}', ".", "ASCII period"),
                    CharSubRule::new('\u{00B7}', ".", "ASCII period"),
                    CharSubRule::new('\u{200B}', "", "Strip ZWSP"),
                    CharSubRule::new('\u{200C}', "", "Strip ZWNJ"),
                    CharSubRule::new('\u{200D}', "", "Strip ZWJ"),
                    CharSubRule::new('\u{2060}', "", "Strip word joiner"),
                    CharSubRule::new('\u{00AD}', "", "Strip soft hyphen"),
                    CharSubRule::new('\u{FEFF}', "", "Strip BOM"),
                ],
                norm_form: None,
            },
        }
    }
}

/// Non-mutating audit summary of a column against a [`CharPolicy`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharPolicyReport {
    /// Name of the audited policy.
    pub policy_name: String,
    /// Non-empty string cells inspected.
    pub total_strings: usize,
    /// Cells containing at least one explicitly forbidden code point.
    pub forbidden_cells: usize,
    /// Cells containing at least one code point outside `accepted_ranges`.
    pub disallowed_cells: usize,
    /// Cells that would be modified by pre-authorized substitutions.
    pub pending_sub_cells: usize,
    /// Cells that would be modified by the trailing normalization step.
    pub pending_norm_cells: usize,
    /// Top offending code points formatted as `U+XXXX` (descending frequency).
    pub sample_offenders: Vec<String>,
}

impl CharPolicyReport {
    /// True when any cell violates `forbidden` or `accepted_ranges`.
    pub const fn has_issues(&self) -> bool {
        self.forbidden_cells > 0 || self.disallowed_cells > 0
    }

    /// True when applying the policy would modify at least one cell.
    pub const fn has_pending_changes(&self) -> bool {
        self.pending_sub_cells > 0 || self.pending_norm_cells > 0
    }

    /// Concise single-line audit summary suitable for `role="status"` announcements.
    pub fn summary(&self) -> String {
        let mut msg = format!(
            "{}: {} strings, {} forbidden, {} disallowed, {} pending sub, {} pending norm",
            self.policy_name,
            self.total_strings,
            self.forbidden_cells,
            self.disallowed_cells,
            self.pending_sub_cells,
            self.pending_norm_cells
        );
        if !self.sample_offenders.is_empty() {
            msg.push_str(" [");
            msg.push_str(&self.sample_offenders.join(", "));
            msg.push(']');
        }
        msg
    }
}

fn build_sub_map(policy: &CharPolicy) -> std::collections::HashMap<char, &str> {
    let mut map = std::collections::HashMap::with_capacity(policy.substitutions.len());
    for rule in &policy.substitutions {
        map.entry(rule.from).or_insert(rule.to.as_str());
    }
    map
}

fn in_accepted_ranges(ch: char, ranges: &[(char, char)]) -> bool {
    ranges.iter().any(|&(lo, hi)| ch >= lo && ch <= hi)
}

fn apply_sub_map(s: &str, sub_map: &std::collections::HashMap<char, &str>) -> Option<String> {
    if sub_map.is_empty() {
        return None;
    }
    let mut buf: Option<String> = None;
    let mut ch_utf8 = [0u8; 4];
    for (idx, ch) in s.char_indices() {
        if let Some(&repl) = sub_map.get(&ch) {
            if repl != ch.encode_utf8(&mut ch_utf8) {
                let out = buf.get_or_insert_with(|| {
                    let mut b = String::with_capacity(s.len());
                    b.push_str(&s[..idx]);
                    b
                });
                out.push_str(repl);
                continue;
            }
        }
        if let Some(out) = buf.as_mut() {
            out.push(ch);
        }
    }
    buf
}

fn fmt_codepoint(ch: char) -> String {
    format!("U+{:04X}", ch as u32)
}

fn parse_codepoint(raw: &str) -> Result<char, RefineError> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed
        .strip_prefix("U+")
        .or_else(|| trimmed.strip_prefix("u+"))
        .or_else(|| trimmed.strip_prefix("0x"))
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if hex.is_empty() || hex.len() > 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(RefineError::Expression(format!(
                "invalid Unicode code point {raw:?}"
            )));
        }
        let code = u32::from_str_radix(hex, 16)
            .map_err(|_| RefineError::Expression(format!("invalid Unicode code point {raw:?}")))?;
        return char::from_u32(code).ok_or_else(|| {
            RefineError::Expression(format!("code point {raw:?} is not a valid Unicode scalar"))
        });
    }
    let mut chars = trimmed.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) => Ok(ch),
        _ => Err(RefineError::Expression(format!(
            "invalid code point {raw:?} (expected U+XXXX or single character)"
        ))),
    }
}

fn escape_tsv_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

fn unescape_tsv_field(s: &str) -> Result<String, RefineError> {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => {
                    return Err(RefineError::Expression(format!(
                        "unsupported escape sequence '\\{other}' in policy TSV"
                    )));
                }
                None => {
                    return Err(RefineError::Expression(
                        "dangling backslash in policy TSV".to_string(),
                    ));
                }
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

fn validate_policy_bounds(policy: &CharPolicy) -> Result<(), RefineError> {
    if policy.name.len() > MAX_POLICY_NAME_LEN {
        return Err(RefineError::Expression(format!(
            "policy name exceeds {MAX_POLICY_NAME_LEN} bytes"
        )));
    }
    let total_rules = policy.accepted_ranges.len() + policy.forbidden.len() + policy.substitutions.len();
    if total_rules > MAX_POLICY_RULES {
        return Err(RefineError::Expression(format!(
            "policy exceeds maximum of {MAX_POLICY_RULES} rules"
        )));
    }
    for &(lo, hi) in &policy.accepted_ranges {
        if lo > hi {
            return Err(RefineError::Expression(format!(
                "invalid accepted range {}..{} (start > end)",
                fmt_codepoint(lo),
                fmt_codepoint(hi)
            )));
        }
    }
    for rule in &policy.substitutions {
        if rule.to.len() > MAX_SUB_VALUE_LEN {
            return Err(RefineError::Expression(format!(
                "substitution target for {} exceeds {MAX_SUB_VALUE_LEN} bytes",
                fmt_codepoint(rule.from)
            )));
        }
        if rule.note.len() > MAX_NOTE_LEN {
            return Err(RefineError::Expression(format!(
                "substitution note for {} exceeds {MAX_NOTE_LEN} bytes",
                fmt_codepoint(rule.from)
            )));
        }
    }
    Ok(())
}

/// Audits `col` in `grid` against `policy` without mutating any cells.
pub fn audit_col_char_policy(
    grid: &Grid,
    col: usize,
    policy: &CharPolicy,
) -> Result<CharPolicyReport, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    validate_policy_bounds(policy)?;
    let forbidden_set: std::collections::HashSet<char> = policy.forbidden.iter().copied().collect();
    let sub_map = build_sub_map(policy);
    let mut offenders: std::collections::HashMap<char, usize> = std::collections::HashMap::new();

    let mut total_strings = 0usize;
    let mut forbidden_cells = 0usize;
    let mut disallowed_cells = 0usize;
    let mut pending_sub_cells = 0usize;
    let mut pending_norm_cells = 0usize;

    for row in grid.rows() {
        let Some(CellValue::String(s)) = row.get(col).map(|c| c.value()) else {
            continue;
        };
        if s.is_empty() {
            continue;
        }
        total_strings += 1;

        let mut cell_forbidden = false;
        let mut cell_disallowed = false;
        for ch in s.chars() {
            if forbidden_set.contains(&ch) {
                cell_forbidden = true;
                *offenders.entry(ch).or_insert(0) += 1;
            } else if !policy.accepted_ranges.is_empty()
                && !in_accepted_ranges(ch, &policy.accepted_ranges)
            {
                cell_disallowed = true;
                *offenders.entry(ch).or_insert(0) += 1;
            }
        }
        if cell_forbidden {
            forbidden_cells += 1;
        }
        if cell_disallowed {
            disallowed_cells += 1;
        }

        let sub_only = apply_sub_map(s, &sub_map);
        if sub_only.is_some() {
            pending_sub_cells += 1;
        }
        if let Some(form) = policy.norm_form {
            if !form.is_normalized(s) {
                let normed = form.apply(s);
                let after_norm = apply_sub_map(&normed, &sub_map).unwrap_or(normed);
                let baseline = sub_only.as_deref().unwrap_or(s.as_str());
                if after_norm != baseline {
                    pending_norm_cells += 1;
                }
            }
        }
    }

    let mut ranked: Vec<(char, usize)> = offenders.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(MAX_SAMPLE_OFFENDERS);
    let sample_offenders = ranked.into_iter().map(|(ch, _)| fmt_codepoint(ch)).collect();

    Ok(CharPolicyReport {
        policy_name: policy.name.clone(),
        total_strings,
        forbidden_cells,
        disallowed_cells,
        pending_sub_cells,
        pending_norm_cells,
        sample_offenders,
    })
}

/// Applies `policy.norm_form` (when set) followed by `policy`'s pre-authorized
/// substitutions in a single ordered pass, returning `(new_values, changed_cell_count)`.
///
/// Normalizing first keeps explicit substitution targets such as Classical Greek
/// `U+037E` (;) and `U+0387` (·) intact despite their canonical NFC singleton
/// decompositions (`U+003B` and `U+00B7`).
pub fn apply_char_policy_col(
    grid: &Grid,
    col: usize,
    policy: &CharPolicy,
) -> Result<(Vec<CellValue>, usize), RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    validate_policy_bounds(policy)?;
    let sub_map = build_sub_map(policy);
    let mut out = Vec::with_capacity(grid.len());
    let mut changed = 0usize;
    for row in grid.rows() {
        let val = row.get(col).map(|c| c.value()).unwrap_or(&CellValue::Null);
        match val {
            CellValue::String(s) => {
                let normed = match policy.norm_form {
                    Some(form) if !form.is_normalized(s) => Some(form.apply(s)),
                    _ => None,
                };
                let cur = normed.as_deref().unwrap_or(s.as_str());
                let final_opt = apply_sub_map(cur, &sub_map).or(normed);
                match final_opt {
                    Some(updated) if updated != *s => {
                        changed += 1;
                        out.push(CellValue::String(updated));
                    }
                    _ => out.push(val.clone()),
                }
            }
            other => out.push(other.clone()),
        }
    }
    Ok((out, changed))
}

/// Serializes a [`CharPolicy`] as a 3-column TSV (`kind\tcodepoint\tvalue_or_note`).
pub fn char_policy_to_tsv(policy: &CharPolicy) -> String {
    let mut out = String::new();
    out.push_str("name\t-\t");
    out.push_str(&escape_tsv_field(&policy.name));
    out.push('\n');
    if let Some(form) = policy.norm_form {
        out.push_str("norm\t-\t");
        out.push_str(form.label());
        out.push('\n');
    }
    for &(lo, hi) in &policy.accepted_ranges {
        out.push_str("accept\t");
        out.push_str(&fmt_codepoint(lo));
        out.push('\t');
        out.push_str(&fmt_codepoint(hi));
        out.push('\n');
    }
    for &ch in &policy.forbidden {
        out.push_str("forbid\t");
        out.push_str(&fmt_codepoint(ch));
        out.push_str("\t\n");
    }
    for rule in &policy.substitutions {
        out.push_str("sub\t");
        out.push_str(&fmt_codepoint(rule.from));
        out.push('\t');
        out.push_str(&escape_tsv_field(&rule.to));
        out.push('\n');
    }
    out
}

/// Parses a bounded 3-column TSV (`kind\tcodepoint\tvalue_or_note`) into a [`CharPolicy`].
///
/// Supported `kind` tags: `name`, `norm`, `accept`, `forbid`, `sub`.
/// Blank lines and `#` comment lines are ignored.
pub fn char_policy_from_tsv(raw: &str) -> Result<CharPolicy, RefineError> {
    if raw.len() > MAX_POLICY_BYTES {
        return Err(RefineError::Expression(format!(
            "policy TSV exceeds {MAX_POLICY_BYTES} bytes"
        )));
    }
    let mut policy = CharPolicy {
        name: String::new(),
        accepted_ranges: Vec::new(),
        forbidden: Vec::new(),
        substitutions: Vec::new(),
        norm_form: None,
    };
    let mut rule_count = 0usize;
    for (line_idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.trim().is_empty() || trimmed.trim_start().starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split('\t');
        let kind = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let cp = parts.next().unwrap_or("");
        let val = parts.next().unwrap_or("");
        let note = parts.next().unwrap_or("");
        if parts.next().is_some() {
            return Err(RefineError::Expression(format!(
                "policy TSV line {} has too many columns",
                line_idx + 1
            )));
        }
        match kind.as_str() {
            "name" => {
                let parsed = unescape_tsv_field(val)?;
                if parsed.len() > MAX_POLICY_NAME_LEN {
                    return Err(RefineError::Expression(format!(
                        "policy name exceeds {MAX_POLICY_NAME_LEN} bytes"
                    )));
                }
                policy.name = parsed;
            }
            "norm" => {
                let v = val.trim();
                policy.norm_form = if v.is_empty() || v == "-" || v.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(NormForm::parse(v)?)
                };
            }
            "accept" => {
                rule_count += 1;
                if rule_count > MAX_POLICY_RULES {
                    return Err(RefineError::Expression(format!(
                        "policy exceeds maximum of {MAX_POLICY_RULES} rules"
                    )));
                }
                let lo = parse_codepoint(cp)?;
                let hi = if val.trim().is_empty() {
                    lo
                } else {
                    parse_codepoint(val)?
                };
                if lo > hi {
                    return Err(RefineError::Expression(format!(
                        "policy TSV line {}: invalid range {}..{}",
                        line_idx + 1,
                        fmt_codepoint(lo),
                        fmt_codepoint(hi)
                    )));
                }
                policy.accepted_ranges.push((lo, hi));
            }
            "forbid" => {
                rule_count += 1;
                if rule_count > MAX_POLICY_RULES {
                    return Err(RefineError::Expression(format!(
                        "policy exceeds maximum of {MAX_POLICY_RULES} rules"
                    )));
                }
                policy.forbidden.push(parse_codepoint(cp)?);
            }
            "sub" => {
                rule_count += 1;
                if rule_count > MAX_POLICY_RULES {
                    return Err(RefineError::Expression(format!(
                        "policy exceeds maximum of {MAX_POLICY_RULES} rules"
                    )));
                }
                let from = parse_codepoint(cp)?;
                let to = unescape_tsv_field(val)?;
                let parsed_note = unescape_tsv_field(note)?;
                policy.substitutions.push(CharSubRule::new(from, to, parsed_note));
            }
            other => {
                return Err(RefineError::Expression(format!(
                    "policy TSV line {}: unknown rule kind {other:?}",
                    line_idx + 1
                )));
            }
        }
    }
    validate_policy_bounds(&policy)?;
    Ok(policy)
}

/// Serializes a [`CharPolicy`] to a [`serde_json::Value`] without `serde` derive.
pub fn char_policy_to_json(policy: &CharPolicy) -> serde_json::Value {
    let accepted = policy
        .accepted_ranges
        .iter()
        .map(|&(lo, hi)| serde_json::json!([fmt_codepoint(lo), fmt_codepoint(hi)]))
        .collect::<Vec<_>>();
    let forbidden = policy
        .forbidden
        .iter()
        .map(|&ch| serde_json::Value::String(fmt_codepoint(ch)))
        .collect::<Vec<_>>();
    let substitutions = policy
        .substitutions
        .iter()
        .map(|rule| {
            serde_json::json!({
                "from": fmt_codepoint(rule.from),
                "to": rule.to,
                "note": rule.note,
            })
        })
        .collect::<Vec<_>>();
    let norm = match policy.norm_form {
        Some(f) => serde_json::Value::String(f.as_str().to_string()),
        None => serde_json::Value::Null,
    };
    serde_json::json!({
        "name": policy.name,
        "accepted_ranges": accepted,
        "forbidden": forbidden,
        "substitutions": substitutions,
        "norm_form": norm,
    })
}

/// Parses and validates a [`CharPolicy`] from a [`serde_json::Value`].
pub fn char_policy_from_json(value: &serde_json::Value) -> Result<CharPolicy, RefineError> {
    let obj = value
        .as_object()
        .ok_or_else(|| RefineError::Expression("character policy JSON must be an object".to_string()))?;

    let name = match obj.get("name") {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(_) => {
            return Err(RefineError::Expression(
                "character policy 'name' must be a string".to_string(),
            ));
        }
    };

    let mut rule_count = 0usize;

    let mut accepted_ranges = Vec::new();
    if let Some(arr_val) = obj.get("accepted_ranges") {
        let arr = arr_val.as_array().ok_or_else(|| {
            RefineError::Expression("character policy 'accepted_ranges' must be an array".to_string())
        })?;
        if arr.len() > MAX_POLICY_RULES {
            return Err(RefineError::Expression(format!(
                "accepted_ranges exceeds maximum of {MAX_POLICY_RULES} rules"
            )));
        }
        rule_count += arr.len();
        for item in arr {
            let pair = item.as_array().ok_or_else(|| {
                RefineError::Expression("each accepted_ranges entry must be [start, end]".to_string())
            })?;
            if pair.len() != 2 {
                return Err(RefineError::Expression(
                    "each accepted_ranges entry must have exactly 2 elements".to_string(),
                ));
            }
            let lo_s = pair[0].as_str().ok_or_else(|| {
                RefineError::Expression("accepted_ranges start must be a string".to_string())
            })?;
            let hi_s = pair[1].as_str().ok_or_else(|| {
                RefineError::Expression("accepted_ranges end must be a string".to_string())
            })?;
            accepted_ranges.push((parse_codepoint(lo_s)?, parse_codepoint(hi_s)?));
        }
    }

    let mut forbidden = Vec::new();
    if let Some(arr_val) = obj.get("forbidden") {
        let arr = arr_val.as_array().ok_or_else(|| {
            RefineError::Expression("character policy 'forbidden' must be an array".to_string())
        })?;
        if rule_count + arr.len() > MAX_POLICY_RULES {
            return Err(RefineError::Expression(format!(
                "policy exceeds maximum of {MAX_POLICY_RULES} rules"
            )));
        }
        rule_count += arr.len();
        for item in arr {
            let s = item.as_str().ok_or_else(|| {
                RefineError::Expression("each forbidden entry must be a string".to_string())
            })?;
            forbidden.push(parse_codepoint(s)?);
        }
    }

    let mut substitutions = Vec::new();
    if let Some(arr_val) = obj.get("substitutions") {
        let arr = arr_val.as_array().ok_or_else(|| {
            RefineError::Expression("character policy 'substitutions' must be an array".to_string())
        })?;
        if rule_count + arr.len() > MAX_POLICY_RULES {
            return Err(RefineError::Expression(format!(
                "policy exceeds maximum of {MAX_POLICY_RULES} rules"
            )));
        }
        for item in arr {
            let r_obj = item.as_object().ok_or_else(|| {
                RefineError::Expression("each substitution entry must be an object".to_string())
            })?;
            let from_s = r_obj
                .get("from")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    RefineError::Expression("substitution 'from' must be a string".to_string())
                })?;
            let to = r_obj
                .get("to")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    RefineError::Expression("substitution 'to' must be a string".to_string())
                })?;
            let note = match r_obj.get("note") {
                None | Some(serde_json::Value::Null) => "",
                Some(serde_json::Value::String(s)) => s.as_str(),
                Some(_) => {
                    return Err(RefineError::Expression(
                        "substitution 'note' must be a string".to_string(),
                    ));
                }
            };
            substitutions.push(CharSubRule::new(parse_codepoint(from_s)?, to, note));
        }
    }

    let norm_form = match obj.get("norm_form") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => None,
        Some(serde_json::Value::String(s)) => Some(NormForm::parse(s)?),
        Some(_) => {
            return Err(RefineError::Expression(
                "character policy 'norm_form' must be a string or null".to_string(),
            ));
        }
    };

    let policy = CharPolicy {
        name,
        accepted_ranges,
        forbidden,
        substitutions,
        norm_form,
    };
    validate_policy_bounds(&policy)?;
    Ok(policy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;

    fn mk_grid(col: &str, vals: Vec<CellValue>) -> Grid {
        let cm = ColumnModel::new(vec![col.to_string()]).unwrap();
        let rows = vals.into_iter().map(|v| Row::from_values(vec![v])).collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    // Parses valid form names case-insensitively and rejects unknown forms.
    #[test]
    fn norm_form_parse_and_apply() {
        assert_eq!(NormForm::parse("NFC").unwrap(), NormForm::Nfc);
        assert_eq!(NormForm::parse(" nfd ").unwrap(), NormForm::Nfd);
        assert_eq!(NormForm::parse("NfKc").unwrap(), NormForm::Nfkc);
        assert_eq!(NormForm::parse("NFKD").unwrap(), NormForm::Nfkd);
        assert!(NormForm::parse("ascii").is_err());

        let nfd = "cafe\u{0301}";
        let nfc = "caf\u{00e9}";
        assert_eq!(NormForm::Nfc.apply(nfd), nfc);
        assert_eq!(NormForm::Nfd.apply(nfc), nfd);
        assert_eq!(NormForm::Nfkc.apply("\u{fb01}"), "fi");
        assert_eq!(NormForm::Nfkd.apply("\u{fb01}\u{00e9}"), "fie\u{0301}");
    }

    // Detects single NFC, single NFD, pure ASCII, and empty columns accurately.
    #[test]
    fn detects_single_ascii_and_empty() {
        let g_empty = mk_grid("t", vec![CellValue::Null, CellValue::string("")]);
        let p_empty = profile_col_unicode(&g_empty, 0).unwrap();
        assert_eq!(p_empty.canon_status, NormStatus::Empty);
        assert_eq!(p_empty.badge(), "Empty");

        let g_ascii = mk_grid("t", vec![CellValue::string("hello"), CellValue::string("world")]);
        let p_ascii = profile_col_unicode(&g_ascii, 0).unwrap();
        assert_eq!(p_ascii.canon_status, NormStatus::AsciiOnly);
        assert_eq!(p_ascii.badge(), "ASCII");

        let g_nfc = mk_grid(
            "t",
            vec![CellValue::string("plain"), CellValue::string("caf\u{00e9}")],
        );
        let p_nfc = profile_col_unicode(&g_nfc, 0).unwrap();
        assert_eq!(p_nfc.canon_status, NormStatus::Single(NormForm::Nfc));
        assert!(!p_nfc.has_mixed());
        assert_eq!(p_nfc.nfc_only_cnt, 1);
        assert_eq!(p_nfc.ascii_cnt, 1);

        let g_nfd = mk_grid("t", vec![CellValue::string("cafe\u{0301}")]);
        let p_nfd = profile_col_unicode(&g_nfd, 0).unwrap();
        assert_eq!(p_nfd.canon_status, NormStatus::Single(NormForm::Nfd));
        assert!(!p_nfd.has_mixed());
        assert_eq!(p_nfd.nfd_only_cnt, 1);
    }

    // Flags mixed NFC/NFD columns and compatibility-form differences cleanly.
    #[test]
    fn detects_mixed_and_compat_subtypes() {
        let g_mixed = mk_grid(
            "t",
            vec![
                CellValue::string("caf\u{00e9}"),
                CellValue::string("cafe\u{0301}"),
            ],
        );
        let p_mixed = profile_col_unicode(&g_mixed, 0).unwrap();
        assert_eq!(p_mixed.canon_status, NormStatus::Mixed);
        assert!(p_mixed.has_mixed());
        assert_eq!(p_mixed.badge(), "Mixed (NFC/NFD)");

        let g_cell_mix = mk_grid("t", vec![CellValue::string("caf\u{00e9} e\u{0301}")]);
        let p_cell = profile_col_unicode(&g_cell_mix, 0).unwrap();
        assert_eq!(p_cell.canon_status, NormStatus::Mixed);
        assert_eq!(p_cell.canon_neither_cnt, 1);
        assert_eq!(p_cell.badge(), "Mixed (cell-level)");

        let g_compat = mk_grid("t", vec![CellValue::string("\u{fb01}le")]);
        let p_compat = profile_col_unicode(&g_compat, 0).unwrap();
        assert_eq!(p_compat.compat_diff_cnt, 1);
        assert_eq!(p_compat.badge(), "NFC (compat)");
    }

    // Normalizes a mixed column to NFC and reports exact changed cell count.
    #[test]
    fn normalizes_mixed_col_and_counts() {
        let g = mk_grid(
            "t",
            vec![
                CellValue::string("ascii"),
                CellValue::string("caf\u{00e9}"),
                CellValue::string("cafe\u{0301}"),
                CellValue::Number(42.0),
                CellValue::Null,
            ],
        );
        let (vals, changed) = normalize_col_unicode(&g, 0, NormForm::Nfc).unwrap();
        assert_eq!(changed, 1);
        assert_eq!(vals[1], CellValue::string("caf\u{00e9}"));
        assert_eq!(vals[2], CellValue::string("caf\u{00e9}"));
        assert_eq!(vals[3], CellValue::Number(42.0));
        assert_eq!(vals[4], CellValue::Null);
        assert!(normalize_col_unicode(&g, 5, NormForm::Nfc).is_err());
    }

    // Detects mixed apostrophes/dashes and applies normative substitutions.
    #[test]
    fn char_sub_detect_and_apply() {
        let g = mk_grid(
            "t",
            vec![
                CellValue::string("it's \u{2014} fine\u{200B}"),
                CellValue::string("it\u{2019}s - okay..."),
                CellValue::string("done\u{2026}"),
            ],
        );
        let ap = profile_col_char_subs(&g, 0, CharSubFamily::Apostrophe).unwrap();
        assert!(ap.is_mixed);
        assert_eq!(ap.counts.len(), 2);

        let (norm_ap, ch_ap) = apply_char_sub_col(&g, 0, CharSubFamily::Apostrophe, "\u{2019}").unwrap();
        assert_eq!(ch_ap, 1);
        assert_eq!(norm_ap[0], CellValue::string("it\u{2019}s \u{2014} fine\u{200B}"));

        let (stripped, ch_inv) = apply_char_sub_col(&g, 0, CharSubFamily::Invisible, "").unwrap();
        assert_eq!(ch_inv, 1);
        assert_eq!(stripped[0], CellValue::string("it's \u{2014} fine"));

        let el = profile_col_char_subs(&g, 0, CharSubFamily::Ellipsis).unwrap();
        assert!(el.is_mixed);
        let (norm_el, ch_el) = apply_char_sub_col(&g, 0, CharSubFamily::Ellipsis, "\u{2026}").unwrap();
        assert_eq!(ch_el, 1);
        assert_eq!(norm_el[1], CellValue::string("it\u{2019}s - okay\u{2026}"));
    }

    // Converts straight and mixed quotes into paired typographic delimiters.
    #[test]
    fn paired_quotes_styles() {
        assert_eq!(apply_paired_quotes("\"hi\"", QuotePairStyle::CurlyEn), "\u{201C}hi\u{201D}");
        assert_eq!(apply_paired_quotes("\"hi\"", QuotePairStyle::Guillemet), "\u{00AB}hi\u{00BB}");
        assert_eq!(apply_paired_quotes("\u{201C}hi\u{201D}", QuotePairStyle::Straight), "\"hi\"");
        assert_eq!(apply_paired_quotes("\u{00AB}hi\u{00BB}", QuotePairStyle::CornerCjk), "\u{300C}hi\u{300D}");
        let g = mk_grid("t", vec![CellValue::string("\"a\""), CellValue::string("plain")]);
        let (vals, changed) = apply_paired_quotes_col(&g, 0, QuotePairStyle::CurlyEn).unwrap();
        assert_eq!(changed, 1);
        assert_eq!(vals[0], CellValue::string("\u{201C}a\u{201D}"));
    }

    // Audits and converts Classical Greek semicolon and middle dot to Unicode forms.
    #[test]
    fn policy_classical_greek_audit_apply() {
        let pol = CharPolicy::from_preset(CharPolicyPreset::ClassicalGreek);
        let g = mk_grid(
            "text",
            vec![
                CellValue::string("τί ἐστιν;"),
                CellValue::string("λόγος\u{00B7} ἀλήθεια"),
                CellValue::string("καλόν\u{037E}"),
                CellValue::Number(1.0),
            ],
        );
        let rep = audit_col_char_policy(&g, 0, &pol).unwrap();
        assert_eq!(rep.total_strings, 3);
        assert_eq!(rep.forbidden_cells, 2);
        assert_eq!(rep.pending_sub_cells, 2);
        assert!(rep.sample_offenders.contains(&"U+003B".to_string()));
        assert!(rep.sample_offenders.contains(&"U+00B7".to_string()));

        let (vals, changed) = apply_char_policy_col(&g, 0, &pol).unwrap();
        assert_eq!(changed, 2);
        assert_eq!(vals[0], CellValue::string("τί ἐστιν\u{037E}"));
        assert_eq!(vals[1], CellValue::string("λόγος\u{0387} ἀλήθεια"));
        assert_eq!(vals[2], CellValue::string("καλόν\u{037E}"));
        assert_eq!(vals[3], CellValue::Number(1.0));

        // Verify strict idempotency: re-auditing/re-applying reports 0 issues and 0 changes.
        let g_after = mk_grid("text", vals);
        let rep2 = audit_col_char_policy(&g_after, 0, &pol).unwrap();
        assert_eq!(rep2.forbidden_cells, 0);
        assert_eq!(rep2.pending_sub_cells, 0);
        assert_eq!(rep2.pending_norm_cells, 0);
        let (_, changed2) = apply_char_policy_col(&g_after, 0, &pol).unwrap();
        assert_eq!(changed2, 0);
    }

    // Audits Modern Latin and Strict ASCII presets and preserves non-ASCII flag.
    #[test]
    fn policy_latin_and_strict_ascii() {
        let latin = CharPolicy::from_preset(CharPolicyPreset::ModernLatin);
        let g = mk_grid("t", vec![CellValue::string("why\u{037E}\u{200B} cafe\u{0301}")]);
        let rep = audit_col_char_policy(&g, 0, &latin).unwrap();
        assert_eq!(rep.forbidden_cells, 1);
        assert_eq!(rep.pending_sub_cells, 1);
        assert_eq!(rep.pending_norm_cells, 1);
        let (vals, changed) = apply_char_policy_col(&g, 0, &latin).unwrap();
        assert_eq!(changed, 1);
        assert_eq!(vals[0], CellValue::string("why; caf\u{00E9}"));

        let ascii = CharPolicy::from_preset(CharPolicyPreset::StrictAscii);
        let g2 = mk_grid("t", vec![CellValue::string("\u{201C}hi\u{201D}\u{2026}\u{00A0}x")]);
        let rep2 = audit_col_char_policy(&g2, 0, &ascii).unwrap();
        assert_eq!(rep2.disallowed_cells, 1);
        assert_eq!(rep2.pending_sub_cells, 1);
        let (vals2, _) = apply_char_policy_col(&g2, 0, &ascii).unwrap();
        assert_eq!(vals2[0], CellValue::string("\"hi\"... x"));
    }

    // Checks TEI Diplomatic accepts Greek/Hebrew/Latin and flags ZWSP non-destructively.
    #[test]
    fn policy_tei_diplomatic_non_destructive() {
        let tei = CharPolicy::from_preset(CharPolicyPreset::TeiDiplomatic);
        let g = mk_grid(
            "t",
            vec![
                CellValue::string("αβγ שלום café"),
                CellValue::string("bad\u{200B}space"),
            ],
        );
        let rep = audit_col_char_policy(&g, 0, &tei).unwrap();
        assert_eq!(rep.forbidden_cells, 1);
        assert_eq!(rep.disallowed_cells, 0);
        assert_eq!(rep.pending_sub_cells, 0);
        let (vals, changed) = apply_char_policy_col(&g, 0, &tei).unwrap();
        assert_eq!(changed, 0);
        assert_eq!(vals[1], CellValue::string("bad\u{200B}space"));
    }

    // Checks Library Catalog flags controls and normalizes quotes, dashes, and NBSP.
    #[test]
    fn policy_library_catalog_preset() {
        let lib = CharPolicy::from_preset(CharPolicyPreset::LibraryCatalog);
        let g = mk_grid(
            "title",
            vec![CellValue::string("\u{201C}Book\u{201D}\u{00A0}\u{2014}\u{0007}")],
        );
        let rep = audit_col_char_policy(&g, 0, &lib).unwrap();
        assert_eq!(rep.forbidden_cells, 1);
        assert_eq!(rep.pending_sub_cells, 1);
        let (vals, changed) = apply_char_policy_col(&g, 0, &lib).unwrap();
        assert_eq!(changed, 1);
        assert_eq!(vals[0], CellValue::string("\"Book\" -\u{0007}"));
    }

    // Round-trips a CharPolicy through TSV and rejects invalid lines and oversized input.
    #[test]
    fn policy_tsv_roundtrip_and_bounds() {
        let pol = CharPolicy::from_preset(CharPolicyPreset::StrictAscii);
        let tsv = char_policy_to_tsv(&pol);
        let parsed = char_policy_from_tsv(&tsv).unwrap();
        assert_eq!(parsed.name, pol.name);
        assert_eq!(parsed.accepted_ranges, pol.accepted_ranges);
        assert_eq!(parsed.norm_form, pol.norm_form);
        assert_eq!(parsed.substitutions.len(), pol.substitutions.len());
        assert_eq!(parsed.substitutions[0].from, pol.substitutions[0].from);
        assert_eq!(parsed.substitutions[0].to, pol.substitutions[0].to);

        assert!(char_policy_from_tsv("bogus\tU+003B\tx").is_err());
        assert!(char_policy_from_tsv("accept\tU+007E\tU+0020").is_err());
        let huge = "x".repeat(MAX_POLICY_BYTES + 1);
        assert!(char_policy_from_tsv(&huge).is_err());
    }

    // Round-trips a CharPolicy through serde_json::Value and rejects bad schemas.
    #[test]
    fn policy_json_roundtrip_and_validation() {
        let pol = CharPolicy::from_preset(CharPolicyPreset::ClassicalGreek);
        let json = char_policy_to_json(&pol);
        let parsed = char_policy_from_json(&json).unwrap();
        assert_eq!(parsed, pol);

        assert!(char_policy_from_json(&serde_json::json!(42)).is_err());
        assert!(char_policy_from_json(&serde_json::json!({
            "accepted_ranges": [["U+007E", "U+0020"]]
        }))
        .is_err());
        assert!(char_policy_from_json(&serde_json::json!({
            "norm_form": "invalid"
        }))
        .is_err());
    }
}
