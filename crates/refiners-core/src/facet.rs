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
use std::collections::HashMap;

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
    check_column(grid, col_index)?;
    let mut counts: HashMap<String, usize> = HashMap::new();
    for row in grid.rows() {
        // The row-width invariant guarantees the cell exists.
        let value = row
            .get(col_index)
            .expect("row width invariant")
            .value();
        if value.is_null() {
            continue;
        }
        *counts.entry(value.to_string()).or_insert(0) += 1;
    }
    let mut items: Vec<(String, usize)> = counts.into_iter().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(items)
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

    let mut values: Vec<f64> = Vec::new();
    let mut null_count = 0usize;
    let mut non_numeric_count = 0usize;
    for row in grid.rows() {
        let value = row
            .get(col_index)
            .expect("row width invariant")
            .value();
        match value {
            CellValue::Null => null_count += 1,
            CellValue::Number(n) if n.is_finite() => values.push(*n),
            _ => non_numeric_count += 1,
        }
    }
    Ok(stats_from_values(
        &values,
        null_count,
        non_numeric_count,
        bucket_count,
    ))
}

/// Computes the statistics over collected numeric values, shared by
/// the numeric facet and the best-score facet.
fn stats_from_values(
    values: &[f64],
    null_count: usize,
    non_numeric_count: usize,
    bucket_count: usize,
) -> NumericFacetStats {
    let count = values.len();
    if count == 0 {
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

    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let mean = values.iter().sum::<f64>() / count as f64;

    let buckets = build_buckets(values, min, max, bucket_count.max(1));
    NumericFacetStats {
        count,
        null_count,
        non_numeric_count,
        min,
        max,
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
    let mut values: Vec<f64> = Vec::new();
    let mut null_count = 0usize;
    let mut non_numeric_count = 0usize;
    for row in grid.rows() {
        let cell = row.get(col_index).expect("row width invariant");
        match cell.recon().and_then(|recon| recon.best_candidate()) {
            Some(candidate) if candidate.score.is_finite() => values.push(candidate.score),
            Some(_) => non_numeric_count += 1,
            None => null_count += 1,
        }
    }
    Ok(stats_from_values(
        &values,
        null_count,
        non_numeric_count,
        bucket_count,
    ))
}

/// Builds `n` equal-width buckets over `[min, max]`, or a single
/// degenerate bucket when `min == max`.
fn build_buckets(values: &[f64], min: f64, max: f64, n: usize) -> Vec<(f64, f64, usize)> {
    if min == max {
        return vec![(min, max, values.len())];
    }
    let width = (max - min) / n as f64;
    let mut counts = vec![0usize; n];
    for &v in values {
        // Clamp so the maximum value lands in the last bucket.
        let idx = ((v - min) / width).floor() as isize;
        let idx = idx.clamp(0, n as isize - 1) as usize;
        counts[idx] += 1;
    }
    (0..n)
        .map(|i| {
            let lo = min + i as f64 * width;
            // Make the last bucket's upper bound exactly `max`.
            let hi = if i == n - 1 { max } else { min + (i + 1) as f64 * width };
            (lo, hi, counts[i])
        })
        .collect()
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
    let needle = query.to_lowercase();
    let mut hits = Vec::new();
    for (row_index, row) in grid.rows().iter().enumerate() {
        for (col_index, cell) in row.cells().iter().enumerate() {
            let value = cell.value();
            if value.is_null() {
                continue;
            }
            let rendered = value.to_string();
            if rendered.to_lowercase().contains(&needle) {
                hits.push((row_index, col_index, rendered));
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
    Ok(text_facet(grid, col_index)?
        .into_iter()
        .map(|(value, count)| {
            let shown = labels.get(&value).unwrap_or(value.as_str()).to_string();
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
pub fn blank_facet(
    grid: &Grid,
    col_index: usize,
) -> Result<BlankFacetStats, RefineError> {
    check_column(grid, col_index)?;
    let mut stats = BlankFacetStats::default();
    for row in grid.rows() {
        let value = row
            .get(col_index)
            .expect("row width invariant")
            .value();
        match value {
            CellValue::Null => stats.null_count += 1,
            CellValue::String(s) if s.is_empty() => stats.empty_count += 1,
            CellValue::String(s) if s.trim().is_empty() => stats.whitespace_count += 1,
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
    let all = text_facet(grid, col_index)?;
    Ok(all.into_iter().filter(|(_, count)| *count > 1).collect())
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
    let mut counts: HashMap<String, usize> = HashMap::new();
    for row in grid.rows() {
        let value = row
            .get(col_index)
            .expect("row width invariant")
            .value();
        if value.is_null() {
            continue;
        }
        let text = value.to_string();
        for word in text.split_whitespace() {
            *counts.entry(word.to_string()).or_insert(0) += 1;
        }
    }
    let mut items: Vec<(String, usize)> = counts.into_iter().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(items)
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
    let mut values: Vec<f64> = Vec::new();
    let mut null_count = 0usize;
    for row in grid.rows() {
        let value = row
            .get(col_index)
            .expect("row width invariant")
            .value();
        match value {
            CellValue::Null => null_count += 1,
            other => values.push(other.to_string().len() as f64),
        }
    }
    Ok(stats_from_values(&values, null_count, 0, DEFAULT_BUCKET_COUNT))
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
        if value.is_null() {
            stats.null_count += 1;
        } else if value.to_string().chars().any(is_hidden_char) {
            stats.with_hidden += 1;
        } else {
            stats.without_hidden += 1;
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

    #[test]
    fn text_facet_counts_values_and_sorts_by_count_then_value() {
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

    #[test]
    fn text_facet_skips_null_but_counts_other_types_via_display() {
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

    #[test]
    fn text_facet_empty_grid_and_all_null_column() {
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

    #[test]
    fn numeric_facet_separates_null_and_non_numeric_counts() {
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

    #[test]
    fn numeric_facet_empty_grid_and_all_null_column() {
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

    #[test]
    fn numeric_facet_single_value_yields_one_degenerate_bucket() {
        let g = grid_with("n", vec![CellValue::number(7.0), CellValue::number(7.0)]);
        let stats = numeric_facet(&g, 0).unwrap();
        assert_eq!(stats.count, 2);
        assert_eq!(stats.min, 7.0);
        assert_eq!(stats.max, 7.0);
        assert_eq!(stats.mean, 7.0);
        assert_eq!(stats.buckets, vec![(7.0, 7.0, 2)]);
    }

    #[test]
    fn numeric_facet_default_bucket_count_is_ten() {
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

    #[test]
    fn numeric_facet_bucket_count_is_clamped_to_one() {
        let g = grid_with("n", vec![CellValue::number(1.0), CellValue::number(2.0)]);
        let stats = numeric_facet_with_buckets(&g, 0, 0).unwrap();
        assert_eq!(stats.buckets.len(), 1);
        assert_eq!(stats.buckets[0].2, 2);
    }

    #[test]
    fn numeric_facet_rejects_out_of_bounds_column() {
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

    #[test]
    fn best_score_facet_stats_over_best_candidate_scores() {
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

    #[test]
    fn best_score_facet_counts_non_finite_and_handles_empty() {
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

    #[test]
    fn boolean_facet_counts_true_false_null_and_other() {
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

    #[test]
    fn boolean_facet_all_boolean_empty_and_out_of_bounds() {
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

    #[test]
    fn cross_column_search_matches_across_columns_case_insensitively() {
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

    #[test]
    fn cross_column_search_matches_rendered_non_string_cells_and_skips_nulls() {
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

    // ----- facet value labels (#1011) ----------------------------------------

    #[test]
    fn facet_value_labels_set_get_remove_and_json_round_trip() {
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

    #[test]
    fn text_facet_with_labels_overlays_display_strings_only() {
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

    #[test]
    fn hidden_char_facet_counts_control_and_format_characters() {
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

    #[test]
    fn text_length_facet_measures_string_lengths() {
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

    #[test]
    fn text_length_facet_numbers_use_rendered_length() {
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
}
