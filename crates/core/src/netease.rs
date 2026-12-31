use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockEncryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use num_bigint::BigUint;
use rand::distributions::Alphanumeric;
use rand::Rng;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

use crate::error::{AppError, Result};
use crate::logging::LogBuffer;
use crate::models::{PlaylistDetail, PlaylistSummary, SourceTrack};

pub const NCM_BASE_URL: &str = "https://music.163.com";
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

// NetEase Web API (weapi) fixed public parameters matching music.163.com core.js.
const WEAPI_AES_KEY: &[u8; 16] = b"0CoJUm6Qyw8W8jud";
const WEAPI_AES_IV: &[u8; 16] = b"0102030405060708";
const WEAPI_RSA_PUBKEY_HEX: &str = "010001";
const WEAPI_RSA_MODULUS_HEX: &str = "\
00e0b509f6259df8642dbc35662901477df22677ec152b5ff68ace615bb7b725152b3ab17a876aea\
8a5aa76d2e417629ec4ee341f56135fccf695280104e0312ecbda92557c93870114af6c9d05c4f7f\
0c3685b7a46bee255932575cce10b424d813cfe4875d3e82047b97ddef52741d546b8e289dc6935b\
3ece0462db0a22b8e7";

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

fn url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"https?://[^\s<>"']+"#).expect("valid url regex"))
}

fn id_in_text_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:playlist[/?#].*?[?&]id=|/playlist/)(\d+)").expect("valid id regex")
    })
}

fn playlist_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"/playlist/(\d+)").expect("valid path regex"))
}

/// Encrypted `weapi` form payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeapiParams {
    pub params: String,
    #[serde(rename = "encSecKey")]
    pub enc_sec_key: String,
}

/// Parse a full browser Cookie string or a bare `MUSIC_U` token value.
pub fn parse_cookie_string(raw_cookie: &str) -> Result<HashMap<String, String>> {
    let cleaned = raw_cookie.trim().trim_matches('"').trim_matches('\'');
    if cleaned.is_empty() {
        return Err(AppError::NetEaseAuth("未配置 NCM_COOKIE。".to_string()));
    }

    if !cleaned.contains('=') {
        let mut map = HashMap::new();
        map.insert("MUSIC_U".to_string(), cleaned.to_string());
        return Ok(map);
    }

    let mut cookies = HashMap::new();
    for part in cleaned.split(';') {
        let item = part.trim();
        if let Some((k, v)) = item.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() {
                cookies.insert(key.to_string(), val.to_string());
            }
        }
    }

    match cookies.get("MUSIC_U") {
        Some(v) if !v.is_empty() => Ok(cookies),
        _ => Err(AppError::NetEaseAuth(
            "NCM_COOKIE 中缺少 MUSIC_U 字段，请重新从浏览器复制。".to_string(),
        )),
    }
}

fn format_cookie_header(cookies: &HashMap<String, String>) -> String {
    cookies
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

fn aes_cbc_encrypt(text: &str, key: &[u8; 16]) -> String {
    let enc = Aes128CbcEnc::new(key.into(), WEAPI_AES_IV.into());
    let encrypted = enc.encrypt_padded_vec_mut::<Pkcs7>(text.as_bytes());
    BASE64.encode(encrypted)
}

fn rsa_encrypt(text: &str) -> Result<String> {
    let reversed: Vec<u8> = text.as_bytes().iter().rev().copied().collect();
    let m = BigUint::from_bytes_be(&reversed);
    let e = BigUint::parse_bytes(WEAPI_RSA_PUBKEY_HEX.as_bytes(), 16)
        .ok_or_else(|| AppError::NetEaseApi("RSA 公钥解析失败".to_string()))?;
    let n = BigUint::parse_bytes(WEAPI_RSA_MODULUS_HEX.as_bytes(), 16)
        .ok_or_else(|| AppError::NetEaseApi("RSA 模数解析失败".to_string()))?;
    let rs = m.modpow(&e, &n);
    Ok(format!("{rs:0>256x}"))
}

/// Encrypt a JSON object using NetEase's `weapi` protocol.
pub fn weapi_encrypt(payload: &Value, csrf_token: &str) -> Result<WeapiParams> {
    let mut body = match payload {
        Value::Object(map) => map.clone(),
        _ => serde_json::Map::new(),
    };
    body.entry("csrf_token".to_string())
        .or_insert_with(|| Value::String(csrf_token.to_string()));
    let serialized = serde_json::to_string(&Value::Object(body))?;

    let mut rng = rand::thread_rng();
    let secret_key_str: String = (0..16)
        .map(|_| rng.sample(Alphanumeric) as char)
        .collect();
    let secret_key_bytes: [u8; 16] = secret_key_str
        .as_bytes()
        .try_into()
        .map_err(|_| AppError::NetEaseApi("生成随机密钥失败".to_string()))?;

    let first = aes_cbc_encrypt(&serialized, WEAPI_AES_KEY);
    let params = aes_cbc_encrypt(&first, &secret_key_bytes);
    let enc_sec_key = rsa_encrypt(&secret_key_str)?;
    Ok(WeapiParams {
        params,
        enc_sec_key,
    })
}

fn extract_id_from_url(raw_url: &str) -> Option<String> {
    let parsed = Url::parse(raw_url).ok()?;
    for (k, v) in parsed.query_pairs() {
        if k == "id" && !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()) {
            return Some(v.into_owned());
        }
    }
    if let Some(frag) = parsed.fragment() {
        let synthetic = if frag.starts_with('/') {
            format!("https://music.163.com{frag}")
        } else {
            format!("https://music.163.com/{frag}")
        };
        if let Ok(frag_parsed) = Url::parse(&synthetic) {
            for (k, v) in frag_parsed.query_pairs() {
                if k == "id" && !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()) {
                    return Some(v.into_owned());
                }
            }
            if let Some(caps) = playlist_path_re().captures(frag_parsed.path()) {
                return Some(caps[1].to_string());
            }
        }
    }
    playlist_path_re()
        .captures(parsed.path())
        .map(|caps| caps[1].to_string())
}

/// Extract a numeric playlist ID from a share text, URL, short link (`163cn.tv`), or raw ID.
pub fn parse_playlist_id_sync(raw_input: &str) -> Result<String> {
    let text = raw_input.trim();
    if text.is_empty() {
        return Err(AppError::NetEaseApi(
            "请输入网易云歌单分享链接或歌单 ID。".to_string(),
        ));
    }
    if text.chars().all(|c| c.is_ascii_digit()) {
        return Ok(text.to_string());
    }
    if let Some(caps) = id_in_text_re().captures(text) {
        return Ok(caps[1].to_string());
    }
    for m in url_re().find_iter(text) {
        if let Some(id) = extract_id_from_url(m.as_str()) {
            return Ok(id);
        }
    }
    let snippet: String = text.chars().take(120).collect();
    Err(AppError::NetEaseApi(format!(
        "无法从输入中识别网易云歌单 ID：{snippet}"
    )))
}

fn value_to_trimmed_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn value_to_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

fn song_value_to_source_track(song: &Value) -> Option<SourceTrack> {
    let song_id = value_to_trimmed_string(song.get("id"));
    let name = value_to_trimmed_string(song.get("name"));
    if song_id.is_empty() || name.is_empty() {
        return None;
    }

    let raw_artists = song
        .get("ar")
        .or_else(|| song.get("artists"))
        .and_then(Value::as_array);
    let artists: Vec<String> = raw_artists
        .map(|arr| {
            arr.iter()
                .filter_map(|ar| {
                    let n = value_to_trimmed_string(ar.get("name"));
                    if n.is_empty() {
                        None
                    } else {
                        Some(n)
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let album_obj = song.get("al").or_else(|| song.get("album"));
    let album = album_obj
        .map(|a| value_to_trimmed_string(a.get("name")))
        .unwrap_or_default();
    let duration_ms = value_to_i64(song.get("dt").or_else(|| song.get("duration")));
    let reason = value_to_trimmed_string(song.get("reason"));

    Some(SourceTrack {
        track_id: song_id,
        name,
        artists,
        album,
        duration_ms,
        reason,
    })
}

/// Parse NetEase daily recommend response payload into `SourceTrack` items.
pub fn parse_daily_songs(payload: &Value) -> Result<Vec<SourceTrack>> {
    let code = payload.get("code").and_then(Value::as_i64);
    if matches!(code, Some(301 | 302 | 401)) {
        return Err(AppError::NetEaseAuth(format!(
            "网易云需要登录或 Cookie 已失效 (code={})",
            code.unwrap_or_default()
        )));
    }
    if let Some(c) = code {
        if c != 200 {
            return Err(AppError::NetEaseApi(format!(
                "网易云日推接口返回异常: code={c}, body={payload}"
            )));
        }
    }

    let raw_songs = payload
        .get("data")
        .and_then(|d| d.get("dailySongs"))
        .and_then(Value::as_array)
        .or_else(|| payload.get("recommend").and_then(Value::as_array));

    let tracks = raw_songs
        .map(|arr| arr.iter().filter_map(song_value_to_source_track).collect())
        .unwrap_or_default();
    Ok(tracks)
}

/// Parse user playlists payload into `PlaylistSummary` items.
pub fn parse_user_playlists(payload: &Value, user_id: &str) -> Result<Vec<PlaylistSummary>> {
    let code = payload.get("code").and_then(Value::as_i64);
    if matches!(code, Some(301 | 302 | 401)) {
        return Err(AppError::NetEaseAuth(format!(
            "网易云需要登录或 Cookie 已失效 (code={})",
            code.unwrap_or_default()
        )));
    }
    if let Some(c) = code {
        if c != 200 {
            return Err(AppError::NetEaseApi(format!(
                "获取网易云用户歌单失败: code={c}, body={payload}"
            )));
        }
    }

    let raw_list = payload
        .get("playlist")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut items = Vec::with_capacity(raw_list.len());
    for pl in &raw_list {
        let pid = value_to_trimmed_string(pl.get("id"));
        let name = value_to_trimmed_string(pl.get("name"));
        if pid.is_empty() || name.is_empty() {
            continue;
        }
        let creator = pl.get("creator");
        let creator_uid = creator
            .map(|c| value_to_trimmed_string(c.get("userId")))
            .unwrap_or_default();
        let creator_name = creator
            .map(|c| value_to_trimmed_string(c.get("nickname")))
            .unwrap_or_default();
        let subscribed = pl
            .get("subscribed")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || (!user_id.is_empty() && !creator_uid.is_empty() && creator_uid != user_id);
        items.push(PlaylistSummary {
            playlist_id: pid,
            name,
            track_count: value_to_i64(pl.get("trackCount")),
            creator_name,
            subscribed,
            description: value_to_trimmed_string(pl.get("description")),
        });
    }
    Ok(items)
}

/// Async NetEase Cloud Music Web API client.
#[derive(Clone)]
pub struct NetEaseClient {
    client: Client,
    log: LogBuffer,
}

impl Default for NetEaseClient {
    fn default() -> Self {
        Self::new(LogBuffer::default())
    }
}

impl NetEaseClient {
    pub fn new(log: LogBuffer) -> Self {
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self { client, log }
    }

    async fn weapi_post(
        &self,
        path: &str,
        raw_cookie: &str,
        payload: &Value,
    ) -> Result<Value> {
        let (cookie_header, csrf_token) = if !raw_cookie.trim().is_empty() {
            let cookies = parse_cookie_string(raw_cookie)?;
            let csrf = cookies.get("__csrf").cloned().unwrap_or_default();
            (Some(format_cookie_header(&cookies)), csrf)
        } else {
            (None, String::new())
        };

        let form_data = weapi_encrypt(payload, &csrf_token)?;
        let mut url = format!("{NCM_BASE_URL}{path}");
        if !csrf_token.is_empty() {
            url = format!("{url}?csrf_token={csrf_token}");
        }

        let mut req = self
            .client
            .post(&url)
            .header("Referer", format!("{NCM_BASE_URL}/"))
            .header("Origin", NCM_BASE_URL)
            .form(&[
                ("params", form_data.params.as_str()),
                ("encSecKey", form_data.enc_sec_key.as_str()),
            ]);

        if let Some(cookie) = cookie_header {
            req = req.header("Cookie", cookie);
        }

        let resp = req.send().await?.error_for_status()?;
        let data: Value = resp.json().await?;
        Ok(data)
    }

    /// Resolve a playlist ID, following short links (e.g. `163cn.tv`) when needed.
    pub async fn parse_playlist_id(&self, raw_input: &str) -> Result<String> {
        if let Ok(id) = parse_playlist_id_sync(raw_input) {
            return Ok(id);
        }
        let text = raw_input.trim();
        for m in url_re().find_iter(text) {
            let candidate = m.as_str();
            let host = Url::parse(candidate)
                .ok()
                .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
                .unwrap_or_default();
            if host.contains("163cn.tv") || host.contains("163.com") || host.contains("music.163") {
                match self
                    .client
                    .get(candidate)
                    .timeout(Duration::from_secs(12))
                    .send()
                    .await
                {
                    Ok(resp) => {
                        let final_url = resp.url().to_string();
                        if let Some(found) = extract_id_from_url(&final_url) {
                            return Ok(found);
                        }
                        if let Ok(body) = resp.text().await {
                            let head: String = body.chars().take(8000).collect();
                            if let Some(caps) = id_in_text_re().captures(&head) {
                                return Ok(caps[1].to_string());
                            }
                        }
                    }
                    Err(exc) => {
                        self.log
                            .debug(format!("解析短链失败 {candidate}: {exc}"));
                    }
                }
            }
        }
        parse_playlist_id_sync(raw_input)
    }

    /// Validate NetEase cookie and return the account `profile` JSON object.
    pub async fn check_login_status(&self, raw_cookie: &str) -> Result<Value> {
        let status = self
            .weapi_post("/weapi/w/nuser/account/get", raw_cookie, &json!({}))
            .await?;
        let code = status.get("code").and_then(Value::as_i64);
        if matches!(code, Some(301 | 302 | 401)) {
            return Err(AppError::NetEaseAuth(format!(
                "网易云登录态已失效或 Cookie 无效: {status}"
            )));
        }
        let profile = status
            .get("profile")
            .filter(|v| !v.is_null())
            .or_else(|| {
                status
                    .get("data")
                    .and_then(|d| d.get("profile"))
                    .filter(|v| !v.is_null())
            });
        match profile {
            Some(p) => Ok(p.clone()),
            None => Err(AppError::NetEaseAuth(format!(
                "网易云未登录或 Cookie 无效，接口返回: {status}"
            ))),
        }
    }

    /// Fetch the current account's daily recommended songs (约 30 首).
    pub async fn fetch_daily_recommend_songs(&self, raw_cookie: &str) -> Result<Vec<SourceTrack>> {
        // Verify login first: NetEase may return 200 with guest songs when cookie is expired.
        self.check_login_status(raw_cookie).await?;
        let payload = self
            .weapi_post("/weapi/v3/discovery/recommend/songs", raw_cookie, &json!({}))
            .await?;
        let mut tracks = parse_daily_songs(&payload)?;
        if tracks.is_empty() {
            self.log
                .debug("v3 日推接口返回空列表，尝试 v2 接口...");
            let payload_v2 = self
                .weapi_post("/weapi/v2/discovery/recommend/songs", raw_cookie, &json!({}))
                .await?;
            tracks = parse_daily_songs(&payload_v2)?;
        }
        if tracks.is_empty() {
            return Err(AppError::NetEaseApi(
                "网易云每日推荐返回为空，请检查 Cookie 是否有效或稍后重试。".to_string(),
            ));
        }
        Ok(tracks)
    }

    /// Fetch created and subscribed playlists for the authenticated account.
    pub async fn fetch_user_playlists(
        &self,
        raw_cookie: &str,
        limit: usize,
    ) -> Result<Vec<PlaylistSummary>> {
        let profile = self.check_login_status(raw_cookie).await?;
        let user_id = value_to_trimmed_string(profile.get("userId"));
        if user_id.is_empty() {
            return Err(AppError::NetEaseAuth(
                "无法获取网易云用户 ID。".to_string(),
            ));
        }

        let mut playlists = Vec::new();
        let mut offset = 0usize;
        let page_size = limit.clamp(1, 100);
        while playlists.len() < limit {
            let payload = self
                .weapi_post(
                    "/weapi/user/playlist",
                    raw_cookie,
                    &json!({
                        "uid": user_id,
                        "limit": page_size,
                        "offset": offset,
                        "includeVideo": true,
                    }),
                )
                .await?;
            let batch = parse_user_playlists(&payload, &user_id)?;
            let batch_len = batch.len();
            playlists.extend(batch);
            let more = payload.get("more").and_then(Value::as_bool).unwrap_or(false);
            if !more || batch_len < page_size {
                break;
            }
            offset += page_size;
        }
        Ok(playlists)
    }

    async fn fetch_songs_by_ids(
        &self,
        track_ids: &[String],
        raw_cookie: &str,
    ) -> Result<Vec<SourceTrack>> {
        if track_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut songs_by_id: HashMap<String, SourceTrack> = HashMap::new();
        for chunk in track_ids.chunks(400) {
            let c_items: Vec<Value> = chunk
                .iter()
                .filter_map(|tid| tid.parse::<i64>().ok())
                .map(|id| json!({ "id": id }))
                .collect();
            let c_str = serde_json::to_string(&c_items)?;
            let payload = self
                .weapi_post("/weapi/v3/song/detail", raw_cookie, &json!({ "c": c_str }))
                .await?;
            let code = payload.get("code").and_then(Value::as_i64);
            if let Some(c) = code {
                if c != 200 {
                    return Err(AppError::NetEaseApi(format!(
                        "批量获取歌曲详情失败: code={c}"
                    )));
                }
            }
            if let Some(songs) = payload.get("songs").and_then(Value::as_array) {
                for song in songs {
                    if let Some(track) = song_value_to_source_track(song) {
                        songs_by_id.insert(track.track_id.clone(), track);
                    }
                }
            }
        }
        Ok(track_ids
            .iter()
            .filter_map(|tid| songs_by_id.remove(tid))
            .collect())
    }

    /// Fetch full playlist metadata and complete ordered tracks (auto-completing truncated tracks).
    pub async fn fetch_playlist_detail(
        &self,
        playlist_ref: &str,
        raw_cookie: &str,
    ) -> Result<PlaylistDetail> {
        let playlist_id = self.parse_playlist_id(playlist_ref).await?;
        let payload = self
            .weapi_post(
                "/weapi/v6/playlist/detail",
                raw_cookie,
                &json!({
                    "id": playlist_id,
                    "n": 100000,
                    "s": 0,
                }),
            )
            .await?;

        let code = payload.get("code").and_then(Value::as_i64);
        if matches!(code, Some(301 | 302 | 401)) {
            return Err(AppError::NetEaseAuth(format!(
                "访问该歌单需要登录或 Cookie 已失效 (code={})",
                code.unwrap_or_default()
            )));
        }
        let pl = payload.get("playlist").filter(|v| !v.is_null());
        if code != Some(200) || pl.is_none() {
            let msg = value_to_trimmed_string(payload.get("message"));
            return Err(AppError::NetEaseApi(format!(
                "获取网易云歌单详情失败 (id={playlist_id}, code={code:?})：{msg}"
            )));
        }
        let pl = pl.expect("checked Some");

        let name = {
            let n = value_to_trimmed_string(pl.get("name"));
            if n.is_empty() {
                format!("网易云歌单-{playlist_id}")
            } else {
                n
            }
        };
        let description = value_to_trimmed_string(pl.get("description"));
        let creator_name = pl
            .get("creator")
            .map(|c| value_to_trimmed_string(c.get("nickname")))
            .unwrap_or_default();

        let mut existing_by_id: HashMap<String, SourceTrack> = HashMap::new();
        let mut initial_order = Vec::new();
        if let Some(arr) = pl.get("tracks").and_then(Value::as_array) {
            for song in arr {
                if let Some(track) = song_value_to_source_track(song) {
                    initial_order.push(track.track_id.clone());
                    existing_by_id.insert(track.track_id.clone(), track);
                }
            }
        }

        let all_ids: Vec<String> = pl
            .get("trackIds")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|item| value_to_trimmed_string(item.get("id")))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let tracks: Vec<SourceTrack> = if !all_ids.is_empty() {
            let missing_ids: Vec<String> = all_ids
                .iter()
                .filter(|tid| !existing_by_id.contains_key(*tid))
                .cloned()
                .collect();
            if !missing_ids.is_empty() {
                self.log.info(format!(
                    "歌单「{name}」共 {} 首，补全剩余 {} 首曲目详情...",
                    all_ids.len(),
                    missing_ids.len()
                ));
                let fetched = self.fetch_songs_by_ids(&missing_ids, raw_cookie).await?;
                for track in fetched {
                    existing_by_id.insert(track.track_id.clone(), track);
                }
            }
            all_ids
                .iter()
                .filter_map(|tid| existing_by_id.remove(tid))
                .collect()
        } else {
            initial_order
                .iter()
                .filter_map(|tid| existing_by_id.remove(tid))
                .collect()
        };

        if tracks.is_empty() {
            return Err(AppError::NetEaseApi(format!(
                "歌单「{name}」曲目为空，如果是私密歌单请先配置有效的 NCM_COOKIE。"
            )));
        }

        Ok(PlaylistDetail {
            playlist_id,
            name,
            description,
            creator_name,
            tracks,
        })
    }
}
