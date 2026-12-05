//! Auto-update (implemented in the packaging step).

#[tauri::command]
pub async fn check_for_updates() -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({ "available": false }))
}

#[tauri::command]
pub async fn install_update() -> Result<(), String> {
    Err("Updates are not configured".into())
}

pub fn schedule_check(_app: tauri::AppHandle) {}
