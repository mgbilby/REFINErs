use crate::{CellValue, Grid, Operation, RefineError};
use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::fmt;
use zeroize::Zeroize;

pub const MAX_PROTECTION_CHANGES: usize = 100_000;
pub const MAX_RANDOM_STRING_CHARS: usize = 4_096;
pub const PSEUDONYM_BYTES: usize = 16;

#[derive(Clone, Debug, PartialEq)]
pub enum ProtectionAction {
    Redact,
    Mask { keep_start: usize, keep_end: usize },
    GeneralizeDate(DatePrecision),
    RandomString { length: Option<usize> },
    RandomNumber { min: f64, max: f64 },
    Shuffle,
    Pseudonymize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatePrecision {
    Year,
    Month,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SmallGroupSuppression {
    pub columns: Vec<usize>,
    pub threshold: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProtectionPolicy {
    pub actions: BTreeMap<usize, ProtectionAction>,
    pub suppression: Option<SmallGroupSuppression>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProtectionReport {
    pub changed_cells: usize,
    pub suppressed_rows: usize,
    pub pseudonymized_values: usize,
    pub shuffled_columns: usize,
    pub residual_risk: &'static str,
}

#[derive(Clone, Default)]
pub struct ProtectionMapping {
    by_column: BTreeMap<usize, BTreeMap<SensitiveString, SensitiveString>>,
}

impl ProtectionMapping {
    pub fn get(&self, column: usize, original: &str) -> Option<&str> {
        self.by_column
            .get(&column)
            .and_then(|mapping| mapping.get(original))
            .map(SensitiveString::as_str)
    }

    pub fn pseudonymize(
        &mut self,
        column: usize,
        original: &str,
    ) -> Result<(String, bool), ProtectionError> {
        let mapping = self.by_column.entry(column).or_default();
        if let Some(existing) = mapping.get(original) {
            return Ok((existing.as_str().to_string(), false));
        }
        let pseudonym = random_token()?;
        mapping.insert(
            SensitiveString::new(original.to_string()),
            SensitiveString::new(pseudonym.clone()),
        );
        Ok((pseudonym, true))
    }

    pub fn is_pseudonym(&self, column: usize, value: &str) -> bool {
        self.by_column
            .get(&column)
            .is_some_and(|mapping| mapping.values().any(|token| token.as_str() == value))
    }

    pub fn len(&self) -> usize {
        self.by_column.values().map(BTreeMap::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn to_sensitive_json(&self) -> serde_json::Value {
        serde_json::Value::Object(
            self.by_column
                .iter()
                .map(|(column, mapping)| {
                    (
                        column.to_string(),
                        serde_json::Value::Object(
                            mapping
                                .iter()
                                .map(|(original, pseudonym)| {
                                    (
                                        original.0.clone(),
                                        serde_json::Value::String(pseudonym.0.clone()),
                                    )
                                })
                                .collect(),
                        ),
                    )
                })
                .collect(),
        )
    }

    pub fn from_sensitive_json(value: &serde_json::Value) -> Result<Self, ProtectionError> {
        let columns = value.as_object().ok_or_else(|| {
            ProtectionError::InvalidPolicy("protection mapping must be an object".to_string())
        })?;
        let mut result = Self::default();
        let mut entries = 0usize;
        for (column, mapping) in columns {
            let column = column.parse::<usize>().map_err(|_| {
                ProtectionError::InvalidPolicy(
                    "protection mapping contains an invalid column index".to_string(),
                )
            })?;
            let mapping = mapping.as_object().ok_or_else(|| {
                ProtectionError::InvalidPolicy(
                    "protection mapping column must be an object".to_string(),
                )
            })?;
            for (original, pseudonym) in mapping {
                let pseudonym = pseudonym.as_str().ok_or_else(|| {
                    ProtectionError::InvalidPolicy(
                        "protection mapping pseudonym must be a string".to_string(),
                    )
                })?;
                entries += 1;
                if entries > MAX_PROTECTION_CHANGES {
                    return Err(ProtectionError::LimitExceeded(format!(
                        "protection mapping exceeds the {MAX_PROTECTION_CHANGES}-entry cap"
                    )));
                }
                result.by_column.entry(column).or_default().insert(
                    SensitiveString::new(original.clone()),
                    SensitiveString::new(pseudonym.to_string()),
                );
            }
        }
        Ok(result)
    }
}

impl fmt::Debug for ProtectionMapping {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProtectionMapping")
            .field("entries", &self.len())
            .field("contents", &"[redacted]")
            .finish()
    }
}

#[derive(Clone)]
struct SensitiveString(String);

impl SensitiveString {
    fn new(value: String) -> Self {
        Self(value)
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for SensitiveString {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq for SensitiveString {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for SensitiveString {}

impl PartialOrd for SensitiveString {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SensitiveString {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.cmp(&other.0)
    }
}

impl fmt::Debug for SensitiveString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[redacted]")
    }
}

impl Drop for SensitiveString {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

pub struct ProtectionResult {
    pub grid: Grid,
    pub operation: Option<Operation>,
    pub mapping: Option<ProtectionMapping>,
    pub report: ProtectionReport,
}

#[derive(Debug)]
pub enum ProtectionError {
    InvalidPolicy(String),
    LimitExceeded(String),
    Randomness(String),
    Core(RefineError),
}

impl fmt::Display for ProtectionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPolicy(message)
            | Self::LimitExceeded(message)
            | Self::Randomness(message) => formatter.write_str(message),
            Self::Core(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for ProtectionError {}

impl From<RefineError> for ProtectionError {
    fn from(error: RefineError) -> Self {
        Self::Core(error)
    }
}

pub fn protect_grid(
    grid: &Grid,
    policy: &ProtectionPolicy,
) -> Result<ProtectionResult, ProtectionError> {
    protect_grid_with_mapping(grid, policy, None)
}

pub fn protect_grid_with_mapping(
    grid: &Grid,
    policy: &ProtectionPolicy,
    mapping: Option<ProtectionMapping>,
) -> Result<ProtectionResult, ProtectionError> {
    validate_policy(grid, policy)?;
    let mut desired = grid
        .rows()
        .iter()
        .map(|row| {
            row.cells()
                .iter()
                .map(|cell| cell.value().clone())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut report = ProtectionReport {
        residual_risk: "These transformations reduce disclosure risk but do not guarantee anonymity; evaluate linkage, inference, small-group, and differencing risks before release. Undo history and exports can retain original values; clear history before sharing.",
        ..ProtectionReport::default()
    };

    if let Some(suppression) = &policy.suppression {
        let mut groups = BTreeMap::<Vec<String>, Vec<usize>>::new();
        for (row_index, row) in grid.rows().iter().enumerate() {
            let key = suppression
                .columns
                .iter()
                .map(|column| group_key(row.get(*column).expect("validated column").value()))
                .collect::<Vec<_>>();
            groups.entry(key).or_default().push(row_index);
        }
        for indices in groups.values() {
            if indices.len() < suppression.threshold {
                report.suppressed_rows += indices.len();
                for row in indices {
                    for column in &suppression.columns {
                        desired[*row][*column] = CellValue::Null;
                    }
                }
            }
        }
    }

    let mut mapping = mapping.unwrap_or_default();
    for (column, action) in &policy.actions {
        if matches!(action, ProtectionAction::Shuffle) {
            continue;
        }
        for row in desired[..grid.len()].iter_mut() {
            let value = &mut row[*column];
            match action {
                ProtectionAction::Redact => *value = CellValue::Null,
                ProtectionAction::Mask {
                    keep_start,
                    keep_end,
                } => {
                    if let CellValue::String(text) = value {
                        *text = mask_text(text, *keep_start, *keep_end);
                    }
                }
                ProtectionAction::GeneralizeDate(precision) => {
                    if let CellValue::Date(date) = value {
                        *value = CellValue::String(generalize_date(date, *precision));
                    }
                }
                ProtectionAction::RandomString { length } => {
                    if matches!(value, CellValue::String(_)) {
                        let length = length.unwrap_or(16);
                        *value = CellValue::String(random_string(length)?);
                    }
                }
                ProtectionAction::RandomNumber { min, max } => {
                    if matches!(value, CellValue::Number(number) if number.is_finite()) {
                        *value = CellValue::Number(random_between(*min, *max)?);
                    }
                }
                ProtectionAction::Pseudonymize => {
                    if let CellValue::String(original) = value {
                        if mapping.is_pseudonym(*column, original) {
                            continue;
                        }
                        let (pseudonym, created) = mapping.pseudonymize(*column, original)?;
                        if created {
                            report.pseudonymized_values += 1;
                        }
                        *value = CellValue::String(pseudonym);
                    }
                }
                ProtectionAction::Shuffle => unreachable!(),
            }
        }
    }

    for (column, action) in &policy.actions {
        if matches!(action, ProtectionAction::Shuffle) {
            let mut values = (0..grid.len())
                .map(|row| desired[row][*column].clone())
                .collect::<Vec<_>>();
            shuffle(&mut values)?;
            for (row, value) in values.into_iter().enumerate() {
                desired[row][*column] = value;
            }
            report.shuffled_columns += 1;
        }
    }

    let mut operations = Vec::new();
    let mut changed_cells = 0usize;
    for (column, _) in grid.column_model().names().iter().enumerate() {
        let mut changes = Vec::new();
        for (row, desired_row) in desired[..grid.len()].iter().enumerate() {
            let original = grid.rows()[row]
                .get(column)
                .expect("row width invariant")
                .value();
            if original != &desired_row[column] {
                changes.push((row, desired_row[column].clone()));
            }
        }
        changed_cells += changes.len();
        if changed_cells > MAX_PROTECTION_CHANGES {
            return Err(ProtectionError::LimitExceeded(format!(
                "protection would change {changed_cells} cells; the cap is {MAX_PROTECTION_CHANGES}"
            )));
        }
        if !changes.is_empty() {
            operations.push(Operation::mass_edit(grid, column, changes)?);
        }
    }
    report.changed_cells = changed_cells;
    let operation = if operations.is_empty() {
        None
    } else {
        Some(Operation::batch(grid, operations)?)
    };
    let mut protected = grid.clone();
    if let Some(operation) = &operation {
        operation.apply(&mut protected)?;
    }
    Ok(ProtectionResult {
        grid: protected,
        operation,
        mapping: (!mapping.is_empty()).then_some(mapping),
        report,
    })
}

fn validate_policy(grid: &Grid, policy: &ProtectionPolicy) -> Result<(), ProtectionError> {
    let width = grid.column_model().len();
    for (column, action) in &policy.actions {
        if *column >= width {
            return Err(ProtectionError::InvalidPolicy(format!(
                "column index {column} is outside the grid (len {width})"
            )));
        }
        match action {
            ProtectionAction::RandomString {
                length: Some(length),
            } if *length > MAX_RANDOM_STRING_CHARS => {
                return Err(ProtectionError::InvalidPolicy(format!(
                    "random string length {length} exceeds {MAX_RANDOM_STRING_CHARS}"
                )));
            }
            ProtectionAction::RandomNumber { min, max }
                if !min.is_finite() || !max.is_finite() || min >= max =>
            {
                return Err(ProtectionError::InvalidPolicy(
                    "random number bounds must be finite and min < max".to_string(),
                ));
            }
            _ => {}
        }
    }
    if let Some(suppression) = &policy.suppression {
        if suppression.threshold < 2 {
            return Err(ProtectionError::InvalidPolicy(
                "small-group threshold must be at least 2".to_string(),
            ));
        }
        if suppression.columns.is_empty() {
            return Err(ProtectionError::InvalidPolicy(
                "small-group suppression requires at least one column".to_string(),
            ));
        }
        let mut unique = suppression.columns.clone();
        unique.sort_unstable();
        unique.dedup();
        if unique.len() != suppression.columns.len() || unique.iter().any(|column| *column >= width)
        {
            return Err(ProtectionError::InvalidPolicy(
                "small-group columns must be unique and inside the grid".to_string(),
            ));
        }
    }
    Ok(())
}

fn group_key(value: &CellValue) -> String {
    match value {
        CellValue::Null => "null".to_string(),
        CellValue::String(value) => format!("string:{value}"),
        CellValue::Number(value) => format!("number:{}", value.to_bits()),
        CellValue::Boolean(value) => format!("boolean:{value}"),
        CellValue::Date(value) => format!("date:{value}"),
        CellValue::Error(value) => format!("error:{value}"),
    }
}

fn mask_text(text: &str, keep_start: usize, keep_end: usize) -> String {
    let characters = text.chars().collect::<Vec<_>>();
    if characters.is_empty() {
        return String::new();
    }
    if keep_start.saturating_add(keep_end) >= characters.len() {
        return "*".repeat(characters.len());
    }
    characters
        .iter()
        .enumerate()
        .map(|(index, character)| {
            if index < keep_start || index + keep_end >= characters.len() {
                *character
            } else {
                '*'
            }
        })
        .collect()
}

fn generalize_date(date: &str, precision: DatePrecision) -> String {
    match precision {
        DatePrecision::Year => date.get(..4).unwrap_or(date).to_string(),
        DatePrecision::Month => date.get(..7).unwrap_or(date).to_string(),
    }
}

fn random_u64() -> Result<u64, ProtectionError> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|error| ProtectionError::Randomness(error.to_string()))?;
    Ok(u64::from_le_bytes(bytes))
}

fn random_index(upper: usize) -> Result<usize, ProtectionError> {
    if upper <= 1 {
        return Ok(0);
    }
    let upper = u64::try_from(upper)
        .map_err(|_| ProtectionError::Randomness("random index is too large".to_string()))?;
    let threshold = upper.wrapping_neg() % upper;
    loop {
        let value = random_u64()?;
        if value >= threshold {
            return Ok((value % upper) as usize);
        }
    }
}

fn random_token() -> Result<String, ProtectionError> {
    let mut bytes = [0u8; PSEUDONYM_BYTES];
    getrandom::fill(&mut bytes).map_err(|error| ProtectionError::Randomness(error.to_string()))?;
    let mut token = String::with_capacity(PSEUDONYM_BYTES * 2);
    for byte in bytes {
        use fmt::Write as _;
        write!(&mut token, "{byte:02x}").expect("writing to a string cannot fail");
    }
    Ok(token)
}

fn random_string(length: usize) -> Result<String, ProtectionError> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut output = String::with_capacity(length);
    for _ in 0..length {
        output.push(ALPHABET[random_index(ALPHABET.len())?] as char);
    }
    Ok(output)
}

fn random_between(min: f64, max: f64) -> Result<f64, ProtectionError> {
    let unit = (random_u64()? >> 11) as f64 / (1u64 << 53) as f64;
    Ok(min + (max - min) * unit)
}

fn shuffle(values: &mut [CellValue]) -> Result<(), ProtectionError> {
    for index in (1..values.len()).rev() {
        let other = random_index(index + 1)?;
        values.swap(index, other);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColumnModel, Row};

    fn grid() -> Grid {
        Grid::with_rows(
            ColumnModel::new(vec![
                "name".to_string(),
                "city".to_string(),
                "born".to_string(),
                "score".to_string(),
            ])
            .unwrap(),
            vec![
                Row::from_values(vec![
                    CellValue::string("Alice"),
                    CellValue::string("Paris"),
                    CellValue::date("2020-01-02T00:00:00Z").unwrap(),
                    CellValue::number(10.0),
                ]),
                Row::from_values(vec![
                    CellValue::string("Alice"),
                    CellValue::string("Paris"),
                    CellValue::date("2021-02-03T00:00:00Z").unwrap(),
                    CellValue::number(20.0),
                ]),
                Row::from_values(vec![
                    CellValue::string("Bob"),
                    CellValue::string("London"),
                    CellValue::date("2022-03-04T00:00:00Z").unwrap(),
                    CellValue::number(30.0),
                ]),
            ],
        )
        .unwrap()
    }

    // redaction masking and date generalization are undoable
    #[test]
    fn redaction_masking_date_generalization() {
        let original = grid();
        let mut policy = ProtectionPolicy::default();
        policy.actions.insert(
            0,
            ProtectionAction::Mask {
                keep_start: 1,
                keep_end: 0,
            },
        );
        policy
            .actions
            .insert(2, ProtectionAction::GeneralizeDate(DatePrecision::Month));
        policy.actions.insert(3, ProtectionAction::Redact);
        let result = protect_grid(&original, &policy).unwrap();
        assert_eq!(
            result.grid.rows()[0].get(0).unwrap().value(),
            &CellValue::string("A****")
        );
        assert_eq!(
            result.grid.rows()[0].get(2).unwrap().value(),
            &CellValue::string("2020-01")
        );
        assert_eq!(
            result.grid.rows()[0].get(3).unwrap().value(),
            &CellValue::Null
        );
        assert_eq!(
            original.rows()[0].get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(result.report.changed_cells, 9);

        let operation = result.operation.unwrap();
        let mut restored = result.grid.clone();
        operation.revert(&mut restored).unwrap();
        assert_eq!(restored, original);
    }

    // small group suppression only changes rare groups
    #[test]
    fn small_group_suppression_changes_rare() {
        let original = grid();
        let policy = ProtectionPolicy {
            actions: BTreeMap::new(),
            suppression: Some(SmallGroupSuppression {
                columns: vec![1],
                threshold: 2,
            }),
        };
        let result = protect_grid(&original, &policy).unwrap();
        assert_eq!(result.report.suppressed_rows, 1);
        assert_eq!(
            result.grid.rows()[0].get(1).unwrap().value(),
            &CellValue::string("Paris")
        );
        assert_eq!(
            result.grid.rows()[2].get(1).unwrap().value(),
            &CellValue::Null
        );
        assert_eq!(result.report.changed_cells, 1);
    }

    // small group suppression counts every suppressed row
    #[test]
    fn small_group_suppression_cnts_every() {
        let original = grid();
        let policy = ProtectionPolicy {
            actions: BTreeMap::new(),
            suppression: Some(SmallGroupSuppression {
                columns: vec![1],
                threshold: 3,
            }),
        };
        let result = protect_grid(&original, &policy).unwrap();
        assert_eq!(result.report.suppressed_rows, 3);
        assert_eq!(result.report.changed_cells, 3);
        assert!(result
            .grid
            .rows()
            .iter()
            .all(|row| row.get(1).unwrap().value() == &CellValue::Null));
    }

    // pseudonyms are consistent and mapping is separate
    #[test]
    fn pseudonyms_consistent_mapping_separate() {
        let original = grid();
        let mut policy = ProtectionPolicy::default();
        policy.actions.insert(0, ProtectionAction::Pseudonymize);
        let result = protect_grid(&original, &policy).unwrap();
        let mapping = result.mapping.as_ref().unwrap();
        let first = result.grid.rows()[0].get(0).unwrap().value().to_string();
        let second = result.grid.rows()[1].get(0).unwrap().value().to_string();
        assert_eq!(first, second);
        assert_eq!(first.len(), PSEUDONYM_BYTES * 2);
        assert_eq!(mapping.get(0, "Alice"), Some(first.as_str()));
        assert_eq!(mapping.len(), 2);
        assert!(!format!("{mapping:?}").contains("Alice"));
        assert!(!format!("{:?}", result.report).contains("Alice"));
        assert_eq!(
            original.rows()[0].get(0).unwrap().value(),
            &CellValue::string("Alice")
        );

        let mut mapping = result.mapping.unwrap();
        let (carol, created) = mapping.pseudonymize(0, "Carol").unwrap();
        assert!(created);
        let (existing, created) = mapping.pseudonymize(0, "Carol").unwrap();
        assert!(!created);
        assert_eq!(existing, carol);
    }

    // pseudonym mapping can be reused without serialization
    #[test]
    fn pseudonym_mapping_can_be_reused_wo_ser() {
        let original = grid();
        let mut policy = ProtectionPolicy::default();
        policy.actions.insert(0, ProtectionAction::Pseudonymize);
        let first = protect_grid(&original, &policy).unwrap();
        let expected = first.grid.rows()[0].get(0).unwrap().value().to_string();
        let second = protect_grid_with_mapping(&original, &policy, first.mapping).unwrap();
        assert_eq!(
            second.grid.rows()[0].get(0).unwrap().value().to_string(),
            expected
        );
        assert_eq!(second.report.pseudonymized_values, 0);
    }

    // pseudonymization is idempotent on an already protected grid
    #[test]
    fn pseudonymization_idempotent_already() {
        let original = grid();
        let mut policy = ProtectionPolicy::default();
        policy.actions.insert(0, ProtectionAction::Pseudonymize);
        let first = protect_grid(&original, &policy).unwrap();
        let expected = first.grid.clone();
        let second = protect_grid_with_mapping(&first.grid, &policy, first.mapping).unwrap();
        assert_eq!(second.grid, expected);
        assert_eq!(second.report.changed_cells, 0);
        assert_eq!(second.report.pseudonymized_values, 0);
        assert!(second.operation.is_none());
    }

    // sensitive mapping json round trips without debug exposure
    #[test]
    fn cs_mapping_json_round_trips_wo_debug() {
        let mut mapping = ProtectionMapping::default();
        let (pseudonym, _) = mapping.pseudonymize(2, "Alice").unwrap();
        let encoded = mapping.to_sensitive_json();
        let decoded = ProtectionMapping::from_sensitive_json(&encoded).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded.get(2, "Alice"), Some(pseudonym.as_str()));
        assert!(!format!("{decoded:?}").contains("Alice"));
        assert!(ProtectionMapping::from_sensitive_json(&serde_json::json!([])).is_err());
        assert!(ProtectionMapping::from_sensitive_json(&serde_json::json!({
            "not-a-column": {}
        }))
        .is_err());
        assert!(ProtectionMapping::from_sensitive_json(&serde_json::json!({
            "0": { "Alice": 4 }
        }))
        .is_err());
    }

    // randomization and shuffle preserve their contracts
    #[test]
    fn randomization_shuffle_keep_contracts() {
        let original = grid();
        let mut policy = ProtectionPolicy::default();
        policy
            .actions
            .insert(0, ProtectionAction::RandomString { length: Some(12) });
        policy.actions.insert(1, ProtectionAction::Shuffle);
        policy.actions.insert(
            3,
            ProtectionAction::RandomNumber {
                min: 50.0,
                max: 60.0,
            },
        );
        let result = protect_grid(&original, &policy).unwrap();
        for row in result.grid.rows() {
            assert_eq!(row.get(0).unwrap().value().to_string().len(), 12);
            let CellValue::Number(number) = row.get(3).unwrap().value() else {
                panic!("expected number")
            };
            assert!((50.0..=60.0).contains(number));
        }
        let mut before = original
            .rows()
            .iter()
            .map(|row| row.get(1).unwrap().value().to_string())
            .collect::<Vec<_>>();
        let mut after = result
            .grid
            .rows()
            .iter()
            .map(|row| row.get(1).unwrap().value().to_string())
            .collect::<Vec<_>>();
        before.sort();
        after.sort();
        assert_eq!(before, after);
        assert_eq!(result.report.shuffled_columns, 1);
    }

    #[test]
    fn invalid_policies_are_rejected() {
        let original = grid();
        let mut policy = ProtectionPolicy::default();
        policy.actions.insert(99, ProtectionAction::Redact);
        assert!(protect_grid(&original, &policy).is_err());
        let mut policy = ProtectionPolicy::default();
        policy
            .actions
            .insert(3, ProtectionAction::RandomNumber { min: 2.0, max: 1.0 });
        assert!(protect_grid(&original, &policy).is_err());
        let policy = ProtectionPolicy {
            actions: BTreeMap::new(),
            suppression: Some(SmallGroupSuppression {
                columns: vec![0],
                threshold: 1,
            }),
        };
        assert!(protect_grid(&original, &policy).is_err());
    }
}
