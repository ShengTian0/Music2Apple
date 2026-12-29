"""网易云音乐每日推荐与歌单抓取模块（原生 weapi 加密，无需第三方 pyncm）。"""

from __future__ import annotations

import base64
import json
import logging
import re
import secrets
from dataclasses import dataclass
from typing import Any
from urllib.parse import parse_qs, urlparse

import requests

from models import SourceTrack

logger = logging.getLogger(__name__)

NCM_BASE_URL = "https://music.163.com"
USER_AGENT = (
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
)

# 网易云 Web 端 weapi 固定公钥参数（与 music.163.com 前端 core.js 一致）
WEAPI_AES_KEY = "0CoJUm6Qyw8W8jud"
WEAPI_AES_IV = b"0102030405060708"
WEAPI_RSA_PUBKEY = "010001"
WEAPI_RSA_MODULUS = (
    "00e0b509f6259df8642dbc35662901477df22677ec152b5ff68ace615bb7b725152b3ab17a876aea"
    "8a5aa76d2e417629ec4ee341f56135fccf695280104e0312ecbda92557c93870114af6c9d05c4f7f"
    "0c3685b7a46bee255932575cce10b424d813cfe4875d3e82047b97ddef52741d546b8e289dc6935b"
    "3ece0462db0a22b8e7"
)
_SECRET_ALPHABET = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"

_URL_RE = re.compile(r"https?://[^\s<>\"']+")
_ID_IN_TEXT_RE = re.compile(r"(?:playlist[/?#].*?[?&]id=|/playlist/)(\d+)")


@dataclass(frozen=True)
class PlaylistSummary:
    playlist_id: str
    name: str
    track_count: int
    creator_name: str
    subscribed: bool  # True=我收藏的，False=我创建的
    description: str = ""


@dataclass(frozen=True)
class PlaylistDetail:
    playlist_id: str
    name: str
    description: str
    creator_name: str
    tracks: list[SourceTrack]


class NetEaseAuthError(RuntimeError):
    """网易云登录态缺失或已失效。"""


class NetEaseAPIError(RuntimeError):
    """网易云接口请求异常。"""


def parse_cookie_string(raw_cookie: str) -> dict[str, str]:
    """解析完整 Cookie 字符串，或直接接受裸 MUSIC_U 值。"""
    cleaned = raw_cookie.strip().strip('"').strip("'")
    if not cleaned:
        raise NetEaseAuthError("未配置 NCM_COOKIE。")

    if "=" not in cleaned:
        return {"MUSIC_U": cleaned}

    cookies: dict[str, str] = {}
    for part in cleaned.split(";"):
        item = part.strip()
        if not item or "=" not in item:
            continue
        key, value = item.split("=", 1)
        key = key.strip()
        value = value.strip()
        if key:
            cookies[key] = value

    if not cookies.get("MUSIC_U"):
        raise NetEaseAuthError("NCM_COOKIE 中缺少 MUSIC_U 字段，请重新从浏览器复制。")
    return cookies


def _aes_cbc_encrypt(text: str, key: str) -> str:
    try:
        from Crypto.Cipher import AES
        from Crypto.Util.Padding import pad
    except ImportError as exc:
        raise NetEaseAPIError(
            "缺少依赖 pycryptodome，请先执行 uv pip install --python .venv/bin/python -r requirements.txt"
        ) from exc

    cipher = AES.new(key.encode("utf-8"), AES.MODE_CBC, WEAPI_AES_IV)
    encrypted = cipher.encrypt(pad(text.encode("utf-8"), AES.block_size))
    return base64.b64encode(encrypted).decode("utf-8")


def _rsa_encrypt(
    text: str, pubkey: str = WEAPI_RSA_PUBKEY, modulus: str = WEAPI_RSA_MODULUS
) -> str:
    reversed_bytes = text[::-1].encode("utf-8")
    rs = pow(int.from_bytes(reversed_bytes, "big"), int(pubkey, 16), int(modulus, 16))
    return format(rs, "x").zfill(256)


def weapi_encrypt(payload: dict[str, Any], csrf_token: str = "") -> dict[str, str]:
    """按网易云 weapi 协议加密请求参数，返回 params 与 encSecKey。"""
    body = dict(payload)
    body.setdefault("csrf_token", csrf_token)
    serialized = json.dumps(body, separators=(",", ":"), ensure_ascii=False)
    secret_key = "".join(secrets.choice(_SECRET_ALPHABET) for _ in range(16))

    first = _aes_cbc_encrypt(serialized, WEAPI_AES_KEY)
    params = _aes_cbc_encrypt(first, secret_key)
    enc_sec_key = _rsa_encrypt(secret_key)
    return {"params": params, "encSecKey": enc_sec_key}


def _weapi_post_response(
    path: str,
    raw_cookie: str = "",
    payload: dict[str, Any] | None = None,
    timeout: int = 20,
) -> requests.Response:
    cookies: dict[str, str] = {}
    csrf_token = ""
    if raw_cookie.strip():
        cookies = parse_cookie_string(raw_cookie)
        csrf_token = cookies.get("__csrf", "")

    form_data = weapi_encrypt(payload or {}, csrf_token=csrf_token)

    url = f"{NCM_BASE_URL}{path}"
    if csrf_token:
        url = f"{url}?csrf_token={csrf_token}"

    headers = {
        "User-Agent": USER_AGENT,
        "Referer": f"{NCM_BASE_URL}/",
        "Origin": NCM_BASE_URL,
        "Content-Type": "application/x-www-form-urlencoded",
    }
    resp = requests.post(
        url,
        data=form_data,
        headers=headers,
        cookies=cookies or None,
        timeout=timeout,
    )
    resp.raise_for_status()
    return resp


def _weapi_post(
    path: str,
    raw_cookie: str = "",
    payload: dict[str, Any] | None = None,
    timeout: int = 20,
) -> dict[str, Any]:
    return _weapi_post_response(
        path,
        raw_cookie=raw_cookie,
        payload=payload,
        timeout=timeout,
    ).json()


def create_qr_login_key() -> str:
    """申请网易云二维码登录 unikey。"""
    payload = _weapi_post("/weapi/login/qrcode/unikey", "", {"type": 1}, timeout=8)
    key = str(payload.get("unikey") or "").strip()
    if payload.get("code") != 200 or not key:
        raise NetEaseAPIError(f"获取网易云登录二维码失败: {payload}")
    return key


def qr_login_url(key: str) -> str:
    return f"{NCM_BASE_URL}/login?codekey={key}"


def extract_cookie_header_from_response(resp: requests.Response) -> str:
    """从响应 CookieJar 组装简洁可用的 Cookie 字符串（保留 MUSIC_U 与 __csrf 等字段）。"""
    pairs: dict[str, str] = {}
    for cookie in resp.cookies:
        if cookie.name and cookie.value:
            pairs[cookie.name] = cookie.value
    if not pairs.get("MUSIC_U"):
        return ""
    return "; ".join(f"{k}={v}" for k, v in pairs.items())


def check_qr_login(key: str) -> tuple[int, str, str]:
    """轮询网易云二维码扫码状态。

    返回 (code, message, cookie_str)：
    - 800: 二维码已过期
    - 801: 等待扫码
    - 802: 已扫码，等待手机端确认
    - 803: 登录成功，cookie_str 包含 MUSIC_U 等字段
    """
    resp = _weapi_post_response(
        "/weapi/login/qrcode/client/login",
        "",
        {"type": 1, "key": key},
        timeout=6,
    )
    data = resp.json()
    code = int(data.get("code") or 0)
    message = str(data.get("message") or "").strip()
    cookie_str = ""
    if code == 803:
        cookie_str = extract_cookie_header_from_response(resp)
        if not cookie_str:
            # 兜底：部分响应可能把 cookie 字符串直接放在 body["cookie"]
            raw_body_cookie = str(data.get("cookie") or "").strip()
            if "MUSIC_U=" in raw_body_cookie:
                cookie_str = raw_body_cookie
    return code, message, cookie_str


def _extract_id_from_url(url: str) -> str | None:
    parsed = urlparse(url)
    # 普通链接：?id=12345
    qs_id = parse_qs(parsed.query).get("id")
    if qs_id and qs_id[0].isdigit():
        return qs_id[0]
    # hash 路由链接：/#/playlist?id=12345
    if parsed.fragment:
        frag_parsed = urlparse(parsed.fragment)
        frag_id = parse_qs(frag_parsed.query).get("id")
        if frag_id and frag_id[0].isdigit():
            return frag_id[0]
        match = re.search(r"/playlist/(\d+)", frag_parsed.path)
        if match:
            return match.group(1)
    # 路径形式：/playlist/12345 或 /m/playlist/12345
    match = re.search(r"/playlist/(\d+)", parsed.path)
    if match:
        return match.group(1)
    return None


def parse_playlist_id(raw_input: str, resolve_short_url: bool = True) -> str:
    """从分享文本、网页/移动端链接、短链（163cn.tv）或纯数字 ID 提取网易云歌单 ID。"""
    text = raw_input.strip()
    if not text:
        raise NetEaseAPIError("请输入网易云歌单分享链接或歌单 ID。")

    if text.isdigit():
        return text

    match = _ID_IN_TEXT_RE.search(text)
    if match:
        return match.group(1)

    urls = _URL_RE.findall(text)
    for url in urls:
        found = _extract_id_from_url(url)
        if found:
            return found

    if resolve_short_url and urls:
        for url in urls:
            # 常见网易云短链域名（如 163cn.tv）通过重定向拿到真实 URL
            host = (urlparse(url).hostname or "").lower()
            if "163cn.tv" in host or "163.com" in host or "music.163" in host:
                try:
                    resp = requests.get(
                        url,
                        headers={"User-Agent": USER_AGENT},
                        allow_redirects=True,
                        timeout=12,
                    )
                    found = _extract_id_from_url(resp.url)
                    if found:
                        return found
                    text_match = _ID_IN_TEXT_RE.search(resp.text[:8000])
                    if text_match:
                        return text_match.group(1)
                except requests.RequestException as exc:
                    logger.debug("解析短链失败 %s: %s", url, exc)

    raise NetEaseAPIError(
        f"无法从输入中识别网易云歌单 ID：{text[:120]}"
    )


def _song_dict_to_source_track(song: dict[str, Any]) -> SourceTrack | None:
    song_id = str(song.get("id") or "").strip()
    name = str(song.get("name") or "").strip()
    if not song_id or not name:
        return None

    raw_artists = song.get("ar") or song.get("artists") or []
    artists = tuple(
        str(ar.get("name") or "").strip()
        for ar in raw_artists
        if str(ar.get("name") or "").strip()
    )
    album_obj = song.get("al") or song.get("album") or {}
    album = str(album_obj.get("name") or "").strip()
    duration_ms = int(song.get("dt") or song.get("duration") or 0)
    reason = str(song.get("reason") or "").strip()

    return SourceTrack(
        track_id=song_id,
        name=name,
        artists=artists,
        album=album,
        duration_ms=duration_ms,
        reason=reason,
    )


def check_login_status(raw_cookie: str) -> dict[str, Any]:
    """校验网易云登录状态，返回账号 profile。"""
    status = _weapi_post("/weapi/w/nuser/account/get", raw_cookie)
    if status.get("code") in (301, 302, 401):
        raise NetEaseAuthError(f"网易云登录态已失效或 Cookie 无效: {status}")
    profile = status.get("profile") or (status.get("data") or {}).get("profile")
    if not profile:
        raise NetEaseAuthError(
            f"网易云未登录或 Cookie 无效，接口返回: {status}"
        )
    return profile


def parse_daily_songs(payload: dict[str, Any]) -> list[SourceTrack]:
    """将网易云日推接口返回体解析为标准 SourceTrack 列表。"""
    code = payload.get("code")
    if code in (301, 302, 401):
        raise NetEaseAuthError(f"网易云需要登录或 Cookie 已失效 (code={code})")
    if code is not None and code != 200:
        raise NetEaseAPIError(f"网易云日推接口返回异常: code={code}, body={payload}")

    data = payload.get("data") or {}
    raw_songs = data.get("dailySongs") or payload.get("recommend") or []
    tracks: list[SourceTrack] = []
    for song in raw_songs:
        track = _song_dict_to_source_track(song)
        if track is not None:
            tracks.append(track)
    return tracks


def fetch_daily_recommend_songs(raw_cookie: str) -> list[SourceTrack]:
    """拉取当前账号当天的网易云每日推荐歌曲。"""
    # 先校验登录态：未登录/失效时 NetEase 日推接口仍可能返回 200 和游客默认歌单
    check_login_status(raw_cookie)
    payload = _weapi_post("/weapi/v3/discovery/recommend/songs", raw_cookie)
    tracks = parse_daily_songs(payload)
    if not tracks:
        logger.debug("v3 日推接口返回空列表，尝试 v2 接口...")
        payload = _weapi_post("/weapi/v2/discovery/recommend/songs", raw_cookie)
        tracks = parse_daily_songs(payload)
    if not tracks:
        raise NetEaseAPIError("网易云每日推荐返回为空，请检查 Cookie 是否有效或稍后重试。")
    return tracks


def parse_user_playlists(payload: dict[str, Any], user_id: str) -> list[PlaylistSummary]:
    """解析用户歌单列表（含自己创建的与收藏的）。"""
    code = payload.get("code")
    if code in (301, 302, 401):
        raise NetEaseAuthError(f"网易云需要登录或 Cookie 已失效 (code={code})")
    if code is not None and code != 200:
        raise NetEaseAPIError(f"获取网易云用户歌单失败: code={code}, body={payload}")

    raw_list = payload.get("playlist") or []
    items: list[PlaylistSummary] = []
    for pl in raw_list:
        pid = str(pl.get("id") or "").strip()
        name = str(pl.get("name") or "").strip()
        if not pid or not name:
            continue
        creator = pl.get("creator") or {}
        creator_uid = str(creator.get("userId") or "")
        creator_name = str(creator.get("nickname") or "").strip()
        subscribed = bool(pl.get("subscribed")) or (
            bool(user_id) and bool(creator_uid) and creator_uid != str(user_id)
        )
        items.append(
            PlaylistSummary(
                playlist_id=pid,
                name=name,
                track_count=int(pl.get("trackCount") or 0),
                creator_name=creator_name,
                subscribed=subscribed,
                description=str(pl.get("description") or "").strip(),
            )
        )
    return items


def fetch_user_playlists(raw_cookie: str, limit: int = 200) -> list[PlaylistSummary]:
    """拉取当前登录网易云账号中已创建和已收藏的全部歌单。"""
    profile = check_login_status(raw_cookie)
    user_id = str(profile.get("userId") or "").strip()
    if not user_id:
        raise NetEaseAuthError("无法获取网易云用户 ID。")

    playlists: list[PlaylistSummary] = []
    offset = 0
    page_size = min(100, max(1, limit))
    while len(playlists) < limit:
        payload = _weapi_post(
            "/weapi/user/playlist",
            raw_cookie,
            {"uid": user_id, "limit": page_size, "offset": offset, "includeVideo": True},
        )
        batch = parse_user_playlists(payload, user_id=user_id)
        playlists.extend(batch)
        if not payload.get("more") or len(batch) < page_size:
            break
        offset += page_size
    return playlists


def _fetch_songs_by_ids(track_ids: list[str], raw_cookie: str = "") -> list[SourceTrack]:
    """按 track_id 批量拉取歌曲详情，保持原始歌单顺序。"""
    if not track_ids:
        return []
    songs_by_id: dict[str, SourceTrack] = {}
    batch_size = 400
    for idx in range(0, len(track_ids), batch_size):
        chunk = track_ids[idx : idx + batch_size]
        payload = _weapi_post(
            "/weapi/v3/song/detail",
            raw_cookie,
            {"c": json.dumps([{"id": int(tid)} for tid in chunk if tid.isdigit()])},
        )
        if payload.get("code") not in (None, 200):
            raise NetEaseAPIError(
                f"批量获取歌曲详情失败: code={payload.get('code')}"
            )
        for song in payload.get("songs") or []:
            track = _song_dict_to_source_track(song)
            if track is not None:
                songs_by_id[track.track_id] = track

    return [songs_by_id[tid] for tid in track_ids if tid in songs_by_id]


def fetch_playlist_detail(playlist_ref: str, raw_cookie: str = "") -> PlaylistDetail:
    """按歌单分享链接或 ID 拉取歌单元信息及全部曲目（自动补全超过默认截断的歌曲）。"""
    playlist_id = parse_playlist_id(playlist_ref)
    payload = _weapi_post(
        "/weapi/v6/playlist/detail",
        raw_cookie,
        {"id": playlist_id, "n": 100000, "s": 0},
    )
    code = payload.get("code")
    if code in (301, 302, 401):
        raise NetEaseAuthError(f"访问该歌单需要登录或 Cookie 已失效 (code={code})")
    if code != 200 or not payload.get("playlist"):
        raise NetEaseAPIError(
            f"获取网易云歌单详情失败 (id={playlist_id}, code={code})：{payload.get('message') or ''}"
        )

    pl = payload["playlist"]
    name = str(pl.get("name") or f"网易云歌单-{playlist_id}").strip()
    description = str(pl.get("description") or "").strip()
    creator_name = str((pl.get("creator") or {}).get("nickname") or "").strip()

    # 先收集 tracks 中已有的完整详情
    existing_by_id: dict[str, SourceTrack] = {}
    for song in pl.get("tracks") or []:
        track = _song_dict_to_source_track(song)
        if track is not None:
            existing_by_id[track.track_id] = track

    # 按 trackIds 保留完整顺序并补全缺失详情（网易云大歌单或未登录时 tracks 会被截断）
    all_ids = [
        str(item.get("id") or "").strip()
        for item in (pl.get("trackIds") or [])
        if str(item.get("id") or "").strip()
    ]
    if all_ids:
        missing_ids = [tid for tid in all_ids if tid not in existing_by_id]
        if missing_ids:
            logger.info(
                "歌单「%s」共 %d 首，补全剩余 %d 首曲目详情...",
                name,
                len(all_ids),
                len(missing_ids),
            )
            fetched = _fetch_songs_by_ids(missing_ids, raw_cookie=raw_cookie)
            for track in fetched:
                existing_by_id[track.track_id] = track
        tracks = [existing_by_id[tid] for tid in all_ids if tid in existing_by_id]
    else:
        tracks = list(existing_by_id.values())

    if not tracks:
        raise NetEaseAPIError(
            f"歌单「{name}」曲目为空，如果是私密歌单请先配置有效的 NCM_COOKIE。"
        )

    return PlaylistDetail(
        playlist_id=playlist_id,
        name=name,
        description=description,
        creator_name=creator_name,
        tracks=tracks,
    )
