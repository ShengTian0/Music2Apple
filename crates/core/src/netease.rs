use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockEncrypt, BlockEncryptMut, KeyInit, KeyIvInit};
use aes::Aes128;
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
pub const NCM_EAPI_BASE_URL: &str = "https://interface.music.163.com";
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

// NetEase Web API (weapi) fixed public parameters matching music.163.com core.js.
const WEAPI_AES_KEY: &[u8; 16] = b"0CoJUm6Qyw8W8jud";
const WEAPI_AES_IV: &[u8; 16] = b"0102030405060708";
const EAPI_AES_KEY: &[u8; 16] = b"e82ckenh8dichen8";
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

/// Pure-Rust RFC 1321 MD5 hex digest (used for NetEase EAPI payload signing).
pub fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];

    let mut msg = input.to_vec();
    let orig_bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&orig_bit_len.to_le_bytes());

    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Encrypt a NetEase EAPI payload using AES-128-ECB + PKCS7 and return uppercase hex `params`.
pub fn eapi_encrypt(api_path: &str, payload: &Value) -> Result<String> {
    let text = serde_json::to_string(payload)?;
    let msg = format!("nobody{api_path}use{text}md5forencrypt");
    let digest = md5_hex(msg.as_bytes());
    let raw = format!("{api_path}-36cd479b6b5-{text}-36cd479b6b5-{digest}");

    let bytes = raw.as_bytes();
    let pad_len = 16 - (bytes.len() % 16);
    let mut buf = Vec::with_capacity(bytes.len() + pad_len);
    buf.extend_from_slice(bytes);
    buf.resize(bytes.len() + pad_len, pad_len as u8);

    let cipher = Aes128::new(EAPI_AES_KEY.into());
    for chunk in buf.chunks_exact_mut(16) {
        cipher.encrypt_block(chunk.into());
    }
    Ok(buf.iter().map(|b| format!("{b:02X}")).collect())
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
        song_mid: String::new(),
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

    async fn eapi_post(
        &self,
        api_path: &str,
        raw_cookie: &str,
        payload: &Value,
    ) -> Result<Value> {
        let mut cookies = parse_cookie_string(raw_cookie)?;
        cookies.entry("os".to_string()).or_insert_with(|| "pc".to_string());
        cookies
            .entry("appver".to_string())
            .or_insert_with(|| "3.0.18.203152".to_string());
        cookies
            .entry("channel".to_string())
            .or_insert_with(|| "netease".to_string());
        let csrf = cookies.get("__csrf").cloned().unwrap_or_default();
        let now_sec = chrono::Utc::now().timestamp();
        let header_obj = json!({
            "osver": "Microsoft-Windows-10-Professional-build-19045-64bit",
            "deviceId": "undefined",
            "os": "pc",
            "appver": "3.0.18.203152",
            "versioncode": "140",
            "mobilename": "",
            "buildver": now_sec.to_string(),
            "resolution": "1920x1080",
            "__csrf": csrf,
            "channel": "netease",
            "requestId": format!("{now_sec}_0001"),
        });

        let mut map = payload.as_object().cloned().unwrap_or_default();
        map.insert(
            "header".to_string(),
            Value::String(serde_json::to_string(&header_obj)?),
        );
        let full_payload = Value::Object(map);
        let params_hex = eapi_encrypt(api_path, &full_payload)?;
        let eapi_path = api_path.replacen("/api/", "/eapi/", 1);
        let url = format!("{NCM_EAPI_BASE_URL}{eapi_path}");

        let resp = self
            .client
            .post(&url)
            .header("Referer", format!("{NCM_BASE_URL}/"))
            .header("Cookie", format_cookie_header(&cookies))
            .form(&[("params", params_hex.as_str())])
            .send()
            .await?
            .error_for_status()?;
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

    /// Like (heart) a song on NetEase Cloud Music (`POST /eapi/radio/like` via PC EAPI to avoid weapi -460 risk control).
    pub async fn like_song(&self, track_id: &str, raw_cookie: &str) -> Result<()> {
        let tid = track_id.trim();
        if tid.is_empty() {
            return Err(AppError::NetEaseApi("歌曲 ID 为空，无法红心收藏。".to_string()));
        }
        let resp = self
            .eapi_post(
                "/api/radio/like",
                raw_cookie,
                &json!({
                    "alg": "itembased",
                    "trackId": tid,
                    "like": true,
                    "time": "25"
                }),
            )
            .await?;
        let code = resp.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if matches!(code, 301 | 302 | 401) {
            return Err(AppError::NetEaseAuth(format!(
                "网易云登录态失效，无法同步喜欢 (code={code})"
            )));
        }
        if code != 200 {
            return Err(AppError::NetEaseApi(format!(
                "网易云红心收藏失败 (trackId={tid}, code={code}): {resp}"
            )));
        }
        Ok(())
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
