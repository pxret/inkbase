#!/usr/bin/env bash
# 在银河麒麟 / 统信 UOS（ARM64 或 x86_64）上本机编译 InkBase
# 用法： bash build-kylin.sh
set -euo pipefail

echo "==> 1/4 检查系统依赖"
SUDO=""
if [ "$(id -u)" -ne 0 ]; then SUDO="sudo"; fi

if command -v apt-get >/dev/null 2>&1; then
    $SUDO apt-get update -y || true
    $SUDO apt-get install -y --no-install-recommends \
        build-essential pkg-config curl ca-certificates \
        libx11-dev libxcursor-dev libxrandr-dev libxi-dev \
        libxkbcommon-dev libwayland-dev libgl1-mesa-dev \
        libfontconfig1-dev fonts-noto-cjk || true
elif command -v dnf >/dev/null 2>&1; then
    $SUDO dnf install -y gcc gcc-c++ make pkgconf-pkg-config \
        libX11-devel libXcursor-devel libXrandr-devel libXi-devel \
        libxkbcommon-devel wayland-devel mesa-libGL-devel \
        google-noto-sans-cjk-fonts || true
elif command -v yum >/dev/null 2>&1; then
    $SUDO yum install -y gcc gcc-c++ make pkgconfig \
        libX11-devel libXcursor-devel libXrandr-devel libXi-devel \
        libxkbcommon-devel mesa-libGL-devel wqy-microhei-fonts || true
fi

echo "==> 2/4 检查 Rust 工具链"
if ! command -v cargo >/dev/null 2>&1; then
    if [ -f "$HOME/.cargo/env" ]; then
        # shellcheck disable=SC1091
        . "$HOME/.cargo/env"
    fi
fi
if ! command -v cargo >/dev/null 2>&1; then
    echo "    未检测到 Rust，开始安装（使用国内镜像加速）..."
    export RUSTUP_DIST_SERVER=https://mirrors.ustc.edu.cn/rust-static
    export RUSTUP_UPDATE_ROOT=https://mirrors.ustc.edu.cn/rust-static/rustup
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
fi
cargo --version

echo "==> 3/4 编译（release，耗时约 3~10 分钟）"
export CARGO_NET_GIT_FETCH_WITH_CLI=true
# 如需国内 crates 镜像，取消下面注释：
# mkdir -p ~/.cargo && cat >> ~/.cargo/config.toml <<'EOF'
# [source.crates-io]
# replace-with = 'ustc'
# [source.ustc]
# registry = "sparse+https://mirrors.ustc.edu.cn/crates.io-index/"
# EOF

cargo build --release

echo "==> 4/4 完成"
BIN="target/release/inkbase"
if [ -f "$BIN" ]; then
    ls -lh "$BIN"
    echo
    echo "运行： ./$BIN"
    echo "安装到系统菜单： bash packaging/install.sh"
else
    echo "编译失败，请把上面的错误信息发给我"
    exit 1
fi
