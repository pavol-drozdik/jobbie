//! `admin/billing` insights — outstanding credits (credit lots), promotions (job + company ad
//! top placements) and CV database usage against plan limits.
//!
//! Credits no longer expire (expiry cron removed). Lots granted earlier can still carry
//! `expires_at`; `spend_credits` skips them after that date while `profiles.credits` keeps
//! counting them until the next grant/spend recalculates — shown here as "past-dated".
//! Read-only; aggregates come from RPCs in migration 20261206120000.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde_json::{json, Value};

use crate::api::ops::{is_missing_migration, OPS_MIGRATION_HINT};
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{fetch_all, rows, PgError};
use crate::util::{clamp_num, iso, parse_iso, qp, uuid_param, Q};

const ACCESS: Access = Access::admin(&[Scope::Billing]);
const PROFILE_EMBED: &str = "owner:profiles!owner_id(display_name, company_name)";
const CV_USAGE_MAX_ROWS: i64 = 10_000;
/// `in.(…)` chunk size for id lookups (URL length).
const ID_CHUNK: usize = 150;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/billing/credits/summary", get(credits_summary))
        .route("/admin/billing/credits/dated", get(credits_dated))
        .route("/admin/users/{id}/credit-lots", get(user_credit_lots))
        .route("/admin/billing/promotions/summary", get(promotions_summary))
        .route("/admin/billing/promotions", get(promotions))
        .route("/admin/billing/cv-usage", get(cv_usage))
}

fn query_error(what: &str, e: PgError) -> ApiError {
    tracing::warn!("billing insights {what} query failed: {}", e.message);
    if is_missing_migration(&e) || e.message.contains("admin_credit_") || e.message.contains("admin_promotions_") {
        return ApiError::server(OPS_MIGRATION_HINT);
    }
    ApiError::server(format!("{what}: {}", e.message))
}

fn str_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str())
}

// ---------- Credits ----------

async fn credits_summary(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let sb = &st.supabase;
    let (summary, top) = tokio::join!(
        sb.rpc("admin_credit_balance_summary", json!({})),
        sb.from("profiles")
            .select("id, display_name, company_name, app_role, credits")
            .gt("credits", 0)
            .order("credits", false)
            .limit(20)
            .execute(),
    );
    let summary = summary.map_err(|e| query_error("Credit summary", e))?.data;
    let top = top.map_err(|e| query_error("Top balances", e))?.data;
    Ok(Json(json!({ "summary": summary, "top_holders": top })))
}

/// `?scope=past|30d|all&offset=` — users holding lots that carry an `expires_at`.
async fn credits_dated(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let offset = clamp_num(q.get("offset"), 0, 0, 100_000);
    let now = Utc::now();
    let until = match qp(&q, "scope").as_deref() {
        Some("past") => now,
        Some("30d") => now + Duration::days(30),
        _ => now + Duration::days(365 * 50),
    };
    let data = st
        .supabase
        .rpc("admin_credit_dated_users", json!({ "p_until": iso(until), "p_limit": limit + 1, "p_offset": offset }))
        .await
        .map_err(|e| query_error("Dated credits", e))?
        .data;
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.into_iter().take(limit as usize).collect();
    Ok(Json(json!({ "items": items, "next_offset": if has_more { json!(offset + limit) } else { Value::Null } })))
}

/// Every credit lot of one user (newest first), for "where did my credits go?".
async fn user_credit_lots(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, Access::admin(&[Scope::Billing, Scope::Support])).await?;
    let id = uuid_param(&id)?;
    let data = st
        .supabase
        .from("credit_lots")
        .select("id, amount_initial, amount_remaining, source, expires_at, grant_period, stripe_invoice_id, payment_intent_id, created_at")
        .eq("user_id", id.as_str())
        .order("created_at", false)
        .limit(200)
        .execute()
        .await
        .map_err(|e| query_error("Credit lots", e))?
        .data;
    Ok(Json(json!({ "items": data })))
}

// ---------- Promotions ----------

async fn promotions_summary(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let since = iso(Utc::now() - Duration::days(30));
    let data = st
        .supabase
        .rpc("admin_promotions_summary", json!({ "p_since": since }))
        .await
        .map_err(|e| query_error("Promotions summary", e))?
        .data;
    Ok(Json(data))
}

/// `?type=job|ad&state=active|ending|ended|all&cursor=` (cursor = `ends_at` for active/ending,
/// `created_at` otherwise).
async fn promotions(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let is_ad = qp(&q, "type").as_deref() == Some("ad");
    let now = Utc::now();
    let now_s = iso(now);
    let state = qp(&q, "state").unwrap_or_else(|| "active".into());
    let (table, cols) = if is_ad {
        (
            "company_ad_promotions",
            format!("id, company_ad_id, owner_id, kind, starts_at, ends_at, credits_spent, created_at, ad:company_ads(title), {PROFILE_EMBED}"),
        )
    } else {
        (
            "job_promotions",
            format!("id, job_id, owner_id, kind, starts_at, ends_at, credits_spent, created_at, job:job_offers(title), {PROFILE_EMBED}"),
        )
    };
    let mut query = st.supabase.from(table).select(&cols).limit(limit + 1);
    let ts = match state.as_str() {
        "ended" => {
            query = query.lte("ends_at", &now_s).order("ends_at", false);
            "ends_at"
        }
        "all" => {
            query = query.order("created_at", false);
            "created_at"
        }
        "ending" => {
            query = query
                .gt("ends_at", &now_s)
                .lte("ends_at", iso(now + Duration::days(3)))
                .order("ends_at", true);
            "ends_at"
        }
        _ => {
            query = query.lte("starts_at", &now_s).gt("ends_at", &now_s).order("ends_at", true);
            "ends_at"
        }
    };
    if let Some(c) = qp(&q, "cursor").filter(|s| parse_iso(s).is_some()) {
        // active/ending are listed soonest-ending first (ascending); ended/all newest first.
        let ascending = !matches!(state.as_str(), "ended" | "all");
        query = if ascending { query.gt(ts, c) } else { query.lt(ts, c) };
    }
    let data = query.execute().await.map_err(|e| query_error("Promotions", e))?.data;
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let next = if has_more { items.last().and_then(|r| r.get(ts).cloned()) } else { None };
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

// ---------- CV database usage ----------

/// `YYYY-MM` → first day of that month; defaults to the current UTC month.
fn period_month(raw: Option<String>, now: DateTime<Utc>) -> NaiveDate {
    raw.and_then(|m| NaiveDate::parse_from_str(&format!("{m}-01"), "%Y-%m-%d").ok())
        .filter(|d| d.year() >= 2024 && *d <= now.date_naive())
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(now.year(), now.month(), 1).expect("valid month"))
}

/// Mirrors Nest `hasPaidPlanAccessFromRow`.
pub(crate) fn has_paid_access(slug: &str, sub: &Value, now: DateTime<Utc>) -> bool {
    if slug.is_empty() || slug == "zadarmo" {
        return false;
    }
    let status = str_of(sub, "status").unwrap_or("").trim();
    if !status.is_empty() && status != "canceled" {
        return true;
    }
    if sub.get("cancel_at_period_end").and_then(|v| v.as_bool()).unwrap_or(false) {
        return true;
    }
    str_of(sub, "current_period_end").and_then(parse_iso).is_some_and(|end| end > now)
}

/// Highest used/limit ratio across the three quotas (None when every quota is unlimited).
pub(crate) fn max_ratio(usage: &Value, plan: Option<&Value>) -> Option<f64> {
    let plan = plan?;
    [
        ("unlocks_count", "max_cv_unlocks_monthly"),
        ("contacts_count", "max_cv_contacts_monthly"),
        ("pdf_downloads_count", "max_cv_pdf_downloads_monthly"),
    ]
    .iter()
    .filter_map(|(used, max)| {
        let limit = plan.get(*max).and_then(|v| v.as_f64()).filter(|l| *l > 0.0)?;
        Some(usage.get(*used).and_then(|v| v.as_f64()).unwrap_or(0.0) / limit)
    })
    .fold(None, |acc: Option<f64>, r| Some(acc.map_or(r, |a| a.max(r))))
}

async fn cv_usage(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let now = Utc::now();
    let month = period_month(qp(&q, "month"), now).format("%Y-%m-%d").to_string();
    let sb = &st.supabase;
    let usage = fetch_all(
        || {
            sb.from("employer_cv_monthly_usage")
                .select("company_id, unlocks_count, contacts_count, pdf_downloads_count, updated_at")
                .eq("period_month", month.as_str())
                .order("company_id", true)
        },
        CV_USAGE_MAX_ROWS,
    )
    .await
    .map_err(|e| query_error("CV usage", e))?;
    let plans = sb
        .from("subscription_plans")
        .select("id, slug, name_sk, max_cv_unlocks_monthly, max_cv_contacts_monthly, max_cv_pdf_downloads_monthly")
        .execute()
        .await
        .map_err(|e| query_error("Plans", e))?
        .data;
    let plans = rows(&plans);
    let plan_by_id: HashMap<String, Value> =
        plans.iter().filter_map(|p| str_of(p, "id").map(|id| (id.to_string(), p.clone()))).collect();
    let free_plan = plans.iter().find(|p| str_of(p, "slug") == Some("zadarmo")).cloned();

    let ids: Vec<String> = usage
        .iter()
        .filter_map(|r| str_of(r, "company_id").map(String::from))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut subs: HashMap<String, Value> = HashMap::new();
    let mut profiles: HashMap<String, Value> = HashMap::new();
    for chunk in ids.chunks(ID_CHUNK) {
        let (s, p) = tokio::join!(
            sb.from("user_subscriptions")
                .select("user_id, plan_id, status, cancel_at_period_end, current_period_end")
                .in_("user_id", chunk)
                .execute(),
            sb.from("profiles").select("id, display_name, company_name").in_("id", chunk).execute(),
        );
        for r in rows(&s.map_err(|e| query_error("Subscriptions", e))?.data) {
            if let Some(uid) = str_of(&r, "user_id") {
                subs.insert(uid.to_string(), r.clone());
            }
        }
        for r in rows(&p.map_err(|e| query_error("Profiles", e))?.data) {
            if let Some(id) = str_of(&r, "id") {
                profiles.insert(id.to_string(), r.clone());
            }
        }
    }

    let (mut unlocks, mut contacts, mut pdfs) = (0i64, 0i64, 0i64);
    let mut items: Vec<Value> = usage
        .iter()
        .map(|u| {
            let cid = str_of(u, "company_id").unwrap_or_default();
            unlocks += u.get("unlocks_count").and_then(|v| v.as_i64()).unwrap_or(0);
            contacts += u.get("contacts_count").and_then(|v| v.as_i64()).unwrap_or(0);
            pdfs += u.get("pdf_downloads_count").and_then(|v| v.as_i64()).unwrap_or(0);
            let sub = subs.get(cid);
            let sub_plan = sub.and_then(|s| str_of(s, "plan_id")).and_then(|pid| plan_by_id.get(pid));
            let plan = match (sub, sub_plan) {
                (Some(s), Some(p)) if has_paid_access(str_of(p, "slug").unwrap_or(""), s, now) => Some(p),
                _ => free_plan.as_ref(),
            };
            let unlimited = plan.and_then(|p| str_of(p, "slug")) == Some("agentura");
            let ratio = if unlimited { None } else { max_ratio(u, plan) };
            let mut o = u.clone();
            o["profile"] = profiles.get(cid).cloned().unwrap_or(Value::Null);
            o["plan"] = plan
                .map(|p| {
                    json!({
                        "slug": p["slug"], "name_sk": p["name_sk"],
                        "max_cv_unlocks_monthly": if unlimited { Value::Null } else { p["max_cv_unlocks_monthly"].clone() },
                        "max_cv_contacts_monthly": if unlimited { Value::Null } else { p["max_cv_contacts_monthly"].clone() },
                        "max_cv_pdf_downloads_monthly": if unlimited { Value::Null } else { p["max_cv_pdf_downloads_monthly"].clone() },
                    })
                })
                .unwrap_or(Value::Null);
            o["max_ratio"] = ratio.map(|r| json!((r * 1000.0).round() / 1000.0)).unwrap_or(Value::Null);
            o
        })
        .collect();
    items.sort_by(|a, b| {
        let r = |v: &Value| v["max_ratio"].as_f64().unwrap_or(-1.0);
        r(b).partial_cmp(&r(a)).unwrap_or(std::cmp::Ordering::Equal).then_with(|| {
            b["unlocks_count"].as_i64().unwrap_or(0).cmp(&a["unlocks_count"].as_i64().unwrap_or(0))
        })
    });
    let near_limit = items.iter().filter(|i| i["max_ratio"].as_f64().is_some_and(|r| r >= 0.8)).count();
    let at_limit = items.iter().filter(|i| i["max_ratio"].as_f64().is_some_and(|r| r >= 1.0)).count();
    Ok(Json(json!({
        "month": month,
        "totals": {
            "companies": items.len(),
            "unlocks": unlocks,
            "contacts": contacts,
            "pdf_downloads": pdfs,
            "near_limit": near_limit,
            "at_limit": at_limit,
        },
        "truncated": usage.len() as i64 >= CV_USAGE_MAX_ROWS,
        "items": items,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn period_month_parses_and_clamps() {
        let now = parse_iso("2026-12-06T10:00:00Z").unwrap();
        assert_eq!(period_month(Some("2026-11".into()), now).to_string(), "2026-11-01");
        assert_eq!(period_month(None, now).to_string(), "2026-12-01");
        assert_eq!(period_month(Some("2027-01".into()), now).to_string(), "2026-12-01");
        assert_eq!(period_month(Some("garbage".into()), now).to_string(), "2026-12-01");
    }

    #[test]
    fn paid_access_mirrors_nest() {
        let now = parse_iso("2026-12-06T10:00:00Z").unwrap();
        assert!(!has_paid_access("zadarmo", &json!({ "status": "active" }), now));
        assert!(has_paid_access("standard", &json!({ "status": "past_due" }), now));
        assert!(!has_paid_access("standard", &json!({ "status": "canceled" }), now));
        assert!(has_paid_access("standard", &json!({ "status": "canceled", "cancel_at_period_end": true }), now));
        assert!(has_paid_access("standard", &json!({ "status": "", "current_period_end": "2026-12-20T00:00:00Z" }), now));
    }

    #[test]
    fn max_ratio_uses_highest_limited_quota() {
        let plan = json!({ "max_cv_unlocks_monthly": 10, "max_cv_contacts_monthly": null, "max_cv_pdf_downloads_monthly": 4 });
        let usage = json!({ "unlocks_count": 5, "contacts_count": 99, "pdf_downloads_count": 3 });
        assert_eq!(max_ratio(&usage, Some(&plan)), Some(0.75));
        assert_eq!(max_ratio(&usage, Some(&json!({}))), None);
        assert_eq!(max_ratio(&usage, None), None);
    }
}
