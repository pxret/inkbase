#!/usr/bin/env bash
# 把 InkBase 安装到 /opt/inkbase 并注册桌面图标
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
BIN="$ROOT/target/release/inkbase"

if [ ! -f "$BIN" ]; then
    echo "找不到 $BIN，请先在项目根目录执行 cargo build --release"
    exit 1
fi

SUDO=""
if [ "$(id -u)" -ne 0 ]; then SUDO="sudo"; fi

echo "==> 安装到 /opt/inkbase"
$SUDO mkdir -p /opt/inkbase
$SUDO cp "$BIN" /opt/inkbase/inkbase
$SUDO chmod 755 /opt/inkbase/inkbase
if [ -f "$ROOT/assets/icon.png" ]; then
    $SUDO cp "$ROOT/assets/icon.png" /opt/inkbase/inkbase.png
elif [ -f "$ROOT/packaging/inkbase.png" ]; then
    $SUDO cp "$ROOT/packaging/inkbase.png" /opt/inkbase/inkbase.png
fi

echo "==> 安装图标到标准目录"
for size in 16 32 48 64 128 256; do
    SRC="$ROOT/assets/icon-${size}.png"
    if [ -f "$SRC" ]; then
        $SUDO mkdir -p "/usr/share/icons/hicolor/${size}x${size}/apps"
        $SUDO cp "$SRC" "/usr/share/icons/hicolor/${size}x${size}/apps/inkbase.png"
    fi
done

echo "==> 注册桌面菜单"
$SUDO cp "$HERE/inkbase.desktop" /usr/share/applications/inkbase.desktop
$SUDO chmod 644 /usr/share/applications/inkbase.desktop
$SUDO update-desktop-database /usr/share/applications 2>/dev/null || true

echo "完成。可在开始菜单搜索 InkBase 启动，或直接执行： /opt/inkbase/inkbase"
