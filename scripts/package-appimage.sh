#!/usr/bin/env bash
# Linux AppImage 打包（跨平台适配 Batch 6）。
# 依赖：curl（首次自动下载 appimagetool）。
# 产物为 x86_64。
#
# AppDir 结构要求（appimagetool 校验）：
#   AppDir/AppRun                       入口脚本
#   AppDir/nextmd.desktop               根目录必须有一份（与 usr/share/applications 并列）
#   AppDir/nextmd.svg                   根目录图标，文件名须与 desktop 的 Icon= 一致
#   AppDir/usr/bin/nextmd               实际二进制
# 根目录缺 .desktop 或图标时 appimagetool 直接 "Desktop file not found" 退出。
set -euo pipefail
cd "$(dirname "$0")/.."

APPDIR=target/AppDir
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')

rm -rf "$APPDIR"
mkdir -p "$APPDIR"/usr/bin "$APPDIR"/usr/share/applications "$APPDIR"/usr/share/icons/hicolor/scalable/apps

cargo build --release -p nmd-app
cp target/release/nextmd "$APPDIR/usr/bin/"

# usr/share 下的标准安装位置 + 根目录副本（appimagetool 要求在根）
cp assets/nextmd.desktop "$APPDIR/usr/share/applications/"
cp assets/nextmd.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/"
cp assets/nextmd.desktop "$APPDIR/nextmd.desktop"
cp assets/nextmd.svg "$APPDIR/nextmd.svg"

# AppRun：相对 $APPDIR 解析自身位置后拉起二进制
cat > "$APPDIR/AppRun" <<'APPRUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/nextmd" "$@"
APPRUN
chmod +x "$APPDIR/AppRun"

APPIMAGETOOL=target/appimagetool-x86_64.AppImage
if [ ! -f "$APPIMAGETOOL" ]; then
    curl -L --fail -o "$APPIMAGETOOL" \
        https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
    chmod +x "$APPIMAGETOOL"
fi
chmod +x "$APPIMAGETOOL"

# CI 无 FUSE 时退回解包运行；有 FUSE 时正常执行
if ! "$APPIMAGETOOL" "$APPDIR" "target/nextmd-$VERSION-x86_64.AppImage" 2>/dev/null; then
    ARCH=x86_64 "$APPIMAGETOOL" --appimage-extract-and-run \
        "$APPDIR" "target/nextmd-$VERSION-x86_64.AppImage"
fi

echo "产物：target/nextmd-$VERSION-x86_64.AppImage"
