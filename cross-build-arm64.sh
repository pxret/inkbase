#!/usr/bin/env bash
# 在 x86_64 Linux 上交叉编译出 ARM64（银河麒麟/飞腾/鲲鹏）版本
# 产物：target/aarch64-unknown-linux-gnu/release/inkbase
set -euo pipefail

echo "==> 安装交叉工具链"
SUDO=""
if [ "$(id -u)" -ne 0 ]; then SUDO="sudo"; fi
$SUDO apt-get update -y || true
$SUDO apt-get install -y gcc-aarch64-linux-gnu libc6-dev-arm64-cross

echo "==> 添加 Rust target"
rustup target add aarch64-unknown-linux-gnu

echo "==> 配置链接器（写入项目 .cargo/config.toml）"
mkdir -p .cargo
cat > .cargo/config.toml <<'EOF'
[target.aarch64-unknown-linux-gnu]
linker = "aarch64-linux-gnu-gcc"

[target.aarch64-unknown-linux-gnu.env]
PKG_CONFIG_ALLOW_CROSS = "1"
EOF

echo "==> 编译"
cargo build --release --target aarch64-unknown-linux-gnu

ls -lh target/aarch64-unknown-linux-gnu/release/inkbase
echo
echo "把该二进制拷到麒麟 ARM 机器上直接运行即可（纯静态依赖，仅需系统 GL/X11 库）"
