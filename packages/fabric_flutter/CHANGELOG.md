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
- 会话域（业务会话批次②，PF v1.6 §8.7）：`chatSend`（发送方不回显）/ `subscribeChatEvents` /
  `fsSend`（阻塞至完成，进度经事件流）/ `subscribeTransferEvents` / `recvDir` /
  `setRecvDir`（内存态，应用侧 shared_preferences 持久化）
- 实时流域（业务会话批次③，PF v1.6 §6.12 / FR-CAST-01~06，lib/cast.dart）：`castProvide`
  （档位三档 0=480p@10 / 1=720p@15 / 2=1080p@15 JPEG）/ `castStop`（stop 双端停止）/
  `castWatch`（设备代码直看，Gate allow 直接可看）/ `castStopWatch` /
  `subscribeCastEvents`（共享方 Viewer* 弹窗 / 观看方 WatchEnded / ProviderError）/
  `subscribeCastFrames`（JPEG 帧流 → Image.memory 渲染）

### 交付口径

- 产物形态（FR-BIND-02 桌面段）：macOS `.dylib` / Windows `.dll` / Linux `.so`
  随 release CI 三平台 runner 原生构建交付（`fabric-bind-{tag}-{triple}.zip` 资产）；
  Android `.so` / iOS `.xcframework` 在册延后（交叉 target 未装，见待办计划）
- 依赖审计（FR-BIND-06）：Dart 侧零 peercap 包依赖 + Rust 侧仅 fabric facade 依赖面
  （常态 CI `.github/workflows/ci.yml` + `scripts/audit-bind.sh` 本地同口径）
- 显式裁剪：v1 不含 GateProxy 异步裁决桥接（FR-BIND-03），基座缺省 AuthAllowGate
  承载；follow-up 待上层自定义策略需求后排期
