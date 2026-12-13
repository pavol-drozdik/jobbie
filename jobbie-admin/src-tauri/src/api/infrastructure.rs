//! `admin/infrastructure` — VPS host metrics over SSH, API health, Prometheus app metrics,
//! CPU/RAM history (VPS JSONL + local cache), backend replica scale/restart.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::audit;
use crate::auth::{authorize, Access, DesktopRole, Scope};
use crate::error::{ApiError, ApiResult};
use crate::ssh::{self, shell_quote, SshTarget};
use crate::state::AppState;
use crate::util::{iso, parse_iso, Q};

const ACCESS: Access = Access::admin(&[Scope::Overview]);
const MUTATE: Access = Access::admin(&[Scope::Overview]).recent().super_admin();
const SSH_TIMEOUT: Duration = Duration::from_secs(20);
const SSH_OPS_TIMEOUT: Duration = Duration::from_secs(30);
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const BACKGROUND_POLL: Duration = Duration::from_secs(5 * 60);
const BUNDLED_HOST_METRICS: &str = include_str!("../../../../websupport-vps-deployment/scripts/host_metrics.sh");

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/infrastructure", get(overview))
        .route("/admin/infrastructure/{env_id}/backends", get(backends))
        .route("/admin/infrastructure/{env_id}/backends/scale-up", post(scale_up))
        .route("/admin/infrastructure/{env_id}/backends/scale-down", post(scale_down))
        .route("/admin/infrastructure/{env_id}/backends/{container}/restart", post(restart))
        .route("/admin/infrastructure/{env_id}/history", get(history))
}

// ---------- Config ----------

#[derive(Clone)]
struct EnvConfig {
    id: &'static str,
    label: &'static str,
    ssh: Option<SshTarget>,
    health_url: Option<String>,
    metrics_url: Option<String>,
    metrics_token: Option<String>,
    history_path: String,
    /// Stack folder on the host. Staging and production may share one VPS.
    deploy_root: String,
    compose_project: &'static str,
    deploy_lock: &'static str,
}

impl EnvConfig {
    /// Runs `command` as root, pinned to this environment's stack, so staging actions on a shared
    /// VPS can never touch production. The stack's `.env` files are readable by root only.
    fn remote(&self, command: &str) -> String {
        format!(
            "sudo -n env DEPLOY_ROOT={root} COMPOSE_DIR={root} COMPOSE_PROJECT={project} JOBBIE_DEPLOY_LOCK={lock} {command}",
            root = shell_quote(&self.deploy_root),
            project = self.compose_project,
            lock = self.deploy_lock,
        )
    }

    fn owns_container(&self, name: &str) -> bool {
        name.strip_prefix(self.compose_project).is_some_and(|rest| rest.starts_with("-backend-"))
    }

    fn remote_script(&self, name: &str) -> String {
        self.remote(&shell_quote(&format!("{}/scripts/{name}", self.deploy_root)))
    }

    fn configured(&self) -> Value {
        json!({
            "ssh": self.ssh.is_some(),
            "health": self.health_url.is_some(),
            "metrics": self.metrics_url.is_some() && self.metrics_token.is_some(),
        })
    }
}

fn env_configs(st: &AppState) -> Vec<EnvConfig> {
    let one = |id: &'static str, label: &'static str, prefix: &str, root: &str, compose_project: &'static str, deploy_lock: &'static str| {
        let g = |k: &str| st.config.get(&format!("{prefix}_{k}"));
        let (host, user, key_path, private_key) = (g("SSH_HOST"), g("SSH_USER"), g("SSH_KEY_PATH"), g("SSH_PRIVATE_KEY"));
        let ssh = match (host, user) {
            (Some(host), Some(user)) if key_path.is_some() || private_key.is_some() => Some(SshTarget { host, user, key_path, private_key, jump: g("SSH_JUMP") }),
            _ => None,
        };
        EnvConfig {
            id,
            label,
            ssh,
            health_url: g("HEALTH_URL"),
            metrics_url: g("METRICS_URL"),
            metrics_token: g("METRICS_BEARER_TOKEN"),
            history_path: g("INFRA_HISTORY_PATH").unwrap_or_else(|| "/var/lib/jobbie/infra-metrics.jsonl".into()),
            deploy_root: g("DEPLOY_ROOT").unwrap_or_else(|| root.into()),
            compose_project,
            deploy_lock,
        }
    };
    vec![
        one("staging", "Staging", "VPS_STAGING", "/srv/jobbie-staging", "jobbie-staging", "/var/lib/jobbie/staging-deploy.lock"),
        one("production", "Production", "VPS_PRODUCTION", "/srv/nestjs-typesense", "nestjs-typesense", "/var/lib/jobbie/backend-deploy.lock"),
    ]
}

fn parse_env_id(raw: &str) -> ApiResult<&'static str> {
    match raw {
        "staging" => Ok("staging"),
        "production" => Ok("production"),
        _ => Err(ApiError::bad_request("envId must be staging or production")),
    }
}

fn require_env(st: &AppState, id: &str) -> ApiResult<EnvConfig> {
    env_configs(st)
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| ApiError::not_found("Unknown environment"))
}

// ---------- Host metrics over SSH ----------

fn host_metrics_script(st: &AppState) -> Result<String, String> {
    let raw = match st.config.get("HOST_METRICS_SCRIPT_PATH") {
        Some(p) => std::fs::read_to_string(&p).map_err(|e| format!("host_metrics.sh not readable at {p}: {e}"))?,
        None => BUNDLED_HOST_METRICS.to_string(),
    };
    Ok(raw.replace("\r\n", "\n"))
}

fn first_json_line(stdout: &str) -> Option<&str> {
    stdout.lines().map(str::trim).find(|l| l.starts_with('{'))
}

async fn fetch_host_metrics(st: &AppState, cfg: &EnvConfig) -> Result<Value, String> {
    let ssh = cfg.ssh.as_ref().ok_or("SSH not configured")?;
    if ssh.private_key.as_ref().is_some_and(|k| k.len() < 64) {
        return Err("SSH private key looks invalid (too short). Set VPS_*_SSH_PRIVATE_KEY to the full PEM or VPS_*_SSH_KEY_PATH to a key file.".into());
    }
    let script = host_metrics_script(st)?;
    let stdout = ssh::exec(ssh, &cfg.remote("bash -s"), Some(&script), SSH_TIMEOUT).await?;
    let line = first_json_line(&stdout).ok_or("Remote script returned no JSON")?;
    serde_json::from_str(line).map_err(|e| format!("Remote script returned invalid JSON: {e}"))
}

// ---------- HTTP health + Prometheus ----------

async fn fetch_health(st: &AppState, url: &str) -> Result<Value, String> {
    let started = std::time::Instant::now();
    let res = st
        .supabase
        .http()
        .get(url)
        .header("Accept", "application/json")
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| if e.is_timeout() { "HTTP request timed out".into() } else { e.to_string() })?;
    let latency = started.elapsed().as_millis() as u64;
    if !res.status().is_success() {
        return Err(format!("Health check HTTP {}", res.status().as_u16()));
    }
    let body: Value = res.json().await.unwrap_or(Value::Null);
    Ok(json!({ "health_ok": body["status"] == json!("ok"), "latency_ms": latency }))
}

const QUEUE_STATES: [&str; 5] = ["waiting", "active", "delayed", "failed", "paused"];

/// `name{a="1",state="waiting"} 3` → `label_value(line, "state") == Some("waiting")`.
fn label_value(line: &str, key: &str) -> Option<String> {
    let open = line.find('{')?;
    let close = line[open..].find('}')? + open;
    line[open + 1..close].split(',').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').to_string())
    })
}

pub fn parse_prometheus(text: &str) -> Value {
    let mut out = Map::new();
    let mut http_total = 0.0;
    let mut http_any = false;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(space) = line.find(' ').filter(|i| *i > 0) else { continue };
        let name = line[..space].split('{').next().unwrap_or("");
        let Some(last) = line.rfind(' ') else { continue };
        let Ok(value) = line[last + 1..].trim().parse::<f64>() else { continue };
        if !value.is_finite() {
            continue;
        }
        match name {
            "process_resident_memory_bytes" => {
                out.insert("rss_bytes".into(), json!(value));
            }
            "nodejs_heap_size_used_bytes" => {
                out.insert("heap_used_bytes".into(), json!(value));
            }
            "nodejs_eventloop_lag_seconds" => {
                out.insert("eventloop_lag_s".into(), json!(value));
            }
            "jobbie_http_requests_total" => {
                http_total += value;
                http_any = true;
            }
            // BullMQ counts from Nest BackgroundQueueMetrics → queue_waiting, queue_failed, …
            "jobbie_bull_queue_jobs" => {
                if let Some(state) = label_value(line, "state").filter(|s| QUEUE_STATES.contains(&s.as_str())) {
                    out.insert(format!("queue_{state}"), json!(value));
                }
            }
            _ => {}
        }
    }
    if http_any {
        out.insert("http_requests_total".into(), json!(http_total));
    }
    Value::Object(out)
}

async fn fetch_app_metrics(st: &AppState, url: &str, token: &str) -> Result<Value, String> {
    let res = st
        .supabase
        .http()
        .get(url)
        .bearer_auth(token)
        .header("Accept", "text/plain")
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| if e.is_timeout() { "HTTP request timed out".into() } else { e.to_string() })?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = text.chars().take(120).collect();
        return Err(if snippet.is_empty() {
            format!("Metrics HTTP {}", status.as_u16())
        } else {
            format!("Metrics HTTP {}: {snippet}", status.as_u16())
        });
    }
    Ok(parse_prometheus(&text))
}

// ---------- Metrics history ----------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Point {
    pub t: String,
    pub load_pct: f64,
    pub mem_pct: f64,
    pub load_1: f64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub max_core_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub cpu_per_core: Option<Vec<f64>>,
}

fn round1(n: f64) -> f64 {
    (n * 10.0).round() / 10.0
}

fn clamp_pct(n: f64) -> f64 {
    if !n.is_finite() {
        return 0.0;
    }
    round1(n.clamp(0.0, 100.0))
}

fn ts(p: &Point) -> i64 {
    parse_iso(&p.t).map(|d| d.timestamp_millis()).unwrap_or(0)
}

fn sanitize(mut p: Point) -> Point {
    p.load_pct = clamp_pct(p.load_pct);
    p.mem_pct = clamp_pct(p.mem_pct);
    if let Some(cores) = p.cpu_per_core.take().filter(|c| !c.is_empty()) {
        let cores: Vec<f64> = cores.into_iter().map(clamp_pct).collect();
        p.max_core_pct = cores.iter().cloned().reduce(f64::max).map(round1);
        p.cpu_per_core = Some(cores);
    }
    p
}

fn range_ms(range: &str) -> i64 {
    match range {
        "1h" => 3_600_000,
        "2w" => 14 * 86_400_000,
        "1m" => 30 * 86_400_000,
        _ => 86_400_000,
    }
}

fn bucket_ms(range: &str) -> i64 {
    match range {
        "1h" => 60_000,
        "2w" => 30 * 60_000,
        "1m" => 2 * 3_600_000,
        _ => 5 * 60_000,
    }
}

const RETENTION_MS: i64 = 35 * 86_400_000;
const MIN_RECORD_INTERVAL_MS: i64 = 4 * 60_000;
const MAX_POINTS: usize = 240;

pub fn parse_history_jsonl(text: &str) -> Vec<Point> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter_map(|l| serde_json::from_str::<Point>(l).ok())
        .filter(|p| p.load_pct.is_finite() && p.mem_pct.is_finite() && p.load_1.is_finite())
        .map(sanitize)
        .collect()
}

pub fn merge_series(remote: Vec<Point>, local: Vec<Point>) -> Vec<Point> {
    let mut by_time: HashMap<String, Point> = HashMap::new();
    for p in local.into_iter().chain(remote) {
        by_time.insert(p.t.clone(), p);
    }
    let mut v: Vec<Point> = by_time.into_values().collect();
    v.sort_by_key(ts);
    v
}

fn average_bucket(bucket: &[Point]) -> Point {
    let n = bucket.len() as f64;
    let avg = |f: fn(&Point) -> f64| bucket.iter().map(f).sum::<f64>() / n;
    let with_max: Vec<f64> = bucket.iter().filter_map(|p| p.max_core_pct).collect();
    let with_cores: Vec<&Vec<f64>> = bucket.iter().filter_map(|p| p.cpu_per_core.as_ref()).filter(|c| !c.is_empty()).collect();
    let cpu_per_core = if with_cores.is_empty() {
        None
    } else {
        let count = with_cores.iter().map(|c| c.len()).max().unwrap_or(0);
        Some(
            (0..count)
                .map(|i| {
                    let vals: Vec<f64> = with_cores.iter().filter_map(|c| c.get(i).copied()).filter(|x| x.is_finite()).collect();
                    if vals.is_empty() {
                        0.0
                    } else {
                        clamp_pct(vals.iter().sum::<f64>() / vals.len() as f64)
                    }
                })
                .collect(),
        )
    };
    Point {
        t: bucket[bucket.len() / 2].t.clone(),
        load_pct: clamp_pct(avg(|p| p.load_pct)),
        mem_pct: clamp_pct(avg(|p| p.mem_pct)),
        load_1: round1(avg(|p| p.load_1)),
        max_core_pct: if with_max.is_empty() { None } else { Some(clamp_pct(with_max.iter().sum::<f64>() / with_max.len() as f64)) },
        cpu_per_core,
    }
}

pub fn downsample(points: Vec<Point>, bucket: i64, max_points: usize) -> Vec<Point> {
    if points.len() <= max_points {
        return points;
    }
    let mut buckets: std::collections::BTreeMap<i64, Vec<Point>> = Default::default();
    for p in points {
        buckets.entry(ts(&p).div_euclid(bucket) * bucket).or_default().push(p);
    }
    let averaged: Vec<Point> = buckets.values().map(|b| average_bucket(b)).collect();
    if averaged.len() <= max_points {
        return averaged;
    }
    let stride = averaged.len().div_ceil(max_points);
    averaged.into_iter().enumerate().filter(|(i, _)| i % stride == 0).map(|(_, p)| p).collect()
}

struct HistoryStore {
    path: PathBuf,
    series: HashMap<String, Vec<Point>>,
}

static HISTORY: Lazy<Mutex<Option<HistoryStore>>> = Lazy::new(|| Mutex::new(None));

fn with_history<R>(st: &AppState, f: impl FnOnce(&mut HistoryStore) -> R) -> R {
    let mut guard = HISTORY.lock();
    let store = guard.get_or_insert_with(|| {
        let path = st
            .config
            .get("INFRA_METRICS_HISTORY_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| st.data_dir.join("infrastructure-history.json"));
        let cutoff = chrono::Utc::now().timestamp_millis() - RETENTION_MS;
        let series = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<HashMap<String, Vec<Value>>>(&raw).ok())
            .map(|m| {
                m.into_iter()
                    .filter(|(k, _)| k == "staging" || k == "production")
                    .map(|(k, rows)| {
                        let pts = rows
                            .into_iter()
                            .filter_map(|r| serde_json::from_value::<Point>(r).ok())
                            .map(sanitize)
                            .filter(|p| ts(p) >= cutoff)
                            .collect();
                        (k, pts)
                    })
                    .collect()
            })
            .unwrap_or_default();
        HistoryStore { path, series }
    });
    f(store)
}

fn num(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

fn record_sample(st: &AppState, env: &str, host: &Value) {
    let now = chrono::Utc::now();
    let cpu = num(host, "cpu_count");
    let total = num(host, "memory_total_bytes");
    let cores: Option<Vec<f64>> = host
        .get("cpu_per_core")
        .and_then(|c| c.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_f64()).filter(|x| x.is_finite()).collect::<Vec<_>>())
        .filter(|c| !c.is_empty());
    let point = Point {
        t: iso(now),
        load_pct: clamp_pct(if cpu > 0.0 { num(host, "load_1") / cpu * 100.0 } else { 0.0 }),
        mem_pct: clamp_pct(if total > 0.0 { num(host, "memory_used_bytes") / total * 100.0 } else { 0.0 }),
        load_1: num(host, "load_1"),
        max_core_pct: cores.as_ref().and_then(|c| c.iter().cloned().reduce(f64::max)).map(round1),
        cpu_per_core: cores.map(|c| c.into_iter().map(clamp_pct).collect()),
    };
    let snapshot = with_history(st, |s| {
        let series = s.series.entry(env.to_string()).or_default();
        if let Some(last) = series.last() {
            if now.timestamp_millis() - ts(last) < MIN_RECORD_INTERVAL_MS {
                return None;
            }
        }
        series.push(point);
        let cutoff = now.timestamp_millis() - RETENTION_MS;
        series.retain(|p| ts(p) >= cutoff);
        Some((s.path.clone(), serde_json::to_string(&s.series).unwrap_or_default()))
    });
    if let Some((path, body)) = snapshot {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, body) {
            tracing::debug!("infra history save failed: {e}");
        }
    }
}

async fn fetch_remote_history(st: &AppState, cfg: &EnvConfig, range: &str) -> Vec<Point> {
    let Some(ssh_target) = &cfg.ssh else { return vec![] };
    let key = format!("infra.remote-history:{}:{range}", cfg.id);
    if let Some(v) = st.cache_get(&key, Duration::from_secs(30)) {
        return serde_json::from_value(v).unwrap_or_default();
    }
    let path = shell_quote(&cfg.history_path);
    let Ok(stdout) = ssh::exec(ssh_target, &format!("test -f {path} && cat {path} || true"), None, SSH_TIMEOUT).await else {
        return vec![];
    };
    let since = chrono::Utc::now().timestamp_millis() - range_ms(range);
    let points: Vec<Point> = parse_history_jsonl(&stdout).into_iter().filter(|p| ts(p) >= since).collect();
    st.cache_put(&key, serde_json::to_value(&points).unwrap_or(Value::Null));
    points
}

/// Samples every configured VPS every 5 minutes while the app runs (best effort).
pub fn spawn_background_sampler(st: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(BACKGROUND_POLL);
        tick.tick().await;
        loop {
            tick.tick().await;
            for cfg in env_configs(&st).into_iter().filter(|c| c.ssh.is_some()) {
                if let Ok(host) = fetch_host_metrics(&st, &cfg).await {
                    record_sample(&st, cfg.id, &host);
                }
            }
        }
    });
}

// ---------- Backends ----------

static BACKEND_NAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)backend-\d+$").unwrap());
static VALID_CONTAINER: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^[-a-z0-9_.]+backend-[0-9]+$").unwrap());

fn parse_percent(raw: Option<&str>) -> Value {
    let Some(s) = raw.filter(|s| !s.is_empty()) else { return Value::Null };
    let cleaned = s.replacen('%', "", 1);
    let t = cleaned.trim();
    // parseFloat: longest numeric prefix.
    let end = t
        .char_indices()
        .take_while(|(i, c)| c.is_ascii_digit() || *c == '.' || (*i == 0 && (*c == '-' || *c == '+')))
        .count();
    match t[..end].parse::<f64>() {
        Ok(n) if n.is_finite() => json!(round1(n)),
        _ => Value::Null,
    }
}

/// Natural sort like `localeCompare(..., { numeric: true })` for `x-backend-2` vs `x-backend-10`.
fn natural_key(s: &str) -> Vec<(String, u64)> {
    let re = Regex::new(r"(\D*)(\d*)").unwrap();
    re.captures_iter(s)
        .filter(|c| !c[0].is_empty())
        .map(|c| (c[1].to_lowercase(), c[2].parse().unwrap_or(0)))
        .collect()
}

pub fn parse_backend_instances(host: Option<&Value>) -> Vec<Value> {
    let Some(host) = host else { return vec![] };
    let empty = vec![];
    let containers = host.get("containers").and_then(|v| v.as_array()).unwrap_or(&empty);
    let compose: Vec<&Value> = host
        .get("compose_ps")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty)
        .iter()
        .filter(|r| r["Service"] == json!("backend") || r["Name"].as_str().is_some_and(|n| BACKEND_NAME.is_match(n)))
        .collect();
    let mut names: BTreeSet<String> = BTreeSet::new();
    for r in &compose {
        if let Some(n) = r["Name"].as_str().filter(|n| !n.is_empty()) {
            names.insert(n.to_string());
        }
    }
    for r in containers {
        if let Some(n) = r["Name"].as_str().filter(|n| BACKEND_NAME.is_match(n)) {
            names.insert(n.to_string());
        }
    }
    let mut names: Vec<String> = names.into_iter().collect();
    names.sort_by_key(|n| natural_key(n));
    names
        .into_iter()
        .map(|name| {
            let c = compose.iter().find(|r| r["Name"].as_str() == Some(&name));
            let s = containers.iter().find(|r| r["Name"].as_str() == Some(&name));
            let field = |v: Option<&&Value>, k: &str| v.and_then(|x| x.get(k)).filter(|x| !x.is_null()).cloned();
            let sf = |k: &str| s.and_then(|x| x.get(k)).filter(|x| !x.is_null()).cloned();
            json!({
                "name": name,
                "container_id": sf("ID"),
                "status": field(c, "Status").or_else(|| field(c, "State")),
                "health": field(c, "Health"),
                "cpu_percent": parse_percent(s.and_then(|x| x["CPUPerc"].as_str())),
                "mem_usage": sf("MemUsage"),
                "mem_percent": parse_percent(s.and_then(|x| x["MemPerc"].as_str())),
            })
        })
        .collect()
}

pub fn compute_max_replicas(cpu: f64, mem_mb: f64) -> i64 {
    let by_ram = ((mem_mb - 2800.0) / 1024.0).floor();
    let by_cpu = (cpu - 1.5).floor().max(1.0);
    let mut m = by_ram.min(by_cpu);
    if !m.is_finite() || m < 1.0 {
        m = 1.0;
    }
    m.min(8.0) as i64
}

fn parse_capacity(stdout: &str) -> Option<Value> {
    let row: Value = serde_json::from_str(first_json_line(stdout)?).ok()?;
    let to_int = |k: &str, fb: i64| match row.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())) {
        Some(n) if n.is_finite() && n >= 0.0 => n.floor() as i64,
        _ => fb,
    };
    let flag = |k: &str| row[k] == json!(1) || row[k] == json!(true);
    Some(json!({
        "current_scale": to_int("current_scale", 1),
        "max_replicas": to_int("max_replicas", 1),
        "autoscale_enabled": flag("autoscale_enabled"),
        "redis_configured": flag("redis_configured"),
        "deploy_lock": flag("deploy_lock"),
    }))
}

async fn backends_summary(st: &AppState, cfg: &EnvConfig, mutations_allowed: bool) -> Value {
    let host = if cfg.ssh.is_some() { fetch_host_metrics(st, cfg).await.ok() } else { None };
    let mut instances = parse_backend_instances(host.as_ref());
    // `docker stats` lists every container on the host, including the other environment's.
    instances.retain(|r| cfg.owns_container(r["name"].as_str().unwrap_or_default()));
    let mut capacity = match &cfg.ssh {
        Some(t) => ssh::exec(t, &cfg.remote_script("read_backend_capacity.sh"), None, SSH_OPS_TIMEOUT)
            .await
            .ok()
            .and_then(|out| parse_capacity(&out)),
        None => None,
    };
    if capacity.is_none() {
        if let Some(h) = &host {
            let mem_mb = (num(h, "memory_total_bytes") / (1024.0 * 1024.0)).round();
            capacity = Some(json!({
                "current_scale": instances.len().max(1),
                "max_replicas": compute_max_replicas(num(h, "cpu_count"), mem_mb),
                "autoscale_enabled": false,
                "redis_configured": false,
                "deploy_lock": false,
            }));
        }
    }
    let cap = capacity.unwrap_or(Value::Null);
    json!({
        "env_id": cfg.id,
        "scale": cap.get("current_scale").cloned().unwrap_or(json!(instances.len().max(1))),
        "max_replicas": cap.get("max_replicas").cloned().unwrap_or(json!(1)),
        "autoscale_enabled": cap["autoscale_enabled"] == json!(true),
        "redis_configured": cap["redis_configured"] == json!(true),
        "deploy_lock": cap["deploy_lock"] == json!(true),
        "mutations_allowed": mutations_allowed,
        "instances": instances,
    })
}

// ---------- Handlers ----------

async fn collect_env(st: &AppState, cfg: EnvConfig) -> Value {
    let collected_at = iso(chrono::Utc::now());
    let (host, health, metrics) = tokio::join!(
        async {
            match cfg.ssh {
                Some(_) => Some(fetch_host_metrics(st, &cfg).await),
                None => None,
            }
        },
        async {
            match &cfg.health_url {
                Some(u) => Some(fetch_health(st, u).await),
                None => None,
            }
        },
        async {
            match (&cfg.metrics_url, &cfg.metrics_token) {
                (Some(u), Some(t)) => Some(fetch_app_metrics(st, u, t).await),
                _ => None,
            }
        },
    );
    let mut errors = Map::new();
    let mut unwrap = |k: &str, r: Option<Result<Value, String>>| match r {
        Some(Ok(v)) => v,
        Some(Err(e)) => {
            errors.insert(k.into(), json!(e));
            Value::Null
        }
        None => Value::Null,
    };
    let (host, api, app_metrics) = (unwrap("ssh", host), unwrap("health", health), unwrap("metrics", metrics));
    if !host.is_null() {
        record_sample(st, cfg.id, &host);
    }
    json!({
        "id": cfg.id,
        "label": cfg.label,
        "configured": cfg.configured(),
        "collected_at": collected_at,
        "errors": errors,
        "host": host,
        "api": api,
        "app_metrics": app_metrics,
    })
}

async fn overview(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    st.throttle("infra.overview", 6)?;
    let envs = futures_util::future::join_all(env_configs(&st).into_iter().map(|c| collect_env(&st, c))).await;
    Ok(Json(json!({ "environments": envs })))
}

async fn backends(State(st): State<AppState>, h: HeaderMap, Path(env_id): Path<String>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle("infra.backends", 12)?;
    let cfg = require_env(&st, parse_env_id(&env_id)?)?;
    Ok(Json(backends_summary(&st, &cfg, admin.role == DesktopRole::SuperAdmin).await))
}

fn i64_of(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(|x| x.as_i64()).unwrap_or(0)
}

async fn scale(st: AppState, h: HeaderMap, env_id: String, delta: i64) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, MUTATE).await?;
    st.throttle(if delta > 0 { "infra.scale-up" } else { "infra.scale-down" }, 3)?;
    let cfg = require_env(&st, parse_env_id(&env_id)?)?;
    let summary = backends_summary(&st, &cfg, true).await;
    let from = i64_of(&summary, "scale");
    let target = from + delta;
    let max = i64_of(&summary, "max_replicas");
    let Some(target_ssh) = &cfg.ssh else {
        return Err(ApiError::not_found("SSH not configured"));
    };
    if summary["deploy_lock"] == json!(true) {
        return Err(ApiError::conflict("Deploy in progress on VPS"));
    }
    if target < 1 || target > max {
        return Err(ApiError::conflict(format!("Scale must be between 1 and {max}")));
    }
    if target > 1 && summary["redis_configured"] != json!(true) {
        return Err(ApiError::conflict("REDIS_URL required before scaling above 1"));
    }
    let script = cfg.remote_script("scale_backend.sh");
    ssh::exec(target_ssh, &format!("{script} {target}"), None, SSH_OPS_TIMEOUT)
        .await
        .map_err(ApiError::internal)?;
    audit::record_detached(&st, &admin.id, "admin.infra.backend_scaled", "infrastructure", cfg.id,
        json!({ "env_id": cfg.id, "from_scale": from, "to_scale": target }));
    Ok(Json(backends_summary(&st, &cfg, true).await))
}

async fn scale_up(State(st): State<AppState>, h: HeaderMap, Path(env_id): Path<String>) -> ApiResult<Json<Value>> {
    scale(st, h, env_id, 1).await
}

async fn scale_down(State(st): State<AppState>, h: HeaderMap, Path(env_id): Path<String>) -> ApiResult<Json<Value>> {
    scale(st, h, env_id, -1).await
}

async fn restart(State(st): State<AppState>, h: HeaderMap, Path((env_id, container)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, MUTATE).await?;
    st.throttle("infra.restart", 3)?;
    let cfg = require_env(&st, parse_env_id(&env_id)?)?;
    let summary = backends_summary(&st, &cfg, true).await;
    let Some(target_ssh) = &cfg.ssh else {
        return Err(ApiError::not_found("SSH not configured"));
    };
    if !VALID_CONTAINER.is_match(&container) {
        return Err(ApiError::conflict("Invalid backend container name"));
    }
    if summary["deploy_lock"] == json!(true) {
        return Err(ApiError::conflict("Deploy in progress on VPS"));
    }
    let known = summary["instances"].as_array().is_some_and(|a| a.iter().any(|r| r["name"].as_str() == Some(&container)));
    if !known {
        return Err(ApiError::not_found("Backend instance not found"));
    }
    let script = cfg.remote_script("restart_backend_instance.sh");
    ssh::exec(target_ssh, &format!("{script} {}", shell_quote(&container)), None, SSH_OPS_TIMEOUT)
        .await
        .map_err(ApiError::internal)?;
    audit::record_detached(&st, &admin.id, "admin.infra.backend_restarted", "infrastructure", cfg.id,
        json!({ "env_id": cfg.id, "container_name": container }));
    Ok(Json(backends_summary(&st, &cfg, true).await))
}

async fn history(State(st): State<AppState>, h: HeaderMap, Path(env_id): Path<String>, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    st.throttle("infra.history", 30)?;
    let env = parse_env_id(&env_id)?;
    let range = q.get("range").map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or("24h").to_string();
    if !["1h", "24h", "2w", "1m"].contains(&range.as_str()) {
        return Err(ApiError::bad_request("range must be one of: 1h, 24h, 2w, 1m"));
    }
    let cfg = env_configs(&st).into_iter().find(|c| c.id == env);
    let remote = match &cfg {
        Some(c) => fetch_remote_history(&st, c, &range).await,
        None => vec![],
    };
    let since = chrono::Utc::now().timestamp_millis() - range_ms(&range);
    let local: Vec<Point> = with_history(&st, |s| s.series.get(env).cloned().unwrap_or_default())
        .into_iter()
        .filter(|p| ts(p) >= since)
        .collect();
    let remote: Vec<Point> = remote.into_iter().filter(|p| ts(p) >= since).collect();
    let source = match (remote.len(), local.len()) {
        (0, _) => "local",
        (_, 0) => "vps",
        _ => "mixed",
    };
    let points: Vec<Value> = downsample(merge_series(remote, local), bucket_ms(&range), MAX_POINTS)
        .into_iter()
        .map(|p| {
            let mut v = serde_json::to_value(&p).unwrap_or(Value::Null);
            if let Some(m) = v.as_object_mut() {
                m.remove("load_1");
            }
            v
        })
        .collect();
    Ok(Json(json!({
        "env_id": env,
        "range": range,
        "coverage_from": points.first().map(|p| p["t"].clone()),
        "coverage_to": points.last().map(|p| p["t"].clone()),
        "points": points,
        "history_source": source,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environments_on_one_host_stay_separate() {
        let staging = EnvConfig {
            id: "staging",
            label: "Staging",
            ssh: None,
            health_url: None,
            metrics_url: None,
            metrics_token: None,
            history_path: String::new(),
            deploy_root: "/srv/jobbie-staging".into(),
            compose_project: "jobbie-staging",
            deploy_lock: "/var/lib/jobbie/staging-deploy.lock",
        };
        assert!(staging.owns_container("jobbie-staging-backend-1"));
        assert!(!staging.owns_container("nestjs-typesense-backend-1"));
        assert!(!staging.owns_container("jobbie-staging-redis-1"));
        let cmd = staging.remote_script("scale_backend.sh");
        assert!(cmd.starts_with("sudo -n env DEPLOY_ROOT="));
        assert!(cmd.contains("COMPOSE_PROJECT=jobbie-staging "));
        assert!(cmd.contains("/srv/jobbie-staging/scripts/scale_backend.sh"));
        assert!(!cmd.contains("nestjs-typesense"));
    }

    #[test]
    fn prometheus() {
        let v = parse_prometheus("# HELP x\nprocess_resident_memory_bytes 1024\njobbie_http_requests_total{route=\"/a\"} 3\njobbie_http_requests_total{route=\"/b\"} 4\n");
        assert_eq!(v["rss_bytes"], json!(1024.0));
        assert_eq!(v["http_requests_total"], json!(7.0));
        assert!(v.get("heap_used_bytes").is_none());
    }

    #[test]
    fn prometheus_queue_counts() {
        let v = parse_prometheus(
            "jobbie_bull_queue_jobs{queue=\"background\",state=\"waiting\"} 12\n\
             jobbie_bull_queue_jobs{queue=\"background\",state=\"failed\"} 2\n\
             jobbie_bull_queue_jobs{queue=\"background\",state=\"completed\"} 900\n",
        );
        assert_eq!(v["queue_waiting"], json!(12.0));
        assert_eq!(v["queue_failed"], json!(2.0));
        assert!(v.get("queue_completed").is_none());
    }

    #[test]
    fn backends_sorted_and_parsed() {
        let host = json!({
            "containers": [
                { "Name": "app-backend-10", "ID": "b", "CPUPerc": "12.34%", "MemPerc": "5%" },
                { "Name": "app-backend-2", "ID": "a", "CPUPerc": "--" },
                { "Name": "redis" },
            ],
            "compose_ps": [{ "Name": "app-backend-2", "Service": "backend", "State": "running", "Health": "healthy" }],
        });
        let rows = parse_backend_instances(Some(&host));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["name"], "app-backend-2");
        assert_eq!(rows[0]["status"], "running");
        assert_eq!(rows[0]["cpu_percent"], Value::Null);
        assert_eq!(rows[1]["cpu_percent"], json!(12.3));
        assert!(VALID_CONTAINER.is_match("app-backend-2"));
        assert!(!VALID_CONTAINER.is_match("app-backend-2; rm -rf /"));
    }

    #[test]
    fn capacity_and_replicas() {
        assert_eq!(compute_max_replicas(4.0, 8192.0), 2);
        assert_eq!(compute_max_replicas(1.0, 1024.0), 1);
        assert_eq!(compute_max_replicas(32.0, 65536.0), 8);
        let c = parse_capacity("noise\n{\"current_scale\":2,\"max_replicas\":\"3\",\"deploy_lock\":1}\n").unwrap();
        assert_eq!(c["current_scale"], 2);
        assert_eq!(c["max_replicas"], 3);
        assert_eq!(c["deploy_lock"], true);
    }

    #[test]
    fn history_merge_and_downsample() {
        let jsonl = "{\"t\":\"2026-12-01T00:00:00.000Z\",\"load_pct\":150,\"mem_pct\":20,\"load_1\":1}\nbad\n";
        let pts = parse_history_jsonl(jsonl);
        assert_eq!(pts.len(), 1);
        assert_eq!(pts[0].load_pct, 100.0);
        let mk = |i: i64| Point {
            t: iso(chrono::DateTime::from_timestamp_millis(1_700_000_000_000 + i * 60_000).unwrap()),
            load_pct: 10.0,
            mem_pct: 20.0,
            load_1: 1.0,
            max_core_pct: None,
            cpu_per_core: Some(vec![10.0, 30.0]),
        };
        let many: Vec<Point> = (0..1000).map(mk).collect();
        let ds = downsample(many, 5 * 60_000, 240);
        assert!(ds.len() <= 240);
        assert_eq!(ds[0].cpu_per_core.as_deref(), Some(&[10.0, 30.0][..]));
        let merged = merge_series(vec![mk(1)], vec![mk(1), mk(0)]);
        assert_eq!(merged.len(), 2);
    }
}
