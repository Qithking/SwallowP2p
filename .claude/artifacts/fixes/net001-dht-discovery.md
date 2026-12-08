# Fix: NET-001 双端联网却报「未发现设备」——DHT 发现链三重根因

- **Bug slug**: net001-dht-discovery
- **Mode**: --deep（跨系统跨 host：macOS ↔ Windows，两端均可连互联网）
- **Status**: FIXED & VERIFIED（双机实测待用户部署 Windows 新构建后进行）
- **Date**: 2026-12-08

## Triage

- **Symptom**: 连接失败[NET-001]未发现设备 302-2344d732ca3，提示「对端可能未运行，或两端均无法接入发现网络(局域网广播/公共DHT)」——与实际不符：两端均可连互联网，一端 macOS 一端 Windows。
- **Expected**: 局域网不通时经公共 DHT 发布/查询发现对端 → dcutr 打洞 → relay 兜底。
- **Repro 起点**: 跨网段（非同 LAN）两端 connect。
- **Environment**: fabric-node（基座 Rust，libp2p 0.57.1）+ 绑定层 FFI；官方 bootstrap.libp2p.io。
- **First seen**: 上一轮实施发现降级链（spec §9）后首次跨网段实测。
- **Severity**: 阻塞（跨网段核心能力瘫痪）。

## Reproduce（failing test）

两层 failing test：

1. **守卫测试**（防 PeerId 常量回归）：`cargo test -p fabric-node --lib builtin_bootstrap` —— RED（旧常量错值 panic「缺权威 PeerId」）→ GREEN（换权威值）→ RED（临时改回错值复跑 FAILED）三步循环完成，证明测试真抓 bug。
2. **竞争窗口测试**：绑定层 `cargo test ac4_group_admin_then_member_face` —— 无插桩版 3/3 FAIL（修复前）→ 修复后 5/5 PASS（含两次全新编译扰动）。

cli 实验复现（/tmp/fabtest/c/fabric.toml，dht:true）：
- 修复前 serve.log：4 节点 `No Matching Records Found` → `quorum failed; needed 1 peers` → 路由表恒空。
- rsa 修复后：握手报 `Invalid public key: cargo feature 'rsa' is not enabled`（TCP 4001 可达性已用 nc 验证排除网络因素）。

## Hypotheses（--deep 跨维度）

| # | 假设 | 维度 | prior | 结论 |
|---|---|---|---|---|
| H1 | 内置 bootstrap/relay PeerId 常量前缀对后缀错 → dnsaddr 按 /p2p 段过滤 TXT 无匹配 → 4 节点全失败 | 代码逻辑 | 70% | **confirmed**（dig TXT 实测权威值 vs 常量比对 + serve 日志 No Matching Records） |
| H2 | 启动即 publish 路由表空 → quorum failed → 30min 无重试空窗 | 并发/时序 | 60% | **confirmed**（NewListenAddr 发布早于 identify 喂表） |
| H3 | 本机网络无法接入发现网络 | 环境 | 30% | **eliminated**（dig TXT 正常 + nc TCP 4001 实测 succeeded） |
| H4 | Windows 端旧构建 | 环境 | 40% | **pending**（需双端部署新构建后实测消解） |
| H5 | 官方 bootstrap 节点为 RSA 身份密钥（Qm 前缀），libp2p 未启用 rsa feature 无法解码对端公钥 | 环境/依赖 | —（诊断中新发现） | **confirmed**（serve 日志 `Invalid public key: feature 'rsa' is not enabled`） |
| H6 | 绑定层 ac4 失败由 DHT 引入（dht:false 实验 PASS） | 并发/时序 | —（诊断中新发现） | **confirmed 但机制修正**：dht 只是调度扰动，真根因 H7 |
| H7 | `reload_tokens` 文件读在锁外 → 与签发中间态落盘竞争，等锁后覆盖内存抹掉最终写 | 并发/时序 | —（插桩锁定） | **confirmed**（bug-net001 插桩直接观测：reload 读到 v1 roles=0 → 覆盖；文件最终为 v2 role="member" 而内存 false） |

## Root cause

NET-001 主链（三重）：

1. **H1 PeerId 常量错**：`DEFAULT_DHT_BOOTSTRAP`/`DEFAULT_RELAY_ADDRS` 写的是「前缀对后缀错」的伪 PeerId。dnsaddr 拨号按 multiaddr `/p2p` 段过滤 TXT 结果，ID 错一格即全失败 → 引导链瘫痪。
2. **H5 rsa feature 缺失**：官方四节点 PeerId 均为 RSA 密钥派生（Qm 前缀）；libp2p workspace features 未含 `rsa`，noise/QUIC 握手解码对端 RSA 公钥失败（TCP 4001 网络层可达，`nc` 已验证）→ 即便 ID 正确也握手全败。
3. **H2 发布时序缺陷**：启动时 NewListenAddr 触发的自发布早于 kad 喂表（路由表空 → quorum failed），且 publish_tick 30min 才重试 → 跨网段对端无法在 DHT 中查到本节点。

诊断途中暴露的相邻缺陷（同进程信号，已一并修复）：

4. **H7 reload 竞争窗口**：`Auth::reload_tokens` 的 `TokenStore::load`（文件读）在 tokens 锁外执行；token 签发持锁期间先落盘中间态（组记录 role 未置位），sweep tick（tokio interval 首个 tick 立即）的 reload 锁外读到中间态文件、等锁后覆盖内存，抹掉签发最终写 → 内存与文件永久不一致。dht:true 仅是调度扰动放大器。

## Fix（外科手术式，4 处）

1. `crates/fabric-node/src/config.rs`：两常量换 `_dnsaddr.bootstrap.libp2p.io` TXT 实测权威 PeerId（sv15/ny5/am6/sg1 四节点）+ 新增守卫测试 `builtin_bootstrap_pins_official_peer_ids` 防篡改。
2. `Cargo.toml`：libp2p features 增 `rsa`（注释说明官方 bootstrap 为 RSA 身份）。
3. `crates/fabric-node/src/runtime.rs`：identify 收到引导节点协商通过后（`kad.bootstrap()` Ok 分支）立即 `publish_self_record`（bootstrapped 标志保证只补发一次），消除 30min 发布空窗。
4. `crates/fabric-node/src/auth.rs`：`reload_tokens` 全程持锁（文件读+内存覆盖原子化），注释记录竞争机理。

## Verification

- red→green→red：守卫测试 RED（错值 FAILED）→ GREEN（权威值 ok）→ RED（改回错值 FAILED）；ac4 无插桩 3/3 FAIL → 修复后 5/5 PASS（回退复验因 race 窗口概率性未稳定复现，机制证据以 bug-net001 插桩观测为准）。
- cli 实验：serve（dht:true）后 `No Matching Records` 0 次；4 官方节点 identify 全部协商通过（agent_version=kubo/0.43.2/bootstrap.ipni.io）；`DHT 首次 bootstrap 已发起` + 补发布发起后 0 次 quorum failed；kad bootstrap 完成（remaining 12→10）；路由表吸入全网 kubo 节点。
- 全量回归：基座 `cargo test --workspace` 47 组 ok / 0 failed；绑定层 `cargo test` 14 组 ok / 0 failed；`flutter analyze` 0 error/warning（19 info 均为既有 deprecation 提示）。
- 打点清理：`grep -rn bug-net001 crates/` 0 命中；测试插桩已还原。

## Pattern analysis（同类隐患，待用户决策）

- `Auth::reload_allow`（auth.rs L712）与 reload_tokens 同模式锁外读——allow.toml 的运行态写与 CLI 感知重读存在同窗口竞争。未修（非本次 bug 路径），建议后续统一为锁内读。
- grep 仓库「凭记忆写地址/ID 常量」：仅本次两常量，无其他命中。

## 部署注意

- 双端均需部署含本修复的新构建（Windows 端需重新构建/替换）。
- relay 兜底（dcutr/circuit）可用性依赖公共 relay hop 服务，官方节点是否提供 hop 仍需双机实测观测。
- 大陆网络对官方 bootstrap 的可达性存在不确定性（DNS 正常但节点 IP 可能有波动），fabric.toml [discovery] dht_bootstrap 保留覆盖机制。
