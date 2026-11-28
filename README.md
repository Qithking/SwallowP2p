# SwallowP2p

端到端通信 —— 端间通信协议转换共享基座（PeerFabric）的实现仓库。

> 文档权威：`docs/端间通信协议转换共享基座（PeerFabric）/`（需求 PFR · 架构 PFA · 机制 PF · 审查 PFRV）。
> 红线：授权中立（一切准入经 Gate，未注册 Gate 默认拒绝）· 反向依赖禁止（fabric-* 不得依赖 peercap-*）· 协议命名权 · 不使用 WebView 系结构 · 默认拒绝内置。

## 仓库结构（PFA 1.4）

```text
crates/
├─ fabric-node       连接域（libp2p Swarm 唯一持有者：mDNS/rendezvous/DHT/autonat/dcutr/relay）
├─ fabric-convert    会话域 + 转换域（统一帧/背压/违规治理/未认证预算/Converter 注册表/Gate）
├─ fabric-tun        TunIp 域（稳定 IP 映射 + TUN 设备面，feature=device 门控）
└─ fabric            facade（上层唯一消费面，重导出公开类型）
cli/                 fabric 单二进制（id/discover/allow/tunnel/gw/status/relay run/serve）
deploy/              systemd unit 等部署物
examples/            fabric.toml / allow.toml 示例
```

## 当前进度：M3（M1 连接域 + M2 传输类转换器 + M3 应用类转换器全量交付）

| 里程碑交付（PFA 8.1） | 状态 |
| -- | -- |
| M1 fabric-node：QUIC+TCP 双栈 4001 / 三级发现 / 连接状态机 / EventStream | ✅ |
| M1 fabric-convert 骨架：帧 / 背压 / 违规治理 / 未认证预算 / Gate / 注册表 | ✅ |
| M1 CLI + serve 最小集 + systemd unit + 优雅停机 | ✅ |
| M2 传输类转换器：tcp / udp / uds / serial（feature 门控）+ tunnel open 扩展 | ✅ |
| M3 BlockStream：块传输 + ACK 窗口 + 断点续传（PF 6.7） | ✅ |
| M3 HttpGw：反向代理 + 头剥离 + SSRF 三件套（PF 6.8） | ✅ |
| M3 MqttGw：client_id 改写 + 双白名单（PF 6.9） | ✅ |
| M3 StreamCast：provide/watch + fan-out（PF 6.12） | ✅ |
| M3 UsbTap：feature=usb 默认关（PF 6.13） | ✅ |
| M3 TunIp：fabric-tun crate + 稳定 IP 映射（PF 6.10） | ✅ |
| M3 cli gw http / gw mqtt（PF 9 章命令树） | ✅ |
| 绑定包 fabric_flutter | ⏳ 后续版本 |

## 快速开始

```bash
cargo build --release

# 1) 生成身份（Ed25519，打印 PeerId）
./target/release/fabric id init

# 2) 启动常驻共享节点（一份配置拉起连接域 + 共享面 + 可选服务角色）
./target/release/fabric serve --config examples/fabric.toml

# 3) 机器可读状态
./target/release/fabric status --json

# 4) 远程端口镜像（Gate 白名单内）
./target/release/fabric tunnel open 15222 --via <对端 PeerId> --proto tcp --target 127.0.0.1:22

# 5) 自建 relay / rendezvous 服务角色
./target/release/fabric relay run --config examples/fabric.toml

# 6) 端侧网关（M3）：HTTP 反向代理 / MQTT broker 受控访问（PF 9 章命令树）
./target/release/fabric gw http --base http://127.0.0.1:8123 --allow "GET /api/*" --for <对端 PeerId>
./target/release/fabric gw mqtt --broker 127.0.0.1:1883 --sub "home/+/state" --for <对端 PeerId>
```

测试：

```bash
cargo test --workspace          # 110 全绿：M1 验收（AC-M1-02/03 帧契约/背压/注册表）+ M2 传输类 + M3 六模块单测
cargo test -p fabric-node       # 两节点 loopback + M3 三协议全链路验收（httpapi/mqtt/cast 经 builtin）
```

## M1 验收标准对照（PFR 14.1）

| 编号 | 场景 | 本仓库核验 |
| -- | -- | -- |
| AC-M1-01 | 两台真机跨 NAT 加密连接互发 echo 流 | `fabric-node` 集成测试（loopback QUIC 缩减版）+ 真机用 `serve`/`tunnel open` |
| AC-M1-02 | 未认证流量洪水超 64 KiB / 8 帧预算 → 断连（NET-003） | `fabric-convert` 单测（预算状态机） |
| AC-M1-03 | 无 Gate 一切共享被拒 | `fabric-convert` 单测（DefaultDenyGate） |
| AC-M1-04★ | serve 一份配置启动全部角色 | `fabric serve` |
| AC-M1-05★ | systemd 拉起即用 | `deploy/systemd/fabric.service` |
| AC-M1-06★ | SIGTERM 优雅停机无残留 | `serve` 信号处理 → 排空 → exit 0 |
| AC-M1-07★ | 五端交叉编译 CI 全绿 | CI 待接入（本仓库骨架阶段） |
