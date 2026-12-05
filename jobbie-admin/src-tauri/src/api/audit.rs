//! `admin/audit` — audit log list / export / chain verification.

use std::collections::{HashMap, HashSet};

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::auth::{authorize, Access};
use crate::error::ApiResult;
use crate::state::AppState;
use crate::supabase::{rows, Query as PgQuery, Row};
use crate::util::{clamp_num, js_string, qp, str_or_empty, str_or_null, Q};

const ACCESS: Access = Access::admin(&[]).recent();

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/audit/event-types", get(event_types))
        .route("/admin/audit/events", get(events))
        .route("/admin/audit/export", get(export))
        .route("/admin/audit/verify-chain", post(verify_chain))
}

pub fn short_uuid(id: &str) -> String {
    if id.chars().count() > 8 {
        format!("{}…", id.chars().take(8).collect::<String>())
    } else {
        id.to_string()
    }
}

pub fn csv_escape(v: &Value) -> String {
    let s = match v {
        Value::Null => return "\"\"".into(),
        Value::Object(_) | Value::Array(_) => v.to_string(),
        other => js_string(other),
    };
    format!("\"{}\"", s.replace('"', "\"\""))
}

pub(crate) struct Filter<'a> {
    pub q: &'a Q,
    pub limit: i64,
    pub ascending: bool,
    pub cursor: bool,
}

pub(crate) fn build_query(state: &AppState, f: Filter<'_>) -> PgQuery {
    let mut q = state
        .supabase
        .from("audit_events")
        .select("*")
        .order("occurred_at", f.ascending)
        .limit(f.limit + 1);
    if let Some(u) = qp(f.q, "user_id") {
        q = q.eq("actor_user_id", u);
    }
    if let Some(et) = qp(f.q, "event_type") {
        if et.ends_with('.') || et.ends_with('%') {
            let prefix = et.strip_suffix('%').unwrap_or(&et);
            q = q.like("event_type", &format!("{prefix}%"));
        } else {
            q = q.eq("event_type", et);
        }
    }
    if let Some(s) = qp(f.q, "subject_id") {
        q = q.eq("subject_id", s);
    }
    if let Some(from) = qp(f.q, "from") {
        q = q.gte("occurred_at", from);
    }
    if let Some(to) = qp(f.q, "to") {
        q = q.lte("occurred_at", to);
    }
    if f.cursor {
        if let Some(c) = qp(f.q, "cursor") {
            q = q.lt("occurred_at", c);
        }
    }
    q
}

/// `profiles` id → company_name | display_name | short id.
pub async fn fetch_actor_labels(state: &AppState, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let unique: Vec<String> = ids
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if unique.is_empty() {
        return map;
    }
    let data = state
        .supabase
        .from("profiles")
        .select("id, display_name, company_name")
        .in_("id", &unique)
        .execute()
        .await
        .map(|r| r.data)
        .unwrap_or(Value::Null);
    for p in rows(&data) {
        let id = p.str_("id").unwrap_or_default();
        let label = p
            .str_("company_name")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| p.str_("display_name").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| format!("{}…", id.chars().take(8).collect::<String>()));
        map.insert(id, label);
    }
    map
}

pub(crate) fn to_dto(row: &Value, labels: &HashMap<String, String>) -> Value {
    let actor = match row.get("actor_user_id") {
        Some(v) if !v.is_null() && js_string(v) != "" => Some(js_string(v)),
        _ => None,
    };
    let payload = match row.get("payload") {
        Some(Value::Object(m)) => Value::Object(m.clone()),
        _ => Value::Object(Map::new()),
    };
    json!({
        "id": str_or_empty(row, "id"),
        "occurred_at": str_or_empty(row, "occurred_at"),
        "event_type": str_or_empty(row, "event_type"),
        "actor_user_id": actor,
        "actor_label": actor.as_ref().map(|a| labels.get(a).cloned().unwrap_or_else(|| short_uuid(a))),
        "actor_ip": str_or_null(row, "actor_ip"),
        "actor_user_agent": str_or_null(row, "actor_user_agent"),
        "session_id": str_or_null(row, "session_id"),
        "device_id": str_or_null(row, "device_id"),
        "subject_type": str_or_null(row, "subject_type"),
        "subject_id": str_or_null(row, "subject_id"),
        "payload": payload,
        "row_hash": str_or_empty(row, "row_hash"),
    })
}

pub(crate) fn actor_ids(list: &[Value]) -> Vec<String> {
    list.iter()
        .filter_map(|r| r.get("actor_user_id").filter(|v| !v.is_null()).map(js_string))
        .filter(|s| !s.is_empty())
        .collect()
}

async fn event_types(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&state, &headers, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 100) as usize;
    let res = state
        .supabase
        .from("audit_events")
        .select("event_type")
        .order("occurred_at", false)
        .limit(5000)
        .execute()
        .await;
    let Ok(res) = res else {
        return Ok(Json(json!({ "items": [] })));
    };
    let mut seen = HashSet::new();
    let mut items = vec![];
    for row in rows(&res.data) {
        let t = str_or_empty(&row, "event_type").trim().to_string();
        if t.is_empty() || !seen.insert(t.clone()) {
            continue;
        }
        items.push(t);
        if items.len() >= limit {
            break;
        }
    }
    Ok(Json(json!({ "items": items })))
}

async fn events(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&state, &headers, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let res = build_query(&state, Filter { q: &q, limit, ascending: false, cursor: true })
        .execute()
        .await;
    let Ok(res) = res else {
        return Ok(Json(json!({ "items": [], "next_cursor": null })));
    };
    let all = rows(&res.data);
    let has_more = all.len() as i64 > limit;
    let slice: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let labels = fetch_actor_labels(&state, &actor_ids(&slice)).await;
    let items: Vec<Value> = slice.iter().map(|r| to_dto(r, &labels)).collect();
    let next = if has_more {
        slice.last().map(|r| str_or_empty(r, "occurred_at"))
    } else {
        None
    };
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

async fn export(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<Q>) -> ApiResult<impl IntoResponse> {
    authorize(&state, &headers, ACCESS).await?;
    let data = build_query(&state, Filter { q: &q, limit: 100_000, ascending: true, cursor: false })
        .execute()
        .await
        .map(|r| r.data)
        .unwrap_or(Value::Null);
    let raw = rows(&data);
    let labels = fetch_actor_labels(&state, &actor_ids(&raw)).await;
    let dtos: Vec<Value> = raw.iter().map(|r| to_dto(r, &labels)).collect();
    let stamp = chrono::Utc::now().format("%Y-%m-%d").to_string();
    if q.get("format").map(|s| s.as_str()) == Some("csv") {
        let cols = [
            "id",
            "occurred_at",
            "event_type",
            "actor_user_id",
            "actor_label",
            "actor_ip",
            "actor_user_agent",
            "subject_type",
            "subject_id",
            "session_id",
            "device_id",
            "payload",
            "row_hash",
        ];
        let mut out = String::from(
            "id,occurred_at,event_type,actor_user_id,actor_label,actor_ip,actor_user_agent,subject_type,subject_id,session_id,device_id,payload,row_hash\n",
        );
        let lines: Vec<String> = dtos
            .iter()
            .map(|r| cols.iter().map(|c| csv_escape(&r[*c])).collect::<Vec<_>>().join(","))
            .collect();
        out.push_str(&lines.join("\n"));
        return Ok((
            [
                (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
                (header::CONTENT_DISPOSITION, format!("attachment; filename=\"jobbie-audit-{stamp}.csv\"")),
            ],
            out,
        ));
    }
    let body = dtos.iter().map(|r| r.to_string()).collect::<Vec<_>>().join("\n");
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-ndjson".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"jobbie-audit-{stamp}.jsonl\"")),
        ],
        body,
    ))
}

async fn verify_chain(State(state): State<AppState>, headers: HeaderMap, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    authorize(&state, &headers, ACCESS).await?;
    let m = crate::util::body_obj(body);
    let from = m.get("from").and_then(|v| v.as_str());
    let to = m.get("to").and_then(|v| v.as_str());
    Ok(Json(crate::audit::verify_chain(&state, from, to).await))
}
