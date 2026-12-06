#!/bin/sh
# fabric-ffi C ABI 通用二进制本地构建（与 release.yml ffi-* job 同构；FR-BIND-02/08 口径）
# 用法：build-ffi.sh [macos|linux|windows|android|ios]；缺省按当前平台构建
# 产物：
#   macos   → dist/libfabric_ffi.{dylib,a} + fabric.h（双架构 lipo 合并 universal）
#   linux   → target/x86_64-unknown-linux-gnu/release/libfabric_ffi.{so,a} + fabric.h
#   windows → target/x86_64-pc-windows-gnu/release/fabric_ffi.dll（mingw 交叉）+ fabric.h
#   android → 4 ABI target/<triple>/release/libfabric_ffi.{so,a}（cargo-ndk）+ fabric.h
#   ios     → dist/fabric-ffi.xcframework（device+sim staticlib 双 slice）+ fabric.h
# 口径：本机缺交叉工具链（mingw / cargo-ndk）时明确报错提示走 CI（沿用旧 build-bind.sh 惯例）
set -eu
cd "$(dirname "$0")/.."

mode="${1:-}"
case "$(uname -s)" in
  Darwin) mode="${mode:-macos}" ;;
  Linux)  mode="${mode:-linux}" ;;
  *)      mode="${mode:-windows}" ;;
esac

# header：契约文本导出（五端资产同附 fabric.h，与 CI extract_header 步骤一致）
export_header() {
  echo "[build-ffi] cargo run --release -p fabric-ffi --example extract_header > fabric.h"
  cargo run --release -p fabric-ffi --example extract_header > fabric.h
}

# build_target：构建单 target（rustup add 幂等 → dylib+staticlib）
build_target() {
  echo "[build-ffi] rustup target add $1（幂等）"
  rustup target add "$1"
  # macOS cdylib 显式 install_name（@rpath 口径）：rustc 默认把构建暂存路径
  # （target/<triple>/release/deps/）写进 LC_ID_DYLIB，跨仓消费方（下载资产链接
  # 的 app/测试二进制）运行时 dyld 按该绝对路径找库必然 not found（执行文档 163）。
  # @rpath 口径由消费方注册 rpath（build.rs link-arg 或 app bundle Frameworks）解析。
  # -C embed-bitcode=no：staticlib .a 的 .o 内嵌 __LLVM,__bitcode（fat LTO 产物，
  # 实测占 CGU .o 74%）是死重——上层 ld 链接 .a 从不读该段（执行文档 170）。
  # CLT strip 后处理全系不可用（重写 .o 破坏 __LD,__compact_unwind/符号结构 →
  # 静态链接 ring 汇编 .o 报 "address not in any section"），改构建期不嵌：
  # .a 实测 136M→60.9M/架构（-55%），dylib 仅 +0.3M（跨 crate LTO 降级）。
  local rustflags="-C embed-bitcode=no"
  case "$1" in
    *apple-darwin*) rustflags="$rustflags -C link-arg=-Wl,-install_name,@rpath/libfabric_ffi.dylib" ;;
  esac
  echo "[build-ffi] cargo build --release -p fabric-ffi --target $1"
  RUSTFLAGS="$rustflags" cargo build --release -p fabric-ffi --target "$1"
}

# need_cmd：交叉工具链前置检测（缺链 fail-fast，exit 2）
need_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "[build-ffi] 跳过：本机缺 $2（未找到 $1）。$3"
    exit 2
  fi
}

case "$mode" in
  macos)
    # macOS：双架构各构建一次（同 Xcode SDK，无需额外工具链）→ lipo 合并 universal
    build_target aarch64-apple-darwin
    build_target x86_64-apple-darwin
    export_header
    mkdir -p dist
    lipo -create target/aarch64-apple-darwin/release/libfabric_ffi.dylib \
         target/x86_64-apple-darwin/release/libfabric_ffi.dylib \
         -output dist/libfabric_ffi.dylib
    lipo -create target/aarch64-apple-darwin/release/libfabric_ffi.a \
         target/x86_64-apple-darwin/release/libfabric_ffi.a \
         -output dist/libfabric_ffi.a
    cp fabric.h dist/
    echo "[build-ffi] OK：dist/libfabric_ffi.{dylib,a} + fabric.h（universal）"
    ;;
  linux)
    # Linux：Linux 本机 native；macOS/Windows 上需交叉链（brew 无 gnu 交叉 gcc 时走 CI）
    if [ "$(uname -s)" = "Linux" ]; then
      build_target x86_64-unknown-linux-gnu
      export_header
    else
      need_cmd x86_64-unknown-linux-gnu-gcc "Linux 交叉 gcc" "Linux .so 请走 CI（release.yml ffi-desktop ubuntu runner）"
      build_target x86_64-unknown-linux-gnu
      export_header
    fi
    echo "[build-ffi] OK：target/x86_64-unknown-linux-gnu/release/libfabric_ffi.{so,a} + fabric.h"
    ;;
  windows)
    # Windows：Windows 本机 native（msvc/gnu 跟随默认工具链）；其他平台 mingw-w64 交叉
    if [ "$(uname -s)" = "Windows" ]; then
      host=$(rustc -vV | sed -n 's/host: //p')
      build_target "$host"
      export_header
    else
      need_cmd x86_64-w64-mingw32-gcc "mingw-w64" "Windows .dll 请走 CI（release.yml ffi-desktop windows runner + msys2 mingw）"
      build_target x86_64-pc-windows-gnu
      export_header
    fi
    echo "[build-ffi] OK：fabric_ffi.dll 就绪 + fabric.h"
    ;;
  android)
    # Android：cargo-ndk 交叉 4 ABI（NDK 检测交给 cargo-ndk，缺失时报错明确）
    need_cmd cargo-ndk "cargo-ndk" "4 ABI 构建请走 CI（release.yml ffi-android job）或先安装 cargo-ndk + Android NDK"
    for t in aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android; do
      rustup target add "$t"
    done
    export_header
    echo "[build-ffi] cargo ndk 构建 4 ABI（so + a）"
    cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -t i686 build --release -p fabric-ffi
    for t in aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android; do
      [ -f "target/$t/release/libfabric_ffi.so" ] || { echo "[build-ffi] FAIL：缺 target/$t/release/libfabric_ffi.so"; exit 1; }
    done
    echo "[build-ffi] OK：4 ABI so+a 就绪 + fabric.h"
    ;;
  ios)
    # iOS：仅 staticlib（Apple 禁 app 携带第三方动态库），device+sim 双 slice → xcframework
    build_target aarch64-apple-ios
    build_target aarch64-apple-ios-sim
    export_header
    mkdir -p hdr/device hdr/sim dist
    cp fabric.h hdr/device/ && cp fabric.h hdr/sim/
    xcodebuild -create-xcframework \
      -library target/aarch64-apple-ios/release/libfabric_ffi.a \
      -headers hdr/device \
      -library target/aarch64-apple-ios-sim/release/libfabric_ffi.a \
      -headers hdr/sim \
      -output dist/fabric-ffi.xcframework
    echo "[build-ffi] OK：dist/fabric-ffi.xcframework"
    ;;
  *)
    echo "用法：build-ffi.sh [macos|linux|windows|android|ios]"; exit 64
    ;;
esac
