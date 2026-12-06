//! `admin/search` — header search: paste an e-mail, UUID, Stripe id or a name and jump to the
//! right detail page. Each hit carries `to`, the admin route to open.
//!
//! Stripe ids (`cus_`, `sub_`, `pi_`, `in_`, `evt_`) resolve only for roles with the billing
//! scope; everyone with support scope gets people, job listings and company ads.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::api::users::search_people;
use crate::auth::{authorize, Access, Scope};
use crate::error::ApiResult;
use crate::state::AppState;
use crate::supabase::rows;
use crate::util::{ilike_term, is_uuid, qp, Q};

const ACCESS: Access = Access::admin(&[Scope::Support]);
const PER_KIND: i64 = 5;
const MAX_TERM: usize = 200;

pub fn router() -> Router<AppState> {
    Router::new().route("/admin/search", get(search))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StripeKind {
    Customer,
    Subscription,
    PaymentIntent,
    Invoice,
    Event,
}

/// Recognises Stripe object ids by prefix (`cus_…`, `sub_…`, `pi_…`, `in_…`, `evt_…`).
pub(crate) fn stripe_kind(term: &str) -> Option<StripeKind> {
    let valid_tail = |p: &str| {
        term.strip_prefix(p)
            .is_some_and(|t| t.len() >= 8 && t.chars().all(|c| c.is_ascii_alphanumeric()))
    };
    if valid_tail("cus_") {
        Some(StripeKind::Customer)
    } else if valid_tail("sub_") {
        Some(StripeKind::Subscription)
    } else if valid_tail("pi_") {
        Some(StripeKind::PaymentIntent)
    } else if valid_tail("in_") {
        Some(StripeKind::Invoice)
    } else if valid_tail("evt_") {
        Some(StripeKind::Event)
    } else {
        None
    }
}

fn hit(kind: &str, id: &str, title: impl Into<Value>, subtitle: impl Into<Value>, to: String) -> Value {
    json!({ "kind": kind, "id": id, "title": title.into(), "subtitle": subtitle.into(), "to": to })
}

fn user_hit(user_id: &str, via: &str) -> Value {
    hit("user", user_id, "Účet", format!("Cez {via}"), format!("/support/users/{user_id}"))
}

async fn stripe_hits(st: &AppState, term: &str, kind: StripeKind) -> Vec<Value> {
    let sb = &st.supabase;
    let user_from = |data: &Value, col: &str, via: &str| -> Vec<Value> {
        rows(data)
            .iter()
            .filter_map(|r| r.get(col).and_then(|v| v.as_str()).map(|u| user_hit(u, via)))
            .collect()
    };
    match kind {
        StripeKind::Customer | StripeKind::Subscription => {
            let col = if kind == StripeKind::Customer { "stripe_customer_id" } else { "stripe_subscription_id" };
            let data = sb.from("user_subscriptions").select("user_id").eq(col, term).limit(PER_KIND).execute().await;
            data.map(|r| user_from(&r.data, "user_id", "predplatné v Stripe")).unwrap_or_default()
        }
        StripeKind::PaymentIntent => {
            let (f, l) = tokio::join!(
                sb.from("stripe_credit_fulfillments").select("user_id").eq("payment_intent_id", term).limit(1).execute(),
                sb.from("credit_lots").select("user_id").eq("payment_intent_id", term).limit(1).execute(),
            );
            let mut out = f.map(|r| user_from(&r.data, "user_id", "platbu (fulfillment)")).unwrap_or_default();
            if out.is_empty() {
                out = l.map(|r| user_from(&r.data, "user_id", "platbu (kreditný lot)")).unwrap_or_default();
            }
            out
        }
        StripeKind::Invoice => {
            let mut out = sb
                .from("credit_lots")
                .select("user_id")
                .eq("stripe_invoice_id", term)
                .limit(1)
                .execute()
                .await
                .map(|r| user_from(&r.data, "user_id", "faktúru"))
                .unwrap_or_default();
            out.push(hit("invoice", term, "Faktúra", "E-maily faktúr v Platbách", "/payments?tab=invoices".into()));
            out
        }
        StripeKind::Event => sb
            .from("stripe_webhook_events")
            .select("stripe_event_id, event_type, processing_status")
            .eq("stripe_event_id", term)
            .limit(1)
            .execute()
            .await
            .map(|r| {
                rows(&r.data)
                    .iter()
                    .map(|e| {
                        let ty = e.get("event_type").and_then(|v| v.as_str()).unwrap_or("");
                        let status = e.get("processing_status").and_then(|v| v.as_str()).unwrap_or("");
                        hit("webhook", term, format!("Webhook {ty}"), status.to_string(), "/payments?tab=webhooks".into())
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

async fn listing_hits(st: &AppState, term: &str) -> Vec<Value> {
    let sb = &st.supabase;
    let (jobs, ads) = if is_uuid(term) {
        tokio::join!(
            sb.from("job_offers").select("id, title, employer_name, is_active").eq("id", term).limit(1).execute(),
            sb.from("company_ads").select("id, title, status").eq("id", term).limit(1).execute(),
        )
    } else {
        let t = ilike_term(term);
        tokio::join!(
            sb.from("job_offers")
                .select("id, title, employer_name, is_active")
                .eq("is_deleted", false)
                .ilike("title", &format!("%{t}%"))
                .order("created_at", false)
                .limit(PER_KIND)
                .execute(),
            sb.from("company_ads")
                .select("id, title, status")
                .ilike("title", &format!("%{t}%"))
                .order("created_at", false)
                .limit(PER_KIND)
                .execute(),
        )
    };
    let mut out: Vec<Value> = vec![];
    for j in jobs.map(|r| rows(&r.data)).unwrap_or_default() {
        let id = j.get("id").and_then(|v| v.as_str()).unwrap_or_default();
        let active = j.get("is_active").and_then(|v| v.as_bool()).unwrap_or(false);
        let employer = j.get("employer_name").and_then(|v| v.as_str()).unwrap_or("");
        let sub = format!("Inzerát · {}{}", employer, if active { "" } else { " · neaktívny" });
        out.push(hit("job", id, j.get("title").cloned().unwrap_or(Value::Null), sub, format!("/support/jobs/{id}")));
    }
    for a in ads.map(|r| rows(&r.data)).unwrap_or_default() {
        let id = a.get("id").and_then(|v| v.as_str()).unwrap_or_default();
        let status = a.get("status").and_then(|v| v.as_str()).unwrap_or("");
        out.push(hit(
            "company_ad",
            id,
            a.get("title").cloned().unwrap_or(Value::Null),
            format!("Firemná reklama · {status}"),
            format!("/support/company-ads/{id}"),
        ));
    }
    out
}

/// `?q=` — returns `{ items: [{ kind, id, title, subtitle, to }] }`.
async fn search(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle(&format!("admin-search:{}", admin.id), 120)?;
    let term: String = qp(&q, "q").unwrap_or_default().trim().chars().take(MAX_TERM).collect();
    if term.chars().count() < 2 {
        return Ok(Json(json!({ "items": [] })));
    }
    if let Some(kind) = stripe_kind(&term) {
        let items = if admin.role.scopes().contains(&Scope::Billing) {
            stripe_hits(&st, &term, kind).await
        } else {
            vec![]
        };
        return Ok(Json(json!({ "items": items, "stripe_restricted": !admin.role.scopes().contains(&Scope::Billing) })));
    }
    let (people, listings) = tokio::join!(search_people(&st, &term, PER_KIND as usize), listing_hits(&st, &term));
    let mut items: Vec<Value> = people
        .into_iter()
        .map(|p| {
            let id = p.get("id").and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let name = p
                .get("company_name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| p.get("display_name").and_then(|v| v.as_str()))
                .unwrap_or("Bez mena")
                .to_string();
            let email = p.get("email").and_then(|v| v.as_str()).unwrap_or("");
            let role = p.get("app_role").and_then(|v| v.as_str()).unwrap_or("");
            hit("user", &id, name, format!("{email} · {role}").trim_matches([' ', '·']).to_string(), format!("/support/users/{id}"))
        })
        .collect();
    items.extend(listings);
    Ok(Json(json!({ "items": items })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stripe_kind_by_prefix() {
        assert_eq!(stripe_kind("cus_Qx12ab34CD"), Some(StripeKind::Customer));
        assert_eq!(stripe_kind("sub_1PabcdefGH"), Some(StripeKind::Subscription));
        assert_eq!(stripe_kind("pi_3PabcdefGHij"), Some(StripeKind::PaymentIntent));
        assert_eq!(stripe_kind("in_1PabcdefGH"), Some(StripeKind::Invoice));
        assert_eq!(stripe_kind("evt_1PabcdefGH"), Some(StripeKind::Event));
        assert_eq!(stripe_kind("cus_short"), None);
        assert_eq!(stripe_kind("in_progress job"), None);
        assert_eq!(stripe_kind("Jana Nováková"), None);
    }
}
