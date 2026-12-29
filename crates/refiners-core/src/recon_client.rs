//! Reconciliation API client logic.
//!
//! Implements the pure, host-testable logic of a W3C Reconciliation
//! API v0.2 client — service manifest parsing, reconcile query
//! construction, response parsing — plus the minimal async transport
//! trait a host wires up. The HTTP transport itself stays OUT of
//! refiners-core: [`ReconTransport`] is implemented by refiners-web (wasm
//! `fetch`) or a native host later.
//!
//! Spec: W3C Entity Reconciliation Community Group, *Reconciliation
//! Service API Specification 0.2* (CG-FINAL-specs-0.2-20230410),
//! <https://www.w3.org/community/reports/reconciliation/CG-FINAL-specs-0.2-20230410/>.
//! Section references below are to that document.
//!
//! # Track B constraint (browser clients)
//!
//! refiners-web runs in the browser, so it can only reach services that
//! enable CORS — which spec §3.3 makes mandatory for v0.2 services,
//! but many older v0.1 services do not implement. Only CORS-enabled
//! services are usable from the wasm UI; the default test service is
//! Wikidata's <https://wikidata.reconci.link/en/api> (the service
//! OpenRefine bundles as its default). Native hosts (devserver) are
//! not CORS-bound.
//!
//! # Transport wiring points
//!
//! - **refiners-web**: implement [`ReconTransport`] for a struct holding
//!   a `web_sys::Window`, using `window.fetch` with
//!   `wasm_bindgen_futures::JsFuture` (GET for the manifest, POST with
//!   `Content-Type: application/x-www-form-urlencoded` for queries),
//!   and drive the async client functions with `spawn_local`. Map
//!   fetch rejections and non-2xx statuses to
//!   [`ReconError::Transport`].
//! - **devserver / native**: a `reqwest`-based implementation later
//!   (not a refiners-core dependency).
//! - **lib.rs**: `pub mod recon_client;` plus re-exports (main
//!   session wires; see the crate root).
//!
//! # Wire formats (spec §3.1, §4.1–4.3, §7)
//!
//! - Manifest: GET the endpoint root; JSON object with `name`,
//!   `identifierSpace`, `schemaSpace` (required), `versions`,
//!   `defaultTypes`, `view.url`, `preview`, `suggest`, `extend`,
//!   `batchSize` (optional).
//! - Reconcile: POST the endpoint with an
//!   `application/x-www-form-urlencoded` body whose `queries` form
//!   field holds the URL-encoded JSON query batch (§4.3); the response
//!   is the JSON result batch (§4.2).
//! - Data extension (§7): POST the endpoint with an `extend` form
//!   field holding the URL-encoded JSON extend query; implemented by
//!   [`extend_column`] with the pure helpers [`build_extend_query`]
//!   and [`parse_extend_response`].
//!
//! # Data extension
//!
//! Request (§7.3, example 24): `extend=` form field with
//! `{"ids": ["10662041X", ...], "properties": [{"id": "variantName"},
//! {"id": "wikidataId"}]}` — entity ids from the reconciled cells'
//! matched candidates plus the properties to fetch. Response (§7.4,
//! example 25): `{"meta": [{"id": ..., "name": ...}], "rows":
//! {"10662041X": {"variantName": [{"str": "..."}],
//! "professionOrOccupation": [{"id": "4037223-6", "name": "Malerin"}]}}}`
//! — literal values wrapped as `{"str": ...}`, entity values as
//! `{"id", "name"}` objects, each property holding an array of
//! values. Deviations in this implementation: property `settings`
//! are not modeled (requests send bare `{"id"}` objects); multi-value
//! properties contribute their first value only (matching
//! [`crate::data_extend::DataExtendOperation`]'s one-value-per-cell
//! model); entity values become the display name (falling back to the
//! id) rather than recon-carrying cells; ids are deduplicated in the
//! request and no `batchSize` chunking is performed (as with
//! [`reconcile_column`]). Materializing the fetched values as columns
//! is [`crate::data_extend::DataExtendOperation`]'s job; property
//! discovery via GET `{extend_propose_properties_url}?type={type_id}`
//! (§7.2) remains deferred.
//!
//! # Deferred
//!
//! Suggest and preview clients (§5, §6); authentication schemes
//! (§3.5); storing candidate `features` and acting on the service's
//! own `match` decisions (judgment stays `None` until the user
//! judges); entity-valued property conditions in queries; JSONP and
//! other v0.1 transport quirks; data extension property proposals
//! (§7.2) and property settings.
//!
//! # Robustness (#3109/#3138)
//!
//! Manifests are validated client-side ([`ServiceManifest::validate`]
//! — called by [`fetch_manifest`], [`reconcile_column`] and
//! [`extend_column`]) so unusable services fail with a clear error
//! before a request is sent; the endpoint URL check shares the
//! fetch-URL feature's fail-closed http/https rules (no control
//! characters, backslashes, empty hosts or userinfo), and
//! [`fetch_manifest`] applies it before the GET as well.
//! [`ServiceManifest::ensure_version`] reports version mismatches
//! with the declared versions listed. Transport and JSON failures
//! carry the failing operation and endpoint in their message, and
//! transport implementations can use [`ReconError::http_status`] for
//! non-success statuses. Response parsing is bounded: per-query
//! candidate counts are capped ([`MAX_RECON_CANDIDATES_PER_QUERY`])
//! and [`reconcile_column`] rejects responses with more query entries
//! than the request batch contained; response body size capping
//! remains the transport's job (see [`ReconTransport`]).

use crate::data_extend::DataExtProperty;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::recon::{Recon, ReconCandidate, ReconError, ReconJudgment};
use crate::value::CellValue;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;

/// A boxed future returned by [`ReconTransport`] methods. No `Send`
/// bound: wasm futures are typically `!Send`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// The minimal HTTP transport the reconciliation client needs.
///
/// Implemented by the host (refiners-web's `fetch`, a native HTTP
/// client); refiners-core only defines the contract. Bodies are plain
/// text; the client builds form-urlencoded bodies itself (see
/// [`form_encode`]) so encoding stays pure and testable.
///
/// Implementors SHOULD cap request and response body sizes (a
/// streamed cap, not a post-hoc check): core bounds the allocations
/// that scale with response *content* (per-query candidate counts via
/// [`MAX_RECON_CANDIDATES_PER_QUERY`], and the request/response query
/// count invariant in [`reconcile_column`]), but the parsed JSON
/// value itself is proportional to the body size.
pub trait ReconTransport {
    /// GET `url`, returning the response body as text. Used for the
    /// service manifest (spec §3.1).
    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<String, ReconError>>;

    /// POST `body` to `url` with Content-Type
    /// `application/x-www-form-urlencoded`, returning the response
    /// body as text. Used for reconcile (`queries=...`) and data
    /// extension (`extend=...`) requests (spec §4.3, §7.3).
    fn post_form<'a>(&'a self, url: &'a str, body: &'a str)
        -> BoxFuture<'a, Result<String, ReconError>>;

    fn request<'a>(
        &'a self,
        method: &'a str,
        url: &'a str,
        headers: &'a [(String, String)],
        body: Option<&'a str>,
    ) -> BoxFuture<'a, Result<String, ReconError>> {
        if method == "GET" && body.is_none() && headers.is_empty() {
            return self.get(url);
        }
        if method == "POST" && headers.len() == 1 {
            let (name, value) = &headers[0];
            match body {
                Some(body)
                    if name.eq_ignore_ascii_case("content-type")
                        && value == "application/x-www-form-urlencoded" =>
                {
                    return self.post_form(url, body);
                }
                _ => {}
            }
        }
        Box::pin(std::future::ready(Err(ReconError::Transport(format!(
            "transport does not support {method} requests with the requested headers and body"
        )))))
    }
}

/// A type as declared by a service (manifest `defaultTypes`, candidate
/// `type` entries): an identifier plus a human-readable name.
#[derive(Clone, Debug, PartialEq)]
pub struct ServiceType {
    /// The type identifier (e.g. a Wikidata QID).
    pub id: String,
    /// The human-readable name; defaults to the id when the service
    /// omits it.
    pub name: String,
}

/// Preview metadata (spec §5.1): a URL template containing `{{id}}`
/// plus the recommended iframe dimensions.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewMetadata {
    /// The preview URL template; `{{id}}` is replaced by the
    /// URI-component-encoded entity id.
    pub url: String,
    /// Recommended iframe width in pixels.
    pub width: Option<u64>,
    /// Recommended iframe height in pixels.
    pub height: Option<u64>,
}

/// The suggest endpoint URLs offered by a service (spec §6.1), as
/// full URLs (service_url + service_path concatenated).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SuggestEndpoints {
    /// Entity auto-suggestion endpoint.
    pub entity: Option<String>,
    /// Property auto-suggestion endpoint.
    pub property: Option<String>,
    /// Type auto-suggestion endpoint.
    pub type_: Option<String>,
}

/// A reconciliation service manifest (spec §3.1), parsed from the
/// JSON returned by GETing the service endpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct ServiceManifest {
    /// The service endpoint URL — where the manifest was GET'd from
    /// and where reconcile and data extension queries are POSTed.
    pub endpoint: String,
    /// The human-readable service name.
    pub name: String,
    /// The URI namespace of entity identifiers.
    pub identifier_space: String,
    /// The URI identifying the schema of returned entities.
    pub schema_space: String,
    /// The API versions the service supports; empty when the manifest
    /// declares none (spec: such services support only v0.1 — see
    /// [`ServiceManifest::supports_version`]).
    pub versions: Vec<String>,
    /// The types offered as sensible defaults for queries.
    pub default_types: Vec<ServiceType>,
    /// The entity view URL template (`view.url`), if offered.
    pub view_url: Option<String>,
    /// Preview metadata, if the service offers previews.
    pub preview: Option<PreviewMetadata>,
    /// The suggest endpoint URLs, if offered.
    pub suggest: SuggestEndpoints,
    /// The data extension property proposal URL
    /// (`extend.propose_properties`), if offered.
    pub extend_propose_properties_url: Option<String>,
    /// The maximum batch size the service accepts (§3.1 `batchSize`).
    pub batch_size: Option<usize>,
}

impl ServiceManifest {
    /// Parses a manifest from its JSON shape. `endpoint` is the URL
    /// the manifest was retrieved from; it becomes the POST target
    /// for reconcile and data extension queries. Required fields
    /// (`name`, `identifierSpace`, `schemaSpace`) must be strings;
    /// optional fields that are malformed are treated as absent.
    pub fn from_json(value: &serde_json::Value, endpoint: &str) -> Result<Self, ReconError> {
        let obj = value.as_object().ok_or(ReconError::NotAnObject)?;
        let name = required_str(obj, "name")?;
        let identifier_space = required_str(obj, "identifierSpace")?;
        let schema_space = required_str(obj, "schemaSpace")?;

        let versions = match obj.get("versions") {
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        };

        let default_types = match obj.get("defaultTypes") {
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .filter_map(parse_service_type)
                .collect(),
            _ => Vec::new(),
        };

        let view_url = obj
            .get("view")
            .and_then(serde_json::Value::as_object)
            .and_then(|view| view.get("url"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);

        let preview = obj
            .get("preview")
            .and_then(serde_json::Value::as_object)
            .and_then(|preview| {
                let url = preview.get("url")?.as_str()?;
                Some(PreviewMetadata {
                    url: url.to_string(),
                    width: preview.get("width").and_then(serde_json::Value::as_u64),
                    height: preview.get("height").and_then(serde_json::Value::as_u64),
                })
            });

        let suggest_obj = obj
            .get("suggest")
            .and_then(serde_json::Value::as_object);
        let suggest = SuggestEndpoints {
            entity: suggest_obj.and_then(|s| service_path_url(s, "entity")),
            property: suggest_obj.and_then(|s| service_path_url(s, "property")),
            type_: suggest_obj.and_then(|s| service_path_url(s, "type")),
        };

        let extend_propose_properties_url = obj
            .get("extend")
            .and_then(serde_json::Value::as_object)
            .and_then(|extend| service_path_url(extend, "propose_properties"));

        let batch_size = obj
            .get("batchSize")
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| usize::try_from(n).ok());

        Ok(Self {
            endpoint: endpoint.to_string(),
            name: name.to_string(),
            identifier_space: identifier_space.to_string(),
            schema_space: schema_space.to_string(),
            versions,
            default_types,
            view_url,
            preview,
            suggest,
            extend_propose_properties_url,
            batch_size,
        })
    }

    /// Whether the service supports the given API version. A manifest
    /// without a `versions` field supports only "0.1" (spec §3.1).
    pub fn supports_version(&self, version: &str) -> bool {
        if self.versions.is_empty() {
            version == "0.1"
        } else {
            self.versions.iter().any(|v| v == version)
        }
    }

    /// Client-side structural validation of the manifest (#3109).
    /// `from_json` enforces presence and types; this catches
    /// semantically unusable values — a disallowed endpoint URL
    /// (the same fail-closed http/https rules as the fetch-URL
    /// feature: no control characters, backslashes, empty hosts or
    /// userinfo), empty name/spaces, empty default-type ids, a zero
    /// batch size — so the client fails with a clear error before
    /// sending a request. Called by [`fetch_manifest`],
    /// [`reconcile_column`] and [`extend_column`]; also available
    /// for callers that build a manifest themselves.
    pub fn validate(&self) -> Result<(), ReconError> {
        if !crate::fetch_url::is_allowed_url(&self.endpoint) {
            return Err(ReconError::InvalidField(format!(
                "manifest: endpoint {:?} is not an allowed http(s) URL",
                self.endpoint
            )));
        }
        if self.name.is_empty() {
            return Err(ReconError::InvalidField(
                "manifest: name is empty".to_string(),
            ));
        }
        if self.identifier_space.is_empty() {
            return Err(ReconError::InvalidField(
                "manifest: identifierSpace is empty".to_string(),
            ));
        }
        if self.schema_space.is_empty() {
            return Err(ReconError::InvalidField(
                "manifest: schemaSpace is empty".to_string(),
            ));
        }
        if self.default_types.iter().any(|t| t.id.is_empty()) {
            return Err(ReconError::InvalidField(
                "manifest: default type with an empty id".to_string(),
            ));
        }
        if self.batch_size == Some(0) {
            return Err(ReconError::InvalidField(
                "manifest: batchSize is 0".to_string(),
            ));
        }
        Ok(())
    }

    /// Errors when the service does not declare support for `version`
    /// (#3109), with a message naming the service and its declared
    /// versions — clearer than a confusing response-parse failure
    /// later. [`fetch_manifest`] does not call this automatically (a
    /// v0.1-only service remains usable for the query shapes this
    /// client shares with v0.1); callers targeting version-specific
    /// features should.
    pub fn ensure_version(&self, version: &str) -> Result<(), ReconError> {
        if self.supports_version(version) {
            Ok(())
        } else {
            Err(ReconError::InvalidField(format!(
                "manifest: service {:?} does not support API version {version} (declared versions: {:?})",
                self.name, self.versions
            )))
        }
    }
}

/// Reads a required string field of a JSON object.
fn required_str<'a>(
    obj: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<&'a str, ReconError> {
    obj.get(key)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| ReconError::InvalidField(format!("manifest: missing or invalid {key}")))
}

/// Parses a `defaultTypes` entry: an object with `id` (and optional
/// `name`), or a plain string (used as both id and name).
fn parse_service_type(value: &serde_json::Value) -> Option<ServiceType> {
    match value {
        serde_json::Value::String(s) => Some(ServiceType {
            id: s.clone(),
            name: s.clone(),
        }),
        serde_json::Value::Object(obj) => {
            let id = obj.get("id")?.as_str()?;
            let name = obj
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(id);
            Some(ServiceType {
                id: id.to_string(),
                name: name.to_string(),
            })
        }
        _ => None,
    }
}

/// Reads a `service_url` + `service_path` pair (spec §6.1, §7.1) as a
/// full URL by concatenation; `None` when neither is present.
fn service_path_url(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<String> {
    let entry = obj.get(key)?.as_object()?;
    let base = entry
        .get("service_url")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let path = entry
        .get("service_path")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if base.is_empty() && path.is_empty() {
        None
    } else {
        Some(format!("{base}{path}"))
    }
}

/// Options for [`build_query_batch`]: the type restriction, candidate
/// limit, type strictness and property conditions applied to every
/// query in the batch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueryOptions {
    /// Restrict candidates to this type id (sent as the `type` field,
    /// in its single-string form).
    pub type_id: Option<String>,
    /// Maximum number of candidates per query (`limit`).
    pub limit: Option<usize>,
    /// The `type_strict` parameter: "should", "all" or "any".
    pub type_strict: Option<String>,
    /// Property conditions as (property id, column index) pairs: the
    /// row's cell in that column becomes the property value (`v`).
    /// Blank cells contribute no condition for that row.
    pub properties: Vec<(String, usize)>,
}

/// Builds the reconcile query batch JSON (spec §4.1) for column `col`
/// of `grid`: one query per non-blank cell, keyed `"q{row}"` so
/// responses map back to rows. The query text is the cell's rendered
/// value (the same rendering [`crate::facet::text_facet`] uses);
/// blank cells (null or empty string) produce no query.
///
/// Property conditions come from `options.properties`: for each
/// (property id, column) pair, the row's cell in that column supplies
/// the value, sent as a rendered string (entity-valued conditions are
/// deferred). Bad column indices are rejected.
pub fn build_query_batch(
    grid: &Grid,
    col: usize,
    options: &QueryOptions,
) -> Result<serde_json::Value, RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width });
    }
    for (_, property_col) in &options.properties {
        if *property_col >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: *property_col,
                len: width,
            });
        }
    }

    let mut batch = serde_json::Map::new();
    for (row_index, row) in grid.rows().iter().enumerate() {
        let cell = row.get(col).expect("row width invariant");
        if cell.is_blank() {
            continue;
        }
        let mut query = serde_json::Map::new();
        query.insert(
            "query".to_string(),
            serde_json::Value::String(cell.value().to_string()),
        );
        if let Some(type_id) = &options.type_id {
            query.insert(
                "type".to_string(),
                serde_json::Value::String(type_id.clone()),
            );
        }
        if let Some(limit) = options.limit {
            query.insert(
                "limit".to_string(),
                serde_json::Value::Number(serde_json::Number::from(limit as u64)),
            );
        }
        if let Some(type_strict) = &options.type_strict {
            query.insert(
                "type_strict".to_string(),
                serde_json::Value::String(type_strict.clone()),
            );
        }
        let mut properties = Vec::new();
        for (pid, property_col) in &options.properties {
            let property_cell = row.get(*property_col).expect("row width invariant");
            if property_cell.is_blank() {
                continue;
            }
            let mut condition = serde_json::Map::new();
            condition.insert(
                "pid".to_string(),
                serde_json::Value::String(pid.clone()),
            );
            condition.insert(
                "v".to_string(),
                serde_json::Value::String(property_cell.value().to_string()),
            );
            properties.push(serde_json::Value::Object(condition));
        }
        if !properties.is_empty() {
            query.insert("properties".to_string(), serde_json::Value::Array(properties));
        }
        batch.insert(format!("q{row_index}"), serde_json::Value::Object(query));
    }
    Ok(serde_json::Value::Object(batch))
}

/// Abuse guard for [`parse_response_batch`]: the maximum number of
/// candidates accepted in one query's `result` array. Services honor
/// the request's `limit` (typically single digits to low hundreds),
/// so this only trips on pathological responses; it bounds the
/// per-candidate allocations a small response body can amplify into.
/// Response body size itself is the transport's responsibility (see
/// [`ReconTransport`]).
pub const MAX_RECON_CANDIDATES_PER_QUERY: usize = 10_000;

/// Parses a reconcile response batch (spec §4.2) into (query key,
/// [`Recon`]) pairs. Each query's `result` array becomes the recon
/// state's candidate list; the judgment stays
/// [`crate::recon::ReconJudgment::None`] — judging is the user's
/// action, and the service's own `match` decisions and `features` are
/// not stored in this slice. `service` is recorded as each recon
/// state's service identifier.
///
/// Candidate fields: `id` (string or number) and `name` (string) are
/// required; `score` defaults to 0.0 when absent; `type` accepts both
/// the v0.2 array of `{"id", "name"}` objects and the v0.1 array of
/// plain strings (the ids are kept). A query entry without a `result`
/// array yields an empty candidate list; malformed entries are
/// rejected. The pair order follows the JSON object's key order and
/// is not meaningful — callers mapping `"q{row}"` keys should sort by
/// row. Two bounds apply: at most
/// [`MAX_RECON_CANDIDATES_PER_QUERY`] candidates per query, and —
/// enforced by [`reconcile_column`], which knows the request size —
/// no more query entries than the request batch contained (a response
/// cannot legitimately answer queries that were never asked).
pub fn parse_response_batch(
    value: &serde_json::Value,
    service: &str,
) -> Result<Vec<(String, Recon)>, ReconError> {
    let obj = value.as_object().ok_or(ReconError::NotAnObject)?;
    let mut results = Vec::with_capacity(obj.len());
    for (key, entry) in obj {
        let candidates = match entry.get("result") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Array(items)) => {
                if items.len() > MAX_RECON_CANDIDATES_PER_QUERY {
                    return Err(ReconError::InvalidField(format!(
                        "result for query {key:?}: {} candidates exceeds the per-query cap of {MAX_RECON_CANDIDATES_PER_QUERY}",
                        items.len()
                    )));
                }
                let mut candidates = Vec::with_capacity(items.len());
                for item in items {
                    candidates.push(parse_candidate(item)?);
                }
                candidates
            }
            Some(_) => {
                return Err(ReconError::InvalidField(format!(
                    "result for query {key:?}: not an array"
                )))
            }
        };
        results.push((
            key.clone(),
            Recon {
                candidates,
                service: service.to_string(),
                ..Recon::default()
            },
        ));
    }
    Ok(results)
}

/// Parses one reconciliation candidate (spec §4.2) into a
/// [`ReconCandidate`].
pub(crate) fn parse_candidate(value: &serde_json::Value) -> Result<ReconCandidate, ReconError> {
    let obj = value.as_object().ok_or(ReconError::NotAnObject)?;
    let id = match obj.get("id") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => {
            return Err(ReconError::InvalidField(
                "candidate: missing or invalid id".to_string(),
            ))
        }
    };
    let name = match obj.get("name") {
        Some(serde_json::Value::String(s)) => s.clone(),
        _ => {
            return Err(ReconError::InvalidField(
                "candidate: missing or invalid name".to_string(),
            ))
        }
    };
    let score = match obj.get("score") {
        Some(serde_json::Value::Number(n)) => n.as_f64().ok_or_else(|| {
            ReconError::InvalidField("candidate: score not a finite number".to_string())
        })?,
        None | Some(serde_json::Value::Null) => 0.0,
        Some(_) => {
            return Err(ReconError::InvalidField(
                "candidate: invalid score".to_string(),
            ))
        }
    };
    let types = match obj.get("type") {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(serde_json::Value::Array(items)) => {
            let mut types = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    serde_json::Value::String(s) => types.push(s.clone()),
                    serde_json::Value::Object(type_obj) => {
                        let id = type_obj
                            .get("id")
                            .and_then(serde_json::Value::as_str)
                            .ok_or_else(|| {
                                ReconError::InvalidField(
                                    "candidate type object without id".to_string(),
                                )
                            })?;
                        types.push(id.to_string());
                    }
                    _ => {
                        return Err(ReconError::InvalidField(
                            "candidate type: not a string or object".to_string(),
                        ))
                    }
                }
            }
            types
        }
        Some(_) => {
            return Err(ReconError::InvalidField(
                "candidate type: not an array".to_string(),
            ))
        }
    };
    Ok(ReconCandidate {
        id,
        name,
        types,
        score,
    })
}

/// Percent-encodes a string for an `application/x-www-form-urlencoded`
/// body: unreserved characters (A–Z a–z 0–9 `-` `_` `.` `~`) are
/// kept, space becomes `+`, everything else becomes `%XX` (uppercase
/// hex, UTF-8 bytes).
pub fn form_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &byte in s.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Decodes an `application/x-www-form-urlencoded` string (the inverse
/// of [`form_encode`]): `+` becomes space, `%XX` sequences are
/// decoded as UTF-8 bytes. Malformed sequences are left as-is and
/// invalid UTF-8 is replaced lossily.
pub fn form_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = &bytes[i + 1..i + 3];
                let decoded = std::str::from_utf8(hex)
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                match decoded {
                    Some(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    None => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Adds operation/URL context to a transport error (#3138): the
/// transport's own message alone ("CORS", "connection refused") does
/// not say which request failed. Non-transport errors pass through.
fn transport_context(err: ReconError, context: &str) -> ReconError {
    match err {
        ReconError::Transport(msg) => ReconError::Transport(format!("{context}: {msg}")),
        other => other,
    }
}

/// Fetches and parses the service manifest at `endpoint` (spec §3.1:
/// GET the endpoint root), then validates it structurally
/// ([`ServiceManifest::validate`]). The endpoint itself is validated
/// against the same fail-closed http/https URL rules BEFORE any
/// transport call, so a disallowed URL fails with a clear error
/// rather than a confusing transport failure. Transport and JSON
/// failures carry the endpoint in their message (#3138).
pub async fn fetch_manifest(
    transport: &dyn ReconTransport,
    endpoint: &str,
) -> Result<ServiceManifest, ReconError> {
    fetch_manifest_with_headers(transport, endpoint, &[]).await
}

pub async fn fetch_manifest_with_headers(
    transport: &dyn ReconTransport,
    endpoint: &str,
    headers: &[(String, String)],
) -> Result<ServiceManifest, ReconError> {
    validate_endpoint(endpoint)?;
    validate_headers(headers)?;
    let body = transport
        .request("GET", endpoint, headers, None)
        .await
        .map_err(|e| {
            transport_context(e, &format!("fetching service manifest from {endpoint}"))
        })?;
    let value: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
        ReconError::InvalidJson(format!(
            "service manifest from {endpoint} is not valid JSON: {e}"
        ))
    })?;
    let manifest = ServiceManifest::from_json(&value, endpoint)?;
    manifest.validate()?;
    Ok(manifest)
}

pub(crate) fn validate_endpoint(endpoint: &str) -> Result<(), ReconError> {
    if !crate::fetch_url::is_allowed_url(endpoint) {
        return Err(ReconError::InvalidField(format!(
            "manifest: endpoint {endpoint:?} is not an allowed http(s) URL"
        )));
    }
    Ok(())
}

pub(crate) fn validate_headers(
    headers: &[(String, String)],
) -> Result<(), ReconError> {
    crate::http_headers::validate_session_headers(headers)
        .map_err(|e| ReconError::InvalidField(format!("headers: {e}")))
}

pub(crate) fn form_request_headers(
    headers: &[(String, String)],
) -> Result<Vec<(String, String)>, ReconError> {
    managed_request_headers(headers, "application/x-www-form-urlencoded")
}

pub(crate) fn managed_request_headers(
    headers: &[(String, String)],
    content_type: &str,
) -> Result<Vec<(String, String)>, ReconError> {
    validate_headers(headers)?;
    if headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
    {
        return Err(ReconError::InvalidField(
            "headers: Content-Type is managed by the reconciliation operation".to_string(),
        ));
    }
    let mut managed = headers.to_vec();
    managed.push((
        "Content-Type".to_string(),
        content_type.to_string(),
    ));
    validate_headers(&managed)?;
    Ok(managed)
}

/// Runs one reconcile batch for column `col` of `grid` against
/// `manifest`'s service: builds the query batch, POSTs it to the
/// endpoint as a `queries=` form body (spec §4.3), and parses the
/// response into (row index, [`Recon`]) pairs sorted by row. Rows
/// whose query key is missing from the response get no entry; response
/// keys that are not `"q{row}"` are ignored. A response containing
/// more query entries than the request batch is rejected (it cannot
/// legitimately answer queries that were never asked, and each entry
/// amplifies into an allocated recon state); per-query candidate
/// counts are capped by [`MAX_RECON_CANDIDATES_PER_QUERY`].
pub async fn reconcile_column(
    transport: &dyn ReconTransport,
    manifest: &ServiceManifest,
    grid: &Grid,
    col: usize,
    options: &QueryOptions,
) -> Result<Vec<(usize, Recon)>, ReconError> {
    reconcile_column_with_headers(transport, manifest, grid, col, options, &[]).await
}

pub async fn reconcile_column_with_headers(
    transport: &dyn ReconTransport,
    manifest: &ServiceManifest,
    grid: &Grid,
    col: usize,
    options: &QueryOptions,
    headers: &[(String, String)],
) -> Result<Vec<(usize, Recon)>, ReconError> {
    manifest.validate()?;
    let batch = build_query_batch(grid, col, options)?;
    let requested = batch.as_object().map(|obj| obj.len()).unwrap_or(0);
    let body = format!("queries={}", form_encode(&batch.to_string()));
    let request_headers = form_request_headers(headers)?;
    let response = transport
        .request(
            "POST",
            &manifest.endpoint,
            &request_headers,
            Some(&body),
        )
        .await
        .map_err(|e| {
            transport_context(e, &format!("reconcile request to {}", manifest.endpoint))
        })?;
    let value: serde_json::Value = serde_json::from_str(&response).map_err(|e| {
        ReconError::InvalidJson(format!(
            "reconcile response from {} is not valid JSON: {e}",
            manifest.endpoint
        ))
    })?;
    let parsed = parse_response_batch(&value, &manifest.name)?;
    if parsed.len() > requested {
        return Err(ReconError::InvalidField(format!(
            "reconcile response from {} has {} query entries but the request batch had {requested}",
            manifest.endpoint,
            parsed.len()
        )));
    }
    let mut by_row: Vec<(usize, Recon)> = parsed
        .into_iter()
        .filter_map(|(key, recon)| {
            key.strip_prefix('q')
                .and_then(|row| row.parse::<usize>().ok())
                .map(|row| (row, recon))
        })
        .collect();
    by_row.sort_by_key(|(row, _)| *row);
    Ok(by_row)
}

/// Builds the data extension query JSON (spec §7.3, example 24) for
/// `ids` and `properties`: `{"ids": [...], "properties": [{"id":
/// ...}, ...]}`. Property `settings` are not modeled yet, so each
/// property is a bare `{"id"}` object.
pub fn build_extend_query(ids: &[String], properties: &[DataExtProperty]) -> serde_json::Value {
    let ids_json: Vec<serde_json::Value> = ids
        .iter()
        .map(|id| serde_json::Value::String(id.clone()))
        .collect();
    let properties_json: Vec<serde_json::Value> = properties
        .iter()
        .map(|property| {
            let mut obj = serde_json::Map::new();
            obj.insert(
                "id".to_string(),
                serde_json::Value::String(property.id.clone()),
            );
            serde_json::Value::Object(obj)
        })
        .collect();
    let mut query = serde_json::Map::new();
    query.insert("ids".to_string(), serde_json::Value::Array(ids_json));
    query.insert(
        "properties".to_string(),
        serde_json::Value::Array(properties_json),
    );
    serde_json::Value::Object(query)
}

/// Parses one extended value object (spec §7.4): a `{"str": ...}`
/// literal becomes a string cell; an `{"id", "name"}` entity value
/// becomes its display name (falling back to the id) — entity-valued
/// properties do not yet produce recon-carrying cells. Anything else,
/// including the empty object the spec uses for "no value", yields
/// `None`.
fn parse_extend_value(value: &serde_json::Value) -> Option<CellValue> {
    let obj = value.as_object()?;
    if let Some(s) = obj.get("str").and_then(serde_json::Value::as_str) {
        return Some(CellValue::string(s));
    }
    let id = obj.get("id").and_then(serde_json::Value::as_str);
    let name = obj.get("name").and_then(serde_json::Value::as_str);
    name.or(id).map(CellValue::string)
}

/// Parses a data extension response (spec §7.4, example 25) into
/// row-major values: one inner vector per requested id (in request
/// order), each holding one value per requested property (in request
/// order). Multi-value properties contribute their first value;
/// ids missing from `rows`, properties missing for an id, and empty
/// value objects all yield [`CellValue::Null`]. A response without a
/// `rows` object is malformed.
pub fn parse_extend_response(
    value: &serde_json::Value,
    ids: &[String],
    properties: &[DataExtProperty],
) -> Result<Vec<Vec<CellValue>>, ReconError> {
    let obj = value.as_object().ok_or(ReconError::NotAnObject)?;
    let rows = match obj.get("rows") {
        Some(serde_json::Value::Object(rows)) => rows,
        Some(_) => {
            return Err(ReconError::InvalidField(
                "data extension response: rows is not an object".to_string(),
            ))
        }
        None => {
            return Err(ReconError::InvalidField(
                "data extension response: rows is missing".to_string(),
            ))
        }
    };
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let entity = rows.get(id);
        let mut values = Vec::with_capacity(properties.len());
        for property in properties {
            let value = entity
                .and_then(|e| e.get(&property.id))
                .and_then(serde_json::Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(parse_extend_value);
            values.push(value.unwrap_or(CellValue::Null));
        }
        out.push(values);
    }
    Ok(out)
}

/// Fetches extended property values for the recon-matched cells of
/// column `col` of `grid` (spec §7.3/§7.4): collects the matched
/// candidate id of every row whose cell carries a `Matched` judgment,
/// POSTs one `extend=` form query to the manifest's endpoint, and
/// returns row-major values — one inner vector per grid row, each one
/// value per property. Rows without a recon match (or whose id is
/// absent from the response) get all-[`CellValue::Null`] values. When
/// no row has a recon match, no request is made and all-Null rows are
/// returned. Ids are deduplicated in the request (first-seen order);
/// duplicate matches across rows share the fetched values. The caller
/// is responsible for passing the manifest of the service the column
/// was reconciled with. Bad column indices and an empty property list
/// are rejected; materializing the values as columns is
/// [`crate::data_extend::DataExtendOperation`]'s job.
pub async fn extend_column(
    transport: &dyn ReconTransport,
    manifest: &ServiceManifest,
    grid: &Grid,
    col: usize,
    properties: &[DataExtProperty],
) -> Result<Vec<Vec<CellValue>>, ReconError> {
    extend_column_with_headers(transport, manifest, grid, col, properties, &[]).await
}

pub async fn extend_column_with_headers(
    transport: &dyn ReconTransport,
    manifest: &ServiceManifest,
    grid: &Grid,
    col: usize,
    properties: &[DataExtProperty],
    headers: &[(String, String)],
) -> Result<Vec<Vec<CellValue>>, ReconError> {
    manifest.validate()?;
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds { index: col, len: width }.into());
    }
    if properties.is_empty() {
        return Err(ReconError::InvalidField(
            "data extension requires at least one property".to_string(),
        ));
    }

    // The matched entity id of each row (None for rows without a
    // recon match), plus the deduplicated request id list. Membership
    // goes through a HashSet: a Vec scan here is O(rows × unique ids)
    // string comparisons, which is quadratic on large grids.
    let mut row_ids: Vec<Option<String>> = Vec::with_capacity(grid.len());
    let mut ids: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for row in grid.rows() {
        let cell = row.get(col).expect("row width invariant");
        let id = cell.recon().and_then(|recon| {
            if recon.judgment == ReconJudgment::Matched {
                recon.matched.as_ref().map(|matched| matched.id.clone())
            } else {
                None
            }
        });
        if let Some(id) = &id {
            if seen.insert(id.clone()) {
                ids.push(id.clone());
            }
        }
        row_ids.push(id);
    }

    let null_row = || vec![CellValue::Null; properties.len()];
    if ids.is_empty() {
        return Ok(row_ids.iter().map(|_| null_row()).collect());
    }

    let query = build_extend_query(&ids, properties);
    let body = format!("extend={}", form_encode(&query.to_string()));
    let request_headers = form_request_headers(headers)?;
    let response = transport
        .request(
            "POST",
            &manifest.endpoint,
            &request_headers,
            Some(&body),
        )
        .await
        .map_err(|e| {
            transport_context(e, &format!("data extension request to {}", manifest.endpoint))
        })?;
    let value: serde_json::Value = serde_json::from_str(&response).map_err(|e| {
        ReconError::InvalidJson(format!(
            "data extension response from {} is not valid JSON: {e}",
            manifest.endpoint
        ))
    })?;
    let fetched = parse_extend_response(&value, &ids, properties)?;

    let mut by_id: HashMap<String, Vec<CellValue>> = HashMap::with_capacity(ids.len());
    for (id, values) in ids.iter().zip(fetched) {
        by_id.insert(id.clone(), values);
    }
    Ok(row_ids
        .iter()
        .map(|id| {
            id.as_ref()
                .and_then(|id| by_id.get(id).cloned())
                .unwrap_or_else(null_row)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;
    use crate::value::CellValue;
    use serde_json::json;
    use std::cell::RefCell;
    use std::task::{Context, Poll, Waker};

    /// Drives a future to completion; panics if it ever pends (the
    /// mock transports below are always immediately ready).
    fn block_on<F: Future>(future: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut future = std::pin::pin!(future);
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("future pended; mock transports are always ready"),
        }
    }

    struct MockTransport {
        get_response: String,
        post_response: String,
        got: RefCell<Vec<String>>,
        posted: RefCell<Vec<(String, String)>>,
    }

    impl MockTransport {
        fn new(get_response: &str, post_response: &str) -> Self {
            Self {
                get_response: get_response.to_string(),
                post_response: post_response.to_string(),
                got: RefCell::new(Vec::new()),
                posted: RefCell::new(Vec::new()),
            }
        }
    }

    impl ReconTransport for MockTransport {
        fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<String, ReconError>> {
            self.got.borrow_mut().push(url.to_string());
            Box::pin(std::future::ready(Ok(self.get_response.clone())))
        }

        fn post_form<'a>(
            &'a self,
            url: &'a str,
            body: &'a str,
        ) -> BoxFuture<'a, Result<String, ReconError>> {
            self.posted
                .borrow_mut()
                .push((url.to_string(), body.to_string()));
            Box::pin(std::future::ready(Ok(self.post_response.clone())))
        }
    }

    fn names_grid(values: &[&str]) -> Grid {
        let cm = ColumnModel::new(vec!["name".to_string(), "country".to_string()]).unwrap();
        let rows = values
            .iter()
            .map(|v| {
                Row::from_values(vec![
                    CellValue::string(*v),
                    CellValue::string("DE"),
                ])
            })
            .collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    #[test]
    fn manifest_parses_full_example() {
        // Spec §3.1 example 2 (Getty Vocabularies), abridged.
        let value = json!({
            "versions": ["0.2"],
            "defaultTypes": [
                {"id": "/ulan", "name": "ULAN search"},
                {"id": "/tgn", "name": "TGN search"}
            ],
            "identifierSpace": "http://vocab.getty.edu/doc/#GVP_URLs_and_Prefixes",
            "name": "Getty Vocabularies Reconciliation Service",
            "batchSize": 50,
            "preview": {
                "height": 200,
                "url": "https://services.getty.edu/vocab/reconcile/preview?id={{id}}",
                "width": 350
            },
            "schemaSpace": "http://vocab.getty.edu/doc/#The_Getty_Vocabularies_and_LOD",
            "suggest": {
                "property": {
                    "service_path": "/suggest/property",
                    "service_url": "https://services.getty.edu/vocab/reconcile"
                }
            },
            "view": {"url": "http://vocab.getty.edu/page/{{id}}"},
            "extend": {
                "propose_properties": {
                    "service_url": "https://lobid.org",
                    "service_path": "/gnd/reconcile/properties"
                }
            }
        });
        let m = ServiceManifest::from_json(&value, "https://services.getty.edu/vocab/reconcile")
            .unwrap();
        assert_eq!(m.name, "Getty Vocabularies Reconciliation Service");
        assert_eq!(m.endpoint, "https://services.getty.edu/vocab/reconcile");
        assert_eq!(m.versions, vec!["0.2".to_string()]);
        assert!(m.supports_version("0.2"));
        assert!(!m.supports_version("0.1"));
        assert_eq!(m.default_types.len(), 2);
        assert_eq!(m.default_types[0].id, "/ulan");
        assert_eq!(m.default_types[0].name, "ULAN search");
        assert_eq!(m.batch_size, Some(50));
        assert_eq!(m.view_url.as_deref(), Some("http://vocab.getty.edu/page/{{id}}"));
        let preview = m.preview.as_ref().unwrap();
        assert_eq!(preview.width, Some(350));
        assert_eq!(preview.height, Some(200));
        assert_eq!(
            m.suggest.property.as_deref(),
            Some("https://services.getty.edu/vocab/reconcile/suggest/property")
        );
        assert_eq!(m.suggest.entity, None);
        assert_eq!(
            m.extend_propose_properties_url.as_deref(),
            Some("https://lobid.org/gnd/reconcile/properties")
        );
    }

    // manifest parses minimal example and version default
    #[test]
    fn manifest_parse_minimal_example_version() {
        // Spec §3.1 example 1 (VIAF): required fields only, no
        // versions field.
        let value = json!({
            "name": "VIAF",
            "identifierSpace": "http://vocab.getty.edu/doc/#GVP_URLs_and_Prefixes",
            "schemaSpace": "http://vocab.getty.edu/doc/#The_Getty_Vocabularies_and_LOD"
        });
        let m = ServiceManifest::from_json(&value, "https://viaf.org/reconcile").unwrap();
        assert_eq!(m.name, "VIAF");
        assert!(m.versions.is_empty());
        // Spec §3.1: no versions field means v0.1 only.
        assert!(m.supports_version("0.1"));
        assert!(!m.supports_version("0.2"));
        assert!(m.default_types.is_empty());
        assert_eq!(m.batch_size, None);
        assert_eq!(m.preview, None);
        assert_eq!(m.suggest, SuggestEndpoints::default());
    }

    #[test]
    fn manifest_rejects_malformed() {
        // Not an object.
        assert_eq!(
            ServiceManifest::from_json(&json!([1, 2]), "https://x").unwrap_err(),
            ReconError::NotAnObject
        );
        // Missing required fields.
        assert!(matches!(
            ServiceManifest::from_json(&json!({"identifierSpace": "a", "schemaSpace": "b"}), "https://x")
                .unwrap_err(),
            ReconError::InvalidField(_)
        ));
        assert!(matches!(
            ServiceManifest::from_json(&json!({"name": "x", "schemaSpace": "b"}), "https://x")
                .unwrap_err(),
            ReconError::InvalidField(_)
        ));
        assert!(matches!(
            ServiceManifest::from_json(&json!({"name": "x", "identifierSpace": "a"}), "https://x")
                .unwrap_err(),
            ReconError::InvalidField(_)
        ));
        // Required field with the wrong type.
        assert!(matches!(
            ServiceManifest::from_json(
                &json!({"name": 1, "identifierSpace": "a", "schemaSpace": "b"}),
                "https://x"
            )
            .unwrap_err(),
            ReconError::InvalidField(_)
        ));
    }

    #[test]
    fn form_encoding_round_trips() {
        assert_eq!(form_encode("abc XYZ-_.~"), "abc+XYZ-_.~");
        assert_eq!(form_encode("{\"query\":\"a b\"}"), "%7B%22query%22%3A%22a+b%22%7D");
        assert_eq!(form_encode("Thönnes"), "Th%C3%B6nnes");
        assert_eq!(form_decode("abc+XYZ-_.~"), "abc XYZ-_.~");
        assert_eq!(form_decode("%7B%22query%22%3A%22a+b%22%7D"), "{\"query\":\"a b\"}");
        assert_eq!(form_decode("Th%C3%B6nnes"), "Thönnes");
        // Malformed sequences pass through.
        assert_eq!(form_decode("100%"), "100%");
        assert_eq!(form_decode("%zz"), "%zz");
        // Round trip.
        let original = "{\"q0\":{\"query\":\"Franz Thönnes & Co\"}}";
        assert_eq!(form_decode(&form_encode(original)), original);
    }

    #[test]
    fn form_encoding_edge_cases_are_pinned() {
        // Empty input and the marker characters themselves.
        assert_eq!(form_encode(""), "");
        assert_eq!(form_decode(""), "");
        assert_eq!(form_encode("+"), "%2B");
        assert_eq!(form_decode("+"), " ");
        assert_eq!(form_decode("%2B"), "+");
        // Malformed percent sequences are left exactly as-is,
        // including a trailing lone '%' or single hex digit.
        assert_eq!(form_decode("%"), "%");
        assert_eq!(form_decode("%4"), "%4");
        assert_eq!(form_decode("a%"), "a%");
        assert_eq!(form_decode("%GG"), "%GG");
        // Lowercase hex decodes; encoding always emits uppercase.
        assert_eq!(form_decode("%2f"), "/");
        assert_eq!(form_encode("/"), "%2F");
        // A complete sequence at the very end of the string decodes.
        assert_eq!(form_decode("x%41"), "xA");
        // Unreserved characters pass through untouched.
        assert_eq!(form_encode("AZaz09-_.~"), "AZaz09-_.~");
        // Multi-byte UTF-8 round-trips byte-exactly (spaces via '+').
        let s = "Łódź café → München";
        assert_eq!(form_decode(&form_encode(s)), s);
    }

    #[test]
    fn build_query_batch_maps_cells_to_queries() {
        let g = names_grid(&["Hans-Eberhard Urbaniak", "Ernst Schwanhold"]);
        // Minimal options: query text only (spec §4.1 example 5).
        let batch = build_query_batch(&g, 0, &QueryOptions::default()).unwrap();
        assert_eq!(
            batch,
            json!({
                "q0": {"query": "Hans-Eberhard Urbaniak"},
                "q1": {"query": "Ernst Schwanhold"}
            })
        );
    }

    // build query batch applies options and properties
    #[test]
    fn build_query_batch_applies_opts() {
        let g = names_grid(&["Christel Hanewinckel", ""]);
        let options = QueryOptions {
            type_id: Some("DifferentiatedPerson".to_string()),
            limit: Some(5),
            type_strict: Some("should".to_string()),
            properties: vec![("country".to_string(), 1)],
        };
        let batch = build_query_batch(&g, 0, &options).unwrap();
        // Spec §4.1 example 6 shape; the blank second row is skipped.
        assert_eq!(
            batch,
            json!({
                "q0": {
                    "query": "Christel Hanewinckel",
                    "type": "DifferentiatedPerson",
                    "limit": 5,
                    "type_strict": "should",
                    "properties": [{"pid": "country", "v": "DE"}]
                }
            })
        );
    }

    // build query batch skips blank cells and property blanks
    #[test]
    fn build_query_batch_skips_blank_cells() {
        let cm = ColumnModel::new(vec!["name".to_string(), "country".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::Null, CellValue::string("DE")]),
            Row::from_values(vec![CellValue::string(""), CellValue::Null]),
            Row::from_values(vec![CellValue::string("X"), CellValue::Null]),
        ];
        let g = Grid::with_rows(cm, rows).unwrap();
        let options = QueryOptions {
            properties: vec![("country".to_string(), 1)],
            ..QueryOptions::default()
        };
        let batch = build_query_batch(&g, 0, &options).unwrap();
        // Null and empty-string cells produce no query; a blank
        // property cell contributes no condition.
        assert_eq!(
            batch,
            json!({"q2": {"query": "X"}})
        );
    }

    #[test]
    fn build_query_batch_rejects_bad_columns() {
        let g = names_grid(&["x"]);
        assert!(matches!(
            build_query_batch(&g, 99, &QueryOptions::default()).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 2 }
        ));
        let options = QueryOptions {
            properties: vec![("p".to_string(), 99)],
            ..QueryOptions::default()
        };
        assert!(matches!(
            build_query_batch(&g, 0, &options).unwrap_err(),
            RefineError::ColumnIndexOutOfBounds { index: 99, len: 2 }
        ));
    }

    #[test]
    fn parse_response_batch_maps_candidates() {
        // Spec §4.2 example 9 shape (abridged): v0.2 type objects.
        let value = json!({
            "q1": {
                "result": [
                    {
                        "id": "120333937",
                        "name": "Urbaniak, Regina",
                        "description": "1969-| Diss.",
                        "score": 53.015232,
                        "match": false,
                        "type": [
                            {"id": "AuthorityResource", "name": "Normdatenressource"},
                            {"id": "DifferentiatedPerson", "name": "Individualisierte Person"}
                        ]
                    },
                    {
                        "id": "1127147390",
                        "name": "Urbaniak, Jan",
                        "score": 52.357353,
                        "type": [{"id": "AuthorityResource", "name": "Normdatenressource"}]
                    }
                ]
            },
            "q2": {"result": []}
        });
        let parsed = parse_response_batch(&value, "GND").unwrap();
        let by_key: std::collections::HashMap<_, _> = parsed.into_iter().collect();
        assert_eq!(by_key.len(), 2);
        let recon = &by_key["q1"];
        assert_eq!(recon.service, "GND");
        assert_eq!(recon.judgment, crate::recon::ReconJudgment::None);
        assert!(recon.matched.is_none());
        assert_eq!(recon.candidates.len(), 2);
        let first = &recon.candidates[0];
        assert_eq!(first.id, "120333937");
        assert_eq!(first.name, "Urbaniak, Regina");
        assert_eq!(first.score, 53.015232);
        assert_eq!(
            first.types,
            vec!["AuthorityResource".to_string(), "DifferentiatedPerson".to_string()]
        );
        let empty = &by_key["q2"];
        assert!(empty.candidates.is_empty());
        assert_eq!(empty.service, "GND");
    }

    // parse response batch accepts legacy shapes and defaults
    #[test]
    fn parse_resp_batch_accepts_legacy_shapes() {
        // Plain-string types, numeric id, missing score, missing
        // result array.
        let value = json!({
            "q0": {
                "result": [
                    {"id": 42, "name": "Douglas Adams", "type": ["Q5"], "score": 100.0},
                    {"id": "Q43", "name": "No Score"}
                ]
            },
            "q1": {}
        });
        let parsed = parse_response_batch(&value, "Wikidata").unwrap();
        let by_key: std::collections::HashMap<_, _> = parsed.into_iter().collect();
        let q0 = &by_key["q0"];
        assert_eq!(q0.candidates[0].id, "42");
        assert_eq!(q0.candidates[0].types, vec!["Q5".to_string()]);
        assert_eq!(q0.candidates[1].score, 0.0);
        assert!(q0.candidates[1].types.is_empty());
        assert!(by_key["q1"].candidates.is_empty());
    }

    #[test]
    fn parse_response_batch_rejects_malformed() {
        assert_eq!(
            parse_response_batch(&json!([1]), "x").unwrap_err(),
            ReconError::NotAnObject
        );
        assert!(matches!(
            parse_response_batch(&json!({"q0": {"result": {}}}), "x").unwrap_err(),
            ReconError::InvalidField(_)
        ));
        assert!(matches!(
            parse_response_batch(&json!({"q0": {"result": [{"name": "x"}]}}), "x").unwrap_err(),
            ReconError::InvalidField(_)
        ));
        assert!(matches!(
            parse_response_batch(&json!({"q0": {"result": [{"id": "Q1"}]}}), "x").unwrap_err(),
            ReconError::InvalidField(_)
        ));
        assert!(matches!(
            parse_response_batch(
                &json!({"q0": {"result": [{"id": "Q1", "name": "x", "type": [1]}]}}),
                "x"
            )
            .unwrap_err(),
            ReconError::InvalidField(_)
        ));
    }

    // parse response batch caps candidates per query
    #[test]
    fn parse_resp_batch_caps_candidates_per() {
        // One candidate over the abuse-guard cap is rejected before
        // the candidate vector is allocated.
        let candidates: Vec<serde_json::Value> = (0..=MAX_RECON_CANDIDATES_PER_QUERY)
            .map(|i| json!({"id": format!("Q{i}"), "name": "n"}))
            .collect();
        let value = json!({"q0": {"result": candidates}});
        let err = parse_response_batch(&value, "S").unwrap_err();
        assert!(
            matches!(&err, ReconError::InvalidField(msg) if msg.contains("per-query cap")),
            "unexpected error: {err:?}"
        );
        // One under the cap parses normally.
        let candidates: Vec<serde_json::Value> = (0..MAX_RECON_CANDIDATES_PER_QUERY)
            .map(|i| json!({"id": format!("Q{i}"), "name": "n"}))
            .collect();
        let value = json!({"q0": {"result": candidates}});
        let parsed = parse_response_batch(&value, "S").unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].1.candidates.len(), MAX_RECON_CANDIDATES_PER_QUERY);
    }

    #[test]
    fn fetch_manifest_uses_transport_get() {
        let mock = MockTransport::new(
            "{\"name\":\"VIAF\",\"identifierSpace\":\"a\",\"schemaSpace\":\"b\"}",
            "",
        );
        let manifest = block_on(fetch_manifest(&mock, "https://viaf.org/reconcile")).unwrap();
        assert_eq!(manifest.name, "VIAF");
        assert_eq!(manifest.endpoint, "https://viaf.org/reconcile");
        assert_eq!(mock.got.borrow().len(), 1);
        assert_eq!(mock.got.borrow()[0], "https://viaf.org/reconcile");
    }

    // fetch manifest propagates transport and json errors
    #[test]
    fn fetch_manifest_propagates_transport_json() {
        struct Failing;
        impl ReconTransport for Failing {
            fn get<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<String, ReconError>> {
                Box::pin(std::future::ready(Err(ReconError::Transport("CORS".to_string()))))
            }
            fn post_form<'a>(
                &'a self,
                _url: &'a str,
                _body: &'a str,
            ) -> BoxFuture<'a, Result<String, ReconError>> {
                Box::pin(std::future::ready(Err(ReconError::Transport("CORS".to_string()))))
            }
        }
        assert_eq!(
            block_on(fetch_manifest(&Failing, "https://x")).unwrap_err(),
            ReconError::Transport(
                "fetching service manifest from https://x: CORS".to_string()
            )
        );
        let mock = MockTransport::new("not json", "");
        assert!(matches!(
            block_on(fetch_manifest(&mock, "https://x")).unwrap_err(),
            ReconError::InvalidJson(_)
        ));
    }

    #[test]
    fn reconcile_column_end_to_end() {
        let manifest_json = "{\"name\":\"Wikidata\",\"identifierSpace\":\"http://www.wikidata.org/entity/\",\"schemaSpace\":\"http://www.wikidata.org/prop/direct/\",\"versions\":[\"0.2\"]}";
        let response_json = "{\"q0\":{\"result\":[{\"id\":\"Q42\",\"name\":\"Douglas Adams\",\"type\":[{\"id\":\"Q5\",\"name\":\"human\"}],\"score\":100.0}]},\"q1\":{\"result\":[]}}";
        let mock = MockTransport::new(manifest_json, response_json);
        let manifest = block_on(fetch_manifest(&mock, "https://wikidata.reconci.link/en/api"))
            .unwrap();
        let g = names_grid(&["Douglas Adams", "Nobody McNothing"]);
        let options = QueryOptions {
            type_id: Some("Q5".to_string()),
            limit: Some(3),
            ..QueryOptions::default()
        };
        let results =
            block_on(reconcile_column(&mock, &manifest, &g, 0, &options)).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].0, 0);
        assert_eq!(results[0].1.candidates.len(), 1);
        assert_eq!(results[0].1.candidates[0].id, "Q42");
        assert_eq!(results[0].1.candidates[0].types, vec!["Q5".to_string()]);
        assert_eq!(results[0].1.service, "Wikidata");
        assert_eq!(results[1].0, 1);
        assert!(results[1].1.candidates.is_empty());

        // The POST went to the endpoint as a form-encoded queries body
        // carrying exactly the built batch.
        let posted = mock.posted.borrow();
        assert_eq!(posted.len(), 1);
        assert_eq!(posted[0].0, "https://wikidata.reconci.link/en/api");
        let body = &posted[0].1;
        let encoded = body.strip_prefix("queries=").expect("queries form field");
        let decoded = form_decode(encoded);
        let sent: serde_json::Value = serde_json::from_str(&decoded).unwrap();
        let expected = build_query_batch(&g, 0, &options).unwrap();
        assert_eq!(sent, expected);
    }

    // reconcile column sorts rows and ignores foreign keys
    #[test]
    fn reconcile_col_sorts_rows_ignores_foreign() {
        let manifest = ServiceManifest::from_json(
            &json!({"name": "S", "identifierSpace": "a", "schemaSpace": "b"}),
            "https://x",
        )
        .unwrap();
        // Keys out of order plus a foreign key; q10 must sort after q2.
        let response = "{\"q10\":{\"result\":[]},\"foreign\":{\"result\":[]},\"q2\":{\"result\":[]}}";
        let mock = MockTransport::new("", response);
        let cm = ColumnModel::new(vec!["name".to_string()]).unwrap();
        let rows: Vec<Row> = (0..11)
            .map(|i| Row::from_values(vec![CellValue::string(format!("n{i}"))]))
            .collect();
        let g = Grid::with_rows(cm, rows).unwrap();
        let results = block_on(reconcile_column(&mock, &manifest, &g, 0, &QueryOptions::default()))
            .unwrap();
        let rows: Vec<usize> = results.iter().map(|(row, _)| *row).collect();
        assert_eq!(rows, vec![2, 10]);
    }

    // reconcile column rejects responses with more queries than requested
    #[test]
    fn reconcile_col_rej_resps_more_queries() {
        // A response cannot legitimately contain more query entries
        // than the request batch: it is rejected rather than
        // amplified into per-entry recon states.
        let manifest = ServiceManifest::from_json(
            &json!({"name": "S", "identifierSpace": "a", "schemaSpace": "b"}),
            "https://x",
        )
        .unwrap();
        // One non-blank row → one query (q0); the response has three.
        let response = "{\"q0\":{\"result\":[]},\"q1\":{\"result\":[]},\"q2\":{\"result\":[]}}";
        let mock = MockTransport::new("", response);
        let g = names_grid(&["Douglas Adams"]);
        let err = block_on(reconcile_column(&mock, &manifest, &g, 0, &QueryOptions::default()))
            .unwrap_err();
        assert!(
            matches!(&err, ReconError::InvalidField(msg) if msg.contains("query entries")),
            "unexpected error: {err:?}"
        );
        // A response with fewer entries than requested is fine (the
        // missing rows simply get no entry).
        let mock = MockTransport::new("", "{\"q0\":{\"result\":[]}}");
        let results = block_on(reconcile_column(&mock, &manifest, &g, 0, &QueryOptions::default()))
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, 0);
    }

    fn ext_properties() -> Vec<DataExtProperty> {
        vec![
            DataExtProperty {
                id: "variantName".to_string(),
                name: "Varianter Name".to_string(),
                target_column_name: "variant".to_string(),
            },
            DataExtProperty {
                id: "professionOrOccupation".to_string(),
                name: "Beruf".to_string(),
                target_column_name: "profession".to_string(),
            },
        ]
    }

    /// The spec's example 25 response, trimmed to the two properties
    /// of [`ext_properties`].
    fn extend_response_json() -> &'static str {
        "{\"meta\":[{\"id\":\"variantName\",\"name\":\"Varianter Name\"},{\"id\":\"professionOrOccupation\",\"name\":\"Beruf\"}],\"rows\":{\"10662041X\":{\"variantName\":[{\"str\":\"Stryi-Leitgeb, Gerda\"},{\"str\":\"Leitgeb, Gerda Stryi-\"}],\"professionOrOccupation\":[{\"id\":\"4037223-6\",\"name\":\"Malerin\"},{\"id\":\"4033430-2\",\"name\":\"Künstlerin\"}]},\"1064905412\":{\"variantName\":[{}],\"professionOrOccupation\":[{\"id\":\"4002844-6\",\"name\":\"Architekt\"}]}}}"
    }

    #[test]
    fn build_extend_query_shape() {
        let ids = vec!["10662041X".to_string(), "1064905412".to_string()];
        let query = build_extend_query(&ids, &ext_properties());
        assert_eq!(
            query,
            json!({
                "ids": ["10662041X", "1064905412"],
                "properties": [
                    {"id": "variantName"},
                    {"id": "professionOrOccupation"}
                ]
            })
        );
    }

    #[test]
    fn parse_extend_response_maps_spec_example() {
        let ids = vec!["10662041X".to_string(), "1064905412".to_string()];
        let value: serde_json::Value = serde_json::from_str(extend_response_json()).unwrap();
        let rows = parse_extend_response(&value, &ids, &ext_properties()).unwrap();
        assert_eq!(rows.len(), 2);
        // First value of multi-value properties; entity values become
        // their display name.
        assert_eq!(
            rows[0],
            vec![
                CellValue::string("Stryi-Leitgeb, Gerda"),
                CellValue::string("Malerin"),
            ]
        );
        // The empty value object {} means no value.
        assert_eq!(
            rows[1],
            vec![CellValue::Null, CellValue::string("Architekt")]
        );
    }

    // parse extend response defaults missing to null
    #[test]
    fn parse_extend_resp_dfls_miss_to_null() {
        let ids = vec!["Q1".to_string(), "Q2".to_string()];
        // Q2 is absent from rows; Q1 lacks the second property.
        let value = json!({"rows": {"Q1": {"variantName": [{"str": "x"}]}}});
        let rows = parse_extend_response(&value, &ids, &ext_properties()).unwrap();
        assert_eq!(
            rows,
            vec![
                vec![CellValue::string("x"), CellValue::Null],
                vec![CellValue::Null, CellValue::Null],
            ]
        );
        // Entity value without a name falls back to the id.
        let value = json!({"rows": {"Q1": {"variantName": [{"id": "Q5"}]}}});
        let rows = parse_extend_response(&value, &ids[..1], &ext_properties()).unwrap();
        assert_eq!(rows[0][0], CellValue::string("Q5"));
    }

    #[test]
    fn parse_extend_response_rejects_malformed() {
        let ids = vec!["Q1".to_string()];
        assert!(matches!(
            parse_extend_response(&json!([1, 2]), &ids, &ext_properties()),
            Err(ReconError::NotAnObject)
        ));
        assert!(matches!(
            parse_extend_response(&json!({"meta": []}), &ids, &ext_properties()),
            Err(ReconError::InvalidField(_))
        ));
        assert!(matches!(
            parse_extend_response(&json!({"rows": []}), &ids, &ext_properties()),
            Err(ReconError::InvalidField(_))
        ));
    }

    /// A grid whose column-0 cells carry the given recon states.
    fn recon_grid(states: &[Option<Recon>]) -> Grid {
        let cm = ColumnModel::new(vec!["name".to_string()]).unwrap();
        let rows: Vec<Row> = states
            .iter()
            .map(|state| {
                let mut row = Row::from_values(vec![CellValue::string("n")]);
                if let Some(recon) = state {
                    row.get_mut(0).unwrap().set_recon(Some(recon.clone()));
                }
                row
            })
            .collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    fn matched(id: &str) -> Recon {
        Recon {
            judgment: ReconJudgment::Matched,
            matched: Some(ReconCandidate {
                id: id.to_string(),
                name: format!("Entity {id}"),
                types: vec!["Q5".to_string()],
                score: 100.0,
            }),
            service: "https://x".to_string(),
            ..Recon::default()
        }
    }

    #[test]
    fn extend_column_end_to_end() {
        let manifest = ServiceManifest::from_json(
            &json!({"name": "S", "identifierSpace": "a", "schemaSpace": "b"}),
            "https://x",
        )
        .unwrap();
        // Row 0 matched to 10662041X, row 1 unmatched, row 2 matched
        // to the same id (dedup) — the request carries each id once.
        let g = recon_grid(&[Some(matched("10662041X")), None, Some(matched("10662041X"))]);
        let mock = MockTransport::new("", extend_response_json());
        let rows = block_on(extend_column(&mock, &manifest, &g, 0, &ext_properties())).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0],
            vec![
                CellValue::string("Stryi-Leitgeb, Gerda"),
                CellValue::string("Malerin"),
            ]
        );
        assert_eq!(rows[1], vec![CellValue::Null, CellValue::Null]);
        assert_eq!(rows[2], rows[0]);

        // One POST to the endpoint; the extend form field decodes to
        // the built query with the deduplicated id list.
        let posted = mock.posted.borrow();
        assert_eq!(posted.len(), 1);
        assert_eq!(posted[0].0, "https://x");
        let encoded = posted[0]
            .1
            .strip_prefix("extend=")
            .expect("extend form field");
        let sent: serde_json::Value =
            serde_json::from_str(&form_decode(encoded)).unwrap();
        assert_eq!(
            sent,
            build_extend_query(&["10662041X".to_string()], &ext_properties())
        );
    }

    // extend column without matches makes no request
    #[test]
    fn extend_col_wo_match_makes_no_req() {
        let manifest = ServiceManifest::from_json(
            &json!({"name": "S", "identifierSpace": "a", "schemaSpace": "b"}),
            "https://x",
        )
        .unwrap();
        // Unjudged recon and a New judgment contribute no id.
        let g = recon_grid(&[
            Some(Recon::default()),
            Some(Recon {
                judgment: ReconJudgment::New,
                ..Recon::default()
            }),
            None,
        ]);
        let mock = MockTransport::new("", extend_response_json());
        let rows = block_on(extend_column(&mock, &manifest, &g, 0, &ext_properties())).unwrap();
        assert_eq!(
            rows,
            vec![
                vec![CellValue::Null, CellValue::Null],
                vec![CellValue::Null, CellValue::Null],
                vec![CellValue::Null, CellValue::Null],
            ]
        );
        assert!(mock.posted.borrow().is_empty());
    }

    #[test]
    fn extend_column_rejects_bad_inputs() {
        let manifest = ServiceManifest::from_json(
            &json!({"name": "S", "identifierSpace": "a", "schemaSpace": "b"}),
            "https://x",
        )
        .unwrap();
        let g = recon_grid(&[Some(matched("Q1"))]);
        let mock = MockTransport::new("", extend_response_json());
        // Bad column index surfaces as a data error.
        assert!(matches!(
            block_on(extend_column(&mock, &manifest, &g, 5, &ext_properties())),
            Err(ReconError::Data(_))
        ));
        // Empty property list.
        assert!(matches!(
            block_on(extend_column(&mock, &manifest, &g, 0, &[])),
            Err(ReconError::InvalidField(_))
        ));
        // Transport failure propagates.
        struct Failing;
        impl ReconTransport for Failing {
            fn get<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<String, ReconError>> {
                Box::pin(std::future::ready(Err(ReconError::Transport("down".to_string()))))
            }
            fn post_form<'a>(
                &'a self,
                _url: &'a str,
                _body: &'a str,
            ) -> BoxFuture<'a, Result<String, ReconError>> {
                Box::pin(std::future::ready(Err(ReconError::Transport("down".to_string()))))
            }
        }
        assert!(matches!(
            block_on(extend_column(&Failing, &manifest, &g, 0, &ext_properties())),
            Err(ReconError::Transport(_))
        ));
        // Malformed response JSON.
        let mock = MockTransport::new("", "not json");
        assert!(matches!(
            block_on(extend_column(&mock, &manifest, &g, 0, &ext_properties())),
            Err(ReconError::InvalidJson(_))
        ));
    }

    // ----- manifest validation + error context (#3109/#3138) ------------------

    fn bare_manifest(endpoint: &str, name: &str) -> ServiceManifest {
        ServiceManifest {
            endpoint: endpoint.to_string(),
            name: name.to_string(),
            identifier_space: "a".to_string(),
            schema_space: "b".to_string(),
            versions: vec![],
            default_types: vec![],
            view_url: None,
            preview: None,
            suggest: SuggestEndpoints::default(),
            extend_propose_properties_url: None,
            batch_size: None,
        }
    }

    // manifest validate accepts usable and rejects unusable values
    #[test]
    fn manifest_vld_accepts_usable_rej_unusable() {
        assert!(bare_manifest("https://x", "S").validate().is_ok());
        // Non-URL endpoint.
        let mut m = bare_manifest("ftp://x", "S");
        assert!(matches!(m.validate(), Err(ReconError::InvalidField(_))));
        m = bare_manifest("", "S");
        assert!(matches!(m.validate(), Err(ReconError::InvalidField(_))));
        // Empty name / spaces.
        m = bare_manifest("https://x", "");
        assert!(matches!(m.validate(), Err(ReconError::InvalidField(_))));
        m = bare_manifest("https://x", "S");
        m.identifier_space = String::new();
        assert!(matches!(m.validate(), Err(ReconError::InvalidField(_))));
        m = bare_manifest("https://x", "S");
        m.schema_space = String::new();
        assert!(matches!(m.validate(), Err(ReconError::InvalidField(_))));
        // Zero batch size and empty default-type id.
        m = bare_manifest("https://x", "S");
        m.batch_size = Some(0);
        assert!(matches!(m.validate(), Err(ReconError::InvalidField(_))));
        m = bare_manifest("https://x", "S");
        m.default_types = vec![ServiceType {
            id: String::new(),
            name: "t".to_string(),
        }];
        assert!(matches!(m.validate(), Err(ReconError::InvalidField(_))));
    }

    #[test]
    fn manifest_validate_rejects_url_bypasses() {
        // The endpoint check shares the fetch-URL feature's
        // fail-closed rules: parser-disagreement characters, empty
        // hosts, userinfo and non-http schemes are all rejected.
        for bad in [
            "",
            "not-a-url",
            "ftp://x",
            "http://",
            "http:///path",
            "http://user@x/",
            "https://x ",
            " https://x",
            "https://x\t",
            "http://x\\@y/",
            "//x/path",
        ] {
            assert!(
                bare_manifest(bad, "S").validate().is_err(),
                "should reject endpoint {bad:?}"
            );
        }
        // Case variants, ports, IP literals and clean service URLs
        // are accepted (RFC 3986 case-insensitive schemes).
        for ok in [
            "https://x",
            "HTTP://EXAMPLE.COM/api",
            "http://192.168.0.1:8080/reconcile",
            "https://wikidata.reconci.link/en/api",
        ] {
            assert!(
                bare_manifest(ok, "S").validate().is_ok(),
                "should accept endpoint {ok:?}"
            );
        }
    }

    // manifest ensure version names the declared versions
    #[test]
    fn manifest_ensure_version_names_declared() {
        let mut m = bare_manifest("https://x", "S");
        // No versions declared: only 0.1 is supported (spec §3.1).
        assert!(m.ensure_version("0.1").is_ok());
        let err = m.ensure_version("0.2").unwrap_err();
        assert!(matches!(err, ReconError::InvalidField(_)));
        assert!(err.to_string().contains("0.2"), "{err}");
        // Declared versions are listed in the message.
        m.versions = vec!["0.1".to_string()];
        let err = m.ensure_version("0.2").unwrap_err();
        assert!(err.to_string().contains("0.1"), "{err}");
        assert!(m.ensure_version("0.1").is_ok());
    }

    // fetch manifest rejects structurally invalid manifests
    #[test]
    fn fetch_manifest_rej_structurally_inv() {
        // Empty name passes from_json (presence/type only) but fails
        // the client-side validation.
        let mock = MockTransport::new(
            "{\"name\":\"\",\"identifierSpace\":\"a\",\"schemaSpace\":\"b\"}",
            "",
        );
        assert!(matches!(
            block_on(fetch_manifest(&mock, "https://x")).unwrap_err(),
            ReconError::InvalidField(_)
        ));
        // A non-URL endpoint fails validation too.
        let mock = MockTransport::new(
            "{\"name\":\"S\",\"identifierSpace\":\"a\",\"schemaSpace\":\"b\"}",
            "",
        );
        assert!(matches!(
            block_on(fetch_manifest(&mock, "not-a-url")).unwrap_err(),
            ReconError::InvalidField(_)
        ));
    }

    // fetch manifest rejects disallowed endpoints before fetching
    #[test]
    fn fetch_manifest_rej_disallowed_endpoints() {
        // The endpoint is validated before the GET: a disallowed URL
        // never reaches the transport.
        let mock = MockTransport::new("{}", "");
        for bad in ["ftp://x", "https://x ", "http://", "http://user@x/"] {
            assert!(
                matches!(
                    block_on(fetch_manifest(&mock, bad)).unwrap_err(),
                    ReconError::InvalidField(_)
                ),
                "should reject endpoint {bad:?}"
            );
        }
        assert!(mock.got.borrow().is_empty(), "no GET was made");
    }

    // v02 requests forward custom headers and manage content type
    #[test]
    fn v02_reqs_forward_custom_hdrs_manage() {
        type RecordedRequest = (String, Vec<(String, String)>, Option<String>);

        struct HeaderTransport {
            requests: RefCell<Vec<RecordedRequest>>,
        }

        impl ReconTransport for HeaderTransport {
            fn get<'a>(
                &'a self,
                _url: &'a str,
            ) -> BoxFuture<'a, Result<String, ReconError>> {
                Box::pin(std::future::ready(Err(ReconError::Transport(
                    "generic GET expected".to_string(),
                ))))
            }

            fn post_form<'a>(
                &'a self,
                _url: &'a str,
                _body: &'a str,
            ) -> BoxFuture<'a, Result<String, ReconError>> {
                Box::pin(std::future::ready(Err(ReconError::Transport(
                    "generic POST expected".to_string(),
                ))))
            }

            fn request<'a>(
                &'a self,
                method: &'a str,
                _url: &'a str,
                headers: &'a [(String, String)],
                body: Option<&'a str>,
            ) -> BoxFuture<'a, Result<String, ReconError>> {
                self.requests.borrow_mut().push((
                    method.to_string(),
                    headers.to_vec(),
                    body.map(str::to_string),
                ));
                let response = if method == "GET" {
                    "{\"name\":\"S\",\"identifierSpace\":\"a\",\"schemaSpace\":\"b\"}"
                } else {
                    "{\"q0\":{\"result\":[]}}"
                };
                Box::pin(std::future::ready(Ok(response.to_string())))
            }
        }

        let transport = HeaderTransport {
            requests: RefCell::new(Vec::new()),
        };
        let headers = vec![("Authorization".to_string(), "Bearer secret".to_string())];
        block_on(fetch_manifest_with_headers(
            &transport,
            "https://example.com/api",
            &headers,
        ))
        .unwrap();
        let manifest = bare_manifest("https://example.com/api", "S");
        block_on(reconcile_column_with_headers(
            &transport,
            &manifest,
            &names_grid(&["Douglas Adams"]),
            0,
            &QueryOptions::default(),
            &headers,
        ))
        .unwrap();
        let requests = transport.requests.borrow();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|(_, headers, _)| headers.contains(&(
            "Authorization".to_string(),
            "Bearer secret".to_string()
        ))));
        assert!(requests[1].1.contains(&(
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string()
        )));
        assert!(requests[1]
            .2
            .as_deref()
            .is_some_and(|body| body.starts_with("queries=")));
        drop(requests);

        let error = block_on(reconcile_column_with_headers(
            &transport,
            &manifest,
            &names_grid(&["Douglas Adams"]),
            0,
            &QueryOptions::default(),
            &[(
                "Content-Type".to_string(),
                "application/json".to_string(),
            )],
        ))
        .unwrap_err();
        assert!(error.to_string().contains("managed"));
    }

    // reconcile and extend errors carry the endpoint
    #[test]
    fn reconcile_and_extend_errs_carry_the_ep() {
        struct Failing;
        impl ReconTransport for Failing {
            fn get<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<String, ReconError>> {
                Box::pin(std::future::ready(Err(ReconError::Transport("down".to_string()))))
            }
            fn post_form<'a>(
                &'a self,
                _url: &'a str,
                _body: &'a str,
            ) -> BoxFuture<'a, Result<String, ReconError>> {
                Box::pin(std::future::ready(Err(ReconError::Transport("down".to_string()))))
            }
        }
        let manifest = bare_manifest("https://x", "S");
        let g = names_grid(&["Douglas Adams"]);
        let err = block_on(reconcile_column(
            &Failing,
            &manifest,
            &g,
            0,
            &QueryOptions::default(),
        ))
        .unwrap_err();
        match err {
            ReconError::Transport(msg) => {
                assert!(msg.contains("reconcile request to https://x"), "{msg}");
                assert!(msg.contains("down"), "{msg}");
            }
            other => panic!("expected Transport, got {other:?}"),
        }
        // An invalid manifest is rejected before any request is made.
        let bad = bare_manifest("not-a-url", "S");
        assert!(matches!(
            block_on(reconcile_column(
                &Failing,
                &bad,
                &g,
                0,
                &QueryOptions::default()
            )),
            Err(ReconError::InvalidField(_))
        ));
        // ReconError::http_status names the status and URL for
        // transport implementations.
        let err = ReconError::http_status(503, "https://x");
        assert_eq!(
            err.to_string(),
            "recon transport error: HTTP 503 from https://x"
        );
    }
}
