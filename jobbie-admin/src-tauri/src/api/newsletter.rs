//! `admin/newsletter` — newsletter subscribers (`subscribers`): list, MailerLite sync status,
//! CSV export of consenting subscribers, and consent withdrawal on request.
//!
//! The PWA form writes rows and syncs to MailerLite (`mailerlite-retry` cron retries `failed`).
//! Withdrawing consent here stops future exports/syncs; the contact must also be unsubscribed in
//! MailerLite, which this app does not call.

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::api::job_listings::csv_cell;
use crate::api::payments::allowed;
use crate::api::security::normalize_email;
use crate::audit;
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{fetch_all, rows, PgError, Query as PgQuery};
use crate::util::{body_obj, clamp_num, ilike_term, parse_iso, qp, Q};

const ACCESS: Access = Access::admin(&[Scope::Notifications]);
const SYNC_STATUSES: [&str; 3] = ["pending", "synced", "failed"];
const EXPORT_MAX_ROWS: i64 = 50_000;
const COLS: &str = "id, email, name, consent, mailerlite_status, created_at";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/newsletter/subscribers", get(list))
        .route("/admin/newsletter/summary", get(summary))
        .route("/admin/newsletter/export", get(export))
        .route("/admin/newsletter/withdraw-consent", post(withdraw_consent))
}

fn query_error(what: &str, e: PgError) -> ApiError {
    tracing::warn!("newsletter {what} query failed: {}", e.message);
    ApiError::server(format!("{what}: {}", e.message))
}

/// `?status=&q=&consent=yes|no|all` (default: consenting only).
fn filtered(st: &AppState, q: &Q, cols: &str) -> PgQuery {
    let mut query = st.supabase.from("subscribers").select(cols);
    match qp(q, "consent").as_deref() {
        Some("all") => {}
        Some("no") => query = query.eq("consent", false),
        _ => query = query.eq("consent", true),
    }
    if let Some(s) = allowed(qp(q, "status"), &SYNC_STATUSES) {
        query = query.eq("mailerlite_status", s);
    }
    if let Some(t) = qp(q, "q") {
        let t = ilike_term(&t);
        query = query.or(&format!("email.ilike.%{t}%,name.ilike.%{t}%"));
    }
    query
}

async fn count(q: PgQuery) -> i64 {
    q.execute().await.ok().and_then(|r| r.count).unwrap_or(0)
}

async fn summary(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let sb = &st.supabase;
    let c = || sb.from("subscribers").select_count("id", true);
    let month = crate::util::iso(chrono::Utc::now() - chrono::Duration::days(30));
    let (consenting, withdrawn, synced, pending, failed, new_30d) = tokio::join!(
        count(c().eq("consent", true)),
        count(c().eq("consent", false)),
        count(c().eq("consent", true).eq("mailerlite_status", "synced")),
        count(c().eq("consent", true).eq("mailerlite_status", "pending")),
        count(c().eq("consent", true).eq("mailerlite_status", "failed")),
        count(c().eq("consent", true).gte("created_at", &month)),
    );
    Ok(Json(json!({
        "consenting": consenting,
        "withdrawn": withdrawn,
        "synced": synced,
        "pending": pending,
        "failed": failed,
        "new_30d": new_30d,
    })))
}

async fn list(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let mut query = filtered(&st, &q, COLS).order("created_at", false).limit(limit + 1);
    if let Some(c) = qp(&q, "cursor").filter(|s| parse_iso(s).is_some()) {
        query = query.lt("created_at", c);
    }
    let data = query.execute().await.map_err(|e| query_error("Subscribers", e))?.data;
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let next = if has_more { items.last().and_then(|r| r.get("created_at").cloned()) } else { None };
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

/// CSV of the filtered subscribers (default: consenting only), paged past PostgREST `max_rows`.
async fn export(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<impl IntoResponse> {
    let admin = authorize(&st, &h, ACCESS.recent()).await?;
    st.throttle(&format!("newsletter-export:{}", admin.id), 5)?;
    let all = fetch_all(
        || filtered(&st, &q, "email, name, consent, mailerlite_status, created_at").order("created_at", true).order("id", true),
        EXPORT_MAX_ROWS,
    )
    .await
    .map_err(|e| query_error("Export", e))?;
    audit::record_detached(
        &st,
        &admin.id,
        "newsletter.exported",
        "newsletter",
        "export",
        json!({ "rows": all.len(), "consent": qp(&q, "consent").unwrap_or_else(|| "yes".into()), "status": qp(&q, "status") }),
    );
    let cols = ["email", "name", "consent", "mailerlite_status", "created_at"];
    let mut out = String::from("\u{feff}");
    out.push_str(&cols.join(","));
    for r in &all {
        out.push('\n');
        out.push_str(&cols.iter().map(|c| csv_cell(r.get(*c).unwrap_or(&Value::Null))).collect::<Vec<_>>().join(","));
    }
    let stamp = chrono::Utc::now().format("%Y-%m-%d");
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"jobbie-newsletter-{stamp}.csv\"")),
        ],
        out,
    ))
}

/// Body `{ email }` — GDPR objection / unsubscribe request handled by support.
async fn withdraw_consent(State(st): State<AppState>, h: HeaderMap, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle(&format!("newsletter-withdraw:{}", admin.id), 30)?;
    let email = body_obj(body)
        .get("email")
        .and_then(|v| v.as_str())
        .and_then(normalize_email)
        .ok_or_else(|| ApiError::validation(vec!["email must be an email".into()]))?;
    let data = st
        .supabase
        .from("subscribers")
        .update(json!({ "consent": false }))
        .eq("email", email.as_str())
        .select("id")
        .execute()
        .await
        .map_err(|e| query_error("Withdraw consent", e))?
        .data;
    if rows(&data).is_empty() {
        return Err(ApiError::not_found("Tento e-mail nie je prihlásený na newsletter."));
    }
    audit::record_detached(&st, &admin.id, "newsletter.consent_withdrawn", "email", &email, json!({}));
    Ok(Json(json!({ "withdrawn": true, "email": email })))
}
