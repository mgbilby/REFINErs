//! Minimal static file server for REFINErs browser development.
//!
//! Serves a directory (default `./crates/refiners-web/static`) on
//! 127.0.0.1:8080. Guarantees `Content-Type: application/wasm` for `.wasm`
//! and `text/javascript` for `.js`/`.mjs` regardless of the system mime
//! database, so `WebAssembly.instantiateStreaming` and ES-module loading
//! work.

use std::net::SocketAddr;
use std::path::PathBuf;

use axum::extract::Request;
use axum::http::{header, HeaderValue};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::Router;
use tower_http::services::ServeDir;

/// Overrides the Content-Type of responses for extensions whose correct
/// MIME type matters for browser wasm/JS loading.
async fn force_content_type(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_owned();
    let mut res = next.run(req).await;
    let ext = path.rsplit('.').next().unwrap_or("");
    let ct = match ext {
        "wasm" => Some("application/wasm"),
        "js" | "mjs" => Some("text/javascript"),
        _ => None,
    };
    if let Some(ct) = ct {
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    }
    res
}

/// Content-Security-Policy applied to responses served by `devserver`.
///
/// `'unsafe-inline'` is required in `script-src` for Trunk's injected
/// inline loader and the service-worker registration script in
/// `index.html`, and in `style-src` for Dioxus inline styles and the
/// base `<style>` tag. `'wasm-unsafe-eval'` permits WebAssembly
/// instantiation (app + DuckDB-WASM) without enabling JS `eval`.
/// `blob:` allows DuckDB-WASM worker glue, and `data:` in `img-src`
/// allows `data:image/svg+xml` preview images.
const DEV_CSP: &str = concat!(
    "default-src 'self'; ",
    "script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval' blob:; ",
    "style-src 'self' 'unsafe-inline'; ",
    "img-src 'self' data: blob:; ",
    "worker-src 'self' blob:; ",
    "connect-src 'self' blob: https: http:; ",
    "object-src 'none'; ",
    "base-uri 'self'; ",
    "frame-ancestors 'none'",
);

/// Adds defensive HTTP security headers to every served response.
async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(DEV_CSP),
    );
    res
}

#[tokio::main]
async fn main() {
    let mut dir = PathBuf::from("./crates/refiners-web/static");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dir" => match args.next() {
                Some(v) => dir = PathBuf::from(v),
                None => {
                    eprintln!("error: --dir requires a value");
                    std::process::exit(2);
                }
            },
            "-h" | "--help" => {
                println!("usage: devserver [--dir DIR]   (default dir: ./crates/refiners-web/static)");
                return;
            }
            other => {
                eprintln!("error: unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }

    let app = Router::new()
        .fallback_service(ServeDir::new(&dir))
        .layer(middleware::from_fn(force_content_type))
        .layer(middleware::from_fn(security_headers));

    let addr = SocketAddr::from(([127, 0, 0, 1], 8080));
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: cannot bind {addr}: {e}");
            std::process::exit(1);
        }
    };
    println!("devserver: serving {} on http://{}", dir.display(), addr);
    if let Err(e) = axum::serve(listener, app).await {
        eprintln!("error: server failed: {e}");
        std::process::exit(1);
    }
}
