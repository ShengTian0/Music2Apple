use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use regex::Regex;
use reqwest::Client;
use serde_json::{json, Value};
use url::Url;

use crate::error::{AppError, Result};
use crate::logging::LogBuffer;
use crate::models::{PlaylistDetail, PlaylistSummary, SourceTrack};

pub const QQ_REFERER: &str = "https://y.qq.com/";
pub const QQ_ORIGIN: &str = "https://y.qq.com";
pub const QQ_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Parsed QQ Music cookie metadata.
#[derive(Debug, Clone)]
pub struct ParsedQQCookie {
    pub raw_header: String,
    pub uin: String,
    pub auth_key: String,
    pub g_tk: i64,
}

/// Pure-Rust RFC 3174 SHA-1 digest (20 bytes), used for QQ Music `zzc` request signing.
pub fn sha1_digest(input: &[u8]) -> [u8; 20] {
    let mut msg = input.to_vec();
    let orig_bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&orig_bit_len.to_be_bytes());

    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xefcdab89;
    let mut h2: u32 = 0x98badcfe;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xc3d2e1f0;

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a827999),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// Compute QQ Music web `zzc` signature for `u.y.qq.com/cgi-bin/musics.fcg`.
pub fn compute_qq_zzc_sign(payload: &str) -> String {
    const PART_1_INDEXES: [usize; 8] = [23, 14, 6, 36, 16, 40, 7, 19];
    const PART_2_INDEXES: [usize; 8] = [16, 1, 32, 12, 19, 27, 8, 5];
    const SCRAMBLE_VALUES: [u8; 20] = [
        89, 39, 179, 150, 218, 82, 58, 252, 177, 52, 186, 123, 120, 64, 242, 133, 143, 161, 121,
        179,
    ];

    let digest = sha1_digest(payload.as_bytes());
    let hex_upper: String = digest.iter().map(|b| format!("{b:02X}")).collect();
    let hex_bytes = hex_upper.as_bytes();

    let mut part_1 = String::new();
    for &idx in &PART_1_INDEXES {
        if idx < hex_bytes.len() {
            part_1.push(hex_bytes[idx] as char);
        }
    }
    let mut part_2 = String::new();
    for &idx in &PART_2_INDEXES {
        if idx < hex_bytes.len() {
            part_2.push(hex_bytes[idx] as char);
        }
    }

    let mut part_3_raw = [0u8; 20];
    for (i, &sv) in SCRAMBLE_VALUES.iter().enumerate() {
        part_3_raw[i] = sv ^ digest[i];
    }
    let part_3: String = BASE64
        .encode(part_3_raw)
        .chars()
        .filter(|&c| c != '\\' && c != '/' && c != '+' && c != '=')
        .collect();

    format!("zzc{part_1}{part_3}{part_2}").to_ascii_lowercase()
}

/// Compute QQ Music `g_tk` token from `qm_keyst` / `qqmusic_key` / `p_skey` / `skey`.
pub fn compute_qq_gtk(key: &str) -> i64 {
    let mut hash: i64 = 5381;
    for ch in key.chars() {
        hash = hash.wrapping_add((hash << 5).wrapping_add(ch as i64));
    }
    hash & 0x7fffffff
}

fn clean_uin(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let stripped = trimmed
        .strip_prefix('o')
        .or_else(|| trimmed.strip_prefix('O'))
        .unwrap_or(trimmed);
    let no_leading_zero = stripped.trim_start_matches('0');
    if !no_leading_zero.is_empty() && no_leading_zero.chars().all(|c| c.is_ascii_digit()) {
        return no_leading_zero.to_string();
    }
    trimmed.to_string()
}

/// Parse a QQ Music browser Cookie string from `y.qq.com`.
pub fn parse_qq_cookie(raw_cookie: &str) -> Result<ParsedQQCookie> {
    let raw = raw_cookie.trim();
    if raw.is_empty() {
        return Err(AppError::QQAuth(
            "QQ_COOKIE 为空。请先登录 https://y.qq.com 后复制 Cookie（需包含 uin 与 qm_keyst / qqmusic_key）。"
                .to_string(),
        ));
    }

    let mut pairs: HashMap<String, String> = HashMap::new();
    for part in raw.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() && !val.is_empty() {
                pairs.insert(key.to_string(), val.to_string());
            }
        }
    }

    let uin = ["uin", "p_uin", "wxuin", "musicid", "euin"]
        .iter()
        .find_map(|k| pairs.get(*k))
        .map(|v| clean_uin(v))
        .unwrap_or_default();

    let auth_key = ["qm_keyst", "qqmusic_key", "p_skey", "skey"]
        .iter()
        .find_map(|k| pairs.get(*k))
        .cloned()
        .unwrap_or_default();

    if uin.is_empty() {
        return Err(AppError::QQAuth(
            "QQ_COOKIE 中缺少 uin（或 p_uin / wxuin），请从 https://y.qq.com 复制完整 Cookie。"
                .to_string(),
        ));
    }
    if auth_key.is_empty() {
        return Err(AppError::QQAuth(
            "QQ_COOKIE 中缺少 qm_keyst（或 qqmusic_key），请确认已在 https://y.qq.com 登录后再复制 Cookie。"
                .to_string(),
        ));
    }

    let g_tk = compute_qq_gtk(&auth_key);
    // Ensure both qm_keyst and qqmusic_key are present in the Cookie header
    // when the user pastes only the minimal `uin=...; qm_keyst=...` pair.
    let mut raw_header = raw.to_string();
    if !pairs.contains_key("qm_keyst") {
        raw_header.push_str(&format!("; qm_keyst={auth_key}"));
    }
    if !pairs.contains_key("qqmusic_key") {
        raw_header.push_str(&format!("; qqmusic_key={auth_key}"));
    }
    if !pairs.contains_key("uin") && uin.chars().all(|c| c.is_ascii_digit()) {
        raw_header.push_str(&format!("; uin={uin}"));
    }

    Ok(ParsedQQCookie {
        raw_header,
        uin,
        auth_key,
        g_tk,
    })
}

fn value_to_trimmed_string(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Strip optional JSONP callback wrapper such as `callback({...})`.
pub fn strip_jsonp(text: &str) -> &str {
    let trimmed = text.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return trimmed;
    }
    if let (Some(start), Some(end)) = (trimmed.find('('), trimmed.rfind(')')) {
        if end > start {
            return trimmed[start + 1..end].trim();
        }
    }
    trimmed
}

/// Extract a numeric QQ Music playlist ID (`disstid`) from a URL, share text, or raw ID.
pub fn parse_qq_playlist_id_sync(raw_ref: &str) -> Option<String> {
    let text = raw_ref.trim();
    if text.is_empty() {
        return None;
    }
    if text.chars().all(|c| c.is_ascii_digit()) {
        return Some(text.to_string());
    }

    static URL_RE: OnceLock<Regex> = OnceLock::new();
    let url_re = URL_RE.get_or_init(|| Regex::new(r#"https?://[^\s"'<>]+"#).unwrap());

    static PATH_RE: OnceLock<Regex> = OnceLock::new();
    let path_re = PATH_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:/playlist/|/playsquare/|/taoge/|disstid=|tid=|(?:\?|&)id=)(\d{4,})").unwrap()
    });

    if let Some(caps) = path_re.captures(text) {
        return Some(caps[1].to_string());
    }

    if let Some(m) = url_re.find(text) {
        if let Ok(parsed) = Url::parse(m.as_str()) {
            for (k, v) in parsed.query_pairs() {
                if matches!(k.as_ref(), "id" | "disstid" | "tid")
                    && !v.is_empty()
                    && v.chars().all(|c| c.is_ascii_digit())
                {
                    return Some(v.into_owned());
                }
            }
            if let Some(caps) = path_re.captures(parsed.as_str()) {
                return Some(caps[1].to_string());
            }
        }
    }

    None
}

/// Parse a QQ Music song object (supports both `musicu.fcg` and `fcg_ucc_getcdinfo_byids_cp.fcg` shapes).
pub fn parse_qq_song(item: &Value) -> Option<SourceTrack> {
    let name = item
        .get("title")
        .or_else(|| item.get("name"))
        .or_else(|| item.get("songname"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    if name.is_empty() {
        return None;
    }

    let track_id = value_to_trimmed_string(
        item.get("id")
            .or_else(|| item.get("songid"))
            .or_else(|| item.get("mid"))
            .or_else(|| item.get("songmid")),
    );
    let song_mid = value_to_trimmed_string(
        item.get("mid").or_else(|| item.get("songmid")),
    );

    let artists: Vec<String> = item
        .get("singer")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    s.get("name")
                        .or_else(|| s.get("title"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .map(ToOwned::to_owned)
                })
                .collect()
        })
        .unwrap_or_default();

    let album = item
        .get("album")
        .and_then(|a| a.get("name").or_else(|| a.get("title")))
        .or_else(|| item.get("albumname"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_string();

    let interval_sec = item
        .get("interval")
        .and_then(Value::as_i64)
        .unwrap_or(0);

    Some(SourceTrack {
        track_id: if track_id.is_empty() {
            format!("qq_{name}")
        } else {
            track_id
        },
        song_mid,
        name,
        artists,
        album,
        duration_ms: interval_sec.saturating_mul(1000),
        reason: String::new(),
    })
}

/// Recursively scan a `RecommendFeed` JSON response for the "每日30首" playlist ID.
pub fn extract_daily_30_playlist_id(payload: &Value) -> Option<String> {
    fn walk(node: &Value) -> Option<String> {
        match node {
            Value::Object(map) => {
                let title = map
                    .get("title")
                    .or_else(|| map.get("rcmdcontent"))
                    .or_else(|| map.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let subtype = map.get("subtype").and_then(Value::as_i64).unwrap_or(-1);
                let is_daily = title.contains("每日30首")
                    || title.contains("每日推荐")
                    || subtype == 510;

                if is_daily {
                    for key in ["id", "content_id", "tid", "disstid"] {
                        let candidate = value_to_trimmed_string(map.get(key));
                        if candidate.len() >= 5 && candidate.chars().all(|c| c.is_ascii_digit()) {
                            return Some(candidate);
                        }
                    }
                    if let Some(jump) = map.get("jumpurl").and_then(Value::as_str) {
                        if let Some(id) = parse_qq_playlist_id_sync(jump) {
                            return Some(id);
                        }
                    }
                }

                for v in map.values() {
                    if let Some(found) = walk(v) {
                        return Some(found);
                    }
                }
                None
            }
            Value::Array(arr) => {
                for item in arr {
                    if let Some(found) = walk(item) {
                        return Some(found);
                    }
                }
                None
            }
            _ => None,
        }
    }
    walk(payload)
}

#[derive(Clone)]
pub struct QQMusicClient {
    http: Client,
    log: LogBuffer,
}

impl QQMusicClient {
    pub fn new(log: LogBuffer) -> Self {
        let http = Client::builder()
            .user_agent(QQ_USER_AGENT)
            .timeout(Duration::from_secs(20))
            .build()
            .expect("failed to build reqwest client for QQMusicClient");
        Self { http, log }
    }

    async fn post_musicu(&self, cookie: &ParsedQQCookie, body: &Value) -> Result<Value> {
        let resp = self
            .http
            .post("https://u.y.qq.com/cgi-bin/musicu.fcg")
            .header("Referer", QQ_REFERER)
            .header("Origin", QQ_ORIGIN)
            .header("Cookie", &cookie.raw_header)
            .json(body)
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(AppError::QQApi(format!(
                "musicu.fcg 返回 HTTP {}",
                resp.status().as_u16()
            )));
        }

        let text = resp.text().await?;
        let parsed: Value = serde_json::from_str(strip_jsonp(&text))
            .map_err(|e| AppError::QQApi(format!("解析 musicu.fcg 响应失败: {e}")))?;
        Ok(parsed)
    }

    async fn get_json(&self, url: &str, cookie: Option<&ParsedQQCookie>) -> Result<Value> {
        let mut req = self
            .http
            .get(url)
            .header("Referer", QQ_REFERER)
            .header("Origin", QQ_ORIGIN);
        if let Some(c) = cookie {
            req = req.header("Cookie", &c.raw_header);
        }
        let resp = req.send().await?;
        if !resp.status().is_success() {
            return Err(AppError::QQApi(format!(
                "QQ音乐接口返回 HTTP {}",
                resp.status().as_u16()
            )));
        }
        let text = resp.text().await?;
        let parsed: Value = serde_json::from_str(strip_jsonp(&text))
            .map_err(|e| AppError::QQApi(format!("解析 QQ音乐响应 JSON 失败: {e}")))?;
        Ok(parsed)
    }

    /// Verify QQ Music Cookie login state and return `(nickname, uin, mymusic_like_id)`.
    pub async fn check_login_status(&self, raw_cookie: &str) -> Result<(String, String, Option<String>)> {
        let cookie = parse_qq_cookie(raw_cookie)?;
        let url = format!(
            "https://c.y.qq.com/rsc/fcgi-bin/fcg_get_profile_homepage.fcg?cid=205360838&ct=20&userid={}&reqfrom=1&reqtype=0&format=json&g_tk={}",
            cookie.uin, cookie.g_tk
        );
        let payload = self.get_json(&url, Some(&cookie)).await?;
        let code = payload.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code == 1000 || code == 1001 {
            return Err(AppError::QQAuth(
                "QQ_COOKIE 已过期或未登录（code=1000），请重新在 https://y.qq.com 登录后复制完整 Cookie。"
                    .to_string(),
            ));
        }
        if code != 0 {
            return Err(AppError::QQAuth(format!(
                "QQ音乐登录校验失败（code={code}），请检查 QQ_COOKIE 是否完整有效。"
            )));
        }

        let creator = payload.pointer("/data/creator");
        let nickname = creator
            .and_then(|c| c.get("nick"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();

        if nickname.is_empty() {
            return Err(AppError::QQAuth(
                "未能获取到 QQ 音乐账号昵称，Cookie 可能已失效或未包含有效 qm_keyst。"
                    .to_string(),
            ));
        }

        let like_id = payload
            .pointer("/data/mymusic/0/id")
            .map(|v| value_to_trimmed_string(Some(v)))
            .filter(|s| !s.is_empty() && s != "0");

        Ok((nickname, cookie.uin, like_id))
    }

    /// Add a song to QQ Music "我喜欢" (`dirId = 201`) via signed `musics.fcg` (`music.musicasset.PlaylistDetailWrite.AddSonglist`).
    pub async fn like_song(&self, track_id: &str, _song_mid: &str, raw_cookie: &str) -> Result<()> {
        let cookie = parse_qq_cookie(raw_cookie)?;
        let song_id_num: i64 = track_id.trim().parse().unwrap_or(0);
        if song_id_num <= 0 {
            return Err(AppError::QQApi(
                "缺少有效的 QQ 音乐歌曲 ID，无法收藏到「我喜欢」。".to_string(),
            ));
        }

        let uin_num: u64 = cookie.uin.parse().unwrap_or(0);
        let body = json!({
            "comm": {
                "cv": 4747474,
                "ct": 24,
                "format": "json",
                "inCharset": "utf-8",
                "outCharset": "utf-8",
                "notice": 0,
                "platform": "yqq.json",
                "needNewCode": 1,
                "uin": uin_num,
                "g_tk_new_20200303": cookie.g_tk,
                "g_tk": cookie.g_tk
            },
            "req_1": {
                "module": "music.musicasset.PlaylistDetailWrite",
                "method": "AddSonglist",
                "param": {
                    "dirId": 201,
                    "v_songInfo": [{
                        "songType": 0,
                        "songId": song_id_num
                    }]
                }
            }
        });

        let payload_str = serde_json::to_string(&body)?;
        let sign = compute_qq_zzc_sign(&payload_str);
        let ts_ms = chrono::Utc::now().timestamp_millis();
        let url = format!("https://u.y.qq.com/cgi-bin/musics.fcg?_={ts_ms}&sign={sign}");

        let resp = self
            .http
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Referer", QQ_REFERER)
            .header("Origin", QQ_ORIGIN)
            .header("Cookie", &cookie.raw_header)
            .body(payload_str)
            .send()
            .await?;

        let status = resp.status();
        let raw_bytes = resp.bytes().await?;
        // QQ Music may return GBK bytes inside `dirName` ("我喜欢"); lossy UTF-8 keeps JSON valid.
        let text = String::from_utf8_lossy(&raw_bytes);
        if !status.is_success() {
            return Err(AppError::QQApi(format!(
                "QQ音乐收藏接口返回 HTTP {status}: {}",
                text.chars().take(200).collect::<String>()
            )));
        }
        let payload: Value = serde_json::from_str(&text).map_err(|e| {
            AppError::QQApi(format!(
                "解析 QQ 音乐收藏接口响应失败: {e} ({})",
                text.chars().take(200).collect::<String>()
            ))
        })?;

        let top_code = payload.get("code").and_then(Value::as_i64).unwrap_or(-1);
        let req_code = payload
            .pointer("/req_1/code")
            .and_then(Value::as_i64)
            .unwrap_or(top_code);
        if matches!(top_code, 1000 | 1001 | 200001) || matches!(req_code, 1000 | 1001 | 200001) {
            return Err(AppError::QQAuth(format!(
                "QQ音乐登录态已失效，无法同步「我喜欢」(code={req_code})"
            )));
        }
        if req_code != 0 {
            return Err(AppError::QQApi(format!(
                "QQ音乐收藏到「我喜欢」失败 (code={req_code}): {}",
                text.chars().take(260).collect::<String>()
            )));
        }
        Ok(())
    }

    /// Resolve a QQ Music playlist ID from a URL, short link (`c6.y.qq.com`), share text, or raw ID.
    pub async fn parse_playlist_id(&self, raw_ref: &str) -> Result<String> {
        let text = raw_ref.trim();
        if text.is_empty() {
            return Err(AppError::QQApi("请输入 QQ 音乐歌单分享链接或 ID。".to_string()));
        }
        if let Some(id) = parse_qq_playlist_id_sync(text) {
            return Ok(id);
        }

        static URL_RE: OnceLock<Regex> = OnceLock::new();
        let url_re = URL_RE.get_or_init(|| Regex::new(r#"https?://[^\s"'<>]+"#).unwrap());
        if let Some(m) = url_re.find(text) {
            let candidate_url = m.as_str();
            if let Ok(resp) = self.http.get(candidate_url).send().await {
                let final_url = resp.url().as_str().to_string();
                if let Some(id) = parse_qq_playlist_id_sync(&final_url) {
                    return Ok(id);
                }
                if let Ok(body) = resp.text().await {
                    if let Some(id) = parse_qq_playlist_id_sync(&body) {
                        return Ok(id);
                    }
                }
            }
        }

        Err(AppError::QQApi(format!(
            "无法从「{text}」中解析出 QQ 音乐歌单 ID，请粘贴分享链接（如 y.qq.com/n/ryqq/playlist/... 或 c6.y.qq.com 短链）或数字 ID。"
        )))
    }

    /// Fetch user's "每日30首" daily recommended tracks.
    pub async fn fetch_daily_recommend_songs(&self, raw_cookie: &str) -> Result<Vec<SourceTrack>> {
        let cookie = parse_qq_cookie(raw_cookie)?;
        let (nick, uin, _) = self.check_login_status(raw_cookie).await?;
        self.log.info(format!("QQ音乐登录态有效：{nick} (uin={uin})"));

        let body = json!({
            "comm": {
                "ct": 24,
                "cv": 0,
                "uin": cookie.uin
            },
            "recommend": {
                "module": "music.recommend.RecommendFeed",
                "method": "get_recommend_feed",
                "param": {
                    "direction": 0,
                    "page": 1,
                    "v_cache": [],
                    "v_uniq": [],
                    "s_num": 0
                }
            }
        });

        let payload = self.post_musicu(&cookie, &body).await?;
        let Some(daily_id) = extract_daily_30_playlist_id(&payload) else {
            return Err(AppError::QQApi(
                "未能从 QQ 音乐推荐流中定位到「每日30首」歌单 ID，请先在 QQ 音乐网页端或 App 打开一次「每日30首」后再试。"
                    .to_string(),
            ));
        };

        self.log
            .info(format!("已定位 QQ 音乐每日30首歌单 ID: {daily_id}"));
        let detail = self.fetch_playlist_detail(&daily_id, raw_cookie).await?;
        Ok(detail.tracks)
    }

    /// Fetch both created (including "我喜欢") and collected playlists for the logged-in QQ Music account.
    pub async fn fetch_user_playlists(&self, raw_cookie: &str) -> Result<Vec<PlaylistSummary>> {
        let cookie = parse_qq_cookie(raw_cookie)?;
        let (nick, uin, like_id) = self.check_login_status(raw_cookie).await?;

        let mut playlists: Vec<PlaylistSummary> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        // 1. Created playlists (includes "我喜欢" if present in homepage)
        if let Some(lid) = like_id {
            if seen.insert(lid.clone()) {
                playlists.push(PlaylistSummary {
                    playlist_id: lid,
                    name: "我喜欢".to_string(),
                    track_count: 0,
                    creator_name: nick.clone(),
                    subscribed: false,
                    description: String::new(),
                });
            }
        }

        let created_url = format!(
            "https://c.y.qq.com/rsc/fcgi-bin/fcg_user_created_diss?hostuin={}&sin=0&size=200&r=0&g_tk={}&format=json",
            uin, cookie.g_tk
        );
        if let Ok(payload) = self.get_json(&created_url, Some(&cookie)).await {
            if let Some(list) = payload.pointer("/data/disslist").and_then(Value::as_array) {
                for item in list {
                    let tid = value_to_trimmed_string(item.get("tid"));
                    if tid.is_empty() || tid == "0" {
                        continue;
                    }
                    let name = item
                        .get("diss_name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_string();
                    let count = item.get("song_cnt").and_then(Value::as_i64).unwrap_or(0);
                    if let Some(existing) = playlists.iter_mut().find(|p| p.playlist_id == tid) {
                        if !name.is_empty() {
                            existing.name = name;
                        }
                        if count > 0 {
                            existing.track_count = count;
                        }
                        continue;
                    }
                    if seen.insert(tid.clone()) {
                        playlists.push(PlaylistSummary {
                            playlist_id: tid,
                            name: if name.is_empty() {
                                "未命名歌单".to_string()
                            } else {
                                name
                            },
                            track_count: count,
                            creator_name: nick.clone(),
                            subscribed: false,
                            description: String::new(),
                        });
                    }
                }
            }
        }

        // 2. Collected / subscribed playlists
        let fav_url = format!(
            "https://c.y.qq.com/fav/fcgi-bin/fcg_get_profile_order_asset.fcg?ct=20&cid=205360956&userid={}&reqtype=3&sin=0&ein=200&format=json&g_tk={}",
            uin, cookie.g_tk
        );
        if let Ok(payload) = self.get_json(&fav_url, Some(&cookie)).await {
            if let Some(list) = payload.pointer("/data/cdlist").and_then(Value::as_array) {
                for item in list {
                    let tid = value_to_trimmed_string(
                        item.get("dissid").or_else(|| item.get("tid")),
                    );
                    if tid.is_empty() || tid == "0" || !seen.insert(tid.clone()) {
                        continue;
                    }
                    let name = item
                        .get("dissname")
                        .or_else(|| item.get("title"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("未命名歌单")
                        .to_string();
                    let count = item
                        .get("songnum")
                        .or_else(|| item.get("song_cnt"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    let creator = item
                        .get("nickname")
                        .or_else(|| item.get("creator"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_string();

                    playlists.push(PlaylistSummary {
                        playlist_id: tid,
                        name,
                        track_count: count,
                        creator_name: creator,
                        subscribed: true,
                        description: String::new(),
                    });
                }
            }
        }

        Ok(playlists)
    }

    /// Fetch full QQ Music playlist metadata and tracks (paginated `musicu.fcg` with legacy `cdinfo` fallback).
    pub async fn fetch_playlist_detail(
        &self,
        playlist_ref: &str,
        raw_cookie: &str,
    ) -> Result<PlaylistDetail> {
        let playlist_id = self.parse_playlist_id(playlist_ref).await?;
        let parsed_cookie = parse_qq_cookie(raw_cookie).ok();
        let disstid_num: i64 = playlist_id.parse().map_err(|_| {
            AppError::QQApi(format!("QQ 音乐歌单 ID 必须为数字: {playlist_id}"))
        })?;

        // Primary: musicu.fcg `music.srfDissInfo.aiDissInfo.uniform_get_Dissinfo`
        if let Some(ref cookie) = parsed_cookie {
            if let Ok(detail) = self
                .fetch_playlist_detail_musicu(disstid_num, &playlist_id, cookie)
                .await
            {
                if !detail.tracks.is_empty() {
                    return Ok(detail);
                }
            }
        }

        // Fallback: legacy `fcg_ucc_getcdinfo_byids_cp.fcg` (works for public playlists even without cookie)
        let g_tk = parsed_cookie.as_ref().map(|c| c.g_tk).unwrap_or(5381);
        let url = format!(
            "https://i.y.qq.com/qzone-music/fcg-bin/fcg_ucc_getcdinfo_byids_cp.fcg?type=1&json=1&utf8=1&onlysong=0&disstid={}&format=json&g_tk={}",
            playlist_id, g_tk
        );
        let payload = self.get_json(&url, parsed_cookie.as_ref()).await?;
        let cd = payload
            .get("cdlist")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .ok_or_else(|| {
                AppError::QQApi(format!(
                    "未能读取 QQ 音乐歌单 {playlist_id}，如果是私密歌单请先配置有效的 QQ_COOKIE。"
                ))
            })?;

        let name = cd
            .get("dissname")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("QQ音乐歌单_{playlist_id}"));
        let description = cd
            .get("desc")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let creator_name = cd
            .get("nickname")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let tracks: Vec<SourceTrack> = cd
            .get("songlist")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(parse_qq_song).collect())
            .unwrap_or_default();

        if tracks.is_empty() {
            return Err(AppError::QQApi(format!(
                "QQ 音乐歌单「{name}」曲目为空，如果是私密歌单请先配置有效的 QQ_COOKIE。"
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

    async fn fetch_playlist_detail_musicu(
        &self,
        disstid_num: i64,
        playlist_id: &str,
        cookie: &ParsedQQCookie,
    ) -> Result<PlaylistDetail> {
        let mut tracks: Vec<SourceTrack> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut name = String::new();
        let mut description = String::new();
        let mut creator_name = String::new();

        let page_size: i64 = 100;
        let mut begin: i64 = 0;

        loop {
            let body = json!({
                "comm": {
                    "ct": 24,
                    "cv": 0,
                    "uin": cookie.uin
                },
                "req": {
                    "module": "music.srfDissInfo.aiDissInfo",
                    "method": "uniform_get_Dissinfo",
                    "param": {
                        "disstid": disstid_num,
                        "enc_host_uin": "",
                        "tag": 1,
                        "userinfo": 1,
                        "song_begin": begin,
                        "song_num": page_size
                    }
                }
            });

            let payload = self.post_musicu(cookie, &body).await?;
            let data = payload
                .pointer("/req/data")
                .ok_or_else(|| AppError::QQApi("musicu 歌单详情返回缺少 data 字段".to_string()))?;

            if begin == 0 {
                if let Some(dir) = data.get("dirinfo") {
                    name = dir
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_string();
                    description = dir
                        .get("desc")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_string();
                    creator_name = dir
                        .pointer("/creator/nick")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_string();
                }
            }

            let songlist = data
                .get("songlist")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let batch_len = songlist.len();

            for item in &songlist {
                if let Some(track) = parse_qq_song(item) {
                    if seen.insert(track.track_id.clone()) {
                        tracks.push(track);
                    }
                }
            }

            let total = data
                .pointer("/dirinfo/songnum")
                .or_else(|| data.get("total_song_num"))
                .and_then(Value::as_i64)
                .unwrap_or(0);

            begin += batch_len as i64;
            if batch_len < page_size as usize || (total > 0 && begin >= total) || begin >= 2000 {
                break;
            }
        }

        if name.is_empty() {
            name = format!("QQ音乐歌单_{playlist_id}");
        }

        Ok(PlaylistDetail {
            playlist_id: playlist_id.to_string(),
            name,
            description,
            creator_name,
            tracks,
        })
    }
}
