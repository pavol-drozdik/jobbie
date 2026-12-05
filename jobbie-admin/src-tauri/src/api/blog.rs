//! `admin/blog` — CRUD + publish for `blog_posts`. Body HTML is sanitised server-side
//! (ammonia, same allowlist as the old DOMPurify config) and only Supabase-hosted
//! blog images survive.

use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Map, Value};
use unicode_normalization::UnicodeNormalization;

use crate::api::storage::{BUCKET_BLOG_CONTENT, BUCKET_BLOG_COVERS};
use crate::audit::{self, now_iso};
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::supabase::PgError;
use crate::util::{body_obj, is_uuid, query_map, str_or_empty, Q, V};

const ACCESS: Access = Access::admin(&[Scope::Blog]).recent();
const CATEGORIES: &[&str] = &["tipy", "kariera", "brigady", "firmy", "novinky"];
const STATUSES: &[&str] = &["draft", "published"];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/blog", get(list).post(create))
        .route("/admin/blog/{id}", get(get_one).patch(update).delete(remove))
        .route("/admin/blog/{id}/publish", post(publish))
        .route("/admin/blog/{id}/unpublish", post(unpublish))
}

// ---------- HTML helpers (ports of blog-html-sanitize.util.ts / admin-blog.service.ts) ----------

static TAG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"<[^>]+>").unwrap());
static WS_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").unwrap());
static NON_ALNUM: Lazy<Regex> = Lazy::new(|| Regex::new(r"[^a-z0-9]+").unwrap());
static IMG_TAG: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)<img\b[^>]*>").unwrap());
static IMG_SRC: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)\bsrc\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap());
static LOADING_ATTR: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\bloading=").unwrap());
static H2_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)<h2([^>]*)>(.*?)</h2>").unwrap());
static ID_ATTR: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\bid=").unwrap());
static SLUG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$").unwrap());

fn strip_accents_lower(s: &str) -> String {
    s.nfd()
        .filter(|c| !('\u{0300}'..='\u{036f}').contains(c))
        .collect::<String>()
        .to_lowercase()
}

fn slug_core(s: &str) -> String {
    NON_ALNUM
        .replace_all(s, "-")
        .trim_matches('-')
        .chars()
        .take(80)
        .collect()
}

pub fn slugify_title(title: &str) -> String {
    slug_core(&strip_accents_lower(title))
}

fn slugify_heading(text: &str) -> String {
    let s = slug_core(&TAG_RE.replace_all(&strip_accents_lower(text), ""));
    if s.is_empty() {
        "sekcia".into()
    } else {
        s
    }
}

fn plain_text(html: &str) -> String {
    WS_RE.replace_all(&TAG_RE.replace_all(html, " "), " ").trim().to_string()
}

fn inject_h2_ids(html: &str) -> String {
    H2_RE
        .replace_all(html, |c: &regex::Captures| {
            let attrs = &c[1];
            if ID_ATTR.is_match(attrs) {
                return c[0].to_string();
            }
            let inner = &c[2];
            format!("<h2 id=\"{}\"{attrs}>{inner}</h2>", slugify_heading(&plain_text(inner)))
        })
        .into_owned()
}

fn trusted_image_src(src: &str, supabase_url: &str) -> bool {
    let raw = src.trim();
    let lower = raw.to_lowercase();
    if raw.is_empty() || lower.starts_with("javascript:") || lower.starts_with("data:") {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "https" && url.scheme() != "http" {
        return false;
    }
    let host = url.host_str().unwrap_or_default().to_lowercase();
    let host_port = match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.clone(),
    };
    let path = url.path();
    let in_blog_bucket = [BUCKET_BLOG_CONTENT, BUCKET_BLOG_COVERS]
        .iter()
        .any(|b| path.to_lowercase().starts_with(&format!("/storage/v1/object/public/{b}/")));
    if !in_blog_bucket {
        return false;
    }
    let cloud = url.scheme() == "https"
        && host.ends_with(".supabase.co")
        && host.len() > ".supabase.co".len()
        && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    let local = host == "127.0.0.1" || host == "localhost";
    let project = reqwest::Url::parse(supabase_url)
        .ok()
        .map(|p| {
            let h = p.host_str().unwrap_or_default().to_lowercase();
            match p.port() {
                Some(port) => format!("{h}:{port}"),
                None => h,
            }
        })
        .map_or(false, |p| !p.is_empty() && p == host_port);
    cloud || local || project
}

fn img_src(tag: &str) -> String {
    IMG_SRC
        .captures(tag)
        .and_then(|c| c.get(1).or_else(|| c.get(2)).or_else(|| c.get(3)))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default()
}

pub fn sanitize_body_html(html: &str, supabase_url: &str) -> String {
    let trimmed = html.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let tags: HashSet<&str> = [
        "p", "h2", "h3", "h4", "div", "br", "b", "strong", "i", "em", "u", "strike", "s", "ul", "ol", "li",
        "blockquote", "hr", "a", "img", "pre", "code",
    ]
    .into_iter()
    .collect();
    let attrs: HashSet<&str> = ["id", "href", "src", "alt", "width", "height", "loading"].into_iter().collect();
    let purified = ammonia::Builder::default()
        .tags(tags)
        .tag_attributes(Default::default())
        .generic_attributes(attrs)
        .link_rel(None)
        .clean(trimmed)
        .to_string();
    let purified = purified.trim();
    let filtered = IMG_TAG.replace_all(purified, |c: &regex::Captures| {
        let tag = &c[0];
        if trusted_image_src(&img_src(tag), supabase_url) {
            tag.to_string()
        } else {
            String::new()
        }
    });
    IMG_TAG
        .replace_all(&filtered, |c: &regex::Captures| {
            let tag = &c[0];
            if LOADING_ATTR.is_match(tag) {
                tag.to_string()
            } else {
                format!("<img loading=\"lazy\"{}", &tag[4..])
            }
        })
        .into_owned()
}

fn first_image_url(html: &str, supabase_url: &str) -> Option<String> {
    IMG_TAG
        .find_iter(html)
        .map(|m| img_src(m.as_str()).trim().to_string())
        .find(|s| !s.is_empty() && trusted_image_src(s, supabase_url))
}

fn resolve_cover(explicit: Option<&str>, body_html: &str, supabase_url: &str) -> Option<String> {
    match explicit.map(str::trim).filter(|s| !s.is_empty()) {
        Some(e) => Some(e.to_string()),
        None => first_image_url(body_html, supabase_url),
    }
}

fn truncate_excerpt(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max - 1).collect();
    let base = match cut.rfind(' ') {
        Some(i) if cut[..i].chars().count() > 120 => cut[..i].to_string(),
        _ => cut,
    };
    format!("{base}…")
}

fn resolve_excerpt(seo_description: Option<&str>, body_html: &str) -> Option<String> {
    let seo = plain_text(seo_description.unwrap_or(""));
    if !seo.is_empty() {
        return Some(seo);
    }
    let body = plain_text(body_html);
    if body.is_empty() {
        None
    } else {
        Some(truncate_excerpt(&body, 280))
    }
}

fn reading_minutes(html: &str) -> i64 {
    let text = plain_text(html);
    let words = if text.is_empty() { 0 } else { text.split(' ').count() as i64 };
    ((words + 199) / 200).clamp(1, 120)
}

// ---------- DB helpers ----------

fn db_error(action: &str, e: PgError) -> ApiError {
    match e.code.as_str() {
        "23505" => ApiError::conflict("Slug already exists"),
        "23503" => ApiError::bad_request(
            "Could not save post: author profile missing (created_by). Ensure your admin account has a profiles row.",
        ),
        _ => {
            tracing::error!("{action} blog_posts failed: {}", e.message);
            ApiError::server("Could not save blog post")
        }
    }
}

async fn fetch(st: &AppState, id: &str) -> ApiResult<Value> {
    if !is_uuid(id) {
        return Err(ApiError::not_found("Post not found"));
    }
    let data = st
        .supabase
        .from("blog_posts")
        .select("*")
        .eq("id", id)
        .maybe_single()
        .execute()
        .await
        .map_err(|e| db_error("get", e))?
        .data;
    if data.is_null() {
        return Err(ApiError::not_found("Post not found"));
    }
    Ok(data)
}

struct Upsert {
    slug: Option<String>,
    title: String,
    excerpt: Option<String>,
    body_html: String,
    cover_image_url: Option<String>,
    category: String,
    status: Option<String>,
    seo_title: Option<String>,
    seo_description: Option<String>,
    is_featured: Option<bool>,
    reading_time_minutes: Option<i64>,
}

fn validate_upsert(m: &Map<String, Value>) -> ApiResult<Upsert> {
    let mut v = V::new();
    let slug = v.opt_str(m, "slug", 120);
    if let Some(s) = &slug {
        if !SLUG_RE.is_match(s) {
            v.err("slug must be lowercase letters, numbers, and hyphens");
        }
    }
    let title = v.req_str(m, "title", 0, 300);
    let excerpt = v.opt_str(m, "excerpt", 500);
    let body_html = v.req_str(m, "body_html", 0, 200_000);
    let cover_image_url = v.opt_str(m, "cover_image_url", 2000);
    let category = v.opt_enum(m, "category", CATEGORIES);
    if category.is_none() && m.get("category").map_or(true, |x| x.is_null()) {
        v.err(format!("category must be one of the following values: {}", CATEGORIES.join(", ")));
    }
    let status = v.opt_enum(m, "status", STATUSES);
    let seo_title = v.opt_str(m, "seo_title", 200);
    let seo_description = v.opt_str(m, "seo_description", 400);
    let is_featured = v.opt_bool(m, "is_featured");
    let reading_time_minutes = v.opt_int(m, "reading_time_minutes", 1, 120);
    v.finish()?;
    Ok(Upsert {
        slug,
        title,
        excerpt,
        body_html,
        cover_image_url,
        category: category.unwrap_or_default(),
        status,
        seo_title,
        seo_description,
        is_featured,
        reading_time_minutes,
    })
}

fn trimmed_or_null(s: &Option<String>) -> Value {
    match s.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => json!(t),
        None => Value::Null,
    }
}

/// Shared row fields for create/update.
fn content_fields(st: &AppState, b: &Upsert) -> (String, Map<String, Value>) {
    let supabase_url = st.config.supabase_url();
    let body_html = inject_h2_ids(&sanitize_body_html(&b.body_html, &supabase_url));
    let excerpt = match b.excerpt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(e) => Some(e.to_string()),
        None => resolve_excerpt(b.seo_description.as_deref(), &body_html),
    };
    let mut row = Map::new();
    row.insert("title".into(), json!(b.title.trim()));
    row.insert("excerpt".into(), json!(excerpt));
    row.insert("cover_image_url".into(), json!(resolve_cover(b.cover_image_url.as_deref(), &body_html, &supabase_url)));
    row.insert("category".into(), json!(b.category));
    row.insert("reading_time_minutes".into(), json!(b.reading_time_minutes.unwrap_or_else(|| reading_minutes(&body_html))));
    row.insert("seo_title".into(), trimmed_or_null(&b.seo_title));
    row.insert("seo_description".into(), trimmed_or_null(&b.seo_description));
    row.insert("body_html".into(), json!(body_html));
    (body_html, row)
}

// ---------- Handlers ----------

async fn list(State(st): State<AppState>, h: HeaderMap, Query(q): Query<Q>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    st.throttle("blog.list", 60)?;
    let m = query_map(&q);
    let mut v = V::new();
    let limit = v.opt_int(&m, "limit", 1, 200);
    let status = v.opt_enum(&m, "status", &["draft", "published", "all"]);
    let term = v.opt_str(&m, "q", 120);
    v.finish()?;
    let mut query = st
        .supabase
        .from("blog_posts")
        .select("id,slug,title,category,status,published_at,is_featured,created_at,updated_at")
        .order("updated_at", false)
        .limit(limit.unwrap_or(50).clamp(1, 200));
    if let Some(s) = status.filter(|s| s != "all") {
        query = query.eq("status", s.as_str());
    }
    if let Some(t) = term.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
        let cleaned: String = t.chars().filter(|c| *c != '%' && *c != '_').collect();
        query = query.or(&format!("title.ilike.%{cleaned}%,slug.ilike.%{cleaned}%"));
    }
    let data = query.execute().await.map_err(|e| db_error("list", e))?.data;
    let items = if data.is_array() { data } else { json!([]) };
    Ok(Json(json!({ "items": items })))
}

async fn get_one(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    authorize(&st, &h, ACCESS).await?;
    Ok(Json(fetch(&st, &id).await?))
}

async fn create(State(st): State<AppState>, h: HeaderMap, body: Option<Json<Value>>) -> ApiResult<(StatusCode, Json<Value>)> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle("blog.create", 30)?;
    let b = validate_upsert(&body_obj(body))?;
    let slug = match b.slug.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_lowercase(),
        None => slugify_title(&b.title),
    };
    let now = now_iso();
    let status = b.status.clone().unwrap_or_else(|| "draft".into());
    let created_by = st
        .supabase
        .from("profiles")
        .select("id")
        .eq("id", &admin.id)
        .maybe_single()
        .execute()
        .await
        .map(|r| r.data.get("id").cloned().unwrap_or(Value::Null))
        .unwrap_or_else(|e| {
            tracing::warn!("resolveCreatedBy: {}", e.message);
            Value::Null
        });
    let (_, mut row) = content_fields(&st, &b);
    row.insert("slug".into(), json!(slug));
    row.insert("status".into(), json!(status));
    row.insert("published_at".into(), if status == "published" { json!(now) } else { Value::Null });
    row.insert("author_name".into(), json!("Redakcia Jobbie"));
    row.insert("author_role".into(), Value::Null);
    row.insert("author_bio".into(), Value::Null);
    row.insert("author_avatar_color".into(), Value::Null);
    row.insert("tags".into(), json!([]));
    row.insert("is_featured".into(), json!(b.is_featured.unwrap_or(false)));
    row.insert("created_by".into(), created_by);
    row.insert("updated_at".into(), json!(now));
    let data = st
        .supabase
        .from("blog_posts")
        .insert(Value::Object(row))
        .select("*")
        .single()
        .execute()
        .await
        .map_err(|e| db_error("create", e))?
        .data;
    let id = str_or_empty(&data, "id");
    audit::record_detached(&st, &admin.id, "blog.post.created", "blog_post", &id, json!({ "slug": slug, "status": status }));
    Ok((StatusCode::CREATED, Json(data)))
}

async fn update(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle("blog.update", 60)?;
    let b = validate_upsert(&body_obj(body))?;
    let existing = fetch(&st, &id).await?;
    let slug = match b.slug.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_lowercase(),
        None => str_or_empty(&existing, "slug"),
    };
    let now = now_iso();
    let status = b.status.clone().unwrap_or_else(|| str_or_empty(&existing, "status"));
    let published_at = if status == "published" {
        match existing.get("published_at") {
            Some(v) if !v.is_null() => v.clone(),
            _ => json!(now),
        }
    } else {
        Value::Null
    };
    let (_, mut row) = content_fields(&st, &b);
    row.insert("slug".into(), json!(slug));
    row.insert("status".into(), json!(status));
    row.insert("published_at".into(), published_at);
    row.insert(
        "is_featured".into(),
        json!(b.is_featured.unwrap_or_else(|| existing.get("is_featured").and_then(|v| v.as_bool()).unwrap_or(false))),
    );
    row.insert("updated_at".into(), json!(now));
    let data = st
        .supabase
        .from("blog_posts")
        .update(Value::Object(row))
        .eq("id", &id)
        .select("*")
        .single()
        .execute()
        .await
        .map_err(|e| db_error("update", e))?
        .data;
    audit::record_detached(&st, &admin.id, "blog.post.updated", "blog_post", &id, json!({ "slug": slug, "status": status }));
    Ok(Json(data))
}

async fn publish(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle("blog.publish", 30)?;
    let existing = fetch(&st, &id).await?;
    let supabase_url = st.config.supabase_url();
    let body_html = str_or_empty(&existing, "body_html");
    let now = now_iso();
    let published_at = match existing.get("published_at") {
        Some(v) if !v.is_null() => v.clone(),
        _ => json!(now),
    };
    let cover = resolve_cover(existing.get("cover_image_url").and_then(|v| v.as_str()), &body_html, &supabase_url);
    let excerpt = match existing.get("excerpt").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        Some(e) => Some(e.to_string()),
        None => resolve_excerpt(existing.get("seo_description").and_then(|v| v.as_str()), &body_html),
    };
    let data = st
        .supabase
        .from("blog_posts")
        .update(json!({
            "status": "published",
            "published_at": published_at,
            "cover_image_url": cover,
            "excerpt": excerpt,
            "updated_at": now,
        }))
        .eq("id", &id)
        .select("*")
        .single()
        .execute()
        .await
        .map_err(|e| db_error("publish", e))?
        .data;
    audit::record_detached(&st, &admin.id, "blog.post.published", "blog_post", &id, json!({}));
    Ok(Json(data))
}

async fn unpublish(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle("blog.unpublish", 30)?;
    if !is_uuid(&id) {
        return Err(ApiError::not_found("Post not found"));
    }
    let data = st
        .supabase
        .from("blog_posts")
        .update(json!({ "status": "draft", "published_at": null, "updated_at": now_iso() }))
        .eq("id", &id)
        .select("*")
        .single()
        .execute()
        .await
        .map_err(|e| db_error("unpublish", e))?
        .data;
    audit::record_detached(&st, &admin.id, "blog.post.unpublished", "blog_post", &id, json!({}));
    Ok(Json(data))
}

async fn remove(State(st): State<AppState>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle("blog.delete", 20)?;
    if !is_uuid(&id) {
        return Err(ApiError::not_found("Post not found"));
    }
    st.supabase
        .from("blog_posts")
        .delete()
        .eq("id", &id)
        .execute()
        .await
        .map_err(|e| db_error("delete", e))?;
    audit::record_detached(&st, &admin.id, "blog.post.deleted", "blog_post", &id, json!({}));
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SB: &str = "https://abc.supabase.co";

    #[test]
    fn slugs() {
        assert_eq!(slugify_title("Ako nájsť brigádu v Žiline?"), "ako-najst-brigadu-v-ziline");
        assert_eq!(slugify_heading("<b></b>"), "sekcia");
    }

    #[test]
    fn sanitizer_strips_scripts_and_untrusted_images() {
        let html = r#"<p onclick="x()">Ahoj<script>alert(1)</script></p><img src="https://evil.com/a.png"><img src="https://abc.supabase.co/storage/v1/object/public/blog-content/a.png" alt="ok"><a href="javascript:alert(1)">x</a>"#;
        let out = sanitize_body_html(html, SB);
        assert!(!out.contains("script") && !out.contains("onclick") && !out.contains("evil.com"));
        assert!(out.contains(r#"<img loading="lazy" src="https://abc.supabase.co/storage/v1/object/public/blog-content/a.png""#));
        assert!(!out.contains("javascript:"));
        assert!(!out.contains("rel="));
    }

    #[test]
    fn h2_ids_and_excerpt() {
        assert_eq!(inject_h2_ids("<h2>Prvé kroky</h2>"), r#"<h2 id="prve-kroky">Prvé kroky</h2>"#);
        assert_eq!(inject_h2_ids(r#"<h2 id="x">A</h2>"#), r#"<h2 id="x">A</h2>"#);
        let long = "slovo ".repeat(100);
        let ex = resolve_excerpt(None, &long).unwrap();
        assert!(ex.ends_with('…') && ex.chars().count() <= 280);
        assert_eq!(reading_minutes(&long), 1);
    }
}
