//! `admin/payments` — Stripe pipeline health (read-only): webhook processing, credit
//! fulfilments, refunds/disputes, and invoice e-mail delivery.
//!
//! Webhook `processing_status`: `received` → `processing` → `processed` | `failed`. A failed
//! event is re-claimed when Stripe retries it; one stuck in `processing` (worker died) is not.
//! Invoice e-mails: a failed send deletes its claim, so only `sending` rows older than the
//! backend's 15-minute takeover window indicate a stuck delivery.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::routing::get;
use axum::{Json, Router};
use chrono::{Duration, Utc};
use serde_json::{json, Value};

use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{rows, PgError, Query as PgQuery};
use crate::util::{clamp_num, ilike_term, iso, parse_iso, qp, Q};

const ACCESS: Access = Access::admin(&[Scope::Billing]);
/// Mirrors `BillingInvoiceEmailService` stale-claim takeover.
const INVOICE_STALE_MINUTES: i64 = 15;
/// A webhook still `processing` after this is treated as stuck.
const WEBHOOK_STUCK_MINUTES: i64 = 10;
const WEBHOOK_STATUSES: [&str; 4] = ["received", "processing", "processed", "failed"];
const FINANCIAL_CATEGORIES: [&str; 2] = ["refund", "dispute"];
const INVOICE_MIGRATION_HINT: &str =
    "Chýba migrácia supabase/migrations/20261205140000_billing_invoice_email_dispatch_status.sql.";
const USER_EMBED: &str = "user:profiles!user_id(display_name, company_name)";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/payments/summary", get(summary))
        .route("/admin/payments/webhooks", get(webhooks))
        .route("/admin/payments/financial-events", get(financial_events))
        .route("/admin/payments/fulfillments", get(fulfillments))
        .route("/admin/payments/invoice-emails", get(invoice_emails))
}

fn query_error(what: &str, e: PgError) -> ApiError {
    tracing::warn!("payments {what} query failed: {}", e.message);
    // Before migration 20261205140000 the invoice dispatch status/claimed_at columns do not exist.
    if e.message.contains("claimed_at") || e.message.contains("billing_invoice_email_dispatches.status") {
        return ApiError::server(INVOICE_MIGRATION_HINT);
    }
    ApiError::server(format!("{what}: {}", e.message))
}

/// `https://dashboard.stripe.com` or `…/test` when `STRIPE_DASHBOARD_TEST_MODE=1` (staging).
fn stripe_dashboard_base(st: &AppState) -> String {
    let test = matches!(st.config.get("STRIPE_DASHBOARD_TEST_MODE").as_deref(), Some("1") | Some("true"));
    if test {
        "https://dashboard.stripe.com/test".into()
    } else {
        "https://dashboard.stripe.com".into()
    }
}

/// Only known enum values reach PostgREST filters.
pub(crate) fn allowed<'a>(value: Option<String>, allowed: &[&'a str]) -> Option<&'a str> {
    let v = value?;
    allowed.iter().copied().find(|a| *a == v)
}

async fn count(q: PgQuery) -> i64 {
    q.execute().await.ok().and_then(|r| r.count).unwrap_or(0)
}

/// Keyset page on a timestamp column: `limit + 1` rows → `next_cursor`.
async fn page(query: PgQuery, q: &Q, ts_col: &str, what: &str) -> ApiResult<Json<Value>> {
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let mut query = query.order(ts_col, false).limit(limit + 1);
    if let Some(c) = qp(q, "cursor").filter(|s| parse_iso(s).is_some()) {
        query = query.lt(ts_col, c);
    }
    let data = query.execute().await.map_err(|e| query_error(what, e))?.data;
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let next = if has_more { items.last().and_then(|r| r.get(ts_col).cloned()) } else { None };
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

async fn summary(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let now = Utc::now();
    let week = iso(now - Duration::days(7));
    let month = iso(now - Duration::days(30));
    let stuck_webhook = iso(now - Duration::minutes(WEBHOOK_STUCK_MINUTES));
    let stale_invoice = iso(now - Duration::minutes(INVOICE_STALE_MINUTES));
    let sb = &st.supabase;
    let wh = |status: &str| {
        sb.from("stripe_webhook_events").select_count("stripe_event_id", true).eq("processing_status", status).gte("received_at", &week)
    };
    let (received, processing, processed, failed, stuck, failed_all, invoices_stuck, invoices_sent) = tokio::join!(
        count(wh("received")),
        count(wh("processing")),
        count(wh("processed")),
        count(wh("failed")),
        count(sb.from("stripe_webhook_events").select_count("stripe_event_id", true).eq("processing_status", "processing").lt("received_at", &stuck_webhook)),
        count(sb.from("stripe_webhook_events").select_count("stripe_event_id", true).eq("processing_status", "failed")),
        count(sb.from("billing_invoice_email_dispatches").select_count("stripe_invoice_id", true).eq("status", "sending").lt("claimed_at", &stale_invoice)),
        count(sb.from("billing_invoice_email_dispatches").select_count("stripe_invoice_id", true).eq("status", "sent").gte("sent_at", &month)),
    );

    // Refund / dispute totals and fulfilled credits over 30 days (small tables; sum client-side).
    let (fin, ful) = tokio::join!(
        sb.from("stripe_financial_events").select("category, amount_cents, currency").gte("created_at", &month).limit(5000).execute(),
        sb.from("stripe_credit_fulfillments").select("credits").gte("created_at", &month).limit(10000).execute(),
    );
    let mut financial = json!({});
    for cat in FINANCIAL_CATEGORIES {
        financial[cat] = json!({ "count": 0, "amount_cents": 0 });
    }
    if let Ok(r) = fin {
        for row in rows(&r.data) {
            let cat = row.get("category").and_then(|v| v.as_str()).unwrap_or("other").to_string();
            let entry = financial.as_object_mut().unwrap().entry(cat).or_insert(json!({ "count": 0, "amount_cents": 0 }));
            entry["count"] = json!(entry["count"].as_i64().unwrap_or(0) + 1);
            entry["amount_cents"] = json!(entry["amount_cents"].as_i64().unwrap_or(0) + row.get("amount_cents").and_then(|v| v.as_i64()).unwrap_or(0));
        }
    }
    let (ful_count, ful_credits) = match ful {
        Ok(r) => {
            let rs = rows(&r.data);
            (rs.len() as i64, rs.iter().filter_map(|x| x.get("credits").and_then(|v| v.as_i64())).sum::<i64>())
        }
        Err(_) => (0, 0),
    };

    Ok(Json(json!({
        "webhooks_7d": { "received": received, "processing": processing, "processed": processed, "failed": failed },
        "webhooks_failed_total": failed_all,
        "webhooks_stuck": stuck,
        "webhook_stuck_minutes": WEBHOOK_STUCK_MINUTES,
        "financial_30d": financial,
        "fulfillments_30d": { "count": ful_count, "credits": ful_credits },
        "invoice_emails": { "stuck": invoices_stuck, "sent_30d": invoices_sent, "stale_minutes": INVOICE_STALE_MINUTES },
        "stripe_dashboard_base": stripe_dashboard_base(&st),
    })))
}

/// `?status=failed|processing|processed|received&type=invoice.&stuck=1`
async fn webhooks(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let mut query = st
        .supabase
        .from("stripe_webhook_events")
        .select("stripe_event_id, event_type, received_at, processing_status, error_message, http_status");
    if let Some(s) = allowed(qp(&q, "status"), &WEBHOOK_STATUSES) {
        query = query.eq("processing_status", s);
    }
    if qp(&q, "stuck").as_deref() == Some("1") {
        query = query
            .eq("processing_status", "processing")
            .lt("received_at", iso(Utc::now() - Duration::minutes(WEBHOOK_STUCK_MINUTES)));
    }
    if let Some(t) = qp(&q, "type") {
        query = query.ilike("event_type", &format!("{}%", ilike_term(&t)));
    }
    page(query, &q, "received_at", "Webhooks").await
}

/// `?category=refund|dispute`
async fn financial_events(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let mut query = st
        .supabase
        .from("stripe_financial_events")
        .select("id, created_at, stripe_event_id, category, amount_cents, currency, charge_id, metadata");
    if let Some(c) = allowed(qp(&q, "category"), &FINANCIAL_CATEGORIES) {
        query = query.eq("category", c);
    }
    page(query, &q, "created_at", "Financial events").await
}

async fn fulfillments(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let query = st
        .supabase
        .from("stripe_credit_fulfillments")
        .select(&format!("payment_intent_id, user_id, credits, created_at, {USER_EMBED}"));
    page(query, &q, "created_at", "Fulfillments").await
}

/// `?status=sending|sent&stuck=1`
async fn invoice_emails(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let mut query = st
        .supabase
        .from("billing_invoice_email_dispatches")
        .select("stripe_invoice_id, recipient_email, status, claimed_at, sent_at");
    if let Some(s) = allowed(qp(&q, "status"), &["sending", "sent"]) {
        query = query.eq("status", s);
    }
    if qp(&q, "stuck").as_deref() == Some("1") {
        query = query
            .eq("status", "sending")
            .lt("claimed_at", iso(Utc::now() - Duration::minutes(INVOICE_STALE_MINUTES)));
    }
    page(query, &q, "claimed_at", "Invoice e-mails").await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_only_passes_known_values() {
        assert_eq!(allowed(Some("failed".into()), &WEBHOOK_STATUSES), Some("failed"));
        assert_eq!(allowed(Some("failed,processed".into()), &WEBHOOK_STATUSES), None);
        assert_eq!(allowed(Some("refund)".into()), &FINANCIAL_CATEGORIES), None);
        assert_eq!(allowed(None, &FINANCIAL_CATEGORIES), None);
    }
}
