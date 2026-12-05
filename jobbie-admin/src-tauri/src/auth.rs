//! Admin auth: Bearer Supabase JWT → CurrentUser, plus the guard chain the Nest API used
//! (Bearer → RecentLogin → AdminScope → AppRole admin → SuperAdmin), as one explicit call.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use axum::http::HeaderMap;
use base64::Engine;
use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::Value;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::Row;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Overview,
    Analytics,
    Audit,
    Moderation,
    Support,
    Billing,
    Users,
    Notifications,
    Blog,
}

impl Scope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Scope::Overview => "overview",
            Scope::Analytics => "analytics",
            Scope::Audit => "audit",
            Scope::Moderation => "moderation",
            Scope::Support => "support",
            Scope::Billing => "billing",
            Scope::Users => "users",
            Scope::Notifications => "notifications",
            Scope::Blog => "blog",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopRole {
    SuperAdmin,
    Moderator,
    Analyst,
}

impl DesktopRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            DesktopRole::SuperAdmin => "super_admin",
            DesktopRole::Moderator => "moderator",
            DesktopRole::Analyst => "analyst",
        }
    }

    pub fn scopes(&self) -> &'static [Scope] {
        use Scope::*;
        match self {
            DesktopRole::SuperAdmin => &[
                Overview,
                Analytics,
                Audit,
                Moderation,
                Support,
                Billing,
                Users,
                Notifications,
                Blog,
            ],
            DesktopRole::Moderator => &[Overview, Audit, Moderation, Support, Users, Notifications, Blog],
            DesktopRole::Analyst => &[Overview, Analytics, Audit],
        }
    }
}

/// `app_role=admin` with null/unknown `admin_role` → super_admin; non-admins → analyst.
pub fn resolve_desktop_role(app_role: Option<&str>, admin_role: Option<&str>) -> DesktopRole {
    if app_role != Some("admin") {
        return DesktopRole::Analyst;
    }
    match admin_role {
        Some("moderator") => DesktopRole::Moderator,
        Some("analyst") => DesktopRole::Analyst,
        _ => DesktopRole::SuperAdmin,
    }
}

#[derive(Clone, Debug)]
pub struct CurrentUser {
    pub id: String,
    pub email: String,
    /// `company` | `individual`
    pub role: String,
    /// `user` | `employer` | `freelancer` | `admin`
    pub app_role: String,
    pub permission_scopes: Vec<String>,
    pub aal: Option<String>,
    pub account_status: String,
    /// Raw token (kept for recent-login checks).
    token: String,
}

fn default_scopes(app_role: &str) -> &'static [&'static str] {
    match app_role {
        "freelancer" => &["profile:read", "profile:write", "jobs:read", "jobs:apply", "chat:*", "applications:self"],
        "employer" => &[
            "profile:read",
            "profile:write",
            "jobs:*",
            "applications:*",
            "company:*",
            "billing:*",
            "chat:*",
        ],
        "admin" => &["*"],
        _ => &["profile:read", "profile:write", "jobs:read", "chat:read"],
    }
}

fn effective_app_role_for_scopes<'a>(app_role: &'a str, profile_role: &str) -> &'a str {
    if matches!(app_role, "admin" | "employer" | "freelancer") {
        return app_role;
    }
    match profile_role {
        "company" => "employer",
        "individual" => "freelancer",
        _ => app_role,
    }
}

// ---------- JWT ----------

#[derive(Debug, Deserialize)]
struct Claims {
    sub: Option<String>,
    email: Option<String>,
    aal: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
struct Jwks {
    keys: Vec<jsonwebtoken::jwk::Jwk>,
}

pub struct JwksCache {
    inner: Mutex<Option<(Instant, Jwks)>>,
}

const JWKS_TTL: Duration = Duration::from_secs(5 * 60);

impl JwksCache {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }

    async fn get(&self, state: &AppState) -> Option<Jwks> {
        if let Some((at, jwks)) = self.inner.lock().as_ref() {
            if at.elapsed() < JWKS_TTL {
                return Some(jwks.clone());
            }
        }
        let url = format!("{}/auth/v1/.well-known/jwks.json", state.config.supabase_url());
        let fetched: Option<Jwks> = async {
            let res = state.supabase.http().get(url).send().await.ok()?;
            if !res.status().is_success() {
                return None;
            }
            res.json::<Jwks>().await.ok()
        }
        .await;
        if let Some(j) = &fetched {
            *self.inner.lock() = Some((Instant::now(), j.clone()));
        }
        fetched
    }
}

fn validation(state: &AppState, algs: &[Algorithm]) -> Validation {
    let mut v = Validation::new(algs[0]);
    v.algorithms = algs.to_vec();
    let issuer = state
        .config
        .get("SUPABASE_JWT_ISSUER")
        .unwrap_or_else(|| format!("{}/auth/v1", state.config.supabase_url()));
    v.set_issuer(&[issuer]);
    v.set_audience(&[state.config.get_or("SUPABASE_JWT_AUDIENCE", "authenticated")]);
    v.leeway = 0;
    v
}

fn verify_hs256(state: &AppState, token: &str) -> Option<Claims> {
    let secret = state.config.get("SUPABASE_JWT_SECRET")?;
    decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &validation(state, &[Algorithm::HS256]),
    )
    .ok()
    .map(|d| d.claims)
}

async fn verify_claims(state: &AppState, token: &str) -> Option<Claims> {
    let header = decode_header(token).ok()?;
    if header.alg == Algorithm::HS256 {
        return verify_hs256(state, token);
    }
    let jwks = state.jwks.get(state).await;
    let keys = jwks.map(|j| j.keys).unwrap_or_default();
    let key = header
        .kid
        .as_ref()
        .and_then(|kid| keys.iter().find(|k| k.common.key_id.as_deref() == Some(kid)))
        .or_else(|| keys.first());
    let Some(jwk) = key else {
        return verify_hs256(state, token);
    };
    let dk = DecodingKey::from_jwk(jwk).ok()?;
    let alg = match header.alg {
        Algorithm::ES256 | Algorithm::RS256 => header.alg,
        _ => return None,
    };
    decode::<Claims>(token, &dk, &validation(state, &[alg]))
        .ok()
        .map(|d| d.claims)
}

pub fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get("authorization")?.to_str().ok()?.trim().to_string();
    let t = raw.strip_prefix("Bearer ").unwrap_or(&raw).trim().to_string();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

pub async fn verify_token(state: &AppState, token: &str) -> Option<CurrentUser> {
    let claims = verify_claims(state, token).await?;
    let uid = claims.sub.filter(|s| !s.is_empty())?;
    // app_role / extra scopes are service-role writable only — never trust token claims.
    let profile = state
        .supabase
        .from("profiles")
        .select("role, app_role, extra_permission_scopes, account_status")
        .eq("id", &uid)
        .maybe_single()
        .execute()
        .await;
    let row = match profile {
        Ok(r) => r.data,
        Err(e) => {
            if !state.config.production {
                tracing::warn!("[JwtVerify] profile lookup failed: {e}");
            }
            Value::Null
        }
    };
    let role = if row.str_("role").as_deref() == Some("individual") {
        "individual"
    } else {
        "company"
    }
    .to_string();
    let app_role = match row.str_("app_role").as_deref() {
        Some(r @ ("employer" | "freelancer" | "admin")) => r.to_string(),
        _ => "user".to_string(),
    };
    let scopes_role = effective_app_role_for_scopes(&app_role, &role);
    let mut scopes: Vec<String> = default_scopes(scopes_role).iter().map(|s| s.to_string()).collect();
    if let Some(extra) = row.get("extra_permission_scopes").and_then(|v| v.as_array()) {
        let mut seen: HashSet<String> = scopes.iter().cloned().collect();
        for s in extra.iter().filter_map(|v| v.as_str()).filter(|s| !s.is_empty()) {
            if seen.insert(s.to_string()) {
                scopes.push(s.to_string());
            }
        }
    }
    let account_status = match row.str_("account_status").as_deref() {
        Some(s @ ("suspended" | "closed")) => s.to_string(),
        _ => "active".to_string(),
    };
    Some(CurrentUser {
        id: uid,
        email: claims.email.unwrap_or_default(),
        role,
        app_role,
        permission_scopes: scopes,
        aal: claims.aal.filter(|a| a == "aal1" || a == "aal2"),
        account_status,
        token: token.to_string(),
    })
}

/// Desktop role from `profiles.admin_role` (DB is the source of truth, not the token).
pub async fn desktop_role(state: &AppState, user: &CurrentUser) -> DesktopRole {
    if state.config.dev_full_scopes() {
        return DesktopRole::SuperAdmin;
    }
    let res = state
        .supabase
        .from("profiles")
        .select("admin_role, app_role")
        .eq("id", &user.id)
        .maybe_single()
        .execute()
        .await;
    match res {
        Err(e) => {
            if e.message.to_lowercase().contains("admin_role") {
                resolve_desktop_role(Some(&user.app_role), None)
            } else {
                DesktopRole::Analyst
            }
        }
        Ok(r) if r.data.is_null() => DesktopRole::Analyst,
        Ok(r) => {
            let app = r.data.str_("app_role").unwrap_or_else(|| user.app_role.clone());
            resolve_desktop_role(Some(&app), r.data.str_("admin_role").as_deref())
        }
    }
}

/// Token age check (JWT `auth_time`, else `iat`) — step-up for sensitive mutations.
fn recent_login_ok(token: &str, window_secs: i64) -> Result<(), ApiError> {
    let payload = token
        .split('.')
        .nth(1)
        .and_then(|p| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(p.trim_end_matches('=')).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .ok_or_else(|| ApiError::forbidden("Recent login required"))?;
    let ts = payload
        .get("auth_time")
        .and_then(|v| v.as_f64())
        .or_else(|| payload.get("iat").and_then(|v| v.as_f64()))
        .ok_or_else(|| ApiError::forbidden("Recent login required"))?;
    let age = chrono::Utc::now().timestamp() - ts.floor() as i64;
    if age > window_secs {
        return Err(ApiError::forbidden(
            "Recent login required — sign in again or complete MFA",
        ));
    }
    Ok(())
}

/// What a handler requires. Build with `Access::admin(&[...])`.
#[derive(Clone, Copy)]
pub struct Access {
    pub scopes: &'static [Scope],
    pub recent_login: bool,
    pub super_admin: bool,
    /// `@RequireAppRoles('admin')` (all admin controllers).
    pub app_admin: bool,
}

impl Access {
    pub const fn admin(scopes: &'static [Scope]) -> Self {
        Self {
            scopes,
            recent_login: false,
            super_admin: false,
            app_admin: true,
        }
    }
    pub const fn recent(mut self) -> Self {
        self.recent_login = true;
        self
    }
    pub const fn super_admin(mut self) -> Self {
        self.super_admin = true;
        self
    }
}

#[derive(Clone, Debug)]
pub struct Admin {
    pub user: CurrentUser,
    pub role: DesktopRole,
}

impl std::ops::Deref for Admin {
    type Target = CurrentUser;
    fn deref(&self) -> &CurrentUser {
        &self.user
    }
}

/// Guard chain in Nest order: Bearer(401) → RecentLogin(403) → AdminScope(403) →
/// AppRole admin(403) → SuperAdmin(403).
pub async fn authorize(state: &AppState, headers: &HeaderMap, access: Access) -> ApiResult<Admin> {
    let token = bearer_token(headers).ok_or_else(|| ApiError::unauthorized("Missing or invalid Bearer token"))?;
    let user = verify_token(state, &token)
        .await
        .ok_or_else(|| ApiError::unauthorized("Missing or invalid Bearer token"))?;
    if access.recent_login {
        recent_login_ok(&user.token, state.config.recent_login_minutes() * 60)?;
    }
    let role = desktop_role(state, &user).await;
    let allowed = role.scopes();
    for s in access.scopes {
        if !allowed.contains(s) {
            return Err(ApiError::forbidden(format!("Missing admin scope: {}", s.as_str())));
        }
    }
    if access.app_admin && user.app_role != "admin" {
        return Err(ApiError::forbidden("Insufficient application role"));
    }
    if access.super_admin && role != DesktopRole::SuperAdmin {
        return Err(ApiError::forbidden("Super admin required"));
    }
    Ok(Admin { user, role })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_roles() {
        assert_eq!(resolve_desktop_role(Some("admin"), None), DesktopRole::SuperAdmin);
        assert_eq!(resolve_desktop_role(Some("admin"), Some("moderator")), DesktopRole::Moderator);
        assert_eq!(resolve_desktop_role(Some("admin"), Some("analyst")), DesktopRole::Analyst);
        assert_eq!(resolve_desktop_role(Some("employer"), Some("super_admin")), DesktopRole::Analyst);
    }

    #[test]
    fn moderator_has_no_billing() {
        assert!(!DesktopRole::Moderator.scopes().contains(&Scope::Billing));
        assert!(DesktopRole::Analyst.scopes().contains(&Scope::Analytics));
    }

    fn token_with(payload: &str) -> String {
        let e = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        format!("{}.{}.sig", e.encode("{}"), e.encode(payload))
    }

    #[test]
    fn recent_login_window() {
        let now = chrono::Utc::now().timestamp();
        assert!(recent_login_ok(&token_with(&format!("{{\"auth_time\":{now}}}")), 60).is_ok());
        assert!(recent_login_ok(&token_with(&format!("{{\"iat\":{}}}", now - 7200)), 60).is_err());
        assert!(recent_login_ok(&token_with("{}"), 60).is_err());
    }
}
