# 端间通信协议转换共享基座（PeerFabric）需求文档

> 版本 v1.7 ｜ 日期：2026-12-06 ｜ 文档类型：需求规格说明（独立立项·受控，台账 ID：PFR）｜ 交付形式：Markdown
> v1.7 修订记录（依"TwinDesk 远程交互能力移植"需求先落文档后编码 2026-12-06，交互能力集移植口径（保持"观看+控制"形态、不引入键鼠桥接），执行文档 171 条，R8）：**FR-CAST-07 新增**（cast 运行时调节：cast_update tier/显示器中途可调 + 质量显示 fps/码率上层统计 + 延迟 stats op RTT）/ **FR-RC-08 新增**（rc 输入增强：触摸 td/tm/tu 触摸=左键映射、捏合 pz=Ctrl+滚轮、媒体键 mk code 1~8 白名单；RateWindow 240/s 不变）/ **14.4 FR-CLIP-01~02 新增**（剪贴板文本双向同步 /peercap/clip/1.0.0：变更即推双端对称、Gate target='*'、CLIP-001~002、文本先行图片 follow-up）/ **14.5 FR-LOCK-01 新增**（被控端输入锁定 rdev grab + 提示强化：控制者+时长常驻条）；基线 2.2 补 R8 行；追踪矩阵与附录A 同步；机制权威 PF v2.0（8.7.3 修订 / 8.7.5 扩展 / 8.7.6 新增），架构权威 PFA v1.8（FD-16）。
> v1.6 修订记录（依"C ABI 通用二进制与 Swallowdesk 二进制消费"实施改造 2026-12-04，五批收口，执行文档 137~148 条）：第 10 章 FR-BIND 消费形态修订（标注式不覆盖历史口径）——**FR-BIND-01 绑定包迁出基座 workspace、随 Swallowdesk 仓独立交付** / FR-BIND-02 五端通用二进制改由基座 fabric-ffi 资产交付（绑定包交付物收敛为"基座 FFI 静态库静态链接 + 自身 dylib"单产物）/ **FR-BIND-06 反向依赖升级为"Rust 侧仅 FFI 声明"**（Cargo 依赖面零基座 crate 含 fabric facade / fabric-ffi，FFI 为链接期二进制依赖；审计脚本随绑定包迁至 Swallowdesk scripts/）/ FR-BIND-07 通用项目新增 cdylib dlopen + fabric.h 直调消费面 / **FR-BIND-08 新增**（ABI 稳定性与版本锚定：ffi_version 契约号 + 上层 FABRIC_FFI_TAG 显式 pin + 本地 DTO 契约对拍）；AC-BIND-04/05 修订标注 + **AC-BIND-06 新增**；18.2 追踪 FR-BIND 落点改 PF v1.9 §8.8；协议知识零复制（帧编解码 / Gate / 组协议权威全部留基座二进制内）；机制权威 PF v1.9（8.1 / 8.8），架构权威 PFA v1.7（FD-15 新增）。
> v1.5 修订记录（依"远程控制（rc）"新功能先落文档后编码 2026-12-03，rustdesk / crossdesk 对标调研定稿，执行文档 127 条）：第 14 章新增 **14.3 远程控制（FR-RC）**——FR-RC-01~07：FR-RC-01 控制端输入事件转发（协议名 `/peercap/rc/1.0.0` 上层维护、独立双向子流承载单向事件流、`open_tunnel_stream(addr, RC_PROTO, "*")` 拨号、信封 [len u32 LE][UTF-8 JSON]、事件集 mm/md/mu/mw/kd/ku、坐标归一化 0-1、键码平台无关 USB HID usage、修饰键为独立 kd/ku 序列、无角色协商信封 open 即事件流、Converter 归上层绑定包 fabric_flutter rc.rs 不进基座 builtin）+ FR-RC-02 被控端本机注入（enigo 0.6.1：ch→Key::Unicode 按当前布局翻译三平台通用、hid→enigo 命名变体映射表定义于 rc.rs、b→Button::Left/Right/Middle、mw→scroll(dy, Axis::Vertical)、坐标归一化→被控端主显示器 Abs 换算——macOS=CGEvent points / Windows/Linux=物理像素）+ FR-RC-03 Gate 授权与弹窗提示（Gate allow 条目准入 target='*' 经 Gate 审计不走 tcp 旁路、被控端弹窗提示"正在被控制"——ControlledStart/ControlledStop 上抛对齐 cast ViewerJoined 口径、**不引入请求-同意信令**与 cast 口径一致）+ FR-RC-04 被控端一键断开（aborts 强拆信号 + CLOSE，对齐 chat FR-SESS-08 强拆路径）+ FR-RC-05 违规断连与限速（非法信封 report_violation 计数累计 3 次断连 FR-SESS-04 口径、被控端 RateWindow 高吞吐限速上限实现时定、拨号超时 15s 对齐 chat/cast、无独立 idle 超时沿用绑定包 chat 先例随子流关闭而结束）+ FR-RC-06 TCC 引导（enigo 注入失败 macOS 辅助功能缺失 InputError::NoPermission 上抛引导事件对齐 cast ProviderError TCC 屏幕录制引导口径、连续失败 N 次断会话 N 实现时定）+ FR-RC-07 capabilities 透出（注册即自动透出 PeerVerified 广播口径不变）；错误段位 RC-00x 定义在 rc.rs 内（对齐 chat 错误段位归转换器文件口径）；目录与 14 章标题补 FR-RC；红线 3 业务协议清单补 rc；2.2 基线表 R7 行补注；追踪矩阵与附录A 同步；机制权威 PF v1.8（8.7.5），架构权威 PFA v1.6（FD-14 v1.6 补注）。
> v1.4 修订记录（依 business-sessions-plan 批次① + PF v1.6 8.7，上层 Swallowdesk 三大业务会话需求定稿——先于任何功能编码落设计）：新增第 14 章上层业务会话承载——FR-CHAT-01~03（文字消息 /peercap/chat/1.0.0 双向对称：DATA payload 内 [len u32 LE][UTF-8 JSON] 信封 msgId uuid v4 / ts unix_ms / text、Gate target='*' 连接准入即可收发、本地历史仅存本地限 200 条（shared_preferences）、P2P 无云端漫游、Converter 归上层绑定包 fabric_flutter 不进基座 builtin）+ FR-FS-01~05（文件传输 /peercap/fs/1.0.0 上层承载细化：send/recv 流程与 job_id 断点续传 ResumeKey=(job_id, 规范化路径)、进度事件单调递增至 100%、512MiB 上层软限（基座 1TiB 上限不变）、接收目录 = 设置项持久化默认 ~/Downloads/Swallowdesk、Gate target = 规范化相对路径模式）；原 14~17 章顺延为 15~18 章；FR-SCM 口径修订（标注式不覆盖历史口径）——FR-SCM-01 采集 = 桌面三平台 macOS/Windows/Linux 统一 Rust 侧实现（用户全平台口径 2026-12-02，Android/iOS 随移动端 FFI 绑定排期 follow-up）、FR-SCM-02 档位三档 480p@10fps / 720p@15fps（默认）/ 1080p@15fps JPEG、FR-SCM-03 原五档自适应阶梯与 FR-SCM-05 反控改为 follow-up 目标态标注、新增 FR-SCM-09 viewer 接入/断开共享方（被看端）弹窗提示（Gate allow 直接可看、无请求-同意信令）；FR-CONV-07 补 FR-FS 上层承载细化交叉引用注记；2.2 基线表补 R7 行；红线 3 业务协议清单补 chat；追踪矩阵与附录A 同步；机制权威 PF v1.6（8.7），架构权威 PFA v1.4（FD-14）。
> v1.3 修订记录（依 2026-11-30 M6 排期确认，requirement.md §8 批次 3 系统能力落地——B3 轻项 ssh+打印；屏幕共享已由 StreamCast 承载（FR-CAST-01~06）不重复实现）：新增第 13 章轻量共享扩展——FR-SSH-01~02（ssh = tcp 端口特例纯授权语义：无新协议名、allow --proto tcp --target ssh 保留字、tunnel open --proto ssh 无需 --target、[ssh] port 默认 22；默认拒绝且零出站）+ FR-PRINT-01~04（PrintGw 打印转换器 /peercap/print/1.0.0 动作集 list/submit/status、PrintBackend trait 后端抽象 macOS/Linux CupsBackend 与 Windows 编译门控、Gate target 打印机名单单星通配 list 仅可见集、限界 16 MiB/并发 2/RPM 限速与 serve [[print]] 显式注册、PRINT-001~003 错误段位、CLI print 命令族）；原 13~16 章顺延为 14~17 章；AC 新增 16.7 AC-M6-01~04（里程碑 M6 独立批次）；NFR-COMP-01 补 PRINT- 段位；追踪矩阵与附录A 补 B3 行；机制权威 PF v1.5 6.14/6.15，架构权威 PFA v1.3（FD-13、命令树补录）。
> v1.2 修订记录（依用户指令 2026-11-30"节点 = 端"去中心化权限共享需求描述，R5 基线，requirement.md v0.2 登记、6 项澄清同日确认）：新增第 12 章虚拟房间分组域与统计——FR-GROUP-01~07（G 角色节点 serve [group]、创建者即管理员、组 id = G PeerId 短 id、组凭据角色位复用 AUTH- 口径、组权限池 owner×proto×target×双有效期×revision、组协调协议 /peercap/group/1.0.0 推拉结合单调 revision、成员治理永不自动移除、G 离线 = 房间暂不可用、多口令 --name 区分）+ FR-TTL-01~03（AllowEntry 双有效期：usage_ttl 墙钟自首用起硬限制可续期 / share_ttl 自开放起算自动回收 / 未设置不过期；Gate trait 与开放契约零变更）+ FR-STAT-01~04（本地滚动日志 10k 条/10MB、实时上报登记方、统计最小集、查询面权限维度）+ FR-DISC-01~02（mDNS 显式开关默认关、应答仅 PeerId+地址）；原 12~15 章顺延为 13~16 章；AC 新增 15.5 AC-M5-01~05（里程碑 M5 独立批次，不对齐 W 轴）；NFR-COMP-01 补 GROUP- 段位与 group 协议名；红线 3 补分组协议口径、非目标房间语义补划界注记（目录与协调属基座、业务世代/配额/逐次确认仍属上层）；机制权威 PF v1.4 4.7 / 7.4 / 4.1。
> 项目定位：**通用基础项目（R1）**——端与端之间"怎么连、怎么复用、怎么把本机协议形态的资源转换共享给对端"的基础能力平台；独立立项、独立仓库、独立演进，不绑定任何单一上层应用（首个上层消费者为《P2P 能力授权共享系统 PeerCap》）。
> 红线继承（PF v1.1 头部原文）：**授权中立**——本项目不含任何授权/令牌/配额/审计语义，一切"谁能用"经 Gate 挂钩交上层裁决，未注册 Gate 时默认拒绝一切共享；**技术红线**——不使用任何 WebView 系开发结构。
> 需求基线：① 2026-11-24 指令"这是一个通用项目，需要兼容各平台，包含linux服务端，可以通过命令运行。"（R1/R2/R3，见 2.1）；② 2026-11-23 Flutter 架构指令之 A3 分解"共享通信部分作为核心模块，单独一个独立项目，后续其他项目可复用"（见 2.1）；③ PF 第 2 章能力清单（机制本体，全部收录本文档 FR）；④ 2026-11-26 指令"屏幕共享纳入方案，要求要详细且适配相关参数，例如自适应屏幕等"（R4 实时流域与屏幕共享，见 2.1）；⑤ 2026-11-30 需求描述（requirement.md v0.2 登记、6 项澄清同日确认，R5 虚拟房间分组域与统计，见 2.1）；⑥ business-sessions-plan 批次① + PF v1.6 8.7（2026-12-02，上层 Swallowdesk 三大业务会话 chat/fs/cast 上层承载需求定稿，R7，见 2.2）；⑦ "远程控制（rc）"新功能先落文档后编码（2026-12-03，rustdesk / crossdesk 对标调研定稿，执行文档 127 条，R7 补充，见 2.2）。
> 权威分工：本文档为基座项目**需求权威**（What / Why / 验收）；《开发方案》（PF v1.6）为**机制设计权威**（How）；《架构文档》（PFA v1.4）为**架构视图与交付面权威**。三文档冲突时：需求语义以本文档为准，机制细节以 PF 为准，架构与交付面以 PFA 为准。

## 目录

1. 引言
2. 需求基线与指令登记
3. 总体描述
4. 功能需求：连接域（FR-CONN）
5. 功能需求：会话域（FR-SESS）
6. 功能需求：转换域（FR-CONV）
7. 功能需求：管控挂钩与本地安全基线（FR-GATE）
8. 功能需求：独立使用与命令行（FR-CLI）
9. 功能需求：Linux 服务端形态（FR-SRV）
10. 功能需求：语言绑定与上层复用（FR-BIND）
11. 功能需求：实时流域与屏幕共享（FR-CAST / FR-SCM）
12. 功能需求：虚拟房间分组域与统计（FR-GROUP / FR-TTL / FR-STAT / FR-DISC）
13. 功能需求：轻量共享扩展（FR-SSH / FR-PRINT）
14. 功能需求：上层业务会话承载（FR-CHAT / FR-FS / FR-RC / FR-CLIP / FR-LOCK）（v1.4 新增；v1.5 增 FR-RC；v1.7 增 FR-CLIP/FR-LOCK）
15. 平台兼容性需求（FR-PLAT）
16. 非功能需求（NFR）
17. 验收标准（AC）
18. 开放决策登记与需求追踪
- 附录A 需求 ↔ 上游文档追踪总表
- 修订记录

---

## 1. 引言

### 1.1 文档目的

PeerFabric 此前仅有《开发方案》（PF v1.1，机制设计视角）与《审查文档》（PFRV v1.1，评审视角），缺少独立立项项目应有的**需求规格说明**。本文档补齐该交付面：以需求语言（角色、场景、功能/非功能需求、验收标准、追踪矩阵）完整定义基座"交付什么、为什么交付、怎样算交付合格"，并把历次用户指令（R1 通用项目 / R2 全平台 / R3 Linux 服务端与命令行运行 / A3 核心模块独立复用 / R4 实时流域与屏幕共享 / R5 虚拟房间分组域与统计）确立为正式需求基线（第 2 章）。

### 1.2 关联文档与权威分工

| 台账 ID | 文档 | 版本 | 与本文档的关系 |
| -- | -- | -- | -- |
| PF | 端间通信协议转换共享基座平台开发方案（PeerFabric） | v1.6 | 机制设计权威——本文档 FR 的机制细节（参数、时序、帧格式、协议名）以其为准（v1.4：上层业务会话 chat/fs/cast 上层承载机制权威 = PF v1.6 8.7） |
| PFA | 端间通信协议转换共享基座（PeerFabric）架构文档 | v1.4 | 架构视图与交付面权威——本文档 FR-PLAT / FR-SRV / FR-BIND / FR-CAST / FR-GROUP / FR-CHAT / FR-FS 的架构落点以其为准（v1.4：FD-14） |
| PFRV | 端间通信协议转换共享基座平台开发方案（PeerFabric）审查文档 | v1.2 | 审查基线——本文档吸收其开放问题 PFR-S3-01/05/06、S4-03 的需求侧落点（见 2.2、第 18 章） |
| PC1~PC4 / RV / BZ | 上层 PeerCap 系统文档集 | v2.2 / v1.1 / v2.0 / v2.3 / v1.1 | 上层消费者视角——PC3 FR-A3（核心模块独立复用）、PC4 第 3/6 章（绑定层与五端矩阵）为本文档 FR-BIND / FR-PLAT 的对端锚点 |

### 1.3 读者与术语

读者：基座开发者、上层应用开发者（Rust / Flutter）、服务端运维者、评审人员。术语沿用 PF 附录A（PeerFabric/基座、fabric-node、Gate 挂钩、Converter、转换器注册表、StreamRef、EventSink、tunnel 镜像、未认证流量预算、稳定虚拟 IP、allowed_peers、隐藏通告；v1.4 新增：虚拟房间分组 G、组权限池、组口令、组协调协议、双有效期、使用事件日志、单调 revision）；本文档新增术语见下表。

| 术语 | 含义 |
| -- | -- |
| 一次性命令 | fabric-cli 中以前台会话形态执行单一共享任务的命令（如 `tunnel open`），与 `serve` 常驻形态相对 |
| serve 形态 | 以一份配置文件声明式启动全部运行角色（连接域 + 共享面 + 可选服务角色）的常驻运行形态 |
| 部署物 | systemd unit、Dockerfile / 容器镜像、部署文档等服务端交付件 |
| 绑定包 | fabric_flutter：基座对 Flutter 生态的官方绑定交付物 |
| 三层交付面 | crate 族（Rust 上层）/ 绑定包（Flutter 上层）/ CLI 二进制（终端与运维）三类交付形态 |
| StreamCast（实时流域） | 基座第九类转换器：有界延迟的实时流传输载体（datagram 优先 + 反馈通道 + fan-out）；采集 / 编解码不属基座（PF 6.12 / FD-11） |
| 档位（自适应阶梯） | 分辨率 / 帧率 / 码率预设组合（FR-SCM-03 五档表）；发送端按网络反馈自动切换，滞回防振荡 |
| 自适应控制器 | 上层组件：消费基座反馈通道（RTT / 丢包 / 抖动 / 缓冲水位）驱动档位切换、旋转重协商与观端性能反馈 |
| 反向控制（反控） | 观看端向共享端注入指针 / 键盘事件的能力（Android 无障碍注入；iOS 系统不允许注入，仅观看） |
| provider / viewer | cast 会话双角色：发流端 / 观看端；一 provider 对 N viewer 经基座 fan-out |
| 组目录节点（G） | 创建分组的端以分组角色常驻（serve [group]），组 id = G PeerId 短 id；只做目录与协调——不中转组内流量、不裁决授权（PF v1.4 4.7） |
| 组权限池 | 成员登记条目的汇聚（owner × proto × target × 双有效期 × revision），登记即对全组开放（首版口径）；持久化 0600、重启恢复 |
| 组口令 | 入组凭据（复用 4.6 口令机制），含角色位（管理员/成员）；首版单个共享口令 + 管理员轮换；口令仅认证身份 |
| 双有效期 | AllowEntry 条目级 usage_ttl（使用有效期：每消费端按墙钟自首用起，到期硬限制、可续期）/ share_ttl（共享有效期：自开放起算，到期自动回收）；未设置 = 不过期 |
| 使用统计 | 权限维度记账（次数 / 时长 / 字节 / 最近一次），本地滚动日志（10k 条 / 10MB）+ 实时上报登记方 |

### 1.4 需求标识与优先级

- 功能需求按域分组编号：FR-CONN（连接）/ FR-SESS（会话）/ FR-CONV（转换）/ FR-GATE（管控挂钩）/ FR-CLI（命令行）/ FR-SRV（服务端）/ FR-BIND（绑定与复用）/ FR-CAST（实时流域）/ FR-SCM（屏幕共享上层适配口径）/ FR-GROUP（虚拟房间分组）/ FR-TTL（双有效期）/ FR-STAT（使用统计）/ FR-DISC（发现最小化）/ FR-SSH（轻量共享）/ FR-PRINT（打印共享）/ FR-CHAT（上层文字消息）/ FR-FS（上层文件传输，两组均 v1.4 新增）/ FR-PLAT（平台）；非功能需求编号 NFR-SEC / NFR-PERF / NFR-REL / NFR-MNT / NFR-COMP / NFR-OBS；验收标准编号 AC-M#（里程碑，含 AC-M5 / AC-M6）/ AC-BIND（绑定包）。
- 优先级：**P0** 红线级（缺失则项目定位不成立）；**P1** 里程碑交付级（对应 M1~M5 验收）；**P2** 实验或演进级（默认关闭 / 后续版本）。
- 每条需求标注来源：**承袭**（PF v1.1 既有口径的验收化）或**新增**（本文档依据指令基线或 PFRV 开放问题确立）。

---

## 2. 需求基线与指令登记

### 2.1 指令登记（原文）

| 日期 | 指令原文 | 登记分解 |
| -- | -- | -- |
| 2026-11-24 | "这是一个通用项目，需要兼容各平台，包含linux服务端，可以通过命令运行。" | R1 通用项目（不绑定单一上层，机制与命名对任意复用方中立）；R2 全平台兼容（Linux / Windows / macOS / Android / iOS 可构建可运行，差异成体系登记）；R3 Linux 服务端与命令行运行（服务角色具备服务端产品形态：CLI 启动、配置驱动、可守护化部署、服务级验收） |
| 2026-11-24 | "端间通信协议转换共享基座---出一个专门的需求文档和架构文档，相关项目文档单独一个文件夹存放" | 本文档与《架构文档》（PFA v1.0）的立项指令；基座项目文档集独立目录存放（版本管控台账已登记目录结构） |
| 2026-11-23 | "使用Flutter作为主开发架构，要能支持全平台（pc,移动），其中共享通信部分要作为核心模块，单独一个独立项目，后续其他项目可复用。本项目作为这个核心模块的上层应用" | 基座侧相关分解为 A3：共享通信部分=核心模块=本项目（PeerFabric），独立项目、可复用；上层应用（PeerCap 客户端）仅经公开契约与绑定包消费（FR-BIND 全组） |
| 2026-11-26 | "屏幕共享纳入方案，要求要详细且适配相关参数，例如自适应屏幕等" | R4 实时流域与屏幕共享：基座侧新增 StreamCast 实时流域传输面（FR-CAST 全组，机制见 PF v1.2 6.12）；上层屏幕共享适配参数口径（FR-SCM 全组：采集 / 编码 / 自适应 / 反控 / 隐私——实现属上层客户端，授权语义仍归上层 Gate 管线） |
| 2026-11-30 | "节点 = 端"去中心化权限共享需求描述（6 点，原文登记于 requirement.md v0.2 §1；6 项澄清同日确认落定） | R5 虚拟房间分组域与统计：分层口径 CLI-only 无 UI；FR-GROUP 全组（G 角色节点 / 组凭据 / 组权限池 / 组协调协议 / 成员治理 / 离线语义 / 多口令）；FR-TTL 全组（双有效期）；FR-STAT 全组（使用统计）；FR-DISC 全组（发现最小化）；机制落 PF v1.4 4.7 / 7.4，里程碑 M5 独立批次 |

### 2.2 需求基线分解与落点

| 基线 | 需求含义 | 本文落点 | 属性 |
| -- | -- | -- | -- |
| R1 通用项目 | 独立立项、可复用、授权中立；机制、默认值与命名对任意复用方中立 | 3.4 红线、FR-GATE 全组、FR-BIND-05/06；命名中立化登记为开放决策 D-REQ-01（第 18 章） | 承袭 + 新增（命名层） |
| R2 全平台兼容 | 五端可构建可运行；平台差异矩阵化登记；五端交叉编译 CI | FR-PLAT-01~06（含全平台支持矩阵） | **新增**（落 PFR-S3-05） |
| R3 Linux 服务端 + CLI | 服务角色 + serve 声明式启动 + 部署物 + 运维件 + 服务级验收 | FR-CLI 全组、FR-SRV-01~07 | **新增**（落 PFR-S3-06） |
| A3 核心模块独立复用 | 官方绑定包交付、复用三步、反向依赖禁止扩展至绑定包 | FR-BIND-01~07 | **新增**（落 PFR-S3-01） |
| R4 实时流域与屏幕共享 | 低延迟流传输载体 + 屏幕共享适配参数体系（自适应分辨率 / 帧率 / 码率、旋转、观端缩放、反控） | FR-CAST-01~06（基座传输面）、FR-SCM-01~08（上层适配口径；v1.4 扩至 FR-SCM-09 并作口径修订，归 R7）；平台矩阵补 StreamCast 行 | **新增**（本文档 v1.1） |
| R5 虚拟房间分组域与统计 | G 角色节点组建虚拟房间（权限共享池 + 组协调），成员凭组凭据入组互用；双有效期治理共享边界；使用统计双向可见；发现最小化 | FR-GROUP-01~07、FR-TTL-01~03、FR-STAT-01~04、FR-DISC-01~02 | **新增**（本文档 v1.2） |
| R6 轻量共享扩展（B3） | ssh 端口 tcp 特例纯授权语义 + 打印转换器与打印机名单授权 | FR-SSH-01~02、FR-PRINT-01~04 | 新增（本文档 v1.3；来源 requirement.md §8 批次 3 + 2026-11-30 M6 排期确认） |
| R7 上层业务会话承载 | 上层 Swallowdesk 三大业务会话上层承载定稿：文字消息双向同步（chat）、文件传输上层流程与软限（fs）、屏幕共享桌面三平台统一采集与 viewer 接入/断开提示（cast 上层口径）；v1.5 补远程控制（rc）输入事件承载 | FR-CHAT-01~03、FR-FS-01~05（第 14 章）；FR-SCM 口径修订（11.2 v1.4 修订标注）；FR-RC-01~07（14.3，v1.5 补） | **新增**（本文档 v1.4；来源 business-sessions-plan 批次① + PF v1.6 8.7，2026-12-02；架构落点 PFA v1.4 FD-14；v1.5 补 rc——rustdesk / crossdesk 对标调研，执行文档 127 条，2026-12-03，机制权威 PF v1.8 8.7.5，架构落点 PFA v1.6 FD-14 补注） |
| R8 TwinDesk 远程交互能力移植 | 参考开源项目 TwinDesk 的远程控制交互能力以"交互能力集移植"口径落地（保持"观看+控制"形态、不引入键鼠桥接；键鼠桥接/Mesh/通知/通话/ReZume/AirPlay 不做登记 follow-up）：cast 运行时调节与质量显示（FR-CAST-07）+ rc 输入增强（触摸/捏合/媒体键，FR-RC-08）+ 剪贴板文本双向同步（FR-CLIP-01~02，图片 follow-up）+ 被控端输入锁定与提示强化（FR-LOCK-01） | FR-CAST-07（11.1）；FR-RC-08（14.3）；14.4 FR-CLIP-01~02；14.5 FR-LOCK-01 | **新增**（本文档 v1.7；来源 TwinDesk 移植需求 2026-12-06，执行文档 171 条，计划 .trae/documents/twindesk-远程交互能力移植计划.md 已批准；机制权威 PF v2.0 8.7.3/8.7.5/8.7.6，架构落点 PFA v1.8 FD-16） |

### 2.3 与既有红线/非目标的相容性

沿用 PFRV v1.1 第 3 章结论（零冲突）：R1/R2/R3 是基座既有定位的**强化与验收化**——通用性即 PF 1.1 立项价值之二；全平台与 Rust 单二进制交叉编译、feature 门控（PF 6.1）相容；Linux 服务端与"relay 角色由使用者自行部署"（非目标第 5 条）边界一致，提供的是**自部署**服务端形态而非公共中继服务；CLI 即 PF 1.3 既定形态（不做 UI，仅 CLI）。R5 与既有红线/非目标零冲突（v1.2 澄清确认）：G 只做目录与协调、组内互用流量点对点直达、最终准入在登记方 Gate——授权中立红线不变；"不做房间业务语义"非目标保持（3.4 划界注记：基座承担目录与协调，业务世代/配额/逐次确认仍属上层）；CLI-only 分层口径与"不做 UI"一致。本文档全部新增需求不推翻任何既有设计决策；缺口均为交付面完整性补齐。R6 与既有红线/非目标零冲突——ssh 为 tcp 承载特例无新协议名（授权中立红线不变、默认拒绝内置），打印转换器经 Gate 名单通配与限速收敛物理动作滥用风险；屏幕共享不再重复实现（基座 StreamCast 已承载）。

---

## 3. 总体描述

### 3.1 产品前景与问题域

凡是"一台设备的资源给另一台设备用"的系统——能力授权共享、远程运维、设备面板、跨网协作工具——都要先解决同一组底层问题：任意网络拓扑（同网段 / 跨 NAT / 双对称 NAT）下的端到端加密连接；单连接上的多会话并发复用；本机 TCP 端口、UDP 服务、Unix socket、串口、USB 设备、文件、HTTP/MQTT 服务到对端可用形态的双向转换。这组问题与"授权给谁、允许用多少"无关，却是每个上层系统都要重复解决的部分。PeerFabric 把这组能力做成独立基座：连接与转换机制长期演进不被上层业务节奏绑架；授权语义与传输机制解耦后同一基座支撑多个上层应用；基座本身可独立使用（跨 NAT 端到端加密隧道与协议网关工具）。

### 3.2 运行角色与交付形态

| 运行角色 | 说明 | 启动方式 |
| -- | -- | -- |
| 对等节点 | 连接域 + 会话域 + 已注册转换器组成的数据面进程；可宿主于上层应用（同进程 FFI）或独立运行 | 上层应用装配 / fabric 一次性命令 |
| relay + rendezvous 服务角色 | 自部署的中继与登记点，双栈监听（QUIC UDP 4001 + TCP 4001），限额与名单准入 | `fabric relay run --config relay.toml` |
| 常驻共享节点（serve） | 以一份 fabric.toml 声明式启动全部角色：连接域参数 + 共享面（allow / tunnel / gw / tun）+ 可选服务角色 | `fabric serve --config fabric.toml`（**新增**，FR-SRV-01） |
| 上层无头服务端宿主 | 上层系统（如 PeerCap peercapd）的无头形态以基座为宿主同进程装配（PC4 8.4 / PC2 11.1 口径） | 上层自带入口，基座提供装配面 |

三层交付面（架构定义见 PFA 1.5 / FD-9）：**crate 族**（fabric-node / fabric-convert / fabric-tun / fabric facade，git 依赖锁定 rev，Rust 上层消费）；**绑定包 fabric_flutter**（随基座发布、独立 semver，Flutter 上层消费）；**CLI 单二进制 fabric**（终端用户与运维消费，含 Linux 服务端形态）。

### 3.3 用户与典型使用场景

| 用户 | 说明 | 典型场景 |
| -- | -- | -- |
| U1 独立终端用户 | 不安装任何上层系统，直接使用 fabric CLI | SC-1 两台机器跨 NAT 互连；SC-2 远程端口镜像（把本机 127.0.0.1 服务给对端用）；SC-3 docker.sock / ssh-agent 共享给对端；SC-4 HTTP API / MQTT broker 受控开放；SC-5 虚拟网卡互 ping（实验） |
| U2 上层应用开发者 | Rust 上层（crate 消费）或 Flutter 上层（绑定包消费），实现自有 Gate 策略 | SC-6 PeerCap 客户端（首个上层消费者）；SC-7 设备运维面板、批量共享工具等未来上层；SC-8 复用方三步接入（pub add → 初始化 + 注册 Gate → 订阅事件流）；SC-13 屏幕共享（手机屏 → PC 观看，上层 screencast 通道承载于 StreamCast） |
| U3 服务端运维者 | 在 Linux 服务器上部署服务角色与常驻共享节点 | SC-9 自建 relay / rendezvous（按地域就近、多实例横向扩展）；SC-10 服务器常驻共享面（serve + systemd / Docker 守护化）；SC-11 热加载白名单、优雅停机滚动升级 |
| U4 裁剪构建者 | 嵌入式或受限平台构建 | SC-12 feature 门控裁剪转换器子集构建 |

### 3.4 约束、红线与非目标

**红线（承袭 PF 头部与 1.5，P0，任何需求不得违反）**：

1. **授权中立**：fabric-* 不得出现令牌 / 策略 / 配额 / 审计类型；一切准入经 Gate 回调；
2. **反向依赖禁止**：fabric-* 不得 import 任何 peercap-*（上层 crate），CI 编译期检查；绑定包不得依赖 peercap 侧任何 Dart 包；
3. **协议命名权**：八个传输转换协议（tcp/udp/uds/serial/usb/httpapi/mqtt/cast）与组协调协议 /peercap/group/1.0.0（v1.2 随 R5 增补）的线上格式由本项目维护（前缀现状 `/peercap/`，命名中立化为开放决策 D-REQ-01）；`auth/ctrl/room/roster/chat/print/fs/clip/notify/plugin` 等业务协议由上层维护（v1.4 补 chat——`/peercap/chat/1.0.0` 由上层绑定包 fabric_flutter ChatConverter 注册，机制口径见 PF v1.6 8.7.1；v1.5 补 rc——`/peercap/rc/1.0.0` 由上层绑定包 fabric_flutter RcConverter 注册，机制口径见 PF v1.8 8.7.5）；
4. **技术红线**：不使用任何 WebView 系开发结构；
5. **默认拒绝内置**：未注册 Gate 全拒；未登记协议名的入站子流在网络层直接关闭；未通过 Gate 的转换请求不产生任何本机出站连接。

**非目标（承袭 PF 1.3 原文）**：不做授权语义（不签发/校验令牌、不做配额、逐单确认与审计存储，基座只提供会话事件流）；不做房间业务语义（roster、成员资格、世代轮换为上层概念；v1.2 划界注记：虚拟房间分组域的**目录与协调**——G 角色节点、组权限池、组协调协议——属基座机制（第 12 章 FR-GROUP 全组），而房间业务语义（业务世代、配额、逐次确认、成员资格审批）仍属上层；G 不做流量中转与授权裁决）；不做 UI（仅 CLI，托盘/GUI/移动端属上层）；不做插件生态（WASM 宿主属上层，转换器以原生 Rust trait 扩展）；不做公共中继服务（relay 角色由使用者自行部署）。

### 3.5 假设与依赖

依赖 rust-libp2p（MIT）行为组合与 QUIC 可用性（UDP 受限网络经 TCP 4001 双栈回退）；TUN 数据面依赖桌面管理员权限 / Android VpnService（企业终端管控可能拦截，定位实验特性默认关闭）；nusb 的 Android 支持仍在评估（必要时降级为仅消费、不提供）；boringtun 存在跟版成本（备选 wireguard-go 仅作行为备选不引入代码）；relay 带宽成本按团队规模预算（对称 NAT 场景依赖中继兜底）。

---

## 4. 功能需求：连接域（FR-CONN）

> 机制细节以 PF 第 4 章为准（本章为验收化转写）；全部承袭项。

| 编号 | 需求（P1·M1 除注明外） | 关键口径 | 来源 |
| -- | -- | -- | -- |
| FR-CONN-01 | 三级发现：L1 mDNS（同网段零配置）/ L2 rendezvous 登记点（跨网段首选）/ L3 Kademlia DHT（可选，默认关闭） | 查询间隔 5s；租约 2h / 续租 30min / 发现刷新 10min；L1 服务类型与 L2 命名空间现状值登记于 D-REQ-01②③ | 承袭 PF 4.1 |
| FR-CONN-02 | 隐藏通告选项：mDNS TXT 不携带上层房间标识，仅经 L2 发现 | 连接域参数开关，置位代价为同网段零配置互见失效 | 承袭 PF 4.1 |
| FR-CONN-03 | 登记点准入：rendezvous server 角色仅接受允许名单内 PeerId 登记 | 名单与 relay allowed_peers 同源配置 | 承袭 PF 4.1 |
| FR-CONN-04 | NAT 探测：autonat 定期探测自身 NAT 状态 | 探测周期 60s，置信阈值 3 样本 | 承袭 PF 4.2 |
| FR-CONN-05 | 打洞与中继回退链：可直连则直连；双方均在 NAT 后先经 relay 建连，dcutr 打洞升级，失败保持中继 | punch 窗口 10s / 重试 2 次；中继会话保留 30s 防抖；中继只见密文 | 承袭 PF 4.2 |
| FR-CONN-06 | 连接迁移：网络切换（Wi-Fi 切有线 / 移动网络）不断流 | QUIC 连接迁移，应用层无感 | 承袭 PF 4.2 |
| FR-CONN-07 | 连接状态机：Discovering / Dialing / Handshaking / Connected / Offline / Closed 传输层事实维护 | 空闲超时默认 5min 无活跃子流断开；Offline 重试 30s；授权视图（Authorized / Restricted 等）为上层叠加，不入基座状态 | 承袭 PF 4.3 |
| FR-CONN-08 | 双传输监听：QUIC（UDP）与 TCP 同时监听 | 默认均 4001；0 = 关闭对应传输 | 承袭 PF 4.4 / 4.5 |
| FR-CONN-09 | 连接域参数全量可配置（fabric.toml 承载，键名与 PF 4.5 参数总表一致） | listen / discovery / relay / idle / retry 全覆盖 | 承袭 PF 4.5 |
| FR-CONN-10 | relay 角色与准入：同一二进制运行 relay + rendezvous；预留限额与 PeerId 名单准入 | 单 Peer 预留 2h / 4Mbps，总预留 64 会话；allowed_peers 未配置时仅按配额（向后兼容）；流量快照每 60s 一条 JSON | 承袭 PF 4.4 |
| FR-CONN-11 ★ | 短 id：PeerId 确定性摘要前 16 hex 字符（SHA-256(peer_id.to_bytes()) 前 8 字节 hex），人可读配置与防冒充前缀比对 | 配置目标短 id 与实际连接 PeerId 短 id 不匹配即拒连；信任依据仍是完整 PeerId + Noise 握手 | **新增**（PF v1.3 4.6.1；用户指令 2026-11-28"端对端连接过于复杂，需在现有基础上简化"） |
| FR-CONN-12 ★ | id+口令连接认证：协议 /peercap/auth/1.0.0 强制首协议——连接建立后未验证前任何业务子流直接 CLOSE（TCP/QUIC 统一子流层覆盖）；验证失败立即断连整条连接；同一对端 5 次失败/分钟封禁 10 分钟（AUTH-001/002/003） | verified 为连接级内存状态（重连重新验证）；单向验证双向可用（出示对端口令后反向开子流直接可用）；所有入站连接统一要口令，relay/rendezvous 服务角色不受影响；属连接认证，资源授权仍归 Gate（FR-GATE 不变） | **新增**（PF v1.3 4.6.2/4.6.5） |
| FR-CONN-13 ★ | 服务端凭据管理：口令盐+SHA-256 哈希落盘（tokens.toml，不存明文）；token create（--fixed / --ttl 默认 24h）/ list / revoke；临时口令过期或撤销 → grants 与 allow.toml 条目连带删除、verified 复位、存量连接断开 | 错误码 AUTH-001 口令错/未登记、AUTH-002 信封非法、AUTH-003 过频封禁；grants 表（grants.toml）记录授权来源（固定口令/临时口令/手工 allow） | **新增**（PF v1.3 4.6.3） |
| FR-CONN-14 ★ | 发起端凭据与查询面：fabric peer add/list/rm 写 fabric.toml [[peer]]（id/addr/token/name）；tunnel open --token/--id 临时直传；dial 后持凭据自动发起 auth；fabric peers 与 status --json peers 数组（短 id/方向/经 relay/会话与字节/授权来源，读 runtime.json 运行态快照，stale 提示） | 口令验证通过 = 服务端自动登记 allow.toml 全协议条目（替代手工 allow add），协议级/目标级 ACL 仍按既有条目执行 | **新增**（PF v1.3 4.6.4/4.6.6） |

---

## 5. 功能需求：会话域（FR-SESS）

> 机制细节以 PF 第 5 章与附录B（帧格式权威定义）为准；全部承袭项。

| 编号 | 需求（P1·M1） | 关键口径 | 来源 |
| -- | -- | -- | -- |
| FR-SESS-01 | 多子流复用：一切转换器会话 = 一条 libp2p 子流（QUIC 流或 yamux 流），协议名即转换器注册名 | 子流建立 O(1)；版本协商取双方共同最高版本 | 承袭 PF 5.1 |
| FR-SESS-02 | 统一帧格式：len（u32 LE，payload ≤ 1 MiB）+ kind（DATA/CLOSE/ACK/PING/META）+ flags（EOM/URGENT）+ payload | 帧格式为两项目共同权威（PF 附录B），URGENT 保留给控制类帧优先投递 | 承袭 PF 5.2 |
| FR-SESS-03 | 逐流背压：写侧每子流 1 MiB 有界通道；读侧 governor 令牌桶（速率与突发 = 2×速率×0.1s） | 限速参数由上层按能力约束注入 | 承袭 PF 5.2 |
| FR-SESS-04 | 违规治理：帧解码失败 / 超长 / 非法 kind 计协议违规，累计 3 次断开并计入本地事件流 | 上层收到 Violation 事件后自行决定是否拉黑 | 承袭 PF 5.3 |
| FR-SESS-05 | 未认证流量预算：首次 Gate 放行通过前，累计解码信令 ≤ 64 KiB 或 ≤ 8 帧，超限直接断连（NET-003） | **预算先于一切策略执行**（资源保护优先于策略） | 承袭 PF 5.3 |
| FR-SESS-06 | 会话事件流（EventSink）：SessionOpened / SessionClosed（reason、bytes_tx/rx、duration）/ Violation / PeerEvent 完整上抛，供上层落审计与计量 | 基座不落审计，只上抛事实 | 承袭 PF 5.4 |
| FR-SESS-07 | 请求-响应类信令承载：u32 LE 长度前缀 + CBOR，单帧上限 16 MiB | 上层 Envelope 直接承载其上 | 承袭 PF 5.1 |
| FR-SESS-08 | 优雅与强拆双拆除接口：先发 CLOSE 帧再 abort 的优雅关闭；上层紧急切断等强拆路径可跳过 CLOSE 直接 abort | 两种拆除接口均须提供 | 承袭 PF 5.2 |

---

## 6. 功能需求：转换域（FR-CONV）

> 机制细节以 PF 第 6 章为准；转换器计数口径：**九类转换器（tcp/udp/uds/serial/usb/块流/httpapi/mqtt/cast）+ fabric-tun 数据面（TunIp）单列**（PF v1.2 起，v1.1 曾统一为八类，不得回退）。

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-CONV-01 | Converter 框架：proto / describe / open / abort 四方法 + 编译期注册表；feature 门控（tcp、serial…全默认开启，嵌入式可裁剪）；`/peercap/` 前缀为保留前缀，重名注册拒绝 | open 内禁止发起任何未在 cfg 白名单内的本机连接；实现内零授权语义 | P0 · M2 起 | 承袭 PF 6.1 |
| FR-CONV-02 | TcpForward 远程端口镜像：Gate 准入通过后才向目标发起真实连接（拒绝即不产生任何出站连接，防探测） | 目标白名单默认 127.0.0.1/32；并发会话默认 2；带宽与时段窗由上层注入；空闲 5min 关闭；错误段位 TP-001.. | P1 · M2 | 承袭 PF 6.2 |
| FR-CONV-03 | UdpSession 数据报会话化：会话表 (peer, dst_ip, dst_port)→socket；仅出站，禁广播/多播目标，禁源地址伪装（防反射放大） | 空闲 60s 回收；包速率默认 200 pps；会话时长上限默认 30min；错误段位 UDP-001.. | P1 · M2 | 承袭 PF 6.3 |
| FR-CONV-04 | UdsForward：path 先 realpath 再对白名单核对；Windows 等价物为 Named Pipe（`\\.\pipe\name`） | 默认会话 2、时长 30min；错误段位 UDS-001..；Windows 安全描述符差异需专项用例 | P1 · M2 | 承袭 PF 6.4 |
| FR-CONV-05 | SerialTap 串口透传：参数白名单（设备路径、波特率默认集合 9600/19200/38400/57600/115200、校验位、停止位）；数据帧原样透传 | 打开期间持文件锁（独占）；只读镜像环形缓冲（最近 1 MiB）供上层审计界面读取；错误段位 SER-001.. | P1 · M2 | 承袭 PF 6.5 |
| FR-CONV-06 | UsbTap USB 接口透传：nusb 枚举 VID:PID → claim 指定 interface（同一接口同时刻至多一个会话）→ 控制/批量传输按 op 透传 | 默认排除 mass-storage 类（防整盘暴露）；拔出即会话关闭并上抛事件；Android 支持评估中（必要时降级为仅消费、不提供）；错误段位 USB-001.. | P2 · M3·可收缩 | 承袭 PF 6.6 |
| FR-CONV-07 | BlockStream 文件块流：256 KiB 块 + SHA-256 逐块校验；接收端 ACK 窗口 4 块；断点续传键 = (job-id, 规范化路径, 块序号)（job-id 上层生成、META 承载、跨重连稳定，PSR-S3-04 定稿）（v1.4 注记：上层承载细化见第 14 章 FR-FS 全组——send/recv 流程、ResumeKey=(job_id, 规范化路径)、512MiB 上层软限（基座 1 TiB 上限不变）、接收目录、Gate target=规范化相对路径模式；机制权威 PF v1.6 8.7.2） | 未完成状态由上层持久化（基座只提供帧与校验机制）；错误段位 FS-001..（与上层 /peercap/fs 线上共用） | P1 · M3 | 承袭 PF 6.7 |
| FR-CONV-08 | HttpGw HTTP 反向代理：方法 + 路径模板 ACL（`*` 仅单段且仅末段，`**` 一律拒绝，未命中默认拒绝）；剥离 Cookie/Authorization/Host 头并附加固定受控头 | max_resp_bytes 默认 8 MiB；上游超时 30s；RPM 滑窗限速；**出站目标收敛三件套**——段位黑名单（169.254.0.0/16、fe80::/10、0.0.0.0/::）、域名解析锁定（漂移即拒，HTTP-003）、3xx 一律不跟随；受控头默认值登记于 D-REQ-01④；错误段位 HTTP-001.. | P1 · M3 | 承袭 PF 6.8 |
| FR-CONV-09 | MqttGw 主题代理：伪装客户端连真实 broker；CONNECT 时 client_id 强制改写为 `fabric-<会话ID前8>`（防冒充） | PUB/SUB 双白名单（`+`/`#` 通配，`#` 仅末层；`$SYS` 等保留前缀默认拒绝）；QoS 上限 1；消息速率限速；RETAIN 转发打标；错误段位 MQTT-001.. | P1 · M3 | 承袭 PF 6.9 |
| FR-CONV-10 | TunIp L3 虚拟网卡（实验，默认关闭）：稳定虚拟 IP 分配与成员加入顺序无关、成员退出不改变他端 IP；仅 mesh 内网段进 TUN，不劫持系统默认路由 | `ip = 10.66.0.(BLAKE3("<盐前缀>:" + mesh_id + ":" + peer_id) 取模 253 + 2)`，冲突二次哈希探测；网段 10.66.0.0/24；MTU 1280；boringtun 用户态封载；密钥与成员集合由上层注入；盐前缀现状值登记于 D-REQ-01⑤；接口命名平台自适应（v1.1a 澄清）：Linux/Windows `ftun-<mesh_id 前 10>`（恰 15 字符，合规 IFNAMSIZ），macOS 由内核分配 utun 名并本地记录映射；残留治理按 10.66.0.0/24 属主标记 + PID 状态文件识别，启动自检清理 + 退出卸载 | P2 · M3·实验 | 承袭 PF 6.10 |
| FR-CONV-11 | 新增转换器标准四步（机制扩展需求，全程有效）：实现 Converter → 协议名进附录B 双向同步 → 错误段位分配 → 单测 + 对拍器 + 性能基线 | 新增一类资源共享时连接、帧、流控、准入代码零改动 | P0 · 全程 | 承袭 PF 6.11 |
| FR-CONV-12 | 对端流量代理（SocksProxy，PF 6.13，v1.3 新增）：消费端 `tunnel open --proto socks` 本地 SOCKS5 监听（RFC 1928 无认证 + CONNECT，IPv4/域名/IPv6），每个 CONNECT = 一条 /peercap/socks/1.0.0 子流（open 信封 target=host:port）；提供端经 Gate 白名单 `--proto /peercap/socks/1.0.0 --target <单星通配|*>` 独立授予代理权限（与 proto tcp 分开；allow add 的 proto 为协议全名或 '*'），默认拒绝 | curl --socks5 经消费端走提供端出站成功；未授权目标回 05 02 且提供端零出站连接；本地监听仅绑 127.0.0.1；serve [[tunnel]] 同口径 | P1 · v1.3 | 承袭 PF 6.13 |

---

## 7. 功能需求：管控挂钩与本地安全基线（FR-GATE）

> 机制细节以 PF 第 7 章为准；本组为 R1 通用性的结构性保证（P0 级居多）。

**FR-GATE-01 Gate 挂钩（P0 · M1 骨架 → M2 完整）**
基座暴露准入回调接口：`admit(&StreamRequest) -> GateDecision`（Allow | Deny(reason) | Pending(ticket)）；StreamRequest 携带对端身份（Noise 握手已验证的 PeerId）、目标协议名、op（请求-响应类）与资源参数，供上层核对。基座只定义"何时必须问"，不定义"答案是什么"。
验收要点：任意上层可实现自有策略（令牌、白名单、人工确认……）而不改动基座；PeerCap 的 PolicyEngine 即其首个实现。
文档依据：承袭 PF 7.1 / FD-1。

**FR-GATE-02 默认拒绝（P0 · M1）**
未注册 Gate 时，一切 admit 位置直接 Deny——基座"开箱即安全"，共享能力必须由显式注入的策略打开；默认拒绝内置在基座，不依赖上层自觉。
验收要点：无 Gate 时一切共享被拒（AC-M1-03）。
文档依据：承袭 PF 7.1 / F4 / FD-3 第一道防线。

**FR-GATE-03 三必问时机（P0 · M1 → M2）**
① 子流建立（协议名 + 资源参数）；② 请求-响应类每个 op；③ 流式会话周期复核（默认 30s）——Gate 可借此撤回长会话，上层撤销 / 总开关语义即挂在此处。
文档依据：承袭 PF 7.1。

**FR-GATE-04 Pending 挂起语义（P1 · M2）**
Gate 可返回"待定"（如上层人工确认弹窗），基座挂起请求并计时（默认 60s 超时即 Deny），不阻塞其他会话；票据提前 resolve 通道的签名级定义为开放决策 D-REQ-03（A-PF-3，M2 验收前定稿）。
文档依据：承袭 PF 7.1；Pending 语义映射对齐 PC2 F.3 / PC4 3.2。

**FR-GATE-05 本地准入与出站防护（P0 · M1）**
入站：未登记协议名的子流网络层直接关闭（未知协议不可达）；未通过 Gate 的转换请求不产生任何本机出站连接（防探测）。本地镜像监听（tunnel acceptor）默认只绑定 127.0.0.1，显式配置才对局域网开放。未认证流量预算（FR-SESS-05）先于 Gate 执行。
文档依据：承袭 PF 7.2 / FD-3 第二、三道防线。

**FR-GATE-06 最小 Gate（P1 · M1）**
fabric-cli 自带最小 Gate：`allow.toml` 白名单（PeerId × 协议名 × 资源模式），未列出的一律拒绝——独立使用形态的最小安全（R1/R3 交叉需求）。
文档依据：承袭 PF 7.1 / 9 章。

---

## 8. 功能需求：独立使用与命令行（FR-CLI）

> 基座不装任何上层系统即可完成"两台机器互连 + 端口转发 + 协议网关"的全部操作（PF F5）；命令树机制细节以 PF 第 9 章为准，命令口径统一为 PFA 5.1 权威版。

**FR-CLI-01 命令树（P1 · M1 骨架 → M3 完整）**
覆盖身份、发现、准入、转发、网关、组网、服务角色、常驻形态与状态全部操作类别；统一以 `fabric <子命令>` 单二进制形态调用（命令树权威定义见 PFA 5.1；`relay` 角色统一为 `fabric relay run`，消除 PF v1.1 中 `fabric-relay` 与 `relay run` 双口径——落 PFR-S3-06 证据①）。
文档依据：承袭 PF 9 章 + **新增**（口径统一）。

**FR-CLI-02 配置文件（P1 · M1）**
`fabric.toml` 承载连接域参数（键名与 PF 4.5 一致）；`allow.toml` 承载最小 Gate 白名单；两者均为人可读 TOML，路径可经命令行参数指定。
文档依据：承袭 PF 9 章。

**FR-CLI-03 机器可读状态输出（P1 · M1）**
`fabric status --json` 输出结构化运行态（连接数、活跃会话、共享面、限额水位），供脚本与监控消费；输出 schema 见 PFA 5.3。
文档依据：承袭 PF 9 章 + **新增**（schema 化）。

**FR-CLI-04 独立可用性（P0 · M1）**
不依赖任何上层系统：身份生成（Ed25519，PeerId 展示）、发现、准入、转发、网关、TUN 全部经 CLI 可达；与同类工具（rathole / bore / WireGuard 系）的差异定位见 PF 9 章对比表。
文档依据：承袭 PF F5 / 9 章。

**FR-CLI-05 一次性命令与 serve 同源（P1 · M1）**
一次性命令（`tunnel open` 等）与 `serve` 常驻形态共享同一内核装配 API（架构决策 FD-8，PFA 2.6）：一次性命令 = 单角色、前台、无守护的 serve 特例。两者行为差异（前台占用、日志输出、信号处理）仅为壳层差异。
文档依据：**新增**（落 PFR-S3-06②，架构口径 PFA 4.2）。

---

## 9. 功能需求：Linux 服务端形态（FR-SRV）

> 本章为 R3（"包含linux服务端，可以通过命令运行"）的验收化，**全部新增**（落 PFRV PFR-S3-06 四缺口）；架构落点见 PFA 第 4 章。服务端一等平台为 Linux（x86_64 / aarch64），Windows / macOS 桌面可运行服务角色但为非目标形态。

**FR-SRV-01 serve 声明式启动（P0 · M1 最小集）**
`fabric serve --config fabric.toml` 以一份配置启动全部角色：连接域参数 + 共享面声明（allow 准入 / tunnel 转发 / gw http 与 gw mqtt 网关 / tun 组网）+ 可选 relay 服务角色。服务器长跑无需逐命令包装；声明式模型见 PFA 4.2。
验收要点：一份 fabric.toml 拉起"连接 + 共享面 + 服务角色"全部配置角色；缺省共享面时等价于纯服务角色节点。
文档依据：**新增**（落 PFR-S3-06 缺口②）。

**FR-SRV-02 守护化部署物（P1 · M1 systemd / M4 Docker）**
M1 交付 systemd unit 示例（含网络依赖顺序、SIGHUP 重载、故障重启）；M4 交付 Dockerfile（多阶段构建）、容器镜像发布物与部署文档。部署物随版本发布，拉起即用。
验收要点：systemd/Docker 拉起即用（部署冒烟，AC-M1-05 / AC-M4-04）。
文档依据：**新增**（落 PFR-S3-06 缺口③）。

**FR-SRV-03 优雅停机（P0 · M1）**
SIGTERM / SIGINT 触发统一停机时序：停止接受新连接与新子流 → 逐活跃会话发 CLOSE（超时窗口后 abort）→ 资源卸载（镜像监听关闭、relay 预留释放、TUN 接口与路由清理）→ 进程退出（exit 0）。TUN 残留治理（启动自检清理）既有机制并入该时序。
验收要点：kill 后无残留监听 / TUN 接口 / 路由表项（AC-M1-06）。
文档依据：**新增**（落 PFR-S3-06 缺口③；时序图 PFA 4.3）。

**FR-SRV-04 配置热加载（P1 · M1 最小集，M2 完整）**
SIGHUP 触发 `allow.toml` 与共享面增量声明的重载，重载期间存量会话不受影响；非法配置拒绝加载并保留旧配置，日志告警。
验收要点：SIGHUP 后白名单变更即生效（AC-M2-05）。
文档依据：**新增**（落 PFR-S3-06 缺口③）。

**FR-SRV-05 健康面（P1 · M1）**
最小健康口径 = `status --json`（探活与水位）+ tracing 结构化 JSON 日志 + 每 60s 流量快照（连接数 / 转发字节）；healthz HTTP 探针列为演进项（P2），M1 不承诺。
文档依据：**新增**（落 PFR-S3-06 缺口③）。

**FR-SRV-06 服务级长稳验收（P1 · M4）**
7×24h soak：常驻内存平稳无泄漏、句柄无增长；断电重启恢复：进程被 kill -9 或断电后重启，TUN 残留自检生效、rendezvous 租约续期正常、共享面自动恢复。
验收要点：soak 报告随 M4 发布（AC-M4-05 / AC-M4-06）；常驻内存 ≤ 40 MiB（NFR-PERF-03）在长跑下验证。
文档依据：**新增**（落 PFR-S3-06 缺口④）。

**FR-SRV-07 上层无头服务端宿主（P1 · M1 装配面）**
基座为上层系统无头形态提供宿主：上层无头服务端（如 PeerCap peercapd）以基座为宿主同进程装配，经 UDS / Named Pipe JSON-RPC 控制面接受 Flutter UI 接入（PC4 8.4 / PC2 11.1 口径）；基座 UdsForward 是数据面转换器（把 docker.sock 等本机资源共享给对端），与上层控制面（本机进程管理 IPC）职责分立。
文档依据：**新增**（落 PFRV 7.2 衔接口径建议）。

---

## 10. 功能需求：语言绑定与上层复用（FR-BIND）

> 本章为 Flutter 架构指令 A3 分解（"共享通信部分要作为核心模块，单独一个独立项目，后续其他项目可复用"）在基座侧的验收化，**全部新增**（落 PFRV PFR-S3-01 交付面缺口）；架构落点见 PFA 第 6 章；上层对端锚点为 PC3 FR-A3 / PC4 第 3 章。**v1.6 消费形态修订 = 基座 C ABI 通用二进制资产**（fabric-ffi，机制权威 PF v1.9 §8.8）：上层消费从跨仓源码依赖改为二进制资产消费（GitHub release 五端资产），FR-BIND-01/02/06/07 修订标注、FR-BIND-08 新增，Dart API 注解面冻结不变。

**FR-BIND-01 官方 Flutter 绑定包 fabric_flutter（P0 · M1 最小骨架 → M4 全量）**
基座新增交付物：flutter_rust_bridge 注解层（Rust）+ Dart 包（类型映射 / 事件 Stream / GateProxy / 平台脚手架），随基座发布、独立 semver；M1 最小骨架，M4 全量并附带 semver 承诺。
**v1.6 修订标注（不覆盖历史口径）**：绑定包**迁出基座 workspace、随 Swallowdesk 仓独立交付**（基座交付面改为 fabric-ffi 二进制资产，PF v1.9 8.1）；Dart API 注解面冻结不变，协议知识零复制。
验收要点：绑定包列入基座里程碑交付物（PFA 8.1）；Dart API 与基座版本配套矩阵登记于绑定包 CHANGELOG。
文档依据：**新增**（落 PFR-S3-01；PC4 2.3 / 9.3）。

**FR-BIND-02 五端动态库产物（P1 · M2 全量）**
编译产物覆盖五端：Linux / Android（.so）、macOS（.dylib）、Windows（.dll）、iOS（.xcframework）；M1 至少验证 Linux .so 与 Android .so（上层 W2 集成即需），M2 五端全量并纳入 CI。
**v1.6 修订标注（不覆盖历史口径）**：五端通用二进制改由**基座 fabric-ffi 资产**交付（fabric-ffi-{tag}-* 五端资产全内含 fabric.h，PF v1.9 8.8 / FR-BIND-08）；绑定包自身交付物收敛为"基座 FFI 静态库静态链接 + 自身 dylib"单产物（Swallowdesk macOS 经 Bundle Framework 嵌入 app）。
文档依据：**新增**（对齐 PC4 2.2 五端动态库构建链）。

**FR-BIND-03 异步 Gate 裁决桥接（P0 · M2）**
GateProxy 实现基座 Gate trait 的 Rust 侧代理：`admit()` 转投上层（Dart）策略引擎异步裁决，带桥接层超时守护（2s 可配置，超时按 Deny 处理，默认拒绝语义——PC4 9.3 补齐参数），裁决结果 Allow/Deny/Pending 回注基座；Pending 票据的产生与 resolve 全在上层，GateProxy 只透传。桥接超时（2s）与基座 Pending 挂起计时（60s）为两层独立计时。
文档依据：**新增**（PC4 3.3 / 9.3；PC2 F.3）。

**FR-BIND-04 事件流映射（P1 · M1 骨架 → M3 全量）**
基座 EventStream（PeerConnected / PeerDisconnected / StreamInbound / Violation / AddressChanged）与 EventSink（会话开/关/字节数）统一映射为 Dart 广播 Stream；上层订阅即得连接、会话与违规事件。
文档依据：**新增**（PC4 3.3）。

**FR-BIND-05 复用三步与最小示例（P0 · M4）**
任意 Flutter 项目复用路径：`flutter pub add fabric_flutter` → 初始化 FabricNode 并注册自有 Gate 实现 → 订阅事件 Stream——三步即得完整共享通信能力（连接、会话、转换、组网），全程不出现 PeerCap 业务概念（令牌、口令、配额、审计语义零泄漏）。最小示例工程与 API 文档随包交付。
验收要点：示例工程仅依赖绑定包即完成最小端间共享通信（对齐 PC3 10.3 AC-G3 / NFR-9）。
文档依据：**新增**（PC4 2.3 / 3.4）。

**FR-BIND-06 反向依赖禁止扩展（P0 · M1 起 CI）**
绑定包不得依赖 peercap 侧任何 Dart 包（依赖审计进 CI）；绑定包 Rust 侧仅包装 fabric facade 公开 API，禁止触及基座 crate 内部。
**v1.6 修订标注（不覆盖历史口径）**：Rust 侧升级为**"仅 FFI 声明"**——native/fabric_flutter Cargo 依赖面**零基座 crate**（含 fabric facade / fabric-ffi），FFI 为链接期二进制依赖不进 Cargo 依赖图；正向检查 = src/ffi/ extern "C" 声明层 + build.rs 静态链接 libfabric_ffi 声明在位；审计脚本（scripts/audit-bind.sh）随绑定包迁至 Swallowdesk 仓，本地与 CI 同口径。
文档依据：**新增**（对齐 PC4 3.4 / 8.2 C7）。

**FR-BIND-07 Rust 上层直连消费（P0 · M1）**
非 Flutter 的 Rust 上层可直接经 git 依赖锁定 rev 消费 crate 族（fabric facade 为推荐消费面）；M4 起 semver 兼容承诺，破坏性变更提前一个里程碑通告并双版本并行一个周期。
**v1.6 修订标注（不覆盖历史口径）**：通用项目消费面新增 = **cdylib dlopen + fabric.h 直调**（非 Rust crate 依赖路径，PF v1.9 8.8 消费形态）；Rust crate 族直连消费口径不变。
文档依据：承袭 PF 8.1（版本策略）+ **新增**（消费面显式化）。

**FR-BIND-08 ABI 稳定性与版本锚定（P0 · M4）——v1.6 新增**
基座 `ffi_version()` 返回 ABI 契约号（fabric-ffi 构建期常量）；上层消费方显式 pin 基座资产 tag（Swallowdesk release.yml `FABRIC_FFI_TAG` 环境变量），升级须显式改 pin 且**本地 DTO 契约对拍测试通过**（cargo test -p fabric_flutter --lib，vendor 资产与本地绑定层版本错位即红）；fabric.h 契约头结构与符号变更 = BREAKING（基座 CHANGELOG 通告制）。
文档依据：**新增**（PF v1.9 8.8；基座 CHANGELOG 版本策略 FR-BIND-07 口径延续到 FFI 资产面）。

---

## 11. 功能需求：实时流域与屏幕共享（FR-CAST / FR-SCM）

> 本章为 2026-11-26 指令"屏幕共享纳入方案，要求要详细且适配相关参数，例如自适应屏幕等"的验收化（R4 基线）。分组口径：**FR-CAST 为基座 StreamCast 实时流域传输面需求**（机制权威 PF v1.2 6.12 / FD-11）；**FR-SCM 为屏幕共享适配参数口径**——采集 / 编码 / 自适应 / 反控的实现属上层客户端职责（授权语义归上层 Gate 管线），本节将参数登记为权威口径供上层实现与验收对齐（对端锚点：PC4 v2.0 第 6 章；上层 screencast 能力通道随 PC1/PC2 v2.3 入册）。

### 11.1 基座传输面（FR-CAST）

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-CAST-01 | StreamCast 会话模型：协议名 `/peercap/cast/1.0.0`；provider（发流）/ viewer（观看）双角色；provider 1:N viewer 经基座 fan-out | 默认并发观众 3、会话时长上限 60min（Limits 注入可调）；错误段位 CAST-001（会话超限）/ CAST-004（fan-out 上限） | P1 · M3 | **新增**（PF 6.12） |
| FR-CAST-02 | 双承载：视频帧 datagram 优先（QUIC datagram，分片 ≤1200 B，帧头 12 B = session_id 4 + seq 4 + timestamp 4），乱序 / 丢失不重传，由上层"最新帧优先"消化；控制与音频走可靠流（ACK 路径） | datagram 不可用（TCP+Noise 兼容传输）时整帧降级走 DATA 帧（payload ≤1 MiB，单帧视频量级足够） | P1 · M3 | **新增** |
| FR-CAST-03 | 观端反馈通道：viewer → provider 每 500ms 一条 16 B 定长反馈帧（RTT / 丢包率 / 抖动 / 渲染缓冲水位） | 反馈帧违规计 CAST-003；反馈通道走可靠流；反馈数据仅供上层自适应控制器消费，基座不据此改流 | P1 · M3 | **新增** |
| FR-CAST-04 | 档位切换对齐：provider 以 META 帧标记档位边界，viewer 丢弃跨档位旧帧 | 防花屏；档位表与滞回阈值属上层策略（FR-SCM-03），基座只保证边界标记可靠到达 | P1 · M3 | **新增** |
| FR-CAST-05 | 撤销即断流：Gate 周期复核（30s）覆盖 cast 会话；Gate Deny / abort 强拆 ≤10s 停止发送并向全部 viewer 上抛 SessionClosed；viewer 侧 ≤1s 清屏提示 | 对齐上层撤销传播 ≤10s 口径；撤销只阻断后续帧，不追溯已看内容 | P0 · M3 | **新增** |
| FR-CAST-06 | 中继与限额口径：cast 经 relay 受单 Peer 4Mbps 预留约束（PF 4.4），高码率由上层自适应降档消化；专用 relay 可经配置上调预留（默认值不变） | 码率上限经 governor 令牌桶承载；会话字节数 / 时长经 EventSink 完整上抛供上层计量与审计 | P1 · M3 | **新增** |
| FR-CAST-07 ★ | cast 运行时调节与质量显示（v1.7 新增，TwinDesk 远程交互能力移植）：画质档位与显示器中途可调，观看窗实时质量面 | 绑定包 `cast_update(tier?, screen_id?)`：共享态传入采集线程，capture_loop 循环头读态逐帧生效（tier 重算档位参数 / screen 重枚举 Monitor 按 id 匹配，失败保持旧屏）；无活动 provide 报错；**质量显示**：fps（帧到达间隔滑动平均）/ 码率（JPEG 字节累计/秒）上层 Dart 统计（零基座改动），**延迟**经 cast 转换器 op 白名单扩展 `stats`（观众→provider 时间戳回显 stats_ack，观众端转 StatsRtt 事件上抛 RTT）；机制权威 PF v2.0 8.7.3 v2.0 修订 | P1 · 随上层 cast 批次 | **新增**（PF v2.0 8.7.3；TwinDesk 移植 2026-12-06） |

### 11.2 屏幕共享适配参数口径（FR-SCM，上层职责登记）

> 本节参数为**上层客户端实现与验收的对齐口径**：基座不实现采集 / 编解码 / 自适应（FD-11）；何时允许共享、confirm 模式、配额由上层 Gate 与 12 步管线裁决，本节仅登记建议映射。术语对齐：档位 = 分辨率 / 帧率 / 码率预设组合；滞回 = 升降档判据的防振荡窗口。
>
> **v1.4 注记（口径分层，不覆盖历史口径）**：依 business-sessions-plan 批次① + PF v1.6 8.7.3（用户全平台口径 2026-12-02），FR-SCM-01 / 02 / 03 / 05 的 v1 落地口径以其下**v1.4 修订标注**为准（桌面三平台统一 Rust 侧采集 + 三档 JPEG + viewer 接入/断开提示），原五端采集矩阵 / H.264 编码 / 五档自适应阶梯 / 反控保留为历史口径与长期目标态；新增 FR-SCM-09。

**FR-SCM-01 采集矩阵（P1 · 随上层里程碑）**

| 平台 | 采集 API | 关键约束 |
| -- | -- | -- |
| Android 8.0+ | MediaProjection + VirtualDisplay | 系统弹窗授权；前台服务（类型 mediaProjection）+ 常驻通知；Android 14+ 需 FOREGROUND_SERVICE_MEDIA_PROJECTION 权限 |
| iOS 14+ | ReplayKit Broadcast Upload Extension | 系统级屏幕录制指示（红条）；扩展进程采集，帧经 App Group 传回主进程；**仅观看**（系统不允许注入触摸事件） |
| Windows 10+ | Windows Graphics Capture（WGC）/ DXGI Desktop Duplication | WGC 需 10 1803+；边框 / 光标捕获开关 |
| macOS 12+ | ScreenCaptureKit（12.3+）/ CGDisplayStream | TCC 屏幕录制权限授权流；窗口级排除列表 |
| Linux | PipeWire + xdg-desktop-portal（Wayland 必经 portal 授权）；X11 走 XSHM / XDamage | Wayland 无 portal 授权即不可采集（平台硬约束） |

**FR-SCM-01 v1.4 修订标注（保留上表为平台差异登记，不覆盖历史口径）**：采集口径修订为**桌面三平台 macOS / Windows / Linux 统一 Rust 侧实现**（用户全平台口径 2026-12-02）——Rust 侧采集 crate（scrap / screen-capture 选型经批次① spike 定）+ JPEG 编码，一套代码三平台编译；Android / iOS 采集随移动端 FFI 绑定排期 follow-up（requirement「全平台分批」既定口径，登记非砍掉）；macOS 屏幕录制 TCC 权限预检 + 引导属上层职责（开发宿主手动授权），Windows DXGI / Linux X11 先行、Wayland 缺口 v1 明示（补位方案经 spike 核实后登记 follow-up）。机制权威 PF v1.6 8.7.3。

**FR-SCM-02 编码参数（P1）**：H.264 High Profile / Level 4.1 为主档（基线兼容性最好），H.265 / AV1 列演进项；硬编优先（Android MediaCodec / iOS VideoToolbox / Windows Media Foundation / macOS VideoToolbox / Linux VAAPI·NVENC），软编回退 openh264；GOP ≤ 2s；IDR 强制触发时机：新 viewer 加入、档位切换、会话恢复、撤销后重开；码率经编码器动态调节接口调整（如 MediaCodec PARAMETER_VIDEO_BITRATE，不重启编码器）；编码侧延迟预算 ≤ 40ms。
**FR-SCM-02 v1.4 修订标注（不覆盖历史口径）**：v1 落地口径为 **JPEG 编码（质量 ~70）**——采集帧 Rust 直入基座 FrameSink（单帧 ≤1 MiB-12），provide 方向帧流不跨 FFI；watch 方向 Rust→Dart StreamSink→Flutter 渲染，吞吐阈值 ≥10fps@720p（批次① spike 实测依据）；原 H.264 High Profile 硬编优先口径调整为长期目标态，随五档自适应阶梯一并 follow-up。机制权威 PF v1.6 8.7.3。

**FR-SCM-03 自适应档位与切换判据（P1——"自适应屏幕"核心口径）**

| 档位 | 分辨率 | 帧率 | 目标码率 | 适用路径 |
| -- | -- | -- | -- | -- |
| P0 高清 | 源分辨率（≤1920×1080） | 60fps | 8 Mbps | 直连 |
| P1 标准 | 1280×720 | 60fps | 5 Mbps | 直连 / 优质 relay |
| P2 流畅 | 1280×720 | 30fps | 3 Mbps | relay |
| P3 省流 | 960×540 | 30fps | 1.5 Mbps | 弱网 relay |
| P4 极限 | 640×360 | 30fps | 0.8 Mbps | 中继兜底（4Mbps 预留内） |

切换判据与滞回（防振荡）：**降档立即**——丢包率 > 5% 或 RTT > 250ms 或渲染缓冲 > 150ms 任一命中；**升档需连续 3 个 5s 采样窗口**——丢包 < 1% 且 RTT < 80ms 且缓冲 < 60ms 全部满足；每次切换 ≤ 1 档 / 5s；带宽估计优先取 QUIC 传输层反馈，基座反馈通道（FR-CAST-03）数据兜底；码率低于 500kbps 自动暂停推流并提示，恢复后自动续流。
**FR-SCM-03 v1.4 修订标注（保留上表五档为演进目标态，不覆盖历史口径）**：原五档自适应阶梯与切换判据**改为 follow-up 目标态**——v1 档位三档可选（UI 层）：**480p@10fps / 720p@15fps（默认）/ 1080p@15fps**（JPEG，PF v1.6 8.7.3）；滞回 / 升降档判据与 META 档位边界标记机制（FR-CAST-04）保留，随自适应控制器一并 follow-up。

**FR-SCM-04 屏幕自适应（P1）**：① 旋转 / 分辨率变化——竖横屏切换触发 VirtualDisplay 重建 + 编码器重启（重协商 ≤ 1s，先以 P2 起步再按判据升档，IDR 对齐防花屏）；② 观看端显示——letterbox 保持源纵横比、手势缩放 0.5x~3x、DPI 感知渲染；③ 观端性能反馈——解码队列 > 2 帧即经反馈通道请求降档；④ 首帧策略——viewer 加入后 ≤ 300ms 出首帧（IDR 直发）。

**FR-SCM-05 反向控制（P2 · 可选开关）**：PC → 手机注入指针 / 滚轮 / 键盘事件；事件 ≤ 64 B、速率 ≤ 100Hz；Android 经无障碍服务（AccessibilityService.dispatchGesture）注入，需用户授权无障碍；**iOS 排除**（系统不允许事件注入，平台矩阵登记"仅观看"）；反控授权独立于观看（op = `screen.control`），建议首次 per-op 确认、会话内 auto。
**FR-SCM-05 v1.4 修订标注（不覆盖历史口径）**：反控随原五档自适应阶梯**改为 follow-up 目标态**——v1 不含反控（Gate allow 直接可看，viewer 接入提示见 FR-SCM-09）。

**FR-SCM-06 音频（P2 · 默认关）**：AAC-LC 48kHz 64~128 kbps，走可靠流承载；Android AudioPlaybackCapture（API 29+，用户授权）；桌面 WASAPI loopback / CoreAudio / PulseAudio；iOS 经 ReplayKit 随 Broadcast Extension 混入。

**FR-SCM-07 隐私、授权与撤销联动（P0）**：共享发起端先走各平台系统采集授权流（FR-SCM-01）；共享期间发起端常驻状态指示（Android 前台通知 / iOS 系统红条 / 桌面悬浮提示）；confirm 建议映射——`screen.start` / `screen.watch` 为 per-op（屏幕内容高度敏感，不宜 auto），`screen.control` 首次 per-op、会话内 auto；配额建议以"分钟"（观看时长）或 MB（流量）计；撤销 / 总开关断流 ≤ 10s（FR-CAST-05）；共享会话全量进审计链（基座 EventSink 事实 + 上层语义）。
**FR-SCM-07 v1.4 修订标注（不覆盖历史口径）**：viewer 接入口径修订——**Gate allow 直接可看（无请求-同意信令）**，接入提示由共享方（被看端）弹窗承载（FR-SCM-09，v1.4 新增）；本条 per-op confirm 建议映射保留为上层可选策略，撤销 / 总开关断流 ≤10s 口径不变。

**FR-SCM-09 viewer 接入/断开提示（P1 · 随上层批次①；v1.4 新增）**：共享方（被看端）在 viewer 接入 / 断开时**弹窗提示**——Gate allow 直接可看、无请求-同意信令（PF v1.6 8.7.4：target='*'，档位/方向在第二帧 CastOp，非 Gate 维度）；感知依据为**基座最小补 ViewerJoined / ViewerLeft 事件**（Channel viewers 计数点已有，CastHub::provide 返回值增发事件通道，批次③步骤 1 前实施，机制权威 PF v1.6 8.7.3），上层订阅事件驱动弹窗；Feedback 首帧感知判定不可靠（首帧延迟 500ms / 反馈为网络指标非身份 / 断开无特征 / 多观众不可分），不作为接入判定依据。

**FR-SCM-08 多观众与演进项（P2）**：v1 单编码流 + 基座 fan-out，档位取全部观众"最劣公共档"；per-viewer simulcast（两档并发编码）、录制、窗口级区域共享（macOS SCK / Windows WGC 原生能力，其余平台上层裁剪）列演进项。

验收标准见 17.3（AC-M3-05~07）。

---

## 12. 功能需求：虚拟房间分组域与统计（FR-GROUP / FR-TTL / FR-STAT / FR-DISC）

> 本章为 2026-11-30 需求描述（R5 基线，requirement.md v0.2 登记、6 项澄清同日确认）的验收化，**全部新增**。机制权威：**FR-GROUP → PF v1.4 4.7**（虚拟房间分组域）；**FR-TTL → PF v1.4 7.4.1**（AllowEntry 双有效期）；**FR-STAT → PF v1.4 7.4.2**（使用事件与统计）；**FR-DISC → PF v1.4 4.1**（L1 发现开关与应答最小化）。红线划界（与 3.4 一致）：G 只做目录与协调——不做流量中转（组内互用流量点对点直达）、不做授权裁决（最终准入永远在登记方 Gate，默认拒绝兜底）；授权中立红线不变；分层口径为 CLI-only 无 UI（托盘 / GUI / 移动端属上层）。里程碑归属 **M5（独立批次，不对齐 W 轴）**，验收见 17.5。

### 12.1 虚拟房间分组模型（FR-GROUP）

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-GROUP-01 ★ | 角色节点 G：创建分组的端以分组角色常驻（`serve [group]`，与 relay 角色同进程并存）；**创建者 = 管理员**；G 是使用者自部署的普通节点（非托管服务） | 组 id = G 节点 PeerId 短 id（4.6.1 形态，不引入独立 id 体系）；`group create` 输出组 id + 组口令 | P1 · M5 | **新增**（PF v1.4 4.7.1） |
| FR-GROUP-02 ★ | 组凭据：入组 = 对 G 的 id+口令连接认证（复用 4.6 机制与 AUTH-001/002/003 口径）；组口令含角色位（管理员 / 成员） | 首版单个共享组口令（成员凭 `--name` 备注区分），管理员可 `group rotate` 轮换（断开全部成员、凭新口令重入）；按成员独立签发属后续批次 | P1 · M5 | **新增**（PF v1.4 4.7.2） |
| FR-GROUP-03 ★ | 组权限池 = 成员登记条目汇聚（owner × proto × target × 双有效期 × revision），登记即对全组开放（条目级成员限定属后续批次） | 池持久化于 G 节点（`~/.fabric/group_pool.toml`，0600，重启恢复）；快照入组即得 | P1 · M5 | **新增**（PF v1.4 4.7.3） |
| FR-GROUP-04 ★ | 组协调协议 `/peercap/group/1.0.0`：动作集 register / update / revoke / leave+remove / snapshot / use / usage；**推拉结合 + 单调 revision**（变更即时推送、入组 / 重连拉全量快照、落后即重拉补偿）；同 owner × proto × target 重复登记幂等覆盖 | use 仅返回登记方短 id + 可达地址（元数据），消费端据此**点对点直连**——组内互用流量不经 G 中转；usage 汇聚组视图统计（12.3） | P1 · M5 | **新增**（PF v1.4 4.7.3） |
| FR-GROUP-05 ★ | 成员治理：管理员移除成员（`group remove`）与轮换口令；成员登记 / 更新 / 撤销**自己的**条目、自愿退出（`group leave`）；**成员永不自动移除**（不设离线超时） | 池写校验：非 owner 写入拒绝（GROUP-002）；移除 / 退出 → 条目整批回收 + 在建会话断开 + 成员表除名（revision+1 广播） | P1 · M5 | **新增**（PF v1.4 4.7.4） |
| FR-GROUP-06 ★ | 离线语义：G 离线 = 房间暂不可用（池不可写、新成员不可见、use 应答不可达）；成员可按本地缓存快照尝试点对点使用；登记 / 撤销动作本地排队、G 恢复后重试 | 登记方离线：其条目仍可见但使用不可达（点对点拨号失败），不做代替；目录与登记方白名单不一致时**以登记方 Gate 为准** | P1 · M5 | **新增**（PF v1.4 4.7.5） |
| FR-GROUP-07 ★ | 多口令并存：组口令可凭 `--name` 备注区分、单独 revoke（4.6.3 既有机制延伸）；口令仅认证身份，不携带资源授权语义 | 错误段位 GROUP-001（凭据 / 角色非法）/ GROUP-002（非 owner 写入）/ GROUP-003（信封违规），独立计数不入违规治理通道 | P1 · M5 | **新增**（PF v1.4 4.6.3 / 4.7.6） |

### 12.2 共享条目双有效期（FR-TTL）

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-TTL-01 ★ | AllowEntry 双有效期：`usage_ttl`（使用有效期）/ `share_ttl`（共享有效期）两个可选字段；**未设置 = 不过期**（向后兼容现状条目） | 落在最小 Gate allow.toml 条目语义扩展；Gate trait 与开放契约零变更（授权中立红线不变；自定义 Gate 的双 TTL 语义由上层自持） | P1 · M5 | **新增**（PF v1.4 7.4.1） |
| FR-TTL-02 ★ | 使用有效期：按墙钟自该消费端**首次使用**起算的**硬限制**——到期立即断开该端该权限在建会话 + 拒绝新子流；条目本身保留、其它消费端不受影响 | 可经 `allow renew` 重置墙钟起点（条目保留语义下的恢复操作）；裁决在登记方（Gate 放行入口 + 周期复核） | P1 · M5 | **新增**（PF v1.4 7.4.1） |
| FR-TTL-03 ★ | 共享有效期：自条目**开放（登记）**起算，到期自动回收——条目下线 + 断开在建会话，历史使用统计保留可查 | 组内登记条目由 G 与登记方各自本地到期回收（双定时器互为冗余，广播仅同步可见性） | P1 · M5 | **新增**（PF v1.4 7.4.1） |

### 12.3 使用统计（FR-STAT）

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-STAT-01 ★ | 本地使用日志：会话事件流新增权限维度记账（准入 / 关闭 / 时长 / 字节），本地持久化 | 默认 `~/.fabric/usage/`，滚动保留 10k 条 / 10 MB，聚合值不受滚动影响 | P1 · M5 | **新增**（PF v1.4 7.4.2） |
| FR-STAT-02 ★ | 双向上报：使用事件**实时上报权限登记方**（组内经 usage 动作汇聚组视图）——登记方与消费端各自维护本地统计，双向可见 | 复用事件通道承载；基座只记账事实、不落审计语义 | P1 · M5 | **新增**（PF v1.4 7.4.2） |
| FR-STAT-03 ★ | 统计最小集：使用次数 / 累计时长 / 字节量 / 最近一次时间；逐次明细（每会话）可查 | CLI 为最小查询面；UI 呈现属上层（不做 UI 非目标不变） | P1 · M5 | **新增**（PF v1.4 7.4.2） |
| FR-STAT-04 ★ | 查询面扩展：`fabric peers` / `status --json` 增加权限维度——源端视角（开放权限 → 被哪些端用）、消费端视角（可用权限 → 我的用量）、组视图经 `group pool` | 三视图（源端 / 消费端 / 组）一致可查 | P1 · M5 | **新增**（PF v1.4 7.4.2 / 9 章） |

### 12.4 发现最小化（FR-DISC）

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-DISC-01 ★ | mDNS 显式配置开关，**默认关闭**——显式开启才启用同网段零配置互见 | 与 FR-CONN-02 隐藏通告互补：隐藏通告为"开启 mDNS 但不携带房间标识"，本条为"默认根本不开" | P1 · M5 | **新增**（PF v1.4 4.1） |
| FR-DISC-02 ★ | 发现应答最小化：mDNS 应答仅暴露 PeerId + 地址，不携带任何权限信息 | 节点名仅本地备注、不进应答 | P1 · M5 | **新增**（PF v1.4 4.1） |

---

## 13. 功能需求：轻量共享扩展（FR-SSH / FR-PRINT）

> 本章为 2026-11-30 M6 排期确认（requirement.md §8 批次 3"系统能力：打印/屏幕共享/ssh 端口 tcp 特例"）B3 轻项的验收化，**全部新增**；里程碑归属 **M6（独立批次）**。屏幕共享已由基座 StreamCast 实时流域承载（第 11 章 FR-CAST-01~06），本章不重复实现。机制权威：**FR-SSH → PF v1.5 6.14**（SshShare——ssh = tcp 端口特例纯授权语义）；**FR-PRINT → PF v1.5 6.15**（PrintGw——打印转换器）。架构落点 PFA v1.3 FD-13（轻量共享扩展架构与命令树补录）。红线划界（与 3.4 一致）：授权中立红线不变——ssh 为 tcp 承载特例、无新协议名与授权语义类型（allow 保留字授权），打印经 Gate 打印机名单通配裁决；默认拒绝内置兜底（FR-SSH-02 零出站对齐 3.4 红线 5）。验收见 17.7。

### 13.1 SSH 授权语义（FR-SSH）

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-SSH-01 ★ | ssh = **tcp 端口特例、纯授权语义**：无新协议名（线上复用 `/peercap/tcp/1.0.0` 子流，TcpForward 同款搬运与限速）、无新转换器；授权 = `allow add <peer> --proto tcp --target ssh`（target=`ssh` 为**保留字**，仅匹配字面量、不落入 host:port / 通配模板匹配） | 消费端 `tunnel open <local_port> --via <peer> --proto ssh`（无需 --target）；serve `[[tunnel]] proto="ssh"` 声明式同口径；出站目标 = 本机 sshd（fabric.toml `[ssh] port` 默认 22 可配置） | P1 · M6 | **新增**（PF v1.5 6.14；requirement.md §8 批次 3 + 2026-11-30 M6 排期确认） |
| FR-SSH-02 ★ | 默认拒绝与零出站：未授权 target=ssh 的子流拒绝，且提供端不产生任何本机出站连接（对齐 3.4 红线 5"默认拒绝内置"口径） | 错误段位复用 `TP-` 现行口径（目标拒绝 / sshd 不可达），不新增段位 | P1 · M6 | **新增**（PF v1.5 6.14） |

### 13.2 打印共享（FR-PRINT）

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-PRINT-01 ★ | PrintGw 打印转换器：协议名 `/peercap/print/1.0.0`（附录B 登记）；request-response 动作集 list / submit / status（list 返回打印机名称 / 默认标记 / 状态摘要；submit 返回 job_id；status 查询 queued / printing / done / failed） | **PrintBackend trait 后端抽象**：macOS/Linux CupsBackend（lpstat 枚举 + lp 提交，子进程调用 + 超时控制）；Windows 打印队列编译门控、实机待环境（首版 Windows 构建不含）；CLI `print` 命令族（list / submit / status） | P1 · M6 | **新增**（PF v1.5 6.15；requirement.md §8 批次 3 + 2026-11-30 M6 排期确认） |
| FR-PRINT-02 ★ | Gate target = **打印机名单单星通配**：`allow add <peer> --proto print --target "HP-*"` 或 `--target *`；**list 仅返回可见集**（不可见打印机不进清单，防枚举探测）；submit / status 按名单精确裁决；默认拒绝 | list 仅返回 Gate 过滤后可见集；名单外打印机提交拒绝（PRINT-001）且不产生本机打印动作 | P1 · M6 | **新增**（PF v1.5 6.15） |
| FR-PRINT-03 ★ | 限界与显式注册：单任务负载 ≤ 16 MiB、并发任务默认 2、RPM 限速（governor）——打印属**物理动作**，名单通配 + 限速收敛滥用风险 | **显式注册**（不进 Registry::builtin 静默集——打印后端强依赖本机打印环境，静默注册无意义）：serve fabric.toml `[[print]] backend="cups"` 声明式启用 | P1 · M6 | **新增**（PF v1.5 6.15） |
| FR-PRINT-04 ★ | 错误段位 `PRINT-001~003` | PRINT-001 打印机不可见 / 不存在；PRINT-002 任务提交失败（后端拒绝 / 假脱机失败）；PRINT-003 信封 / 参数违规 | P1 · M6 | **新增**（PF v1.5 6.15） |

---

## 14. 功能需求：上层业务会话承载（FR-CHAT / FR-FS / FR-RC / FR-CLIP / FR-LOCK）

> 本章为 business-sessions-plan 批次①（上层 Swallowdesk 三大业务会话 chat / fs / cast 上层承载定稿，2026-12-02）与 PF v1.6 8.7 的验收化，**全部新增**。归属口径：chat / fs Converter 全部在**上层绑定包 fabric_flutter** 注册（`Registry::new()` 自建注册表 + 显式 register，**不进 fabric-convert builtin**，基座零改动）——应用协议归上层是 PF v1.5 L1013 既定口径；基座交付的仍是传输、准入与调度机制（Converter trait / open_stream / blockstream / StreamCast / Gate）。cast 上层采集口径见 11.2 FR-SCM（v1.4 修订标注）。三协议均经 Gate 审计、不走 tcp 旁路——权限视图、使用统计、撤销传播与既有协议同维度一致（PF v1.6 8.7.4）。红线划界（与 3.4 一致）：授权中立红线不变——本地历史 / 接收目录 / 512MiB 软限均为上层职责，基座零感知；Gate target 口径定稿：chat='*'（连接准入即可收发）/ fs=规范化相对路径模式 / cast='*'（机制权威 PF v1.6 8.7.4）。**v1.5 注记**：本章增 14.3 节远程控制（FR-RC-01~07，第四上层业务会话协议）——机制权威 PF v1.8 8.7.5（rustdesk / crossdesk 对标调研定稿，执行文档 127 条，2026-12-03），形态对齐 chat（上层绑定包 rc.rs 注册、基座零改动预期）。

### 14.1 文字消息（FR-CHAT）

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-CHAT-01 ★ | 文字消息双向同步：协议名 `/peercap/chat/1.0.0`（红线 3 业务协议，上层维护）；**双向对称**（两侧均可发起，无 request-response 角色、无回执语义——送达确认属上层 UI 呈现）；一条子流承载整个聊天会话（不按消息建流），DATA → 上层 ChatMsgEvent 事件，CLOSE/EOM → 会话结束（上层标记离线） | DATA payload 内信封 = **[len u32 LE][UTF-8 JSON]**：`{"msgId": "<uuid v4>", "ts": <unix_ms>, "text": "<消息正文>"}`——msgId 为发送端生成的幂等去重键（渲染层按 msgId 去重，网络层不重传不确认）、ts 为发送端墙钟毫秒（仅展示用途，顺序以 DATA 帧到达序为准）、text 受统一帧 1 MiB 约束（超限由上层分片为多条消息）；信封解析失败静默丢弃该帧并计数（尽力而为面，不作协议违规断连，无专有错误段位） | P1 · 随上层批次① | **新增**（PF v1.6 8.7.1；business-sessions-plan 批次① 2026-12-02） |
| FR-CHAT-02 ★ | Gate target = `'*'`（无资源维度——连接准入即可收发）；默认拒绝内置兜底 | 经 Gate 审计不走 tcp 旁路：权限视图 / 使用统计 / 撤销传播与既有协议同维度一致（PF v1.6 8.7.4）；设备页 protoOptions 增 chat 显示名 | P1 · 随上层批次① | **新增**（PF v1.6 8.7.1 / 8.7.4） |
| FR-CHAT-03 ★ | 本地历史**仅存本地**、限 200 条（shared_preferences），**P2P 无云端漫游**——上层职责，基座零感知 | Converter 归上层绑定包 fabric_flutter（ChatConverter 经 `Registry::new()` 自建注册表 + 显式 register，**不进基座 builtin**，`FabricNode::new` registry 外部注入，无需基座 getter；架构落点 PFA v1.4 FD-14） | P1 · 随上层批次① | **新增**（PF v1.6 8.7.1；架构落点 PFA v1.4 FD-14） |

### 14.2 文件传输（FR-FS）

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-FS-01 ★ | 文件传输上层承载：协议名 `/peercap/fs/1.0.0` 上层维护（附录B 注记既有口径）；绑定包 FsConverter 包装基座 blockstream send_file / recv_file（Converter 归上层、块流机制归基座 FR-CONV-07）。**send 流程**：上层生成 job_id（uuid，跨重连稳定）→ open_stream 拨号 + 首帧 OpenRequest（params = 规范化相对路径）→ 对端 Gate 先验 → 块传输（256 KiB 块 + SHA-256 逐块校验，BEGIN META 携带 total_len）→ 完成 CLOSE | **recv 流程**：FsConverter open → blockstream recv_file 落盘至**接收目录**（上层设置项「默认接受文件目录」持久化，默认 `~/Downloads/Swallowdesk`）→ 每块校验 + set_watermark → 完成 clear；块流参数与未完成状态持久化口径承袭 FR-CONV-07（机制权威 PF v1.6 6.7 / 8.7.2） | P1 · 随上层批次①（块流机制 M3） | **新增**（PF v1.6 8.7.2；business-sessions-plan 批次① 2026-12-02） |
| FR-FS-02 ★ | 断点续传：**ResumeKey = (job_id, 规范化路径)**（基座续传键 (job-id, 规范化路径, 块序号) 之上的上层封装，job-id 跨重连稳定） | v1 用 InMemoryResumeStore（同进程跨重连）；持久化 resume store 登记 follow-up | P1 · 随上层批次① | **新增**（PF v1.6 8.7.2） |
| FR-FS-03 ★ | 进度事件：blockstream 无内建进度回调——经 `SessionStats`（send/recv 的 stats 参数）累计 add_tx / add_rx，上层 **100ms 轮询 snapshot** 发 TransferEvent | **进度单调递增至 100%**；发送侧总量以 BEGIN.total_len 计 | P1 · 随上层批次① | **新增**（PF v1.6 8.7.2） |
| FR-FS-04 ★ | **512MiB 上层软限**：接收 Converter 收 Begin 后判 `total_len > 512 MiB` → 拒绝并断流（上层策略，提示对端与用户）；发送端 UI 同步提示超限 | **基座 MAX_TOTAL_LEN 1 TiB 上限不变**（FS-001 口径不动）——软限为上层策略，非基座机制变更 | P1 · 随上层批次① | **新增**（PF v1.6 8.7.2） |
| FR-FS-05 ★ | Gate target = **规范化相对路径模式**（OpenRequest params；`'*'` 单段通配，allowfile glob_single_star 口径） | 两层防御：先验 = Gate（基于拨号声明的准入）；后验 = BEGIN 实际路径一致性 + 512MiB 软限（接收 Converter 职责）；经 Gate 审计不走 tcp 旁路（PF v1.6 8.7.4） | P1 · 随上层批次① | **新增**（PF v1.6 8.7.2 / 8.7.4） |

### 14.3 远程控制（FR-RC）（v1.5 新增）

> 本章 14.3 节为"远程控制（rc）"新功能先落文档后编码（2026-12-03，rustdesk / crossdesk 对标调研定稿，执行文档 127 条）的验收化，**全部新增**。机制权威：**PF v1.8 8.7.5**（/peercap/rc/1.0.0 上层承载规范）。归属口径：RcConverter 归**上层绑定包 fabric_flutter 新增 rc.rs**（`Registry::new()` 自建注册表 + 显式 register，**不进 fabric-convert builtin**，基座零改动预期，对齐 chat 归属口径）；错误段位 RC-00x 定义在 rc.rs 内（对齐 chat 错误段位归转换器文件的口径）。与 11.1 StreamCast（FR-CAST）组合使用（观看画面 + 注入输入），协议面相互独立；授权口径经用户决议 2026-12-03 定稿（Gate 准入 + 弹窗提示 + 一键断开，**不引入请求-同意信令**）。

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-RC-01 ★ | 控制端输入事件转发：协议名 `/peercap/rc/1.0.0`（红线 3 业务协议，上层维护）；**独立双向子流承载单向输入事件流**——控制端（viewer）`open_tunnel_stream(addr, RC_PROTO, "*", …)` 拨号成功后持续发送输入事件流，被控端（provider）拨入读循环逐信封注入本机；**无角色协商信封**（对齐 chat：open 即事件流，方向语义由拨号方决定）；一条子流承载整个控制会话（不按事件建流） | 信封 = **[len u32 LE][UTF-8 JSON]**（DATA 帧 payload 内），事件集六类：鼠标移动 `{"t":"mm","x":<0-1>,"y":<0-1>}` / 按下抬起 `{"t":"md"|"mu","x","y","b":0|1|2}`（0=左/1=右/2=中）/ 滚轮 `{"t":"mw","dy":<i32>}` / 键盘 `{"t":"kd"|"ku","ch","hid"}`（ch=可打印字符 Unicode、hid=u32 USB HID usage，二者至少其一）；线上键码 / 坐标标准 = crossdesk 调研口径（**坐标归一化 0-1**、**键码平台无关**）；**无 mods 字段**——修饰键为独立 kd/ku 事件序列；Converter 归上层绑定包 fabric_flutter rc.rs（不进基座 builtin，`FabricNode::new` registry 外部注入） | P1 · 随上层 rc 批次 | **新增**（PF v1.8 8.7.5；rustdesk / crossdesk 对标调研，执行文档 127 条，2026-12-03） |
| FR-RC-02 ★ | 被控端本机注入：enigo **0.6.1** crate 逐信封注入 | ch → `Key::Unicode(ch)`（enigo 按当前布局翻译，三平台通用）；hid → enigo 命名变体映射表（Return/Backspace/Delete/Escape/Tab/Space/方向键/Home/End/PageUp/PageDown/F1-F12/修饰键 Control/Shift/Meta/Option 等，**映射表定义在 rc.rs**）；鼠标 b → `Button::Left/Right/Middle`；滚轮 dy → `scroll(dy, Axis::Vertical)`；坐标归一化 → 被控端主显示器 enigo Abs 坐标换算（macOS = CGEvent points 口径，Windows/Linux = 物理像素；spike 已证 enigo macOS Abs 直接 CGEvent post CGPoint，Retina 换算实现时实测校准） | P1 · 随上层 rc 批次 | **新增**（PF v1.8 8.7.5） |
| FR-RC-03 ★ | Gate 授权与弹窗提示：Gate allow 条目准入（target=`'*'`，无资源维度——连接准入即可控制，对齐 chat）；默认拒绝内置兜底 | 经 Gate 审计不走 tcp 旁路（权限视图 / 使用统计 / 撤销传播与既有协议同维度一致，PF v1.6 8.7.4 口径）；被控端弹窗提示"正在被控制"——**ControlledStart / ControlledStop 事件上抛**（对齐 cast ViewerJoined 口径）；**不引入请求-同意信令**（用户决议 2026-12-03，与 cast 口径一致——Gate 放行即准入，UI 层提示 + 可断开）；设备页 protoOptions 增 rc 显示名 | P1 · 随上层 rc 批次 | **新增**（PF v1.8 8.7.5；用户决议 2026-12-03） |
| FR-RC-04 ★ | 被控端一键断开：被控端 UI 一键终止控制会话 | **aborts 强拆信号 + CLOSE**（对齐 chat FR-SESS-08 强拆路径）；断开后控制端子流关闭、会话结束 | P1 · 随上层 rc 批次 | **新增**（PF v1.8 8.7.5） |
| FR-RC-05 ★ | 违规断连与限速防御 | 非法信封（JSON 解析失败 / 事件类型未知 / 字段非法）→ **report_violation 违规计数，累计 3 次断连**（FR-SESS-04 口径）；被控端 **RateWindow 高吞吐限速**（mousemove 可达 120Hz，速率上限实现时定）；拨号超时 **15s**（DIAL_TIMEOUT 对齐 chat/cast）；**无独立 idle 超时**（沿用绑定包 chat 先例，随子流关闭而结束） | P1 · 随上层 rc 批次 | **新增**（PF v1.8 8.7.5） |
| FR-RC-06 ★ | TCC 引导：enigo 注入失败上抛引导事件 | macOS 辅助功能 TCC 缺失时 `InputError::NoPermission` → 上抛引导事件（对齐 cast ProviderError TCC 屏幕录制引导口径，上层引导用户授权）；**连续失败 N 次断会话（N 实现时定）** | P1 · 随上层 rc 批次 | **新增**（PF v1.8 8.7.5） |
| FR-RC-07 ★ | capabilities 透出：注册即自动透出 | PeerVerified 广播口径不变（PF v1.7 4.6.2 能力交换机制直接覆盖，无新增交换面）；对端 `peers` / grants 树可见 rc 能力行（消费端授权树对端能力驱动 + 记账事实 merge 口径，PFA FD-14） | P1 · 随上层 rc 批次 | **新增**（PF v1.8 8.7.5） |
| FR-RC-08 ★ | 输入增强（v1.7 新增，TwinDesk 远程交互能力移植）：事件集六类扩至十一类 | 新增事件：触摸三件套 `{"t":"td"|"tm"|"tu","x","y"}`（触摸=左键映射：td→ButtonDown / tm→MouseMoveAbs / tu→ButtonUp，ToDesk 口径，x/y 0-1 校验同 mm）/ 捏合 `{"t":"pz","s":<f32>}`（s>0，注入 Ctrl+滚轮，步数按 |s| 阈值折算）/ 媒体键 `{"t":"mk","code":<u8>}`（白名单 1~8：播放暂停/上下曲/音量/静音/亮度，enigo Media 映射表定义于 rc.rs，平台不支持按 RC-004 计失败）；**RateWindow 240 事件/s 不变**（触摸 move 上层 Ticker 节流 ≤60/s 兜底）；非法字段（s≤0 / code 越白名单 / 坐标越界）仍 RC-005 计数 | P1 · 随上层 rc 批次 | **新增**（PF v2.0 8.7.5；TwinDesk 移植 2026-12-06） |

### 14.4 剪贴板同步（FR-CLIP）（v1.7 新增）

> 本节为"TwinDesk 远程交互能力移植"（2026-12-06，执行文档 171 条，R8）的验收化，**全部新增**。机制权威：**PF v2.0 8.7.6**（/peercap/clip/1.0.0 上层承载规范）。归属口径：ClipConverter 归**上层绑定包 fabric_flutter 新增 clip.rs**（`Registry::new()` 自建注册表 + 显式 register，**不进 fabric-convert builtin**，对齐 chat/rc 归属口径）；实现形态完整复用 chat 泛 FFI 泵模式；错误段位 CLIP-001~002 定义在 clip.rs 内（对齐 chat/rc 错误段位归转换器文件口径）。

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-CLIP-01 ★ | 剪贴板文本双向同步：协议名 `/peercap/clip/1.0.0`（红线 3 业务协议，上层维护）；任一端剪贴板变更即推送到对端，**双端对称**（两侧均可发起，对齐 chat 双向形态） | 信封 = **[len u32 LE][UTF-8 JSON]**（DATA 帧 payload 内）`{"ts":<unix_ms>,"text":"<文本>"}`；**文本先行**（单帧受统一帧 1 MiB 约束）——图片剪贴板（base64 分片，TwinDesk 上限 10MB）登记 follow-up 不进本轮；上层交互口径 = 开关化：开启后轮询系统剪贴板（内容 hash 比对防自回环：本端刚推送 hash 入 recent 集合，收到自己 hash 不写入）→ 发送；收到事件 → Clipboard.setData 本机剪贴板 | P1 · 随上层 clip 批次 | **新增**（PF v2.0 8.7.6；TwinDesk 移植 2026-12-06） |
| FR-CLIP-02 ★ | Gate 授权与防御 | Gate target=`'*'`（无资源维度——连接准入即可推送，8.7.4 v2.0 增补行；经 Gate 审计不走 tcp 旁路）；非法信封（JSON 解析失败/字段缺失）→ 违规计数**累计 3 次断连**（FR-SESS-04 口径）；拨号超时 15s；**无独立 idle 超时**（随子流关闭而结束，对齐 chat/rc）；capabilities 注册即自动透出（对齐 FR-RC-07 口径）；设备页 protoOptions 增 clip 显示名 | P1 · 随上层 clip 批次 | **新增**（PF v2.0 8.7.6；TwinDesk 移植 2026-12-06） |

### 14.5 被控端管控（FR-LOCK）（v1.7 新增）

| 编号 | 需求 | 关键口径 | 优先级 / 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| FR-LOCK-01 ★ | 被控端输入锁定与提示强化（v1.7 新增，TwinDesk 远程交互能力移植） | **输入锁定**：被控端 UI"锁定本机输入"开关 → 绑定包 `rc_block_local_input(enable)`——rdev::grab 全局钩子 consume 全部键鼠事件、disable 退出线程（幂等，不叠加）；macOS 需辅助功能权限（运行时检测，缺失→BlockInputError 事件上抛上层 toast 降级提示）；Windows/Linux 编译门控保留、实机验证登记待办（不阻塞本轮）；**提示强化**：被控端弹窗升级常驻条——控制者设备名 + 连接时长持续显示（可最小化为顶栏），一键断开保留（FR-RC-04 既有） | P1 · 随上层 clip 批次 | **新增**（TwinDesk 移植 2026-12-06；基座 fabric_flutter lockin.rs） |

---

## 15. 平台兼容性需求（FR-PLAT）

> 本章为 R2（"需要兼容各平台"）的验收化，**全部新增**（落 PFRV PFR-S3-05，吸收上轮 S4-01 iOS 项）；矩阵架构权威定义见 PFA 3.1（与本表同源互引）。

**FR-PLAT-01 全平台支持矩阵（P0 · 文档级立即生效）**
基座（crate 与二进制）须在 Linux / Windows / macOS / Android / iOS 五端可构建、可运行；能力域 × 平台的交付状态以矩阵登记（支持 / 降级 / 排除三态 + 差异口径），基座侧权威矩阵如下（与 PFA 3.1 同源）：

| 能力域 / 交付物 | Linux（x86_64 / aarch64） | Windows 10+ | macOS 12+ | Android 8.0+ | iOS 14+ |
| -- | -- | -- | -- | -- | -- |
| 连接域（发现/打洞/中继/迁移） | 支持 | 支持 | 支持 | 支持（L1 组播锁约束） | 支持（本地网络权限约束） |
| 会话域（帧/背压/预算/事件） | 支持 | 支持 | 支持 | 支持 | 支持 |
| TcpForward / UdpSession / BlockStream / HttpGw / MqttGw | 支持 | 支持 | 支持 | 支持 | 支持 |
| UdsForward | 支持（UDS） | 支持（Named Pipe） | 支持（UDS） | 排除（无对位语义） | 排除（无对位语义） |
| SerialTap | 支持（ttyS*/ttyUSB*） | 支持（COM 口） | 支持（/dev/tty.usb*） | 经 UsbTap 域评估（USB 串口） | 排除（无串口形态） |
| UsbTap | 支持 | 支持 | 支持 | 评估中（必要时降级为仅消费、不提供） | 仅消费、不提供 |
| TunIp（实验，默认关闭） | 支持（管理员 / CAP_NET_ADMIN） | 支持（wintun + 管理员） | 支持（utun + 管理员） | 支持（VpnService） | 对位 NEPacketTunnelProvider（实验评估，默认关闭口径不变） |
| StreamCast（实时流域：传输 / 准入 / fan-out） | 支持 | 支持 | 支持 | 支持 | 支持 |
| fabric-cli / serve / relay 角色一等形态 | 支持（服务端一等形态） | 可运行（非目标形态） | 可运行（非目标形态） | 排除（经绑定包） | 排除（经绑定包） |
| fabric_flutter 动态库 | .so | .dll | .dylib | .so | .xcframework |

文档依据：**新增**（落 PFR-S3-05；iOS 行闭环上轮 S4-01；对齐 PC4 6.1 五端矩阵方向；v1.1 补 StreamCast 行落 R4）。

**FR-PLAT-02 平台差异登记义务（P0 · 全程）**
任何能力在任一平台的降级或排除必须以矩阵单元格口径登记（差异原因 + 降级语义），禁止散点表述；矩阵变更随版本修订记录。
文档依据：**新增**。

**FR-PLAT-03 五端交叉编译 CI（P1 · M1 起）**
CI 构建矩阵覆盖五端目标 + linux-aarch64（服务端），每里程碑全绿；产物冒烟（构建产物可启动、status --json 可应答）。
验收要点：五端交叉编译 CI 全绿（AC-M1-07）。
文档依据：**新增**（落 PFR-S3-05 整改③；上层五端冒烟 AC-G1 依赖此清单）。

**FR-PLAT-04 feature 门控裁剪（P1 · M1 起）**
转换器逐个 feature 门控（全默认开启，嵌入式构建可裁剪）；裁剪构建须通过编译与对应裁剪用例。
文档依据：承袭 PF 6.1（验收化）。

**FR-PLAT-05 平台差异细则（P1 · 随对应里程碑）**
① UdsForward Windows Named Pipe 安全描述符差异（M2 专项用例）；② SerialTap 移动端口径（Android USB 串口归 UsbTap 域、iOS 不适用）；③ UsbTap Android nusb 评估与降级；④ TUN 权限（桌面管理员 / Android VpnService / iOS NEPacketTunnelProvider 对位）；⑤ mDNS 移动端约束（Android 组播锁、iOS 本地网络权限）随 D-REQ-02 一并落笔。
文档依据：**新增**（整合 PF 6.4/6.6/6.10 散点 + PFRV S3-05 证据）。

**FR-PLAT-06 依赖平台支持面标注（P1 · 文档级）**
依赖清单（nusb、tokio-serial、tun-rs + boringtun 等）须标注各平台支持面，作为矩阵的佐证层。
文档依据：**新增**（落 PFR-S3-05 整改②）。

---

## 16. 非功能需求（NFR）

| 编号 | 需求 | 验收口径 | 里程碑 | 来源 |
| -- | -- | -- | -- | -- |
| NFR-SEC-01 | 端到端加密：一切数据面与控制面流量端到端加密（QUIC 优先，TCP + Noise 兼容），中继与登记点只见密文 | 抓包验证中继无明文；Noise 握手验证静态密钥（PeerId = 公钥哈希，无 CA 无口令） | M1 | 承袭 PF 1.4 / 7.3 |
| NFR-SEC-02 | 防探测三防线：未注册 Gate 全拒；未登记协议名网络层关闭；未过 Gate 不产生出站连接 | AC-M1-03；TcpForward 拒绝时无 SYN 发出 | M1 | 承袭 PF FD-3 |
| NFR-SEC-03 | HttpGw 出站目标收敛：段位黑名单 + 域名解析锁定 + 禁跟随重定向 | HTTP-003 拒绝用例（域名漂移、3xx） | M3 | 承袭 PF 6.8 |
| NFR-SEC-04 | TUN 残留治理：接口命名约定 + 启动自检清理 + 退出卸载 | 断电重启后无残留接口与路由表项（AC-M4-06） | M3 | 承袭 PF 6.10 |
| NFR-SEC-05 | 模糊测试：cargo-fuzz 覆盖 Frame 与各转换器解析器 | fuzz 48h 无 crash | M4 | 承袭 PF 11 |
| NFR-PERF-01 | 吞吐：回环 ≥ 1 Gbps；跨机 ≥ 200 Mbps | iperf 对拍，基线记录入库 | M2 | 承袭 PF 11 |
| NFR-PERF-02 | 断线重连 ≤ 30s（含发现重试） | 网络矩阵用例 | M1 / M4 | 承袭 PF 11 |
| NFR-PERF-03 | 常驻内存 ≤ 40 MiB（fabric 进程） | 性能基线 + 7×24h soak 复验 | M2 → M4 | 承袭 PF 11 + **新增**（soak 复验） |
| NFR-PERF-04 | 子流建立 O(1)：子流建立与拆除对上层是常数操作 | 时延基线记录 | M1 | 承袭 PF F2 |
| NFR-PERF-05 | 实时流延迟与自适应：直连端到端 ≤ 150ms / 经 relay ≤ 400ms；档位切换滞回无振荡（5min 内振荡 ≤ 1 次）；撤销断流 ≤ 10s | netem 矩阵 + cast 造帧器基线入库 | M3 | **新增**（R4，随 PF 11 章实时流测试行） |
| NFR-REL-01 | 长稳：7×24h soak 内存平稳无泄漏、句柄无增长 | soak 报告（AC-M4-05） | M4 | **新增**（落 PFR-S3-06④） |
| NFR-REL-02 | 断电重启恢复：kill -9 / 断电后重启，TUN 自检生效、租约续期正常、共享面自动恢复 | 恢复用例（AC-M4-06） | M4 | **新增**（落 PFR-S3-06④） |
| NFR-MNT-01 | 版本化：M4 起 semver 兼容承诺；破坏性变更提前一个里程碑通告并双版本并行一个周期 | 变更通告记录 | M4 | 承袭 PF 8.1 |
| NFR-MNT-02 | 依赖治理：全部依赖 MIT / Apache-2.0 系；cargo deny 门禁；libp2p 大版本升级在基座内消化（fabric-node 是唯一 libp2p 消费面） | CI 门禁全绿 | 全程 | 承袭 PF 1.4 / 12 |
| NFR-COMP-01 | 线上契约稳定：帧格式、八个基座协议名（cast 为 v1.2 新增）+ 组协调协议 /peercap/group/1.0.0（v1.2 随 R5）、错误码段位（NET-/TP-/UDP-/UDS-/SER-/USB-/HTTP-/MQTT-/FS-/CAST-/GROUP-/PRINT-）为两项目共享契约 | 双仓 CI 一致性校验（差异即构建失败）；变更须经上层回归后合入 | 全程 | 承袭 PF 8.6 + **新增**（FS- 段位补全落 PFR-S4-02；CAST- 随 R4；GROUP- 段位与 group 协议名随 R5 / PF v1.4） |
| NFR-COMP-02 | 跨语言一致性：同一机制行为在 Rust 与 Dart 两侧一致（签名 / 判定 / 帧常量） | 跨语言 fixture（Rust×Dart 双向对拍，对齐 PC4 5.4 / 8.1） | M2 | **新增** |
| NFR-OBS-01 | 结构化可观测：tracing 结构化 JSON 日志，键名规范与上层共用 | 日志抽样校验 | M1 | 承袭 PF 1.4 |
| NFR-OBS-02 | 运行态快照：每 60s 一条流量快照（连接数 / 转发字节 JSON）；status --json 全量水位 | 快照与 status 输出 schema 校验 | M1 | 承袭 PF 4.4 + **新增**（schema 化） |

---

## 17. 验收标准（AC）

> 承袭项来自 PF 第 10/11 章验收标准的验收化编号；新增项（★）为 R2/R3/A3 基线的验收落点（A-PF-5 登记）。联合验收：基座 M# 与上层 PeerCap W# 周末联合集成验收（M1↔W1、M2↔W4、M3↔W5、M4↔W6）。

### 17.1 M1（连接域 + 会话域骨架 + CLI 骨架 + serve 最小集）

| 编号 | 验收场景 | 预期结果 |
| -- | -- | -- |
| AC-M1-01 | 两台真机跨 NAT 建立加密连接互发 echo 流 | 连接建立、echo 数据一致、中继路径只见密文 |
| AC-M1-02 | 未认证流量洪水（超 64 KiB / 8 帧预算） | 超限直接断连（NET-003），本机解码资源受保护 |
| AC-M1-03 | 无 Gate 时发起任意共享 | 一切共享被拒（默认拒绝内置） |
| AC-M1-04 ★ | `fabric serve --config fabric.toml` 一份配置启动全部角色 | 连接域 + 共享面 + 服务角色按配置拉起（FR-SRV-01） |
| AC-M1-05 ★ | systemd unit 示例拉起 relay / serve | 拉起即用，网络依赖顺序与故障重启正确（FR-SRV-02） |
| AC-M1-06 ★ | SIGTERM 优雅停机 | 停机时序完整执行，无残留监听 / TUN 接口 / 路由表项（FR-SRV-03） |
| AC-M1-07 ★ | 五端 + linux-aarch64 交叉编译 CI | 构建矩阵全绿，产物冒烟通过（FR-PLAT-03） |
| AC-M1-08 ★ | A 持正确口令连接 C，随后开业务子流；C 反向开子流 | 验证通过、allow.toml 自动登记、双向子流可用（FR-CONN-12/14；PF TC-F-AUTH-01/07） |
| AC-M1-09 ★ | 错误口令 / 非法信封 / 未验证直开业务子流 / 5 次失败 / 短 id 不匹配 | 分别 AUTH-001/002 断连、业务子流被 CLOSE、AUTH-003 封禁 10min、拒连（FR-CONN-11/12；PF TC-F-AUTH-02~05/08） |
| AC-M1-10 ★ | 临时口令过期或撤销后对端重连 | 验证拒绝，grants/allow/verified 连带撤销、存量连接断开（FR-CONN-13；PF TC-F-AUTH-06） |
| AC-M1-11 ★ | fabric peers 与 status --json | 短 id/方向/经 relay/会话字节/授权来源齐全，stale 快照有提示（FR-CONN-14；PF TC-F-AUTH-09） |

### 17.2 M2（传输类转换器 + 准入强化 + 热加载）

| 编号 | 验收场景 | 预期结果 |
| -- | -- | -- |
| AC-M2-01 | 吞吐对拍（iperf） | 回环 ≥ 1 Gbps、跨机 ≥ 200 Mbps |
| AC-M2-02 | socat 虚拟串口对透传 | 透传无错包（SerialTap） |
| AC-M2-03 | 陌生 PeerId 请求 relay 预留 | 被拒（allowed_peers 名单准入） |
| AC-M2-04 | Gate 拒绝的 TcpForward 请求 | 不产生任何本机出站连接（防探测） |
| AC-M2-05 ★ | SIGHUP 热加载 allow.toml | 白名单变更即生效，存量会话不受影响，非法配置保留旧值（FR-SRV-04） |

### 17.3 M3（网关与块流 + 设备与 L3）

| 编号 | 验收场景 | 预期结果 |
| -- | -- | -- |
| AC-M3-01 | httpbin / mosquitto 对拍 | HttpGw / MqttGw 用例通过 |
| AC-M3-02 | 域名漂移与 3xx 重定向用例 | 均拒绝（HTTP-003 / 不跟随重定向） |
| AC-M3-03 | 块流断点续传 | 中断后续传成功，逐块校验一致 |
| AC-M3-04 | TUN 虚拟 IP 互通 | 成员互 ping 成功；成员退出后他端 IP 不变 |
| AC-M3-05 ★ | netem 限速至 2Mbps 再恢复 50Mbps | 推流端降档至 P3 及以下，恢复后按滞回升档，无振荡（FR-SCM-03 / FR-CAST-03） |
| AC-M3-06 ★ | Android 手机屏幕共享至 PC 观看（局域网 Wi-Fi 直连） | 端到端延迟 ≤ 150ms；旋转屏幕重协商 ≤ 1s 无花屏（FR-SCM-04，上层联调用例） |
| AC-M3-07 ★ | 推流中上层撤销授权 / Gate Deny | ≤ 10s 停流，viewer ≤ 1s 清屏提示，事件与字节计量完整（FR-CAST-05） |

### 17.4 M4（加固与独立发布）

| 编号 | 验收场景 | 预期结果 |
| -- | -- | -- |
| AC-M4-01 | cargo-fuzz 全转换器 | 48h 无 crash |
| AC-M4-02 | NAT 矩阵全量（full-cone / 受限 / 对称 × 双方） | 通过率基线报告发布 |
| AC-M4-03 | 上层 PeerCap W6 联调 | 联合验收通过（含绑定包全量交付） |
| AC-M4-04 ★ | Docker 镜像 + 部署文档发布 | 多阶段构建镜像可用，部署文档随版本发布（FR-SRV-02） |
| AC-M4-05 ★ | 7×24h soak | 内存平稳无泄漏、句柄无增长，报告发布（FR-SRV-06） |
| AC-M4-06 ★ | 断电重启恢复 | kill -9 / 断电重启后 TUN 自检生效、租约续期、共享面恢复（FR-SRV-06） |

### 17.5 分组域与统计验收（AC-M5，v1.2 新增，里程碑 M5·独立批次）

| 编号 | 验收场景 | 预期结果 |
| -- | -- | -- |
| AC-M5-01 ★ | `group create` + 成员凭组 id / 组口令 join | 成员表一致（短 id / 角色位 / 加入时间），各成员快照 revision 相同（FR-GROUP-01/02；PF TC-F-GROUP-01） |
| AC-M5-02 ★ | 成员 grant 登记条目，消费端经 use 获取登记方地址后点对点直连使用 | 池条目汇聚一致；use 仅返回元数据；组内流量点对点（G 面无业务流量）；非 owner 写入被拒（GROUP-002）（FR-GROUP-03/04；PF TC-F-GROUP-02~05） |
| AC-M5-03 ★ | 管理员 remove / 成员 leave / group rotate / G 进程重启 | 移除与退出条目整批回收 + 在建会话断开 + 成员表除名广播；轮换后旧口令新连接被拒、成员凭新口令重入；G 重启后池按 0600 持久化恢复（FR-GROUP-05/06；PF TC-F-GROUP-06/07） |
| AC-M5-04 ★ | usage_ttl 到点 / allow renew / share_ttl 到期 / 未设置双 TTL | 到点即断在建会话拒新子流、条目保留，renew 后恢复；share_ttl 到期条目自动回收且统计保留；未设置不过期（FR-TTL-01~03；PF TC-F-GROUP-08~10） |
| AC-M5-05 ★ | 使用统计查询与发现开关 | 本地日志滚动（10k 条 / 10MB）且 usage 实时上报登记方；peers / status 权限维度齐全（次数 / 时长 / 字节 / 最近一次）；mDNS 默认关、显式开启应答仅 PeerId+地址（FR-STAT-01~04、FR-DISC-01/02；PF TC-F-GROUP-11/12） |

### 17.6 绑定包验收（AC-BIND）

| 编号 | 验收场景 | 预期结果 | 里程碑 |
| -- | -- | -- | -- |
| AC-BIND-01 | 最小示例工程三步复用 | 仅依赖 fabric_flutter + 自有最小 Gate 即完成两端共享通信；不含任何 PeerCap 业务概念（对齐 PC3 AC-G3） | M4 |
| AC-BIND-02 | GateProxy 回调时序 | 异步裁决、超时守护（2s 默认拒）、Pending 透传正确（FR-BIND-03） | M2 |
| AC-BIND-03 | 事件流映射 | EventStream / EventSink 全变体映射为 Dart Stream，无丢失乱序（FR-BIND-04） | M3 |
| AC-BIND-04 | 五端动态库 | .so / .dylib / .dll / .xcframework 全量产出并纳入 CI（FR-BIND-02）**（v1.6 修订标注：五端资产落点改由基座 release fabric-ffi-* 交付——release.yml ffi-desktop/android/ios 三 job；绑定包 CI 按 FABRIC_FFI_TAG 拉取并静态链接）** | M2 |
| AC-BIND-05 | 依赖审计 | 绑定包无 peercap 侧 Dart 依赖；Rust 侧仅触及 fabric facade（FR-BIND-06）**（v1.6 修订标注：Rust 侧验收升级为"仅 FFI 声明"——cargo tree 零基座 crate + src/ffi/ extern "C" 在位 + build.rs 静态链接声明在位）** | M1 起 CI |
| AC-BIND-06 | ABI 版本锚定（v1.6 新增） | cargo test -p fabric_flutter --lib 含 ffi_version 断言与本地 DTO 契约对拍；CI 按 FABRIC_FFI_TAG 拉取基座资产，版本错位即红（FR-BIND-08） | M4 |

收缩版（与上层 4 周收缩版对应）：基座裁剪至 M1 + M2（转换器仅 TcpForward），StreamCast / TunIp / HttpGw / MqttGw / BlockStream 顺延；FR-BIND 交付相应收缩至最小骨架。

### 17.7 AC-M6（轻量共享扩展 B3，独立批次）

| 编号 | 验收场景 | 预期结果 |
| -- | -- | -- |
| AC-M6-01 ★ | ssh 授权放行 / 拒绝：授权 target=ssh 后 `tunnel open --proto ssh` 连对端 sshd；未授权对端请求 open target=ssh | 授权后消费端经镜像端口连通提供端本机 sshd（出站目标 = 127.0.0.1:[ssh] port，/peercap/tcp/1.0.0 子流交互）；未授权拒绝且提供端零出站连接（FR-SSH-01/02） |
| AC-M6-02 ★ | print list 可见集：名单通配授权（如 `HP-*`）下对端枚举本机打印机；未授权对端枚举 | 清单仅含 Gate 可见集；未授权对端得到空清单（名单外打印机不进清单，防枚举探测）（FR-PRINT-02） |
| AC-M6-03 ★ | print submit / status：授权打印机提交任务并查询状态；名单外打印机提交 | 授权打印机提交返回 job_id、状态可查（queued / printing / done / failed）；名单外打印机 PRINT-001 拒绝且不产生本机打印动作（FR-PRINT-01/02） |
| AC-M6-04 ★ | mock backend 双节点集成测试全动作集通过 | list / submit / status 全动作集经 /peercap/print/1.0.0 双节点用例通过（FR-PRINT-01） |

---

## 18. 开放决策登记与需求追踪

### 18.1 开放决策（需求语义不预设结论，登记挂起）

| 编号 | 决策 | 影响需求 | 挂点（对齐 PFRV 行动项） |
| -- | -- | -- | -- |
| D-REQ-01 | 命名中立化（方案甲：一次性中性化前缀 / mDNS 类型 / 命名空间 / 受控头 / 哈希盐前缀；方案乙：维持 `/peercap/` 前缀 + 显式沿革声明 + 独立触点④中性化） | FR-CONN-01、FR-CONV-08、FR-CONV-10、NFR-COMP-01 | M1 实现开工前，与 D-REQ-02 同窗（A-PF-4）；架构影响分析见 PFA 附录B |
| D-REQ-02 | mDNS 定制参数实现路径（自实现 TXT 定制 / 降级沿用 libp2p 内建标识） | FR-CONN-01、FR-CONN-02、FR-PLAT-05⑤ | M1 实现开工前，与 D-REQ-01 合并决策（A-PF-2） |
| D-REQ-03 | Pending 票据提前 resolve 通道的签名级定义 | FR-GATE-04、FR-BIND-03 | M2 验收前（A-PF-3）；PF 8.3 权威定义后同步 PC2 F.3 / PC4 |

### 18.2 需求 ↔ 上游追踪总表

| 需求组 | PF v1.1 落点 | PFRV v1.1 关联 | 里程碑 |
| -- | -- | -- | -- |
| FR-CONN-01~10 | 第 4 章（4.1~4.5） | S3-02 / S3-04②③（开放） | M1 |
| FR-SESS-01~08 | 第 5 章 + 附录B | — | M1 |
| FR-CONV-01~11 | 第 6 章（6.1~6.11） | S3-04④⑤（开放） | M2→M3 |
| FR-GATE-01~06 | 第 7 章（7.1 / 7.2） | S3-03（开放，D-REQ-03） | M1→M2 |
| FR-CLI-01~05 | 第 9 章 | S3-06①②（本文闭环：口径统一 / serve） | M1→M3 |
| FR-SRV-01~07 | —（PF 未落笔） | **S3-06 全部四缺口（本文确立需求侧答案）** | M1 / M4 |
| FR-BIND-01~08 | —（PF 未落笔→**v1.6 起 PF v1.9 §8.8 落笔**：C ABI FFI 通用二进制机制权威） | **S3-01（本文确立交付面需求；v1.6 消费形态修订 = C ABI 二进制资产，FR-BIND-08 新增）** | M1→M4 |
| FR-PLAT-01~06 | 1.4 / 6.4 / 6.6 / 6.10 散点 | **S3-05（本文确立矩阵；吸收 S4-01）** | M1 起 |
| FR-CAST-01~06 | PF v1.2 6.12（StreamCast 机制权威）/ 附录B（cast 协议名与 CAST- 段位） | — | M3 |
| FR-SCM-01~09 | —（上层职责，本文为参数权威登记；对端锚点 PC4 6.1）（v1.4：FR-SCM-01~03/05 口径修订、FR-SCM-09 新增——见 11.2 v1.4 修订标注，机制权威 PF v1.6 8.7.3） | 上层 screencast 通道随 PC1/PC2 v2.3 入册 | 随上层 |
| FR-GROUP-01~07 | PF v1.4 4.7（虚拟房间分组域机制权威）/ 附录B（group 协议名与 GROUP- 段位）/ 9 章（group 命令组） | — | M5 |
| FR-TTL-01~03 | PF v1.4 7.4.1（AllowEntry 双有效期机制权威）/ 9 章（allow renew） | — | M5 |
| FR-STAT-01~04 | PF v1.4 7.4.2（使用事件与统计机制权威） | — | M5 |
| FR-DISC-01~02 | PF v1.4 4.1（L1 发现开关与应答最小化） | — | M5 |
| FR-SSH-01~02 | PF v1.5 6.14（SshShare：ssh = tcp 端口特例纯授权语义机制权威）/ 9 章（allow add --target ssh、tunnel open --proto ssh、[[tunnel]] proto="ssh"） | 来源 R6（requirement.md §8 批次 3 + 2026-11-30 M6 排期确认）；架构落点 PFA v1.3 FD-13 | M6（AC-M6-01） |
| FR-PRINT-01~04 | PF v1.5 6.15（PrintGw 打印转换器机制权威：PrintBackend trait / CupsBackend / 显式注册 [[print]]）/ 附录B（/peercap/print/1.0.0 协议名与 PRINT- 段位）/ 9 章（print 命令族） | 来源 R6（requirement.md §8 批次 3 + 2026-11-30 M6 排期确认）；架构落点 PFA v1.3 FD-13 | M6（AC-M6-02~04） |
| FR-CHAT-01~03 | PF v1.6 8.7.1（ChatConverter 线上契约权威：/peercap/chat/1.0.0 信封 / Gate target='*' / 本地历史口径）/ 8.7.4（Gate target 口径定稿） | 来源 R7（business-sessions-plan 批次① + PF v1.6 8.7，2026-12-02）；架构落点 PFA v1.4 FD-14 | 随上层批次① |
| FR-FS-01~05 | PF v1.6 8.7.2（/peercap/fs/1.0.0 上层承载细化：send/recv 流程 / ResumeKey / 进度事件 / 512MiB 上层软限 / Gate target）+ 6.7（BlockStream 块流机制载体，FR-CONV-07）/ 8.7.4（Gate target 口径定稿） | 来源 R7（business-sessions-plan 批次① + PF v1.6 8.7，2026-12-02）；架构落点 PFA v1.4 FD-14 | 随上层批次①（块流机制 M3） |
| FR-RC-01~07 | PF v1.8 8.7.5（RcConverter 线上契约权威：/peercap/rc/1.0.0 信封与事件集 / Gate target='*' / enigo 注入 / 防御与授权口径）/ 附录B（rc 协议名上层绑定包注册行） | 来源 R7 v1.5 补充（"远程控制（rc）"新功能先落文档后编码，rustdesk / crossdesk 对标调研，执行文档 127 条，2026-12-03）；架构落点 PFA v1.6 FD-14 补注 | 随上层 rc 批次 |
| FR-CAST-07 / FR-RC-08 / FR-CLIP-01~02 / FR-LOCK-01 | PF v2.0（8.7.3 v2.0 修订 cast_update 运行时调节与 stats op / 8.7.5 v2.0 事件集扩至十一类 / 8.7.6 新增 clip 协议线上契约权威）/ 附录B（clip 协议名上层绑定包注册行） | 来源 R8（TwinDesk 远程交互能力移植，交互能力集口径，2026-12-06，执行文档 171 条）；架构落点 PFA v1.8 FD-16 | 随上层 TwinDesk 移植批次 |
| NFR 全组 | 第 11 章 + 7.3 + 12 | S4-02（FS- 段位补全） | 全程 |
| AC 全组 | 第 10 / 11 章 | A-PF-5（M1/M4 验收落点登记） | M1~M4 |

### 18.3 与 PF 修订的关系（v1.2 已部分归一；v1.4 随 R5 同窗入册）

本文档与《架构文档》（PFA v1.1）为 PFRV 开放问题的需求侧与架构侧落点：FR-PLAT（矩阵）、FR-SRV（服务端形态）、FR-BIND（绑定包）三组新增需求确立权威口径后，PF v1.2 修订（2026-11-26）已以引用方式归一无决策依赖项（1.6 矩阵、8.1 fabric_flutter 行、9 章命令口径统一并补 serve、10 章部署物里程碑、8.6 段位、12 章风险），机制口径零变更；A-PF-1 余项（A-PF-2 mDNS / A-PF-4 命名中性化决策）维持待决策；R4 屏幕共享增补（FR-CAST / FR-SCM）已随 PF v1.2 同窗入册；R5 虚拟房间分组域与统计（FR-GROUP / FR-TTL / FR-STAT / FR-DISC）已随 PF v1.4 同窗入册（4.7 / 7.4 / 4.1、9 章 group 命令组与 allow renew、附录B group 协议名与 GROUP- 段位、11 章 TC-F-GROUP-01~12，M5 独立批次）；R7 上层业务会话承载（FR-CHAT / FR-FS，FR-SCM 口径修订）已随 PF v1.6 同窗入册（8.7 上层业务会话承载规范为线上契约权威、附录B chat 协议名上层绑定包注册行，2026-12-02），架构落点 PFA v1.4 FD-14；R7 补充：远程控制 FR-RC-01~07 已随 PF v1.8 同窗入册（8.7.5 rc 上层承载规范为线上契约权威、附录B rc 协议名上层绑定包注册行，2026-12-03），架构落点 PFA v1.6 FD-14 补注；R8 TwinDesk 远程交互能力移植（FR-CAST-07 / FR-RC-08 / FR-CLIP-01~02 / FR-LOCK-01）已随 PF v2.0 同窗入册（8.7.3 v2.0 修订 / 8.7.5 v2.0 扩展 / 8.7.6 clip 上层承载规范为线上契约权威、附录B clip 协议名上层绑定包注册行，2026-12-06），架构落点 PFA v1.8 FD-16。三文档冲突时按本文档头部权威分工裁定。

---

## 附录A 需求 ↔ 上游文档追踪总表

| 需求 | 上游依据（精确到章节） |
| -- | -- |
| R1 / R2 / R3 基线 | 用户指令 2026-11-24（原文见 2.1）；PFRV v1.1 第 3 章（相容性核验零冲突） |
| A3 基线（FR-BIND） | 用户指令 2026-11-23（原文见 2.1）；PC3 v1.1 2.5 A3 / FR-A3；PC4 v2.0 第 2.3 / 3 章 |
| FR-CONN 全组 | PF v1.1 第 4 章（4.1 三级发现 / 4.2 回退链 / 4.3 状态机 / 4.4 relay 准入 / 4.5 参数总表）；FR-CONN-11~14 依据用户指令 2026-11-28（id+口令连接认证，PF v1.3 4.6） |
| FR-SESS 全组 | PF v1.1 第 5 章 + 附录B（帧格式权威定义） |
| FR-CONV 全组 | PF 第 6 章（6.1 trait / 6.2~6.10 转换器 / 6.11 标准四步；6.12 StreamCast 归 FR-CAST 组） |
| FR-GATE 全组 | PF v1.1 第 7 章（7.1 Gate 挂钩 / 7.2 本地准入）；PC2 v2.2 附录F.3；PC4 v2.0 3.2 |
| FR-CLI 全组 | PF v1.1 第 9 章（命令树 / fabric.toml / allow.toml / 差异对比表） |
| FR-SRV 全组 | PFRV v1.1 第 6 章（S3-06 四缺口与整改）；PC4 v2.0 8.4（peercapd 无头服务端）；PC2 v2.2 11.1（UDS 控制面） |
| R8 TwinDesk 移植（FR-CAST-07 / FR-RC-08 / FR-CLIP / FR-LOCK） | 用户需求 2026-12-06"参考 github.com/InukaAsith/TwinDesk 的远程控制交互能力，参考全部移动到当前项目中"（口径澄清三项已确认：交互能力集移植 / 四项能力全做 / 基座+上层都可动；计划 .trae/documents/twindesk-远程交互能力移植计划.md 已批准；执行文档 171 条） |
| FR-BIND 全组 | PC3 v1.1 FR-A3 / NFR-9 / 10.3 AC-G3；PC4 v2.0 2.2 / 2.3 / 3.3 / 3.4 / 9.3；PFRV v1.1 S3-01 |
| FR-PLAT 全组 | PFRV v1.1 第 5 章（S3-05 证据与整改）；PC4 v2.0 6.1（五端矩阵对端）；PF 1.4 / 6.4 / 6.6 / 6.10 |
| FR-CAST 全组 | 用户指令 2026-11-26（原文见 2.1）；PF v1.2 6.12（StreamCast 机制）/ 1.6（矩阵 StreamCast 行）/ 附录B（`/peercap/cast` 协议名与 CAST- 段位）；PFA v1.1 2.4（实时流域架构）与 FD-11 |
| FR-GROUP / FR-TTL / FR-STAT / FR-DISC 全组 | 用户指令 2026-11-30（requirement.md v0.2 §1 登记、6 项澄清同日确认，原文见 2.1）；PF v1.4 4.7（分组域）/ 7.4（双 TTL 与统计）/ 4.1（发现最小化）/ 9 章（group 命令组与 allow renew）/ 附录B（`/peercap/group` 协议名与 GROUP- 段位）；PFA v1.2 FD-12（分组域架构） |
| FR-SSH / FR-PRINT 全组（B3） | requirement.md §8 批次 3（系统能力：打印/屏幕共享/ssh 端口 tcp 特例）+ 2026-11-30 M6 排期确认（ssh + 打印两项入列，屏幕共享由基座 StreamCast 承载不重复实现）；PF v1.5 6.14（SshShare）/ 6.15（PrintGw）/ 9 章（print 命令族与 [[tunnel]] / [[print]] 声明式补录）/ 附录B（`/peercap/print/1.0.0` 协议名与 PRINT- 段位）；PFA v1.3 FD-13 |
| FR-SCM 全组 | 用户指令 2026-11-26（原文见 2.1）；PF v1.2 6.12 上层参考口径注；PC4 v2.0 第 6 章（五端平台锚点）；上层 screencast 能力通道随 PC1/PC2 v2.3 入册（待排期）；v1.4 口径修订（桌面三平台统一 Rust 侧采集 / 三档 JPEG / viewer 接入断开提示）依据 business-sessions-plan 批次① + PF v1.6 8.7.3（用户全平台口径 2026-12-02） |
| FR-CHAT / FR-FS 全组（R7） | business-sessions-plan 批次①（2026-12-02，上层 Swallowdesk 三大业务会话需求定稿）；PF v1.6 8.7（8.7.1 chat 信封 / 8.7.2 fs 上层承载 / 8.7.4 三协议 Gate target 口径定稿——线上契约权威）/ 附录B（chat 协议名上层绑定包注册行）；PFA v1.4 FD-14 |
| FR-RC 全组（R7 v1.5 补充） | "远程控制（rc）"新功能先落文档后编码（2026-12-03，rustdesk / crossdesk 对标调研定稿，执行文档 127 条）；PF v1.8 8.7.5（/peercap/rc/1.0.0 线上契约权威：信封与事件集 / enigo 注入 / Gate target='*' / 授权口径用户决议 2026-12-03）/ 附录B（rc 协议名上层绑定包注册行）；PFA v1.6 FD-14 补注 |
| NFR 全组 | PF v1.1 第 11 章（测试与验收）、7.3（威胁面）、12（风险）；PC4 v2.0 5.4 / 8.1（跨语言 fixture） |
| AC 全组 | PF v1.1 第 10 章（M1~M4 验收标准）+ 第 11 章（M5 验收 TC-F-GROUP-01~12 为 v1.4 新增）；本文新增项（★） |

---

## 修订记录

| 版本 | 日期 | 变更说明 |
| -- | -- | -- |
| v1.6 | 2026-12-04 | 绑定消费形态修订（依"C ABI 通用二进制与 Swallowdesk 二进制消费"实施改造，五批收口，执行文档 137~148 条，标注式不覆盖历史口径）：第 10 章 FR-BIND 修订——FR-BIND-01 绑定包迁出基座 workspace 随 Swallowdesk 仓独立交付 / FR-BIND-02 五端通用二进制改由基座 fabric-ffi 资产交付（绑定包交付物收敛为基座 FFI 静态链接 + 自身 dylib）/ FR-BIND-06 Rust 侧升级为"仅 FFI 声明"（Cargo 依赖面零基座 crate，审计脚本迁至 Swallowdesk scripts/）/ FR-BIND-07 通用项目新增 cdylib dlopen + fabric.h 直调消费面 / **FR-BIND-08 新增**（ABI 稳定性与版本锚定：ffi_version 契约号 + FABRIC_FFI_TAG 显式 pin + 本地 DTO 契约对拍）；AC-BIND-04/05 修订标注 + **AC-BIND-06 新增**；18.2 追踪 FR-BIND 落点改 PF v1.9 §8.8；机制权威 PF v1.9（8.1 / 8.8），架构权威 PFA v1.7（FD-15） |
| v1.5 | 2026-12-03 | 远程控制（rc）需求增补（依"远程控制（rc）"新功能先落文档后编码 2026-12-03，rustdesk / crossdesk 对标调研定稿，执行文档 127 条）：第 14 章新增 14.3 节 **FR-RC-01~07**（远程控制 /peercap/rc/1.0.0 上层承载——FR-RC-01 控制端输入事件转发（独立双向子流承载单向事件流、open_tunnel_stream Gate target='*'、信封 [len u32 LE][UTF-8 JSON]、事件集 mm/md/mu/mw/kd/ku、坐标归一化 0-1、键码平台无关 USB HID usage、修饰键为独立 kd/ku 序列、无角色协商信封 open 即事件流、Converter 归上层绑定包 fabric_flutter rc.rs 不进基座 builtin）/ FR-RC-02 被控端本机注入（enigo 0.6.1：ch→Key::Unicode 按布局翻译、hid→命名变体映射表定义于 rc.rs、b→Button::Left/Right/Middle、mw→scroll、坐标归一化→主显示器 Abs 换算——macOS=CGEvent points / Windows/Linux=物理像素）/ FR-RC-03 Gate 授权与弹窗提示（Gate allow 条目准入 target='*' 经审计不走 tcp 旁路、被控端弹窗"正在被控制" ControlledStart/ControlledStop 上抛对齐 cast ViewerJoined 口径、不引入请求-同意信令——用户决议 2026-12-03 与 cast 口径一致）/ FR-RC-04 被控端一键断开（aborts 强拆信号 + CLOSE 对齐 chat FR-SESS-08 强拆路径）/ FR-RC-05 违规断连与限速（非法信封 report_violation 计数累计 3 次断连 FR-SESS-04 口径、RateWindow 限速上限实现时定、拨号超时 15s、无独立 idle 超时沿用绑定包 chat 先例）/ FR-RC-06 TCC 引导（enigo 注入失败 InputError::NoPermission 上抛引导事件对齐 cast ProviderError 口径、连续失败 N 次断会话 N 实现时定）/ FR-RC-07 capabilities 透出（注册即自动透出 PeerVerified 广播口径不变））；错误段位 RC-00x 定义在 rc.rs 内（对齐 chat 错误段位归转换器文件口径）；目录与 14 章标题补 FR-RC；红线 3 业务协议清单补 rc；2.2 基线表 R7 行补注；追踪矩阵与附录A 同步；机制权威 PF v1.8（8.7.5），架构权威 PFA v1.6（FD-14 v1.6 补注） |
| v1.4 | 2026-12-02 | 上层业务会话承载增补（依 business-sessions-plan 批次① + PF v1.6 8.7，上层 Swallowdesk 三大业务会话需求定稿——先于任何功能编码落设计）：新增第 14 章 FR-CHAT-01~03（文字消息 /peercap/chat/1.0.0 双向对称：DATA payload [len u32 LE][UTF-8 JSON] 信封 msgId/ts/text、Gate target='*'、本地历史仅存本地限 200 条 shared_preferences、P2P 无云端漫游、Converter 归上层绑定包 fabric_flutter 不进基座 builtin）/ FR-FS-01~05（文件传输上层承载细化：send/recv 流程与 job_id 断点续传 ResumeKey=(job_id, 规范化路径)、进度事件单调递增至 100%、512MiB 上层软限（基座 1 TiB 上限不变）、接收目录=设置项持久化默认 ~/Downloads/Swallowdesk、Gate target=规范化相对路径模式）；原 14~17 章顺延为 15~18 章；FR-SCM 口径修订（标注式不覆盖历史口径）：FR-SCM-01 采集=桌面三平台 macOS/Windows/Linux 统一 Rust 侧实现（用户全平台口径 2026-12-02，Android/iOS 随移动端 FFI 排期 follow-up）/ FR-SCM-02 档位三档 480p@10fps/720p@15fps（默认）/1080p@15fps JPEG / FR-SCM-03 原五档自适应阶梯与 FR-SCM-05 反控改 follow-up 目标态标注 / 新增 FR-SCM-09 viewer 接入/断开共享方（被看端）弹窗提示（Gate allow 直接可看、无请求-同意信令）；FR-CONV-07 补 FR-FS 交叉引用注记；2.2 基线表补 R7 行、红线 3 业务协议清单补 chat；追踪矩阵与附录A 同步；机制权威 PF v1.6（8.7），架构权威 PFA v1.4（FD-14） |
| v1.3 | 2026-11-30 | 轻量共享扩展增补（B3，依 2026-11-30 M6 排期确认，requirement.md §8 批次 3 系统能力落地——ssh + 打印两项；屏幕共享已由 StreamCast 承载不重复实现）：新增第 13 章 FR-SSH-01~02（ssh = tcp 端口特例纯授权语义：/peercap/tcp/1.0.0 复用、allow --proto tcp --target ssh 保留字、tunnel open --proto ssh、[ssh] port 默认 22、默认拒绝且零出站）/ FR-PRINT-01~04（PrintGw 打印转换器：/peercap/print/1.0.0 动作集 list/submit/status、PrintBackend trait 与 CupsBackend 及 Windows 编译门控、Gate 打印机名单单星通配 list 仅可见集、限界 16 MiB/并发 2/RPM 限速与 serve [[print]] 显式注册、PRINT-001~003、CLI print 命令族）；原 13~16 章顺延为 14~17 章；AC 新增 16.7（AC-M6-01~04，M6 独立批次）；NFR-COMP-01 补 PRINT- 段位；追踪矩阵与附录A 同步；机制权威 PF v1.5（6.14 / 6.15），架构权威 PFA v1.3（FD-13） |
| v1.2 | 2026-11-30 | 虚拟房间分组域与统计增补（R5 基线，requirement.md v0.2 + 6 项澄清确认）：新增第 12 章 FR-GROUP-01~07 / FR-TTL-01~03 / FR-STAT-01~04 / FR-DISC-01~02；原 12~15 章顺延为 13~16 章；AC 新增 15.5（AC-M5-01~05，M5 独立批次）；NFR-COMP-01 补 GROUP- 段位与 group 协议名；红线 3 补分组协议口径、非目标房间语义补划界注记；追踪矩阵与附录A 同步；机制权威 PF v1.4（4.7 / 7.4 / 4.1） |
| v1.1b | 2026-11-28 | id+口令连接认证增补（依用户指令 2026-11-28"端对端连接过于复杂，需在现有基础上简化"，三轮评审定稿）：FR-CONN-11~14——短 id（PeerId 确定性摘要 16 hex）/ 强制首协议认证（/peercap/auth/1.0.0，未验证拒业务子流，AUTH-001/002/003）/ 服务端凭据管理（哈希落盘、TTL 24h、过期撤销连带撤销 grants+allow+verified+断连）/ 发起端凭据与查询面（[[peer]] 目标表、token/peer/peers 命令、runtime.json 运行态快照）；AC-M1-08~11；机制权威 PF v1.3 4.6；与授权中立红线正交（连接认证 ≠ 资源授权，Gate 体系不变） |
| v1.1a | 2026-11-27 | FR-CONV-10 TunIp 接口命名实现期澄清（M3 编码期发现并经用户确认）：`fabric-tun-<mesh_id 前 8>` 实际 19 字符超 Linux IFNAMSIZ 15 字符上限（创建必失败），且 macOS utun 接口名由内核分配不可自定义（命名约定识别残留失去落点）；修正为平台自适应——Linux/Windows `ftun-<mesh_id 前 10>`（恰 15 字符合规）、macOS 系统分配并本地记录映射；残留治理按 10.66.0.0/24 属主标记 + PID 状态文件识别；机制其余口径（稳定 IP 公式 / 网段 / MTU / boringtun / 权限）不变 |
| v1.1 | 2026-11-26 | 屏幕共享增补（依用户指令 2026-11-26"屏幕共享纳入方案，要求要详细且适配相关参数，例如自适应屏幕等"，R4 基线入册）：新增第 11 章实时流域与屏幕共享——FR-CAST-01~06（基座 StreamCast 传输面：会话模型 / 双承载 / 反馈通道 / 档位对齐 / 撤销即断流 / 中继口径，机制权威 PF v1.2 6.12）+ FR-SCM-01~08（屏幕共享适配参数口径：五端采集矩阵 / 编码参数 / 五档自适应与滞回阈值 / 旋转重协商与观端自适应 / 反向控制 / 音频 / 隐私授权联动 / 多观众演进——实现属上层，授权语义归上层管线）；原 11~14 章顺延为 12~15 章；FR-PLAT-01 矩阵补 StreamCast 行；NFR 新增 NFR-PERF-05（延迟与自适应基线）、NFR-COMP-01 段位补 CAST-；AC 新增 AC-M3-05~07（自适应 / 手机投屏延迟 / 撤销断流）；术语表补 5 条；追踪矩阵与附录A 同步；关联文档版本引用升 PF v1.2 / PFA v1.1 / PFRV v1.2 |
| v1.0 | 2026-11-24 | 初始发布（依用户指令 2026-11-24"端间通信协议转换共享基座---出一个专门的需求文档和架构文档"）：确立基座项目需求权威——R1 通用项目 / R2 全平台 / R3 Linux 服务端+CLI 需求基线验收化（FR-PLAT 全平台支持矩阵、FR-SRV 服务端形态七条、FR-CLI 命令口径统一）；PF v1.1 能力清单全量 FR 化（FR-CONN/SESS/CONV/GATE 四组 35 条，机制细节以 PF 为准）；Flutter 指令 A3 分解落 FR-BIND 七条（fabric_flutter 绑定包交付面，落 PFR-S3-01）；NFR 六类 17 条（含 FS- 段位补全落 PFR-S4-02）；AC 五组 27 条（新增 13 条：带★8 条 + AC-BIND 全组 5 条，A-PF-5 落点）；开放决策登记 D-REQ-01~03（对齐 A-PF-2/3/4）与需求追踪矩阵 |
