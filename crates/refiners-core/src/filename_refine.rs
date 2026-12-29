//! Pure-Rust, zero-dependency batch filename refinement & standardization engine.
//!
//! Custom-built for REFINErs' diverse data-cleaning workflows (no single crate
//! covers delimiter swapping, token reordering/dropping, pattern templates,
//! creation/modification date embedding, natural-sort numeric zero-padding,
//! adding/removing/replacing extensions, cross-platform sanitization, and
//! case-insensitive collision resolution while staying `wasm32`-clean and
//! zero-`unsafe`).
//!
//! All batch helpers are non-mutating and deterministic, returning structured
//! previews suitable for UI review, undoable `Operation::MassEdit` application,
//! JSON export, and POSIX-quoted `mv -n` script generation.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use crate::error::RefineError;
use crate::grid::Grid;
use crate::value::CellValue;

/// Hard cap on numeric zero-padding width to prevent accidental huge allocations.
const MAX_PAD_WIDTH: usize = 32;

/// Reserved Windows device base names (case-insensitive, matched before `.`).
const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Case conversion applied to the refined filename stem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilenameCase {
    Preserve,
    Lower,
    Upper,
    Title,
    Camel,
    Snake,
    Kebab,
}

/// Strategy used to split a filename stem into reorderable tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SplitStrategy {
    /// Split on an exact literal delimiter string (e.g. `"_"`, `"-"`, `" "`).
    Delimiter(String),
    /// Split on any character present in the given set (e.g. `"_- ."`).
    AnyOf(String),
    /// Split on Unicode whitespace, `_`, or `-`.
    WhitespaceAndPunct,
    /// Split on camelCase / PascalCase and letter↔digit boundaries.
    CamelCase,
}

/// Action applied to the filename extension.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum ExtensionAction {
    /// Preserve the existing extension (optionally lowercased by `lowercase_extension`).
    #[default]
    Keep,
    /// Strip the extension completely.
    Remove,
    /// Add the extension (with or without leading `.`) only when none is present.
    Add(String),
    /// Replace the existing extension with this value, or add it if none is present.
    Replace(String),
    /// Ensure the filename ends with this extension (adding if missing, replacing if different).
    Ensure(String),
}

/// Format used when embedding a creation or modification date into a filename.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DateFormat {
    /// `YYYY-MM-DD` (default, ISO-8601 extended).
    #[default]
    IsoDate,
    /// `YYYYMMDD` (compact ISO-8601 basic).
    CompactDate,
    /// `YYYY-MM`.
    YearMonth,
    /// `YYYY`.
    Year,
    /// Filename-safe `YYYY-MM-DDTHH-MM-SSZ` (replaces `:` with `-` for Windows safety).
    IsoDateTimeSafe,
}

/// Which timestamp source to embed when `date_position != DateEmbedPosition::None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DateSource {
    #[default]
    Created,
    Modified,
}

/// Where to embed the chosen timestamp relative to the stem (when no `pattern` overrides it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DateEmbedPosition {
    #[default]
    None,
    Prefix,
    Suffix,
}

/// Optional per-file metadata passed alongside filenames during batch standardization.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileMetadata {
    /// Creation date/timestamp (e.g. `"2026-03-14"` or `"2026-03-14T09:30:00Z"`).
    pub created: Option<String>,
    /// Modification date/timestamp (e.g. `"2026-12-28"` or `"2026-12-28T15:45:00Z"`).
    pub modified: Option<String>,
    /// Optional extra key/value fields usable as `{col:<name>}` in `pattern`.
    pub fields: HashMap<String, String>,
}

/// Configuration for refining and standardizing filenames individually or in batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilenameOptions {
    /// How to split the stem into tokens.
    pub split: SplitStrategy,
    /// Delimiter inserted between output tokens (empty string removes delimiters).
    pub join_delimiter: String,
    /// Optional 0-based token reorder/select/duplicate sequence (e.g. `[2, 0, 1]`).
    /// When `None`, tokens are kept in original order minus `drop_indices`.
    pub token_order: Option<Vec<usize>>,
    /// 0-based token indices to drop when `token_order` is `None`.
    pub drop_indices: Vec<usize>,
    /// Skip empty tokens produced by repeated/leading/trailing delimiters.
    pub drop_empty: bool,
    /// Collapse consecutive identical tokens (case-sensitive).
    pub dedupe_adjacent_tokens: bool,
    /// Optional prefix prepended to the stem (before the extension).
    pub prefix: String,
    /// Optional suffix appended to the stem (before the extension).
    pub suffix: String,
    /// Ordered literal `(from, to)` replacements applied to the stem before splitting.
    pub replace_rules: Vec<(String, String)>,
    /// Optional width to zero-pad ASCII digit runs (e.g. `Some(3)` -> `"ch2"` becomes `"ch002"`).
    pub pad_numbers_to: Option<usize>,
    /// Case conversion applied to output tokens/stem.
    pub case: FilenameCase,
    /// Optional pattern template for standardizing the stem, e.g.
    /// `"{created}_{stem}"`, `"{index:04}_{token1}_{token0}"`, or
    /// `"{modified_compact}-{col:author}-{lower_stem}"`.
    /// Supported placeholders: `{stem}`, `{raw_stem}`, `{lower_stem}`, `{upper_stem}`,
    /// `{ext}`, `{index}`, `{index:0N}`, `{tokenN}`, `{created}`, `{modified}`,
    /// `{created_date}`, `{modified_date}`, `{created_compact}`, `{modified_compact}`,
    /// `{created_year}`, `{modified_year}`, and `{col:<name>}`.
    pub pattern: Option<String>,
    /// Optional timestamp embedding when `pattern` is `None`.
    pub date_position: DateEmbedPosition,
    /// Which timestamp (`Created` or `Modified`) to embed.
    pub date_source: DateSource,
    /// Format used for embedded dates and `{created}` / `{modified}` placeholders.
    pub date_format: DateFormat,
    /// Starting index for `{index}` / `{index:0N}` placeholders (default `1`).
    pub index_start: usize,
    /// Keep the trailing `.ext` separate from stem refinement (dotfiles like `.gitignore`
    /// have no extension unless another dot follows).
    pub preserve_extension: bool,
    /// Lowercase the preserved extension (e.g. `.PDF` -> `.pdf`).
    pub lowercase_extension: bool,
    /// Add, remove, replace, ensure, or keep the extension.
    pub extension_action: ExtensionAction,
    /// Replace OS-invalid characters (`<>:"/\|?*`, control chars), trim trailing dots/spaces,
    /// and prefix reserved Windows device names with `_`.
    pub sanitize_cross_platform: bool,
    /// Maximum total filename length in Unicode scalar values (preserving extension when possible).
    pub max_length: Option<usize>,
    /// Append `_2`, `_3`, ... before the extension when two refined names collide.
    pub dedupe_collisions: bool,
    /// Detect collisions case-insensitively (recommended for macOS/Windows portability).
    pub case_insensitive_collisions: bool,
}

impl Default for FilenameOptions {
    fn default() -> Self {
        Self {
            split: SplitStrategy::WhitespaceAndPunct,
            join_delimiter: "_".to_string(),
            token_order: None,
            drop_indices: Vec::new(),
            drop_empty: true,
            dedupe_adjacent_tokens: false,
            prefix: String::new(),
            suffix: String::new(),
            replace_rules: Vec::new(),
            pad_numbers_to: None,
            case: FilenameCase::Preserve,
            pattern: None,
            date_position: DateEmbedPosition::None,
            date_source: DateSource::Created,
            date_format: DateFormat::IsoDate,
            index_start: 1,
            preserve_extension: true,
            lowercase_extension: true,
            extension_action: ExtensionAction::Keep,
            sanitize_cross_platform: true,
            max_length: None,
            dedupe_collisions: true,
            case_insensitive_collisions: true,
        }
    }
}

/// One row of a dry-run batch filename refinement preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilenamePreviewItem {
    pub row: usize,
    pub original: String,
    pub refined: String,
    pub changed: bool,
    pub collision_resolved: bool,
    pub sanitized: bool,
    pub truncated: bool,
}

impl FilenamePreviewItem {
    pub fn to_json(&self) -> Value {
        json!({
            "row": self.row,
            "original": self.original,
            "refined": self.refined,
            "changed": self.changed,
            "collision_resolved": self.collision_resolved,
            "sanitized": self.sanitized,
            "truncated": self.truncated,
        })
    }
}

/// Summary and per-item preview of a batch filename refinement pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilenameBatchReport {
    pub items: Vec<FilenamePreviewItem>,
    pub changed_count: usize,
    pub collision_count: usize,
    pub sanitized_count: usize,
    pub truncated_count: usize,
    pub empty_count: usize,
}

impl FilenameBatchReport {
    /// Serializes this batch report to JSON for UI/API/MCP consumption.
    pub fn to_json(&self) -> Value {
        json!({
            "changed_count": self.changed_count,
            "collision_count": self.collision_count,
            "sanitized_count": self.sanitized_count,
            "truncated_count": self.truncated_count,
            "empty_count": self.empty_count,
            "items": self.items.iter().map(FilenamePreviewItem::to_json).collect::<Vec<_>>(),
        })
    }

    /// Generates a conservative POSIX shell script of single-quoted `mv -n --`
    /// commands for every changed item (non-empty refined name).
    pub fn to_shell_script(&self) -> String {
        let mut out = String::from("#!/usr/bin/env sh\nset -eu\n");
        for item in &self.items {
            if !item.changed || item.refined.is_empty() {
                continue;
            }
            out.push_str("mv -n -- ");
            push_posix_quoted(&mut out, &item.original);
            out.push(' ');
            push_posix_quoted(&mut out, &item.refined);
            out.push('\n');
        }
        out
    }
}

/// Splits a filename into `(stem, ext_with_dot)`.
///
/// Dotfiles without a second dot (such as `.gitignore`) return `(".gitignore", "")`.
/// When `preserve_extension` is `false`, returns `(name, "")`.
pub fn split_filename_stem_ext(name: &str, preserve_extension: bool) -> (&str, &str) {
    if !preserve_extension {
        return (name, "");
    }
    let Some(dot_idx) = name.rfind('.') else {
        return (name, "");
    };
    if dot_idx == 0 || dot_idx + 1 == name.len() {
        return (name, "");
    }
    (&name[..dot_idx], &name[dot_idx..])
}

/// Tokenizes a filename stem using `strategy`.
pub fn tokenize_stem(stem: &str, strategy: &SplitStrategy, drop_empty: bool) -> Vec<String> {
    let raw: Vec<String> = match strategy {
        SplitStrategy::Delimiter(delim) if !delim.is_empty() => {
            stem.split(delim.as_str()).map(str::to_string).collect()
        }
        SplitStrategy::Delimiter(_) => {
            if stem.is_empty() {
                Vec::new()
            } else {
                vec![stem.to_string()]
            }
        }
        SplitStrategy::AnyOf(chars) => {
            let set: HashSet<char> = chars.chars().collect();
            stem.split(|c| set.contains(&c))
                .map(str::to_string)
                .collect()
        }
        SplitStrategy::WhitespaceAndPunct => stem
            .split(|c: char| c.is_whitespace() || c == '_' || c == '-')
            .map(str::to_string)
            .collect(),
        SplitStrategy::CamelCase => split_camel_and_digits(stem),
    };

    if drop_empty {
        raw.into_iter().filter(|t| !t.is_empty()).collect()
    } else {
        raw
    }
}

/// Formats an ISO-8601 date/timestamp string (or `YYYY-MM-DD` / `YYYY/MM/DD`)
/// into the requested filename-safe [`DateFormat`].
///
/// Returns `None` if no valid date components can be parsed.
pub fn format_date_for_filename(input: &str, format: DateFormat) -> Option<String> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    // Accept YYYY-MM-DD... or YYYY/MM/DD... or YYYYMMDD...
    let (year, month, day, time_part) = if bytes.len() >= 10
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && matches!(bytes[4], b'-' | b'/')
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && matches!(bytes[7], b'-' | b'/')
        && bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        let time = if bytes.len() >= 19
            && matches!(bytes[10], b'T' | b't' | b' ')
            && bytes[11..13].iter().all(u8::is_ascii_digit)
            && bytes[13] == b':'
            && bytes[14..16].iter().all(u8::is_ascii_digit)
            && bytes[16] == b':'
            && bytes[17..19].iter().all(u8::is_ascii_digit)
        {
            Some((&s[11..13], &s[14..16], &s[17..19]))
        } else {
            None
        };
        (&s[..4], &s[5..7], &s[8..10], time)
    } else if bytes.len() >= 8 && bytes[..8].iter().all(u8::is_ascii_digit) {
        (&s[..4], &s[4..6], &s[6..8], None)
    } else if bytes.len() == 4 && bytes.iter().all(u8::is_ascii_digit) {
        return match format {
            DateFormat::Year => Some(s.to_string()),
            _ => Some(s.to_string()),
        };
    } else {
        return None;
    };

    let m_num: u32 = month.parse().ok()?;
    let d_num: u32 = day.parse().ok()?;
    if !(1..=12).contains(&m_num) || !(1..=31).contains(&d_num) {
        return None;
    }

    let out = match format {
        DateFormat::IsoDate => format!("{year}-{month}-{day}"),
        DateFormat::CompactDate => format!("{year}{month}{day}"),
        DateFormat::YearMonth => format!("{year}-{month}"),
        DateFormat::Year => year.to_string(),
        DateFormat::IsoDateTimeSafe => match time_part {
            Some((hh, mm, ss)) => format!("{year}-{month}-{day}T{hh}-{mm}-{ss}Z"),
            None => format!("{year}-{month}-{day}T00-00-00Z"),
        },
    };
    Some(out)
}

/// Refines a single filename without extra per-file metadata.
///
/// Returns `(refined_name, was_sanitized, was_truncated)`.
pub fn refine_filename(name: &str, options: &FilenameOptions) -> (String, bool, bool) {
    refine_filename_with_metadata(name, options, None, options.index_start)
}

/// Refines a single filename using optional creation/modification timestamps,
/// extra `{col:<name>}` fields, and a sequence `index`.
///
/// Returns `(refined_name, was_sanitized, was_truncated)`.
pub fn refine_filename_with_metadata(
    name: &str,
    options: &FilenameOptions,
    metadata: Option<&FileMetadata>,
    index: usize,
) -> (String, bool, bool) {
    let (raw_stem, raw_ext) = split_filename_stem_ext(name, options.preserve_extension);

    let mut working_stem = raw_stem.to_string();
    for (from, to) in &options.replace_rules {
        if !from.is_empty() {
            working_stem = working_stem.replace(from.as_str(), to.as_str());
        }
    }

    let mut tokens = tokenize_stem(&working_stem, &options.split, options.drop_empty);

    if let Some(order) = &options.token_order {
        let mut reordered = Vec::with_capacity(order.len());
        for &idx in order {
            if let Some(tok) = tokens.get(idx) {
                reordered.push(tok.clone());
            }
        }
        tokens = reordered;
    } else if !options.drop_indices.is_empty() {
        let drop_set: HashSet<usize> = options.drop_indices.iter().copied().collect();
        tokens = tokens
            .into_iter()
            .enumerate()
            .filter_map(|(i, tok)| if drop_set.contains(&i) { None } else { Some(tok) })
            .collect();
    }

    if options.dedupe_adjacent_tokens {
        tokens.dedup();
    }

    if let Some(width) = options.pad_numbers_to {
        let capped = width.min(MAX_PAD_WIDTH);
        if capped > 1 {
            for tok in &mut tokens {
                *tok = pad_numeric_runs(tok, capped);
            }
        }
    }

    let (cased_tokens, join_override) = apply_case(tokens, options.case);
    let sep = join_override.unwrap_or(options.join_delimiter.as_str());
    let mut stem = cased_tokens.join(sep);

    if let Some(pattern) = &options.pattern {
        stem = render_filename_pattern(
            pattern,
            raw_stem,
            &stem,
            raw_ext,
            &cased_tokens,
            metadata,
            options.date_format,
            index,
        );
    } else if options.date_position != DateEmbedPosition::None {
        let raw_ts = metadata.and_then(|m| match options.date_source {
            DateSource::Created => m.created.as_deref(),
            DateSource::Modified => m.modified.as_deref(),
        });
        if let Some(formatted) = raw_ts.and_then(|ts| format_date_for_filename(ts, options.date_format)) {
            let joiner = if sep.is_empty() { "_" } else { sep };
            match options.date_position {
                DateEmbedPosition::None => {}
                DateEmbedPosition::Prefix => {
                    stem = if stem.is_empty() {
                        formatted
                    } else {
                        format!("{formatted}{joiner}{stem}")
                    };
                }
                DateEmbedPosition::Suffix => {
                    if stem.is_empty() {
                        stem = formatted;
                    } else {
                        stem.push_str(joiner);
                        stem.push_str(&formatted);
                    }
                }
            }
        }
    }

    if !options.prefix.is_empty() {
        stem = format!("{}{stem}", options.prefix);
    }
    if !options.suffix.is_empty() {
        stem.push_str(&options.suffix);
    }

    let ext = resolve_extension(raw_ext, &options.extension_action, options.lowercase_extension);

    let mut sanitized = false;
    if options.sanitize_cross_platform {
        let (clean_stem, stem_changed) = sanitize_stem(&stem);
        let (clean_ext, ext_changed) = sanitize_extension(&ext);
        sanitized = stem_changed || ext_changed;
        stem = clean_stem;
        let mut combined = apply_max_length(&stem, &clean_ext, options.max_length);
        let truncated = combined.1;
        if truncated {
            let (s, e) = split_filename_stem_ext(&combined.0, options.preserve_extension);
            let (cs, _) = sanitize_stem(s);
            combined.0 = format!("{cs}{e}");
        }
        return (combined.0, sanitized, truncated);
    }

    let (final_name, truncated) = apply_max_length(&stem, &ext, options.max_length);
    (final_name, sanitized, truncated)
}

/// Refines a slice of filenames as a batch with optional collision resolution.
pub fn refine_filename_batch(names: &[String], options: &FilenameOptions) -> FilenameBatchReport {
    refine_filename_batch_with_metadata(names, None, options)
}

/// Refines a slice of filenames as a batch with optional per-item timestamps/fields
/// and collision resolution.
pub fn refine_filename_batch_with_metadata(
    names: &[String],
    metadata: Option<&[FileMetadata]>,
    options: &FilenameOptions,
) -> FilenameBatchReport {
    let mut items = Vec::with_capacity(names.len());
    let mut seen_counts: HashMap<String, usize> = HashMap::new();
    let mut used_keys: HashSet<String> = HashSet::new();
    let mut changed_count = 0usize;
    let mut collision_count = 0usize;
    let mut sanitized_count = 0usize;
    let mut truncated_count = 0usize;
    let mut empty_count = 0usize;

    for (row, original) in names.iter().enumerate() {
        let meta = metadata.and_then(|slice| slice.get(row));
        let seq_index = options.index_start.saturating_add(row);
        let (mut refined, sanitized, truncated) =
            refine_filename_with_metadata(original, options, meta, seq_index);
        let mut collision_resolved = false;

        if refined.is_empty() {
            empty_count += 1;
        } else if options.dedupe_collisions {
            let base_key = collision_key(&refined, options.case_insensitive_collisions);
            if used_keys.contains(&base_key) {
                let mut n = seen_counts.get(&base_key).copied().unwrap_or(1) + 1;
                let (stem, ext) = split_filename_stem_ext(&refined, options.preserve_extension);
                loop {
                    let suffix = format!("_{n}");
                    let candidate = match options.max_length {
                        Some(max) => {
                            let ext_chars = ext.chars().count();
                            let suf_chars = suffix.chars().count();
                            let room = max.saturating_sub(ext_chars + suf_chars);
                            format!("{}{suffix}{ext}", truncate_chars(stem, room))
                        }
                        None => format!("{stem}{suffix}{ext}"),
                    };
                    let cand_key = collision_key(&candidate, options.case_insensitive_collisions);
                    if !used_keys.contains(&cand_key) {
                        seen_counts.insert(base_key.clone(), n);
                        used_keys.insert(cand_key);
                        refined = candidate;
                        collision_resolved = true;
                        collision_count += 1;
                        break;
                    }
                    n += 1;
                }
            } else {
                seen_counts.insert(base_key.clone(), 1);
                used_keys.insert(base_key);
            }
        }

        let changed = &refined != original;
        if changed {
            changed_count += 1;
        }
        if sanitized {
            sanitized_count += 1;
        }
        if truncated {
            truncated_count += 1;
        }

        items.push(FilenamePreviewItem {
            row,
            original: original.clone(),
            refined,
            changed,
            collision_resolved,
            sanitized,
            truncated,
        });
    }

    FilenameBatchReport {
        items,
        changed_count,
        collision_count,
        sanitized_count,
        truncated_count,
        empty_count,
    }
}

/// Non-mutating dry-run preview of refining string cells in `col` of `grid`.
pub fn preview_filename_column(
    grid: &Grid,
    col: usize,
    options: &FilenameOptions,
) -> Result<FilenameBatchReport, RefineError> {
    preview_filename_column_with_dates(grid, col, None, None, options)
}

/// Non-mutating dry-run preview of refining string cells in `col`, optionally
/// reading creation/modification dates and `{col:<name>}` fields from sibling columns.
pub fn preview_filename_column_with_dates(
    grid: &Grid,
    col: usize,
    created_col: Option<usize>,
    modified_col: Option<usize>,
    options: &FilenameOptions,
) -> Result<FilenameBatchReport, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    if let Some(c) = created_col {
        if c >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: c, len: width });
        }
    }
    if let Some(m) = modified_col {
        if m >= width {
            return Err(RefineError::ColumnIndexOutOfBounds { index: m, len: width });
        }
    }

    let col_names = grid.column_model().names();
    let needs_col_fields = options
        .pattern
        .as_deref()
        .is_some_and(|p| p.contains("{col:"));

    let mut row_map: Vec<usize> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut metas: Vec<FileMetadata> = Vec::new();
    let need_meta = created_col.is_some() || modified_col.is_some() || needs_col_fields;

    for (row_idx, row) in grid.rows().iter().enumerate() {
        if let Some(CellValue::String(s)) = row.get(col).map(|c| c.value()) {
            row_map.push(row_idx);
            names.push(s.clone());
            if need_meta {
                let created = created_col.and_then(|c| cell_non_empty_text(row.cells()[c].value()));
                let modified =
                    modified_col.and_then(|m| cell_non_empty_text(row.cells()[m].value()));
                let mut fields = HashMap::new();
                if needs_col_fields {
                    for (ci, cname) in col_names.iter().enumerate() {
                        if let Some(val) = cell_non_empty_text(row.cells()[ci].value()) {
                            fields.insert(cname.clone(), val);
                        }
                    }
                }
                metas.push(FileMetadata {
                    created,
                    modified,
                    fields,
                });
            }
        }
    }

    let mut report = refine_filename_batch_with_metadata(
        &names,
        if need_meta { Some(&metas) } else { None },
        options,
    );
    for (item, &orig_row) in report.items.iter_mut().zip(row_map.iter()) {
        item.row = orig_row;
    }
    Ok(report)
}

/// Computes refined column values for `col` alongside the full batch report.
pub fn refine_filename_column_values(
    grid: &Grid,
    col: usize,
    options: &FilenameOptions,
) -> Result<(Vec<CellValue>, FilenameBatchReport), RefineError> {
    refine_filename_column_values_with_dates(grid, col, None, None, options)
}

/// Computes refined column values for `col` using optional creation/modification
/// date columns and `{col:<name>}` pattern placeholders.
///
/// Non-string cells (`Null`, `Number`, `Boolean`, `Date`, `Error`) are preserved
/// unchanged. The returned `Vec<CellValue>` can be passed directly into
/// `Operation::mass_edit` (diffed to changed rows) for single-step undo.
pub fn refine_filename_column_values_with_dates(
    grid: &Grid,
    col: usize,
    created_col: Option<usize>,
    modified_col: Option<usize>,
    options: &FilenameOptions,
) -> Result<(Vec<CellValue>, FilenameBatchReport), RefineError> {
    let report = preview_filename_column_with_dates(grid, col, created_col, modified_col, options)?;
    let mut values: Vec<CellValue> = grid
        .rows()
        .iter()
        .map(|r| r.cells()[col].value().clone())
        .collect();
    for item in &report.items {
        if item.changed {
            values[item.row] = CellValue::String(item.refined.clone());
        }
    }
    Ok((values, report))
}

fn cell_non_empty_text(value: &CellValue) -> Option<String> {
    match value {
        CellValue::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        CellValue::Date(d) if !d.is_empty() => Some(d.clone()),
        CellValue::Number(n) => Some(n.to_string()),
        CellValue::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

fn normalize_ext(ext: &str, lowercase: bool) -> String {
    let trimmed = ext.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let with_dot = if trimmed.starts_with('.') {
        trimmed.to_string()
    } else {
        format!(".{trimmed}")
    };
    if lowercase {
        with_dot.to_lowercase()
    } else {
        with_dot
    }
}

fn resolve_extension(raw_ext: &str, action: &ExtensionAction, lowercase: bool) -> String {
    match action {
        ExtensionAction::Keep => {
            if lowercase {
                raw_ext.to_lowercase()
            } else {
                raw_ext.to_string()
            }
        }
        ExtensionAction::Remove => String::new(),
        ExtensionAction::Add(target) => {
            if raw_ext.is_empty() {
                normalize_ext(target, lowercase)
            } else if lowercase {
                raw_ext.to_lowercase()
            } else {
                raw_ext.to_string()
            }
        }
        ExtensionAction::Replace(target) | ExtensionAction::Ensure(target) => {
            normalize_ext(target, lowercase)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_filename_pattern(
    pattern: &str,
    raw_stem: &str,
    refined_stem: &str,
    raw_ext: &str,
    tokens: &[String],
    metadata: Option<&FileMetadata>,
    date_format: DateFormat,
    index: usize,
) -> String {
    let mut out = String::with_capacity(pattern.len() + refined_stem.len());
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let key = &after_open[..close];
        rest = &after_open[close + 1..];

        match key {
            "stem" => out.push_str(refined_stem),
            "raw_stem" => out.push_str(raw_stem),
            "lower_stem" => out.push_str(&refined_stem.to_lowercase()),
            "upper_stem" => out.push_str(&refined_stem.to_uppercase()),
            "ext" => out.push_str(raw_ext.trim_start_matches('.')),
            "index" => out.push_str(&index.to_string()),
            "created" => {
                if let Some(d) = metadata
                    .and_then(|m| m.created.as_deref())
                    .and_then(|s| format_date_for_filename(s, date_format))
                {
                    out.push_str(&d);
                }
            }
            "modified" => {
                if let Some(d) = metadata
                    .and_then(|m| m.modified.as_deref())
                    .and_then(|s| format_date_for_filename(s, date_format))
                {
                    out.push_str(&d);
                }
            }
            "created_date" => {
                if let Some(d) = metadata
                    .and_then(|m| m.created.as_deref())
                    .and_then(|s| format_date_for_filename(s, DateFormat::IsoDate))
                {
                    out.push_str(&d);
                }
            }
            "modified_date" => {
                if let Some(d) = metadata
                    .and_then(|m| m.modified.as_deref())
                    .and_then(|s| format_date_for_filename(s, DateFormat::IsoDate))
                {
                    out.push_str(&d);
                }
            }
            "created_compact" => {
                if let Some(d) = metadata
                    .and_then(|m| m.created.as_deref())
                    .and_then(|s| format_date_for_filename(s, DateFormat::CompactDate))
                {
                    out.push_str(&d);
                }
            }
            "modified_compact" => {
                if let Some(d) = metadata
                    .and_then(|m| m.modified.as_deref())
                    .and_then(|s| format_date_for_filename(s, DateFormat::CompactDate))
                {
                    out.push_str(&d);
                }
            }
            "created_year" => {
                if let Some(d) = metadata
                    .and_then(|m| m.created.as_deref())
                    .and_then(|s| format_date_for_filename(s, DateFormat::Year))
                {
                    out.push_str(&d);
                }
            }
            "modified_year" => {
                if let Some(d) = metadata
                    .and_then(|m| m.modified.as_deref())
                    .and_then(|s| format_date_for_filename(s, DateFormat::Year))
                {
                    out.push_str(&d);
                }
            }
            _ if key.starts_with("index:0") => {
                if let Ok(width) = key[7..].parse::<usize>() {
                    let capped = width.min(MAX_PAD_WIDTH);
                    out.push_str(&format!("{index:0width$}", width = capped));
                }
            }
            _ if key.starts_with("token") => {
                if let Ok(idx) = key[5..].parse::<usize>() {
                    if let Some(tok) = tokens.get(idx) {
                        out.push_str(tok);
                    }
                }
            }
            _ if key.starts_with("col:") => {
                let col_name = &key[4..];
                if let Some(val) = metadata.and_then(|m| m.fields.get(col_name)) {
                    out.push_str(val);
                }
            }
            _ => {
                out.push('{');
                out.push_str(key);
                out.push('}');
            }
        }
    }
    out.push_str(rest);
    out
}

fn collision_key(name: &str, case_insensitive: bool) -> String {
    if case_insensitive {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

fn split_camel_and_digits(stem: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut prev: Option<char> = None;

    for ch in stem.chars() {
        if ch.is_whitespace() || ch == '_' || ch == '-' || ch == '.' {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            prev = None;
            continue;
        }
        let split_here = if let Some(p) = prev {
            (p.is_lowercase() && ch.is_uppercase())
                || (p.is_ascii_digit() && ch.is_alphabetic())
                || (p.is_alphabetic() && ch.is_ascii_digit())
        } else {
            false
        };
        if split_here && !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
        current.push(ch);
        prev = Some(ch);
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn pad_numeric_runs(token: &str, width: usize) -> String {
    let mut out = String::with_capacity(token.len());
    let mut digits = String::new();
    for ch in token.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else {
            flush_padded_digits(&mut out, &mut digits, width);
            out.push(ch);
        }
    }
    flush_padded_digits(&mut out, &mut digits, width);
    out
}

fn flush_padded_digits(out: &mut String, digits: &mut String, width: usize) {
    if digits.is_empty() {
        return;
    }
    if digits.len() < width {
        for _ in 0..(width - digits.len()) {
            out.push('0');
        }
    }
    out.push_str(digits);
    digits.clear();
}

fn apply_case(tokens: Vec<String>, case: FilenameCase) -> (Vec<String>, Option<&'static str>) {
    match case {
        FilenameCase::Preserve => (tokens, None),
        FilenameCase::Lower => (tokens.into_iter().map(|t| t.to_lowercase()).collect(), None),
        FilenameCase::Upper => (tokens.into_iter().map(|t| t.to_uppercase()).collect(), None),
        FilenameCase::Title => (tokens.into_iter().map(|t| title_word(&t)).collect(), None),
        FilenameCase::Camel => {
            let out = tokens
                .into_iter()
                .enumerate()
                .map(|(i, t)| {
                    if i == 0 {
                        t.to_lowercase()
                    } else {
                        title_word(&t)
                    }
                })
                .collect();
            (out, Some(""))
        }
        FilenameCase::Snake => (
            tokens.into_iter().map(|t| t.to_lowercase()).collect(),
            Some("_"),
        ),
        FilenameCase::Kebab => (
            tokens.into_iter().map(|t| t.to_lowercase()).collect(),
            Some("-"),
        ),
    }
}

fn title_word(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.chars();
    if let Some(first) = chars.next() {
        for upper in first.to_uppercase() {
            out.push(upper);
        }
    }
    for ch in chars {
        for lower in ch.to_lowercase() {
            out.push(lower);
        }
    }
    out
}

fn is_invalid_filename_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
        )
}

fn sanitize_stem(stem: &str) -> (String, bool) {
    let mut out = String::with_capacity(stem.len());
    let mut changed = false;
    for ch in stem.chars() {
        if is_invalid_filename_char(ch) {
            out.push('_');
            changed = true;
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim_end_matches(['.', ' ']);
    if trimmed.len() != out.len() {
        out = trimmed.to_string();
        changed = true;
    }
    let check_base = out.split('.').next().unwrap_or(&out);
    if !check_base.is_empty()
        && WINDOWS_RESERVED
            .iter()
            .any(|res| res.eq_ignore_ascii_case(check_base))
    {
        out = format!("_{out}");
        changed = true;
    }
    (out, changed)
}

fn sanitize_extension(ext: &str) -> (String, bool) {
    if ext.is_empty() {
        return (String::new(), false);
    }
    let mut out = String::with_capacity(ext.len());
    let mut changed = false;
    for (i, ch) in ext.chars().enumerate() {
        if i == 0 && ch == '.' {
            out.push('.');
        } else if is_invalid_filename_char(ch) || ch == ' ' {
            changed = true;
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim_end_matches('.');
    if trimmed.len() != out.len() {
        out = trimmed.to_string();
        changed = true;
    }
    if out == "." {
        return (String::new(), true);
    }
    (out, changed)
}

fn apply_max_length(stem: &str, ext: &str, max_length: Option<usize>) -> (String, bool) {
    let Some(max) = max_length else {
        return (format!("{stem}{ext}"), false);
    };
    let stem_len = stem.chars().count();
    let ext_len = ext.chars().count();
    if stem_len + ext_len <= max {
        return (format!("{stem}{ext}"), false);
    }
    if ext_len >= max {
        let combined = format!("{stem}{ext}");
        return (truncate_chars(&combined, max), true);
    }
    let room = max - ext_len;
    (format!("{}{ext}", truncate_chars(stem, room)), true)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut end_byte = text.len();
    for (count, (byte_idx, _)) in text.char_indices().enumerate() {
        if count == max_chars {
            end_byte = byte_idx;
            break;
        }
    }
    text[..end_byte].to_string()
}

fn push_posix_quoted(out: &mut String, s: &str) {
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;

    #[test]
    fn swaps_adds_and_removes_delimiters() {
        let opts = FilenameOptions {
            split: SplitStrategy::Delimiter(" ".to_string()),
            join_delimiter: "-".to_string(),
            case: FilenameCase::Lower,
            ..FilenameOptions::default()
        };
        let (name, san, trunc) = refine_filename("Annual Report 2024.PDF", &opts);
        assert_eq!(name, "annual-report-2024.pdf");
        assert!(!san && !trunc);

        let strip = FilenameOptions {
            split: SplitStrategy::AnyOf("_- ".to_string()),
            join_delimiter: String::new(),
            ..FilenameOptions::default()
        };
        assert_eq!(refine_filename("a_b-c d.txt", &strip).0, "abcd.txt");
    }

    // reorders and drops tokens and preserves dotfiles
    #[test]
    fn reorders_drops_tokens_keep_dotfiles() {
        let reorder = FilenameOptions {
            split: SplitStrategy::Delimiter("_".to_string()),
            join_delimiter: "-".to_string(),
            token_order: Some(vec![1, 0]),
            ..FilenameOptions::default()
        };
        assert_eq!(
            refine_filename("smith_2024_draft.docx", &reorder).0,
            "2024-smith.docx"
        );

        let drop_opt = FilenameOptions {
            split: SplitStrategy::Delimiter("_".to_string()),
            drop_indices: vec![1],
            ..FilenameOptions::default()
        };
        assert_eq!(refine_filename("doc_tmp_final.txt", &drop_opt).0, "doc_final.txt");
        assert_eq!(split_filename_stem_ext(".gitignore", true), (".gitignore", ""));
    }

    #[test]
    fn splits_camelcase_and_zero_pads_numbers() {
        let camel = FilenameOptions {
            split: SplitStrategy::CamelCase,
            case: FilenameCase::Snake,
            pad_numbers_to: Some(3),
            ..FilenameOptions::default()
        };
        assert_eq!(
            refine_filename("ch2Part5Final.png", &camel).0,
            "ch_002_part_005_final.png"
        );
    }

    // embeds dates and formats pattern templates
    #[test]
    fn embeds_dates_and_fmts_pattern_tmpls() {
        let meta = FileMetadata {
            created: Some("2026-03-14T09:30:05Z".to_string()),
            modified: Some("2026-12-28T15:45:00Z".to_string()),
            fields: HashMap::from([("author".to_string(), "Lovelace".to_string())]),
        };

        let prefix_opts = FilenameOptions {
            date_position: DateEmbedPosition::Prefix,
            date_source: DateSource::Created,
            date_format: DateFormat::IsoDate,
            case: FilenameCase::Lower,
            ..FilenameOptions::default()
        };
        assert_eq!(
            refine_filename_with_metadata("My Notes.txt", &prefix_opts, Some(&meta), 1).0,
            "2026-03-14_my_notes.txt"
        );

        let pattern_opts = FilenameOptions {
            pattern: Some("{index:03}_{modified_compact}_{col:author}_{token1}-{token0}".to_string()),
            case: FilenameCase::Lower,
            ..FilenameOptions::default()
        };
        assert_eq!(
            refine_filename_with_metadata("draft_essay.MD", &pattern_opts, Some(&meta), 7).0,
            "007_20261228_Lovelace_essay-draft.md"
        );
        assert_eq!(
            format_date_for_filename("2026-03-14T09:30:05Z", DateFormat::IsoDateTimeSafe).as_deref(),
            Some("2026-03-14T09-30-05Z")
        );
    }

    #[test]
    fn adds_removes_and_replaces_extensions() {
        let remove = FilenameOptions {
            extension_action: ExtensionAction::Remove,
            ..FilenameOptions::default()
        };
        assert_eq!(refine_filename("report.pdf", &remove).0, "report");

        let add = FilenameOptions {
            extension_action: ExtensionAction::Add("csv".to_string()),
            ..FilenameOptions::default()
        };
        assert_eq!(refine_filename("data", &add).0, "data.csv");
        assert_eq!(refine_filename("data.tsv", &add).0, "data.tsv");

        let replace = FilenameOptions {
            extension_action: ExtensionAction::Replace(".TIFF".to_string()),
            lowercase_extension: true,
            ..FilenameOptions::default()
        };
        assert_eq!(refine_filename("scan.jpg", &replace).0, "scan.tiff");
    }

    // sanitizes cross platform and truncates utf8 safely
    #[test]
    fn sanitizes_cross_platform_truncates_utf8() {
        let opts = FilenameOptions {
            split: SplitStrategy::Delimiter("_".to_string()),
            join_delimiter: "_".to_string(),
            lowercase_extension: true,
            sanitize_cross_platform: true,
            ..FilenameOptions::default()
        };
        let (reserved, san, _) = refine_filename("CON.txt", &opts);
        assert_eq!(reserved, "_CON.txt");
        assert!(san);

        let (bad, san_bad, _) = refine_filename("bad:file?.txt. ", &opts);
        assert_eq!(bad, "bad_file_.txt");
        assert!(san_bad);

        let trunc_opts = FilenameOptions {
            max_length: Some(8),
            split: SplitStrategy::Delimiter(String::new()),
            ..FilenameOptions::default()
        };
        let (cut, _, truncated) = refine_filename("cafééééé.txt", &trunc_opts);
        assert_eq!(cut, "café.txt");
        assert!(truncated);
    }

    // resolves case insensitive collisions and quotes shell script
    #[test]
    fn resolves_ci_collisions_quotes_shell() {
        let names = vec![
            "Report.pdf".to_string(),
            "report.pdf".to_string(),
            "it's a draft.pdf".to_string(),
        ];
        let opts = FilenameOptions {
            case: FilenameCase::Lower,
            ..FilenameOptions::default()
        };
        let report = refine_filename_batch(&names, &opts);
        assert_eq!(report.collision_count, 1);
        assert_eq!(report.items[0].refined, "report.pdf");
        assert_eq!(report.items[1].refined, "report_2.pdf");
        assert!(report.items[1].collision_resolved);
        let script = report.to_shell_script();
        assert!(!script.contains("'it'\\''s a draft.pdf' 'it_s_a_draft.pdf'"));
        assert!(script.contains("'it'\\''s a draft.pdf' 'it'\\''s_a_draft.pdf'"));
    }

    // grid column helper reads date columns and preserves non string cells
    #[test]
    fn grid_col_helper_reads_date_cols_keep_non() {
        let cm = ColumnModel::new(vec![
            "file".to_string(),
            "created".to_string(),
            "author".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("My File.TXT"),
                CellValue::date("2026-05-01T12:00:00Z").unwrap(),
                CellValue::string("Ada"),
            ]),
            Row::from_values(vec![
                CellValue::Null,
                CellValue::Null,
                CellValue::string("Ignored"),
            ]),
            Row::from_values(vec![
                CellValue::number(42.0),
                CellValue::Null,
                CellValue::string("Ignored"),
            ]),
        ];
        let grid = Grid::with_rows(cm, rows).unwrap();
        let opts = FilenameOptions {
            pattern: Some("{created_date}-{col:author}-{lower_stem}".to_string()),
            extension_action: ExtensionAction::Replace("md".to_string()),
            ..FilenameOptions::default()
        };
        let (values, report) =
            refine_filename_column_values_with_dates(&grid, 0, Some(1), None, &opts).unwrap();
        assert_eq!(values[0], CellValue::string("2026-05-01-Ada-my_file.md"));
        assert_eq!(values[1], CellValue::Null);
        assert_eq!(values[2], CellValue::number(42.0));
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.items[0].row, 0);
    }
}
