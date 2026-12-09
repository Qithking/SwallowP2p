# SwallowP2p

端到端通信 —— 端间通信协议转换共享基座（PeerFabric）的实现仓库。

> 文档权威：`docs/端间通信协议转换共享基座（PeerFabric）/`（需求 PFR · 架构 PFA · 机制 PF · 审查 PFRV）。
> 红线：授权中立（一切准入经 Gate，未注册 Gate 默认拒绝）· 反向依赖禁止（fabric-* 不得依赖 peercap-*）· 协议命名权 · 不使用 WebView 系结构 · 默认拒绝内置。

## 逻辑业务架构

PeerFabric 是端间通信协议转换共享基座：两端各跑一个 fabric 节点（fabric-node 连接域 + fabric-convert 会话/转换域），一切跨机流量经加密连接与 Gate 准入，由转换器落到目标协议。本机应用 → 镜像端口 → 消费端会话域 ==加密子流==> 提供端会话域 → auth → Gate → 转换器 → 上游目标 的数据主线见下图。

```mermaid
flowchart LR
    subgraph consumer["消费端（本机）"]
        APP["本机应用<br/>ssh · nc · dig · docker"] --> MIRROR["CLI 镜像端口<br/>tunnel open（仅绑 127.0.0.1）"]
        MIRROR --> S1["会话域<br/>统一帧 · 背压 · 违规治理 · 预算"]
    end

    subgraph provider["提供端（目标机）"]
        S2["会话域<br/>统一帧 · 背压 · 违规治理 · 预算"] --> AUTH["auth 口令认证<br/>/peercap/auth/1.0.0"]
        AUTH --> GATE["Gate 准入（默认拒绝）<br/>allow.toml 白名单 · 预算 · 周期复核"]
        GATE --> CONV["转换器<br/>tcp · udp · uds · serial · echo · socks<br/>httpapi · mqtt · cast · blockstream · print"]
        CONV --> UP["上游目标<br/>网关本机/内网出站"]
    end

    RDV["rendezvous 登记点<br/>地址租约 2h · 30min 续租"]
    RELAY["relay 中继<br/>NAT 回退 · 只转发密文"]

    S1 ==>|"加密子流：QUIC+TLS1.3 优先 / TCP+Noise 兼容"| S2
    S1 -.->|"三级发现：① mDNS（局域网）② rendezvous（跨网段）"| RDV
    S1 -.->|"③ relay 中继（UDP 被封锁/NAT 回退）"| RELAY
    RELAY ==>|"密文电路（端到端加密不因中继降级）"| S2
```

分层职责：

| 层 | 承担者 | 职责 |
| -- | -- | -- |
| 接入面 | CLI 镜像端口 / gw SDK | 本机应用原生协议接入（镜像仅绑 127.0.0.1，不出机器） |
| 连接域 | fabric-node | libp2p Swarm 唯一持有者：三级发现、QUIC/TCP 双栈加密、relay 回退、连接状态机 |
| 会话/转换域 | fabric-convert | 统一帧编解码、背压、违规治理（累计 3 次断连）、未认证预算；十一类转换器落到目标协议 |
| 准入面 | auth + Gate | 口令认证（/peercap/auth/1.0.0）→ Gate 白名单/预算/周期复核，默认拒绝 |
| 管理面 | IPC（UDS） | serve 经 `~/.fabric/ipc.sock` 暴露 status/peers 只读快照 |

一次隧道会话的业务时序（tunnel open 为例）：

```mermaid
sequenceDiagram
    autonumber
    participant APP as 本机应用
    participant B as 消费端 CLI
    participant A as 提供端节点
    participant R as rendezvous/relay（可选）

    B->>R: 登记地址 / 取目标地址（租约 2h，30min 续租）
    B->>A: 拨号：QUIC+TLS1.3 优先，TCP+Noise 兼容；NAT 场景经 relay 密文电路
    B->>A: auth 子流：短 id + 口令（仅经加密子流传输）
    A-->>B: ok（失败 AUTH-001/002/003，限速 5 次/min 封 10min）
    B->>A: open 信封：协议全名 + target + 会话元数据（10s 超时）
    A->>A: Gate 准入：白名单 → 未认证预算 → Pending 挂起（60s 超时拒绝）
    A->>A: 转换器连接上游目标（网关本机/内网出站）
    loop 数据搬运
        APP->>B: 原生协议流量
        B->>A: 统一帧 DATA/PING/EOM（背压 + 违规治理）
        A-->>B: 上游响应帧
    end
    B->>A: CLOSE（客户端关监听 / 优雅停机）
    A->>A: 会话清理：预算归还、violation 台账、sessions 归零
```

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

## 当前进度：M6（M1~M3 全量交付 + M4 稳定性/验收前置 + M5 组协调 + M6 B3 轻项：ssh 授权语义与打印共享）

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
| M4 稳定性与验收前置：回环 soak / kill -9 恢复 / 帧吞吐基线入库（环境类实机与绑定包延后） | ✅ |
| M5 组协调协议：/peercap/group/1.0.0 动作集 + 组权限池（双有效期×revision）+ 组命令族 9 条 + 使用统计三视图 + mDNS 默认关（PF v1.4） | ✅ |
| M6 ssh 授权语义（tcp 端口特例承载映射）+ 打印转换器 /peercap/print/1.0.0 + cli print 命令族（PF v1.5） | ✅ |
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

# 7) 对端流量代理（v1.3 / PF 6.13）：经对端出站访问其可达的动态目标
./target/release/fabric tunnel open 1080 --via <对端 PeerId> --proto socks
curl --socks5-hostname 127.0.0.1:1080 http://10.0.0.5:8123/api/status
```

## fabric CLI 使用手册

下文以 `fabric` 指代 `./target/release/fabric`，命令与参数口径以 `cli/src/lib.rs` 命令树为准（可用 `fabric <命令> --help` 现场核对）。

### 命令总览

| 命令 | 作用 | 典型角色 |
| -- | -- | -- |
| `id init` | 生成/展示 Ed25519 身份（PeerId + ShortId） | 所有节点 |
| `token create/list/revoke` | 服务端口令签发/列出/撤销（PF 4.6.3；组口令随 group create/rotate 签发） | 服务端 |
| `peer add/list/rm` | 发起端持久目标表（写 fabric.toml `[[peer]]`，PF 4.6.4） | 消费端 |
| `group create/join/grant/revoke/pool/members/remove/leave/rotate/usage` | 组协调命令族：建组入组 / 授权回收 / 池与成员视图 / 移除退出 / 口令轮换 / 使用统计（M5，PF v1.4） | 组管理员/成员 |
| `discover` | 三级发现快照（mDNS / rendezvous / DHT） | 联调 |
| `allow add/list` | 本地 Gate 白名单（allow.toml，FR-GATE-06；M5 双有效期 usage_ttl/share_ttl + renew 续期） | 服务端 |
| `tunnel open` | 远程端口镜像（echo/tcp/udp/uds/serial，含 ssh 授权语义 v1.5）+ 对端流量代理（socks，v1.3） | 消费端常驻 |
| `gw http` / `gw mqtt` | HTTP / MQTT 端侧网关（PF 6.8 / 6.9） | 提供端常驻 |
| `print list/submit/status` | 打印共享客户端：枚举可见打印机 / 提交任务 / 查询进度（M6，PF v1.5 §6.15） | 消费端 |
| `serve` | 声明式常驻：一份配置拉起全部角色（FR-SRV-01） | 服务端常驻 |
| `relay run` | 自建 relay + rendezvous 服务角色（PF 4.4） | 服务端常驻 |
| `status` / `peers` | 本地状态快照 / 连接查询（IPC 实时，PF 4.6.6） | 查询 |

### 全局约定

- 缺省目录 `~/.fabric/`：`ed25519.key`（身份私钥）、`tokens.toml`（口令哈希）、`grants.toml`（已授权会话）、`allow.toml`（Gate 白名单缺省路径）、`group_pool.toml`（组权限池，[group] role 开启时）、`usage/`（使用统计滚动日志）、`ipc.sock`（serve 查询 IPC）、`runtime.json`（运行态快照，诊断口径）。
- 敏感文件（密钥/口令/目标表/授权）落盘一律收紧为 0600。
- 默认拒绝（FR-GATE-02）：未配置白名单且无口令授权时，一切共享请求被拒。
- 对端地址为 multiaddr 且须携带 `/p2p/<PeerId>` 段；优先用 `discover` 输出取材。
- `Ctrl-C` / `SIGTERM` 对所有常驻命令均为优雅停机（排空后 exit 0，FR-SRV-03）。

### id init —— 身份初始化

```bash
fabric id init [--key-file <路径>]
```

| 参数 | 说明 | 缺省 |
| -- | -- | -- |
| `--key-file` | 身份私钥路径 | `~/.fabric/ed25519.key` |

输出（密钥已存在则展示现有身份，不会覆盖）：

```text
PeerId: 12D3KooW…
ShortId: a1b2c3d4e5f60708
KeyFile: /home/user/.fabric/ed25519.key
```

ShortId 为 16 位十六进制，是 `[[peer]]` 目标表与连接认证的比对键；allow.toml 则使用完整 PeerId。

### token —— 服务端口令（服务端）

服务端签发口令，发起端持明文连接。哈希落盘 `[auth].tokens_file`（缺省 `~/.fabric/tokens.toml`），明文仅在签发时输出一次。

```bash
fabric token create [--name <备注>] [--fixed] [--ttl <时长>] [--config fabric.toml]
fabric token list   [--config fabric.toml]
fabric token revoke <id> [--config fabric.toml]
```

| 参数 | 说明 | 缺省 |
| -- | -- | -- |
| `--name` | 备注名 | 空 |
| `--fixed` | 固定口令（不过期）；与 `--ttl` 互斥语义，fixed 优先 | 临时口令 |
| `--ttl` | 有效期：`24h` / `30m` / `30s` / 纯数字秒 | `24h` |
| `--config` | fabric.toml 路径（读 `[auth].tokens_file`） | `fabric.toml` |

```text
$ fabric token create --name laptop
口令已签发：id=1
明文口令（仅此一次，妥善保存）：<明文>
类型：临时口令，expires_at=1764300000
```

`token revoke` 撤销后，服务端已授权对端连带撤销并断连。

### peer —— 持久目标表（消费端）

```bash
fabric peer add <multiaddr> --id <短id> --token <明文> [--name <备注>] [--config fabric.toml]
fabric peer list [--config fabric.toml]
fabric peer rm <短id> [--config fabric.toml]
```

| 参数 | 说明 | 缺省 |
| -- | -- | -- |
| multiaddr（位置参数） | 对端地址，须含 `/p2p/` 段 | 必填 |
| `--id` | 对端短 id（16 hex，服务端 `id init` 输出） | 必填 |
| `--token` | 口令明文（服务端 `token create` 输出） | 必填 |
| `--name` | 备注名 | 空 |

同短 id 重复 `add` 为覆盖更新（幂等登记）；写入 fabric.toml `[[peer]]` 并收紧 0600。

### discover —— 发现对端

```bash
fabric discover [--config fabric.toml] [--timeout 10]
```

| 参数 | 说明 | 缺省 |
| -- | -- | -- |
| `--config` | fabric.toml（`[discovery]` 生效） | 无配置 = 默认参数（mDNS 默认关，显式开启生效） |
| `--timeout` | 发现等待秒数 | 10 |

输出本端 PeerId、监听地址与发现的对端地址列表（`tunnel open --via` 取材于此）。

### allow —— Gate 白名单（服务端）

```bash
fabric allow add <PeerId> [--proto <协议名>] [--target <资源模式>] [--file allow.toml]
fabric allow list [--file allow.toml]
```

| 参数 | 说明 | 缺省 |
| -- | -- | -- |
| PeerId（位置参数） | 授权对端完整 PeerId | 必填 |
| `--proto` | 协议全名（见下表）或 `*`；Gate 精确匹配，短名（如 tcp/socks）不会命中 | `*` |
| `--target` | 资源模式（`*` 单段通配） | `*` |
| `--file` | allow.toml 路径 | 当前目录 `allow.toml` |

> 注意：`allow add` 缺省写当前目录 `allow.toml`，而 serve 未配置 `[gate].allow_file` 时读 `~/.fabric/allow.toml`。示例统一在 fabric.toml 中显式指定 `[gate].allow_file`，并让 `--file` 指向同一路径。

内建协议名与 `tunnel --proto` 对应：

| proto | 协议名 | proto | 协议名 |
| -- | -- | -- | -- |
| echo | `/peercap/echo/1.0.0` | uds | `/peercap/uds/1.0.0` |
| tcp | `/peercap/tcp/1.0.0` | serial | `/peercap/serial/1.0.0` |
| udp | `/peercap/udp/1.0.0` | socks | `/peercap/socks/1.0.0`（v1.3 对端流量代理） |
| ssh | `/peercap/tcp/1.0.0`（v1.5 授权语义别名，承载映射见 PF 附录B） | print | `/peercap/print/1.0.0`（v1.5 打印共享） |
| | | httpapi / mqtt / cast | `/peercap/httpapi/1.0.0` 等 |

allow.toml 格式（`[[allow]]` 数组，未列出的一律拒绝）：

```toml
[[allow]]
peer = "12D3KooW…"
proto = "/peercap/tcp/1.0.0"
target = "127.0.0.1:22"
```

### tunnel open —— 远程端口镜像（消费端）

```bash
fabric tunnel open <local_port> --via <multiaddr> [--proto echo] [--target <资源>] \
    [--timeout 20] [--key-file <路径>] [--id <短id> --token <明文>] [--config fabric.toml]
```

| 参数 | 说明 | 缺省 |
| -- | -- | -- |
| local_port（位置参数） | 本机镜像监听端口（仅绑 127.0.0.1，FR-GATE-05） | 必填 |
| `--via`（别名 `--addr`） | 对端 multiaddr（须含 `/p2p/` 段） | 必填 |
| `--proto` | echo / tcp / udp / uds / serial / socks（v1.3） | echo |
| `--target` | 资源目标，须在对端白名单内 | 必填（echo / socks 除外） |
| `--timeout` | 子流建连超时（秒） | 20 |
| `--key-file` | 本端身份密钥（多实例时各自指定） | `~/.fabric/ed25519.key` |
| `--id` / `--token` | 临时凭据直传（须成对提供），仅内存登记不落盘（PF 4.6.4） | 缺省读 `[[peer]]` |
| `--config` | fabric.toml（`[[peer]]` 目标表 + `[discovery]`） | `fabric.toml` |

proto × target 对照：

| proto | target 格式 | 示例 |
| -- | -- | -- |
| echo | 忽略（联调回环） | — |
| tcp | host:port | `127.0.0.1:22` |
| udp | host:port | `127.0.0.1:53` |
| uds | socket 路径 | `/var/run/docker.sock` |
| serial | 路径[@波特率] | `/dev/ttyUSB0@115200` |
| socks | 忽略（目标由 SOCKS5 客户端 CONNECT 动态决定） | — |

凭据来源三选一：`--id`+`--token` 成对直传（不落盘）＞ fabric.toml `[[peer]]` 按短 id 匹配 ＞ 无凭据（由对端 Gate 裁决）。隧道客户端强制关闭自身监听传输（quic_port = tcp_port = 0），保持纯消费形态。

#### 对端流量代理（`--proto socks`，v1.3 / PF 6.13）

端 A 连接端 C 并获代理授权后，端 A 可走端 C 的出站流量访问端 C 可达的**动态目标**（RFC 1928 SOCKS5 子集：无认证 + 仅 CONNECT，IPv4/域名/IPv6）。每个 SOCKS5 CONNECT 对应一条 `/peercap/socks/1.0.0` 加密子流。

提供端（端 C）授权——代理权限独立授权，与端口镜像（proto tcp）分开。注意：`allow add --proto` 取协议全名或 `*`（Gate 精确匹配，短名会全拒）；短名 `socks` 仅用于 `tunnel open`：

```bash
fabric allow add <端A的PeerId> --proto /peercap/socks/1.0.0 --target "127.0.0.1:*" --file ~/.fabric/allow.toml
# --target 为单星通配（如 10.0.0.* / *）；默认拒绝，未授权目标回 05 02 且端 C 零出站连接
```

消费端（端 A）拉起本地 SOCKS5 监听（仅绑 127.0.0.1）：

```bash
fabric tunnel open 1080 --via <端C multiaddr> --proto socks
```

之后任意 SOCKS5 客户端即可经端 C 出站（SOCKS5 reply：05 00 成功 / 05 01 失败 / 05 02 被规则拒绝）：

```bash
curl --socks5-hostname 127.0.0.1:1080 http://10.0.0.5:8123/api/status
```

serve 声明式同口径（[[tunnel]]）：`proto = "socks"` 且不填 target。

### gw —— 端侧网关（提供端）

#### gw http：HTTP 反向代理

```bash
fabric gw http --base <http://host:port> --allow <路径模板>… [--for <PeerId>]… [--config fabric.toml]
```

| 参数 | 说明 | 缺省 |
| -- | -- | -- |
| `--base` | 上游 base URL（仅 http://，构造期校验） | 必填 |
| `--allow` | 路径模板白名单，可多次；空 = 全拒 | — |
| `--for` | 授权对端 PeerId，可多次；缺省读 `[gate].allow_file` | — |
| `--config` | fabric.toml | `fabric.toml` |

ACL 规则（PF 6.8）：`"GET /api/*"` 的 METHOD 前缀仅作可读性标注，校验为路径维度；`*` 仅单段且仅末段。对端经 `/peercap/httpapi/1.0.0` 协议子流接入（消费端为上层 SDK/绑定形态）。

#### gw mqtt：MQTT broker 受控访问

```bash
fabric gw mqtt [--broker host:port] --sub <主题模式>… [--for <PeerId>]… [--config fabric.toml]
```

| 参数 | 说明 | 缺省 |
| -- | -- | -- |
| `--broker` | 真实 broker 地址 | `127.0.0.1:1883` |
| `--sub` | 订阅白名单（MQTT 通配语义，可多次）；空 = 全拒 | — |
| `--for` / `--config` | 同 gw http | — |

网关对连接做 client_id 改写防冲突（PF 6.9）；对端经 `/peercap/mqtt/1.0.0` 接入。

Gate 来源口径（gw 共通）：`--for` 显式列表（target 通配）优先；其次 config `[gate].allow_file`；两者都无则默认拒绝。

### serve —— 声明式常驻（FR-SRV-01）

```bash
fabric serve --config fabric.toml
```

一份配置拉起全部角色：连接域 + Gate + 内建转换器注册表 + `[[tunnel]]` 共享面；`[relay] role = true` 时随 serve 一并拉起 relay + rendezvous。完整配置参考见 examples/fabric.toml，全节示例：

```toml
[identity]
# 身份私钥；缺省 ~/.fabric/ed25519.key，缺省时首次启动生成
# key_file = "/var/lib/fabric/ed25519.key"

[listen]
quic_port = 4001    # 0 = 关闭 QUIC 传输
tcp_port = 4001     # 0 = 关闭 TCP 传输（双栈监听 FR-CONN-08）

[discovery]
mdns = true                     # L1 同网段发现（缺省关，显式开启生效；服务器形态建议保持关）
rendezvous = []                 # L2 登记点，如 ["relay.example.com:4001"]
dht = false                     # L3 Kademlia（默认关闭）
# relay 中继候选地址（空 = 使用内置公共中继列表 DEFAULT_RELAY_ADDRS）
# 自建 relay 时填写，如 ["/ip4/1.2.3.4/udp/4001/quic-v1/p2p/12D3KooW..."]
# relay_addrs = []

[gate]
# Gate 白名单；缺省 ~/.fabric/allow.toml（不存在 = 全拒）
allow_file = "allow.toml"

[relay]
role = false        # true：随 serve 拉起 relay + rendezvous（限额预设 2h / 4Mbps / 64 会话）

[auth]
# 口令哈希存储；缺省 ~/.fabric/tokens.toml（grants.toml 同目录）
# tokens_file = "/var/lib/fabric/tokens.toml"

# 组协调角色（M5 / PF v1.4）：随 serve 拉起 /peercap/group/1.0.0 协调协议
[group]
role = false                # true：本机为组管理员，创建者 = 管理员
# pool_file = "/var/lib/fabric/group_pool.toml"   # 组权限池（0600；缺省 ~/.fabric/group_pool.toml）

# 打印共享装配（M6 / PF v1.5 §4.5）：随 serve 注册 PrintGw（CUPS 后端，macOS/Linux）
[[print]]
rpm = 60                    # 单消费端每分钟任务上限（0 = 不限）

# 声明式隧道（serve 拉起镜像监听；addr 提示必填，缺省会跳过该隧道并告警）
[[tunnel]]
local_port = 15222
via = "12D3KooW…"                       # 对端 PeerId
proto = "tcp"                           # echo/tcp/udp/uds/serial/socks（v1.3）
target = "127.0.0.1:22"
addr = "/ip4/192.168.1.5/udp/4001/quic-v1/p2p/12D3KooW…"

# 对端流量代理（v1.3 / PF 6.13）：socks 无 target，目标由 SOCKS5 客户端 CONNECT 动态决定
[[tunnel]]
local_port = 1080
via = "12D3KooW…"
proto = "socks"
addr = "/ip4/192.168.1.5/udp/4001/quic-v1/p2p/12D3KooW…"

# 持久目标表（peer add 写入；口令明文，0600）
[[peer]]
id = "a1b2c3d4e5f60708"
addr = "/ip4/192.168.1.5/udp/4001/quic-v1/p2p/12D3KooW…"
token = "…"
name = "家里NAS"
```

### relay run —— 自建服务角色

```bash
fabric relay run --config relay.toml    # 子命令口径（推荐）
fabric relay --config relay.toml        # 旧口径兼容（等价直跑）
```

配置与 fabric.toml 同构，`[relay] role = true` 生效（命令行强制开启）。最小 relay.toml：

```toml
[listen]
quic_port = 4001
tcp_port = 4001

[relay]
role = true
```

自建 relay 启动后，获取其 PeerId（`fabric id init` 输出），在其他节点的 `fabric.toml` 中配置：

```toml
[discovery]
# 用户自定义 relay 优先使用；空 = 回落内置公共中继列表
relay_addrs = ["/ip4/服务器IP/udp/4001/quic-v1/p2p/<relay的PeerId>"]
```

> **优先级**：用户显式配置 `relay_addrs` > 内置公共中继列表 `DEFAULT_RELAY_ADDRS`。
> 未配置 relay_addrs 时，基座自动使用内置公共中继（libp2p 官方 bootstrap 节点，与 DHT 引导同列表；dnsaddr 自动解析实际地址）。
> Swallowdesk 应用在「设置 → 连接与发现 → 中继服务器」中提供 UI 配置入口（持久化到 `~/.fabric/relay.toml`，重启生效）。

### status / peers —— 状态查询

```bash
fabric status [--json] [--config fabric.toml]
fabric peers
```

- `status` 文本输出：`version` / `peer_id` / `listen`（quic/tcp/mdns/relay）/ `key_file`，以及 serve 行——IPC 实时（pid / peers / conn / sess）；serve 不在时以最近 runtime.json 快照作诊断提示（明确标注，不作存活依据）。
- `status --json` 探活形状（TC-F-AUTH-09）：`serve_alive`、`connections_active`、`sessions_active`、`peers` 数组（元素含 short_id / peer_id / direction / via_relay / sessions[{proto,direction,bytes_tx,bytes_rx}] / grant）。
- `peers`：IPC 实时连接查询（PF 4.6.6），打印 serve pid、每个对端的短 id / 方向 / 是否经 relay / 授权来源，及逐会话 proto / 方向 / tx / rx 水位；serve 未运行时明确报错。

### 典型场景

#### 场景一：同网段最小联调（echo 回环隧道）

```bash
# 机器 A（提供端）：初始化身份 → 白名单放行 B → 常驻
fabric id init                                  # 记录 PeerId（12D3KooWAAA…）
cat > fabric.toml <<'EOF'
[gate]
allow_file = "allow.toml"
[discovery]
mdns = true                     # 同网段示例显式开启 mDNS（缺省关）
EOF
fabric allow add 12D3KooWBBB… --proto /peercap/echo/1.0.0   # B 的 PeerId
fabric serve                                    # 同网段 mDNS 自动发现（本示例显式开启）

# 机器 B（消费端）：发现 A → 打开 echo 隧道
fabric id init                                  # 记录 PeerId（12D3KooWBBB…，给 A 配白名单）
fabric discover --timeout 10                    # 取 A 的 multiaddr
fabric tunnel open 9000 --via /ip4/192.168.1.5/udp/4001/quic-v1/p2p/12D3KooWAAA… --proto echo
# 另开终端：nc 127.0.0.1 9000，输入即回环
```

#### 场景二：跨网段 SSH 远程端口镜像（经 relay + 口令）

```bash
# 节点 R（公网可达）：relay + rendezvous
cat > relay.toml <<'EOF'
[listen]
quic_port = 4001
tcp_port = 4001
[relay]
role = true
EOF
fabric relay run --config relay.toml

# 机器 A（服务端，SSH 所在）：签发口令 → 白名单 → 常驻
fabric id init                                  # 记录 PeerId 与 ShortId
cat > fabric.toml <<'EOF'
[gate]
allow_file = "allow.toml"
[discovery]
mdns = false
rendezvous = ["relay.example.com:4001"]
EOF
fabric token create --name laptop               # 记录明文口令（仅此一次）
fabric allow add 12D3KooWBBB… --proto /peercap/tcp/1.0.0 --target 127.0.0.1:22
fabric serve --config fabric.toml

# 机器 B（消费端）：登记目标表（口令持久化）→ 隧道
fabric id init
fabric discover --config fabric.toml            # fabric.toml 的 rendezvous 同样指向 R，取 A 的 multiaddr
fabric peer add "/ip4/…/udp/4001/quic-v1/p2p/12D3KooWAAA…" \
    --id <A 的 ShortId> --token <明文口令> --name 办公室NAS
fabric tunnel open 15222 --via "/ip4/…/udp/4001/quic-v1/p2p/12D3KooWAAA…" --proto tcp --target 127.0.0.1:22
ssh -p 15222 user@127.0.0.1                     # 流量全程端到端加密
```

跨网段时 `--via` 地址以 `discover` 输出为准（经 relay 中转的地址含 `p2p-circuit` 段），两端 `[discovery].rendezvous` 均指向节点 R。

#### 场景三：UDP 服务隧道（DNS）

```bash
# 服务端 A：白名单放行 UDP 目标
fabric allow add 12D3KooWBBB… --proto /peercap/udp/1.0.0 --target 127.0.0.1:53
# 消费端 B：本地 1053/udp ⇄ A 的 53/udp（数据报镜像）
fabric tunnel open 1053 --via <A 的 multiaddr> --proto udp --target 127.0.0.1:53
dig @127.0.0.1 -p 1053 example.com
```

#### 场景四：串口 / Unix socket 隧道

```bash
# 串口透传（波特率跟在路径后 @ 连接）
fabric allow add 12D3KooWBBB… --proto /peercap/serial/1.0.0 --target "/dev/ttyUSB0@115200"
fabric tunnel open 8888 --via <A 的 multiaddr> --proto serial --target "/dev/ttyUSB0@115200"

# UDS：远程访问 docker.sock
fabric allow add 12D3KooWBBB… --proto /peercap/uds/1.0.0 --target /var/run/docker.sock
fabric tunnel open 2375 --via <A 的 multiaddr> --proto uds --target /var/run/docker.sock
docker -H tcp://127.0.0.1:2375 ps
```

#### 场景五：HTTP 网关（把本机 HTTP 服务受控暴露给对端）

```bash
# 提供端（本机已有 http://127.0.0.1:8123）：路径模板白名单 + 指定授权对端
fabric gw http --base http://127.0.0.1:8123 \
    --allow "GET /api/*" --allow "POST /api/submit" \
    --for 12D3KooWBBB…
# 不传 --for 时读 fabric.toml [gate].allow_file；两者都无则默认拒绝
```

#### 场景六：MQTT 网关（受控访问本机 broker）

```bash
fabric gw mqtt --broker 127.0.0.1:1883 \
    --sub "home/+/state" --sub "home/sensor1/#" \
    --for 12D3KooWBBB…
# 订阅白名单为 MQTT 通配语义（+ 单层 / # 多层）；空 --sub = 全拒
```

#### 场景七：对端流量代理（SOCKS5 经对端出站，v1.3 / PF 6.13）

```bash
# 机器 A（提供端，可直达内网资源）：授权代理（独立于端口镜像授权，单星通配限定可达域）
fabric id init                                  # 记录 PeerId（12D3KooWAAA…）
cat > fabric.toml <<'EOF'
[gate]
allow_file = "allow.toml"
EOF
fabric allow add 12D3KooWCCC… --proto /peercap/socks/1.0.0 --target "10.0.0.*" --file allow.toml
fabric serve

# 机器 C（消费端）：拉起本地 SOCKS5 监听（仅绑 127.0.0.1，无需 --target）
fabric id init
fabric discover --timeout 10                    # 取 A 的 multiaddr
fabric tunnel open 1080 --via /ip4/192.168.1.5/udp/4001/quic-v1/p2p/12D3KooWAAA… --proto socks

# 任意 SOCKS5 客户端经 A 的出站访问 A 可达的动态目标（目标由 CONNECT 请求决定）
curl --socks5-hostname 127.0.0.1:1080 http://10.0.0.5:8123/api/status
# 未授权目标（10.0.0.* 之外）回 05 02 且 A 零出站连接（防探测）
```

每个 SOCKS5 CONNECT 对应一条 `/peercap/socks/1.0.0` 加密子流；代理权限与端口镜像分开授权，`--target` 单星通配限定端 C 可代理的目标域。

#### 场景八：systemd 常驻部署

```bash
sudo cp target/release/fabric /usr/local/bin/
sudo cp deploy/systemd/fabric.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now fabric

fabric status --json                            # 探活（serve_alive=true）
journalctl -u fabric -f                         # 结构化日志
```

unit 以 `fabric` 用户运行 `serve --config /etc/fabric/fabric.toml`，`ReadWritePaths=/var/lib/fabric`——建议 `[identity].key_file`、`[auth].tokens_file`、`[gate].allow_file` 均落在该目录。

#### 场景九：打印共享（v1.5 / PF 6.15）

```bash
# 提供端（本机 CUPS，macOS/Linux）：Gate 放行打印协议（target = 打印机名单，单星通配）
fabric allow add 12D3KooWBBB… --proto /peercap/print/1.0.0 --target "HP-*" --file allow.toml
# serve 装配：fabric.toml 加 [[print]] 段（见 serve 节示例；serve 自动注册 PrintGw）

# 消费端：枚举可见打印机（Gate 可见集——名单外打印机不进清单，防枚举探测）
fabric print list --via <A 的 multiaddr> --target "HP-*"

# 提交打印任务（单任务上限 16 MiB；打印机名不匹配名单 → PRINT-001）
fabric print submit --via <A 的 multiaddr> --printer HP-LaserJet-1 --file report.pdf

# 查询任务进度（queued → printing → done）
fabric print status --via <A 的 multiaddr> --job <submit 输出的 job-id>
```

测试：

```bash
cargo test --workspace          # 325 全绿（44 套件）：M1 验收 + M2/M3 + M4 稳定性 + M5 组协调 + M6 ssh/打印
cargo test -p fabric-node       # 两节点 loopback + 协议全链路验收（httpapi/mqtt/cast 经 builtin）
cargo test -p fabric-cli --test print_share_it   # 打印共享端到端（mock backend）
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
| AC-M1-07★ | 五端交叉编译 CI 全绿 | GitHub Actions CI 三平台矩阵已接入（macOS/Linux/Windows，PR 触发）；tag 触发 release 构建发布；五端动态库矩阵待 M4 延后项 |
