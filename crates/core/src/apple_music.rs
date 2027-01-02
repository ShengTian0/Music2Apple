use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use regex::Regex;
use reqwest::{Client, Method, Response, StatusCode};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::error::{AppError, Result};
use crate::logging::LogBuffer;
use crate::models::AppleTrack;

pub const AMP_API_BASE: &str = "https://amp-api.music.apple.com";
pub const WEB_PLAYER_ORIGIN: &str = "https://music.apple.com";
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn jwt_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"eyJ[a-zA-Z0-9\-_]+\.[a-zA-Z0-9\-_]+\.[a-zA-Z0-9\-_]+")
            .expect("valid jwt regex")
    })
}

fn index_js_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(/assets/index[^"'\s]+\.js)"#).expect("valid index js regex")
    })
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn decode_jwt_part(part: &str) -> Value {
    let trimmed = part.trim_end_matches('=');
    URL_SAFE_NO_PAD
        .decode(trimmed)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

fn decode_jwt_exp(token: &str) -> i64 {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() < 2 {
        return 0;
    }
    decode_jwt_part(parts[1])
        .get("exp")
        .and_then(Value::as_i64)
        .unwrap_or(0)
}

/// Extract an active ES256 Apple Music Developer Token from a web player JS bundle,
/// preferring `AMPWebPlay` / `WebPlayKid`.
pub fn extract_developer_token_from_js(js_text: &str) -> Option<String> {
    let now = now_unix_secs();
    let mut seen = HashSet::new();
    let mut best_fallback: Option<String> = None;

    for m in jwt_re().find_iter(js_text) {
        let tok = m.as_str();
        if !seen.insert(tok.to_string()) {
            continue;
        }
        let parts: Vec<&str> = tok.split('.').collect();
        if parts.len() < 3 {
            continue;
        }
        let header = decode_jwt_part(parts[0]);
        let payload = decode_jwt_part(parts[1]);
        if header.get("alg").and_then(Value::as_str) != Some("ES256") {
            continue;
        }
        let exp = payload.get("exp").and_then(Value::as_i64).unwrap_or(0);
        if exp != 0 && exp <= now {
            continue;
        }
        if payload.get("iss").and_then(Value::as_str) == Some("AMPWebPlay")
            || header.get("kid").and_then(Value::as_str) == Some("WebPlayKid")
        {
            return Some(tok.to_string());
        }
        if best_fallback.is_none() {
            best_fallback = Some(tok.to_string());
        }
    }
    best_fallback
}

/// Extract unique `/assets/index*.js` bundle paths from Apple Music HTML, preserving order.
pub fn find_index_js_paths(html_text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for caps in index_js_re().captures_iter(html_text) {
        let path = caps[1].to_string();
        if seen.insert(path.clone()) {
            out.push(path);
        }
    }
    out
}

fn build_http_client(timeout_secs: u64) -> Client {
    Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .unwrap_or_else(|_| Client::new())
}

/// Async client for Apple Music Web API (`amp-api.music.apple.com`).
#[derive(Clone)]
pub struct AppleMusicClient {
    media_user_token: String,
    storefront: String,
    explicit_dev_token: String,
    dev_token_cache_file: Option<PathBuf>,
    request_delay: Duration,
    timeout_secs: u64,
    dev_token: Arc<Mutex<String>>,
    last_request: Arc<Mutex<Option<Instant>>>,
    client: Arc<Mutex<Client>>,
    log: LogBuffer,
}

impl AppleMusicClient {
    pub fn new(
        media_user_token: impl Into<String>,
        storefront: impl Into<String>,
        developer_token: impl Into<String>,
        dev_token_cache_file: Option<PathBuf>,
        request_delay_secs: f64,
        timeout_secs: u64,
        log: LogBuffer,
    ) -> Self {
        let sf = storefront.into().trim().to_ascii_lowercase();
        let delay = if request_delay_secs > 0.0 {
            Duration::from_secs_f64(request_delay_secs)
        } else {
            Duration::ZERO
        };
        Self {
            media_user_token: media_user_token.into().trim().to_string(),
            storefront: if sf.is_empty() { "cn".to_string() } else { sf },
            explicit_dev_token: developer_token.into().trim().to_string(),
            dev_token_cache_file,
            request_delay: delay,
            timeout_secs,
            dev_token: Arc::new(Mutex::new(String::new())),
            last_request: Arc::new(Mutex::new(None)),
            client: Arc::new(Mutex::new(build_http_client(timeout_secs))),
            log,
        }
    }

    async fn throttle(&self) {
        if self.request_delay.is_zero() {
            return;
        }
        let mut last = self.last_request.lock().await;
        if let Some(prev) = *last {
            let elapsed = prev.elapsed();
            if elapsed < self.request_delay {
                tokio::time::sleep(self.request_delay - elapsed).await;
            }
        }
        *last = Some(Instant::now());
    }

    async fn current_client(&self) -> Client {
        self.client.lock().await.clone()
    }

    async fn reset_client(&self) {
        let mut guard = self.client.lock().await;
        *guard = build_http_client(self.timeout_secs);
    }

    fn load_cached_dev_token(&self) -> String {
        let Some(path) = &self.dev_token_cache_file else {
            return String::new();
        };
        if !path.exists() {
            return String::new();
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return String::new();
        };
        let Ok(data) = serde_json::from_str::<Value>(&raw) else {
            return String::new();
        };
        let token = data
            .get("token")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let exp = data
            .get("exp")
            .and_then(Value::as_i64)
            .filter(|&e| e > 0)
            .unwrap_or_else(|| decode_jwt_exp(&token));
        // Refresh 1 day before expiration.
        if !token.is_empty() && exp > now_unix_secs() + 86400 {
            token
        } else {
            String::new()
        }
    }

    fn save_cached_dev_token(&self, token: &str) {
        let Some(path) = &self.dev_token_cache_file else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let payload = json!({
            "token": token,
            "exp": decode_jwt_exp(token),
        });
        if let Ok(text) = serde_json::to_string_pretty(&payload) {
            let _ = fs::write(path, text);
        }
    }

    /// Retrieve or scrape the Apple Music Developer Token (cached locally).
    pub async fn fetch_developer_token(&self, force_refresh: bool) -> Result<String> {
        if !self.explicit_dev_token.is_empty() {
            return Ok(self.explicit_dev_token.clone());
        }
        if !force_refresh {
            let mem = self.dev_token.lock().await;
            if !mem.is_empty() {
                return Ok(mem.clone());
            }
            drop(mem);
            let cached = self.load_cached_dev_token();
            if !cached.is_empty() {
                *self.dev_token.lock().await = cached.clone();
                return Ok(cached);
            }
        }

        let urls = [
            format!("{WEB_PLAYER_ORIGIN}/{}/home", self.storefront),
            format!("{WEB_PLAYER_ORIGIN}/{}/browse", self.storefront),
            format!("{WEB_PLAYER_ORIGIN}/us/home"),
            WEB_PLAYER_ORIGIN.to_string(),
        ];

        let client = self.current_client().await;
        let mut last_error: Option<String> = None;

        for url in &urls {
            self.log
                .debug(format!("抓取 Apple Music 网页以获取 Developer Token: {url}"));
            let html = match client.get(url).send().await {
                Ok(resp) => match resp.error_for_status() {
                    Ok(ok) => match ok.text().await {
                        Ok(t) => t,
                        Err(e) => {
                            last_error = Some(e.to_string());
                            continue;
                        }
                    },
                    Err(e) => {
                        last_error = Some(e.to_string());
                        continue;
                    }
                },
                Err(e) => {
                    last_error = Some(e.to_string());
                    continue;
                }
            };

            for js_path in find_index_js_paths(&html) {
                let js_url = format!("{WEB_PLAYER_ORIGIN}{js_path}");
                match client.get(&js_url).send().await {
                    Ok(js_resp) => {
                        if let Ok(ok_resp) = js_resp.error_for_status() {
                            if let Ok(js_text) = ok_resp.text().await {
                                if let Some(tok) = extract_developer_token_from_js(&js_text) {
                                    *self.dev_token.lock().await = tok.clone();
                                    self.save_cached_dev_token(&tok);
                                    self.log
                                        .info("已自动获取 Apple Music Developer Token。");
                                    return Ok(tok);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        last_error = Some(e.to_string());
                    }
                }
            }
        }

        let suffix = last_error
            .map(|e| format!(" 最后错误: {e}"))
            .unwrap_or_default();
        Err(AppError::AppleApi(format!(
            "无法自动从 music.apple.com 获取 Developer Token，请在 .env 中手动设置 APPLE_DEVELOPER_TOKEN。{suffix}"
        )))
    }

    async fn send_request(
        &self,
        method: Method,
        path_or_url: &str,
        require_user_token: bool,
        query: Option<&[(&str, String)]>,
        json_body: Option<&Value>,
    ) -> Result<Response> {
        let url = if path_or_url.starts_with("http") {
            path_or_url.to_string()
        } else {
            format!("{AMP_API_BASE}{path_or_url}")
        };

        let max_retries = 4usize;
        let mut refreshed_dev_token = false;

        for attempt in 0..=max_retries {
            self.throttle().await;
            let dev_token = self.fetch_developer_token(false).await?;
            if require_user_token && self.media_user_token.is_empty() {
                return Err(AppError::AppleAuth(
                    "未配置 APPLE_MEDIA_USER_TOKEN。".to_string(),
                ));
            }

            let client = self.current_client().await;
            let mut req = client
                .request(method.clone(), &url)
                .header("Authorization", format!("Bearer {dev_token}"))
                .header("Origin", WEB_PLAYER_ORIGIN)
                .header("Referer", format!("{WEB_PLAYER_ORIGIN}/"))
                .header("Accept", "application/json");

            if require_user_token {
                req = req.header("Music-User-Token", &self.media_user_token);
            }
            if attempt > 0 {
                // Close reused connection on retry to dodge Apple CDN / proxy TLS EOF drops.
                req = req.header("Connection", "close");
            }
            if let Some(q) = query {
                req = req.query(q);
            }
            if let Some(body) = json_body {
                req = req.json(body);
            }

            let resp = match req.send().await {
                Ok(r) => r,
                Err(exc) => {
                    self.reset_client().await;
                    if attempt < max_retries {
                        let wait_secs = (1.0 * (attempt as f64 + 1.0)).min(8.0);
                        self.log.warn(format!(
                            "Apple Music 网络/SSL 波动，已重建连接并在 {wait_secs:.1}s 后重试 ({}/{max_retries}): {exc}",
                            attempt + 1
                        ));
                        tokio::time::sleep(Duration::from_secs_f64(wait_secs)).await;
                        continue;
                    }
                    return Err(AppError::AppleApi(format!(
                        "Apple Music 网络/SSL 连接失败（已重试 {max_retries} 次）: {exc}"
                    )));
                }
            };

            let status = resp.status();
            if status == StatusCode::UNAUTHORIZED
                && self.explicit_dev_token.is_empty()
                && !refreshed_dev_token
            {
                self.log
                    .info("收到 401，尝试重新抓取 Developer Token 后重试...");
                let _ = self.fetch_developer_token(true).await?;
                refreshed_dev_token = true;
                continue;
            }

            if matches!(
                status.as_u16(),
                429 | 500 | 502 | 503 | 504
            ) && attempt < max_retries
            {
                let mut wait_secs = if status.as_u16() == 429 {
                    (5u64 * (1u64 << attempt)).min(30)
                } else {
                    (1u64 << attempt).min(16)
                };
                if let Some(ra) = resp
                    .headers()
                    .get("Retry-After")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
                {
                    wait_secs = wait_secs.max(ra);
                }
                self.log.warn(format!(
                    "Apple Music API {method} {url} 返回 {}, {wait_secs}s 后重试 ({}/{max_retries})",
                    status.as_u16(),
                    attempt + 1
                ));
                if status.as_u16() == 429 {
                    self.reset_client().await;
                }
                tokio::time::sleep(Duration::from_secs(wait_secs)).await;
                continue;
            }

            return Ok(resp);
        }

        Err(AppError::AppleApi(format!(
            "Apple Music API 请求重试次数耗尽: {method} {url}"
        )))
    }

    async fn check_status(resp: Response, action: &str) -> Result<Response> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let body = resp.text().await.unwrap_or_default();
        let snippet: String = body.chars().take(400).collect::<String>().replace('\n', " ");
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(AppError::AppleAuth(format!(
                "{action} 失败 ({})：media-user-token 可能已失效或无权限。响应: {snippet}",
                status.as_u16()
            )));
        }
        Err(AppError::AppleApi(format!(
            "{action} 失败 ({})。响应: {snippet}",
            status.as_u16()
        )))
    }

    /// Validate `media-user-token` and return total number of library playlists.
    pub async fn check_user_token(&self) -> Result<usize> {
        let playlists = self.list_library_playlists().await?;
        Ok(playlists.len())
    }

    /// Search Apple Music catalog songs in the configured storefront.
    pub async fn search_songs(&self, term: &str, limit: usize) -> Result<Vec<AppleTrack>> {
        let query = [
            ("term", term.to_string()),
            ("types", "songs".to_string()),
            ("limit", limit.to_string()),
        ];
        let resp = self
            .send_request(
                Method::GET,
                &format!("/v1/catalog/{}/search", self.storefront),
                false,
                Some(&query),
                None,
            )
            .await?;
        let resp = Self::check_status(resp, &format!("搜索歌曲「{term}」")).await?;
        let data: Value = resp.json().await?;
        let raw_songs = data
            .get("results")
            .and_then(|r| r.get("songs"))
            .and_then(|s| s.get("data"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let mut tracks = Vec::with_capacity(raw_songs.len());
        for item in raw_songs {
            let song_id = item
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            let attrs = item.get("attributes");
            let name = attrs
                .and_then(|a| a.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            if song_id.is_empty() || name.is_empty() {
                continue;
            }
            tracks.push(AppleTrack {
                song_id,
                name,
                artist: attrs
                    .and_then(|a| a.get("artistName"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_string(),
                album: attrs
                    .and_then(|a| a.get("albumName"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_string(),
                duration_ms: attrs
                    .and_then(|a| a.get("durationInMillis"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
                url: attrs
                    .and_then(|a| a.get("url"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_string(),
            });
        }
        Ok(tracks)
    }

    /// Fetch all library playlists across pages.
    pub async fn list_library_playlists(&self) -> Result<Vec<Value>> {
        let mut playlists = Vec::new();
        let mut next_url: Option<String> = Some("/v1/me/library/playlists?limit=100".to_string());
        while let Some(url) = next_url {
            let resp = self
                .send_request(Method::GET, &url, true, None, None)
                .await?;
            let resp = Self::check_status(resp, "获取资料库歌单列表").await?;
            let payload: Value = resp.json().await?;
            if let Some(arr) = payload.get("data").and_then(Value::as_array) {
                playlists.extend(arr.iter().cloned());
            }
            next_url = payload
                .get("next")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
        }
        Ok(playlists)
    }

    /// Return all library playlists matching an exact name.
    pub async fn find_playlists_by_name(&self, name: &str) -> Result<Vec<Value>> {
        let target = name.trim();
        let all = self.list_library_playlists().await?;
        Ok(all
            .into_iter()
            .filter(|pl| {
                pl.get("attributes")
                    .and_then(|a| a.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    == Some(target)
            })
            .collect())
    }

    /// Delete a library playlist. Returns `Ok(true)` if deleted, `Ok(false)` if already missing (404).
    pub async fn delete_playlist(&self, playlist_id: &str) -> Result<bool> {
        let resp = self
            .send_request(
                Method::DELETE,
                &format!("/v1/me/library/playlists/{playlist_id}"),
                true,
                None,
                None,
            )
            .await?;
        if resp.status() == StatusCode::NOT_FOUND {
            self.log
                .info(format!("旧歌单 {playlist_id} 已不存在，跳过删除。"));
            return Ok(false);
        }
        let status = resp.status().as_u16();
        let _ = Self::check_status(resp, &format!("删除歌单 {playlist_id}")).await?;
        self.log
            .info(format!("已删除旧歌单: {playlist_id} (HTTP {status})"));
        Ok(true)
    }

    /// Append tracks to an existing library playlist in batches of 50.
    pub async fn add_tracks_to_playlist(
        &self,
        playlist_id: &str,
        song_ids: &[String],
    ) -> Result<()> {
        for batch in song_ids.chunks(50) {
            let data: Vec<Value> = batch
                .iter()
                .map(|sid| json!({ "id": sid, "type": "songs" }))
                .collect();
            let body = json!({ "data": data });
            let resp = self
                .send_request(
                    Method::POST,
                    &format!("/v1/me/library/playlists/{playlist_id}/tracks"),
                    true,
                    None,
                    Some(&body),
                )
                .await?;
            let _ = Self::check_status(resp, &format!("向歌单 {playlist_id} 添加曲目")).await?;
        }
        Ok(())
    }

    /// Create a new playlist populated with ordered `song_ids`, returning its playlist ID.
    pub async fn create_playlist_with_tracks(
        &self,
        name: &str,
        song_ids: &[String],
        description: &str,
    ) -> Result<String> {
        if song_ids.is_empty() {
            return Err(AppError::AppleApi(
                "歌曲列表为空，拒绝创建空歌单。".to_string(),
            ));
        }

        let first_end = song_ids.len().min(50);
        let first_batch = &song_ids[..first_end];
        let rest = &song_ids[first_end..];

        let mut attributes = serde_json::Map::new();
        attributes.insert("name".to_string(), Value::String(name.to_string()));
        if !description.is_empty() {
            attributes.insert(
                "description".to_string(),
                Value::String(description.to_string()),
            );
        }

        let first_data: Vec<Value> = first_batch
            .iter()
            .map(|sid| json!({ "id": sid, "type": "songs" }))
            .collect();
        let body = json!({
            "attributes": Value::Object(attributes),
            "relationships": {
                "tracks": { "data": first_data }
            }
        });

        let resp = self
            .send_request(Method::POST, "/v1/me/library/playlists", true, None, Some(&body))
            .await?;
        let resp = Self::check_status(resp, &format!("创建歌单「{name}」")).await?;
        let raw_text = resp.text().await.unwrap_or_default();
        let parsed: Value = serde_json::from_str(&raw_text)?;
        let playlist_id = parsed
            .get("data")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|item| item.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if playlist_id.is_empty() {
            let snippet: String = raw_text.chars().take(300).collect();
            return Err(AppError::AppleApi(format!(
                "创建歌单成功但未返回 ID: {snippet}"
            )));
        }

        if !rest.is_empty() {
            self.add_tracks_to_playlist(&playlist_id, rest).await?;
        }

        self.log.info(format!(
            "已创建歌单「{name}」(id={playlist_id}, 共 {} 首)",
            song_ids.len()
        ));
        Ok(playlist_id)
    }

    /// Fetch all tracks inside an Apple Music library playlist that have been marked as
    /// Favorite (`inFavorites == true`). Returns an empty list if the playlist no longer exists (404).
    pub async fn fetch_playlist_favorited_tracks(
        &self,
        playlist_id: &str,
    ) -> Result<Vec<AppleTrack>> {
        let mut favorited = Vec::new();
        let mut next_path = format!("/v1/me/library/playlists/{playlist_id}/tracks");
        let mut first_page = true;

        for _ in 0..30 {
            let params_owned = vec![
                ("limit", "100".to_string()),
                ("extend", "inFavorites".to_string()),
            ];
            let query_ref: Option<&[(&str, String)]> = if first_page {
                Some(&params_owned)
            } else {
                None
            };
            first_page = false;

            let resp = self
                .send_request(Method::GET, &next_path, true, query_ref, None)
                .await?;
            if resp.status().as_u16() == 404 {
                return Ok(favorited);
            }
            let resp = Self::check_status(resp, &format!("读取歌单 {playlist_id} 喜爱状态")).await?;
            let raw_text = resp.text().await.unwrap_or_default();
            let parsed: Value = serde_json::from_str(&raw_text)?;

            if let Some(items) = parsed.get("data").and_then(Value::as_array) {
                for item in items {
                    let Some(attrs) = item.get("attributes") else {
                        continue;
                    };
                    if attrs.get("inFavorites").and_then(Value::as_bool) != Some(true) {
                        continue;
                    }
                    let catalog_id = attrs
                        .pointer("/playParams/catalogId")
                        .and_then(Value::as_str)
                        .or_else(|| attrs.pointer("/playParams/id").and_then(Value::as_str))
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    let name = attrs
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    let artist = attrs
                        .get("artistName")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    let album = attrs
                        .get("albumName")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    let duration_ms = attrs
                        .get("durationInMillis")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    if !catalog_id.is_empty() || !name.is_empty() {
                        favorited.push(AppleTrack {
                            song_id: catalog_id,
                            name,
                            artist,
                            album,
                            duration_ms,
                            url: String::new(),
                        });
                    }
                }
            }

            let Some(next) = parsed
                .get("next")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                break;
            };
            next_path = if next.contains("extend=") {
                next.to_string()
            } else if next.contains('?') {
                format!("{next}&extend=inFavorites")
            } else {
                format!("{next}?extend=inFavorites")
            };
        }

        Ok(favorited)
    }
}
