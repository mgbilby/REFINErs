use refiners_srv::ai::AiConfig;
use refiners_srv::state::DEFAULT_SAVE_DEBOUNCE_MS;
use refiners_srv::transport::EgressPolicy;
use refiners_srv::{router, AppState};
use std::error::Error;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("refiners-srv: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut port = 3333u16;
    let mut data_dir = Some(
        env_os_with_fallback("REFINERS_DATA_DIR", "REFINED_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("refiners-data")),
    );
    let mut egress = EgressPolicy::default();
    let mut ai = AiConfig::default();
    let mut remote_ai = None;
    let mut accept_remote_ai_risk = false;
    let mut db_dir: Option<PathBuf> = None;
    let mut ui_dir: Option<PathBuf> = None;
    let mut save_debounce_ms = DEFAULT_SAVE_DEBOUNCE_MS;
    let mut sync_saves = false;
    let mut args = std::env::args().skip(1);
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--port" => {
                let value = args.next().ok_or("--port requires a value")?;
                port = value.parse()?;
            }
            "--data-dir" => {
                let value = args.next().ok_or("--data-dir requires a path")?;
                data_dir = Some(PathBuf::from(value));
            }
            "--db-dir" => {
                let value = args.next().ok_or("--db-dir requires a directory path")?;
                db_dir = Some(PathBuf::from(value));
            }
            "--ui-dir" => {
                let value = args.next().ok_or("--ui-dir requires a directory path")?;
                ui_dir = Some(PathBuf::from(value));
            }
            "--ephemeral" => {
                data_dir = None;
            }
            "--save-debounce-ms" => {
                let value = args.next().ok_or("--save-debounce-ms requires a value")?;
                save_debounce_ms = value.parse()?;
            }
            "--sync-saves" => {
                sync_saves = true;
            }
            "--local-ai" => {
                let value = args.next().ok_or("--local-ai requires a loopback URL")?;
                ai.enable_local(&value)?;
            }
            "--remote-ai" => {
                remote_ai = Some(args.next().ok_or("--remote-ai requires an HTTPS URL")?);
            }
            "--accept-remote-ai-risk" => {
                accept_remote_ai_risk = true;
            }
            "--allow-host" => {
                let value = args.next().ok_or("--allow-host requires a value")?;
                egress.allow_host(&value)?;
            }
            "-h" | "--help" => {
                println!("usage: refiners-srv [--port PORT] [--data-dir PATH | --ephemeral] [--save-debounce-ms MS] [--sync-saves] [--db-dir DIR] [--ui-dir DIR] [--allow-host EXACT_HOST] [--local-ai LOOPBACK_URL] [--remote-ai HTTPS_URL --accept-remote-ai-risk] (AI off by default; public egress default-deny; persistent DuckDB storage in ./refiners-data with debounced saves by default)");
                return Ok(());
            }
            _ => return Err(format!("unknown argument: {argument}").into()),
        }
    }
    if accept_remote_ai_risk && remote_ai.is_none() {
        return Err("--accept-remote-ai-risk requires --remote-ai".into());
    }
    if let Some(endpoint) = remote_ai {
        ai.enable_remote(&endpoint, &egress, accept_remote_ai_risk)?;
    }
    ai.set_local_api_key(env_var_with_fallback(
        "REFINERS_LOCAL_AI_API_KEY",
        "REFINED_LOCAL_AI_API_KEY",
    ));
    ai.set_remote_api_key(env_var_with_fallback(
        "REFINERS_REMOTE_AI_API_KEY",
        "REFINED_REMOTE_AI_API_KEY",
    ));
    let requested = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let listener = tokio::net::TcpListener::bind(requested).await?;
    let address = listener.local_addr()?;
    let mut state = if let Some(directory) = data_dir {
        AppState::with_persistent_services(address, egress, ai, directory)?
    } else {
        AppState::with_services(address, egress, ai)?
    };
    state = state
        .with_save_debounce(Duration::from_millis(save_debounce_ms))
        .with_sync_saves(sync_saves);
    if let Some(dir) = db_dir {
        let canonical = std::fs::canonicalize(&dir)
            .map_err(|error| format!("invalid --db-dir {}: {error}", dir.display()))?;
        if !canonical.is_dir() {
            return Err(format!("--db-dir {} is not a directory", dir.display()).into());
        }
        state = state.with_db_dir(canonical);
    }
    if let Some(dir) = ui_dir {
        let canonical = std::fs::canonicalize(&dir)
            .map_err(|error| format!("invalid --ui-dir {}: {error}", dir.display()))?;
        if !canonical.is_dir() {
            return Err(format!("--ui-dir {} is not a directory", dir.display()).into());
        }
        println!("refiners-srv: serving UI from {}", canonical.display());
        state = state.with_ui_dir(canonical);
    }
    let token = state.auth.token().to_string();
    let shutdown_state = state.clone();
    println!("refiners-srv: listening on http://{address}");
    println!("refiners-srv: session token: {token}");
    let serve_result = axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await;
    if let Err(error) = shutdown_state.flush_all().await {
        eprintln!("refiners-srv: shutdown flush failed: {error}");
        return Err(error.into());
    }
    serve_result?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

fn env_os_with_fallback(primary: &str, legacy: &str) -> Option<std::ffi::OsString> {
    resolve_with_fallback(
        std::env::var_os(primary),
        std::env::var_os(legacy),
        |value| !value.is_empty(),
    )
}

fn env_var_with_fallback(primary: &str, legacy: &str) -> Option<String> {
    resolve_with_fallback(
        std::env::var(primary).ok(),
        std::env::var(legacy).ok(),
        |value| !value.is_empty(),
    )
}

fn resolve_with_fallback<T>(
    primary: Option<T>,
    legacy: Option<T>,
    is_present: impl Fn(&T) -> bool,
) -> Option<T> {
    primary
        .filter(&is_present)
        .or_else(|| legacy.filter(&is_present))
}

#[cfg(test)]
mod tests {
    use super::resolve_with_fallback;

    // env fallback prefers non empty primary over legacy
    #[test]
    fn env_fb_prefers_non_emp_primary_over() {
        assert_eq!(
            resolve_with_fallback(Some("new"), Some("old"), |v| !v.is_empty()),
            Some("new")
        );
        assert_eq!(
            resolve_with_fallback(Some(""), Some("old"), |v| !v.is_empty()),
            Some("old")
        );
        assert_eq!(
            resolve_with_fallback(None, Some("old"), |v| !v.is_empty()),
            Some("old")
        );
        assert_eq!(
            resolve_with_fallback(Some(""), Some(""), |v| !v.is_empty()),
            None
        );
    }
}
