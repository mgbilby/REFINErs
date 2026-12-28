use crate::recon_client::ServiceType;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const MAX_RECON_SERVICES: usize = 128;
pub const MAX_RECON_ENTITIES_PER_SERVICE: usize = 100_000;
pub const MAX_RECON_QUERIES_PER_BATCH: usize = 1_000;
pub const MAX_RECON_QUERY_BYTES: usize = 4_096;
pub const MAX_RECON_SUGGESTIONS: usize = 100;
pub const MAX_RECON_EXTENSION_IDS: usize = 1_000;
pub const MAX_RECON_EXTENSION_PROPERTIES: usize = 100;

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
        if id.len() > 1_024 || name.len() > 4_096 {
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
            Some(serde_json::Value::Array(values)) => values
                .iter()
                .map(|value| {
                    value.as_str().map(str::to_string).ok_or_else(|| {
                        ReconServerError::InvalidInput("entity alias is not a string".to_string())
                    })
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => {
                return Err(ReconServerError::InvalidInput(
                    "entity aliases are not an array".to_string(),
                ))
            }
        };
        let properties = match object.get("properties") {
            None | Some(serde_json::Value::Null) => BTreeMap::new(),
            Some(serde_json::Value::Object(values)) => {
                let mut properties = BTreeMap::new();
                for (key, value) in values {
                    let entries = value.as_array().ok_or_else(|| {
                        ReconServerError::InvalidInput(format!(
                            "entity property {key:?} is not an array"
                        ))
                    })?;
                    let entries = entries
                        .iter()
                        .map(|entry| {
                            entry.as_str().map(str::to_string).ok_or_else(|| {
                                ReconServerError::InvalidInput(format!(
                                    "entity property {key:?} contains a non-string value"
                                ))
                            })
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
        if id.is_empty() || id.len() > 256 {
            return Err(ReconServerError::InvalidInput(
                "service id must contain 1..=256 bytes".to_string(),
            ));
        }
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
    match value {
        serde_json::Value::String(id) => Ok(vec![ServiceType {
            id: id.clone(),
            name: id.clone(),
        }]),
        serde_json::Value::Object(object) => {
            let id = required_string(object, "id", "type")?;
            let name = object
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&id)
                .to_string();
            Ok(vec![ServiceType { id, name }])
        }
        serde_json::Value::Array(values) => {
            let mut types = Vec::new();
            for value in values {
                types.extend(parse_types(value)?);
            }
            Ok(types)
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

fn entity_candidate(entity: &ReconEntity, score: f64) -> serde_json::Value {
    serde_json::json!({
        "id": entity.id,
        "name": entity.name,
        "type": entity.types.iter().map(|service_type| serde_json::json!({
            "id": service_type.id,
            "name": service_type.name,
        })).collect::<Vec<_>>(),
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

    #[test]
    fn manifest_and_reconcile_follow_the_wire_shape() {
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

    #[test]
    fn property_conditions_and_type_strictness_narrow_results() {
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

    #[test]
    fn suggest_and_extend_use_registered_entities() {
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

    #[test]
    fn auto_match_is_not_decided_after_candidate_truncation() {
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
}
