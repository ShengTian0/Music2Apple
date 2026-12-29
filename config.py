"""项目配置加载与持久化模块（兼容普通源码运行与 PyInstaller 打包）。"""

from __future__ import annotations

import os
import sys
from dataclasses import dataclass
from pathlib import Path


def get_app_dir() -> Path:
    """返回可写数据目录（存放 .env、state.json、缓存文件）。"""
    if getattr(sys, "frozen", False):
        return Path(sys.executable).resolve().parent
    return Path(__file__).resolve().parent


def get_resource_dir() -> Path:
    """返回只读资源目录（打包后指向 sys._MEIPASS）。"""
    meipass = getattr(sys, "_MEIPASS", None)
    if meipass:
        return Path(meipass)
    return Path(__file__).resolve().parent


PROJECT_ROOT = get_app_dir()
RESOURCE_ROOT = get_resource_dir()


@dataclass(frozen=True)
class Config:
    ncm_cookie: str
    apple_media_user_token: str
    apple_storefront: str
    apple_playlist_name: str
    apple_playlist_description: str
    apple_developer_token: str
    request_delay: float
    min_match_score: float
    match_cache_file: Path
    state_file: Path
    dev_token_cache_file: Path
    auto_sync_enabled: bool = False
    auto_sync_time: str = "06:10"
    web_access_token: str = ""


def _load_env_file(path: Path, override: bool = False) -> None:
    try:
        from dotenv import load_dotenv

        load_dotenv(path, override=override)
        return
    except ImportError:
        pass

    if not path.exists():
        return
    for raw_line in path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        key = key.strip()
        if key.startswith("export "):
            key = key[7:].strip()
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
            value = value[1:-1]
        if key:
            if override:
                os.environ[key] = value
            else:
                os.environ.setdefault(key, value)


def _resolve_path(raw: str, default_name: str) -> Path:
    path = Path(raw.strip() or default_name)
    if not path.is_absolute():
        return PROJECT_ROOT / path
    return path


def _parse_bool(raw: str, default: bool = False) -> bool:
    val = raw.strip().lower()
    if not val:
        return default
    return val in ("1", "true", "yes", "on")


def _format_env_value(value: str) -> str:
    # 去除换行，防止注入额外键
    cleaned = value.replace("\r", "").replace("\n", "").strip()
    return cleaned


def save_env_updates(updates: dict[str, str], env_path: Path | None = None) -> Path:
    """安全更新 .env 文件中的指定键值，保留注释和其他未修改项。"""
    target = env_path or (PROJECT_ROOT / ".env")
    existing_lines: list[str] = []
    if target.exists():
        existing_lines = target.read_text(encoding="utf-8").splitlines()

    remaining = {k: _format_env_value(v) for k, v in updates.items()}
    new_lines: list[str] = []

    for line in existing_lines:
        stripped = line.strip()
        if stripped and not stripped.startswith("#") and "=" in line:
            key = line.split("=", 1)[0].strip()
            if key in remaining:
                new_lines.append(f"{key}={remaining.pop(key)}")
                continue
        new_lines.append(line)

    if remaining:
        if new_lines and new_lines[-1].strip():
            new_lines.append("")
        for key, value in remaining.items():
            new_lines.append(f"{key}={value}")

    content = "\n".join(new_lines) + "\n"
    target.write_text(content, encoding="utf-8")
    if os.name == "posix":
        try:
            os.chmod(target, 0o600)
        except OSError:
            pass

    for key, value in updates.items():
        os.environ[key] = _format_env_value(value)
    return target


def load_config(env_path: Path | None = None, override: bool = False) -> Config:
    _load_env_file(env_path or PROJECT_ROOT / ".env", override=override)
    return Config(
        ncm_cookie=os.getenv("NCM_COOKIE", "").strip(),
        apple_media_user_token=os.getenv("APPLE_MEDIA_USER_TOKEN", "").strip(),
        apple_storefront=os.getenv("APPLE_STOREFRONT", "cn").strip().lower() or "cn",
        apple_playlist_name=os.getenv("APPLE_PLAYLIST_NAME", "网易云每日推荐").strip()
        or "网易云每日推荐",
        apple_playlist_description=os.getenv(
            "APPLE_PLAYLIST_DESCRIPTION",
            "由网易云音乐每日推荐自动同步（更新时间：{date}）",
        ).strip(),
        apple_developer_token=os.getenv("APPLE_DEVELOPER_TOKEN", "").strip(),
        request_delay=float(os.getenv("REQUEST_DELAY", "0.8")),
        min_match_score=float(os.getenv("MIN_MATCH_SCORE", "55")),
        match_cache_file=_resolve_path(
            os.getenv("MATCH_CACHE_FILE", "match_cache.json"), "match_cache.json"
        ),
        state_file=_resolve_path(os.getenv("STATE_FILE", "state.json"), "state.json"),
        dev_token_cache_file=_resolve_path(
            os.getenv("DEV_TOKEN_CACHE_FILE", "dev_token_cache.json"),
            "dev_token_cache.json",
        ),
        auto_sync_enabled=_parse_bool(os.getenv("AUTO_SYNC_ENABLED", "false")),
        auto_sync_time=os.getenv("AUTO_SYNC_TIME", "06:10").strip() or "06:10",
        web_access_token=os.getenv("WEB_ACCESS_TOKEN", "").strip(),
    )
