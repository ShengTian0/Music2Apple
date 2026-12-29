"""本地 Web 配置与同步控制台（纯标准库实现，兼容 Win / Linux / macOS）。"""

from __future__ import annotations

import argparse
import collections
import json
import logging
import sys
import threading
import time
import webbrowser
from datetime import datetime
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any
from urllib.parse import urlparse

from config import Config, RESOURCE_ROOT, load_config, save_env_updates
from scheduler import TIME_RE, compute_next_run, evaluate_auto_sync
from sync import load_state, run_check_report, run_sync_report, setup_logging

logger = logging.getLogger("netease2apple.web")

MAX_LOG_LINES = 300


def mask_secret(value: str) -> str:
    cleaned = value.strip()
    if not cleaned:
        return ""
    if len(cleaned) <= 12:
        return "*" * len(cleaned)
    return f"{cleaned[:6]}...{cleaned[-4:]}（共 {len(cleaned)} 字符）"


class LogBufferHandler(logging.Handler):
    def __init__(self, target: collections.deque[dict[str, str]]) -> None:
        super().__init__()
        self._target = target
        self._lock = threading.Lock()
        self.setFormatter(logging.Formatter("%(asctime)s [%(levelname)s] %(message)s", "%H:%M:%S"))

    def emit(self, record: logging.LogRecord) -> None:
        try:
            msg = self.format(record)
            with self._lock:
                self._target.append({"level": record.levelname, "text": msg})
        except Exception:  # noqa: BLE001
            pass


class AppController:
    """管理配置、后台任务、日志缓冲与内置每日定时调度。"""

    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.logs: collections.deque[dict[str, str]] = collections.deque(maxlen=MAX_LOG_LINES)
        self.running = False
        self.current_action = ""
        self.last_error = ""
        self.last_check: dict[str, Any] | None = None
        self.last_sync_report: dict[str, Any] | None = None
        self._attempt_date = ""
        self._attempts_today = 0
        self._last_attempt_at: datetime | None = None
        self._stop_event = threading.Event()
        self._scheduler_thread: threading.Thread | None = None

        handler = LogBufferHandler(self.logs)
        logging.getLogger().addHandler(handler)

    def get_config(self) -> Config:
        return load_config(override=True)

    def get_public_config(self) -> dict[str, Any]:
        cfg = self.get_config()
        return {
            "has_ncm_cookie": bool(cfg.ncm_cookie),
            "ncm_cookie_mask": mask_secret(cfg.ncm_cookie),
            "has_apple_token": bool(cfg.apple_media_user_token),
            "apple_token_mask": mask_secret(cfg.apple_media_user_token),
            "apple_storefront": cfg.apple_storefront,
            "apple_playlist_name": cfg.apple_playlist_name,
            "apple_playlist_description": cfg.apple_playlist_description,
            "request_delay": cfg.request_delay,
            "min_match_score": cfg.min_match_score,
            "auto_sync_enabled": cfg.auto_sync_enabled,
            "auto_sync_time": cfg.auto_sync_time,
            "has_web_access_token": bool(cfg.web_access_token),
            "next_auto_run": self._compute_next_run(cfg),
        }

    def update_config(self, payload: dict[str, Any]) -> dict[str, Any]:
        updates: dict[str, str] = {}

        if "ncm_cookie" in payload:
            val = str(payload.get("ncm_cookie") or "").strip()
            if val:
                updates["NCM_COOKIE"] = val
        if payload.get("clear_ncm_cookie"):
            updates["NCM_COOKIE"] = ""

        if "apple_media_user_token" in payload:
            val = str(payload.get("apple_media_user_token") or "").strip()
            if val:
                updates["APPLE_MEDIA_USER_TOKEN"] = val
        if payload.get("clear_apple_token"):
            updates["APPLE_MEDIA_USER_TOKEN"] = ""

        if "apple_storefront" in payload:
            sf = str(payload["apple_storefront"] or "cn").strip().lower()
            if sf:
                updates["APPLE_STOREFRONT"] = sf

        if "apple_playlist_name" in payload:
            name = str(payload["apple_playlist_name"] or "").strip()
            if not name:
                raise ValueError("歌单名称不能为空。")
            updates["APPLE_PLAYLIST_NAME"] = name

        if "apple_playlist_description" in payload:
            updates["APPLE_PLAYLIST_DESCRIPTION"] = str(payload["apple_playlist_description"] or "").strip()

        if "min_match_score" in payload:
            score = float(payload["min_match_score"])
            if not 0 <= score <= 100:
                raise ValueError("最低匹配分必须在 0~100 之间。")
            updates["MIN_MATCH_SCORE"] = f"{score:g}"

        if "request_delay" in payload:
            delay = float(payload["request_delay"])
            if delay < 0 or delay > 10:
                raise ValueError("请求间隔必须在 0~10 秒之间。")
            updates["REQUEST_DELAY"] = f"{delay:g}"

        if "auto_sync_enabled" in payload:
            updates["AUTO_SYNC_ENABLED"] = "true" if bool(payload["auto_sync_enabled"]) else "false"

        if "auto_sync_time" in payload:
            t_str = str(payload["auto_sync_time"] or "").strip()
            if not TIME_RE.match(t_str):
                raise ValueError("定时同步时间格式应为 HH:MM（例如 06:10）。")
            updates["AUTO_SYNC_TIME"] = t_str

        if "web_access_token" in payload:
            val = str(payload.get("web_access_token") or "").strip()
            if val:
                updates["WEB_ACCESS_TOKEN"] = val
        if payload.get("clear_web_access_token"):
            updates["WEB_ACCESS_TOKEN"] = ""

        if updates:
            save_env_updates(updates)
            if "AUTO_SYNC_ENABLED" in updates or "AUTO_SYNC_TIME" in updates:
                self._attempts_today = 0
                self._last_attempt_at = None
            logger.info("配置已保存到 .env（更新项：%s）", ", ".join(sorted(updates.keys())))
        return self.get_public_config()

    def _compute_next_run(self, cfg: Config) -> str:
        state = load_state(cfg.state_file)
        nxt = compute_next_run(cfg.auto_sync_enabled, cfg.auto_sync_time, state)
        return nxt.strftime("%Y-%m-%d %H:%M") if nxt else ""

    def get_status(self) -> dict[str, Any]:
        cfg = self.get_config()
        state = load_state(cfg.state_file)
        with self.lock:
            return {
                "running": self.running,
                "current_action": self.current_action,
                "last_error": self.last_error,
                "last_check": self.last_check,
                "last_sync_report": self.last_sync_report,
                "state": state,
                "next_auto_run": self._compute_next_run(cfg),
                "logs": list(self.logs),
                "platform": sys.platform,
            }

    def start_task(self, action: str, *, dry_run: bool = False, force: bool = False) -> bool:
        with self.lock:
            if self.running:
                return False
            self.running = True
            self.current_action = action
            self.last_error = ""

        def _worker() -> None:
            cfg = self.get_config()
            try:
                if action == "check":
                    res = run_check_report(cfg)
                    with self.lock:
                        self.last_check = res
                else:
                    res = run_sync_report(cfg, dry_run=dry_run, force=force)
                    with self.lock:
                        self.last_sync_report = res
            except Exception as exc:  # noqa: BLE001
                logger.error("任务 %s 失败: %s", action, exc)
                with self.lock:
                    self.last_error = str(exc)
            finally:
                with self.lock:
                    self.running = False
                    self.current_action = ""

        thread = threading.Thread(target=_worker, name=f"task-{action}", daemon=True)
        thread.start()
        return True

    def start_scheduler(self) -> None:
        if self._scheduler_thread is not None:
            return

        def _loop() -> None:
            logger.info("内置定时调度线程已启动（支持开机补跑与失败退避重试）。")
            # 启动后稍作等待再检查一次是否需要补跑
            first_wait = 8
            while not self._stop_event.wait(first_wait):
                first_wait = 25
                try:
                    cfg = self.get_config()
                    state = load_state(cfg.state_file)
                    now = datetime.now()
                    today = now.strftime("%Y-%m-%d")
                    decision = evaluate_auto_sync(
                        enabled=cfg.auto_sync_enabled,
                        time_str=cfg.auto_sync_time,
                        state=state,
                        last_attempt_at=self._last_attempt_at,
                        attempts_today=self._attempts_today,
                        attempt_date=self._attempt_date,
                        now=now,
                        catch_up=True,
                    )
                    if not decision.should_run:
                        continue
                    if self.start_task("auto_sync", dry_run=False, force=False):
                        if self._attempt_date != today:
                            self._attempt_date = today
                            self._attempts_today = 0
                        self._attempts_today += 1
                        self._last_attempt_at = now
                        logger.info(
                            "已触发今日自动同步（%s，第 %d 次尝试）。",
                            decision.reason,
                            self._attempts_today,
                        )
                except Exception as exc:  # noqa: BLE001
                    logger.warning("定时调度检查异常: %s", exc)

        self._scheduler_thread = threading.Thread(target=_loop, name="scheduler", daemon=True)
        self._scheduler_thread.start()

    def stop(self) -> None:
        self._stop_event.set()


def make_handler(controller: AppController):
    index_path = RESOURCE_ROOT / "web" / "index.html"

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
            logger.debug("%s - %s", self.address_string(), format % args)

        def _is_authorized(self) -> bool:
            token = controller.get_config().web_access_token
            if not token:
                return True
            header_tok = self.headers.get("X-Access-Token", "").strip()
            auth_header = self.headers.get("Authorization", "").strip()
            if auth_header.startswith("Bearer "):
                header_tok = header_tok or auth_header[7:].strip()
            return header_tok == token

        def _send_json(self, code: int, data: dict[str, Any]) -> None:
            raw = json.dumps(data, ensure_ascii=False).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(raw)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(raw)

        def _read_json(self) -> dict[str, Any]:
            length = int(self.headers.get("Content-Length") or 0)
            if length <= 0:
                return {}
            body = self.rfile.read(length).decode("utf-8")
            data = json.loads(body)
            return data if isinstance(data, dict) else {}

        def do_GET(self) -> None:  # noqa: N802
            path = urlparse(self.path).path
            if path in ("/", "/index.html"):
                if not index_path.exists():
                    self._send_json(HTTPStatus.NOT_FOUND, {"error": "前端页面文件缺失"})
                    return
                raw = index_path.read_bytes()
                self.send_response(HTTPStatus.OK)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(raw)
                return

            if path == "/api/auth-status":
                self._send_json(
                    HTTPStatus.OK,
                    {"required": bool(controller.get_config().web_access_token)},
                )
                return

            if not self._is_authorized():
                self._send_json(HTTPStatus.UNAUTHORIZED, {"error": "访问口令不正确"})
                return

            if path == "/api/config":
                self._send_json(HTTPStatus.OK, controller.get_public_config())
                return
            if path == "/api/status":
                self._send_json(HTTPStatus.OK, controller.get_status())
                return
            self._send_json(HTTPStatus.NOT_FOUND, {"error": "接口不存在"})

        def do_POST(self) -> None:  # noqa: N802
            path = urlparse(self.path).path
            if not self._is_authorized():
                self._send_json(HTTPStatus.UNAUTHORIZED, {"error": "访问口令不正确"})
                return

            try:
                payload = self._read_json()
            except Exception:  # noqa: BLE001
                self._send_json(HTTPStatus.BAD_REQUEST, {"error": "请求 JSON 格式错误"})
                return

            if path == "/api/config":
                try:
                    updated = controller.update_config(payload)
                    self._send_json(HTTPStatus.OK, {"ok": True, "config": updated})
                except ValueError as exc:
                    self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})
                return

            if path == "/api/check":
                started = controller.start_task("check")
                if not started:
                    self._send_json(HTTPStatus.CONFLICT, {"error": "已有任务正在运行"})
                    return
                self._send_json(HTTPStatus.OK, {"ok": True, "started": "check"})
                return

            if path == "/api/sync":
                dry_run = bool(payload.get("dry_run", False))
                force = bool(payload.get("force", False))
                action = "dry_run" if dry_run else "sync"
                started = controller.start_task(action, dry_run=dry_run, force=force)
                if not started:
                    self._send_json(HTTPStatus.CONFLICT, {"error": "已有任务正在运行"})
                    return
                self._send_json(HTTPStatus.OK, {"ok": True, "started": action})
                return

            if path == "/api/logs/clear":
                controller.logs.clear()
                self._send_json(HTTPStatus.OK, {"ok": True})
                return

            self._send_json(HTTPStatus.NOT_FOUND, {"error": "接口不存在"})

    return Handler


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="163music2Apple 本地 Web 控制台（支持 Windows / Linux / macOS）"
    )
    parser.add_argument("--host", default="127.0.0.1", help="监听地址（默认 127.0.0.1；服务器可填 0.0.0.0）")
    parser.add_argument("--port", type=int, default=8787, help="监听端口（默认 8787）")
    parser.add_argument("--no-browser", action="store_true", help="启动时不自动打开浏览器")
    parser.add_argument("-v", "--verbose", action="store_true", help="输出调试日志")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    setup_logging(verbose=args.verbose)
    controller = AppController()
    controller.start_scheduler()

    server = ThreadingHTTPServer((args.host, args.port), make_handler(controller))
    display_host = "127.0.0.1" if args.host == "0.0.0.0" else args.host
    url = f"http://{display_host}:{args.port}"
    logger.info("163music2Apple 控制台已启动: %s", url)
    if args.host == "0.0.0.0":
        logger.warning("当前监听 0.0.0.0，建议在设置中配置「访问口令」或使用 SSH 端口转发访问。")

    if not args.no_browser and args.host in ("127.0.0.1", "localhost"):
        threading.Timer(0.6, lambda: webbrowser.open(url)).start()

    try:
        server.serve_forever()
    except KeyboardInterrupt:
        logger.info("正在关闭服务...")
    finally:
        controller.stop()
        server.server_close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
