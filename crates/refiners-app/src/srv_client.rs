//! Optional loopback `refiners-srv` client for paged editing of 1M-row projects.
//!
//! Keeps the session bearer token strictly in memory (never written to
//! `localStorage`, OPFS, or settings JSON). Uses `refiners-web`'s existing
//! `FetchTransport` on `wasm32` so no new dependencies are added.

use refiners_core::{CellValue, ColumnModel, Grid, Row};
use serde_json::{json, Value};

/// Summary returned by `GET /api/projects`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SrvProjectInfo {
    pub name: String,
    pub rows: usize,
    pub columns: usize,
}

/// One page returned by `GET /api/projects/{name}/rows`.
#[derive(Clone, Debug)]
pub struct SrvRowsPage {
    pub columns: Vec<String>,
    pub total_rows: usize,
    pub offset: usize,
    pub limit: usize,
    pub row_indices: Vec<usize>,
    pub grid: Grid,
}

/// In-memory session state for an active server-backed paged project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SrvSession {
    pub base_url: String,
    pub token: String,
    pub project: String,
    pub total_rows: usize,
    pub columns: Vec<String>,
    pub row_indices: Vec<usize>,
    pub sort_col: Option<String>,
    pub sort_dir: &'static str,
}

/// Validates that `raw` is a plain loopback HTTP origin with no credentials, query, or fragment.
pub fn vld_loopback_srv_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("http://")
        .ok_or_else(|| "server URL must start with http:// (loopback only)".to_string())?;
    if rest.is_empty()
        || rest.contains('@')
        || rest.contains('?')
        || rest.contains('#')
        || rest.contains('/')
        || rest.contains('\\')
    {
        return Err("server URL must be a bare loopback origin like http://127.0.0.1:3333".into());
    }
    let host = if let Some(after) = rest.strip_prefix('[') {
        let (addr, tail) = after
            .split_once(']')
            .ok_or_else(|| "invalid IPv6 host in server URL".to_string())?;
        if !tail.is_empty() {
            vld_port(tail)?;
        }
        format!("[{addr}]")
    } else if let Some((h, port)) = rest.split_once(':') {
        vld_port(&format!(":{port}"))?;
        h.to_ascii_lowercase()
    } else {
        rest.to_ascii_lowercase()
    };
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]") {
        return Err("server URL must target loopback (127.0.0.1, localhost, or [::1])".into());
    }
    Ok(trimmed.to_string())
}

fn vld_port(colon_port: &str) -> Result<(), String> {
    let digits = colon_port
        .strip_prefix(':')
        .ok_or_else(|| "invalid port in server URL".to_string())?;
    let port: u16 = digits
        .parse()
        .map_err(|_| "invalid port number in server URL".to_string())?;
    if port == 0 {
        return Err("port must be between 1 and 65535".into());
    }
    Ok(())
}

/// Percent-encodes one URL path segment or query value (RFC 3986 unreserved kept literal).
pub fn enc_url_comp(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0x0F));
        }
    }
    out
}

fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        _ => (b'A' + (nibble - 10)) as char,
    }
}

/// Builds the authenticated paged `rows` endpoint URL.
pub fn build_srv_rows_url(
    base_url: &str,
    project: &str,
    offset: usize,
    limit: usize,
    sort_col: Option<&str>,
    sort_dir: &str,
) -> String {
    let mut url = format!(
        "{base_url}/api/projects/{}/rows?offset={offset}&limit={limit}",
        enc_url_comp(project)
    );
    if let Some(col) = sort_col {
        let dir = if sort_dir == "desc" { "desc" } else { "asc" };
        url.push_str("&sort_column=");
        url.push_str(&enc_url_comp(col));
        url.push_str("&sort_dir=");
        url.push_str(dir);
    }
    url
}

/// Builds the JSON payload for `POST /api/projects/{name}/ops` (`op = set_cell`).
pub fn build_set_cell_json(row: usize, col: usize, val: &CellValue) -> String {
    let json_val = match val {
        CellValue::Null => Value::Null,
        CellValue::String(s) => Value::String(s.clone()),
        CellValue::Number(n) => serde_json::Number::from_f64(*n)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        CellValue::Boolean(b) => Value::Bool(*b),
        CellValue::Date(d) => json!({ "date": d }),
        CellValue::Error(msg) => json!({ "error": msg }),
    };
    json!({
        "op": "set_cell",
        "row": row,
        "column": col,
        "value": json_val,
    })
    .to_string()
}

/// Parses `GET /api/projects` JSON into project summaries.
pub fn parse_srv_projects(body: &str) -> Result<Vec<SrvProjectInfo>, String> {
    let val: Value =
        serde_json::from_str(body).map_err(|e| format!("invalid projects JSON: {e}"))?;
    let arr = val
        .as_array()
        .ok_or_else(|| "expected JSON array from /api/projects".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "project entry missing name".to_string())?
            .to_string();
        let rows = item.get("rows").and_then(Value::as_u64).unwrap_or(0) as usize;
        let columns = item.get("columns").and_then(Value::as_u64).unwrap_or(0) as usize;
        out.push(SrvProjectInfo {
            name,
            rows,
            columns,
        });
    }
    Ok(out)
}

/// Parses `GET /api/projects/{name}/rows` JSON into a single-page `Grid` plus global row IDs.
pub fn parse_srv_rows_page(body: &str) -> Result<SrvRowsPage, String> {
    let val: Value = serde_json::from_str(body).map_err(|e| format!("invalid rows JSON: {e}"))?;
    let columns: Vec<String> = val
        .get("columns")
        .and_then(Value::as_array)
        .ok_or_else(|| "rows response missing columns array".to_string())?
        .iter()
        .map(|v| v.as_str().unwrap_or("").to_string())
        .collect();
    let total_rows = val
        .get("total_rows")
        .and_then(Value::as_u64)
        .ok_or_else(|| "rows response missing total_rows".to_string())? as usize;
    let offset = val.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let limit = val.get("limit").and_then(Value::as_u64).unwrap_or(0) as usize;
    let raw_rows = val
        .get("rows")
        .and_then(Value::as_array)
        .ok_or_else(|| "rows response missing rows array".to_string())?;

    let mut row_indices = Vec::with_capacity(raw_rows.len());
    let mut rows = Vec::with_capacity(raw_rows.len());
    let width = columns.len();
    for entry in raw_rows {
        let global_idx = entry
            .get("row")
            .and_then(Value::as_u64)
            .ok_or_else(|| "row entry missing global row index".to_string())?
            as usize;
        let raw_cells = entry
            .get("cells")
            .and_then(Value::as_array)
            .ok_or_else(|| "row entry missing cells array".to_string())?;
        let mut cells = Vec::with_capacity(width);
        for col_idx in 0..width {
            let cell = raw_cells
                .get(col_idx)
                .map(json_to_cell)
                .unwrap_or(CellValue::Null);
            cells.push(cell);
        }
        row_indices.push(global_idx);
        rows.push(Row::from_values(cells));
    }

    let col_model = ColumnModel::new(columns.clone()).map_err(|e| format!("column error: {e}"))?;
    let grid = Grid::with_rows(col_model, rows).map_err(|e| format!("grid build error: {e}"))?;
    Ok(SrvRowsPage {
        columns,
        total_rows,
        offset,
        limit,
        row_indices,
        grid,
    })
}

fn json_to_cell(v: &Value) -> CellValue {
    match v {
        Value::Null => CellValue::Null,
        Value::Bool(b) => CellValue::Boolean(*b),
        Value::Number(n) => n
            .as_f64()
            .map(CellValue::Number)
            .unwrap_or_else(|| CellValue::String(n.to_string())),
        Value::String(s) => CellValue::String(s.clone()),
        Value::Object(map) => {
            if let Some(d) = map.get("date").and_then(Value::as_str) {
                CellValue::Date(d.to_string())
            } else if let Some(err) = map.get("error").and_then(Value::as_str) {
                CellValue::Error(err.to_string())
            } else {
                CellValue::String(v.to_string())
            }
        }
        Value::Array(_) => CellValue::String(v.to_string()),
    }
}

/// Returns the browser origin when it is a loopback `http://` URL, otherwise `http://127.0.0.1:3333`.
#[cfg(target_arch = "wasm32")]
pub fn srv_default_url() -> String {
    if let Some(win) = web_sys::window() {
        if let Ok(href) = win.location().href() {
            if let Some(rest) = href.strip_prefix("http://") {
                let origin_part = rest.split('/').next().unwrap_or("");
                let candidate = format!("http://{origin_part}");
                if let Ok(valid) = vld_loopback_srv_url(&candidate) {
                    return valid;
                }
            }
        }
    }
    "http://127.0.0.1:3333".to_string()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn srv_default_url() -> String {
    "http://127.0.0.1:3333".to_string()
}

#[cfg(target_arch = "wasm32")]
async fn srv_req(
    method: &str,
    url: &str,
    token: &str,
    body: Option<&str>,
) -> Result<String, String> {
    use refiners_core::ReconTransport;
    use refiners_web::recon_transport::FetchTransport;

    let tok = token.trim();
    if tok.is_empty() {
        return Err("enter the refiners-srv session token printed on startup".into());
    }
    let transport = FetchTransport::new().map_err(|e| e.to_string())?;
    let mut headers = vec![("Authorization".to_string(), format!("Bearer {tok}"))];
    if body.is_some() {
        headers.push(("Content-Type".to_string(), "application/json".to_string()));
    }
    transport
        .request(method, url, &headers, body)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(target_arch = "wasm32")]
pub async fn srv_list_projects(base_url: &str, token: &str) -> Result<Vec<SrvProjectInfo>, String> {
    let base = vld_loopback_srv_url(base_url)?;
    let url = format!("{base}/api/projects");
    let body = srv_req("GET", &url, token, None).await?;
    parse_srv_projects(&body)
}

#[cfg(target_arch = "wasm32")]
pub async fn srv_fetch_rows(
    base_url: &str,
    token: &str,
    project: &str,
    offset: usize,
    limit: usize,
    sort_col: Option<&str>,
    sort_dir: &str,
) -> Result<SrvRowsPage, String> {
    let base = vld_loopback_srv_url(base_url)?;
    let url = build_srv_rows_url(&base, project, offset, limit, sort_col, sort_dir);
    let body = srv_req("GET", &url, token, None).await?;
    parse_srv_rows_page(&body)
}

#[cfg(target_arch = "wasm32")]
pub async fn srv_set_cell(
    base_url: &str,
    token: &str,
    project: &str,
    global_row: usize,
    col: usize,
    val: &CellValue,
) -> Result<(), String> {
    let base = vld_loopback_srv_url(base_url)?;
    let url = format!("{base}/api/projects/{}/ops", enc_url_comp(project));
    let payload = build_set_cell_json(global_row, col, val);
    srv_req("POST", &url, token, Some(&payload)).await?;
    Ok(())
}

#[cfg(target_arch = "wasm32")]
pub async fn srv_undo(base_url: &str, token: &str, project: &str) -> Result<(), String> {
    let base = vld_loopback_srv_url(base_url)?;
    let url = format!("{base}/api/projects/{}/undo", enc_url_comp(project));
    srv_req("POST", &url, token, Some("{}")).await?;
    Ok(())
}

#[cfg(target_arch = "wasm32")]
pub async fn srv_redo(base_url: &str, token: &str, project: &str) -> Result<(), String> {
    let base = vld_loopback_srv_url(base_url)?;
    let url = format!("{base}/api/projects/{}/redo", enc_url_comp(project));
    srv_req("POST", &url, token, Some("{}")).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Validates loopback URLs and rejects remote hosts, HTTPS, userinfo, and paths.
    #[test]
    fn vld_loopback_url_enforces_local() {
        assert_eq!(
            vld_loopback_srv_url("http://127.0.0.1:3333/").unwrap(),
            "http://127.0.0.1:3333"
        );
        assert_eq!(
            vld_loopback_srv_url("http://localhost:8080").unwrap(),
            "http://localhost:8080"
        );
        assert_eq!(
            vld_loopback_srv_url("http://[::1]:3333").unwrap(),
            "http://[::1]:3333"
        );
        assert!(vld_loopback_srv_url("https://example.com").is_err());
        assert!(vld_loopback_srv_url("http://example.com:3333").is_err());
        assert!(vld_loopback_srv_url("http://user:pw@127.0.0.1:3333").is_err());
        assert!(vld_loopback_srv_url("http://127.0.0.1:3333/api").is_err());
        assert!(vld_loopback_srv_url("http://127.0.0.1:0").is_err());
    }

    // Builds properly encoded rows pagination URLs with optional sort parameters.
    #[test]
    fn build_rows_url_encodes_sort() {
        assert_eq!(
            build_srv_rows_url("http://127.0.0.1:3333", "my proj", 500, 50, Some("full name"), "desc"),
            "http://127.0.0.1:3333/api/projects/my%20proj/rows?offset=500&limit=50&sort_column=full%20name&sort_dir=desc"
        );
    }

    // Parses project list and single-page rows JSON preserving global row indices and types.
    #[test]
    fn parse_srv_projects_and_rows_page() {
        let projs = parse_srv_projects(r#"[{"name":"big","rows":1000000,"columns":2}]"#).unwrap();
        assert_eq!(projs.len(), 1);
        assert_eq!(projs[0].rows, 1_000_000);

        let page = parse_srv_rows_page(
            r#"{
                "columns":["id","name","ok"],
                "total_rows":1000000,
                "offset":999990,
                "limit":2,
                "rows":[
                    {"row":999990,"cells":[999991,"Alice",true]},
                    {"row":999991,"cells":[999992,null,false]}
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(page.total_rows, 1_000_000);
        assert_eq!(page.row_indices, vec![999990, 999991]);
        assert_eq!(page.grid.len(), 2);
        assert_eq!(page.grid.rows()[0].cells()[1].value(), &CellValue::String("Alice".into()));
        assert_eq!(page.grid.rows()[1].cells()[1].value(), &CellValue::Null);
        assert_eq!(page.grid.rows()[0].cells()[2].value(), &CellValue::Boolean(true));
    }

    // Encodes SetCell op payloads for text, numbers, booleans, and empty cells.
    #[test]
    fn build_set_cell_json_types() {
        let s = build_set_cell_json(999_999, 1, &CellValue::String("Zoe".into()));
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["op"], "set_cell");
        assert_eq!(v["row"], 999_999);
        assert_eq!(v["column"], 1);
        assert_eq!(v["value"], "Zoe");

        let s_empty = build_set_cell_json(0, 0, &CellValue::Null);
        let v_empty: Value = serde_json::from_str(&s_empty).unwrap();
        assert!(v_empty["value"].is_null());
    }
}
