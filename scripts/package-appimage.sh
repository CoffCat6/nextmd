#!/usr/bin/env bash
# Linux AppImage 打包（跨平台适配 Batch 6）。
# 依赖：curl（首次自动下载 appimagetool）。
# 注意：AppDir 根的 .desktop Exec 需指向 AppRun 内路径，
# linuxdeploy 约定由其重写；产物为 x86_64。
set -euo pipefail
cd "$(dirname "$0")/.."

APPDIR=target/AppDir
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')

rm -rf "$APPDIR"
mkdir -p "$APPDIR"/usr/bin "$APPDIR"/usr/share/applications "$APPDIR"/usr/share/icons/hicolor/scalable/apps

cargo build --release -p nmd-app
cp target/release/nextmd "$APPDIR/usr/bin/"
cp assets/nextmd.desktop "$APPDIR/usr/share/applications/"
cp assets/nextmd.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/"

APPIMAGETOOL=target/appimagetool-x86_64.AppImage
if [ ! -f "$APPIMAGETOOL" ]; then
    curl -L --fail -o "$APPIMAGETOOL" \
        https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
fi
chmod +x "$APPIMAGETOOL"

"$APPIMAGETOOL" "$APPDIR" "target/nextmd-$VERSION-x86_64.AppImage"
echo "产物：target/nextmd-$VERSION-x86_64.AppImage"
