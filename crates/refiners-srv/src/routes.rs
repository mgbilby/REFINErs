mod mcp;

use crate::ai::{chat_completion, ChatRequest};
use crate::auth::authenticate;
use crate::quotas::QuotaError;
use crate::state::{AppState, Project};
use crate::transport::fetch_text;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use refiners_core::{
    import_csv_bytes, parse_project_history_json, protect_grid_with_mapping, CsvOptions,
    DatePrecision as CoreDatePrecision, History, ProtectionAction as CoreProtectionAction,
    ProtectionPolicy, ReconServerError, ReconService,
    SmallGroupSuppression as CoreSmallGroupSuppression, DEFAULT_MAX_RESPONSE_BYTES,
};
use refiners_export::archive_exporter::history_to_json;
use refiners_web::projects::validate_project_name;
use refiners_web::{grid_from_dto, grid_to_dto, GridDto};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

pub const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    fn bad_request(message: impl fmt::Display) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message.to_string())
    }

    fn not_found(message: impl fmt::Display) -> Self {
        Self::new(StatusCode::NOT_FOUND, message.to_string())
    }

    fn conflict(message: impl fmt::Display) -> Self {
        Self::new(StatusCode::CONFLICT, message.to_string())
    }

    fn internal(message: impl fmt::Display) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

pub fn router(state: AppState) -> Router {
    let auth = state.auth.clone();
    Router::new()
        .route("/mcp", post(mcp::handle_mcp))
        .route("/api/health", get(health))
        .route("/api/projects", get(list_projects).post(create_project))
        .route(
            "/api/projects/{name}/grid",
            get(get_grid).put(put_grid).delete(delete_project),
        )
        .route("/api/projects/{name}/import/csv", post(import_csv))
        .route("/api/projects/{name}/operations", post(apply_operations))
        .route("/api/projects/{name}/history", get(get_history))
        .route("/api/projects/{name}/status", get(project_status))
        .route("/api/projects/{name}/checkpoints", post(create_checkpoint))
        .route("/api/projects/{name}/undo", post(undo))
        .route("/api/projects/{name}/redo", post(redo))
        .route("/api/projects/{name}/duckdb/query", post(duckdb_query))
        .route("/api/projects/{name}/protect", post(protect_project))
        .route(
            "/api/projects/{name}/protection/pseudonymize",
            post(pseudonymize_values),
        )
        .route("/api/fetch", post(fetch_url))
        .route("/api/ai/chat", post(ai_chat))
        .route("/api/recon/services/{id}", put(register_recon))
        .route("/recon/{service}", get(recon_manifest).post(reconcile))
        .route("/recon/{service}/suggest/entity", get(recon_suggest))
        .route("/recon/{service}/extend", post(recon_extend))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .layer(axum::middleware::from_fn_with_state(auth, authenticate))
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "duckdb": if cfg!(feature = "duckdb-native") { "2.0.1" } else { "disabled" },
        "ai": state.ai.status(),
        "active_tasks": state.quotas.active_tasks(),
        "persistent_storage": state.storage.is_persistent(),
        "loopback_only": true,
    }))
}

#[derive(Deserialize)]
struct CreateProject {
    name: String,
    grid: GridDto,
}

async fn list_projects(State(state): State<AppState>) -> Json<Value> {
    let inner = state.inner.read().await;
    let projects = inner
        .projects
        .iter()
        .map(|(name, project)| {
            json!({
                "name": name,
                "rows": project.grid.len(),
                "columns": project.grid.column_model().len(),
            })
        })
        .collect::<Vec<_>>();
    Json(json!(projects))
}

async fn create_project(
    State(state): State<AppState>,
    Json(input): Json<CreateProject>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = normalized_project_name(&input.name)?;
    let grid = grid_from_dto(&input.grid).map_err(ApiError::bad_request)?;
    let mut inner = state.inner.write().await;
    if inner.projects.contains_key(&name) {
        return Err(ApiError::conflict(format!(
            "project {name:?} already exists"
        )));
    }
    let project = Project {
        grid,
        history: History::new(),
        protection_mapping: None,
    };
    state
        .save_project(&name, &project)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.insert(name.clone(), project);
    Ok((StatusCode::CREATED, Json(json!({ "name": name }))))
}

async fn get_grid(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<GridDto>> {
    let name = normalized_project_name(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    Ok(Json(grid_to_dto(&project.grid)))
}

async fn put_grid(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(dto): Json<GridDto>,
) -> ApiResult<Json<Value>> {
    let name = normalized_project_name(&name)?;
    let grid = grid_from_dto(&dto).map_err(ApiError::bad_request)?;
    let project = Project {
        grid,
        history: History::new(),
        protection_mapping: None,
    };
    let mut inner = state.inner.write().await;
    state
        .save_project(&name, &project)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.insert(name.clone(), project);
    Ok(Json(json!({ "name": name, "history_reset": true })))
}

async fn delete_project(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    let name = normalized_project_name(&name)?;
    let mut inner = state.inner.write().await;
    if !inner.projects.contains_key(&name) {
        return Err(ApiError::not_found(format!(
            "project {name:?} does not exist"
        )));
    }
    state
        .delete_project(&name)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.remove(&name);
    Ok(StatusCode::NO_CONTENT)
}

async fn import_csv(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = normalized_project_name(&name)?;
    let grid = import_csv_bytes(&body, &CsvOptions::default()).map_err(ApiError::bad_request)?;
    let mut inner = state.inner.write().await;
    if inner.projects.contains_key(&name) {
        return Err(ApiError::conflict(format!(
            "project {name:?} already exists"
        )));
    }
    let rows = grid.len();
    let columns = grid.column_model().len();
    let project = Project {
        grid,
        history: History::new(),
        protection_mapping: None,
    };
    state
        .save_project(&name, &project)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.insert(name.clone(), project);
    Ok((
        StatusCode::CREATED,
        Json(json!({ "name": name, "rows": rows, "columns": columns })),
    ))
}

/// Validates that an operation's captured prior state belongs to the
/// current grid. Applying and reverting on a scratch clone must restore
/// that grid exactly; otherwise undo after Apply could restore values
/// captured from a different source project.
fn validate_operation_base_state(
    operation: &refiners_core::Operation,
    grid: &refiners_core::Grid,
) -> Result<(), String> {
    let mut scratch = grid.clone();
    operation
        .apply(&mut scratch)
        .map_err(|error| format!("operation does not apply to the current grid: {error}"))?;
    operation
        .revert(&mut scratch)
        .map_err(|error| format!("operation cannot be reverted on the current grid: {error}"))?;
    if scratch != *grid {
        return Err("operation's captured prior state does not match the current grid".to_string());
    }
    Ok(())
}

async fn apply_operations(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: String,
) -> ApiResult<Json<Value>> {
    let name = normalized_project_name(&name)?;
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let log = parse_project_history_json(&body, &project.grid).map_err(ApiError::bad_request)?;
    let previous = project.clone();
    for operation in log.past {
        if let Err(error) = validate_operation_base_state(&operation, &project.grid) {
            *project = previous.clone();
            return Err(ApiError::bad_request(format!(
                "operation base-state check failed; no changes kept: {error}"
            )));
        }
        if let Err(error) = project.history.execute(operation, &mut project.grid) {
            *project = previous.clone();
            return Err(ApiError::bad_request(error));
        }
    }
    if let Err(error) = state.save_project(&name, project).await {
        *project = previous;
        return Err(ApiError::internal(error));
    }
    Ok(Json(history_to_json(&project.history)))
}

async fn get_history(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let name = normalized_project_name(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    Ok(Json(history_to_json(&project.history)))
}

async fn project_status(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let name = normalized_project_name(&name)?;
    let (rows, columns, past, future) = {
        let inner = state.inner.read().await;
        let project = inner
            .projects
            .get(&name)
            .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
        (
            project.grid.len(),
            project.grid.column_model().len(),
            project.history.past().len(),
            project.history.future().len(),
        )
    };
    let storage = state
        .storage_status(&name)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "name": name,
        "rows": rows,
        "columns": columns,
        "undo_operations": past,
        "redo_operations": future,
        "active_tasks": state.quotas.active_tasks(),
        "persistent": storage.persistent,
        "engine_version": storage.engine_version,
        "file_bytes": storage.file_bytes,
        "modified_unix_ms": storage.modified_unix_ms,
    })))
}

async fn create_checkpoint(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = normalized_project_name(&name)?;
    let project = {
        let inner = state.inner.read().await;
        inner
            .projects
            .get(&name)
            .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?
            .clone()
    };
    state
        .save_project(&name, &project)
        .await
        .map_err(ApiError::internal)?;
    let storage = state
        .storage_status(&name)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "name": name,
        "checkpoint": if storage.persistent { "saved" } else { "memory_only" },
        "persistent": storage.persistent,
        "engine_version": storage.engine_version,
        "file_bytes": storage.file_bytes,
        "modified_unix_ms": storage.modified_unix_ms,
    })))
}

async fn undo(State(state): State<AppState>, Path(name): Path<String>) -> ApiResult<Json<Value>> {
    change_history(state, name, true).await
}

async fn redo(State(state): State<AppState>, Path(name): Path<String>) -> ApiResult<Json<Value>> {
    change_history(state, name, false).await
}

async fn change_history(state: AppState, name: String, undo: bool) -> ApiResult<Json<Value>> {
    let name = normalized_project_name(&name)?;
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let previous = project.clone();
    let changed = if undo {
        project.history.undo(&mut project.grid)
    } else {
        project.history.redo(&mut project.grid)
    };
    if changed {
        if let Err(error) = state.save_project(&name, project).await {
            *project = previous;
            return Err(ApiError::internal(error));
        }
    }
    Ok(Json(json!({
        "changed": changed,
        "history": history_to_json(&project.history),
    })))
}

#[cfg(feature = "duckdb-native")]
#[derive(Deserialize)]
struct SqlQuery {
    sql: String,
}

#[cfg(feature = "duckdb-native")]
async fn duckdb_query(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<SqlQuery>,
) -> ApiResult<Json<GridDto>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    duckdb_query_impl(state, name, input).await
}

#[cfg(feature = "duckdb-native")]
async fn duckdb_query_impl(
    state: AppState,
    name: String,
    input: SqlQuery,
) -> ApiResult<Json<GridDto>> {
    let name = normalized_project_name(&name)?;
    let grid = {
        let inner = state.inner.read().await;
        inner
            .projects
            .get(&name)
            .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?
            .grid
            .clone()
    };
    let result = tokio::task::spawn_blocking(move || {
        let mut bridge =
            refiners_core::DuckDbBridge::new_restricted().map_err(|error| error.to_string())?;
        bridge
            .load_grid(&grid, "refine_grid")
            .map_err(|error| error.to_string())?;
        let result = bridge
            .query_restricted(&input.sql)
            .map_err(|error| error.to_string())?;
        Ok::<GridDto, String>(grid_to_dto(&result))
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::bad_request)?;
    Ok(Json(result))
}

#[cfg(not(feature = "duckdb-native"))]
async fn duckdb_query() -> ApiResult<Json<GridDto>> {
    Err(ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        "native DuckDB support is disabled in this build",
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum DatePrecisionDto {
    Year,
    Month,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ProtectionActionDto {
    Redact,
    Mask { keep_start: usize, keep_end: usize },
    GeneralizeDate { precision: DatePrecisionDto },
    RandomString { length: Option<usize> },
    RandomNumber { min: f64, max: f64 },
    Shuffle,
    Pseudonymize,
}

#[derive(Deserialize)]
struct SmallGroupSuppressionDto {
    columns: Vec<usize>,
    threshold: usize,
}

#[derive(Deserialize)]
struct ProtectionRequest {
    #[serde(default)]
    actions: BTreeMap<usize, ProtectionActionDto>,
    suppression: Option<SmallGroupSuppressionDto>,
    #[serde(default)]
    seal_history: bool,
}

impl ProtectionRequest {
    fn into_policy(self) -> ProtectionPolicy {
        ProtectionPolicy {
            actions: self
                .actions
                .into_iter()
                .map(|(column, action)| {
                    let action = match action {
                        ProtectionActionDto::Redact => CoreProtectionAction::Redact,
                        ProtectionActionDto::Mask {
                            keep_start,
                            keep_end,
                        } => CoreProtectionAction::Mask {
                            keep_start,
                            keep_end,
                        },
                        ProtectionActionDto::GeneralizeDate { precision } => {
                            CoreProtectionAction::GeneralizeDate(match precision {
                                DatePrecisionDto::Year => CoreDatePrecision::Year,
                                DatePrecisionDto::Month => CoreDatePrecision::Month,
                            })
                        }
                        ProtectionActionDto::RandomString { length } => {
                            CoreProtectionAction::RandomString { length }
                        }
                        ProtectionActionDto::RandomNumber { min, max } => {
                            CoreProtectionAction::RandomNumber { min, max }
                        }
                        ProtectionActionDto::Shuffle => CoreProtectionAction::Shuffle,
                        ProtectionActionDto::Pseudonymize => CoreProtectionAction::Pseudonymize,
                    };
                    (column, action)
                })
                .collect(),
            suppression: self
                .suppression
                .map(|suppression| CoreSmallGroupSuppression {
                    columns: suppression.columns,
                    threshold: suppression.threshold,
                }),
        }
    }
}

async fn protect_project(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ProtectionRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(true).map_err(quota_error)?;
    protect_project_impl(state, name, input).await
}

async fn protect_project_impl(
    state: AppState,
    name: String,
    input: ProtectionRequest,
) -> ApiResult<Json<Value>> {
    let name = normalized_project_name(&name)?;
    let seal_history = input.seal_history;
    let policy = input.into_policy();
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let previous = project.clone();
    let result = (|| {
        let mapping = project.protection_mapping.take();
        let result = protect_grid_with_mapping(&project.grid, &policy, mapping)
            .map_err(ApiError::bad_request)?;
        let report = json!({
            "changed_cells": result.report.changed_cells,
            "suppressed_rows": result.report.suppressed_rows,
            "pseudonymized_values": result.report.pseudonymized_values,
            "shuffled_columns": result.report.shuffled_columns,
            "residual_risk": result.report.residual_risk,
            "history_cleared": seal_history,
        });
        if let Some(operation) = result.operation {
            project
                .history
                .execute(operation, &mut project.grid)
                .map_err(ApiError::bad_request)?;
        }
        if seal_history {
            project.history.clear();
        }
        project.protection_mapping = result.mapping;
        Ok::<Json<Value>, ApiError>(Json(report))
    })();
    let report = match result {
        Ok(report) => report,
        Err(error) => {
            *project = previous;
            return Err(error);
        }
    };
    if let Err(error) = state.save_project(&name, project).await {
        *project = previous;
        return Err(ApiError::internal(error));
    }
    Ok(report)
}

#[derive(Deserialize)]
struct PseudonymizeRequest {
    column: usize,
    values: Vec<String>,
}

async fn pseudonymize_values(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<PseudonymizeRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(true).map_err(quota_error)?;
    pseudonymize_values_impl(state, name, input).await
}

async fn pseudonymize_values_impl(
    state: AppState,
    name: String,
    input: PseudonymizeRequest,
) -> ApiResult<Json<Value>> {
    let name = normalized_project_name(&name)?;
    if input.values.len() > 10_000 {
        return Err(ApiError::bad_request(
            "at most 10000 values can be mapped per request",
        ));
    }
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    if input.column >= project.grid.column_model().len() {
        return Err(ApiError::bad_request(
            "pseudonym column is outside the grid",
        ));
    }
    let previous = project.clone();
    let result = (|| {
        let mapping = project
            .protection_mapping
            .get_or_insert_with(Default::default);
        let mut values = Vec::with_capacity(input.values.len());
        for value in &input.values {
            values.push(
                mapping
                    .pseudonymize(input.column, value)
                    .map_err(ApiError::bad_request)?
                    .0,
            );
        }
        Ok::<Vec<String>, ApiError>(values)
    })();
    let values = match result {
        Ok(values) => values,
        Err(error) => {
            *project = previous;
            return Err(error);
        }
    };
    if let Err(error) = state.save_project(&name, project).await {
        *project = previous;
        return Err(ApiError::internal(error));
    }
    Ok(Json(json!({ "values": values })))
}

#[derive(Deserialize)]
struct FetchRequest {
    url: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    timeout_ms: Option<u64>,
    max_response_bytes: Option<usize>,
}

async fn fetch_url(
    State(state): State<AppState>,
    Json(input): Json<FetchRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    fetch_url_impl(state, input).await
}

async fn fetch_url_impl(state: AppState, input: FetchRequest) -> ApiResult<Json<Value>> {
    let timeout_ms = input.timeout_ms.unwrap_or(30_000);
    if timeout_ms == 0 || timeout_ms > 120_000 {
        return Err(ApiError::bad_request("timeout_ms must be in 1..=120000"));
    }
    let max_response_bytes = input
        .max_response_bytes
        .unwrap_or(DEFAULT_MAX_RESPONSE_BYTES);
    if max_response_bytes == 0 || max_response_bytes > DEFAULT_MAX_RESPONSE_BYTES {
        return Err(ApiError::bad_request(format!(
            "max_response_bytes must be in 1..={DEFAULT_MAX_RESPONSE_BYTES}"
        )));
    }
    refiners_core::validate_session_headers(&input.headers)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let body = fetch_text(
        &state.egress,
        &input.url,
        &input.headers,
        Duration::from_millis(timeout_ms),
        max_response_bytes,
    )
    .await
    .map_err(|error| ApiError::bad_request(error.message))?;
    Ok(Json(json!({ "body": body })))
}

async fn ai_chat(
    State(state): State<AppState>,
    Json(input): Json<ChatRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let result = ai_chat_impl(state, input).await?;
    Ok(Json(result))
}

async fn ai_chat_impl(state: AppState, input: ChatRequest) -> ApiResult<Value> {
    chat_completion(&state.ai, &state.egress, input)
        .await
        .map_err(ApiError::bad_request)
}

async fn register_recon(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(value): Json<Value>,
) -> ApiResult<StatusCode> {
    let service = ReconService::from_json(&value).map_err(recon_error)?;
    state
        .inner
        .write()
        .await
        .recon
        .register(id, service)
        .map_err(recon_error)?;
    Ok(StatusCode::CREATED)
}

async fn recon_manifest(
    State(state): State<AppState>,
    Path(service): Path<String>,
) -> ApiResult<Json<Value>> {
    let manifest = state
        .inner
        .read()
        .await
        .recon
        .manifest(&service)
        .map_err(recon_error)?;
    Ok(Json(manifest))
}

async fn reconcile(
    State(state): State<AppState>,
    Path(service): Path<String>,
    body: String,
) -> ApiResult<Json<Value>> {
    let batch = parse_payload(&body, "queries")?;
    let response = state
        .inner
        .read()
        .await
        .recon
        .reconcile(&service, &batch)
        .map_err(recon_error)?;
    Ok(Json(response))
}

#[derive(Deserialize)]
struct SuggestQuery {
    prefix: String,
    limit: Option<usize>,
}

async fn recon_suggest(
    State(state): State<AppState>,
    Path(service): Path<String>,
    Query(query): Query<SuggestQuery>,
) -> ApiResult<Json<Value>> {
    let response = state
        .inner
        .read()
        .await
        .recon
        .suggest(&service, &query.prefix, query.limit.unwrap_or(10))
        .map_err(recon_error)?;
    Ok(Json(response))
}

async fn recon_extend(
    State(state): State<AppState>,
    Path(service): Path<String>,
    body: String,
) -> ApiResult<Json<Value>> {
    let query = parse_payload(&body, "extend")?;
    let response = state
        .inner
        .read()
        .await
        .recon
        .extend(&service, &query)
        .map_err(recon_error)?;
    Ok(Json(response))
}

fn normalized_project_name(name: &str) -> ApiResult<String> {
    validate_project_name(name).map_err(ApiError::bad_request)
}

fn quota_error(error: QuotaError) -> ApiError {
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, error.to_string())
}

fn recon_error(error: ReconServerError) -> ApiError {
    match error {
        ReconServerError::DuplicateService(_) => ApiError::conflict(error),
        ReconServerError::UnknownService(_) => ApiError::not_found(error),
        ReconServerError::InvalidInput(_) | ReconServerError::LimitExceeded(_) => {
            ApiError::bad_request(error)
        }
    }
}

fn parse_payload(body: &str, form_field: &str) -> ApiResult<Value> {
    let trimmed = body.trim();
    if trimmed.starts_with('{') {
        return serde_json::from_str(trimmed).map_err(ApiError::bad_request);
    }
    let encoded = url::form_urlencoded::parse(body.as_bytes())
        .find(|(key, _)| key == form_field)
        .map(|(_, value)| value.into_owned())
        .ok_or_else(|| ApiError::bad_request(format!("missing form field {form_field:?}")))?;
    serde_json::from_str(&encoded).map_err(ApiError::bad_request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Method, Request};
    use refiners_core::{CellValue, Operation};
    use refiners_export::archive_exporter::operation_to_json;
    use refiners_web::CellDto;
    use tower::ServiceExt;

    fn test_app() -> (Router, String) {
        let state = AppState::new("127.0.0.1:3333".parse().unwrap()).unwrap();
        let token = state.auth.token().to_string();
        (router(state), token)
    }

    fn dto() -> GridDto {
        GridDto {
            columns: vec!["name".to_string()],
            key_column_index: 0,
            mode: "rows".to_string(),
            rows: vec![vec![CellDto::String("Alice".to_string())]],
            recon: None,
            ext_data: None,
            flagged: None,
            starred: None,
        }
    }

    async fn call(
        app: Router,
        token: &str,
        method: Method,
        uri: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(body))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), MAX_REQUEST_BYTES)
            .await
            .unwrap();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, value)
    }

    async fn json_call(
        app: Router,
        token: &str,
        method: Method,
        uri: &str,
        value: Value,
    ) -> (StatusCode, Value) {
        call(
            app,
            token,
            method,
            uri,
            "application/json",
            serde_json::to_vec(&value).unwrap(),
        )
        .await
    }

    #[tokio::test]
    async fn projects_operations_and_recon_round_trip() {
        let (app, token) = test_app();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({"name": "people", "grid": dto()}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let grid = grid_from_dto(&dto()).unwrap();
        let operation = Operation::set_cell(&grid, 0, 0, CellValue::string("Bob")).unwrap();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/operations",
            json!({"past": [operation_to_json(&operation)], "future": []}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, current) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(current["rows"][0][0]["string"], "Bob");

        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/redo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let service = json!({
            "name": "Example",
            "identifierSpace": "https://example.invalid/id/",
            "schemaSpace": "https://example.invalid/schema/",
            "entities": [{"id": "Q1", "name": "Alice"}]
        });
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::PUT,
            "/api/recon/services/example",
            service,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, manifest) = call(
            app.clone(),
            &token,
            Method::GET,
            "/recon/example",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(manifest["name"], "Example");
        let (status, response) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/recon/example",
            json!({"q0": {"query": "Alice"}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(response["q0"]["result"][0]["id"], "Q1");
    }

    #[tokio::test]
    async fn operations_reject_source_state_and_roll_back_every_branch() {
        let (app, token) = test_app();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({"name": "people", "grid": dto()}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let target = grid_from_dto(&dto()).unwrap();
        let valid = Operation::set_cell(&target, 0, 0, CellValue::string("Bob")).unwrap();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/operations",
            json!({"past": [operation_to_json(&valid)], "future": []}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let mut source_dto = dto();
        source_dto.rows[0][0] = CellDto::String("Source".to_string());
        let source = grid_from_dto(&source_dto).unwrap();
        let mismatched = Operation::set_cell(&source, 0, 0, CellValue::string("Charlie")).unwrap();
        let (status, error) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/operations",
            json!({
                "past": [operation_to_json(&valid), operation_to_json(&mismatched)],
                "future": []
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("base-state"));

        let (_, current) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(current["rows"][0][0]["string"], "Alice");
        let (_, history) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/history",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(history["past"].as_array().unwrap().len(), 0);
        assert_eq!(history["future"].as_array().unwrap().len(), 1);

        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/operations",
            json!({"past": [operation_to_json(&valid)], "future": []}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, current) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(current["rows"][0][0]["string"], "Bob");
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, current) = call(
            app,
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(current["rows"][0][0]["string"], "Alice");
    }

    #[cfg(feature = "duckdb-native")]
    #[tokio::test]
    async fn persistent_projects_survive_restart_with_history_and_checkpoints() {
        struct TestDirectory(std::path::PathBuf);
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn app_at(directory: &std::path::Path) -> (Router, String) {
            let state = AppState::with_persistent_services(
                "127.0.0.1:3333".parse().unwrap(),
                crate::transport::EgressPolicy::default(),
                crate::ai::AiConfig::default(),
                directory.to_path_buf(),
            )
            .unwrap();
            let token = state.auth.token().to_string();
            (router(state), token)
        }

        let mut random = [0u8; 12];
        getrandom::fill(&mut random).unwrap();
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let directory = TestDirectory(std::env::temp_dir().join(format!(
            "refiners-routes-{}-{suffix}",
            std::process::id()
        )));
        let (app, token) = app_at(&directory.0);
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({"name": "people", "grid": dto()}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let grid = grid_from_dto(&dto()).unwrap();
        let operation = Operation::set_cell(&grid, 0, 0, CellValue::string("Bob")).unwrap();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/operations",
            json!({"past": [operation_to_json(&operation)], "future": []}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, checkpoint) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/checkpoints",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(checkpoint["checkpoint"], "saved");
        assert_eq!(checkpoint["persistent"], true);
        assert_eq!(checkpoint["engine_version"], "2.0.1");
        let (status, project_status) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/status",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(project_status["undo_operations"], 1);
        assert!(project_status["file_bytes"].as_u64().unwrap() > 0);
        let (status, queried) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/duckdb/query",
            json!({"sql": "SELECT name FROM refine_grid"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(queried["rows"][0][0]["string"], "Bob");
        drop(app);

        let (app, token) = app_at(&directory.0);
        let (_, restored) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(restored["rows"][0][0]["string"], "Bob");
        let (_, undone) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(undone["changed"], true);
        let (_, restored) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(restored["rows"][0][0]["string"], "Alice");
        let (_, redone) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/redo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(redone["changed"], true);
        let (_, projects) = call(
            app,
            &token,
            Method::GET,
            "/api/projects",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(projects.as_array().unwrap().len(), 1);
        assert_eq!(projects[0]["name"], "people");
    }

    #[tokio::test]
    async fn ai_is_off_by_default_on_http_routes() {
        let (app, token) = test_app();
        let (status, health) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/health",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(health["ai"]["enabled"], false);
        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/ai/chat",
            json!({"messages": [{"role": "user", "content": "hello"}]}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn protection_keeps_mappings_private_and_fetch_is_default_deny() {
        let (app, token) = test_app();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({"name": "people", "grid": dto()}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, report) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/protect",
            json!({"actions": {"0": {"type": "pseudonymize"}}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(report["changed_cells"], 1);
        assert!(!report.to_string().contains("Alice"));
        let (_, protected) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        let pseudonym = protected["rows"][0][0]["string"]
            .as_str()
            .unwrap()
            .to_string();
        assert_ne!(pseudonym, "Alice");
        let (status, mapped) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/protection/pseudonymize",
            json!({"column": 0, "values": ["Alice"]}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(mapped["values"][0].as_str().unwrap(), pseudonym);
        let (status, repeated) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/protect",
            json!({"actions": {"0": {"type": "pseudonymize"}}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(repeated["changed_cells"], 0);

        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/redo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, redone) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(redone["rows"][0][0]["string"].as_str().unwrap(), pseudonym);
        let (status, sealed) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/protect",
            json!({
                "actions": {"0": {"type": "pseudonymize"}},
                "seal_history": true
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(sealed["history_cleared"], true);
        let (_, undone) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(undone["changed"], false);

        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/fetch",
            json!({"url": "https://example.com/"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        for url in [
            "http://127.0.0.1:8080/",
            "http://localhost:8080/",
            "http://[::1]:8080/",
        ] {
            let (status, _) = json_call(
                app.clone(),
                &token,
                Method::POST,
                "/api/fetch",
                json!({"url": url}),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "expected deny for {url}");
        }

        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/fetch",
            json!({
                "url": "https://example.com/",
                "headers": [["Accept", "text/plain"], ["accept", "application/json"]]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[cfg(feature = "duckdb-native")]
    #[tokio::test]
    async fn persistent_duckdb_query_is_isolated_from_metadata_and_external_access() {
        struct TestDirectory(std::path::PathBuf);
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let mut random = [0u8; 12];
        getrandom::fill(&mut random).unwrap();
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let directory = TestDirectory(std::env::temp_dir().join(format!(
            "refiners-query-iso-{}-{suffix}",
            std::process::id()
        )));
        let state = AppState::with_persistent_services(
            "127.0.0.1:3333".parse().unwrap(),
            crate::transport::EgressPolicy::default(),
            crate::ai::AiConfig::default(),
            directory.0.clone(),
        )
        .unwrap();
        let token = state.auth.token().to_string();
        let app = router(state);
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/import/csv",
            "text/csv",
            b"name,age\nAlice,30\nBob,25\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, result) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/duckdb/query",
            json!({"sql": "SELECT name FROM refine_grid ORDER BY name"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["rows"][0][0]["string"], "Alice");

        for sql in [
            "SELECT * FROM refiners_meta",
            "SELECT * FROM read_csv_auto('/etc/hostname')",
            "SELECT * FROM glob('/etc/*')",
            "SET enable_external_access = true",
            "DROP TABLE refine_grid",
        ] {
            let (status, _) = json_call(
                app.clone(),
                &token,
                Method::POST,
                "/api/projects/people/duckdb/query",
                json!({"sql": sql}),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "expected rejection for {sql}");
        }
    }

    #[cfg(feature = "duckdb-native")]
    #[tokio::test]
    async fn csv_and_duckdb_queries_are_read_only() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/import/csv",
            "text/csv",
            b"name,age\nAlice,30\nBob,25\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, result) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/duckdb/query",
            json!({"sql": "SELECT name FROM refine_grid ORDER BY name"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["rows"][0][0]["string"], "Alice");
        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/people/duckdb/query",
            json!({"sql": "DROP TABLE refine_grid"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
