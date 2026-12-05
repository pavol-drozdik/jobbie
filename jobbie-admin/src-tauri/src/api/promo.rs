//! `admin/promo-campaigns` — campaign CRUD, simulator, redemptions, unique code pools.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, patch};
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::audit::{self, now_iso};
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::{rows, Row};
use crate::util::{body_obj, str_or_empty, uuid_param, Q, V};

const READ: Access = Access::admin(&[Scope::Billing]);
const WRITE: Access = Access::admin(&[Scope::Billing]).recent();

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/promo-campaigns/catalog", get(catalog))
        .route("/admin/promo-campaigns", get(list).post(create))
        .route("/admin/promo-campaigns/simulate", axum::routing::post(simulate))
        .route("/admin/promo-campaigns/{id}/redemptions", get(redemptions))
        .route("/admin/promo-campaigns/{id}/codes/generate", axum::routing::post(generate_codes))
        .route("/admin/promo-campaigns/{id}/codes/export", get(export_codes))
        .route("/admin/promo-campaigns/{id}/codes/{code_id}", patch(patch_code))
        .route("/admin/promo-campaigns/{id}/codes", get(list_codes))
        .route("/admin/promo-campaigns/{id}", patch(update))
}

fn normalize_code(c: &str) -> String {
    c.trim().to_uppercase()
}

// ---------- DTO validation (class-validator rules; whitelist like ValidationPipe) ----------

const CREATE_KEYS: &[&str] = &[
    "code",
    "name",
    "enabled",
    "max_redemptions",
    "starts_at",
    "ends_at",
    "reward_type",
    "reward_credits",
    "reward_percent",
    "reward_amount_cents",
    "discount_kind",
    "reward_all_credit_packs",
    "reward_credit_pack_slugs",
    "reward_all_subscription_plans",
    "reward_subscription_plan_slugs",
    "subscription_discount_duration",
    "subscription_discount_duration_months",
    "code_mode",
    "require_new_account",
    "new_account_max_hours",
    "require_first_publish",
    "require_promo_code",
    "eligible_profile_role",
    "require_no_prior_subscription",
    "require_no_published_offer",
];

const REWARD_TYPES: &[&str] = &["free_credits", "credit_pack_discount", "subscription_discount"];

fn whitelist(m: &Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    m.iter()
        .filter(|(k, _)| keys.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

fn opt_str_array(v: &mut V, m: &Map<String, Value>, key: &str) {
    match m.get(key) {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            if a.iter().any(|x| !x.is_string()) {
                v.err(format!("each value in {key} must be a string"));
            }
        }
        Some(_) => v.err(format!("{key} must be an array")),
    }
}

/// Shared optional fields of create + update DTOs.
fn validate_common_optional(v: &mut V, m: &Map<String, Value>) {
    v.opt_bool(m, "enabled");
    if m.get("max_redemptions").map_or(false, |x| !x.is_null()) {
        v.opt_int(m, "max_redemptions", 1, i64::MAX);
    }
    v.opt_iso_date(m, "starts_at");
    v.opt_iso_date(m, "ends_at");
    v.opt_bool(m, "reward_all_credit_packs");
    opt_str_array(v, m, "reward_credit_pack_slugs");
    v.opt_bool(m, "reward_all_subscription_plans");
    opt_str_array(v, m, "reward_subscription_plan_slugs");
    v.opt_enum(m, "code_mode", &["shared", "unique_pool"]);
    v.opt_bool(m, "require_new_account");
    v.opt_int(m, "new_account_max_hours", 1, 8760);
    v.opt_bool(m, "require_first_publish");
    v.opt_bool(m, "require_promo_code");
    v.opt_enum(m, "eligible_profile_role", &["both", "company", "individual"]);
    v.opt_bool(m, "require_no_prior_subscription");
    v.opt_bool(m, "require_no_published_offer");
}

fn required_int(v: &mut V, m: &Map<String, Value>, key: &str, min: i64, max: i64) {
    if m.get(key).map_or(true, |x| x.is_null()) {
        v.err(format!("{key} must not be greater than {max}"));
        v.err(format!("{key} must not be less than {min}"));
        v.err(format!("{key} must be an integer number"));
    } else {
        v.opt_int(m, key, min, max);
    }
}

fn required_enum(v: &mut V, m: &Map<String, Value>, key: &str, allowed: &[&str]) {
    match m.get(key) {
        Some(Value::String(s)) if allowed.contains(&s.as_str()) => {}
        _ => v.err(format!("{key} must be one of the following values: {}", allowed.join(", "))),
    }
}

pub fn validate_create(m: &Map<String, Value>) -> ApiResult<Map<String, Value>> {
    let mut v = V::new();
    v.req_str(m, "code", 1, 64);
    v.req_str(m, "name", 0, 120);
    required_enum(&mut v, m, "reward_type", REWARD_TYPES);
    validate_common_optional(&mut v, m);
    let rt = m.get("reward_type").and_then(|x| x.as_str()).unwrap_or("");
    let kind = m.get("discount_kind").and_then(|x| x.as_str());
    if rt == "free_credits" {
        required_int(&mut v, m, "reward_credits", 1, 500);
    }
    if rt != "free_credits" {
        if kind.unwrap_or("percent") == "percent" {
            required_int(&mut v, m, "reward_percent", 1, 100);
        }
        if kind == Some("amount_off") {
            required_int(&mut v, m, "reward_amount_cents", 1, 50000);
        }
        required_enum(&mut v, m, "discount_kind", &["percent", "amount_off"]);
    }
    if rt == "subscription_discount" {
        required_enum(&mut v, m, "subscription_discount_duration", &["once", "forever", "repeating"]);
        if m.get("subscription_discount_duration").and_then(|x| x.as_str()) == Some("repeating") {
            required_int(&mut v, m, "subscription_discount_duration_months", 1, 36);
        }
    }
    v.finish()?;
    Ok(whitelist(m, CREATE_KEYS))
}

pub fn validate_update(m: &Map<String, Value>) -> ApiResult<Map<String, Value>> {
    let mut v = V::new();
    if m.get("code").map_or(false, |x| !x.is_null()) {
        v.req_str(m, "code", 1, 64);
    }
    v.opt_str(m, "name", 120);
    v.opt_enum(m, "reward_type", REWARD_TYPES);
    v.opt_int(m, "reward_credits", 1, 500);
    v.opt_int(m, "reward_percent", 1, 100);
    v.opt_int(m, "reward_amount_cents", 1, 50000);
    v.opt_enum(m, "discount_kind", &["percent", "amount_off"]);
    v.opt_enum(m, "subscription_discount_duration", &["once", "forever", "repeating"]);
    v.opt_int(m, "subscription_discount_duration_months", 1, 36);
    v.opt_bool(m, "archived");
    validate_common_optional(&mut v, m);
    v.finish()?;
    let mut keys = CREATE_KEYS.to_vec();
    keys.push("archived");
    Ok(whitelist(m, &keys))
}

/// `assertRewardShape` (service-level business rules).
fn assert_reward_shape(d: &Map<String, Value>) -> ApiResult<()> {
    let s = |k: &str| d.get(k).and_then(|v| v.as_str()).map(String::from);
    let truthy = |k: &str| match d.get(k) {
        None | Some(Value::Null) => false,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(x)) => !x.is_empty(),
        Some(_) => true,
    };
    let Some(rt) = s("reward_type") else { return Ok(()) };
    if rt == "free_credits" && !truthy("reward_credits") {
        return Err(ApiError::bad_request("reward_credits is required."));
    }
    if rt != "free_credits" {
        let kind = s("discount_kind").unwrap_or_else(|| "percent".into());
        if kind == "percent" && !truthy("reward_percent") {
            return Err(ApiError::bad_request("reward_percent is required."));
        }
        if kind == "amount_off" && !truthy("reward_amount_cents") {
            return Err(ApiError::bad_request("reward_amount_cents is required."));
        }
    }
    if rt == "subscription_discount" && !truthy("subscription_discount_duration") {
        return Err(ApiError::bad_request("subscription_discount_duration is required."));
    }
    if s("subscription_discount_duration").as_deref() == Some("repeating") && !truthy("subscription_discount_duration_months") {
        return Err(ApiError::bad_request(
            "subscription_discount_duration_months is required for repeating duration.",
        ));
    }
    if d.get("require_promo_code") == Some(&Value::Bool(false)) {
        return Err(ApiError::bad_request("require_promo_code must be true."));
    }
    if rt != "free_credits" && d.get("require_first_publish") == Some(&Value::Bool(true)) {
        return Err(ApiError::bad_request("require_first_publish applies only to free_credits campaigns."));
    }
    if truthy("require_no_prior_subscription") && rt != "subscription_discount" {
        return Err(ApiError::bad_request(
            "require_no_prior_subscription applies only to subscription_discount campaigns.",
        ));
    }
    if truthy("require_no_published_offer") && rt == "free_credits" {
        return Err(ApiError::bad_request(
            "require_no_published_offer applies only to checkout discount campaigns.",
        ));
    }
    Ok(())
}

fn num_or_null(v: Option<&Value>) -> Value {
    match v {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Number(n)) => Value::Number(n.clone()),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().map(|f| json!(f)).unwrap_or(Value::Null),
        Some(other) => other.clone(),
    }
}

/// `resolveDiscountFields` → (discount_kind, reward_percent, reward_amount_cents).
pub fn resolve_discount(d: &Map<String, Value>, reward_type: &str) -> (Value, Value, Value) {
    if reward_type == "free_credits" {
        return (Value::Null, Value::Null, Value::Null);
    }
    if d.get("discount_kind").and_then(|v| v.as_str()) == Some("amount_off") {
        (json!("amount_off"), Value::Null, num_or_null(d.get("reward_amount_cents")))
    } else {
        (json!("percent"), num_or_null(d.get("reward_percent")), Value::Null)
    }
}

// ---------- Simulator (mirror of backend PromoCampaignService eligibility) ----------

#[derive(Debug, Clone)]
pub struct SimCampaign {
    code: String,
    enabled: bool,
    max_redemptions: Option<f64>,
    redemption_count: i64,
    starts_at: Option<String>,
    ends_at: Option<String>,
    archived_at: Option<String>,
    reward_type: String,
    reward_all_credit_packs: bool,
    reward_credit_pack_slugs: Vec<String>,
    reward_all_subscription_plans: bool,
    reward_subscription_plan_slugs: Vec<String>,
    require_new_account: bool,
    new_account_max_hours: f64,
    require_first_publish: bool,
    require_promo_code: bool,
    eligible_profile_role: String,
    require_no_prior_subscription: bool,
    require_no_published_offer: bool,
    code_mode: String,
}

fn str_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn js_number_of(v: Option<&Value>, default: f64) -> f64 {
    match v {
        None | Some(Value::Null) => default,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => {
            if s.trim().is_empty() {
                0.0
            } else {
                s.trim().parse().unwrap_or(f64::NAN)
            }
        }
        Some(Value::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Some(_) => f64::NAN,
    }
}

fn opt_nonnull_str(d: &Map<String, Value>, k: &str) -> Option<String> {
    d.get(k).and_then(|v| v.as_str()).map(String::from)
}

pub fn draft_to_sim(d: &Map<String, Value>, redemption_count: i64) -> SimCampaign {
    SimCampaign {
        code: d.get("code").map(|v| if v.is_null() { String::new() } else { crate::util::js_string(v) }).unwrap_or_default(),
        enabled: d.get("enabled") != Some(&Value::Bool(false)),
        max_redemptions: match d.get("max_redemptions") {
            None | Some(Value::Null) => None,
            v => Some(js_number_of(v, f64::NAN)),
        },
        redemption_count,
        starts_at: opt_nonnull_str(d, "starts_at").filter(|s| !s.is_empty()),
        ends_at: opt_nonnull_str(d, "ends_at").filter(|s| !s.is_empty()),
        archived_at: opt_nonnull_str(d, "archived_at").filter(|s| !s.is_empty()),
        reward_type: opt_nonnull_str(d, "reward_type").unwrap_or_default(),
        reward_all_credit_packs: d.get("reward_all_credit_packs") != Some(&Value::Bool(false)),
        reward_credit_pack_slugs: str_list(d.get("reward_credit_pack_slugs")),
        reward_all_subscription_plans: d.get("reward_all_subscription_plans") != Some(&Value::Bool(false)),
        reward_subscription_plan_slugs: str_list(d.get("reward_subscription_plan_slugs")),
        require_new_account: d.get("require_new_account") == Some(&Value::Bool(true)),
        new_account_max_hours: js_number_of(d.get("new_account_max_hours"), 48.0),
        require_first_publish: d.get("require_first_publish") == Some(&Value::Bool(true)),
        require_promo_code: d.get("require_promo_code") != Some(&Value::Bool(false)),
        eligible_profile_role: opt_nonnull_str(d, "eligible_profile_role").unwrap_or_else(|| "both".into()),
        require_no_prior_subscription: d.get("require_no_prior_subscription") == Some(&Value::Bool(true)),
        require_no_published_offer: d.get("require_no_published_offer") == Some(&Value::Bool(true)),
        code_mode: opt_nonnull_str(d, "code_mode").unwrap_or_else(|| "shared".into()),
    }
}

#[derive(Debug, Default, Clone)]
pub struct Scenario {
    pub context: String,
    pub code: Option<String>,
    pub account_age_hours: Option<i64>,
    pub has_published: Option<bool>,
    pub pack_slug: Option<String>,
    pub plan_slug: Option<String>,
    pub already_redeemed: Option<bool>,
    pub profile_role: Option<String>,
    pub has_prior_subscription: Option<bool>,
    pub pool_code_available: Option<bool>,
}

fn schedule_ok(c: &SimCampaign, now_ms: i64) -> bool {
    if c.archived_at.is_some() || !c.enabled {
        return false;
    }
    let ms = |s: &str| crate::util::parse_iso(s).map(|d| d.timestamp_millis());
    if let Some(s) = &c.starts_at {
        if ms(s).map_or(false, |t| t > now_ms) {
            return false;
        }
    }
    if let Some(e) = &c.ends_at {
        if ms(e).map_or(false, |t| t <= now_ms) {
            return false;
        }
    }
    if let Some(max) = c.max_redemptions {
        if (c.redemption_count as f64) >= max {
            return false;
        }
    }
    true
}

pub fn simulate_eligibility(c: &SimCampaign, s: &Scenario, now_ms: i64) -> Value {
    let mut reasons: Vec<&str> = vec![];
    let code = s.code.as_ref().map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    let exhausted = c.max_redemptions.map_or(false, |m| (c.redemption_count as f64) >= m);
    if !schedule_ok(c, now_ms) {
        reasons.push(if exhausted { "exhausted" } else { "inactive" });
    }
    let same = |x: &str| normalize_code(x) == normalize_code(&c.code);
    if c.code_mode == "unique_pool" {
        if c.require_promo_code {
            match &code {
                None => reasons.push("promo_code_required"),
                Some(x) if same(x) => reasons.push("pool_code_invalid"),
                Some(_) if !s.pool_code_available.unwrap_or(false) => reasons.push("pool_code_exhausted"),
                _ => {}
            }
        } else if let Some(x) = &code {
            if same(x) {
                reasons.push("pool_code_invalid");
            } else if !s.pool_code_available.unwrap_or(false) {
                reasons.push("pool_code_exhausted");
            }
        }
    } else if c.require_promo_code {
        match &code {
            None => reasons.push("promo_code_required"),
            Some(x) if !same(x) => reasons.push("invalid_code"),
            _ => {}
        }
    } else if let Some(x) = &code {
        if !same(x) {
            reasons.push("invalid_code");
        }
    }
    match s.context.as_str() {
        "signup" | "first_publish" => {
            if c.reward_type != "free_credits" {
                reasons.push("wrong_reward_type");
            }
        }
        "credit_checkout" => {
            if c.reward_type != "credit_pack_discount" {
                reasons.push("wrong_reward_type");
            } else if let Some(p) = s.pack_slug.as_ref().filter(|p| !p.is_empty()) {
                if !c.reward_all_credit_packs && !c.reward_credit_pack_slugs.contains(p) {
                    reasons.push("pack_not_eligible");
                }
            }
        }
        "subscription_checkout" => {
            if c.reward_type != "subscription_discount" {
                reasons.push("wrong_reward_type");
            } else if let Some(p) = s.plan_slug.as_ref().filter(|p| !p.is_empty()) {
                if !c.reward_all_subscription_plans && !c.reward_subscription_plan_slugs.contains(p) {
                    reasons.push("plan_not_eligible");
                }
            }
        }
        _ => {}
    }
    if s.already_redeemed.unwrap_or(false) {
        reasons.push("already_redeemed");
    }
    if c.require_new_account {
        match s.account_age_hours {
            Some(h) if (h as f64) <= c.new_account_max_hours => {}
            _ => reasons.push("account_too_old"),
        }
    }
    if c.require_first_publish && !s.has_published.unwrap_or(false) {
        reasons.push("first_publish_required");
    }
    if c.eligible_profile_role != "both" {
        if let Some(r) = s.profile_role.as_ref().filter(|r| !r.is_empty()) {
            if *r != c.eligible_profile_role {
                reasons.push("wrong_profile_role");
            }
        }
    }
    if c.require_no_prior_subscription && s.context == "subscription_checkout" && s.has_prior_subscription.unwrap_or(false) {
        reasons.push("prior_subscription");
    }
    if c.require_no_published_offer
        && (s.context == "credit_checkout" || s.context == "subscription_checkout")
        && s.has_published.unwrap_or(false)
    {
        reasons.push("prior_published_offer");
    }
    let mut seen = HashSet::new();
    let unique: Vec<&str> = reasons.into_iter().filter(|r| seen.insert(*r)).collect();
    json!({ "valid": unique.is_empty(), "reasons": unique })
}

fn parse_scenario(m: &Map<String, Value>) -> ApiResult<Scenario> {
    let Some(Value::Object(sc)) = m.get("scenario") else {
        return Err(ApiError::validation(vec![
            "nested property scenario must be either object or array".into(),
        ]));
    };
    let mut v = V::new();
    let context = match sc.get("context") {
        Some(Value::String(s)) if ["signup", "first_publish", "credit_checkout", "subscription_checkout"].contains(&s.as_str()) => s.clone(),
        _ => {
            v.err("scenario.context must be one of the following values: signup, first_publish, credit_checkout, subscription_checkout");
            String::new()
        }
    };
    let s = Scenario {
        context,
        code: v.opt_str(sc, "code", 64),
        account_age_hours: v.opt_int(sc, "account_age_hours", 0, 87600),
        has_published: v.opt_bool(sc, "has_published"),
        pack_slug: v.opt_str(sc, "pack_slug", 64),
        plan_slug: v.opt_str(sc, "plan_slug", 64),
        already_redeemed: v.opt_bool(sc, "already_redeemed"),
        profile_role: v.opt_enum(sc, "profile_role", &["company", "individual"]),
        has_prior_subscription: v.opt_bool(sc, "has_prior_subscription"),
        pool_code_available: v.opt_bool(sc, "pool_code_available"),
    };
    v.opt_str(m, "campaign_id", usize::MAX);
    v.finish()?;
    Ok(s)
}

// ---------- Handlers ----------

async fn catalog(State(st): State<AppState>, h: HeaderMap) -> ApiResult<Json<Value>> {
    authorize(&st, &h, READ).await?;
    let packs = st
        .supabase
        .from("credit_packs")
        .select("slug, name_sk, credits")
        .eq("active", true)
        .neq("slug", "agentura")
        .order("sort_order", true);
    let plans = st
        .supabase
        .from("subscription_plans")
        .select("slug, name_sk")
        .eq("active", true)
        .order("sort_order", true);
    let (p, s) = tokio::join!(packs.execute(), plans.execute());
    let arr = |r: Result<crate::supabase::PgResponse, crate::supabase::PgError>| match r {
        Ok(r) if r.data.is_array() => r.data,
        _ => json!([]),
    };
    Ok(Json(json!({ "credit_packs": arr(p), "subscription_plans": arr(s) })))
}

async fn list(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, READ).await?;
    let include_archived = matches!(q.get("include_archived").map(|s| s.as_str()), Some("1" | "true"));
    let mut query = st.supabase.from("promo_campaigns").select("*").order("created_at", false);
    if !include_archived {
        query = query.is("archived_at", "null");
    }
    let data = query.execute().await.map_err(|e| ApiError::unavailable(e.message))?.data;
    let items = rows(&data);
    let is_pool = |c: &Value| c.str_("code_mode").unwrap_or_else(|| "shared".into()) == "unique_pool";
    let pool_ids: Vec<String> = items.iter().filter(|c| is_pool(c)).map(|c| str_or_empty(c, "id")).collect();
    let mut stats: HashMap<String, (i64, i64)> = HashMap::new();
    if !pool_ids.is_empty() {
        let codes = st
            .supabase
            .from("promo_campaign_codes")
            .select("campaign_id, status")
            .in_("campaign_id", &pool_ids)
            .execute()
            .await
            .map_err(|e| ApiError::unavailable(e.message))?
            .data;
        for r in rows(&codes) {
            let e = stats.entry(str_or_empty(&r, "campaign_id")).or_insert((0, 0));
            match r.str_("status").as_deref() {
                Some("available") => e.0 += 1,
                Some("redeemed") => e.1 += 1,
                _ => {}
            }
        }
    }
    let enriched: Vec<Value> = items
        .into_iter()
        .map(|mut c| {
            if is_pool(&c) {
                let (a, r) = stats.get(&str_or_empty(&c, "id")).cloned().unwrap_or((0, 0));
                c["pool_available"] = json!(a);
                c["pool_redeemed"] = json!(r);
            }
            c
        })
        .collect();
    Ok(Json(json!({ "items": enriched })))
}

async fn create(State(st): State<AppState>, h: HeaderMap, body: Option<Json<Value>>) -> ApiResult<(StatusCode, Json<Value>)> {
    let admin = authorize(&st, &h, WRITE).await?;
    st.throttle("promo.create", 20)?;
    let dto = validate_create(&body_obj(body))?;
    assert_reward_shape(&dto)?;
    let rt = dto.get("reward_type").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let (kind, pct, amt) = resolve_discount(&dto, &rt);
    let g = |k: &str| dto.get(k).cloned().unwrap_or(Value::Null);
    let or = |k: &str, d: Value| match dto.get(k) {
        None | Some(Value::Null) => d,
        Some(v) => v.clone(),
    };
    let duration = dto.get("subscription_discount_duration").and_then(|v| v.as_str());
    let row = json!({
        "code": normalize_code(dto.get("code").and_then(|v| v.as_str()).unwrap_or("")),
        "name": dto.get("name").and_then(|v| v.as_str()).unwrap_or("").trim(),
        "enabled": or("enabled", json!(false)),
        "max_redemptions": g("max_redemptions"),
        "starts_at": g("starts_at"),
        "ends_at": g("ends_at"),
        "reward_type": rt,
        "reward_credits": if rt == "free_credits" { g("reward_credits") } else { Value::Null },
        "reward_percent": pct,
        "discount_kind": kind,
        "reward_amount_cents": amt,
        "reward_all_credit_packs": or("reward_all_credit_packs", json!(true)),
        "reward_credit_pack_slugs": or("reward_credit_pack_slugs", json!([])),
        "reward_all_subscription_plans": or("reward_all_subscription_plans", json!(true)),
        "reward_subscription_plan_slugs": or("reward_subscription_plan_slugs", json!([])),
        "subscription_discount_duration": if rt == "subscription_discount" { g("subscription_discount_duration") } else { Value::Null },
        "subscription_discount_duration_months": if rt == "subscription_discount" && duration == Some("repeating") { g("subscription_discount_duration_months") } else { Value::Null },
        "require_new_account": or("require_new_account", json!(false)),
        "new_account_max_hours": or("new_account_max_hours", json!(48)),
        "require_first_publish": or("require_first_publish", json!(false)),
        "require_promo_code": or("require_promo_code", json!(true)),
        "eligible_profile_role": or("eligible_profile_role", json!("both")),
        "require_no_prior_subscription": or("require_no_prior_subscription", json!(false)),
        "require_no_published_offer": or("require_no_published_offer", json!(false)),
        "code_mode": or("code_mode", json!("shared")),
    });
    let campaign = st
        .supabase
        .from("promo_campaigns")
        .insert(row)
        .select("*")
        .single()
        .execute()
        .await
        .map_err(|e| {
            if e.code == "23505" {
                ApiError::bad_request("Promo kód už existuje.")
            } else {
                ApiError::unavailable(e.message)
            }
        })?
        .data;
    audit::record_detached(
        &st,
        &admin.id,
        "admin.promo_campaign.created",
        "promo_campaign",
        &str_or_empty(&campaign, "id"),
        json!({ "code": campaign.get("code"), "reward_type": campaign.get("reward_type") }),
    );
    Ok((StatusCode::CREATED, Json(campaign)))
}

const UPDATE_EXISTING_COLS: &str = "redemption_count, reward_type, stripe_coupon_id, reward_credits, reward_percent, reward_amount_cents, discount_kind, subscription_discount_duration, subscription_discount_duration_months, require_first_publish, require_promo_code, require_no_prior_subscription, require_no_published_offer";

const SHAPE_KEYS: &[&str] = &[
    "reward_type",
    "reward_credits",
    "reward_percent",
    "reward_amount_cents",
    "discount_kind",
    "subscription_discount_duration",
    "subscription_discount_duration_months",
    "require_first_publish",
    "require_promo_code",
    "require_no_prior_subscription",
    "require_no_published_offer",
];

async fn delete_stripe_coupon(st: &AppState, coupon_id: Option<String>) {
    let Some(id) = coupon_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else { return };
    let Some(key) = st.config.get("STRIPE_SECRET_KEY") else {
        tracing::warn!("STRIPE_SECRET_KEY not set — skipping coupon delete");
        return;
    };
    let url = format!("https://api.stripe.com/v1/coupons/{}", urlencoding::encode(&id));
    match st.supabase.http().delete(url).bearer_auth(key).send().await {
        Ok(r) if !r.status().is_success() => {
            let status = r.status();
            let body = r.text().await.unwrap_or_default();
            tracing::warn!("Stripe coupon delete {id} failed: {status} {}", body.chars().take(200).collect::<String>());
        }
        Err(e) => tracing::warn!("Stripe coupon delete {id} error: {e}"),
        _ => {}
    }
}

async fn update(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, WRITE).await?;
    let id = uuid_param(&id)?;
    st.throttle("promo.update", 20)?;
    let dto = validate_update(&body_obj(body))?;
    let existing = st
        .supabase
        .from("promo_campaigns")
        .select(UPDATE_EXISTING_COLS)
        .eq("id", &id)
        .maybe_single()
        .execute()
        .await
        .map_err(|e| ApiError::unavailable(e.message))?
        .data;
    if existing.is_null() {
        return Err(ApiError::bad_request("Campaign not found."));
    }
    let redemption_count = existing.i64_("redemption_count").unwrap_or(0);
    if let Some(max) = dto.get("max_redemptions").and_then(|v| v.as_f64()) {
        if max < redemption_count as f64 {
            return Err(ApiError::bad_request("max_redemptions cannot be below current redemption_count."));
        }
    }
    let present = |k: &str| dto.contains_key(k);
    // `dto.x ?? existing.x`
    let coalesce = |k: &str| match dto.get(k) {
        None | Some(Value::Null) => existing.get(k).cloned().unwrap_or(Value::Null),
        Some(v) => v.clone(),
    };
    let reward_type = match coalesce("reward_type") {
        Value::String(s) => Some(s),
        _ => None,
    };
    if SHAPE_KEYS.iter().any(|k| present(k)) {
        let mut shape = Map::new();
        for k in SHAPE_KEYS {
            shape.insert((*k).to_string(), coalesce(k));
        }
        shape.insert("reward_type".into(), reward_type.clone().map(Value::String).unwrap_or(Value::Null));
        assert_reward_shape(&shape)?;
    }
    let mut patch = dto.clone();
    if let Some(Value::String(c)) = dto.get("code") {
        if !c.is_empty() {
            patch.insert("code".into(), json!(normalize_code(c)));
        }
    }
    match dto.get("archived") {
        Some(Value::Bool(true)) => {
            let coupon = existing.str_("stripe_coupon_id");
            let st2 = st.clone();
            tokio::spawn(async move { delete_stripe_coupon(&st2, coupon).await });
            patch.insert("stripe_coupon_id".into(), Value::Null);
            patch.insert("archived_at".into(), json!(now_iso()));
            patch.insert("enabled".into(), json!(false));
            patch.remove("archived");
        }
        Some(Value::Bool(false)) => {
            patch.insert("archived_at".into(), Value::Null);
            patch.remove("archived");
        }
        _ => {
            patch.remove("archived");
        }
    }
    let nn = |k: &str| dto.get(k).map_or(false, |v| !v.is_null());
    if let Some(rt) = &reward_type {
        if nn("discount_kind") || nn("reward_percent") || nn("reward_amount_cents") {
            let (kind, pct, amt) = resolve_discount(&patch, rt);
            patch.insert("discount_kind".into(), kind);
            patch.insert("reward_percent".into(), pct);
            patch.insert("reward_amount_cents".into(), amt);
        }
    }
    if let Some(d) = dto.get("subscription_discount_duration").and_then(|v| v.as_str()) {
        if !d.is_empty() && d != "repeating" {
            patch.insert("subscription_discount_duration_months".into(), Value::Null);
        }
    }
    let campaign = st
        .supabase
        .from("promo_campaigns")
        .update(Value::Object(patch))
        .eq("id", &id)
        .select("*")
        .single()
        .execute()
        .await
        .map_err(|e| ApiError::unavailable(e.message))?
        .data;
    audit::record_detached(
        &st,
        &admin.id,
        "admin.promo_campaign.updated",
        "promo_campaign",
        &id,
        json!({ "patch": Value::Object(dto) }),
    );
    Ok(Json(campaign))
}

async fn simulate(State(st): State<AppState>, h: HeaderMap, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, READ).await?;
    st.throttle("promo.simulate", 60)?;
    let m = body_obj(body);
    let scenario = parse_scenario(&m)?;
    let campaign_obj = match m.get("campaign") {
        Some(Value::Object(c)) => Some(c.clone()),
        _ => None,
    };
    let campaign_id = m.get("campaign_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(String::from);
    if campaign_obj.is_none() && campaign_id.is_none() {
        return Err(ApiError::bad_request("campaign or campaign_id is required."));
    }
    let (base, redemption_count) = if let Some(cid) = campaign_id {
        let row = st
            .supabase
            .from("promo_campaigns")
            .select("*")
            .eq("id", &cid)
            .maybe_single()
            .execute()
            .await
            .map_err(|e| ApiError::unavailable(e.message))?
            .data;
        let Value::Object(mut base) = row else {
            return Err(ApiError::bad_request("Campaign not found."));
        };
        let rc = base.get("redemption_count").and_then(|v| v.as_i64()).unwrap_or(0);
        if let Some(over) = campaign_obj {
            for (k, v) in over {
                base.insert(k, v);
            }
        }
        (base, rc)
    } else {
        (campaign_obj.unwrap_or_default(), 0)
    };
    let sim = draft_to_sim(&base, redemption_count);
    Ok(Json(simulate_eligibility(&sim, &scenario, chrono::Utc::now().timestamp_millis())))
}

async fn redemptions(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, READ).await?;
    let id = uuid_param(&id)?;
    let limit = page_limit(&q);
    let mut query = st
        .supabase
        .from("promo_campaign_redemptions")
        .select("id, user_id, context, status, credits_granted, percent_applied, amount_applied_cents, target_slug, created_at, completed_at, pool_code:promo_campaign_codes!pool_code_id(code), profiles!inner(role, display_name, company_name)")
        .eq("campaign_id", &id)
        .order("created_at", false)
        .limit(limit + 1);
    if let Some(c) = q.get("cursor").filter(|c| !c.is_empty()) {
        query = query.lt("created_at", c);
    }
    let data = query.execute().await.map_err(|e| ApiError::unavailable(e.message))?.data;
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let page: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let num = |r: &Value, k: &str| match r.get(k) {
        None | Some(Value::Null) => Value::Null,
        Some(v) => json!(js_number_of(Some(v), f64::NAN)),
    };
    let items: Vec<Value> = page
        .iter()
        .map(|r| {
            let p = r.get("profiles").cloned().unwrap_or(Value::Null);
            let t = |k: &str| p.str_(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let uid = str_or_empty(r, "user_id");
            let label = t("company_name")
                .or_else(|| t("display_name"))
                .unwrap_or_else(|| uid.chars().take(8).collect());
            json!({
                "id": str_or_empty(r, "id"),
                "user_id": uid,
                "user_label": label,
                "user_role": p.get("role").cloned().filter(|v| !v.is_null()).unwrap_or(Value::Null),
                "context": str_or_empty(r, "context"),
                "status": str_or_empty(r, "status"),
                "credits_granted": num(r, "credits_granted"),
                "percent_applied": num(r, "percent_applied"),
                "amount_applied_cents": num(r, "amount_applied_cents"),
                "target_slug": r.get("target_slug").cloned().unwrap_or(Value::Null),
                "created_at": str_or_empty(r, "created_at"),
                "completed_at": r.get("completed_at").cloned().unwrap_or(Value::Null),
                "pool_code": r.get("pool_code").and_then(|pc| pc.str_("code")).map(|c| c.trim().to_string()).filter(|c| !c.is_empty()),
            })
        })
        .collect();
    let next = if has_more { page.last().map(|r| str_or_empty(r, "created_at")) } else { None };
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

/// `limit ? Number(limit) : undefined` → clamp 1..100, default 50.
fn page_limit(q: &Q) -> i64 {
    match q.get("limit").filter(|s| !s.is_empty()) {
        None => 50,
        Some(s) => s.trim().parse::<f64>().map(|f| (f.floor() as i64).clamp(1, 100)).unwrap_or(1),
    }
}

fn random_suffix(len: usize) -> String {
    const CHARSET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = vec![0u8; len];
    getrandom::getrandom(&mut bytes).expect("os rng");
    bytes.iter().map(|b| CHARSET[*b as usize % CHARSET.len()] as char).collect()
}

async fn count_codes(st: &AppState, campaign_id: &str, status: &str) -> Result<i64, crate::supabase::PgError> {
    st.supabase
        .from("promo_campaign_codes")
        .select_count("id", true)
        .eq("campaign_id", campaign_id)
        .eq("status", status)
        .execute()
        .await
        .map(|r| r.count.unwrap_or(0))
}

async fn generate_codes(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, WRITE).await?;
    let id = uuid_param(&id)?;
    st.throttle("promo.codes.generate", 10)?;
    let m = body_obj(body);
    let mut v = V::new();
    let count = v.req_int(&m, "count", 1, 5000);
    let prefix_raw = v.opt_str(&m, "prefix", 12);
    v.finish()?;
    let campaign = st
        .supabase
        .from("promo_campaigns")
        .select("id, code_mode, max_redemptions")
        .eq("id", &id)
        .maybe_single()
        .execute()
        .await
        .map_err(|e| ApiError::unavailable(e.message))?
        .data;
    if campaign.is_null() {
        return Err(ApiError::bad_request("Campaign not found."));
    }
    if campaign.str_("code_mode").as_deref() != Some("unique_pool") {
        return Err(ApiError::bad_request("Campaign is not in unique_pool code mode."));
    }
    let prefix: String = prefix_raw
        .filter(|p| !p.is_empty())
        .map(|p| normalize_code(&p).chars().filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit()).take(12).collect())
        .unwrap_or_default();
    let suffix_len = 6.max(10_i64 - prefix.chars().count() as i64) as usize;
    let mut created = 0i64;
    for _ in 0..count {
        let mut inserted = false;
        for _ in 0..8 {
            let code = format!("{prefix}{}", random_suffix(suffix_len));
            match st
                .supabase
                .from("promo_campaign_codes")
                .insert(json!({ "campaign_id": id, "code": code }))
                .execute()
                .await
            {
                Ok(_) => {
                    created += 1;
                    inserted = true;
                    break;
                }
                Err(e) if e.code == "23505" => continue,
                Err(e) => return Err(ApiError::unavailable(e.message)),
            }
        }
        if !inserted {
            return Err(ApiError::unavailable("Could not generate unique pool code."));
        }
    }
    let total_available = count_codes(&st, &id, "available").await.map_err(|e| ApiError::unavailable(e.message))?;
    let max = campaign.get("max_redemptions").and_then(|v| v.as_f64());
    if max.map_or(true, |m| m < total_available as f64) {
        let _ = st
            .supabase
            .from("promo_campaigns")
            .update(json!({ "max_redemptions": total_available }))
            .eq("id", &id)
            .execute()
            .await;
    }
    audit::record_detached(
        &st,
        &admin.id,
        "admin.promo_campaign.pool_codes_generated",
        "promo_campaign",
        &id,
        json!({ "count": created, "total_available": total_available }),
    );
    Ok(Json(json!({ "created": created, "total_available": total_available })))
}

async fn list_codes(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, READ).await?;
    let id = uuid_param(&id)?;
    let limit = page_limit(&q);
    let (a, r, d) = tokio::join!(
        count_codes(&st, &id, "available"),
        count_codes(&st, &id, "redeemed"),
        count_codes(&st, &id, "disabled")
    );
    let mut query = st
        .supabase
        .from("promo_campaign_codes")
        .select("id, code, status, redeemed_at, created_at")
        .eq("campaign_id", &id)
        .order("created_at", false)
        .limit(limit + 1);
    if let Some(s) = q.get("status").filter(|s| !s.is_empty()) {
        query = query.eq("status", s);
    }
    if let Some(c) = q.get("cursor").filter(|c| !c.is_empty()) {
        query = query.lt("created_at", c);
    }
    let data = query.execute().await.map_err(|e| ApiError::unavailable(e.message))?.data;
    let all = rows(&data);
    let has_more = all.len() as i64 > limit;
    let page: Vec<Value> = all.into_iter().take(limit as usize).collect();
    let items: Vec<Value> = page
        .iter()
        .map(|r| {
            json!({
                "id": str_or_empty(r, "id"),
                "code": str_or_empty(r, "code"),
                "status": str_or_empty(r, "status"),
                "redeemed_at": r.get("redeemed_at").cloned().unwrap_or(Value::Null),
                "created_at": str_or_empty(r, "created_at"),
            })
        })
        .collect();
    let next = if has_more { page.last().map(|r| str_or_empty(r, "created_at")) } else { None };
    Ok(Json(json!({
        "items": items,
        "next_cursor": next,
        "counts": {
            "available": a.unwrap_or(0),
            "redeemed": r.unwrap_or(0),
            "disabled": d.unwrap_or(0),
        },
    })))
}

fn csv_cell(v: &str) -> String {
    if v.contains(',') || v.contains('"') || v.contains('\n') {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v.to_string()
    }
}

async fn export_codes(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<impl IntoResponse> {
    let admin = authorize(&st, &h, WRITE).await?;
    let id = uuid_param(&id)?;
    st.throttle("promo.codes.export", 20)?;
    let data = st
        .supabase
        .from("promo_campaign_codes")
        .select("code, status, redeemed_at")
        .eq("campaign_id", &id)
        .order("created_at", true)
        .execute()
        .await
        .map_err(|e| ApiError::unavailable(e.message))?
        .data;
    let list = rows(&data);
    let mut lines = vec!["code,status,redeemed_at".to_string()];
    for r in &list {
        lines.push(
            [str_or_empty(r, "code"), str_or_empty(r, "status"), str_or_empty(r, "redeemed_at")]
                .iter()
                .map(|v| csv_cell(v))
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    audit::record_detached(
        &st,
        &admin.id,
        "admin.promo_campaign.pool_codes_exported",
        "promo_campaign",
        &id,
        json!({ "row_count": list.len() }),
    );
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"promo-pool-{id}.csv\"")),
        ],
        lines.join("\n"),
    ))
}

async fn patch_code(State(st): State<AppState>, h: HeaderMap, Path((id, code_id)): Path<(String, String)>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, WRITE).await?;
    let id = uuid_param(&id)?;
    let code_id = uuid_param(&code_id)?;
    st.throttle("promo.codes.patch", 30)?;
    let m = body_obj(body);
    let mut v = V::new();
    required_enum(&mut v, &m, "status", &["disabled", "available"]);
    v.finish()?;
    let status = m.get("status").and_then(|s| s.as_str()).unwrap_or("").to_string();
    let campaign = st
        .supabase
        .from("promo_campaigns")
        .select("id, code_mode")
        .eq("id", &id)
        .maybe_single()
        .execute()
        .await
        .map_err(|e| ApiError::unavailable(e.message))?
        .data;
    if campaign.is_null() {
        return Err(ApiError::bad_request("Campaign not found."));
    }
    if campaign.str_("code_mode").as_deref() != Some("unique_pool") {
        return Err(ApiError::bad_request("Campaign is not a unique code pool."));
    }
    let code_row = st
        .supabase
        .from("promo_campaign_codes")
        .select("id, status, code")
        .eq("id", &code_id)
        .eq("campaign_id", &id)
        .maybe_single()
        .execute()
        .await
        .map_err(|e| ApiError::unavailable(e.message))?
        .data;
    if code_row.is_null() {
        return Err(ApiError::bad_request("Pool code not found."));
    }
    let current = str_or_empty(&code_row, "status");
    if current == "redeemed" {
        return Err(ApiError::bad_request("Cannot change status of a redeemed pool code."));
    }
    if current != "available" && current != "disabled" {
        return Err(ApiError::bad_request("Pool code status cannot be changed."));
    }
    if current == status {
        return Ok(Json(json!({ "ok": true })));
    }
    st.supabase
        .from("promo_campaign_codes")
        .update(json!({ "status": status }))
        .eq("id", &code_id)
        .eq("campaign_id", &id)
        .execute()
        .await
        .map_err(|e| ApiError::unavailable(e.message))?;
    audit::record_detached(
        &st,
        &admin.id,
        "admin.promo_campaign.pool_code_status_changed",
        "promo_campaign_code",
        &code_id,
        json!({ "campaign_id": id, "code": code_row.get("code"), "from_status": current, "to_status": status }),
    );
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camp(extra: Value) -> SimCampaign {
        let mut base = json!({
            "code": "LAUNCH20", "enabled": true, "reward_type": "free_credits",
        });
        for (k, v) in extra.as_object().unwrap() {
            base[k] = v.clone();
        }
        draft_to_sim(base.as_object().unwrap(), 0)
    }

    fn sc(context: &str, code: Option<&str>) -> Scenario {
        Scenario {
            context: context.into(),
            code: code.map(String::from),
            ..Default::default()
        }
    }

    #[test]
    fn valid_signup_code() {
        let r = simulate_eligibility(&camp(json!({})), &sc("signup", Some("launch20")), 0);
        assert_eq!(r["valid"], json!(true));
    }

    #[test]
    fn wrong_code_and_type() {
        let r = simulate_eligibility(&camp(json!({})), &sc("credit_checkout", Some("NOPE")), 0);
        assert_eq!(r["reasons"], json!(["invalid_code", "wrong_reward_type"]));
    }

    #[test]
    fn exhausted_and_pool() {
        let mut c = camp(json!({ "max_redemptions": 1, "code_mode": "unique_pool" }));
        c.redemption_count = 1;
        let r = simulate_eligibility(&c, &sc("signup", Some("LAUNCH20")), 0);
        assert_eq!(r["reasons"], json!(["exhausted", "pool_code_invalid"]));
    }

    #[test]
    fn create_validation_requires_discount_kind() {
        let m = json!({ "code": "X", "name": "n", "reward_type": "credit_pack_discount", "reward_percent": 10 });
        assert!(validate_create(m.as_object().unwrap()).is_err());
        let ok = json!({ "code": "X", "name": "n", "reward_type": "credit_pack_discount", "discount_kind": "percent", "reward_percent": 10, "junk": 1 });
        let w = validate_create(ok.as_object().unwrap()).unwrap();
        assert!(!w.contains_key("junk"));
    }

    #[test]
    fn suffix_charset() {
        let s = random_suffix(10);
        assert_eq!(s.len(), 10);
        assert!(s.chars().all(|c| "ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains(c)));
    }
}
