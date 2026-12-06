//! `admin/subscriptions` and `admin/billing/catalog` — who is subscribed to what, and the
//! purchasable catalog (credit packs, subscription plans).
//!
//! Catalog edits are limited to the `active` flag: prices and credits are tied to Stripe price
//! ids and billing config, so they stay a deliberate DB/Stripe change. Deactivating only hides
//! an item from the PWA pricing page and checkout (Nest catalog cache: up to 10 minutes);
//! existing subscribers keep their plan.

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::future::join_all;
use serde_json::{json, Value};

use crate::api::payments::{allowed, stripe_dashboard_base};
use crate::audit::{self, now_iso};
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{rows, PgError};
use crate::util::{body_obj, clamp_num, parse_iso, qp, uuid_param, Q};

const ACCESS: Access = Access::admin(&[Scope::Billing]);
const STATUSES: [&str; 4] = ["active", "canceled", "past_due", "unpaid"];
const PLAN_COLS: &str = "id, slug, name_sk, price_monthly_cents, monthly_credits, max_active_jobs, \
    max_cv_unlocks_monthly, max_cv_contacts_monthly, max_cv_pdf_downloads_monthly, stripe_price_id, \
    sort_order, active, updated_at";
const PACK_COLS: &str = "id, slug, name, name_sk, credits, unit_amount, currency, stripe_price_id, badge, sort_order, active, updated_at";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/subscriptions", get(list))
        .route("/admin/billing/catalog", get(catalog))
        .route("/admin/billing/credit-packs/{id}/active", post(set_pack_active))
        .route("/admin/billing/plans/{id}/active", post(set_plan_active))
}

fn query_error(what: &str, e: PgError) -> ApiError {
    tracing::warn!("{what} query failed: {}", e.message);
    ApiError::server(format!("{what}: {}", e.message))
}

/// `?status=&plan_id=&cancel_at_period_end=1&paid=1` — cursor on `created_at`.
async fn list(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let mut query = st
        .supabase
        .from("user_subscriptions")
        .select(
            "id, user_id, plan_id, status, cancel_at_period_end, current_period_end, stripe_subscription_id, \
             stripe_customer_id, created_at, updated_at, \
             plan:subscription_plans!plan_id(slug, name_sk, price_monthly_cents), \
             user:profiles!user_id(display_name, company_name)",
        )
        .order("created_at", false)
        .limit(limit + 1);
    if let Some(s) = allowed(qp(&q, "status"), &STATUSES) {
        query = query.eq("status", s);
    }
    if let Some(p) = qp(&q, "plan_id") {
        query = query.eq("plan_id", uuid_param(&p)?);
    }
    if qp(&q, "cancel_at_period_end").as_deref() == Some("1") {
        query = query.eq("cancel_at_period_end", true);
    }
    if qp(&q, "paid").as_deref() == Some("1") {
        query = query.not("stripe_subscription_id", "is", "null");
    }
    if let Some(c) = qp(&q, "cursor").filter(|s| parse_iso(s).is_some()) {
        query = query.lt("created_at", c);
    }
    let data = query.execute().await.map_err(|e| query_error("Subscriptions", e))?.data;
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let next = if has_more { items.last().and_then(|r| r.get("created_at").cloned()) } else { None };
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

async fn count(q: crate::supabase::Query) -> i64 {
    q.execute().await.ok().and_then(|r| r.count).unwrap_or(0)
}

/// Exact per-plan counts (`status` → n, plus `canceling` = active with cancel_at_period_end).
/// Count queries instead of fetching rows: PostgREST caps responses at `max_rows` (1000).
async fn plan_counts(st: &AppState, plan_id: &str) -> Value {
    let sb = &st.supabase;
    let base = || sb.from("user_subscriptions").select_count("id", true).eq("plan_id", plan_id);
    let (active, canceled, past_due, unpaid, canceling) = tokio::join!(
        count(base().eq("status", "active")),
        count(base().eq("status", "canceled")),
        count(base().eq("status", "past_due")),
        count(base().eq("status", "unpaid")),
        count(base().eq("status", "active").eq("cancel_at_period_end", true)),
    );
    json!({ "active": active, "canceled": canceled, "past_due": past_due, "unpaid": unpaid, "canceling": canceling })
}

async fn catalog(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let sb = &st.supabase;
    let (packs, plans) = tokio::join!(
        sb.from("credit_packs").select(PACK_COLS).order("sort_order", true).execute(),
        sb.from("subscription_plans").select(PLAN_COLS).order("sort_order", true).execute(),
    );
    let packs = packs.map_err(|e| query_error("Credit packs", e))?.data;
    let plans = plans.map_err(|e| query_error("Subscription plans", e))?.data;
    let ids: Vec<String> = rows(&plans).iter().filter_map(|p| p.get("id").and_then(|v| v.as_str()).map(String::from)).collect();
    let per_plan = join_all(ids.iter().map(|id| plan_counts(&st, id))).await;
    let counts: serde_json::Map<String, Value> = ids.into_iter().zip(per_plan).collect();
    Ok(Json(json!({ "credit_packs": packs, "plans": plans, "plan_subscription_counts": counts, "stripe_dashboard_base": stripe_dashboard_base(&st) })))
}

async fn set_active(st: &AppState, h: &HeaderMap, table: &str, kind: &str, id: &str, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(st, h, ACCESS.recent()).await?;
    let id = uuid_param(id)?;
    let active = match body_obj(body).get("active") {
        Some(Value::Bool(b)) => *b,
        _ => return Err(ApiError::validation(vec!["active must be a boolean value".into()])),
    };
    let data = st
        .supabase
        .from(table)
        .update(json!({ "active": active, "updated_at": now_iso() }))
        .eq("id", id.as_str())
        .select("id, slug, active")
        .execute()
        .await
        .map_err(|e| query_error(kind, e))?
        .data;
    let row = rows(&data).into_iter().next().ok_or_else(|| ApiError::not_found(format!("{kind} not found")))?;
    audit::record_detached(
        st,
        &admin.id,
        if active { "billing_catalog.activated" } else { "billing_catalog.deactivated" },
        kind,
        &id,
        json!({ "slug": row.get("slug"), "active": active }),
    );
    Ok(Json(row))
}

async fn set_pack_active(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    set_active(&st, &h, "credit_packs", "credit_pack", &id, body).await
}

async fn set_plan_active(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    set_active(&st, &h, "subscription_plans", "subscription_plan", &id, body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_filter_rejects_unknown_values() {
        assert_eq!(allowed(Some("past_due".into()), &STATUSES), Some("past_due"));
        assert_eq!(allowed(Some("active,canceled".into()), &STATUSES), None);
    }
}
