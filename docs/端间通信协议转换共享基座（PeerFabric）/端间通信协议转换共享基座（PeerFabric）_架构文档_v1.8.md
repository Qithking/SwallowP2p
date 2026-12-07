# 端间通信协议转换共享基座（PeerFabric）架构文档

> 版本 v1.8 ｜ 日期：2026-12-06 ｜ 文档类型：设计架构文档（独立立项·受控，台账 ID：PFA）｜ 交付形式：Markdown（内嵌 Mermaid 图）
> v1.8 修订记录（依"TwinDesk 远程交互能力移植"需求先落文档后编码 2026-12-06，交互能力集移植口径（保持"观看+控制"形态、不引入键鼠桥接）三项澄清已确认，计划 .trae/documents/twindesk-远程交互能力移植计划.md 已批准，执行文档 171 条；需求权威 = PFR v1.7 R8，机制权威 = PF v2.0）：**2.3 架构决策登记 FD-1~FD-15 → FD-1~FD-16**——**FD-16 新增**（TwinDesk 远程交互能力移植）：① cast 运行时调节（绑定包 CastParams 共享态 + capture_loop 循环头逐帧读态 + cast_update FFI + 基座 fabric-convert cast.rs op 白名单扩展 stats 回显 RTT→StatsRtt 事件，fps/码率上层 Dart 统计零基座）；② rc 输入增强（事件集六类扩十一类：td/tm/tu 触摸=左键、pz 捏合=Ctrl+滚轮、mk 媒体键 code 1~8 白名单，RateWindow 240/s 不变，非法字段 RC-005 口径不变）；③ clip 剪贴板同步（绑定包新增 clip.rs ClipConverter 完整复用 chat 泛 FFI 泵模式——/peercap/clip/1.0.0 双端对称 [len u32 LE][JSON {"ts","text"}] 信封、Gate target='*'、CLIP-001~002 段位定义在 clip.rs 内非基座段位、文本先行图片 follow-up）；④ 被控端输入锁定（绑定包新增 lockin.rs：rc_block_local_input rdev::grab 全局钩子 consume 全部键鼠、disable 退出幂等，macOS 辅助功能权限运行时检测缺失→BlockInputError 降级 toast，Windows/Linux 编译门控保留实机登记待办）；⑤ 上层 UI（观看窗全屏/悬浮工具栏画质与显示器切换/质量显示/触摸手势/虚拟按键条/紧急退出 Ctrl+Alt+Esc/剪贴板开关 hash 防回环；被控端常驻条控制者+时长+锁定开关；protoOptions 增 clip 显示名）。头部输入升 PFR v1.7 / PF v2.0；附录A 同步；授权中立红线与基座机制零变更（帧格式、既有转换器参数、默认值不动——stats op 为 fabric-convert cast.rs op 白名单最小扩展）。
> v1.7 修订记录（依"C ABI 通用二进制与 Swallowdesk 二进制消费"实施改造 2026-12-04，五批收口，执行文档 137~148 条；机制权威 = PF v1.9 §8.8，需求权威 = PFR v1.6 第 10 章 FR-BIND-01~08）：① **交付形态变更——上层绑定消费从跨仓源码依赖改为 C ABI 通用二进制资产**：新增架构决策 **FD-15 绑定消费形态（C ABI 通用二进制）**（2.3）——基座新增 **fabric-ffi crate**（C ABI facade，crate-type = lib + cdylib + staticlib；句柄表 u64 显式 release 成对 / 统一回调基座 runtime 线程执行 + catch_unwind 边界 / int32 错误码 + LAST_ERROR 线程局部 / 全局 tokio Runtime block_on 同步桥四机制；fabric.h 契约头由 header.rs 经 extract_header example 导出、同步断言测试逐导出函数守护），基座 release 交付五端资产（macOS universal dylib+staticlib lipo / Linux·Windows per-triple / Android NDK 4 ABI / iOS xcframework，内含 fabric.h）；② **绑定包 fabric_flutter 迁出基座仓库、随上层 Swallowdesk 仓独立交付**（1.4 目录树 bindings/ 移除、fabric-ffi crate 登记；2.1 依赖图修订——绑定包 Rust 侧**零基座 crate 依赖**（FR-BIND-06"仅 FFI 声明"）：src/ffi 四文件 mod/dto/handle/stream 全量 extern "C" 声明 + FFI_ABI_VERSION 断言，build.rs 静态链接 libfabric_ffi.a（FABRIC_FFI_DIR env → vendor/ 查找顺序）；6 章绑定层架构全章升版——6.1 组成与仓库布局 / 6.2 桥接 FFI 承载（event_fn JSON 事件 → Dart Stream、GateProxy 经 conv 回调桥）/ 6.3 版本化（上层 FABRIC_FFI_TAG 显式 pin 基座 release tag + ffi_version ABI 断言双保险，FR-BIND-08）/ 6.4 消费口径）；③ 1.5 三层交付面表 ② 绑定包行修订（消费形态 = 基座 FFI 二进制资产静态链接 + 自身 dylib，随上层仓交付）；3.1 矩阵动态库行注记；3.3 构建与 CI 补 FFI 资产构建行与单仓自足口径（audit-bind 反向依赖审计随绑定包迁 Swallowdesk scripts/）；8.1 里程碑矩阵加历史口径注记（M4 pub 发布口径废止）；8.2 版本化承诺补绑定包注记；附录A 同步。协议知识零复制（帧编解码 / Gate / 组协议权威全部留基座二进制内）；授权中立红线与基座机制零变更。
> v1.6 修订记录（依"远程控制（rc）"新功能先落文档后编码 2026-12-03，rustdesk / crossdesk 对标调研定稿，执行文档 127 条；线上契约权威 = PF v1.8 8.7.5）：**FD-14 v1.6 补注**——上层业务会话承载增第四协议 rc：绑定包 fabric_flutter 新增 rc.rs（RcConverter，对齐 chat 形态——`Registry::new()` 自建注册表 + 显式 register，不进 fabric-convert builtin，`FabricNode::new` registry 外部注入，基座零改动预期）；协议 `/peercap/rc/1.0.0` 独立双向子流承载单向输入事件流（控制端 viewer `open_tunnel_stream` 拨号发送、被控端 provider 拨入读循环逐信封 enigo 注入本机，无角色协商信封——open 即事件流）；事件流上抛：ControlledStart / ControlledStop"正在被控制"弹窗提示事件（对齐 cast ViewerJoined 口径）、TCC 引导事件（enigo `InputError::NoPermission`，对齐 cast ProviderError 口径）经事件桥映射 Dart；Gate target='*'（对齐 chat，经 Gate 审计不走 tcp 旁路）；被控端一键断开 = aborts 强拆 + CLOSE（对齐 chat FR-SESS-08 强拆路径）；capabilities 注册即自动透出（PeerVerified 广播口径不变，v1.5 能力交换机制直接覆盖，无新增交换面）；错误段位 RC-00x 定义在 rc.rs 内（对齐 chat 错误段位归转换器文件口径，非基座段位）。头部版本号升 v1.6（v1.5 修订头部遗留未升，一并修正）、输入升 PFR v1.5 / PF v1.8；附录A 同步；授权中立红线与既有架构零变更（基座机制与红线零改动）。
> v1.5 修订记录（依批次③收口后 GUI 冒烟实测缺陷修复 2026-12-03，用户裁决方案 C"基座加能力交换"，线上契约权威 = PF v1.7 4.6.2）：**FD-14 v1.5 修订**——① 基座 auth 握手扩展双向能力交换（`AuthRequest`/`AuthResponse` 各增可选 `capabilities` 字段，serde default 空集向后兼容；验证通过登记节点级 `peer_caps`，重复握手幂等覆盖、空集不覆盖既有值，不持久化），PeerView 增 `capabilities` 字段三层透传（cli/facade/绑定包）；② 消费端授权树（绑定包 grants_tree）子行数据源由"本端记账事实"修订为"**对端能力驱动 + 记账事实 merge**"（能力行缺省 used=0/last_at=0——真实事实非造数据），并放开行过滤 in/out 全列——修复批次③ GUI 冒烟实测两缺陷："首次使用前无记账即无入口"死锁（观看屏幕按钮永不出现）与反向拨入（in）对端无动作入口；能力集 = 对端注册事实而非授权承诺，实际可用性仍由登记方 Gate 裁决（授权中立红线不变）；旧对端无 capabilities 上报回退记账行（向后兼容）。头部输入升 PF v1.7；其余零变更。
> v1.4 修订记录（依 business-sessions-plan 批次① + PF v1.6 8.7，上层 Swallowdesk 三大业务会话（chat / fs / cast）上层承载定稿——先于任何功能编码落设计）：新增架构决策 **FD-14 上层业务会话承载**（2.3：chat / fs / cast 三 Converter 全部归**上层绑定包 fabric_flutter**——`Registry::new()` 自建注册表 + 显式 register，**不进 fabric-convert builtin**（应用协议归上层是 PF v1.5 L1013 既定口径），`StreamCast::with_hub` **自持 hub**（批次①核实结论：Registry::builtin() 内部 hub 外部不可得，绑定包 `Arc::new(CastHub::new())` 自持后注册进自建注册表），`FabricNode::new` registry 外部注入**无需基座补 hub getter**；三协议均经 Gate 审计**不走 tcp 旁路**——权限视图 / 使用统计 / 撤销传播与既有协议同维度一致；cast 采集**桌面三平台 macOS/Windows/Linux 统一 Rust 侧实现**（用户全平台口径 2026-12-02，Android/iOS 随移动端 FFI 绑定排期 follow-up）——采集帧 Rust 直入 FrameSink **不跨 FFI**，基座最小补 ViewerJoined / ViewerLeft 事件；**线上契约权威 = PF v1.6 §8.7**）；头部输入升 PFR v1.4 / PF v1.6；附录A 同步；授权中立红线与既有架构零变更（基座机制与红线零改动——帧格式、既有转换器参数、默认值不动）
> v1.3 修订记录（依 2026-11-30 M6 排期确认，requirement.md §8 批次 3 系统能力落地——B3 轻项 ssh+打印；屏幕共享已由 StreamCast 承载不重复实现）：新增架构决策 **FD-13 轻量共享扩展**（2.3：ssh = tcp 端口特例纯授权语义——零新转换器 / 零新协议名 / open 信封 target 保留字 `ssh`、Gate 保留字裁决、未授权默认拒绝且零出站；打印 = 独立转换器 PrintGw + PrintBackend 后端抽象——平台差异收敛 FD-10、显式注册不进 builtin 静默集、Gate 打印机名单通配与可见集）；2.2 转换域补 print（十类转换器）与 ssh 承载注记；3.1 矩阵补 PrintGw 行；4.2 fabric.toml 补 [ssh] / [[print]] 段；5.1 命令树补录凭据命令族（token / peer / peers——v1.2 节选注记废止，落 2026-11-30 用户"一并处理"决策）与 print 命令族、tunnel open --proto ssh 注记；第 7 章契约表补 /peercap/print/1.0.0 与 PRINT- 段位；8.1 里程碑矩阵补 M6 行（独立批次）；8.4 风险补第 13 项（打印物理动作滥用）；附录A / C 同步；机制权威 PF v1.5 6.14 / 6.15 / 9 章，需求权威 PFR v1.3 第 13 章（FR-SSH / FR-PRINT）；授权中立红线与既有架构零破坏
> v1.2 修订记录（依 R5 虚拟房间分组域与统计，requirement.md v0.2 登记、6 项澄清同日确认）：新增架构决策 **FD-12 分组域目录与数据面分立**（2.3：G 仅为目录——不做流量中转与授权裁决、组内互用流量点对点直达、组协调推拉结合 + 单调 revision、最终准入在登记方 Gate）；2.2 四域要点补分组角色与双 TTL 落点；4.2 fabric.toml 补 [group] 段（role / pool_file）；5.1 命令树补 group 命令族与 allow 双有效期参数 + allow renew；5.3 status schema 补 group / usage 权限维度；第 7 章线上契约补组协调协议 /peercap/group/1.0.0 与 GROUP- 错误段位；8.1 里程碑矩阵补 M5 行（独立批次，不对齐 W 轴）；8.4 风险补第 12 项（G 目录单点）；附录A / C 同步；机制权威 PF v1.4 4.7 / 7.4；授权中立红线与既有架构零破坏
> 文档定位：基座项目**架构视图与交付面权威**——总体架构、逻辑架构、平台架构（R2）、服务端架构（R3）、CLI 架构、绑定层架构（fabric_flutter）、数据与协议架构、部署与演进。
> 输入：《需求文档》（PFR v1.6，需求权威）；《开发方案》（PF v1.9，机制设计权威）；《审查文档》（PFRV v1.2，开放问题与屏幕共享增补审查）；上层对端锚点（PC3 v1.1 FR-A3、PC4 v2.0 第 2.3 / 3 / 6 / 8.4 章）；R4 指令（2026-11-26 屏幕共享）；R5 需求描述（2026-11-30，requirement.md v0.2 登记、6 项澄清确认）；M6 排期确认（2026-11-30，requirement.md §8 批次 3 B3 轻项 ssh+打印）；R7（2026-12-02，business-sessions-plan 批次① + PF v1.6 8.7 上层 Swallowdesk 三大业务会话 chat/fs/cast 上层承载定稿）。
> 红线（PF 1.5 三条，架构层零例外）：授权中立（fabric-* 无令牌/策略/配额/审计类型，一切准入经 Gate；v1.2 划界注记：分组域 G 只做目录与协调，组内互用流量点对点直达、最终准入在登记方 Gate）；反向依赖禁止（fabric-* 不得 import peercap-*，CI 编译期检查）；协议命名权（九个传输转换协议 + 组协调协议 /peercap/group/1.0.0 线上格式由本项目维护——cast 为 v1.1 随 StreamCast 新增、group 为 v1.2 随 R5 新增、print 为 v1.3 随 B3 新增；ssh 经 /peercap/tcp/1.0.0 承载不单列协议名，命名中性化为开放决策 D-REQ-01）。
> 冲突裁定：需求语义以 PFR 为准，机制细节以 PF 为准，架构与交付面以本文档为准。

## 目录

1. 架构总览
2. 逻辑架构（crate 分层与架构决策）
3. 平台架构（R2 落地）
4. 服务端架构（R3 落地）
5. CLI 架构
6. 绑定层架构（fabric_flutter）
7. 数据与协议架构（线上契约）
8. 部署与演进
9. 附录
- 修订记录

---

## 1. 架构总览

### 1.1 系统上下文

```mermaid
flowchart TB
    subgraph EXT["外部环境"]
        NET["任意网络拓扑<br/>同网段 / 跨 NAT / 双对称 NAT"]
        PEER["对端节点<br/>（PeerFabric 或任意 libp2p 实现）"]
    end
    subgraph CONSUMERS["基座的三类消费者（三层交付面）"]
        RUST["Rust 上层应用<br/>（git 依赖 crate 族）"]
        FLUT["Flutter 上层应用<br/>PeerCap / Swallowdesk 客户端为首个"]
        OPS["终端用户与运维<br/>（fabric CLI 单二进制）"]
    end
    BIND["fabric_flutter 绑定包（v1.7 迁出基座）<br/>随上层仓交付：Rust ffi 层静态链接基座 FFI 资产"]
    subgraph FAB["PeerFabric 基座（本系统）"]
        NODE["fabric-node 连接域"]
        FFI["fabric-ffi C ABI facade（v1.7 新增）"]
        CONV["fabric-convert 会话域 + 转换域"]
        TUN["fabric-tun L3 数据面（实验）"]
        GATE["Gate 挂钩（默认拒绝）"]
        CLI["fabric-cli / serve"]
    end
    RES["本机资源<br/>TCP/UDP/UDS/串口/USB/文件/HTTP/MQTT/TUN/实时流"]
    NET --> NODE
    NODE --> CONV --> TUN
    GATE -.准入回调.- CONV
    CONV --> RES
    RUST -->|"crate 依赖 + Gate 实现"| NODE & CONV
    FLUT --> BIND
    BIND -->|"C ABI FFI（仅 extern 声明，静态链接）"| FFI
    FFI --> NODE & CONV
    OPS --> CLI --> NODE & CONV
```

上层应用以 Gate 实现回答"谁能用"；基座回答"怎么连、怎么复用、怎么转换"。对上层而言，PeerCap 之外的未来上层（设备运维面板、批量共享工具）与 PeerCap 消费同一契约（R1 通用性）。

### 1.2 架构目标与约束

| 编号 | 架构目标 | 需求来源 |
| -- | -- | -- |
| AS-1 | 连接即服务：任意网络拓扑下端到端加密连接，中继只见密文 | PF F1 / PFR FR-CONN |
| AS-2 | 会话可复用：单连接多子流并发，子流操作 O(1) | PF F2 / PFR FR-SESS |
| AS-3 | 一切共享皆转换器：新增一类资源共享零改动连接与帧代码 | PF F3 / FD-2 / PFR FR-CONV |
| AS-4 | 授权中立：准入语义 100% 外置（Gate），默认拒绝内置 | PF F4 / FD-1 / PFR FR-GATE（R1 结构性保证） |
| AS-5 | 独立可用：不装任何上层即完成互连 + 转发 + 网关 | PF F5 / PFR FR-CLI |
| AS-6 | 通用可复用与全平台交付：三层交付面 + 五端矩阵 + Linux 服务端一等形态 | R1 / R2 / R3 / A3（PFR 第 2 章基线） |

硬约束：三条红线（头部）；全部依赖 MIT / Apache-2.0 系（cargo deny 门禁）；MSRV 固定；不使用 WebView 系结构。

### 1.3 总体结构：四域一挂钩

总体结构承袭 PF 3.1"四域一挂钩"（机制设计权威，本文档不重复绘制同等细节）：资源域（本机侧句柄）← 转换域（fabric-convert：Converter 注册表 + 八类转换器）← 会话域（统一帧 + 背压 + 违规治理 + 未认证预算）← 连接域（fabric-node：Swarm / 发现 / 打洞 / 中继 / 连接状态机）；TUN 数据面由 fabric-tun 单列交付；管控挂钩（Gate，默认拒绝）横切会话域与转换域。分层职责与关键约束表见 PF 3.2。

### 1.4 仓库与工程结构

```text
fabric/                                  基座仓库（独立项目，独立演进）
├─ crates/
│  ├─ fabric-node                        连接域（Swarm 唯一持有者）
│  ├─ fabric-convert                     会话域 + 转换域（帧/背压/Converter/注册表/十类转换器/镜像监听）
│  ├─ fabric-tun                         TUN L3 数据面（实验，feature 门控）
│  ├─ fabric                             facade：重导出常用类型（Rust 上层消费面）
│  └─ fabric-ffi                         C ABI facade（v1.7 新增：lib + cdylib + staticlib；header.rs 契约文本 + extract_header 导出 fabric.h）
├─ cli/                                  fabric 单二进制（一次性命令 / serve / relay run）
├─ deploy/                               部署物：systemd unit 模板 / Dockerfile / 部署文档
└─ docs/                                 PF / PFR / PFA / PFRV 文档（随仓库维护）
```

v1.7 起 fabric_flutter 绑定包**迁出基座仓库**，随上层 Swallowdesk 仓交付（native/fabric_flutter，FD-15——Rust 侧零基座 crate 依赖、静态链接基座 FFI 资产，见第 6 章）；与 PC4 2.3 的仓库视图差异以本文为准。

### 1.5 三层交付面（FD-9）

| 交付面 | 形态 | 消费者 | 依赖方式 | 版本策略 |
| -- | -- | -- | -- | -- |
| ① crate 族 | fabric / fabric-node / fabric-convert / fabric-tun | Rust 上层 | git 依赖锁定 rev | M4 起 semver 承诺 |
| ② 绑定包（v1.7 修订，FD-15） | fabric_flutter（Rust ffi 层静态链接基座 FFI 静态库 + 自身 dylib + Dart 包） | Flutter 上层 | 随上层仓交付（Swallowdesk native/fabric_flutter）；基座二进制面经 FABRIC_FFI_TAG pin（FR-BIND-08） | 独立 semver 随上层发布；基座二进制兼容由 ffi_version 契约号断言守护 |
| ③ CLI 二进制 | fabric（单二进制，含 serve / relay run 服务形态） | 终端用户 / 运维 | 直接下载 / 包管理器 / 容器镜像 | 随基座版本发布 |

crate 族与 CLI 共用 fabric facade 公开 API，三层共用同一线上契约（第 7 章），保证"一个基座、多种消费、行为一致"；绑定包 v1.7 起不再依赖 facade crate——经 C ABI FFI 消费同一契约（FD-15，协议知识零复制）。

---

## 2. 逻辑架构

### 2.1 crate 分层与依赖方向

```mermaid
flowchart TB
    subgraph UPPER["上层（禁止反向依赖）"]
        PC["PeerCap 等上层应用"]
        FF["fabric_flutter（v1.7 随上层仓交付）<br/>Rust 侧零基座 crate 依赖"]
        CLIF["fabric-cli"]
    end
    subgraph CORE["基座 crate 族"]
        FACADE["fabric（facade）"]
        FFI2["fabric-ffi<br/>C ABI facade（v1.7 新增）"]
        NODE["fabric-node"]
        CONVERT["fabric-convert"]
        TUN["fabric-tun<br/>（feature 门控，默认关闭）"]
    end
    PC -->|"git 依赖"| FACADE
    FF -.->|"仅 FFI 声明 + 静态链接<br/>（FR-BIND-06，零 crate 依赖）"| FFI2
    CLIF --> FACADE
    FACADE --> NODE & CONVERT
    FFI2 --> NODE & CONVERT
    CONVERT -.可选 feature.-> TUN
    NODE -.子流供给.-> CONVERT
```

依赖规则：Rust 上层与 CLI 只依赖 fabric facade；facade 重导出实现 crate 的公开类型；fabric-tun 为可选 feature（默认关闭，实验特性）；**任何 fabric-\* 不得 import peercap-\***（CI 编译期检查）；绑定包 v1.7 起反向面为**零基座 crate 依赖**（仅 extern "C" 声明 + 静态链接 libfabric_ffi.a，FR-BIND-06，audit-bind 审计随绑定包迁 Swallowdesk scripts/；Dart 侧不得依赖 peercap 侧 Dart 包口径不变）。

### 2.2 四域要点（机制以 PF 为准）

- **连接域（fabric-node）**：全基座唯一 Swarm 持有者；rust-libp2p 行为组合（mDNS / rendezvous / DHT / autonat / dcutr / relay v2 / identify）；连接状态机只维护传输层事实（Discovering / Dialing / Handshaking / Connected / Offline / Closed），授权视图为上层叠加。libp2p 大版本升级在基座内消化（fabric-node 是唯一 libp2p 消费面），上层按 semver 无感。**分组角色（v1.2）**：G 目录节点为 serve 可选角色（`serve [group]`，与 relay 同进程并存），组协调子流经同一 Swarm 承载（FD-4）；L1 mDNS 显式开关默认关、应答仅 PeerId+地址（发现最小化，FR-DISC）。
- **会话域（fabric-convert）**：统一帧（附录B 权威）+ 逐流背压（1 MiB 有界通道 + governor 令牌桶）+ 违规治理（3 次断连）+ 未认证流量预算（64 KiB / 8 帧，先于 Gate 执行）。请求-响应信令共用 u32 LE + CBOR 编解码（≤ 16 MiB）。
- **转换域（fabric-convert / fabric-tun）**：Converter 四方法 trait（proto / describe / open / abort）+ 编译期注册表（feature 门控）；十类转换器（tcp / udp / uds / serial / usb / 块流 / httpapi / mqtt / cast / print——print 为 v1.3 新增 PrintGw，PrintBackend 后端抽象按 FD-10 收敛平台差异）+ TUN 数据面（TunIp）由 fabric-tun 单列交付；转换器零授权语义，open 禁止发起白名单外的本机连接；StreamCast（cast）为 v1.1 新增的实时流域（2.4）；ssh 为 tcp 端口特例纯授权语义（v1.3，FD-13）——复用 TcpForward 承载、不新增转换器。
- **管控挂钩**：Gate 三态裁决（Allow / Deny / Pending）+ 三必问时机（子流建立 / 每 op / 周期复核 30s）+ 默认拒绝；未认证预算先于 Gate（资源保护优先于策略）。**双有效期（v1.2）**：AllowEntry 条目级 usage_ttl / share_ttl 为最小 Gate 条目语义扩展，Gate trait 与开放契约零变更（到期断在建会话拒新流；自定义 Gate 的双 TTL 语义由上层自持）。

### 2.3 架构决策登记（FD-1~FD-16）

| 编号 | 决策 | 一句话摘要 | 来源 |
| -- | -- | -- | -- |
| FD-1 | 授权中立（Gate 挂钩） | 基座只定义"何时必问"，答案由上层注入 | 承袭 PF 3.3 |
| FD-2 | 一切共享皆转换器 | 新增资源共享 = 实现一个 Converter + 注册，连接/帧/流控/准入零改动 | 承袭 PF 3.3 |
| FD-3 | 默认拒绝内置 | 三防线：未注册 Gate 全拒 / 未登记协议网络层关闭 / 未过 Gate 不出站 | 承袭 PF 3.3 |
| FD-4 | 单一 Swarm | 数据面与控制面复用同一条加密连接的子流 | 承袭 PF 3.3 |
| FD-5 | 帧统一 | 流式转换器共用 Frame；信令共用长度前缀 + CBOR | 承袭 PF 3.3 |
| FD-6 | 传输可替换 | QUIC / TCP+Noise 之上演进时四域接口不变 | 承袭 PF 3.3 |
| **FD-7** | **绑定层薄包装与异步桥** | flutter_rust_bridge 注解层仅包装 fabric facade 公开 API；GateProxy 转投上层异步裁决（带 2s 桥接超时守护，超时按 Deny）；事件经 isolate port 映射为 Dart 广播 Stream；禁止触及基座 crate 内部 | **新增**（落 PFR-S3-01 / S4-03） |
| **FD-8** | **serve 声明式统一内核** | 一次性命令与 serve 共享同一内核装配 API：一次性命令 = 单角色、前台、无守护的 serve 特例；配置驱动的角色装配（连接域 + 共享面 + 可选服务角色）是唯一装配路径 | **新增**（落 PFR-S3-06②） |
| **FD-9** | **三层交付面** | crate 族 / 绑定包 / CLI 二进制三类消费者共用同一 facade 与线上契约 | **新增**（R1/A3） |
| **FD-10** | **平台差异隔离** | 平台差异收敛在 crate 内部平台模块（TUN 后端、串口、USB、Named Pipe）与绑定包平台脚手架两层；核心 API 平台无关，矩阵单元格是差异的唯一登记形态 | **新增**（落 PFR-S3-05） |
| **FD-11** | **实时流域与块流分立（v1.1 新增）** | StreamCast 有界延迟、丢帧优先于停顿（datagram 优先 + 反馈通道 + fan-out），与 BlockStream 可靠有序语义分立；共用帧格式与 Gate 准入；基座不感知编解码语义、不引入编解码依赖 | **新增**（R4 屏幕共享；机制落 PF v1.2 6.12，架构落本文 2.4） |
| **FD-12** | **分组域目录与数据面分立（v1.2 新增）** | G 目录节点只做登记与协调（组权限池 owner×proto×target×双有效期×revision、组协调协议 /peercap/group/1.0.0 推拉结合 + 单调 revision、幂等覆盖）；组内互用流量**点对点直达不经 G**；最终准入在登记方 Gate（目录与登记方白名单不一致以登记方为准）——目录与数据面分立，授权中立红线不变 | **新增**（R5；机制落 PF v1.4 4.7） |
| **FD-13** | **轻量共享扩展（v1.3 新增）** | ssh = tcp 端口特例**纯授权语义**——零新转换器 / 零新协议名（线上复用 /peercap/tcp/1.0.0，TcpForward 同款搬运与限速）、open 信封 target 保留字 `ssh`（区别于 host:port 与通配模板）、Gate `allow --proto tcp --target ssh` 保留字裁决、出站目标 = 本机 sshd（[ssh] port 默认 22 可配置），未授权默认拒绝且**零出站**；打印 = 独立转换器 PrintGw（/peercap/print/1.0.0，动作集 list/submit/status）+ **PrintBackend 后端抽象**（macOS/Linux CupsBackend = lp/lpstat 命令行；Windows 打印队列编译门控实机待环境）——后端差异收敛 FD-10；**显式注册**（serve [[print]] 声明式启用，不进 Registry::builtin 静默集——打印后端强依赖本机打印环境，静默注册无意义）；Gate target = 打印机名单单星通配（list 仅返回可见集防枚举探测） | **新增**（2026-11-30 M6 排期；机制落 PF v1.5 6.14 / 6.15） |
| **FD-14** | **上层业务会话承载（v1.4 新增；v1.5 修订子行数据源；v1.6 补注 rc；v1.7 补注绑定包迁出）** | chat / fs / cast 三 Converter 全部归**上层绑定包 fabric_flutter**（v1.7 起随上层 Swallowdesk 仓交付，FD-15）——绑定包 `Registry::new()` 自建注册表 + 显式 register（**不进 fabric-convert builtin**，基座零改动；应用协议归上层是 PF v1.5 L1013 既定口径），`StreamCast::with_hub(cfg, hub)` **自持 hub**（批次①核实结论：Registry::builtin() 内部 hub 外部不可得——绑定包 `Arc::new(CastHub::new())` 自持后注册进自建注册表；`FabricNode::new(config, gate, registry)` registry 外部注入，**无需基座补 hub getter**）；三协议均经 Gate 审计**不走 tcp 旁路**（chat target='*' 连接准入即可收发 / fs target=规范化相对路径模式先验 + BEGIN 一致性与 512MiB 上层软限后验 / cast target='*'，撤销经 Gate 周期复核 ≤10s 断流既有；权限视图 / 使用统计 / 撤销传播与既有协议同维度一致——PF v1.6 8.7.4）；cast 采集**桌面三平台 macOS / Windows / Linux 统一 Rust 侧实现**（用户全平台口径 2026-12-02；Android / iOS 随移动端 FFI 绑定排期 follow-up）——采集帧 Rust 直入 FrameSink **不跨 FFI**（provide 方向），watch 方向 Rust→Dart StreamSink；基座最小补 ViewerJoined / ViewerLeft 事件（Channel viewers 计数点已有，~20 行改动面）；**线上契约权威 = PF v1.6 §8.7**。**v1.5 修订**（批次③ GUI 冒烟实测缺陷修复 + 用户裁决方案 C，PF v1.7 4.6.2）：基座 auth 握手双向能力交换（capabilities 字段 + peer_caps 登记 + PeerView 透传三层），消费端授权树子行 = **对端能力驱动 + 记账事实 merge**（取代纯记账事实，修复"首次使用前无记账即无入口"死锁）+ 行过滤放开 in/out（修复反向拨入对端无动作入口）；能力集 = 对端注册事实非授权承诺，可用性仍由 Gate 裁决。**v1.6 补注**（远程控制 rc，2026-12-03，rustdesk / crossdesk 对标调研定稿，执行文档 127 条，PF v1.8 8.7.5）：上层业务会话承载增第四协议 rc——绑定包 fabric_flutter 新增 **rc.rs（RcConverter）**对齐 chat 形态注册（`Registry::new()` 自建注册表 + 显式 register、不进 fabric-convert builtin、registry 外部注入），**基座零改动预期**；协议 `/peercap/rc/1.0.0` **独立双向子流承载单向输入事件流**（控制端 viewer `open_tunnel_stream(addr, RC_PROTO, "*")` 拨号发送、被控端 provider 拨入读循环逐信封 enigo 注入本机，无角色协商信封——open 即事件流，与 chat 形态对齐）；事件流上抛：ControlledStart / ControlledStop "正在被控制"弹窗提示事件（对齐 cast ViewerJoined 口径）与 TCC 引导事件（enigo `InputError::NoPermission`，对齐 cast ProviderError 口径）经事件桥映射 Dart；Gate target='*'（对齐 chat，经 Gate 审计不走 tcp 旁路）；被控端一键断开 = aborts 强拆 + CLOSE（对齐 chat FR-SESS-08 强拆路径），**不引入请求-同意信令**（与 cast 口径一致——Gate 放行即准入，UI 层提示 + 可断开，用户决议 2026-12-03）；capabilities 注册即自动透出（PeerVerified 广播口径不变，v1.5 能力交换机制直接覆盖，无新增交换面）；错误段位 RC-00x 定义在 rc.rs 内（对齐 chat 错误段位归转换器文件口径，非基座段位）。**v1.7 补注**（C ABI 二进制消费，2026-12-04，PF v1.9 §8.8）：绑定包迁出基座仓库随上层 Swallowdesk 仓交付，Rust 侧与基座耦合面收敛为 C ABI FFI（src/ffi 四文件 extern "C" 声明 + build.rs 静态链接 libfabric_ffi.a，零基座 crate 依赖），注册表 / hub 自持与 registry 外部注入口径不变 | **新增**（R7；business-sessions-plan 批次① 2026-12-02；机制落 PF v1.6 8.7；v1.5 修订 2026-12-03 落 PF v1.7 4.6.2；v1.6 补注 2026-12-03 落 PF v1.8 8.7.5；v1.7 补注 2026-12-04 落 PF v1.9 §8.8） |
| **FD-15** | **绑定消费形态：C ABI 通用二进制（v1.7 新增）** | 基座交付面新增 **fabric-ffi crate**（C ABI facade，crate-type = lib + cdylib + staticlib）：**四机制**——句柄表（u64 + 显式 release 成对、悬垂防护）/ 统一回调（基座 runtime 线程执行 + catch_unwind 边界）/ int32 错误码 + LAST_ERROR 线程局部 / 全局 tokio Runtime block_on 同步桥；fabric.h 契约头由 header.rs 经 extract_header example 导出、同步断言测试逐导出函数守护；基座 release 交付五端资产（macOS universal dylib+staticlib lipo / Linux·Windows per-triple / Android NDK 4 ABI / iOS xcframework，内含 fabric.h）；查询双轨（高频显式函数 + ffi_call_json 低频统一分发）；**绑定包 fabric_flutter 迁出基座仓库、随上层 Swallowdesk 仓交付**——Rust 侧零基座 crate 依赖（FR-BIND-06"仅 FFI 声明"：src/ffi 四文件 mod/dto/handle/stream 全量 extern "C" + FFI_ABI_VERSION 断言，build.rs 静态链接 libfabric_ffi.a，FABRIC_FFI_DIR env → vendor/ 查找顺序）；版本锚定 FR-BIND-08（上层 FABRIC_FFI_TAG 显式 pin 基座 release tag + ffi_version 断言 + DTO 契约对拍）；协议知识零复制（帧编解码 / Gate / 组协议权威全部留基座二进制内）；机制权威 = PF v1.9 §8.8 | **新增**（"C ABI 通用二进制与 Swallowdesk 二进制消费"实施改造 2026-12-04，执行文档 137~148 条；机制落 PF v1.9 §8.8） |
| **FD-16** | **TwinDesk 远程交互能力移植（v1.8 新增）** | 交互能力集移植口径（保持"观看+控制"形态，不引入键鼠桥接；需求权威 PFR v1.7 R8：FR-CAST-07 / FR-RC-08 / FR-CLIP-01~02 / FR-LOCK-01；线上契约权威 = PF v2.0 8.7.3 修订 / 8.7.5 扩展 / 8.7.6 新增）：① **cast 运行时调节**——绑定包 cast.rs 新增进程级共享态 CastParams（AtomicU32 tier + Mutex&lt;Option&lt;u32&gt;&gt; screen_id）随 Arc 传入采集线程，capture_loop 循环头读态逐帧生效（tier 重算档位参数 / screen 重枚举 Monitor 按 id 匹配失败保持旧屏），FFI `cast_update(tier?, screen_id?)` 无活动 provide 报错；质量显示 = fps/码率上层 Dart 帧到达统计（零基座）+ 延迟经基座 fabric-convert cast.rs op 白名单扩展 `stats`（观众→provider 时间戳回显 stats_ack，未知 op CAST-002 口径不变）转 StatsRtt 事件上抛；② **rc 输入增强**——事件集六类扩至十一类（td/tm/tu 触摸=左键映射 / pz 捏合=Ctrl+滚轮 / mk 媒体键 code 1~8 白名单 enigo Media 映射表），RcAction/injector 对应扩展，RateWindow 240/s 不变（上层 Ticker 节流 ≤60/s 兜底），非法字段 RC-005 口径不变；③ **clip 剪贴板同步**——绑定包新增 **clip.rs（ClipConverter）** 完整复用 chat 泛 FFI 泵模式（SessionQueue + ConverterCbs + SessionDataCbs + CLIP_BUS 事件总线），`/peercap/clip/1.0.0` 双端对称 [len u32 LE][JSON {"ts","text"}] 信封、Gate target='*'、CLIP-001~002 段位定义在 clip.rs 内（非基座段位）、文本先行（图片 base64 分片 follow-up）；④ **被控端输入锁定**——绑定包新增 **lockin.rs**：`rc_block_local_input(enable)` rdev::grab 全局钩子线程 consume 全部键鼠事件（disable 退出幂等），macOS 辅助功能权限运行时检测缺失→BlockInputError 事件上抛降级 toast，Windows/Linux 编译门控保留实机登记待办；⑤ **上层 UI**——观看窗全屏/悬浮工具栏（画质/显示器下拉即时 castUpdate、fps/码率/RTT 质量显示）/触摸手势（GestureDetector 映射 td/tm/tu/pz/mw）/虚拟按键条（Ctrl+Alt+Del/Win/Alt+Tab/媒体键，组合键 kd/ku 序列）/紧急退出 Ctrl+Alt+Esc/剪贴板开关（hash 防回环轮询推送）；被控端常驻条（控制者+时长）+ 锁定开关；protoOptions 增 clip 显示名 | **新增**（"TwinDesk 远程交互能力移植"需求 2026-12-06，交互能力集口径三项澄清已确认，计划 .trae/documents/twindesk-远程交互能力移植计划.md 已批准，执行文档 171 条；机制落 PF v2.0 8.7.3/8.7.5/8.7.6） |

---

### 2.4 实时流域架构（StreamCast · FD-11，v1.1 新增）

> 机制权威 PF v1.2 6.12；需求 FR-CAST / FR-SCM（PFR v1.1 第 11 章）。分层不变：传输与准入在基座（fabric-convert StreamCast），采集 / 编解码 / 自适应控制器在上层客户端（经 fabric_flutter 消费）；授权语义归上层 Gate 管线——基座只见"参数合法的流会话"，不见"为什么允许"。

```mermaid
flowchart LR
    subgraph UP["上层客户端（采集与自适应，实现职责）"]
        CAP["采集适配器<br/>MediaProjection / ReplayKit<br/>WGC / ScreenCaptureKit / PipeWire"]
        ENC["编码器<br/>H.264 硬编优先·软编回退"]
        ADP["自适应控制器<br/>五档阶梯 + 滞回 + 旋转重协商"]
        RND["观看端渲染<br/>Flutter Texture / letterbox / 缩放"]
    end
    subgraph FAB["基座 fabric-convert（StreamCast，传输职责）"]
        CS["CastSession<br/>provider / viewer 角色"]
        FC2["帧分片器<br/>datagram ≤1200B + 12B 头"]
        FB["反馈通道<br/>500ms·16B 定长帧"]
        FO["fan-out<br/>1:N 观众组播"]
        GT2["Gate 准入<br/>start / watch / control 三 op"]
    end
    CAP --> ENC --> ADP --> CS
    CS --> FC2 --> FO
    FO -->|"观众子流 ×N"| RND
    RND --> FB --> ADP
    GT2 -. "准入 / 周期复核 / 撤销断流" .- CS
```

职责边界：基座只保证"帧分片可靠搬运 + 反馈通道周期到达 + 档位边界标记 + 撤销断流 ≤10s"；档位表、滞回阈值、编码参数、旋转重协商全部是上层策略（PFR FR-SCM-02~04 参数权威）。

**会话时序（发起 → 自适应 → 撤销）**：

```mermaid
sequenceDiagram
    participant V as viewer（PC）
    participant P as provider（手机）
    participant G as Gate（上层策略）
    V->>G: screen.watch（per-op 确认）
    G-->>V: Allow
    P->>G: screen.start（per-op 确认，参数：档位上限/观众上限/时长上限）
    G-->>P: Allow
    P->>V: 子流建立 /peercap/cast/1.0.0 + IDR 首帧（≤300ms）
    loop 每 500ms
        V-->>P: 反馈帧（RTT/丢包/抖动/缓冲水位）
    end
    Note over P: 自适应控制器：降档立即 / 升档 3×5s 窗口<br/>档位切换经 META 边界标记 + IDR 对齐
    G->>P: 周期复核 Deny（撤销 / 总开关）
    P->>V: ≤10s 停流 + SessionClosed；viewer ≤1s 清屏
```

多观众：单编码流 + fan-out（取最劣观众公共档）；simulcast 与录制列演进项（PFR FR-SCM-08）。经 relay 时受 4Mbps 预留约束（PF 4.4），由自适应降档消化。

---

## 3. 平台架构（R2 落地）

### 3.1 全平台支持矩阵（权威定义）

> 与 PFR 11 章 FR-PLAT-01 同源互引（需求 ↔ 架构双向锚定）；本表为架构权威。状态三态：支持 / 降级 / 排除。

| 能力域 / 交付物 | Linux（x86_64 / aarch64） | Windows 10+ | macOS 12+ | Android 8.0+ | iOS 14+ |
| -- | -- | -- | -- | -- | -- |
| 连接域（发现/打洞/中继/迁移） | 支持 | 支持 | 支持 | 支持（L1 需组播锁） | 支持（L1 需本地网络权限） |
| 会话域（帧/背压/预算/事件流） | 支持 | 支持 | 支持 | 支持 | 支持 |
| TcpForward / UdpSession / BlockStream / HttpGw / MqttGw | 支持 | 支持 | 支持 | 支持 | 支持 |
| UdsForward | 支持（UDS） | 支持（Named Pipe `\\.\pipe\name`） | 支持（UDS） | 排除（无对位语义） | 排除（无对位语义） |
| SerialTap | 支持（ttyS* / ttyUSB*） | 支持（COM 口） | 支持（/dev/tty.usb*） | 降级评估（USB 串口归 UsbTap 域） | 排除（无串口形态） |
| UsbTap | 支持 | 支持 | 支持 | 降级评估（nusb Android 支持，必要时仅消费、不提供） | 降级（仅消费、不提供） |
| TunIp（实验，默认关闭） | 支持（管理员 / CAP_NET_ADMIN） | 支持（wintun + 管理员） | 支持（utun + 管理员） | 支持（VpnService） | 降级评估（对位 NEPacketTunnelProvider，默认关闭口径不变） |
| StreamCast（实时流域：传输 / 准入 / fan-out） | 支持 | 支持 | 支持 | 支持 | 支持 |
| PrintGw（打印转换器，v1.3 新增） | 支持（CUPS lp/lpstat） | 门控（编译门控，实机待环境——首版 Windows 构建不含 PrintGw） | 支持（CUPS lp/lpstat） | 排除（无 CUPS 打印环境对位） | 排除（无 CUPS 打印环境对位） |

> StreamCast 行为基座传输面口径；各端采集 API 与授权流属上层职责，登记于 PFR v1.1 11.2 FR-SCM-01（Android MediaProjection / iOS ReplayKit Broadcast Extension 仅观看 / Windows WGC / macOS ScreenCaptureKit / Linux PipeWire portal）。
| fabric-cli（一次性命令 / serve / relay run） | 支持（**服务端一等形态**） | 支持（非目标形态） | 支持（非目标形态） | 排除（经绑定包） | 排除（经绑定包） |
| fabric_flutter 动态库（v1.7 注：静态链接基座 FFI 静态库，FD-15） | .so（x86_64 / aarch64 / Android） | .dll | .dylib | .so（Android） | .xcframework |

依赖平台支持面佐证（PF 1.4 依赖表 + 平台标注）：rust-libp2p（全端）、tokio（全端）、hyper / mqttbytes（全端）、tokio-serial（桌面三端 + Linux）、nusb（桌面三端，Android 评估中）、tun-rs + boringtun（桌面三端 + Android VpnService / iOS NE 对位）。

### 3.2 逐平台适配要点

- **Linux（桌面 + 服务器）**：服务端一等形态（第 4 章全部内容）；TUN 需 CAP_NET_ADMIN（容器内加 `--cap-add=NET_ADMIN`）；UDS 一等；systemd / Docker 守护化；aarch64 为服务器目标端（交叉编译 CI 覆盖）。
- **Windows**：UdsForward 走 Named Pipe（安全描述符差异 M2 专项用例，PF 风险 6）；TUN 走 wintun 驱动 + 管理员权限；服务角色可运行但为非目标形态。
- **macOS**：UDS / utun（tun-rs）+ 管理员权限；串口经 /dev/tty.usb*（USB 串口适配器）。
- **Android**：VpnService（TUN 权限流）、组播锁（mDNS L1 常驻发现需要）、UsbTap 评估中（nusb 支持面，必要时降级仅消费）、无 CLI 形态（经 fabric_flutter，Android 前台服务宿主由上层实现——PC4 6.3）。
- **iOS**：本地网络权限（NSLocalNetworkUsageDescription，iOS 14+ 权限模型）；TUN 对位 NEPacketTunnelProvider（实验评估，默认关闭）；UsbTap 仅消费、不提供；无 CLI 形态（经绑定包）。基座侧只登记能力边界，上层宿主形态（后台执行限制等）见 PC4 6.4。
- **实时流采集（上层职责口径，v1.1）**：Android MediaProjection（前台服务 + 常驻通知）、iOS ReplayKit Broadcast Extension（进程外扩展 + App Group，**仅观看**）、Windows WGC / DXGI、macOS ScreenCaptureKit（TCC 授权）、Linux PipeWire portal——基座传输面五端全支持（3.1 矩阵 StreamCast 行），采集授权流与降级口径登记于 PFR 11.2 FR-SCM-01。

### 3.3 构建与 CI 架构

| 环节 | 内容 | 落点 |
| -- | -- | -- |
| 交叉编译矩阵 | x86_64-linux / aarch64-linux / x86_64-windows / x86_64-apple-darwin / aarch64-apple-darwin / aarch64-linux-android / aarch64-apple-ios（+ 模拟器目标） | M1 起，每里程碑全绿（PFR FR-PLAT-03） |
| 动态库产物 | .so / .dylib / .dll / xcframework（fabric_flutter bridge 编译产物） | M1 双端（Linux .so + Android .so），M2 五端全量 |
| feature 门控 | 转换器逐个 feature（全默认开启，嵌入式可裁剪：`--no-default-features --features tcp`） | M1 起 |
| 依赖治理 | cargo deny（许可 + 版本）+ cargo audit 门禁 | 全程（PF 1.4 / NFR-MNT-02） |
| 契约同步 | 帧常量、协议名清单、错误码段位双仓 CI 一致性校验（与上层 PeerCap 仓库） | 全程（第 7 章） |
| 跨语言 fixture | Rust × Dart 签名/判定/帧常量双向对拍（NFR-COMP-02，对齐 PC4 5.4 / 8.1） | M2 起 |
| **FFI 资产构建与单仓自足（v1.7 新增，FD-15）** | 基座 release fabric-ffi 五端资产（macOS universal dylib+staticlib lipo / Linux·Windows per-triple / Android NDK 4 ABI / iOS xcframework，内含 fabric.h；基座 .github/workflows/release.yml）；上层单仓自足——vendor/ 或 FABRIC_FFI_DIR 显式 pin（Swallowdesk release.yml gh release download + cargo test ABI 校验），audit-bind 反向依赖审计随绑定包迁 Swallowdesk scripts/（FR-BIND-06/08） | M4 起，每 release（机制权威 PF v1.9 §8.8） |

---

## 4. 服务端架构（R3 落地）

> 本章为"包含linux服务端，可以通过命令运行"的架构答案（落 PFR-S3-06 四缺口）；对应需求 FR-SRV-01~07。

### 4.1 运行角色全景

| 角色 | 进程形态 | 启动命令 | 守护化 |
| -- | -- | -- | -- |
| 对等节点（一次性任务） | 前台会话 | `fabric tunnel open` / `fabric gw http` 等 | 无（前台） |
| 常驻共享节点（serve） | 常驻进程 | `fabric serve --config fabric.toml` | systemd / Docker |
| relay + rendezvous 服务角色 | 常驻进程 | `fabric relay run --config relay.toml` | systemd / Docker |
| 上层无头服务端宿主 | 常驻进程（上层自带入口） | 上层入口（如 peercapd），基座提供装配面 | 上层自理（宿主口径见 4.6） |

serve 与一次性命令同源（FD-8）：同一内核装配 API（FabricRuntime），差异仅在角色集合与前台/守护行为。relay 角色可独立运行（`fabric relay run`），也可并入 serve 配置（`[relay] role = true`）。

### 4.2 命令与配置架构（fabric.toml 声明式模型）

命令口径统一为 `fabric <子命令>`（消除 PF v1.1 中 `fabric-relay --config` 与 `relay run` 双口径，落 PFR-S3-06①）；`fabric.toml` 从"仅连接域参数"扩展为全量声明式模型（落 PFR-S3-06②）：

```toml
# fabric.toml —— serve 声明式模型（键名与 PF 4.5 连接域参数总表一致）
[identity]
key_file = "/var/lib/fabric/ed25519.key"       # 缺省时首次启动生成

[listen]
quic_port = 4001                                # 0 = 关闭
tcp_port = 4001

[discovery]
mdns = false                                    # 服务器形态默认关（无同网段发现诉求）
rendezvous = ["rendezvous.example.com:443"]     # L2 登记点
dht = false                                     # L3 默认关闭

[gate]
allow_file = "/etc/fabric/allow.toml"           # 最小 Gate 白名单（PeerId × 协议 × 资源模式）

[relay]                                         # 服务角色（可选）
role = false                                    # true 时随 serve 一并拉起
# limits 预设与 PF 4.4 一致：reserve_ttl=2h / bandwidth=4Mbps / sessions=64 / allowed_peers

[group]                                         # 分组角色（可选，v1.2；FD-12）
role = false                                    # true = 本节点以组目录角色常驻（G，创建者即管理员）
pool_file = "/var/lib/fabric/group_pool.toml"   # 组权限池持久化（0600；缺省 ~/.fabric/group_pool.toml）

[ssh]                                           # SSH 授权语义出站目标（v1.3；FD-13，可选）
port = 22                                       # 本机 sshd 端口（target=ssh 保留字授权时的真实出站目标，缺省 22）

[[print]]                                       # 打印转换器（v1.3；FD-13，显式注册——缺省不启用）
backend = "cups"                                # cups = CUPS lp/lpstat 命令行后端（Windows 打印队列编译门控实机待环境）

[[tunnel]]                                      # 共享面：远程端口镜像
local_port = 15222
via = "12D3KooW..."                             # 对端 PeerId
proto = "tcp"
target = "127.0.0.1:22"

[[gw.http]]                                     # 共享面：HTTP 网关
base = "http://127.0.0.1:8123"
allow = ["GET /api/*"]
for_peer = "12D3KooW..."

[tun]                                           # 共享面：TUN（实验，默认关闭）
enabled = false
mesh = "team-a"
cidr = "10.66.0.0/24"
peers = []

[observability]
log_format = "json"                             # tracing 结构化 JSON
snapshot_interval = "60s"                       # 流量快照
```

**加载与校验**：启动时全量解析并校验（端口冲突、白名单文件存在性、协议名合法性），任一项非法即启动失败并输出精确错误；`allow.toml` 与共享面增量支持 SIGHUP 热加载（4.3）。

### 4.3 进程生命周期

```mermaid
sequenceDiagram
    participant OS as systemd / 运维
    participant F as fabric serve
    participant K as 内核 FabricRuntime
    participant S as 会话/资源
    OS->>F: 启动（fork + exec）
    F->>K: 解析 fabric.toml → 校验 → 装配角色
    K->>K: 启动自检（TUN 残留接口/路由清理，仅清理属主为本机的）
    K->>S: 拉起镜像监听 / relay 角色 / tunnel / gw
    loop 运行期
        OS->>F: SIGHUP（热加载）
        F->>K: 重载 allow.toml + 共享面增量
        K-->>OS: 生效日志（非法则保留旧配置并告警）
    end
    OS->>F: SIGTERM / SIGINT（优雅停机）
    F->>K: 进入排空态（Gate 全拒新请求）
    K->>S: 逐活跃会话发 CLOSE 帧（超时窗口后 abort）
    K->>S: 资源卸载（镜像监听 / relay 预留 / TUN 接口与路由）
    K-->>OS: exit 0
```

优雅停机时序（FR-SRV-03）：排空 → CLOSE → 卸载 → 退出，全程可观测（每步 tracing 事件）；kill -9 / 断电路径由下次启动自检兜底（NFR-REL-02）。

### 4.4 部署物

**systemd unit 模板**（M1 交付，随仓库 deploy/ 目录发布）：

```ini
[Unit]
Description=PeerFabric node (serve)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=fabric
ExecStart=/usr/local/bin/fabric serve --config /etc/fabric/fabric.toml
ExecReload=/bin/kill -HUP $MAINPATH
Restart=on-failure
RestartSec=5
# 仅启用 TUN 时需要：
AmbientCapabilities=CAP_NET_ADMIN
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/var/lib/fabric

[Install]
WantedBy=multi-user.target
```

**Dockerfile（多阶段，M4 交付 + 镜像发布）**：

```dockerfile
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --bin fabric

FROM gcr.io/distroless/cc-bookworm
COPY --from=build /src/target/release/fabric /usr/local/bin/fabric
VOLUME /etc/fabric /var/lib/fabric
ENTRYPOINT ["fabric", "serve", "--config", "/etc/fabric/fabric.toml"]
```

部署文档（M4）：配置项全表、权限矩阵（CAP_NET_ADMIN 仅 TUN）、升级与回滚（双版本并行一个周期）、监控接入（status --json + 流量快照）。断电重启恢复依赖：TUN 启动自检（既有机制）+ rendezvous 租约续期（地址变化触发重注册）+ 共享面按配置自动重建。

### 4.5 健康与可观测

最小健康口径（M1）：`fabric status --json`（探活 + 水位）+ tracing 结构化 JSON 日志（滚动）+ 每 60s 流量快照（连接数 / 转发字节）；healthz HTTP 探针列为演进项（P2，M1 不承诺）。快照与 status 共享同一 schema（5.3）。

### 4.6 上层无头服务端宿主衔接

上层系统（PeerCap）的 Linux 无头服务端部署选项（PC4 8.4）：peercapd 无头运行 + UDS / Named Pipe JSON-RPC 控制面（PC2 11.1），Flutter UI 作为控制面客户端接入——该形态**以基座为宿主**同进程装配：peercapd 经 fabric facade 完成与 serve 相同的角色装配（连接域 + 会话域 + 转换器注册 + Gate 注入），再叠加上层策略与控制面。职责分立声明：基座 UdsForward 是数据面转换器（把 docker.sock 等本机资源共享给对端）；上层 UDS 控制面是本机进程管理 IPC——两者同名不同物，无冲突（PFRV 7.2 口径）。

---

## 5. CLI 架构

### 5.1 命令树（统一口径·权威定义）

```text
fabric
├── id init                                  # 生成/导入身份（Ed25519，PeerId 展示）
├── discover [--mdns|--rendezvous URL]       # 列出可达对端
├── allow add <peer> [--proto tcp --target 127.0.0.1:9090 --usage-ttl 2h --share-ttl 7d]   # 最小 Gate 白名单（双有效期可选，v1.2；未设置 = 不过期）
├── allow renew <peer> [--proto tcp --target ...]           # 重置使用有效期墙钟起点（v1.2；条目保留语义下的恢复操作）
├── token create [--fixed|--ttl 24h] [--name <名称>]        # 签发口令：输出一次性明文（8 位 hex；v1.3 补录；--ttl 默认 24h，4.6.3；明文长度 2026-12-01 用户决策由 32 位收窄）
├── token list                               # 口令清单（不回显明文，v1.3 补录）
├── token revoke <id>                        # 撤销口令：连带撤销 grants/allow/verified 并断连（v1.3 补录）
├── peer add <multiaddr> --id <短id> --token <口令> [--name <名称>]   # 持久目标表 fabric.toml [[peer]]（v1.3 补录）
├── peer list / peer rm <短id>               # 目标表清单 / 删除条目（v1.3 补录）
├── tunnel open <local_port> --via <peer> --proto tcp --target <host:port>
│                                            # 远程端口镜像（一次性命令）；--proto 含 socks（PF 6.13 动态目标流量代理，无需 --target；本地 SOCKS5 监听仅绑 127.0.0.1）与 ssh（v1.3：SSH 授权语义 tcp 端口特例，无需 --target；出站目标 = 本机 sshd [ssh] port）
├── gw http --base http://127.0.0.1:8123 --allow "GET /api/*" --for <peer>
├── gw mqtt --broker 127.0.0.1:1883 --sub "home/+/state" --for <peer>
├── print list --via <peer>                  # 枚举对端可见打印机（Gate 过滤后可见集，v1.3）
├── print submit --via <peer> --printer <名称> --file <路径> [--title <标题>]   # 提交打印任务（v1.3）
├── print status --via <peer> --job <job_id> # 查询打印任务状态（v1.3）
├── tun up <mesh> --cidr 10.66.0.0/24 --peers <p1,p2>        # 实验特性
├── relay run --config relay.toml            # relay + rendezvous 服务角色（统一口径）
├── group create                              # 创建分组：本端成为 G 目录节点（serve [group]），输出组 id + 组口令（v1.2）
├── group join <group_id> --token <组口令>    # 凭组 id+口令入组（角色位在口令内，v1.2）
├── group grant <peer> --proto <p> --target <t> [--usage-ttl 2h --share-ttl 7d]   # 登记条目入组权限池（仅本人条目，v1.2）
├── group update / revoke <...>               # 更新 / 撤销自己的条目（同 owner×proto×target 幂等覆盖，v1.2）
├── group pool [--json]                       # 组权限池快照（单调 revision，v1.2）
├── group members [--json]                    # 成员表：短 id / 角色位 / 加入时间（v1.2）
├── group remove <member> | group leave       # 管理员移除 / 成员自愿退出（成员永不自动移除，v1.2）
├── group rotate                              # 管理员轮换组口令（断开全部成员、凭新口令重入，v1.2）
├── serve --config fabric.toml               # 声明式全量启动（新增）
├── peers                                    # 运行态对端视图：短 id / 方向 / 经 relay / 活跃会话 / 授权来源（v1.3 补录；PF 4.6.6，读 runtime.json）
└── status [--json]                          # 运行态（人读 / 机器可读）
```

与 PF 9 章命令树的差异仅两处：`relay` 统一为 `fabric relay run` 子命令形态（PF 4.4 的 `fabric-relay` 独立二进制口径废止）；新增 `serve`。两处均落 PFR-S3-06①②。v1.2 补 R5 分组面：`group` 命令族与 `allow` 双有效期参数 / `allow renew`（机制权威 PF v1.4 4.7 / 7.4 / 9 章）。v1.3 补录凭据命令族（token / peer / peers，PF 4.6 口径——v1.2"以 PF 9 章为权威本树节选"的节选注记废止，本树升为全量口径，落 2026-11-30 用户"一并处理"决策）与 B3 面：`print` 命令族（list / submit / status）与 `tunnel open --proto ssh`（机制权威 PF v1.5 6.14 / 6.15 / 9 章）。

### 5.2 一次性命令与 serve 的同源性（FD-8）

一次性命令、serve、上层宿主共用同一内核装配 API（FabricRuntime：装配连接域 → 注册转换器 → 注入 Gate → 拉起共享面）。三者的差异仅在壳层：

| 维度 | 一次性命令 | serve | 上层宿主 |
| -- | -- | -- | -- |
| 角色集合 | 单个共享任务 | 配置声明的全量角色 | 上层自定义 |
| 前台/守护 | 前台占用 | 守护化（systemd / Docker） | 上层自理 |
| Gate | allow.toml 最小 Gate | allow.toml 最小 Gate | 上层策略引擎（如 PolicyEngine） |
| 信号处理 | Ctrl-C 即优雅停机 | SIGTERM / SIGHUP 全语义 | 上层自理（复用基座停机时序） |

### 5.3 输出契约（status --json schema 骨架）

```json
{
  "version": "1.0.0", "uptime_s": 86400,
  "identity": {"peer_id": "12D3KooW..."},
  "listen": {"quic": 4001, "tcp": 4001},
  "connections": {"active": 3, "via_relay": 1},
  "sessions": {"active": 7, "total_bytes_tx": 1048576, "total_bytes_rx": 2097152},
  "tunnels": [{"local_port": 15222, "via": "12D3...", "state": "up"}],
  "gate": {"mode": "allow-file", "entries": 4},
  "relay_role": {"enabled": false},
  "tun": {"enabled": false},
  "group": {"role": "g", "group_id": "<G 短 id>", "pool_revision": 42},
  "usage": {"logged_events": 128, "open_perms": 3, "used_perms": 2}
}
```

schema 随版本演进，破坏性变更遵循 NFR-MNT-01；快照输出复用同 schema 的计数字段。v1.2 补权限维度：group（角色 / 组 id / 池 revision）与 usage（记账事件数 / 开放权限数 / 已用权限数——源端 / 消费端 / 组三视图统计口径见 PF v1.4 7.4.2，FR-STAT-04）。

---

## 6. 绑定层架构（fabric_flutter）

> 本章为 Flutter 架构指令 A3（"共享通信部分要作为核心模块……后续其他项目可复用"）在基座侧的架构答案（落 PFR-S3-01）；上层对端视角见 PC4 第 3 章（GateProxy / 事件桥 / 复用三步同一口径）。**v1.7 起绑定包迁出基座仓库、随上层 Swallowdesk 仓交付（FD-15）**——本章仍为绑定层架构权威（消费形态与桥接），基座 FFI 机制权威 = PF v1.9 §8.8。

### 6.1 组成与仓库布局（v1.7 修订：迁出基座、随上层仓交付）

绑定包随上层 Swallowdesk 仓交付（native/fabric_flutter），四部分：① **Rust ffi 层**（src/ffi 四文件——mod.rs 全量 extern "C" 声明，权威来源 = 基座 fabric-ffi/src/header.rs 的 FABRIC_H 契约文本，FFI_ABI_VERSION 契约号断言；dto.rs JSON DTO；handle.rs u64 句柄登记与显式 release；stream.rs 事件 → Dart Stream 桥）+ build.rs 基座 FFI 静态链接（FABRIC_FFI_DIR env → vendor/ 查找顺序，缺库 fail-fast）；② **flutter_rust_bridge 2.x 注解层**（仅包装 ffi 层声明的基座能力，产物为五端动态库）；③ **Dart 包**（类型映射：StreamRequest / GateDecision / EventStream 变体 / BaseSessionCtx → Dart sealed class；异步 Gate 回调经 isolate port；事件广播 Stream；平台脚手架：Android .so 打包、桌面动态库加载、iOS xcframework 链接）；④ **GateProxy**（Rust 侧 Gate trait 代理，经 conv 回调桥回基座）。**Rust 侧零基座 crate 依赖**（FR-BIND-06"仅 FFI 声明"——Cargo 依赖面无 fabric 族 crate，FFI 为链接期二进制依赖；scripts/audit-bind.sh 随绑定包迁 Swallowdesk 仓审计）。

### 6.2 桥接架构（GateProxy 时序）

```mermaid
sequenceDiagram
    participant B as 基座内核
    participant GP as GateProxy（Rust）
    participant D as 上层策略（Dart）
    B->>GP: admit(StreamRequest)
    GP->>D: 异步转投（isolate port）
    alt 上层 2s 内裁决
        D-->>GP: Allow / Deny(reason)
    else 桥接超时（2s，可配置）
        GP-->>B: Deny（默认拒绝语义）
    else 逐单确认
        D-->>GP: Pending(ticket)
        Note over GP,B: 票据产生与 resolve 全在上层；<br/>基座 Pending 挂起计时 60s 独立守护
    end
    GP-->>B: GateDecision
    B->>B: Allow → 转换器 open / Deny → 不产生出站连接
```

两层超时严格区分：桥接超时 2s（PC4 9.3 补齐参数，防止 Dart 侧卡死拖垮基座）与基座 Pending 挂起计时 60s（PF 7.1，人工确认窗口）——前者是桥接层守卫，后者是业务裁决窗口，互不替代。Pending 提前 resolve 通道的签名级定义挂 D-REQ-03（A-PF-3）。

v1.7 FFI 承载口径（机制权威 PF v1.9 §8.8）：GateProxy 异步裁决经 conv 回调（open_fn / data_fn / close_fn）回基座，节点事件经 NodeCallbacks event_fn（UTF-8 JSON）→ stream.rs 映射 Dart 广播 Stream，cast 反馈 / 观众 / 帧经 CastCallbacks（feedback_fn / viewer_fn / frame_fn / tier_fn / closed_fn）——全部回调在基座 runtime 线程执行并以 catch_unwind 为 FFI 边界（Dart 侧 panic 不得穿透 C ABI）；时序语义与上图一致，承载通道由 facade 调用改为 C ABI 函数 + 回调。

### 6.3 版本化与兼容（v1.7 修订：版本锚定 FR-BIND-08）

fabric_flutter 以独立 semver 随上层 Swallowdesk 仓发布；Dart API 配套矩阵登记于绑定包 CHANGELOG；破坏性变更提前一个里程碑通告并双版本并行一个周期（对齐 PC2 F.1 / R5 与 PF 8.1）。**基座二进制面版本锚定（FR-BIND-08）**：① 上层 FABRIC_FFI_TAG 显式 pin 基座 release tag（Swallowdesk release.yml 经 gh release download 资产 + cargo test ABI 校验）；② ffi_version 契约号（FFI_ABI_VERSION）运行时断言——消费方与静态库声明漂移即构建/启动双保险失败；③ fabric.h 契约头随基座资产交付，DTO 变更经本地契约对拍；④ 查询双轨（高频显式函数 + ffi_call_json 低频统一分发）约束签名演进面。依赖审计口径不变：绑定包 Dart 侧不得依赖 peercap 侧任何 Dart 包；Rust 侧零基座 crate（FR-BIND-06，audit-bind）。

### 6.4 复用三步与示例工程（v1.7 注：消费口径）

任意 Flutter 项目三步不变：引入 fabric_flutter（v1.7 起随上层仓 path/git 依赖，pub 发布口径废止——FD-15）→ 初始化 FabricNode 并注册自有 Gate 实现 → 订阅事件 Stream；使用前需就位基座 FFI 资产（scripts/build_fabric_ffi.sh 拷入 vendor/ 或 CI 经 FABRIC_FFI_TAG 下载）。最小示例工程与 API 文档随包交付（历史 M4 口径 AC-BIND-01；对齐 PC3 NFR-9 / AC-G3）——示例工程不含任何 PeerCap 业务概念，是 R1 通用性的可执行证明。

---

## 7. 数据与协议架构（线上契约）

| 契约 | 权威定义 | 同步机制 |
| -- | -- | -- |
| 统一帧 Frame | PF 附录B（len u32 LE ≤ 1 MiB / kind 五种 / flags 两种） | 双仓 CI 帧常量一致性校验 |
| 九个基座协议名 + 组协调协议 | PF v1.5 附录B（`/peercap/tcp|udp|uds|serial|usb|httpapi|mqtt|cast|print/<semver>` + `/peercap/group/1.0.0`；前缀现状值，D-REQ-01 决策挂起；cast 为 v1.1 新增、group 为 v1.2 随 R5 新增、print 为 v1.3 随 B3 新增；ssh 经 tcp 协议承载不单列） | 双仓 CI 协议名清单校验（assemble.py A-8 清单随 cast / group / print 协议名扩充） |
| 请求-响应信令 | u32 LE 长度前缀 + CBOR，≤ 16 MiB | 随帧契约同步 |
| 错误码段位 | NET- / TP- / UDP- / UDS- / SER- / USB- / HTTP- / MQTT- / FS- / CAST- / GROUP- / PRINT-（与上层共用线上错误码；FS- 为块流与上层 /peercap/fs 共用段位；CAST- 为 StreamCast 传输面段位；GROUP- 为分组域段位——001 凭据/角色非法 / 002 非 owner 写入 / 003 信封违规，v1.2 新增；PRINT- 为打印域段位——001 打印机不可见/不存在 / 002 任务提交失败（后端拒绝/假脱机失败）/ 003 信封/参数违规，v1.3 新增；ssh 复用 TP- 现行口径不新增段位） | 共同维护总表；变更须经上层回归后合入 |
| 稳定虚拟 IP 公式 | PF 6.10（BLAKE3 哈希取模 253 + 2，冲突二次探测；盐前缀现状值挂 D-REQ-01⑤） | 全成员同公式约束：版本偏差即 mesh 路由错乱，变更须协调 |

同步约束（PF 8.6 延续）：基座侧变更须经上层回归（对应用例）后合入；上层《详细设计》第 4/6/7/9 章中基座机制部分自 M1 起迁移至基座仓库 docs/ 维护，上层保留消费视角。

---

## 8. 部署与演进

### 8.1 里程碑交付物矩阵（M1~M6，A-PF-5 落点；M5 为 v1.2 新增、M6 为 v1.3 新增独立批次，不对齐 W 轴）

| 里程碑 | 对齐周 | crate / 代码 | CLI | 绑定包 | 部署物 |
| -- | -- | -- | -- | -- | -- |
| M1 | W1 | fabric-node 全量；fabric-convert 骨架（帧/背压/违规治理/预算）；fabric facade | id / discover / allow / tunnel / status / relay run / **serve 最小集** | 最小骨架（facade 包装 + 事件桥；Linux .so + Android .so） | **systemd unit 示例 + 优雅停机时序** |
| M2 | W4 | TcpForward / UdpSession / UdsForward / SerialTap；Gate 周期复核与 Pending；relay allowed_peers | gw / tun up 补齐 | GateProxy 异步裁决 + **五端动态库全量** | SIGHUP 热加载 |
| M3 | W5 | HttpGw / MqttGw / BlockStream / StreamCast（可收缩）/ UsbTap（可收缩）/ TunIp；SSRF 收敛；稳定 IP | 全命令集 | 事件流全量映射（含 TunMesh） | — |
| M4 | W6 | cargo-fuzz 全转换器；NAT 矩阵；性能加固 | — | 全量 + semver 承诺 + 示例工程 + pub 发布 | **Dockerfile + 镜像 + 部署文档 + 7×24h soak 报告** |
| M5 | 独立批次 | 分组域：G 目录角色（serve [group]）+ 组权限池 + 组协调协议 /peercap/group；AllowEntry 双 TTL + allow renew；使用统计（滚动日志 + 实时上报）；mDNS 显式开关默认关 | group 命令族 + allow renew | 事件流补 GroupEvent / 使用统计变体；TC-F-GROUP-01~12 | — |
| M6 | 独立批次（v1.3 新增） | 轻量共享扩展（B3）：SshShare（tcp 承载特例 + target=ssh 保留字 + [ssh].port）+ PrintGw（PrintBackend / CupsBackend + 显式注册 [[print]]） | print 命令族（list / submit / status）+ tunnel open --proto ssh | — | TC-F-B3-01~06（验收对拍落库，机制权威 PF v1.5 11 章） |

收缩版（与上层 4 周收缩版对应）：M1 + M2（转换器仅 TcpForward），StreamCast / TunIp / HttpGw / MqttGw / BlockStream 顺延，绑定包收缩至最小骨架。

> v1.7 注记：上表 M1~M4 绑定包列（含 M4"pub 发布"）为绑定包随基座仓库交付的**历史口径**；v1.7 起绑定包迁出基座随上层 Swallowdesk 仓交付（FD-15），基座交付面改为 fabric-ffi 五端二进制资产（PF v1.9 §8.8），pub 发布口径废止。里程碑矩阵行文保留供历史对照，新增交付以 FD-15 / 3.3 FFI 资产行为准。

### 8.2 版本化与兼容承诺

上层经 git 依赖锁定 rev 消费；自 M4 起 semver 兼容承诺，破坏性变更提前一个里程碑通告并双版本并行一个周期（NFR-MNT-01）；libp2p 大版本升级在 fabric-node 内消化并出变更说明，上层无感（PF 风险 2 既有对策）。v1.7 注：绑定包消费面（Flutter 上层）不再走 crate git 依赖——基座二进制面经 FABRIC_FFI_TAG 显式 pin + ffi_version 断言锚定（FD-15 / FR-BIND-08，见 6.3），C ABI 非破坏演进承诺与 crate semver 承诺并行。

### 8.3 测试架构

| 层 | 手段 | 环境 | 里程碑 |
| -- | -- | -- | -- |
| 单元 | cargo test + proptest（帧编解码 / 续传键 / 稳定 IP） | 纯内存 | 全程 |
| 集成 | 两节点 harness；对拍器 iperf / httpbin / mosquitto / socat pty | docker compose（node-a/b、relay、httpbin、mosquitto） | M2 起 |
| 网络矩阵 | netem 丢包限速；NAT 组合；relay 强制回退 | NAT 脚本矩阵 | M1、M4 |
| 混沌 | 随机断网 30s 重连、QUIC 迁移、relay 宕机切换、kill 后 TUN 残留清理 | harness 注入 | M3→M4 |
| 安全 | cargo-fuzz；未认证洪水；反射放大 | CI 每夜 | M4 |
| 性能 | 回环 ≥ 1 Gbps / 跨机 ≥ 200 Mbps / 重连 ≤ 30s / 内存 ≤ 40 MiB | 基线入库 | M2→M4 |
| **实时流（v1.1 新增）** | cast 造帧器对拍：netem 限速档位自适应（滞回无振荡）、延迟基线（直连 ≤150ms / 经 relay ≤400ms）、撤销断流 ≤10s、fan-out 计量 | harness + netem + cast 造帧器 | M3 |
| **服务级（新增）** | 部署冒烟（systemd / Docker 拉起即用）、SIGHUP 热加载、优雅停机、7×24h soak、断电重启恢复 | 部署物环境 | M1 / M2 / M4 |
| **五端 CI（新增）** | 五端 + aarch64 交叉编译矩阵、动态库产物冒烟、跨语言 fixture | CI | M1 起 / M2 起 |

用例编号 `TC-F-##` 与上层 `TC-U-##` 分段；联合验收用例在上层第 15 章维护。

### 8.4 风险登记

承袭 PF 第 12 章 1~8 项（对称 NAT 打洞率、libp2p 大版本、双文档同步、nusb Android、boringtun 跟版、Windows Named Pipe 差异、TUN 权限门槛、独立发布生态预期），新增 9~13 五项（13 为 v1.3 随 B3 新增）：

| 编号 | 风险 | 缓解 |
| -- | -- | -- |
| 9 | 绑定层风险：flutter_rust_bridge 跟版、五端构建链维护成本、异步裁决桥接时序复杂度（落 PFR-S4-03） | 绑定包薄包装（FD-7）限制接触面；两层超时守卫；跨语言 fixture 锁定行为；五端 CI 及早覆盖（M1 双端起步） |
| 10 | 服务端长跑风险：内存/句柄泄漏、依赖库跟版、容器环境差异（落 PFR-S3-06 整改⑥） | 7×24h soak 进 M4 验收；流量快照与 status 水位可观测；distroless 镜像缩小攻击面；部署冒烟每版本执行 |
| 11 | 实时流风险（v1.1 新增）：移动端采集授权与后台断流（Android 前台服务 / iOS Broadcast Extension 进程模型）、cast 经 relay 受 4Mbps 预留约束、1:N 观众带宽差异 | 采集授权与降级口径登记于 PFR FR-SCM-01（上层联调用例 AC-M3-06）；自适应降档消化中继带宽；最劣观众公共档，simulcast 列演进项 |
| 12 | 分组域风险（v1.2 新增）：G 目录单点——G 离线时池不可写 / 新成员不可见 / use 不可达（房间暂不可用语义）；目录与登记方白名单短暂不一致 | 目录与数据面分立（FD-12）：已有直连与授权不受影响，成员可按本地快照尝试点对点；不一致以登记方 Gate 为准（默认拒绝兜底）；登记动作本地排队、G 恢复后重试；多 G / 组迁移列演进项 |
| 13 | 打印物理动作滥用风险（v1.3 新增）：打印属物理动作，对端刷任务可耗耗材 / 纸张 / 墨粉 | Gate 打印机名单通配 + RPM 限速 + 16 MiB 负载上限 + 并发 2 三重收敛（FD-13，机制权威 PF v1.5 6.15）；未授权默认拒绝兜底；显式注册（[[print]] 缺省不启用） |

---

## 9. 附录

### 附录A 与上游文档映射表

| 本文档章节 | PFR（需求权威） | PF（机制权威） | PFRV（审查） | 上层对端 |
| -- | -- | -- | -- | -- |
| 1 架构总览 | 3.1 / 3.2 | 1.5 / 3.1 / 3.2 | — | PC4 2.1 / 2.3 |
| 2.2 四域要点 | FR-CONN / SESS / CONV / GATE | 第 4~7 章 | — | PC2 附录F |
| 2.3 FD-7~15 | FR-BIND / FR-SRV / FR-CLI-05 / FR-PLAT / FR-CAST / FR-GROUP / FR-SSH / FR-PRINT（FR-BIND v1.6 二进制消费修订 = PFR v1.6 第 10 章） | 3.3（FD-1~6）+ 6.12（FD-11 机制）+ 4.7（FD-12 机制）+ 6.14 / 6.15（FD-13 机制）+ §8.8（FD-15 机制，PF v1.9） | S3-01 / S3-05 / S3-06 | PC4 3.3 |
| 2.4 实时流域架构 | FR-CAST / FR-SCM（PFR v1.1 第 11 章） | PF v1.2 6.12 | v1.2 复审通过 | PC4 第 3 章（fabric_flutter 消费面）；PC1/PC2 v2.3（上层 screencast 通道待入册） |
| 2.3 FD-12 / 4.2 [group] / 5.1 group 命令族与 allow 双有效期 / 5.3 权限维度 / 7 章 group 契约 / 8.1 M5（v1.2 新增） | FR-GROUP / FR-TTL / FR-STAT / FR-DISC（PFR v1.2 第 12 章） | PF v1.4 4.7 / 7.4 / 4.1 / 9 章 / 附录B（group 协议名与 GROUP- 段位） | — | —（上层消费面待上层文档随组能力入册） |
| 2.3 FD-13 / 2.2 print 与 ssh 注记 / 3.1 PrintGw / 4.2 [ssh][[print]] / 5.1 print 命令族与凭据命令族补录 / 7 章 print 契约 / 8.1 M6 / 8.4 风险 13（v1.3 新增） | FR-SSH-01~02 / FR-PRINT-01~04（PFR v1.3 第 13 章） | PF v1.5 6.14 / 6.15 / 4.5 / 9 章 / 10 章（M6）/ 11 章（TC-F-B3-01~06）/ 附录B（print 协议名与 PRINT- 段位、ssh 承载注记） | — | —（上层消费面待上层文档随 B3 入册） |
| 2.3 FD-14（v1.4 新增） | FR-CHAT / FR-FS 全组（PFR v1.4 第 14 章）/ FR-SCM 口径修订（11.2 v1.4 修订标注）/ FR-RC-01~07（PFR v1.5 14.3，v1.5 补充） | PF v1.6 8.7（8.7.1 chat 信封 / 8.7.2 fs 上层承载 / 8.7.3 cast 采集与 viewer 事件 / 8.7.4 三协议 Gate target 口径——线上契约权威）+ PF v1.8 8.7.5（rc 远程控制线上契约权威，v1.6 补注）/ 附录B（chat 协议名上层绑定包注册行 + rc 协议名上层绑定包注册行） | — | 上层 Swallowdesk（business-sessions-plan 批次①；rc 随"远程控制"新功能先落文档后编码 2026-12-03；权限 TTL 显示面（spct/pct/uttl）= 源端 allow 首用墙钟查询面 + PF v2.0.1 auth 握手 grant_brief 双向授权简报消费（PeerView.grants），2026-12-07） |
| 3 平台架构 | FR-PLAT-01~06 | 1.4 / 6.4 / 6.6 / 6.10 | **S3-05（架构侧闭环）** | PC4 6.1 / 6.4 |
| 4 服务端架构 | FR-SRV-01~07 | 4.4 / 9 章（扩展） | **S3-06（架构侧闭环）** | PC4 8.4 / PC2 11.1 |
| 5 CLI 架构 | FR-CLI-01~05 | 9 章 | S3-06①② | PC1 2.1（CLI 形态保留） |
| 6 绑定层架构（v1.7 迁出口径，FD-15） | FR-BIND-01~08（PFR v1.6） | 8.1（历史口径）+ PF v1.9 §8.8（FFI 机制权威） | **S3-01（架构侧闭环）** | PC3 FR-A3 / PC4 第 3 章 |
| 7 数据与协议 | NFR-COMP-01 | 附录B（权威） | S4-02（FS- 补全） | PC2 附录A / F.6 |
| 8 部署与演进 | AC 全组 / NFR | 第 10 / 11 / 12 章 | A-PF-5 | PC1 13 章 / PC4 9.2 #6 |

### 附录B 开放决策的架构影响（D-REQ-01~03）

| 决策 | 方案 | 架构影响 |
| -- | -- | -- |
| D-REQ-01 命名中性化（A-PF-4） | 甲：一次性中性化（`/fabric/` 前缀、`_fabric._udp.local.`、`fabric-team-<profile>`、`X-Fabric-Jti`、`fabric-tun:` 盐前缀） | 趁 M1 未开工、无线上存量执行；触点为第 7 章契约表五处 + 双仓 CI 校验清单 + 上层 PC1 8.1 / PC2 附录A·9.6 同步（已在 PC1/PC2 v2.3 修订窗口范围内）；架构零改动 |
| | 乙：维持 `/peercap/` 前缀 + 显式沿革声明 + 独立触点④中性化 | 第 7 章契约表加沿革声明注记；受控头默认值单独改；其余不动 |
| D-REQ-02 mDNS 实现路径（A-PF-2） | ① 自实现 / 独立库承载定制 TXT | fabric-node 内新增 mDNS 实现模块（FD-10 平台差异层内）；Android 组播锁 / iOS 本地网络权限进 3.2 平台要点 |
| | ② 降级沿用 libp2p 内建标识（`_p2p._udp.local.`） | 零自实现成本；隐藏通告选项（FR-CONN-02）能力受限，需求侧需同步降级声明；D-REQ-01② 自动中性化 |
| D-REQ-03 Pending resolve 契约（A-PF-3） | —（签名级待定义） | 影响 6.2 时序图的 resolve 通道与第 7 章契约表；定义后同步 PC2 F.3 / PC4 3.3 / 9.3 |

三项决策均为文档级，建议随 PF v1.2 于 M1 编码启动前一次性定稿（A-PF-2 与 A-PF-4 同窗合并决策，PFRV 10 章结论）。

### 附录C 指令登记

| 日期 | 指令原文 | 架构落点 |
| -- | -- | -- |
| 2026-11-24 | "这是一个通用项目，需要兼容各平台，包含linux服务端，可以通过命令运行。" | R1 → 三层交付面（FD-9）；R2 → 第 3 章平台架构；R3 → 第 4 / 5 章服务端与 CLI 架构 |
| 2026-11-24 | "端间通信协议转换共享基座---出一个专门的需求文档和架构文档，相关项目文档单独一个文件夹存放" | 本文档与 PFR v1.0 立项；基座项目文档独立目录（版本管控台账登记） |
| 2026-11-26 | "屏幕共享纳入方案，要求要详细且适配相关参数，例如自适应屏幕等" | R4 → 2.4 实时流域架构（FD-11）+ 3.1 矩阵 StreamCast 行 + 第 7 章契约（cast 协议名 / CAST- 段位）；上层适配参数 → PFR v1.1 11.2 FR-SCM；机制 → PF v1.2 6.12 |
| 2026-11-23 | "使用Flutter作为主开发架构，要能支持全平台（pc,移动），其中共享通信部分要作为核心模块，单独一个独立项目，后续其他项目可复用。本项目作为这个核心模块的上层应用" | A3 → 第 6 章绑定层架构（fabric_flutter 交付面）；上层应用定位 → 1.1 消费者视图 |
| 2026-11-30 | "节点 = 端"去中心化权限共享需求描述（requirement.md v0.2 登记、6 项澄清同日确认） | R5 → FD-12（分组域架构决策）+ 4.2 [group] 段 + 5.1 group 命令族与 allow 双有效期 / allow renew + 5.3 权限维度 + 第 7 章契约（group 协议名 / GROUP- 段位）+ 8.1 M5 独立批次 + 8.4 风险 12；机制 → PF v1.4 4.7 / 7.4 |
| 2026-11-30 | M6 排期确认："打包体积暂不处理，其他可以执行处理"（requirement.md §8 批次 3 B3 轻项 = ssh + 打印；文件分享转换器不纳入本期） | B3 → FD-13（轻量共享扩展架构决策）+ 2.2 转换域注记 + 3.1 PrintGw 行 + 4.2 [ssh] / [[print]] 段 + 5.1 print 命令族与凭据命令族补录（落 2026-11-30"一并处理"决策）+ 7 章契约（print 协议名 / PRINT- 段位）+ 8.1 M6 独立批次 + 8.4 风险 13；机制 → PF v1.5 6.14 / 6.15 |

---

## 修订记录

| 版本 | 日期 | 变更说明 |
| -- | -- | -- |
| v1.8 | 2026-12-06 | TwinDesk 远程交互能力移植增补（依"TwinDesk 远程交互能力移植"需求先落文档后编码 2026-12-06，交互能力集口径三项澄清已确认，计划已批准，执行文档 171 条；需求权威 = PFR v1.7 R8，机制权威 = PF v2.0）：架构决策 **FD-16 TwinDesk 远程交互能力移植** 登记（2.3 标题 FD-1~FD-15 → FD-1~FD-16）——① cast 运行时调节（绑定包 CastParams 共享态 AtomicU32 tier + Mutex<Option<u32>> screen_id 随 Arc 传入采集线程、capture_loop 循环头逐帧读态：tier 重算档位 / screen 重枚举 Monitor 失败保持旧屏；FFI cast_update(tier?, screen_id?) 无活动 provide 报错；fps/码率上层 Dart 帧到达统计零基座 + 延迟经基座 fabric-convert cast.rs op 白名单扩展 stats（观众→provider 时间戳回显 stats_ack，未知 op CAST-002 口径不变）转 StatsRtt 事件上抛）；② rc 输入增强（事件集六类扩十一类：td/tm/tu 触摸=左键映射 / pz 捏合=Ctrl+滚轮步数按 |s| 阈值折算 / mk 媒体键 code 1~8 白名单 enigo Media 映射表；RateWindow 240/s 不变上层 Ticker 节流兜底；非法字段 RC-005 口径不变）；③ clip 剪贴板同步（绑定包新增 clip.rs ClipConverter 完整复用 chat 泛 FFI 泵模式 SessionQueue+ConverterCbs+SessionDataCbs+CLIP_BUS：/peercap/clip/1.0.0 双端对称 [len u32 LE][JSON {"ts","text"}] 信封、Gate target='*' 经审计不走 tcp 旁路、CLIP-001~002 段位定义在 clip.rs 内非基座段位、文本先行单帧 1 MiB 约束图片 base64 分片 follow-up）；④ 被控端输入锁定（绑定包新增 lockin.rs：rc_block_local_input(enable) rdev::grab 全局钩子线程 consume 全部键鼠事件 disable 退出幂等；macOS 辅助功能权限运行时检测缺失→BlockInputError 事件上抛降级 toast；Windows/Linux 编译门控保留实机登记待办）；⑤ 上层 UI（观看窗全屏/悬浮工具栏画质显示器切换/fps·码率·RTT 质量显示/触摸手势 GestureDetector 映射/虚拟按键条组合键 kd·ku 序列/紧急退出 Ctrl+Alt+Esc/剪贴板开关 hash 防回环；被控端常驻条控制者+时长+锁定开关；protoOptions 增 clip 显示名）。头部输入升 PFR v1.7 / PF v2.0；附录A 同步；授权中立红线与基座机制零变更（帧格式、既有转换器参数、默认值不动——stats op 为 fabric-convert cast.rs op 白名单最小扩展） |
| v1.7 | 2026-12-04 | C ABI 通用二进制与绑定包迁出增补（依"C ABI 通用二进制与 Swallowdesk 二进制消费"实施改造 2026-12-04，五批收口，执行文档 137~148 条；机制权威 = PF v1.9 §8.8，需求权威 = PFR v1.6 第 10 章 FR-BIND-01~08）：架构决策 **FD-15 绑定消费形态（C ABI 通用二进制）** 登记——基座新增 fabric-ffi crate（C ABI facade，lib + cdylib + staticlib，句柄表 / 统一回调 catch_unwind 边界 / int32 错误码 + LAST_ERROR / block_on 同步桥四机制，fabric.h 契约头 extract_header 导出 + 同步断言守护），基座 release 交付五端资产（macOS universal lipo / Linux·Windows per-triple / Android NDK 4 ABI / iOS xcframework 内含 fabric.h）；**绑定包 fabric_flutter 迁出基座仓库、随上层 Swallowdesk 仓交付**（Rust 侧零基座 crate 依赖 FR-BIND-06——src/ffi 四文件 extern "C" + FFI_ABI_VERSION 断言，build.rs 静态链接 libfabric_ffi.a，FABRIC_FFI_DIR → vendor/ 查找）；1.1 / 2.1 架构图同步（绑定包移出基座 subgraph、经 C ABI FFI 消费）；1.4 目录树 bindings/ 移除 + fabric-ffi 登记；1.5 三层交付面表 ② 行修订；3.1 矩阵动态库行注记；3.3 构建与 CI 补 FFI 资产构建行；6 章绑定层架构全章升版（6.1 组成 / 6.2 FFI 承载 / 6.3 版本锚定 FR-BIND-08 / 6.4 消费口径）；8.1 里程碑历史口径注记（M4 pub 发布废止）；8.2 版本化承诺补 C ABI 注记；附录A 同步；授权中立红线与基座机制零变更（协议知识零复制） |
| v1.6 | 2026-12-03 | 远程控制（rc）架构增补（依"远程控制（rc）"新功能先落文档后编码 2026-12-03，rustdesk / crossdesk 对标调研定稿，执行文档 127 条；线上契约权威 = PF v1.8 8.7.5）：**FD-14 v1.6 补注**——上层业务会话承载增第四协议 rc：绑定包 fabric_flutter 新增 rc.rs（RcConverter 对齐 chat 形态：Registry::new() 自建注册表 + 显式 register、不进 fabric-convert builtin、registry 外部注入，基座零改动预期）；/peercap/rc/1.0.0 独立双向子流承载单向输入事件流（控制端 open_tunnel_stream 拨号发送 / 被控端拨入逐信封 enigo 注入本机，无角色协商信封 open 即事件流）；事件流上抛 ControlledStart/ControlledStop 弹窗提示事件（对齐 cast ViewerJoined 口径）与 TCC 引导事件（InputError::NoPermission 对齐 cast ProviderError 口径）经事件桥映射 Dart；Gate target='*' 经审计不走 tcp 旁路；被控端一键断开 aborts 强拆 + CLOSE（对齐 chat FR-SESS-08 强拆路径）；不引入请求-同意信令（用户决议 2026-12-03，与 cast 口径一致）；capabilities 注册即自动透出（v1.5 能力交换机制直接覆盖）；错误段位 RC-00x 归 rc.rs（对齐 chat 段位归转换器文件口径）。头部版本号升 v1.6（v1.5 修订头部遗留未升，一并修正）、输入升 PFR v1.5 / PF v1.8；附录A 同步；授权中立红线与既有架构零变更（基座机制与红线零改动） |
| v1.5 | 2026-12-03 | FD-14 v1.5 修订（依批次③收口后 GUI 冒烟实测缺陷修复 + 用户裁决方案 C"基座加能力交换"，线上契约权威 = PF v1.7 4.6.2）：基座 auth 握手双向能力交换（AuthRequest/AuthResponse 增可选 capabilities 字段 serde default 向后兼容 + peer_caps 节点级登记幂等覆盖 + PeerView.capabilities 三层透传 cli/facade/绑定包）；消费端授权树子行 = 对端能力驱动 + 记账事实 merge（取代纯记账事实，修复"首次使用前无记账即无入口"死锁——观看屏幕按钮永不出现）+ 行过滤放开 in/out（修复反向拨入对端无动作入口）；能力集 = 对端注册事实非授权承诺，可用性仍由 Gate 裁决（授权中立红线不变）；旧对端回退记账行向后兼容。头部输入升 PF v1.7；其余零变更 |
| v1.4 | 2026-12-02 | 上层业务会话承载增补（依 business-sessions-plan 批次① + PF v1.6 8.7，上层 Swallowdesk 三大业务会话 chat / fs / cast 上层承载定稿）：架构决策 FD-14 登记（chat / fs / cast 三 Converter 全部归上层绑定包 fabric_flutter——Registry::new() 自建注册表 + 显式 register 不进 fabric-convert builtin、StreamCast::with_hub 自持 hub（Registry::builtin() 内部 hub 外部不可得，无需基座补 getter）、FabricNode::new registry 外部注入；三协议均经 Gate 审计不走 tcp 旁路（chat target='*' / fs target=规范化相对路径模式 / cast target='*'，PF v1.6 8.7.4）；cast 采集桌面三平台统一 Rust 侧实现、帧直入 FrameSink 不跨 FFI，基座最小补 ViewerJoined / ViewerLeft 事件；线上契约权威 = PF v1.6 §8.7）；头部输入升 PFR v1.4 / PF v1.6；附录A 同步；授权中立红线与既有架构零变更（基座机制与红线零改动） |
| v1.3 | 2026-11-30 | 轻量共享扩展增补（B3 轻项，2026-11-30 M6 排期确认，requirement.md §8 批次 3；屏幕共享已由 StreamCast 承载不重复实现）：架构决策 FD-13 登记（ssh = tcp 端口特例纯授权语义——零新转换器零新协议名、open 信封 target 保留字、Gate 保留字裁决、未授权零出站；打印 = PrintGw 独立转换器 /peercap/print/1.0.0 + PrintBackend 后端抽象 + 显式注册 + Gate 名单通配可见集）；头部输入升 PFR v1.3 / PF v1.5，红线 3 补 print 协议名与 ssh 承载注记；2.2 转换域补 print（十类转换器）；3.1 矩阵补 PrintGw 行；4.2 fabric.toml 补 [ssh] / [[print]] 段；5.1 命令树补录凭据命令族（token / peer / peers——v1.2 节选注记废止）与 print 命令族 / tunnel open --proto ssh；7 章契约表升九个基座协议名（+ print）与 PRINT- 段位；8.1 里程碑矩阵补 M6 行（独立批次）；8.4 风险补第 13 项（打印物理动作滥用）；附录A / C 同步；授权中立红线与既有架构零变更 |
| v1.2 | 2026-11-30 | 虚拟房间分组域与统计增补（R5 基线，requirement.md v0.2 + 6 项澄清确认）：架构决策 FD-12 登记（分组域目录与数据面分立——G 仅为目录、组内流量点对点零中转、组协调推拉结合 + 单调 revision、最终准入在登记方 Gate）；头部输入升 PFR v1.2 / PF v1.4，红线 3 补 group 协议名与授权中立划界注记；2.2 四域要点补分组角色与双 TTL 落点；4.2 fabric.toml 补 [group] 段；5.1 命令树补 group 命令族与 allow 双 TTL 参数 / allow renew；5.3 status schema 补 group / usage 维度；第 7 章契约表升组协调协议 /peercap/group/1.0.0 与 GROUP- 段位；8.1 里程碑矩阵补 M5 行（独立批次，不对齐 W 轴）；8.4 风险补第 12 项（G 目录单点）；附录A / C 同步；授权中立红线与既有架构零破坏 |
| v1.1 | 2026-11-26 | 屏幕共享增补（依用户指令 2026-11-26"屏幕共享纳入方案，要求要详细且适配相关参数，例如自适应屏幕等"）：新增 2.4 实时流域架构（StreamCast 分层组件图 + 会话时序图 + 职责边界：传输/准入在基座，采集/编解码/自适应控制器在上层）；架构决策 FD-11 登记（实时流域与块流分立）；五端矩阵补 StreamCast 行（传输面五端全支持）与逐平台采集口径注记；第 7 章线上契约表升八个基座协议名（+ cast）并补 CAST- 段位；里程碑 M3 补 StreamCast（可收缩）；测试架构补实时流行（netem 自适应对拍 + 延迟基线 + 撤销断流）；风险登记补第 11 项（移动端采集授权 / 中继带宽 / 观众带宽差异）；附录A/B/C 同步；机制与红线零变更 |
| v1.0 | 2026-11-24 | 初始发布（依用户指令 2026-11-24"端间通信协议转换共享基座---出一个专门的需求文档和架构文档"）：确立基座架构视图与交付面权威——三层交付面与仓库结构（补 cli/ 与 deploy/）；crate 分层依赖图与架构决策 FD-7~FD-10 新增登记（绑定层薄包装 / serve 声明式统一内核 / 三层交付面 / 平台差异隔离）；平台架构（五端能力矩阵权威表 + 逐平台要点 + 五端交叉编译 CI，落 PFR-S3-05）；服务端架构（serve 声明式配置模型 / 优雅停机时序 / systemd·Docker 部署物 / SIGHUP 热加载 / peercapd 宿主衔接，落 PFR-S3-06）；CLI 命令树统一口径（relay run + serve）；绑定层架构（GateProxy 时序与两层超时区分，落 PFR-S3-01）；线上契约表（FS- 段位补全，落 PFR-S4-02）；里程碑交付物矩阵（绑定包与部署物落点，A-PF-5）；风险登记补绑定层与服务端长跑两项（落 PFR-S4-03 / S3-06⑥） |
