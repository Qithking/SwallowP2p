# dev-fix：FFI 边界泄漏/错误吞噬 + auth 持锁落盘 + relay 限额 + tun up CLI（2026-12-08）

来源：执行文档 191 条全仓代码审查（用户指令：dev-fix 按优先级修复 P1→P3；P4 重复代码聚合不属 bug 修复，移交用户）。

## Triage（优先级与决策）

| 优先级 | 问题 | 处置 |
|---|---|---|
| P1-① | ffi_node_new：out NULL 检查在句柄入表后，早退泄漏 | failing test → 修复 |
| P1-② | blockstream.rs send/recv/recv_file 三处同型：先消费会话+入任务表、后查 out_job | failing test → 修复（一次修三处） |
| P1-③ | ffi_registry_register_cast 重名错误吞成 -1，违背 fabric.h 正数段契约 | failing test → 修复 |
| P1-④ | ffi_cast_watch：先插 slot 后注册泵，推送失败泄漏 slot + 孤儿泵 | 结构性重排（见"无 failing test"） |
| P2 | auth.rs 五处持 allow_view 写锁做序列化+fs::write，阻塞读路径 | 行为不变重构（见"无 failing test"） |
| P3-① | relay 4Mbps 限速未落地 | **用户确认方案 A**：libp2p-relay 0.22 无带宽速率字段，max_circuit_bytes 总量上限近似 |
| P3-② | tun up CLI 入口缺失 | spec §9 命令树补全，feature=tun 门控 |
| P4 | 重复代码聚合（6 处清单） | dev-fix 禁止夹带 refactor → 移交用户 |

## Root cause

- ①②：`boundary` 闭包开头先执行 `HANDLES.insert(...)` / 会话消费 + 任务入表，out 参数检查（`out.is_null()` / `out_job.is_null()`）放在闭包尾部。早退分支（BAD_ARGS）已产生不可回收的表条目/已消费会话。
- ③：`HANDLES.registry_register(registry, cast)` 的 `FabricError::RegistryDuplicate` 被 `map_err(|_| FFI_ERR_BAD_HANDLE)` 吞掉；fabric.h 契约为注册表错误返回正数段错误码（RegistryDuplicate → fabric_err → 1）。
- ④：`ffi_cast_watch` 先 slot insert 再 `cast_hub_push_pump`；push 失败时 slot 残留（悬垂句柄）且泵任务已在跑（孤儿泵）。修复 = 重排为"先注册泵、成功后再插 slot"，失败路径 `stop2.notify_one()` 通知泵退出。
- ⑤：写锁临界区内执行 `AllowFileGate::to_toml(&..)`（全量序列化）+ `std::fs::write`（磁盘 IO），期间所有 `allow_view()` 读路径（授权判定）阻塞。
- ⑥：审查建议 `max_bytes_per_sec` 基于 libp2p-relay 旧 API 认知；0.22.0 Config 实际无该字段，仅 `max_circuit_bytes`（每电路累计字节上限，默认 128KiB——本身即隐患：正常流量下电路过早断开）。经 AskUserQuestion 用户确认方案 A：`max_circuit_bytes = 3_600_000_000`（4Mbps × 2h ≈ 总量近似防"免费隧道"），注释同步修正口径。
- ⑦：TunMesh 库面已实现（M3 交付），CLI 命令树 tun 行未落地。

## Red → Green 证据

- P1-①②③：修复前 3 次运行 RED（5 failed：node_new_null_out、blockstream×3、register_cast_duplicate）→ 修复后 3 次连续 GREEN（7 passed）。测试并行共享 HANDLES 全局表，污染计数 → handle.rs 加 `#[cfg(test)] TEST_GUARD: Mutex<()>` 串行化。
- P2：auth 模块 44 passed 全绿（含顺带修复的死测试 grant_brief_for_filters_by_peer_and_carries_first_use——bf50a58 引入时 filter 与断言即矛盾，属引入即败；三处断言修正：残留目录清理 / 通配计数 1→2 / req 补 params 使精确条目记账）。
- P3-②：`cargo build -p fabric-cli --features tun` 与无 feature 均通过。
- 全仓：cargo test 除 expired_token_revokes_grant 外全绿；该失败为既有 flaky（测试注释记载 2026-11-29 加固史：workspace 并行高负载下 5s TTL 窗口偶发建连超时；单跑 5.4s GREEN）。

## 无 reliably failing test 说明（P1-④ / P2）

- P1-④：泄漏路径为 `cast_hub_push_pump` 失败竞态，单线程同步测试不可达（hub 不会在注册瞬间释放）；以结构性重排从根上消除竞态窗口，而非依赖竞态复现测试。
- P2：行为不变的性能重构（锁外落盘），无可观测行为差异可断言；以现有 auth 测试集（44 passed）守护回归。

## Files changed（10 个，未提交）

- crates/fabric-ffi/src/handle.rs：cfg(test) len() + TEST_GUARD
- crates/fabric-ffi/src/node.rs：out 检查前置 + tests（null_out 泄漏）
- crates/fabric-ffi/src/blockstream.rs：三处 out_job 检查前置 + tests×3
- crates/fabric-ffi/src/cast.rs：正数段传播 + watch 重排 + tests（重名 fabric 码）
- crates/fabric-node/src/auth.rs：五处锁外落盘 + persist_allow + 死测试修复
- crates/fabric-node/src/behaviour.rs：relay max_circuit_bytes + 注释口径修正
- crates/fabric-tun/src/device.rs：wait_termination 加 pub
- cli/Cargo.toml + cli/src/lib.rs：tun feature + tun up 子命令（parse_hex32 / tun_up / 单一停机路径）

## 遗留（移交用户决策）

P4 重复代码聚合清单：allowfile.rs 匹配谓词×3、blockstream.rs abort-select×3、socks.rs/tcp.rs open() 同构、runtime.rs echo_pipe/transport_stream_pipe 逐行相同+簿记四连、cli/lib.rs 装配 28 行×4、FFI 回调泵同形×5。git 提交由用户决策。
