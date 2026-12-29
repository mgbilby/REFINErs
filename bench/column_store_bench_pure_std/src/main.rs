use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::hint::black_box;
use std::mem::size_of;
use std::sync::Arc;
use std::time::Instant;

// ---------------------------------------------------------------------------
// Exact mirrors of refiners-core types (cell.rs, value.rs, recon.rs, data_extend.rs)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum CellValue {
    Null,
    String(String),
    Number(f64),
    Boolean(bool),
    Date(String),
    Error(String),
}

impl CellValue {
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn display_string(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::String(s) => s.clone(),
            Self::Number(n) => format!("{n}"),
            Self::Boolean(b) => format!("{b}"),
            Self::Date(d) => d.clone(),
            Self::Error(e) => e.clone(),
        }
    }

    fn heap_bytes(&self) -> usize {
        match self {
            Self::String(s) | Self::Date(s) | Self::Error(s) => s.capacity(),
            _ => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReconJudgment {
    #[default]
    None,
    Matched,
    New,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReconCandidate {
    pub id: String,
    pub name: String,
    pub types: Vec<String>,
    pub score: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recon {
    pub judgment: ReconJudgment,
    pub matched: Option<ReconCandidate>,
    pub candidates: Vec<ReconCandidate>,
    pub service: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellExtData {
    pub entries: Vec<(String, CellValue)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub value: CellValue,
    pub recon: Option<Recon>,
    pub ext_data: Option<CellExtData>,
}

impl Cell {
    pub fn new(value: CellValue) -> Self {
        Self {
            value,
            recon: None,
            ext_data: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub flagged: bool,
    pub starred: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowGrid {
    pub columns: Vec<String>,
    pub rows: Vec<Row>,
}

impl RowGrid {
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn heap_bytes(&self) -> usize {
        let mut total = self.columns.capacity() * size_of::<String>();
        for c in &self.columns {
            total += c.capacity();
        }
        total += self.rows.capacity() * size_of::<Row>();
        for r in &self.rows {
            total += r.cells.capacity() * size_of::<Cell>();
            for cell in &r.cells {
                total += cell.value.heap_bytes();
                // Recon & CellExtData are None for all unreconciled cells in this bench.
            }
        }
        total
    }

    pub fn transform_trim_lower(&mut self, col: usize) {
        for row in &mut self.rows {
            let cell = &mut row.cells[col];
            if let CellValue::String(s) = &cell.value {
                cell.value = CellValue::String(s.trim().to_lowercase());
            }
        }
    }

    pub fn text_facet(&self, col: usize) -> Vec<(String, usize)> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for row in &self.rows {
            let v = &row.cells[col].value;
            if v.is_null() {
                continue;
            }
            match v {
                CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => {
                    if let Some(cnt) = counts.get_mut(s.as_str()) {
                        *cnt += 1;
                    } else {
                        counts.insert(s.clone(), 1);
                    }
                }
                other => {
                    let s = other.display_string();
                    *counts.entry(s).or_insert(0) += 1;
                }
            }
        }
        let mut items: Vec<(String, usize)> = counts.into_iter().collect();
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        items
    }

    pub fn sort_ascending_indices(&self, col: usize) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.rows.len()).collect();
        indices.sort_by(|&a, &b| {
            compare_cell_values(&self.rows[a].cells[col].value, &self.rows[b].cells[col].value)
        });
        indices
    }
}

fn compare_cell_values(a: &CellValue, b: &CellValue) -> Ordering {
    match (a, b) {
        (CellValue::Null, CellValue::Null) => Ordering::Equal,
        (CellValue::Null, _) => Ordering::Greater,
        (_, CellValue::Null) => Ordering::Less,
        (CellValue::Number(x), CellValue::Number(y)) => x.total_cmp(y),
        (CellValue::Boolean(x), CellValue::Boolean(y)) => x.cmp(y),
        (CellValue::String(x), CellValue::String(y)) => x.cmp(y),
        (CellValue::Date(x), CellValue::Date(y)) => x.cmp(y),
        (CellValue::Error(x), CellValue::Error(y)) => x.cmp(y),
        _ => a.display_string().cmp(&b.display_string()),
    }
}

// ---------------------------------------------------------------------------
// Variant A: ColumnStoreMixed — Vec<Arc<MixedColumnData>> + sparse BTreeMaps
// Minimal type-level change from CellValue (keeps Vec<CellValue> per column).
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct MixedColumnData {
    pub values: Vec<CellValue>,
    pub recon: BTreeMap<usize, Recon>,
    pub ext_data: BTreeMap<usize, CellExtData>,
}

impl MixedColumnData {
    fn heap_bytes(&self) -> usize {
        let mut total = self.values.capacity() * size_of::<CellValue>();
        for v in &self.values {
            total += v.heap_bytes();
        }
        // Conservative estimate for empty BTreeMaps: 0 heap bytes.
        total += self.recon.len() * (size_of::<usize>() + size_of::<Recon>() + 16);
        total += self.ext_data.len() * (size_of::<usize>() + size_of::<CellExtData>() + 16);
        total
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnStoreMixed {
    pub names: Vec<String>,
    pub columns: Vec<Arc<MixedColumnData>>,
    pub row_count: usize,
    pub flagged: Arc<Vec<bool>>,
    pub starred: Arc<Vec<bool>>,
}

impl ColumnStoreMixed {
    pub fn from_row_grid(grid: &RowGrid) -> Self {
        let ncols = grid.columns.len();
        let nrows = grid.rows.len();
        let mut cols = Vec::with_capacity(ncols);
        for c in 0..ncols {
            let mut values = Vec::with_capacity(nrows);
            let mut recon = BTreeMap::new();
            let mut ext_data = BTreeMap::new();
            for (r, row) in grid.rows.iter().enumerate() {
                let cell = &row.cells[c];
                values.push(cell.value.clone());
                if let Some(rc) = &cell.recon {
                    recon.insert(r, rc.clone());
                }
                if let Some(ext) = &cell.ext_data {
                    ext_data.insert(r, ext.clone());
                }
            }
            cols.push(Arc::new(MixedColumnData {
                values,
                recon,
                ext_data,
            }));
        }
        let flagged: Vec<bool> = grid.rows.iter().map(|r| r.flagged).collect();
        let starred: Vec<bool> = grid.rows.iter().map(|r| r.starred).collect();
        Self {
            names: grid.columns.clone(),
            columns: cols,
            row_count: nrows,
            flagged: Arc::new(flagged),
            starred: Arc::new(starred),
        }
    }

    pub fn heap_bytes(&self) -> usize {
        let mut total = self.names.capacity() * size_of::<String>();
        for n in &self.names {
            total += n.capacity();
        }
        total += self.columns.capacity() * size_of::<Arc<MixedColumnData>>();
        for col in &self.columns {
            // Arc inner control block (2 * usize) + struct size + buffers
            total += 2 * size_of::<usize>() + size_of::<MixedColumnData>() + col.heap_bytes();
        }
        total += 2 * size_of::<usize>() + self.flagged.capacity() * size_of::<bool>();
        total += 2 * size_of::<usize>() + self.starred.capacity() * size_of::<bool>();
        total
    }

    pub fn transform_trim_lower(&mut self, col: usize) {
        let data = Arc::make_mut(&mut self.columns[col]);
        for v in &mut data.values {
            if let CellValue::String(s) = v {
                *v = CellValue::String(s.trim().to_lowercase());
            }
        }
    }

    pub fn text_facet(&self, col: usize) -> Vec<(String, usize)> {
        let data = &self.columns[col];
        let mut counts: HashMap<String, usize> = HashMap::new();
        for v in &data.values {
            if v.is_null() {
                continue;
            }
            match v {
                CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => {
                    if let Some(cnt) = counts.get_mut(s.as_str()) {
                        *cnt += 1;
                    } else {
                        counts.insert(s.clone(), 1);
                    }
                }
                other => {
                    let s = other.display_string();
                    *counts.entry(s).or_insert(0) += 1;
                }
            }
        }
        let mut items: Vec<(String, usize)> = counts.into_iter().collect();
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        items
    }

    pub fn sort_ascending_indices(&self, col: usize) -> Vec<usize> {
        let values = &self.columns[col].values;
        let mut indices: Vec<usize> = (0..self.row_count).collect();
        indices.sort_by(|&a, &b| compare_cell_values(&values[a], &values[b]));
        indices
    }
}

// ---------------------------------------------------------------------------
// Variant B: ColumnStoreTyped — contiguous typed buffers + null bitmask
// Homogeneous String/Number/Boolean columns pack tightly with zero per-cell
// heap allocations; heterogeneous columns fall back to Mixed(Vec<CellValue>).
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct NullBitmap {
    /// 1 = valid (non-null), 0 = null
    bits: Vec<u64>,
    len: usize,
    null_count: usize,
}

impl NullBitmap {
    pub fn all_valid(len: usize) -> Self {
        Self {
            bits: Vec::new(), // fast path: zero allocation when no nulls exist
            len,
            null_count: 0,
        }
    }

    pub fn from_validity(iter: impl IntoIterator<Item = bool>, len: usize) -> Self {
        let words = (len + 63) / 64;
        let mut bits = vec![0u64; words];
        let mut null_count = 0usize;
        for (i, valid) in iter.into_iter().enumerate() {
            if valid {
                bits[i / 64] |= 1u64 << (i % 64);
            } else {
                null_count += 1;
            }
        }
        if null_count == 0 {
            Self::all_valid(len)
        } else {
            Self {
                bits,
                len,
                null_count,
            }
        }
    }

    #[inline]
    pub fn is_valid(&self, idx: usize) -> bool {
        if self.bits.is_empty() {
            return true;
        }
        (self.bits[idx / 64] >> (idx % 64)) & 1 == 1
    }

    pub fn heap_bytes(&self) -> usize {
        self.bits.capacity() * size_of::<u64>()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Utf8Column {
    pub offsets: Vec<u32>, // len = row_count + 1
    pub data: Vec<u8>,
    pub validity: NullBitmap,
}

impl Utf8Column {
    #[inline]
    pub fn get(&self, idx: usize) -> Option<&str> {
        if !self.validity.is_valid(idx) {
            return None;
        }
        let start = self.offsets[idx] as usize;
        let end = self.offsets[idx + 1] as usize;
        // SAFETY: only valid UTF-8 strings are pushed into `data`.
        Some(unsafe { std::str::from_utf8_unchecked(&self.data[start..end]) })
    }

    pub fn len(&self) -> usize {
        self.validity.len
    }

    pub fn heap_bytes(&self) -> usize {
        self.offsets.capacity() * size_of::<u32>()
            + self.data.capacity()
            + self.validity.heap_bytes()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FloatColumn {
    pub values: Vec<f64>,
    pub validity: NullBitmap,
}

impl FloatColumn {
    pub fn heap_bytes(&self) -> usize {
        self.values.capacity() * size_of::<f64>() + self.validity.heap_bytes()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ColumnValues {
    Utf8(Utf8Column),
    Float(FloatColumn),
    Mixed(Vec<CellValue>),
}

impl ColumnValues {
    fn heap_bytes(&self) -> usize {
        match self {
            Self::Utf8(u) => u.heap_bytes(),
            Self::Float(f) => f.heap_bytes(),
            Self::Mixed(v) => v.capacity() * size_of::<CellValue>() + v.iter().map(CellValue::heap_bytes).sum::<usize>(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnData {
    pub values: ColumnValues,
    pub recon: BTreeMap<usize, Recon>,
    pub ext_data: BTreeMap<usize, CellExtData>,
}

impl ColumnData {
    fn heap_bytes(&self) -> usize {
        self.values.heap_bytes()
            + self.recon.len() * (size_of::<usize>() + size_of::<Recon>() + 16)
            + self.ext_data.len() * (size_of::<usize>() + size_of::<CellExtData>() + 16)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnStoreTyped {
    pub names: Vec<String>,
    pub columns: Vec<Arc<ColumnData>>,
    pub row_count: usize,
    pub flagged: Arc<Vec<u64>>,
    pub starred: Arc<Vec<u64>>,
}

impl ColumnStoreTyped {
    pub fn from_row_grid(grid: &RowGrid) -> Self {
        let ncols = grid.columns.len();
        let nrows = grid.rows.len();
        let mut cols = Vec::with_capacity(ncols);

        for c in 0..ncols {
            let mut has_string = false;
            let mut has_number = false;
            let mut has_other = false;
            let mut total_bytes = 0usize;
            let mut recon = BTreeMap::new();
            let mut ext_data = BTreeMap::new();

            for (r, row) in grid.rows.iter().enumerate() {
                let cell = &row.cells[c];
                match &cell.value {
                    CellValue::Null => {}
                    CellValue::String(s) => {
                        has_string = true;
                        total_bytes += s.len();
                    }
                    CellValue::Number(_) => has_number = true,
                    _ => has_other = true,
                }
                if let Some(rc) = &cell.recon {
                    recon.insert(r, rc.clone());
                }
                if let Some(ext) = &cell.ext_data {
                    ext_data.insert(r, ext.clone());
                }
            }

            let values = if has_string && !has_number && !has_other && total_bytes < u32::MAX as usize {
                let mut offsets = Vec::with_capacity(nrows + 1);
                let mut data = Vec::with_capacity(total_bytes);
                let mut valid = Vec::with_capacity(nrows);
                offsets.push(0u32);
                for row in &grid.rows {
                    match &row.cells[c].value {
                        CellValue::String(s) => {
                            data.extend_from_slice(s.as_bytes());
                            valid.push(true);
                        }
                        CellValue::Null => valid.push(false),
                        _ => unreachable!(),
                    }
                    offsets.push(data.len() as u32);
                }
                ColumnValues::Utf8(Utf8Column {
                    offsets,
                    data,
                    validity: NullBitmap::from_validity(valid, nrows),
                })
            } else if has_number && !has_string && !has_other {
                let mut vals = Vec::with_capacity(nrows);
                let mut valid = Vec::with_capacity(nrows);
                for row in &grid.rows {
                    match &row.cells[c].value {
                        CellValue::Number(n) => {
                            vals.push(*n);
                            valid.push(true);
                        }
                        CellValue::Null => {
                            vals.push(0.0);
                            valid.push(false);
                        }
                        _ => unreachable!(),
                    }
                }
                ColumnValues::Float(FloatColumn {
                    values: vals,
                    validity: NullBitmap::from_validity(valid, nrows),
                })
            } else {
                let mut vals = Vec::with_capacity(nrows);
                for row in &grid.rows {
                    vals.push(row.cells[c].value.clone());
                }
                ColumnValues::Mixed(vals)
            };

            cols.push(Arc::new(ColumnData {
                values,
                recon,
                ext_data,
            }));
        }

        let words = (nrows + 63) / 64;
        let mut flagged = Vec::with_capacity(words);
        let mut starred = Vec::with_capacity(words);
        if grid.rows.iter().any(|r| r.flagged) {
            flagged.resize(words, 0);
            for (i, r) in grid.rows.iter().enumerate() {
                if r.flagged {
                    flagged[i / 64] |= 1u64 << (i % 64);
                }
            }
        }
        if grid.rows.iter().any(|r| r.starred) {
            starred.resize(words, 0);
            for (i, r) in grid.rows.iter().enumerate() {
                if r.starred {
                    starred[i / 64] |= 1u64 << (i % 64);
                }
            }
        }

        Self {
            names: grid.columns.clone(),
            columns: cols,
            row_count: nrows,
            flagged: Arc::new(flagged),
            starred: Arc::new(starred),
        }
    }

    pub fn heap_bytes(&self) -> usize {
        let mut total = self.names.capacity() * size_of::<String>();
        for n in &self.names {
            total += n.capacity();
        }
        total += self.columns.capacity() * size_of::<Arc<ColumnData>>();
        for col in &self.columns {
            total += 2 * size_of::<usize>() + size_of::<ColumnData>() + col.heap_bytes();
        }
        total += 2 * size_of::<usize>() + self.flagged.capacity() * size_of::<u64>();
        total += 2 * size_of::<usize>() + self.starred.capacity() * size_of::<u64>();
        total
    }

    pub fn transform_trim_lower(&mut self, col: usize) {
        let data = Arc::make_mut(&mut self.columns[col]);
        match &mut data.values {
            ColumnValues::Utf8(u) => {
                let n = u.len();
                let mut new_offsets = Vec::with_capacity(n + 1);
                let mut new_data = Vec::with_capacity(u.data.len());
                new_offsets.push(0u32);
                for i in 0..n {
                    if let Some(s) = u.get(i) {
                        let trimmed = s.trim();
                        if trimmed.is_ascii() {
                            for &b in trimmed.as_bytes() {
                                new_data.push(b.to_ascii_lowercase());
                            }
                        } else {
                            let lower = trimmed.to_lowercase();
                            new_data.extend_from_slice(lower.as_bytes());
                        }
                    }
                    new_offsets.push(new_data.len() as u32);
                }
                u.offsets = new_offsets;
                u.data = new_data;
            }
            ColumnValues::Mixed(vals) => {
                for v in vals {
                    if let CellValue::String(s) = v {
                        *v = CellValue::String(s.trim().to_lowercase());
                    }
                }
            }
            ColumnValues::Float(_) => {}
        }
    }

    pub fn text_facet(&self, col: usize) -> Vec<(String, usize)> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        match &self.columns[col].values {
            ColumnValues::Utf8(u) => {
                let mut borrowed: HashMap<&str, usize> = HashMap::new();
                for i in 0..u.len() {
                    if let Some(s) = u.get(i) {
                        *borrowed.entry(s).or_insert(0) += 1;
                    }
                }
                let mut items: Vec<(String, usize)> = borrowed
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect();
                items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                return items;
            }
            ColumnValues::Float(f) => {
                for i in 0..f.values.len() {
                    if f.validity.is_valid(i) {
                        let s = format!("{}", f.values[i]);
                        *counts.entry(s).or_insert(0) += 1;
                    }
                }
            }
            ColumnValues::Mixed(vals) => {
                for v in vals {
                    if v.is_null() {
                        continue;
                    }
                    let s = v.display_string();
                    *counts.entry(s).or_insert(0) += 1;
                }
            }
        }
        let mut items: Vec<(String, usize)> = counts.into_iter().collect();
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        items
    }

    pub fn sort_ascending_indices(&self, col: usize) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.row_count).collect();
        match &self.columns[col].values {
            ColumnValues::Utf8(u) => {
                indices.sort_by(|&a, &b| match (u.get(a), u.get(b)) {
                    (None, None) => Ordering::Equal,
                    (None, Some(_)) => Ordering::Greater,
                    (Some(_), None) => Ordering::Less,
                    (Some(x), Some(y)) => x.cmp(y),
                });
            }
            ColumnValues::Float(f) => {
                indices.sort_by(|&a, &b| {
                    match (f.validity.is_valid(a), f.validity.is_valid(b)) {
                        (false, false) => Ordering::Equal,
                        (false, true) => Ordering::Greater,
                        (true, false) => Ordering::Less,
                        (true, true) => f.values[a].total_cmp(&f.values[b]),
                    }
                });
            }
            ColumnValues::Mixed(vals) => {
                indices.sort_by(|&a, &b| compare_cell_values(&vals[a], &vals[b]));
            }
        }
        indices
    }
}

// ---------------------------------------------------------------------------
// Deterministic 8-col dataset matching REFINErs datagen.rs schema
// id,name,email,city,age,score,joined,notes
// ---------------------------------------------------------------------------

const FIRST: [&str; 40] = [
    "james", "mary", "robert", "patricia", "john", "jennifer", "michael", "lindsey", "david",
    "elizabeth", "william", "barbara", "richard", "susan", "joseph", "jessica", "thomas", "sarah",
    "charles", "karen", "christopher", "lisa", "daniel", "nancy", "matthew", "betty", "anthony",
    "margaret", "mark", "sandra", "donald", "ashley", "steven", "kimberly", "paul", "emily",
    "andrew", "donna", "joshua", "michelle",
];
const LAST: [&str; 40] = [
    "smith", "johnson", "williams", "brown", "jones", "garcia", "miller", "davis", "rodriguez",
    "martinez", "hernandez", "lopez", "gonzalez", "wilson", "anderson", "thomas", "taylor", "moore",
    "jackson", "martin", "lee", "perez", "thompson", "white", "harris", "sanchez", "clark",
    "ramirez", "lewis", "robinson", "walker", "young", "allen", "king", "wright", "scott",
    "torres", "nguyen", "hill", "flores",
];
const CITIES: [&str; 12] = [
    "new york", "los angeles", "chicago", "houston", "phoenix", "philadelphia", "san antonio",
    "san diego", "dallas", "austin", "seattle", "denver",
];
const NOTES: [&str; 16] = [
    "ok", "needs review", "duplicate", "call back", "urgent", "paid", "pending", "shipped",
    "returned", "vip", "new", "legacy", "test", "sample", "archive", "misc",
];

fn next_rng(state: &mut u64) -> u64 {
    *state = (48_271u64 * *state) % 2_147_483_647u64;
    *state
}

fn generate_row_grid(n: usize) -> RowGrid {
    let columns = vec![
        "id".into(),
        "name".into(),
        "email".into(),
        "city".into(),
        "age".into(),
        "score".into(),
        "joined".into(),
        "notes".into(),
    ];
    let mut state = 123_456_789u64;
    let mut rows = Vec::with_capacity(n);
    for i in 1..=n {
        let s1 = next_rng(&mut state) as usize;
        let s2 = next_rng(&mut state) as usize;
        let s3 = next_rng(&mut state) as usize;
        let s4 = next_rng(&mut state) as usize;
        let s5 = next_rng(&mut state) as usize;

        let id = Cell::new(CellValue::Number(i as f64));

        let name_val = if i % 17 == 0 {
            CellValue::String(String::new())
        } else {
            let mut s = format!("{} {}", FIRST[s1 % 40], LAST[(s1 / 40) % 40]);
            if i % 13 == 0 {
                s = format!("  {s} ");
            }
            if i % 11 == 0 {
                s = s.to_uppercase();
            }
            CellValue::String(s)
        };
        let email_val = if i % 37 == 0 {
            CellValue::String(String::new())
        } else {
            CellValue::String(format!("user{i}@example.com"))
        };
        let city_val = if i % 29 == 0 {
            CellValue::String(String::new())
        } else {
            CellValue::String(CITIES[s2 % 12].to_string())
        };
        let age_val = if i % 19 == 0 {
            CellValue::Null
        } else {
            CellValue::Number((18 + (s3 % 73)) as f64)
        };
        let score_val = if i % 23 == 0 {
            CellValue::String("N/A".to_string())
        } else {
            let cents = s4 % 10_000;
            CellValue::Number(cents as f64 / 100.0)
        };
        let joined_val = CellValue::String(format!(
            "{:04}-{:02}-{:02}",
            2020 + (i % 5),
            1 + (i % 12),
            1 + (i % 28)
        ));
        let notes_val = if i % 31 == 0 {
            CellValue::String(String::new())
        } else {
            CellValue::String(NOTES[s5 % 16].to_string())
        };

        rows.push(Row {
            cells: vec![
                id,
                Cell::new(name_val),
                Cell::new(email_val),
                Cell::new(city_val),
                Cell::new(age_val),
                Cell::new(score_val),
                Cell::new(joined_val),
                Cell::new(notes_val),
            ],
            flagged: false,
            starred: false,
        });
    }
    RowGrid { columns, rows }
}

fn median_ms(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(|a, b| a.total_cmp(b));
    samples[samples.len() / 2]
}

fn bench_ms<F: FnMut()>(reps: usize, mut f: F) -> f64 {
    // Warmup
    f();
    let mut times = Vec::with_capacity(reps);
    for _ in 0..reps {
        let t0 = Instant::now();
        f();
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    median_ms(times)
}

fn run_scale(n: usize, reps: usize) {
    let row_grid = generate_row_grid(n);
    let col_mixed = ColumnStoreMixed::from_row_grid(&row_grid);
    let col_typed = ColumnStoreTyped::from_row_grid(&row_grid);

    let cells = (n * 8) as f64;
    let row_bytes = row_grid.heap_bytes();
    let mixed_bytes = col_mixed.heap_bytes();
    let typed_bytes = col_typed.heap_bytes();

    println!("\n=== {n} rows x 8 cols ({} cells, median of {reps} reps) ===", n * 8);
    println!(
        "Heap bytes:  RowGrid = {row_bytes:>12} ({:.2} B/cell) | Mixed = {mixed_bytes:>12} ({:.2} B/cell) | Typed = {typed_bytes:>12} ({:.2} B/cell)",
        row_bytes as f64 / cells,
        mixed_bytes as f64 / cells,
        typed_bytes as f64 / cells,
    );
    println!(
        "Column kinds (Typed): {:?}",
        col_typed
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let kind = match c.values {
                    ColumnValues::Utf8(_) => "Utf8",
                    ColumnValues::Float(_) => "Float",
                    ColumnValues::Mixed(_) => "Mixed",
                };
                format!("{}:{kind}", col_typed.names[i])
            })
            .collect::<Vec<_>>()
    );

    // 1. Full snapshot clone
    let row_clone = bench_ms(reps, || {
        black_box(row_grid.clone());
    });
    let mixed_clone = bench_ms(reps, || {
        black_box(col_mixed.clone());
    });
    let typed_clone = bench_ms(reps, || {
        black_box(col_typed.clone());
    });

    // 2. Single-column transform (name = col 1, trim().to_lowercase())
    // Measured starting from a snapshot clone so CoW cost is included realistically!
    let row_xform = bench_ms(reps, || {
        let mut g = row_grid.clone();
        g.transform_trim_lower(1);
        black_box(g);
    });
    let mixed_xform = bench_ms(reps, || {
        let mut g = col_mixed.clone();
        g.transform_trim_lower(1);
        black_box(g);
    });
    let typed_xform = bench_ms(reps, || {
        let mut g = col_typed.clone();
        g.transform_trim_lower(1);
        black_box(g);
    });

    // Also measure in-place (sole Arc owner, no snapshot clone)
    let mut row_ip = row_grid.clone();
    let row_xform_ip = bench_ms(reps, || {
        row_ip.transform_trim_lower(1);
        black_box(&row_ip);
    });
    let mut mixed_ip = col_mixed.clone();
    let mixed_xform_ip = bench_ms(reps, || {
        mixed_ip.transform_trim_lower(1);
        black_box(&mixed_ip);
    });
    let mut typed_ip = col_typed.clone();
    let typed_xform_ip = bench_ms(reps, || {
        typed_ip.transform_trim_lower(1);
        black_box(&typed_ip);
    });

    // 3. Text facet on city (col 3)
    let row_facet = bench_ms(reps, || {
        black_box(row_grid.text_facet(3));
    });
    let mixed_facet = bench_ms(reps, || {
        black_box(col_mixed.text_facet(3));
    });
    let typed_facet = bench_ms(reps, || {
        black_box(col_typed.text_facet(3));
    });

    // 4. Sort ascending index build on name (col 1)
    let row_sort = bench_ms(reps, || {
        black_box(row_grid.sort_ascending_indices(1));
    });
    let mixed_sort = bench_ms(reps, || {
        black_box(col_mixed.sort_ascending_indices(1));
    });
    let typed_sort = bench_ms(reps, || {
        black_box(col_typed.sort_ascending_indices(1));
    });

    println!("| Metric | RowGrid | ColumnStoreMixed | ColumnStoreTyped |");
    println!("|---|---:|---:|---:|");
    println!("| Full snapshot clone (ms) | {row_clone:.3} | {mixed_clone:.4} | {typed_clone:.4} |");
    println!("| Snapshot + trim_lower `name` (ms) | {row_xform:.3} | {mixed_xform:.3} | {typed_xform:.3} |");
    println!("| In-place trim_lower `name` (ms) | {row_xform_ip:.3} | {mixed_xform_ip:.3} | {typed_xform_ip:.3} |");
    println!("| Text facet `city` (ms) | {row_facet:.3} | {mixed_facet:.3} | {typed_facet:.3} |");
    println!("| Sort asc index `name` (ms) | {row_sort:.3} | {mixed_sort:.3} | {typed_sort:.3} |");
}

fn main() {
    println!("=== Struct sizes (64-bit platform) ===");
    println!("size_of::<CellValue>()      = {} B", size_of::<CellValue>());
    println!("size_of::<Recon>()          = {} B", size_of::<Recon>());
    println!("size_of::<ReconCandidate>() = {} B", size_of::<ReconCandidate>());
    println!("size_of::<CellExtData>()    = {} B", size_of::<CellExtData>());
    println!("size_of::<Cell>()           = {} B", size_of::<Cell>());
    println!("size_of::<Row>()            = {} B", size_of::<Row>());
    println!("size_of::<ColumnData>()     = {} B", size_of::<ColumnData>());
    println!("size_of::<MixedColumnData>()= {} B", size_of::<MixedColumnData>());
    println!("size_of::<Arc<ColumnData>>()= {} B", size_of::<Arc<ColumnData>>());

    run_scale(100_000, 5);
    run_scale(1_000_000, 3);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equivalence_transform_facet_sort() {
        let mut r = generate_row_grid(5_000);
        let mut m = ColumnStoreMixed::from_row_grid(&r);
        let mut t = ColumnStoreTyped::from_row_grid(&r);

        // Facet equivalence before transform
        let rf = r.text_facet(3);
        assert_eq!(rf, m.text_facet(3));
        assert_eq!(rf, t.text_facet(3));

        // Sort equivalence before transform (with ties broken identically)
        let rs = r.sort_ascending_indices(1);
        assert_eq!(rs, m.sort_ascending_indices(1));
        assert_eq!(rs, t.sort_ascending_indices(1));

        // Snapshot clone + CoW isolation
        let r_snap = r.clone();
        let m_snap = m.clone();
        let t_snap = t.clone();

        r.transform_trim_lower(1);
        m.transform_trim_lower(1);
        t.transform_trim_lower(1);

        // Verify untouched column Arcs stayed shared in both columnar variants
        assert!(Arc::ptr_eq(&m_snap.columns[3], &m.columns[3]));
        assert!(Arc::ptr_eq(&t_snap.columns[3], &t.columns[3]));
        assert!(!Arc::ptr_eq(&m_snap.columns[1], &m.columns[1]));
        assert!(!Arc::ptr_eq(&t_snap.columns[1], &t.columns[1]));

        // Verify snapshots stayed unchanged
        assert_eq!(r_snap.sort_ascending_indices(1), m_snap.sort_ascending_indices(1));
        assert_eq!(r_snap.sort_ascending_indices(1), t_snap.sort_ascending_indices(1));

        // Verify transformed values match cell-for-cell
        for i in 0..r.len() {
            let rv = match &r.rows[i].cells[1].value {
                CellValue::String(s) => s.as_str(),
                _ => panic!("expected string"),
            };
            let mv = match &m.columns[1].values[i] {
                CellValue::String(s) => s.as_str(),
                _ => panic!("expected string"),
            };
            let tv = match &t.columns[1].values {
                ColumnValues::Utf8(u) => u.get(i).expect("non-null"),
                _ => panic!("expected utf8"),
            };
            assert_eq!(rv, mv);
            assert_eq!(rv, tv);
        }

        // Verify sort equivalence after transform
        let rs2 = r.sort_ascending_indices(1);
        assert_eq!(rs2, m.sort_ascending_indices(1));
        assert_eq!(rs2, t.sort_ascending_indices(1));
    }

    #[test]
    fn null_bitmap_equivalence() {
        let r = generate_row_grid(200);
        let t = ColumnStoreTyped::from_row_grid(&r);
        let rs = r.sort_ascending_indices(4); // age has Nulls
        assert_eq!(rs, t.sort_ascending_indices(4));
        assert_eq!(r.text_facet(4), t.text_facet(4));
    }
}
