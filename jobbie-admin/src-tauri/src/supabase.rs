//! Minimal Supabase client (service role) mirroring the supabase-js calls the old Nest
//! admin API used: PostgREST query builder, RPC, GoTrue admin, Storage.
//!
//! SECURITY: the service role bypasses RLS — every handler enforces admin auth first.

use std::fmt;
use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct PgError {
    pub code: String,
    pub message: String,
    pub details: Option<String>,
    pub hint: Option<String>,
    pub status: u16,
}

impl fmt::Display for PgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.code.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{} ({})", self.message, self.code)
        }
    }
}

impl std::error::Error for PgError {}

impl PgError {
    fn transport(e: impl fmt::Display) -> Self {
        Self {
            code: String::new(),
            message: format!("TypeError: fetch failed: {e}"),
            details: None,
            hint: None,
            status: 0,
        }
    }
    fn from_body(status: u16, body: &str) -> Self {
        let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
        Self {
            code: s("code")
                .or_else(|| v.get("error_code").and_then(|x| x.as_str()).map(String::from))
                .or_else(|| v.get("statusCode").map(|x| x.to_string().trim_matches('"').to_string()))
                .unwrap_or_default(),
            message: s("message")
                .or_else(|| s("msg"))
                .or_else(|| s("error_description"))
                .or_else(|| s("error"))
                .unwrap_or_else(|| {
                    if body.trim().is_empty() {
                        format!("HTTP {status}")
                    } else {
                        body.chars().take(300).collect()
                    }
                }),
            details: s("details"),
            hint: s("hint"),
            status,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct PgResponse {
    pub data: Value,
    pub count: Option<i64>,
}

pub type PgResult = Result<PgResponse, PgError>;

#[derive(Clone)]
pub struct Supabase {
    http: reqwest::Client,
    pub url: String,
    key: String,
    /// Separate read replica base URL (falls back to primary).
    read_url: String,
}

impl Supabase {
    pub fn new(url: String, key: String, read_url: Option<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(15))
            .user_agent("jobbie-admin/2")
            .build()
            .expect("reqwest client");
        let read_url = read_url.filter(|r| !r.is_empty() && r != &url).unwrap_or_else(|| url.clone());
        Self {
            http,
            url,
            key,
            read_url,
        }
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    fn authed(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        rb.header("apikey", &self.key)
            .header("Authorization", format!("Bearer {}", self.key))
    }

    pub fn from(&self, table: &str) -> Query {
        Query::new(self.clone(), &self.url, table)
    }

    /// Same as `from` but against `SUPABASE_READ_URL` when configured.
    pub fn from_read(&self, table: &str) -> Query {
        Query::new(self.clone(), &self.read_url, table)
    }

    pub async fn rpc(&self, function: &str, args: Value) -> PgResult {
        let url = format!("{}/rest/v1/rpc/{}", self.url, function);
        let res = self
            .authed(self.http.post(url))
            .header("Content-Type", "application/json")
            .json(&args)
            .send()
            .await
            .map_err(PgError::transport)?;
        let status = res.status();
        let text = res.text().await.map_err(PgError::transport)?;
        if !status.is_success() {
            return Err(PgError::from_body(status.as_u16(), &text));
        }
        let data = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        };
        Ok(PgResponse { data, count: None })
    }

    // ---------- GoTrue ----------

    async fn auth_call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, PgError> {
        let url = format!("{}/auth/v1{}", self.url, path);
        let mut rb = self.authed(self.http.request(method, url));
        if let Some(b) = body {
            rb = rb.json(&b);
        }
        let res = rb.send().await.map_err(PgError::transport)?;
        let status = res.status();
        let text = res.text().await.map_err(PgError::transport)?;
        if !status.is_success() {
            return Err(PgError::from_body(status.as_u16(), &text));
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// `auth.admin.getUserById` → the user object (not wrapped).
    pub async fn auth_get_user(&self, id: &str) -> Result<Value, PgError> {
        self.auth_call(Method::GET, &format!("/admin/users/{}", urlencoding::encode(id)), None)
            .await
    }

    /// `auth.admin.updateUserById` (e.g. `{ "ban_duration": "876000h" }`).
    pub async fn auth_update_user(&self, id: &str, attrs: Value) -> Result<Value, PgError> {
        self.auth_call(
            Method::PUT,
            &format!("/admin/users/{}", urlencoding::encode(id)),
            Some(attrs),
        )
        .await
    }

    pub async fn auth_delete_user(&self, id: &str) -> Result<(), PgError> {
        self.auth_call(
            Method::DELETE,
            &format!("/admin/users/{}", urlencoding::encode(id)),
            Some(json!({ "should_soft_delete": false })),
        )
        .await
        .map(|_| ())
    }

    /// Password grant with the service-role apikey (no CAPTCHA; desktop-local only).
    pub async fn auth_sign_in_password(&self, email: &str, password: &str) -> Result<Value, PgError> {
        self.auth_call(
            Method::POST,
            "/token?grant_type=password",
            Some(json!({ "email": email, "password": password, "gotrue_meta_security": {} })),
        )
        .await
    }

    // ---------- Storage ----------

    fn object_path(bucket: &str, path: &str) -> String {
        let enc: Vec<String> = path
            .split('/')
            .map(|seg| urlencoding::encode(seg).into_owned())
            .collect();
        format!("{}/{}", urlencoding::encode(bucket), enc.join("/"))
    }

    /// `createSignedUploadUrl` → `{ signedUrl, token, path }`.
    pub async fn storage_signed_upload_url(&self, bucket: &str, path: &str) -> Result<Value, PgError> {
        let url = format!(
            "{}/storage/v1/object/upload/sign/{}",
            self.url,
            Self::object_path(bucket, path)
        );
        let res = self
            .authed(self.http.post(url))
            .json(&json!({}))
            .send()
            .await
            .map_err(PgError::transport)?;
        let status = res.status();
        let text = res.text().await.map_err(PgError::transport)?;
        if !status.is_success() {
            return Err(PgError::from_body(status.as_u16(), &text));
        }
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let rel = v.get("url").and_then(|u| u.as_str()).unwrap_or_default();
        let signed = format!("{}/storage/v1{}", self.url, rel);
        let token = reqwest::Url::parse(&signed)
            .ok()
            .and_then(|u| u.query_pairs().find(|(k, _)| k == "token").map(|(_, v)| v.into_owned()));
        Ok(json!({ "signedUrl": signed, "token": token, "path": path }))
    }

    pub async fn storage_download(&self, bucket: &str, path: &str) -> Result<bytes::Bytes, PgError> {
        let url = format!(
            "{}/storage/v1/object/authenticated/{}",
            self.url,
            Self::object_path(bucket, path)
        );
        let res = self.authed(self.http.get(url)).send().await.map_err(PgError::transport)?;
        let status = res.status();
        if !status.is_success() {
            let text = res.text().await.unwrap_or_default();
            return Err(PgError::from_body(status.as_u16(), &text));
        }
        res.bytes().await.map_err(PgError::transport)
    }

    pub async fn storage_remove(&self, bucket: &str, paths: &[String]) -> Result<(), PgError> {
        let url = format!("{}/storage/v1/object/{}", self.url, urlencoding::encode(bucket));
        let res = self
            .authed(self.http.delete(url))
            .json(&json!({ "prefixes": paths }))
            .send()
            .await
            .map_err(PgError::transport)?;
        let status = res.status();
        if !status.is_success() {
            let text = res.text().await.unwrap_or_default();
            return Err(PgError::from_body(status.as_u16(), &text));
        }
        Ok(())
    }

    pub fn storage_public_url(&self, bucket: &str, path: &str) -> String {
        format!(
            "{}/storage/v1/object/public/{}",
            self.url,
            Self::object_path(bucket, path)
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Many,
    Single,
    MaybeSingle,
}

/// PostgREST request builder (supabase-js `from(table)` subset).
pub struct Query {
    sb: Supabase,
    base: String,
    table: String,
    method: Method,
    params: Vec<(String, String)>,
    body: Option<Value>,
    prefer: Vec<String>,
    select: Option<String>,
    shape: Shape,
    count: bool,
    head: bool,
}

/// PostgREST value quoting for `in.(...)` lists and `or=` expressions.
pub fn pg_quote(v: &str) -> String {
    if v.chars().any(|c| matches!(c, ',' | '.' | ':' | '(' | ')' | '"' | ' ' | '\\')) {
        format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        v.to_string()
    }
}

pub trait PgValue {
    fn pg(&self) -> String;
}
impl PgValue for &str {
    fn pg(&self) -> String {
        self.to_string()
    }
}
impl PgValue for String {
    fn pg(&self) -> String {
        self.clone()
    }
}
impl PgValue for &String {
    fn pg(&self) -> String {
        (*self).clone()
    }
}
impl PgValue for bool {
    fn pg(&self) -> String {
        self.to_string()
    }
}
impl PgValue for i64 {
    fn pg(&self) -> String {
        self.to_string()
    }
}
impl PgValue for i32 {
    fn pg(&self) -> String {
        self.to_string()
    }
}
impl PgValue for u32 {
    fn pg(&self) -> String {
        self.to_string()
    }
}
impl PgValue for usize {
    fn pg(&self) -> String {
        self.to_string()
    }
}
impl PgValue for f64 {
    fn pg(&self) -> String {
        self.to_string()
    }
}
impl PgValue for Value {
    fn pg(&self) -> String {
        match self {
            Value::String(s) => s.clone(),
            Value::Null => "null".into(),
            other => other.to_string(),
        }
    }
}

impl Query {
    fn new(sb: Supabase, base: &str, table: &str) -> Self {
        Self {
            sb,
            base: base.to_string(),
            table: table.to_string(),
            method: Method::GET,
            params: vec![],
            body: None,
            prefer: vec![],
            select: None,
            shape: Shape::Many,
            count: false,
            head: false,
        }
    }

    pub fn select(mut self, cols: &str) -> Self {
        let cleaned: String = {
            // supabase-js strips whitespace outside quotes.
            let mut out = String::new();
            let mut quoted = false;
            for c in cols.chars() {
                if c == '"' {
                    quoted = !quoted;
                }
                if c.is_whitespace() && !quoted {
                    continue;
                }
                out.push(c);
            }
            out
        };
        self.select = Some(cleaned);
        if self.method != Method::GET && self.method != Method::HEAD {
            self.prefer.push("return=representation".into());
        }
        self
    }

    /// `select(cols, { count: 'exact', head })`.
    pub fn select_count(mut self, cols: &str, head: bool) -> Self {
        self = self.select(cols);
        self.count = true;
        self.head = head;
        self
    }

    fn filter_raw(mut self, col: &str, op: &str, value: String) -> Self {
        self.params.push((col.to_string(), format!("{op}.{value}")));
        self
    }

    pub fn eq(self, col: &str, v: impl PgValue) -> Self {
        let v = v.pg();
        self.filter_raw(col, "eq", v)
    }
    pub fn neq(self, col: &str, v: impl PgValue) -> Self {
        let v = v.pg();
        self.filter_raw(col, "neq", v)
    }
    pub fn gt(self, col: &str, v: impl PgValue) -> Self {
        let v = v.pg();
        self.filter_raw(col, "gt", v)
    }
    pub fn gte(self, col: &str, v: impl PgValue) -> Self {
        let v = v.pg();
        self.filter_raw(col, "gte", v)
    }
    pub fn lt(self, col: &str, v: impl PgValue) -> Self {
        let v = v.pg();
        self.filter_raw(col, "lt", v)
    }
    pub fn lte(self, col: &str, v: impl PgValue) -> Self {
        let v = v.pg();
        self.filter_raw(col, "lte", v)
    }
    pub fn like(self, col: &str, pattern: &str) -> Self {
        self.filter_raw(col, "like", pattern.to_string())
    }
    pub fn ilike(self, col: &str, pattern: &str) -> Self {
        self.filter_raw(col, "ilike", pattern.to_string())
    }
    /// `.is(col, null|true|false)`.
    pub fn is(self, col: &str, v: &str) -> Self {
        self.filter_raw(col, "is", v.to_string())
    }
    /// `.not(col, op, value)`.
    pub fn not(self, col: &str, op: &str, v: &str) -> Self {
        self.filter_raw(col, &format!("not.{op}"), v.to_string())
    }
    pub fn in_<S: AsRef<str>>(self, col: &str, values: &[S]) -> Self {
        let list: Vec<String> = values.iter().map(|v| pg_quote(v.as_ref())).collect();
        self.filter_raw(col, "in", format!("({})", list.join(",")))
    }
    /// Raw PostgREST `or=(...)` expression, as in supabase-js `.or('a.eq.1,b.eq.2')`.
    pub fn or(mut self, expr: &str) -> Self {
        self.params.push(("or".into(), format!("({expr})")));
        self
    }
    pub fn order(mut self, col: &str, ascending: bool) -> Self {
        let dir = if ascending { "asc" } else { "desc" };
        if let Some(existing) = self.params.iter_mut().find(|(k, _)| k == "order") {
            existing.1.push_str(&format!(",{col}.{dir}"));
        } else {
            self.params.push(("order".into(), format!("{col}.{dir}")));
        }
        self
    }
    pub fn limit(mut self, n: i64) -> Self {
        self.params.retain(|(k, _)| k != "limit");
        self.params.push(("limit".into(), n.to_string()));
        self
    }
    /// Inclusive range like supabase-js `.range(from, to)`.
    pub fn range(mut self, from: i64, to: i64) -> Self {
        self.params.retain(|(k, _)| k != "offset" && k != "limit");
        self.params.push(("offset".into(), from.to_string()));
        self.params.push(("limit".into(), (to - from + 1).max(0).to_string()));
        self
    }

    pub fn insert(mut self, body: Value) -> Self {
        self.method = Method::POST;
        self.body = Some(body);
        self
    }
    pub fn upsert(mut self, body: Value, on_conflict: Option<&str>, ignore_duplicates: bool) -> Self {
        self.method = Method::POST;
        self.body = Some(body);
        self.prefer.push(if ignore_duplicates {
            "resolution=ignore-duplicates".into()
        } else {
            "resolution=merge-duplicates".into()
        });
        if let Some(c) = on_conflict {
            self.params.push(("on_conflict".into(), c.to_string()));
        }
        self
    }
    pub fn update(mut self, body: Value) -> Self {
        self.method = Method::PATCH;
        self.body = Some(body);
        self
    }
    pub fn delete(mut self) -> Self {
        self.method = Method::DELETE;
        self
    }
    pub fn single(mut self) -> Self {
        self.shape = Shape::Single;
        self
    }
    pub fn maybe_single(mut self) -> Self {
        self.shape = Shape::MaybeSingle;
        self
    }

    pub async fn execute(self) -> PgResult {
        let url = format!("{}/rest/v1/{}", self.base, self.table);
        let method = if self.head { Method::HEAD } else { self.method.clone() };
        let mut params = self.params.clone();
        if let Some(sel) = &self.select {
            params.insert(0, ("select".into(), sel.clone()));
        }
        let mut prefer = self.prefer.clone();
        if self.count {
            prefer.push("count=exact".into());
        }
        if self.method != Method::GET && !prefer.iter().any(|p| p.starts_with("return=")) {
            prefer.push("return=minimal".into());
        }
        let mut rb = self
            .sb
            .authed(self.sb.http.request(method, url))
            .query(&params)
            .header("Accept", "application/json");
        if !prefer.is_empty() {
            rb = rb.header("Prefer", prefer.join(","));
        }
        if let Some(b) = &self.body {
            rb = rb.json(b);
        }
        let res = rb.send().await.map_err(PgError::transport)?;
        let status = res.status();
        let count = res
            .headers()
            .get("content-range")
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.rsplit('/').next())
            .and_then(|n| n.parse::<i64>().ok());
        let text = if self.head { String::new() } else { res.text().await.map_err(PgError::transport)? };
        if !status.is_success() && status != StatusCode::NOT_MODIFIED {
            return Err(PgError::from_body(status.as_u16(), &text));
        }
        let data: Value = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).map_err(|e| PgError {
                code: "PARSE".into(),
                message: format!("Invalid JSON from PostgREST: {e}"),
                details: None,
                hint: None,
                status: status.as_u16(),
            })?
        };
        let data = match self.shape {
            Shape::Many => data,
            Shape::Single | Shape::MaybeSingle => {
                let rows = match data {
                    Value::Array(a) => a,
                    Value::Null => vec![],
                    other => vec![other],
                };
                match (rows.len(), self.shape) {
                    (1, _) => rows.into_iter().next().unwrap(),
                    (0, Shape::MaybeSingle) => Value::Null,
                    (n, _) => {
                        return Err(PgError {
                            code: "PGRST116".into(),
                            message: "JSON object requested, multiple (or no) rows returned".into(),
                            details: Some(format!("The result contains {n} rows")),
                            hint: None,
                            status: 406,
                        })
                    }
                }
            }
        };
        Ok(PgResponse { data, count })
    }
}

/// Helpers for reading loosely-typed JSON rows.
pub trait Row {
    fn str_(&self, key: &str) -> Option<String>;
    fn i64_(&self, key: &str) -> Option<i64>;
    fn bool_(&self, key: &str) -> Option<bool>;
}

impl Row for Value {
    fn str_(&self, key: &str) -> Option<String> {
        self.get(key).and_then(|v| v.as_str()).map(String::from)
    }
    fn i64_(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_f64().map(|f| f as i64))
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
    }
    fn bool_(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(|v| v.as_bool())
    }
}

pub fn rows(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

/// PostgREST `max_rows` (Supabase default 1000): a single response never holds more rows.
pub const PAGE_ROWS: i64 = 1000;

/// Fetch up to `max` rows by paging past `max_rows`. `make` must build the same query each
/// time with a total order (end with a unique column) so pages do not overlap or skip rows.
pub async fn fetch_all(make: impl Fn() -> Query, max: i64) -> Result<Vec<Value>, PgError> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < max {
        let take = PAGE_ROWS.min(max - offset);
        let batch = rows(&make().range(offset, offset + take - 1).execute().await?.data);
        let n = batch.len() as i64;
        out.extend(batch);
        if n < take {
            break;
        }
        offset += n;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_reserved_values() {
        assert_eq!(pg_quote("abc"), "abc");
        assert_eq!(pg_quote("a,b"), "\"a,b\"");
        assert_eq!(pg_quote("a\"b c"), "\"a\\\"b c\"");
    }

    #[test]
    fn builds_params() {
        let sb = Supabase::new("https://x.supabase.co".into(), "k".into(), None);
        let q = sb
            .from("t")
            .select("id, name")
            .eq("a", "1")
            .in_("b", &["x", "y,z"])
            .order("c", false)
            .order("d", true)
            .range(10, 19);
        assert_eq!(q.select.as_deref(), Some("id,name"));
        assert!(q.params.contains(&("b".into(), "in.(x,\"y,z\")".into())));
        assert!(q.params.contains(&("order".into(), "c.desc,d.asc".into())));
        assert!(q.params.contains(&("offset".into(), "10".into())));
        assert!(q.params.contains(&("limit".into(), "10".into())));
    }
}
