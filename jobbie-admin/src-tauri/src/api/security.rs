//! `admin/security` — sign-in security: auth events, login lockouts (unlock), and a user's
//! BFF sessions / devices (revoke all).
//!
//! Lockout rules live in Nest `AuthSecurityService` (5 failures → 30 min lock). Unlocking resets
//! the counter exactly like a successful login does. Revoking sessions mirrors
//! `revokeAllApiUserSessions`: API cookies stop working; the Nest in-process revocation cache may
//! take up to its TTL to notice on other instances.

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Duration, Utc};
use serde_json::{json, Value};

use crate::audit::{self, now_iso};
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{rows, PgError, Query as PgQuery};
use crate::util::{body_obj, clamp_num, ilike_term, iso, parse_iso, qp, uuid_param, Q};

const ACCESS: Access = Access::admin(&[Scope::Users]);
const SESSION_LIST_MAX: i64 = 50;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/security/summary", get(summary))
        .route("/admin/security/events", get(events))
        .route("/admin/security/lockouts", get(lockouts))
        .route("/admin/security/lockouts/unlock", post(unlock))
        .route("/admin/users/{id}/sessions", get(user_sessions))
        .route("/admin/users/{id}/revoke-sessions", post(revoke_sessions))
}

fn query_error(what: &str, e: PgError) -> ApiError {
    tracing::warn!("security {what} query failed: {}", e.message);
    ApiError::server(format!("{what}: {}", e.message))
}

async fn count(q: PgQuery) -> i64 {
    q.execute().await.ok().and_then(|r| r.count).unwrap_or(0)
}

/// Lower-cased, trimmed e-mail as stored in `email_normalized`.
pub(crate) fn normalize_email(raw: &str) -> Option<String> {
    let e = raw.trim().to_lowercase();
    if e.len() < 3 || e.len() > 320 || !e.contains('@') || e.chars().any(char::is_whitespace) {
        return None;
    }
    Some(e)
}

async fn summary(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let now = Utc::now();
    let day = iso(now - Duration::hours(24));
    let week = iso(now - Duration::days(7));
    let now_s = iso(now);
    let sb = &st.supabase;
    let ev = || sb.from("auth_security_events").select_count("id", true);
    let (failed_24h, failed_7d, success_24h, locked, active_sessions) = tokio::join!(
        count(ev().eq("success", false).gte("created_at", &day)),
        count(ev().eq("success", false).gte("created_at", &week)),
        count(ev().eq("success", true).gte("created_at", &day)),
        count(sb.from("login_attempt_counters").select_count("email_normalized", true).gt("locked_until", &now_s)),
        count(sb.from("api_user_sessions").select_count("id", true).is("revoked_at", "null").gte("last_seen_at", &day)),
    );
    Ok(Json(json!({
        "failed_logins_24h": failed_24h,
        "failed_logins_7d": failed_7d,
        "successful_logins_24h": success_24h,
        "locked_accounts": locked,
        "active_api_sessions_24h": active_sessions,
    })))
}

/// `?result=failed|success&email=&kind=&cursor=`
async fn events(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let mut query = st
        .supabase
        .from("auth_security_events")
        .select("id, created_at, email_normalized, actor_user_id, event_kind, success, ip, user_agent, device_id, metadata")
        .order("created_at", false)
        .limit(limit + 1);
    match qp(&q, "result").as_deref() {
        Some("failed") => query = query.eq("success", false),
        Some("success") => query = query.eq("success", true),
        _ => {}
    }
    if let Some(e) = qp(&q, "email") {
        query = query.ilike("email_normalized", &format!("%{}%", ilike_term(&e.to_lowercase())));
    }
    if let Some(k) = qp(&q, "kind") {
        query = query.ilike("event_kind", &format!("{}%", ilike_term(&k)));
    }
    if let Some(ip) = qp(&q, "ip") {
        query = query.eq("ip", ip.trim());
    }
    if let Some(c) = qp(&q, "cursor").filter(|s| parse_iso(s).is_some()) {
        query = query.lt("created_at", c);
    }
    let data = query.execute().await.map_err(|e| query_error("Auth events", e))?.data;
    Ok(Json(paged(rows(&data), limit, "created_at")))
}

fn paged(all: Vec<Value>, limit: i64, ts: &str) -> Value {
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let next = if has_more { items.last().and_then(|r| r.get(ts).cloned()) } else { None };
    json!({ "items": items, "next_cursor": next })
}

/// Default: currently locked. `?all=1`: every address with failed attempts on record.
async fn lockouts(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let mut query = st
        .supabase
        .from("login_attempt_counters")
        .select("email_normalized, failed_count, locked_until, last_failed_ip, updated_at")
        .order("updated_at", false)
        .limit(limit + 1);
    if qp(&q, "all").as_deref() == Some("1") {
        query = query.gt("failed_count", 0);
    } else {
        query = query.gt("locked_until", iso(Utc::now()));
    }
    if let Some(c) = qp(&q, "cursor").filter(|s| parse_iso(s).is_some()) {
        query = query.lt("updated_at", c);
    }
    let data = query.execute().await.map_err(|e| query_error("Lockouts", e))?.data;
    Ok(Json(paged(rows(&data), limit, "updated_at")))
}

/// Body `{ email }` — resets the failed-login counter (same as a successful sign-in).
async fn unlock(State(st): State<AppState>, h: HeaderMap, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle(&format!("security-unlock:{}", admin.id), 30)?;
    let email = body_obj(body)
        .get("email")
        .and_then(|v| v.as_str())
        .and_then(normalize_email)
        .ok_or_else(|| ApiError::validation(vec!["email must be an email".into()]))?;
    let data = st
        .supabase
        .from("login_attempt_counters")
        .update(json!({ "failed_count": 0, "locked_until": null, "updated_at": now_iso() }))
        .eq("email_normalized", email.as_str())
        .select("email_normalized")
        .execute()
        .await
        .map_err(|e| query_error("Unlock", e))?
        .data;
    if rows(&data).is_empty() {
        return Err(ApiError::not_found("Pre tento e-mail nie je zaznamenané žiadne blokovanie."));
    }
    audit::record_detached(&st, &admin.id, "security.login_unlocked", "email", &email, json!({}));
    Ok(Json(json!({ "unlocked": true, "email": email })))
}

async fn user_sessions(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let id = uuid_param(&id)?;
    let sb = &st.supabase;
    let (sessions, devices) = tokio::join!(
        sb.from("api_user_sessions")
            .select("id, device_id, user_agent, last_ip, created_at, last_seen_at, last_step_up_at, revoked_at")
            .eq("user_id", id.as_str())
            .order("last_seen_at", false)
            .limit(SESSION_LIST_MAX)
            .execute(),
        sb.from("user_device_sessions")
            .select("id, device_id, user_agent, last_ip, last_seen, created_at")
            .eq("user_id", id.as_str())
            .order("last_seen", false)
            .limit(SESSION_LIST_MAX)
            .execute(),
    );
    let sessions = sessions.map_err(|e| query_error("Sessions", e))?.data;
    let devices = devices.map_err(|e| query_error("Devices", e))?.data;
    Ok(Json(json!({ "sessions": sessions, "devices": devices })))
}

/// Revokes every active BFF session of the user (they must sign in again in the PWA).
async fn revoke_sessions(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS.recent()).await?;
    let id = uuid_param(&id)?;
    st.throttle(&format!("security-revoke:{}", admin.id), 20)?;
    let data = st
        .supabase
        .from("api_user_sessions")
        .update(json!({ "revoked_at": now_iso(), "access_token_jti": null }))
        .eq("user_id", id.as_str())
        .is("revoked_at", "null")
        .select("id")
        .execute()
        .await
        .map_err(|e| query_error("Revoke sessions", e))?
        .data;
    let revoked = rows(&data).len();
    audit::record_detached(&st, &admin.id, "security.sessions_revoked", "user", &id, json!({ "revoked": revoked }));
    Ok(Json(json!({ "revoked": revoked })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_email_lowercases_and_validates() {
        assert_eq!(normalize_email("  Jana@Example.SK "), Some("jana@example.sk".into()));
        assert_eq!(normalize_email("no-at-sign"), None);
        assert_eq!(normalize_email("a b@x.sk"), None);
        assert_eq!(normalize_email(""), None);
    }

    #[test]
    fn paged_sets_cursor_only_when_more() {
        let rows = vec![json!({ "t": "3" }), json!({ "t": "2" }), json!({ "t": "1" })];
        let p = paged(rows.clone(), 2, "t");
        assert_eq!(p["items"].as_array().unwrap().len(), 2);
        assert_eq!(p["next_cursor"], "2");
        let p = paged(rows, 5, "t");
        assert!(p["next_cursor"].is_null());
    }
}
