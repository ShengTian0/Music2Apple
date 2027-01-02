use std::net::SocketAddr;
use std::process::Command;

use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::Parser;
use music2apple_core::config::{clear_cache_files, get_app_dir};
use music2apple_core::controller::{AppController, ConfigUpdatePayload, VerifyCredentialsPayload};
use music2apple_core::logging::{LogBuffer, LogLevel, MAX_LOG_LINES};
use serde::Deserialize;
use serde_json::json;

const INDEX_HTML: &str = include_str!("../../../web/index.html");
const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");
const ICON2_PNG: &[u8] = include_bytes!("../../../assets/icon2.png");

#[derive(Debug, Parser)]
#[command(
    name = "Music2Apple-web",
    version,
    about = "Music2Apple 本地 Web 控制台（支持网易云音乐 & QQ音乐，兼容 Windows / Linux / macOS）"
)]
struct Args {
    /// 监听地址（默认 127.0.0.1；服务器可填 0.0.0.0）
    #[arg(long, default_value = "127.0.0.1")]
    host: String,

    /// 监听端口（默认 8787）
    #[arg(long, default_value_t = 8787)]
    port: u16,

    /// 启动时不自动打开浏览器
    #[arg(long)]
    no_browser: bool,

    /// 输出调试日志
    #[arg(short, long)]
    verbose: bool,
}

#[derive(Debug, Default, Deserialize)]
struct SyncPayload {
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Default, Deserialize)]
struct ImportPlaylistPayload {
    #[serde(default)]
    playlist_ref: String,
    #[serde(default)]
    target_name: String,
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    replace_existing: bool,
}

#[derive(Debug, Default, Deserialize)]
struct SyncFavoritesPayload {
    #[serde(default)]
    dry_run: bool,
}

#[derive(Debug, Default, Deserialize)]
struct ClearCachePayload {
    #[serde(default = "default_cache_target")]
    target: String,
}

fn default_cache_target() -> String {
    "all".to_string()
}

fn is_authorized(controller: &AppController, headers: &HeaderMap) -> bool {
    let token = controller.get_config().web_access_token;
    if token.is_empty() {
        return true;
    }
    let mut provided = headers
        .get("X-Access-Token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or_default();
    if provided.is_empty() {
        if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            if let Some(stripped) = auth.trim().strip_prefix("Bearer ") {
                provided = stripped.trim();
            }
        }
    }
    provided == token
}

fn json_no_store(status: StatusCode, body: serde_json::Value) -> Response {
    let mut resp = (status, Json(body)).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    resp
}

fn unauthorized() -> Response {
    json_no_store(StatusCode::UNAUTHORIZED, json!({ "error": "访问口令不正确" }))
}

async fn index_handler() -> Response {
    let mut resp = Html(INDEX_HTML).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    resp
}

async fn icon_handler() -> Response {
    let mut resp = (StatusCode::OK, ICON_PNG).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("image/png"),
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    resp
}

async fn icon2_handler() -> Response {
    let mut resp = (StatusCode::OK, ICON2_PNG).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("image/png"),
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    resp
}

async fn auth_status(State(ctrl): State<AppController>) -> Response {
    let required = !ctrl.get_config().web_access_token.is_empty();
    json_no_store(StatusCode::OK, json!({ "required": required }))
}

async fn get_config(State(ctrl): State<AppController>, headers: HeaderMap) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    let pub_cfg = ctrl.get_public_config();
    json_no_store(
        StatusCode::OK,
        serde_json::to_value(pub_cfg).unwrap_or_else(|_| json!({})),
    )
}

async fn update_config(
    State(ctrl): State<AppController>,
    headers: HeaderMap,
    Json(payload): Json<ConfigUpdatePayload>,
) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    match ctrl.update_config(payload).await {
        Ok(updated) => json_no_store(StatusCode::OK, json!({ "ok": true, "config": updated })),
        Err(err) => json_no_store(StatusCode::BAD_REQUEST, json!({ "error": err.to_string() })),
    }
}

async fn get_status(State(ctrl): State<AppController>, headers: HeaderMap) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    let snapshot = ctrl.get_status().await;
    json_no_store(
        StatusCode::OK,
        serde_json::to_value(snapshot).unwrap_or_else(|_| json!({})),
    )
}

async fn start_check(State(ctrl): State<AppController>, headers: HeaderMap) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    if ctrl.start_check().await {
        json_no_store(StatusCode::OK, json!({ "ok": true, "started": "check" }))
    } else {
        json_no_store(StatusCode::CONFLICT, json!({ "error": "已有任务正在运行" }))
    }
}

async fn start_sync(
    State(ctrl): State<AppController>,
    headers: HeaderMap,
    payload: Option<Json<SyncPayload>>,
) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    let p = payload.map(|j| j.0).unwrap_or_default();
    let action = if p.dry_run { "dry_run" } else { "sync" };
    if ctrl.start_sync(action, p.dry_run, p.force).await {
        json_no_store(StatusCode::OK, json!({ "ok": true, "started": action }))
    } else {
        json_no_store(StatusCode::CONFLICT, json!({ "error": "已有任务正在运行" }))
    }
}

async fn list_playlists(State(ctrl): State<AppController>, headers: HeaderMap) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    if ctrl.start_list_playlists().await {
        json_no_store(
            StatusCode::OK,
            json!({ "ok": true, "started": "list_playlists" }),
        )
    } else {
        json_no_store(StatusCode::CONFLICT, json!({ "error": "已有任务正在运行" }))
    }
}

async fn import_playlist(
    State(ctrl): State<AppController>,
    headers: HeaderMap,
    Json(payload): Json<ImportPlaylistPayload>,
) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    let pref = payload.playlist_ref.trim().to_string();
    if pref.is_empty() {
        return json_no_store(
            StatusCode::BAD_REQUEST,
            json!({ "error": "请输入网易云歌单分享链接或 ID。" }),
        );
    }
    let action = if payload.dry_run {
        "import_dry_run"
    } else {
        "import_playlist"
    };
    if ctrl
        .start_import_playlist(pref, payload.target_name, payload.dry_run, payload.replace_existing)
        .await
    {
        json_no_store(StatusCode::OK, json!({ "ok": true, "started": action }))
    } else {
        json_no_store(StatusCode::CONFLICT, json!({ "error": "已有任务正在运行" }))
    }
}

async fn start_sync_favorites(
    State(ctrl): State<AppController>,
    headers: HeaderMap,
    payload: Option<Json<SyncFavoritesPayload>>,
) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    let dry_run = payload.map(|j| j.0.dry_run).unwrap_or(false);
    let action = if dry_run {
        "sync_favorites_dry"
    } else {
        "sync_favorites"
    };
    if ctrl.start_sync_favorites(dry_run).await {
        json_no_store(StatusCode::OK, json!({ "ok": true, "started": action }))
    } else {
        json_no_store(StatusCode::CONFLICT, json!({ "error": "已有任务正在运行" }))
    }
}

async fn clear_cache(
    State(ctrl): State<AppController>,
    headers: HeaderMap,
    payload: Option<Json<ClearCachePayload>>,
) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    let target = payload
        .map(|j| j.0.target)
        .unwrap_or_else(default_cache_target);
    let cfg = ctrl.get_config();
    match clear_cache_files(&cfg, &target) {
        Ok((removed, freed)) => {
            ctrl.logs.info(format!(
                "已清理缓存（target={target}，删除 {removed} 个文件，释放 {freed} 字节）"
            ));
            json_no_store(
                StatusCode::OK,
                json!({ "ok": true, "removed": removed, "freed_bytes": freed }),
            )
        }
        Err(err) => json_no_store(StatusCode::BAD_REQUEST, json!({ "error": err.to_string() })),
    }
}

async fn open_data_dir(State(ctrl): State<AppController>, headers: HeaderMap) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    let dir = get_app_dir();
    let dir_str = dir.to_string_lossy().into_owned();
    #[cfg(target_os = "windows")]
    let res = Command::new("explorer").arg(&dir).spawn();
    #[cfg(target_os = "macos")]
    let res = Command::new("open").arg(&dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let res = Command::new("xdg-open").arg(&dir).spawn();
    match res {
        Ok(_) => json_no_store(StatusCode::OK, json!({ "ok": true, "data_dir": dir_str })),
        Err(e) => json_no_store(
            StatusCode::OK,
            json!({ "ok": false, "data_dir": dir_str, "error": e.to_string() }),
        ),
    }
}

async fn verify_and_save_credentials(
    State(ctrl): State<AppController>,
    headers: HeaderMap,
    Json(payload): Json<VerifyCredentialsPayload>,
) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    match ctrl.verify_and_save_credentials(payload).await {
        Ok(res) => json_no_store(StatusCode::OK, serde_json::to_value(res).unwrap_or_else(|_| json!({}))),
        Err(e) => json_no_store(StatusCode::BAD_REQUEST, json!({ "error": e.to_string() })),
    }
}

async fn clear_logs(State(ctrl): State<AppController>, headers: HeaderMap) -> Response {
    if !is_authorized(&ctrl, &headers) {
        return unauthorized();
    }
    ctrl.logs.clear();
    json_no_store(StatusCode::OK, json!({ "ok": true }))
}

fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(url).spawn();
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let level = if args.verbose {
        LogLevel::Debug
    } else {
        LogLevel::Info
    };
    let logs = LogBuffer::new(MAX_LOG_LINES, true, level);
    let controller = AppController::new(logs.clone());
    controller.start_scheduler();

    let app = Router::new()
        .route("/", get(index_handler))
        .route("/index.html", get(index_handler))
        .route("/icon.png", get(icon_handler))
        .route("/icon2.png", get(icon2_handler))
        .route("/api/auth-status", get(auth_status))
        .route("/api/config", get(get_config).post(update_config))
        .route("/api/credentials/verify-and-save", post(verify_and_save_credentials))
        .route("/api/status", get(get_status))
        .route("/api/check", post(start_check))
        .route("/api/sync", post(start_sync))
        .route("/api/playlists", post(list_playlists))
        .route("/api/import-playlist", post(import_playlist))
        .route("/api/favorites/sync", post(start_sync_favorites))
        .route("/api/cache/clear", post(clear_cache))
        .route("/api/open-data-dir", post(open_data_dir))
        .route("/api/logs/clear", post(clear_logs))
        .with_state(controller.clone());

    let addr_str = format!("{}:{}", args.host, args.port);
    let addr: SocketAddr = match addr_str.parse() {
        Ok(a) => a,
        Err(e) => {
            logs.error(format!("监听地址无效 ({addr_str}): {e}"));
            std::process::exit(1);
        }
    };

    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            logs.error(format!("绑定端口失败 ({addr}): {e}"));
            std::process::exit(1);
        }
    };

    let display_host = if args.host == "0.0.0.0" {
        "127.0.0.1"
    } else {
        args.host.as_str()
    };
    let url = format!("http://{display_host}:{}", args.port);
    logs.info(format!("163music2Apple 控制台已启动: {url}"));
    if args.host == "0.0.0.0" {
        logs.warn("当前监听 0.0.0.0，建议在设置中配置「访问口令」或使用 SSH 端口转发访问。");
    }

    if !args.no_browser && (args.host == "127.0.0.1" || args.host == "localhost") {
        let url_clone = url.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            open_browser(&url_clone);
        });
    }

    let shutdown = async move {
        let _ = tokio::signal::ctrl_c().await;
        logs.info("正在关闭服务...");
        controller.stop();
    };

    if let Err(e) = axum::serve(listener, app).with_graceful_shutdown(shutdown).await {
        eprintln!("Web 服务异常退出: {e}");
        std::process::exit(1);
    }
}
