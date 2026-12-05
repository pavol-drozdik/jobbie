//! `admin/moderation` — banners, jobs, content reports.

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::future::join_all;
use serde_json::{json, Value};

use crate::audit::{self, now_iso, AuditEvent};
use crate::auth::{authorize, Access, CurrentUser, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{rows, Row};
use crate::util::{body_obj, clamp_num, str_or_empty, str_or_null, Q, V};

const READ: Access = Access::admin(&[Scope::Moderation]);
const WRITE: Access = Access::admin(&[Scope::Moderation]).recent();

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/moderation/pending/banners", get(pending_banners))
        .route("/admin/moderation/reports/count", get(reports_count))
        .route("/admin/moderation/reports/open", get(reports_open))
        .route("/admin/moderation/decisions", post(decisions))
        .route("/admin/moderation/banners/{id}/approve", post(banner_approve))
        .route("/admin/moderation/banners/{id}/reject", post(banner_reject))
        .route("/admin/moderation/jobs/{id}/approve", post(job_approve))
        .route("/admin/moderation/jobs/{id}/reject", post(job_reject))
        .route("/admin/moderation/reports/{id}/claim", post(report_claim))
        .route("/admin/moderation/reports/{id}/dismiss", post(report_dismiss))
        .route("/admin/moderation/reports/{id}/hide", post(report_hide))
}

async fn pending_banners(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, READ).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 100);
    let data = st
        .supabase
        .from("banner_ads")
        .select("id, title, owner_id, placement, status, created_at")
        .eq("status", "pending_review")
        .order("created_at", false)
        .limit(limit)
        .execute()
        .await
        .map(|r| r.data)
        .unwrap_or(Value::Null);
    Ok(Json(json!({ "items": if data.is_array() { data } else { json!([]) } })))
}

async fn reports_count(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, READ).await?;
    let r = st
        .supabase
        .from("content_reports")
        .select_count("id", true)
        .eq("status", "open")
        .execute()
        .await
        .map_err(|e| ApiError::internal(format!("content_reports count failed: {e}")))?;
    Ok(Json(json!({ "count": r.count.unwrap_or(0) })))
}

async fn reports_open(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, READ).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 100);
    let r = st
        .supabase
        .from("content_reports")
        .select("*")
        .eq("status", "open")
        .order("created_at", true)
        .limit(limit)
        .execute()
        .await
        .map_err(|e| ApiError::internal(format!("content_reports list failed: {e}")))?;
    let items = join_all(rows(&r.data).into_iter().map(|row| enrich_report(&st, row))).await;
    Ok(Json(json!({ "items": items })))
}

async fn enrich_report(st: &AppState, row: Value) -> Value {
    let target_type = str_or_empty(&row, "target_type");
    let target_id = str_or_empty(&row, "target_id");
    let (title, subtitle, url) = target_preview(st, &target_type, &target_id).await;
    let created_at = str_or_empty(&row, "created_at");
    let age_hours = crate::util::parse_iso(&created_at)
        .map(|d| ((chrono::Utc::now() - d).num_milliseconds() / 3_600_000).max(0))
        .unwrap_or(0);
    json!({
        "id": str_or_empty(&row, "id"),
        "reporter_user_id": str_or_null(&row, "reporter_user_id"),
        "target_type": target_type,
        "target_id": target_id,
        "reason": str_or_empty(&row, "reason"),
        "status": str_or_empty(&row, "status"),
        "created_at": created_at,
        "preview_title": title,
        "preview_subtitle": subtitle,
        "public_url": url,
        "claimed_at": str_or_null(&row, "claimed_at"),
        "claimed_by": str_or_null(&row, "claimed_by"),
        "age_hours": age_hours,
        "escalated": age_hours >= 24,
    })
}

fn trimmed(v: &Value, k: &str) -> Option<String> {
    v.str_(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

async fn target_preview(st: &AppState, target_type: &str, id: &str) -> (Option<String>, Option<String>, Option<String>) {
    let base = st.config.pwa_public_url();
    let fetch = |table: &'static str, cols: &'static str| {
        let st = st.clone();
        let id = id.to_string();
        async move {
            st.supabase
                .from(table)
                .select(cols)
                .eq("id", id)
                .maybe_single()
                .execute()
                .await
                .map(|r| r.data)
                .unwrap_or(Value::Null)
        }
    };
    match target_type {
        "job_offer" => {
            let d = fetch("job_offers", "title, is_active, is_draft").await;
            if d.is_null() {
                return (None, Some("Ponuka nenájdená".into()), None);
            }
            let active = d.bool_("is_active").unwrap_or(false) && !d.bool_("is_draft").unwrap_or(false);
            (
                trimmed(&d, "title"),
                Some(if active { "Aktívna" } else { "Neaktívna / koncept" }.into()),
                Some(format!("{base}/app/jobs/{id}")),
            )
        }
        "company_profile" => {
            let d = fetch("profiles", "display_name, company_name, public_profile_enabled").await;
            if d.is_null() {
                return (None, Some("Profil nenájdený".into()), None);
            }
            let name = trimmed(&d, "company_name").or_else(|| trimmed(&d, "display_name"));
            let sub = if d.bool_("public_profile_enabled") == Some(false) {
                "Verejný profil vypnutý"
            } else {
                "Profil firmy"
            };
            (name, Some(sub.into()), Some(format!("{base}/profil/{id}")))
        }
        "company_ad" => {
            let d = fetch("company_ads", "title, status").await;
            if d.is_null() {
                return (None, Some("Inzerát nenájdený".into()), None);
            }
            let sub = d
                .str_("status")
                .filter(|s| !s.is_empty())
                .map(|s| format!("Stav: {s}"))
                .unwrap_or_else(|| "Inzerát profesionála".into());
            (trimmed(&d, "title"), Some(sub), Some(format!("{base}/profesionali/{id}")))
        }
        "banner_ad" => {
            let d = fetch("banner_ads", "title, status").await;
            if d.is_null() {
                return (None, Some("Banner nenájdený".into()), None);
            }
            let sub = d.str_("status").filter(|s| !s.is_empty()).map(|s| format!("Stav: {s}"));
            (trimmed(&d, "title"), sub, None)
        }
        "company_review" => (Some("Recenzia firmy".into()), Some(id.to_string()), None),
        "chat_message" => (Some("Správa v chate".into()), Some(id.to_string()), Some(format!("{base}/chat"))),
        other => (None, Some(other.to_string()), None),
    }
}

async fn record_decision(st: &AppState, moderator: &CurrentUser, subject_type: &str, subject_id: &str, decision: &str, reason: Option<String>) {
    let audit_id = audit::record(
        st,
        AuditEvent {
            actor_user_id: Some(&moderator.id),
            event_type: "moderation.decision",
            subject_type: Some(subject_type),
            subject_id: Some(subject_id),
            payload: json!({ "decision": decision, "reason": reason }),
        },
    )
    .await;
    let _ = st
        .supabase
        .from("moderation_decisions")
        .insert(json!({
            "subject_type": subject_type,
            "subject_id": subject_id,
            "moderator_user_id": moderator.id,
            "decision": decision,
            "reason": reason,
            "metadata": {},
            "audit_event_id": audit_id,
        }))
        .execute()
        .await;
}

async fn decisions(State(st): State<AppState>, h: HeaderMap, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, WRITE).await?;
    let m = body_obj(body);
    let mut v = V::new();
    let subject_type = v.req_str(&m, "subject_type", 1, 64);
    let subject_id = v.req_str(&m, "subject_id", 1, 128);
    let decision = v.req_str(&m, "decision", 1, 64);
    let reason = v.opt_str(&m, "reason", 2000);
    v.finish()?;
    record_decision(&st, &admin, &subject_type, &subject_id, &decision, reason).await;
    Ok(Json(json!({ "ok": true })))
}

/// Unvalidated `reason` (the Nest handlers used a `Pick<>` type → no ValidationPipe).
fn reason_of(body: Option<Json<Value>>) -> Option<String> {
    body_obj(body).get("reason").and_then(|v| v.as_str()).map(String::from)
}

async fn moderate_banner(st: AppState, h: HeaderMap, id: String, body: Option<Json<Value>>, decision: &str) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, WRITE).await?;
    let status = if decision == "approve" { "active" } else { "rejected" };
    let r = st
        .supabase
        .from("banner_ads")
        .update(json!({ "status": status }))
        .eq("id", &id)
        .select("id, owner_id")
        .maybe_single()
        .execute()
        .await;
    match r {
        Ok(r) if !r.data.is_null() => {}
        _ => return Err(ApiError::not_found("Banner not found")),
    }
    record_decision(&st, &admin, "banner_ad", &id, decision, reason_of(body)).await;
    Ok(Json(json!({ "ok": true })))
}

async fn banner_approve(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    moderate_banner(st, h, id, body, "approve").await
}
async fn banner_reject(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    moderate_banner(st, h, id, body, "reject").await
}

async fn moderate_job(st: AppState, h: HeaderMap, id: String, body: Option<Json<Value>>, decision: &str) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, WRITE).await?;
    let patch = if decision == "approve" {
        json!({ "is_active": true, "is_deleted": false })
    } else {
        json!({ "is_active": false, "is_deleted": true })
    };
    let r = st
        .supabase
        .from("job_offers")
        .update(patch)
        .eq("id", &id)
        .select("id")
        .maybe_single()
        .execute()
        .await;
    match r {
        Ok(r) if !r.data.is_null() => {}
        _ => return Err(ApiError::not_found("Job not found")),
    }
    record_decision(&st, &admin, "job_offer", &id, decision, reason_of(body)).await;
    Ok(Json(json!({ "ok": true })))
}

async fn job_approve(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    moderate_job(st, h, id, body, "approve").await
}
async fn job_reject(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    moderate_job(st, h, id, body, "reject").await
}

async fn report_claim(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, WRITE).await?;
    let r = st
        .supabase
        .from("content_reports")
        .update(json!({ "claimed_at": now_iso(), "claimed_by": admin.id }))
        .eq("id", &id)
        .eq("status", "open")
        .select("id")
        .maybe_single()
        .execute()
        .await;
    match r {
        Ok(r) if !r.data.is_null() => {}
        _ => return Err(ApiError::not_found("Report not found or not open")),
    }
    audit::record_detached(&st, &admin.id, "moderation.report.claimed", "content_report", &id, json!({}));
    Ok(Json(json!({ "ok": true })))
}

/// DismissReportDto: optional `resolution_code` (enum) + `note` (≤2000).
fn dismiss_dto(body: Option<Json<Value>>) -> ApiResult<(Option<String>, Option<String>)> {
    let m = body_obj(body);
    let mut v = V::new();
    let code = v.opt_enum(&m, "resolution_code", &["spam", "harassment", "duplicate", "false_report", "other"]);
    let note = v.opt_str(&m, "note", 2000);
    v.finish()?;
    let clean = |s: Option<String>| s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    Ok((clean(code), clean(note)))
}

async fn report_dismiss(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, WRITE).await?;
    let (code, note) = dismiss_dto(body)?;
    let report = st
        .supabase
        .from("content_reports")
        .select("id, target_type, target_id")
        .eq("id", &id)
        .maybe_single()
        .execute()
        .await
        .ok()
        .map(|r| r.data)
        .filter(|d| !d.is_null())
        .ok_or_else(|| ApiError::not_found("Report not found"))?;
    let now = now_iso();
    st.supabase
        .from("content_reports")
        .update(json!({
            "status": "dismissed",
            "reviewed_at": now,
            "reviewed_by": admin.id,
            "handled_at": now,
            "handled_by": admin.id,
            "resolution_code": code,
        }))
        .eq("id", &id)
        .execute()
        .await
        .map_err(|_| ApiError::not_found("Report not found"))?;
    audit::record_detached(
        &st,
        &admin.id,
        "moderation.report.dismissed",
        &str_or_empty(&report, "target_type"),
        &str_or_empty(&report, "target_id"),
        json!({ "report_id": id, "note": note, "resolution_code": code }),
    );
    Ok(Json(json!({ "ok": true })))
}

async fn apply_hide(st: &AppState, target_type: &str, target_id: &str) -> ApiResult<()> {
    let (table, patch, missing) = match target_type {
        "job_offer" => ("job_offers", json!({ "is_active": false, "is_draft": true }), "Job not found"),
        "company_profile" => ("profiles", json!({ "public_profile_enabled": false }), "Profile not found"),
        "company_ad" => ("company_ads", json!({ "status": "paused" }), "Company ad not found"),
        "banner_ad" => ("banner_ads", json!({ "status": "rejected" }), "Banner not found"),
        other => {
            return Err(ApiError::bad_request(format!(
                "Hide is not supported for target_type={other}"
            )))
        }
    };
    let r = st
        .supabase
        .from(table)
        .update(patch)
        .eq("id", target_id)
        .select("id")
        .maybe_single()
        .execute()
        .await;
    match r {
        Ok(r) if !r.data.is_null() => Ok(()),
        _ => Err(ApiError::not_found(missing)),
    }
}

async fn report_hide(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, WRITE).await?;
    let (code, note) = dismiss_dto(body)?;
    let report = st
        .supabase
        .from("content_reports")
        .select("id, target_type, target_id, status")
        .eq("id", &id)
        .maybe_single()
        .execute()
        .await
        .ok()
        .map(|r| r.data)
        .filter(|d| !d.is_null())
        .ok_or_else(|| ApiError::not_found("Report not found"))?;
    if report.str_("status").as_deref() != Some("open") {
        return Err(ApiError::bad_request("Report is not open"));
    }
    let tt = str_or_empty(&report, "target_type");
    let tid = str_or_empty(&report, "target_id");
    apply_hide(&st, &tt, &tid).await?;
    let now = now_iso();
    let _ = st
        .supabase
        .from("content_reports")
        .update(json!({
            "status": "reviewed",
            "reviewed_at": now,
            "reviewed_by": admin.id,
            "handled_at": now,
            "handled_by": admin.id,
            "resolution_code": code,
        }))
        .eq("id", &id)
        .execute()
        .await;
    audit::record_detached(
        &st,
        &admin.id,
        "moderation.report.content_hidden",
        &tt,
        &tid,
        json!({ "report_id": id, "note": note, "resolution_code": code }),
    );
    Ok(Json(json!({ "ok": true })))
}
