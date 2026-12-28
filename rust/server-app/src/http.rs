use crate::{
    host::dialog::DialogHost,
    workspace::{Workspace, WorkspaceError},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::Engine;
use rust_embed::RustEmbed;
use serde_json::{Value, json};

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct WebAssets;
#[derive(Clone)]
pub struct AppState {
    pub workspace: Workspace,
    pub dialogs: DialogHost,
}

pub const DEFAULT_PORT: u16 = 16566;

pub fn router(state: AppState) -> Router {
    router_with_port(state, DEFAULT_PORT)
}

pub fn router_with_port(state: AppState, port: u16) -> Router {
    Router::new()
        .route(
            "/api/health",
            get(|| async {
                Json(json!({"name":"ABCDecoder","version":env!("CARGO_PKG_VERSION")}))
            }),
        )
        .route("/api/dialog", post(dialog))
        .route("/api/tasks", post(submit))
        .route("/api/tasks/{id}", get(task).delete(cancel))
        .route("/api/media/{session}/{entry}", get(media))
        .fallback(assets)
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(port, local_request))
        .with_state(state)
}
impl IntoResponse for WorkspaceError {
    fn into_response(self) -> Response {
        let status = match self.code.as_str() {
            "not_found" => StatusCode::NOT_FOUND,
            "busy" => StatusCode::SERVICE_UNAVAILABLE,
            "source_changed" => StatusCode::CONFLICT,
            _ => StatusCode::UNPROCESSABLE_ENTITY,
        };
        (status, Json(json!({"error":self}))).into_response()
    }
}
async fn submit(
    State(state): State<AppState>,
    Json(request): Json<Value>,
) -> Result<impl IntoResponse, WorkspaceError> {
    let id = state.workspace.submit(request)?;
    Ok((StatusCode::ACCEPTED, Json(json!({"id":id}))))
}
async fn task(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, WorkspaceError> {
    Ok(Json(state.workspace.task(&id)?))
}
async fn cancel(State(state): State<AppState>, Path(id): Path<String>) -> Json<Value> {
    Json(json!({"cancelled":state.workspace.cancel(&id)}))
}
async fn dialog(State(state): State<AppState>) -> Response {
    match state.dialogs.choose().await {
        Ok(path) => Json(json!({"path":path})).into_response(),
        Err(error) => (
            StatusCode::CONFLICT,
            Json(json!({"error":{"code":"dialog_unavailable","message":error.to_string()}})),
        )
            .into_response(),
    }
}
struct CancelOnDrop {
    workspace: Workspace,
    id: String,
}
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.workspace.cancel(&self.id);
        self.workspace.forget(&self.id);
    }
}
async fn media(
    State(state): State<AppState>,
    Path((session, entry)): Path<(String, usize)>,
) -> Result<Response, WorkspaceError> {
    let id = state
        .workspace
        .submit(json!({"operation":"media","session":session,"entry":entry}))?;
    let _pending = CancelOnDrop {
        workspace: state.workspace.clone(),
        id: id.clone(),
    };
    loop {
        let task = state.workspace.task(&id)?;
        match task["status"].as_str() {
            Some("complete") => {
                let result = &task["result"];
                let mime = result["mime"]
                    .as_str()
                    .unwrap_or("application/octet-stream");
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(result["base64"].as_str().unwrap_or(""))
                    .map_err(|e| WorkspaceError {
                        code: "media_error".into(),
                        message: e.to_string(),
                    })?;
                let mut response = Body::from(bytes).into_response();
                if let Ok(value) = HeaderValue::from_str(mime) {
                    response.headers_mut().insert(header::CONTENT_TYPE, value);
                }
                response.headers_mut().insert(
                    header::CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static(
                        "sandbox; default-src 'none'; style-src 'unsafe-inline'",
                    ),
                );
                response
                    .headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                return Ok(response);
            }
            Some("failed") => {
                return Err(WorkspaceError {
                    code: task["error"]["code"]
                        .as_str()
                        .unwrap_or("media_error")
                        .into(),
                    message: task["error"]["message"]
                        .as_str()
                        .unwrap_or("media failed")
                        .into(),
                });
            }
            Some("cancelled") => {
                return Err(WorkspaceError {
                    code: "cancelled".into(),
                    message: "media cancelled".into(),
                });
            }
            _ => tokio::time::sleep(std::time::Duration::from_millis(40)).await,
        }
    }
}
async fn assets(request: Request) -> Response {
    let path = request.uri().path();
    if path.starts_with("/api/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    ) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = path.trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let Some(asset) = WebAssets::get(path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = mime_guess::from_path(path)
        .first_or_octet_stream()
        .to_string();
    let body = if request.method() == axum::http::Method::HEAD {
        Body::empty()
    } else {
        Body::from(asset.data.into_owned())
    };
    let mut response = body.into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_str(&mime).unwrap());
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}
fn allowed_host(value: &str, port: u16) -> bool {
    let ip_host = format!("127.0.0.1:{port}");
    let name_host = format!("localhost:{port}");
    value == ip_host.as_str() || value == name_host.as_str()
}
fn local_headers(headers: &HeaderMap, port: u16) -> bool {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    if !host.is_some_and(|value| allowed_host(value, port)) {
        return false;
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let Ok(origin) = origin.to_str() else {
            return false;
        };
        let ip_origin = format!("http://127.0.0.1:{port}");
        let name_origin = format!("http://localhost:{port}");
        if origin != ip_origin.as_str() && origin != name_origin.as_str() {
            return false;
        }
    }
    headers
        .get("sec-fetch-site")
        .is_none_or(|v| v != "cross-site")
}
async fn local_request(State(port): State<u16>, request: Request, next: Next) -> Response {
    if !local_headers(request.headers(), port) {
        return (StatusCode::FORBIDDEN,Json(json!({"error":{"code":"invalid_origin","message":"Only local ABCDecoder requests are allowed"}}))).into_response();
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    response
        .headers_mut()
        .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    if !response
        .headers()
        .contains_key(header::CONTENT_SECURITY_POLICY)
    {
        response.headers_mut().insert(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static("default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; worker-src 'self' blob:; connect-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'"));
    }
    response
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_origin_and_fetch_site_checks() {
        let mut headers = HeaderMap::new();
        assert!(!local_headers(&headers, DEFAULT_PORT));
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:16566"));
        assert!(local_headers(&headers, DEFAULT_PORT));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://example.org"),
        );
        assert!(!local_headers(&headers, DEFAULT_PORT));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:16566"),
        );
        assert!(local_headers(&headers, DEFAULT_PORT));
        headers.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!local_headers(&headers, DEFAULT_PORT));

        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(local_headers(&headers, DEFAULT_PORT));
        headers.insert(header::HOST, HeaderValue::from_static("localhost:16566"));
        assert!(local_headers(&headers, DEFAULT_PORT));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://localhost:16566"),
        );
        assert!(local_headers(&headers, DEFAULT_PORT));
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:16567"));
        assert!(!local_headers(&headers, DEFAULT_PORT));
    }

    #[test]
    fn non_default_port_binds_exact_host_and_origin_port() {
        let port = 18321;
        let mut headers = HeaderMap::new();
        assert!(!local_headers(&headers, port));
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:18321"));
        assert!(local_headers(&headers, port));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:18321"),
        );
        assert!(local_headers(&headers, port));

        headers.insert(header::HOST, HeaderValue::from_static("localhost:18321"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://localhost:18321"),
        );
        assert!(local_headers(&headers, port));

        // Default port or any other port must not match this listener's port.
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:16566"));
        assert!(!local_headers(&headers, port));
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:18321"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:16566"),
        );
        assert!(!local_headers(&headers, port));

        for wrong_host in [
            "127.0.0.1:18320",
            "127.0.0.1:18322",
            "127.0.0.1",
            "127.0.0.1:18321.",
        ] {
            let mut other = HeaderMap::new();
            other.insert(header::HOST, HeaderValue::from_str(wrong_host).unwrap());
            assert!(
                !local_headers(&other, port),
                "host {wrong_host} must be rejected"
            );
        }
        for wrong_origin in [
            "http://127.0.0.1:18320",
            "http://127.0.0.1:18322",
            "https://127.0.0.1:18321",
            "http://127.0.0.1:18321/",
        ] {
            headers.insert(header::ORIGIN, HeaderValue::from_str(wrong_origin).unwrap());
            assert!(
                !local_headers(&headers, port),
                "origin {wrong_origin} must be rejected"
            );
        }

        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:18321"),
        );
        headers.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!local_headers(&headers, port));
    }
}
