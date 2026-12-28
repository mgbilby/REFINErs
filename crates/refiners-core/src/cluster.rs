//! Clustering engine: key-collision keyers and nearest-neighbor
//! distances, mirroring OpenRefine's clustering (see
//! `docs/parity.md`).
//!
//! # Key-collision keyers ([`Keyer`])
//!
//! - `Fingerprint`: trim -> lowercase -> remove punctuation/control ->
//!   ASCII-fold extended Western characters -> split on whitespace ->
//!   sort tokens + dedupe -> join with single spaces. Token order is
//!   ignored, so "Cruise, Tom" and "Tom Cruise" share the key
//!   "cruise tom". A custom token separator is available via
//!   [`fingerprint_key_with_separator`] /
//!   [`cluster_column_with_separator`] (#3392).
//! - `NGramFingerprint(n)`: lowercase -> remove all non-alphanumeric
//!   characters (including whitespace) -> all n-grams over chars ->
//!   sort + dedupe -> concatenate -> ASCII-fold. `n` is clamped to at
//!   least 1. Strings shorter than `n` (#6839) fall back to the whole
//!   string as its own single gram, so they still cluster by content
//!   instead of all colliding on an empty key; a string that strips
//!   to empty still yields an empty key.
//! - `Cologne`: Cologne phonetics (Kölner Phonetik), ported from
//!   Apache Commons Codec's `ColognePhonetic` — optimized for German
//!   names; "Meier"/"Meyer"/"Maier" all key to "67".
//! - `DaitchMokotoff`: Daitch-Mokotoff Soundex, ported from Apache
//!   Commons Codec's `DaitchMokotoffSoundex` (non-branching first
//!   code, mirroring OpenRefine's `DaitchMokotoffKeyer`) — refined
//!   for Slavish and Yiddish surnames; codes are 6 digits.
//! - `BeiderMorse`: Beider-Morse phonetic matching, ported from Apache
//!   Commons Codec's `org.apache.commons.codec.language.bm` package
//!   (GENERIC name type, APPROX rules — the configuration OpenRefine's
//!   `BeiderMorseKeyer` uses), keeping the first `|`-separated phoneme
//!   of the result.
//!
//! The Cologne and Daitch-Mokotoff ports live in `crate::phonetic`
//! with the rule data in `crate::dm_rules`; the Beider-Morse port
//! lives in `crate::beider_morse` with the rule data in
//! `crate::bm_rules`. See those modules' docs for the source citations
//! and the documented deviations from the Java originals.
//!
//! Documented deviations from OpenRefine:
//! - "Remove punctuation/control" keeps only alphanumeric and
//!   whitespace characters. This is stricter than OpenRefine, which
//!   removes only Unicode \p{P}/\p{C} and therefore keeps some symbol
//!   characters (e.g. `$`, `+`) that this port removes.
//! - ASCII folding uses the documented table in `fold_char` rather
//!   than full Unicode NFD decomposition (OpenRefine uses Java's
//!   Normalizer).
//! - n-grams are taken over Unicode scalar values; the JVM uses
//!   UTF-16 code units (identical for BMP characters).
//! - No crate is used for the keyers: the fingerprint pipelines are
//!   OpenRefine-specific string logic with no well-maintained crate
//!   equivalent, and the phonetic algorithms are hand-rolled ports of
//!   the Apache Commons Codec Java implementations (the
//!   `cologne_phonetics` crate was audited and rejected: a single
//!   0.1.0 release, unmaintained for ~2 years; no crate covers
//!   Daitch-Mokotoff). `strsim` is used for the distance functions
//!   instead.
//!
//! # Nearest-neighbor clustering ([`cluster_column_knn`])
//!
//! Values are preprocessed (trim -> remove punctuation/control ->
//! collapse whitespace -> lowercase; no ASCII folding, matching
//! OpenRefine's Levenshtein preprocessing), blocked by the first
//! `block_size` chars of the preprocessed value, compared pairwise
//! within blocks, and linked when `distance <= max_distance`. Linked
//! pairs are merged transitively with union-find, so a chain of
//! similar values forms one cluster even when the endpoints are not
//! directly similar. Only multi-member clusters are returned: a
//! singleton matched nothing.
//!
//! Documented deviations from OpenRefine:
//! - Blocking uses the first `block_size` chars; OpenRefine blocks on
//!   shared substrings anywhere in the value. `block_size == 0`
//!   disables blocking (a single block with all values).
//! - [`Distance::distance`] returns 0.0 for identical inputs and
//!   values in [0, 1]: Levenshtein is the normalized edit distance
//!   (`1 - strsim::normalized_levenshtein`), JaroWinkler and
//!   SorensenDice are `1 - similarity`. SorensenDice needs inputs of
//!   length >= 2 to discriminate (strsim returns 0 similarity for
//!   shorter unequal inputs) and ignores whitespace (strsim behavior).
//!
//! # kNN implementation notes (performance)
//!
//! The pairwise loop is optimized per profiling (the per-pair strsim
//! calls were the bottleneck at ~n²/2 pairs): items are deduplicated
//! by processed value (identical values link at distance 0 and are
//! unioned directly, so only distinct values enter the pairwise
//! loop), the Levenshtein path uses an exact length pre-filter plus a
//! banded DP with early abandon over a reusable workspace, and chars
//! are precomputed once per distinct value. All optimizations are
//! exact — they only skip work whose outcome is already determined —
//! pinned by the differential test `knn_optimized_matches_reference`
//! against a reference all-pairs implementation. Composite-key
//! blocking is deliberately NOT changed: any change to which pairs
//! are compared alters user-visible recall (pinned by
//! `knn_blocking_can_hide_matches`) and needs an explicit ruling.
//!
//! # Cell handling
//!
//! The clustering functions skip blank cells (null or empty string,
//! per [`crate::value::CellValue::is_blank`]); every other value —
//! strings, numbers, booleans, dates, errors — is clustered by its
//! export-text rendering ([`crate::value::CellValue`]'s `Display`),
//! so a `Number(1.0)` and a `String("1")` collide. Whitespace-only
//! strings are not blank and produce an empty fingerprint key.
//!
//! REFINErs extensions (beyond master parity, documented as such):
//! [`cluster_columns`] clusters values across multiple columns
//! (#2074), and [`cluster_column_with_separator`] /
//! [`fingerprint_key_with_separator`] allow custom token separators
//! (#3392).
//!
//! # Adopted external crates
//!
//! - Phonetic keyer Metaphone3 ([`Keyer::Metaphone3`]): implemented on
//!   the `metaphone3` crate instead of a hand-rolled port of
//!   OpenRefine's bundled Metaphone3.java —
//!   project policy prefers maintained crates (marcrs precedent).
//!   Caveats: port-of-a-port chain (Java → Go → Rust), single
//!   maintainer, US-centric corpora (non-English untested); fallback
//!   if the crate becomes unavailable is vendoring the MIT-licensed
//!   source (dual attribution MIT kakserpom + BSD-3-Clause Lawrence
//!   Philips 2010, see THIRD-PARTY-NOTICES).
//!
//! # Deferred (documented)
//!
//! - PPM distance (SIMILE Vicino): deferred. OpenRefine wraps
//!   Vicino's `PPMDistance` (`VicinoDistance`): `d(x,y) =
//!   10 * ((d2(x,y) + d2(y,x)) / (d2(x,x) + d2(y,y)) - 1)` where
//!   `d2(x,y)` is the byte length of the order-8 PPM arithmetic
//!   coding of `x+y` (the `com.colloquial.arithcode` library,
//!   arithcode-1.2: `PPMModel`/`PPMNode` context modeling plus a
//!   bit-exact `ArithEncoder`, ~1,500 lines of Java). Two blockers:
//!   (a) the arithmetic coder must reproduce Java's exact compressed
//!   byte lengths (int-overflow and rounding semantics), and no
//!   known-answer vectors exist upstream (Vicino ships no tests;
//!   OpenRefine's `DistanceTests` does not cover PPM), so the port
//!   cannot be validated without a JVM reference run; (b) `d()` is
//!   0 for identical inputs but NOT bounded to [0, 1], unlike the
//!   [`Distance`] contract, so it needs a separate API or a
//!   documented normalization decision. Should land as its own
//!   change with build verification and vectors generated from a
//!   JVM reference run.
//! - Custom user-defined keyer/distance functions (GREL-based):
//!   a later phase, once expression evaluation can call back into
//!   clustering.

use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;
use std::collections::HashMap;

/// A key-collision keyer: maps a value to a collision key; values
/// with equal keys form a cluster.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keyer {
    /// Token-sort fingerprint (order-insensitive).
    #[default]
    Fingerprint,
    /// N-gram fingerprint with the given n (clamped to >= 1).
    NGramFingerprint(usize),
    /// Cologne phonetics (Kölner Phonetik), ported from Apache
    /// Commons Codec; optimized for German names.
    Cologne,
    /// Daitch-Mokotoff Soundex (non-branching first code), ported
    /// from Apache Commons Codec; refined for Slavish/Yiddish names.
    DaitchMokotoff,
    /// Beider-Morse phonetic matching (GENERIC name type, APPROX
    /// rules, first `|`-separated phoneme), ported from Apache
    /// Commons Codec's `bm` package; mirrors OpenRefine's
    /// `BeiderMorseKeyer`.
    BeiderMorse,
    /// Metaphone 3 phonetic matching via the `metaphone3` crate
    /// (preferred maintained crate; see `CONTRIBUTING.md`). Mirrors
    /// OpenRefine's `Metaphone3Keyer`: DEFAULT settings (its
    /// SetEncodeVowels / SetEncodeExact calls are commented out
    /// upstream) and the PRIMARY key only (`GetMetaph`).
    ///
    /// Crate caveats: port-of-a-port chain
    /// (Lawrence Philips' Java Metaphone3 → Go → Rust), single
    /// maintainer, US-centric evaluation corpora (non-English
    /// untested). Verified against all 13 OpenRefine
    /// Metaphone3Tests.java vectors and 427K+ word corpora across 4
    /// modes; wasm32-clean, MIT. Fallback if the crate becomes
    /// unavailable: vendor the MIT-licensed source (dual attribution
    /// MIT kakserpom + BSD-3-Clause Lawrence Philips 2010, see
    /// THIRD-PARTY-NOTICES).
    Metaphone3,
}

impl Keyer {
    /// Computes the collision key of `value`.
    pub fn key(&self, value: &str) -> String {
        match self {
            Keyer::Fingerprint => fingerprint_key(value),
            Keyer::NGramFingerprint(n) => ngram_key(value, (*n).max(1)),
            Keyer::Cologne => crate::phonetic::cologne_phonetic(value),
            Keyer::DaitchMokotoff => crate::phonetic::daitch_mokotoff_encode(value),
            Keyer::BeiderMorse => crate::beider_morse::beider_morse_encode(value),
            Keyer::Metaphone3 => {
                // Default settings + primary key only, exactly like
                // OpenRefine's Metaphone3Keyer (SetEncodeVowels /
                // SetEncodeExact commented out upstream; returns
                // GetMetaph). The crate's new() defaults match
                // (encode_vowels = encode_exact = false) and encode()
                // returns (primary, secondary).
                let mut encoder = metaphone3::Metaphone3::new();
                let (primary, _alternate) = encoder.encode(value);
                // The crate returns SmartString; the Keyer interface
                // returns String (smartstring derefs to str).
                primary.to_string()
            }
        }
    }

    /// The encoding name accepted by GREL's `phonetic` function for
    /// this keyer, or None for the non-phonetic keyers.
    pub fn phonetic_name(&self) -> Option<&'static str> {
        match self {
            Keyer::Fingerprint | Keyer::NGramFingerprint(_) => None,
            Keyer::Cologne => Some("cologne"),
            Keyer::DaitchMokotoff => Some("daitch-mokotoff"),
            Keyer::BeiderMorse => Some("beider-morse"),
            Keyer::Metaphone3 => Some("metaphone3"),
        }
    }

    /// Resolves a GREL `phonetic` encoding name to a keyer.
    /// Accepted names (case-insensitive): `cologne`,
    /// `daitch-mokotoff`, `beider-morse`, `metaphone3` (master's
    /// keyer name strings, from OpenRefine's translation-en.json
    /// `clustering-keyers/*` keys).
    pub fn from_phonetic_name(name: &str) -> Option<Keyer> {
        match name.to_ascii_lowercase().as_str() {
            "cologne" => Some(Keyer::Cologne),
            "daitch-mokotoff" => Some(Keyer::DaitchMokotoff),
            "beider-morse" => Some(Keyer::BeiderMorse),
            "metaphone3" => Some(Keyer::Metaphone3),
            _ => None,
        }
    }
}

/// A string distance for nearest-neighbor clustering, wrapping
/// `strsim`. [`Distance::distance`] returns 0.0 for identical inputs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Distance {
    /// Normalized Levenshtein edit distance.
    Levenshtein,
    /// 1 - Jaro-Winkler similarity.
    JaroWinkler,
    /// 1 - Sorensen-Dice similarity (bigram-based).
    SorensenDice,
}

impl Distance {
    /// Returns the distance between `a` and `b` in [0, 1]; 0.0 means
    /// identical inputs.
    pub fn distance(&self, a: &str, b: &str) -> f64 {
        let similarity = match self {
            Distance::Levenshtein => strsim::normalized_levenshtein(a, b),
            Distance::JaroWinkler => strsim::jaro_winkler(a, b),
            Distance::SorensenDice => strsim::sorensen_dice(a, b),
        };
        1.0 - similarity
    }
}

/// The Levenshtein edit distance between `a` and `b` as OpenRefine's
/// GREL `levenshteinDistance` computes it: both inputs are first
/// preprocessed (trim -> remove punctuation/control -> collapse
/// whitespace -> lowercase, see `preprocess`) and the raw number of
/// single-character insertions, deletions or substitutions is
/// returned (backed by `strsim`). Example: `levenshtein_distance(
/// "New York", "newyork")` is 1, matching OpenRefine's documented
/// example. This differs from [`Distance::Levenshtein`], which is
/// normalized to [0, 1] for kNN clustering.
pub fn levenshtein_distance(a: &str, b: &str) -> usize {
    strsim::levenshtein(&preprocess(a), &preprocess(b))
}

/// One cluster of similar values.
#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    /// The collision key (key-collision clustering) or the
    /// representative value (nearest-neighbor clustering, which has no
    /// collision key).
    pub key: String,
    /// The member values as (row index, original value), in row order.
    pub members: Vec<(usize, String)>,
    /// The chosen common value: the member value with the highest
    /// occurrence count, ties broken by earliest row order (mirrors
    /// OpenRefine's most-frequent-value choice).
    pub representative: String,
}

/// Clusters a column by key collision.
///
/// Returns **all** clusters, including singletons — callers filter to
/// multi-value clusters as needed (documented choice; the OpenRefine
/// UI hides singletons but the data is useful to callers). Clusters
/// are sorted by member count descending, then key ascending. Blank
/// cells are skipped; see the module docs for cell handling.
pub fn cluster_column(
    grid: &Grid,
    col: usize,
    keyer: &Keyer,
) -> Result<Vec<Cluster>, RefineError> {
    cluster_column_by(grid, col, &|value| keyer.key(value))
}

/// Clusters a column by fingerprint key collision with a custom token
/// separator (#3392): like [`cluster_column`] with
/// [`Keyer::Fingerprint`], but tokens are split on `separator`
/// instead of whitespace — e.g. separator ',' clusters "Smith, John"
/// with "John, Smith". See [`fingerprint_key_with_separator`] for the
/// exact tokenization semantics. UI wiring is a later batch; this is
/// the core API.
pub fn cluster_column_with_separator(
    grid: &Grid,
    col: usize,
    separator: char,
) -> Result<Vec<Cluster>, RefineError> {
    cluster_column_by(grid, col, &|value| {
        fingerprint_key_with_separator(value, separator)
    })
}

/// Shared grouping tail of the key-collision clusterers: groups
/// non-blank cells by the key computed by `key_of`, then builds and
/// sorts the clusters (member count descending, then key ascending).
fn cluster_column_by(
    grid: &Grid,
    col: usize,
    key_of: &dyn Fn(&str) -> String,
) -> Result<Vec<Cluster>, RefineError> {
    check_column(grid, col)?;
    let mut groups: HashMap<String, Vec<(usize, String)>> = HashMap::new();
    for (row_index, row) in grid.rows().iter().enumerate() {
        let cell = row.get(col).expect("row width invariant");
        if cell.is_blank() {
            continue;
        }
        let text = cell.value().to_string();
        let key = key_of(&text);
        groups.entry(key).or_default().push((row_index, text));
    }
    let mut clusters: Vec<Cluster> = groups
        .into_iter()
        .map(|(key, members)| {
            let rep = representative(&members);
            Cluster {
                key,
                members,
                representative: rep,
            }
        })
        .collect();
    clusters.sort_by(|a, b| {
        b.members
            .len()
            .cmp(&a.members.len())
            .then_with(|| a.key.cmp(&b.key))
    });
    Ok(clusters)
}

/// Clusters a column by nearest-neighbor distance with blocking.
///
/// Values are preprocessed and blocked by their first `block_size`
/// chars (`block_size == 0` disables blocking); pairs within a block
/// whose [`Distance::distance`] is `<= max_distance` are linked and
/// merged transitively (union-find). Only clusters with at least two
/// members are returned, sorted by member count descending, then
/// representative ascending. Blank cells are skipped; see the module
/// docs for preprocessing and blocking deviations.
pub fn cluster_column_knn(
    grid: &Grid,
    col: usize,
    distance: &Distance,
    max_distance: f64,
    block_size: usize,
) -> Result<Vec<Cluster>, RefineError> {
    check_column(grid, col)?;

    // Distances lie in [0, 1], so a negative threshold links nothing
    // (the pairwise comparison could never succeed).
    if max_distance < 0.0 {
        return Ok(Vec::new());
    }

    struct Item {
        row: usize,
        original: String,
    }

    // Items are deduplicated by processed value: identical processed
    // values are at distance 0 for every distance function (verified
    // against strsim 0.11 — normalized_levenshtein, jaro_winkler and
    // sorensen_dice all return similarity 1.0 for equal inputs,
    // including two empty strings) and therefore always link, so they
    // are unioned directly and only one representative per distinct
    // value enters the pairwise distance loop. On dirty columns this
    // removes 10-1000x of the pairs.
    let mut items: Vec<Item> = Vec::new();
    let mut values: Vec<KnnValue> = Vec::new();
    let mut by_processed: HashMap<String, usize> = HashMap::new();
    for (row_index, row) in grid.rows().iter().enumerate() {
        let cell = row.get(col).expect("row width invariant");
        if cell.is_blank() {
            continue;
        }
        let original = cell.value().to_string();
        let processed = preprocess(&original);
        let value_index = match by_processed.get(processed.as_str()) {
            Some(&index) => index,
            None => {
                let index = values.len();
                let block: String = if block_size == 0 {
                    String::new()
                } else {
                    processed.chars().take(block_size).collect()
                };
                // Char count and chars are precomputed once per
                // distinct value (strsim re-counts per call).
                let chars: Vec<char> = processed.chars().collect();
                by_processed.insert(processed.clone(), index);
                values.push(KnnValue {
                    processed,
                    chars,
                    block,
                    members: Vec::new(),
                });
                index
            }
        };
        values[value_index].members.push(items.len());
        items.push(Item {
            row: row_index,
            original,
        });
    }

    // Union-find over item indices.
    fn find(parent: &mut [usize], x: usize) -> usize {
        let mut root = x;
        while parent[root] != root {
            root = parent[root];
        }
        let mut cur = x;
        while parent[cur] != root {
            let next = parent[cur];
            parent[cur] = root;
            cur = next;
        }
        root
    }

    let n = items.len();
    let mut parent: Vec<usize> = (0..n).collect();

    // Identical processed values link at distance 0; gate on
    // `max_distance >= 0.0` so a NaN threshold still links nothing,
    // exactly like the pairwise comparison did (NaN comparisons are
    // false; -0.0 >= 0.0 holds and 0.0 <= -0.0 holds, matching the
    // original comparison semantics).
    if max_distance >= 0.0 {
        for value in &values {
            for &member in value.members.iter().skip(1) {
                let ra = find(&mut parent, value.members[0]);
                let rb = find(&mut parent, member);
                if ra != rb {
                    parent[ra] = rb;
                }
            }
        }
    }

    // Pairwise loop over DISTINCT values within each block. Linking
    // two values unions their representative items; since each
    // value's members are already unioned together and the distance
    // depends only on the processed strings, this yields exactly the
    // same components as the previous all-item-pairs loop.
    let mut blocks: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, value) in values.iter().enumerate() {
        blocks.entry(value.block.as_str()).or_default().push(index);
    }
    let max_chars = values.iter().map(|v| v.chars.len()).max().unwrap_or(0);
    let mut workspace = LevWorkspace::with_capacity(max_chars + 1);
    for indices in blocks.values() {
        for a in 0..indices.len() {
            for b in (a + 1)..indices.len() {
                let (va, vb) = (indices[a], indices[b]);
                if knn_pair_links(distance, &values[va], &values[vb], max_distance, &mut workspace)
                {
                    let ra = find(&mut parent, values[va].members[0]);
                    let rb = find(&mut parent, values[vb].members[0]);
                    if ra != rb {
                        parent[ra] = rb;
                    }
                }
            }
        }
    }

    let mut components: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let root = find(&mut parent, i);
        components.entry(root).or_default().push(i);
    }

    let mut clusters: Vec<Cluster> = Vec::new();
    for indices in components.values() {
        if indices.len() < 2 {
            continue;
        }
        let mut members: Vec<(usize, String)> = indices
            .iter()
            .map(|&i| (items[i].row, items[i].original.clone()))
            .collect();
        members.sort_by_key(|(row, _)| *row);
        let rep = representative(&members);
        clusters.push(Cluster {
            key: rep.clone(),
            members,
            representative: rep,
        });
    }
    clusters.sort_by(|a, b| {
        b.members
            .len()
            .cmp(&a.members.len())
            .then_with(|| a.representative.cmp(&b.representative))
    });
    Ok(clusters)
}

// ----- kNN performance helpers (profiling-driven optimizations) -----
//
// The optimizations are exact: they only skip work whose outcome is
// already determined, so `cluster_column_knn` returns byte-identical
// clusters to the original all-pairs strsim loop (pinned by the
// differential test `knn_optimized_matches_reference`).

/// One distinct preprocessed value in [`cluster_column_knn`], with its
/// chars precomputed once and the item indices that share it.
struct KnnValue {
    /// The preprocessed value (the string the distances compare).
    processed: String,
    /// The value's chars, precomputed once (strsim re-counts per call).
    chars: Vec<char>,
    /// The blocking key (first `block_size` chars, or "" when
    /// blocking is disabled).
    block: String,
    /// Indices into the item list of the rows holding this value.
    members: Vec<usize>,
}

/// Sentinel for out-of-band cells in [`banded_levenshtein`]; small
/// enough that adding 1 never overflows.
const BAND_INF: usize = usize::MAX / 4;

/// Reusable DP workspace for [`banded_levenshtein`], allocated once
/// per [`cluster_column_knn`] call instead of per pair (strsim
/// allocates its cache per call).
struct LevWorkspace {
    prev: Vec<usize>,
    cur: Vec<usize>,
}

impl LevWorkspace {
    fn with_capacity(width: usize) -> Self {
        Self {
            prev: vec![BAND_INF; width],
            cur: vec![BAND_INF; width],
        }
    }
}

/// The distance [`Distance::Levenshtein`] computes for a pair whose
/// edit distance is `lev` and whose longer input has `max_len`
/// chars — replicating strsim 0.11's `normalized_levenshtein`
/// expression (`1.0 - lev / max_len`, with its both-empty early
/// return) and [`Distance::distance`]'s `1.0 - similarity`, so link
/// decisions are bit-identical to the strsim-based path.
fn normalized_levenshtein_distance(lev: usize, max_len: usize) -> f64 {
    if max_len == 0 {
        // Both inputs empty: strsim returns similarity 1.0.
        return 0.0;
    }
    let similarity = 1.0 - (lev as f64) / (max_len as f64);
    1.0 - similarity
}

/// The largest edit distance that can still link at `max_distance`
/// for inputs whose longer side has `max_len` chars. The distance is
/// monotonically non-decreasing in the edit distance (IEEE division
/// by a positive constant and subtraction are monotonic), so the
/// threshold is found by binary search.
fn max_linking_levenshtein(max_len: usize, max_distance: f64) -> usize {
    if normalized_levenshtein_distance(max_len, max_len) <= max_distance {
        return max_len;
    }
    let mut lo = 0usize;
    let mut hi = max_len;
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if normalized_levenshtein_distance(mid, max_len) <= max_distance {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Banded Levenshtein over char slices with early abandon.
///
/// Returns the exact edit distance when it is `<= k`; otherwise
/// returns a value `> k` (possibly early-abandoned). Each row `i`
/// only computes columns `j` with `|i - j| <= k`: any edit path
/// costing `<= k` stays inside that band (its cells satisfy
/// `|i - j| <=` insertions+deletions so far `<= k`), so the result is
/// exact whenever it is `<= k`, and a row whose minimum exceeds `k`
/// proves the distance is `> k` (every path crosses that row).
/// `workspace` is reused across calls; out-of-band cells read as
/// [`BAND_INF`] via explicit boundary writes (stale workspace data
/// must never be read).
fn banded_levenshtein(a: &[char], b: &[char], k: usize, workspace: &mut LevWorkspace) -> usize {
    let (a, b) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let n = a.len();
    let m = b.len();
    // The edit distance is at least the length difference; this also
    // guarantees the final cell (n, m) lies inside the last row's
    // band, so `prev[m]` is always freshly written.
    if m - n > k {
        return k + 1;
    }
    let prev = &mut workspace.prev;
    let cur = &mut workspace.cur;
    prev.resize(m + 1, BAND_INF);
    cur.resize(m + 1, BAND_INF);
    // Row 0: D[0][j] = j inside the band, INF outside.
    prev.fill(BAND_INF);
    for (j, slot) in prev.iter_mut().enumerate().take(m.min(k) + 1) {
        *slot = j;
    }
    for i in 1..=n {
        let j_lo = i.saturating_sub(k);
        let j_hi = (i + k).min(m);
        // Boundary discipline: cells read this row but not written in
        // the previous row must read as INF (they may hold stale
        // workspace data from earlier calls).
        if j_lo > 0 {
            cur[j_lo - 1] = BAND_INF;
        }
        if i + k <= m {
            prev[i + k] = BAND_INF;
        }
        let mut row_min = BAND_INF;
        if j_lo == 0 {
            // Column 0 is in band only when i <= k: D[i][0] = i.
            cur[0] = i;
            row_min = i;
        }
        for j in j_lo.max(1)..=j_hi {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let best = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            cur[j] = best;
            if best < row_min {
                row_min = best;
            }
        }
        if row_min > k {
            return k + 1;
        }
        std::mem::swap(prev, cur);
    }
    prev[m]
}

/// The link decision for one pair of distinct values.
///
/// The Levenshtein path is exact versus the strsim path: the length
/// pre-filter uses `lev >= |len a - len b|`, the banded DP is exact
/// whenever the distance is `<= k`, and the final comparison
/// replicates strsim's f64 expression bit-for-bit. JaroWinkler and
/// SorensenDice have no exact cheap rejections, so they keep the
/// strsim call (the dedupe still removes most pairs).
fn knn_pair_links(
    distance: &Distance,
    a: &KnnValue,
    b: &KnnValue,
    max_distance: f64,
    workspace: &mut LevWorkspace,
) -> bool {
    match distance {
        Distance::Levenshtein => {
            let max_len = a.chars.len().max(b.chars.len());
            let k = max_linking_levenshtein(max_len, max_distance);
            if a.chars.len().abs_diff(b.chars.len()) > k {
                // lev >= the length difference > k: cannot link.
                return false;
            }
            let lev = banded_levenshtein(&a.chars, &b.chars, k, workspace);
            if lev > k {
                return false;
            }
            normalized_levenshtein_distance(lev, max_len) <= max_distance
        }
        other => other.distance(&a.processed, &b.processed) <= max_distance,
    }
}

/// One cell reference in a multi-column cluster (#2074).
#[derive(Clone, Debug, PartialEq)]
pub struct ClusterCell {
    /// 0-based row index.
    pub row: usize,
    /// 0-based column index.
    pub col: usize,
    /// The cell's original value text.
    pub value: String,
}

/// One cluster spanning multiple columns (#2074), computed by
/// [`cluster_columns`].
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnCluster {
    /// The collision key shared by the members.
    pub key: String,
    /// The member cells as (row, col, value) triples, in row then
    /// column order.
    pub members: Vec<ClusterCell>,
    /// The most frequent member value, ties broken by earliest
    /// (row, column) order (mirrors [`Cluster::representative`]).
    pub representative: String,
}

/// Clusters values across several columns (#2074) — a REFINErs
/// extension beyond OpenRefine master parity. Like [`cluster_column`]
/// but the candidate values are gathered from every listed column, so
/// equal-key values in DIFFERENT columns cluster together. Blank
/// cells are skipped; only clusters with at least two members are
/// returned, sorted by member count descending then key ascending.
/// `cols` must be non-empty, in bounds, and free of duplicates.
pub fn cluster_columns(
    grid: &Grid,
    cols: &[usize],
    keyer: &Keyer,
) -> Result<Vec<ColumnCluster>, RefineError> {
    if cols.is_empty() {
        return Err(RefineError::Expression(
            "clustering requires at least one column".to_string(),
        ));
    }
    let width = grid.column_model().len();
    let mut seen = std::collections::HashSet::new();
    for &col in cols {
        if col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
        }
        if !seen.insert(col) {
            return Err(RefineError::Expression(format!(
                "column {col} is listed twice"
            )));
        }
    }
    let mut groups: HashMap<String, Vec<ClusterCell>> = HashMap::new();
    for (row_index, row) in grid.rows().iter().enumerate() {
        for &col in cols {
            let cell = row.get(col).expect("row width invariant");
            if cell.is_blank() {
                continue;
            }
            let text = cell.value().to_string();
            let key = keyer.key(&text);
            groups.entry(key).or_default().push(ClusterCell {
                row: row_index,
                col,
                value: text,
            });
        }
    }
    let mut clusters: Vec<ColumnCluster> = groups
        .into_iter()
        .map(|(key, mut members)| {
            members.sort_by_key(|m| (m.row, m.col));
            // Reuse the most-frequent-value choice over the sorted
            // members (index order = row, then column order).
            let indexed: Vec<(usize, String)> = members
                .iter()
                .enumerate()
                .map(|(i, m)| (i, m.value.clone()))
                .collect();
            let rep = representative(&indexed);
            ColumnCluster {
                key,
                members,
                representative: rep,
            }
        })
        .collect();
    clusters.retain(|c| c.members.len() >= 2);
    clusters.sort_by(|a, b| {
        b.members
            .len()
            .cmp(&a.members.len())
            .then_with(|| a.key.cmp(&b.key))
    });
    Ok(clusters)
}

/// Computes the cell edits needed to merge `cluster` to its
/// representative value: one `(row index, new value)` pair per member
/// cell that does not already hold the representative text.
///
/// This is a pure function — it applies nothing; the UI/history layer
/// decides when and how to apply the returned edits (each edit replaces
/// the cell at `(row index, col)` with a string cell holding the
/// representative). The **current** cell state is authoritative:
/// members are matched to cells by row index, blank cells (per
/// [`CellValue::is_blank`]) are skipped, and cells whose current text
/// already equals `cluster.representative` need no edit. Members whose
/// row index is out of range for `grid` are an error (clusters are
/// computed from a grid, so this only happens if the grid changed
/// between clustering and merging).
pub fn merge_cluster_edits(
    grid: &Grid,
    col: usize,
    cluster: &Cluster,
) -> Result<Vec<(usize, CellValue)>, RefineError> {
    check_column(grid, col)?;
    let mut edits = Vec::new();
    for (row_index, _) in &cluster.members {
        let row = grid.rows().get(*row_index).ok_or(
            RefineError::RowIndexOutOfBounds {
                index: *row_index,
                len: grid.rows().len(),
            },
        )?;
        let cell = row.get(col).expect("row width invariant");
        if cell.is_blank() {
            continue;
        }
        if cell.value().to_string() == cluster.representative {
            continue;
        }
        edits.push((
            *row_index,
            CellValue::string(cluster.representative.clone()),
        ));
    }
    Ok(edits)
}

fn check_column(grid: &Grid, col: usize) -> Result<(), RefineError> {
    let len = grid.column_model().len();
    if col >= len {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len });
    }
    Ok(())
}

/// The cluster representative: the member value with the highest
/// occurrence count; ties keep the earliest row (members are in row
/// order and only strictly higher counts replace the current best).
fn representative(members: &[(usize, String)]) -> String {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (_, value) in members {
        *counts.entry(value.as_str()).or_insert(0) += 1;
    }
    let mut best_value: &str = "";
    let mut best_count = 0;
    for (_, value) in members {
        let count = counts[value.as_str()];
        if count > best_count {
            best_count = count;
            best_value = value.as_str();
        }
    }
    best_value.to_string()
}

/// Fingerprint pipeline: trim -> lowercase -> remove
/// punctuation/control -> ASCII-fold -> split on whitespace -> sort +
/// dedupe tokens -> join with single spaces.
fn fingerprint_key(value: &str) -> String {
    let lowered = value.trim().to_lowercase();
    let stripped = strip_punct_control(&lowered);
    let folded = fold_ascii(&stripped);
    let mut tokens: Vec<&str> = folded.split_whitespace().collect();
    tokens.sort_unstable();
    tokens.dedup();
    tokens.join(" ")
}

/// The fingerprint key with a custom token separator (#3392).
///
/// Like `fingerprint_key` (trim -> lowercase -> remove
/// punctuation/control -> ASCII-fold -> sort + dedupe tokens -> join
/// with single spaces), except tokens are split on `separator`
/// instead of whitespace, and the split happens BEFORE punctuation
/// stripping so punctuation separators (',', ';', ...) survive to
/// split on. Each token is then stripped, folded and trimmed
/// individually, empty tokens are dropped, and the surviving tokens
/// are sorted, deduplicated and joined with single spaces (the same
/// canonical form as the default fingerprint).
///
/// Note the split is on the single char `separator` only — unlike the
/// default fingerprint's `split_whitespace`, other whitespace
/// (tabs, runs of spaces) does not split tokens; runs of the
/// separator produce empty tokens, which are dropped. With
/// separator ' ' and space-separated input the result matches the
/// default fingerprint.
pub fn fingerprint_key_with_separator(value: &str, separator: char) -> String {
    let lowered = value.trim().to_lowercase();
    let mut tokens: Vec<String> = Vec::new();
    for token in lowered.split(separator) {
        let stripped = strip_punct_control(token);
        let folded = fold_ascii(&stripped);
        let trimmed = folded.trim();
        if !trimmed.is_empty() {
            tokens.push(trimmed.to_string());
        }
    }
    tokens.sort_unstable();
    tokens.dedup();
    tokens.join(" ")
}

/// N-gram fingerprint pipeline: lowercase -> remove all
/// non-alphanumerics (including whitespace) -> n-grams over chars ->
/// sort + dedupe -> concatenate -> ASCII-fold (last, per OpenRefine's
/// documented order). `n` must be >= 1 (callers clamp).
fn ngram_key(value: &str, n: usize) -> String {
    let lowered = value.to_lowercase();
    let stripped: String = lowered.chars().filter(|c| c.is_alphanumeric()).collect();
    let chars: Vec<char> = stripped.chars().collect();
    let mut grams: Vec<String> = Vec::new();
    if n > chars.len() {
        // #6839: strings shorter than the gram size still cluster —
        // fall back to the whole string as its own single gram
        // instead of an empty key (an empty key made ALL short
        // strings collide with each other in one false cluster).
        // An empty stripped string yields an empty gram, hence an
        // empty key, exactly as before.
        grams.push(stripped.clone());
    } else {
        for i in 0..=(chars.len() - n) {
            grams.push(chars[i..i + n].iter().collect());
        }
    }
    grams.sort_unstable();
    grams.dedup();
    fold_ascii(&grams.concat())
}

/// kNN preprocessing: trim -> remove punctuation/control -> collapse
/// whitespace -> lowercase. No ASCII folding (matching OpenRefine's
/// Levenshtein preprocessing).
fn preprocess(s: &str) -> String {
    let stripped = strip_punct_control(s.trim());
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.to_lowercase()
}

/// Removes punctuation, symbols and control characters, keeping
/// alphanumeric characters and whitespace (documented simplification
/// of OpenRefine's Unicode \p{P}/\p{C} removal).
fn strip_punct_control(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect()
}

/// Folds common extended Western (Latin) characters to ASCII using
/// the table in [`fold_char`]; other characters pass through.
fn fold_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match fold_char(c) {
            Some(replacement) => out.push_str(replacement),
            None => out.push(c),
        }
    }
    out
}

/// The ASCII-folding table for common extended Western characters.
/// Keyers apply folding to lowercased text; uppercase variants are
/// included so the table is total for direct use. This is a
/// documented subset, not full Unicode NFD decomposition.
fn fold_char(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ƒ' => "f",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĳ' => "ij",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' => "n",
        'ò' | 'ó' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ț' | 'ŧ' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'þ' => "th",
        'À' | 'Á' | 'Â' | 'Ä' | 'Ã' | 'Å' | 'Ā' | 'Ă' | 'Ą' => "a",
        'Æ' => "ae",
        'Ç' | 'Ć' | 'Č' | 'Ĉ' | 'Ċ' => "c",
        'Ď' | 'Đ' | 'Ð' => "d",
        'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ĕ' | 'Ė' | 'Ę' | 'Ě' => "e",
        'Ĝ' | 'Ğ' | 'Ġ' | 'Ģ' => "g",
        'Ĥ' | 'Ħ' => "h",
        'Ì' | 'Í' | 'Î' | 'Ï' | 'Ĩ' | 'Ī' | 'Ĭ' | 'Į' | 'İ' => "i",
        'Ĳ' => "ij",
        'Ĵ' => "j",
        'Ķ' => "k",
        'Ĺ' | 'Ļ' | 'Ľ' | 'Ŀ' | 'Ł' => "l",
        'Ñ' | 'Ń' | 'Ņ' | 'Ň' => "n",
        'Ò' | 'Ó' | 'Ô' | 'Ö' | 'Õ' | 'Ø' | 'Ō' | 'Ŏ' | 'Ő' => "o",
        'Œ' => "oe",
        'Ŕ' | 'Ŗ' | 'Ř' => "r",
        'Ś' | 'Ŝ' | 'Ş' | 'Š' | 'Ș' => "s",
        'Ţ' | 'Ť' | 'Ț' | 'Ŧ' => "t",
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ũ' | 'Ū' | 'Ŭ' | 'Ů' | 'Ű' | 'Ų' => "u",
        'Ŵ' => "w",
        'Ý' | 'Ÿ' | 'Ŷ' => "y",
        'Ź' | 'Ż' | 'Ž' => "z",
        'Þ' => "th",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;
    use crate::value::CellValue;

    fn grid_with(col_name: &str, values: Vec<CellValue>) -> Grid {
        let cm = ColumnModel::new(vec![col_name.to_string()]).unwrap();
        let rows = values
            .into_iter()
            .map(|v| Row::from_values(vec![v]))
            .collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    fn strings(values: &[&str]) -> Vec<CellValue> {
        values.iter().map(|v| CellValue::string(*v)).collect()
    }

    // ----- keyers ---------------------------------------------------

    #[test]
    fn fingerprint_is_order_insensitive() {
        let keyer = Keyer::Fingerprint;
        assert_eq!(keyer.key("Cruise, Tom"), "cruise tom");
        assert_eq!(keyer.key("Tom Cruise"), "cruise tom");
        assert_eq!(keyer.key("Cruise, Tom"), keyer.key("Tom Cruise"));
    }

    #[test]
    fn fingerprint_folds_extended_western_characters() {
        let keyer = Keyer::Fingerprint;
        assert_eq!(keyer.key("Gödel"), "godel");
        assert_eq!(keyer.key("Émile Zola"), "emile zola");
        assert_eq!(keyer.key("Ångström"), "angstrom");
        assert_eq!(keyer.key("Straße"), "strasse");
        assert_eq!(keyer.key("Æon"), "aeon");
    }

    #[test]
    fn fingerprint_strips_punctuation_and_collapses_whitespace() {
        let keyer = Keyer::Fingerprint;
        assert_eq!(keyer.key("  New...  York!! "), "new york");
        // Duplicate tokens are removed after sorting.
        assert_eq!(keyer.key("very very good"), "good very");
    }

    #[test]
    fn ngram_fingerprint_matches_documented_examples() {
        // From the OpenRefine clustering documentation.
        assert_eq!(Keyer::NGramFingerprint(2).key("Paris"), "arispari");
        assert_eq!(Keyer::NGramFingerprint(1).key("Paris"), "aiprs");
        assert_eq!(Keyer::NGramFingerprint(2).key("banana"), "anbana");
    }

    #[test]
    fn ngram_fingerprint_edge_cases() {
        // n is clamped to >= 1.
        assert_eq!(
            Keyer::NGramFingerprint(0).key("ab"),
            Keyer::NGramFingerprint(1).key("ab")
        );
        assert_eq!(Keyer::NGramFingerprint(1).key("ab"), "ab");
        // #6839: strings shorter than n fall back to the whole string
        // as their own gram instead of an empty key.
        assert_eq!(Keyer::NGramFingerprint(5).key("ab"), "ab");
        assert_eq!(Keyer::NGramFingerprint(2).key("a"), "a");
        // Length exactly n takes the normal path with the same result.
        assert_eq!(Keyer::NGramFingerprint(2).key("ab"), "ab");
        // Length 0 (empty or strips to empty) still yields an empty key.
        assert_eq!(Keyer::NGramFingerprint(2).key(""), "");
        assert_eq!(Keyer::NGramFingerprint(2).key("  "), "");
        assert_eq!(Keyer::NGramFingerprint(2).key("!!!"), "");
        // Whitespace and punctuation are removed before n-grams.
        assert_eq!(Keyer::NGramFingerprint(1).key("a b!"), "ab");
        // Folding happens last (documented order).
        assert_eq!(Keyer::NGramFingerprint(1).key("é"), "e");
    }

    #[test]
    fn ngram_short_strings_cluster_by_content_not_on_an_empty_key() {
        // #6839: before the fix, all strings shorter than n collided
        // on the empty key, forming one false cluster.
        let grid = grid_with("w", strings(&["a", "b", "a", "ab", "xy"]));
        let clusters =
            cluster_column(&grid, 0, &Keyer::NGramFingerprint(2)).unwrap();
        // "a" rows cluster together (key "a"); "b", "ab", "xy" are
        // distinct singletons — no false all-short-strings cluster.
        let multi: Vec<&Cluster> = clusters.iter().filter(|c| c.members.len() > 1).collect();
        assert_eq!(multi.len(), 1);
        assert_eq!(multi[0].key, "a");
        assert_eq!(
            multi[0].members,
            vec![(0, "a".to_string()), (2, "a".to_string())]
        );
        // Every value still appears in exactly one cluster.
        let total: usize = clusters.iter().map(|c| c.members.len()).sum();
        assert_eq!(total, 5);
        // kNN has no short-string exclusion: 1-char values participate
        // (only blank cells are skipped).
        let knn = cluster_column_knn(&grid, 0, &Distance::Levenshtein, 1.0, 0).unwrap();
        let knn_total: usize = knn.iter().map(|c| c.members.len()).sum();
        assert_eq!(knn_total, 5);
    }

    #[test]
    fn fingerprint_with_separator_splits_on_the_given_char() {
        // #3392: comma separator — order-insensitive token sort.
        assert_eq!(
            fingerprint_key_with_separator("Smith, John", ','),
            "john smith"
        );
        assert_eq!(
            fingerprint_key_with_separator("John, Smith", ','),
            "john smith"
        );
        // Hyphen separator keeps what the default fingerprint strips.
        assert_eq!(
            fingerprint_key_with_separator("well-known", '-'),
            "known well"
        );
        assert_eq!(fingerprint_key("well-known"), "wellknown");
        // Separator runs yield empty tokens, which are dropped; tokens
        // are trimmed individually.
        assert_eq!(fingerprint_key_with_separator("a,, b", ','), "a b");
        // Space separator on space-separated input matches the default.
        assert_eq!(
            fingerprint_key_with_separator("Cruise, Tom", ' '),
            fingerprint_key("Cruise, Tom")
        );
    }

    #[test]
    fn cluster_column_with_separator_groups_by_separator_tokens() {
        let grid = grid_with(
            "name",
            strings(&["Smith, John", "John, Smith", "Doe, Jane", "Smith John"]),
        );
        // With ',' separator the two comma variants share the key
        // "john smith"; "Smith John" (no comma) is one token
        // "smith john" — a different key.
        let clusters = cluster_column_with_separator(&grid, 0, ',').unwrap();
        let multi: Vec<&Cluster> = clusters.iter().filter(|c| c.members.len() > 1).collect();
        assert_eq!(multi.len(), 1);
        assert_eq!(multi[0].key, "john smith");
        assert_eq!(
            multi[0].members,
            vec![
                (0, "Smith, John".to_string()),
                (1, "John, Smith".to_string()),
            ]
        );
        // The default fingerprint merges all three Smith/John rows
        // (comma stripped, whitespace split).
        let default_clusters = cluster_column(&grid, 0, &Keyer::Fingerprint).unwrap();
        let default_multi: Vec<&Cluster> = default_clusters
            .iter()
            .filter(|c| c.members.len() > 1)
            .collect();
        assert_eq!(default_multi.len(), 1);
        assert_eq!(default_multi[0].members.len(), 3);
        // Bad column still rejected through the shared path.
        assert!(matches!(
            cluster_column_with_separator(&grid, 7, ',').unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 7, len: 1 }
        ));
    }

    #[test]
    fn cluster_columns_spans_multiple_columns() {
        // #2074 (REFINErs extension).
        let cm = ColumnModel::new(vec!["city".to_string(), "town".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("Paris"), CellValue::Null]),
            Row::from_values(vec![CellValue::Null, CellValue::string("paris")]),
            Row::from_values(vec![CellValue::string("Lyon"), CellValue::string("Lyon")]),
            Row::from_values(vec![CellValue::string("Nice"), CellValue::Null]),
        ];
        let g = Grid::with_rows(cm, rows).unwrap();
        let clusters = cluster_columns(&g, &[0, 1], &Keyer::Fingerprint).unwrap();
        // "Paris" (col 0 row 0) and "paris" (col 1 row 1) share the
        // fingerprint key across columns; the two "Lyon" cells cluster
        // too; "Nice" is a singleton and dropped.
        assert_eq!(clusters.len(), 2);
        assert_eq!(clusters[0].key, "lyon");
        assert_eq!(clusters[0].members.len(), 2);
        assert_eq!(clusters[1].key, "paris");
        assert_eq!(
            clusters[1].members,
            vec![
                ClusterCell { row: 0, col: 0, value: "Paris".to_string() },
                ClusterCell { row: 1, col: 1, value: "paris".to_string() },
            ]
        );
        assert_eq!(clusters[1].representative, "Paris");
        // A single-column selection finds no multi-member clusters
        // here (all col-0 values are distinct).
        assert!(cluster_columns(&g, &[0], &Keyer::Fingerprint).unwrap().is_empty());
        // Errors: empty selection, bad index, duplicate index.
        assert!(cluster_columns(&g, &[], &Keyer::Fingerprint).is_err());
        assert!(cluster_columns(&g, &[5], &Keyer::Fingerprint).is_err());
        assert!(cluster_columns(&g, &[0, 0], &Keyer::Fingerprint).is_err());
    }

    #[test]
    fn default_keyer_is_fingerprint() {
        assert_eq!(Keyer::default(), Keyer::Fingerprint);
    }

    #[test]
    fn cologne_keyer_matches_commons_codec_vectors() {
        // Vectors from Apache Commons Codec's ColognePhoneticTest
        // (full set in crate::phonetic's tests).
        let keyer = Keyer::Cologne;
        assert_eq!(keyer.key("Meier"), "67");
        assert_eq!(keyer.key("Meyer"), "67");
        assert_eq!(keyer.key("Maier"), "67");
        assert_eq!(keyer.key("schmidt"), "862");
        assert_eq!(keyer.key("müller"), "657");
        assert_eq!(keyer.key("Müller-Lüdenscheidt"), "65752682");
        // Phonetically equal names collide.
        assert_eq!(keyer.key("Meier"), keyer.key("Meyer"));
    }

    #[test]
    fn daitch_mokotoff_keyer_matches_commons_codec_vectors() {
        // Non-branching first codes from DaitchMokotoffSoundexTest.
        let keyer = Keyer::DaitchMokotoff;
        assert_eq!(keyer.key("AUERBACH"), "097400");
        assert_eq!(keyer.key("OHRBACH"), "097400");
        assert_eq!(keyer.key("LIPSHITZ"), "874400");
        assert_eq!(keyer.key("LEWINSKY"), "876450");
        assert_eq!(keyer.key("SZLAMAWICZ"), "486740");
        assert_eq!(keyer.key("Mannheim"), "665600");
        assert_eq!(keyer.key("Topf"), "370000");
        // Variant spellings collide.
        assert_eq!(keyer.key("AUERBACH"), keyer.key("OHRBACH"));
        assert_eq!(keyer.key("LEWINSKY"), keyer.key("LEVINSKI"));
    }

    #[test]
    fn phonetic_keyers_cluster_column() {
        let grid = grid_with(
            "name",
            strings(&["Meier", "Meyer", "Schmidt", "Maier", "Müller"]),
        );
        let clusters = cluster_column(&grid, 0, &Keyer::Cologne).unwrap();
        // Meier/Meyer/Maier share key "67"; Schmidt "862" and
        // Müller "657" are singletons.
        assert_eq!(clusters.len(), 3);
        assert_eq!(clusters[0].key, "67");
        assert_eq!(clusters[0].members.len(), 3);
        assert_eq!(clusters[0].representative, "Meier");
    }

    #[test]
    fn phonetic_name_resolution() {
        assert_eq!(Keyer::from_phonetic_name("cologne"), Some(Keyer::Cologne));
        assert_eq!(Keyer::from_phonetic_name("COLOGNE"), Some(Keyer::Cologne));
        assert_eq!(
            Keyer::from_phonetic_name("daitch-mokotoff"),
            Some(Keyer::DaitchMokotoff)
        );
        assert_eq!(
            Keyer::from_phonetic_name("beider-morse"),
            Some(Keyer::BeiderMorse)
        );
        assert_eq!(
            Keyer::from_phonetic_name("BEIDER-MORSE"),
            Some(Keyer::BeiderMorse)
        );
        assert_eq!(Keyer::from_phonetic_name("soundex"), None);
        assert_eq!(Keyer::Cologne.phonetic_name(), Some("cologne"));
        assert_eq!(
            Keyer::BeiderMorse.phonetic_name(),
            Some("beider-morse")
        );
        assert_eq!(Keyer::Fingerprint.phonetic_name(), None);
    }

    #[test]
    fn metaphone3_keyer_matches_openrefine_vectors() {
        // Conformance gate: all 13 vectors from OpenRefine's
        // Metaphone3Tests.java (fetched from master). The Java test
        // sets SetEncodeVowels/SetEncodeExact per vector, so the
        // vowels+exact vectors are checked against the crate in that
        // mode (with_encode_vowels/with_encode_exact builders);
        // OpenRefine's Metaphone3Keyer itself uses DEFAULT settings
        // (both setters commented out upstream) and returns the
        // primary key only — the default-mode vectors additionally
        // flow through Keyer::key directly below.
        let cases: [(&str, bool, &str, &str); 13] = [
            ("iron", false, "ARN", ""),
            ("witz", false, "TS", "FX"),
            ("", false, "", ""),
            ("VILLASENOR", true, "VALASANA", "VASANAR"),
            ("GUILLERMINA", true, "GARMANA", ""),
            ("PADILLA", true, "PADALA", "PADA"),
            ("BJORK", true, "BARK", ""),
            ("belle", true, "BAL", ""),
            ("ERICH", true, "ARAK", "ARAX"),
            ("CROCE", true, "KRAXA", "KRASA"),
            ("GLOWACKI", true, "GLAKA", "GLAVASKA"),
            ("qing", true, "XANG", ""),
            ("tsing", true, "XANG", ""),
        ];
        for (word, vowels_and_exact, metaph, alternate) in cases {
            let mut encoder = if vowels_and_exact {
                metaphone3::Metaphone3::new()
                    .with_encode_vowels(true)
                    .with_encode_exact(true)
            } else {
                metaphone3::Metaphone3::new()
            };
            let (primary, secondary) = encoder.encode(word);
            assert_eq!(primary, metaph, "primary key for {word:?}");
            assert_eq!(secondary, alternate, "alternate key for {word:?}");
        }
        // The keyer path itself: default settings, primary key only
        // (the three default-mode vectors).
        let keyer = Keyer::Metaphone3;
        assert_eq!(keyer.key("iron"), "ARN");
        assert_eq!(keyer.key("witz"), "TS");
        assert_eq!(keyer.key(""), "");
    }

    #[test]
    fn metaphone3_keyer_name_mapping_and_clustering() {
        // Master's keyer name string (OpenRefine translation-en.json
        // clustering-keyers/metaphone3).
        assert_eq!(Keyer::Metaphone3.phonetic_name(), Some("metaphone3"));
        assert_eq!(
            Keyer::from_phonetic_name("metaphone3"),
            Some(Keyer::Metaphone3)
        );
        assert_eq!(
            Keyer::from_phonetic_name("METAPHONE3"),
            Some(Keyer::Metaphone3)
        );
        assert_eq!(Keyer::from_phonetic_name("metaphone"), None);

        // cluster_column integration: the crate uppercases input
        // internally, so "iron" and "Iron" collide; every cluster key
        // equals the keyer's key of its representative (structural
        // check, independent of mode-specific linguistics).
        let grid = grid_with("name", strings(&["iron", "Iron", "witz", "schmidt"]));
        let clusters = cluster_column(&grid, 0, &Keyer::Metaphone3).unwrap();
        let iron_cluster = clusters
            .iter()
            .find(|c| c.representative == "iron")
            .expect("iron cluster");
        assert_eq!(iron_cluster.members.len(), 2);
        for cluster in &clusters {
            assert_eq!(cluster.key, Keyer::Metaphone3.key(&cluster.representative));
        }
    }

    #[test]
    fn beider_morse_keyer_matches_openrefine_vectors() {
        // OpenRefine's BeiderMorseKeyerTest (via commons-codec's
        // BeiderMorseEncoder with the default GENERIC/APPROX engine).
        let keyer = Keyer::BeiderMorse;
        assert_eq!(keyer.key("Alphonse"), "YlfYnzi");
        assert_eq!(keyer.key("\u{00c9}l\u{00e9}onore"), "ilionor");
        assert_eq!(keyer.key(""), "");
        // Only the first |-separated phoneme is kept.
        assert_eq!(keyer.key("Angelo"), "YngYlo");
    }

    #[test]
    fn beider_morse_keyer_clusters_column() {
        // Two identical "Angelo" values share the key "YngYlo" (the
        // first phoneme of the upstream regression vector); "D'Angelo"
        // keys on the parenthesised d' form's first segment and
        // "Bendzin" is a singleton.
        let grid = grid_with(
            "name",
            strings(&["Angelo", "Angelo", "D'Angelo", "Bendzin"]),
        );
        let clusters = cluster_column(&grid, 0, &Keyer::BeiderMorse).unwrap();
        // "Angelo" (x2) shares its key; "D'Angelo" keys on the parenthesised
        // d' form's first segment and "Bendzin" is a singleton.
        let angelo = clusters
            .iter()
            .find(|c| c.members.len() == 2)
            .expect("the two Angelo rows cluster together");
        assert_eq!(angelo.key, "YngYlo");
        assert_eq!(angelo.representative, "Angelo");
        assert_eq!(
            angelo.members,
            vec![
                (0, "Angelo".to_string()),
                (1, "Angelo".to_string())
            ]
        );
    }

    // ----- distances -------------------------------------------------

    #[test]
    fn distance_is_zero_for_identical_inputs() {
        for distance in [
            Distance::Levenshtein,
            Distance::JaroWinkler,
            Distance::SorensenDice,
        ] {
            assert_eq!(distance.distance("abc", "abc"), 0.0);
            assert_eq!(distance.distance("", ""), 0.0);
        }
    }

    #[test]
    fn distance_is_one_for_completely_different_inputs() {
        for distance in [
            Distance::Levenshtein,
            Distance::JaroWinkler,
            Distance::SorensenDice,
        ] {
            assert_eq!(distance.distance("abc", "xyz"), 1.0);
        }
    }

    #[test]
    fn levenshtein_is_the_normalized_edit_distance() {
        // lev("kitten", "sitting") = 3 over max length 7.
        let d = Distance::Levenshtein.distance("kitten", "sitting");
        assert!((d - 3.0 / 7.0).abs() < 1e-9, "{d}");
    }

    #[test]
    fn jaro_winkler_matches_known_similarity() {
        // jaro_winkler("Martha", "Marhta") ~ 0.9611.
        let d = Distance::JaroWinkler.distance("Martha", "Marhta");
        assert!(d > 0.0 && d < 0.05, "{d}");
    }

    #[test]
    fn sorensen_dice_matches_known_similarity() {
        // dice("night", "nacht") = 0.25 (one shared bigram of 4+4).
        let d = Distance::SorensenDice.distance("night", "nacht");
        assert!((d - 0.75).abs() < 1e-9, "{d}");
        // strsim returns 0 similarity for unequal inputs shorter than
        // 2 chars, so the distance is 1.0 (documented).
        assert_eq!(Distance::SorensenDice.distance("a", "b"), 1.0);
    }

    // ----- key-collision clustering ----------------------------------

    #[test]
    fn cluster_column_groups_by_key_and_skips_blanks() {
        let grid = grid_with(
            "name",
            vec![
                CellValue::string("Tom Cruise"),
                CellValue::string("Cruise, Tom"),
                CellValue::string("Brad Pitt"),
                CellValue::Null,
                CellValue::string(""),
            ],
        );
        let clusters = cluster_column(&grid, 0, &Keyer::Fingerprint).unwrap();
        // All clusters are returned, sorted by size descending.
        assert_eq!(clusters.len(), 2);
        assert_eq!(clusters[0].key, "cruise tom");
        assert_eq!(
            clusters[0].members,
            vec![
                (0, "Tom Cruise".to_string()),
                (1, "Cruise, Tom".to_string())
            ]
        );
        // Count tie (1 vs 1) breaks by earliest row.
        assert_eq!(clusters[0].representative, "Tom Cruise");
        assert_eq!(clusters[1].key, "brad pitt");
        assert_eq!(clusters[1].members, vec![(2, "Brad Pitt".to_string())]);
        // Blank cells (null and empty string) are in no cluster.
        let total: usize = clusters.iter().map(|c| c.members.len()).sum();
        assert_eq!(total, 3);
    }

    #[test]
    fn cluster_representative_is_the_most_frequent_value() {
        let grid = grid_with(
            "name",
            strings(&["Tom Cruise", "Cruise, Tom", "Tom Cruise"]),
        );
        let clusters = cluster_column(&grid, 0, &Keyer::Fingerprint).unwrap();
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].members.len(), 3);
        assert_eq!(clusters[0].representative, "Tom Cruise");
    }

    #[test]
    fn cluster_column_renders_non_string_cells_as_text() {
        // Number(1.0) and String("1") both render as "1" (documented).
        let grid = grid_with(
            "v",
            vec![CellValue::number(1.0), CellValue::string("1")],
        );
        let clusters = cluster_column(&grid, 0, &Keyer::Fingerprint).unwrap();
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].members.len(), 2);
        assert_eq!(clusters[0].key, "1");
    }

    #[test]
    fn cluster_column_rejects_bad_column_and_handles_empty_grid() {
        let grid = grid_with("name", strings(&["a"]));
        assert!(matches!(
            cluster_column(&grid, 99, &Keyer::Fingerprint).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 1 }
        ));
        let empty = grid_with("name", vec![]);
        assert_eq!(
            cluster_column(&empty, 0, &Keyer::Fingerprint).unwrap(),
            vec![]
        );
    }

    // ----- nearest-neighbor clustering --------------------------------

    #[test]
    fn knn_groups_preprocessed_equal_values_within_blocks() {
        let grid = grid_with(
            "city",
            vec![
                CellValue::string("New York"),
                CellValue::string("new york"),
                CellValue::string("New  York"),
                CellValue::string("Boston"),
                CellValue::Null,
            ],
        );
        let clusters =
            cluster_column_knn(&grid, 0, &Distance::Levenshtein, 0.0, 6).unwrap();
        // The three "new york" variants share the block "new yo" and
        // preprocess identically; "Boston" is a singleton and excluded.
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].members.len(), 3);
        assert_eq!(
            clusters[0].members,
            vec![
                (0, "New York".to_string()),
                (1, "new york".to_string()),
                (2, "New  York".to_string()),
            ]
        );
        // Count tie breaks by earliest row; kNN keys are the
        // representative (documented).
        assert_eq!(clusters[0].representative, "New York");
        assert_eq!(clusters[0].key, "New York");
    }

    #[test]
    fn knn_respects_the_distance_threshold() {
        let grid = grid_with("w", strings(&["kitten", "sitting"]));
        // Normalized Levenshtein distance is 3/7 ~ 0.4286.
        let clusters =
            cluster_column_knn(&grid, 0, &Distance::Levenshtein, 0.5, 0).unwrap();
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].members.len(), 2);
        let clusters =
            cluster_column_knn(&grid, 0, &Distance::Levenshtein, 0.4, 0).unwrap();
        assert_eq!(clusters.len(), 0);
        // A negative threshold links nothing.
        let clusters =
            cluster_column_knn(&grid, 0, &Distance::Levenshtein, -0.1, 0).unwrap();
        assert_eq!(clusters.len(), 0);
    }

    #[test]
    fn knn_blocking_can_hide_matches() {
        // Distance 0.25 <= 0.3, but the first-3-char blocks differ.
        let grid = grid_with("w", strings(&["abcX", "abdX"]));
        let clusters =
            cluster_column_knn(&grid, 0, &Distance::Levenshtein, 0.3, 3).unwrap();
        assert_eq!(clusters.len(), 0);
        // With blocking disabled (block_size 0) they cluster.
        let clusters =
            cluster_column_knn(&grid, 0, &Distance::Levenshtein, 0.3, 0).unwrap();
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].members.len(), 2);
    }

    #[test]
    fn knn_merges_transitively_via_union_find() {
        // d(aaaa, aaab) = 0.25, d(aaab, aabb) = 0.25,
        // d(aaaa, aabb) = 0.5 > 0.3: the endpoints are not directly
        // similar but chain through the middle value.
        let grid = grid_with("w", strings(&["aaaa", "aaab", "aabb"]));
        let clusters =
            cluster_column_knn(&grid, 0, &Distance::Levenshtein, 0.3, 0).unwrap();
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].members.len(), 3);
    }

    #[test]
    fn knn_supports_the_other_distances() {
        let grid = grid_with("w", strings(&["Martha", "Marhta"]));
        let clusters =
            cluster_column_knn(&grid, 0, &Distance::JaroWinkler, 0.05, 0).unwrap();
        assert_eq!(clusters.len(), 1);

        let grid = grid_with("w", strings(&["night", "nacht"]));
        let clusters =
            cluster_column_knn(&grid, 0, &Distance::SorensenDice, 0.8, 0).unwrap();
        assert_eq!(clusters.len(), 1);
        let clusters =
            cluster_column_knn(&grid, 0, &Distance::SorensenDice, 0.7, 0).unwrap();
        assert_eq!(clusters.len(), 0);
    }

    #[test]
    fn knn_rejects_bad_column_and_skips_blanks() {
        let grid = grid_with(
            "w",
            vec![
                CellValue::string("abc"),
                CellValue::Null,
                CellValue::string(""),
                CellValue::string("abd"),
            ],
        );
        assert!(matches!(
            cluster_column_knn(&grid, 7, &Distance::Levenshtein, 1.0, 0).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 7, len: 1 }
        ));
        // Only the two non-blank values participate.
        let clusters =
            cluster_column_knn(&grid, 0, &Distance::Levenshtein, 1.0, 0).unwrap();
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].members.len(), 2);
    }

    // ----- kNN optimizations (differential testing) ---------------------------

    /// Reference kNN: the pre-optimization all-item-pairs algorithm,
    /// kept as a test oracle for the optimized implementation.
    fn reference_knn(
        grid: &Grid,
        col: usize,
        distance: &Distance,
        max_distance: f64,
        block_size: usize,
    ) -> Vec<Cluster> {
        struct Item {
            row: usize,
            original: String,
            processed: String,
            block: String,
        }
        let mut items: Vec<Item> = Vec::new();
        for (row_index, row) in grid.rows().iter().enumerate() {
            let cell = row.get(col).expect("row width invariant");
            if cell.is_blank() {
                continue;
            }
            let original = cell.value().to_string();
            let processed = preprocess(&original);
            let block: String = if block_size == 0 {
                String::new()
            } else {
                processed.chars().take(block_size).collect()
            };
            items.push(Item {
                row: row_index,
                original,
                processed,
                block,
            });
        }
        fn find(parent: &mut [usize], x: usize) -> usize {
            let mut root = x;
            while parent[root] != root {
                root = parent[root];
            }
            let mut cur = x;
            while parent[cur] != root {
                let next = parent[cur];
                parent[cur] = root;
                cur = next;
            }
            root
        }
        let n = items.len();
        let mut parent: Vec<usize> = (0..n).collect();
        let mut blocks: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, item) in items.iter().enumerate() {
            blocks.entry(item.block.as_str()).or_default().push(i);
        }
        for indices in blocks.values() {
            for a in 0..indices.len() {
                for b in (a + 1)..indices.len() {
                    let (ia, ib) = (indices[a], indices[b]);
                    if distance.distance(&items[ia].processed, &items[ib].processed) <= max_distance
                    {
                        let ra = find(&mut parent, ia);
                        let rb = find(&mut parent, ib);
                        if ra != rb {
                            parent[ra] = rb;
                        }
                    }
                }
            }
        }
        let mut components: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in 0..n {
            let root = find(&mut parent, i);
            components.entry(root).or_default().push(i);
        }
        let mut clusters: Vec<Cluster> = Vec::new();
        for indices in components.values() {
            if indices.len() < 2 {
                continue;
            }
            let mut members: Vec<(usize, String)> = indices
                .iter()
                .map(|&i| (items[i].row, items[i].original.clone()))
                .collect();
            members.sort_by_key(|(row, _)| *row);
            let rep = representative(&members);
            clusters.push(Cluster {
                key: rep.clone(),
                members,
                representative: rep,
            });
        }
        clusters.sort_by(|a, b| {
            b.members
                .len()
                .cmp(&a.members.len())
                .then_with(|| a.representative.cmp(&b.representative))
        });
        clusters
    }

    #[test]
    fn knn_optimized_matches_reference() {
        // Mix of similar/dissimilar values, duplicates that preprocess
        // identically, different lengths, and whitespace-only strings
        // (which preprocess to "").
        let grid = grid_with(
            "w",
            strings(&[
                "New York", "new york", "NEW  YORK", "Boston", "Bostn", "kitten",
                "sitting", "sittin", "Martha", "Marhta", "abc", "abd", "abe", "xyz",
                "xy", " ", "\t",
            ]),
        );
        for distance in [
            Distance::Levenshtein,
            Distance::JaroWinkler,
            Distance::SorensenDice,
        ] {
            for max_distance in [0.0, 0.05, 0.2, 0.34, 0.5, 0.75, 1.0, -0.1, f64::NAN] {
                for block_size in [0, 1, 2, 4, 100] {
                    let optimized =
                        cluster_column_knn(&grid, 0, &distance, max_distance, block_size).unwrap();
                    let reference = reference_knn(&grid, 0, &distance, max_distance, block_size);
                    assert_eq!(
                        optimized, reference,
                        "mismatch for {distance:?} max_distance={max_distance} block_size={block_size}"
                    );
                }
            }
        }
    }

    #[test]
    fn banded_levenshtein_matches_strsim() {
        let pairs: &[(&str, &str)] = &[
            ("kitten", "sitting"),
            ("", ""),
            ("", "abc"),
            ("abc", ""),
            ("aaaa", "aaab"),
            ("abc", "abd"),
            ("New York", "newyork"),
            ("a", "b"),
            ("ab", "ba"),
            ("abcdef", "azced"),
            ("same", "same"),
        ];
        for &(a, b) in pairs {
            let a_chars: Vec<char> = a.chars().collect();
            let b_chars: Vec<char> = b.chars().collect();
            let max_len = a_chars.len().max(b_chars.len());
            let strsim_lev = strsim::levenshtein(a, b);
            // The replicated f64 formula is bit-identical to strsim's.
            assert_eq!(
                normalized_levenshtein_distance(strsim_lev, max_len),
                1.0 - strsim::normalized_levenshtein(a, b),
                "formula mismatch for {a:?} {b:?}"
            );
            let mut workspace = LevWorkspace::with_capacity(max_len + 1);
            for k in 0..=max_len + 1 {
                let got = banded_levenshtein(&a_chars, &b_chars, k, &mut workspace);
                if strsim_lev <= k {
                    assert_eq!(got, strsim_lev, "banded mismatch for {a:?} {b:?} k={k}");
                } else {
                    assert!(
                        got > k,
                        "banded should exceed k for {a:?} {b:?} k={k}, got {got}"
                    );
                }
            }
            // The binary-searched linking threshold agrees with the
            // direct strsim comparison.
            for max_distance in [0.0, 0.1, 0.25, 0.5, 0.9, 1.0] {
                let k = max_linking_levenshtein(max_len, max_distance);
                let direct = 1.0 - strsim::normalized_levenshtein(a, b) <= max_distance;
                assert_eq!(
                    direct,
                    strsim_lev <= k,
                    "threshold mismatch for {a:?} {b:?} at {max_distance}"
                );
            }
        }
    }

    #[test]
    fn knn_dedupe_unions_identical_processed_values_directly() {
        // 200 rows but only 2 distinct processed values ("New York" /
        // "new york" preprocess identically): the pairwise loop
        // compares 2 values, not ~20k pairs.
        let mut cell_values = Vec::new();
        for i in 0..200 {
            let v = match i % 3 {
                0 => "New York",
                1 => "new york",
                _ => "Boston",
            };
            cell_values.push(CellValue::string(v));
        }
        let grid = grid_with("city", cell_values);
        let clusters = cluster_column_knn(&grid, 0, &Distance::Levenshtein, 0.0, 0).unwrap();
        assert_eq!(clusters.len(), 2);
        // i%3==0 and i%3==1 rows share the processed value "new york".
        assert_eq!(clusters[0].members.len(), 134);
        // Count tie (67 vs 67) breaks by earliest row.
        assert_eq!(clusters[0].representative, "New York");
        assert_eq!(clusters[1].members.len(), 66);
        assert_eq!(clusters[1].representative, "Boston");
        assert_eq!(
            clusters,
            reference_knn(&grid, 0, &Distance::Levenshtein, 0.0, 0)
        );
    }

    #[test]
    fn knn_nan_threshold_links_nothing() {
        // NaN comparisons are all false: even identical values do not
        // link (the dedupe unions are gated on max_distance >= 0.0).
        let grid = grid_with("w", strings(&["abc", "abc", "abd"]));
        let clusters = cluster_column_knn(&grid, 0, &Distance::Levenshtein, f64::NAN, 0).unwrap();
        assert!(clusters.is_empty());
        assert_eq!(
            clusters,
            reference_knn(&grid, 0, &Distance::Levenshtein, f64::NAN, 0)
        );
    }

    // ----- cluster merge edits ---------------------------------------------

    #[test]
    fn merge_edits_skip_representative_and_blank_cells() {
        let grid = grid_with(
            "name",
            vec![
                CellValue::string("Tom Cruise"),
                CellValue::string("Cruise, Tom"),
                CellValue::string("Tom Cruise"),
                CellValue::Null,
                CellValue::string(""),
            ],
        );
        let clusters = cluster_column(&grid, 0, &Keyer::Fingerprint).unwrap();
        let cluster = clusters
            .iter()
            .find(|c| c.key == "cruise tom")
            .expect("cruise cluster");
        // Representative is "Tom Cruise" (count 2 vs 1). Rows 0 and 2
        // already hold it; row 1 needs the edit; rows 3 and 4 are
        // blank and not cluster members anyway.
        let edits = merge_cluster_edits(&grid, 0, cluster).unwrap();
        assert_eq!(
            edits,
            vec![(1, CellValue::string("Tom Cruise"))]
        );
    }

    #[test]
    fn merge_edits_use_the_current_cell_state() {
        // A hand-built cluster whose member values no longer match the
        // grid: the current cell state is authoritative (documented).
        let grid = grid_with(
            "name",
            vec![
                CellValue::string("Tom Cruise"),
                CellValue::string("Cruise, Tom"),
                CellValue::Null,
            ],
        );
        let cluster = Cluster {
            key: "cruise tom".to_string(),
            members: vec![
                (0, "Tom Cruise".to_string()),
                (1, "Cruise, Tom".to_string()),
                (2, "ghost".to_string()), // blank cell: skipped
            ],
            representative: "Tom Cruise".to_string(),
        };
        let edits = merge_cluster_edits(&grid, 0, &cluster).unwrap();
        assert_eq!(edits, vec![(1, CellValue::string("Tom Cruise"))]);
        // A member already equal to the representative needs no edit
        // even if its recorded member value differs.
        let cluster = Cluster {
            key: "k".to_string(),
            members: vec![(0, "something else".to_string())],
            representative: "Tom Cruise".to_string(),
        };
        assert_eq!(merge_cluster_edits(&grid, 0, &cluster).unwrap(), vec![]);
    }

    #[test]
    fn merge_edits_render_non_string_cells_as_text() {
        // Number(1.0) renders as "1": a representative of "1" needs no
        // edit for that cell (documented cell handling).
        let grid = grid_with(
            "v",
            vec![CellValue::number(1.0), CellValue::string("1.0")],
        );
        let cluster = Cluster {
            key: "1".to_string(),
            members: vec![
                (0, "1".to_string()),
                (1, "1.0".to_string()),
            ],
            representative: "1".to_string(),
        };
        let edits = merge_cluster_edits(&grid, 0, &cluster).unwrap();
        assert_eq!(edits, vec![(1, CellValue::string("1"))]);
    }

    #[test]
    fn merge_edits_reject_bad_column_and_row() {
        let grid = grid_with("name", strings(&["a", "b"]));
        let cluster = Cluster {
            key: "k".to_string(),
            members: vec![(0, "a".to_string())],
            representative: "a".to_string(),
        };
        assert!(matches!(
            merge_cluster_edits(&grid, 7, &cluster).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 7, len: 1 }
        ));
        let bad_row = Cluster {
            key: "k".to_string(),
            members: vec![(5, "a".to_string())],
            representative: "a".to_string(),
        };
        assert!(matches!(
            merge_cluster_edits(&grid, 0, &bad_row).unwrap_err(),
            RefineError::RowIndexOutOfBounds { index: 5, len: 2 }
        ));
    }
}
