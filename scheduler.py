"""共享定时调度判定逻辑与跨平台自启/systemd 辅助工具。"""

from __future__ import annotations

import os
import re
import sys
from dataclasses import dataclass
from datetime import datetime, timedelta
from pathlib import Path
from typing import Any

TIME_RE = re.compile(r"^([01]\d|2[0-3]):([0-5]\d)$")
RETRY_COOLDOWN_MINUTES = 5
MAX_DAILY_RETRIES = 3


@dataclass(frozen=True)
class ScheduleDecision:
    should_run: bool
    reason: str
    next_run_text: str


def parse_hhmm(time_str: str) -> tuple[int, int] | None:
    match = TIME_RE.match(time_str.strip())
    if not match:
        return None
    return int(match.group(1)), int(match.group(2))


def compute_next_run(
    enabled: bool,
    time_str: str,
    state: dict[str, Any],
    now: datetime | None = None,
) -> datetime | None:
    if not enabled:
        return None
    parsed = parse_hhmm(time_str)
    if parsed is None:
        return None
    now = now or datetime.now()
    hh, mm = parsed
    target = now.replace(hour=hh, minute=mm, second=0, microsecond=0)
    today = now.strftime("%Y-%m-%d")
    already_done_today = state.get("date") == today and bool(state.get("updated_at"))
    if already_done_today or target <= now:
        return target + timedelta(days=1)
    return target


def evaluate_auto_sync(
    *,
    enabled: bool,
    time_str: str,
    state: dict[str, Any],
    last_attempt_at: datetime | None = None,
    attempts_today: int = 0,
    attempt_date: str = "",
    now: datetime | None = None,
    catch_up: bool = True,
) -> ScheduleDecision:
    """判断当前时刻是否应触发当日自动同步（支持开机补跑与失败退避重试）。"""
    now = now or datetime.now()
    if not enabled:
        return ScheduleDecision(False, "未开启", "关闭窗口可最小化到托盘")

    parsed = parse_hhmm(time_str)
    if parsed is None:
        return ScheduleDecision(False, "时间格式错误", "请设置 HH:MM")

    hh, mm = parsed
    today = now.strftime("%Y-%m-%d")
    target = now.replace(hour=hh, minute=mm, second=0, microsecond=0)
    tomorrow_target = target + timedelta(days=1)

    already_done_today = state.get("date") == today and bool(state.get("updated_at"))
    if already_done_today:
        return ScheduleDecision(
            False,
            "今日已完成",
            f"下次：{tomorrow_target.strftime('%Y-%m-%d %H:%M')}",
        )

    if now < target:
        return ScheduleDecision(
            False,
            "等待到点",
            f"今日：{target.strftime('%H:%M')}",
        )

    if not catch_up and now >= target + timedelta(minutes=30):
        return ScheduleDecision(
            False,
            "已过今日窗口",
            f"下次：{tomorrow_target.strftime('%Y-%m-%d %H:%M')}",
        )

    eff_attempts = attempts_today if attempt_date == today else 0
    if eff_attempts >= MAX_DAILY_RETRIES:
        return ScheduleDecision(
            False,
            f"今日重试已达上限({MAX_DAILY_RETRIES}次)",
            f"下次：{tomorrow_target.strftime('%Y-%m-%d %H:%M')}",
        )

    if last_attempt_at is not None and attempt_date == today:
        elapsed = now - last_attempt_at
        cooldown = timedelta(minutes=RETRY_COOLDOWN_MINUTES)
        if elapsed < cooldown:
            retry_at = last_attempt_at + cooldown
            return ScheduleDecision(
                False,
                "等待重试",
                f"将于 {retry_at.strftime('%H:%M')} 重试",
            )

    reason = "到点触发" if now < target + timedelta(minutes=30) else "错过时间，自动补跑"
    return ScheduleDecision(True, reason, "即将执行")


def format_systemd_unit(project_dir: Path, python_bin: Path, time_str: str) -> tuple[str, str]:
    """根据实际部署目录生成 systemd service 与 timer 文件内容（始终使用 POSIX 路径）。"""
    parsed = parse_hhmm(time_str)
    if parsed is None:
        raise ValueError(f"时间格式无效: {time_str}，应为 HH:MM")
    hh, mm = parsed
    on_calendar = f"*-*-* {hh:02d}:{mm:02d}:00"
    proj_posix = project_dir.as_posix()
    py_posix = python_bin.as_posix()
    sync_posix = f"{proj_posix.rstrip('/')}/sync.py"

    service = f"""[Unit]
Description=Sync NetEase Cloud Music Daily Recommend to Apple Music
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
WorkingDirectory={proj_posix}
ExecStart={py_posix} {sync_posix}
StandardOutput=journal
StandardError=journal
TimeoutStartSec=300
"""

    timer = f"""[Unit]
Description=Run NetEase -> Apple Music Daily Sync at {hh:02d}:{mm:02d} every day

[Timer]
OnCalendar={on_calendar}
RandomizedDelaySec=120
Persistent=true
Unit=netease2apple.service

[Install]
WantedBy=timers.target
"""
    return service, timer


def get_linux_autostart_path() -> Path:
    xdg = os.environ.get("XDG_CONFIG_HOME")
    base = Path(xdg) if xdg else Path.home() / ".config"
    return base / "autostart" / "163music2Apple.desktop"


def install_desktop_autostart(enabled: bool, project_dir: Path) -> tuple[bool, str]:
    """在当前操作系统设置/取消桌面端开机自启（当前完整支持 Linux XDG 与 macOS LaunchAgent）。"""
    if getattr(sys, "frozen", False):
        exec_cmd = f'"{Path(sys.executable).resolve()}" --minimized'
    else:
        exec_cmd = f'"{Path(sys.executable).resolve()}" "{project_dir / "desktop_app.py"}" --minimized'

    if sys.platform.startswith("linux"):
        desktop_file = get_linux_autostart_path()
        if not enabled:
            if desktop_file.exists():
                desktop_file.unlink()
            return True, "已取消开机自启"
        desktop_file.parent.mkdir(parents=True, exist_ok=True)
        content = (
            "[Desktop Entry]\n"
            "Type=Application\n"
            "Name=163music2Apple\n"
            "Comment=网易云每日推荐自动同步到 Apple Music\n"
            f"Exec={exec_cmd}\n"
            "Terminal=false\n"
            "X-GNOME-Autostart-enabled=true\n"
        )
        desktop_file.write_text(content, encoding="utf-8")
        return True, f"已开启开机自启：{desktop_file}"

    if sys.platform == "darwin":
        plist_path = Path.home() / "Library" / "LaunchAgents" / "com.163music2apple.desktop.plist"
        if not enabled:
            if plist_path.exists():
                plist_path.unlink()
            return True, "已取消开机自启"
        plist_path.parent.mkdir(parents=True, exist_ok=True)
        if getattr(sys, "frozen", False):
            args_xml = f"    <string>{Path(sys.executable).resolve()}</string>\n    <string>--minimized</string>\n"
        else:
            args_xml = (
                f"    <string>{Path(sys.executable).resolve()}</string>\n"
                f"    <string>{project_dir / 'desktop_app.py'}</string>\n"
                "    <string>--minimized</string>\n"
            )
        plist_path.write_text(
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n'
            '<plist version="1.0"><dict>\n'
            '  <key>Label</key><string>com.163music2apple.desktop</string>\n'
            f'  <key>ProgramArguments</key><array>\n{args_xml}  </array>\n'
            '  <key>RunAtLoad</key><true/>\n'
            '</dict></plist>\n',
            encoding="utf-8",
        )
        return True, f"已开启开机自启：{plist_path}"

    if os.name == "nt":
        try:
            import winreg  # type: ignore[import-not-found]
        except ImportError:
            return False, "当前环境不支持注册表自启"
        key_path = r"Software\Microsoft\Windows\CurrentVersion\Run"
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key_path, 0, winreg.KEY_SET_VALUE) as key:
            if not enabled:
                try:
                    winreg.DeleteValue(key, "163music2Apple")
                except FileNotFoundError:
                    pass
                return True, "已取消开机自启"
            winreg.SetValueEx(key, "163music2Apple", 0, winreg.REG_SZ, exec_cmd)
            return True, "已开启 Windows 开机自启"

    return False, f"暂不支持自动配置此系统（{sys.platform}）的开机自启"


def is_desktop_autostart_enabled() -> bool:
    if sys.platform.startswith("linux"):
        return get_linux_autostart_path().exists()
    if sys.platform == "darwin":
        return (Path.home() / "Library" / "LaunchAgents" / "com.163music2apple.desktop.plist").exists()
    if os.name == "nt":
        try:
            import winreg  # type: ignore[import-not-found]

            key_path = r"Software\Microsoft\Windows\CurrentVersion\Run"
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key_path, 0, winreg.KEY_READ) as key:
                winreg.QueryValueEx(key, "163music2Apple")
                return True
        except Exception:  # noqa: BLE001
            return False
    return False
