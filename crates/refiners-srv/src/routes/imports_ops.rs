use super::{ins_imp_proj, norm_proj, quota_error, ApiError, ApiResult};
use crate::state::{AppState, Project};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use refiners_core::importer::{
    import_csv_bytes, import_json, import_project_archive, import_xls, import_xml, CsvOptions,
    JsonOptions, XlsOptions, XmlOptions,
};
use refiners_core::{CellValue, Grid, GridMode, Operation, RefineError, TransformOptions};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

fn mode_store() -> &'static Mutex<BTreeMap<String, GridMode>> {
    static MODES: OnceLock<Mutex<BTreeMap<String, GridMode>>> = OnceLock::new();
    MODES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

pub(super) fn import_routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{name}/import/tsv", post(import_tsv))
        .route("/api/projects/{name}/import/json", post(import_json_rt))
        .route("/api/projects/{name}/import/xml", post(import_xml_rt))
        .route("/api/projects/{name}/import/xlsx", post(import_xlsx))
        .route("/api/projects/{name}/import/ods", post(import_ods))
        .route("/api/projects/{name}/import/archive", post(import_archive))
}

async fn import_tsv(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let grid = import_csv_bytes(&body, &CsvOptions::tsv()).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_json_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let text = std::str::from_utf8(&body)
        .map_err(|error| ApiError::bad_request(format!("JSON input is not valid UTF-8: {error}")))?;
    let grid = import_json(text, &JsonOptions::default()).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_xml_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let text = std::str::from_utf8(&body)
        .map_err(|error| ApiError::bad_request(format!("XML input is not valid UTF-8: {error}")))?;
    let grid = import_xml(text, &XmlOptions::default()).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_xlsx(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let grid = import_xls(&body, &XlsOptions::default()).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_ods(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let grid = import_xls(&body, &XlsOptions::default()).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_archive(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let (grid, history) = import_project_archive(&body).map_err(ApiError::bad_request)?;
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
        history,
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

pub(super) fn build_add_column_op(
    grid: &Grid,
    name: String,
    column: Option<usize>,
    expression: Option<String>,
    insert_at: Option<usize>,
) -> Result<Operation, RefineError> {
    let width = grid.column_model().len();
    let source_col = column.unwrap_or(0);
    if source_col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: source_col,
            len: width,
        });
    }
    let target_index = match insert_at {
        Some(idx) if idx > width => {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index: idx,
                len: width,
            });
        }
        Some(idx) => idx,
        None => source_col + 1,
    };
    let expr = expression
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let op = match expr {
        Some(expr) => {
            Operation::add_column(grid, source_col, &name, expr, &TransformOptions::default())?
        }
        None => {
            if grid.column_model().names().iter().any(|n| n == &name) {
                return Err(RefineError::DuplicateColumnName(name));
            }
            Operation::AddColumn {
                index: target_index,
                name,
                values: vec![CellValue::Null; grid.len()],
                old_key_column_index: grid.column_model().key_column_index(),
            }
        }
    };
    match op {
        Operation::AddColumn {
            name,
            values,
            old_key_column_index,
            ..
        } => Ok(Operation::AddColumn {
            index: target_index,
            name,
            values,
            old_key_column_index,
        }),
        other => Ok(other),
    }
}

#[derive(Deserialize)]
pub(super) struct ModeRequest {
    mode: String,
}

pub(super) async fn set_mode(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ModeRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let (mode, mode_str) = match input.mode.as_str() {
        "rows" => (GridMode::Rows, "rows"),
        "records" => (GridMode::Records, "records"),
        other => {
            return Err(ApiError::bad_request(format!(
                "invalid mode {other:?}; expected \"rows\" or \"records\""
            )));
        }
    };
    let count = {
        let inner = state.inner.read().await;
        let project = inner
            .projects
            .get(&name)
            .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
        match mode {
            GridMode::Rows => project.grid.len(),
            GridMode::Records => project.grid.records().len(),
        }
    };
    mode_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(name, mode);
    Ok(Json(json!({ "mode": mode_str, "count": count })))
}

#[cfg(test)]
mod tests {
    use super::super::{router, MAX_REQUEST_BYTES};
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Method, Request};
    use refiners_core::{ColumnModel, History, Row};
    use refiners_export::{
        export_ods, export_project_archive, export_xlsx, OdsExportOptions, XlsxExportOptions,
    };
    use tower::ServiceExt;

    fn test_app() -> (Router, String) {
        let state = AppState::new("127.0.0.1:3333".parse().unwrap()).unwrap();
        let token = state.auth.token().to_string();
        (router(state), token)
    }

    fn sample_grid() -> Grid {
        let cols = ColumnModel::new(vec!["id".to_string(), "name".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::String("1".to_string()),
                CellValue::String("Alice".to_string()),
            ]),
            Row::from_values(vec![
                CellValue::Null,
                CellValue::String("Bob".to_string()),
            ]),
            Row::from_values(vec![
                CellValue::String("2".to_string()),
                CellValue::String("Cara".to_string()),
            ]),
        ];
        Grid::with_rows(cols, rows).unwrap()
    }

    async fn call(
        app: Router,
        token: &str,
        method: Method,
        uri: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(body))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), MAX_REQUEST_BYTES)
            .await
            .unwrap();
        let val = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, val)
    }

    // TSV import creates project, rejects duplicates with 409, and bad input with 400.
    #[tokio::test]
    async fn import_tsv_and_errors() {
        let (app, tok) = test_app();
        let tsv = b"id\tname\n1\tAlice\n2\tBob\n".to_vec();
        let (st, v) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-tsv/import/tsv",
            "text/tab-separated-values",
            tsv.clone(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(v, json!({ "name": "p-tsv", "rows": 2, "columns": 2 }));

        let (st, _) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-tsv/import/tsv",
            "text/tab-separated-values",
            tsv,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let (st, _) = call(
            app,
            &tok,
            Method::POST,
            "/api/projects/p-tsv-bad/import/tsv",
            "text/tab-separated-values",
            Vec::new(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }

    // JSON import accepts valid JSON arrays and rejects invalid payloads.
    #[tokio::test]
    async fn import_json_and_invalid() {
        let (app, tok) = test_app();
        let payload = br#"[{"id":1,"name":"Alice"},{"id":2,"name":"Bob"}]"#.to_vec();
        let (st, v) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-json/import/json",
            "application/json",
            payload,
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(v, json!({ "name": "p-json", "rows": 2, "columns": 2 }));

        let (st, _) = call(
            app,
            &tok,
            Method::POST,
            "/api/projects/p-json-bad/import/json",
            "application/json",
            b"{bad".to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }

    // XML import parses row elements and rejects malformed XML.
    #[tokio::test]
    async fn import_xml_and_invalid() {
        let (app, tok) = test_app();
        let xml = b"<rows><row><id>1</id><name>Alice</name></row><row><id>2</id><name>Bob</name></row></rows>".to_vec();
        let (st, v) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-xml/import/xml",
            "application/xml",
            xml,
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(v, json!({ "name": "p-xml", "rows": 2, "columns": 2 }));

        let (st, _) = call(
            app,
            &tok,
            Method::POST,
            "/api/projects/p-xml-bad/import/xml",
            "application/xml",
            b"<broken>".to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }

    // XLSX import round-trips exported workbook bytes.
    #[tokio::test]
    async fn import_xlsx_round_trip() {
        let (app, tok) = test_app();
        let grid = sample_grid();
        let xlsx = export_xlsx(&grid, &XlsxExportOptions::default()).unwrap();
        let (st, v) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-xlsx/import/xlsx",
            "application/octet-stream",
            xlsx,
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(v, json!({ "name": "p-xlsx", "rows": 3, "columns": 2 }));

        let (st, _) = call(
            app,
            &tok,
            Method::POST,
            "/api/projects/p-xlsx-bad/import/xlsx",
            "application/octet-stream",
            b"not-an-xlsx".to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }

    // ODS import round-trips exported OpenDocument bytes.
    #[tokio::test]
    async fn import_ods_round_trip() {
        let (app, tok) = test_app();
        let grid = sample_grid();
        let ods = export_ods(&grid, &OdsExportOptions::default()).unwrap();
        let (st, v) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-ods/import/ods",
            "application/octet-stream",
            ods,
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(v, json!({ "name": "p-ods", "rows": 3, "columns": 2 }));

        let (st, _) = call(
            app,
            &tok,
            Method::POST,
            "/api/projects/p-ods-bad/import/ods",
            "application/octet-stream",
            b"not-an-ods".to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }

    // Archive import restores grid and history from .tar.gz archive bytes.
    #[tokio::test]
    async fn import_archive_round_trip() {
        let (app, tok) = test_app();
        let mut grid = sample_grid();
        let mut history = History::new();
        let op = Operation::RenameColumn {
            index: 1,
            old: "name".to_string(),
            new: "full_name".to_string(),
        };
        history.execute(op, &mut grid).unwrap();
        let archive = export_project_archive(&grid, &history, None).unwrap();

        let (st, v) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-arch/import/archive",
            "application/gzip",
            archive,
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(v, json!({ "name": "p-arch", "rows": 3, "columns": 2 }));

        let (st, hist) = call(
            app.clone(),
            &tok,
            Method::GET,
            "/api/projects/p-arch/history",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(hist["past"].as_array().unwrap().len(), 1);

        let (st, _) = call(
            app,
            &tok,
            Method::POST,
            "/api/projects/p-arch-bad/import/archive",
            "application/gzip",
            b"not-gzip".to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }

    // AddColumn (null + GREL expr) and RemoveColumn are undoable via /ops.
    #[tokio::test]
    async fn add_and_remove_col_ops_undo() {
        let (app, tok) = test_app();
        let tsv = b"id\tname\n1\talice\n2\tbob\n".to_vec();
        let (st, _) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-col/import/tsv",
            "text/tab-separated-values",
            tsv,
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        // Null-filled column inserted at index 2.
        let body = serde_json::to_vec(&json!({
            "op": "add_column",
            "name": "notes",
            "insert_at": 2,
        }))
        .unwrap();
        let (st, v) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-col/ops",
            "application/json",
            body,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v["columns"], 3);

        // GREL-computed column based on column 1.
        let body = serde_json::to_vec(&json!({
            "op": "add_column",
            "name": "upper",
            "column": 1,
            "expression": "value.toUppercase()",
        }))
        .unwrap();
        let (st, v) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-col/ops",
            "application/json",
            body,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v["columns"], 4);

        let (_, grid) = call(
            app.clone(),
            &tok,
            Method::GET,
            "/api/projects/p-col/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(grid["columns"], json!(["id", "name", "upper", "notes"]));
        assert_eq!(grid["rows"][0][2], json!({ "string": "ALICE" }));
        assert_eq!(grid["rows"][0][3], json!("null"));

        // Remove column 2 ("upper") then undo to restore it.
        let body = serde_json::to_vec(&json!({
            "op": "remove_column",
            "column": 2,
        }))
        .unwrap();
        let (st, v) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-col/ops",
            "application/json",
            body,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v["columns"], 3);

        let (st, _) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-col/undo",
            "application/json",
            b"{}".to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (_, grid) = call(
            app,
            &tok,
            Method::GET,
            "/api/projects/p-col/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(grid["columns"], json!(["id", "name", "upper", "notes"]));
        assert_eq!(grid["rows"][1][2], json!({ "string": "BOB" }));
    }

    // Mode toggle returns row/record counts and rejects invalid mode or missing project.
    #[tokio::test]
    async fn mode_toggle_counts_and_errors() {
        let (app, tok) = test_app();
        let tsv = b"id\tname\n1\tAlice\n\tBob\n2\tCara\n".to_vec();
        let (st, _) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-mode/import/tsv",
            "text/tab-separated-values",
            tsv,
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, v) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-mode/mode",
            "application/json",
            br#"{"mode":"rows"}"#.to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v, json!({ "mode": "rows", "count": 3 }));

        let (st, v) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-mode/mode",
            "application/json",
            br#"{"mode":"records"}"#.to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v, json!({ "mode": "records", "count": 2 }));

        let (st, _) = call(
            app.clone(),
            &tok,
            Method::POST,
            "/api/projects/p-mode/mode",
            "application/json",
            br#"{"mode":"bogus"}"#.to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, _) = call(
            app,
            &tok,
            Method::POST,
            "/api/projects/missing/mode",
            "application/json",
            br#"{"mode":"rows"}"#.to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }
}
