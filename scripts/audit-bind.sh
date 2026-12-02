#!/bin/sh
# FR-BIND-06 绑定包依赖审计（CI 与本地同一脚本；口径 = 需求文档 FR-BIND-06 / PFA 6.3）
# ① Dart 侧：packages/fabric_flutter 不得依赖 peercap 侧任何 Dart 包
# ② Rust 侧：crates/fabric_flutter 仅包装 fabric facade 公开 API，
#    禁止直接依赖基座其余 crate（fabric-node / fabric-convert / fabric-tun）
set -eu
cd "$(dirname "$0")/.."

fail=0

# ① Dart 依赖审计：pubspec.yaml / pubspec.lock 全文检索 peercap 字样（覆盖 hosted/git 路径）
echo "[audit] Dart 侧：packages/fabric_flutter 依赖清单检索 peercap ..."
if grep -ri 'peercap' packages/fabric_flutter/pubspec.yaml packages/fabric_flutter/pubspec.lock; then
  echo "[audit] FAIL：Dart 依赖清单出现 peercap 侧包（FR-BIND-06 反向依赖禁止）"
  fail=1
else
  echo "[audit] PASS：无 peercap Dart 包依赖"
fi

# ② Rust 依赖审计：cargo tree 直接依赖只允许 fabric facade（黑名单 = 基座内部 crate 族）
echo "[audit] Rust 侧：cargo tree -p fabric_flutter --depth 1 ..."
tree=$(cargo tree -p fabric_flutter --depth 1)
echo "$tree"
for bad in fabric-node fabric-convert fabric-tun; do
  if printf '%s\n' "$tree" | grep -q "$bad v"; then
    echo "[audit] FAIL：绑定 crate 直接依赖基座内部 crate：$bad"
    fail=1
  fi
done
if printf '%s\n' "$tree" | grep -q " fabric v"; then
  echo "[audit] PASS：基座依赖面仅 fabric facade"
else
  echo "[audit] FAIL：未发现 fabric facade 依赖（绑定 crate 失去基座依赖面）"
  fail=1
fi

if [ "$fail" -ne 0 ]; then
  echo "[audit] FR-BIND-06 审计未通过"
  exit 1
fi
echo "[audit] FR-BIND-06 审计通过"
