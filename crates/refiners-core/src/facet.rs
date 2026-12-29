//! The facet engine: aggregate views over a column of the grid.
//!
//! Mirrors OpenRefine's core facet types:
//! - the **text facet** ([`text_facet`]): value counts over all rows,
//!   skipping `null` cells, sorted by count descending then value
//!   ascending (OpenRefine's default facet ordering);
//! - the **numeric facet** ([`numeric_facet`]): range statistics over
//!   the numeric cells of a column, with equal-width histogram buckets;
//! - the **judgment facet** ([`judgment_facet`]): counts of cells per
//!   reconciliation judgment state;
//! - the **boolean facet** ([`boolean_facet`]): counts of `true`,
//!   `false`, `null` and other (non-boolean) cells;
//! - the **best-score facet** ([`best_score_facet`]): numeric
//!   statistics over the best candidate's reconciliation score.
//!
//! REFINErs extensions (beyond OpenRefine master parity, documented
//! as such): the **cell-type facet** ([`cell_type_facet`], #2222)
//! counting cells per value variant, and the **hidden-characters
//! facet** ([`hidden_char_facet`], #5207) counting cells whose
//! rendered text contains control or invisible format characters.
//!
//! Beyond the per-column facets, this module also provides:
//! - the **cross-column search** ([`cross_column_search`], #213): a
//!   case-insensitive substring search over every cell of the grid —
//!   the "where is this value" primitive faceting lacks;
//! - **facet value labels** ([`FacetValueLabels`] /
//!   [`text_facet_with_labels`], #1011): a cosmetic display-label
//!   overlay mapping raw facet values to the labels shown in their
//!   place.
//!
//! Non-numeric and null cells are excluded from the numeric statistics
//! but reported as separate counts, as OpenRefine's numeric facet does
//! with its "non-numeric" / "blank" choices.

use crate::error::RefineError;
use crate::grid::Grid;
use crate::recon::ReconJudgment;
use crate::value::CellValue;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write;

/// The default number of histogram buckets for [`numeric_facet`].
pub const DEFAULT_BUCKET_COUNT: usize = 10;

/// Statistics computed by the numeric facet over one column.
#[derive(Clone, Debug, PartialEq)]
pub struct NumericFacetStats {
    /// Number of numeric cells included in the statistics.
    pub count: usize,
    /// Number of `null` cells (excluded from the statistics).
    pub null_count: usize,
    /// Number of non-null, non-numeric cells — strings, booleans,
    /// dates, errors, and non-finite numbers (excluded from the
    /// statistics).
    pub non_numeric_count: usize,
    /// Minimum numeric value; `NaN` when `count == 0`.
    pub min: f64,
    /// Maximum numeric value; `NaN` when `count == 0`.
    pub max: f64,
    /// Mean of the numeric values; `NaN` when `count == 0`.
    pub mean: f64,
    /// Equal-width histogram buckets as `(lo, hi, count)` triples.
    ///
    /// Bucket `i` covers `[lo, hi)`, except the last bucket which
    /// includes `hi` (so the maximum value is always counted). All
    /// buckets are emitted, including empty ones. When all values are
    /// identical (`min == max`), a single `(min, max, count)` bucket is
    /// emitted instead of equal-width buckets of zero width. Empty
    /// when `count == 0`.
    pub buckets: Vec<(f64, f64, usize)>,
}

/// Largest integer magnitude exactly representable in `f64` (`2^53 - 1`).
const MAX_EXACT_INT: f64 = 9_007_199_254_740_991.0;

/// Two-digit ASCII lookup table for fast integer formatting.
const DIGITS_2: &[u8; 200] = b"\
0001020304050607080910111213141516171819\
2021222324252627282930313233343536373839\
4041424344454647484950515253545556575859\
6061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";

/// Converts a finite integer-valued `f64` in `-2^53+1..=2^53-1` to `i64`,
/// rejecting `-0.0` so its `Display` output (`"-0"`) falls back to `write!`.
#[inline]
fn f64_to_exact_i64(n: f64) -> Option<i64> {
    if !(-MAX_EXACT_INT..=MAX_EXACT_INT).contains(&n)
        || n.trunc() != n
        || n.to_bits() == (-0.0_f64).to_bits()
    {
        return None;
    }
    Some(n as i64)
}

/// Formats an `i64` into a 24-byte stack buffer, matching `i64::Display`
/// (and `f64::Display` for values returned by [`f64_to_exact_i64`]).
#[inline]
fn fmt_i64(val: i64, buf: &mut [u8; 24]) -> &str {
    if val == 0 {
        return "0";
    }
    let neg = val < 0;
    let mut mag = val.unsigned_abs();
    let mut pos = buf.len();
    while mag >= 100 {
        let rem = (mag % 100) as usize;
        mag /= 100;
        pos -= 2;
        buf[pos] = DIGITS_2[rem * 2];
        buf[pos + 1] = DIGITS_2[rem * 2 + 1];
    }
    if mag >= 10 {
        let rem = mag as usize;
        pos -= 2;
        buf[pos] = DIGITS_2[rem * 2];
        buf[pos + 1] = DIGITS_2[rem * 2 + 1];
    } else {
        pos -= 1;
        buf[pos] = b'0' + mag as u8;
    }
    if neg {
        pos -= 1;
        buf[pos] = b'-';
    }
    std::str::from_utf8(&buf[pos..]).expect("ascii digits")
}

/// Formats a finite integer-valued `f64` into `buf`, matching `f64::Display`
/// exactly for `-9_007_199_254_740_991..=9_007_199_254_740_991` (rejecting `-0.0`).
#[inline]
pub(crate) fn fmt_f64_int(n: f64, buf: &mut [u8; 24]) -> Option<&str> {
    f64_to_exact_i64(n).map(|val| fmt_i64(val, buf))
}

/// Counts rendered non-null values in `col_index` using borrowed `&str`
/// keys for string, date, error, and boolean cells, a fast `i64` map for
/// exact integer numbers (formatted once per unique value via [`fmt_i64`]),
/// and a reusable `String` buffer fallback for fractional/extreme numbers.
fn collect_text_counts<'a>(
    grid: &'a Grid,
    col_index: usize,
) -> Result<Vec<(Cow<'a, str>, usize)>, RefineError> {
    collect_text_counts_min(grid, col_index, 1)
}

/// Like [`collect_text_counts`], emitting only values whose total count
/// is at least `min_cnt` so callers like [`duplicates_facet`] skip
/// formatting and allocating singletons.
fn collect_text_counts_min<'a>(
    grid: &'a Grid,
    col_index: usize,
    min_cnt: usize,
) -> Result<Vec<(Cow<'a, str>, usize)>, RefineError> {
    use std::collections::hash_map::Entry;
    check_column(grid, col_index)?;
    let rows = grid.rows();
    let cap_hint = rows.len().min(1024);
    let mut counts: HashMap<Cow<'a, str>, usize> = HashMap::new();
    let mut int_counts: HashMap<i64, usize> = HashMap::new();
    if cap_hint > 0 {
        if let Some(first_val) = rows
            .iter()
            .take(8)
            .map(|r| r.get(col_index).expect("row width invariant").value())
            .find(|v| !matches!(v, CellValue::Null))
        {
            match first_val {
                CellValue::Number(n) if f64_to_exact_i64(*n).is_some() => {
                    int_counts.reserve(cap_hint);
                }
                _ => counts.reserve(cap_hint),
            }
        }
    }
    let mut num_buf = String::new();
    let mut stack_buf = [0u8; 24];
    for row in rows {
        // The row-width invariant guarantees the cell exists.
        let val = row
            .get(col_index)
            .expect("row width invariant")
            .value();
        match val {
            CellValue::Null => continue,
            CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => {
                match counts.entry(Cow::Borrowed(s.as_str())) {
                    Entry::Occupied(mut occ) => *occ.get_mut() += 1,
                    Entry::Vacant(vac) => {
                        vac.insert(1);
                    }
                }
            }
            CellValue::Boolean(b) => {
                let txt = if *b { "true" } else { "false" };
                *counts.entry(Cow::Borrowed(txt)).or_insert(0) += 1;
            }
            CellValue::Number(n) => {
                if let Some(iv) = f64_to_exact_i64(*n) {
                    *int_counts.entry(iv).or_insert(0) += 1;
                } else {
                    num_buf.clear();
                    let _ = write!(&mut num_buf, "{n}");
                    if let Some(cnt) = counts.get_mut(num_buf.as_str()) {
                        *cnt += 1;
                    } else {
                        counts.insert(Cow::Owned(num_buf.clone()), 1);
                    }
                }
            }
        }
    }
    if int_counts.is_empty() {
        if min_cnt <= 1 {
            return Ok(counts.into_iter().collect());
        }
        return Ok(counts
            .into_iter()
            .filter(|&(_, cnt)| cnt >= min_cnt)
            .collect());
    }
    if counts.is_empty() {
        let mut items = Vec::with_capacity(if min_cnt <= 1 { int_counts.len() } else { 0 });
        for (iv, cnt) in int_counts {
            if cnt < min_cnt {
                continue;
            }
            let txt = fmt_i64(iv, &mut stack_buf);
            items.push((Cow::Owned(txt.to_owned()), cnt));
        }
        return Ok(items);
    }
    for (iv, cnt) in int_counts {
        let txt = fmt_i64(iv, &mut stack_buf);
        if let Some(existing) = counts.get_mut(txt) {
            *existing += cnt;
        } else {
            counts.insert(Cow::Owned(txt.to_owned()), cnt);
        }
    }
    if min_cnt <= 1 {
        Ok(counts.into_iter().collect())
    } else {
        Ok(counts
            .into_iter()
            .filter(|&(_, cnt)| cnt >= min_cnt)
            .collect())
    }
}

/// Computes the text facet of the column at `col_index`: a list of
/// `(value, count)` pairs over all rows, where each non-null cell
/// contributes its rendered value (via [`CellValue`]'s `Display`
/// impl, i.e. the text OpenRefine would export).
///
/// Results are sorted by count descending, then by value ascending.
/// `null` cells are skipped; every other type (including empty
/// strings, which render as `""`) is counted.
pub fn text_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<Vec<(String, usize)>, RefineError> {
    let mut items = collect_text_counts(grid, col_index)?;
    items.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(items
        .into_iter()
        .map(|(value, count)| (value.into_owned(), count))
        .collect())
}

/// Zero-allocation scalar accumulator for finite numeric facet values.
struct NumericAccumulator {
    count: usize,
    min: f64,
    max: f64,
    sum: f64,
}

impl NumericAccumulator {
    fn new() -> Self {
        Self {
            count: 0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            sum: 0.0,
        }
    }

    #[inline]
    fn push(&mut self, value: f64) {
        self.count += 1;
        self.min = self.min.min(value);
        self.max = self.max.max(value);
        self.sum += value;
    }
}

/// Maps a finite value into its equal-width bucket index within `[0, n)`.
#[inline]
fn bucket_idx(val: f64, min: f64, width: f64, n: usize) -> usize {
    let idx = ((val - min) / width).floor() as isize;
    idx.clamp(0, n as isize - 1) as usize
}

/// Computes the numeric facet of the column at `col_index` with the
/// default bucket count ([`DEFAULT_BUCKET_COUNT`]).
pub fn numeric_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<NumericFacetStats, RefineError> {
    numeric_facet_with_buckets(grid, col_index, DEFAULT_BUCKET_COUNT)
}

/// Computes the numeric facet of the column at `col_index` with a
/// configurable number of equal-width histogram buckets between the
/// minimum and maximum values.
///
/// Only [`CellValue::Number`] cells with finite values contribute to
/// the statistics; `null` cells are counted in `null_count` and all
/// other cells in `non_numeric_count`. `bucket_count` is clamped to at
/// least 1.
pub fn numeric_facet_with_buckets(
    grid: &Grid,
    col_index: usize,
    bucket_count: usize,
) -> Result<NumericFacetStats, RefineError> {
    check_column(grid, col_index)?;

    let rows = grid.rows();
    let mut acc = NumericAccumulator::new();
    let mut null_count = 0usize;
    let mut non_numeric_count = 0usize;
    for row in rows {
        let value = row
            .get(col_index)
            .expect("row width invariant")
            .value();
        match value {
            CellValue::Null => null_count += 1,
            CellValue::Number(n) if n.is_finite() => acc.push(*n),
            _ => non_numeric_count += 1,
        }
    }
    Ok(finish_num_stats(
        &acc,
        null_count,
        non_numeric_count,
        bucket_count,
        |min, width, n, cnts| {
            for row in rows {
                if let CellValue::Number(val) =
                    row.get(col_index).expect("row width invariant").value()
                {
                    if val.is_finite() {
                        cnts[bucket_idx(*val, min, width, n)] += 1;
                    }
                }
            }
        },
    ))
}

/// Finalizes [`NumericFacetStats`] from scalar stats and a second-pass
/// bucket filler, avoiding an `O(rows)` `Vec<f64>` allocation.
fn finish_num_stats(
    acc: &NumericAccumulator,
    null_count: usize,
    non_numeric_count: usize,
    bucket_count: usize,
    fill: impl FnOnce(f64, f64, usize, &mut [usize]),
) -> NumericFacetStats {
    if acc.count == 0 {
        return NumericFacetStats {
            count: 0,
            null_count,
            non_numeric_count,
            min: f64::NAN,
            max: f64::NAN,
            mean: f64::NAN,
            buckets: Vec::new(),
        };
    }

    let n = bucket_count.max(1);
    let mean = acc.sum / acc.count as f64;
    let buckets = if acc.min == acc.max || n == 1 {
        vec![(acc.min, acc.max, acc.count)]
    } else {
        let width = (acc.max - acc.min) / n as f64;
        let mut stack_cnts = [0usize; 64];
        let mut heap_cnts;
        let cnts: &mut [usize] = if n <= stack_cnts.len() {
            &mut stack_cnts[..n]
        } else {
            heap_cnts = vec![0usize; n];
            &mut heap_cnts[..]
        };
        fill(acc.min, width, n, cnts);
        (0..n)
            .map(|i| {
                let lo = acc.min + i as f64 * width;
                // Make the last bucket's upper bound exactly `max`.
                let hi = if i == n - 1 {
                    acc.max
                } else {
                    acc.min + (i + 1) as f64 * width
                };
                (lo, hi, cnts[i])
            })
            .collect()
    };
    NumericFacetStats {
        count: acc.count,
        null_count,
        non_numeric_count,
        min: acc.min,
        max: acc.max,
        mean,
        buckets,
    }
}

/// Counts of cells per reconciliation judgment state, computed by
/// [`judgment_facet`]. The five counts sum to the grid's row count.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JudgmentFacetStats {
    /// Cells with no recon data at all.
    pub no_recon: usize,
    /// Cells whose recon judgment is `None` (reconciled but unjudged).
    pub none: usize,
    /// Cells judged `Matched`.
    pub matched: usize,
    /// Cells judged `New`.
    pub new: usize,
    /// Cells judged `Error`.
    pub error: usize,
}

/// Computes the judgment facet of the column at `col_index`: how many
/// cells fall into each reconciliation judgment state. Cells without
/// recon data are counted in [`JudgmentFacetStats::no_recon`].
pub fn judgment_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<JudgmentFacetStats, RefineError> {
    check_column(grid, col_index)?;
    let mut stats = JudgmentFacetStats::default();
    for row in grid.rows() {
        let cell = row.get(col_index).expect("row width invariant");
        match cell.recon() {
            None => stats.no_recon += 1,
            Some(recon) => match recon.judgment {
                ReconJudgment::None => stats.none += 1,
                ReconJudgment::Matched => stats.matched += 1,
                ReconJudgment::New => stats.new += 1,
                ReconJudgment::Error => stats.error += 1,
            },
        }
    }
    Ok(stats)
}

/// Counts of cells per boolean state, computed by [`boolean_facet`].
/// The four counts sum to the grid's row count.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BooleanFacetStats {
    /// Cells holding `true`.
    pub true_count: usize,
    /// Cells holding `false`.
    pub false_count: usize,
    /// `null` cells (OpenRefine's blank choice).
    pub null_count: usize,
    /// Non-null, non-boolean cells — strings, numbers, dates, errors.
    pub other_count: usize,
}

/// Computes the boolean facet of the column at `col_index`: how many
/// cells hold `true`, `false`, `null`, or some other (non-boolean)
/// value. Mirrors OpenRefine's boolean facet (its true/false choices
/// plus blank), with an additional "other" bucket for non-boolean
/// values so the counts always sum to the row count.
pub fn boolean_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<BooleanFacetStats, RefineError> {
    check_column(grid, col_index)?;
    let mut stats = BooleanFacetStats::default();
    for row in grid.rows() {
        let value = row.get(col_index).expect("row width invariant").value();
        match value {
            CellValue::Boolean(true) => stats.true_count += 1,
            CellValue::Boolean(false) => stats.false_count += 1,
            CellValue::Null => stats.null_count += 1,
            _ => stats.other_count += 1,
        }
    }
    Ok(stats)
}

/// Computes the best-score facet of the column at `col_index` with
/// the default bucket count ([`DEFAULT_BUCKET_COUNT`]): numeric
/// statistics over the best (first) candidate's reconciliation score
/// of each cell.
///
/// Cells whose recon data has no candidates contribute no score and
/// are counted in `null_count` (like blank cells in the numeric
/// facet); a non-finite best score counts in `non_numeric_count`.
pub fn best_score_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<NumericFacetStats, RefineError> {
    best_score_facet_with_buckets(grid, col_index, DEFAULT_BUCKET_COUNT)
}

/// Like [`best_score_facet`], with a configurable number of
/// equal-width histogram buckets.
pub fn best_score_facet_with_buckets(
    grid: &Grid,
    col_index: usize,
    bucket_count: usize,
) -> Result<NumericFacetStats, RefineError> {
    check_column(grid, col_index)?;
    let rows = grid.rows();
    let mut acc = NumericAccumulator::new();
    let mut null_count = 0usize;
    let mut non_numeric_count = 0usize;
    for row in rows {
        let cell = row.get(col_index).expect("row width invariant");
        match cell.recon().and_then(|recon| recon.best_candidate()) {
            Some(candidate) if candidate.score.is_finite() => acc.push(candidate.score),
            Some(_) => non_numeric_count += 1,
            None => null_count += 1,
        }
    }
    Ok(finish_num_stats(
        &acc,
        null_count,
        non_numeric_count,
        bucket_count,
        |min, width, n, cnts| {
            for row in rows {
                let cell = row.get(col_index).expect("row width invariant");
                if let Some(candidate) = cell.recon().and_then(|recon| recon.best_candidate()) {
                    if candidate.score.is_finite() {
                        cnts[bucket_idx(candidate.score, min, width, n)] += 1;
                    }
                }
            }
        },
    ))
}

/// Searches every cell of the grid for `query` (#213): a
/// case-insensitive substring match over the rendered text of each
/// non-null cell (the same rendering [`text_facet`] counts), across
/// all columns — the "where is this value" primitive that per-column
/// faceting lacks.
///
/// Returns `(row, column, rendered value)` triples in row-major
/// order. Matching is Unicode-aware case-insensitive (both sides are
/// lowercased before the substring test); an empty `query` matches
/// nothing. Non-string cells match through their rendered text (the
/// number 30 matches `"30"`, `true` matches `"true"`) — a deliberate
/// superset of "text cells" so the search finds a value regardless of
/// its type. `null` cells never match.
pub fn cross_column_search(grid: &Grid, query: &str) -> Vec<(usize, usize, String)> {
    if query.is_empty() {
        return Vec::new();
    }
    let needle = if query.is_ascii() {
        query.to_ascii_lowercase()
    } else {
        query.to_lowercase()
    };
    let needle_is_ascii = needle.is_ascii();
    let needle_bytes = needle.as_bytes();
    let mut hits = Vec::new();
    let mut stack_buf = [0u8; 24];
    let mut num_buf = String::new();
    let mut lower_buf = String::new();
    for (row_index, row) in grid.rows().iter().enumerate() {
        for (col_index, cell) in row.cells().iter().enumerate() {
            let text: &str = match cell.value() {
                CellValue::Null => continue,
                CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => s.as_str(),
                CellValue::Boolean(b) => {
                    if *b {
                        "true"
                    } else {
                        "false"
                    }
                }
                CellValue::Number(n) => {
                    if let Some(s) = fmt_f64_int(*n, &mut stack_buf) {
                        s
                    } else {
                        num_buf.clear();
                        let _ = write!(&mut num_buf, "{n}");
                        num_buf.as_str()
                    }
                }
            };
            let matched = if needle_is_ascii && text.is_ascii() {
                crate::search::contains_ascii_ignore_case(text.as_bytes(), needle_bytes)
            } else {
                crate::search::fill_lowercase(text, &mut lower_buf);
                lower_buf.contains(needle.as_str())
            };
            if matched {
                hits.push((row_index, col_index, text.to_owned()));
            }
        }
    }
    hits
}

/// A display-label overlay for facet values (#1011, the "rename facet
/// values" reading): maps a facet value's raw rendered text to the
/// label shown in its place.
///
/// Labels are purely cosmetic: counts are always computed on the raw
/// values, and the raw value remains the value's identity (acting on
/// a labeled choice still targets the raw value). Two raw values may
/// share one label; they stay separate entries in the facet output.
/// Storage and persistence are the caller's concern — this is plain
/// data with JSON round-trip helpers ([`FacetValueLabels::to_json`] /
/// [`FacetValueLabels::from_json`]) so the app layer can keep one
/// overlay per column in its own project state.
///
/// The other reading of #1011 — naming the facet panel itself — is
/// deliberately NOT modeled in the core: the facet functions are
/// stateless computations, so a panel label changes no computation
/// and is pure UI state belonging to the app layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FacetValueLabels {
    labels: HashMap<String, String>,
}

impl FacetValueLabels {
    /// An empty overlay.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the label shown for `raw`; an empty `label` removes the
    /// entry (so a label can never render as blank).
    pub fn set(&mut self, raw: &str, label: &str) {
        if label.is_empty() {
            self.labels.remove(raw);
        } else {
            self.labels.insert(raw.to_string(), label.to_string());
        }
    }

    /// Removes the label for `raw`, if any.
    pub fn remove(&mut self, raw: &str) {
        self.labels.remove(raw);
    }

    /// The label for `raw`, if set.
    pub fn get(&self, raw: &str) -> Option<&str> {
        self.labels.get(raw).map(String::as_str)
    }

    /// The number of labeled values.
    pub fn len(&self) -> usize {
        self.labels.len()
    }

    /// Whether no labels are set.
    pub fn is_empty(&self) -> bool {
        self.labels.is_empty()
    }

    /// The overlay as a JSON object mapping raw values to labels.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::Value::Object(
            self.labels
                .iter()
                .map(|(raw, label)| (raw.clone(), serde_json::Value::String(label.clone())))
                .collect(),
        )
    }

    /// Parses the JSON object shape produced by
    /// [`FacetValueLabels::to_json`]. Non-object input and non-string
    /// label values are rejected.
    pub fn from_json(value: &serde_json::Value) -> Result<Self, RefineError> {
        let obj = value.as_object().ok_or_else(|| {
            RefineError::Expression("facet labels: not a JSON object".to_string())
        })?;
        let mut labels = HashMap::with_capacity(obj.len());
        for (raw, label) in obj {
            let label = label.as_str().ok_or_else(|| {
                RefineError::Expression(format!(
                    "facet labels: label for {raw:?} is not a string"
                ))
            })?;
            labels.insert(raw.clone(), label.to_string());
        }
        Ok(Self { labels })
    }
}

/// Like [`text_facet`], but displays each value through `labels` (see
/// [`FacetValueLabels`]): the counts and the ordering are computed on
/// the raw values exactly as [`text_facet`] does (count descending,
/// then raw value ascending); only the emitted strings are replaced
/// by their labels. Unlabeled values pass through unchanged.
pub fn text_facet_with_labels(
    grid: &Grid,
    col_index: usize,
    labels: &FacetValueLabels,
) -> Result<Vec<(String, usize)>, RefineError> {
    let mut items = collect_text_counts(grid, col_index)?;
    items.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(items
        .into_iter()
        .map(|(value, count)| {
            let shown = match labels.get(value.as_ref()) {
                Some(label) => label.to_string(),
                None => value.into_owned(),
            };
            (shown, count)
        })
        .collect())
}

/// Statistics for the blank facet: counts of null, empty, and
/// whitespace-only cells in a column.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlankFacetStats {
    /// Cells that are `null`.
    pub null_count: usize,
    /// Cells that are empty strings ("").
    pub empty_count: usize,
    /// Cells that are whitespace-only strings (non-empty but trim to "").
    pub whitespace_count: usize,
    /// Cells with actual non-blank values.
    pub non_blank_count: usize,
}

impl BlankFacetStats {
    /// Total blank cells (null + empty + whitespace).
    pub fn total_blank(&self) -> usize {
        self.null_count + self.empty_count + self.whitespace_count
    }
}

/// Computes the blank facet of a column: how many cells are null,
/// empty strings, whitespace-only strings, or have real values.
///
/// OpenRefine's "blank" concept distinguishes null from empty string;
/// this facet surfaces all three states plus the non-blank count.
/// Returns `true` when `s` is whitespace-only according to `char::is_whitespace`,
/// scanning raw ASCII bytes first and falling back to `str::trim` only on
/// non-ASCII bytes or vertical tab (`0x0b`).
#[inline]
fn is_blank_str(s: &str) -> bool {
    let bytes = s.as_bytes();
    for &b in bytes {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b < 0x80 && b != 0x0b {
            return false;
        }
        return s.trim().is_empty();
    }
    true
}

pub fn blank_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<BlankFacetStats, RefineError> {
    check_column(grid, col_index)?;
    let mut stats = BlankFacetStats::default();
    for row in grid.rows() {
        let val = row
            .get(col_index)
            .expect("row width invariant")
            .value();
        match val {
            CellValue::Null => stats.null_count += 1,
            CellValue::String(s) => {
                if s.is_empty() {
                    stats.empty_count += 1;
                } else if is_blank_str(s) {
                    stats.whitespace_count += 1;
                } else {
                    stats.non_blank_count += 1;
                }
            }
            _ => stats.non_blank_count += 1,
        }
    }
    Ok(stats)
}

/// Computes the duplicates facet of a column: values that appear more
/// than once, with their counts. Sorted by count descending, then
/// value ascending. Null cells are excluded.
pub fn duplicates_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<Vec<(String, usize)>, RefineError> {
    let mut items = collect_text_counts_min(grid, col_index, 2)?;
    items.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(items
        .into_iter()
        .map(|(val, cnt)| (val.into_owned(), cnt))
        .collect())
}

/// Computes the word facet of a column: splits each non-null string
/// cell on whitespace and counts individual word frequencies across
/// all rows. Sorted by count descending, then word ascending.
///
/// Non-string cells (numbers, booleans, dates) are rendered to text
/// before splitting, matching OpenRefine's word facet behavior.
pub fn word_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<Vec<(String, usize)>, RefineError> {
    check_column(grid, col_index)?;
    let mut counts: HashMap<Cow<'_, str>, usize> = HashMap::new();
    let mut num_buf = String::new();
    let mut stack_buf = [0u8; 24];
    for row in grid.rows() {
        let value = row
            .get(col_index)
            .expect("row width invariant")
            .value();
        match value {
            CellValue::Null => continue,
            CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => {
                for word in s.split_whitespace() {
                    *counts.entry(Cow::Borrowed(word)).or_insert(0) += 1;
                }
            }
            CellValue::Boolean(b) => {
                let word = if *b { "true" } else { "false" };
                *counts.entry(Cow::Borrowed(word)).or_insert(0) += 1;
            }
            CellValue::Number(n) => {
                if let Some(word) = fmt_f64_int(*n, &mut stack_buf) {
                    if let Some(count) = counts.get_mut(word) {
                        *count += 1;
                    } else {
                        counts.insert(Cow::Owned(word.to_owned()), 1);
                    }
                } else {
                    num_buf.clear();
                    let _ = write!(&mut num_buf, "{n}");
                    for word in num_buf.split_whitespace() {
                        if let Some(count) = counts.get_mut(word) {
                            *count += 1;
                        } else {
                            counts.insert(Cow::Owned(word.to_string()), 1);
                        }
                    }
                }
            }
        }
    }
    let mut items: Vec<(Cow<'_, str>, usize)> = counts.into_iter().collect();
    items.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(items
        .into_iter()
        .map(|(word, count)| (word.into_owned(), count))
        .collect())
}

/// Returns the rendered byte length of a non-null cell value (or `None` for `Null`).
#[inline]
fn cell_txt_len(value: &CellValue, stack_buf: &mut [u8; 24], num_buf: &mut String) -> Option<usize> {
    match value {
        CellValue::Null => None,
        CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => Some(s.len()),
        CellValue::Boolean(b) => Some(if *b { 4 } else { 5 }),
        CellValue::Number(n) => match fmt_f64_int(*n, stack_buf) {
            Some(s) => Some(s.len()),
            None => {
                num_buf.clear();
                let _ = write!(num_buf, "{n}");
                Some(num_buf.len())
            }
        },
    }
}

/// Computes the text-length facet of a column: numeric statistics over
/// the character length of each non-null cell's rendered text.
///
/// Useful for finding abnormally long or short values (truncated data,
/// unexpected concatenation). Null cells are excluded; all other types
/// are measured by their rendered text length.
pub fn text_length_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<NumericFacetStats, RefineError> {
    check_column(grid, col_index)?;
    let rows = grid.rows();
    let mut acc = NumericAccumulator::new();
    let mut null_count = 0usize;
    let mut num_buf = String::new();
    let mut stack_buf = [0u8; 24];
    for row in rows {
        let value = row
            .get(col_index)
            .expect("row width invariant")
            .value();
        match cell_txt_len(value, &mut stack_buf, &mut num_buf) {
            Some(len) => acc.push(len as f64),
            None => null_count += 1,
        }
    }
    Ok(finish_num_stats(
        &acc,
        null_count,
        0,
        DEFAULT_BUCKET_COUNT,
        |min, width, n, cnts| {
            for row in rows {
                let value = row
                    .get(col_index)
                    .expect("row width invariant")
                    .value();
                if let Some(len) = cell_txt_len(value, &mut stack_buf, &mut num_buf) {
                    cnts[bucket_idx(len as f64, min, width, n)] += 1;
                }
            }
        },
    ))
}

fn check_column(grid: &Grid, col_index: usize) -> Result<(), RefineError> {
    let len = grid.column_model().len();
    if col_index >= len {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col_index, len });
    }
    Ok(())
}

/// Counts of cells per value type, computed by [`cell_type_facet`]
/// (#2222). The six counts sum to the grid's row count.
///
/// This is a REFINErs extension (OpenRefine master has no cell-type
/// facet); it is documented here as beyond-parity.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellTypeFacetStats {
    /// `null` cells.
    pub null_count: usize,
    /// String cells (including empty and whitespace-only strings).
    pub string_count: usize,
    /// Number cells (including non-finite values).
    pub number_count: usize,
    /// Boolean cells.
    pub boolean_count: usize,
    /// Date cells.
    pub date_count: usize,
    /// Error cells.
    pub error_count: usize,
}

/// Computes the cell-type facet of the column at `col_index`: how
/// many cells hold each [`CellValue`] variant (#2222). Every row
/// contributes to exactly one count.
pub fn cell_type_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<CellTypeFacetStats, RefineError> {
    check_column(grid, col_index)?;
    let mut stats = CellTypeFacetStats::default();
    for row in grid.rows() {
        match row.get(col_index).expect("row width invariant").value() {
            CellValue::Null => stats.null_count += 1,
            CellValue::String(_) => stats.string_count += 1,
            CellValue::Number(_) => stats.number_count += 1,
            CellValue::Boolean(_) => stats.boolean_count += 1,
            CellValue::Date(_) => stats.date_count += 1,
            CellValue::Error(_) => stats.error_count += 1,
        }
    }
    Ok(stats)
}

/// Counts of cells containing hidden characters, computed by
/// [`hidden_char_facet`] (#5207). The three counts sum to the grid's
/// row count.
///
/// This is a REFINErs extension (OpenRefine master has no
/// hidden-characters facet); it is documented here as beyond-parity.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HiddenCharFacetStats {
    /// Non-null cells whose rendered text contains at least one hidden
    /// character.
    pub with_hidden: usize,
    /// Non-null cells whose rendered text is free of hidden characters.
    pub without_hidden: usize,
    /// `null` cells (no text to inspect).
    pub null_count: usize,
}

/// Whether a char is "hidden": a Unicode control character
/// (`char::is_control`) or an invisible format character — zero-width
/// spaces/joiners (U+200B–U+200F), bidi controls (U+202A–U+202E),
/// word joiners (U+2060–U+2064) and the BOM/zero-width no-break space
/// (U+FEFF).
fn is_hidden_char(c: char) -> bool {
    c.is_control()
        || ('\u{200B}'..='\u{200F}').contains(&c)
        || ('\u{202A}'..='\u{202E}').contains(&c)
        || ('\u{2060}'..='\u{2064}').contains(&c)
        || c == '\u{FEFF}'
}

/// Computes the hidden-characters facet of the column at `col_index`
/// (#5207): how many non-null cells contain at least one hidden
/// (control or invisible format) character in their rendered text.
/// `null` cells are counted separately; every other cell is inspected
/// via its rendered text (the same rendering [`text_facet`] uses), so
/// error cells are inspected by their message.
pub fn hidden_char_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<HiddenCharFacetStats, RefineError> {
    check_column(grid, col_index)?;
    let mut stats = HiddenCharFacetStats::default();
    for row in grid.rows() {
        let value = row.get(col_index).expect("row width invariant").value();
        match value {
            CellValue::Null => stats.null_count += 1,
            CellValue::String(s) | CellValue::Error(s) => {
                if s.chars().any(is_hidden_char) {
                    stats.with_hidden += 1;
                } else {
                    stats.without_hidden += 1;
                }
            }
            // Dates are validated ASCII ISO-8601; booleans and numbers
            // always render to printable ASCII without control/format chars.
            CellValue::Date(_) | CellValue::Boolean(_) | CellValue::Number(_) => {
                stats.without_hidden += 1;
            }
        }
    }
    Ok(stats)
}

/// Counts of starred and unstarred rows, computed by [`star_facet`].
///
/// Star/flag state lives on the row (not on cells), so these are
/// row-level facets — they take no column index, unlike the per-column
/// facets above. Mirrors OpenRefine's star facet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StarFacetStats {
    /// Rows marked as starred.
    pub starred: usize,
    /// Rows not starred.
    pub unstarred: usize,
}

/// Computes the star facet: how many rows are starred vs unstarred.
///
/// Row-level facet (no column index). Star state is set via
/// [`crate::row::Row::set_starred`] and toggled through
/// [`crate::history::Operation::StarRows`].
pub fn star_facet(grid: &Grid) -> StarFacetStats {
    let mut stats = StarFacetStats::default();
    for row in grid.rows() {
        if row.starred() {
            stats.starred += 1;
        } else {
            stats.unstarred += 1;
        }
    }
    stats
}

/// Counts of flagged and unflagged rows, computed by [`flag_facet`].
///
/// Row-level facet (no column index). Mirrors OpenRefine's flag facet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlagFacetStats {
    /// Rows marked as flagged.
    pub flagged: usize,
    /// Rows not flagged.
    pub unflagged: usize,
}

/// Computes the flag facet: how many rows are flagged vs unflagged.
///
/// Row-level facet (no column index). Flag state is set via
/// [`crate::row::Row::set_flagged`] and toggled through
/// [`crate::history::Operation::FlagRows`].
pub fn flag_facet(grid: &Grid) -> FlagFacetStats {
    let mut stats = FlagFacetStats::default();
    for row in grid.rows() {
        if row.flagged() {
            stats.flagged += 1;
        } else {
            stats.unflagged += 1;
        }
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;

    fn grid_with(col_name: &str, values: Vec<CellValue>) -> Grid {
        let cm = ColumnModel::new(vec![col_name.to_string()]).unwrap();
        let rows = values.into_iter().map(|v| Row::from_values(vec![v])).collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    // text facet counts values and sorts by count then value
    #[test]
    fn text_fct_cnts_vals_sorts_cnt_then_val() {
        let g = grid_with(
            "city",
            vec![
                CellValue::string("Paris"),
                CellValue::string("Lyon"),
                CellValue::string("Paris"),
                CellValue::string("Nice"),
                CellValue::string("Lyon"),
                CellValue::string("Lyon"),
            ],
        );
        assert_eq!(
            text_facet(&g, 0).unwrap(),
            vec![
                ("Lyon".to_string(), 3),
                ("Paris".to_string(), 2),
                ("Nice".to_string(), 1),
            ]
        );
    }

    // text facet skips null but counts other types via display
    #[test]
    fn text_fct_skips_null_but_cnts_other_types() {
        let g = grid_with(
            "mixed",
            vec![
                CellValue::Null,
                CellValue::string(""),
                CellValue::number(3.5),
                CellValue::number(3.5),
                CellValue::boolean(true),
                CellValue::error("boom"),
                CellValue::date("2026-12-20T15:48:18Z").unwrap(),
            ],
        );
        let facet = text_facet(&g, 0).unwrap();
        // Null skipped; counts descend, ties broken by value ascending
        // ("" < "2026-..." < "boom" < "true").
        assert_eq!(
            facet,
            vec![
                ("3.5".to_string(), 2),
                ("".to_string(), 1),
                ("2026-12-20T15:48:18Z".to_string(), 1),
                ("boom".to_string(), 1),
                ("true".to_string(), 1),
            ]
        );
        // Null contributed nothing: total counted == 6 of 7 cells.
        let total: usize = facet.iter().map(|(_, c)| c).sum();
        assert_eq!(total, 6);
    }

    // text facet empty grid and all null column
    #[test]
    fn text_fct_emp_grid_and_all_null_col() {
        let empty = grid_with("c", vec![]);
        assert_eq!(text_facet(&empty, 0).unwrap(), vec![]);

        let all_null = grid_with("c", vec![CellValue::Null, CellValue::Null]);
        assert_eq!(text_facet(&all_null, 0).unwrap(), vec![]);
    }

    #[test]
    fn text_facet_rejects_out_of_bounds_column() {
        let g = grid_with("c", vec![CellValue::string("x")]);
        assert!(matches!(
            text_facet(&g, 1).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 1, len: 1 }
        ));
    }

    #[test]
    fn numeric_facet_computes_stats_and_buckets() {
        let g = grid_with(
            "n",
            vec![
                CellValue::number(1.0),
                CellValue::number(2.0),
                CellValue::number(3.0),
                CellValue::number(4.0),
                CellValue::number(5.0),
            ],
        );
        let stats = numeric_facet_with_buckets(&g, 0, 4).unwrap();
        assert_eq!(stats.count, 5);
        assert_eq!(stats.null_count, 0);
        assert_eq!(stats.non_numeric_count, 0);
        assert_eq!(stats.min, 1.0);
        assert_eq!(stats.max, 5.0);
        assert_eq!(stats.mean, 3.0);
        assert_eq!(stats.buckets.len(), 4);
        // Bucket widths are equal: (5-1)/4 = 1.
        assert_eq!(stats.buckets[0], (1.0, 2.0, 1));
        assert_eq!(stats.buckets[1], (2.0, 3.0, 1));
        assert_eq!(stats.buckets[2], (3.0, 4.0, 1));
        // The max value lands in the last (inclusive) bucket.
        assert_eq!(stats.buckets[3], (4.0, 5.0, 2));
        let total: usize = stats.buckets.iter().map(|(_, _, c)| c).sum();
        assert_eq!(total, stats.count);
    }

    // numeric facet separates null and non numeric counts
    #[test]
    fn num_fct_separates_null_and_non_num_cnts() {
        let g = grid_with(
            "n",
            vec![
                CellValue::number(10.0),
                CellValue::Null,
                CellValue::string("abc"),
                CellValue::boolean(false),
                CellValue::error("e"),
                CellValue::Number(f64::NAN),
                CellValue::number(20.0),
            ],
        );
        let stats = numeric_facet(&g, 0).unwrap();
        assert_eq!(stats.count, 2);
        assert_eq!(stats.null_count, 1);
        assert_eq!(stats.non_numeric_count, 4);
        assert_eq!(stats.min, 10.0);
        assert_eq!(stats.max, 20.0);
        assert_eq!(stats.mean, 15.0);
        let total: usize = stats.buckets.iter().map(|(_, _, c)| c).sum();
        assert_eq!(total, 2);
    }

    // numeric facet empty grid and all null column
    #[test]
    fn num_fct_emp_grid_and_all_null_col() {
        let empty = grid_with("n", vec![]);
        let stats = numeric_facet(&empty, 0).unwrap();
        assert_eq!(stats.count, 0);
        assert!(stats.min.is_nan());
        assert!(stats.max.is_nan());
        assert!(stats.mean.is_nan());
        assert!(stats.buckets.is_empty());

        let all_null = grid_with("n", vec![CellValue::Null, CellValue::Null, CellValue::Null]);
        let stats = numeric_facet(&all_null, 0).unwrap();
        assert_eq!(stats.count, 0);
        assert_eq!(stats.null_count, 3);
        assert_eq!(stats.non_numeric_count, 0);
        assert!(stats.buckets.is_empty());
    }

    // numeric facet single value yields one degenerate bucket
    #[test]
    fn num_fct_single_val_yields_one_degenerate() {
        let g = grid_with("n", vec![CellValue::number(7.0), CellValue::number(7.0)]);
        let stats = numeric_facet(&g, 0).unwrap();
        assert_eq!(stats.count, 2);
        assert_eq!(stats.min, 7.0);
        assert_eq!(stats.max, 7.0);
        assert_eq!(stats.mean, 7.0);
        assert_eq!(stats.buckets, vec![(7.0, 7.0, 2)]);
    }

    // numeric facet default bucket count is ten
    #[test]
    fn num_fct_dfl_bucket_cnt_is_ten() {
        let values: Vec<CellValue> = (0..100).map(|i| CellValue::number(i as f64)).collect();
        let g = grid_with("n", values);
        let stats = numeric_facet(&g, 0).unwrap();
        assert_eq!(stats.buckets.len(), DEFAULT_BUCKET_COUNT);
        assert_eq!(stats.buckets.len(), 10);
        let total: usize = stats.buckets.iter().map(|(_, _, c)| c).sum();
        assert_eq!(total, 100);
        // 0..99 over 10 buckets of width 9.9: first bucket [0, 9.9) holds 0..9.
        assert_eq!(stats.buckets[0].2, 10);
    }

    // numeric facet bucket count is clamped to one
    #[test]
    fn num_fct_bucket_cnt_is_clamped_to_one() {
        let g = grid_with("n", vec![CellValue::number(1.0), CellValue::number(2.0)]);
        let stats = numeric_facet_with_buckets(&g, 0, 0).unwrap();
        assert_eq!(stats.buckets.len(), 1);
        assert_eq!(stats.buckets[0].2, 2);
    }

    // numeric facet rejects out of bounds column
    #[test]
    fn numeric_facet_rejects_oob_column() {
        let g = grid_with("n", vec![CellValue::number(1.0)]);
        assert!(matches!(
            numeric_facet(&g, 5).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 1 }
        ));
    }

    // ----- recon facets ------------------------------------------------------

    use crate::recon::{Recon, ReconCandidate};

    /// A recon state whose candidates have the given scores; the best
    /// candidate is the first one.
    fn recon_with_candidates(scores: &[f64]) -> Recon {
        Recon {
            candidates: scores
                .iter()
                .map(|&score| ReconCandidate {
                    id: "Q1".to_string(),
                    name: "n".to_string(),
                    types: vec![],
                    score,
                })
                .collect(),
            ..Recon::default()
        }
    }

    fn set_recon(g: &mut Grid, row: usize, recon: Recon) {
        g.row_mut(row)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(recon));
    }

    #[test]
    fn judgment_facet_counts_each_state() {
        let mut g = grid_with("c", vec![CellValue::Null; 6]);
        // Rows 0-1: no recon data.
        set_recon(&mut g, 2, Recon::default()); // judgment None
        set_recon(
            &mut g,
            3,
            Recon {
                judgment: ReconJudgment::Matched,
                ..Recon::default()
            },
        );
        set_recon(
            &mut g,
            4,
            Recon {
                judgment: ReconJudgment::New,
                ..Recon::default()
            },
        );
        set_recon(
            &mut g,
            5,
            Recon {
                judgment: ReconJudgment::Error,
                error: Some("boom".to_string()),
                ..Recon::default()
            },
        );
        assert_eq!(
            judgment_facet(&g, 0).unwrap(),
            JudgmentFacetStats {
                no_recon: 2,
                none: 1,
                matched: 1,
                new: 1,
                error: 1,
            }
        );
    }

    #[test]
    fn judgment_facet_empty_grid_and_bad_column() {
        let empty = grid_with("c", vec![]);
        assert_eq!(
            judgment_facet(&empty, 0).unwrap(),
            JudgmentFacetStats::default()
        );
        let g = grid_with("c", vec![CellValue::Null]);
        assert!(matches!(
            judgment_facet(&g, 5).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 1 }
        ));
    }

    // best score facet stats over best candidate scores
    #[test]
    fn best_score_fct_stats_over_best_candidate() {
        let mut g = grid_with("c", vec![CellValue::Null; 4]);
        // Best candidate scores: 100 (first of two) and 50.
        set_recon(&mut g, 0, recon_with_candidates(&[100.0, 60.0]));
        set_recon(&mut g, 1, recon_with_candidates(&[50.0]));
        // Row 2: no recon data; row 3: recon without candidates.
        set_recon(&mut g, 3, Recon::default());

        let stats = best_score_facet_with_buckets(&g, 0, 2).unwrap();
        assert_eq!(stats.count, 2);
        assert_eq!(stats.null_count, 2);
        assert_eq!(stats.non_numeric_count, 0);
        assert_eq!(stats.min, 50.0);
        assert_eq!(stats.max, 100.0);
        assert_eq!(stats.mean, 75.0);
        assert_eq!(
            stats.buckets,
            vec![(50.0, 75.0, 1), (75.0, 100.0, 1)]
        );
    }

    // best score facet counts non finite and handles empty
    #[test]
    fn best_score_fct_cnts_non_finite_hnd_emp() {
        let mut g = grid_with("c", vec![CellValue::Null; 2]);
        set_recon(&mut g, 0, recon_with_candidates(&[f64::NAN]));
        // Row 1: no recon data.
        let stats = best_score_facet(&g, 0).unwrap();
        assert_eq!(stats.count, 0);
        assert_eq!(stats.non_numeric_count, 1);
        assert_eq!(stats.null_count, 1);
        assert!(stats.min.is_nan());
        assert!(stats.buckets.is_empty());

        let empty = grid_with("c", vec![]);
        let stats = best_score_facet(&empty, 0).unwrap();
        assert_eq!(stats.count, 0);
        assert_eq!(stats.null_count, 0);

        assert!(matches!(
            best_score_facet(&g, 5).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 1 }
        ));
    }

    // boolean facet counts true false null and other
    #[test]
    fn boolean_fct_cnts_true_false_null_other() {
        let g = grid_with(
            "flag",
            vec![
                CellValue::boolean(true),
                CellValue::boolean(true),
                CellValue::boolean(false),
                CellValue::Null,
                CellValue::string("true"),
                CellValue::number(1.0),
                CellValue::date("2026-12-20T15:48:18Z").unwrap(),
                CellValue::error("boom"),
            ],
        );
        let stats = boolean_facet(&g, 0).unwrap();
        assert_eq!(stats.true_count, 2);
        assert_eq!(stats.false_count, 1);
        assert_eq!(stats.null_count, 1);
        // Strings (even "true"), numbers, dates and errors are "other".
        assert_eq!(stats.other_count, 4);
        // The four counts sum to the row count.
        assert_eq!(
            stats.true_count + stats.false_count + stats.null_count + stats.other_count,
            8
        );
    }

    // boolean facet all boolean empty and out of bounds
    #[test]
    fn boolean_facet_all_boolean_empty_and_oob() {
        let g = grid_with(
            "flag",
            vec![CellValue::boolean(true), CellValue::boolean(true)],
        );
        let stats = boolean_facet(&g, 0).unwrap();
        assert_eq!(
            stats,
            BooleanFacetStats {
                true_count: 2,
                false_count: 0,
                null_count: 0,
                other_count: 0,
            }
        );

        let empty = grid_with("flag", vec![]);
        assert_eq!(boolean_facet(&empty, 0).unwrap(), BooleanFacetStats::default());

        assert!(matches!(
            boolean_facet(&g, 5).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 1 }
        ));
    }

    // ----- cross-column search (#213) ----------------------------------------

    fn two_col_grid() -> Grid {
        let cm = ColumnModel::new(vec!["city".to_string(), "country".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("Paris"),
                CellValue::string("France"),
            ]),
            Row::from_values(vec![
                CellValue::string("Lyon"),
                CellValue::string("France"),
            ]),
            Row::from_values(vec![CellValue::Null, CellValue::number(30.0)]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    // cross column search matches across columns case insensitively
    #[test]
    fn cross_col_search_match_across_cols_case() {
        let g = two_col_grid();
        // "france" matches the country column of rows 0 and 1 despite
        // the different case; results are in row-major order.
        assert_eq!(
            cross_column_search(&g, "france"),
            vec![
                (0, 1, "France".to_string()),
                (1, 1, "France".to_string()),
            ]
        );
        // Substring match, not just whole-word.
        assert_eq!(
            cross_column_search(&g, "PAR"),
            vec![(0, 0, "Paris".to_string())]
        );
    }

    // cross column search matches rendered non string cells and skips nulls
    #[test]
    fn cross_col_search_match_rendered_non_txt() {
        let g = two_col_grid();
        // The number 30 matches through its rendered text; the null
        // cell of row 2 never matches (an empty query aside).
        assert_eq!(
            cross_column_search(&g, "30"),
            vec![(2, 1, "30".to_string())]
        );
        assert!(cross_column_search(&g, "").is_empty());
        assert!(cross_column_search(&g, "zzz").is_empty());
        let empty = grid_with("c", vec![]);
        assert!(cross_column_search(&empty, "x").is_empty());
    }

    // cross column search unicode and number parity
    #[test]
    fn cross_col_search_uni_and_num_parity() {
        let cm = ColumnModel::new(vec!["a".to_string(), "b".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("Café"),
                CellValue::string("kelvin \u{212A}"),
            ]),
            Row::from_values(vec![CellValue::Number(-0.0), CellValue::Number(12.5)]),
            Row::from_values(vec![CellValue::Boolean(false), CellValue::error("BOOM")]),
        ];
        let g = Grid::with_rows(cm, rows).unwrap();

        assert_eq!(
            cross_column_search(&g, "CAFÉ"),
            vec![(0, 0, "Café".to_string())]
        );
        assert_eq!(
            cross_column_search(&g, "k"),
            vec![(0, 1, "kelvin \u{212A}".to_string())]
        );
        assert_eq!(
            cross_column_search(&g, "-0"),
            vec![(1, 0, "-0".to_string())]
        );
        assert_eq!(
            cross_column_search(&g, "12.5"),
            vec![(1, 1, "12.5".to_string())]
        );
        assert_eq!(
            cross_column_search(&g, "FALSE"),
            vec![(2, 0, "false".to_string())]
        );
        assert_eq!(
            cross_column_search(&g, "boom"),
            vec![(2, 1, "BOOM".to_string())]
        );
    }

    // blank facet handles ascii and unicode whitespace
    #[test]
    fn blank_fct_hnd_ascii_and_uni_ws() {
        let g = grid_with(
            "s",
            vec![
                CellValue::Null,
                CellValue::string(""),
                CellValue::string("   \t\n"),
                CellValue::string("\u{00A0}"),
                CellValue::string("hello"),
                CellValue::string(" leading"),
                CellValue::string("é"),
            ],
        );
        let stats = blank_facet(&g, 0).unwrap();
        assert_eq!(stats.null_count, 1);
        assert_eq!(stats.empty_count, 1);
        assert_eq!(stats.whitespace_count, 2);
        assert_eq!(stats.non_blank_count, 3);
    }

    // ----- facet value labels (#1011) ----------------------------------------

    // facet value labels set get remove and json round trip
    #[test]
    fn fct_val_lbls_set_get_remove_and_json_rt() {
        let mut labels = FacetValueLabels::new();
        assert!(labels.is_empty());
        labels.set("US", "United States");
        labels.set("FR", "France");
        assert_eq!(labels.len(), 2);
        assert_eq!(labels.get("US"), Some("United States"));
        assert_eq!(labels.get("DE"), None);
        // An empty label removes the entry.
        labels.set("FR", "");
        assert_eq!(labels.get("FR"), None);
        assert_eq!(labels.len(), 1);
        labels.set("FR", "France");
        labels.remove("US");
        assert_eq!(labels.get("US"), None);

        let json = labels.to_json();
        let parsed = FacetValueLabels::from_json(&json).unwrap();
        assert_eq!(parsed, labels);
        // Malformed shapes are rejected.
        assert!(FacetValueLabels::from_json(&serde_json::json!([1, 2])).is_err());
        assert!(FacetValueLabels::from_json(&serde_json::json!({"US": 5})).is_err());
    }

    // text facet with labels overlays display strings only
    #[test]
    fn text_fct_lbls_overlays_display_txts() {
        let g = grid_with(
            "country",
            vec![
                CellValue::string("US"),
                CellValue::string("US"),
                CellValue::string("FR"),
                CellValue::string("DE"),
            ],
        );
        let mut labels = FacetValueLabels::new();
        labels.set("US", "United States");
        labels.set("FR", "United States"); // two raws may share a label
        let facet = text_facet_with_labels(&g, 0, &labels).unwrap();
        // Counts and ordering follow the RAW values (US: 2 first, then
        // DE and FR by raw value ascending); only the strings shown
        // are replaced. The two raws sharing a label stay separate.
        assert_eq!(
            facet,
            vec![
                ("United States".to_string(), 2),
                ("DE".to_string(), 1),
                ("United States".to_string(), 1),
            ]
        );
        // An empty overlay is exactly the plain text facet.
        assert_eq!(
            text_facet_with_labels(&g, 0, &FacetValueLabels::new()).unwrap(),
            text_facet(&g, 0).unwrap()
        );
    }

    #[test]
    fn cell_type_facet_counts_each_variant() {
        // #2222 (REFINErs extension).
        let g = grid_with(
            "c",
            vec![
                CellValue::Null,
                CellValue::string("x"),
                CellValue::string(""),
                CellValue::number(1.5),
                CellValue::Number(f64::NAN),
                CellValue::boolean(true),
                CellValue::boolean(false),
                CellValue::date("2026-12-20T15:48:18Z").unwrap(),
                CellValue::error("boom"),
            ],
        );
        let stats = cell_type_facet(&g, 0).unwrap();
        assert_eq!(
            stats,
            CellTypeFacetStats {
                null_count: 1,
                string_count: 2,
                number_count: 2,
                boolean_count: 2,
                date_count: 1,
                error_count: 1,
            }
        );
        // The six counts sum to the row count.
        assert_eq!(
            stats.null_count
                + stats.string_count
                + stats.number_count
                + stats.boolean_count
                + stats.date_count
                + stats.error_count,
            9
        );
        // Empty grid and bad column.
        let empty = grid_with("c", vec![]);
        assert_eq!(cell_type_facet(&empty, 0).unwrap(), CellTypeFacetStats::default());
        assert!(matches!(
            cell_type_facet(&g, 5).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 1 }
        ));
    }

    // hidden char facet counts control and format characters
    #[test]
    fn hidden_char_fct_cnts_control_and_fmt_chs() {
        // #5207 (REFINErs extension).
        let g = grid_with(
            "c",
            vec![
                CellValue::string("clean"),
                CellValue::string("tab\there"),
                CellValue::string("zero\u{200B}width"),
                CellValue::string("bom\u{FEFF}inside"),
                CellValue::string("bidi\u{202E}control"),
                CellValue::Null,
                CellValue::number(42.0),
                CellValue::error("err\u{7}or"),
            ],
        );
        let stats = hidden_char_facet(&g, 0).unwrap();
        assert_eq!(
            stats,
            HiddenCharFacetStats {
                with_hidden: 5,
                without_hidden: 2,
                null_count: 1,
            }
        );
        assert_eq!(stats.with_hidden + stats.without_hidden + stats.null_count, 8);
        // Empty grid and bad column.
        let empty = grid_with("c", vec![]);
        assert_eq!(hidden_char_facet(&empty, 0).unwrap(), HiddenCharFacetStats::default());
        assert!(matches!(
            hidden_char_facet(&g, 5).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 5, len: 1 }
        ));
    }

    // ---- New facet types: blank, duplicates, word, text-length ----

    #[test]
    fn blank_facet_counts_all_blank_states() {
        let g = grid_with(
            "c",
            vec![
                CellValue::Null,
                CellValue::string(""),
                CellValue::string("   "),
                CellValue::string("hello"),
                CellValue::number(42.0),
            ],
        );
        let stats = blank_facet(&g, 0).unwrap();
        assert_eq!(stats.null_count, 1);
        assert_eq!(stats.empty_count, 1);
        assert_eq!(stats.whitespace_count, 1);
        assert_eq!(stats.non_blank_count, 2);
        assert_eq!(stats.total_blank(), 3);
    }

    #[test]
    fn blank_facet_empty_grid() {
        let g = grid_with("c", vec![]);
        let stats = blank_facet(&g, 0).unwrap();
        assert_eq!(stats.total_blank(), 0);
        assert_eq!(stats.non_blank_count, 0);
    }

    #[test]
    fn duplicates_facet_finds_repeated_values() {
        let g = grid_with(
            "c",
            vec![
                CellValue::string("apple"),
                CellValue::string("banana"),
                CellValue::string("apple"),
                CellValue::string("cherry"),
                CellValue::string("banana"),
                CellValue::string("apple"),
                CellValue::Null,
            ],
        );
        let dups = duplicates_facet(&g, 0).unwrap();
        // apple (3) and banana (2) are duplicates; cherry (1) is not.
        assert_eq!(dups.len(), 2);
        assert_eq!(dups[0], ("apple".to_string(), 3));
        assert_eq!(dups[1], ("banana".to_string(), 2));
    }

    #[test]
    fn duplicates_facet_no_duplicates() {
        let g = grid_with(
            "c",
            vec![
                CellValue::string("a"),
                CellValue::string("b"),
                CellValue::string("c"),
            ],
        );
        let dups = duplicates_facet(&g, 0).unwrap();
        assert!(dups.is_empty());
    }

    #[test]
    fn word_facet_splits_and_counts() {
        let g = grid_with(
            "c",
            vec![
                CellValue::string("hello world"),
                CellValue::string("hello rust"),
                CellValue::string("world of rust"),
                CellValue::Null,
            ],
        );
        let words = word_facet(&g, 0).unwrap();
        // hello:2, world:2, rust:2, of:1
        assert_eq!(words.len(), 4);
        // All have count 2 except "of" — sorted by count desc then alpha.
        assert_eq!(words[0].1, 2);
        assert_eq!(words[3], ("of".to_string(), 1));
    }

    #[test]
    fn word_facet_empty_strings_skipped() {
        let g = grid_with(
            "c",
            vec![CellValue::string(""), CellValue::string("  "), CellValue::Null],
        );
        let words = word_facet(&g, 0).unwrap();
        assert!(words.is_empty());
    }

    // text length facet measures string lengths
    #[test]
    fn text_len_fct_measures_txt_lens() {
        let g = grid_with(
            "c",
            vec![
                CellValue::string("ab"),       // len 2
                CellValue::string("abcd"),     // len 4
                CellValue::string("abcdef"),   // len 6
                CellValue::Null,
            ],
        );
        let stats = text_length_facet(&g, 0).unwrap();
        assert_eq!(stats.count, 3);
        assert_eq!(stats.null_count, 1);
        assert_eq!(stats.min, 2.0);
        assert_eq!(stats.max, 6.0);
        assert!((stats.mean - 4.0).abs() < 0.01);
    }

    // text length facet numbers use rendered length
    #[test]
    fn text_len_fct_nums_use_rendered_len() {
        let g = grid_with(
            "c",
            vec![
                CellValue::number(42.0),   // renders as "42" → len 2
                CellValue::number(100.0),  // renders as "100" → len 3
            ],
        );
        let stats = text_length_facet(&g, 0).unwrap();
        assert_eq!(stats.count, 2);
        assert_eq!(stats.min, 2.0);
        assert_eq!(stats.max, 3.0);
    }

    #[test]
    fn new_facets_out_of_bounds() {
        let g = grid_with("c", vec![CellValue::string("x")]);
        assert!(blank_facet(&g, 5).is_err());
        assert!(duplicates_facet(&g, 5).is_err());
        assert!(word_facet(&g, 5).is_err());
        assert!(text_length_facet(&g, 5).is_err());
    }

    // ---- Star/flag facets (row-level) ----

    #[test]
    fn star_facet_counts_starred_rows() {
        let cm = ColumnModel::new(vec!["c".to_string()]).unwrap();
        let mut row0 = Row::from_values(vec![CellValue::string("a")]);
        let mut row1 = Row::from_values(vec![CellValue::string("b")]);
        let row2 = Row::from_values(vec![CellValue::string("c")]);
        row0.set_starred(true);
        row1.set_starred(true);
        let g = Grid::with_rows(cm, vec![row0, row1, row2]).unwrap();

        let stats = star_facet(&g);
        assert_eq!(stats.starred, 2);
        assert_eq!(stats.unstarred, 1);
    }

    #[test]
    fn star_facet_empty_grid() {
        let cm = ColumnModel::new(vec!["c".to_string()]).unwrap();
        let g = Grid::new(cm);
        let stats = star_facet(&g);
        assert_eq!(stats.starred, 0);
        assert_eq!(stats.unstarred, 0);
    }

    #[test]
    fn star_facet_none_starred() {
        let g = grid_with("c", vec![CellValue::string("a"), CellValue::string("b")]);
        let stats = star_facet(&g);
        assert_eq!(stats.starred, 0);
        assert_eq!(stats.unstarred, 2);
    }

    #[test]
    fn flag_facet_counts_flagged_rows() {
        let cm = ColumnModel::new(vec!["c".to_string()]).unwrap();
        let mut row0 = Row::from_values(vec![CellValue::string("a")]);
        let row1 = Row::from_values(vec![CellValue::string("b")]);
        let mut row2 = Row::from_values(vec![CellValue::string("c")]);
        row0.set_flagged(true);
        row2.set_flagged(true);
        let g = Grid::with_rows(cm, vec![row0, row1, row2]).unwrap();

        let stats = flag_facet(&g);
        assert_eq!(stats.flagged, 2);
        assert_eq!(stats.unflagged, 1);
    }

    #[test]
    fn flag_facet_empty_grid() {
        let cm = ColumnModel::new(vec!["c".to_string()]).unwrap();
        let g = Grid::new(cm);
        let stats = flag_facet(&g);
        assert_eq!(stats.flagged, 0);
        assert_eq!(stats.unflagged, 0);
    }

    #[test]
    fn star_and_flag_are_independent() {
        let cm = ColumnModel::new(vec!["c".to_string()]).unwrap();
        let mut row = Row::from_values(vec![CellValue::string("a")]);
        row.set_starred(true);
        let g = Grid::with_rows(cm, vec![row]).unwrap();

        let star_stats = star_facet(&g);
        let flag_stats = flag_facet(&g);
        assert_eq!(star_stats.starred, 1);
        assert_eq!(flag_stats.flagged, 0);
        assert_eq!(flag_stats.unflagged, 1);
    }

    // blank facet handles ascii ws, vtab, nbsp, and mixed strings
    #[test]
    fn blank_fct_handles_ws_edge_cases() {
        let g = grid_with(
            "notes",
            vec![
                CellValue::Null,
                CellValue::string(""),
                CellValue::string("   \t\r\n"),
                CellValue::string("\x0b"),
                CellValue::string("\u{00A0} "),
                CellValue::string("  abc"),
                CellValue::string(" \x0b x"),
                CellValue::string(" \u{00A0}z"),
                CellValue::number(0.0),
            ],
        );
        let sts = blank_facet(&g, 0).unwrap();
        assert_eq!(sts.null_count, 1);
        assert_eq!(sts.empty_count, 1);
        assert_eq!(sts.whitespace_count, 3);
        assert_eq!(sts.non_blank_count, 4);
    }

    // duplicates facet skips singletons on int and mixed columns
    #[test]
    fn dup_fct_skips_singletons_int_mixed() {
        let ints = grid_with(
            "n",
            vec![
                CellValue::number(1.0),
                CellValue::number(2.0),
                CellValue::number(2.0),
                CellValue::number(3.0),
                CellValue::number(2.0),
            ],
        );
        assert_eq!(duplicates_facet(&ints, 0).unwrap(), vec![("2".to_string(), 3)]);

        let mixed = grid_with(
            "m",
            vec![
                CellValue::number(7.0),
                CellValue::string("7"),
                CellValue::string("only"),
                CellValue::Null,
            ],
        );
        assert_eq!(duplicates_facet(&mixed, 0).unwrap(), vec![("7".to_string(), 2)]);
    }
}
