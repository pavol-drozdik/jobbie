//! `admin/notifications` — in-app broadcast (no email/push/SMS).

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::audit;
use crate::auth::{authorize, Access, Scope};
use crate::error::ApiResult;
use crate::state::AppState;
use crate::supabase::{rows, Query as PgQuery};
use crate::util::{body_obj, query_map, str_or_empty, Q, V};

const ACCESS: Access = Access::admin(&[Scope::Notifications]).recent();
const AUDIENCES: &[&str] = &["all", "company", "individual"];
const BATCH: i64 = 500;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/notifications/broadcast/count", get(count))
        .route("/admin/notifications/broadcast", post(broadcast))
}

fn audience_filter(q: PgQuery, audience: &str) -> PgQuery {
    match audience {
        "company" | "individual" => q.eq("role", audience),
        _ => q,
    }
}

async fn count(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let mut v = V::new();
    let audience = v.opt_enum(&query_map(&q), "audience", AUDIENCES).unwrap_or_else(|| "all".into());
    v.finish()?;
    let res = audience_filter(
        st.supabase.from("profiles").select_count("id", true).eq("is_deleted", false),
        &audience,
    )
    .execute()
    .await?;
    Ok(Json(json!({ "count": res.count.unwrap_or(0), "audience": audience })))
}

async fn broadcast(State(st): State<AppState>, h: HeaderMap, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle("notifications.broadcast", 3)?;
    let m = body_obj(body);
    let mut v = V::new();
    let title = v.req_str(&m, "title", 0, 200);
    let body_text = v.opt_str(&m, "body", 2000);
    let link_path = v.opt_str(&m, "link_path", 500);
    let audience = v.opt_enum(&m, "audience", AUDIENCES).unwrap_or_else(|| "all".into());
    v.finish()?;

    let title = title.trim().to_string();
    let body_text = body_text.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let link_path = link_path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let broadcast_id = format!("bc_{}", chrono::Utc::now().timestamp_millis());
    let mut metadata = json!({ "broadcast_id": broadcast_id, "audience": audience });
    if let Some(l) = &link_path {
        metadata["link_path"] = json!(l);
    }

    let mut offset = 0;
    let mut sent = 0usize;
    loop {
        let res = audience_filter(
            st.supabase.from("profiles").select("id").eq("is_deleted", false),
            &audience,
        )
        .order("id", true)
        .range(offset, offset + BATCH - 1)
        .execute()
        .await?;
        let profiles = rows(&res.data);
        if profiles.is_empty() {
            break;
        }
        let batch: Vec<Value> = profiles
            .iter()
            .map(|p| {
                json!({
                    "user_id": str_or_empty(p, "id"),
                    "type": "admin_broadcast",
                    "title": title,
                    "body": body_text,
                    "metadata": metadata,
                })
            })
            .collect();
        st.supabase.from("user_notifications").insert(Value::Array(batch)).execute().await?;
        sent += profiles.len();
        if (profiles.len() as i64) < BATCH {
            break;
        }
        offset += BATCH;
    }

    audit::record_detached(
        &st,
        &admin.id,
        "notification.admin_broadcast",
        "platform",
        &broadcast_id,
        json!({ "title": title, "body": body_text, "link_path": link_path, "audience": audience, "sent": sent }),
    );
    Ok(Json(json!({ "sent": sent, "broadcast_id": broadcast_id })))
}
