//! `admin/storage/uploads` — blog image uploads: init (pending row + signed upload URL),
//! finalize (download, magic-byte sniff, size check, public URL). The UI uploads the bytes
//! with `uploadToSignedUrl`; the service role key never leaves this process.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::post;
use axum::{Json, Router};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};

use crate::audit::now_iso;
use crate::auth::{authorize, Access, Scope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::util::{body_obj, is_uuid, str_or_empty, V};

pub const BUCKET_BLOG_COVERS: &str = "blog-covers";
pub const BUCKET_BLOG_CONTENT: &str = "blog-content";
pub const BLOG_IMAGE_MAX_BYTES: i64 = 5 * 1024 * 1024;
const BLOG_IMAGE_MIMES: &[&str] = &["image/jpeg", "image/png", "image/webp", "image/gif"];
const ACCESS: Access = Access::admin(&[Scope::Blog]).recent();

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/storage/uploads/init", post(init))
        .route("/admin/storage/uploads/{upload_id}/finalize", post(finalize))
}

fn assert_max_bytes(size: i64, max: i64) -> ApiResult<()> {
    if size > max {
        let mb = ((max as f64) / 1024.0 / 1024.0).round() as i64;
        return Err(ApiError::bad_request(format!("File is too large (max {mb} MB).")));
    }
    Ok(())
}

static UNSAFE_CHARS: Lazy<Regex> = Lazy::new(|| Regex::new(r"[^A-Za-z0-9_.\- ()\[\]]+").unwrap());

/// `parseImageFilename` → (original filename, lowercase extension).
pub fn parse_image_filename(original: &str) -> ApiResult<(String, String)> {
    let raw = original.trim();
    if raw.is_empty() || raw.contains("..") || raw.contains('/') || raw.contains('\\') {
        return Err(ApiError::bad_request("Invalid filename."));
    }
    let sanitized: String = UNSAFE_CHARS.replace_all(raw, "_").chars().take(200).collect();
    let lower = sanitized.to_lowercase();
    let parts: Vec<&str> = lower.split('.').collect();
    if parts.len() < 2 {
        return Err(ApiError::bad_request("File must have an extension."));
    }
    let ext = parts.last().copied().unwrap_or_default();
    if !matches!(ext, "jpg" | "jpeg" | "png" | "webp" | "gif") {
        return Err(ApiError::bad_request("File type is not allowed."));
    }
    Ok((raw.chars().take(255).collect(), ext.to_string()))
}

pub fn normalize_mime(mime: &str) -> String {
    let raw = mime.split(';').next().unwrap_or("").trim().to_lowercase();
    if raw == "image/jpg" {
        "image/jpeg".into()
    } else {
        raw
    }
}

fn assert_declared_mime(mime: &str) -> ApiResult<String> {
    let n = normalize_mime(mime);
    if n.is_empty() {
        return Err(ApiError::bad_request("MIME type is required."));
    }
    if !BLOG_IMAGE_MIMES.contains(&n.as_str()) {
        return Err(ApiError::bad_request("File type is not allowed."));
    }
    Ok(n)
}

/// `assertAllowedFileMime` — magic-byte detection must be an allowed image and match the declared type.
pub fn sniff_image(buf: &[u8], declared: &str) -> ApiResult<String> {
    let svg = || ApiError::bad_request("SVG uploads are not allowed.");
    if declared == "image/svg+xml" {
        return Err(svg());
    }
    let detected = infer::get(buf)
        .map(|t| t.mime_type().to_string())
        .ok_or_else(|| ApiError::bad_request("Could not detect file type from content."))?;
    if detected == "image/svg+xml" {
        return Err(svg());
    }
    if !BLOG_IMAGE_MIMES.contains(&detected.as_str()) {
        return Err(ApiError::bad_request("File type is not allowed."));
    }
    let declared = declared.split(';').next().unwrap_or("").trim().to_lowercase();
    if !declared.is_empty() && declared != detected && !(declared == "image/jpg" && detected == "image/jpeg") {
        return Err(ApiError::bad_request("Declared file type does not match file content."));
    }
    Ok(detected)
}

async fn fail_upload(st: &AppState, id: &str, bucket: &str, path: &str) {
    let _ = st.supabase.storage_remove(bucket, &[path.to_string()]).await;
    let _ = st
        .supabase
        .from("storage_pending_uploads")
        .update(json!({ "status": "failed" }))
        .eq("id", id)
        .execute()
        .await;
}

async fn init(State(st): State<AppState>, h: HeaderMap, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle("storage.init", 20)?;
    let m = body_obj(body);
    let mut v = V::new();
    let filename = v.req_str(&m, "originalFilename", 0, 255);
    let mime = v.req_str(&m, "mimeType", 0, 120);
    let size = v.req_int(&m, "sizeBytes", 1, BLOG_IMAGE_MAX_BYTES);
    let purpose = v.opt_enum(&m, "purpose", &["blog_cover", "blog_content"]).unwrap_or_else(|| "blog_cover".into());
    v.finish()?;

    let bucket = if purpose == "blog_content" { BUCKET_BLOG_CONTENT } else { BUCKET_BLOG_COVERS };
    assert_max_bytes(size, BLOG_IMAGE_MAX_BYTES)?;
    let (original, ext) = parse_image_filename(&filename)?;
    let declared = assert_declared_mime(&mime)?;
    let object_path = format!(
        "admin/{}/{}.{}",
        admin.id,
        uuid::Uuid::new_v4(),
        if ext == "jpeg" { "jpg" } else { ext.as_str() }
    );

    let row = st
        .supabase
        .from("storage_pending_uploads")
        .insert(json!({
            "user_id": admin.id,
            "bucket_id": bucket,
            "object_path": object_path,
            "purpose": purpose,
            "entity_id": null,
            "original_filename": original,
            "sanitized_filename": original,
            "declared_mime": declared,
            "extension": ext,
            "expected_size_bytes": size,
            "status": "pending",
        }))
        .select("id")
        .single()
        .execute()
        .await
        .map_err(|e| ApiError::bad_request(if e.message.is_empty() { "Could not create upload record.".into() } else { e.message }))?;
    let upload_id = str_or_empty(&row.data, "id");
    if upload_id.is_empty() {
        return Err(ApiError::bad_request("Could not create upload record."));
    }

    let signed = match st.supabase.storage_signed_upload_url(bucket, &object_path).await {
        Ok(s) if s.get("token").map_or(false, |t| t.is_string()) => s,
        other => {
            fail_upload(&st, &upload_id, bucket, &object_path).await;
            let msg = other.err().map(|e| e.message).filter(|m| !m.is_empty());
            return Err(ApiError::bad_request(msg.unwrap_or_else(|| "Could not create signed upload URL.".into())));
        }
    };
    Ok(Json(json!({
        "uploadId": upload_id,
        "bucket": bucket,
        "path": signed.get("path").cloned().unwrap_or(json!(object_path)),
        "token": signed["token"],
    })))
}

async fn finalize(State(st): State<AppState>, h: HeaderMap, Path(upload_id): Path<String>, body: Option<Json<Value>>) -> ApiResult<Json<Value>> {
    let admin = authorize(&st, &h, ACCESS).await?;
    st.throttle("storage.finalize", 20)?;
    let m = body_obj(body);
    let mut v = V::new();
    let reported = v.opt_int(&m, "reportedSizeBytes", 1, BLOG_IMAGE_MAX_BYTES);
    v.finish()?;

    let not_found = || ApiError::bad_request("Upload not found.");
    if !is_uuid(&upload_id) {
        return Err(not_found());
    }
    let pending = st
        .supabase
        .from("storage_pending_uploads")
        .select("id,bucket_id,object_path,declared_mime,status,user_id")
        .eq("id", &upload_id)
        .maybe_single()
        .execute()
        .await?
        .data;
    if pending.is_null() || str_or_empty(&pending, "user_id") != admin.id {
        return Err(not_found());
    }
    if str_or_empty(&pending, "status") != "pending" {
        return Err(ApiError::conflict("Upload already finalized."));
    }
    let id = str_or_empty(&pending, "id");
    let bucket = str_or_empty(&pending, "bucket_id");
    let path = str_or_empty(&pending, "object_path");

    let buf = match st.supabase.storage_download(&bucket, &path).await {
        Ok(b) => b,
        Err(_) => {
            fail_upload(&st, &id, &bucket, &path).await;
            return Err(ApiError::bad_request("Uploaded file not found. Please try again."));
        }
    };
    assert_max_bytes(buf.len() as i64, BLOG_IMAGE_MAX_BYTES)?;
    if let Some(r) = reported {
        assert_max_bytes(r, BLOG_IMAGE_MAX_BYTES)?;
    }
    let mime = sniff_image(&buf, &str_or_empty(&pending, "declared_mime"))?;
    let public_url = st.supabase.storage_public_url(&bucket, &path);
    let _ = st
        .supabase
        .from("storage_pending_uploads")
        .update(json!({ "status": "completed", "completed_at": now_iso() }))
        .eq("id", &id)
        .execute()
        .await;
    Ok(Json(json!({
        "publicUrl": public_url,
        "storagePath": path,
        "mime": mime,
        "size": buf.len(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_rules() {
        assert_eq!(parse_image_filename("Fotka leto.JPEG").unwrap().1, "jpeg");
        assert!(parse_image_filename("../x.png").is_err());
        assert!(parse_image_filename("noext").is_err());
        assert!(parse_image_filename("evil.svg").is_err());
        assert_eq!(parse_image_filename("čaj.png").unwrap().0, "čaj.png");
    }

    #[test]
    fn sniff_matches_declared() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
        assert_eq!(sniff_image(&png, "image/png").unwrap(), "image/png");
        assert!(sniff_image(&png, "image/jpeg").is_err());
        assert!(sniff_image(b"<svg></svg>", "image/png").is_err());
        assert!(sniff_image(&png, "image/svg+xml").is_err());
    }
}
