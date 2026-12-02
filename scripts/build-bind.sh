#!/bin/sh
# 桌面三端动态库构建（FR-BIND-02 桌面段：macOS .dylib / Windows .dll / Linux .so）
# 用法：build-bind.sh [macos|linux|windows]；缺省按当前平台 native 构建
# 产物：target/<triple>/release/{libfabric_flutter.dylib | libfabric_flutter.so | fabric_flutter.dll}
# 口径：本机缺交叉 C 工具链时明确报错提示走 CI（release.yml tag 线三平台 runner 原生构建）
set -eu
cd "$(dirname "$0")/.."

host=$(rustc -vV | sed -n 's/host: //p')
mode="${1:-}"
case "$(uname -s)" in
  Darwin) mode="${mode:-macos}" ;;
  Linux)  mode="${mode:-linux}" ;;
  *)      mode="${mode:-windows}" ;;
esac

# build <triple> <产物文件名>：构建 + 校验产物存在
build() {
  triple="$1"; lib="$2"
  echo "[build-bind] rustup target add ${triple}（幂等）"
  rustup target add "$triple"
  echo "[build-bind] cargo build --release -p fabric_flutter --target $triple"
  cargo build --release -p fabric_flutter --target "$triple"
  out="target/$triple/release/$lib"
  [ -f "$out" ] || { echo "[build-bind] FAIL：产物不存在 $out"; exit 1; }
  echo "[build-bind] OK：$out"
}

# need_cc <cc 命令> <提示>：交叉 C 链接器前置检测（缺链 fail-fast）
need_cc() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "[build-bind] 跳过：本机缺交叉 C 工具链（未找到 ${1}）。$2"
    exit 2
  fi
}

case "$mode" in
  macos)
    # macOS：host triple 原生构建（aarch64/x86_64 Apple 跟随本机；Intel 交叉同 SDK 免额外工具链由 CI 覆盖）
    build "$host" libfabric_flutter.dylib
    ;;
  linux)
    # Linux：Linux 本机 native；macOS/Windows 上需交叉链（brew 无 gnu 交叉 gcc 时走 CI）
    if [ "$(uname -s)" = "Linux" ]; then
      build "$host" libfabric_flutter.so
    else
      need_cc x86_64-unknown-linux-gnu-gcc "Linux .so 请走 CI（release.yml ubuntu runner 原生构建）"
      build x86_64-unknown-linux-gnu libfabric_flutter.so
    fi
    ;;
  windows)
    # Windows：Windows 本机 native（msvc 或 gnu 工具链）；其他平台用 mingw-w64 交叉
    # （brew install mingw-w64；rustc 对 windows-gnu target 默认链接器即 x86_64-w64-mingw32-gcc）
    if [ "$(uname -s)" = "Windows" ]; then
      build "$host" fabric_flutter.dll
    else
      need_cc x86_64-w64-mingw32-gcc "Windows .dll 请走 CI（release.yml windows runner + msys2 mingw）"
      build x86_64-pc-windows-gnu fabric_flutter.dll
    fi
    ;;
  *)
    echo "用法：build-bind.sh [macos|linux|windows]"; exit 64
    ;;
esac
