//! `admin/job-alerts` — health of e-mail job alerts (`job_email_alerts`): counts, jobs sent per
//! day, and active alerts older than 14 days that never matched a single job (demand nobody
//! supplies). Read-only; aggregates from RPCs in migration 20261206120000.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::routing::get;
use axum::{Json, Router};
use chrono::{Duration, Utc};
use serde_json::{json, Value};

use crate::api::ops::{is_missing_migration, OPS_MIGRATION_HINT};
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{rows, PgError};
use crate::util::{clamp_num, iso, Q};

const ACCESS: Access = Access::admin(&[Scope::Analytics]);

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/job-alerts/summary", get(summary))
        .route("/admin/job-alerts/never-matched", get(never_matched))
}

fn query_error(what: &str, e: PgError) -> ApiError {
    tracing::warn!("job alerts {what} query failed: {}", e.message);
    if is_missing_migration(&e) || e.message.contains("admin_job_alert") {
        return ApiError::server(OPS_MIGRATION_HINT);
    }
    ApiError::server(format!("{what}: {}", e.message))
}

async fn summary(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let since = iso(Utc::now() - Duration::days(30));
    let (stats, daily) = tokio::join!(
        st.supabase.rpc("admin_job_alert_stats", json!({ "p_since": since })),
        st.supabase.rpc("admin_job_alert_daily", json!({ "p_since": since })),
    );
    let stats = stats.map_err(|e| query_error("Alert stats", e))?.data;
    let daily = daily.map_err(|e| query_error("Alert daily", e))?.data;
    Ok(Json(json!({ "stats": stats, "daily": daily, "days": 30 })))
}

async fn never_matched(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let offset = clamp_num(q.get("offset"), 0, 0, 100_000);
    let data = st
        .supabase
        .rpc("admin_job_alerts_never_matched", json!({ "p_limit": limit + 1, "p_offset": offset }))
        .await
        .map_err(|e| query_error("Never matched", e))?
        .data;
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.into_iter().take(limit as usize).collect();
    Ok(Json(json!({ "items": items, "next_offset": if has_more { json!(offset + limit) } else { Value::Null } })))
}
