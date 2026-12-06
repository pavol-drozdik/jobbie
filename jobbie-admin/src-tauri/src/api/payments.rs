//! `admin/payments` — Stripe pipeline health: webhook processing, credit fulfilments,
//! refunds/disputes, and invoice e-mail delivery. Reads need the billing scope; the two
//! actions (refund, webhook replay) need a super admin with a recent login and are audited.
//!
//! Refund → Stripe `POST /v1/refunds`; the main API's `charge.refunded` webhook then reverses
//! credits and records the financial event, so this module never touches credits directly.
//! Replay → re-fetches the event from Stripe, signs it with `STRIPE_WEBHOOK_SECRET` and POSTs it to
//! `BACKEND_WEBHOOK_URL` (only for `failed` events, which the backend re-claims).
//!
//! Webhook `processing_status`: `received` → `processing` → `processed` | `failed`. A failed
//! event is re-claimed when Stripe retries it; one stuck in `processing` (worker died) is not.
//! Invoice e-mails: a failed send deletes its claim, so only `sending` rows older than the
//! backend's 15-minute takeover window indicate a stuck delivery.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::extract::Path;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Duration, Utc};
use serde_json::{json, Value};

use crate::audit::{self, AuditEvent};
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{rows, PgError, Query as PgQuery};
use crate::util::{body_obj, clamp_num, ilike_term, iso, parse_iso, qp, Q, V};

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
        .route("/admin/payments/invoice-emails/{invoice_id}/release", post(release_invoice_claim))
        .route("/admin/payments/refund", post(refund))
        .route("/admin/payments/webhooks/{event_id}/replay", post(replay_webhook))
}

const ACTION: Access = Access::admin(&[Scope::Billing]).recent().super_admin();

fn stripe_key(st: &AppState) -> ApiResult<String> {
    st.config
        .get("STRIPE_SECRET_KEY")
        .ok_or_else(|| ApiError::unavailable("STRIPE_SECRET_KEY nie je nastavený v .env administrácie."))
}

fn stripe_id_ok(id: &str, prefix: &str) -> bool {
    id.starts_with(prefix) && id.len() <= 80 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `{ payment_intent_id, amount_cents?, reason, idempotency_key }` — omit `amount_cents` for a full refund.
async fn refund(State(st): State<AppState>, h: HeaderMap, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACTION).await?;
    st.throttle("payments.refund", 10)?;
    let m = body_obj(body);
    let mut v = V::new();
    let pi = v.req_str(&m, "payment_intent_id", 4, 80);
    let reason = v.req_str(&m, "reason", 3, 500);
    let key = v.req_str(&m, "idempotency_key", 8, 80);
    let amount = m.get("amount_cents").and_then(|x| x.as_i64());
    if m.get("amount_cents").map_or(false, |x| !x.is_null()) && !amount.map_or(false, |a| a >= 1) {
        v.err("amount_cents must be a positive integer");
    }
    v.finish()?;
    if !stripe_id_ok(&pi, "pi_") {
        return Err(ApiError::bad_request("payment_intent_id musí mať tvar pi_…"));
    }
    if !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(ApiError::bad_request("Neplatný idempotency_key."));
    }
    let secret = stripe_key(&st)?;
    let reason = reason.trim().to_string();

    let audit_id = audit::record(
        &st,
        AuditEvent {
            actor_user_id: Some(&admin.id),
            event_type: "admin.payment.refund_requested",
            subject_type: Some("payment_intent"),
            subject_id: Some(&pi),
            payload: json!({ "amount_cents": amount, "reason": reason }),
        },
    )
    .await;

    let mut form: Vec<(String, String)> = vec![
        ("payment_intent".into(), pi.clone()),
        ("reason".into(), "requested_by_customer".into()),
        ("metadata[admin_reason]".into(), reason.chars().take(400).collect()),
        ("metadata[admin_id]".into(), admin.id.clone()),
    ];
    if let Some(a) = amount {
        form.push(("amount".into(), a.to_string()));
    }
    let res = st
        .supabase
        .http()
        .post("https://api.stripe.com/v1/refunds")
        .bearer_auth(secret)
        .header("Idempotency-Key", format!("admin-refund:{key}"))
        .form(&form)
        .send()
        .await
        .map_err(|e| ApiError::unavailable(format!("Stripe nedostupný: {e}")))?;
    let status = res.status();
    let data: Value = res.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let msg = data.pointer("/error/message").and_then(|x| x.as_str()).unwrap_or("Stripe odmietol refundáciu.");
        tracing::warn!("Stripe refund {pi} failed: {status} {msg}");
        return Err(ApiError::bad_request(format!("Stripe: {msg}")));
    }
    audit::record_detached(
        &st,
        &admin.id,
        "admin.payment.refunded",
        "payment_intent",
        &pi,
        json!({ "refund_id": data.get("id"), "amount_cents": data.get("amount"), "status": data.get("status"), "request_audit_id": audit_id }),
    );
    Ok(Json(json!({
        "refund_id": data.get("id"),
        "status": data.get("status"),
        "amount_cents": data.get("amount"),
        "currency": data.get("currency"),
    })))
}

/// Delete a stale `sending` claim so the backend's next `invoice.*` delivery (Stripe retry or a
/// webhook replay) sends the e-mail again. Refuses fresh claims and already-sent invoices.
async fn release_invoice_claim(State(st): State<AppState>, h: HeaderMap, Path(invoice_id): Path<String>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACTION).await?;
    st.throttle("payments.invoice-release", 20)?;
    if !stripe_id_ok(&invoice_id, "in_") {
        return Err(ApiError::bad_request("Neplatné ID faktúry."));
    }
    let cutoff = iso(Utc::now() - Duration::minutes(INVOICE_STALE_MINUTES));
    let deleted = st
        .supabase
        .from("billing_invoice_email_dispatches")
        .delete()
        .eq("stripe_invoice_id", &invoice_id)
        .eq("status", "sending")
        .lt("claimed_at", &cutoff)
        .select("stripe_invoice_id")
        .execute()
        .await
        .map_err(|e| query_error("Invoice release", e))?;
    if rows(&deleted.data).is_empty() {
        return Err(ApiError::conflict("Claim neexistuje, nie je zaseknutý alebo je e-mail už odoslaný."));
    }
    audit::record_detached(&st, &admin.id, "admin.payment.invoice_claim_released", "invoice", &invoice_id, json!({}));
    Ok(Json(json!({ "released": true })))
}

/// Stripe signature header value for `payload` (`t=…,v1=hex(hmac_sha256(secret, "{t}.{payload}"))`).
pub(crate) fn stripe_signature(secret: &str, timestamp: i64, payload: &str) -> String {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac accepts any key length");
    mac.update(format!("{timestamp}.{payload}").as_bytes());
    format!("t={timestamp},v1={}", hex::encode(mac.finalize().into_bytes()))
}

async fn replay_webhook(State(st): State<AppState>, h: HeaderMap, Path(event_id): Path<String>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACTION).await?;
    st.throttle("payments.webhook-replay", 20)?;
    if !stripe_id_ok(&event_id, "evt_") {
        return Err(ApiError::bad_request("Neplatné ID udalosti."));
    }
    let secret = stripe_key(&st)?;
    let whsec = st
        .config
        .get("STRIPE_WEBHOOK_SECRET")
        .ok_or_else(|| ApiError::unavailable("STRIPE_WEBHOOK_SECRET nie je nastavený v .env administrácie."))?;
    let target = st
        .config
        .get("BACKEND_WEBHOOK_URL")
        .ok_or_else(|| ApiError::unavailable("BACKEND_WEBHOOK_URL nie je nastavený (napr. https://api.jobbie.sk/api/payments/webhook)."))?;
    if !target.starts_with("https://") && !target.starts_with("http://localhost") && !target.starts_with("http://127.0.0.1") {
        return Err(ApiError::bad_request("BACKEND_WEBHOOK_URL musí používať https."));
    }

    let row = st
        .supabase
        .from("stripe_webhook_events")
        .select("stripe_event_id, processing_status")
        .eq("stripe_event_id", &event_id)
        .maybe_single()
        .execute()
        .await
        .map_err(|e| query_error("Webhook", e))?
        .data;
    match row.get("processing_status").and_then(|x| x.as_str()) {
        None => return Err(ApiError::not_found("Udalosť neexistuje.")),
        Some("failed") => {}
        Some(other) => {
            return Err(ApiError::conflict(format!(
                "Opakovať možno len udalosti v stave failed (aktuálne: {other}); backend by ich ignoroval."
            )))
        }
    }

    let http = st.supabase.http();
    let fetched = http
        .get(format!("https://api.stripe.com/v1/events/{event_id}"))
        .bearer_auth(secret)
        .send()
        .await
        .map_err(|e| ApiError::unavailable(format!("Stripe nedostupný: {e}")))?;
    if !fetched.status().is_success() {
        return Err(ApiError::bad_request("Stripe udalosť nenašiel (staršia ako 30 dní?)."));
    }
    let payload = fetched.text().await.map_err(|e| ApiError::unavailable(e.to_string()))?;
    let sig = stripe_signature(&whsec, Utc::now().timestamp(), &payload);
    let resp = http
        .post(&target)
        .header("Content-Type", "application/json")
        .header("Stripe-Signature", sig)
        .body(payload)
        .send()
        .await
        .map_err(|e| ApiError::unavailable(format!("Backend nedostupný: {e}")))?;
    let http_status = resp.status().as_u16();
    audit::record_detached(
        &st,
        &admin.id,
        "admin.payment.webhook_replayed",
        "stripe_event",
        &event_id,
        json!({ "backend_http_status": http_status }),
    );
    if !resp.status().is_success() {
        return Err(ApiError::bad_request(format!("Backend vrátil HTTP {http_status}; pozri stav udalosti.")));
    }
    Ok(Json(json!({ "replayed": true, "backend_http_status": http_status })))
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
pub(crate) fn stripe_dashboard_base(st: &AppState) -> String {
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

    // Counts are exact; sums come from fetched rows, which PostgREST caps at `max_rows` (1000),
    // so `sum_partial` says when a sum covers only part of the rows.
    let fin_count = |cat: &str| sb.from("stripe_financial_events").select_count("id", true).eq("category", cat).gte("created_at", &month);
    let (refund_n, dispute_n, ful_n, fin, ful) = tokio::join!(
        count(fin_count("refund")),
        count(fin_count("dispute")),
        count(sb.from("stripe_credit_fulfillments").select_count("payment_intent_id", true).gte("created_at", &month)),
        sb.from("stripe_financial_events").select("category, amount_cents").gte("created_at", &month).limit(1000).execute(),
        sb.from("stripe_credit_fulfillments").select("credits").gte("created_at", &month).limit(1000).execute(),
    );
    let fin_rows = fin.map(|r| rows(&r.data)).unwrap_or_default();
    let sum_cat = |cat: &str| -> i64 {
        fin_rows
            .iter()
            .filter(|r| r.get("category").and_then(|v| v.as_str()) == Some(cat))
            .filter_map(|r| r.get("amount_cents").and_then(|v| v.as_i64()))
            .sum()
    };
    let financial = json!({
        "refund": { "count": refund_n, "amount_cents": sum_cat("refund") },
        "dispute": { "count": dispute_n, "amount_cents": sum_cat("dispute") },
        "sum_partial": (fin_rows.len() as i64) < refund_n + dispute_n,
    });
    let ful_rows = ful.map(|r| rows(&r.data)).unwrap_or_default();
    let ful_credits: i64 = ful_rows.iter().filter_map(|x| x.get("credits").and_then(|v| v.as_i64())).sum();
    let ful_partial = (ful_rows.len() as i64) < ful_n;

    Ok(Json(json!({
        "webhooks_7d": { "received": received, "processing": processing, "processed": processed, "failed": failed },
        "webhooks_failed_total": failed_all,
        "webhooks_stuck": stuck,
        "webhook_stuck_minutes": WEBHOOK_STUCK_MINUTES,
        "financial_30d": financial,
        "fulfillments_30d": { "count": ful_n, "credits": ful_credits, "sum_partial": ful_partial },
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
    fn stripe_signature_is_deterministic_and_keyed() {
        let a = stripe_signature("whsec_x", 1700000000, "{}");
        assert!(a.starts_with("t=1700000000,v1="));
        assert_eq!(a, stripe_signature("whsec_x", 1700000000, "{}"));
        assert_ne!(a, stripe_signature("whsec_y", 1700000000, "{}"));
    }

    #[test]
    fn stripe_ids_are_validated() {
        assert!(stripe_id_ok("pi_3Abc123", "pi_"));
        assert!(!stripe_id_ok("pi_3Abc/../x", "pi_"));
        assert!(!stripe_id_ok("evt_1", "pi_"));
    }

    #[test]
    fn allowed_only_passes_known_values() {
        assert_eq!(allowed(Some("failed".into()), &WEBHOOK_STATUSES), Some("failed"));
        assert_eq!(allowed(Some("failed,processed".into()), &WEBHOOK_STATUSES), None);
        assert_eq!(allowed(Some("refund)".into()), &FINANCIAL_CATEGORIES), None);
        assert_eq!(allowed(None, &FINANCIAL_CATEGORIES), None);
    }
}
