//! Offline spell checker (user-supplied dictionaries) and generic SKOS /
//! controlled-vocabulary matcher.
//!
//! Deliberately bundles NO copyrighted dictionaries or proprietary thesauri:
//! callers load any open `.txt`/`.dic` wordlist or open vocabulary (`.tsv` or
//! minimal SKOS N-Triples for LCSH, FAST, Getty AAT/TGN/ULAN, MeSH, EuroVoc,
//! or house taxonomies) locally at runtime.
//!
//! Zero external dependencies, zero `unsafe`, zero network calls, `wasm32`-clean.

use std::collections::{HashMap, HashSet};

pub const MAX_DICT_WORDS: usize = 250_000;
pub const MAX_VOCAB_TERMS: usize = 250_000;
const MAX_SYM_DEL_LEN: usize = 24;

/// A spell-check suggestion ranked by dictionary hit, edit distance, then freq.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpellHit {
    pub word: String,
    pub dist: usize,
    pub freq: u64,
}

/// SymSpell-inspired offline dictionary index (edit distance <= 2).
#[derive(Clone, Debug, Default)]
pub struct SpellDict {
    words: HashMap<String, u64>,
    deletes: HashMap<String, Vec<String>>,
    max_edit: usize,
}

fn norm_tok(s: &str) -> String {
    s.trim()
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-')
        .to_lowercase()
}

fn gen_deletes(word: &str, max_dist: usize) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    if chars.len() <= 1 || chars.len() > MAX_SYM_DEL_LEN || max_dist == 0 {
        return Vec::new();
    }
    let mut out = HashSet::new();
    let mut d1 = Vec::with_capacity(chars.len());
    for i in 0..chars.len() {
        let mut s = String::with_capacity(word.len());
        for (j, ch) in chars.iter().enumerate() {
            if j != i {
                s.push(*ch);
            }
        }
        if out.insert(s.clone()) && max_dist >= 2 {
            d1.push(s);
        }
    }
    if max_dist >= 2 {
        for w in d1 {
            let cs: Vec<char> = w.chars().collect();
            if cs.len() <= 1 {
                continue;
            }
            for i in 0..cs.len() {
                let mut s = String::with_capacity(w.len());
                for (j, ch) in cs.iter().enumerate() {
                    if j != i {
                        s.push(*ch);
                    }
                }
                out.insert(s);
            }
        }
    }
    out.into_iter().collect()
}

fn damerau_lev(a: &str, b: &str) -> usize {
    let ca: Vec<char> = a.chars().collect();
    let cb: Vec<char> = b.chars().collect();
    let n = ca.len();
    let m = cb.len();
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in dp.iter_mut().enumerate().take(n + 1) {
        row[0] = i;
    }
    for (j, cell) in dp[0].iter_mut().enumerate().take(m + 1) {
        *cell = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(ca[i - 1] != cb[j - 1]);
            let mut best = (dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1)
                .min(dp[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && ca[i - 1] == cb[j - 2] && ca[i - 2] == cb[j - 1] {
                best = best.min(dp[i - 2][j - 2] + 1);
            }
            dp[i][j] = best;
        }
    }
    dp[n][m]
}

impl SpellDict {
    /// Builds a dictionary from `(word, freq)` pairs (bounded by `MAX_DICT_WORDS`).
    pub fn from_words<I, S>(iter: I, max_edit: usize) -> Self
    where
        I: IntoIterator<Item = (S, u64)>,
        S: AsRef<str>,
    {
        let max_edit = max_edit.clamp(1, 2);
        let mut dict = Self {
            words: HashMap::new(),
            deletes: HashMap::new(),
            max_edit,
        };
        for (raw, freq) in iter {
            if dict.words.len() >= MAX_DICT_WORDS {
                break;
            }
            let w = norm_tok(raw.as_ref());
            if w.is_empty() {
                continue;
            }
            let entry = dict.words.entry(w.clone()).or_insert(0);
            *entry = (*entry).max(freq);
            if *entry == freq {
                // Only index deletes once on initial insert (avoid duplicate refs).
                for del in gen_deletes(&w, max_edit) {
                    let bucket = dict.deletes.entry(del).or_default();
                    if !bucket.iter().any(|x| x == &w) {
                        bucket.push(w.clone());
                    }
                }
            }
        }
        dict
    }

    /// Parses a plain wordlist (`word` or `word\tfreq` or `word freq` per line;
    /// skips `#` comments and Hunspell affix counts on line 1 if numeric-only).
    pub fn from_text(text: &str, max_edit: usize) -> Self {
        let mut items = Vec::new();
        for (idx, line) in text.lines().enumerate() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if idx == 0 && t.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let (word_part, freq) = if let Some((w, f)) = t.split_once('\t') {
                (w, f.trim().parse::<u64>().unwrap_or(1))
            } else if let Some((w, f)) = t.split_once(' ') {
                (w, f.trim().parse::<u64>().unwrap_or(1))
            } else {
                // Strip optional Hunspell `/FLAGS` suffix.
                (t.split('/').next().unwrap_or(t), 1)
            };
            items.push((word_part, freq));
        }
        Self::from_words(items, max_edit)
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn contains(&self, word: &str) -> bool {
        self.words.contains_key(&norm_tok(word))
    }

    /// Returns up to `limit` spelling suggestions within `max_edit`.
    pub fn suggest(&self, raw: &str, limit: usize) -> Vec<SpellHit> {
        let q = norm_tok(raw);
        if q.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut hits = Vec::new();
        let mut consider = |cand: &str| {
            if !seen.insert(cand.to_string()) {
                return;
            }
            let Some(&freq) = self.words.get(cand) else {
                return;
            };
            let dist = damerau_lev(&q, cand);
            if dist <= self.max_edit {
                hits.push(SpellHit {
                    word: cand.to_string(),
                    dist,
                    freq,
                });
            }
        };
        if self.words.contains_key(&q) {
            consider(&q);
        }
        if let Some(bucket) = self.deletes.get(&q) {
            for c in bucket {
                consider(c);
            }
        }
        for del in gen_deletes(&q, self.max_edit) {
            if self.words.contains_key(&del) {
                consider(&del);
            }
            if let Some(bucket) = self.deletes.get(&del) {
                for c in bucket {
                    consider(c);
                }
            }
        }
        hits.sort_unstable_by(|a, b| {
            a.dist
                .cmp(&b.dist)
                .then_with(|| b.freq.cmp(&a.freq))
                .then_with(|| a.word.cmp(&b.word))
        });
        hits.truncate(limit);
        hits
    }

    /// Chooses the canonical representative of a cluster, preferring exact
    /// dictionary hits over most-frequent typos.
    pub fn rank_cluster_rep<'a>(&self, members: &[(&'a str, usize)]) -> Option<&'a str> {
        members
            .iter()
            .max_by(|a, b| {
                let ha = self.contains(a.0);
                let hb = self.contains(b.0);
                ha.cmp(&hb)
                    .then_with(|| a.1.cmp(&b.1))
                    .then_with(|| b.0.cmp(a.0))
            })
            .map(|(w, _)| *w)
    }
}

/// One controlled-vocabulary concept (LCSH, FAST, Getty, MeSH, SKOS, etc.).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VocabTerm {
    pub id: String,
    pub pref_label: String,
    pub alt_labels: Vec<String>,
    pub broader: Option<String>,
}

/// A ranked offline vocabulary reconciliation match.
#[derive(Clone, Debug, PartialEq)]
pub struct VocabMatch {
    pub id: String,
    pub pref_label: String,
    pub matched_label: String,
    pub score: f64,
    pub exact: bool,
}

fn bigrams(s: &str) -> HashSet<(char, char)> {
    let chars: Vec<char> = s.chars().collect();
    let mut set = HashSet::new();
    for pair in chars.windows(2) {
        set.insert((pair[0], pair[1]));
    }
    set
}

fn dice_score(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let ba = bigrams(a);
    let bb = bigrams(b);
    if ba.is_empty() || bb.is_empty() {
        return 0.0;
    }
    let inter = ba.intersection(&bb).count();
    (2.0 * inter as f64) / ((ba.len() + bb.len()) as f64)
}

fn norm_label(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Offline controlled-vocabulary index with exact + Dice bigram matching.
#[derive(Clone, Debug, Default)]
pub struct VocabIndex {
    terms: Vec<VocabTerm>,
    exact: HashMap<String, Vec<usize>>,
    bigram_inv: HashMap<(char, char), Vec<usize>>,
    label_rows: Vec<(String, usize)>, // (normalized_label, term_idx)
}

impl VocabIndex {
    pub fn from_terms(mut terms: Vec<VocabTerm>) -> Self {
        terms.truncate(MAX_VOCAB_TERMS);
        let mut exact: HashMap<String, Vec<usize>> = HashMap::new();
        let mut bigram_inv: HashMap<(char, char), Vec<usize>> = HashMap::new();
        let mut label_rows = Vec::new();
        for (idx, term) in terms.iter().enumerate() {
            let mut add = |lbl: &str| {
                let n = norm_label(lbl);
                if n.is_empty() {
                    return;
                }
                let row_id = label_rows.len();
                exact.entry(n.clone()).or_default().push(idx);
                for bg in bigrams(&n) {
                    bigram_inv.entry(bg).or_default().push(row_id);
                }
                label_rows.push((n, idx));
            };
            add(&term.pref_label);
            for alt in &term.alt_labels {
                add(alt);
            }
        }
        Self {
            terms,
            exact,
            bigram_inv,
            label_rows,
        }
    }

    /// Loads a TSV vocabulary (`id\tpref_label[\talt_labels(; or |)[\tbroader]]`).
    /// Skips blank lines, `#` comments, and an optional header row (`id\t...`).
    pub fn from_tsv(text: &str) -> Self {
        let mut terms = Vec::new();
        for (idx, line) in text.lines().enumerate() {
            if terms.len() >= MAX_VOCAB_TERMS {
                break;
            }
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = t.split('\t').collect();
            if cols.len() < 2 {
                continue;
            }
            if idx == 0 && cols[0].trim().eq_ignore_ascii_case("id") {
                continue;
            }
            let id = cols[0].trim().to_string();
            let pref_label = cols[1].trim().to_string();
            if id.is_empty() || pref_label.is_empty() {
                continue;
            }
            let alt_labels = cols
                .get(2)
                .map(|s| {
                    s.split([';', '|'])
                        .map(str::trim)
                        .filter(|x| !x.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let broader = cols
                .get(3)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            terms.push(VocabTerm {
                id,
                pref_label,
                alt_labels,
                broader,
            });
        }
        Self::from_terms(terms)
    }

    /// Loads minimal SKOS N-Triples (`prefLabel`, `altLabel`, `broader`).
    pub fn from_skos_ntriples(text: &str) -> Self {
        let mut by_id: HashMap<String, VocabTerm> = HashMap::new();
        let mut order = Vec::new();
        let unquote_lit = |obj: &str| -> Option<String> {
            let s = obj.trim();
            let after_open = s.strip_prefix('"')?;
            let close = after_open.rfind('"')?;
            Some(after_open[..close].replace("\\\"", "\""))
        };
        for line in text.lines() {
            let t = line.trim().trim_end_matches('.').trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let Some((subj_raw, rest)) = t.split_once(' ') else {
                continue;
            };
            let Some((pred_raw, obj_raw)) = rest.trim_start().split_once(' ') else {
                continue;
            };
            let subj = subj_raw.trim().trim_matches(['<', '>']);
            let pred = pred_raw.trim().trim_matches(['<', '>']);
            if subj.is_empty() {
                continue;
            }
            if !by_id.contains_key(subj) {
                if by_id.len() >= MAX_VOCAB_TERMS {
                    continue;
                }
                order.push(subj.to_string());
                by_id.insert(
                    subj.to_string(),
                    VocabTerm {
                        id: subj.to_string(),
                        pref_label: String::new(),
                        alt_labels: Vec::new(),
                        broader: None,
                    },
                );
            }
            let term = by_id.get_mut(subj).expect("inserted above");
            if pred.ends_with("skos/core#prefLabel") {
                if let Some(lbl) = unquote_lit(obj_raw) {
                    if term.pref_label.is_empty() {
                        term.pref_label = lbl;
                    }
                }
            } else if pred.ends_with("skos/core#altLabel") {
                if let Some(lbl) = unquote_lit(obj_raw) {
                    term.alt_labels.push(lbl);
                }
            } else if pred.ends_with("skos/core#broader") && term.broader.is_none() {
                let b = obj_raw.trim().trim_matches(['<', '>']);
                if !b.is_empty() {
                    term.broader = Some(b.to_string());
                }
            }
        }
        let terms = order
            .into_iter()
            .filter_map(|id| by_id.remove(&id))
            .filter(|t| !t.pref_label.is_empty())
            .collect();
        Self::from_terms(terms)
    }

    pub fn len(&self) -> usize {
        self.terms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Reconciles `query` against indexed prefLabels and altLabels.
    pub fn match_term(&self, query: &str, min_score: f64, limit: usize) -> Vec<VocabMatch> {
        let q = norm_label(query);
        if q.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut best_by_term: HashMap<usize, VocabMatch> = HashMap::new();
        if let Some(idxs) = self.exact.get(&q) {
            for &idx in idxs {
                let t = &self.terms[idx];
                best_by_term.entry(idx).or_insert(VocabMatch {
                    id: t.id.clone(),
                    pref_label: t.pref_label.clone(),
                    matched_label: q.clone(),
                    score: 1.0,
                    exact: true,
                });
            }
        }
        if best_by_term.len() < limit {
            let mut candidates = HashSet::new();
            for bg in bigrams(&q) {
                if let Some(rows) = self.bigram_inv.get(&bg) {
                    for &rid in rows {
                        candidates.insert(rid);
                    }
                }
            }
            for rid in candidates {
                let (ref lbl, idx) = self.label_rows[rid];
                if best_by_term.get(&idx).is_some_and(|m| m.exact) {
                    continue;
                }
                let score = dice_score(&q, lbl);
                if score >= min_score {
                    let t = &self.terms[idx];
                    best_by_term
                        .entry(idx)
                        .and_modify(|m| {
                            if score > m.score {
                                m.score = score;
                                m.matched_label = lbl.clone();
                            }
                        })
                        .or_insert(VocabMatch {
                            id: t.id.clone(),
                            pref_label: t.pref_label.clone(),
                            matched_label: lbl.clone(),
                            score,
                            exact: false,
                        });
                }
            }
        }
        let mut out: Vec<VocabMatch> = best_by_term.into_values().collect();
        out.sort_unstable_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.pref_label.cmp(&b.pref_label))
        });
        out.truncate(limit);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Suggests corrections within edit distance 2 and prefers valid dict words.
    #[test]
    fn spell_suggest_and_rank() {
        let dict = SpellDict::from_text("# custom\n3\nlibrary 50\ncatalog 30\narchive 20\n", 2);
        assert!(dict.contains("Library"));
        assert!(!dict.contains("libary"));
        let hits = dict.suggest("libary", 3);
        assert_eq!(hits[0].word, "library");
        assert_eq!(hits[0].dist, 1);

        let rep = dict.rank_cluster_rep(&[("libary", 40), ("library", 5)]);
        assert_eq!(rep, Some("library"));
    }

    // Matches exact and fuzzy SKOS TSV vocabulary labels offline.
    #[test]
    fn vocab_tsv_exact_and_fuzzy() {
        let tsv = "id\tpref_label\talt_labels\tbroader\n\
                   aat:1\tManuscripts\tcodices;codex\taat:0\n\
                   aat:2\tIncunabula\tincunable\taat:0\n";
        let idx = VocabIndex::from_tsv(tsv);
        assert_eq!(idx.len(), 2);
        let exact = idx.match_term("Codices", 0.5, 5);
        assert_eq!(exact[0].id, "aat:1");
        assert!(exact[0].exact);
        let fuzzy = idx.match_term("manuscript", 0.5, 5);
        assert_eq!(fuzzy[0].id, "aat:1");
    }

    // Parses minimal SKOS N-Triples with prefLabel, altLabel, and broader.
    #[test]
    fn vocab_skos_ntriples_parse() {
        let nt = "<http://id.loc.gov/sh1> <http://www.w3.org/2004/02/skos/core#prefLabel> \"Digital libraries\"@en .\n\
                  <http://id.loc.gov/sh1> <http://www.w3.org/2004/02/skos/core#altLabel> \"Virtual libraries\"@en .\n\
                  <http://id.loc.gov/sh1> <http://www.w3.org/2004/02/skos/core#broader> <http://id.loc.gov/sh0> .\n";
        let idx = VocabIndex::from_skos_ntriples(nt);
        let m = idx.match_term("virtual libraries", 0.6, 5);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].id, "http://id.loc.gov/sh1");
        assert_eq!(m[0].pref_label, "Digital libraries");
    }
}
