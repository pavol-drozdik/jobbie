//! `admin/job-listings` — published job offers for social sharing: list, CSV/JSON export, and
//! marking which ones were already posted to Facebook (`job_offer_facebook_posts`).
//!
//! "Published" mirrors the `job_offers_public` view: active, not deleted, not a draft, and the
//! employer account is not closed.

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::api::audit::csv_escape;
use crate::audit::{self, now_iso};
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{fetch_all, rows, PgError, Query as PgQuery};
use crate::util::{body_obj, clamp_num, ilike_term, is_uuid, parse_iso, qp, str_or_empty, Q};

const ACCESS: Access = Access::admin(&[Scope::Support]);
const FB_TABLE: &str = "job_offer_facebook_posts";
const EXPORT_MAX_ROWS: i64 = 10_000;
const MARK_MAX_IDS: usize = 500;
const EXCERPT_CHARS: usize = 280;
const MIGRATION_HINT: &str = "Tabuľka job_offer_facebook_posts neexistuje. Spustite migráciu supabase/migrations/20261205150000_job_offer_facebook_posts.sql.";

const SELECT: &str = "id, title, description, employer_name, city, location, category, job_type, contract_type, \
    employment_types, work_mode, salary, salary_min, salary_max, salary_type, salary_negotiable, is_urgent, \
    is_featured, is_foreign, application_deadline, expires_at, created_at, published_at, \
    company:profiles!company_id!inner(company_name, is_deleted), \
    fb:job_offer_facebook_posts(posted_at, posted_by, post_url)";

/// Columns of the CSV export, in order (also the keys of each JSON export row).
const EXPORT_COLUMNS: [&str; 24] = [
    "id",
    "title",
    "employer_name",
    "city",
    "location",
    "category",
    "job_type",
    "contract_type",
    "employment_types",
    "work_mode",
    "salary",
    "salary_min",
    "salary_max",
    "salary_type",
    "salary_negotiable",
    "is_urgent",
    "is_featured",
    "application_deadline",
    "created_at",
    "public_url",
    "description_excerpt",
    "facebook_posted",
    "facebook_posted_at",
    "facebook_post_url",
];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/job-listings", get(list))
        .route("/admin/job-listings/export", get(export))
        .route("/admin/job-listings/facebook", post(mark_facebook))
}

/// `facebook` query param: `posted` | `not_posted` | anything else = all.
fn facebook_filter(q: &Q) -> Option<bool> {
    match qp(q, "facebook").as_deref() {
        Some("posted") => Some(true),
        Some("not_posted") => Some(false),
        _ => None,
    }
}

fn base_query(st: &AppState, q: &Q) -> PgQuery {
    let mut query = st
        .supabase
        .from("job_offers")
        .select(SELECT)
        .eq("is_active", true)
        .eq("is_deleted", false)
        .not("is_draft", "is", "true")
        .eq("company.is_deleted", false);
    match facebook_filter(q) {
        Some(true) => query = query.not("fb", "is", "null"),
        Some(false) => query = query.is("fb", "null"),
        None => {}
    }
    if let Some(from) = qp(q, "from").filter(|s| parse_iso(s).is_some()) {
        query = query.gte("created_at", from);
    }
    if let Some(to) = qp(q, "to").filter(|s| parse_iso(s).is_some()) {
        query = query.lte("created_at", to);
    }
    if let Some(city) = qp(q, "city") {
        query = query.ilike("city", &format!("%{}%", ilike_term(&city)));
    }
    if let Some(search) = qp(q, "q") {
        let t = ilike_term(&search);
        query = query.or(&format!("title.ilike.%{t}%,employer_name.ilike.%{t}%"));
    }
    query
}

fn query_error(e: PgError) -> ApiError {
    tracing::warn!("job listings query failed: {}", e.message);
    let lower = e.message.to_lowercase();
    if lower.contains(FB_TABLE) && (lower.contains("does not exist") || lower.contains("schema cache") || lower.contains("could not find")) {
        return ApiError::server(MIGRATION_HINT);
    }
    ApiError::server(format!("Job listings: {}", e.message))
}

/// The embedded one-to-one `fb` relation comes back as an object or null (older PostgREST: array).
fn fb_row(row: &Value) -> Option<&Value> {
    match row.get("fb") {
        Some(Value::Object(_)) => row.get("fb"),
        Some(Value::Array(a)) => a.first(),
        _ => None,
    }
}

/// Plain-text excerpt of the (possibly HTML) job description.
pub(crate) fn excerpt(html: &str, max_chars: usize) -> String {
    let mut text = String::with_capacity(html.len().min(max_chars * 2));
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => {
                in_tag = true;
                text.push(' ');
            }
            '>' if in_tag => in_tag = false,
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    let decoded = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    let collapsed = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let cut: String = collapsed.chars().take(max_chars).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > max_chars / 2 => cut[..i].to_string(),
        _ => cut,
    };
    format!("{}…", cut.trim_end())
}

/// Flatten a DB row into the admin/export shape.
fn to_item(st: &AppState, row: &Value) -> Value {
    let id = str_or_empty(row, "id");
    let fb = fb_row(row);
    let employer = row
        .get("employer_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| Value::String(s.to_string()))
        .or_else(|| row.pointer("/company/company_name").filter(|v| !v.is_null()).cloned())
        .unwrap_or(Value::Null);
    let mut m = Map::new();
    for key in [
        "title",
        "city",
        "location",
        "category",
        "job_type",
        "contract_type",
        "employment_types",
        "work_mode",
        "salary",
        "salary_min",
        "salary_max",
        "salary_type",
        "salary_negotiable",
        "is_urgent",
        "is_featured",
        "is_foreign",
        "application_deadline",
        "expires_at",
        "created_at",
        "published_at",
    ] {
        m.insert(key.into(), row.get(key).cloned().unwrap_or(Value::Null));
    }
    m.insert("id".into(), Value::String(id.clone()));
    m.insert("employer_name".into(), employer);
    m.insert("public_url".into(), Value::String(format!("{}/ponuka/{}", st.config.pwa_public_url(), id)));
    m.insert(
        "description_excerpt".into(),
        Value::String(excerpt(row.get("description").and_then(|v| v.as_str()).unwrap_or(""), EXCERPT_CHARS)),
    );
    m.insert("facebook_posted".into(), Value::Bool(fb.is_some()));
    m.insert("facebook_posted_at".into(), fb.and_then(|f| f.get("posted_at")).cloned().unwrap_or(Value::Null));
    m.insert("facebook_posted_by".into(), fb.and_then(|f| f.get("posted_by")).cloned().unwrap_or(Value::Null));
    m.insert("facebook_post_url".into(), fb.and_then(|f| f.get("post_url")).cloned().unwrap_or(Value::Null));
    Value::Object(m)
}

/// CSV cell: quoted, plus a leading `'` for values a spreadsheet would run as a formula
/// (titles and employer names are employer-supplied).
pub(crate) fn csv_cell(v: &Value) -> String {
    if let Value::String(s) = v {
        if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
            return csv_escape(&Value::String(format!("'{s}")));
        }
    }
    csv_escape(v)
}

async fn list(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let mut query = base_query(&st, &q).order("created_at", false).limit(limit + 1);
    if let Some(c) = qp(&q, "cursor").filter(|s| parse_iso(s).is_some()) {
        query = query.lt("created_at", c);
    }
    let data = query.execute().await.map_err(query_error)?.data;
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.iter().take(limit as usize).map(|r| to_item(&st, r)).collect();
    let next = if has_more {
        items.last().and_then(|r| r.get("created_at").cloned())
    } else {
        None
    };
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

async fn export(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<impl IntoResponse> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle(&format!("job-listings-export:{}", admin.id), 10)?;
    // Paged: one PostgREST response is capped at max_rows (1000).
    let data = fetch_all(|| base_query(&st, &q).order("created_at", false).order("id", false), EXPORT_MAX_ROWS)
        .await
        .map_err(query_error)?;
    let items: Vec<Value> = data.iter().map(|r| to_item(&st, r)).collect();
    let stamp = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let filter_label = match facebook_filter(&q) {
        Some(true) => "na-facebooku",
        Some(false) => "nezverejnene-na-facebooku",
        None => "vsetky",
    };
    let json_format = q.get("format").map(|s| s.as_str()) == Some("json");
    audit::record_detached(
        &st,
        &admin.id,
        "job_listings.exported",
        "job_offer",
        "export",
        json!({ "format": if json_format { "json" } else { "csv" }, "facebook": filter_label, "rows": items.len() }),
    );
    let (body, content_type, filename) = if json_format {
        let slim: Vec<Value> = items
            .iter()
            .map(|it| Value::Object(EXPORT_COLUMNS.iter().map(|c| (c.to_string(), it.get(*c).cloned().unwrap_or(Value::Null))).collect()))
            .collect();
        (
            serde_json::to_string_pretty(&slim).unwrap_or_else(|_| "[]".into()),
            "application/json; charset=utf-8",
            format!("jobbie-ponuky-{filter_label}-{stamp}.json"),
        )
    } else {
        let mut out = String::from("\u{feff}"); // BOM: Excel opens Slovak diacritics correctly
        out.push_str(&EXPORT_COLUMNS.join(","));
        for it in &items {
            out.push('\n');
            out.push_str(&EXPORT_COLUMNS.iter().map(|c| csv_cell(it.get(*c).unwrap_or(&Value::Null))).collect::<Vec<_>>().join(","));
        }
        (out, "text/csv; charset=utf-8", format!("jobbie-ponuky-{filter_label}-{stamp}.csv"))
    };
    Ok((
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{filename}\"")),
        ],
        body,
    ))
}

/// Body: `{ ids: uuid[], posted: bool, post_url?: string }`.
async fn mark_facebook(State(st): State<AppState>, h: HeaderMap, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle(&format!("job-listings-facebook:{}", admin.id), 60)?;
    let m = body_obj(body);
    let mut errors = Vec::new();
    let ids: Vec<String> = match m.get("ids") {
        Some(Value::Array(a)) => {
            let mut seen = std::collections::BTreeSet::new();
            for v in a {
                match v.as_str() {
                    Some(s) if is_uuid(s) => {
                        seen.insert(s.to_lowercase());
                    }
                    _ => {
                        errors.push("each value in ids must be a UUID".to_string());
                        break;
                    }
                }
            }
            seen.into_iter().collect()
        }
        _ => {
            errors.push("ids must be an array".to_string());
            Vec::new()
        }
    };
    if errors.is_empty() && ids.is_empty() {
        errors.push("ids should not be empty".into());
    }
    if ids.len() > MARK_MAX_IDS {
        errors.push(format!("ids must contain no more than {MARK_MAX_IDS} elements"));
    }
    let posted = match m.get("posted") {
        Some(Value::Bool(b)) => *b,
        _ => {
            errors.push("posted must be a boolean value".into());
            false
        }
    };
    let post_url = match m.get("post_url") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) if s.trim().len() <= 500 && s.trim().to_lowercase().starts_with("https://") => Some(s.trim().to_string()),
        _ => {
            errors.push("post_url must be an https URL (max 500 characters)".into());
            None
        }
    };
    if !errors.is_empty() {
        return Err(ApiError::validation(errors));
    }

    if posted {
        let now = now_iso();
        let payload: Vec<Value> = ids
            .iter()
            .map(|id| {
                let mut row = json!({ "job_offer_id": id, "posted_at": now, "posted_by": admin.id, "updated_at": now });
                if let Some(u) = &post_url {
                    row["post_url"] = Value::String(u.clone());
                }
                row
            })
            .collect();
        st.supabase
            .from(FB_TABLE)
            .upsert(Value::Array(payload), Some("job_offer_id"), false)
            .execute()
            .await
            .map_err(|e| {
                if e.code == "23503" {
                    return ApiError::bad_request("Niektorá z ponúk neexistuje.");
                }
                query_error(e)
            })?;
    } else {
        st.supabase.from(FB_TABLE).delete().in_("job_offer_id", &ids).execute().await.map_err(query_error)?;
    }

    let event = if posted { "job_listings.facebook_marked" } else { "job_listings.facebook_unmarked" };
    for id in &ids {
        audit::record_detached(&st, &admin.id, event, "job_offer", id, json!({ "post_url": post_url }));
    }
    Ok(Json(json!({ "updated": ids.len(), "posted": posted })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpt_strips_html_and_truncates() {
        assert_eq!(excerpt("<p>Hľadáme <strong>kuchára</strong>&nbsp;&amp; čašníka</p>", 100), "Hľadáme kuchára & čašníka");
        let long = "slovo ".repeat(100);
        let e = excerpt(&long, 40);
        assert!(e.ends_with('…'));
        assert!(e.chars().count() <= 41);
        assert!(!e.contains("  "));
        assert_eq!(excerpt("", 10), "");
    }

    #[test]
    fn csv_cell_neutralises_formulas() {
        assert_eq!(csv_cell(&json!("=HYPERLINK(\"x\")")), "\"'=HYPERLINK(\"\"x\"\")\"");
        assert_eq!(csv_cell(&json!("-5 %")), "\"'-5 %\"");
        assert_eq!(csv_cell(&json!("Kuchár")), "\"Kuchár\"");
        assert_eq!(csv_cell(&json!(1200)), "\"1200\"");
        assert_eq!(csv_cell(&Value::Null), "\"\"");
    }

    #[test]
    fn facebook_filter_values() {
        let mk = |v: &str| Q::from([("facebook".to_string(), v.to_string())]);
        assert_eq!(facebook_filter(&mk("posted")), Some(true));
        assert_eq!(facebook_filter(&mk("not_posted")), Some(false));
        assert_eq!(facebook_filter(&mk("all")), None);
        assert_eq!(facebook_filter(&Q::new()), None);
    }

    #[test]
    fn fb_row_accepts_object_or_array() {
        assert!(fb_row(&json!({ "fb": { "posted_at": "x" } })).is_some());
        assert!(fb_row(&json!({ "fb": [{ "posted_at": "x" }] })).is_some());
        assert!(fb_row(&json!({ "fb": [] })).is_none());
        assert!(fb_row(&json!({ "fb": null })).is_none());
    }
}
