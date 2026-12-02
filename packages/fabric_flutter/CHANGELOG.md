# fabric_flutter 变更日志

绑定包以独立 semver 随基座发布；Dart API 与基座版本配套矩阵登记于本文件
（架构文档「6.3 版本化与兼容」口径）。破坏性变更提前一个里程碑通告，并双版本
并行一个周期。

## Dart API × 基座版本配套矩阵

| 绑定包版本 | 基座版本 | Dart API 面 | 备注 |
|---|---|---|---|
| 0.1.0 | 0.1.0 | 见下方 0.1.0 条目 | 首版；与基座同版发布（M2 口径） |

## 0.1.0（未发布，随基座 0.1.0）

### Dart API 面（lib/api.dart，FRB 生成 + 手写注解薄包装）

- 身份与状态：`init` / `shortId` / `peerId` / `status`
- 事件流：`subscribeEvents` → `Stream<NodeEventDto>`（广播流；事件只作触发器，
  状态一律重拉快照）
- 对端快照：`peers`（实时快照，含 direction / via_relay）
- 凭据面：`tempTokenRotate` / `tokenList` / `tokenRevoke`
- 连接面：`connect`（设备代码 id + 口令 AUTH；地址由基座 mDNS 自动发现）
- 权限面（源端 / 消费端）：`allowEntries` / `grants` / `allowAdd` / `allowRenew` / `allowRevoke`
- 统计面（四元组口径）：`usageOutStats` / `usageUseStats` / `usagePeerSummary`
- 组域：`groupCreated` / `groupCreate` / `groupRotate` / `groupMyView` / `groupJoin` /
  `groupJoinedViews` / `groupGrant` / `groupRevoke` / `groupLeave` / `groupRemoveMember`

### 交付口径

- 产物形态（FR-BIND-02 桌面段）：macOS `.dylib` / Windows `.dll` / Linux `.so`
  随 release CI 三平台 runner 原生构建交付（`fabric-bind-{tag}-{triple}.zip` 资产）；
  Android `.so` / iOS `.xcframework` 在册延后（交叉 target 未装，见待办计划）
- 依赖审计（FR-BIND-06）：Dart 侧零 peercap 包依赖 + Rust 侧仅 fabric facade 依赖面
  （常态 CI `.github/workflows/ci.yml` + `scripts/audit-bind.sh` 本地同口径）
- 显式裁剪：v1 不含 GateProxy 异步裁决桥接（FR-BIND-03），基座缺省 AuthAllowGate
  承载；follow-up 待上层自定义策略需求后排期
