"""跨平台一键打包脚本（PyInstaller，默认打包 PySide6 原生桌面版）。

用法：
  python build.py           # 打包 Qt 桌面版（desktop_app.py，无黑框、无 Web 服务）
  python build.py --web     # 打包轻量 Web 控制台版（web_app.py）

注意：PyInstaller 不支持交叉编译：
- 在 Ubuntu 上运行生成 Linux 可执行文件
- 在 Windows 上运行生成 .exe
- 在 macOS 上运行生成 macOS 可执行文件
如需一次构建三端，请推送到 GitHub 触发 .github/workflows/build.yml。
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def main() -> int:
    parser = argparse.ArgumentParser(description="163music2Apple PyInstaller 打包脚本")
    parser.add_argument("--web", action="store_true", help="打包 Web 版而非 Qt 桌面版")
    args = parser.parse_args()

    cmd = [
        sys.executable,
        "-m",
        "PyInstaller",
        "--noconfirm",
        "--clean",
        "--onefile",
        "--name",
        "163music2Apple",
    ]
    if args.web:
        data_sep = ";" if os.name == "nt" else ":"
        cmd.extend(["--add-data", f"{ROOT / 'web'}{data_sep}web"])
        cmd.append(str(ROOT / "web_app.py"))
    else:
        cmd.append("--windowed")
        cmd.append(str(ROOT / "desktop_app.py"))

    print("Running PyInstaller:", " ".join(cmd))
    return subprocess.call(cmd, cwd=ROOT)


if __name__ == "__main__":
    raise SystemExit(main())
