#!/usr/bin/env bash
# Linux deb 打包（跨平台适配 Batch 6）。
# 依赖：cargo-deb（cargo install cargo-deb）。
# 元数据在 crates/nmd-app/Cargo.toml 的 [package.metadata.deb] 维护。
#
# depends 是显式声明而非 $auto：$auto 需要宿主 dpkg 的 shlibs 数据库，
# 在 Fedora 等 RPM 系上算不出依赖并会静默产出 Depends 为空的包。
set -euo pipefail
cd "$(dirname "$0")/.."

cargo install cargo-deb --locked 2>/dev/null || true

cargo deb -p nmd-app --output target/debian

# 兜底校验：Depends 为空说明包会在用户机器上因缺库无法启动
DEB=$(ls -t target/debian/nextmd_*.deb | head -1)
if ! dpkg-deb -f "$DEB" Depends | grep -q .; then
    echo "错误：$DEB 的 Depends 为空，不要分发。" >&2
    exit 1
fi

echo "产物：$DEB"
