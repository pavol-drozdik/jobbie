//! `admin/users` — search, detail, billing, grant credits, GDPR export, close, suspend.

use std::collections::HashSet;
use std::io::Write;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::audit::{self, now_iso, AuditEvent};
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{rows, Row};
use crate::util::{body_obj, is_uuid, parse_iso, query_map, str_or_empty, uuid_param, Q, V};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/users", get(list))
        .route("/admin/users/search", get(search))
        .route("/admin/users/{id}", get(detail))
        .route("/admin/users/{id}/billing", get(billing))
        .route("/admin/users/{id}/grant-credits", post(grant_credits))
        .route("/admin/users/{id}/revoke-credits", post(revoke_credits))
        .route("/admin/users/{id}/export-data", post(export_data))
        .route("/admin/users/{id}/close-account", post(close_account))
        .route("/admin/users/{id}/suspend", post(suspend))
        .route("/admin/users/{id}/unsuspend", post(unsuspend))
}

const PROFILE_COLS: &str = "id, display_name, company_name, app_role, account_status, created_at";

async fn lookup_email(st: &AppState, id: &str) -> Option<String> {
    st.supabase
        .auth_get_user(id)
        .await
        .ok()
        .and_then(|u| u.str_("email"))
}

/// GoTrue admin list with `filter` (email substring); exact match enforced here.
async fn user_id_by_email(st: &AppState, email: &str) -> Option<String> {
    let url = format!(
        "{}/auth/v1/admin/users?filter={}&per_page=50",
        st.supabase.url,
        urlencoding::encode(email)
    );
    let key = st.config.get("SUPABASE_SERVICE_ROLE_KEY")?;
    let res = st
        .supabase
        .http()
        .get(url)
        .header("apikey", &key)
        .header("Authorization", format!("Bearer {key}"))
        .send()
        .await
        .ok()?;
    let v: Value = res.json().await.ok()?;
    let want = email.trim().to_lowercase();
    v.get("users")?
        .as_array()?
        .iter()
        .find(|u| u.str_("email").map(|e| e.to_lowercase()) == Some(want.clone()))
        .and_then(|u| u.str_("id"))
}

fn search_item(row: &Value, email: Option<String>) -> Value {
    json!({
        "id": str_or_empty(row, "id"),
        "email": email,
        "display_name": row.get("display_name").cloned().unwrap_or(Value::Null),
        "company_name": row.get("company_name").cloned().unwrap_or(Value::Null),
        "app_role": row.get("app_role").cloned().unwrap_or(Value::Null),
        "account_status": row.get("account_status").cloned().unwrap_or(Value::Null),
        "created_at": str_or_empty(row, "created_at"),
    })
}

async fn profile_item(st: &AppState, id: &str) -> Option<Value> {
    let r = st
        .supabase
        .from("profiles")
        .select(PROFILE_COLS)
        .eq("id", id)
        .maybe_single()
        .execute()
        .await
        .ok()?;
    if r.data.is_null() {
        return None;
    }
    Some(search_item(&r.data, lookup_email(st, id).await))
}

const LIST_MIGRATION_HINT: &str =
    "Chýba migrácia 20261212120000_admin_users_list_and_growth.sql (admin_users_list).";

/// Keyset cursor: `<created_at>|<id>` of the last row on the previous page.
pub(crate) fn encode_cursor(created_at: &str, id: &str) -> String {
    format!("{created_at}|{id}")
}

/// Strict inverse of [`encode_cursor`]; `None` for anything that is not a timestamp and a UUID.
pub(crate) fn parse_cursor(raw: &str) -> Option<(String, String)> {
    let mut parts = raw.split('|');
    let (ts, id) = (parts.next()?, parts.next()?);
    if parts.next().is_some() || parse_iso(ts).is_none() || !is_uuid(id) {
        return None;
    }
    Some((ts.to_string(), id.to_string()))
}

pub(crate) fn next_cursor(items: &[Value], has_more: bool) -> Option<String> {
    if !has_more {
        return None;
    }
    let last = items.last()?;
    let created_at = last.get("created_at")?.as_str()?;
    let id = last.get("id")?.as_str()?;
    Some(encode_cursor(created_at, id))
}

pub(crate) fn list_rpc_args(
    q: Option<&str>,
    role: Option<&str>,
    status: Option<&str>,
    limit: i64,
    cursor: Option<(String, String)>,
) -> Value {
    let (before_created, before_id) = match cursor {
        Some((ts, id)) => (json!(ts), json!(id)),
        None => (Value::Null, Value::Null),
    };
    json!({
        "p_q": q,
        "p_role": role,
        "p_status": status,
        "p_limit": limit,
        "p_before_created": before_created,
        "p_before_id": before_id,
    })
}

/// Paged list of registered users (newest first) with e-mail and last sign-in.
async fn list(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, Access::admin(&[Scope::Users])).await?;
    // Empty params ("role=") mean "not set", not "invalid".
    let m: Map<String, Value> = query_map(&q)
        .into_iter()
        .filter(|(_, v)| v.as_str().map_or(true, |s| !s.trim().is_empty()))
        .collect();
    let mut v = V::new();
    let term = v.opt_str(&m, "q", 200);
    let role = v.opt_enum(&m, "role", &["company", "individual"]);
    let status = v.opt_enum(&m, "status", &["active", "suspended", "closed"]);
    let limit = v.opt_int(&m, "limit", 1, 100).unwrap_or(25);
    let cursor = match v.opt_str(&m, "cursor", 200) {
        Some(raw) => {
            let parsed = parse_cursor(raw.trim());
            if parsed.is_none() {
                v.err("cursor is invalid");
            }
            parsed
        }
        None => None,
    };
    v.finish()?;

    let args = list_rpc_args(
        term.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        role.as_deref(),
        status.as_deref(),
        limit,
        cursor,
    );
    let data = st
        .supabase
        .rpc("admin_users_list", args)
        .await
        .map_err(|e| {
            tracing::warn!("admin users list failed: {}", e.message);
            if e.message.contains("admin_users_list") {
                ApiError::server(LIST_MIGRATION_HINT)
            } else {
                ApiError::server(format!("Users: {}", e.message))
            }
        })?
        .data;
    let items: Vec<Value> = data
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has_more = data.get("has_more").and_then(Value::as_bool).unwrap_or(false);
    Ok(Json(json!({
        "next_cursor": next_cursor(&items, has_more),
        "total": data.get("total").cloned().unwrap_or(json!(0)),
        "items": items,
    })))
}

async fn search(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, Access::admin(&[Scope::Users, Scope::Support])).await?;
    let m = query_map(&q);
    let mut v = V::new();
    let term = v.opt_str(&m, "q", 200).unwrap_or_default();
    let limit = v.opt_int(&m, "limit", 1, 50).unwrap_or(20);
    v.finish()?;
    let items = search_people(&st, term.trim(), limit.clamp(1, 50) as usize).await;
    Ok(Json(json!({ "items": items })))
}

/// Profiles matching a UUID, an exact e-mail, or a name / company substring (also used by
/// the header search in `admin/search`).
pub(crate) async fn search_people(st: &AppState, term: &str, cap: usize) -> Vec<Value> {
    let term = term.trim().to_string();
    if term.is_empty() || cap == 0 {
        return vec![];
    }
    let mut items: Vec<Value> = vec![];
    let mut seen: HashSet<String> = HashSet::new();

    if crate::util::is_uuid(&term) {
        if let Some(item) = profile_item(st, &term).await {
            seen.insert(term.clone());
            items.push(item);
        }
    }
    if term.contains('@') && items.len() < cap {
        if let Some(uid) = user_id_by_email(st, &term).await {
            if !seen.contains(&uid) {
                if let Some(item) = profile_item(st, &uid).await {
                    seen.insert(uid);
                    items.push(item);
                }
            }
        }
    }
    if items.len() < cap {
        let escaped: String = term
            .chars()
            .filter(|c| !matches!(c, '%' | '_' | ',' | '(' | ')'))
            .collect();
        let data = st
            .supabase
            .from("profiles")
            .select(PROFILE_COLS)
            .or(&format!(
                "display_name.ilike.%{escaped}%,company_name.ilike.%{escaped}%"
            ))
            .order("created_at", false)
            .limit(cap as i64)
            .execute()
            .await
            .map(|r| r.data)
            .unwrap_or(Value::Null);
        for p in rows(&data) {
            let id = str_or_empty(&p, "id");
            if seen.contains(&id) {
                continue;
            }
            let email = lookup_email(st, &id).await;
            seen.insert(id);
            items.push(search_item(&p, email));
            if items.len() >= cap {
                break;
            }
        }
    }
    items.truncate(cap);
    items
}

async fn detail(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, Access::admin(&[Scope::Users, Scope::Support])).await?;
    let id = uuid_param(&id)?;
    let profile = st
        .supabase
        .from("profiles")
        .select(&format!("{PROFILE_COLS}, credits"))
        .eq("id", &id)
        .maybe_single()
        .execute()
        .await
        .ok()
        .map(|r| r.data)
        .filter(|d| !d.is_null())
        .ok_or_else(|| ApiError::not_found("User not found"))?;
    let auth_user = st.supabase.auth_get_user(&id).await.ok();
    let last_sign_in = auth_user
        .as_ref()
        .and_then(|u| u.get("last_sign_in_at").cloned())
        .unwrap_or(Value::Null);
    let email = match auth_user.as_ref().and_then(|u| u.str_("email")) {
        Some(e) => Some(e),
        None => lookup_email(&st, &id).await,
    };
    let mut out = search_item(&profile, email);
    out["credits"] = json!(profile.i64_("credits").unwrap_or(0));
    out["last_sign_in_at"] = last_sign_in;
    Ok(Json(out))
}

async fn billing(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, Access::admin(&[Scope::Users, Scope::Billing])).await?;
    let id = uuid_param(&id)?;
    let (ledger, gaps) = tokio::join!(list_ledger(&st, &id, 50), fulfillment_gaps(&st, &id));
    Ok(Json(json!({ "ledger": ledger?, "stripe": gaps })))
}

async fn list_ledger(st: &AppState, user_id: &str, limit: i64) -> ApiResult<Value> {
    let r = st
        .supabase
        .from("credit_ledger")
        .select("id, created_at, delta, balance_after, reason, ref_type, ref_id, transaction_type")
        .eq("user_id", user_id)
        .order("created_at", false)
        .limit(limit.clamp(1, 100))
        .execute()
        .await
        .map_err(|e| ApiError::unavailable(e.message))?;
    Ok(json!({ "items": if r.data.is_array() { r.data } else { json!([]) } }))
}

async fn fulfillment_gaps(st: &AppState, user_id: &str) -> Value {
    let since = crate::util::iso(chrono::Utc::now() - chrono::Duration::days(7));
    let failed = st
        .supabase
        .from("stripe_webhook_events")
        .select_count("stripe_event_id", true)
        .eq("processing_status", "failed")
        .gte("received_at", since)
        .execute()
        .await
        .ok()
        .and_then(|r| r.count)
        .unwrap_or(0);
    let purchases = st
        .supabase
        .from("credit_ledger")
        .select("ref_id")
        .eq("user_id", user_id)
        .eq("transaction_type", "purchase")
        .not("ref_id", "is", "null")
        .order("created_at", false)
        .limit(20)
        .execute()
        .await
        .map(|r| r.data)
        .unwrap_or(Value::Null);
    let mut missing = vec![];
    for pi in rows(&purchases)
        .iter()
        .map(|r| str_or_empty(r, "ref_id"))
        .filter(|id| id.starts_with("pi_"))
    {
        let found = st
            .supabase
            .from("stripe_credit_fulfillments")
            .select("payment_intent_id")
            .eq("payment_intent_id", &pi)
            .maybe_single()
            .execute()
            .await
            .map(|r| !r.data.is_null())
            .unwrap_or(false);
        if !found {
            missing.push(pi);
        }
    }
    json!({ "failed_webhooks_7d": failed, "missing_fulfillments": missing })
}

async fn grant_credits(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, Access::admin(&[Scope::Billing]).recent()).await?;
    let id = uuid_param(&id)?;
    st.throttle("users.grant-credits", 20)?;
    let m = body_obj(body);
    let mut v = V::new();
    let amount = v.req_int(&m, "amount", 1, 500);
    let reason = v.req_str(&m, "reason", 3, 500);
    v.finish()?;
    let reason = reason.trim().to_string();
    if reason.chars().count() < 3 {
        return Err(ApiError::bad_request("Reason is required (min 3 characters)."));
    }
    let audit_id = audit::record(
        &st,
        AuditEvent {
            actor_user_id: Some(&admin.id),
            event_type: "admin.credits.granted",
            subject_type: Some("profile"),
            subject_id: Some(&id),
            payload: json!({ "amount": amount, "reason": reason }),
        },
    )
    .await;
    let ref_id = format!("admin-grant:{}:{}", admin.id, chrono::Utc::now().timestamp_millis());
    let r = st
        .supabase
        .rpc(
            "grant_credits",
            json!({
                "p_user_id": id,
                "p_amount": amount,
                "p_source": "adjustment",
                "p_reason": reason,
                "p_expires_at": null,
                "p_grant_period": null,
                "p_stripe_invoice_id": null,
                "p_payment_intent_id": null,
                "p_audit_event_id": audit_id,
                "p_ref_type": "admin_grant",
                "p_ref_id": ref_id,
            }),
        )
        .await
        .map_err(|e| {
            tracing::warn!("grant_credits failed: {}", e.message);
            ApiError::unavailable(e.message)
        })?;
    Ok(Json(json!({ "balance_after": r.data.i64_("balance_after").unwrap_or(0) })))
}

/// Claw back credits (e.g. after a refund or abuse). Spends from the user's lots via
/// `spend_credits`, so it fails with a clear message when the balance is too low.
async fn revoke_credits(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, Access::admin(&[Scope::Billing]).recent()).await?;
    let id = uuid_param(&id)?;
    st.throttle("users.revoke-credits", 20)?;
    let m = body_obj(body);
    let mut v = V::new();
    let amount = v.req_int(&m, "amount", 1, 5000);
    let reason = v.req_str(&m, "reason", 3, 500);
    v.finish()?;
    let reason = reason.trim().to_string();
    if reason.chars().count() < 3 {
        return Err(ApiError::bad_request("Reason is required (min 3 characters)."));
    }
    let audit_id = audit::record(
        &st,
        AuditEvent {
            actor_user_id: Some(&admin.id),
            event_type: "admin.credits.revoked",
            subject_type: Some("profile"),
            subject_id: Some(&id),
            payload: json!({ "amount": amount, "reason": reason }),
        },
    )
    .await;
    let ref_id = format!("admin-clawback:{}:{}", admin.id, chrono::Utc::now().timestamp_millis());
    let r = st
        .supabase
        .rpc(
            "spend_credits",
            json!({
                "p_user_id": id,
                "p_amount": amount,
                "p_reason": format!("Admin clawback: {reason}"),
                "p_ref_type": "admin_clawback",
                "p_ref_id": ref_id,
                "p_audit_event_id": audit_id,
            }),
        )
        .await
        .map_err(|e| {
            if e.message.contains("INSUFFICIENT_CREDITS") {
                return ApiError::bad_request("Používateľ nemá dosť kreditov na odpísanie tejto sumy.");
            }
            tracing::warn!("revoke_credits failed: {}", e.message);
            ApiError::unavailable(e.message)
        })?;
    Ok(Json(json!({ "balance_after": r.data.i64_("balance_after").unwrap_or(0) })))
}

const README_TEXT: &str = "JOBBIE — export osobných údajov (GDPR, admin)\n============================================\n\nTento archív obsahuje kópiu údajov uložených vo vybranom účte k dátumu exportu.\nSúbor data.json je strojovo čitateľný prenos údajov.\n\nOtázky: ahoj@jobbie.sk\n";

async fn fetch_list(st: &AppState, q: crate::supabase::Query) -> Value {
    let _ = st;
    match q.execute().await {
        Ok(r) if r.data.is_array() => r.data,
        _ => json!([]),
    }
}

pub async fn build_export_payload(st: &AppState, user_id: &str) -> Value {
    let sb = &st.supabase;
    let profile = sb
        .from("profiles")
        .select("id, role, display_name, company_name, first_name, last_name, phone_e164, bio, location, sector, skills, notification_preferences, marketing_processing_consent, public_profile_enabled, billing_details, created_at, deleted_at, is_deleted, account_status")
        .eq("id", user_id)
        .maybe_single()
        .execute()
        .await
        .map(|r| r.data)
        .unwrap_or(Value::Null);
    let consents = fetch_list(st, sb.from("consent_events").select("consent_type, granted, source, recorded_at").eq("user_id", user_id).order("recorded_at", false).limit(500)).await;
    let cookies = fetch_list(st, sb.from("cookie_consent_log").select("action, analytics, marketing, personalization, policy_version, source, page_path, recorded_at").eq("user_id", user_id).order("recorded_at", false).limit(500)).await;
    let alerts = fetch_list(st, sb.from("job_email_alerts").select("id, name, is_active, frequency, newsletter, created_at, updated_at, last_dispatch_at").eq("user_id", user_id)).await;
    let applications = fetch_list(st, sb.from("applications").select("id, job_id, status, created_at, updated_at").eq("individual_id", user_id).eq("is_deleted", false).limit(500)).await;
    let cvs = fetch_list(st, sb.from("cvs").select("id, title:display_title, visible_to_employers, created_at, updated_at").eq("user_id", user_id).limit(50)).await;

    let profile_out = if let Value::Object(mut p) = profile {
        let mut billing = match p.get("billing_details") {
            Some(Value::Object(b)) => b.clone(),
            _ => Map::new(),
        };
        for k in ["card_number", "cvv", "pan"] {
            billing.remove(k);
        }
        p.insert("billing_details".into(), Value::Object(billing));
        Value::Object(p)
    } else {
        Value::Null
    };
    json!({
        "exported_at": now_iso(),
        "exported_by": "admin",
        "profile": profile_out,
        "consent_events": consents,
        "cookie_consent_log": cookies,
        "job_email_alerts": alerts,
        "applications": applications,
        "cvs": cvs,
    })
}

fn build_zip(json_text: &str) -> anyhow::Result<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .compression_level(Some(9));
        zip.start_file("data.json", opts)?;
        zip.write_all(json_text.as_bytes())?;
        zip.start_file("README.txt", opts)?;
        zip.write_all(README_TEXT.as_bytes())?;
        zip.finish()?;
    }
    Ok(buf.into_inner())
}

async fn export_data(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<impl IntoResponse> {
    let admin = authorize(&st, &h, Access::admin(&[Scope::Users]).recent()).await?;
    let id = uuid_param(&id)?;
    st.throttle("users.export-data", 5)?;
    let payload = build_export_payload(&st, &id).await;
    let text = serde_json::to_string_pretty(&payload).map_err(ApiError::internal)?;
    let zip = build_zip(&text)?;
    audit::record_detached(&st, &admin.id, "admin.user.data_exported", "profile", &id, json!({}));
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"jobbie-export-{id}.zip\"")),
        ],
        zip,
    ))
}

const CLOSED_EMPLOYER_JOB_LABEL: &str = "Zamestnávateľ — účet ukončený";
const CLOSE_CONFIRM_PHRASE: &str = "ZMAZAT UCET";

async fn close_account(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, Access::admin(&[Scope::Users]).recent()).await?;
    let id = uuid_param(&id)?;
    st.throttle("users.close-account", 5)?;
    let m = body_obj(body);
    let mut v = V::new();
    let phrase = v.req_str(&m, "confirm_phrase", 1, 64);
    v.finish()?;
    if phrase.trim() != CLOSE_CONFIRM_PHRASE {
        return Err(ApiError::bad_request(format!("Potvrďte frázou \"{CLOSE_CONFIRM_PHRASE}\".")));
    }
    let sb = &st.supabase;
    let exists = sb
        .from("profiles")
        .select("id")
        .eq("id", &id)
        .maybe_single()
        .execute()
        .await
        .map(|r| !r.data.is_null())
        .unwrap_or(false);
    if !exists {
        return Err(ApiError::bad_request("User not found"));
    }

    // Close + ban FIRST so a failure part-way through can't leave a half-wiped but
    // still usable account (same ordering as backend-ts AccountPermanentDeletionService).
    let deleted_at = now_iso();
    sb.from("profiles")
        .update(json!({ "is_deleted": true, "deleted_at": deleted_at, "account_status": "closed" }))
        .eq("id", &id)
        .execute()
        .await
        .map_err(|e| {
            tracing::error!("mark profile closed failed: {e}");
            ApiError::internal("Account deletion failed")
        })?;
    sb.auth_update_user(&id, json!({ "ban_duration": "876000h" }))
        .await
        .map_err(|e| {
            tracing::error!("ban before deletion failed: {e}");
            ApiError::internal("Account deletion failed")
        })?;

    let _ = sb
        .from("job_offers")
        .update(json!({ "is_active": false, "employer_name": CLOSED_EMPLOYER_JOB_LABEL, "employer_email": null }))
        .eq("company_id", &id)
        .eq("is_deleted", false)
        .execute()
        .await;
    if let Err(e) = sb
        .from("company_ads")
        .update(json!({ "status": "archived", "updated_at": now_iso() }))
        .eq("owner_id", &id)
        .eq("status", "active")
        .execute()
        .await
    {
        tracing::warn!("company_ads archive on account deletion: {}", e.message);
    }
    let _ = sb.from("job_email_alerts").update(json!({ "is_active": false })).eq("user_id", &id).execute().await;
    let cvs = sb.from("cvs").select("id").eq("user_id", &id).execute().await.map(|r| r.data).unwrap_or(Value::Null);
    let cv_ids: Vec<String> = rows(&cvs).iter().map(|r| str_or_empty(r, "id")).collect();
    if !cv_ids.is_empty() {
        let _ = sb.from("cvs").update(json!({ "visible_to_employers": false })).in_("id", &cv_ids).execute().await;
        let _ = sb
            .from("cv_personal_info")
            .update(json!({ "email": null, "phone": null, "linkedin_url": null, "address_street": null, "birth_date": null, "gender": null }))
            .in_("cv_id", &cv_ids)
            .execute()
            .await;
    }
    if let Some(email) = lookup_email(&st, &id).await.map(|e| e.trim().to_lowercase()).filter(|e| !e.is_empty()) {
        let _ = sb.from("subscribers").update(json!({ "consent": false })).eq("email", email).execute().await;
    }
    let _ = sb
        .from("api_user_sessions")
        .update(json!({ "revoked_at": now_iso() }))
        .eq("user_id", &id)
        .is("revoked_at", "null")
        .execute()
        .await;
    audit::record(
        &st,
        AuditEvent {
            actor_user_id: Some(&admin.id),
            event_type: "admin.user.account_deleted",
            subject_type: Some("profile"),
            subject_id: Some(&id),
            payload: json!({ "deleted_at": deleted_at, "permanent": true }),
        },
    )
    .await;
    sb.auth_delete_user(&id).await.map_err(|e| {
        tracing::error!("auth.admin.deleteUser failed: {}", e.message);
        ApiError::internal("Account deletion failed")
    })?;
    Ok(Json(json!({ "closed": true })))
}

async fn suspend(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, Access::admin(&[Scope::Users]).recent()).await?;
    let id = uuid_param(&id)?;
    st.throttle("users.suspend", 20)?;
    let reason = body_obj(body).get("reason").and_then(|v| v.as_str()).map(String::from);
    let reason_clean = reason.as_ref().map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
    st.supabase
        .from("profiles")
        .update(json!({
            "account_status": "suspended",
            "suspended_at": now_iso(),
            "suspended_reason": reason_clean,
            "suspended_by": admin.id,
        }))
        .eq("id", &id)
        .execute()
        .await?;
    let _ = st.supabase.auth_update_user(&id, json!({ "ban_duration": "876000h" })).await;
    let _ = st
        .supabase
        .from("api_user_sessions")
        .update(json!({ "revoked_at": now_iso() }))
        .eq("user_id", &id)
        .is("revoked_at", "null")
        .execute()
        .await;
    audit::record_detached(&st, &admin.id, "account.suspended", "profile", &id, json!({ "reason": reason }));
    Ok(Json(json!({ "ok": true })))
}

async fn unsuspend(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, Access::admin(&[Scope::Users]).recent()).await?;
    let id = uuid_param(&id)?;
    st.throttle("users.unsuspend", 20)?;
    st.supabase
        .from("profiles")
        .update(json!({ "account_status": "active", "suspended_at": null, "suspended_reason": null, "suspended_by": null }))
        .eq("id", &id)
        .execute()
        .await?;
    let _ = st.supabase.auth_update_user(&id, json!({ "ban_duration": "none" })).await;
    audit::record_detached(&st, &admin.id, "account.unsuspended", "profile", &id, json!({}));
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_contains_both_files() {
        let bytes = build_zip("{}").unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        assert!(z.by_name("data.json").is_ok());
        assert!(z.by_name("README.txt").is_ok());
    }

    const UUID: &str = "3f2b8c1e-5d4a-4e6f-9a7b-1c2d3e4f5a6b";
    const TS: &str = "2026-12-12T10:00:00.123456+00:00";

    #[test]
    fn cursor_roundtrip() {
        let c = encode_cursor(TS, UUID);
        assert_eq!(parse_cursor(&c), Some((TS.to_string(), UUID.to_string())));
    }

    #[test]
    fn cursor_rejects_garbage() {
        for bad in [
            "",
            "x",
            "2026-12-12|not-a-uuid",
            &format!("nope|{UUID}"),
            &format!("{TS}|{UUID}|extra"),
        ] {
            assert_eq!(parse_cursor(bad), None, "cursor {bad:?} must be rejected");
        }
    }

    #[test]
    fn rpc_args_nulls_when_absent() {
        let a = list_rpc_args(None, None, None, 25, None);
        assert_eq!(a["p_q"], Value::Null);
        assert_eq!(a["p_role"], Value::Null);
        assert_eq!(a["p_status"], Value::Null);
        assert_eq!(a["p_limit"], json!(25));
        assert_eq!(a["p_before_created"], Value::Null);
        assert_eq!(a["p_before_id"], Value::Null);
    }

    #[test]
    fn rpc_args_pass_q_literally_and_cursor_parts() {
        let q = "50%_off,'\\";
        let a = list_rpc_args(
            Some(q),
            Some("company"),
            Some("suspended"),
            10,
            Some((TS.to_string(), UUID.to_string())),
        );
        assert_eq!(a["p_q"], json!(q));
        assert_eq!(a["p_role"], json!("company"));
        assert_eq!(a["p_status"], json!("suspended"));
        assert_eq!(a["p_before_created"], json!(TS));
        assert_eq!(a["p_before_id"], json!(UUID));
    }

    #[test]
    fn next_cursor_only_when_more_rows() {
        let items = vec![json!({ "id": UUID, "created_at": TS })];
        assert_eq!(next_cursor(&items, false), None);
        assert_eq!(next_cursor(&items, true), Some(encode_cursor(TS, UUID)));
        assert_eq!(next_cursor(&[], true), None);
    }
}
