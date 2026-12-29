"""163music2Apple 原生桌面端（PySide6 / Qt 6，无 Web 服务、无监听端口）。

兼容 Windows / Linux (Ubuntu 桌面) / macOS，支持系统托盘与内置每日定时同步。
"""

from __future__ import annotations

import logging
import sys
from datetime import datetime
from pathlib import Path
from typing import Any

from PySide6.QtCore import QObject, QPointF, QRectF, QThread, QTime, QTimer, Qt, QUrl, Signal
from PySide6.QtGui import QAction, QColor, QDesktopServices, QFont, QIcon, QPainter, QPalette, QPen, QPixmap
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QComboBox,
    QDialog,
    QDoubleSpinBox,
    QFrame,
    QGridLayout,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QMainWindow,
    QMenu,
    QMessageBox,
    QPushButton,
    QSpinBox,
    QSystemTrayIcon,
    QTabWidget,
    QTableWidget,
    QTableWidgetItem,
    QTextEdit,
    QTimeEdit,
    QVBoxLayout,
    QWidget,
)

from config import Config, PROJECT_ROOT, load_config, save_env_updates
from netease import (
    PlaylistSummary,
    check_qr_login,
    create_qr_login_key,
    fetch_user_playlists,
    qr_login_url,
)
from scheduler import (
    evaluate_auto_sync,
    install_desktop_autostart,
    is_desktop_autostart_enabled,
)
from sync import (
    load_state,
    run_check_report,
    run_import_playlist_report,
    run_sync_report,
    setup_logging,
)

logger = logging.getLogger("netease2apple.desktop")

APP_NAME = "163music2Apple"
APP_VERSION = "1.0.0"
APP_AUTHOR = "ShengTian0"
APP_REPO_URL = "https://github.com/ShengTian0/163music2Apple"
APP_LICENSE = "GNU GPL-3.0"

STOREFRONTS = [
    ("中国区 (cn)", "cn"),
    ("美区 (us)", "us"),
    ("港区 (hk)", "hk"),
    ("台湾地区 (tw)", "tw"),
    ("日区 (jp)", "jp"),
    ("新加坡 (sg)", "sg"),
]

APP_QSS = """
QMainWindow, QWidget#root {
    background: #f6f7f9;
    color: #18181b;
    font-family: "PingFang SC", "Microsoft YaHei UI", "Noto Sans CJK SC", "Segoe UI", sans-serif;
    font-size: 13px;
}
QMenuBar {
    background: #ffffff;
    border-bottom: 1px solid #e5e7eb;
    padding: 2px 8px;
    color: #18181b;
}
QMenuBar::item {
    background: transparent;
    padding: 5px 10px;
    border-radius: 6px;
}
QMenuBar::item:selected {
    background: #fff1f2;
    color: #e11d48;
}
QMenu {
    background: #ffffff;
    border: 1px solid #e5e7eb;
    border-radius: 8px;
    padding: 6px;
    color: #18181b;
}
QMenu::item {
    padding: 6px 18px 6px 12px;
    border-radius: 6px;
}
QMenu::item:selected {
    background: #fff1f2;
    color: #be123c;
}
QMenu::separator {
    height: 1px;
    background: #e5e7eb;
    margin: 4px 8px;
}
QLabel {
    color: #18181b;
    background: transparent;
}
QFrame#card, QFrame#statCard {
    background: #ffffff;
    border: 1px solid #e5e7eb;
    border-radius: 12px;
}
QLabel#title {
    font-size: 19px;
    font-weight: 700;
    color: #18181b;
}
QLabel#subtitle {
    font-size: 12px;
    color: #64748b;
}
QLabel#cardTitle {
    font-size: 14px;
    font-weight: 700;
    color: #18181b;
}
QLabel#statLabel {
    font-size: 11px;
    color: #64748b;
}
QLabel#statValue {
    font-size: 15px;
    font-weight: 700;
    color: #18181b;
}
QLabel#statSub {
    font-size: 11px;
    color: #64748b;
}
QLabel#hint {
    font-size: 11px;
    color: #64748b;
}
QLabel#runPill {
    background: #ffffff;
    border: 1px solid #e5e7eb;
    border-radius: 14px;
    padding: 4px 12px;
    font-size: 12px;
    color: #475569;
    font-weight: 600;
}
QLineEdit {
    background: #fafafa;
    border: 1px solid #d1d5db;
    border-radius: 8px;
    padding: 6px 10px;
    min-height: 22px;
    color: #18181b;
}
QLineEdit:focus {
    background: #ffffff;
    border: 1px solid #e11d48;
}
QComboBox, QSpinBox, QDoubleSpinBox, QTimeEdit {
    min-height: 30px;
    color: #18181b;
}
QComboBox QAbstractItemView {
    background: #ffffff;
    color: #18181b;
    border: 1px solid #d1d5db;
    selection-background-color: #fff1f2;
    selection-color: #be123c;
    outline: none;
    padding: 4px;
}
QPushButton {
    background: #ffffff;
    border: 1px solid #d1d5db;
    border-radius: 8px;
    padding: 7px 14px;
    font-weight: 600;
    color: #18181b;
}
QPushButton:hover:enabled {
    background: #f8fafc;
    border-color: #9ca3af;
}
QPushButton:disabled {
    color: #94a3b8;
    background: #f1f5f9;
}
QPushButton#primary {
    background: #e11d48;
    border: 1px solid #e11d48;
    color: #ffffff;
}
QPushButton#primary:hover:enabled {
    background: #be123c;
    border-color: #be123c;
}
QPushButton#soft {
    background: #fff1f2;
    border: 1px solid #fecdd3;
    color: #e11d48;
}
QPushButton#soft:hover:enabled {
    background: #ffe4e6;
}
QPushButton#linkBtn {
    border: none;
    background: transparent;
    color: #64748b;
    padding: 2px 6px;
    font-size: 11px;
    font-weight: 500;
}
QPushButton#linkBtn:hover {
    color: #e11d48;
}
QTabWidget::pane {
    background: #ffffff;
    border: 1px solid #e5e7eb;
    border-radius: 10px;
    padding: 6px;
}
QTabBar::tab {
    background: transparent;
    padding: 7px 16px;
    color: #64748b;
    font-weight: 600;
}
QTabBar::tab:selected {
    color: #e11d48;
    border-bottom: 2px solid #e11d48;
}
QTableWidget {
    border: none;
    gridline-color: #f1f5f9;
    background: #ffffff;
    color: #18181b;
    selection-background-color: #fff1f2;
    selection-color: #18181b;
}
QHeaderView::section {
    background: #f8fafc;
    border: none;
    border-bottom: 1px solid #e5e7eb;
    padding: 6px 8px;
    font-weight: 600;
    color: #64748b;
}
QTextEdit#logBox {
    background: #0f172a;
    color: #e2e8f0;
    border: none;
    border-radius: 8px;
    padding: 8px;
    font-family: "JetBrains Mono", "Cascadia Mono", "Consolas", monospace;
    font-size: 12px;
}
"""


def build_light_palette() -> QPalette:
    """强制使用一致的浅色调色板，避免系统深色主题导致白字白底不可见。"""
    palette = QPalette()
    palette.setColor(QPalette.ColorRole.Window, QColor("#f6f7f9"))
    palette.setColor(QPalette.ColorRole.WindowText, QColor("#18181b"))
    palette.setColor(QPalette.ColorRole.Base, QColor("#ffffff"))
    palette.setColor(QPalette.ColorRole.AlternateBase, QColor("#f8fafc"))
    palette.setColor(QPalette.ColorRole.ToolTipBase, QColor("#18181b"))
    palette.setColor(QPalette.ColorRole.ToolTipText, QColor("#ffffff"))
    palette.setColor(QPalette.ColorRole.Text, QColor("#18181b"))
    palette.setColor(QPalette.ColorRole.PlaceholderText, QColor("#94a3b8"))
    palette.setColor(QPalette.ColorRole.Button, QColor("#ffffff"))
    palette.setColor(QPalette.ColorRole.ButtonText, QColor("#18181b"))
    palette.setColor(QPalette.ColorRole.BrightText, QColor("#e11d48"))
    palette.setColor(QPalette.ColorRole.Highlight, QColor("#e11d48"))
    palette.setColor(QPalette.ColorRole.HighlightedText, QColor("#ffffff"))
    palette.setColor(QPalette.ColorRole.Mid, QColor("#cbd5e1"))
    palette.setColor(QPalette.ColorRole.Dark, QColor("#64748b"))
    palette.setColor(QPalette.ColorRole.Light, QColor("#ffffff"))
    return palette


def create_app_icon() -> QIcon:
    """绘制圆角红底「163」图标（无需外部图片资源，三端打包更简洁）。"""
    size = 128
    pixmap = QPixmap(size, size)
    pixmap.fill(Qt.GlobalColor.transparent)
    painter = QPainter(pixmap)
    painter.setRenderHint(QPainter.RenderHint.Antialiasing)
    painter.setBrush(QColor("#e11d48"))
    painter.setPen(Qt.PenStyle.NoPen)
    painter.drawRoundedRect(6, 6, size - 12, size - 12, 28, 28)
    painter.setPen(QColor("#ffffff"))
    font = QFont("Sans Serif", 38, QFont.Weight.Bold)
    painter.setFont(font)
    painter.drawText(pixmap.rect(), Qt.AlignmentFlag.AlignCenter, "163")
    painter.end()
    return QIcon(pixmap)


def clear_cache_files(cfg: Config, target: str = "all") -> tuple[int, int]:
    """清理指定缓存文件，返回 (删除文件数, 释放字节数)。绝不会删除 .env 和 state.json。"""
    files: list[Path] = []
    if target in ("match", "all"):
        files.append(cfg.match_cache_file)
    if target in ("token", "all"):
        files.append(cfg.dev_token_cache_file)

    removed = 0
    freed = 0
    for path in files:
        if path.exists() and path.is_file():
            freed += path.stat().st_size
            path.unlink()
            removed += 1
    return removed, freed


def mask_secret(value: str) -> str:
    cleaned = value.strip()
    if not cleaned:
        return "未配置"
    if len(cleaned) <= 12:
        return f"已保存（共 {len(cleaned)} 字符）"
    return f"已保存：{cleaned[:6]}...{cleaned[-4:]}（共 {len(cleaned)} 字符）"


class LogSignalEmitter(QObject):
    logged = Signal(str, str)


class QtLogHandler(logging.Handler):
    def __init__(self, emitter: LogSignalEmitter) -> None:
        super().__init__()
        self._emitter = emitter
        self.setFormatter(logging.Formatter("%(asctime)s [%(levelname)s] %(message)s", "%H:%M:%S"))

    def emit(self, record: logging.LogRecord) -> None:
        try:
            self._emitter.logged.emit(record.levelname, self.format(record))
        except Exception:  # noqa: BLE001
            pass


class TaskWorker(QThread):
    finished_ok = Signal(str, object)
    failed = Signal(str, str)

    def __init__(
        self,
        action: str,
        config: Config,
        *,
        dry_run: bool = False,
        force: bool = False,
        playlist_ref: str = "",
        target_name: str = "",
        replace_existing: bool = False,
    ) -> None:
        super().__init__()
        self.action = action
        self.config = config
        self.dry_run = dry_run
        self.force = force
        self.playlist_ref = playlist_ref
        self.target_name = target_name
        self.replace_existing = replace_existing

    def run(self) -> None:
        try:
            if self.action == "check":
                res = run_check_report(self.config)
            elif self.action == "list_playlists":
                res = fetch_user_playlists(self.config.ncm_cookie)
            elif self.action in ("import_playlist", "import_dry_run"):
                res = run_import_playlist_report(
                    self.config,
                    self.playlist_ref,
                    target_name=self.target_name,
                    dry_run=self.dry_run,
                    replace_existing=self.replace_existing,
                )
            else:
                res = run_sync_report(self.config, dry_run=self.dry_run, force=self.force)
            self.finished_ok.emit(self.action, res)
        except Exception as exc:  # noqa: BLE001
            logger.error("任务 %s 失败: %s", self.action, exc)
            self.failed.emit(self.action, str(exc))


class StyledCheckBox(QCheckBox):
    """自绘高对比度圆角复选框（零外部图片依赖，三端与 HiDPI 清晰一致）。"""

    def __init__(self, text: str = "", parent: QWidget | None = None) -> None:
        super().__init__(text, parent)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self._box_size = 18
        self._gap = 8

    def sizeHint(self):  # noqa: N802
        hint = super().sizeHint()
        hint.setWidth(max(hint.width(), self._box_size + self._gap + self.fontMetrics().horizontalAdvance(self.text()) + 6))
        hint.setHeight(max(hint.height(), self._box_size + 6))
        return hint

    def paintEvent(self, event) -> None:  # noqa: N802
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)

        box_y = (self.height() - self._box_size) / 2
        box_rect = QRectF(1.0, box_y, self._box_size, self._box_size)

        checked = self.isChecked()
        hovered = self.underMouse() and self.isEnabled()

        if checked:
            fill = QColor("#be123c" if hovered else "#e11d48")
            border = fill
        else:
            fill = QColor("#fff1f2" if hovered else "#ffffff")
            border = QColor("#e11d48" if hovered else "#64748b")

        painter.setBrush(fill)
        painter.setPen(QPen(border, 1.8))
        painter.drawRoundedRect(box_rect, 4.5, 4.5)

        if checked:
            pen = QPen(QColor("#ffffff"), 2.3, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin)
            painter.setPen(pen)
            x, y, s = box_rect.x(), box_rect.y(), self._box_size
            painter.drawPolyline([
                QPointF(x + s * 0.24, y + s * 0.52),
                QPointF(x + s * 0.43, y + s * 0.72),
                QPointF(x + s * 0.77, y + s * 0.31),
            ])

        text_rect = QRectF(
            self._box_size + self._gap + 1.0,
            0.0,
            max(0.0, self.width() - self._box_size - self._gap - 1.0),
            self.height(),
        )
        painter.setPen(QColor("#18181b" if self.isEnabled() else "#94a3b8"))
        painter.setFont(self.font())
        painter.drawText(text_rect, Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignLeft, self.text())
        painter.end()


class QrCodeWidget(QWidget):
    """矢量渲染二维码（使用 qrcode 纯矩阵 + QPainter，无需 Pillow，HiDPI 清晰）。"""

    def __init__(self, size: int = 216, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._matrix: list[list[bool]] = []
        self.setFixedSize(size, size)

    def set_text(self, text: str) -> None:
        import qrcode

        qr = qrcode.QRCode(
            version=None,
            error_correction=qrcode.constants.ERROR_CORRECT_M,
            box_size=1,
            border=2,
        )
        qr.add_data(text)
        qr.make(fit=True)
        self._matrix = qr.get_matrix()
        self.update()

    def clear_qr(self) -> None:
        self._matrix = []
        self.update()

    def paintEvent(self, event) -> None:  # noqa: N802
        painter = QPainter(self)
        painter.fillRect(self.rect(), QColor("#ffffff"))
        painter.setPen(QPen(QColor("#e5e7eb"), 1))
        painter.drawRoundedRect(self.rect().adjusted(0, 0, -1, -1), 10, 10)
        if not self._matrix:
            painter.setPen(QColor("#64748b"))
            painter.drawText(self.rect(), Qt.AlignmentFlag.AlignCenter, "加载中...")
            painter.end()
            return

        count = len(self._matrix)
        margin = 10.0
        draw_size = min(self.width(), self.height()) - margin * 2
        cell = draw_size / count
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor("#18181b"))
        for r, row in enumerate(self._matrix):
            for c, val in enumerate(row):
                if val:
                    painter.drawRect(QRectF(margin + c * cell, margin + r * cell, cell + 0.35, cell + 0.35))
        painter.end()


_ACTIVE_THREADS: set[QThread] = set()


def _is_thread_running(thread: QThread | None) -> bool:
    """安全判断 QThread 是否仍在运行，避免 deleteLater() 后访问已销毁 C++ 对象报错。"""
    if thread is None:
        return False
    try:
        return bool(thread.isRunning())
    except RuntimeError:
        return False


def _track_thread(thread: QThread) -> None:
    """保持运行中的 QThread 引用，防止被 Python GC 提前销毁触发进程崩溃。"""
    if thread in _ACTIVE_THREADS:
        return
    _ACTIVE_THREADS.add(thread)

    def _cleanup() -> None:
        _ACTIVE_THREADS.discard(thread)
        thread.deleteLater()

    thread.finished.connect(_cleanup)


class QrPollWorker(QThread):
    status_ready = Signal(int, str, str)
    poll_error = Signal(str)

    def __init__(self, key: str) -> None:
        super().__init__()
        self.key = key

    def run(self) -> None:
        try:
            code, msg, cookie_str = check_qr_login(self.key)
            self.status_ready.emit(code, msg, cookie_str)
        except Exception as exc:  # noqa: BLE001
            self.poll_error.emit(str(exc))


class QrKeyWorker(QThread):
    key_ready = Signal(str)
    failed = Signal(str)

    def run(self) -> None:
        try:
            self.key_ready.emit(create_qr_login_key())
        except Exception as exc:  # noqa: BLE001
            self.failed.emit(str(exc))


class NetEaseQrLoginDialog(QDialog):
    """网易云音乐二维码扫码登录弹窗（自动回填并保存 NCM_COOKIE）。"""

    cookie_obtained = Signal(str)

    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setWindowTitle("网易云音乐扫码登录")
        self.setFixedSize(330, 390)
        self.setPalette(build_light_palette())
        self._key = ""
        self._closed = False
        self._key_worker: QrKeyWorker | None = None
        self._poll_worker: QrPollWorker | None = None

        layout = QVBoxLayout(self)
        layout.setContentsMargins(24, 20, 24, 18)
        layout.setSpacing(10)
        layout.setAlignment(Qt.AlignmentFlag.AlignCenter)

        title = QLabel("使用网易云音乐 App 扫码登录")
        title.setObjectName("cardTitle")
        title.setAlignment(Qt.AlignmentFlag.AlignCenter)
        layout.addWidget(title)

        self.qr_widget = QrCodeWidget(216)
        layout.addWidget(self.qr_widget, 0, Qt.AlignmentFlag.AlignCenter)

        self.lbl_status = QLabel("正在生成二维码...")
        self.lbl_status.setObjectName("hint")
        self.lbl_status.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.lbl_status.setWordWrap(True)
        layout.addWidget(self.lbl_status)

        btn_row = QHBoxLayout()
        self.btn_refresh = QPushButton("刷新二维码")
        self.btn_refresh.clicked.connect(self._request_new_key)
        btn_cancel = QPushButton("取消")
        btn_cancel.clicked.connect(self.reject)
        btn_row.addWidget(self.btn_refresh)
        btn_row.addWidget(btn_cancel)
        layout.addLayout(btn_row)

        self._poll_timer = QTimer(self)
        self._poll_timer.setInterval(2000)
        self._poll_timer.timeout.connect(self._poll_once)

        QTimer.singleShot(50, self._request_new_key)

    def _request_new_key(self) -> None:
        if self._closed:
            return
        self._poll_timer.stop()
        self._key = ""
        self.qr_widget.clear_qr()
        self.btn_refresh.setEnabled(False)
        self.lbl_status.setText("正在生成二维码...")
        self.lbl_status.setStyleSheet("color: #64748b; font-size: 12px;")

        worker = QrKeyWorker()
        _track_thread(worker)
        worker.key_ready.connect(self._on_key_ready)
        worker.failed.connect(self._on_key_failed)
        self._key_worker = worker
        worker.start()

    def _on_key_ready(self, key: str) -> None:
        if self._closed:
            return
        self._key = key
        try:
            self.qr_widget.set_text(qr_login_url(key))
        except Exception as exc:  # noqa: BLE001
            self._on_key_failed(f"生成二维码失败（请确认已安装 qrcode）：{exc}")
            return
        self.btn_refresh.setEnabled(True)
        self.lbl_status.setText("请打开手机网易云音乐 App 扫一扫")
        self._poll_timer.start()

    def _on_key_failed(self, error: str) -> None:
        if self._closed:
            return
        self.btn_refresh.setEnabled(True)
        self.lbl_status.setText(f"获取二维码失败：{error}")
        self.lbl_status.setStyleSheet("color: #dc2626; font-size: 12px;")

    def _poll_once(self) -> None:
        if self._closed or not self._key:
            return
        if _is_thread_running(self._poll_worker):
            return
        worker = QrPollWorker(self._key)
        _track_thread(worker)
        worker.status_ready.connect(self._on_poll_status)
        worker.poll_error.connect(self._on_poll_error)
        self._poll_worker = worker
        worker.start()

    def _on_poll_status(self, code: int, msg: str, cookie_str: str) -> None:
        if self._closed:
            return
        if code == 801:
            self.lbl_status.setText("等待扫码...")
            self.lbl_status.setStyleSheet("color: #64748b; font-size: 12px;")
        elif code == 802:
            self.lbl_status.setText("已扫码，请在手机上点击「确认登录」")
            self.lbl_status.setStyleSheet("color: #059669; font-size: 12px; font-weight: 600;")
        elif code == 800:
            self._poll_timer.stop()
            self.lbl_status.setText("二维码已过期，请点击「刷新二维码」")
            self.lbl_status.setStyleSheet("color: #d97706; font-size: 12px;")
        elif code == 803:
            self._poll_timer.stop()
            if cookie_str:
                self.cookie_obtained.emit(cookie_str)
                self.accept()
            else:
                self.lbl_status.setText("登录成功但未拿到 MUSIC_U，请刷新重试")
                self.lbl_status.setStyleSheet("color: #dc2626; font-size: 12px;")
        elif msg:
            self.lbl_status.setText(msg)

    def _on_poll_error(self, err: str) -> None:
        if self._closed:
            return
        self.lbl_status.setText(f"网络波动，稍后自动重试：{err[:40]}")
        self.lbl_status.setStyleSheet("color: #d97706; font-size: 12px;")

    def done(self, result: int) -> None:
        self._closed = True
        self._poll_timer.stop()
        # 仅断开弹窗自身槽函数，保留 finished -> _cleanup 以便线程自然结束后安全释放
        if self._key_worker is not None:
            for sig, slot in (
                (self._key_worker.key_ready, self._on_key_ready),
                (self._key_worker.failed, self._on_key_failed),
            ):
                try:
                    sig.disconnect(slot)
                except (RuntimeError, TypeError):
                    pass
        if self._poll_worker is not None:
            for sig, slot in (
                (self._poll_worker.status_ready, self._on_poll_status),
                (self._poll_worker.poll_error, self._on_poll_error),
            ):
                try:
                    sig.disconnect(slot)
                except (RuntimeError, TypeError):
                    pass
        super().done(result)


class StatCard(QFrame):
    def __init__(self, label: str, value: str = "—", sub: str = "—") -> None:
        super().__init__()
        self.setObjectName("statCard")
        layout = QVBoxLayout(self)
        layout.setContentsMargins(14, 12, 14, 12)
        layout.setSpacing(3)
        self.lbl_title = QLabel(label)
        self.lbl_title.setObjectName("statLabel")
        self.lbl_value = QLabel(value)
        self.lbl_value.setObjectName("statValue")
        self.lbl_value.setWordWrap(True)
        self.lbl_sub = QLabel(sub)
        self.lbl_sub.setObjectName("statSub")
        self.lbl_sub.setWordWrap(True)
        layout.addWidget(self.lbl_title)
        layout.addWidget(self.lbl_value)
        layout.addWidget(self.lbl_sub)

    def set_data(self, value: str, sub: str, color: str = "#18181b") -> None:
        self.lbl_value.setText(value)
        self.lbl_value.setStyleSheet(f"color: {color}; font-size: 15px; font-weight: 700;")
        self.lbl_sub.setText(sub)


class MainWindow(QMainWindow):
    def __init__(self) -> None:
        super().__init__()
        self.setWindowTitle("163music2Apple · 桌面端控制台")
        self.setWindowIcon(create_app_icon())
        self.resize(1040, 660)
        self.setMinimumSize(920, 580)

        self._worker: TaskWorker | None = None
        self._attempt_date = ""
        self._attempts_today = 0
        self._last_attempt_at: datetime | None = None
        self._loading_ui = False
        self._last_match_results: list[dict[str, Any]] = []
        self._user_playlists: list[PlaylistSummary] = []
        self._playlist_filter = "all"
        self._force_quit = False
        self._current_filter = "all"

        self._log_emitter = LogSignalEmitter()
        self._log_emitter.logged.connect(self._append_log)
        self._log_handler = QtLogHandler(self._log_emitter)
        logging.getLogger().addHandler(self._log_handler)

        self._build_credentials_dialog()
        self._build_menus()
        self._build_ui()
        self._setup_tray()
        self._setup_scheduler()
        self._load_config_into_ui()
        self._refresh_state_card()
        # 每次打开应用后自动检测一次凭证（延迟启动避免阻塞首屏绘制）
        QTimer.singleShot(800, self._auto_check_credentials)

    def _auto_check_credentials(self) -> None:
        cfg = load_config(override=True)
        if not cfg.ncm_cookie and not cfg.apple_media_user_token:
            return
        if _is_thread_running(self._worker):
            return
        self._start_task("check")

    def _build_credentials_dialog(self) -> None:
        dlg = QDialog(self)
        dlg.setWindowTitle("凭证配置")
        dlg.setMinimumWidth(520)
        dlg.setPalette(build_light_palette())
        dlg_layout = QVBoxLayout(dlg)
        dlg_layout.setContentsMargins(16, 16, 16, 16)
        dlg_layout.setSpacing(12)

        dlg_layout.addWidget(self._build_credentials_card())

        btn_row = QHBoxLayout()
        btn_row.addStretch(1)
        self.btn_check = QPushButton("检测凭证")
        self.btn_check.clicked.connect(lambda: self._start_task("check"))
        btn_save = QPushButton("保存凭证")
        btn_save.setObjectName("primary")
        btn_save.clicked.connect(self._save_config)
        btn_close = QPushButton("关闭")
        btn_close.clicked.connect(dlg.close)
        btn_row.addWidget(self.btn_check)
        btn_row.addWidget(btn_save)
        btn_row.addWidget(btn_close)
        dlg_layout.addLayout(btn_row)
        self._credentials_dialog = dlg

    def _open_credentials_dialog(self) -> None:
        self._load_config_into_ui()
        self._credentials_dialog.show()
        self._credentials_dialog.raise_()
        self._credentials_dialog.activateWindow()

    def _build_menus(self) -> None:
        settings_menu = self.menuBar().addMenu("设置")

        act_creds = QAction("凭证配置...", self)
        act_creds.triggered.connect(self._open_credentials_dialog)
        settings_menu.addAction(act_creds)

        settings_menu.addSeparator()

        act_clear_match = QAction("清理匹配缓存（match_cache.json）", self)
        act_clear_match.triggered.connect(lambda: self._clear_cache("match"))
        settings_menu.addAction(act_clear_match)

        act_clear_token = QAction("清理 Token 缓存（dev_token_cache.json）", self)
        act_clear_token.triggered.connect(lambda: self._clear_cache("token"))
        settings_menu.addAction(act_clear_token)

        settings_menu.addSeparator()

        act_clear_all = QAction("一键清理全部缓存", self)
        act_clear_all.triggered.connect(lambda: self._clear_cache("all"))
        settings_menu.addAction(act_clear_all)

        settings_menu.addSeparator()

        act_open_dir = QAction("打开数据目录", self)
        act_open_dir.triggered.connect(
            lambda: QDesktopServices.openUrl(QUrl.fromLocalFile(str(PROJECT_ROOT)))
        )
        settings_menu.addAction(act_open_dir)

        about_menu = self.menuBar().addMenu("关于")
        act_about = QAction(f"关于 {APP_NAME}", self)
        act_about.triggered.connect(self._show_about_dialog)
        about_menu.addAction(act_about)

    def _show_about_dialog(self) -> None:
        dlg = QDialog(self)
        dlg.setWindowTitle(f"关于 {APP_NAME}")
        dlg.setFixedWidth(420)
        dlg.setPalette(build_light_palette())

        layout = QVBoxLayout(dlg)
        layout.setContentsMargins(24, 22, 24, 20)
        layout.setSpacing(12)

        top = QHBoxLayout()
        icon_lbl = QLabel()
        icon_lbl.setPixmap(create_app_icon().pixmap(48, 48))
        top.addWidget(icon_lbl)
        top.addSpacing(6)
        meta = QVBoxLayout()
        meta.setSpacing(2)
        name_lbl = QLabel(f"{APP_NAME}  v{APP_VERSION}")
        name_lbl.setObjectName("title")
        desc_lbl = QLabel("网易云每日推荐自动同步 & 歌单导入 Apple Music 工具")
        desc_lbl.setObjectName("subtitle")
        desc_lbl.setWordWrap(True)
        meta.addWidget(name_lbl)
        meta.addWidget(desc_lbl)
        top.addLayout(meta, 1)
        layout.addLayout(top)

        info_card = QFrame()
        info_card.setObjectName("card")
        info_grid = QGridLayout(info_card)
        info_grid.setContentsMargins(14, 12, 14, 12)
        info_grid.setHorizontalSpacing(14)
        info_grid.setVerticalSpacing(8)
        rows = [
            ("作者", APP_AUTHOR),
            ("开源协议", APP_LICENSE),
            ("项目主页", f'<a href="{APP_REPO_URL}" style="color:#e11d48;text-decoration:none;">{APP_REPO_URL}</a>'),
            ("运行方式", "本地原生桌面端（PySide6 / Qt 6，无 Web 端口）"),
            ("支持平台", "Windows / Linux (Ubuntu) / macOS"),
        ]
        for r, (k, v) in enumerate(rows):
            kl = QLabel(k)
            kl.setObjectName("hint")
            vl = QLabel(v)
            vl.setWordWrap(True)
            if "<a " in v:
                vl.setOpenExternalLinks(True)
                vl.setTextFormat(Qt.TextFormat.RichText)
            info_grid.addWidget(kl, r, 0)
            info_grid.addWidget(vl, r, 1)
        info_grid.setColumnStretch(1, 1)
        layout.addWidget(info_card)

        note = QLabel(
            "说明：本工具仅在本地调用接口，不会上传你的 Cookie 或 Token。开源项目仅供学习交流。\n"
            "如有帮助到你，欢迎点个 Star！"
        )
        note.setObjectName("hint")
        note.setWordWrap(True)
        layout.addWidget(note)

        btn_row = QHBoxLayout()
        btn_row.addStretch(1)
        btn_ok = QPushButton("关闭")
        btn_ok.setObjectName("primary")
        btn_ok.clicked.connect(dlg.accept)
        btn_row.addWidget(btn_ok)
        layout.addLayout(btn_row)

        dlg.exec()

    def _clear_cache(self, target: str) -> None:
        if _is_thread_running(self._worker):
            QMessageBox.information(self, "提示", "当前有任务正在运行，请等待完成后再清理缓存。")
            return
        labels = {
            "match": "匹配缓存（match_cache.json）",
            "token": "Apple Token 缓存（dev_token_cache.json）",
            "all": "全部缓存（匹配缓存 + Apple Token 缓存）",
        }
        label = labels.get(target, "缓存")
        reply = QMessageBox.question(
            self,
            "确认清理缓存",
            f"确定要清理 {label} 吗？\n\n清理后不会影响 .env 凭证和已同步歌单；下次匹配将重新向 Apple Music 搜索。",
        )
        if reply != QMessageBox.StandardButton.Yes:
            return
        cfg = load_config(override=True)
        removed, freed = clear_cache_files(cfg, target=target)
        size_kb = freed / 1024.0
        if removed == 0:
            logger.info("无需清理：%s 当前不存在。", label)
            QMessageBox.information(self, "清理完成", f"{label} 当前为空，无需清理。")
        else:
            logger.info("已清理 %s（删除 %d 个文件，释放 %.1f KB）。", label, removed, size_kb)
            QMessageBox.information(
                self,
                "清理完成",
                f"已清理 {label}\n删除 {removed} 个文件，释放 {size_kb:.1f} KB。",
            )

    def _build_ui(self) -> None:
        root = QWidget()
        root.setObjectName("root")
        self.setCentralWidget(root)
        main_layout = QVBoxLayout(root)
        main_layout.setContentsMargins(20, 18, 20, 18)
        main_layout.setSpacing(14)

        # 顶部标题栏
        header = QHBoxLayout()
        icon_lbl = QLabel()
        icon_lbl.setPixmap(create_app_icon().pixmap(40, 40))
        header.addWidget(icon_lbl)
        title_box = QVBoxLayout()
        title_box.setSpacing(1)
        lbl_t = QLabel("163music2Apple 桌面端")
        lbl_t.setObjectName("title")
        lbl_sub = QLabel("网易云每日推荐 → Apple Music 固定歌单（本地运行 · 无 Web 服务 · 先建新再删旧）")
        lbl_sub.setObjectName("subtitle")
        title_box.addWidget(lbl_t)
        title_box.addWidget(lbl_sub)
        header.addLayout(title_box, 1)

        self.lbl_run = QLabel("● 空闲")
        self.lbl_run.setObjectName("runPill")
        header.addWidget(self.lbl_run)
        main_layout.addLayout(header)

        # 状态卡片行
        stats_row = QHBoxLayout()
        stats_row.setSpacing(12)
        self.card_ncm = StatCard("网易云音乐", "待检测", "启动后自动检测")
        self.card_apple = StatCard("Apple Music", "待检测", "启动后自动检测")
        self.card_sync = StatCard("上次同步", "尚未同步", "—")
        self.card_auto = StatCard("内置定时同步", "未开启", "关闭窗口可最小化到托盘")
        for c in (self.card_ncm, self.card_apple, self.card_sync, self.card_auto):
            stats_row.addWidget(c, 1)
        main_layout.addLayout(stats_row)

        # 主功能标签页：日推同步与定时 / 歌单导入 / 匹配明细 / 运行日志
        self.tabs = QTabWidget()

        daily_page = QWidget()
        daily_layout = QVBoxLayout(daily_page)
        daily_layout.setContentsMargins(10, 12, 10, 10)
        daily_layout.setSpacing(12)

        daily_layout.addWidget(self._build_settings_card())

        # 操作按钮栏
        action_card = QFrame()
        action_card.setObjectName("card")
        action_layout = QHBoxLayout(action_card)
        action_layout.setContentsMargins(16, 10, 16, 10)
        action_layout.setSpacing(10)

        self.btn_save = QPushButton("保存配置")
        self.btn_save.setObjectName("primary")
        self.btn_save.clicked.connect(self._save_config)

        self.btn_dry = QPushButton("试运行（预览匹配）")
        self.btn_dry.setObjectName("soft")
        self.btn_dry.clicked.connect(lambda: self._start_task("dry_run", dry_run=True))

        self.btn_sync = QPushButton("立即同步")
        self.btn_sync.setObjectName("primary")
        self.btn_sync.clicked.connect(
            lambda: self._start_task("sync", dry_run=False, force=self.chk_force.isChecked())
        )

        self.chk_force = StyledCheckBox("强制重建歌单")

        action_layout.addWidget(self.btn_save)
        action_layout.addWidget(self.btn_dry)
        action_layout.addWidget(self.btn_sync)
        action_layout.addSpacing(8)
        action_layout.addWidget(self.chk_force)
        action_layout.addStretch(1)

        btn_open_creds = QPushButton("凭证配置（设置）")
        btn_open_creds.setObjectName("linkBtn")
        btn_open_creds.clicked.connect(self._open_credentials_dialog)
        action_layout.addWidget(btn_open_creds)

        daily_layout.addWidget(action_card)
        daily_layout.addStretch(1)

        self.tabs.addTab(daily_page, "日推同步与定时")
        self.tabs.addTab(self._build_import_tab(), "歌单导入")
        self.tabs.addTab(self._build_match_tab(), "匹配明细")
        self.tabs.addTab(self._build_log_tab(), "运行日志")
        main_layout.addWidget(self.tabs, 1)

    def _build_credentials_card(self) -> QWidget:
        wrapper = QWidget()
        layout = QVBoxLayout(wrapper)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(12)

        hdr = QHBoxLayout()
        t = QLabel("凭证配置")
        t.setObjectName("cardTitle")
        hdr.addWidget(t)
        hdr.addStretch(1)
        btn_guide = QPushButton("获取教程 ?")
        btn_guide.setObjectName("linkBtn")
        btn_guide.clicked.connect(self._show_credential_guide)
        hdr.addWidget(btn_guide)
        layout.addLayout(hdr)

        # ── 区块 1：网易云音乐（浅红底色 + 品牌红边框）──
        ncm_box = QFrame()
        ncm_box.setObjectName("ncmBox")
        ncm_box.setStyleSheet(
            "QFrame#ncmBox { background: #fff5f6; border: 1px solid #fecdd3; border-radius: 12px; }"
        )
        ncm_layout = QVBoxLayout(ncm_box)
        ncm_layout.setContentsMargins(14, 12, 14, 12)
        ncm_layout.setSpacing(8)

        ncm_hdr = QHBoxLayout()
        ncm_badge = QLabel("网易云")
        ncm_badge.setStyleSheet(
            "background: #e11d48; color: #ffffff; border-radius: 5px;"
            "padding: 2px 7px; font-size: 11px; font-weight: 700;"
        )
        ncm_title = QLabel("网易云音乐（NCM_COOKIE）")
        ncm_title.setStyleSheet("font-weight: 700; color: #881337; background: transparent;")
        self.lbl_ncm_hint = QLabel("未配置")
        self.lbl_ncm_hint.setObjectName("hint")
        ncm_hdr.addWidget(ncm_badge)
        ncm_hdr.addWidget(ncm_title)
        ncm_hdr.addStretch(1)
        ncm_hdr.addWidget(self.lbl_ncm_hint)
        ncm_layout.addLayout(ncm_hdr)

        self.txt_ncm = QLineEdit()
        self.txt_ncm.setEchoMode(QLineEdit.EchoMode.Password)
        self.txt_ncm.setPlaceholderText("留空保持现有值；粘贴 MUSIC_U=... 或整段 Cookie")
        ncm_layout.addWidget(self.txt_ncm)

        ncm_ops = QHBoxLayout()
        btn_ncm_qr = QPushButton("扫码登录获取")
        btn_ncm_qr.setObjectName("primary")
        btn_ncm_qr.setStyleSheet("padding: 5px 12px; font-size: 12px;")
        btn_ncm_qr.clicked.connect(self._open_ncm_qr_login)
        btn_ncm_eye = QPushButton("显示/隐藏")
        btn_ncm_eye.setObjectName("linkBtn")
        btn_ncm_eye.clicked.connect(lambda: self._toggle_echo(self.txt_ncm))
        btn_ncm_clr = QPushButton("清空已保存")
        btn_ncm_clr.setObjectName("linkBtn")
        btn_ncm_clr.clicked.connect(lambda: self._clear_secret("ncm"))
        ncm_ops.addWidget(btn_ncm_qr)
        ncm_ops.addSpacing(4)
        ncm_ops.addWidget(btn_ncm_eye)
        ncm_ops.addWidget(btn_ncm_clr)
        ncm_ops.addStretch(1)
        ncm_layout.addLayout(ncm_ops)
        layout.addWidget(ncm_box)

        # ── 区块 2：Apple Music（浅灰蓝底色 + 品牌紫灰边框）──
        ap_box = QFrame()
        ap_box.setObjectName("appleBox")
        ap_box.setStyleSheet(
            "QFrame#appleBox { background: #f1f5f9; border: 1px solid #cbd5e1; border-radius: 12px; }"
        )
        ap_layout = QVBoxLayout(ap_box)
        ap_layout.setContentsMargins(14, 12, 14, 12)
        ap_layout.setSpacing(8)

        ap_hdr = QHBoxLayout()
        ap_badge = QLabel("Apple")
        ap_badge.setStyleSheet(
            "background: #1e293b; color: #ffffff; border-radius: 5px;"
            "padding: 2px 7px; font-size: 11px; font-weight: 700;"
        )
        ap_title = QLabel("Apple Music（media-user-token）")
        ap_title.setStyleSheet("font-weight: 700; color: #0f172a; background: transparent;")
        self.lbl_apple_hint = QLabel("未配置")
        self.lbl_apple_hint.setObjectName("hint")
        ap_hdr.addWidget(ap_badge)
        ap_hdr.addWidget(ap_title)
        ap_hdr.addStretch(1)
        ap_hdr.addWidget(self.lbl_apple_hint)
        ap_layout.addLayout(ap_hdr)

        self.txt_apple = QLineEdit()
        self.txt_apple.setEchoMode(QLineEdit.EchoMode.Password)
        self.txt_apple.setPlaceholderText("留空保持现有值；粘贴 media-user-token 的值")
        ap_layout.addWidget(self.txt_apple)

        ap_ops = QHBoxLayout()
        btn_ap_open = QPushButton("打开 Apple Music")
        btn_ap_open.setStyleSheet("padding: 5px 12px; font-size: 12px;")
        btn_ap_open.clicked.connect(
            lambda: QDesktopServices.openUrl(QUrl("https://music.apple.com"))
        )
        btn_ap_eye = QPushButton("显示/隐藏")
        btn_ap_eye.setObjectName("linkBtn")
        btn_ap_eye.clicked.connect(lambda: self._toggle_echo(self.txt_apple))
        btn_ap_clr = QPushButton("清空已保存")
        btn_ap_clr.setObjectName("linkBtn")
        btn_ap_clr.clicked.connect(lambda: self._clear_secret("apple"))
        ap_ops.addWidget(btn_ap_open)
        ap_ops.addSpacing(4)
        ap_ops.addWidget(btn_ap_eye)
        ap_ops.addWidget(btn_ap_clr)
        ap_ops.addStretch(1)
        ap_layout.addLayout(ap_ops)

        apple_note = QLabel(
            "说明：Apple ID 登录存在严格风控与双重验证，暂不支持自动登录，"
            "请在系统浏览器登录 music.apple.com 后手动复制 media-user-token。"
        )
        apple_note.setObjectName("hint")
        apple_note.setWordWrap(True)
        ap_layout.addWidget(apple_note)
        layout.addWidget(ap_box)

        note = QLabel("提示：凭证仅保存到程序同目录的 .env 文件（POSIX 权限 0600），不会上传。")
        note.setObjectName("hint")
        note.setWordWrap(True)
        layout.addWidget(note)
        return wrapper

    def _open_ncm_qr_login(self) -> None:
        dlg = NetEaseQrLoginDialog(self)
        dlg.cookie_obtained.connect(self._on_ncm_qr_success)
        dlg.exec()

    def _on_ncm_qr_success(self, cookie_str: str) -> None:
        save_env_updates({"NCM_COOKIE": cookie_str})
        self.txt_ncm.clear()
        self._load_config_into_ui()
        logger.info("网易云扫码登录成功，已自动保存 NCM_COOKIE。")
        QMessageBox.information(self, "登录成功", "已自动获取并保存 NCM_COOKIE，正在检测凭证...")
        self._start_task("check")

    def _build_settings_card(self) -> QFrame:
        card = QFrame()
        card.setObjectName("card")
        layout = QVBoxLayout(card)
        layout.setContentsMargins(16, 14, 16, 14)
        layout.setSpacing(8)

        t = QLabel("同步与定时设置")
        t.setObjectName("cardTitle")
        layout.addWidget(t)

        grid = QGridLayout()
        grid.setHorizontalSpacing(14)
        grid.setVerticalSpacing(12)
        grid.setColumnStretch(1, 1)
        grid.setColumnStretch(3, 1)

        grid.addWidget(QLabel("Apple Music 地区"), 0, 0)
        self.cmb_storefront = QComboBox()
        for label, code in STOREFRONTS:
            self.cmb_storefront.addItem(label, code)
        grid.addWidget(self.cmb_storefront, 0, 1)

        grid.addWidget(QLabel("固定歌单名称"), 0, 2)
        self.txt_playlist = QLineEdit()
        grid.addWidget(self.txt_playlist, 0, 3)

        grid.addWidget(QLabel("歌单描述模板"), 1, 0)
        self.txt_desc = QLineEdit()
        self.txt_desc.setPlaceholderText("支持 {date} 占位符")
        grid.addWidget(self.txt_desc, 1, 1, 1, 3)

        param_row = QHBoxLayout()
        self.spn_score = QSpinBox()
        self.spn_score.setRange(0, 100)
        self.spn_delay = QDoubleSpinBox()
        self.spn_delay.setRange(0.0, 10.0)
        self.spn_delay.setSingleStep(0.05)
        self.spn_delay.setDecimals(2)
        param_row.addWidget(QLabel("最低分"))
        param_row.addWidget(self.spn_score)
        param_row.addSpacing(12)
        param_row.addWidget(QLabel("间隔(秒)"))
        param_row.addWidget(self.spn_delay)
        param_row.addStretch(1)
        grid.addWidget(QLabel("匹配与限速"), 2, 0)
        grid.addLayout(param_row, 2, 1)

        auto_row = QHBoxLayout()
        self.chk_auto = StyledCheckBox("启用每日自动同步")
        self.chk_auto.toggled.connect(self._on_auto_setting_changed)
        self.time_auto = QTimeEdit()
        self.time_auto.setDisplayFormat("HH:mm")
        self.time_auto.timeChanged.connect(self._on_auto_setting_changed)
        auto_row.addWidget(self.chk_auto)
        auto_row.addWidget(self.time_auto)
        auto_row.addStretch(1)
        grid.addWidget(QLabel("定时任务"), 2, 2)
        grid.addLayout(auto_row, 2, 3)

        self.chk_autostart = StyledCheckBox("开机自动启动（静默驻留托盘）")
        self.chk_autostart.toggled.connect(self._on_autostart_toggled)
        grid.addWidget(QLabel("系统自启"), 3, 0)
        grid.addWidget(self.chk_autostart, 3, 1, 1, 3)

        layout.addLayout(grid)
        layout.addStretch(1)
        return card

    def _build_match_tab(self) -> QWidget:
        widget = QWidget()
        layout = QVBoxLayout(widget)
        layout.setContentsMargins(6, 6, 6, 6)
        layout.setSpacing(6)

        filter_row = QHBoxLayout()
        self.lbl_match_summary = QLabel("点击「试运行」或「立即同步」后显示匹配明细")
        self.lbl_match_summary.setObjectName("hint")
        filter_row.addWidget(self.lbl_match_summary)
        filter_row.addStretch(1)

        for key, text in (("all", "全部"), ("ok", "已匹配"), ("miss", "未匹配")):
            btn = QPushButton(text)
            btn.setObjectName("linkBtn")
            btn.clicked.connect(lambda _=False, k=key: self._set_filter(k))
            filter_row.addWidget(btn)
        layout.addLayout(filter_row)

        self.table = QTableWidget(0, 5)
        self.table.setHorizontalHeaderLabels(["#", "网易云日推", "Apple Music 匹配", "分数", "状态"])
        self.table.setEditTriggers(QTableWidget.EditTrigger.NoEditTriggers)
        self.table.setSelectionBehavior(QTableWidget.SelectionBehavior.SelectRows)
        self.table.verticalHeader().setVisible(False)
        hdr = self.table.horizontalHeader()
        hdr.setSectionResizeMode(0, QHeaderView.ResizeMode.ResizeToContents)
        hdr.setSectionResizeMode(1, QHeaderView.ResizeMode.Stretch)
        hdr.setSectionResizeMode(2, QHeaderView.ResizeMode.Stretch)
        hdr.setSectionResizeMode(3, QHeaderView.ResizeMode.ResizeToContents)
        hdr.setSectionResizeMode(4, QHeaderView.ResizeMode.ResizeToContents)
        layout.addWidget(self.table, 1)
        return widget

    def _build_import_tab(self) -> QWidget:
        widget = QWidget()
        layout = QVBoxLayout(widget)
        layout.setContentsMargins(8, 8, 8, 8)
        layout.setSpacing(8)

        # 顶部：输入分享链接 / ID
        link_row = QHBoxLayout()
        link_row.addWidget(QLabel("歌单链接 / ID"))
        self.txt_import_ref = QLineEdit()
        self.txt_import_ref.setPlaceholderText(
            "粘贴网易云歌单分享链接（含 163cn.tv 短链、分享文案）或数字 ID"
        )
        link_row.addWidget(self.txt_import_ref, 1)
        self.btn_load_playlists = QPushButton("读取账号歌单")
        self.btn_load_playlists.clicked.connect(lambda: self._start_task("list_playlists"))
        link_row.addWidget(self.btn_load_playlists)
        layout.addLayout(link_row)

        # 中间：账号歌单筛选与列表
        pl_filter_row = QHBoxLayout()
        self.lbl_pl_hint = QLabel("点击「读取账号歌单」可从已创建/已收藏的歌单中选择，或直接在上方粘贴链接")
        self.lbl_pl_hint.setObjectName("hint")
        pl_filter_row.addWidget(self.lbl_pl_hint)
        pl_filter_row.addStretch(1)
        for key, text in (("all", "全部"), ("created", "我创建的"), ("subscribed", "我收藏的")):
            btn = QPushButton(text)
            btn.setObjectName("linkBtn")
            btn.clicked.connect(lambda _=False, k=key: self._set_playlist_filter(k))
            pl_filter_row.addWidget(btn)
        layout.addLayout(pl_filter_row)

        self.pl_table = QTableWidget(0, 5)
        self.pl_table.setHorizontalHeaderLabels(["类型", "歌单名称", "曲目数", "创建者", "歌单 ID"])
        self.pl_table.setEditTriggers(QTableWidget.EditTrigger.NoEditTriggers)
        self.pl_table.setSelectionBehavior(QTableWidget.SelectionBehavior.SelectRows)
        self.pl_table.setSelectionMode(QTableWidget.SelectionMode.SingleSelection)
        self.pl_table.verticalHeader().setVisible(False)
        pl_hdr = self.pl_table.horizontalHeader()
        pl_hdr.setSectionResizeMode(0, QHeaderView.ResizeMode.ResizeToContents)
        pl_hdr.setSectionResizeMode(1, QHeaderView.ResizeMode.Stretch)
        pl_hdr.setSectionResizeMode(2, QHeaderView.ResizeMode.ResizeToContents)
        pl_hdr.setSectionResizeMode(3, QHeaderView.ResizeMode.ResizeToContents)
        pl_hdr.setSectionResizeMode(4, QHeaderView.ResizeMode.ResizeToContents)
        self.pl_table.itemSelectionChanged.connect(self._on_playlist_selected)
        layout.addWidget(self.pl_table, 1)

        # 底部：目标歌单名与导入按钮
        target_row = QHBoxLayout()
        target_row.addWidget(QLabel("Apple Music 新歌单名"))
        self.txt_import_name = QLineEdit()
        self.txt_import_name.setPlaceholderText("留空则自动使用网易云原歌单名称")
        target_row.addWidget(self.txt_import_name, 1)
        self.chk_import_replace = StyledCheckBox("同名时替换旧歌单")
        target_row.addSpacing(6)
        target_row.addWidget(self.chk_import_replace)

        self.btn_import_dry = QPushButton("预览匹配")
        self.btn_import_dry.setObjectName("soft")
        self.btn_import_dry.clicked.connect(lambda: self._trigger_import(dry_run=True))
        self.btn_import_run = QPushButton("导入为新播放列表")
        self.btn_import_run.setObjectName("primary")
        self.btn_import_run.clicked.connect(lambda: self._trigger_import(dry_run=False))
        target_row.addWidget(self.btn_import_dry)
        target_row.addWidget(self.btn_import_run)
        layout.addLayout(target_row)
        return widget

    def _build_log_tab(self) -> QWidget:
        widget = QWidget()
        layout = QVBoxLayout(widget)
        layout.setContentsMargins(6, 6, 6, 6)
        layout.setSpacing(6)

        top = QHBoxLayout()
        top.addStretch(1)
        btn_clr = QPushButton("清空日志")
        btn_clr.setObjectName("linkBtn")
        btn_clr.clicked.connect(lambda: self.log_box.clear())
        top.addWidget(btn_clr)
        layout.addLayout(top)

        self.log_box = QTextEdit()
        self.log_box.setObjectName("logBox")
        self.log_box.setReadOnly(True)
        layout.addWidget(self.log_box, 1)
        return widget

    def _setup_tray(self) -> None:
        self.tray: QSystemTrayIcon | None = None
        if not QSystemTrayIcon.isSystemTrayAvailable():
            return
        tray = QSystemTrayIcon(create_app_icon(), self)
        tray.setToolTip("163music2Apple")
        menu = QMenu()
        act_open = QAction("打开主窗口", self)
        act_open.triggered.connect(self._restore_from_tray)
        act_sync = QAction("立即同步", self)
        act_sync.triggered.connect(
            lambda: self._start_task("sync", dry_run=False, force=False)
        )
        act_quit = QAction("退出程序", self)
        act_quit.triggered.connect(self._quit_app)
        menu.addAction(act_open)
        menu.addAction(act_sync)
        menu.addSeparator()
        menu.addAction(act_quit)
        tray.setContextMenu(menu)
        tray.activated.connect(self._on_tray_activated)
        tray.show()
        self.tray = tray

    def _on_tray_activated(self, reason: QSystemTrayIcon.ActivationReason) -> None:
        if reason in (
            QSystemTrayIcon.ActivationReason.Trigger,
            QSystemTrayIcon.ActivationReason.DoubleClick,
        ):
            self._restore_from_tray()

    def _restore_from_tray(self) -> None:
        self.showNormal()
        self.activateWindow()
        self.raise_()

    def _quit_app(self) -> None:
        self._force_quit = True
        self.close()
        QApplication.quit()

    def closeEvent(self, event) -> None:  # noqa: N802
        if (
            not self._force_quit
            and self.tray is not None
            and self.tray.isVisible()
            and self.chk_auto.isChecked()
        ):
            event.ignore()
            self.hide()
            self.tray.showMessage(
                "163music2Apple",
                f"已最小化到托盘，将于每天 {self.time_auto.time().toString('HH:mm')} 自动同步。",
                QSystemTrayIcon.MessageIcon.Information,
                2500,
            )
            return
        logging.getLogger().removeHandler(self._log_handler)
        for thread in list(_ACTIVE_THREADS):
            if _is_thread_running(thread):
                thread.wait(500)
        super().closeEvent(event)

    def _setup_scheduler(self) -> None:
        self._scheduler = QTimer(self)
        self._scheduler.setInterval(30_000)
        self._scheduler.timeout.connect(self._check_schedule)
        self._scheduler.start()
        # 启动后延迟 8 秒做一次补跑检查（应对开机/唤醒错过 06:10 窗口）
        QTimer.singleShot(8_000, self._check_schedule)

    def _on_auto_setting_changed(self) -> None:
        if self._loading_ui:
            return
        updates = {
            "AUTO_SYNC_ENABLED": "true" if self.chk_auto.isChecked() else "false",
            "AUTO_SYNC_TIME": self.time_auto.time().toString("HH:mm"),
        }
        save_env_updates(updates)
        # 修改时间或开关后允许当天立即按新计划评估
        self._attempts_today = 0
        self._last_attempt_at = None
        cfg = load_config(override=True)
        self._refresh_auto_card(cfg)
        logger.info(
            "定时同步设置已保存：%s（%s）",
            "已开启" if cfg.auto_sync_enabled else "已关闭",
            cfg.auto_sync_time,
        )

    def _on_autostart_toggled(self, checked: bool) -> None:
        if self._loading_ui:
            return
        ok, msg = install_desktop_autostart(checked, PROJECT_ROOT)
        if ok:
            logger.info("%s", msg)
        else:
            QMessageBox.warning(self, "设置开机自启失败", msg)
            self._loading_ui = True
            self.chk_autostart.setChecked(is_desktop_autostart_enabled())
            self._loading_ui = False

    def _check_schedule(self) -> None:
        if _is_thread_running(self._worker):
            return
        cfg = load_config(override=True)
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
        self._refresh_auto_card(cfg)
        if not decision.should_run:
            return
        if self._attempt_date != today:
            self._attempt_date = today
            self._attempts_today = 0
        self._attempts_today += 1
        self._last_attempt_at = now
        logger.info(
            "自动同步触发（%s，第 %d 次尝试）。",
            decision.reason,
            self._attempts_today,
        )
        self._start_task("auto_sync", dry_run=False, force=False)

    def _toggle_echo(self, edit: QLineEdit) -> None:
        if edit.echoMode() == QLineEdit.EchoMode.Password:
            edit.setEchoMode(QLineEdit.EchoMode.Normal)
        else:
            edit.setEchoMode(QLineEdit.EchoMode.Password)

    def _show_credential_guide(self) -> None:
        QMessageBox.information(
            self,
            "获取凭证教程（Chrome / Edge 中文界面）",
            "1. NCM_COOKIE（网易云音乐）：\n"
            "   登录 https://music.163.com → 按 F12 →「应用程序」→「Cookie」\n"
            "   → https://music.163.com → 筛选 MUSIC_U 并复制值（约 150~300 字符），\n"
            "   填入 MUSIC_U=你的值。\n\n"
            "2. APPLE_MEDIA_USER_TOKEN（Apple Music）：\n"
            "   登录 https://music.apple.com → 按 F12 →「应用程序」→「Cookie」\n"
            "   → https://music.apple.com → 筛选 media-user-token 并复制值。\n\n"
            "提示：不要把 Cookie 或 Token 发给他人。",
        )

    def _load_config_into_ui(self) -> None:
        self._loading_ui = True
        try:
            cfg = load_config(override=True)
            self.lbl_ncm_hint.setText(mask_secret(cfg.ncm_cookie))
            self.lbl_apple_hint.setText(mask_secret(cfg.apple_media_user_token))

            idx = self.cmb_storefront.findData(cfg.apple_storefront)
            self.cmb_storefront.setCurrentIndex(idx if idx >= 0 else 0)
            self.txt_playlist.setText(cfg.apple_playlist_name)
            self.txt_desc.setText(cfg.apple_playlist_description)
            self.spn_score.setValue(int(round(cfg.min_match_score)))
            self.spn_delay.setValue(cfg.request_delay)
            self.chk_auto.setChecked(cfg.auto_sync_enabled)

            parsed_time = QTime.fromString(cfg.auto_sync_time, "HH:mm")
            self.time_auto.setTime(parsed_time if parsed_time.isValid() else QTime(6, 10))
            self.chk_autostart.setChecked(is_desktop_autostart_enabled())
            self._refresh_auto_card(cfg)
        finally:
            self._loading_ui = False

    def _refresh_auto_card(self, cfg: Config) -> None:
        state = load_state(cfg.state_file)
        decision = evaluate_auto_sync(
            enabled=cfg.auto_sync_enabled,
            time_str=cfg.auto_sync_time,
            state=state,
            last_attempt_at=self._last_attempt_at,
            attempts_today=self._attempts_today,
            attempt_date=self._attempt_date,
            catch_up=True,
        )
        if not cfg.auto_sync_enabled:
            self.card_auto.set_data("未开启", decision.next_run_text, "#64748b")
            return
        if decision.reason == "时间格式错误":
            self.card_auto.set_data("格式错误", decision.next_run_text, "#dc2626")
        elif decision.reason == "今日已完成":
            self.card_auto.set_data(f"每天 {cfg.auto_sync_time} · 已完成", decision.next_run_text, "#059669")
        elif "重试" in decision.reason:
            self.card_auto.set_data(f"每天 {cfg.auto_sync_time} · {decision.reason}", decision.next_run_text, "#d97706")
        else:
            self.card_auto.set_data(f"每天 {cfg.auto_sync_time}", decision.next_run_text, "#059669")

    def _refresh_state_card(self) -> None:
        cfg = load_config(override=True)
        state = load_state(cfg.state_file)
        if state.get("updated_at"):
            matched = state.get("matched_count", 0)
            total = state.get("source_count", 0)
            when = str(state["updated_at"]).replace("T", " ")
            self.card_sync.set_data(f"{matched} / {total} 首", f"{when} · {state.get('playlist_name', '')}")

    def _collect_updates(self) -> dict[str, str]:
        name = self.txt_playlist.text().strip()
        if not name:
            raise ValueError("固定歌单名称不能为空。")
        updates: dict[str, str] = {
            "APPLE_STOREFRONT": str(self.cmb_storefront.currentData() or "cn"),
            "APPLE_PLAYLIST_NAME": name,
            "APPLE_PLAYLIST_DESCRIPTION": self.txt_desc.text().strip(),
            "MIN_MATCH_SCORE": str(self.spn_score.value()),
            "REQUEST_DELAY": f"{self.spn_delay.value():.2f}".rstrip("0").rstrip(".") or "0",
            "AUTO_SYNC_ENABLED": "true" if self.chk_auto.isChecked() else "false",
            "AUTO_SYNC_TIME": self.time_auto.time().toString("HH:mm"),
        }
        ncm_val = self.txt_ncm.text().strip()
        if ncm_val:
            updates["NCM_COOKIE"] = ncm_val
        apple_val = self.txt_apple.text().strip()
        if apple_val:
            updates["APPLE_MEDIA_USER_TOKEN"] = apple_val
        return updates

    def _save_config(self) -> None:
        try:
            updates = self._collect_updates()
            save_env_updates(updates)
            self.txt_ncm.clear()
            self.txt_apple.clear()
            self._load_config_into_ui()
            logger.info("配置已保存到 .env。")
            QMessageBox.information(self, "保存成功", "配置已保存到本地 .env 文件。")
        except Exception as exc:  # noqa: BLE001
            QMessageBox.warning(self, "保存失败", str(exc))

    def _clear_secret(self, which: str) -> None:
        key = "NCM_COOKIE" if which == "ncm" else "APPLE_MEDIA_USER_TOKEN"
        reply = QMessageBox.question(self, "确认清空", f"确定要清空已保存的 {key} 吗？")
        if reply != QMessageBox.StandardButton.Yes:
            return
        save_env_updates({key: ""})
        self._load_config_into_ui()
        logger.info("已清空 %s。", key)

    def _set_busy(self, busy: bool, text: str = "空闲") -> None:
        for btn in (
            self.btn_check,
            self.btn_dry,
            self.btn_sync,
            self.btn_load_playlists,
            self.btn_import_dry,
            self.btn_import_run,
        ):
            btn.setEnabled(not busy)
        if busy:
            self.lbl_run.setText(f"● {text}")
            self.lbl_run.setStyleSheet(
                "background: #fff1f2; border: 1px solid #fecdd3; border-radius: 14px;"
                "padding: 4px 12px; font-size: 12px; color: #e11d48; font-weight: 600;"
            )
        else:
            self.lbl_run.setText(f"● {text}")
            self.lbl_run.setStyleSheet(
                "background: #ffffff; border: 1px solid #e5e7eb; border-radius: 14px;"
                "padding: 4px 12px; font-size: 12px; color: #475569; font-weight: 600;"
            )

    def _trigger_import(self, *, dry_run: bool) -> None:
        ref = self.txt_import_ref.text().strip()
        if not ref:
            QMessageBox.warning(self, "提示", "请先粘贴网易云歌单分享链接/ID，或在列表中选择一个歌单。")
            return
        self._start_task(
            "import_dry_run" if dry_run else "import_playlist",
            dry_run=dry_run,
            playlist_ref=ref,
            target_name=self.txt_import_name.text().strip(),
            replace_existing=self.chk_import_replace.isChecked(),
        )

    def _set_playlist_filter(self, key: str) -> None:
        self._playlist_filter = key
        self._render_playlists_table()

    def _render_playlists_table(self) -> None:
        items = [
            pl
            for pl in self._user_playlists
            if self._playlist_filter == "all"
            or (self._playlist_filter == "created" and not pl.subscribed)
            or (self._playlist_filter == "subscribed" and pl.subscribed)
        ]
        self.pl_table.setRowCount(len(items))
        for row, pl in enumerate(items):
            kind = "收藏" if pl.subscribed else "创建"
            kind_item = QTableWidgetItem(kind)
            kind_item.setForeground(QColor("#2563eb" if pl.subscribed else "#e11d48"))
            kind_item.setData(Qt.ItemDataRole.UserRole, pl)
            self.pl_table.setItem(row, 0, kind_item)
            self.pl_table.setItem(row, 1, QTableWidgetItem(pl.name))
            self.pl_table.setItem(row, 2, QTableWidgetItem(str(pl.track_count)))
            self.pl_table.setItem(row, 3, QTableWidgetItem(pl.creator_name))
            self.pl_table.setItem(row, 4, QTableWidgetItem(pl.playlist_id))

    def _on_playlist_selected(self) -> None:
        selected = self.pl_table.selectedItems()
        if not selected:
            return
        pl = self.pl_table.item(selected[0].row(), 0).data(Qt.ItemDataRole.UserRole)
        if isinstance(pl, PlaylistSummary):
            self.txt_import_ref.setText(pl.playlist_id)
            self.txt_import_name.setText(pl.name)

    def _start_task(
        self,
        action: str,
        *,
        dry_run: bool = False,
        force: bool = False,
        playlist_ref: str = "",
        target_name: str = "",
        replace_existing: bool = False,
    ) -> None:
        if _is_thread_running(self._worker):
            return
        cfg = load_config(override=True)
        labels = {
            "check": "正在检测凭证...",
            "dry_run": "正在试运行匹配...",
            "sync": "正在同步歌单...",
            "auto_sync": "定时同步执行中...",
            "list_playlists": "正在读取账号歌单...",
            "import_dry_run": "正在预览歌单匹配...",
            "import_playlist": "正在导入歌单到 Apple Music...",
        }
        self._set_busy(True, labels.get(action, "运行中..."))
        if action == "check":
            self.card_ncm.set_data("检测中...", "正在验证网易云 Cookie", "#64748b")
            self.card_apple.set_data("检测中...", "正在验证 Apple Music Token", "#64748b")
        elif action in ("dry_run", "sync", "auto_sync", "import_dry_run", "import_playlist"):
            self.tabs.setCurrentIndex(3)

        worker = TaskWorker(
            action,
            cfg,
            dry_run=dry_run,
            force=force,
            playlist_ref=playlist_ref,
            target_name=target_name,
            replace_existing=replace_existing,
        )
        _track_thread(worker)
        worker.finished_ok.connect(self._on_task_ok)
        worker.failed.connect(self._on_task_failed)
        worker.finished.connect(lambda w=worker: self._clear_worker_ref(w))
        self._worker = worker
        worker.start()

    def _clear_worker_ref(self, worker: TaskWorker) -> None:
        if self._worker is worker:
            self._worker = None

    def _on_task_ok(self, action: str, result: Any) -> None:
        self._set_busy(False, "空闲")
        if action == "check":
            n = result["netease"]
            a = result["apple"]
            self.card_ncm.set_data(
                f"正常 · {n['nickname']}" if n["ok"] else "异常",
                f"UID: {n['user_id']}" if n["ok"] else n["message"],
                "#059669" if n["ok"] else "#dc2626",
            )
            self.card_apple.set_data(
                f"正常 · {a['playlist_count']} 个歌单" if a["ok"] else "异常",
                a["message"],
                "#059669" if a["ok"] else "#dc2626",
            )
            return

        if action == "list_playlists":
            self._user_playlists = list(result)
            created_cnt = sum(1 for p in self._user_playlists if not p.subscribed)
            sub_cnt = sum(1 for p in self._user_playlists if p.subscribed)
            self._render_playlists_table()
            self.lbl_pl_hint.setText(
                f"已读取 {len(self._user_playlists)} 个歌单（创建 {created_cnt} / 收藏 {sub_cnt}），点击任意行即可选中导入"
            )
            self.tabs.setCurrentIndex(1)
            return

        results = result.get("results") or []
        if results:
            self._last_match_results = results
            self._render_match_table()
            prefix = (
                f"歌单「{result.get('playlist_name', '')}」："
                if action in ("import_dry_run", "import_playlist")
                else ""
            )
            self.lbl_match_summary.setText(
                f"{prefix}共 {result.get('source_count', 0)} 首，匹配 {result.get('matched_count', 0)} 首，"
                f"未匹配 {result.get('missed_count', 0)} 首"
                + ("（试运行未改动歌单）" if result.get("dry_run") else "")
            )
            self.tabs.setCurrentIndex(2)

        if action in ("sync", "auto_sync", "dry_run"):
            self._refresh_state_card()
            self._refresh_auto_card(load_config(override=True))

        if action == "import_playlist" and not result.get("dry_run"):
            QMessageBox.information(
                self,
                "导入完成",
                f"已在 Apple Music 新增播放列表「{result.get('playlist_name')}」\n"
                f"共匹配写入 {result.get('matched_count')}/{result.get('source_count')} 首。",
            )
        elif self.tray and self.tray.isVisible() and not result.get("dry_run"):
            self.tray.showMessage(
                "同步完成",
                f"已同步 {result.get('matched_count', 0)}/{result.get('source_count', 0)} 首到 Apple Music。",
                QSystemTrayIcon.MessageIcon.Information,
                3000,
            )

    def _on_task_failed(self, action: str, error: str) -> None:
        self._set_busy(False, "上次失败")
        self.tabs.setCurrentIndex(3)
        if self.tray and self.tray.isVisible() and action == "auto_sync":
            self.tray.showMessage(
                "定时同步失败",
                error[:120],
                QSystemTrayIcon.MessageIcon.Warning,
                4000,
            )
        elif action != "auto_sync":
            QMessageBox.warning(self, "任务失败", error)

    def _set_filter(self, key: str) -> None:
        self._current_filter = key
        self._render_match_table()

    def _render_match_table(self) -> None:
        items = [
            it
            for it in self._last_match_results
            if self._current_filter == "all"
            or (self._current_filter == "ok" and it["matched"])
            or (self._current_filter == "miss" and not it["matched"])
        ]
        self.table.setRowCount(len(items))
        for row, it in enumerate(items):
            self.table.setItem(row, 0, QTableWidgetItem(str(it["index"])))
            self.table.setItem(
                row,
                1,
                QTableWidgetItem(f"{it['source_name']} - {it['source_artist']}"),
            )
            apple_text = (
                f"{it['apple_name']} - {it['apple_artist']}"
                if it["matched"]
                else (it.get("note") or "无匹配")
            )
            self.table.setItem(row, 2, QTableWidgetItem(apple_text))
            self.table.setItem(row, 3, QTableWidgetItem(f"{float(it['score']):.1f}"))

            status_text = (
                ("缓存命中" if it["from_cache"] else "已匹配")
                if it["matched"]
                else "未匹配"
            )
            status_item = QTableWidgetItem(status_text)
            if not it["matched"]:
                status_item.setForeground(QColor("#dc2626"))
            elif it["score"] >= 85:
                status_item.setForeground(QColor("#059669"))
            else:
                status_item.setForeground(QColor("#d97706"))
            self.table.setItem(row, 4, status_item)

    def _append_log(self, level: str, text: str) -> None:
        color = "#e2e8f0"
        if level == "ERROR":
            color = "#fca5a5"
        elif level == "WARNING":
            color = "#fcd34d"
        safe = (
            text.replace("&", "&amp;")
            .replace("<", "&lt;")
            .replace(">", "&gt;")
        )
        self.log_box.append(f'<span style="color:{color}">{safe}</span>')


def main() -> int:
    setup_logging(verbose=False)
    minimized = "--minimized" in sys.argv[1:]
    app = QApplication(sys.argv)
    app.setApplicationName("163music2Apple")
    app.setStyle("Fusion")
    app.setPalette(build_light_palette())
    app.setStyleSheet(APP_QSS)
    win = MainWindow()
    if not minimized or not (win.tray and win.tray.isVisible()):
        win.show()
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())
