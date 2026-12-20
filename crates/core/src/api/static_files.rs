use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};

/// Serves the embedded frontend build (behind the `embedded-frontend`
/// feature) with SPA fallback to `index.html`. Without the feature every
/// non-API path returns a small plain 404, and the crate compiles fine even
/// when `web/build` does not exist on disk.
#[cfg(feature = "embedded-frontend")]
#[derive(rust_embed::RustEmbed)]
#[folder = "../../web/build"]
struct Frontend;

pub async fn fallback(uri: Uri) -> Response {
    #[cfg(feature = "embedded-frontend")]
    {
        serve_embedded(&uri)
    }
    #[cfg(not(feature = "embedded-frontend"))]
    {
        let _ = uri;
        (StatusCode::NOT_FOUND, "not found").into_response()
    }
}

#[cfg(feature = "embedded-frontend")]
fn content_type_for(path: &str) -> &'static str {
    if path.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if path.ends_with(".js") {
        "application/javascript"
    } else if path.ends_with(".css") {
        "text/css"
    } else if path.ends_with(".json") {
        "application/json"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with(".wasm") {
        "application/wasm"
    } else {
        "application/octet-stream"
    }
}

#[cfg(feature = "embedded-frontend")]
fn serve_embedded(uri: &Uri) -> Response {
    use axum::http::header::CONTENT_TYPE;

    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };

    if let Some(file) = Frontend::get(path) {
        return ([(CONTENT_TYPE, content_type_for(path))], file.data).into_response();
    }
    match Frontend::get("index.html") {
        Some(file) => ([(CONTENT_TYPE, "text/html; charset=utf-8")], file.data).into_response(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}
