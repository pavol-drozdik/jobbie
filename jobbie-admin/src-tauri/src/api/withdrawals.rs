//! `admin/contract-withdrawals` — EU 14-day withdrawal requests: list, export, status.

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap};
use axum::response::IntoResponse;
use axum::routing::{get, patch};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::api::audit::csv_escape;
use crate::audit::{self, now_iso};
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{rows, Query as PgQuery};
use crate::util::{body_obj, clamp_num, qp, str_or_empty, Q};

const LIST_COLUMNS: &str = "id, status, name, email, product, invoice_number, purchase_date, reason, reason_other, submitted_at, status_updated_at, status_updated_by";
const EXPORT_MAX_ROWS: i64 = 100_000;
const ACCESS: Access = Access::admin(&[Scope::Support]);

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/contract-withdrawals/export", get(export))
        .route("/admin/contract-withdrawals", get(list))
        .route("/admin/contract-withdrawals/{id}", patch(update_status))
}

fn apply_filters(mut q: PgQuery, f: &Q) -> PgQuery {
    if let Some(s) = qp(f, "status") {
        q = q.eq("status", s);
    }
    if let Some(s) = qp(f, "from") {
        q = q.gte("submitted_at", s);
    }
    if let Some(s) = qp(f, "to") {
        q = q.lte("submitted_at", s);
    }
    if let Some(search) = qp(f, "q") {
        let cleaned: String = search.chars().filter(|c| *c != '%' && *c != '_').collect();
        let pattern = format!("%{cleaned}%");
        q = q.or(&format!("email.ilike.{pattern},invoice_number.ilike.{pattern}"));
    }
    q
}

fn list_error(e: crate::supabase::PgError) -> ApiError {
    tracing::warn!("contract_withdrawals list failed: {}", e.message);
    let lower = e.message.to_lowercase();
    if lower.contains("contract_withdrawals") && (lower.contains("does not exist") || lower.contains("schema cache")) {
        return ApiError::server(
            "Tabuľka contract_withdrawals neexistuje. Spustite migráciu supabase/migrations/20260716120000_contract_withdrawals.sql.",
        );
    }
    ApiError::server(format!("Contract withdrawals: {}", e.message))
}

async fn list(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let mut query = apply_filters(
        st.supabase
            .from("contract_withdrawals")
            .select(LIST_COLUMNS)
            .order("submitted_at", false)
            .limit(limit + 1),
        &q,
    );
    if let Some(c) = qp(&q, "cursor") {
        query = query.lt("submitted_at", c);
    }
    let data = query.execute().await.map_err(list_error)?.data;
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let next = if has_more {
        items.last().and_then(|r| r.get("submitted_at").cloned())
    } else {
        None
    };
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

async fn export(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<impl IntoResponse> {
    authorize(&st, &h, ACCESS.recent()).await?;
    let data = apply_filters(
        st.supabase
            .from("contract_withdrawals")
            .select(LIST_COLUMNS)
            .order("submitted_at", true)
            .limit(EXPORT_MAX_ROWS),
        &q,
    )
    .execute()
    .await
    .map_err(list_error)?
    .data;
    let list = rows(&data);
    let stamp = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let (body, content_type, filename) = if q.get("format").map(|s| s.as_str()) == Some("json") {
        (
            serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()),
            "application/json; charset=utf-8",
            format!("jobbie-contract-withdrawals-{stamp}.json"),
        )
    } else {
        let cols = [
            "id",
            "status",
            "name",
            "email",
            "product",
            "invoice_number",
            "purchase_date",
            "reason",
            "reason_other",
            "submitted_at",
            "status_updated_at",
            "status_updated_by",
        ];
        let lines: Vec<String> = list
            .iter()
            .map(|r| cols.iter().map(|c| csv_escape(r.get(*c).unwrap_or(&Value::Null))).collect::<Vec<_>>().join(","))
            .collect();
        (
            format!(
                "id,status,name,email,product,invoice_number,purchase_date,reason,reason_other,submitted_at,status_updated_at,status_updated_by\n{}",
                lines.join("\n")
            ),
            "text/csv; charset=utf-8",
            format!("jobbie-contract-withdrawals-{stamp}.csv"),
        )
    };
    Ok((
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{filename}\"")),
        ],
        body,
    ))
}

async fn update_status(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS.recent()).await?;
    let m = body_obj(body);
    let status = match m.get("status").and_then(|v| v.as_str()) {
        Some(s @ ("pending" | "approved" | "rejected")) => s.to_string(),
        _ => {
            return Err(ApiError::validation(vec![
                "status must be one of the following values: pending, approved, rejected".into(),
            ]))
        }
    };
    let res = st
        .supabase
        .from("contract_withdrawals")
        .update(json!({ "status": status, "status_updated_at": now_iso(), "status_updated_by": admin.id }))
        .eq("id", &id)
        .select(LIST_COLUMNS)
        .maybe_single()
        .execute()
        .await
        .map_err(|e| {
            tracing::warn!("contract_withdrawals update failed ({id}): {}", e.message);
            ApiError::server(format!("Contract withdrawal update: {}", e.message))
        })?;
    if res.data.is_null() {
        return Err(ApiError::not_found("Žiadosť neexistuje."));
    }
    audit::record_detached(&st, &admin.id, "contract.withdrawal.status_updated", "contract_withdrawal", &id, json!({ "status": status }));
    let _ = str_or_empty(&res.data, "id");
    Ok(Json(res.data))
}
