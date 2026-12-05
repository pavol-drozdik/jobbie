//! Nest-compatible HTTP errors: `{ statusCode, message, error }` so the Vue UI's
//! existing error handling (adminApi.ts) keeps working unchanged.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    /// String or array of strings (validation errors), or an object body
    /// (`{ code, message }`) like Nest's `new UnauthorizedException({ ... })`.
    pub message: Value,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: Value::String(message.into()),
        }
    }
    pub fn bad_request(m: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, m)
    }
    pub fn validation(messages: Vec<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: Value::Array(messages.into_iter().map(Value::String).collect()),
        }
    }
    pub fn unauthorized(m: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, m)
    }
    pub fn forbidden(m: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, m)
    }
    pub fn not_found(m: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, m)
    }
    pub fn conflict(m: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, m)
    }
    pub fn unavailable(m: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, m)
    }
    pub fn too_many() -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, "ThrottlerException: Too Many Requests")
    }
    /// Unexpected failure: logged with detail, client sees the generic Nest 500 body.
    pub fn internal(detail: impl std::fmt::Display) -> Self {
        tracing::error!("internal error: {detail}");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
    }
    /// `InternalServerErrorException('message')` — 500 with the message shown to the client.
    pub fn server(m: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, m)
    }
    /// Object body, e.g. `{ code: "auth_error", message: "..." }`.
    pub fn with_body(status: StatusCode, body: Value) -> Self {
        Self {
            status,
            message: body,
        }
    }
}

fn reason(status: StatusCode) -> &'static str {
    status.canonical_reason().unwrap_or("Error")
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = match self.message {
            // Nest: an object passed to an HttpException becomes the whole response body.
            Value::Object(mut map) => {
                map.entry("statusCode")
                    .or_insert_with(|| json!(self.status.as_u16()));
                Value::Object(map)
            }
            msg if self.status == StatusCode::INTERNAL_SERVER_ERROR
                && msg == Value::String("Internal server error".into()) =>
            {
                json!({ "statusCode": 500, "message": msg })
            }
            msg => json!({
                "statusCode": self.status.as_u16(),
                "message": msg,
                "error": reason(self.status),
            }),
        };
        (self.status, Json(body)).into_response()
    }
}

impl From<crate::supabase::PgError> for ApiError {
    fn from(e: crate::supabase::PgError) -> Self {
        ApiError::internal(e)
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError::internal(e)
    }
}
