//! `admin/ops` — operations health: scheduled jobs (`cron_runs`), API errors and slow routes
//! (`api_request_logs`), and stuck uploads (`storage_pending_uploads`).
//!
//! Requires migration `20261206120000_admin_ops_insights.sql` (cron_runs, `sampled` column, RPCs)
//! and a Nest build with `@TrackCronRun`. Before that the screens show a migration hint.

use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};

use crate::api::payments::allowed;
use crate::audit::{self, now_iso};
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{rows, PgError, Query as PgQuery};
use crate::util::{clamp_num, iso, parse_iso, qp, Q};

const ACCESS: Access = Access::admin(&[Scope::Overview]);
const MUTATE: Access = Access::admin(&[Scope::Overview]).recent().super_admin();
pub(crate) const OPS_MIGRATION_HINT: &str =
    "Chýba migrácia supabase/migrations/20261206120000_admin_ops_insights.sql.";
/// Same cutoff as Nest `PENDING_UPLOAD_MAX_AGE_MS` (storage/upload-policy.ts).
const PENDING_UPLOAD_MAX_AGE_MINUTES: i64 = 120;
/// Image processing still `processing` after this is treated as stuck.
const PROCESSING_STUCK_MINUTES: i64 = 30;
const CLEANUP_BATCH: i64 = 500;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/ops/jobs", get(jobs))
        .route("/admin/ops/jobs/runs", get(job_runs))
        .route("/admin/ops/api/summary", get(api_summary))
        .route("/admin/ops/api/errors", get(api_errors))
        .route("/admin/ops/uploads/summary", get(uploads_summary))
        .route("/admin/ops/uploads", get(uploads))
        .route("/admin/ops/uploads/cleanup", post(uploads_cleanup))
}

/// Migration hint when the table/function/column from 20261206120000 is missing.
pub(crate) fn is_missing_migration(e: &PgError) -> bool {
    matches!(e.code.as_str(), "42P01" | "42883" | "42703" | "PGRST202" | "PGRST205" | "PGRST204")
        || e.message.contains("cron_runs")
        || e.message.contains("admin_cron_overview")
        || e.message.contains("admin_api_")
        || e.message.contains("sampled")
}

fn query_error(what: &str, e: PgError) -> ApiError {
    tracing::warn!("ops {what} query failed: {}", e.message);
    if is_missing_migration(&e) {
        return ApiError::server(OPS_MIGRATION_HINT);
    }
    ApiError::server(format!("{what}: {}", e.message))
}

async fn count(q: PgQuery) -> i64 {
    q.execute().await.ok().and_then(|r| r.count).unwrap_or(0)
}

fn paged(all: Vec<Value>, limit: i64, ts: &str) -> Value {
    let has_more = all.len() as i64 > limit;
    let items: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let next = if has_more { items.last().and_then(|r| r.get(ts).cloned()) } else { None };
    json!({ "items": items, "next_cursor": next })
}

// ---------- Scheduled jobs ----------

/// Every `@TrackCronRun` job in Nest, with its schedule (UTC) and nominal interval.
pub(crate) struct KnownJob {
    pub name: &'static str,
    pub label: &'static str,
    pub schedule: &'static str,
    pub interval_minutes: i64,
}

pub(crate) const KNOWN_JOBS: &[KnownJob] = &[
    KnownJob { name: "job-email-alerts", label: "E-mailové upozornenia na ponuky", schedule: "každých 15 min", interval_minutes: 15 },
    KnownJob { name: "search-alerts", label: "Upozornenia uložených hľadaní", schedule: "každých 15 min", interval_minutes: 15 },
    KnownJob { name: "job-listing-expiry", label: "Expirácia inzerátov", schedule: "každú hodinu (:05)", interval_minutes: 60 },
    KnownJob { name: "expire-timed-ads", label: "Expirácia firemných a bannerových reklám", schedule: "každú hodinu (:15)", interval_minutes: 60 },
    KnownJob { name: "purge-pending-uploads", label: "Čistenie nedokončených uploadov", schedule: "každú hodinu (:30)", interval_minutes: 60 },
    KnownJob { name: "release-promo-redemptions", label: "Uvoľnenie neuplatnených promo kódov", schedule: "každú hodinu (:45)", interval_minutes: 60 },
    KnownJob { name: "mailerlite-retry", label: "MailerLite – opakovaný sync", schedule: "každé 2 h (:25)", interval_minutes: 120 },
    KnownJob { name: "audit-retention", label: "Retencia auditu a telemetrie", schedule: "denne 03:00", interval_minutes: 1440 },
    KnownJob { name: "purge-cron-runs", label: "Čistenie histórie úloh (30 dní)", schedule: "denne 03:50", interval_minutes: 1440 },
    KnownJob { name: "reengagement", label: "Re-engagement e-maily", schedule: "denne 11:00", interval_minutes: 1440 },
    KnownJob { name: "purge-device-sessions", label: "Čistenie starých zariadení", schedule: "nedeľa 04:00", interval_minutes: 10080 },
    KnownJob { name: "purge-orphan-storage", label: "Čistenie osirelých súborov", schedule: "nedeľa 05:00", interval_minutes: 10080 },
    KnownJob { name: "weekly-digest", label: "Týždenný digest", schedule: "pondelok 08:00", interval_minutes: 10080 },
    KnownJob { name: "subscription-monthly-credits", label: "Mesačné kredity predplatného", schedule: "1. deň v mesiaci 06:15", interval_minutes: 44640 },
];

/// `ok | error | running | stuck | overdue | never`.
pub(crate) fn job_state(row: Option<&Value>, interval_minutes: i64, now: DateTime<Utc>) -> &'static str {
    let Some(row) = row else { return "never" };
    let started = row.get("last_started_at").and_then(|v| v.as_str()).and_then(parse_iso);
    let status = row.get("last_status").and_then(|v| v.as_str()).unwrap_or("");
    let Some(started) = started else { return "never" };
    if status == "running" {
        // Longest jobs (digests, orphan purge) take minutes; an hour without finishing means the
        // instance died mid-run or the job hangs.
        let limit = Duration::minutes(interval_minutes.clamp(60, 240));
        return if now - started > limit { "stuck" } else { "running" };
    }
    let grace = Duration::minutes(interval_minutes + interval_minutes / 2 + 10);
    if now - started > grace {
        return "overdue";
    }
    if status == "error" {
        "error"
    } else {
        "ok"
    }
}

async fn jobs(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let data = st
        .supabase
        .rpc("admin_cron_overview", json!({}))
        .await
        .map_err(|e| query_error("Jobs", e))?
        .data;
    let by_name: HashMap<String, Value> = rows(&data)
        .into_iter()
        .filter_map(|r| r.get("job_name").and_then(|v| v.as_str()).map(|n| (n.to_string(), r.clone())))
        .collect();
    let now = Utc::now();
    let mut items: Vec<Value> = KNOWN_JOBS
        .iter()
        .map(|j| {
            let row = by_name.get(j.name);
            let mut o = row.cloned().unwrap_or_else(|| json!({ "job_name": j.name }));
            o["label"] = json!(j.label);
            o["schedule"] = json!(j.schedule);
            o["interval_minutes"] = json!(j.interval_minutes);
            o["state"] = json!(job_state(row, j.interval_minutes, now));
            o
        })
        .collect();
    // Jobs recorded by Nest but missing from KNOWN_JOBS (renamed / new) still show up.
    for (name, row) in &by_name {
        if KNOWN_JOBS.iter().any(|j| j.name == name) {
            continue;
        }
        let mut o = row.clone();
        o["label"] = json!(name);
        o["schedule"] = Value::Null;
        o["interval_minutes"] = Value::Null;
        o["state"] = json!(job_state(Some(row), 1440, now));
        items.push(o);
    }
    Ok(Json(json!({ "items": items })))
}

/// `?job=&status=ok|error|running&cursor=`
async fn job_runs(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let mut query = st
        .supabase
        .from("cron_runs")
        .select("id, job_name, instance, started_at, finished_at, status, duration_ms, error_message")
        .order("started_at", false)
        .limit(limit + 1);
    if let Some(j) = qp(&q, "job").filter(|j| j.len() <= 100) {
        query = query.eq("job_name", j);
    }
    if let Some(s) = allowed(qp(&q, "status"), &["ok", "error", "running"]) {
        query = query.eq("status", s);
    }
    if let Some(c) = qp(&q, "cursor").filter(|s| parse_iso(s).is_some()) {
        query = query.lt("started_at", c);
    }
    let data = query.execute().await.map_err(|e| query_error("Job runs", e))?.data;
    Ok(Json(paged(rows(&data), limit, "started_at")))
}

// ---------- API errors ----------

fn period_days(q: &Q) -> i64 {
    match qp(q, "days").and_then(|d| d.parse::<i64>().ok()) {
        Some(d) if [1, 7, 30].contains(&d) => d,
        _ => 7,
    }
}

async fn api_summary(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let days = period_days(&q);
    let now = Utc::now();
    let args = json!({ "p_from": iso(now - Duration::days(days)), "p_to": iso(now) });
    let route_args = json!({ "p_from": args["p_from"], "p_to": args["p_to"], "p_limit": 100 });
    let (daily, routes) = tokio::join!(
        st.supabase.rpc("admin_api_daily", args.clone()),
        st.supabase.rpc("admin_api_route_stats", route_args),
    );
    let daily = daily.map_err(|e| query_error("API daily", e))?.data;
    let routes = routes.map_err(|e| query_error("API routes", e))?.data;
    let sample_rate = st
        .config
        .get("AUDIT_API_SAMPLE_RATE")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|r| *r > 0.0 && *r <= 1.0);
    Ok(Json(json!({
        "days": days,
        "daily": daily,
        "routes": routes,
        "sample_rate": sample_rate,
    })))
}

/// `?route=` (prefix of path) `&status=500` `&cursor=` — 5xx responses (all stored since the migration).
async fn api_errors(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let mut query = st
        .supabase
        .from("api_request_logs")
        .select("id, occurred_at, method, path, status_code, latency_ms, user_id, request_id")
        .gte("status_code", 500)
        .order("occurred_at", false)
        .limit(limit + 1);
    if let Some(p) = qp(&q, "path").filter(|p| p.starts_with('/') && p.len() <= 300) {
        query = query.like("path", &format!("{}%", p.replace(['%', '_', '*'], "")));
    }
    if let Some(code) = qp(&q, "status").and_then(|s| s.parse::<i64>().ok()).filter(|c| (500..600).contains(c)) {
        query = query.eq("status_code", code);
    }
    if let Some(c) = qp(&q, "cursor").filter(|s| parse_iso(s).is_some()) {
        query = query.lt("occurred_at", c);
    }
    let data = query.execute().await.map_err(|e| query_error("API errors", e))?.data;
    Ok(Json(paged(rows(&data), limit, "occurred_at")))
}

// ---------- Uploads ----------

const UPLOAD_COLS: &str = "id, user_id, bucket_id, object_path, purpose, original_filename, declared_mime, \
     expected_size_bytes, status, processing_status, created_at, completed_at, processed_at, \
     user:profiles!user_id(display_name, company_name)";

async fn uploads_summary(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let now = Utc::now();
    let stuck_cutoff = iso(now - Duration::minutes(PENDING_UPLOAD_MAX_AGE_MINUTES));
    let proc_cutoff = iso(now - Duration::minutes(PROCESSING_STUCK_MINUTES));
    let week = iso(now - Duration::days(7));
    let sb = &st.supabase;
    let c = || sb.from("storage_pending_uploads").select_count("id", true);
    let (pending, stuck, failed_7d, processing_failed_7d, processing_stuck, completed_7d) = tokio::join!(
        count(c().eq("status", "pending")),
        count(c().eq("status", "pending").lt("created_at", &stuck_cutoff)),
        count(c().eq("status", "failed").gte("created_at", &week)),
        count(c().eq("processing_status", "failed").gte("created_at", &week)),
        count(c().eq("status", "completed").eq("processing_status", "processing").lt("completed_at", &proc_cutoff)),
        count(c().eq("status", "completed").gte("created_at", &week)),
    );
    Ok(Json(json!({
        "pending": pending,
        "stuck": stuck,
        "failed_7d": failed_7d,
        "processing_failed_7d": processing_failed_7d,
        "processing_stuck": processing_stuck,
        "completed_7d": completed_7d,
        "max_age_minutes": PENDING_UPLOAD_MAX_AGE_MINUTES,
    })))
}

/// `?state=stuck|failed|processing_failed|processing_stuck|all&cursor=`
async fn uploads(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    let limit = clamp_num(q.get("limit"), 50, 1, 200);
    let now = Utc::now();
    let mut query = st
        .supabase
        .from("storage_pending_uploads")
        .select(UPLOAD_COLS)
        .order("created_at", false)
        .limit(limit + 1);
    match qp(&q, "state").as_deref() {
        Some("all") => {}
        Some("failed") => query = query.eq("status", "failed"),
        Some("processing_failed") => query = query.eq("processing_status", "failed"),
        Some("processing_stuck") => {
            query = query
                .eq("status", "completed")
                .eq("processing_status", "processing")
                .lt("completed_at", iso(now - Duration::minutes(PROCESSING_STUCK_MINUTES)))
        }
        _ => {
            query = query
                .eq("status", "pending")
                .lt("created_at", iso(now - Duration::minutes(PENDING_UPLOAD_MAX_AGE_MINUTES)))
        }
    }
    if let Some(c) = qp(&q, "cursor").filter(|s| parse_iso(s).is_some()) {
        query = query.lt("created_at", c);
    }
    let data = query.execute().await.map_err(|e| query_error("Uploads", e))?.data;
    Ok(Json(paged(rows(&data), limit, "created_at")))
}

/// Same as the hourly `purge-pending-uploads` job: pending uploads older than the max age get
/// their storage object removed and are marked `failed`. Up to 500 per call.
async fn uploads_cleanup(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, MUTATE).await?;
    st.throttle(&format!("ops-uploads-cleanup:{}", admin.id), 10)?;
    let cutoff = iso(Utc::now() - Duration::minutes(PENDING_UPLOAD_MAX_AGE_MINUTES));
    let data = st
        .supabase
        .from("storage_pending_uploads")
        .select("id, bucket_id, object_path")
        .eq("status", "pending")
        .lt("created_at", &cutoff)
        .order("created_at", true)
        .limit(CLEANUP_BATCH)
        .execute()
        .await
        .map_err(|e| query_error("Cleanup select", e))?
        .data;
    let stale = rows(&data);
    if stale.is_empty() {
        return Ok(Json(json!({ "cleaned": 0, "storage_errors": 0 })));
    }
    let mut by_bucket: HashMap<String, Vec<String>> = HashMap::new();
    for r in &stale {
        if let (Some(b), Some(p)) = (r.get("bucket_id").and_then(|v| v.as_str()), r.get("object_path").and_then(|v| v.as_str())) {
            by_bucket.entry(b.to_string()).or_default().push(p.to_string());
        }
    }
    let mut storage_errors = 0usize;
    for (bucket, paths) in &by_bucket {
        for chunk in paths.chunks(100) {
            // Missing objects are fine (upload never happened); other failures are reported.
            if let Err(e) = st.supabase.storage_remove(bucket, chunk).await {
                tracing::warn!("uploads cleanup remove {bucket}: {}", e.message);
                storage_errors += chunk.len();
            }
        }
    }
    let ids: Vec<String> = stale.iter().filter_map(|r| r.get("id").and_then(|v| v.as_str()).map(String::from)).collect();
    let updated = st
        .supabase
        .from("storage_pending_uploads")
        .update(json!({ "status": "failed", "completed_at": now_iso() }))
        .in_("id", &ids)
        .eq("status", "pending")
        .select("id")
        .execute()
        .await
        .map_err(|e| query_error("Cleanup update", e))?
        .data;
    let cleaned = rows(&updated).len();
    audit::record_detached(
        &st,
        &admin.id,
        "ops.uploads_cleaned",
        "storage_pending_uploads",
        "stale",
        json!({ "cleaned": cleaned, "storage_errors": storage_errors }),
    );
    Ok(Json(json!({ "cleaned": cleaned, "storage_errors": storage_errors })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(started_min_ago: i64, status: &str, now: DateTime<Utc>) -> Value {
        json!({ "last_started_at": iso(now - Duration::minutes(started_min_ago)), "last_status": status })
    }

    #[test]
    fn job_state_classifies_runs() {
        let now = Utc::now();
        assert_eq!(job_state(None, 60, now), "never");
        assert_eq!(job_state(Some(&row(10, "ok", now)), 60, now), "ok");
        assert_eq!(job_state(Some(&row(10, "error", now)), 60, now), "error");
        // hourly job last started 2 h ago → overdue (grace 60 + 30 + 10 min)
        assert_eq!(job_state(Some(&row(120, "ok", now)), 60, now), "overdue");
        assert_eq!(job_state(Some(&row(95, "ok", now)), 60, now), "ok");
        assert_eq!(job_state(Some(&row(5, "running", now)), 15, now), "running");
        assert_eq!(job_state(Some(&row(70, "running", now)), 15, now), "stuck");
        // weekly job 3 days ago is fine
        assert_eq!(job_state(Some(&row(3 * 1440, "ok", now)), 10080, now), "ok");
    }

    #[test]
    fn known_jobs_are_unique() {
        let mut names: Vec<&str> = KNOWN_JOBS.iter().map(|j| j.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), KNOWN_JOBS.len());
    }

    #[test]
    fn period_days_whitelist() {
        let q = |d: &str| -> Q { [("days".to_string(), d.to_string())].into_iter().collect() };
        assert_eq!(period_days(&q("1")), 1);
        assert_eq!(period_days(&q("30")), 30);
        assert_eq!(period_days(&q("365")), 7);
        assert_eq!(period_days(&Q::new()), 7);
    }
}
