//! JOBBIE Admin desktop (Tauri 2). The admin API runs **in this process** (axum on
//! 127.0.0.1) — no Node child process, no native addons, no port-wait polling, which is
//! what made the old Electron + Nest build fail to start.

pub mod api;
pub mod audit;
pub mod auth;
pub mod config;
pub mod error;
pub mod logging;
pub mod server;
pub mod ssh;
pub mod state;
pub mod supabase;
pub mod updater;
pub mod util;

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::Serialize;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

use crate::config::Config;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapStatus {
    /// idle | starting | healthy | failed
    pub state: String,
    pub log_tail: String,
    pub missing_env_keys: Vec<String>,
    pub exit_code: Option<i32>,
    pub env_path: Option<String>,
    pub user_data_path: Option<String>,
    pub is_packaged: bool,
}

pub struct Bootstrap(pub Arc<Mutex<BootstrapStatus>>);

#[tauri::command]
fn api_bootstrap_status(state: tauri::State<'_, Bootstrap>) -> BootstrapStatus {
    let mut s = state.0.lock().clone();
    s.log_tail = logging::tail();
    s
}

#[tauri::command]
fn open_user_data_folder(app: tauri::AppHandle) -> Result<String, String> {
    let dir = user_data_dir(&app);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let env_file = dir.join(".env");
    if !env_file.exists() {
        let _ = std::fs::write(&env_file, ENV_TEMPLATE);
    }
    tauri_plugin_opener::open_path(dir.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| e.to_string())?;
    Ok(dir.to_string_lossy().to_string())
}

const ENV_TEMPLATE: &str = "# JOBBIE Admin — operator overrides (values here win over the bundled config).\n\
# Required: SUPABASE_URL, SUPABASE_SERVICE_ROLE_KEY, SUPABASE_ANON_KEY, SUPABASE_JWT_SECRET, AUDIT_CHAIN_SECRET\n";

/// `%APPDATA%/JOBBIE Admin` (Windows) / `~/Library/Application Support/JOBBIE Admin` (macOS)
/// — same folder the Electron build used, so existing operator `.env` files keep working.
fn user_data_dir(app: &tauri::AppHandle) -> PathBuf {
    app.path()
        .config_dir()
        .map(|d| d.join("JOBBIE Admin"))
        .unwrap_or_else(|_| PathBuf::from("."))
}

fn resolve_config(app: &tauri::AppHandle) -> Config {
    let packaged = !cfg!(debug_assertions);
    let user_data = user_data_dir(app);
    if packaged {
        let resource_dir = app.path().resource_dir().unwrap_or_else(|_| PathBuf::from("."));
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));
        let layers = config::packaged_layers(&resource_dir, &user_data, &exe_dir);
        Config::load(layers, Some(user_data.join(".env")), true)
    } else {
        // Dev: jobbie-admin/.env (CARGO_MANIFEST_DIR = jobbie-admin/src-tauri); the legacy
        // jobbie-admin/api/.env from the Nest era is still read first if it exists.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let dev_env = root.join(".env");
        let mut layers = vec![root.join("api").join(".env"), dev_env.clone()];
        if let Ok(p) = std::env::var("JOBBIE_ADMIN_ENV") {
            layers.push(PathBuf::from(p));
        }
        Config::load(layers, Some(dev_env), false)
    }
}

fn bridge_script(api_base: &str) -> String {
    format!(
        r#"(function () {{
  var invoke = function (cmd, args) {{ return window.__TAURI__.core.invoke(cmd, args || {{}}); }};
  window.jobbieAdmin = {{
    platform: {platform},
    apiBaseUrl: {api},
    getApiBootstrapStatus: function () {{ return invoke('api_bootstrap_status'); }},
    openUserDataFolder: function () {{ return invoke('open_user_data_folder'); }},
    checkForUpdates: function () {{ return invoke('check_for_updates'); }},
    installUpdate: function () {{ return invoke('install_update'); }},
    appVersion: {version}
  }};
}})();"#,
        platform = serde_json::to_string(std::env::consts::OS.replace("windows", "win32").replace("macos", "darwin").as_str()).unwrap(),
        api = serde_json::to_string(api_base).unwrap(),
        version = serde_json::to_string(env!("CARGO_PKG_VERSION")).unwrap(),
    )
}

pub fn run() {
    logging::init();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            api_bootstrap_status,
            open_user_data_folder,
            updater::check_for_updates,
            updater::install_update
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let cfg = resolve_config(&handle);
            let user_data = user_data_dir(&handle);
            let _ = std::fs::create_dir_all(&user_data);
            let missing = cfg.missing_keys();
            let status = Arc::new(Mutex::new(BootstrapStatus {
                state: "starting".into(),
                log_tail: String::new(),
                missing_env_keys: missing.clone(),
                exit_code: None,
                env_path: cfg.edit_path.as_ref().map(|p| p.to_string_lossy().to_string()),
                user_data_path: Some(user_data.to_string_lossy().to_string()),
                is_packaged: !cfg!(debug_assertions),
            }));
            app.manage(Bootstrap(status.clone()));

            for layer in &cfg.layers {
                tracing::info!("env layer {} ({})", layer.display(), if layer.exists() { "found" } else { "absent" });
            }

            let port = cfg.port();
            let mut api_base = format!("http://127.0.0.1:{port}");
            if !missing.is_empty() {
                tracing::error!("Missing required environment variables: {}", missing.join(", "));
                if let Some(p) = &cfg.edit_path {
                    tracing::error!("Edit: {}", p.display());
                }
                status.lock().state = "failed".into();
            } else {
                match server::bind(port) {
                    Ok(listener) => {
                        if let Ok(addr) = listener.local_addr() {
                            api_base = format!("http://127.0.0.1:{}", addr.port());
                        }
                        let data_dir = user_data.clone();
                        let st = state::AppState::new(cfg, data_dir, env!("CARGO_PKG_VERSION").to_string());
                        let status_srv = status.clone();
                        status.lock().state = "healthy".into();
                        tauri::async_runtime::spawn(async move {
                            api::infrastructure::spawn_background_sampler(st.clone());
                            if let Err(e) = server::serve(listener, st).await {
                                tracing::error!("admin API stopped: {e}");
                                let mut s = status_srv.lock();
                                s.state = "failed".into();
                                s.exit_code = Some(1);
                            }
                        });
                    }
                    Err(e) => {
                        tracing::error!("Could not bind 127.0.0.1:{port}..{}: {e}", port + 10);
                        status.lock().state = "failed".into();
                    }
                }
            }

            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("JOBBIE Admin")
                .inner_size(1200.0, 800.0)
                .min_inner_size(900.0, 600.0)
                .initialization_script(&bridge_script(&api_base))
                .build()?;

            updater::schedule_check(handle);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running JOBBIE Admin");
}
