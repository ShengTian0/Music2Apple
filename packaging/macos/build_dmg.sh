#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-1.0.0}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DIST="${ROOT}/dist"
ICONSET="${ROOT}/build/AppIcon.iconset"
ICNS="${ROOT}/build/AppIcon.icns"
DMG_STAGE="${ROOT}/build/dmg_stage"
DMG_OUT="${DIST}/163music2Apple-${VERSION}-macos.dmg"

rm -rf "${ICONSET}" "${ICNS}" "${DMG_STAGE}" "${DMG_OUT}"
mkdir -p "${ICONSET}" "${DMG_STAGE}"

# Generate macOS .icns from assets/icon.png
for size in 16 32 128 256; do
  sips -z "${size}" "${size}" "${ROOT}/assets/icon.png" --out "${ICONSET}/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "${double}" "${double}" "${ROOT}/assets/icon.png" --out "${ICONSET}/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "${ICONSET}" -o "${ICNS}"

# Build .app bundle via PyInstaller (--onedir --windowed)
python3 "${ROOT}/build.py" --onedir --icon "${ICNS}"

cp -R "${DIST}/163music2Apple.app" "${DMG_STAGE}/163music2Apple.app"
ln -s /Applications "${DMG_STAGE}/Applications"

hdiutil create \
  -volname "163music2Apple" \
  -srcfolder "${DMG_STAGE}" \
  -ov \
  -format UDZO \
  "${DMG_OUT}"

echo "Built DMG: ${DMG_OUT}"
