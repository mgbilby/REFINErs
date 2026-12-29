use serde_json::{json, Map, Value};

use crate::cell::Cell;
use crate::grid::Grid;
use crate::recon::{Recon, ReconCandidate, ReconError};
use crate::recon_client::{
    managed_request_headers, parse_candidate, validate_endpoint, validate_headers, PreviewMetadata,
    QueryOptions, ReconTransport, ServiceManifest, ServiceType, SuggestEndpoints,
    MAX_RECON_CANDIDATES_PER_QUERY,
};
use crate::recon_server::MAX_RECON_QUERIES_PER_BATCH;
use crate::value::CellValue;

pub const RECON_V1_VERSION: &str = "1.0-draft";
pub const RECON_V1_ACCEPT: &str = "application/reconciliation.v1+json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReconVersionChoice {
    #[default]
    Auto,
    V02,
    V1Draft,
}

impl ReconVersionChoice {
    pub fn parse(input: &str) -> Result<Self, ReconError> {
        match input.trim() {
            "auto" => Ok(Self::Auto),
            "0.2" => Ok(Self::V02),
            "1.0-draft" => Ok(Self::V1Draft),
            other => Err(invalid(format!(
                "unknown reconciliation version choice {other:?}"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::V02 => "0.2",
            Self::V1Draft => "1.0-draft",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReconServiceManifest {
    V02(ServiceManifest),
    V1(ReconV1Manifest),
}

impl ReconServiceManifest {
    pub fn name(&self) -> &str {
        match self {
            Self::V02(manifest) => &manifest.name,
            Self::V1(manifest) => &manifest.name,
        }
    }

    pub fn endpoint(&self) -> &str {
        match self {
            Self::V02(manifest) => &manifest.endpoint,
            Self::V1(manifest) => &manifest.endpoint,
        }
    }

    pub fn version_label(&self) -> &'static str {
        match self {
            Self::V02(_) => "0.2",
            Self::V1(_) => RECON_V1_VERSION,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconAuthentication {
    pub scheme_type: String,
    pub name: Option<String>,
    pub location: Option<String>,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReconV1Manifest {
    pub endpoint: String,
    pub name: String,
    pub versions: Vec<String>,
    pub default_types: Vec<ServiceType>,
    pub view_url: String,
    pub preview: Option<PreviewMetadata>,
    pub suggest: SuggestEndpoints,
    pub extend_url: Option<String>,
    pub extend_propose_properties_url: Option<String>,
    pub batch_size: Option<usize>,
    pub authentication: Option<ReconAuthentication>,
}

impl ReconV1Manifest {
    pub fn from_json(value: &Value, endpoint: &str) -> Result<Self, ReconError> {
        validate_endpoint(endpoint)?;
        let obj = value.as_object().ok_or(ReconError::NotAnObject)?;
        let name = required_string(obj, "name")?.to_string();
        let versions = required_string_array(obj, "versions")?;
        if !versions.iter().any(|version| version == RECON_V1_VERSION) {
            return Err(invalid(format!(
                "manifest versions do not include {RECON_V1_VERSION}"
            )));
        }
        let view_url = obj
            .get("view")
            .and_then(Value::as_object)
            .ok_or_else(|| invalid("manifest: missing or invalid view"))?
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("manifest: missing or invalid view.url"))?
            .to_string();
        let default_types = match obj.get("defaultTypes") {
            None => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(parse_service_type)
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => return Err(invalid("manifest: defaultTypes is not an array")),
        };
        let preview = match obj.get("preview") {
            None => None,
            Some(Value::Object(preview)) => Some(PreviewMetadata {
                url: endpoint_route(endpoint, "preview")?,
                width: Some(required_u64(preview, "width")?),
                height: Some(required_u64(preview, "height")?),
            }),
            Some(_) => return Err(invalid("manifest: preview is not an object")),
        };
        let suggest_obj = optional_object(obj, "suggest")?;
        let suggest = SuggestEndpoints {
            entity: optional_bool(suggest_obj, "entity")?
                .then(|| endpoint_route(endpoint, "suggest/entity"))
                .transpose()?,
            property: optional_bool(suggest_obj, "property")?
                .then(|| endpoint_route(endpoint, "suggest/property"))
                .transpose()?,
            type_: optional_bool(suggest_obj, "type")?
                .then(|| endpoint_route(endpoint, "suggest/type"))
                .transpose()?,
        };
        let extend_obj = optional_object(obj, "extend")?;
        let extend_enabled = optional_bool(extend_obj, "proposeProperties")?;
        let extend_url = if extend_obj.is_some() {
            Some(endpoint_route(endpoint, "extend")?)
        } else {
            None
        };
        let extend_propose_properties_url = if extend_enabled {
            Some(endpoint_route(endpoint, "extend/propose")?)
        } else {
            None
        };
        let batch_size = obj
            .get("batchSize")
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|number| usize::try_from(number).ok())
                    .ok_or_else(|| invalid("manifest: batchSize is not a positive integer"))
            })
            .transpose()?;
        let authentication = obj
            .get("authentication")
            .map(|value| -> Result<ReconAuthentication, ReconError> {
                let authentication = value
                    .as_object()
                    .ok_or_else(|| invalid("manifest: authentication is not an object"))?;
                Ok(ReconAuthentication {
                    scheme_type: required_string(authentication, "type")?.to_string(),
                    name: optional_string(authentication, "name")?.map(str::to_string),
                    location: optional_string(authentication, "in")?.map(str::to_string),
                    description: optional_string(authentication, "description")?
                        .map(str::to_string),
                })
            })
            .transpose()?;
        let manifest = Self {
            endpoint: endpoint.to_string(),
            name,
            versions,
            default_types,
            view_url,
            preview,
            suggest,
            extend_url,
            extend_propose_properties_url,
            batch_size,
            authentication,
        };
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), ReconError> {
        validate_endpoint(&self.endpoint)?;
        if self.name.trim().is_empty() {
            return Err(invalid("manifest: name is empty"));
        }
        if !self
            .versions
            .iter()
            .any(|version| version == RECON_V1_VERSION)
        {
            return Err(invalid(format!(
                "manifest versions do not include {RECON_V1_VERSION}"
            )));
        }
        if !self.view_url.contains("{id}") {
            return Err(invalid("manifest: view.url must contain {id}"));
        }
        if self.default_types.iter().any(|kind| kind.id.is_empty()) {
            return Err(invalid("manifest: default type with an empty id"));
        }
        if self.batch_size == Some(0) {
            return Err(invalid("manifest: batchSize is 0"));
        }
        Ok(())
    }

    pub fn match_url(&self) -> Result<String, ReconError> {
        endpoint_route(&self.endpoint, "match")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReconV1QueryBatch {
    pub payload: Value,
    pub rows: Vec<usize>,
}

pub async fn fetch_service_manifest(
    transport: &dyn ReconTransport,
    endpoint: &str,
    headers: &[(String, String)],
    choice: ReconVersionChoice,
) -> Result<ReconServiceManifest, ReconError> {
    match choice {
        ReconVersionChoice::V02 => {
            let value = get_manifest_json(transport, endpoint, headers, "application/json").await?;
            let manifest = ServiceManifest::from_json(&value, endpoint)?;
            manifest.validate()?;
            Ok(ReconServiceManifest::V02(manifest))
        }
        ReconVersionChoice::V1Draft => {
            let value = get_manifest_json(transport, endpoint, headers, RECON_V1_ACCEPT).await?;
            Ok(ReconServiceManifest::V1(ReconV1Manifest::from_json(
                &value, endpoint,
            )?))
        }
        ReconVersionChoice::Auto => {
            let value = get_manifest_json(transport, endpoint, headers, "application/json").await?;
            if let Ok(manifest) = ServiceManifest::from_json(&value, endpoint) {
                if manifest.validate().is_ok() {
                    return Ok(ReconServiceManifest::V02(manifest));
                }
            }
            if declares_v1(&value) {
                if looks_like_v1(&value) {
                    return Ok(ReconServiceManifest::V1(ReconV1Manifest::from_json(
                        &value, endpoint,
                    )?));
                }
                let negotiated =
                    get_manifest_json(transport, endpoint, headers, RECON_V1_ACCEPT).await?;
                return Ok(ReconServiceManifest::V1(ReconV1Manifest::from_json(
                    &negotiated,
                    endpoint,
                )?));
            }
            let manifest = ServiceManifest::from_json(&value, endpoint)?;
            manifest.validate()?;
            Ok(ReconServiceManifest::V02(manifest))
        }
    }
}

pub fn build_query_batch(
    grid: &Grid,
    col: usize,
    options: &QueryOptions,
) -> Result<ReconV1QueryBatch, ReconError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(crate::error::RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        }
        .into());
    }
    for (_, property_col) in &options.properties {
        if *property_col >= width {
            return Err(crate::error::RefineError::ColumnIndexOutOfBounds {
                index: *property_col,
                len: width,
            }
            .into());
        }
    }
    if options.type_strict.is_some() {
        return Err(invalid(
            "type_strict has no reconciliation 1.0-draft equivalent",
        ));
    }

    let mut queries = Vec::new();
    let mut rows = Vec::new();
    for (row_index, row) in grid.rows().iter().enumerate() {
        let cell = row.get(col).expect("row width invariant");
        if cell.is_blank() {
            continue;
        }
        let mut conditions = vec![json!({
            "matchType": "name",
            "propertyValue": cell.value().to_string(),
        })];
        for (property_id, property_col) in &options.properties {
            let property_cell = row.get(*property_col).expect("row width invariant");
            if property_cell.is_blank() {
                continue;
            }
            conditions.push(json!({
                "matchType": "property",
                "propertyId": property_id,
                "propertyValue": condition_value(property_cell),
            }));
        }
        let mut query = Map::new();
        query.insert("conditions".to_string(), Value::Array(conditions));
        if let Some(type_id) = &options.type_id {
            query.insert("type".to_string(), Value::String(type_id.clone()));
        }
        if let Some(limit) = options.limit {
            query.insert(
                "limit".to_string(),
                Value::Number(serde_json::Number::from(limit as u64)),
            );
        }
        queries.push(Value::Object(query));
        rows.push(row_index);
    }
    Ok(ReconV1QueryBatch {
        payload: json!({ "queries": queries }),
        rows,
    })
}

pub fn parse_response_batch(value: &Value, service: &str) -> Result<Vec<Recon>, ReconError> {
    let obj = value.as_object().ok_or(ReconError::NotAnObject)?;
    let results = obj
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("result batch: missing or invalid results array"))?;
    let mut output = Vec::with_capacity(results.len());
    for (index, result) in results.iter().enumerate() {
        let candidates = result
            .get("candidates")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid(format!("result {index}: missing or invalid candidates")))?;
        if candidates.len() > MAX_RECON_CANDIDATES_PER_QUERY {
            return Err(invalid(format!(
                "result {index}: {} candidates exceeds the per-query cap of {MAX_RECON_CANDIDATES_PER_QUERY}",
                candidates.len()
            )));
        }
        let mut parsed = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            parsed.push(parse_v1_candidate(candidate)?);
        }
        output.push(Recon {
            candidates: parsed,
            service: service.to_string(),
            ..Recon::default()
        });
    }
    Ok(output)
}

pub async fn reconcile_column(
    transport: &dyn ReconTransport,
    manifest: &ReconV1Manifest,
    grid: &Grid,
    col: usize,
    options: &QueryOptions,
    headers: &[(String, String)],
) -> Result<Vec<(usize, Recon)>, ReconError> {
    manifest.validate()?;
    let batch = build_query_batch(grid, col, options)?;
    let queries = batch
        .payload
        .get("queries")
        .and_then(Value::as_array)
        .expect("builder produces queries");
    let batch_size = manifest
        .batch_size
        .unwrap_or(MAX_RECON_QUERIES_PER_BATCH)
        .min(MAX_RECON_QUERIES_PER_BATCH);
    let match_url = manifest.match_url()?;
    let request_headers = v1_post_headers(headers)?;
    let mut output = Vec::with_capacity(batch.rows.len());

    for start in (0..queries.len()).step_by(batch_size) {
        let end = (start + batch_size).min(queries.len());
        let payload = json!({ "queries": queries[start..end].to_vec() });
        let body = payload.to_string();
        let response = transport
            .request("POST", &match_url, &request_headers, Some(&body))
            .await
            .map_err(|error| transport_context(error, &match_url))?;
        let value: Value = serde_json::from_str(&response).map_err(|error| {
            ReconError::InvalidJson(format!(
                "reconcile response from {match_url} is not valid JSON: {error}"
            ))
        })?;
        let parsed = parse_response_batch(&value, &manifest.name)?;
        if parsed.len() != end - start {
            return Err(invalid(format!(
                "reconcile response from {match_url} has {} results for {} queries",
                parsed.len(),
                end - start
            )));
        }
        for (offset, recon) in parsed.into_iter().enumerate() {
            output.push((batch.rows[start + offset], recon));
        }
    }
    Ok(output)
}

async fn get_manifest_json(
    transport: &dyn ReconTransport,
    endpoint: &str,
    headers: &[(String, String)],
    accept: &str,
) -> Result<Value, ReconError> {
    validate_endpoint(endpoint)?;
    let request_headers = managed_accept_headers(headers, accept)?;
    let body = transport
        .request("GET", endpoint, &request_headers, None)
        .await
        .map_err(|error| transport_context(error, endpoint))?;
    serde_json::from_str(&body).map_err(|error| {
        ReconError::InvalidJson(format!(
            "service manifest from {endpoint} is not valid JSON: {error}"
        ))
    })
}

fn managed_accept_headers(
    headers: &[(String, String)],
    accept: &str,
) -> Result<Vec<(String, String)>, ReconError> {
    validate_headers(headers)?;
    if headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("accept"))
    {
        return Err(invalid(
            "headers: Accept is managed by reconciliation version selection",
        ));
    }
    let mut managed = headers.to_vec();
    managed.push(("Accept".to_string(), accept.to_string()));
    validate_headers(&managed)?;
    Ok(managed)
}

fn v1_post_headers(headers: &[(String, String)]) -> Result<Vec<(String, String)>, ReconError> {
    let accept = managed_accept_headers(headers, RECON_V1_ACCEPT)?;
    managed_request_headers(&accept, "application/json")
}

fn parse_v1_candidate(value: &Value) -> Result<ReconCandidate, ReconError> {
    let obj = value.as_object().ok_or(ReconError::NotAnObject)?;
    if !obj.get("id").is_some_and(Value::is_string) {
        return Err(invalid("candidate: id must be a string"));
    }
    if obj.get("score").is_some_and(|score| !score.is_number()) {
        return Err(invalid("candidate: score must be a number"));
    }
    if obj
        .get("match")
        .is_some_and(|matched| !matched.is_boolean())
    {
        return Err(invalid("candidate: match must be a boolean"));
    }
    parse_candidate(value)
}

fn condition_value(cell: &Cell) -> Value {
    if let Some(recon) = cell.recon() {
        if recon.judgment == crate::recon::ReconJudgment::Matched {
            if let Some(matched) = &recon.matched {
                return json!({ "id": matched.id, "name": matched.name });
            }
        }
    }
    match cell.value() {
        CellValue::Null => Value::Null,
        CellValue::String(value) => Value::String(value.clone()),
        CellValue::Number(value) if value.is_finite() => json!(value),
        CellValue::Boolean(value) => Value::Bool(*value),
        CellValue::Date(value) | CellValue::Error(value) => Value::String(value.clone()),
        CellValue::Number(value) => Value::String(value.to_string()),
    }
}

fn endpoint_route(endpoint: &str, route: &str) -> Result<String, ReconError> {
    validate_endpoint(endpoint)?;
    let mut url = url::Url::parse(endpoint)
        .map_err(|error| invalid(format!("manifest endpoint is invalid: {error}")))?;
    url.path_segments_mut()
        .map_err(|_| invalid("manifest endpoint cannot contain route segments"))?
        .pop_if_empty()
        .extend(route.split('/'));
    Ok(url.to_string())
}

fn declares_v1(value: &Value) -> bool {
    value
        .get("versions")
        .and_then(Value::as_array)
        .is_some_and(|versions| {
            versions
                .iter()
                .any(|version| version.as_str() == Some(RECON_V1_VERSION))
        })
}

fn looks_like_v1(value: &Value) -> bool {
    value.get("view").is_some()
        && (value.get("identifierSpace").is_none() || value.get("schemaSpace").is_none())
}

fn parse_service_type(value: &Value) -> Result<ServiceType, ReconError> {
    match value {
        Value::String(id) => Ok(ServiceType {
            id: id.clone(),
            name: id.clone(),
        }),
        Value::Object(obj) => {
            let id = required_string(obj, "id")?.to_string();
            let name = optional_string(obj, "name")?.unwrap_or(&id).to_string();
            Ok(ServiceType { id, name })
        }
        _ => Err(invalid("manifest: default type is not a string or object")),
    }
}

fn required_string<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, ReconError> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("manifest: missing or invalid {key}")))
}

fn optional_string<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, ReconError> {
    match obj.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(invalid(format!("manifest: {key} is not a string"))),
    }
}

fn required_string_array(obj: &Map<String, Value>, key: &str) -> Result<Vec<String>, ReconError> {
    obj.get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| invalid(format!("manifest: missing or invalid {key}")))?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| invalid(format!("manifest: {key} contains a non-string")))
        })
        .collect()
}

fn required_u64(obj: &Map<String, Value>, key: &str) -> Result<u64, ReconError> {
    obj.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid(format!("manifest: missing or invalid {key}")))
}

fn optional_object<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a Map<String, Value>>, ReconError> {
    match obj.get(key) {
        None => Ok(None),
        Some(Value::Object(value)) => Ok(Some(value)),
        Some(_) => Err(invalid(format!("manifest: {key} is not an object"))),
    }
}

fn optional_bool(obj: Option<&Map<String, Value>>, key: &str) -> Result<bool, ReconError> {
    match obj.and_then(|obj| obj.get(key)) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(invalid(format!("manifest: {key} is not a boolean"))),
    }
}

fn transport_context(error: ReconError, endpoint: &str) -> ReconError {
    match error {
        ReconError::Transport(message) => {
            ReconError::Transport(format!("request to {endpoint}: {message}"))
        }
        other => other,
    }
}

fn invalid(message: impl Into<String>) -> ReconError {
    ReconError::InvalidField(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;
    use std::cell::RefCell;
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut future = std::pin::pin!(future);
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("mock future pended"),
        }
    }

    fn grid(values: &[&str]) -> Grid {
        Grid::with_rows(
            ColumnModel::new(vec!["name".to_string()]).unwrap(),
            values
                .iter()
                .map(|value| Row::from_values(vec![CellValue::string(*value)]))
                .collect(),
        )
        .unwrap()
    }

    // parses spec manifest and authentication examples
    #[test]
    fn parse_spec_manifest_authentication() {
        let minimal = json!({
            "versions": ["1.0-draft"],
            "name": "VIAF",
            "view": { "url": "https://viaf.org/viaf/{id}" }
        });
        let manifest = ReconV1Manifest::from_json(&minimal, "https://viaf.org/reconcile").unwrap();
        assert_eq!(manifest.name, "VIAF");
        assert_eq!(
            manifest.match_url().unwrap(),
            "https://viaf.org/reconcile/match"
        );
        assert_eq!(manifest.view_url, "https://viaf.org/viaf/{id}");

        let authentication = json!({
            "versions": ["1.0-draft"],
            "view": { "url": "http://vivo.med.cornell.edu/individual?uri={id}" },
            "name": "VIVO Reconciliation Service",
            "authentication": {
                "type": "apiKey",
                "description": "Vivo API key",
                "in": "header",
                "name": "apikey"
            }
        });
        let manifest =
            ReconV1Manifest::from_json(&authentication, "https://example.com/api").unwrap();
        let auth = manifest.authentication.unwrap();
        assert_eq!(auth.scheme_type, "apiKey");
        assert_eq!(auth.name.as_deref(), Some("apikey"));
        assert_eq!(auth.location.as_deref(), Some("header"));
    }

    #[test]
    fn rejects_v02_and_invalid_v1_manifests() {
        let v02 = json!({
            "name": "VIAF",
            "identifierSpace": "https://viaf.org",
            "schemaSpace": "https://schema.org"
        });
        assert!(ReconV1Manifest::from_json(&v02, "https://example.com").is_err());
        let missing_view = json!({ "versions": ["1.0-draft"], "name": "Bad" });
        assert!(ReconV1Manifest::from_json(&missing_view, "https://example.com").is_err());
        let bad_view = json!({
            "versions": ["1.0-draft"],
            "name": "Bad",
            "view": { "url": "https://example.com/entity" }
        });
        assert!(ReconV1Manifest::from_json(&bad_view, "https://example.com").is_err());
    }

    #[test]
    fn builds_the_spec_minimal_query_batch() {
        let batch = build_query_batch(
            &grid(&["Hans-Eberhard Urbaniak", "Ernst Schwanhold"]),
            0,
            &QueryOptions::default(),
        )
        .unwrap();
        assert_eq!(batch.rows, vec![0, 1]);
        assert_eq!(
            batch.payload,
            json!({
                "queries": [
                    { "conditions": [{ "matchType": "name", "propertyValue": "Hans-Eberhard Urbaniak" }] },
                    { "conditions": [{ "matchType": "name", "propertyValue": "Ernst Schwanhold" }] }
                ]
            })
        );
    }

    // parses spec minimal and full result batches
    #[test]
    fn parse_spec_minimal_full_result_batches() {
        let minimal = json!({
            "results": [
                { "candidates": [{ "id": "120333937", "name": "Urbaniak, Regina" }] },
                { "candidates": [{ "id": "123064325", "name": "Schwanhold, Ernst" }] }
            ]
        });
        let parsed = parse_response_batch(&minimal, "VIAF").unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].candidates[0].score, 0.0);
        assert_eq!(parsed[0].service, "VIAF");

        let full = json!({
            "results": [{
                "candidates": [{
                    "id": "1117582299",
                    "name": "Urbaniak, Hans-Eberhard",
                    "score": 85.71888,
                    "match": true,
                    "features": [{ "id": "deprecated", "name": "Deprecated", "value": false }],
                    "type": [{ "id": "DifferentiatedPerson", "name": "Person" }]
                }]
            }]
        });
        let parsed = parse_response_batch(&full, "VIAF").unwrap();
        assert_eq!(parsed[0].candidates[0].score, 85.71888);
        assert_eq!(parsed[0].candidates[0].types, vec!["DifferentiatedPerson"]);
        assert_eq!(parsed[0].judgment, crate::recon::ReconJudgment::None);
    }

    // rejects malformed result shapes and candidate fields
    #[test]
    fn rej_malformed_result_shapes_candidate() {
        for value in [
            json!([]),
            json!({}),
            json!({ "results": [{}] }),
            json!({ "results": [{ "candidates": [{ "id": 4, "name": "Bad" }] }] }),
            json!({ "results": [{ "candidates": [{ "id": "4", "name": "Bad", "match": "yes" }] }] }),
            json!({ "results": [{ "candidates": [{ "id": "4", "name": "Bad", "score": null }] }] }),
        ] {
            assert!(
                parse_response_batch(&value, "S").is_err(),
                "accepted {value}"
            );
        }
    }

    // automatic detection accepts v02 and v1 manifests
    #[test]
    fn automatic_detection_accepts_v02_v1() {
        let v02 = MockTransport {
            manifest: json!({
                "name": "VIAF",
                "identifierSpace": "https://viaf.org",
                "schemaSpace": "https://schema.org",
                "versions": ["0.2"]
            })
            .to_string(),
            response: String::new(),
            requests: RefCell::new(Vec::new()),
        };
        let connected = block_on(fetch_service_manifest(
            &v02,
            "https://example.com/api",
            &[],
            ReconVersionChoice::Auto,
        ))
        .unwrap();
        assert!(matches!(connected, ReconServiceManifest::V02(_)));

        let v1 = MockTransport {
            manifest: json!({
                "versions": ["1.0-draft"],
                "name": "VIAF",
                "view": { "url": "https://viaf.org/viaf/{id}" }
            })
            .to_string(),
            response: String::new(),
            requests: RefCell::new(Vec::new()),
        };
        let connected = block_on(fetch_service_manifest(
            &v1,
            "https://example.com/api",
            &[],
            ReconVersionChoice::Auto,
        ))
        .unwrap();
        assert!(matches!(connected, ReconServiceManifest::V1(_)));
    }

    type RecordedRequest = (String, String, Vec<(String, String)>, Option<String>);

    struct MockTransport {
        manifest: String,
        response: String,
        requests: RefCell<Vec<RecordedRequest>>,
    }

    impl ReconTransport for MockTransport {
        fn get<'a>(&'a self, _url: &'a str) -> crate::BoxFuture<'a, Result<String, ReconError>> {
            Box::pin(std::future::ready(Err(ReconError::Transport(
                "generic GET should not be used".to_string(),
            ))))
        }

        fn post_form<'a>(
            &'a self,
            _url: &'a str,
            _body: &'a str,
        ) -> crate::BoxFuture<'a, Result<String, ReconError>> {
            Box::pin(std::future::ready(Err(ReconError::Transport(
                "form POST should not be used".to_string(),
            ))))
        }

        fn request<'a>(
            &'a self,
            method: &'a str,
            url: &'a str,
            headers: &'a [(String, String)],
            body: Option<&'a str>,
        ) -> crate::BoxFuture<'a, Result<String, ReconError>> {
            self.requests.borrow_mut().push((
                method.to_string(),
                url.to_string(),
                headers.to_vec(),
                body.map(str::to_string),
            ));
            let response = if method == "GET" {
                self.manifest.clone()
            } else {
                self.response.clone()
            };
            Box::pin(std::future::ready(Ok(response)))
        }
    }

    // negotiates and reconciles with json and custom headers
    #[test]
    fn negotiates_reconciles_json_custom_hdrs() {
        let mock = MockTransport {
            manifest: json!({
                "versions": ["1.0-draft"],
                "name": "VIAF",
                "view": { "url": "https://viaf.org/viaf/{id}" },
                "batchSize": 1
            })
            .to_string(),
            response: json!({
                "results": [{ "candidates": [{ "id": "120333937", "name": "Urbaniak, Regina" }] }]
            })
            .to_string(),
            requests: RefCell::new(Vec::new()),
        };
        let headers = vec![("Authorization".to_string(), "Bearer secret".to_string())];
        let connected = block_on(fetch_service_manifest(
            &mock,
            "https://example.com/api",
            &headers,
            ReconVersionChoice::V1Draft,
        ))
        .unwrap();
        let ReconServiceManifest::V1(manifest) = connected else {
            panic!("expected v1 manifest");
        };
        let results = block_on(reconcile_column(
            &mock,
            &manifest,
            &grid(&["Hans-Eberhard Urbaniak", "Ernst Schwanhold"]),
            0,
            &QueryOptions::default(),
            &headers,
        ))
        .unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].0, 0);
        assert_eq!(results[1].0, 1);

        let requests = mock.requests.borrow();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].0, "GET");
        assert!(requests[0]
            .2
            .contains(&("Accept".to_string(), RECON_V1_ACCEPT.to_string())));
        assert_eq!(requests[1].1, "https://example.com/api/match");
        assert_eq!(requests[2].1, "https://example.com/api/match");
        for request in requests.iter().skip(1) {
            assert!(request
                .2
                .contains(&("Content-Type".to_string(), "application/json".to_string())));
            assert!(request
                .2
                .contains(&("Authorization".to_string(), "Bearer secret".to_string())));
            let body: Value = serde_json::from_str(request.3.as_deref().unwrap()).unwrap();
            assert_eq!(body["queries"].as_array().unwrap().len(), 1);
        }
    }

    // rejects response count mismatch and managed header overrides
    #[test]
    fn rej_resp_cnt_mismatch_managed_hdr_ovr() {
        let mock = MockTransport {
            manifest: String::new(),
            response: json!({ "results": [] }).to_string(),
            requests: RefCell::new(Vec::new()),
        };
        let manifest = ReconV1Manifest::from_json(
            &json!({
                "versions": ["1.0-draft"],
                "name": "VIAF",
                "view": { "url": "https://viaf.org/viaf/{id}" }
            }),
            "https://example.com/api",
        )
        .unwrap();
        assert!(block_on(reconcile_column(
            &mock,
            &manifest,
            &grid(&["Name"]),
            0,
            &QueryOptions::default(),
            &[],
        ))
        .is_err());
        assert!(block_on(fetch_service_manifest(
            &mock,
            "https://example.com/api",
            &[("Accept".to_string(), "application/json".to_string())],
            ReconVersionChoice::Auto,
        ))
        .is_err());
    }
}
