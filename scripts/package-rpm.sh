#!/usr/bin/env bash
# Linux rpm 打包（跨平台适配 Batch 6）。
# 依赖：rpmbuild（Fedora: sudo dnf install rpm-build）。
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
ARCH=$(uname -m)

cargo build --release -p nmd-app

RPMDIR="$PWD/target/rpm"
mkdir -p "$RPMDIR"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
sed "s/@VERSION@/$VERSION/g" scripts/nextmd.spec > "$RPMDIR/SPECS/nextmd.spec"
cp target/release/nextmd "$RPMDIR/SOURCES/"
cp assets/nextmd.desktop "$RPMDIR/SOURCES/"
cp assets/nextmd.svg "$RPMDIR/SOURCES/"

rpmbuild -bb --define "_topdir $RPMDIR" "$RPMDIR/SPECS/nextmd.spec"
echo "产物：$RPMDIR/RPMS/$ARCH/nextmd-$VERSION-1.$ARCH.rpm"
