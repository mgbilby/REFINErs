use crate::grid::Grid;
use crate::recon_client::ServiceType;
use crate::row::Row;
use crate::value::CellValue;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const MAX_RECON_SERVICES: usize = 128;
pub const MAX_RECON_ENTITIES_PER_SERVICE: usize = 100_000;
pub const MAX_RECON_QUERIES_PER_BATCH: usize = 1_000;
pub const MAX_RECON_QUERY_BYTES: usize = 4_096;
pub const MAX_RECON_SUGGESTIONS: usize = 100;
pub const MAX_RECON_EXTENSION_IDS: usize = 1_000;
pub const MAX_RECON_EXTENSION_PROPERTIES: usize = 100;

const MAX_SVC_ID_BYTES: usize = 256;
const MAX_ENTITY_ID_BYTES: usize = 1_024;
const MAX_ENTITY_NAME_BYTES: usize = 4_096;
pub const MAX_ENTITY_ALIASES: usize = 100;
pub const MAX_ENTITY_TYPES: usize = 64;
pub const MAX_ENTITY_PROPERTY_KEYS: usize = 64;
pub const MAX_PROPERTY_VALUES: usize = 100;
pub const MAX_PROPERTY_VALUE_BYTES: usize = 4_096;
const MAX_TYPE_NESTING_DEPTH: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct ReconEntity {
    pub id: String,
    pub name: String,
    pub types: Vec<ServiceType>,
    pub aliases: Vec<String>,
    pub properties: BTreeMap<String, Vec<String>>,
}

impl ReconEntity {
    pub fn from_json(value: &serde_json::Value) -> Result<Self, ReconServerError> {
        let object = expect_object(value, "entity")?;
        let id = required_string(object, "id", "entity")?;
        let name = required_string(object, "name", "entity")?;
        if id.len() > MAX_ENTITY_ID_BYTES || name.len() > MAX_ENTITY_NAME_BYTES {
            return Err(ReconServerError::InvalidInput(
                "entity id or name exceeds its byte budget".to_string(),
            ));
        }
        let types = match object.get("type").or_else(|| object.get("types")) {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(value) => parse_types(value)?,
        };
        let aliases = match object.get("aliases") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Array(values)) => {
                if values.len() > MAX_ENTITY_ALIASES {
                    return Err(ReconServerError::LimitExceeded(format!(
                        "entity has {} aliases; the cap is {MAX_ENTITY_ALIASES}",
                        values.len()
                    )));
                }
                values
                    .iter()
                    .map(|value| {
                        let alias = value.as_str().ok_or_else(|| {
                            ReconServerError::InvalidInput(
                                "entity alias is not a string".to_string(),
                            )
                        })?;
                        if alias.len() > MAX_ENTITY_NAME_BYTES {
                            return Err(ReconServerError::InvalidInput(
                                "entity alias exceeds its byte budget".to_string(),
                            ));
                        }
                        Ok(alias.to_string())
                    })
                    .collect::<Result<Vec<_>, _>>()?
            }
            Some(_) => {
                return Err(ReconServerError::InvalidInput(
                    "entity aliases are not an array".to_string(),
                ))
            }
        };
        let properties = match object.get("properties") {
            None | Some(serde_json::Value::Null) => BTreeMap::new(),
            Some(serde_json::Value::Object(values)) => {
                if values.len() > MAX_ENTITY_PROPERTY_KEYS {
                    return Err(ReconServerError::LimitExceeded(format!(
                        "entity has {} property keys; the cap is {MAX_ENTITY_PROPERTY_KEYS}",
                        values.len()
                    )));
                }
                let mut properties = BTreeMap::new();
                for (key, value) in values {
                    if key.len() > MAX_PROPERTY_VALUE_BYTES {
                        return Err(ReconServerError::InvalidInput(
                            "entity property key exceeds its byte budget".to_string(),
                        ));
                    }
                    let entries = value.as_array().ok_or_else(|| {
                        ReconServerError::InvalidInput(format!(
                            "entity property {key:?} is not an array"
                        ))
                    })?;
                    if entries.len() > MAX_PROPERTY_VALUES {
                        return Err(ReconServerError::LimitExceeded(format!(
                            "entity property {key:?} has {} values; the cap is {MAX_PROPERTY_VALUES}",
                            entries.len()
                        )));
                    }
                    let entries = entries
                        .iter()
                        .map(|entry| {
                            let s = entry.as_str().ok_or_else(|| {
                                ReconServerError::InvalidInput(format!(
                                    "entity property {key:?} contains a non-string value"
                                ))
                            })?;
                            if s.len() > MAX_PROPERTY_VALUE_BYTES {
                                return Err(ReconServerError::InvalidInput(format!(
                                    "entity property {key:?} value exceeds its byte budget"
                                )));
                            }
                            Ok(s.to_string())
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    properties.insert(key.clone(), entries);
                }
                properties
            }
            Some(_) => {
                return Err(ReconServerError::InvalidInput(
                    "entity properties are not an object".to_string(),
                ))
            }
        };
        Ok(Self {
            id,
            name,
            types,
            aliases,
            properties,
        })
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "name": self.name,
            "type": types_json(&self.types),
            "aliases": self.aliases,
            "properties": self.properties,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReconService {
    pub name: String,
    pub identifier_space: String,
    pub schema_space: String,
    pub auto_match: bool,
    pub entities: Vec<ReconEntity>,
}

impl ReconService {
    pub fn from_json(value: &serde_json::Value) -> Result<Self, ReconServerError> {
        let object = expect_object(value, "service")?;
        let name = required_string(object, "name", "service")?;
        let identifier_space = required_string(object, "identifierSpace", "service")?;
        let schema_space = required_string(object, "schemaSpace", "service")?;
        if name.len() > MAX_RECON_QUERY_BYTES
            || identifier_space.len() > MAX_RECON_QUERY_BYTES
            || schema_space.len() > MAX_RECON_QUERY_BYTES
        {
            return Err(ReconServerError::InvalidInput(
                "service metadata exceeds its byte budget".to_string(),
            ));
        }
        let auto_match = match object.get("autoMatch") {
            None | Some(serde_json::Value::Null) => false,
            Some(serde_json::Value::Bool(value)) => *value,
            Some(_) => {
                return Err(ReconServerError::InvalidInput(
                    "service autoMatch is not a boolean".to_string(),
                ))
            }
        };
        let entities = match object.get("entities") {
            Some(serde_json::Value::Array(values)) => {
                if values.len() > MAX_RECON_ENTITIES_PER_SERVICE {
                    return Err(ReconServerError::LimitExceeded(format!(
                        "service has {} entities; the cap is {MAX_RECON_ENTITIES_PER_SERVICE}",
                        values.len()
                    )));
                }
                values
                    .iter()
                    .map(ReconEntity::from_json)
                    .collect::<Result<Vec<_>, _>>()?
            }
            Some(_) => {
                return Err(ReconServerError::InvalidInput(
                    "service entities are not an array".to_string(),
                ))
            }
            None => {
                return Err(ReconServerError::InvalidInput(
                    "service entities are missing".to_string(),
                ))
            }
        };
        let mut ids = BTreeSet::new();
        for entity in &entities {
            if !ids.insert(entity.id.clone()) {
                return Err(ReconServerError::InvalidInput(format!(
                    "duplicate entity id {:?}",
                    entity.id
                )));
            }
        }
        Ok(Self {
            name,
            identifier_space,
            schema_space,
            auto_match,
            entities,
        })
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "name": self.name,
            "identifierSpace": self.identifier_space,
            "schemaSpace": self.schema_space,
            "autoMatch": self.auto_match,
            "entities": self.entities.iter().map(ReconEntity::to_json).collect::<Vec<_>>(),
        })
    }

    pub fn manifest(&self) -> serde_json::Value {
        let mut types = BTreeMap::<String, String>::new();
        for entity in &self.entities {
            for service_type in &entity.types {
                types
                    .entry(service_type.id.clone())
                    .or_insert_with(|| service_type.name.clone());
            }
        }
        serde_json::json!({
            "name": self.name,
            "identifierSpace": self.identifier_space,
            "schemaSpace": self.schema_space,
            "versions": ["0.2"],
            "defaultTypes": types.into_iter().map(|(id, name)| serde_json::json!({"id": id, "name": name})).collect::<Vec<_>>(),
            "batchSize": MAX_RECON_QUERIES_PER_BATCH,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct ReconRegistry {
    services: BTreeMap<String, ReconService>,
}

impl ReconRegistry {
    pub fn register(
        &mut self,
        id: impl Into<String>,
        service: ReconService,
    ) -> Result<(), ReconServerError> {
        let id = id.into();
        vld_svc_id(&id)?;
        if self.services.len() >= MAX_RECON_SERVICES && !self.services.contains_key(&id) {
            return Err(ReconServerError::LimitExceeded(format!(
                "service registry cap is {MAX_RECON_SERVICES}"
            )));
        }
        if self.services.contains_key(&id) {
            return Err(ReconServerError::DuplicateService(id));
        }
        self.services.insert(id, service);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<&ReconService, ReconServerError> {
        self.services
            .get(id)
            .ok_or_else(|| ReconServerError::UnknownService(id.to_string()))
    }

    pub fn manifest(&self, id: &str) -> Result<serde_json::Value, ReconServerError> {
        Ok(self.get(id)?.manifest())
    }

    pub fn reconcile(
        &self,
        id: &str,
        batch: &serde_json::Value,
    ) -> Result<serde_json::Value, ReconServerError> {
        let service = self.get(id)?;
        let queries = expect_object(batch, "query batch")?;
        if queries.len() > MAX_RECON_QUERIES_PER_BATCH {
            return Err(ReconServerError::LimitExceeded(format!(
                "query batch has {} entries; the cap is {MAX_RECON_QUERIES_PER_BATCH}",
                queries.len()
            )));
        }
        let mut response = serde_json::Map::new();
        for (key, query) in queries {
            let query = expect_object(query, "reconcile query")?;
            let text = match query.get("query") {
                Some(serde_json::Value::String(value)) => value.as_str(),
                Some(serde_json::Value::Null) | None => "",
                Some(_) => {
                    return Err(ReconServerError::InvalidInput(format!(
                        "query {key:?} text is not a string"
                    )))
                }
            };
            if text.len() > MAX_RECON_QUERY_BYTES {
                return Err(ReconServerError::LimitExceeded(format!(
                    "query {key:?} exceeds {MAX_RECON_QUERY_BYTES} bytes"
                )));
            }
            let limit = match query.get("limit") {
                None | Some(serde_json::Value::Null) => 10,
                Some(value) => {
                    let value = value.as_u64().ok_or_else(|| {
                        ReconServerError::InvalidInput(format!(
                            "query {key:?} limit is not an unsigned integer"
                        ))
                    })?;
                    value.clamp(1, MAX_RECON_SUGGESTIONS as u64) as usize
                }
            };
            let requested_types = match query.get("type") {
                None | Some(serde_json::Value::Null) => Vec::new(),
                Some(value) => parse_types(value)?,
            };
            let type_strict = match query.get("type_strict") {
                None | Some(serde_json::Value::Null) => "should",
                Some(serde_json::Value::String(value)) => value.as_str(),
                Some(_) => {
                    return Err(ReconServerError::InvalidInput(format!(
                        "query {key:?} type_strict is not a string"
                    )))
                }
            };
            if !matches!(type_strict, "should" | "any" | "all") {
                return Err(ReconServerError::InvalidInput(format!(
                    "query {key:?} has unknown type_strict {type_strict:?}"
                )));
            }
            let properties = parse_property_conditions(query.get("properties"))?;
            let needle = normalize(text);
            let exact_count = service
                .entities
                .iter()
                .filter(|entity| entity_exact_match(entity, &needle))
                .count();
            let mut candidates = Vec::new();
            if !text.trim().is_empty() {
                for entity in &service.entities {
                    let Some(mut score) = score_entity(entity, &needle) else {
                        continue;
                    };
                    let type_matches = requested_types
                        .iter()
                        .filter(|wanted| {
                            entity
                                .types
                                .iter()
                                .any(|candidate| candidate.id == wanted.id)
                        })
                        .count();
                    if !requested_types.is_empty() {
                        let accepted = match type_strict {
                            "all" => type_matches == requested_types.len(),
                            "any" => type_matches > 0,
                            _ => true,
                        };
                        if !accepted {
                            continue;
                        }
                        if type_strict == "should" && type_matches > 0 {
                            score += 5.0;
                        }
                    }
                    for (pid, expected) in &properties {
                        let matched = entity.properties.get(pid).is_some_and(|values| {
                            values
                                .iter()
                                .any(|value| normalize(value) == normalize(expected))
                        });
                        score += if matched { 5.0 } else { -15.0 };
                    }
                    if score < 40.0 {
                        continue;
                    }
                    candidates.push((entity, score));
                }
            }
            candidates.sort_by(|(left_entity, left_score), (right_entity, right_score)| {
                right_score
                    .total_cmp(left_score)
                    .then_with(|| left_entity.id.cmp(&right_entity.id))
            });
            candidates.truncate(limit);
            let results = candidates
                .into_iter()
                .map(|(entity, score)| {
                    let mut candidate = entity_candidate(entity, score);
                    if service.auto_match && exact_count == 1 && entity_exact_match(entity, &needle)
                    {
                        candidate
                            .as_object_mut()
                            .expect("candidate object")
                            .insert("match".to_string(), serde_json::Value::Bool(true));
                    }
                    candidate
                })
                .collect::<Vec<_>>();
            response.insert(key.clone(), serde_json::json!({ "result": results }));
        }
        Ok(serde_json::Value::Object(response))
    }

    pub fn suggest(
        &self,
        id: &str,
        prefix: &str,
        limit: usize,
    ) -> Result<serde_json::Value, ReconServerError> {
        let service = self.get(id)?;
        if prefix.len() > MAX_RECON_QUERY_BYTES {
            return Err(ReconServerError::LimitExceeded(format!(
                "suggest prefix exceeds {MAX_RECON_QUERY_BYTES} bytes"
            )));
        }
        let prefix = normalize(prefix);
        let mut entities = service
            .entities
            .iter()
            .filter(|entity| {
                std::iter::once(&entity.name)
                    .chain(entity.aliases.iter())
                    .any(|name| normalize(name).starts_with(&prefix))
            })
            .collect::<Vec<_>>();
        entities.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.id.cmp(&right.id))
        });
        entities.truncate(limit.clamp(1, MAX_RECON_SUGGESTIONS));
        let results = entities
            .into_iter()
            .map(|entity| entity_candidate(entity, 100.0))
            .collect::<Vec<_>>();
        Ok(serde_json::json!({ "q0": { "result": results } }))
    }

    pub fn extend(
        &self,
        id: &str,
        query: &serde_json::Value,
    ) -> Result<serde_json::Value, ReconServerError> {
        let service = self.get(id)?;
        let object = expect_object(query, "extend query")?;
        let ids = string_array(object.get("ids"), "extend ids")?;
        if ids.len() > MAX_RECON_EXTENSION_IDS {
            return Err(ReconServerError::LimitExceeded(format!(
                "extend query has {} ids; the cap is {MAX_RECON_EXTENSION_IDS}",
                ids.len()
            )));
        }
        let properties = match object.get("properties") {
            Some(serde_json::Value::Array(values)) => {
                if values.len() > MAX_RECON_EXTENSION_PROPERTIES {
                    return Err(ReconServerError::LimitExceeded(format!(
                        "extend query has {} properties; the cap is {MAX_RECON_EXTENSION_PROPERTIES}",
                        values.len()
                    )));
                }
                values
                    .iter()
                    .map(|value| {
                        let object = expect_object(value, "extend property")?;
                        required_string(object, "id", "extend property")
                    })
                    .collect::<Result<Vec<_>, _>>()?
            }
            _ => {
                return Err(ReconServerError::InvalidInput(
                    "extend properties are missing or not an array".to_string(),
                ))
            }
        };
        let entities = service
            .entities
            .iter()
            .map(|entity| (entity.id.as_str(), entity))
            .collect::<BTreeMap<_, _>>();
        let mut rows = serde_json::Map::new();
        for id in &ids {
            let mut values = serde_json::Map::new();
            let entity = entities.get(id.as_str());
            for property in &properties {
                let entries = entity
                    .and_then(|entity| entity.properties.get(property))
                    .map(|values| {
                        values
                            .iter()
                            .map(|value| serde_json::json!({ "str": value }))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                values.insert(property.clone(), serde_json::Value::Array(entries));
            }
            rows.insert(id.clone(), serde_json::Value::Object(values));
        }
        Ok(serde_json::json!({
            "meta": properties.iter().map(|id| serde_json::json!({"id": id, "name": id})).collect::<Vec<_>>(),
            "rows": rows,
        }))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReconServerError {
    DuplicateService(String),
    UnknownService(String),
    InvalidInput(String),
    LimitExceeded(String),
}

impl fmt::Display for ReconServerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateService(id) => {
                write!(formatter, "reconciliation service {id:?} already exists")
            }
            Self::UnknownService(id) => write!(formatter, "unknown reconciliation service {id:?}"),
            Self::InvalidInput(message) | Self::LimitExceeded(message) => {
                formatter.write_str(message)
            }
        }
    }
}

impl std::error::Error for ReconServerError {}

fn expect_object<'a>(
    value: &'a serde_json::Value,
    context: &str,
) -> Result<&'a serde_json::Map<String, serde_json::Value>, ReconServerError> {
    value
        .as_object()
        .ok_or_else(|| ReconServerError::InvalidInput(format!("{context} is not a JSON object")))
}

fn required_string(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    context: &str,
) -> Result<String, ReconServerError> {
    match object.get(key) {
        Some(serde_json::Value::String(value)) if !value.is_empty() => Ok(value.clone()),
        _ => Err(ReconServerError::InvalidInput(format!(
            "{context} requires a non-empty string {key:?}"
        ))),
    }
}

fn parse_types(value: &serde_json::Value) -> Result<Vec<ServiceType>, ReconServerError> {
    let mut types = Vec::new();
    parse_types_into(value, &mut types, 0)?;
    Ok(types)
}

fn parse_types_into(
    value: &serde_json::Value,
    out: &mut Vec<ServiceType>,
    depth: usize,
) -> Result<(), ReconServerError> {
    if depth > MAX_TYPE_NESTING_DEPTH {
        return Err(ReconServerError::LimitExceeded(format!(
            "type nesting depth exceeds {MAX_TYPE_NESTING_DEPTH}"
        )));
    }
    match value {
        serde_json::Value::String(id) => {
            if out.len() >= MAX_ENTITY_TYPES {
                return Err(ReconServerError::LimitExceeded(format!(
                    "entity has more than {MAX_ENTITY_TYPES} types"
                )));
            }
            if id.len() > MAX_ENTITY_ID_BYTES {
                return Err(ReconServerError::InvalidInput(
                    "type id exceeds its byte budget".to_string(),
                ));
            }
            out.push(ServiceType {
                id: id.clone(),
                name: id.clone(),
            });
            Ok(())
        }
        serde_json::Value::Object(object) => {
            if out.len() >= MAX_ENTITY_TYPES {
                return Err(ReconServerError::LimitExceeded(format!(
                    "entity has more than {MAX_ENTITY_TYPES} types"
                )));
            }
            let id = required_string(object, "id", "type")?;
            let name = object
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&id)
                .to_string();
            if id.len() > MAX_ENTITY_ID_BYTES || name.len() > MAX_ENTITY_NAME_BYTES {
                return Err(ReconServerError::InvalidInput(
                    "type id or name exceeds its byte budget".to_string(),
                ));
            }
            out.push(ServiceType { id, name });
            Ok(())
        }
        serde_json::Value::Array(values) => {
            if out.len().saturating_add(values.len()) > MAX_ENTITY_TYPES {
                return Err(ReconServerError::LimitExceeded(format!(
                    "entity has more than {MAX_ENTITY_TYPES} types"
                )));
            }
            for value in values {
                parse_types_into(value, out, depth + 1)?;
            }
            Ok(())
        }
        _ => Err(ReconServerError::InvalidInput(
            "type must be a string, object, or array".to_string(),
        )),
    }
}

fn parse_property_conditions(
    value: Option<&serde_json::Value>,
) -> Result<Vec<(String, String)>, ReconServerError> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(Vec::new()),
        Some(serde_json::Value::Array(values)) => values
            .iter()
            .map(|value| {
                let object = expect_object(value, "property condition")?;
                Ok((
                    required_string(object, "pid", "property condition")?,
                    required_string(object, "v", "property condition")?,
                ))
            })
            .collect(),
        Some(_) => Err(ReconServerError::InvalidInput(
            "query properties are not an array".to_string(),
        )),
    }
}

fn string_array(
    value: Option<&serde_json::Value>,
    context: &str,
) -> Result<Vec<String>, ReconServerError> {
    match value {
        Some(serde_json::Value::Array(values)) => values
            .iter()
            .map(|value| {
                value.as_str().map(str::to_string).ok_or_else(|| {
                    ReconServerError::InvalidInput(format!("{context} contains a non-string value"))
                })
            })
            .collect(),
        _ => Err(ReconServerError::InvalidInput(format!(
            "{context} are missing or not an array"
        ))),
    }
}

fn normalize(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn entity_exact_match(entity: &ReconEntity, needle: &str) -> bool {
    std::iter::once(&entity.name)
        .chain(entity.aliases.iter())
        .any(|name| normalize(name) == needle)
}

fn score_entity(entity: &ReconEntity, needle: &str) -> Option<f64> {
    std::iter::once(&entity.name)
        .chain(entity.aliases.iter())
        .filter_map(|name| {
            let candidate = normalize(name);
            if candidate == needle {
                Some(100.0)
            } else if candidate.starts_with(needle) {
                Some(85.0)
            } else if candidate.contains(needle) {
                Some(70.0)
            } else {
                let similarity = strsim::jaro_winkler(&candidate, needle);
                (similarity >= 0.8).then_some(similarity * 100.0)
            }
        })
        .max_by(f64::total_cmp)
}

/// Column mapping for building a local [`ReconService`] from a [`Grid`]
/// (matching OpenRefine's `reconcile-csv` extension with zero network/CORS).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconGridConfig {
    pub id: String,
    pub name: String,
    pub id_col: Option<usize>,
    pub name_col: usize,
    pub type_col: Option<usize>,
    pub alias_col: Option<usize>,
    pub alias_delim: Option<String>,
    pub prop_cols: Vec<usize>,
    pub auto_match: bool,
}

impl ReconGridConfig {
    pub fn new(id: impl Into<String>, name: impl Into<String>, name_col: usize) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            id_col: None,
            name_col,
            type_col: None,
            alias_col: None,
            alias_delim: None,
            prop_cols: Vec::new(),
            auto_match: false,
        }
    }
}

/// Builds a [`ReconService`] directly from any [`Grid`] without HTTP or CORS.
pub fn recon_service_from_grid(
    cfg: &ReconGridConfig,
    grid: &Grid,
) -> Result<ReconService, ReconServerError> {
    vld_svc_id(&cfg.id)?;
    if cfg.name.trim().is_empty() || cfg.name.len() > MAX_RECON_QUERY_BYTES {
        return Err(ReconServerError::InvalidInput(
            "service name must be non-empty and within its byte budget".to_string(),
        ));
    }
    if cfg.alias_delim.as_deref().is_some_and(str::is_empty) {
        return Err(ReconServerError::InvalidInput(
            "alias delimiter must be non-empty".to_string(),
        ));
    }

    let col_cnt = grid.column_model().len();
    vld_col(cfg.name_col, col_cnt)?;
    if let Some(col) = cfg.id_col {
        vld_col(col, col_cnt)?;
    }
    if let Some(col) = cfg.type_col {
        vld_col(col, col_cnt)?;
    }
    if let Some(col) = cfg.alias_col {
        vld_col(col, col_cnt)?;
    }
    let mut prop_cols = Vec::with_capacity(cfg.prop_cols.len().min(MAX_ENTITY_PROPERTY_KEYS));
    let mut seen_props = BTreeSet::new();
    for &col in &cfg.prop_cols {
        vld_col(col, col_cnt)?;
        if seen_props.insert(col) {
            if prop_cols.len() >= MAX_ENTITY_PROPERTY_KEYS {
                return Err(ReconServerError::LimitExceeded(format!(
                    "service has more than {MAX_ENTITY_PROPERTY_KEYS} property columns"
                )));
            }
            let col_name = grid
                .column_model()
                .name(col)
                .map_err(|_| err_col_oob(col, col_cnt))?;
            if col_name.len() > MAX_PROPERTY_VALUE_BYTES {
                return Err(ReconServerError::InvalidInput(
                    "entity property key exceeds its byte budget".to_string(),
                ));
            }
            prop_cols.push((col, col_name.to_string()));
        }
    }

    let mut entities = Vec::new();
    let mut seen_ids = BTreeSet::new();
    for (row_idx, row) in grid.rows().iter().enumerate() {
        let Some(name) = cell_txt(row, cfg.name_col) else {
            continue;
        };
        if entities.len() >= MAX_RECON_ENTITIES_PER_SERVICE {
            return Err(ReconServerError::LimitExceeded(format!(
                "service exceeds {MAX_RECON_ENTITIES_PER_SERVICE} entities"
            )));
        }
        let id = cfg
            .id_col
            .and_then(|col| cell_txt(row, col))
            .unwrap_or_else(|| row_idx.to_string());
        if id.len() > MAX_ENTITY_ID_BYTES || name.len() > MAX_ENTITY_NAME_BYTES {
            return Err(ReconServerError::InvalidInput(
                "entity id or name exceeds its byte budget".to_string(),
            ));
        }
        if !seen_ids.insert(id.clone()) {
            return Err(ReconServerError::InvalidInput(format!(
                "duplicate entity id {id:?}"
            )));
        }
        let types = match cfg.type_col.and_then(|col| cell_txt(row, col)) {
            None => Vec::new(),
            Some(txt) => {
                if txt.len() > MAX_ENTITY_ID_BYTES {
                    return Err(ReconServerError::InvalidInput(
                        "type id exceeds its byte budget".to_string(),
                    ));
                }
                vec![ServiceType {
                    id: txt.clone(),
                    name: txt,
                }]
            }
        };
        let aliases = match cfg.alias_col.and_then(|col| cell_txt(row, col)) {
            None => Vec::new(),
            Some(txt) => {
                let mut out = Vec::new();
                let mut seen_aliases = BTreeSet::new();
                let parts: Vec<&str> = match &cfg.alias_delim {
                    Some(delim) => txt.split(delim.as_str()).collect(),
                    None => vec![txt.as_str()],
                };
                for part in parts {
                    let alias = part.trim();
                    if alias.is_empty() {
                        continue;
                    }
                    if alias.len() > MAX_ENTITY_NAME_BYTES {
                        return Err(ReconServerError::InvalidInput(
                            "entity alias exceeds its byte budget".to_string(),
                        ));
                    }
                    if seen_aliases.insert(alias.to_string()) {
                        if out.len() >= MAX_ENTITY_ALIASES {
                            return Err(ReconServerError::LimitExceeded(format!(
                                "entity has more than {MAX_ENTITY_ALIASES} aliases"
                            )));
                        }
                        out.push(alias.to_string());
                    }
                }
                out
            }
        };
        let mut properties = BTreeMap::<String, Vec<String>>::new();
        for (col, col_name) in &prop_cols {
            if let Some(val) = cell_txt(row, *col) {
                if val.len() > MAX_PROPERTY_VALUE_BYTES {
                    return Err(ReconServerError::InvalidInput(format!(
                        "entity property {col_name:?} value exceeds its byte budget"
                    )));
                }
                let entry = properties.entry(col_name.clone()).or_default();
                if entry.len() >= MAX_PROPERTY_VALUES {
                    return Err(ReconServerError::LimitExceeded(format!(
                        "entity property {col_name:?} has more than {MAX_PROPERTY_VALUES} values"
                    )));
                }
                entry.push(val);
            }
        }
        entities.push(ReconEntity {
            id,
            name,
            types,
            aliases,
            properties,
        });
    }

    Ok(ReconService {
        name: cfg.name.clone(),
        identifier_space: format!("urn:refiners:recon:{}/id/", cfg.id),
        schema_space: format!("urn:refiners:recon:{}/schema/", cfg.id),
        auto_match: cfg.auto_match,
        entities,
    })
}

/// A single local reconciliation candidate on the `0.0..=100.0` score scale.
#[derive(Clone, Debug, PartialEq)]
pub struct ReconMatchHit {
    pub id: String,
    pub name: String,
    pub types: Vec<ServiceType>,
    pub score: f64,
    pub matched: bool,
}

/// Matches a single query string synchronously against `svc` (`score` in `0.0..=100.0`).
pub fn match_query_to_service(
    query: &str,
    svc: &ReconService,
    limit: usize,
    min_score: f64,
) -> Result<Vec<ReconMatchHit>, ReconServerError> {
    vld_min_score(min_score)?;
    let trimmed = query.trim();
    if trimmed.len() > MAX_RECON_QUERY_BYTES {
        return Err(ReconServerError::LimitExceeded(format!(
            "query exceeds {MAX_RECON_QUERY_BYTES} bytes"
        )));
    }
    let cap = limit.min(MAX_RECON_SUGGESTIONS);
    if cap == 0 || trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let needle = normalize(trimmed);
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    Ok(match_norm_query(&needle, svc, cap, min_score))
}

/// Fuzzy-matches every row of `col` in `grid` against `svc` synchronously,
/// memoizing by normalized cell string so repeated values score only once.
pub fn match_grid_col_to_service(
    grid: &Grid,
    col: usize,
    svc: &ReconService,
    limit: usize,
    min_score: f64,
) -> Result<Vec<Vec<ReconMatchHit>>, ReconServerError> {
    let (hits, _) = match_grid_col_inner(grid, col, svc, limit, min_score)?;
    Ok(hits)
}

fn match_grid_col_inner(
    grid: &Grid,
    col: usize,
    svc: &ReconService,
    limit: usize,
    min_score: f64,
) -> Result<(Vec<Vec<ReconMatchHit>>, usize), ReconServerError> {
    let col_cnt = grid.column_model().len();
    vld_col(col, col_cnt)?;
    vld_min_score(min_score)?;
    let cap = limit.min(MAX_RECON_SUGGESTIONS);
    if cap == 0 {
        return Ok((vec![Vec::new(); grid.len()], 0));
    }
    let mut memo = BTreeMap::<String, Vec<ReconMatchHit>>::new();
    let mut out = Vec::with_capacity(grid.len());
    for row in grid.rows() {
        let Some(raw) = cell_txt(row, col) else {
            out.push(Vec::new());
            continue;
        };
        if raw.len() > MAX_RECON_QUERY_BYTES {
            return Err(ReconServerError::LimitExceeded(format!(
                "query exceeds {MAX_RECON_QUERY_BYTES} bytes"
            )));
        }
        let needle = normalize(&raw);
        if needle.is_empty() {
            out.push(Vec::new());
            continue;
        }
        if let Some(cached) = memo.get(&needle) {
            out.push(cached.clone());
        } else {
            let hits = match_norm_query(&needle, svc, cap, min_score);
            out.push(hits.clone());
            memo.insert(needle, hits);
        }
    }
    Ok((out, memo.len()))
}

fn match_norm_query(
    needle: &str,
    svc: &ReconService,
    cap: usize,
    min_score: f64,
) -> Vec<ReconMatchHit> {
    let exact_count = svc
        .entities
        .iter()
        .filter(|entity| entity_exact_match(entity, needle))
        .count();
    let mut scored = Vec::new();
    for entity in &svc.entities {
        let Some(score) = score_entity(entity, needle) else {
            continue;
        };
        if score >= min_score {
            scored.push((entity, score));
        }
    }
    scored.sort_by(|(left_entity, left_score), (right_entity, right_score)| {
        right_score
            .total_cmp(left_score)
            .then_with(|| left_entity.id.cmp(&right_entity.id))
    });
    scored.truncate(cap);
    scored
        .into_iter()
        .map(|(entity, score)| ReconMatchHit {
            id: entity.id.clone(),
            name: entity.name.clone(),
            types: entity.types.clone(),
            score,
            matched: svc.auto_match && exact_count == 1 && entity_exact_match(entity, needle),
        })
        .collect()
}

fn vld_svc_id(id: &str) -> Result<(), ReconServerError> {
    if id.is_empty() || id.len() > MAX_SVC_ID_BYTES {
        return Err(ReconServerError::InvalidInput(format!(
            "service id must contain 1..={MAX_SVC_ID_BYTES} bytes"
        )));
    }
    Ok(())
}

fn err_col_oob(col: usize, col_cnt: usize) -> ReconServerError {
    ReconServerError::InvalidInput(format!(
        "column index {col} out of bounds for {col_cnt} columns"
    ))
}

fn vld_col(col: usize, col_cnt: usize) -> Result<(), ReconServerError> {
    if col >= col_cnt {
        return Err(err_col_oob(col, col_cnt));
    }
    Ok(())
}

fn vld_min_score(min_score: f64) -> Result<(), ReconServerError> {
    if !min_score.is_finite() || !(0.0..=100.0).contains(&min_score) {
        return Err(ReconServerError::InvalidInput(
            "min_score must be finite and within 0.0..=100.0".to_string(),
        ));
    }
    Ok(())
}

fn cell_txt(row: &Row, col: usize) -> Option<String> {
    let val = row.get(col)?.value();
    match val {
        CellValue::Null | CellValue::Error(_) => None,
        CellValue::String(txt) => {
            let trimmed = txt.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        other => {
            let txt = other.to_string();
            let trimmed = txt.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
    }
}

fn types_json(types: &[ServiceType]) -> Vec<serde_json::Value> {
    types
        .iter()
        .map(|service_type| {
            serde_json::json!({
                "id": service_type.id,
                "name": service_type.name,
            })
        })
        .collect()
}

fn entity_candidate(entity: &ReconEntity, score: f64) -> serde_json::Value {
    serde_json::json!({
        "id": entity.id,
        "name": entity.name,
        "type": types_json(&entity.types),
        "score": score,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn registry() -> ReconRegistry {
        let service = ReconService::from_json(&json!({
            "name": "Example",
            "identifierSpace": "https://example.invalid/id/",
            "schemaSpace": "https://example.invalid/schema/",
            "autoMatch": true,
            "entities": [
                {
                    "id": "Q1",
                    "name": "Alice Example",
                    "aliases": ["Alice"],
                    "type": [{"id": "Q5", "name": "human"}],
                    "properties": {"country": ["Wonderland"]}
                },
                {
                    "id": "Q2",
                    "name": "Alice Other",
                    "type": [{"id": "Q5", "name": "human"}],
                    "properties": {"country": ["Elsewhere"]}
                },
                {
                    "id": "Q3",
                    "name": "Example Org",
                    "type": [{"id": "Q43229", "name": "organization"}]
                }
            ]
        }))
        .unwrap();
        let mut registry = ReconRegistry::default();
        registry.register("example", service).unwrap();
        registry
    }

    // manifest and reconcile follow the wire shape
    #[test]
    fn manifest_reconcile_follow_wire_shape() {
        let registry = registry();
        let manifest = registry.manifest("example").unwrap();
        assert_eq!(manifest["name"], "Example");
        assert_eq!(manifest["versions"][0], "0.2");
        let response = registry
            .reconcile(
                "example",
                &json!({
                    "q0": {"query": "Alice", "type": "Q5", "type_strict": "all", "limit": 1},
                    "q1": {"query": "Example Org"},
                    "q2": {"query": ""}
                }),
            )
            .unwrap();
        assert_eq!(response["q0"]["result"].as_array().unwrap().len(), 1);
        assert_eq!(response["q0"]["result"][0]["id"], "Q1");
        assert_eq!(response["q0"]["result"][0]["match"], true);
        assert_eq!(response["q1"]["result"][0]["id"], "Q3");
        assert_eq!(response["q2"]["result"].as_array().unwrap().len(), 0);
    }

    // property conditions and type strictness narrow results
    #[test]
    fn property_conditions_type_strictness() {
        let registry = registry();
        let response = registry
            .reconcile(
                "example",
                &json!({"q0": {
                    "query": "Alice",
                    "properties": [{"pid": "country", "v": "Elsewhere"}]
                }}),
            )
            .unwrap();
        assert_eq!(response["q0"]["result"][0]["id"], "Q2");
        let response = registry
            .reconcile(
                "example",
                &json!({"q0": {"query": "Alice", "type": "Q43229", "type_strict": "any"}}),
            )
            .unwrap();
        assert_eq!(response["q0"]["result"].as_array().unwrap().len(), 0);
    }

    // suggest and extend use registered entities
    #[test]
    fn suggest_extend_use_registered_entities() {
        let registry = registry();
        let suggested = registry.suggest("example", "ali", 10).unwrap();
        assert_eq!(suggested["q0"]["result"].as_array().unwrap().len(), 2);
        let extended = registry
            .extend(
                "example",
                &json!({"ids": ["Q1", "missing"], "properties": [{"id": "country"}]}),
            )
            .unwrap();
        assert_eq!(extended["rows"]["Q1"]["country"][0]["str"], "Wonderland");
        assert_eq!(
            extended["rows"]["missing"]["country"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }

    // auto match is not decided after candidate truncation
    #[test]
    fn auto_match_not_decided_post_candidate() {
        let service = ReconService::from_json(&json!({
            "name": "Duplicates",
            "identifierSpace": "https://example.invalid/id/",
            "schemaSpace": "https://example.invalid/schema/",
            "autoMatch": true,
            "entities": [
                {"id": "A", "name": "Same"},
                {"id": "B", "name": "Same"}
            ]
        }))
        .unwrap();
        let mut registry = ReconRegistry::default();
        registry.register("duplicates", service).unwrap();
        let response = registry
            .reconcile("duplicates", &json!({"q0": {"query": "Same", "limit": 1}}))
            .unwrap();
        assert_eq!(response["q0"]["result"].as_array().unwrap().len(), 1);
        assert!(response["q0"]["result"][0].get("match").is_none());
    }

    #[test]
    fn invalid_and_excessive_inputs_fail_closed() {
        let mut registry = registry();
        let mut service = registry.get("example").unwrap().clone();
        service.name = "Changed".to_string();
        assert!(matches!(
            registry.register("example", service),
            Err(ReconServerError::DuplicateService(_))
        ));
        assert_eq!(registry.manifest("example").unwrap()["name"], "Example");
        assert!(matches!(
            registry.manifest("missing"),
            Err(ReconServerError::UnknownService(_))
        ));
        assert!(registry.reconcile("example", &json!([])).is_err());
        assert!(registry
            .reconcile("example", &json!({"q0": {"query": 4}}))
            .is_err());
        assert!(registry
            .reconcile(
                "example",
                &json!({"q0": {"query": "x", "type_strict": "bad"}})
            )
            .is_err());
        assert!(registry.suggest("example", "x", 0).is_ok());
    }

    fn mk_grid(cols: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let model =
            crate::column::ColumnModel::new(cols.iter().map(|s| s.to_string()).collect()).unwrap();
        let grid_rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(model, grid_rows).unwrap()
    }

    // grid-to-service maps explicit id, type, aliases, properties, and skips blanks
    #[test]
    fn grid_to_svc_explicit_id_and_fields() {
        let grid = mk_grid(
            &["id", "name", "type", "aliases", "country", "year"],
            vec![
                vec![
                    CellValue::string("Q1"),
                    CellValue::string("  Alice Example  "),
                    CellValue::string("human"),
                    CellValue::string("Alice | Ali | Alice |  "),
                    CellValue::string("Wonderland"),
                    CellValue::number(1865.0),
                ],
                vec![
                    CellValue::string("Q2"),
                    CellValue::string("   "),
                    CellValue::string("human"),
                    CellValue::Null,
                    CellValue::string("Nowhere"),
                    CellValue::Null,
                ],
                vec![
                    CellValue::string("Q3"),
                    CellValue::string("Example Org"),
                    CellValue::Null,
                    CellValue::Null,
                    CellValue::string(""),
                    CellValue::Error("bad".to_string()),
                ],
            ],
        );
        let mut cfg = ReconGridConfig::new("people", "People CSV", 1);
        cfg.id_col = Some(0);
        cfg.type_col = Some(2);
        cfg.alias_col = Some(3);
        cfg.alias_delim = Some("|".to_string());
        cfg.prop_cols = vec![4, 5, 4];
        cfg.auto_match = true;

        let svc = recon_service_from_grid(&cfg, &grid).unwrap();
        assert_eq!(svc.name, "People CSV");
        assert_eq!(svc.identifier_space, "urn:refiners:recon:people/id/");
        assert_eq!(svc.schema_space, "urn:refiners:recon:people/schema/");
        assert!(svc.auto_match);
        assert_eq!(svc.entities.len(), 2);

        let e0 = &svc.entities[0];
        assert_eq!(e0.id, "Q1");
        assert_eq!(e0.name, "Alice Example");
        assert_eq!(
            e0.types,
            vec![ServiceType {
                id: "human".to_string(),
                name: "human".to_string(),
            }]
        );
        assert_eq!(e0.aliases, vec!["Alice", "Ali"]);
        assert_eq!(e0.properties.get("country").unwrap(), &vec!["Wonderland"]);
        assert_eq!(e0.properties.get("year").unwrap(), &vec!["1865"]);

        let e1 = &svc.entities[1];
        assert_eq!(e1.id, "Q3");
        assert!(e1.types.is_empty());
        assert!(e1.aliases.is_empty());
        assert!(e1.properties.is_empty());
    }

    // grid-to-service falls back to synthetic row index ids and semicolon aliases
    #[test]
    fn grid_to_svc_synth_id_and_skips_blank() {
        let grid = mk_grid(
            &["name", "aliases"],
            vec![
                vec![CellValue::Null, CellValue::Null],
                vec![
                    CellValue::string("Ada Lovelace"),
                    CellValue::string("Augusta Ada;Countess"),
                ],
                vec![CellValue::string("Grace Hopper"), CellValue::Null],
            ],
        );
        let mut cfg = ReconGridConfig::new("pioneers", "Pioneers", 0);
        cfg.alias_col = Some(1);
        cfg.alias_delim = Some(";".to_string());

        let svc = recon_service_from_grid(&cfg, &grid).unwrap();
        assert_eq!(svc.entities.len(), 2);
        assert_eq!(svc.entities[0].id, "1");
        assert_eq!(svc.entities[0].aliases, vec!["Augusta Ada", "Countess"]);
        assert_eq!(svc.entities[1].id, "2");
        assert!(!svc.auto_match);
    }

    // grid-to-service rejects invalid config and out-of-bounds columns
    #[test]
    fn grid_to_svc_rejects_bad_cfg_and_oob() {
        let empty = mk_grid(&["name"], vec![]);
        let mut bad_id = ReconGridConfig::new("", "Empty ID", 0);
        assert!(matches!(
            recon_service_from_grid(&bad_id, &empty),
            Err(ReconServerError::InvalidInput(_))
        ));
        bad_id.id = "ok".to_string();
        bad_id.name = "  ".to_string();
        assert!(matches!(
            recon_service_from_grid(&bad_id, &empty),
            Err(ReconServerError::InvalidInput(_))
        ));

        let mut bad_delim = ReconGridConfig::new("ok", "Valid", 0);
        bad_delim.alias_delim = Some(String::new());
        assert!(matches!(
            recon_service_from_grid(&bad_delim, &empty),
            Err(ReconServerError::InvalidInput(_))
        ));

        let oob_name = ReconGridConfig::new("ok", "Valid", 3);
        assert!(matches!(
            recon_service_from_grid(&oob_name, &empty),
            Err(ReconServerError::InvalidInput(_))
        ));

        let mut oob_prop = ReconGridConfig::new("ok", "Valid", 0);
        oob_prop.prop_cols = vec![2];
        assert!(matches!(
            recon_service_from_grid(&oob_prop, &empty),
            Err(ReconServerError::InvalidInput(_))
        ));

        let mut oob_id = ReconGridConfig::new("ok", "Valid", 0);
        oob_id.id_col = Some(1);
        assert!(matches!(
            recon_service_from_grid(&oob_id, &empty),
            Err(ReconServerError::InvalidInput(_))
        ));
    }

    // grid-to-service rejects duplicate ids and enforces the entity cap
    #[test]
    fn grid_to_svc_enforces_entity_cap_dup() {
        let dup_grid = mk_grid(
            &["id", "name"],
            vec![
                vec![CellValue::string("X1"), CellValue::string("One")],
                vec![CellValue::string("X1"), CellValue::string("Two")],
            ],
        );
        let mut cfg = ReconGridConfig::new("dup", "Dup", 1);
        cfg.id_col = Some(0);
        assert!(matches!(
            recon_service_from_grid(&cfg, &dup_grid),
            Err(ReconServerError::InvalidInput(_))
        ));

        let rows = (0..=MAX_RECON_ENTITIES_PER_SERVICE)
            .map(|idx| vec![CellValue::string(format!("e{idx}"))])
            .collect();
        let big = mk_grid(&["name"], rows);
        let big_cfg = ReconGridConfig::new("big", "Big", 0);
        assert!(matches!(
            recon_service_from_grid(&big_cfg, &big),
            Err(ReconServerError::LimitExceeded(_))
        ));
    }

    // local matcher scores exact, fuzzy, blanks, min_score, limit, and auto_match
    #[test]
    fn local_match_exact_fuzzy_and_limits() {
        let svc = registry().get("example").unwrap().clone();
        let grid = mk_grid(
            &["query"],
            vec![
                vec![CellValue::string("Alice")],
                vec![CellValue::string("Alcie Example")],
                vec![CellValue::string("   ")],
                vec![CellValue::Null],
                vec![CellValue::string("Ali")],
                vec![CellValue::string("Zzzzzzz")],
            ],
        );
        let hits = match_grid_col_to_service(&grid, 0, &svc, 2, 80.0).unwrap();
        assert_eq!(hits.len(), 6);

        assert_eq!(hits[0][0].id, "Q1");
        assert_eq!(hits[0][0].score, 100.0);
        assert!(hits[0][0].matched);

        assert_eq!(hits[1][0].id, "Q1");
        assert!(hits[1][0].score >= 80.0 && hits[1][0].score < 100.0);
        assert!(!hits[1][0].matched);

        assert!(hits[2].is_empty());
        assert!(hits[3].is_empty());

        // "Ali" prefix-matches both Alice Example (Q1) and Alice Other (Q2) at 85.0.
        assert_eq!(hits[4].len(), 2);
        assert_eq!(hits[4][0].id, "Q1");
        assert_eq!(hits[4][1].id, "Q2");
        assert_eq!(hits[4][0].score, 85.0);

        assert!(hits[5].is_empty());

        let capped = match_grid_col_to_service(&grid, 0, &svc, 1, 90.0).unwrap();
        assert_eq!(capped[0].len(), 1);
        assert!(capped[4].is_empty());

        let zero_lim = match_grid_col_to_service(&grid, 0, &svc, 0, 0.0).unwrap();
        assert!(zero_lim.iter().all(Vec::is_empty));

        let single = match_query_to_service("  alice  ", &svc, 1, 80.0).unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].id, "Q1");
        assert!(single[0].matched);
    }

    // local matcher memoizes repeated normalized values across large grids
    #[test]
    fn local_match_memoizes_dup_values() {
        let svc = registry().get("example").unwrap().clone();
        let mut rows = Vec::with_capacity(10_000);
        for idx in 0..10_000 {
            let txt = match idx % 3 {
                0 => "Alice",
                1 => "  alice  ",
                _ => "Example Org",
            };
            rows.push(vec![CellValue::string(txt)]);
        }
        let grid = mk_grid(&["name"], rows);
        let (hits, scored_cnt) = match_grid_col_inner(&grid, 0, &svc, 2, 70.0).unwrap();
        assert_eq!(hits.len(), 10_000);
        assert_eq!(scored_cnt, 2);
        assert_eq!(hits[0][0].id, "Q1");
        assert_eq!(hits[1][0].id, "Q1");
        assert_eq!(hits[2][0].id, "Q3");
    }

    // local matcher rejects out-of-bounds columns and invalid min_score
    #[test]
    fn local_match_rejects_oob_and_score() {
        let svc = registry().get("example").unwrap().clone();
        let grid = mk_grid(&["name"], vec![vec![CellValue::string("Alice")]]);
        assert!(matches!(
            match_grid_col_to_service(&grid, 2, &svc, 5, 80.0),
            Err(ReconServerError::InvalidInput(_))
        ));
        for bad in [-0.1, 100.1, f64::NAN, f64::INFINITY] {
            assert!(matches!(
                match_grid_col_to_service(&grid, 0, &svc, 5, bad),
                Err(ReconServerError::InvalidInput(_))
            ));
            assert!(matches!(
                match_query_to_service("Alice", &svc, 5, bad),
                Err(ReconServerError::InvalidInput(_))
            ));
        }
        let long_q = "a".repeat(MAX_RECON_QUERY_BYTES + 1);
        assert!(matches!(
            match_query_to_service(&long_q, &svc, 5, 80.0),
            Err(ReconServerError::LimitExceeded(_))
        ));
    }

    // to_json and from_json round-trip services accurately
    #[test]
    fn svc_json_round_trip_preserves_data() {
        let grid = mk_grid(
            &["id", "name", "type", "aliases", "city"],
            vec![vec![
                CellValue::string("E1"),
                CellValue::string("Ada Lovelace"),
                CellValue::string("person"),
                CellValue::string("Ada|Countess"),
                CellValue::string("London"),
            ]],
        );
        let mut cfg = ReconGridConfig::new("local", "Local People", 1);
        cfg.id_col = Some(0);
        cfg.type_col = Some(2);
        cfg.alias_col = Some(3);
        cfg.alias_delim = Some("|".to_string());
        cfg.prop_cols = vec![4];
        cfg.auto_match = true;

        let svc = recon_service_from_grid(&cfg, &grid).unwrap();
        let encoded = svc.to_json();
        let decoded = ReconService::from_json(&encoded).unwrap();
        assert_eq!(decoded, svc);
        assert_eq!(decoded.manifest()["name"], "Local People");
    }

    // from_json rejects malformed, duplicate, and over-budget payloads
    #[test]
    fn svc_json_rejects_invalid_payloads() {
        assert!(ReconService::from_json(&json!({})).is_err());
        assert!(ReconService::from_json(&json!({
            "name": "Bad",
            "identifierSpace": "urn:id:",
            "schemaSpace": "urn:schema:",
            "autoMatch": "yes",
            "entities": []
        }))
        .is_err());
        assert!(ReconService::from_json(&json!({
            "name": "a".repeat(MAX_RECON_QUERY_BYTES + 1),
            "identifierSpace": "urn:id:",
            "schemaSpace": "urn:schema:",
            "entities": []
        }))
        .is_err());
        assert!(ReconService::from_json(&json!({
            "name": "BadAlias",
            "identifierSpace": "urn:id:",
            "schemaSpace": "urn:schema:",
            "entities": [{
                "id": "1",
                "name": "Ok",
                "aliases": ["a".repeat(MAX_ENTITY_NAME_BYTES + 1)]
            }]
        }))
        .is_err());
        assert!(ReconService::from_json(&json!({
            "name": "Dup",
            "identifierSpace": "urn:id:",
            "schemaSpace": "urn:schema:",
            "entities": [
                {"id": "1", "name": "A"},
                {"id": "1", "name": "B"}
            ]
        }))
        .is_err());
    }

    // entity json and grid builder enforce alias type and property caps
    #[test]
    fn entity_and_grid_enforce_coll_caps() {
        let too_many_aliases: Vec<String> =
            (0..=MAX_ENTITY_ALIASES).map(|i| format!("a{i}")).collect();
        assert!(matches!(
            ReconEntity::from_json(&json!({
                "id": "1",
                "name": "A",
                "aliases": too_many_aliases
            })),
            Err(ReconServerError::LimitExceeded(_))
        ));

        let too_many_types: Vec<String> =
            (0..=MAX_ENTITY_TYPES).map(|i| format!("t{i}")).collect();
        assert!(matches!(
            ReconEntity::from_json(&json!({
                "id": "1",
                "name": "A",
                "type": too_many_types
            })),
            Err(ReconServerError::LimitExceeded(_))
        ));

        let mut nested = json!("t0");
        for _ in 0..=MAX_TYPE_NESTING_DEPTH {
            nested = json!([nested]);
        }
        assert!(matches!(
            ReconEntity::from_json(&json!({ "id": "1", "name": "A", "type": nested })),
            Err(ReconServerError::LimitExceeded(_))
        ));

        let mut too_many_keys = serde_json::Map::new();
        for i in 0..=MAX_ENTITY_PROPERTY_KEYS {
            too_many_keys.insert(format!("p{i}"), json!(["v"]));
        }
        assert!(matches!(
            ReconEntity::from_json(&json!({ "id": "1", "name": "A", "properties": too_many_keys })),
            Err(ReconServerError::LimitExceeded(_))
        ));

        let too_many_vals: Vec<String> =
            (0..=MAX_PROPERTY_VALUES).map(|i| format!("v{i}")).collect();
        assert!(matches!(
            ReconEntity::from_json(&json!({
                "id": "1",
                "name": "A",
                "properties": { "p": too_many_vals }
            })),
            Err(ReconServerError::LimitExceeded(_))
        ));

        assert!(matches!(
            ReconEntity::from_json(&json!({
                "id": "1",
                "name": "A",
                "properties": { "p": ["x".repeat(MAX_PROPERTY_VALUE_BYTES + 1)] }
            })),
            Err(ReconServerError::InvalidInput(_))
        ));

        // Grid path: too many aliases and oversized property value.
        let alias_str = (0..=MAX_ENTITY_ALIASES)
            .map(|i| format!("a{i}"))
            .collect::<Vec<_>>()
            .join("|");
        let grid = mk_grid(
            &["name", "aliases", "prop"],
            vec![vec![
                CellValue::string("Ada"),
                CellValue::string(alias_str),
                CellValue::string("ok"),
            ]],
        );
        let mut cfg = ReconGridConfig::new("s", "S", 0);
        cfg.alias_col = Some(1);
        cfg.alias_delim = Some("|".to_string());
        assert!(matches!(
            recon_service_from_grid(&cfg, &grid),
            Err(ReconServerError::LimitExceeded(_))
        ));

        let big_prop_grid = mk_grid(
            &["name", "prop"],
            vec![vec![
                CellValue::string("Ada"),
                CellValue::string("x".repeat(MAX_PROPERTY_VALUE_BYTES + 1)),
            ]],
        );
        let mut cfg2 = ReconGridConfig::new("s2", "S2", 0);
        cfg2.prop_cols = vec![1];
        assert!(matches!(
            recon_service_from_grid(&cfg2, &big_prop_grid),
            Err(ReconServerError::InvalidInput(_))
        ));
    }
}
