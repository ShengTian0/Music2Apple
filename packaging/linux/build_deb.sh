#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-1.0.0}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DIST="${ROOT}/dist"
STAGE="${ROOT}/build/deb_stage"
PKG_NAME="163music2apple"
DEB_OUT="${DIST}/163music2Apple-${VERSION}-linux-x64.deb"

rm -rf "${STAGE}"
mkdir -p \
  "${STAGE}/DEBIAN" \
  "${STAGE}/opt/163music2Apple" \
  "${STAGE}/usr/bin" \
  "${STAGE}/usr/share/applications" \
  "${STAGE}/usr/share/icons/hicolor/256x256/apps"

cp "${DIST}/163music2Apple" "${STAGE}/opt/163music2Apple/163music2Apple"
chmod 755 "${STAGE}/opt/163music2Apple/163music2Apple"
ln -s /opt/163music2Apple/163music2Apple "${STAGE}/usr/bin/163music2apple"

cp "${ROOT}/assets/icon.png" "${STAGE}/usr/share/icons/hicolor/256x256/apps/163music2apple.png"

cat > "${STAGE}/usr/share/applications/163music2apple.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=163music2Apple
Comment=Sync NetEase Cloud Music daily recommendations and playlists to Apple Music
Exec=/opt/163music2Apple/163music2Apple
Icon=163music2apple
Terminal=false
Categories=AudioVideo;Audio;Music;
EOF

cat > "${STAGE}/DEBIAN/control" <<EOF
Package: ${PKG_NAME}
Version: ${VERSION}
Section: sound
Priority: optional
Architecture: amd64
Maintainer: ShengTian0 <https://github.com/ShengTian0/163music2Apple>
Depends: libegl1, libxcb-cursor0, libxkbcommon-x11-0
Description: Sync NetEase Cloud Music daily recommendations and playlists to Apple Music
 Native PySide6 (Qt 6) desktop app for syncing NetEase Cloud Music daily
 recommended songs and playlists to Apple Music.
EOF

dpkg-deb --build --root-owner-group "${STAGE}" "${DEB_OUT}"
echo "Built DEB: ${DEB_OUT}"
