use super::*;
use crate::ai::ChatRequest as AiChatRequest;
use refiners_core::{
    search_rows, transform_column_with_options, MatchScope, OnError, Operation, SearchMode,
    SearchParams, TransformOptions,
};
use serde::de::DeserializeOwned;

pub(super) async fn handle_mcp(
    State(state): State<AppState>,
    Json(request): Json<Value>,
) -> Response {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let valid = request
        .as_object()
        .is_some_and(|object| object.get("jsonrpc").and_then(Value::as_str) == Some("2.0"))
        && request.get("method").and_then(Value::as_str).is_some()
        && request
            .get("id")
            .map(|id| id.is_string() || id.is_number() || id.is_null())
            .unwrap_or(true);
    if !valid {
        return json_rpc_error(id, McpError::new(-32600, "invalid JSON-RPC 2.0 request"));
    }
    let notification = request.get("id").is_none();
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .expect("validated method");
    if method == "notifications/initialized" {
        return StatusCode::ACCEPTED.into_response();
    }
    match dispatch(state, method, request.get("params")).await {
        Ok(result) => Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response(),
        Err(_) if notification => StatusCode::ACCEPTED.into_response(),
        Err(error) => json_rpc_error(id, error),
    }
}

async fn dispatch(
    state: AppState,
    method: &str,
    params: Option<&Value>,
) -> Result<Value, McpError> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "refiners", "version": "0.1.0"},
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_definitions()})),
        "tools/call" => {
            let params =
                params.ok_or_else(|| McpError::new(-32602, "missing tools/call params"))?;
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| McpError::new(-32602, "tools/call requires a tool name"))?;
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            call_tool(state, name, arguments).await
        }
        _ => Err(McpError::new(-32601, format!("method not found: {method}"))),
    }
}

async fn call_tool(state: AppState, name: &str, arguments: Value) -> Result<Value, McpError> {
    let protection = matches!(name, "protect_project" | "pseudonymize_values");
    let _permit = state
        .quotas
        .acquire(protection)
        .map_err(|error| McpError::new(-32001, error.to_string()))?;
    let result = call_tool_inner(state, name, arguments).await?;
    Ok(json!({
        "content": [{"type": "text", "text": result.to_string()}],
        "structuredContent": result,
        "isError": false,
    }))
}

async fn call_tool_inner(state: AppState, name: &str, arguments: Value) -> Result<Value, McpError> {
    match name {
        "list_projects" => {
            let Json(value) = list_projects(State(state)).await;
            Ok(value)
        }
        "get_project" => {
            let args: NameArgs = parse_args(arguments)?;
            let Json(grid) = get_grid(State(state), Path(args.name))
                .await
                .map_err(task_error)?;
            to_value(grid)
        }
        "create_project" => {
            let args: CreateProject = parse_args(arguments)?;
            let (_, Json(value)) = create_project(State(state), Json(args))
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_csv" => {
            let args: ImportCsvArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_csv(
                State(state),
                Path(args.name),
                Bytes::from(args.csv.into_bytes()),
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "transform_column" => {
            let args: TransformArgs = parse_args(arguments)?;
            transform_project(state, args).await
        }
        "search" => {
            let args: SearchArgs = parse_args(arguments)?;
            search_project(state, args).await
        }
        "apply_operations" => {
            let args: OperationsArgs = parse_args(arguments)?;
            let body = serde_json::to_string(&args.history)
                .map_err(|error| McpError::new(-32602, error.to_string()))?;
            let Json(value) = apply_operations(State(state), Path(args.name), body)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "undo" => {
            let args: NameArgs = parse_args(arguments)?;
            let Json(value) = undo(State(state), Path(args.name))
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "redo" => {
            let args: NameArgs = parse_args(arguments)?;
            let Json(value) = redo(State(state), Path(args.name))
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "protect_project" => {
            let args: ProtectionToolArgs = parse_args(arguments)?;
            let Json(value) = protect_project_impl(state, args.name, args.policy)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "pseudonymize_values" => {
            let args: PseudonymizeToolArgs = parse_args(arguments)?;
            let Json(value) = pseudonymize_values_impl(
                state,
                args.name,
                PseudonymizeRequest {
                    column: args.column,
                    values: args.values,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        #[cfg(feature = "duckdb-native")]
        "duckdb_query" => {
            let args: DuckDbToolArgs = parse_args(arguments)?;
            let Json(grid) = duckdb_query_impl(state, args.name, SqlQuery { sql: args.sql })
                .await
                .map_err(task_error)?;
            to_value(grid)
        }
        "fetch_url" => {
            let args: FetchRequest = parse_args(arguments)?;
            let Json(value) = fetch_url_impl(state, args).await.map_err(task_error)?;
            Ok(value)
        }
        "ai_chat" => {
            let args: AiChatRequest = parse_args(arguments)?;
            ai_chat_impl(state, args).await.map_err(task_error)
        }
        _ => Err(McpError::new(-32602, format!("unknown tool: {name}"))),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameArgs {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportCsvArgs {
    name: String,
    csv: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum OnErrorDto {
    FailFast,
    KeepOriginal,
    StoreError,
    StoreBlank,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransformArgs {
    name: String,
    column: usize,
    expression: String,
    on_error: Option<OnErrorDto>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    name: String,
    query: String,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OperationsArgs {
    name: String,
    history: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProtectionToolArgs {
    name: String,
    policy: ProtectionRequest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PseudonymizeToolArgs {
    name: String,
    column: usize,
    values: Vec<String>,
}

#[cfg(feature = "duckdb-native")]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DuckDbToolArgs {
    name: String,
    sql: String,
}

async fn transform_project(state: AppState, args: TransformArgs) -> Result<Value, McpError> {
    let name = normalized_project_name(&args.name).map_err(task_error)?;
    let on_error = match args.on_error.unwrap_or(OnErrorDto::FailFast) {
        OnErrorDto::FailFast => OnError::FailFast,
        OnErrorDto::KeepOriginal => OnError::KeepOriginal,
        OnErrorDto::StoreError => OnError::StoreError,
        OnErrorDto::StoreBlank => OnError::StoreBlank,
    };
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))
        .map_err(task_error)?;
    let values = transform_column_with_options(
        &project.grid,
        args.column,
        &args.expression,
        &TransformOptions { on_error },
    )
    .map_err(|error| McpError::new(-32000, error.to_string()))?;
    let mut changes = Vec::new();
    for (row, value) in values.into_iter().enumerate() {
        let original = project.grid.rows()[row]
            .get(args.column)
            .expect("validated column")
            .value();
        if original != &value {
            changes.push((row, value));
        }
    }
    let changed_cells = changes.len();
    if !changes.is_empty() {
        let previous = project.clone();
        let operation = Operation::mass_edit(&project.grid, args.column, changes)
            .map_err(|error| McpError::new(-32000, error.to_string()))?;
        project
            .history
            .execute(operation, &mut project.grid)
            .map_err(|error| McpError::new(-32000, error.to_string()))?;
        if let Err(error) = state.save_project(&name, project).await {
            *project = previous;
            return Err(McpError::new(-32000, error.to_string()));
        }
    }
    Ok(json!({
        "changed_cells": changed_cells,
        "history": history_to_json(&project.history),
    }))
}

async fn search_project(state: AppState, args: SearchArgs) -> Result<Value, McpError> {
    let name = normalized_project_name(&args.name).map_err(task_error)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))
        .map_err(task_error)?;
    let result = search_rows(
        &project.grid,
        &SearchParams {
            query: args.query,
            columns: Vec::new(),
            mode: SearchMode::Contains,
            scope: MatchScope::Any,
            limit: Some(args.limit.unwrap_or(100).clamp(1, 1_000)),
        },
    )
    .map_err(|error| McpError::new(-32000, error.to_string()))?;
    Ok(json!({
        "row_indices": result.row_indices,
        "total_matches": result.total_matches,
        "truncated": result.truncated,
    }))
}

fn parse_args<T: DeserializeOwned>(value: Value) -> Result<T, McpError> {
    serde_json::from_value(value).map_err(|error| McpError::new(-32602, error.to_string()))
}

fn to_value<T: serde::Serialize>(value: T) -> Result<Value, McpError> {
    serde_json::to_value(value).map_err(|error| McpError::new(-32603, error.to_string()))
}

fn task_error(error: ApiError) -> McpError {
    McpError::new(-32000, error.message)
}

#[derive(Debug)]
struct McpError {
    code: i64,
    message: String,
}

impl McpError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

fn json_rpc_error(id: Value, error: McpError) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": error.code, "message": error.message},
    }))
    .into_response()
}

fn tool_definitions() -> Value {
    let mut tools = json!([
        tool(
            "list_projects",
            "List native projects",
            object_schema(json!({}), &[])
        ),
        tool(
            "get_project",
            "Load a project grid",
            object_schema(json!({"name": {"type": "string"}}), &["name"])
        ),
        tool(
            "create_project",
            "Create a project from a grid DTO",
            object_schema(
                json!({"name": {"type": "string"}, "grid": {"type": "object"}}),
                &["name", "grid"]
            )
        ),
        tool(
            "import_csv",
            "Create a project from CSV text",
            object_schema(
                json!({"name": {"type": "string"}, "csv": {"type": "string"}}),
                &["name", "csv"]
            )
        ),
        tool(
            "transform_column",
            "Apply an undoable GREL transform",
            object_schema(
                json!({"name": {"type": "string"}, "column": {"type": "integer", "minimum": 0}, "expression": {"type": "string"}, "on_error": {"enum": ["fail_fast", "keep_original", "store_error", "store_blank"]}}),
                &["name", "column", "expression"]
            )
        ),
        tool(
            "search",
            "Search all columns",
            object_schema(
                json!({"name": {"type": "string"}, "query": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 1000}}),
                &["name", "query"]
            )
        ),
        tool(
            "apply_operations",
            "Apply an exported operation history",
            object_schema(
                json!({"name": {"type": "string"}, "history": {"type": "object"}}),
                &["name", "history"]
            )
        ),
        tool(
            "undo",
            "Undo the latest project operation",
            object_schema(json!({"name": {"type": "string"}}), &["name"])
        ),
        tool(
            "redo",
            "Redo the latest undone operation",
            object_schema(json!({"name": {"type": "string"}}), &["name"])
        ),
        tool(
            "protect_project",
            "Apply personal-data protection",
            object_schema(
                json!({"name": {"type": "string"}, "policy": {"type": "object"}}),
                &["name", "policy"]
            )
        ),
        tool(
            "pseudonymize_values",
            "Map values with the in-memory pseudonym policy",
            object_schema(
                json!({"name": {"type": "string"}, "column": {"type": "integer", "minimum": 0}, "values": {"type": "array", "items": {"type": "string"}}}),
                &["name", "column", "values"]
            )
        ),
        tool(
            "duckdb_query",
            "Run a read-only DuckDB 2.0.1 query",
            object_schema(
                json!({"name": {"type": "string"}, "sql": {"type": "string"}}),
                &["name", "sql"]
            )
        ),
        tool(
            "fetch_url",
            "Fetch a URL through the default-deny egress policy",
            object_schema(
                json!({"url": {"type": "string"}, "headers": {"type": "array"}, "timeout_ms": {"type": "integer"}, "max_response_bytes": {"type": "integer"}}),
                &["url"]
            )
        ),
        tool(
            "ai_chat",
            "Chat with an explicitly enabled AI provider",
            object_schema(
                json!({"messages": {"type": "array"}, "provider": {"enum": ["local", "remote"]}, "model": {"type": "string"}}),
                &["messages"]
            )
        ),
    ]);
    if !cfg!(feature = "duckdb-native") {
        tools
            .as_array_mut()
            .expect("tool array")
            .retain(|tool| tool["name"] != "duckdb_query");
    }
    tools
}

fn tool(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
    })
}

fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Method, Request};
    use tower::ServiceExt;

    fn test_app() -> (Router, String) {
        let state = AppState::new("127.0.0.1:3333".parse().unwrap()).unwrap();
        let token = state.auth.token().to_string();
        (router(state), token)
    }

    async fn call(app: Router, token: &str, value: Value) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&value).unwrap()))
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

    async fn rpc(app: Router, token: &str, id: u64, method: &str, params: Value) -> Value {
        let (_, value) = call(
            app,
            token,
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
        .await;
        value
    }

    #[tokio::test]
    async fn initialize_and_tool_discovery_work() {
        let (app, token) = test_app();
        let initialized = rpc(app.clone(), &token, 1, "initialize", json!({})).await;
        assert_eq!(initialized["result"]["serverInfo"]["name"], "refiners");
        let listed = rpc(app, &token, 2, "tools/list", json!({})).await;
        let tools = listed["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|tool| tool["name"] == "transform_column"));
        assert!(tools.iter().any(|tool| tool["name"] == "ai_chat"));
        if !cfg!(feature = "duckdb-native") {
            assert!(!tools.iter().any(|tool| tool["name"] == "duckdb_query"));
        }
    }

    #[tokio::test]
    async fn deterministic_tools_work_while_ai_is_off() {
        let (app, token) = test_app();
        let created = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "create_project",
                "arguments": {
                    "name": "people",
                    "grid": {
                        "columns": ["name"],
                        "key_column_index": 0,
                        "mode": "rows",
                        "rows": [[{"string": " Alice "}]]
                    }
                }
            }),
        )
        .await;
        assert_eq!(created["result"]["structuredContent"]["name"], "people");

        let transformed = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({
                "name": "transform_column",
                "arguments": {"name": "people", "column": 0, "expression": "value.trim()"}
            }),
        )
        .await;
        assert_eq!(
            transformed["result"]["structuredContent"]["changed_cells"],
            1
        );

        let project = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({"name": "get_project", "arguments": {"name": "people"}}),
        )
        .await;
        assert_eq!(
            project["result"]["structuredContent"]["rows"][0][0]["string"],
            "Alice"
        );
        let found = rpc(
            app.clone(),
            &token,
            4,
            "tools/call",
            json!({"name": "search", "arguments": {"name": "people", "query": "alice"}}),
        )
        .await;
        assert_eq!(found["result"]["structuredContent"]["total_matches"], 1);

        let ai = rpc(
            app.clone(),
            &token,
            5,
            "tools/call",
            json!({
                "name": "ai_chat",
                "arguments": {"messages": [{"role": "user", "content": "hello"}]}
            }),
        )
        .await;
        assert_eq!(ai["error"]["code"], -32000);
        assert!(ai["error"]["message"]
            .as_str()
            .unwrap()
            .contains("AI is off"));

        #[cfg(feature = "duckdb-native")]
        let duckdb = rpc(
            app,
            &token,
            6,
            "tools/call",
            json!({
                "name": "duckdb_query",
                "arguments": {"name": "people", "sql": "SELECT name FROM refine_grid"}
            }),
        )
        .await;
        #[cfg(feature = "duckdb-native")]
        assert_eq!(
            duckdb["result"]["structuredContent"]["rows"][0][0]["string"],
            "Alice"
        );
    }

    #[cfg(feature = "duckdb-native")]
    #[tokio::test]
    async fn transform_column_persists_across_restart() {
        struct TestDirectory(std::path::PathBuf);
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn app_at(directory: &std::path::Path) -> (axum::Router, String) {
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
            "refiners-mcp-persist-{}-{suffix}",
            std::process::id()
        )));

        let (app, token) = app_at(&directory.0);
        let imported = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_csv",
                "arguments": {"name": "people", "csv": "name\n Alice \n"}
            }),
        )
        .await;
        assert_eq!(imported["result"]["structuredContent"]["rows"], 1);

        let transformed = rpc(
            app,
            &token,
            2,
            "tools/call",
            json!({
                "name": "transform_column",
                "arguments": {"name": "people", "column": 0, "expression": "value.trim()"}
            }),
        )
        .await;
        assert_eq!(
            transformed["result"]["structuredContent"]["changed_cells"],
            1
        );

        let (reloaded, reloaded_token) = app_at(&directory.0);
        let project = rpc(
            reloaded,
            &reloaded_token,
            3,
            "tools/call",
            json!({"name": "get_project", "arguments": {"name": "people"}}),
        )
        .await;
        assert_eq!(
            project["result"]["structuredContent"]["rows"][0][0]["string"],
            "Alice"
        );
    }
}
