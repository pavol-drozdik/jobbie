//! `admin/analytics` — platform KPIs from Supabase RPCs, plus optional external
//! providers (PostHog, GA4, Search Console, Microsoft Clarity).

use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::util::{iso, parse_iso, qp, Q};

const ACCESS: Access = Access::admin(&[Scope::Analytics]);
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/analytics/summary", get(summary))
        .route("/admin/analytics/external", get(external))
        .route("/admin/analytics/external/test", get(external_test))
}

// ---------- Shared helpers ----------

/// `parseAnalyticsDateRange` — default last 30 days, `to` capped at now, max 366 days.
pub fn parse_range(from: Option<&str>, to: Option<&str>) -> ApiResult<(String, String)> {
    let now = chrono::Utc::now();
    let to = match to.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => parse_iso(s).ok_or_else(|| ApiError::bad_request("Invalid \"to\" date."))?,
        None => now,
    };
    let to = to.min(now);
    let from = match from.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => parse_iso(s).ok_or_else(|| ApiError::bad_request("Invalid \"from\" date."))?,
        None => to - chrono::Duration::days(30),
    };
    if from > to {
        return Err(ApiError::bad_request("\"from\" must be before \"to\"."));
    }
    if to - from > chrono::Duration::days(366) {
        return Err(ApiError::bad_request("Date range must not exceed 366 days."));
    }
    Ok((iso(from), iso(to)))
}

fn google_date(iso: &str) -> String {
    iso.chars().take(10).collect()
}

/// JS `Number(v)` → finite f64.
fn to_f64(v: Option<&Value>) -> Option<f64> {
    let n = match v? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                0.0
            } else {
                t.parse::<f64>().ok()?
            }
        }
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Null => 0.0,
        _ => return None,
    };
    n.is_finite().then_some(n)
}

/// Emit a JSON number the way JS would (integers without `.0`).
fn jn(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

fn num(o: &Value, k: &str) -> Value {
    jn(to_f64(o.get(k)).unwrap_or(0.0))
}

fn num_or_null(o: &Value, k: &str) -> Value {
    match o.get(k) {
        None | Some(Value::Null) => Value::Null,
        v => to_f64(v).map(jn).unwrap_or(Value::Null),
    }
}

fn js_str(o: &Value, k: &str) -> String {
    match o.get(k) {
        None | Some(Value::Null) => String::new(),
        Some(v) => crate::util::js_string(v),
    }
}

fn pick(raw: &Value, num_keys: &[&str], nullable: &[&str]) -> Value {
    if !raw.is_object() {
        return Value::Null;
    }
    let mut m = Map::new();
    for k in num_keys {
        m.insert(k.to_string(), num(raw, k));
    }
    for k in nullable {
        m.insert(k.to_string(), num_or_null(raw, k));
    }
    Value::Object(m)
}

fn pick_rows(raw: &Value, str_keys: &[&str], num_keys: &[&str], nullable: &[&str]) -> Value {
    let Some(arr) = raw.as_array() else {
        return json!([]);
    };
    let empty = json!({});
    Value::Array(
        arr.iter()
            .map(|row| {
                let o = if row.is_object() { row } else { &empty };
                let mut m = Map::new();
                for k in str_keys {
                    m.insert(k.to_string(), json!(js_str(o, k)));
                }
                for k in num_keys {
                    m.insert(k.to_string(), num(o, k));
                }
                for k in nullable {
                    m.insert(k.to_string(), num_or_null(o, k));
                }
                Value::Object(m)
            })
            .collect(),
    )
}

/// `Number(raw) || undefined`, floored and clamped.
fn int_param(raw: Option<&String>, default: i64, min: i64, max: i64) -> i64 {
    let n = raw
        .and_then(|s| {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                t.parse::<f64>().ok()
            }
        })
        .filter(|n| n.is_finite() && *n != 0.0)
        .unwrap_or(default as f64);
    (n.floor() as i64).clamp(min, max)
}

// ---------- Summary ----------

async fn rpc_data(st: &AppState, name: &str, params: Value) -> Value {
    st.supabase.rpc(name, params).await.map(|r| r.data).unwrap_or(Value::Null)
}

async fn search_summary(st: &AppState, since: &str) -> Value {
    let (summary, top, zero, daily) = tokio::join!(
        rpc_data(st, "search_analytics_summary", json!({ "p_since": since })),
        rpc_data(st, "search_analytics_top_queries", json!({ "p_since": since, "p_limit": 30 })),
        rpc_data(st, "search_analytics_zero_result_queries", json!({ "p_since": since, "p_limit": 30 })),
        rpc_data(st, "search_analytics_daily", json!({ "p_since": since })),
    );
    let total = to_f64(summary.get("total_searches")).unwrap_or(0.0);
    let zero_count = to_f64(summary.get("zero_result_searches")).unwrap_or(0.0);
    let rate = match summary.get("zero_result_rate") {
        Some(v) if !v.is_null() => to_f64(Some(v)),
        _ if total > 0.0 => Some(zero_count / total),
        _ => None,
    };
    let query_rows = |v: &Value| -> Value {
        Value::Array(
            v.as_array()
                .map(|a| {
                    a.iter()
                        .map(|r| json!({ "q": js_str(r, "q"), "count": num(r, "cnt") }))
                        .collect()
                })
                .unwrap_or_default(),
        )
    };
    json!({
        "total_searches": jn(total),
        "zero_result_searches": jn(zero_count),
        "zero_result_rate": rate.map(|r| jn((r * 10_000.0).round() / 10_000.0)),
        "top_queries": query_rows(&top),
        "zero_result_queries": query_rows(&zero),
        "daily": pick_rows(&daily, &["day"], &["searches", "zero_results"], &[]),
    })
}

async fn summary(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let (from, to) = parse_range(q.get("from").map(String::as_str), q.get("to").map(String::as_str))?;
    let cohort_weeks = int_param(q.get("cohort_weeks"), 8, 1, 24);
    let search_days = int_param(q.get("search_days"), 14, 1, 90);
    let range = json!({ "p_from": from, "p_to": to });
    let (search, funnel, revenue, churn, cohort, latency, timeseries, marketplace, users, revenue_period) = tokio::join!(
        search_summary(&st, &from),
        rpc_data(&st, "admin_analytics_funnel", range.clone()),
        rpc_data(&st, "admin_analytics_revenue", json!({})),
        rpc_data(&st, "admin_analytics_subscription_churn", range.clone()),
        rpc_data(&st, "admin_analytics_cohort_weekly", json!({ "p_weeks": cohort_weeks })),
        rpc_data(&st, "admin_analytics_api_latency", json!({ "p_from": from, "p_to": to, "p_limit": 50 })),
        rpc_data(&st, "admin_analytics_timeseries_daily", range.clone()),
        rpc_data(&st, "admin_analytics_marketplace_snapshot", range.clone()),
        rpc_data(&st, "admin_analytics_users_breakdown", range.clone()),
        rpc_data(&st, "admin_analytics_revenue_period", range.clone()),
    );
    Ok(Json(json!({
        "meta": { "from": from, "to": to, "cohort_weeks": cohort_weeks, "search_days": search_days },
        "funnel": pick(&funnel,
            &["signups", "credit_purchases_distinct_users", "applicants_distinct", "hires_distinct"],
            &["conversion_signup_to_credit", "conversion_signup_to_apply", "conversion_apply_to_hire"]),
        "revenue": pick(&revenue, &["mrr_cents", "arr_cents", "active_paying_subscribers", "arpu_cents"], &[]),
        "revenue_period": pick(&revenue_period,
            &["credit_pack_purchases_count", "credit_pack_credits_sold", "new_subscriptions_in_period", "subscription_canceled_in_period"], &[]),
        "churn": pick(&churn, &["canceled_subscriptions_in_period"], &[]),
        "cohort_weekly": pick_rows(&cohort, &["week_start", "week_end"], &["signups", "applied_within_30d"], &["retention_apply_pct"]),
        "api_latency_by_path": pick_rows(&latency, &["path"], &["n", "p50_ms", "p95_ms", "avg_ms"], &[]),
        "search": search,
        "timeseries_daily": pick_rows(&timeseries, &["day"],
            &["signups", "applications", "accepted_hires", "credit_purchases_distinct_users", "jobs_published"], &[]),
        "marketplace": pick(&marketplace, &[
            "jobs_published_in_period", "active_jobs_now", "company_ads_published_in_period", "active_company_ads_now",
            "cvs_visible_to_employers_now", "blog_posts_published_in_period", "blog_posts_published_now",
            "chat_messages_in_period", "content_reports_open_now", "content_reports_opened_in_period",
        ], &[]),
        "users_breakdown": pick(&users,
            &["signups_company", "signups_individual", "active_users_distinct", "suspended_accounts_now", "closed_accounts_now"],
            // Added by 20261212120000: null (not 0) when the migration has not run yet.
            &["total_registered_now", "total_company_now", "total_individual_now", "registered_before_period"]),
    })))
}

// ---------- External providers ----------

struct Providers {
    posthog: Option<(String, String, String)>, // host, project id, api key
    ga4: Option<String>,
    gsc: Option<String>,
    clarity: Option<String>,
    google_sa: Option<String>,
}

fn providers(st: &AppState) -> Providers {
    let c = &st.config;
    let sa = c.get("GOOGLE_SERVICE_ACCOUNT_JSON");
    let host = c
        .get("POSTHOG_HOST")
        .unwrap_or_else(|| "https://eu.i.posthog.com".into())
        .trim_end_matches('/')
        .replace("eu.i.posthog.com", "eu.posthog.com")
        .replace("us.i.posthog.com", "us.posthog.com");
    Providers {
        posthog: match (c.get("POSTHOG_PERSONAL_API_KEY"), c.get("POSTHOG_PROJECT_ID")) {
            (Some(k), Some(p)) => Some((host, p, k)),
            _ => None,
        },
        ga4: c.get("GA4_PROPERTY_ID").filter(|_| sa.is_some()),
        gsc: c.get("GSC_SITE_URL").filter(|_| sa.is_some()),
        clarity: c.get("CLARITY_API_TOKEN"),
        google_sa: sa,
    }
}

async fn read_json(res: reqwest::Response, label: &str) -> Result<Value, String> {
    let status = res.status();
    let text = res.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        // Google APIs: surface `error.message` like googleapis' GaxiosError.
        if let Some(m) = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.pointer("/error/message").and_then(|m| m.as_str()).map(String::from))
        {
            return Err(m);
        }
        let snippet: String = text.chars().take(200).collect();
        return Err(format!("{label} HTTP {}: {snippet}", status.as_u16()));
    }
    serde_json::from_str(&text).map_err(|_| format!("{label} returned invalid JSON."))
}

// PostHog (HogQL)

async fn hogql(st: &AppState, host: &str, project: &str, key: &str, query: &str) -> Result<Value, String> {
    let res = st
        .supabase
        .http()
        .post(format!("{host}/api/projects/{}/query/", urlencoding::encode(project)))
        .bearer_auth(key)
        .json(&json!({ "query": { "kind": "HogQLQuery", "query": query } }))
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    read_json(res, "PostHog").await
}

async fn fetch_posthog(st: &AppState, (host, project, key): &(String, String, String), from: &str, to: &str) -> Result<Value, String> {
    let (f, t) = (google_date(from), google_date(to));
    let window = format!("timestamp >= toDateTime('{f} 00:00:00') AND timestamp < toDateTime('{t} 23:59:59')");
    let q_users = format!("SELECT count(DISTINCT person_id) AS users FROM events WHERE {window}");
    let q_views = format!("SELECT count() AS pageviews FROM events WHERE event = '$pageview' AND {window}");
    let q_daily = format!(
        "SELECT toDate(timestamp) AS day, count() AS pageviews FROM events WHERE event = '$pageview' AND {window} GROUP BY day ORDER BY day"
    );
    let (users, pageviews, daily) = tokio::join!(
        hogql(st, host, project, key, &q_users),
        hogql(st, host, project, key, &q_views),
        hogql(st, host, project, key, &q_daily),
    );
    let scalar = |v: &Value| jn(to_f64(v.pointer("/results/0/0")).unwrap_or(0.0));
    let (users, pageviews, daily) = (users?, pageviews?, daily?);
    let daily_points: Vec<Value> = daily
        .get("results")
        .and_then(|r| r.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let day = row.get(0).filter(|d| !d.is_null()).map(crate::util::js_string).unwrap_or_default();
                    (!day.is_empty()).then(|| json!({ "day": day, "value": jn(to_f64(row.get(1)).unwrap_or(0.0)) }))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({ "users": scalar(&users), "pageviews": scalar(&pageviews), "daily_pageviews": daily_points }))
}

// Google (service-account JWT → OAuth access token)

async fn google_token(st: &AppState, sa_json: &str) -> Result<String, String> {
    if let Some(Value::String(t)) = st.cache_get("google.access_token", Duration::from_secs(50 * 60)) {
        return Ok(t);
    }
    let sa: Value = serde_json::from_str(sa_json)
        .map_err(|_| "GOOGLE_SERVICE_ACCOUNT_JSON is missing or invalid JSON.".to_string())?;
    let (Some(email), Some(key)) = (sa["client_email"].as_str(), sa["private_key"].as_str()) else {
        return Err("GOOGLE_SERVICE_ACCOUNT_JSON is missing or invalid JSON.".into());
    };
    let now = chrono::Utc::now().timestamp();
    let claims = json!({
        "iss": email,
        "scope": "https://www.googleapis.com/auth/analytics.readonly https://www.googleapis.com/auth/webmasters.readonly",
        "aud": "https://oauth2.googleapis.com/token",
        "iat": now,
        "exp": now + 3600,
    });
    let enc = jsonwebtoken::EncodingKey::from_rsa_pem(key.as_bytes()).map_err(|e| format!("Invalid service account key: {e}"))?;
    let assertion = jsonwebtoken::encode(&jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256), &claims, &enc)
        .map_err(|e| e.to_string())?;
    let res = st
        .supabase
        .http()
        .post("https://oauth2.googleapis.com/token")
        .form(&[("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"), ("assertion", assertion.as_str())])
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = res.status();
    let body: Value = res.json().await.unwrap_or(Value::Null);
    let Some(token) = body["access_token"].as_str().filter(|_| status.is_success()) else {
        let msg = body["error_description"].as_str().or(body["error"].as_str()).unwrap_or("token request failed");
        return Err(format!("Google auth: {msg}"));
    };
    st.cache_put("google.access_token", json!(token));
    Ok(token.to_string())
}

async fn google_post(st: &AppState, sa: &str, url: &str, body: Value, label: &str) -> Result<Value, String> {
    let token = google_token(st, sa).await?;
    let res = st
        .supabase
        .http()
        .post(url)
        .bearer_auth(token)
        .json(&body)
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    read_json(res, label).await
}

async fn fetch_ga4(st: &AppState, sa: &str, property: &str, from: &str, to: &str) -> Result<Value, String> {
    let data = google_post(
        st,
        sa,
        &format!("https://analyticsdata.googleapis.com/v1beta/properties/{property}:runReport"),
        json!({
            "dateRanges": [{ "startDate": google_date(from), "endDate": google_date(to) }],
            "metrics": [
                { "name": "activeUsers" }, { "name": "sessions" }, { "name": "screenPageViews" },
                { "name": "engagementRate" }, { "name": "bounceRate" },
            ],
        }),
        "GA4",
    )
    .await?;
    let cell = |i: usize| data.pointer(&format!("/rows/0/metricValues/{i}/value")).cloned();
    let n = |i: usize| jn(cell(i).and_then(|v| to_f64(Some(&v))).unwrap_or(0.0));
    let n_or_null = |i: usize| match cell(i) {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(s)) if s.is_empty() => Value::Null,
        Some(v) => to_f64(Some(&v)).map(jn).unwrap_or(Value::Null),
    };
    Ok(json!({
        "active_users": n(0),
        "sessions": n(1),
        "page_views": n(2),
        "engagement_rate": n_or_null(3),
        "bounce_rate": n_or_null(4),
    }))
}

async fn fetch_gsc(st: &AppState, sa: &str, site: &str, from: &str, to: &str) -> Result<Value, String> {
    let url = format!(
        "https://searchconsole.googleapis.com/webmasters/v3/sites/{}/searchAnalytics/query",
        urlencoding::encode(site)
    );
    let (start, end) = (google_date(from), google_date(to));
    let (totals, queries) = tokio::join!(
        google_post(st, sa, &url, json!({ "startDate": start, "endDate": end, "rowLimit": 1 }), "Search Console"),
        google_post(st, sa, &url, json!({ "startDate": start, "endDate": end, "dimensions": ["query"], "rowLimit": 15 }), "Search Console"),
    );
    let (totals, queries) = (totals?, queries?);
    let or_null = |v: Option<&Value>| v.filter(|x| !x.is_null()).cloned().unwrap_or(Value::Null);
    let or_zero = |v: Option<&Value>| v.filter(|x| !x.is_null()).cloned().unwrap_or(json!(0));
    let total = totals.pointer("/rows/0").cloned().unwrap_or(Value::Null);
    let top: Vec<Value> = queries
        .get("rows")
        .and_then(|r| r.as_array())
        .map(|rows| {
            rows.iter()
                .map(|r| {
                    json!({
                        "query": r.pointer("/keys/0").and_then(|k| k.as_str()).unwrap_or(""),
                        "clicks": or_zero(r.get("clicks")),
                        "impressions": or_zero(r.get("impressions")),
                        "ctr": or_null(r.get("ctr")),
                        "position": or_null(r.get("position")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "clicks": or_zero(total.get("clicks")),
        "impressions": or_zero(total.get("impressions")),
        "ctr": or_null(total.get("ctr")),
        "position": or_null(total.get("position")),
        "top_queries": top,
    }))
}

// Microsoft Clarity (live insights: last 1–3 days only; cached 45 min)

fn clarity_metric(blocks: &[Value], metric: &str, field: &str) -> Vec<f64> {
    blocks
        .iter()
        .filter(|b| b["metricName"].as_str() == Some(metric))
        .filter_map(|b| b["information"].as_array())
        .flatten()
        .filter_map(|info| match info.get(field) {
            Some(Value::String(s)) => s.replace(',', "").trim().parse::<f64>().ok(),
            v => to_f64(v),
        })
        .filter(|n| n.is_finite())
        .collect()
}

async fn fetch_clarity(st: &AppState, token: &str, from: &str, to: &str, warnings: &mut Vec<String>) -> Result<Value, String> {
    if let Some(cached) = st.cache_get("clarity.live", Duration::from_secs(45 * 60)) {
        return Ok(cached);
    }
    let (f, t) = (parse_iso(from).unwrap_or_default(), parse_iso(to).unwrap_or_default());
    let days_requested = ((t - f).num_milliseconds() as f64 / 86_400_000.0).ceil() as i64;
    let mut days = days_requested.clamp(1, 3);
    if days_requested > 3 {
        warnings.push("Microsoft Clarity API vracia len posledných 1–3 dní; zobrazené KPI sú za posledné 3 dni.".into());
        days = 3;
    }
    let res = st
        .supabase
        .http()
        .get(format!("https://www.clarity.ms/export-data/api/v1/project-live-insights?numOfDays={days}"))
        .bearer_auth(token)
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let v = read_json(res, "Clarity").await?;
    let Some(blocks) = v.as_array() else {
        return Err("Clarity response shape unexpected.".into());
    };
    let sum = |m: &str, f: &str| clarity_metric(blocks, m, f).iter().sum::<f64>();
    let engagement = clarity_metric(blocks, "Engagement Time", "activeTime");
    let rage = sum("Rage Click Count", "subTotal");
    let dead = sum("Dead Click Count", "subTotal");
    let data = json!({
        "sessions": jn(sum("Traffic", "totalSessionCount")),
        "engagement_seconds": if engagement.is_empty() { Value::Null } else { jn(engagement.iter().sum::<f64>() / engagement.len() as f64) },
        "rage_clicks": if rage > 0.0 { jn(rage) } else { Value::Null },
        "dead_clicks": if dead > 0.0 { jn(dead) } else { Value::Null },
        "api_days_covered": days,
    });
    st.cache_put("clarity.live", data.clone());
    Ok(data)
}

async fn external_summary(st: &AppState, from: &str, to: &str) -> Value {
    let p = providers(st);
    let sa = p.google_sa.clone().unwrap_or_default();
    let mut clarity_warnings = Vec::new();
    let (posthog, ga4, clarity, gsc) = tokio::join!(
        async {
            match &p.posthog {
                Some(cfg) => Some(fetch_posthog(st, cfg, from, to).await),
                None => None,
            }
        },
        async {
            match &p.ga4 {
                Some(prop) => Some(fetch_ga4(st, &sa, prop, from, to).await),
                None => None,
            }
        },
        async {
            match &p.clarity {
                Some(tok) => Some(fetch_clarity(st, tok, from, to, &mut clarity_warnings).await),
                None => None,
            }
        },
        async {
            match &p.gsc {
                Some(site) => Some(fetch_gsc(st, &sa, site, from, to).await),
                None => None,
            }
        },
    );
    let mut errors = Map::new();
    let mut unwrap = |key: &str, r: Option<Result<Value, String>>| match r {
        Some(Ok(v)) => v,
        Some(Err(e)) => {
            errors.insert(key.into(), json!(e));
            Value::Null
        }
        None => Value::Null,
    };
    let (posthog, ga4, clarity, gsc) = (
        unwrap("posthog", posthog),
        unwrap("ga4", ga4),
        unwrap("clarity", clarity),
        unwrap("gsc", gsc),
    );
    json!({
        "meta": { "from": from, "to": to },
        "configured": {
            "posthog": p.posthog.is_some(),
            "ga4": p.ga4.is_some(),
            "clarity": p.clarity.is_some(),
            "gsc": p.gsc.is_some(),
        },
        "posthog": posthog,
        "ga4": ga4,
        "clarity": clarity,
        "gsc": gsc,
        "warnings": clarity_warnings,
        "errors": errors,
        "dashboard_links": {
            "posthog": p.posthog.as_ref().map(|(host, project, _)| format!("{host}/project/{project}")),
            "ga4": p.ga4.as_ref().map(|id| format!("https://analytics.google.com/analytics/web/#/p{id}/reports/intelligenthome")),
            "clarity": p.clarity.as_ref().map(|_| "https://clarity.microsoft.com/projects"),
            "gsc": p.gsc.as_ref().map(|site| format!(
                "https://search.google.com/search-console/performance/search-analytics?resource_id={}",
                urlencoding::encode(site)
            )),
        },
    })
}

async fn external(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    st.throttle("analytics.external", 10)?;
    let (from, to) = parse_range(qp(&q, "from").as_deref(), qp(&q, "to").as_deref())?;
    Ok(Json(external_summary(&st, &from, &to).await))
}

async fn external_test(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    st.throttle("analytics.external-test", 5)?;
    let to = chrono::Utc::now();
    let from = to - chrono::Duration::days(7);
    let s = external_summary(&st, &iso(from), &iso(to)).await;
    let mut providers = Map::new();
    for key in ["posthog", "ga4", "clarity", "gsc"] {
        let entry = if s["configured"][key] != json!(true) {
            json!({ "ok": false, "error": "not_configured" })
        } else if let Some(e) = s["errors"].get(key) {
            json!({ "ok": false, "error": e })
        } else {
            json!({ "ok": true })
        };
        providers.insert(key.into(), entry);
    }
    let ok = providers.values().any(|p| p["ok"] == json!(true));
    Ok(Json(json!({ "ok": ok, "providers": providers })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_rules() {
        let (f, t) = parse_range(None, None).unwrap();
        assert!(f < t);
        assert!(parse_range(Some("2026-01-10"), Some("2026-01-01")).is_err());
        assert!(parse_range(Some("2024-01-01"), Some("2026-01-01")).is_err());
        assert!(parse_range(Some("nope"), None).is_err());
        let (f, _) = parse_range(Some("2026-11-01"), Some("2026-11-20")).unwrap();
        assert_eq!(f, "2026-11-01T00:00:00.000Z");
    }

    #[test]
    fn numbers_like_js() {
        assert_eq!(num(&json!({ "a": "12" }), "a"), json!(12));
        assert_eq!(num(&json!({ "a": "x" }), "a"), json!(0));
        assert_eq!(num_or_null(&json!({}), "a"), Value::Null);
        assert_eq!(num_or_null(&json!({ "a": 0.25 }), "a"), json!(0.25));
        assert_eq!(int_param(Some(&"2.7".into()), 8, 1, 24), 2);
        assert_eq!(int_param(Some(&"abc".into()), 8, 1, 24), 8);
        assert_eq!(int_param(Some(&"99".into()), 8, 1, 24), 24);
        assert_eq!(pick(&Value::Null, &["a"], &[]), Value::Null);
    }

    #[test]
    fn clarity_sums() {
        let blocks = vec![json!({ "metricName": "Traffic", "information": [{ "totalSessionCount": "1,200" }, { "totalSessionCount": 30 }] })];
        assert_eq!(clarity_metric(&blocks, "Traffic", "totalSessionCount").iter().sum::<f64>(), 1230.0);
    }
}
