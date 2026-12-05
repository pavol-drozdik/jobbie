//! Axum HTTP server on 127.0.0.1 — same routes and JSON contracts as the old Nest API.

use std::net::SocketAddr;

use axum::extract::{DefaultBodyLimit, MatchedPath, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::set_header::SetResponseHeaderLayer;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::Row;

/// Local admin UI origins: Tauri webview, Vite dev server, legacy Electron `app://`.
pub fn is_local_ui_origin(origin: &str) -> bool {
    if origin.starts_with("app://") || origin.starts_with("tauri://") {
        return true;
    }
    let Ok(url) = reqwest::Url::parse(origin) else {
        return false;
    };
    if url.scheme() != "http" && url.scheme() != "https" {
        return false;
    }
    matches!(
        url.host_str(),
        Some("127.0.0.1" | "localhost" | "tauri.localhost")
    )
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "ok": true,
        "version": state.version,
        "recentLoginMinutes": state.config.recent_login_minutes(),
    }))
}

fn looks_like_email(s: &str) -> bool {
    let s = s.trim();
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !s.contains(char::is_whitespace)
}

/// `POST /api/auth/login` — localhost-only password login via service role (no CAPTCHA).
async fn login(State(state): State<AppState>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    state.throttle("auth.login", 15)?;
    let m = crate::util::body_obj(body);
    let email = m.get("email").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let password = m.get("password").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut errs = vec![];
    if !looks_like_email(&email) {
        errs.push("email must be an email".to_string());
    }
    if password.is_empty() {
        errs.push("password must be longer than or equal to 1 characters".to_string());
    }
    if !errs.is_empty() {
        return Err(ApiError::validation(errs));
    }
    let session = state
        .supabase
        .auth_sign_in_password(email.trim(), &password)
        .await
        .map_err(|e| {
            ApiError::with_body(
                StatusCode::UNAUTHORIZED,
                json!({
                    "code": if e.code.is_empty() { "auth_error".to_string() } else { e.code.clone() },
                    "message": e.message,
                }),
            )
        })?;
    let access = session.str_("access_token");
    let refresh = session.str_("refresh_token");
    match (access, refresh) {
        (Some(a), Some(r)) => Ok(Json(json!({
            "access_token": a,
            "refresh_token": r,
            "expires_in": session.get("expires_in").cloned().unwrap_or(Value::Null),
        }))),
        _ => Err(ApiError::with_body(
            StatusCode::UNAUTHORIZED,
            json!({ "code": "no_session", "message": "Prihlásenie nevrátilo platnú reláciu." }),
        )),
    }
}

/// Global default throttle (Nest ThrottlerModule: 300 req / 60 s per route).
async fn default_throttle(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if req.method() != Method::OPTIONS {
        let path = req
            .extensions()
            .get::<MatchedPath>()
            .map(|p| p.as_str().to_string())
            .unwrap_or_else(|| req.uri().path().to_string());
        let key = format!("default:{} {}", req.method(), path);
        if let Err(e) = state.throttle(&key, 300) {
            return e.into_response();
        }
    }
    next.run(req).await
}

async fn not_found(req: Request) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({
            "message": format!("Cannot {} {}", req.method(), req.uri().path()),
            "error": "Not Found",
            "statusCode": 404,
        })),
    )
        .into_response()
}

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/auth/login", post(login))
        .merge(crate::api::router());

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin: &HeaderValue, _| {
            origin.to_str().map(is_local_ui_origin).unwrap_or(false)
        }))
        .allow_methods([
            Method::GET,
            Method::HEAD,
            Method::PUT,
            Method::PATCH,
            Method::POST,
            Method::DELETE,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::ACCEPT,
        ])
        .expose_headers([header::CONTENT_DISPOSITION]);

    Router::new()
        .route("/health", get(health))
        .nest("/api", api)
        .fallback(not_found)
        .route_layer(middleware::from_fn_with_state(state.clone(), default_throttle))
        .layer(DefaultBodyLimit::max(10 * 1024 * 1024))
        .layer(SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("SAMEORIGIN"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        .layer(cors)
        .with_state(state)
}

/// Bind synchronously so the chosen port is known before the window loads.
/// Tries the configured port, then the next 10 (a stale old Electron API may hold 3099).
pub fn bind(preferred: u16) -> std::io::Result<std::net::TcpListener> {
    let mut last_err = None;
    for port in preferred..=preferred.saturating_add(10) {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        match std::net::TcpListener::bind(addr) {
            Ok(l) => {
                l.set_nonblocking(true)?;
                return Ok(l);
            }
            Err(e) => {
                tracing::warn!("port {port} unavailable: {e}");
                last_err = Some(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("no port available")))
}

pub async fn serve(listener: std::net::TcpListener, state: AppState) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let addr = listener.local_addr()?;
    tracing::info!("JOBBIE Admin API listening on http://{addr}");
    axum::serve(listener, router(state)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_allowlist() {
        assert!(is_local_ui_origin("http://tauri.localhost"));
        assert!(is_local_ui_origin("tauri://localhost"));
        assert!(is_local_ui_origin("http://127.0.0.1:5199"));
        assert!(is_local_ui_origin("app://."));
        assert!(!is_local_ui_origin("https://evil.example"));
        assert!(!is_local_ui_origin("http://127.0.0.1.evil.example"));
    }

    #[test]
    fn email_check() {
        assert!(looks_like_email("a@b.sk"));
        assert!(!looks_like_email("a@b"));
        assert!(!looks_like_email("ab.sk"));
    }
}
