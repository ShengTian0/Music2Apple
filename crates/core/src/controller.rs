use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Local, NaiveDateTime};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, RwLock};

use crate::config::{load_config, save_env_updates, Config, PublicConfig};
use crate::error::{AppError, Result};
use crate::logging::{LogBuffer, LogEntry};
use crate::models::{CheckReport, FavoriteSyncReport, PlaylistSummary, SyncReport, SyncState};
use crate::netease::NetEaseClient;
use crate::qqmusic::QQMusicClient;
use crate::scheduler::{compute_next_run, evaluate_auto_sync, parse_hhmm};
use crate::sync::{
    load_state, run_check_report, run_import_playlist_report_with_progress,
    run_sync_favorites_report, run_sync_report_with_progress, LiveMatchHandle, LiveMatchState,
};

/// Request payload for updating `.env` settings from Web/Desktop UI.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConfigUpdatePayload {
    #[serde(default)]
    pub app_mode: Option<String>,
    #[serde(default)]
    pub ncm_cookie: Option<String>,
    #[serde(default)]
    pub clear_ncm_cookie: bool,
    #[serde(default)]
    pub qq_cookie: Option<String>,
    #[serde(default)]
    pub clear_qq_cookie: bool,
    #[serde(default)]
    pub apple_media_user_token: Option<String>,
    #[serde(default)]
    pub clear_apple_token: bool,
    #[serde(default)]
    pub apple_storefront: Option<String>,
    #[serde(default)]
    pub apple_playlist_name: Option<String>,
    #[serde(default)]
    pub apple_playlist_description: Option<String>,
    #[serde(default)]
    pub qq_apple_playlist_name: Option<String>,
    #[serde(default)]
    pub qq_apple_playlist_description: Option<String>,
    #[serde(default)]
    pub min_match_score: Option<f64>,
    #[serde(default)]
    pub request_delay: Option<f64>,
    #[serde(default)]
    pub auto_sync_enabled: Option<bool>,
    #[serde(default)]
    pub auto_sync_time: Option<String>,
    #[serde(default)]
    pub auto_sync_favorites: Option<bool>,
    #[serde(default)]
    pub web_access_token: Option<String>,
    #[serde(default)]
    pub clear_web_access_token: bool,
}

/// Request payload for verifying credentials before saving to `.env`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct VerifyCredentialsPayload {
    #[serde(default)]
    pub ncm_cookie: Option<String>,
    #[serde(default)]
    pub qq_cookie: Option<String>,
    #[serde(default)]
    pub apple_media_user_token: Option<String>,
}

/// Result of verifying (and conditionally saving) NetEase + Apple Music credentials.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyAndSaveResult {
    pub ok: bool,
    pub saved: bool,
    pub message: String,
    pub report: CheckReport,
    pub config: PublicConfig,
}

/// Runtime status snapshot served by `/api/status` and Tauri `get_status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub app_mode: String,
    pub running: bool,
    pub current_action: String,
    pub last_error: String,
    pub last_check: Option<CheckReport>,
    pub last_sync_report: Option<SyncReport>,
    pub last_favorites_report: Option<FavoriteSyncReport>,
    pub playlists: Vec<PlaylistSummary>,
    pub state: SyncState,
    pub next_auto_run: String,
    pub logs: Vec<LogEntry>,
    pub platform: String,
}

#[derive(Default)]
struct ControllerState {
    running: bool,
    current_action: String,
    last_error: String,
    last_check: Option<CheckReport>,
    last_sync_report: Option<SyncReport>,
    last_favorites_report: Option<FavoriteSyncReport>,
    playlists: Vec<PlaylistSummary>,
    attempt_date: String,
    attempts_today: u32,
    last_attempt_at: Option<NaiveDateTime>,
}

/// Shared application controller orchestrating config, background tasks, logs, and daily scheduling.
#[derive(Clone)]
pub struct AppController {
    state: Arc<RwLock<ControllerState>>,
    live_match: LiveMatchHandle,
    pub logs: LogBuffer,
    shutdown: Arc<Notify>,
}

impl AppController {
    pub fn new(logs: LogBuffer) -> Self {
        Self {
            state: Arc::new(RwLock::new(ControllerState::default())),
            live_match: Arc::new(Mutex::new(LiveMatchState::default())),
            logs,
            shutdown: Arc::new(Notify::new()),
        }
    }

    fn clear_live_match(&self) {
        if let Ok(mut guard) = self.live_match.lock() {
            *guard = LiveMatchState::default();
        }
    }

    pub fn get_config(&self) -> Config {
        load_config(None, true)
    }

    pub fn compute_next_run_text(&self, cfg: &Config) -> String {
        let sync_state = load_state(cfg.active_state_file());
        compute_next_run(
            cfg.auto_sync_enabled,
            &cfg.auto_sync_time,
            &sync_state,
            Local::now().naive_local(),
        )
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
    }

    pub fn get_public_config(&self) -> PublicConfig {
        let cfg = self.get_config();
        let next = self.compute_next_run_text(&cfg);
        PublicConfig::from_config(&cfg, next)
    }

    pub async fn update_config(&self, payload: ConfigUpdatePayload) -> Result<PublicConfig> {
        let prev_mode = self.get_config().app_mode;
        let mut updates = BTreeMap::new();
        let mut mode_changed = false;

        if let Some(mode) = payload.app_mode {
            let norm = mode.trim().to_ascii_lowercase();
            let normalized = match norm.as_str() {
                "qq" | "qqmusic" => "qq",
                "netease" | "163" | "163music" => "netease",
                other => {
                    return Err(AppError::Config(format!(
                        "不支持的模式: {other}（仅支持 netease 或 qq）"
                    )))
                }
            };
            if normalized != prev_mode {
                mode_changed = true;
            }
            updates.insert("APP_MODE".to_string(), normalized.to_string());
        }

        if let Some(val) = payload.ncm_cookie {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                updates.insert("NCM_COOKIE".to_string(), trimmed.to_string());
            }
        }
        if payload.clear_ncm_cookie {
            updates.insert("NCM_COOKIE".to_string(), String::new());
        }

        if let Some(val) = payload.qq_cookie {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                updates.insert("QQ_COOKIE".to_string(), trimmed.to_string());
            }
        }
        if payload.clear_qq_cookie {
            updates.insert("QQ_COOKIE".to_string(), String::new());
        }

        if let Some(val) = payload.apple_media_user_token {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                updates.insert("APPLE_MEDIA_USER_TOKEN".to_string(), trimmed.to_string());
            }
        }
        if payload.clear_apple_token {
            updates.insert("APPLE_MEDIA_USER_TOKEN".to_string(), String::new());
        }

        if let Some(sf) = payload.apple_storefront {
            let trimmed = sf.trim().to_ascii_lowercase();
            if !trimmed.is_empty() {
                updates.insert("APPLE_STOREFRONT".to_string(), trimmed);
            }
        }

        if let Some(name) = payload.apple_playlist_name {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(AppError::Config("歌单名称不能为空。".to_string()));
            }
            updates.insert("APPLE_PLAYLIST_NAME".to_string(), trimmed.to_string());
        }

        if let Some(desc) = payload.apple_playlist_description {
            updates.insert(
                "APPLE_PLAYLIST_DESCRIPTION".to_string(),
                desc.trim().to_string(),
            );
        }

        if let Some(name) = payload.qq_apple_playlist_name {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(AppError::Config("QQ音乐固定歌单名称不能为空。".to_string()));
            }
            updates.insert("QQ_APPLE_PLAYLIST_NAME".to_string(), trimmed.to_string());
        }

        if let Some(desc) = payload.qq_apple_playlist_description {
            updates.insert(
                "QQ_APPLE_PLAYLIST_DESCRIPTION".to_string(),
                desc.trim().to_string(),
            );
        }

        if let Some(score) = payload.min_match_score {
            if !(0.0..=100.0).contains(&score) {
                return Err(AppError::Config(
                    "最低匹配分必须在 0~100 之间。".to_string(),
                ));
            }
            updates.insert("MIN_MATCH_SCORE".to_string(), format!("{score}"));
        }

        if let Some(delay) = payload.request_delay {
            if !(0.0..=10.0).contains(&delay) {
                return Err(AppError::Config(
                    "请求间隔必须在 0~10 秒之间。".to_string(),
                ));
            }
            updates.insert("REQUEST_DELAY".to_string(), format!("{delay}"));
        }

        if let Some(enabled) = payload.auto_sync_enabled {
            updates.insert(
                "AUTO_SYNC_ENABLED".to_string(),
                if enabled { "true" } else { "false" }.to_string(),
            );
        }

        if let Some(t_str) = payload.auto_sync_time {
            let trimmed = t_str.trim();
            if parse_hhmm(trimmed).is_none() {
                return Err(AppError::Config(
                    "定时同步时间格式应为 HH:MM（例如 06:10）。".to_string(),
                ));
            }
            updates.insert("AUTO_SYNC_TIME".to_string(), trimmed.to_string());
        }

        if let Some(enabled) = payload.auto_sync_favorites {
            updates.insert(
                "AUTO_SYNC_FAVORITES".to_string(),
                if enabled { "true" } else { "false" }.to_string(),
            );
        }

        if let Some(val) = payload.web_access_token {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                updates.insert("WEB_ACCESS_TOKEN".to_string(), trimmed.to_string());
            }
        }
        if payload.clear_web_access_token {
            updates.insert("WEB_ACCESS_TOKEN".to_string(), String::new());
        }

        if !updates.is_empty() {
            save_env_updates(&updates, None)?;
            if updates.contains_key("AUTO_SYNC_ENABLED") || updates.contains_key("AUTO_SYNC_TIME") {
                let mut st = self.state.write().await;
                st.attempts_today = 0;
                st.last_attempt_at = None;
            }
            if mode_changed {
                let mut st = self.state.write().await;
                st.last_check = None;
                st.playlists.clear();
                st.last_sync_report = None;
                st.last_favorites_report = None;
                st.last_error.clear();
                self.clear_live_match();
                let label = if updates.get("APP_MODE").map(String::as_str) == Some("qq") {
                    "QQmusic2Apple（QQ音乐模式）"
                } else {
                    "163music2Apple（网易云模式）"
                };
                self.logs.info(format!("已切换并保存默认模式为：{label}"));
            } else {
                let keys: Vec<String> = updates.keys().cloned().collect();
                self.logs
                    .info(format!("配置已保存到 .env（更新项：{}）", keys.join(", ")));
            }
        }

        Ok(self.get_public_config())
    }

    /// Verify candidate credentials against NetEase & Apple Music first;
    /// only persist to `.env` if both checks pass.
    pub async fn verify_and_save_credentials(
        &self,
        payload: VerifyCredentialsPayload,
    ) -> Result<VerifyAndSaveResult> {
        if !self.try_acquire_task("verify_credentials").await {
            return Err(AppError::Config("已有任务正在运行，请稍后再试。".to_string()));
        }

        let mut candidate = self.get_config();
        let is_qq = candidate.is_qq_mode();
        let source_label = if is_qq { "QQ音乐" } else { "网易云" };
        let mut pending_updates = BTreeMap::new();

        if is_qq {
            if let Some(val) = payload.qq_cookie {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    candidate.qq_cookie = trimmed.to_string();
                    pending_updates.insert("QQ_COOKIE".to_string(), trimmed.to_string());
                }
            }
        } else if let Some(val) = payload.ncm_cookie {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                candidate.ncm_cookie = trimmed.to_string();
                pending_updates.insert("NCM_COOKIE".to_string(), trimmed.to_string());
            }
        }
        if let Some(val) = payload.apple_media_user_token {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                candidate.apple_media_user_token = trimmed.to_string();
                pending_updates.insert("APPLE_MEDIA_USER_TOKEN".to_string(), trimmed.to_string());
            }
        }

        let report = run_check_report(&candidate, &self.logs).await;

        let mut saved = false;
        let mut save_err: Option<AppError> = None;

        if report.ok {
            if !pending_updates.is_empty() {
                match save_env_updates(&pending_updates, None) {
                    Ok(_) => {
                        saved = true;
                        let keys: Vec<String> = pending_updates.keys().cloned().collect();
                        self.logs.info(format!(
                            "凭证检测通过，已保存到 .env（更新项：{}）",
                            keys.join(", ")
                        ));
                    }
                    Err(e) => {
                        save_err = Some(e);
                    }
                }
            } else {
                self.logs.info("当前已保存的凭证检测通过。");
            }
        } else {
            self.logs.warn("凭证检测未通过，未修改 .env。");
        }

        {
            let mut st = self.state.write().await;
            if report.ok || pending_updates.is_empty() {
                st.last_check = Some(report.clone());
            }
            st.running = false;
            st.current_action.clear();
        }

        if let Some(e) = save_err {
            return Err(e);
        }

        let message = if report.ok {
            if saved {
                "凭证检测通过，已保存到 .env".to_string()
            } else {
                "当前已保存的凭证检测通过".to_string()
            }
        } else {
            let mut reasons = Vec::new();
            if !report.netease.ok {
                reasons.push(format!("{source_label}：{}", report.netease.message));
            }
            if !report.apple.ok {
                reasons.push(format!("Apple Music：{}", report.apple.message));
            }
            format!("凭证检测未通过，未保存（{}）", reasons.join("；"))
        };

        Ok(VerifyAndSaveResult {
            ok: report.ok,
            saved,
            message,
            report,
            config: self.get_public_config(),
        })
    }

    pub async fn get_status(&self) -> StatusSnapshot {
        let cfg = self.get_config();
        let sync_state = load_state(cfg.active_state_file());
        let next_auto_run = self.compute_next_run_text(&cfg);
        let st = self.state.read().await;
        let is_match_action = matches!(
            st.current_action.as_str(),
            "sync" | "dry_run" | "auto_sync" | "import_playlist" | "import_dry_run"
        );
        let effective_sync_report = if st.running && is_match_action {
            let live_snap = self.live_match.lock().ok().and_then(|g| {
                if g.total > 0 {
                    let matched = g.rows.iter().filter(|r| r.matched).count();
                    let missed = g.rows.len().saturating_sub(matched);
                    Some(SyncReport {
                        skipped: false,
                        dry_run: g.dry_run,
                        date: Local::now().format("%Y-%m-%d").to_string(),
                        playlist_name: g.playlist_name.clone(),
                        playlist_id: String::new(),
                        source_playlist_id: None,
                        source_playlist_name: None,
                        source_count: g.total,
                        matched_count: matched,
                        missed_count: missed,
                        deleted_count: 0,
                        results: g.rows.clone(),
                    })
                } else {
                    None
                }
            });
            live_snap.or_else(|| st.last_sync_report.clone())
        } else {
            st.last_sync_report.clone()
        };
        StatusSnapshot {
            app_mode: if cfg.is_qq_mode() {
                "qq".to_string()
            } else {
                "netease".to_string()
            },
            running: st.running,
            current_action: st.current_action.clone(),
            last_error: st.last_error.clone(),
            last_check: st.last_check.clone(),
            last_sync_report: effective_sync_report,
            last_favorites_report: st.last_favorites_report.clone(),
            playlists: st.playlists.clone(),
            state: sync_state,
            next_auto_run,
            logs: self.logs.snapshot(),
            platform: std::env::consts::OS.to_string(),
        }
    }

    async fn try_acquire_task(&self, action: &str) -> bool {
        let mut st = self.state.write().await;
        if st.running {
            return false;
        }
        st.running = true;
        st.current_action = action.to_string();
        st.last_error.clear();
        true
    }

    pub async fn start_check(&self) -> bool {
        if !self.try_acquire_task("check").await {
            return false;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let cfg = me.get_config();
            let report = run_check_report(&cfg, &me.logs).await;
            let mut st = me.state.write().await;
            st.last_check = Some(report);
            st.running = false;
            st.current_action.clear();
        });
        true
    }

    pub async fn start_sync(&self, action: &str, dry_run: bool, force: bool) -> bool {
        if !self.try_acquire_task(action).await {
            return false;
        }
        self.clear_live_match();
        let me = self.clone();
        let action_owned = action.to_string();
        tokio::spawn(async move {
            let cfg = me.get_config();
            let result =
                run_sync_report_with_progress(&cfg, dry_run, force, &me.logs, Some(&me.live_match))
                    .await;
            let mut st = me.state.write().await;
            match result {
                Ok(report) => {
                    st.last_sync_report = Some(report);
                }
                Err(exc) => {
                    me.logs.error(format!("任务 {action_owned} 失败: {exc}"));
                    st.last_error = exc.to_string();
                }
            }
            me.clear_live_match();
            st.running = false;
            st.current_action.clear();
        });
        true
    }

    pub async fn start_list_playlists(&self) -> bool {
        if !self.try_acquire_task("list_playlists").await {
            return false;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let cfg = me.get_config();
            let is_qq = cfg.is_qq_mode();
            let source_label = if is_qq { "QQ音乐" } else { "网易云" };
            let result = if is_qq {
                let qq = QQMusicClient::new(me.logs.clone());
                qq.fetch_user_playlists(&cfg.qq_cookie).await
            } else {
                let ncm = NetEaseClient::new(me.logs.clone());
                ncm.fetch_user_playlists(&cfg.ncm_cookie, 200).await
            };
            let mut st = me.state.write().await;
            match result {
                Ok(items) => {
                    me.logs
                        .info(format!("已读取{source_label}账号歌单共 {} 个。", items.len()));
                    st.playlists = items;
                }
                Err(exc) => {
                    me.logs.error(format!("读取歌单列表失败: {exc}"));
                    st.last_error = exc.to_string();
                }
            }
            st.running = false;
            st.current_action.clear();
        });
        true
    }

    pub async fn start_import_playlist(
        &self,
        playlist_ref: String,
        target_name: String,
        dry_run: bool,
        replace_existing: bool,
    ) -> bool {
        let action = if dry_run {
            "import_dry_run"
        } else {
            "import_playlist"
        };
        if !self.try_acquire_task(action).await {
            return false;
        }
        self.clear_live_match();
        let me = self.clone();
        tokio::spawn(async move {
            let cfg = me.get_config();
            let result = run_import_playlist_report_with_progress(
                &cfg,
                &playlist_ref,
                &target_name,
                dry_run,
                replace_existing,
                &me.logs,
                Some(&me.live_match),
            )
            .await;
            let mut st = me.state.write().await;
            match result {
                Ok(report) => {
                    st.last_sync_report = Some(report);
                }
                Err(exc) => {
                    me.logs.error(format!("导入歌单失败: {exc}"));
                    st.last_error = exc.to_string();
                }
            }
            me.clear_live_match();
            st.running = false;
            st.current_action.clear();
        });
        true
    }

    pub async fn start_sync_favorites(&self, dry_run: bool) -> bool {
        let action = if dry_run {
            "sync_favorites_dry"
        } else {
            "sync_favorites"
        };
        if !self.try_acquire_task(action).await {
            return false;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let cfg = me.get_config();
            let result = run_sync_favorites_report(&cfg, dry_run, None, &me.logs).await;
            let mut st = me.state.write().await;
            match result {
                Ok(report) => {
                    st.last_favorites_report = Some(report);
                }
                Err(exc) => {
                    me.logs.error(format!("回传已喜爱歌曲失败: {exc}"));
                    st.last_error = exc.to_string();
                }
            }
            st.running = false;
            st.current_action.clear();
        });
        true
    }

    /// Run the embedded daily auto-sync scheduler loop until `stop()` is called.
    pub async fn run_scheduler_loop(self) {
        self.logs
            .info("内置定时调度器已启动（支持开机补跑与失败退避重试）。");
        let mut wait_secs = 8u64;
        loop {
            tokio::select! {
                _ = self.shutdown.notified() => break,
                _ = tokio::time::sleep(Duration::from_secs(wait_secs)) => {}
            }
            wait_secs = 25;

            let cfg = self.get_config();
            let sync_state = load_state(cfg.active_state_file());
            let now = Local::now().naive_local();
            let today = now.format("%Y-%m-%d").to_string();

            let decision = {
                let st = self.state.read().await;
                evaluate_auto_sync(
                    cfg.auto_sync_enabled,
                    &cfg.auto_sync_time,
                    &sync_state,
                    st.last_attempt_at,
                    st.attempts_today,
                    &st.attempt_date,
                    now,
                    true,
                )
            };

            if !decision.should_run {
                continue;
            }

            if self.start_sync("auto_sync", false, false).await {
                let mut st = self.state.write().await;
                if st.attempt_date != today {
                    st.attempt_date = today;
                    st.attempts_today = 0;
                }
                st.attempts_today += 1;
                st.last_attempt_at = Some(now);
                self.logs.info(format!(
                    "已触发今日自动同步（{}，第 {} 次尝试）。",
                    decision.reason, st.attempts_today
                ));
            }
        }
    }

    /// Spawn the embedded daily auto-sync scheduler background task on the current Tokio runtime.
    pub fn start_scheduler(&self) {
        tokio::spawn(self.clone().run_scheduler_loop());
    }

    pub fn stop(&self) {
        self.shutdown.notify_waiters();
    }
}
