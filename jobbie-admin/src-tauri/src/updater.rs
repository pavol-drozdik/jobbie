//! Auto-update from private GitHub Releases (same repo + read-only token as the Electron build).
//!
//! Flow (mirrors the old electron-updater UX, Slovak dialogs):
//! 12 s after start → find newest `vX.Y.Z` release with an asset for this platform →
//! "Stiahnuť / Neskôr" → download (taskbar progress) → "Reštartovať / Neskôr" → install.
//! Windows: NSIS installer in passive mode (`/P /R /UPDATE`, relaunches the app).
//! macOS: `JOBBIE-Admin-<v>-mac.app.tar.gz` replaces the running `.app` bundle, then reopens it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::io::AsyncWriteExt;

const OWNER: &str = "Pr3vestTheDuck";
const REPO: &str = "jobbie";
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(12);

#[derive(Clone, Debug)]
pub struct Release {
    pub version: semver::Version,
    pub asset_name: String,
    pub asset_api_url: String,
}

static PENDING: Lazy<Mutex<Option<Release>>> = Lazy::new(|| Mutex::new(None));
static BUSY: Lazy<Mutex<bool>> = Lazy::new(|| Mutex::new(false));

fn token(app: &AppHandle) -> Option<String> {
    let from_file = app
        .path()
        .resource_dir()
        .ok()
        .and_then(|d| std::fs::read_to_string(d.join("github-update-token")).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    from_file.or_else(|| std::env::var("ADMIN_GITHUB_UPDATE_TOKEN").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
}

fn current_version(app: &AppHandle) -> semver::Version {
    app.package_info().version.clone()
}

/// Asset that installs this platform's build.
pub fn platform_asset(name: &str) -> bool {
    let n = name.to_lowercase();
    if cfg!(target_os = "windows") {
        n.starts_with("jobbie-admin-") && n.ends_with("-setup.exe")
    } else if cfg!(target_os = "macos") {
        n.starts_with("jobbie-admin-") && n.ends_with(".app.tar.gz")
    } else {
        false
    }
}

/// Newest non-draft, non-prerelease `v*` release newer than `current` with a platform asset.
pub fn pick_release(releases: &Value, current: &semver::Version) -> Option<Release> {
    releases
        .as_array()?
        .iter()
        .filter(|r| r["draft"] != json!(true) && r["prerelease"] != json!(true))
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            let version = semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
            let asset = r["assets"].as_array()?.iter().find(|a| a["name"].as_str().is_some_and(platform_asset))?;
            Some(Release {
                version,
                asset_name: asset["name"].as_str()?.to_string(),
                asset_api_url: asset["url"].as_str()?.to_string(),
            })
        })
        .filter(|r| &r.version > current)
        .max_by(|a, b| a.version.cmp(&b.version))
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("jobbie-admin-updater/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_default()
}

async fn find_update(app: &AppHandle) -> Result<Option<Release>, String> {
    let Some(tok) = token(app) else {
        return Err("Auto-update disabled (no GitHub update token).".into());
    };
    let res = http()
        .get(format!("https://api.github.com/repos/{OWNER}/{REPO}/releases?per_page=30"))
        .bearer_auth(tok)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("GitHub releases HTTP {}", res.status().as_u16()));
    }
    let releases: Value = res.json().await.map_err(|e| e.to_string())?;
    Ok(pick_release(&releases, &current_version(app)))
}

fn set_progress(app: &AppHandle, pct: Option<u64>) {
    if let Some(w) = app.get_webview_window("main") {
        let state = match pct {
            Some(p) => tauri::window::ProgressBarState { status: Some(tauri::window::ProgressBarStatus::Normal), progress: Some(p) },
            None => tauri::window::ProgressBarState { status: Some(tauri::window::ProgressBarStatus::None), progress: None },
        };
        let _ = w.set_progress_bar(state);
    }
}

async fn download(app: &AppHandle, rel: &Release) -> Result<PathBuf, String> {
    let tok = token(app).ok_or("no update token")?;
    let dir = app
        .path()
        .app_cache_dir()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("updates");
    tokio::fs::create_dir_all(&dir).await.map_err(|e| e.to_string())?;
    let dest = dir.join(&rel.asset_name);
    let res = http()
        .get(&rel.asset_api_url)
        .bearer_auth(tok)
        .header("Accept", "application/octet-stream")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("Download HTTP {}", res.status().as_u16()));
    }
    let total = res.content_length().unwrap_or(0);
    let tmp = dest.with_extension("part");
    let mut file = tokio::fs::File::create(&tmp).await.map_err(|e| e.to_string())?;
    let mut stream = res.bytes_stream();
    let mut done: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        file.write_all(&chunk).await.map_err(|e| e.to_string())?;
        done += chunk.len() as u64;
        if total > 0 {
            set_progress(app, Some(done * 100 / total));
        }
    }
    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);
    if total > 0 && done != total {
        return Err("Download incomplete".into());
    }
    let _ = tokio::fs::remove_file(&dest).await;
    tokio::fs::rename(&tmp, &dest).await.map_err(|e| e.to_string())?;
    set_progress(app, None);
    Ok(dest)
}

#[cfg(target_os = "windows")]
fn install(app: &AppHandle, file: &Path) -> Result<(), String> {
    std::process::Command::new(file)
        .args(["/P", "/R", "/UPDATE"])
        .spawn()
        .map_err(|e| format!("Cannot start installer: {e}"))?;
    app.exit(0);
    Ok(())
}

#[cfg(target_os = "macos")]
fn install(app: &AppHandle, file: &Path) -> Result<(), String> {
    // .../JOBBIE Admin.app/Contents/MacOS/<exe> → .../JOBBIE Admin.app
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bundle = exe
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or("Not running from an .app bundle")?
        .to_path_buf();
    let stage = file.with_extension("").with_extension("staged");
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
    let status = std::process::Command::new("tar")
        .arg("-xzf")
        .arg(file)
        .arg("-C")
        .arg(&stage)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("Cannot extract update".into());
    }
    let new_app = std::fs::read_dir(&stage)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or("Update archive has no .app")?;
    let q = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
    let script = format!(
        "while kill -0 {pid} 2>/dev/null; do sleep 0.3; done; \
         rm -rf {old}; mv {app} {old} && mv {new} {app} && rm -rf {old} {stage}; \
         xattr -cr {app} 2>/dev/null; open {app}",
        pid = std::process::id(),
        app = q(&bundle),
        old = q(&bundle.with_extension("app.old")),
        new = q(&new_app),
        stage = q(&stage),
    );
    std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .spawn()
        .map_err(|e| e.to_string())?;
    app.exit(0);
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn install(_app: &AppHandle, _file: &Path) -> Result<(), String> {
    Err("Auto-update is not supported on this platform".into())
}

fn ask(app: &AppHandle, title: &str, message: String, ok: &str) -> bool {
    app.dialog()
        .message(message)
        .title(title)
        .kind(MessageDialogKind::Info)
        .buttons(MessageDialogButtons::OkCancelCustom(ok.into(), "Neskôr".into()))
        .blocking_show()
}

/// Download (after confirmation) and install a found release.
async fn offer(app: &AppHandle, rel: Release) -> Result<(), String> {
    {
        let mut busy = BUSY.lock();
        if *busy {
            return Ok(());
        }
        *busy = true;
    }
    let result = async {
        let v = rel.version.to_string();
        let (a, r) = (app.clone(), rel.clone());
        let yes = tauri::async_runtime::spawn_blocking(move || {
            ask(&a, "JOBBIE Admin — aktualizácia", format!("Je k dispozícii verzia {}.\n\nStiahnuť a nainštalovať aktualizáciu?", r.version), "Stiahnuť")
        })
        .await
        .unwrap_or(false);
        if !yes {
            return Ok(());
        }
        let file = download(app, &rel).await.inspect_err(|_| set_progress(app, None))?;
        let a = app.clone();
        let restart = tauri::async_runtime::spawn_blocking(move || {
            ask(&a, "JOBBIE Admin — aktualizácia pripravená", format!("Verzia {v} je pripravená.\n\nReštartovať aplikáciu a dokončiť inštaláciu?"), "Reštartovať")
        })
        .await
        .unwrap_or(false);
        if restart {
            install(app, &file)?;
        } else {
            *PENDING.lock() = Some(rel);
        }
        Ok(())
    }
    .await;
    *BUSY.lock() = false;
    result
}

/// Bridge: `window.jobbieAdmin.checkForUpdates()` → `{ available, version?, current, error? }`.
#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<Value, String> {
    let current = current_version(&app).to_string();
    match find_update(&app).await {
        Ok(Some(rel)) => {
            let version = rel.version.to_string();
            *PENDING.lock() = Some(rel);
            Ok(json!({ "available": true, "version": version, "current": current }))
        }
        Ok(None) => Ok(json!({ "available": false, "current": current })),
        Err(e) => Ok(json!({ "available": false, "current": current, "error": e })),
    }
}

/// Bridge: `window.jobbieAdmin.installUpdate()` — runs the confirm/download/install flow.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), String> {
    let pending = PENDING.lock().clone();
    let rel = match pending {
        Some(r) => r,
        None => find_update(&app).await?.ok_or("Aplikácia je aktuálna.")?,
    };
    offer(&app, rel).await
}

/// Release builds only: check once shortly after start.
pub fn schedule_check(app: AppHandle) {
    if cfg!(debug_assertions) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK_DELAY).await;
        match find_update(&app).await {
            Ok(Some(rel)) => {
                if let Err(e) = offer(&app, rel).await {
                    tracing::error!("auto-update failed: {e}");
                }
            }
            Ok(None) => tracing::info!("App is up to date."),
            Err(e) => tracing::warn!("update check: {e}"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_newest_platform_release() {
        let asset = if cfg!(target_os = "windows") { "JOBBIE-Admin-2.1.0-Setup.exe" } else { "JOBBIE-Admin-2.1.0-mac.app.tar.gz" };
        let releases = json!([
            { "tag_name": "v2.0.5", "draft": false, "prerelease": false, "assets": [{ "name": asset.replace("2.1.0", "2.0.5"), "url": "u1" }] },
            { "tag_name": "v2.1.0", "draft": false, "prerelease": false, "assets": [{ "name": asset, "url": "u2" }] },
            { "tag_name": "v9.0.0", "draft": true, "prerelease": false, "assets": [{ "name": asset, "url": "u3" }] },
            { "tag_name": "backend-1", "draft": false, "prerelease": false, "assets": [] },
        ]);
        let cur = semver::Version::parse("2.0.0").unwrap();
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            let r = pick_release(&releases, &cur).unwrap();
            assert_eq!(r.version.to_string(), "2.1.0");
            assert_eq!(r.asset_api_url, "u2");
            assert!(pick_release(&releases, &semver::Version::parse("2.1.0").unwrap()).is_none());
        }
    }
}
