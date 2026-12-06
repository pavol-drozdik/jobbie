//! `admin/overview`, `admin/{jobs,company-ads,applications,chat}`, `admin/consent/cookie-log`.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Datelike, TimeZone};
use futures_util::future::join_all;
use serde_json::{json, Value};

use crate::api::audit::{actor_ids, build_query, fetch_actor_labels, to_dto, Filter};
use crate::audit;
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{rows, Row};
use crate::util::{clamp_num, iso, qp, query_map, str_or_empty, uuid_param, Q, V};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/overview", get(overview))
        .route("/admin/jobs/{id}", get(get_job))
        .route("/admin/jobs/{id}/unpublish", post(unpublish_job))
        .route("/admin/company-ads/{id}", get(get_ad))
        .route("/admin/company-ads/{id}/unpublish", post(unpublish_ad))
        .route("/admin/applications", get(applications))
        .route("/admin/chat/rooms", get(chat_rooms))
        .route("/admin/consent/cookie-log", get(cookie_log))
}

const SUPPORT: Access = Access::admin(&[Scope::Support]);

// ---------- Overview ----------

async fn count(q: crate::supabase::Query) -> i64 {
    q.execute().await.ok().and_then(|r| r.count).unwrap_or(0)
}

async fn overview(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, Access::admin(&[Scope::Overview])).await?;
    let now = chrono::Utc::now();
    let today = iso(chrono::Utc
        .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
        .single()
        .unwrap_or(now));
    let week = iso(now - chrono::Duration::days(7));
    let sb = &st.supabase;
    let mut aq: Q = HashMap::new();
    aq.insert("user_id".into(), admin.id.clone());
    let (open, s_today, s_7d, j_today, j_7d, failed, audit_res) = tokio::join!(
        count(sb.from("content_reports").select_count("id", true).eq("status", "open")),
        count(sb.from("profiles").select_count("id", true).gte("created_at", &today)),
        count(sb.from("profiles").select_count("id", true).gte("created_at", &week)),
        count(sb.from("job_offers").select_count("id", true).eq("is_active", true).eq("is_draft", false).gte("created_at", &today)),
        count(sb.from("job_offers").select_count("id", true).eq("is_active", true).eq("is_draft", false).gte("created_at", &week)),
        count(sb.from("stripe_webhook_events").select_count("stripe_event_id", true).eq("processing_status", "failed").gte("received_at", &week)),
        build_query(&st, Filter { q: &aq, limit: 5, ascending: false, cursor: false }).execute()
    );
    let audit_rows = audit_res.map(|r| rows(&r.data)).unwrap_or_default();
    let labels = fetch_actor_labels(&st, &actor_ids(&audit_rows)).await;
    Ok(Json(json!({
        "open_reports_count": open,
        "kpis": {
            "signups_today": s_today,
            "signups_7d": s_7d,
            "jobs_published_today": j_today,
            "jobs_published_7d": j_7d,
        },
        "failed_payments_count": failed,
        "recent_audit_events": audit_rows.iter().map(|r| to_dto(r, &labels)).collect::<Vec<_>>(),
    })))
}

// ---------- Content ----------

async fn sum_credits_for_ref(st: &AppState, ref_type: &str, ref_id: &str) -> i64 {
    let data = st
        .supabase
        .from("credit_ledger")
        .select("delta")
        .eq("ref_type", ref_type)
        .eq("ref_id", ref_id)
        .lt("delta", 0)
        .execute()
        .await
        .map(|r| r.data)
        .unwrap_or(Value::Null);
    rows(&data).iter().map(|r| r.i64_("delta").unwrap_or(0).abs()).sum()
}

fn or_null(row: &Value, k: &str) -> Value {
    row.get(k).cloned().unwrap_or(Value::Null)
}

async fn get_job(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, SUPPORT).await?;
    let id = uuid_param(&id)?;
    let row = st
        .supabase
        .from("job_offers")
        .select("id, title, company_id, is_active, is_draft, is_deleted, created_at, updated_at")
        .eq("id", &id)
        .maybe_single()
        .execute()
        .await
        .ok()
        .map(|r| r.data)
        .filter(|d| !d.is_null())
        .ok_or_else(|| ApiError::not_found("Job not found"))?;
    let credits = sum_credits_for_ref(&st, "job_offer", &id).await;
    let b = |k: &str| row.bool_(k) == Some(true);
    let status = if b("is_deleted") {
        "deleted"
    } else if b("is_draft") {
        "draft"
    } else if b("is_active") {
        "active"
    } else {
        "inactive"
    };
    let owner = match row.get("owner_id") {
        Some(v) if !v.is_null() => v.clone(),
        _ => or_null(&row, "company_id"),
    };
    let rid = str_or_empty(&row, "id");
    Ok(Json(json!({
        "id": rid,
        "title": or_null(&row, "title"),
        "owner_id": owner,
        "company_id": or_null(&row, "company_id"),
        "is_active": b("is_active"),
        "is_draft": b("is_draft"),
        "is_deleted": b("is_deleted"),
        "status_label": status,
        "created_at": str_or_empty(&row, "created_at"),
        "updated_at": or_null(&row, "updated_at"),
        "public_url": format!("{}/app/jobs/{}", st.config.pwa_public_url(), rid),
        "credits_spent": credits,
    })))
}

async fn unpublish(st: &AppState, admin_id: &str, table: &str, patch: Value, id: &str, missing: &str, event: &str, subject: &str) -> ApiResult<Json<Value>> {
    let r = st
        .supabase
        .from(table)
        .update(patch)
        .eq("id", id)
        .select("id")
        .maybe_single()
        .execute()
        .await;
    match r {
        Ok(r) if !r.data.is_null() => {}
        _ => return Err(ApiError::not_found(missing.to_string())),
    }
    audit::record_detached(st, admin_id, event, subject, id, json!({}));
    Ok(Json(json!({ "ok": true })))
}

async fn unpublish_job(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, SUPPORT.recent()).await?;
    let id = uuid_param(&id)?;
    unpublish(&st, &admin.id, "job_offers", json!({ "is_active": false, "is_draft": true }), &id, "Job not found", "admin.job.unpublished", "job_offer").await
}

async fn get_ad(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, SUPPORT).await?;
    let id = uuid_param(&id)?;
    let row = st
        .supabase
        .from("company_ads")
        .select("id, title, owner_id, status, created_at, updated_at, city, region")
        .eq("id", &id)
        .maybe_single()
        .execute()
        .await
        .ok()
        .map(|r| r.data)
        .filter(|d| !d.is_null())
        .ok_or_else(|| ApiError::not_found("Company ad not found"))?;
    let credits = sum_credits_for_ref(&st, "company_ad", &id).await;
    let rid = str_or_empty(&row, "id");
    Ok(Json(json!({
        "id": rid,
        "title": or_null(&row, "title"),
        "owner_id": or_null(&row, "owner_id"),
        "status": or_null(&row, "status"),
        "created_at": str_or_empty(&row, "created_at"),
        "updated_at": or_null(&row, "updated_at"),
        "city": or_null(&row, "city"),
        "region": or_null(&row, "region"),
        "public_url": format!("{}/profesionali/{}", st.config.pwa_public_url(), rid),
        "credits_spent": credits,
    })))
}

async fn unpublish_ad(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, SUPPORT.recent()).await?;
    let id = uuid_param(&id)?;
    unpublish(&st, &admin.id, "company_ads", json!({ "status": "paused" }), &id, "Company ad not found", "admin.company_ad.unpublished", "company_ad").await
}

async fn applications(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, SUPPORT).await?;
    let m = query_map(&q);
    let mut v = V::new();
    let job_id = v.opt_uuid(&m, "job_id");
    let user_id = v.opt_uuid(&m, "user_id");
    let limit = v.opt_int(&m, "limit", 1, 100);
    v.finish()?;
    let job_id = job_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let user_id = user_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if job_id.is_none() && user_id.is_none() {
        return Err(ApiError::bad_request("job_id or user_id is required"));
    }
    let limit = limit.unwrap_or(50).clamp(1, 100);
    let mut query = st
        .supabase
        .from("applications")
        .select_count("id, job_id, individual_id, status, created_at, updated_at", false)
        .eq("is_deleted", false)
        .order("created_at", false)
        .order("id", false)
        .limit(limit + 1);
    if let Some(j) = &job_id {
        query = query.eq("job_id", j);
    }
    if let Some(u) = &user_id {
        query = query.eq("individual_id", u);
    }
    if let Some(c) = qp(&q, "cursor") {
        query = query.lt("created_at", c);
    }
    let data = query.execute().await.map_err(|e| ApiError::bad_request(e.message))?.data;
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let next = if has_more {
        items.last().and_then(|r| r.str_("created_at")).filter(|s| !s.is_empty())
    } else {
        None
    };
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

async fn chat_rooms(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, SUPPORT).await?;
    let user_id = uuid_param(q.get("user_id").map(|s| s.as_str()).unwrap_or(""))?;
    let cap = clamp_num(q.get("limit"), 50, 1, 100);
    let rooms = st
        .supabase
        .from("chat_rooms")
        .select("id, company_id, individual_id, created_at")
        .or(&format!("company_id.eq.{user_id},individual_id.eq.{user_id}"))
        .order("created_at", false)
        .limit(cap)
        .execute()
        .await
        .map_err(|e| ApiError::bad_request(e.message))?
        .data;
    let items = join_all(rows(&rooms).into_iter().map(|r| {
        let st = st.clone();
        async move {
            let msg = st
                .supabase
                .from("chat_messages")
                .select("id, created_at")
                .eq("room_id", str_or_empty(&r, "id"))
                .order("created_at", false)
                .limit(1)
                .maybe_single()
                .execute()
                .await
                .map(|x| x.data)
                .unwrap_or(Value::Null);
            json!({
                "id": or_null(&r, "id"),
                "company_id": or_null(&r, "company_id"),
                "individual_id": or_null(&r, "individual_id"),
                "created_at": or_null(&r, "created_at"),
                // chat_rooms has no updated_at and message type lives inside the (encrypted) content, so
                // "updated" is the last message time, or the room creation time when it has no messages.
                "updated_at": if msg.is_null() { or_null(&r, "created_at") } else { or_null(&msg, "created_at") },
                "last_message_at": or_null(&msg, "created_at"),
            })
        }
    }))
    .await;
    Ok(Json(json!({ "items": items })))
}

// ---------- Cookie consent log ----------

async fn cookie_log(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, Access::admin(&[]).recent()).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let mut query = st
        .supabase
        .from("cookie_consent_log")
        .select("id, visitor_id, user_id, action, analytics, marketing, personalization, policy_version, source, page_path, user_agent, recorded_at")
        .order("recorded_at", false)
        .limit(limit + 1);
    for (param, col) in [("user_id", "user_id"), ("visitor_id", "visitor_id"), ("action", "action")] {
        if let Some(v) = qp(&q, param) {
            query = query.eq(col, v);
        }
    }
    if let Some(v) = qp(&q, "from") {
        query = query.gte("recorded_at", v);
    }
    if let Some(v) = qp(&q, "to") {
        query = query.lte("recorded_at", v);
    }
    if let Some(v) = qp(&q, "cursor") {
        query = query.lt("recorded_at", v);
    }
    let data = match query.execute().await {
        Ok(r) => r.data,
        Err(e) => {
            tracing::warn!("cookie_consent_log query failed: {}", e.message);
            let lower = e.message.to_lowercase();
            if lower.contains("cookie_consent_log") && (lower.contains("does not exist") || lower.contains("schema cache")) {
                return Err(ApiError::server("Tabuľka cookie_consent_log neexistuje. Spustite migráciu supabase/migrations/20260715120000_cookie_consent_log.sql (Supabase SQL alebo supabase db push)."));
            }
            return Err(ApiError::server(format!("Cookie consent log: {}", e.message)));
        }
    };
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let next = if has_more { items.last().map(|r| str_or_empty(r, "recorded_at")) } else { None };
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}
