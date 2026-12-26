#!/usr/bin/env bash
# 构建安卓端 Rust 动态库（libdailybooks.so），并放到 Flutter 工程 jniLibs 目录。
#
# 依赖：
#   - rustup（会自动补齐 aarch64 / armv7 / x86_64 三个 android target）
#   - cargo-ndk（缺失时会自动 `cargo install cargo-ndk`）
#   - Android NDK：ANDROID_NDK_HOME，或默认探测 /tmp/android-sdk/ndk/<最新版本>/
#
# 用法：
#   bash scripts/build_android_rust.sh
#   TARGETS="arm64-v8a" bash scripts/build_android_rust.sh
#
# 可重复执行：目标与工具链已就绪时会跳过安装步骤，只重编 dailybooks-ffi。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

fail() {
  echo "" >&2
  echo "============================================================" >&2
  echo "构建失败：$1" >&2
  [ -n "${2:-}" ] && echo "解决办法：$2" >&2
  echo "============================================================" >&2
  exit "${3:-1}"
}

# ---------------------------------------------------------------- 1) cargo

if ! command -v cargo >/dev/null 2>&1; then
  fail "找不到 cargo（Rust 未安装或不在 PATH）" \
       "安装 Rust：https://rustup.rs ；或把 ~/.cargo/bin 加入 PATH" 1
fi
echo "==> Rust 工具链：$(rustc --version 2>/dev/null || echo '未知版本')"

# ---------------------------------------------------------------- 2) NDK

NDK_DIR="${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-}}"
if [ -z "$NDK_DIR" ]; then
  # 未显式指定时，按版本号从高到低探测常见位置。
  for base in /tmp/android-sdk/ndk "$HOME/Library/Android/sdk/ndk"; do
    if [ -d "$base" ]; then
      NDK_DIR="$(find "$base" -mindepth 1 -maxdepth 1 -type d 2>/dev/null \
        | sort -V | tail -1 || true)"
      [ -n "$NDK_DIR" ] && break
    fi
  done
fi
if [ -z "${NDK_DIR:-}" ] || [ ! -d "$NDK_DIR" ]; then
  fail "找不到 Android NDK 目录" \
       "请设置 ANDROID_NDK_HOME 指向 NDK 根目录（如 /tmp/android-sdk/ndk/28.2.13676358），或先用 sdkmanager 安装" 1
fi
NDK_DIR="${NDK_DIR%/}"
if [ ! -f "$NDK_DIR/source.properties" ]; then
  fail "NDK 目录不像有效的 NDK：$NDK_DIR" \
       "请确认指向 NDK 根目录（里面应有 source.properties）" 1
fi
echo "==> NDK：$NDK_DIR"
export ANDROID_NDK_HOME="$NDK_DIR"

# ---------------------------------------------------------------- 3) android target

echo "==> 补齐 Rust Android 交叉编译目标（已装过的会自动跳过）"
if ! rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android; then
  fail "添加 Android 目标失败" \
       "检查网络后重试；或手动执行 rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android" 1
fi

# ---------------------------------------------------------------- 4) cargo-ndk

if ! command -v cargo-ndk >/dev/null 2>&1; then
  echo "==> cargo-ndk 未安装，开始安装（首次约需 2-5 分钟）"
  if ! cargo install cargo-ndk; then
    fail "cargo-ndk 安装失败" \
         "检查网络后重新执行 cargo install cargo-ndk" 1
  fi
  if ! command -v cargo-ndk >/dev/null 2>&1; then
    fail "cargo-ndk 安装后仍不在 PATH" \
         "请把 ~/.cargo/bin 加入 PATH 后再执行本脚本" 1
  fi
fi
echo "==> cargo-ndk：$(cargo-ndk --version 2>/dev/null | head -1)"

# ---------------------------------------------------------------- 5) 交叉编译

TARGETS="${TARGETS:-arm64-v8a armeabi-v7a x86_64}"
OUT_DIR="mobile/android/app/src/main/jniLibs"
echo "==> 交叉编译 dailybooks-ffi（release）目标：$TARGETS"
for abi in $TARGETS; do
  echo "    - $abi"
  if ! cargo ndk -t "$abi" -o "$OUT_DIR" build -p dailybooks-ffi --release; then
    fail "目标 $abi 编译失败" \
         "查看上方 Rust 报错；常见原因：NDK 版本不匹配、目标平台缺失、磁盘空间不足" 1
  fi
done

# ---------------------------------------------------------------- 6) 校验产物

missing=0
for abi in $TARGETS; do
  so="$OUT_DIR/$abi/libdailybooks_ffi.so"
  if [ ! -f "$so" ]; then
    echo "警告：缺少产物 $so" >&2
    missing=$((missing + 1))
  fi
done
if [ "$missing" -gt 0 ]; then
  fail "有 $missing 个目标没有生成 libdailybooks_ffi.so" \
       "确认 cargo ndk 输出目录 mobile/android/app/src/main/jniLibs/<abi>/ 下是否生成 .so" 1
fi

for abi in $TARGETS; do
  cp -f "$OUT_DIR/$abi/libdailybooks_ffi.so" "$OUT_DIR/$abi/libdailybooks.so"
done

echo "==> 产物"
ls -lh "$OUT_DIR"/*/libdailybooks.so "$OUT_DIR"/*/libdailybooks_ffi.so

echo ""
echo "完成。接下来在 mobile/ 目录执行：flutter pub get && flutter build apk --release"
