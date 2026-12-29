"""Cross-platform PyInstaller build script (defaults to PySide6 desktop GUI).

Usage:
  python build.py                 # Build Qt desktop single-file binary
  python build.py --onedir        # Build directory / macOS .app bundle
  python build.py --icon path     # Pass custom icon (.ico / .icns)
  python build.py --web           # Build lightweight Web console binary
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def main() -> int:
    parser = argparse.ArgumentParser(description="163music2Apple PyInstaller build script")
    parser.add_argument("--web", action="store_true", help="Build Web console instead of Qt desktop app")
    parser.add_argument("--onedir", action="store_true", help="Build directory bundle (recommended for macOS .app)")
    parser.add_argument("--icon", default="", help="Icon file path (.ico for Windows, .icns for macOS)")
    args = parser.parse_args()

    cmd = [
        sys.executable,
        "-m",
        "PyInstaller",
        "--noconfirm",
        "--clean",
        "--onedir" if args.onedir else "--onefile",
        "--name",
        "163music2Apple",
    ]
    icon_path = args.icon.strip()
    if not icon_path and os.name == "nt":
        default_ico = ROOT / "assets" / "icon.ico"
        if default_ico.exists():
            icon_path = str(default_ico)
    if icon_path:
        cmd.extend(["--icon", icon_path])

    data_sep = ";" if os.name == "nt" else ":"
    assets_dir = ROOT / "assets"
    if assets_dir.exists():
        cmd.extend(["--add-data", f"{assets_dir}{data_sep}assets"])

    if args.web:
        cmd.extend(["--add-data", f"{ROOT / 'web'}{data_sep}web"])
        cmd.append(str(ROOT / "web_app.py"))
    else:
        cmd.append("--windowed")
        cmd.append(str(ROOT / "desktop_app.py"))

    print("Running PyInstaller:", " ".join(cmd))
    return subprocess.call(cmd, cwd=ROOT)


if __name__ == "__main__":
    raise SystemExit(main())
