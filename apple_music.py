"""Apple Music Web API (amp-api.music.apple.com) 客户端。"""

from __future__ import annotations

import base64
import json
import logging
import re
import time
from pathlib import Path
from typing import Any

import requests

from models import AppleTrack

logger = logging.getLogger(__name__)

AMP_API_BASE = "https://amp-api.music.apple.com"
WEB_PLAYER_ORIGIN = "https://music.apple.com"
USER_AGENT = (
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
)


class AppleMusicError(RuntimeError):
    """Apple Music 接口通用异常。"""


class AppleMusicAuthError(AppleMusicError):
    """Apple Music 凭证缺失或已失效（401/403）。"""


def _decode_jwt_part(part: str) -> dict[str, Any]:
    try:
        padded = part + "=" * (-len(part) % 4)
        data = json.loads(base64.urlsafe_b64decode(padded).decode("utf-8"))
        return data if isinstance(data, dict) else {}
    except Exception:  # noqa: BLE001
        return {}


def _decode_jwt_exp(token: str) -> int:
    parts = token.split(".")
    if len(parts) < 2:
        return 0
    return int(_decode_jwt_part(parts[1]).get("exp") or 0)


def extract_developer_token_from_js(js_text: str) -> str | None:
    """从 Apple Music 前端 JS bundle 提取可用 Developer Token，优先选择 AMPWebPlay。"""
    candidates = re.findall(
        r"(eyJ[a-zA-Z0-9\-_]+\.[a-zA-Z0-9\-_]+\.[a-zA-Z0-9\-_]+)",
        js_text,
    )
    if not candidates:
        return None

    now = int(time.time())
    best_fallback: str | None = None
    for tok in dict.fromkeys(candidates):
        parts = tok.split(".")
        header = _decode_jwt_part(parts[0])
        payload = _decode_jwt_part(parts[1])
        if header.get("alg") != "ES256":
            continue
        exp = int(payload.get("exp") or 0)
        if exp and exp <= now:
            continue
        if payload.get("iss") == "AMPWebPlay" or header.get("kid") == "WebPlayKid":
            return tok
        if best_fallback is None:
            best_fallback = tok
    return best_fallback


def find_index_js_paths(html_text: str) -> list[str]:
    paths = re.findall(r'(/assets/index[^"\'\s]+\.js)', html_text)
    # 保持顺序去重
    return list(dict.fromkeys(paths))


class AppleMusicClient:
    def __init__(
        self,
        media_user_token: str,
        storefront: str = "cn",
        developer_token: str = "",
        dev_token_cache_file: Path | None = None,
        request_delay: float = 0.25,
        timeout: int = 20,
    ) -> None:
        self.media_user_token = media_user_token.strip()
        self.storefront = storefront.strip().lower() or "cn"
        self.explicit_dev_token = developer_token.strip()
        self.dev_token_cache_file = dev_token_cache_file
        self.request_delay = max(0.0, request_delay)
        self.timeout = timeout
        self._dev_token: str = ""
        self._last_request_ts: float = 0.0
        self.session = requests.Session()
        self.session.headers.update({"User-Agent": USER_AGENT})

    def _throttle(self) -> None:
        if self.request_delay <= 0:
            return
        elapsed = time.monotonic() - self._last_request_ts
        if elapsed < self.request_delay:
            time.sleep(self.request_delay - elapsed)
        self._last_request_ts = time.monotonic()

    def _load_cached_dev_token(self) -> str:
        if not self.dev_token_cache_file or not self.dev_token_cache_file.exists():
            return ""
        try:
            data = json.loads(self.dev_token_cache_file.read_text(encoding="utf-8"))
            token = str(data.get("token") or "").strip()
            exp = int(data.get("exp") or _decode_jwt_exp(token))
            # 提前 1 天刷新，避免临界过期
            if token and exp > int(time.time()) + 86400:
                return token
        except Exception as exc:  # noqa: BLE001
            logger.debug("读取 Developer Token 缓存失败: %s", exc)
        return ""

    def _save_cached_dev_token(self, token: str) -> None:
        if not self.dev_token_cache_file:
            return
        try:
            payload = {"token": token, "exp": _decode_jwt_exp(token)}
            self.dev_token_cache_file.write_text(
                json.dumps(payload, ensure_ascii=False, indent=2),
                encoding="utf-8",
            )
        except Exception as exc:  # noqa: BLE001
            logger.debug("保存 Developer Token 缓存失败: %s", exc)

    def fetch_developer_token(self, force_refresh: bool = False) -> str:
        if self.explicit_dev_token:
            return self.explicit_dev_token
        if not force_refresh and self._dev_token:
            return self._dev_token
        if not force_refresh:
            cached = self._load_cached_dev_token()
            if cached:
                self._dev_token = cached
                return cached

        urls = [
            f"{WEB_PLAYER_ORIGIN}/{self.storefront}/home",
            f"{WEB_PLAYER_ORIGIN}/{self.storefront}/browse",
            f"{WEB_PLAYER_ORIGIN}/us/home",
            WEB_PLAYER_ORIGIN,
        ]
        last_error: Exception | None = None
        for url in urls:
            try:
                logger.debug("抓取 Apple Music 网页以获取 Developer Token: %s", url)
                resp = self.session.get(url, timeout=self.timeout)
                resp.raise_for_status()
                js_paths = find_index_js_paths(resp.text)
                for js_path in js_paths:
                    js_url = f"{WEB_PLAYER_ORIGIN}{js_path}"
                    js_resp = self.session.get(js_url, timeout=self.timeout)
                    js_resp.raise_for_status()
                    token = extract_developer_token_from_js(js_resp.text)
                    if token:
                        self._dev_token = token
                        self._save_cached_dev_token(token)
                        logger.info("已自动获取 Apple Music Developer Token。")
                        return token
            except Exception as exc:  # noqa: BLE001
                last_error = exc
                logger.debug("尝试 %s 失败: %s", url, exc)

        raise AppleMusicError(
            "无法自动从 music.apple.com 获取 Developer Token，"
            "请在 .env 中手动设置 APPLE_DEVELOPER_TOKEN。"
            + (f" 最后错误: {last_error}" if last_error else "")
        )

    def _build_headers(self, require_user_token: bool) -> dict[str, str]:
        dev_token = self.fetch_developer_token()
        headers = {
            "Authorization": f"Bearer {dev_token}",
            "Origin": WEB_PLAYER_ORIGIN,
            "Referer": f"{WEB_PLAYER_ORIGIN}/",
            "Accept": "application/json",
        }
        if require_user_token:
            if not self.media_user_token:
                raise AppleMusicAuthError("未配置 APPLE_MEDIA_USER_TOKEN。")
            headers["Music-User-Token"] = self.media_user_token
        return headers

    def _new_session(self) -> requests.Session:
        session = requests.Session()
        session.headers.update({"User-Agent": USER_AGENT})
        return session

    def _reset_session(self) -> None:
        try:
            self.session.close()
        except Exception:  # noqa: BLE001
            pass
        self.session = self._new_session()

    def _request(
        self,
        method: str,
        path_or_url: str,
        *,
        require_user_token: bool = True,
        params: dict[str, Any] | None = None,
        json_body: dict[str, Any] | None = None,
        max_retries: int = 4,
    ) -> requests.Response:
        url = (
            path_or_url
            if path_or_url.startswith("http")
            else f"{AMP_API_BASE}{path_or_url}"
        )
        refreshed_dev_token = False

        for attempt in range(max_retries + 1):
            self._throttle()
            headers = self._build_headers(require_user_token=require_user_token)
            if attempt > 0:
                # 重试时关闭复用连接，规避 Apple CDN / 代理中途断开 TLS 导致的 SSLEOFError
                headers["Connection"] = "close"
            if json_body is not None:
                headers["Content-Type"] = "application/json"

            try:
                resp = self.session.request(
                    method=method,
                    url=url,
                    headers=headers,
                    params=params,
                    json=json_body,
                    timeout=self.timeout,
                )
            except (
                requests.exceptions.SSLError,
                requests.exceptions.ConnectionError,
                requests.exceptions.Timeout,
            ) as exc:
                self._reset_session()
                if attempt < max_retries:
                    wait_sec = min(8, 1.0 * (attempt + 1))
                    logger.warning(
                        "Apple Music 网络/SSL 波动，已重建连接并在 %.1fs 后重试 (%d/%d): %s",
                        wait_sec,
                        attempt + 1,
                        max_retries,
                        exc,
                    )
                    time.sleep(wait_sec)
                    continue
                raise AppleMusicError(
                    f"Apple Music 网络/SSL 连接失败（已重试 {max_retries} 次）: {exc}"
                ) from exc

            # Developer Token 过期时自动刷新一次重试
            if (
                resp.status_code == 401
                and not self.explicit_dev_token
                and not refreshed_dev_token
            ):
                logger.info("收到 401，尝试重新抓取 Developer Token 后重试...")
                self.fetch_developer_token(force_refresh=True)
                refreshed_dev_token = True
                continue

            if resp.status_code in (429, 500, 502, 503, 504) and attempt < max_retries:
                # 429 限流采用更温和的退避（5s -> 10s -> 20s -> 30s），避免持续轰炸被断流
                wait_sec = (
                    min(30, 5 * (2**attempt))
                    if resp.status_code == 429
                    else min(16, 2**attempt)
                )
                retry_after = resp.headers.get("Retry-After")
                if retry_after and retry_after.isdigit():
                    wait_sec = max(wait_sec, int(retry_after))
                logger.warning(
                    "Apple Music API %s %s 返回 %d，%ds 后重试 (%d/%d)",
                    method,
                    url,
                    resp.status_code,
                    wait_sec,
                    attempt + 1,
                    max_retries,
                )
                if resp.status_code == 429:
                    self._reset_session()
                time.sleep(wait_sec)
                continue

            return resp

        raise AppleMusicError(f"Apple Music API 请求重试次数耗尽: {method} {url}")

    def _raise_for_status(self, resp: requests.Response, action: str) -> None:
        if 200 <= resp.status_code < 300:
            return
        snippet = resp.text[:400].replace("\n", " ")
        if resp.status_code in (401, 403):
            raise AppleMusicAuthError(
                f"{action} 失败 ({resp.status_code})：media-user-token 可能已失效或无权限。响应: {snippet}"
            )
        raise AppleMusicError(f"{action} 失败 ({resp.status_code})。响应: {snippet}")

    def check_user_token(self) -> int:
        """校验 media-user-token，返回当前资料库歌单数量。"""
        playlists = self.list_library_playlists()
        return len(playlists)

    def search_songs(self, term: str, limit: int = 10) -> list[AppleTrack]:
        resp = self._request(
            "GET",
            f"/v1/catalog/{self.storefront}/search",
            require_user_token=False,
            params={
                "term": term,
                "types": "songs",
                "limit": limit,
            },
        )
        self._raise_for_status(resp, f"搜索歌曲「{term}」")
        data = resp.json()
        raw_songs = (((data.get("results") or {}).get("songs")) or {}).get("data") or []
        tracks: list[AppleTrack] = []
        for item in raw_songs:
            song_id = str(item.get("id") or "").strip()
            attrs = item.get("attributes") or {}
            name = str(attrs.get("name") or "").strip()
            if not song_id or not name:
                continue
            tracks.append(
                AppleTrack(
                    song_id=song_id,
                    name=name,
                    artist=str(attrs.get("artistName") or "").strip(),
                    album=str(attrs.get("albumName") or "").strip(),
                    duration_ms=int(attrs.get("durationInMillis") or 0),
                    url=str(attrs.get("url") or "").strip(),
                )
            )
        return tracks

    def list_library_playlists(self) -> list[dict[str, Any]]:
        playlists: list[dict[str, Any]] = []
        next_url: str | None = "/v1/me/library/playlists?limit=100"
        while next_url:
            resp = self._request("GET", next_url, require_user_token=True)
            self._raise_for_status(resp, "获取资料库歌单列表")
            payload = resp.json()
            playlists.extend(payload.get("data") or [])
            raw_next = payload.get("next")
            next_url = str(raw_next) if raw_next else None
        return playlists

    def find_playlists_by_name(self, name: str) -> list[dict[str, Any]]:
        target = name.strip()
        return [
            pl
            for pl in self.list_library_playlists()
            if str((pl.get("attributes") or {}).get("name") or "").strip() == target
        ]

    def delete_playlist(self, playlist_id: str) -> bool:
        """删除资料库歌单。返回 True 表示已删除，False 表示歌单原本不存在。"""
        resp = self._request(
            "DELETE",
            f"/v1/me/library/playlists/{playlist_id}",
            require_user_token=True,
        )
        if resp.status_code == 404:
            logger.info("旧歌单 %s 已不存在，跳过删除。", playlist_id)
            return False
        self._raise_for_status(resp, f"删除歌单 {playlist_id}")
        logger.info("已删除旧歌单: %s (HTTP %d)", playlist_id, resp.status_code)
        return True

    def add_tracks_to_playlist(self, playlist_id: str, song_ids: list[str]) -> None:
        chunk_size = 50
        for idx in range(0, len(song_ids), chunk_size):
            batch = song_ids[idx : idx + chunk_size]
            body = {"data": [{"id": sid, "type": "songs"} for sid in batch]}
            resp = self._request(
                "POST",
                f"/v1/me/library/playlists/{playlist_id}/tracks",
                require_user_token=True,
                json_body=body,
            )
            self._raise_for_status(resp, f"向歌单 {playlist_id} 添加曲目")

    def create_playlist_with_tracks(
        self,
        name: str,
        song_ids: list[str],
        description: str = "",
    ) -> str:
        """创建新歌单并写入歌曲（保持顺序），返回新歌单 ID。"""
        if not song_ids:
            raise AppleMusicError("歌曲列表为空，拒绝创建空歌单。")

        first_batch = song_ids[:50]
        rest = song_ids[50:]

        attributes: dict[str, Any] = {"name": name}
        if description:
            attributes["description"] = description

        body: dict[str, Any] = {
            "attributes": attributes,
            "relationships": {
                "tracks": {
                    "data": [{"id": sid, "type": "songs"} for sid in first_batch]
                }
            },
        }
        resp = self._request(
            "POST",
            "/v1/me/library/playlists",
            require_user_token=True,
            json_body=body,
        )
        self._raise_for_status(resp, f"创建歌单「{name}」")
        data = resp.json().get("data") or []
        if not data or not data[0].get("id"):
            raise AppleMusicError(f"创建歌单成功但未返回 ID: {resp.text[:300]}")
        playlist_id = str(data[0]["id"])

        if rest:
            self.add_tracks_to_playlist(playlist_id, rest)

        logger.info("已创建歌单「%s」(id=%s, 共 %d 首)", name, playlist_id, len(song_ids))
        return playlist_id
