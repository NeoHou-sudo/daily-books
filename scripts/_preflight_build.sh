#!/usr/bin/env bash
# 安卓 Rust 构建链 预检脚本
set -u
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

NDK_DIR="${ANDROID_NDK_HOME:-$(ls -d /tmp/android-sdk/ndk/*/ 2>/dev/null | sort -V | tail -1)}"
echo "==> 工作目录: $ROOT"
echo "==> NDK 目录: ${NDK_DIR:-未找到}"

if ! command -v cargo >/dev/null 2>&1; then
  echo "✗ 找不到 cargo，Rust 未安装或 PATH 未配置" >&2; exit 1
fi
echo "==> cargo $(cargo --version | awk '{print $2}')"

echo "==> 1) 添加 Android 交叉编译目标"
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android || echo "✗ 目标添加失败" >&2

echo "==> 2) 检查 cargo-ndk"
if ! command -v cargo-ndk >/dev/null 2>&1; then
  echo "    cargo-ndk 未安装，开始 cargo install cargo-ndk（需要几分钟）..."
  cargo install cargo-ndk || { echo "✗ cargo-ndk 安装失败" >&2; exit 1; }
fi
echo "    cargo-ndk $(cargo-ndk --version 2>/dev/null | head -1)"

echo "==> 3) 编译 dailybooks-service（不交叉，先确认源码能编）"
cargo build -p dailybooks-service --release || { echo "✗ dailybooks-service 编译失败，交叉编译不会成功" >&2; exit 2; }

echo "==> 4) 交叉编译 dailybooks-ffi"
export ANDROID_NDK_HOME="${NDK_DIR%/}"
OUT_DIR="mobile/android/app/src/main/jniLibs"
for abi in arm64-v8a armeabi-v7a x86_64; do
  echo "    - $abi"
  cargo ndk -t "$abi" -o "$OUT_DIR" build -p dailybooks-ffi --release || { echo "✗ $abi 编译失败" >&2; exit 3; }
done

echo "==> 产物"
ls -lh "$OUT_DIR"/*/libdailybooks.so
