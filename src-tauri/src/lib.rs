use std::process::Command;

use music2apple_core::config::{clear_cache_files, get_app_dir, PublicConfig};
use music2apple_core::controller::{
    AppController, ConfigUpdatePayload, StatusSnapshot, VerifyAndSaveResult,
    VerifyCredentialsPayload,
};
use music2apple_core::logging::{LogBuffer, LogLevel, MAX_LOG_LINES};
use serde_json::{json, Value};
use tauri::image::Image;
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, State, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

const ICON_NCM_BYTES: &[u8] = include_bytes!("../icons/icon.png");
const ICON_QQ_BYTES: &[u8] = include_bytes!("../../assets/icon2.png");
const TRAY_ID: &str = "main-tray";

fn apply_app_branding(app: &AppHandle, is_qq: bool) {
    let title = if is_qq {
        "Music2Apple · QQ音乐"
    } else {
        "Music2Apple · 网易云音乐"
    };
    let icon_bytes = if is_qq { ICON_QQ_BYTES } else { ICON_NCM_BYTES };
    let icon = Image::from_bytes(icon_bytes).ok();

    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_title(title);
        if let Some(ref img) = icon {
            let _ = win.set_icon(img.clone());
        }
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(title));
        if let Some(img) = icon {
            let _ = tray.set_icon(Some(img));
        }
    }
}

struct AppState {
    controller: AppController,
}

#[tauri::command]
fn get_config(state: State<'_, AppState>) -> PublicConfig {
    state.controller.get_public_config()
}

#[tauri::command]
async fn update_config(
    app: AppHandle,
    state: State<'_, AppState>,
    payload: ConfigUpdatePayload,
) -> Result<Value, String> {
    let mode_updated = payload.app_mode.is_some();
    let updated = state
        .controller
        .update_config(payload)
        .await
        .map_err(|e| e.to_string())?;
    if mode_updated {
        apply_app_branding(&app, updated.app_mode == "qq");
    }
    Ok(json!({ "ok": true, "config": updated }))
}

#[tauri::command]
async fn verify_and_save_credentials(
    state: State<'_, AppState>,
    payload: VerifyCredentialsPayload,
) -> Result<VerifyAndSaveResult, String> {
    state
        .controller
        .verify_and_save_credentials(payload)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_status(state: State<'_, AppState>) -> Result<StatusSnapshot, String> {
    Ok(state.controller.get_status().await)
}

#[tauri::command]
async fn start_check(state: State<'_, AppState>) -> Result<Value, String> {
    if state.controller.start_check().await {
        Ok(json!({ "ok": true, "started": "check" }))
    } else {
        Err("已有任务正在运行".to_string())
    }
}

#[tauri::command]
async fn start_sync(
    state: State<'_, AppState>,
    dry_run: bool,
    force: bool,
) -> Result<Value, String> {
    let action = if dry_run { "dry_run" } else { "sync" };
    if state.controller.start_sync(action, dry_run, force).await {
        Ok(json!({ "ok": true, "started": action }))
    } else {
        Err("已有任务正在运行".to_string())
    }
}

#[tauri::command]
async fn list_playlists(state: State<'_, AppState>) -> Result<Value, String> {
    if state.controller.start_list_playlists().await {
        Ok(json!({ "ok": true, "started": "list_playlists" }))
    } else {
        Err("已有任务正在运行".to_string())
    }
}

#[tauri::command]
async fn import_playlist(
    state: State<'_, AppState>,
    playlist_ref: String,
    target_name: String,
    dry_run: bool,
    replace_existing: bool,
) -> Result<Value, String> {
    let trimmed = playlist_ref.trim().to_string();
    if trimmed.is_empty() {
        return Err("请输入网易云歌单分享链接或 ID。".to_string());
    }
    let action = if dry_run {
        "import_dry_run"
    } else {
        "import_playlist"
    };
    if state
        .controller
        .start_import_playlist(trimmed, target_name, dry_run, replace_existing)
        .await
    {
        Ok(json!({ "ok": true, "started": action }))
    } else {
        Err("已有任务正在运行".to_string())
    }
}

#[tauri::command]
async fn start_sync_favorites(
    state: State<'_, AppState>,
    dry_run: bool,
) -> Result<Value, String> {
    let action = if dry_run {
        "sync_favorites_dry"
    } else {
        "sync_favorites"
    };
    if state.controller.start_sync_favorites(dry_run).await {
        Ok(json!({ "ok": true, "started": action }))
    } else {
        Err("已有任务正在运行".to_string())
    }
}

#[tauri::command]
fn clear_cache(state: State<'_, AppState>, target: String) -> Result<Value, String> {
    let cfg = state.controller.get_config();
    let (removed, freed) = clear_cache_files(&cfg, &target).map_err(|e| e.to_string())?;
    state.controller.logs.info(format!(
        "已清理缓存（target={target}，删除 {removed} 个文件，释放 {freed} 字节）"
    ));
    Ok(json!({ "ok": true, "removed": removed, "freed_bytes": freed }))
}

#[tauri::command]
fn clear_logs(state: State<'_, AppState>) -> Value {
    state.controller.logs.clear();
    json!({ "ok": true })
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_autostart(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> Result<bool, String> {
    let mgr = app.autolaunch();
    if enabled {
        mgr.enable().map_err(|e| e.to_string())?;
        state.controller.logs.info("已开启开机自动启动（静默驻留托盘）。");
    } else {
        mgr.disable().map_err(|e| e.to_string())?;
        state.controller.logs.info("已取消开机自动启动。");
    }
    mgr.is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
fn open_data_dir() -> Result<String, String> {
    let dir = get_app_dir();
    let dir_str = dir.to_string_lossy().into_owned();
    #[cfg(target_os = "windows")]
    let status = Command::new("explorer").arg(&dir).spawn();
    #[cfg(target_os = "macos")]
    let status = Command::new("open").arg(&dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = Command::new("xdg-open").arg(&dir).spawn();
    status
        .map(|_| dir_str)
        .map_err(|e| format!("无法打开数据目录: {e}"))
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("仅允许打开 http/https 链接。".to_string());
    }
    #[cfg(target_os = "windows")]
    let status = Command::new("cmd")
        .args(["/C", "start", "", trimmed])
        .spawn();
    #[cfg(target_os = "macos")]
    let status = Command::new("open").arg(trimmed).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = Command::new("xdg-open").arg(trimmed).spawn();
    status
        .map(|_| ())
        .map_err(|e| format!("无法打开浏览器链接: {e}"))
}

fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

pub fn run() {
    let logs = LogBuffer::new(MAX_LOG_LINES, cfg!(debug_assertions), LogLevel::Info);
    let controller = AppController::new(logs);
    let start_minimized = std::env::args().any(|a| a == "--minimized");

    let controller_for_setup = controller.clone();
    let controller_for_exit = controller.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .manage(AppState {
            controller: controller.clone(),
        })
        .setup(move |app| {
            // Start daily auto-sync scheduler on Tauri's async runtime.
            tauri::async_runtime::spawn(controller_for_setup.clone().run_scheduler_loop());

            // Build system tray menu.
            let show_item = MenuItemBuilder::with_id("show", "显示主窗口").build(app)?;
            let sync_item = MenuItemBuilder::with_id("sync_now", "立即同步日推").build(app)?;
            let quit_item = MenuItemBuilder::with_id("quit", "退出程序").build(app)?;

            let menu = MenuBuilder::new(app)
                .items(&[&show_item, &sync_item, &quit_item])
                .build()?;

            let tray_ctrl = controller_for_setup.clone();
            let mut tray_builder = TrayIconBuilder::with_id(TRAY_ID)
                .menu(&menu)
                .tooltip("Music2Apple")
                .show_menu_on_left_click(false)
                .on_menu_event(move |app, event| match event.id().as_ref() {
                    "show" => show_main_window(app),
                    "sync_now" => {
                        let c = tray_ctrl.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = c.start_sync("sync", false, false).await;
                        });
                    }
                    "quit" => {
                        tray_ctrl.stop();
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let _tray = tray_builder.build(app)?;

            // Apply initial window/tray icon & title according to persisted APP_MODE.
            apply_app_branding(app.handle(), controller_for_setup.get_config().is_qq_mode());

            // Handle close-to-tray when daily auto-sync is enabled.
            if let Some(win) = app.get_webview_window("main") {
                if start_minimized {
                    let _ = win.hide();
                }
                let win_clone = win.clone();
                let close_ctrl = controller_for_setup.clone();
                win.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        if close_ctrl.get_config().auto_sync_enabled {
                            api.prevent_close();
                            let _ = win_clone.hide();
                        } else {
                            close_ctrl.stop();
                        }
                    }
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            update_config,
            verify_and_save_credentials,
            get_status,
            start_check,
            start_sync,
            list_playlists,
            import_playlist,
            start_sync_favorites,
            clear_cache,
            clear_logs,
            get_autostart,
            set_autostart,
            open_data_dir,
            open_external_url,
        ])
        .build(tauri::generate_context!())
        .expect("error while building 163music2Apple desktop app")
        .run(move |_app, event| {
            if let tauri::RunEvent::ExitRequested { .. } = event {
                controller_for_exit.stop();
            }
        });
}
