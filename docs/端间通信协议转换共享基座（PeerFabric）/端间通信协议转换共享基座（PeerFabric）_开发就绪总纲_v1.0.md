# 端间通信协议转换共享基座（PeerFabric）开发就绪总纲

> 版本 v1.0 ｜ 日期：2026-11-27 ｜ 文档类型：开发就绪总纲（导航层专项，台账 ID：PFDR）｜ 交付形式：Markdown
> 触发指令（2026-11-27）：「端间通信协议转换共享基座----整理相关最终版本文档，我将基于方案进行开发」——依该指令将既有受控文档体系整理为**开发就绪形态**：冻结当前有效版本清单、给出按阶段的阅读顺序、汇拢开发速查表（技术栈 / 红线 / 机制参数 / 里程碑锚点）、登记开放决策处置规则与 M1 启动检查单。
> 定位声明：本总纲是**导航层，不是新方案**——全文零新机制、零参数变更，一切内容锚定既有文档（PF/PFR/PFA/各评审与选型专项），冲突时一律以被锚文档原文为准；本文档不替代任何权威文档，只解决"开发该读哪些版本、以什么顺序读、遇到决策点找谁"三个问题。
> 版本冻结口径：开发依据 = 本总纲第 2 章清单所列版本（与 00_版本管控/version.json 及台账"当前有效版本"一致）。开发期间新指令产出一律走专项文档组追加登记（既有 SOP），不原地修改既有版本；任何文档升版须走 version_manager.py 全链路并重出本总纲第 2 章清单。

## 目录

1. 结论速览
2. 当前有效版本冻结清单（开发依据）
3. 阅读顺序（按阶段与角色）
4. 技术栈与关键机制速查表
5. 里程碑与验收锚点（M1~M4）
6. 红线与架构决策速查（开发中不可违反项）
7. 开放决策处置规则（开发中遇到 D-* 时怎么办）
8. M1 启动检查单
9. 追踪矩阵
- 修订记录

---

## 1. 结论速览

| 问题 | 答案 |
| -- | -- |
| 基于哪些版本开发 | 第 2 章冻结清单：基座权威三件（PF v1.2 开发方案 / PFR v1.1 需求 / PFA v1.1 架构）+ 评审三件（PFRV v1.2 / PFCR v1.0 / PFSR v1.0）+ 核查与选型四件（PFCC / PFCL / PFBT / PFBP 均 v1.0）+ 上层参照（PC1~PC4 / RV）+ 管控（PKG v2.3）——共 17 组既有版本 + 本总纲（PFDR）与配套开发文档套件（PFDS） |
| 先读什么 | 第 3 章阅读顺序：PF v1.2 → PFA v1.1 → PFR v1.1（开发前必读三件）；评审三件按防线查阅；选型四件**结论已冻结，开发中不得重开讨论** |
| 怎么起步 | 第 8 章 M1 启动检查单：crate 族骨架按 PF 8.1（fabric-node / fabric-convert / fabric-cli / fabric-tun / fabric facade / fabric_flutter 最小骨架），CI 矩阵按 FR-PLAT-03（五端 + linux-aarch64），M1 验收门槛 = AC-M1-01~07，绑定层同步冻结 fabric_abi.h v0（A-PFBT-1） |
| 遇到决策点 | 第 7 章开放决策处置规则：六个在册开放决策（D-REQ-01 / D-PFCC-01~03 / D-PFBT-01/02 / D-PFBP-01 / D-PFCL-01/02）与一项在册问题（PSR-S3-04 续传键）——按各决策"默认状态"开发，触达触发条件再走 SOP，不在代码里私自定案 |

---

## 2. 当前有效版本冻结清单（开发依据）

> 权威源：`00_版本管控/version.json` 与《版本管控台账.md》"当前有效版本"表（本清单为镜像，冲突以台账为准）。

| 组 ID | 版本 | 文档 | 在开发中的角色 |
| -- | -- | -- | -- |
| PF | v1.2 | 端间通信协议转换共享基座平台开发方案（PeerFabric） | **开发权威**：机制伪代码、crate 清单（8.1）、里程碑（10 章）、协议名表、测试面（11 章） |
| PFR | v1.1 | 端间通信协议转换共享基座（PeerFabric）_需求文档 | **需求权威**：FR 60+ 条 / NFR / AC 全组（14 章）/ 红线（3.4）/ 平台矩阵（12 章） |
| PFA | v1.1 | 端间通信协议转换共享基座（PeerFabric）_架构文档 | **架构权威**：FD 决策（2.4）/ 绑定层（6 章）/ 时序（4 章）/ 平台矩阵权威（3.1） |
| PFRV | v1.2 | 开发方案_审查文档 | 评审防线：一致性问题与整改闭环记录（S3/S4 段位） |
| PFCR | v1.0 | 权限管控深度评审报告 | 评审防线：Gate 域防线（L 段位），权限实现的对标表 |
| PFSR | v1.0 | 方案稳定性深度评审报告 | 评审防线：稳定性风险登记（PSR 段位）与故障注入验证面 |
| PFCC | v1.0 | 通信能力核查报告 | 能力边界：什么在册 / 什么不在册（开发中不越界扩能力） |
| PFCL | v1.0 | 实现语言选型评估报告 | 选型既定：核心语言 = Rust（D-PFCL-01），不重开 |
| PFBT | v1.0 | 绑定层技术选型核查报告 | 选型既定：绑定载体 = FRB 现行 + facade 先行（D-PFBT-01 默认不切） |
| PFBP | v1.0 | 基础包总体方案与代价风险核查报告 | 选型既定：基础包四要素落点 = fabric_abi.h（A-PFBT-1 随 M1） |
| PC1 | v2.2 | P2P能力授权共享系统开发方案 | 上层参照：首个上层消费者的能力通道定义（6.4/6.5 等，联调对齐用） |
| PC2 | v2.2 | P2P能力授权共享系统详细设计 | 上层参照：Gate 策略实现参照（联调对齐用） |
| PC3 | v1.1 | 客户端MVP需求文档 | 上层参照 |
| PC4 | v2.0 | 客户端MVP设计架构文档 | 上层参照：经 fabric_flutter 的消费面（3.3/9.3，联调对齐用） |
| RV | v2.3 | 设计评审报告 | 上层评审（基座开发不直接依赖） |
| BZ | v1.1 | 商业价值评估 | 非开发输入（背景材料） |
| PKG | v2.3 | 全套文档 zip | 交付打包（version_manager.py rebuild-zip 维护） |
| **PFDR** | **v1.0** | **开发就绪总纲（本文档）** | 导航层：开发入口 |
| **PFDS** | **v1.0** | **开发文档套件 zip** | 物理整理：基座十组权威文档 + 本总纲 + 版本管控的独立交付包（build_dev_pack.py 维护） |

---

## 3. 阅读顺序（按阶段与角色）

**第一层 · 认识基座（开工前，约半天）**

1. **PF v1.2 全文**——定位（1.2 能力 F1~F5）、非目标（1.3）、红线（1.5）、九类转换器机制（6 章）、crate 清单（8.1）、里程碑（10 章）；
2. **PFA v1.1 第 2 章 FD 决策 + 第 4 章时序**——架构决策记录（FD-1~11）是机制实现的"为什么"。

**第二层 · 开发约束（写代码前逐条对齐）**

3. **PFR v1.1**：FR 全组（按域检索）+ NFR 表（13 章）+ AC 全组（14 章）+ **红线五条（3.4）** + 平台矩阵（12 章）。建议把 AC 对应里程碑打印成检查表——验收标准即完成定义（DoD）。

**第三层 · 评审防线（设计复盘与代码评审时对标）**

4. **PFCR v1.0**：实现 Gate 域（FR-GATE 组）时逐条对标 L 段位防线；
5. **PFSR v1.0**：实现连接/会话域时对标 PSR 段位风险项与故障注入用例（netem / 挂起恢复 / 帧洪水）；
6. **PFRV v1.2**：遇到"为什么这样定"的疑问时查整改闭环记录，避免重新踩坑。

**第四层 · 选型既定结论（不得重开讨论）**

7. **PFCC / PFCL / PFBT / PFBP**：能力边界、语言选型、绑定载体、基础包总账四份专项的结论已冻结（各自 D-* 决策条目）；开发中只执行、不重辩，触达第 7 章触发条件再走 SOP。

**上层参照（联调窗口前读）**

8. **PC1 v2.2（6.4/6.5 能力通道）与 PC4 v2.0（3.3/9.3 消费面）**——M# 与 W# 联合验收（M1↔W1、M2↔W4、M3↔W5、M4↔W6）前对齐上层期望。

---

## 4. 技术栈与关键机制速查表

> 全部为在册既定值（出处见括号）；实现与本文档冲突时，以 PF/PFR/PFA 原文为准。

### 4.1 技术栈（既定，选型已冻结）

| 项 | 既定值 | 锚点 |
| -- | -- | -- |
| 核心语言 | Rust（D-PFCL-01 维持；重评须 PFCL 7.3 触发条件 + PoC 先行） | PFCL D-PFCL-01 |
| 连接域 | rust-libp2p：三级发现（mDNS / rendezvous / DHT）+ autonat + dcutr + circuit relay v2；QUIC 优先 + TCP+Noise 兼容；中继只见密文 | PF 1.2 F1 / NFR-SEC-01 |
| 复用域 | yamux / QUIC 流多路复用；统一帧 + 逐流背压 + 违规治理 + 未认证预算 | PF 1.2 F2 |
| 异步运行时 | tokio | PFCL 4.1 |
| 绑定层 | flutter_rust_bridge（FRB）+ fabric_flutter Dart 包（现行载体）；M1 同窗冻结 fabric_abi.h v0（C ABI facade 头，A-PFBT-1）；载体切换挂 D-PFBT-01 默认不切 | PFBT 6.2 / PFBP 7.2 |
| 构建链 | cargo + cross 五端交叉编译 CI（五端目标 + linux-aarch64 服务端），每里程碑全绿 | FR-PLAT-03 |

### 4.2 crate 清单（PF 8.1，仓库骨架据此搭建）

| crate | 内容 | 里程碑 |
| -- | -- | -- |
| fabric-node | 连接域全部（Swarm / 发现 / 打洞 / 中继 / 连接状态机 / 事件流） | M1 全量 |
| fabric-convert | 会话域 + 转换域（帧 / 背压 / 违规治理 / 预算 / Converter / 注册表 / 九类转换器 / 镜像监听） | M1 骨架 → M3 全量 |
| fabric-cli | id / discover / allow / tunnel / serve 命令面 | M1 骨架 → M4 |
| fabric-tun | TunIp 数据面（L3 虚拟网卡） | M3 |
| fabric（facade） | 重导出常用类型，简化上层依赖声明 | M1 |
| fabric_flutter | FRB 注解层 + Dart 包（FFI 绑定 / 事件 Stream / GateProxy / 脚手架），独立 semver | M1 最小骨架 → M4 全量 |

依赖纪律：上层经 git 依赖锁 rev；M4 起提供 semver 兼容承诺；fabric-* 禁止 import peercap-*（红线 2，CI 编译期检查）。

### 4.3 关键机制参数（实现直接对标）

| 机制 | 在册参数 | 锚点 |
| -- | -- | -- |
| 会话帧格式 | DATA 帧 payload ≤ 1 MiB；信令 u32 LE + CBOR，单帧 ≤ 16 MiB | FR-SESS-02 / FR-SESS-07 |
| 未认证预算 | 64 KiB / 8 帧预算，超限直接断连（NET-003） | AC-M1-02 |
| Gate | 三必问时机（子流建立 / 每请求-响应 op / 流式 30s 周期复核）；默认拒绝内置（未注册 Gate 全拒、未登记协议名网络层关闭、未过 Gate 无出站连接）；GateProxy 桥接 2s 超时，超时即 Deny | FR-GATE-01/02/03；NFR-SEC-02；FR-BIND-03；PFA 6.2 |
| 块流（BlockStream） | 256 KiB 块 + SHA-256 逐块校验 + ACK 窗 4 块 + 断点续传键（续传键定稿见 PSR-S3-04，M3 前闭合） | FR-CONV-07 / AC-M3-03 |
| 实时流（StreamCast） | QUIC datagram 优先 + 可靠流双承载；1:N fan-out；撤销即断流 ≤ 10s；档位自适应 | PF 6.12 / FR-CAST-02 / AC-M3-05 |
| 屏幕共享伴音 | AAC-LC 48kHz 64~128 kbps（P2 默认关）；采集/编解码归上层（FD-11） | FR-SCM-06 |
| 网关收敛 | HttpGw：段位黑名单 + 域名解析锁定 + 禁跟随重定向（SSRF 三件套）；MqttGw：PUB/SUB 白名单 + QoS ≤ 1 + 限速 | NFR-SEC-03 / FR-CONV-08/09 |
| 性能基线 | 回环吞吐 ≥ 1 Gbps；跨机 ≥ 200 Mbps（iperf 对拍入库） | NFR-PERF-01 |
| 模糊测试 | cargo-fuzz 覆盖 Frame 与各转换器解析器，48h 无 crash | NFR-SEC-05 |
| 协议命名 | 基座拥有 `/peercap/tcp\|udp\|uds\|serial\|usb\|httpapi\|mqtt\|cast` 八个传输转换协议线上格式；业务协议（auth/ctrl/room/roster/print/fs/clip/notify/plugin）归上层 | PF 1.5 红线 3 / PFR 3.4 |
| 优雅停机 | SIGTERM/SIGINT：停收新连接 → 逐会话 CLOSE（超时 abort）→ 资源卸载 → exit 0；kill 后无残留监听 / TUN / 路由 | FR-SRV-03 / AC-M1-06 |

---

## 5. 里程碑与验收锚点（M1~M4）

> 权威：PF 10 章与 PFR 14 章；两表冲突以 PFR AC 原文为准。基座 M# 与上层 W# 周末联合集成验收。

| 里程碑 | 对齐周 | 目标 | 关键验收锚点 |
| -- | -- | -- | -- |
| M1 | W1 | 连接域 + 会话域骨架 + fabric-cli 骨架 + serve 最小集 | AC-M1-01 跨 NAT 加密互发 echo；AC-M1-02 预算超限断连；AC-M1-03 无 Gate 全拒；AC-M1-04 serve 一份配置拉起全部角色；AC-M1-05 systemd 拉起即用；AC-M1-06 优雅停机无残留；AC-M1-07 五端交叉编译 CI 全绿 |
| M2 | W4 | 传输类转换器 + 准入强化 | TcpForward/UdpSession/UdsForward/SerialTap；回环 ≥1Gbps、跨机 ≥200Mbps；socat 虚拟串口对无错包；陌生 PeerId 预留被拒；Gate 周期复核与 Pending；relay allowed_peers |
| M3 | W5 | 网关与块流 + 设备与 L3 + 实时流 | HttpGw/MqttGw（httpbin/mosquitto 对拍）；SSRF 三件套拒绝用例；BlockStream 断点续传（AC-M3-03）；StreamCast 档位自适应与撤销断流（AC-M3-05）；TunIp 稳定 IP（成员退出他端 IP 不变） |
| M4 | W6 | 加固与独立发布 | cargo-fuzz 全转换器 48h 无 crash；NAT 矩阵全量基线报告；git tag + semver 承诺；上层 PeerCap W6 联调通过 |

**收缩版**（与上层 4 周收缩版对应）：基座裁剪至 M1 + M2（转换器仅 TcpForward），StreamCast / TunIp / HttpGw / MqttGw / BlockStream 顺延——若开发周期收缩，按此口径裁剪并在台账登记，不私改里程碑内容。

---

## 6. 红线与架构决策速查（开发中不可违反项）

### 6.1 红线五条（PFR 3.4，P0，任何代码与需求不得违反）

1. **授权中立**：fabric-* 不得出现令牌 / 策略 / 配额 / 审计类型；一切准入经 Gate 回调；
2. **反向依赖禁止**：fabric-* 不得 import 任何 peercap-*（CI 编译期检查）；绑定包不得依赖 peercap 侧任何 Dart 包；
3. **协议命名权**：八个传输转换协议（tcp/udp/uds/serial/usb/httpapi/mqtt/cast）线上格式由基座项目维护；业务协议归上层；
4. **技术红线**：不使用任何 WebView 系开发结构；
5. **默认拒绝内置**：未注册 Gate 全拒；未登记协议名的入站子流在网络层直接关闭；未通过 Gate 的转换请求不产生任何本机出站连接。

### 6.2 架构决策三条高频项（PFA 2.4）

| FD | 内容 | 开发含义 |
| -- | -- | -- |
| FD-7 | 绑定层薄包装：仅包装 fabric facade 公开 API，禁止触及基座 crate 内部 | fabric_flutter / 后续任何语言绑定只消费 facade |
| FD-9 | 三层交付面：crate 族 / 绑定包 / CLI 单一真源 | 不为某消费者另开旁路 API；新消费面 = 新绑定层，核心 API 不分叉 |
| FD-11 | 基座零编解码依赖 | 采集、编解码、文件内容语义全部在上层；基座只搬字节与流 |

另：**FR-PLAT-04 feature 门控**——转换器逐个 feature 门控（全默认开启，嵌入式构建可裁剪），新转换器入册时同步登记 feature 名。

---

## 7. 开放决策处置规则（开发中遇到 D-* 时怎么办）

**总规则**：开放决策 = 在册"暂不执行 + 触发条件"项。开发中按"默认状态"实现（即按现行在册方案写代码），**不得**为实现便利在代码层私自定案；触达触发条件时走流程：先在台账 notes 登记 → 出专项评估（可挂新核查文档组）→ 决策回填对应文档 → version_manager 全链路。

| 编号 | 决策项 | 开发期默认状态 | 触发条件 |
| -- | -- | -- | -- |
| D-REQ-01 | 协议名前缀中立化（现 `/peercap/`） | 沿用 `/peercap/` 前缀 | 独立发布前定稿（PFR 在册） |
| PSR-S3-04 | BlockStream 断点续传键形态（job-id 方向） | 按 PFSR 建议方向实现，留定稿窗口 | M3 前定稿（A-PS-2），定稿后回填 PF/PFR 并通知上层 |
| D-PFCC-01 | 文件双向同步路径（A 基座扩展 / B 上层自建 / C 混合） | **不实现同步语义**（基座只提供 BlockStream 传输） | 上层提出同步需求时三选一评估 |
| D-PFCC-02 | 独立语音通话入册 | 不入册（通道级承载能力已在册：FR-CAST-02） | 上层立项语音通话时评估 |
| D-PFCC-03 | 聊天会话业务立项 | 不立项（两层均未在册） | 上层立项时评估 |
| D-PFCL-01 | 核心语言维持 Rust | **维持**，直接开发 | PFCL 7.3 三触发条件成立 + PoC 先行 |
| D-PFCL-02 | C++ 系复用方接入路径 | 无动作；facade 头（A-PFBT-1）落地后 C++ 可直接经 C ABI 接入 | 出现真实 C++ 复用方时登记 |
| D-PFBT-01 | 绑定载体全面切换（FRB → dart:ffi+ffigen） | **不切换**：FRB 服役 + facade 头冻结 | PFBT 6.3 三触发条件任一成立（FRB 跟版受阻 / 语言迁移立项 / 非 Dart·Rust 复用方升一等） |
| D-PFBT-02 | Native Assets hooks 纳入五端构建链 | 逐端手工胶水（现行） | M2 验收前复核（A-PFBT-2） |
| D-PFBP-01 | 多语言消费矩阵语言升一等面 | 其余语言维持"头文件 + 示例"分级保障 | 首个非 Dart/Rust 复用方出现（A-PFBP-2） |

---

## 8. M1 启动检查单

> 全部条目锚定在册（PF 8.1/10 章、PFR 14.1、A-PFBT-1）；逐项勾选后进入编码。

- [ ] **阅读**：第 3 章第一层两件读完（PF v1.2 全文、PFA v1.1 FD 与时序）；
- [ ] **红线对齐**：第 6 章五红线 + FD-7/9/11 确认可复述；
- [ ] **仓库**：独立仓库（基座独立立项、独立演进）；crate 骨架按 4.2 清单建 fabric-node / fabric-convert / fabric-cli / fabric（facade）空壳（fabric-tun / fabric_flutter M1 后续补入）；
- [ ] **工具链**：Rust stable + cargo + cross；CI 矩阵按 FR-PLAT-03 配齐五端目标 + linux-aarch64（AC-M1-07 门槛）；
- [ ] **M1 交付物**：fabric-node 全量（连接域）；帧 / 背压 / 违规治理 / 未认证预算（64 KiB / 8 帧）；id / discover / allow / tunnel 最小集 + serve（FR-SRV-01）+ systemd unit 示例（FR-SRV-02）+ 优雅停机时序（FR-SRV-03）；fabric_flutter 最小骨架（FRB 注解层 + Dart 包骨架）；**fabric_abi.h v0 + dart:ffi 双端加载冒烟 + ffigen 生成冒烟**（A-PFBT-1，与 PF 8.1 交付物矩阵合流）；
- [ ] **验收门槛**：AC-M1-01~07 逐条建用例（两真机跨 NAT / 预算洪水 / 无 Gate 全拒 / serve / systemd / 停机残留 / CI 全绿）；
- [ ] **测试面起建**：cargo test + proptest（帧编解码 / 续传键 / 稳定 IP 分配）；两节点 test harness（内存 swarm）；
- [ ] **管控链路**：version_manager.py status 全组 OK；开发期间文档变更一律走"cp 版本 → 编辑 → regen → rebuild-zip → status"。

---

## 9. 追踪矩阵

| 本总纲内容 | 在册锚点 |
| -- | -- |
| 版本冻结清单（17 组 + 本组） | version.json docs 全组；《版本管控台账》当前有效版本表 |
| 技术栈既定（Rust / rust-libp2p / tokio / FRB / facade 先行） | PFCL D-PFCL-01；PF 1.2 F1/F2；PFBT 6.2；PFBP 7.2 |
| crate 清单与依赖纪律 | PF 8.1；PFR 3.4 红线 2；FR-BIND-07 |
| 关键机制参数表 | FR-SESS-02/07；FR-GATE-01/02/03；FR-BIND-03；FR-CONV-07/08/09；FR-CAST-02；FR-SCM-06；NFR-SEC-01~05；NFR-PERF-01；FR-SRV-01~03 |
| 里程碑 M1~M4 与收缩版 | PF 10 章；PFR 14 章 AC-M1-01~07 / AC-M3-03 / AC-M3-05；PF 10 收缩版段 |
| 红线五条 | PFR 3.4（承袭 PF 1.5） |
| FD-7/9/11 与 FR-PLAT-04 | PFA 2.4；PFR 12 章 |
| 开放决策处置规则 | D-REQ-01（PFR 3.4）；PSR-S3-04（PFSR）；D-PFCC-01~03（PFCC）；D-PFCL-01/02（PFCL）；D-PFBT-01/02（PFBT）；D-PFBP-01（PFBP） |
| M1 启动检查单 | PF 8.1/10；PFR 14.1；A-PFBT-1（PFBT 6.4）；FR-SRV-01~03；AC-M1 全组 |

---

## 修订记录

| 版本 | 日期 | 变更说明 |
| -- | -- | -- |
| v1.0 | 2026-11-27 | 初始发布（依指令"端间通信协议转换共享基座----整理相关最终版本文档，我将基于方案进行开发"）：定位为导航层专项（零新机制、零参数变更，一切内容锚定既有文档）；冻结当前有效版本清单 17 组 + 本组与 PFDS 套件（开发权威三件 / 评审防线三件 / 选型既定四件 / 上层参照 / 管控）；给出四层阅读顺序（认识 → 约束 → 防线 → 选型既定 + 联调参照）；汇拢技术栈与关键机制速查表（crate 清单、帧格式 1MiB/16MiB、预算 64KiB/8 帧、Gate 三必问与 2s 桥接、块流 256KiB+SHA-256+ACK 窗 4、StreamCast 双承载与撤销断流 ≤10s、伴音 AAC-LC 参数、SSRF 三件套、性能基线 1Gbps/200Mbps、fuzz 48h、协议命名权、优雅停机）；里程碑 M1~M4 对齐周与 AC 锚点（含收缩版口径）；红线五条与 FD-7/9/11、FR-PLAT-04 开发含义；十项开放决策处置规则（默认状态 + 触发条件 + SOP 路径）；M1 启动检查单（阅读/红线/仓库/工具链/交付物含 fabric_abi.h v0/验收门槛/测试面/管控链路） |
