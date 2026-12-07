# 端间通信协议转换共享基座平台开发方案（PeerFabric）

> 版本 v2.0.1 ｜ 日期：2026-12-07 ｜ 文档类型：开发方案（独立立项）｜ 交付形式：Markdown（内嵌 Mermaid 图）
> v2.0.1 修订记录（依 Swallowdesk 未对接功能 ticket 03"权限 TTL 显示面"先落文档后编码 2026-12-07，执行文档 181 条）：**4.6.2 auth 握手扩展——双向授权简报（grant_brief）**：`AuthRequest`/`AuthResponse` 各增可选 `grant_brief` 字段（行 = 发送方 allow.toml 中面向本次握手对端的条目摘要 `{proto, target, usage_ttl?, usage_start?, share_ttl?, share_expires_at?}`——peer 精确匹配或 `*` 通配命中才入简报，不泄漏他端条目；usage_start = 该对端首用墙钟 Unix 秒、未首用缺省；serde `default` 空集 + 空省略，旧对端向后兼容）；验证通过后登记节点级 `peer_grants`（与 peer_caps 同口径：重复握手幂等覆盖、空集不覆盖既有值、不持久化，随重连握手刷新——握手间隔内的授权/续期变更消费侧不实时感知）；PeerView 增 `grants` 字段（serde 空省略）为绑定包消费端授权树剩余 TTL 显示面数据源（PFA FD-14 消费注记）。授权中立红线不变：简报 = 对端登记事实非授权承诺，实际可用性仍由登记方 Gate 裁决。附录B auth 行注记、11 章 TC-F-AUTH-11 同步。
> v2.0 修订记录（依"TwinDesk 远程交互能力移植"需求先落文档后编码 2026-12-06，交互能力集移植口径（保持"观看+控制"形态、不引入键鼠桥接），执行文档 171 条）：① **8.7.3 cast 上层采集口径 v2.0 修订——运行时调节**：新增绑定包 `cast_update(tier?, screen_id?)` FFI（tier 档位 / 显示器 id 中途可调，capture_loop 循环头读共享态逐帧生效、切屏重枚举 Monitor；无活动 provide 时报错）+ cast 转换器 op 白名单增 `stats`（观众→provider 时间戳回显 stats_ack，观众端测 RTT 上抛 StatsRtt 事件——延迟显示面；fps/码率由上层帧到达统计，零基座改动）；② **8.7.5 rc 事件集 v2.0 扩展**：六类事件增至十一类——新增触摸三件套 td/tm/tu（触摸=左键映射，ToDesk 口径）、捏合 pz（s 缩放系数，注入 Ctrl+滚轮）、媒体键 mk（code 1~8 白名单：播放暂停/上下曲/音量/静音/亮度）；RateWindow 240 事件/s 不变（触摸 move 由上层 Ticker 节流 ≤60/s 兜底）；③ **新增 8.7.6 剪贴板同步 /peercap/clip/1.0.0**（绑定包 ClipConverter，对齐 chat 泵模式形态）：DATA payload 内 [len u32 LE][JSON {"ts","text"}] 信封、双端对称、Gate target `'*'`、错误段位 CLIP-001~002 定义在 clip.rs 内（非基座段位）；**文本先行**（单帧受统一帧 1 MiB 约束），图片（base64 分片）登记 follow-up；附录B 协议名表登记 clip 行。基座机制与红线零变更：帧格式、既有转换器参数、默认值不动（stats op 为 fabric-convert cast.rs op 白名单最小扩展）。需求权威 PFR v1.7（FR-CAST-07 / FR-RC-08 / FR-CLIP-01~02 / FR-RC-LOCK-01 新增），架构权威 PFA v1.8（FD-16 绑定包 API 增补）。
> v1.9 修订记录（依"C ABI 通用二进制与 Swallowdesk 二进制消费"实施改造 2026-12-04，五批收口，执行文档 137~148 条）：① **交付形态变更——上层消费从跨仓源码依赖改为 C ABI 通用二进制资产**：新增 **fabric-ffi crate**（C ABI facade，crate-type = cdylib + staticlib，**§8.8 新章**），基座 release 发布五端资产（macOS universal dylib+staticlib lipo 合并 / Linux·Windows per-triple / Android NDK 4 ABI / iOS staticlib xcframework，全部内含 fabric.h 契约头文件）；8.1 交付物口径同步——fabric_flutter 绑定包迁出基座 workspace、随 Swallowdesk 仓独立交付，基座交付面改为 fabric-ffi 二进制资产；② 新增 **§8.8 C ABI FFI 通用二进制（fabric-ffi）**：句柄表（u64 悬垂防护 + 显式 release 成对）/ 统一回调（基座 runtime 线程执行 + catch_unwind 边界）/ int32 错误码 + LAST_ERROR 线程局部 / 全局 tokio Runtime block_on 同步桥四机制；fabric.h 由 header.rs 契约文本经 extract_header example 导出并以同步断言测试逐导出函数守护；查询双轨（高频显式函数 + ffi_call_json 低频统一分发）；ABI 稳定性经 FR-BIND-08 版本锚定（上层 FABRIC_FFI_TAG 显式 pin + ffi_version 契约号断言）；③ NodeEvent / Limits 补 Serialize/Deserialize derive（FFI JSON 载荷最小改动）。协议知识零复制：帧编解码 / Gate / 组协议权威全部留在基座二进制内。基座机制与红线零变更：帧格式、协议名、Gate 语义、既有转换器参数、默认值不动。需求权威 PFR v1.6（FR-BIND-01~08 二进制消费口径修订），架构权威 PFA v1.7（FD-15 新增）。
> v1.8 修订记录（依"远程控制（rc）"新功能先落文档后编码 2026-12-03，rustdesk / crossdesk 对标调研定稿，执行文档 127 条）：新增 **§8.7.5 远程控制（rc）上层业务会话承载规范**（8.7 第四协议，对齐 8.7.1 chat 行文形态）：协议名 `/peercap/rc/1.0.0`（remote control）归**上层绑定包 fabric_flutter 新增 rc.rs**（RcConverter，`Registry::new()` 自建注册表 + 显式 register，不进 fabric-convert builtin，基座零改动预期），错误段位 RC-00x 定义在 rc.rs 内（对齐 chat 错误段位归转换器文件的口径，非基座段位不进附录B 基座错误段位清单）；形态 = **独立双向子流承载单向输入事件流**——控制端（viewer）`open_tunnel_stream(addr, RC_PROTO, "*", …)` 拨号发送输入事件流（Gate target 恒 `'*'`，对齐 chat）、被控端（provider）拨入读循环逐信封注入本机（enigo 0.6.1），**无角色协商信封**（对齐 chat：open 即事件流）；信封 = DATA 帧 payload `[len u32 LE][UTF-8 JSON]`，事件集 mm/md/mu/mw/kd/ku（坐标归一化 0-1、键码平台无关 USB HID usage、修饰键为独立 kd/ku 事件序列——线上键码 / 坐标标准 = crossdesk 调研口径）；防御：非法信封 report_violation 违规计数累计 3 次断连（FR-SESS-04 口径）+ 被控端 RateWindow 高吞吐限速（mousemove 可达 120Hz，速率上限实现时定）+ enigo 注入失败上抛引导事件（macOS 辅助功能 TCC 缺失 `InputError::NoPermission`，对齐 cast ProviderError TCC 屏幕录制引导口径，连续失败 N 次断会话 N 实现时定）；**授权口径（用户决议 2026-12-03）** = Gate allow 条目准入（target='*'）+ 被控端弹窗提示"正在被控制"（ControlledStart / ControlledStop 上抛对齐 cast ViewerJoined 口径）+ 被控端一键断开（aborts 强拆信号 + CLOSE，对齐 chat FR-SESS-08 强拆路径），**不引入请求-同意信令**（与 cast 口径一致）；capabilities 注册即自动透出（PeerVerified 广播口径不变，v1.7 4.6.2 能力交换直接覆盖）；拨号超时 15s（DIAL_TIMEOUT 对齐 chat / cast），无独立 idle 超时（沿用绑定包 chat 先例，随子流关闭而结束）；附录B 协议名表登记 `/peercap/rc/1.0.0`（上层绑定包注册行）。基座机制与红线零变更：帧格式、既有转换器参数、默认值不动；rc Converter 归上层绑定包（fabric_flutter），不进 fabric-convert builtin（8.1 依赖治理口径）。需求权威 PFR v1.5（FR-RC-01~07 新增），架构权威 PFA v1.6（FD-14 v1.6 补注）。
> v1.7 修订记录（依 business-sessions-plan 批次③收口后 GUI 冒烟实测缺陷修复 2026-12-03，用户裁决方案 C"基座加能力交换"）：① **4.6.2 auth 握手扩展——双向能力交换**：`AuthRequest`/`AuthResponse` 各增可选 `capabilities` 字段（serde default 空集 + 空省略，旧对端向后兼容；请求 = 发起端 Registry 注册协议集上报，响应 = 应答端回传，单侧拨入场景双向能力完整交换）；验证通过后登记节点级 `peer_caps`（重复握手幂等覆盖、空集不覆盖既有值，不持久化）；② `peers`/`status --json` PeerView 增 `capabilities` 字段（serde 空省略）——对端协议能力消费面（cli/facade/绑定包三层同步）；③ 上层消费端授权树数据源口径修订（依赖 PFA FD-14 v1.5）：子行由"对端能力驱动 + 本端记账事实 merge"取代纯记账事实——修复"首次使用前无记账即无入口"死锁与 in 方向对端无动作入口缺陷（原 v1.6 8.7 注记预设的"grants 树显示对端 capabilities"当时并无交换机制，本版落实）；附录B auth 行注记同步。能力集 = 对端注册事实而非授权承诺，实际可用性仍由登记方 Gate 裁决（授权中立红线不变）。需求/架构权威：PFA v1.5（FD-14 修订）。
> v1.6 修订记录（依 business-sessions-plan v2 批次①核实结论 2026-12-02，上层 Swallowdesk 三大业务会话（chat / fs / cast）上层承载定稿——先于任何功能编码落设计，应用协议归上层口径不变）：① 新增 **8.7 上层业务会话承载规范（chat/fs/cast 三节 + Gate target 口径）**：8.7.1 文字消息 `/peercap/chat/1.0.0`（**新协议名设计**——绑定包 ChatConverter 注册，非基座内置；DATA 帧 payload 内 `[len u32 LE][UTF-8 JSON]` 信封、字段 msgId/ts/text、双向对称、Gate target='*'；本地历史仅存本地上层职责）；8.7.2 `/peercap/fs/1.0.0` 上层承载细化（6.7 载体之上：send/recv 流程、进度事件 = SessionStats 累计 + 上层 100ms 轮询、ResumeKey 断点续传、**512MiB 上层软限**（基座 MAX_TOTAL_LEN 1TiB 不变）、Gate target = 规范化相对路径模式）；8.7.3 屏幕共享上层采集口径（**桌面三平台 macOS/Windows/Linux 统一 Rust 侧采集**——用户全平台口径 2026-12-02、档位三档 480p@10 / 720p@15（默认）/ 1080p@15 JPEG、采集帧 Rust 直入 FrameSink 不跨 FFI、watch 方向 Rust→Dart StreamSink 吞吐 spike 前置、viewer 接入/断开基座最小补 ViewerJoined/ViewerLeft 事件（Channel viewers 计数点已有）、Android/iOS 随移动端 FFI 排期 follow-up）；8.7.4 三协议 Gate target 口径定稿（三协议均经 Gate 审计、不走 tcp 旁路）；② 附录B 协议名表登记 `/peercap/chat/1.0.0`（上层绑定包注册行）+ fs 注记细化引用；③ 6.12 补上层采集口径 v1.6 注记（三平台统一实现，五档自适应仍为 FR-SCM follow-up 目标态）；④ 批次①核实结论（Registry builtin 内部 hub 不可外取 → 绑定包自持 `Registry::new()` + StreamCast::with_hub；FabricNode::new registry 外部注入无需 hub getter；blockstream 进度无内建回调、stats 轮询口径；Feedback 首帧感知判 viewer 接入不可靠）登记为 8.7 实现约束注记。基座机制与红线零变更：帧格式、既有转换器参数、默认值不动；chat/fs/cast Converter 归上层绑定包（fabric_flutter），不进 fabric-convert builtin（8.1 依赖治理口径）。需求权威 PFR v1.4（FR-CHAT 新增 / FR-FS 细化 / FR-SCM 口径修订）、架构权威 PFA v1.4（FD-14）。
> v1.5 修订记录（依 2026-11-30 M6 排期确认，requirement.md §8 批次 3 系统能力落地——B3 轻项）：① 新增 **6.14 SshShare SSH 授权语义**：ssh = tcp 端口特例纯授权语义——无新协议名（线上复用 /peercap/tcp/1.0.0）、open 信封 target 保留字 `ssh`、Gate `allow add --proto tcp --target ssh` 保留字授权、出站目标 = 本机 sshd（[ssh] port 默认 22 可配置）、tunnel open --proto ssh 无需 --target、默认拒绝且零出站；② 新增 **6.15 PrintGw 打印转换器**：协议名 /peercap/print/1.0.0、request-response 动作集 list/submit/status、PrintBackend trait 后端抽象（macOS/Linux CupsBackend = lp/lpstat 命令行；Windows 打印队列编译门控实机待环境首版不含）、Gate target = 打印机名单单星通配（list 仅可见集）、显式注册（serve [[print]]，不进 builtin）、限界 16 MiB/并发 2/RPM 限速、错误段位 PRINT-001~003；③ 9 章 CLI 命令树补 print 命令族（list/submit/status）与 tunnel open --proto ssh 注记；④ 4.5 参数总表补 [ssh] / [[print]]；⑤ 10 章新增里程碑 M6（独立批次，B3）；⑥ 11 章新增验收用例 TC-F-B3-01~06；⑦ 12 章风险补第 10 条（打印物理动作滥用）；⑧ 1.5 红线 3 协议命名权补 print、附录A 术语补 SshShare/PrintGw/PrintBackend、附录B 补 print 协议名与 PRINT- 错误段位、ssh 承载注记。需求权威 PFR v1.3 第 13 章（FR-SSH/FR-PRINT）、架构权威 PFA v1.3（FD-13）。
> v1.4 修订记录（依用户需求评审 2026-11-30，requirement.md v0.2 两轮澄清 2.1~2.6 + R1~R10 全部确认落定——"去中心化节点互联与权限共享"应用场景需求）：① **项目定位分层口径登记**：本项目为底层基础包、不含 UI、全端通用，上层应用经 FFI/API/事件消费；1.3 非目标"不做房间业务语义"补划界注记——v1.4 分组域（4.7）交付的是机制层（组凭据认证 / 成员表 / 权限池目录 / 协调协议），房间业务策略仍属上层；② 新增 **4.7 虚拟房间分组域**（G 角色节点）：`serve [group]` 角色形态（创建者 = 管理员），组 id = G 节点 PeerId（ShortId 形态），组口令复用 4.6 认证机制与 AUTH 限速封禁（含角色位，首版单个共享组口令 + 管理员轮换），成员仅登记/撤销自己的条目、永不自动移除，组权限池持久化（0600）重启恢复，G 离线 = 房间暂不可用（本地快照可尝试点对点、动作排队重试）；③ 新增 **组协调协议 `/peercap/group/1.0.0`**：动作集 register/update/revoke/leave+remove/snapshot/use/usage，推拉结合 + 单调 revision 落后补拉，同 owner×proto×target 幂等覆盖，池写校验来源 = owner（GROUP-002）；G 仅为目录——权威准入在登记方 Gate（allow.toml），不一致以 Gate 为准、默认拒绝兜底；组内流量点对点直达不经 G 中转（不可达按 4.2 relay 密文回退，端到端加密不降级）；④ 新增 **7.4 权限条目双有效期与使用统计**：AllowEntry 增 usage_ttl / share_ttl 条目级可选字段（未设置 = 不过期，向后兼容现状条目）；使用有效期按墙钟自首用起、到点为硬限制（立即断该端该权限在建会话 + 拒新子流，条目保留、续期 = 重置墙钟起点）；共享有效期自开放起算、到期自动回收（下线 + 断在建会话，G 与登记方双定时器互为冗余）、历史统计保留；使用事件（准入/关闭/时长/字节）本地日志持久化（滚动 10k 条/10MB，聚合值保留）+ 实时上报权限登记方（双向），统计最小集 = 次数/累计时长/字节量/最近一次时间，`peers`/`status` 扩展权限维度查询；双 TTL 与统计落 allow.toml 最小 Gate 与 CLI 查询面，Gate trait 零变更（红线划界见 7.4）；⑤ mDNS 发现开关口径澄清（4.1）：显式配置开关默认关，发现应答仅 PeerId + 地址、不携带任何权限信息；⑥ 4.6.3 多口令口径澄清：口令仅认证身份、不绑定对端，支持按消费端多口令签发（--name 区分、单独 revoke），资源授权仍 Gate 按 PeerId 裁定；⑦ CLI 命令树扩展（9 章）：`allow add` 双 TTL 参数 + `allow renew` 续期 + `group` 命令组（create/join/grant/revoke/pool/members/remove/leave/rotate）；4.5 参数总表补 `[group]` 段；⑧ 协议名表与错误段位补 `/peercap/group/1.0.0` 与 GROUP-（附录B，正式命名定稿）；1.5 红线 3 协议命名权表述同步（基座拥有协议名以附录B 登记为准）；⑨ 新增里程碑 M5（10 章，独立批次不对齐 W 轴，排期随 requirement.md 实现排期启动）与分组域验收用例 TC-F-GROUP-01~12（11 章）、风险第 9 条（12 章）。
> v1.3 修订记录（依用户指令 2026-11-28"端对端连接过于复杂，需在现有基础上简化"——实施 id+口令连接认证，三轮评审定稿）：① 连接域新增 **id+口令连接认证机制**（4.6 新节）：短 id = PeerId 确定性摘要前 16 hex 字符（人可读、防冒充前缀比对）；新协议 `/peercap/auth/1.0.0` 作为**强制首协议**——连接建立后未完成口令验证前，任何业务子流直接关闭（TCP/QUIC 统一在子流层覆盖）；验证通过即自动登记对端授权（替代手工 allow add），协议级/目标级 ACL 仍按 allow.toml 既有规则执行，Gate 体系零变更；② 服务端凭据面：fabric.toml 新增 `[auth]` 段与口令哈希落盘（盐+SHA-256）、`token create/list/revoke` 命令（临时口令默认 TTL 24h、过期/撤销连带撤销已授权对端并断连）、`[[peer]]` 持久目标表 + `peer add/list/rm`（携带短 id 与口令）、grants 表记录授权来源（固定口令/临时口令/手工 allow）支持 `fabric peers` 透出；③ CLI 查询面：`fabric peers` 命令与 `status --json` peers 数组（短 id / 方向 / 是否经 relay / 活跃会话 / 授权来源），M2 IPC 前经运行态快照文件 `~/.fabric/runtime.json` 过渡承载；④ 失败治理：验证失败立即断连整条连接；同一对端 5 次失败/分钟封禁 10 分钟（AUTH-001/002/003 错误码，独立计数不入违规治理通道）；⑤ 单向验证语义：A 出示 C 的口令即建立双向可用连接（C 反向开子流直接可用），所有入站连接统一要口令（mDNS/rendezvous/手动拨号一律先过 auth，无局域网特例）；relay/rendezvous 服务角色不受影响；⑥ **与授权中立红线的划界**：口令属"连接认证"（authentication——验证对端是合法邻居，连接域准入事实），资源授权（authorization——对端能用哪些资源）仍经 Gate 挂钩交上层裁决，红线语义不变、Gate 体系与转换器零授权语义不动（headnote 红线表述同步划界）；⑦ 基座协议名表与错误段位补 `/peercap/auth/1.0.0` 与 AUTH-（附录B）。
> v1.2 修订记录（依用户指令 2026-11-26“屏幕共享纳入方案，要求要详细且适配相关参数，例如自适应屏幕等”）：① 转换域新增第九类转换器 **StreamCast 实时流域**（6.12，协议名 `/peercap/cast/1.0.0`，[M3·可收缩]）：为屏幕共享、音视频会话类上层能力提供低延迟流传输载体——QUIC datagram 优先 + 可靠流双承载、帧分片、观端反馈通道、1:N fan-out、撤销即断流 ≤10s；采集/编解码/自适应控制器属上层职责，基座不引入编解码依赖（FD-11，授权中立红线不变）；② 新增 1.6 平台支持矩阵小节（与 PFR 12 章 / PFA 3.1 同源互引，含 StreamCast 行——闭环 PFRV PFR-S3-05① 矩阵落笔）；③ 顺带归一 A-PF-1 无决策依赖项：4.4 命令口径统一 `fabric relay run`（PFR-S3-06①）、9 章补 serve 与配置归一引用（S3-06②）、8.1 补 fabric_flutter 绑定包行（S3-01）、8.6 错误段位补 FS-/CAST-（闭环 S4-02）、12 章补绑定层/服务端长跑/实时流风险（闭环 S4-03）、10 章 M1 交付物补 serve 与部署物归一；④ 机制与既有红线零变更：帧格式、既有八类转换器参数、默认值不动，转换器计数口径升为“九类转换器 + fabric-tun 数据面（TunIp）单列”；上层 screencast 能力通道（第 12 类）随 PC1/PC2 v2.3 修订窗口入册（附录C 注记）。
> M3 实现期澄清（2026-11-27，依用户确认）：① 6.10 接口命名由 `fabric-tun-<mesh_id 前 8>` 修正为平台自适应（Linux/Windows `ftun-<mesh_id 前 10>` 恰 15 字符合规 IFNAMSIZ；macOS utun 名由内核分配、本地记录映射），残留治理按 10.66.0.0/24 属主标记 + PID 状态文件识别；② 8.4 `TunMesh::new` 增补 `local_peer_id` 参数（本端 IP 须经 stable_ip 推得，原签名缺本端身份输入）、PeerId/PublicKey 以字符串文本 / 32 字节裸公钥承载（fabric-tun 不依赖上层 crate，避免依赖环）；③ TUN- 错误段位暂列 fabric-tun crate 内部，待承载协议名定稿（L707 注）时随附录C 入册。机制与红线无变更。④ 9 章命令树 gw http `--allow "GET /api/*"`（METHOD 前缀形态）与 6.8 纯路径模板口径差异：CLI 解析层剥离 METHOD 前缀（HTTP ACL 校验为路径维度，METHOD 仅作可读性标注，2026-11-28 用户确认）；cast 角色信封实现口径 `{"op":"provide"|"watch"}`（provide = 对端拨入观看本机 channel），与 6.12/7.1 `screen.*` 三类准入语义并存——后者为上层 PeerCap 场景经 Gate/StreamRequest 的策略映射，基座 StreamCast 保持 provide/watch 通用口径（同上用户确认）。
> v1.1 修订记录（配合上层《PeerCap》第三轮复审闭环）：① 转换器计数口径统一为"fabric-convert 八类转换器（tcp/udp/uds/httpapi/mqtt/serial/usb/块流）+ fabric-tun 数据面（TunIp）单列"，消除"九类/八类"两种口径并存（目录、3 章两处表格；上层 F-S4-09）；② 8.4 TunMesh::new 注入物形态细化——参数改为 local_key（上层本端私钥）+ members 携带各成员公钥，与《PeerCap 详细设计》9.6 密钥派生与分发模型及 F.4 摘录同步（上层 F-S3-16）；机制与红线无任何变更。
> 项目定位：**基础核心项目**。端与端之间"怎么连、怎么复用、怎么把本机协议形态的资源转换共享给对端"这一层基础能力，独立立项、独立仓库、独立演进；其余系统（首个上层消费者为《P2P 能力授权共享系统 PeerCap》v2.0）全部在本项目之上实现。
> 授权中立红线：本项目不含任何**资源授权**（谁能用哪些资源）语义——授权/配额/审计经 Gate 挂钩交上层裁决，未注册 Gate 时默认拒绝一切共享。v1.3 起新增的 id+口令连接认证（4.6）属**连接认证**（authentication：验证对端为持有合法口令的邻居），是连接域准入事实而非资源授权语义，与红线正交；口令验证通过仅登记"对端可连接"，其可用资源仍由 Gate / allow.toml 既有规则裁决。
> 技术红线：不使用任何 WebView 系开发结构（与上层《PeerCap 方案》2.1 同源约束）。

## 目录

1. 项目概述与定位
2. 需求与能力域（端间通信协议转换共享基础能力清单）
3. 总体架构（四域一挂钩）
4. 连接域设计（发现 / 建连 / 打洞 / 中继）
5. 会话域设计（子流复用 / 统一帧 / 背压 / 未认证预算）
6. 转换域设计（协议转换引擎与九类转换器；TUN 数据面单列 6.10）
7. 管控挂钩与本地安全基线
8. 对上层系统的接口契约
9. 独立使用形态（fabric-cli）
10. 实施路线（M1~M4 与上层 W 轴对齐；M5 分组域、M6 B3 轻项为独立批次）
11. 测试与验收
12. 风险与开放问题
- 附录A 术语表
- 附录B 基座协议名与统一帧格式（权威定义）
- 附录C 与上层文档的映射与同步约束

---

## 1. 项目概述与定位

### 1.1 背景与问题

凡是"一台设备的资源给另一台设备用"的系统——能力授权共享、远程运维、设备面板、跨网协作工具——都要先回答同一组底层问题：两端在任意网络拓扑（同网段 / 跨 NAT / 双对称 NAT）下如何建立**端到端加密连接**；一条连接上如何**并发承载多个会话**且互不干扰；本机的 TCP 端口、UDP 服务、Unix socket、串口、USB 设备、文件、HTTP/MQTT 服务，如何**转换**为对端可像本地一样使用的形态。这组问题与"授权给谁、允许用多少"没有任何关系，却是每一个上层系统都必须重复解决的部分。

把这部分能力做成独立基座的价值有三：其一，**连接与转换机制**（打洞、中继、多路复用、协议适配）是工程上最难啃、最需要长期打磨的部分，独立立项可以持续演进而不被上层业务节奏绑架；其二，**授权语义与传输机制解耦**后，同一基座可以支撑多个上层应用（PeerCap 之外，还可支撑设备运维面板、批量共享工具等），避免每做一个上层就重造一遍网络层；其三，基座本身**可独立使用**——即使不装任何上层系统，它也是一个跨 NAT 的端到端加密隧道与协议网关工具（对标 rathole / bore，但多了协议转换与网关能力）。

### 1.2 设计目标

- **F1 连接即服务**：三级发现（mDNS / rendezvous / DHT）+ autonat 探测 + dcutr 打洞 + circuit relay v2 回退，任意网络拓扑下建立端到端加密连接（QUIC 优先，TCP + Noise 兼容），中继只见密文。
- **F2 会话可复用**：单条加密连接上多子流并发（yamux / QUIC 流），统一帧格式、逐流背压、协议违规治理与未认证流量预算；子流建立与拆除对上层是 O(1) 操作。
- **F3 协议转换共享**：提供"协议转换引擎"——本机资源（TCP 端口 / UDP 五元组 / UDS / 串口 / USB 接口 / 文件块 / HTTP 服务 / MQTT broker / IP 包）与对端呈现形态（远程端口镜像 / 数据报会话 / 字节流 / 块流 / 反向代理 / 虚拟网卡）之间的双向适配，新增一类资源 = 实现一个转换器 trait，连接与帧代码零改动。
- **F4 授权中立**：基座零授权语义。一切子流 / 操作的准入经 **Gate 挂钩**回调上层（上层可实现任意策略：令牌、白名单、人工确认……）；未注册 Gate 时基座**默认拒绝一切共享**——默认拒绝内置在基座，不依赖上层自觉。
- **F5 独立可用**：自带 fabric-cli，不依赖任何上层系统即可完成"两台机器互连 + 端口转发 + 协议网关"的全部操作；上层系统只是本基座的一个高级消费者。

### 1.3 非目标

- **不做授权语义**：不签发 / 校验令牌，不做配额、逐单确认、审计存储（上层系统职责）；基座只提供会话事件流供上层落审计。
- **不做房间业务语义**：roster、成员资格、世代轮换是上层概念；基座只提供 gossipsub 主题能力与 TUN 数据面，房间策略由上层注入。**划界注记（v1.4）**：虚拟房间分组域（4.7）交付的是机制层——组凭据认证（复用 4.6 连接认证）、成员表与组权限池**目录**、组协调协议；房间**业务**语义（业务世代、配额、逐次确认、业务成员资格策略）仍属上层注入。
- **不做 UI**：仅 CLI（fabric-cli）；托盘 / GUI / 移动端属上层。
- **不做插件生态**：WASM 宿主与权限模型属上层；基座转换器以原生 Rust trait 扩展。
- **不做公共中继服务**：relay 角色由使用者自行部署（与上层 G2 一致）。

### 1.4 技术选型

与上层《PeerCap 方案》2.2 同源（同一总盘的技术决策），基座侧要点：

| 维度 | 选型 | 基座侧理由 |
| --- | --- | --- |
| 语言 | Rust（stable，MSRV 固定） | 内存安全、无 GC 抖动、单二进制、交叉编译成熟 |
| P2P 栈 | rust-libp2p（MIT） | mDNS / rendezvous / autonat / dcutr / relay v2 / identify / gossipsub / request-response 全部现成且经大规模验证 |
| 传输与加密 | QUIC 优先；TCP + yamux + Noise 兼容 | QUIC 连接迁移 + 快速重连；老 NAT 兼容 |
| 其他依赖 | tokio、hyper（HTTP 网关）、mqttbytes（MQTT 解析）、tokio-serial、nusb、governor（限速）、sha2（块校验）、tun-rs + boringtun（TUN） | 全部 MIT / Apache-2.0 系，与上层《方案》2.3（一）一致；`cargo deny` 门禁 |
| 可观测 | tracing（结构化 JSON） | 与上层共用规范 |

选型论证（为何 libp2p 而非自研 / Go 栈）沿用《PeerCap 方案》2.5 结论，不重复展开；基座是 libp2p 行为组合与协议转换工程的沉淀层。

### 1.5 与上层系统的关系

```mermaid
flowchart TB
    subgraph UP["上层应用（授权与业务语义）"]
        PC["PeerCap 能力授权共享系统<br/>令牌/管线/房间/总开关/审计"]
        FUT["未来上层：设备运维面板<br/>批量共享工具 …"]
    end
    subgraph FAB["基座项目 PeerFabric（本项目）"]
        FN["fabric-node 连接域"]
        FC["fabric-convert 会话域+转换域"]
        FT["fabric-tun L3 数据面"]
        GATE["Gate 挂钩 默认拒绝"]
        FN --> FC
        FC --> FT
        GATE -. "准入回调" .- FC
    end
    PC -->|"crate 依赖 + Gate 实现"| FAB
    FUT -->|"同一契约"| FAB
```

边界三条红线（上层《PeerCap 方案》1.4 与本节互为权威）：

1. **授权中立**：fabric-* 不得出现令牌 / 策略 / 配额 / 审计类型；一切准入经 Gate 回调。
2. **反向依赖禁止**：fabric-* 不得 import 任何 peercap-*（上层 crate），CI 编译期检查；上层经 git 依赖锁定基座版本。
3. **协议命名权**：基座拥有的协议名以**附录B 登记为准**、线上格式由本项目维护（前缀沿用 `peercap` 保持线上兼容）——传输转换协议 `/peercap/tcp|udp|uds|serial|usb|httpapi|mqtt|cast|print`（cast 为 v1.2 新增、print 为 v1.5 新增）与信令协议 `/peercap/auth/1.0.0`（v1.3 收编）、`/peercap/group/1.0.0`（v1.4 新增，4.7）；ssh 授权语义经 `/peercap/tcp/1.0.0` 承载（6.14）不单列协议名；`ctrl/roster/print/fs/clip/notify/plugin` 等业务协议由上层维护。

### 1.6 平台支持矩阵（v1.2 新增；与 PFR 12 章 FR-PLAT-01 / PFA 3.1 同源互引）

> 状态三态：支持 / 降级 / 排除；差异口径以矩阵单元格为唯一登记形态（PFR FR-PLAT-02）；逐平台适配要点见 PFA 3.2。三表（PF 本表 / PFR 12 章 / PFA 3.1）变更须同步，架构权威在 PFA 3.1。

| 能力域 / 交付物 | Linux（x86_64 / aarch64） | Windows 10+ | macOS 12+ | Android 8.0+ | iOS 14+ |
| --- | --- | --- | --- | --- | --- |
| 连接域（发现/打洞/中继/迁移） | 支持 | 支持 | 支持 | 支持（L1 需组播锁） | 支持（L1 需本地网络权限） |
| 会话域（帧/背压/预算/事件流） | 支持 | 支持 | 支持 | 支持 | 支持 |
| TcpForward / UdpSession / BlockStream / HttpGw / MqttGw | 支持 | 支持 | 支持 | 支持 | 支持 |
| UdsForward | 支持（UDS） | 支持（Named Pipe） | 支持（UDS） | 排除（无对位语义） | 排除（无对位语义） |
| SerialTap | 支持（ttyS*/ttyUSB*） | 支持（COM 口） | 支持（/dev/tty.usb*） | 经 UsbTap 域评估（USB 串口） | 排除（无串口形态） |
| UsbTap | 支持 | 支持 | 支持 | 评估中（必要时降级为仅消费、不提供） | 仅消费、不提供 |
| StreamCast（实时流域：传输/准入/fan-out） | 支持 | 支持 | 支持 | 支持 | 支持 |
| TunIp（实验，默认关闭） | 支持（管理员 / CAP_NET_ADMIN） | 支持（wintun + 管理员） | 支持（utun + 管理员） | 支持（VpnService） | 对位 NEPacketTunnelProvider（实验评估，默认关闭口径不变） |
| fabric-cli / serve / relay 角色一等形态 | 支持（服务端一等形态） | 可运行（非目标形态） | 可运行（非目标形态） | 排除（经绑定包） | 排除（经绑定包） |
| fabric_flutter 动态库 | .so | .dll | .dylib | .so | .xcframework |

> StreamCast 行为基座传输面口径（采集/编解码属上层）：各端采集 API 与授权流（Android MediaProjection / iOS ReplayKit Broadcast Extension 仅观看 / 桌面 WGC·ScreenCaptureKit·PipeWire portal）登记于 PFR 11 章 FR-SCM-01。

---

## 2. 需求与能力域

### 2.1 基础能力清单（本项目交付的全部能力）

| 能力域 | 能力 | 对端呈现 | 典型场景 |
| --- | --- | --- | --- |
| 连接域 | 三级发现 | 对端可达地址列表 | 局域网零配置互见；跨网段经登记点发现 |
| 连接域 | NAT 探测与打洞 | 直连路径 | 家庭/办公网互联，无需公网机器 |
| 连接域 | 中继回退 | 加密中继路径 | 双对称 NAT 兜底 |
| 连接域 | 连接迁移 | 不断流切换网络 | Wi-Fi 切有线 / 移动网络切换 |
| 会话域 | 多子流复用 | 单连接并发多会话 | 打印同时传文件、多端口同时转发 |
| 会话域 | 统一帧 + 背压 | 流式/请求-响应两种承载 | 一切转换器共用同一帧与流控 |
| 会话域 | 违规治理与未认证预算 | 恶意对端被快速断连 | 畸形报文 / 未认证洪水的资源保护 |
| 转换域 | TcpForward | 远程端口镜像（tunnel） | 本机 127.0.0.1 服务给对端用 |
| 转换域 | UdpSession | 数据报会话 | DNS / SNMP / RTP 探针 |
| 转换域 | UdsForward | 字节流 | docker.sock / ssh-agent 共享 |
| 转换域 | SerialTap | 字节流透传 | 串口设备远程调试 |
| 转换域 | UsbTap | 控制/批量传输 | USB 设备远程访问 |
| 转换域 | BlockStream | 分块读写流（校验+续传） | 文件目录共享的传输载体 |
| 转换域 | StreamCast（v1.2 新增） | 低延迟实时流会话（datagram 优先 + 反馈 + fan-out） | 屏幕共享 / 音视频会话的传输载体 |
| 转换域 | HttpGw | 方法+路径 ACL 反向代理 | 本机 HTTP API 安全开放 |
| 转换域 | MqttGw | 主题 ACL 代理 | 智能设备 broker 受控访问 |
| 转换域 | TunIp | 虚拟网卡 L3 互通（实验） | "像局域网一样"互 ping |
| 管控域 | Gate 挂钩 | —（供上层注入策略） | 上层实现令牌/白名单/确认 |
| 管控域 | 会话事件流 | —（供上层落审计） | 开/关/字节数事件回调 |
| 管控域 | 本地准入与 relay 准入 | 拒绝陌生对端 | 独立使用时的最小安全 |
| 连接域 | 虚拟房间分组域（v1.4 新增） | G 角色节点 + 组权限池目录 + 组协调协议（4.7） | 多端"虚拟云端房间"权限共享互用 |
| 管控域 | 条目双有效期（v1.4 新增） | allow.toml 条目级 usage_ttl / share_ttl（7.4） | 使用时长限额与到期自动回收 |
| 管控域 | 使用事件与统计（v1.4 新增） | 本地事件日志 + 实时上报登记方（7.4） | "权限被谁用了几次"的统计链 |

### 2.2 "协议转换"的定义

**协议转换 = 在"对端呈现形态"与"本机资源形态"之间做双向适配**。每一类转换器声明：本机侧资源句柄（如何连到本机资源）、对端侧呈现（镜像端口 / 子流语义 / 代理接口）、参数约束（由上层或配置注入的白名单与限额）。数据面只做搬运与流控，不做业务裁决——这是基座与上层策略引擎的分界（上层《详细设计》D-3 在基座侧的投影：转换器只问 Gate，不写规则）。

---

## 3. 总体架构

### 3.1 四域一挂钩

```mermaid
flowchart TB
    subgraph RES["资源域（本机侧）"]
        TCPD["TCP 端口"]
        UDPD["UDP 五元组"]
        UDSD["UDS/Named Pipe"]
        SERD["串口设备"]
        USBD["USB 接口"]
        FSD["文件系统"]
        HTTPD["HTTP 服务"]
        MQT["MQTT broker"]
        TUND["TUN 虚拟网卡"]
        CASTD["实时流（上层采集注入）"]
    end
    subgraph CONV["转换域 fabric-convert"]
        REG["转换器注册表 Registry"]
        CV1["TcpForward"]
        CV2["UdpSession"]
        CV3["UdsForward"]
        CV4["SerialTap"]
        CV5["UsbTap"]
        CV6["BlockStream"]
        CV7["HttpGw"]
        CV8["MqttGw"]
        CV9["StreamCast"]
        CV10["TunIp (fabric-tun)"]
        REG --> CV1 & CV2 & CV3 & CV4 & CV5 & CV6 & CV7 & CV8 & CV9 & CV10
    end
    subgraph SESS["会话域 fabric-convert"]
        FRAME["统一帧 Frame + 背压"]
        VIOL["违规治理 + 未认证预算"]
    end
    subgraph NODE["连接域 fabric-node"]
        SW["libp2p Swarm<br/>QUIC/TCP + Noise + yamux"]
        DISC["发现 mDNS/rendezvous/DHT"]
        PUNCH["autonat + dcutr + relay v2"]
        CSM["连接状态机"]
    end
    GATE["Gate 挂钩（默认拒绝）<br/>上层注入裁决逻辑"]
    PEER["对端节点"]
    PEER -->|"加密子流"| SW --> CSM --> FRAME --> VIOL --> GATE --> REG
    REG --> RES
```

### 3.2 分层职责

| 域 | 职责 | 关键约束 |
| --- | --- | --- |
| 连接域（fabric-node） | Swarm 生命周期、发现、打洞、中继、连接与子流管理、连接状态机 | 全基座唯一 Swarm 持有者；对上层只暴露 FabricNode API（8.2） |
| 会话域（fabric-convert） | 统一帧编解码、逐流背压、协议违规计数、未认证流量预算 | 帧格式为本项目权威定义（附录B）；预算先于 Gate 执行（资源保护优先于策略） |
| 转换域（fabric-convert / fabric-tun） | Converter trait、注册表、九类转换器（TUN 数据面由 fabric-tun 单列交付，6.10；cast 为 v1.2 新增，6.12）、tunnel 镜像监听 | 转换器零授权语义；一切准入经 Gate；会话事件经 EventSink 上抛 |
| 管控挂钩 | Gate trait、默认拒绝、本地准入白名单、relay allowed_peers | 未注册 Gate = 全拒；Gate 拒绝的 TcpForward 不发起任何出站连接 |

### 3.3 关键架构决策

- **FD-1 授权中立（Gate 挂钩）**：基座只定义"何时必须问"（子流建立、每个 op 信封、会话内周期复核），不定义"答案是什么"。Gate 由上层实现（PeerCap 的 PolicyEngine 即其实现）；基座自带的 fabric-cli 提供一个最小 Gate（本地白名单文件）。
- **FD-2 一切共享皆转换器**：新增一类资源共享 = 实现一个 Converter（proto / describe / open / abort 四方法）+ 注册，连接、帧、流控、准入代码零改动。与上层 D-2（一切能力皆通道）同构：上层的 ChannelHandler 叠加 Capability 语义后包装本层 Converter。
- **FD-3 默认拒绝内置**：三条防线——未注册 Gate 全拒；未登记协议名的入站子流在网络层直接关闭（未知协议不可达）；未通过 Gate 的转换请求不产生任何本机出站连接（防探测）。
- **FD-4 单一 Swarm**：一切流量（数据面 + 控制面）复用同一条加密连接的子流，避免连接数爆炸与握手重复；空闲连接按策略回收。
- **FD-5 帧统一**：一切流式转换器共用 Frame（附录B）；请求-响应类信令共用"u32 LE 长度前缀帧承载 + JSON（serde_json）信封"编解码与违规计数——上层 Envelope 直接承载其上。（v1.5 修正：原表述"CBOR"与 6.8 HttpGw 现行实现不符，M3 落地即 JSON，2026-11-30 用户确认统一口径）
- **FD-6 传输可替换**：QUIC / TCP+Noise 之上再演进（如 WebRTC 传输）时，四域接口不变，上层无感。

### 3.4 与上层 PeerCap 的机制/语义边界（权威表）

| 域 | 基座交付（机制） | 上层 PeerCap 叠加（语义） |
| --- | --- | --- |
| 连接域 | 发现 / 打洞 / 中继 / 连接状态机（Connected 之前） | 发现准入（允许名单 / 命名空间）、授权视图（Authorized / Restricted） |
| 会话域 | 统一帧、背压、违规治理、未认证预算 | Envelope、防重放（NonceWindow）、12 步校验管线 |
| 转换域 | 九类转换器机制（TUN 数据面为 fabric-tun，单列）、注册表、镜像监听 | Capability 约束注入（端口/路径/波特率/页数…）、op 集、ACL 模板、SSRF 策略参数 |
| 管控域 | Gate 挂钩、默认拒绝、会话事件流 | L0~L3 总开关、暴露面管理、配额、审计哈希链、逐单确认 |
| L3 云网 | TUN 数据面、稳定 IP 分配、加密封载 | 房间密钥派生、成员资格（roster）、room_gen 轮换 |

---

## 4. 连接域设计（fabric-node）

> 归属说明：本章机制全部由 fabric-node 交付 [M1]。上层《PeerCap 详细设计》第 4 章是同一机制的工程级细化（历史沿革，随 M1 启动迁入本仓库 docs/，映射见附录C）；参数默认值两文档一致。

### 4.1 三级发现 [M1]

| 级别 | 机制 | 场景 | 默认参数 |
| --- | --- | --- | --- |
| L1 | libp2p-mdns（v1.4：显式配置开关，**默认关**） | 同一局域网，零配置零依赖 | 查询间隔 5s；服务类型 `_peercap._udp.local.`；TXT 记录 `v=1` 与可选房间通告字段；监听全部非回环接口；跨 VLAN 不生效（属预期，走 L2）；**发现应答仅暴露 PeerId + 地址，不携带任何权限信息**（节点名仅本地备注、不进应答） |
| L2 | libp2p-rendezvous 自建登记点 | 跨网段首选 | 命名空间 `peercap-team-<profile>`；地址租约 2h；30min 续租；地址变化（autonat 结论变化 / 接口 up/down）触发重注册；发现每 10min 刷新 |
| L3 | Kademlia DHT（可选） | 不想自建任何服务器 | 默认关闭；开启后仅公网引导，不存业务数据 |

**隐藏通告选项**：房间级元数据不希望被同网段所有设备看见时，可对 mDNS 通告启用隐藏模式（TXT 不携带该房间标识，仅经 L2 rendezvous 发现）；代价是同网段零配置互见失效。该开关是连接域参数，房间语义由上层决定是否置位。**发现最小化（v1.4）**：无论开关状态，发现应答均仅含 PeerId + 地址——连接仍必须凭口令（4.6），发现只影响可见性、不影响准入（默认拒绝不变）。

**登记点准入**：rendezvous server 角色仅接受允许名单内 PeerId 登记（陌生节点无法借登记点探测本团队地址空间）。

### 4.2 打洞与中继回退链 [M1]

1. autonat 定期探测自身 NAT 状态（探测周期 60s，置信阈值 3 样本）。
2. 双方至少一方可直连 → 直接建立连接。
3. 双方均在 NAT 后 → 先经 relay 建立中继连接（预留单 Peer 2h / 4Mbps），dcutr 发起 hole punch 升级（punch 窗口 10s、重试 2 次）；成功后流量切直连，中继会话保留 30s 再释放（防抖）；失败则保持中继（仅多一跳，加密不变）。
4. QUIC 连接迁移兜底网络切换（Wi-Fi 切有线不断流），应用层无感。

回退链全部由 rust-libp2p 现成行为组合而成，无需自研穿透协议。

### 4.3 连接状态机（基座视角）[M1]

```mermaid
stateDiagram-v2
    [*] --> Discovering
    Discovering --> Dialing : 获得对端地址
    Discovering --> Offline : 无地址且无 relay
    Offline --> Discovering : 定时重试 30s
    Dialing --> Handshaking : 传输层连上
    Handshaking --> Connected : Noise 握手 + identify 完成
    Handshaking --> Offline : 握手失败退避
    Connected --> Connected : 子流复用（经 Gate 准入）
    Connected --> Closed : 空闲超时 / 对端关闭 / 传输错误
    Closed --> [*]
```

与上层视角的关系：上层在 Connected 之上叠加授权视图（Identified / Authorized / Restricted，见上层《详细设计》4.2）——**是否放行某条子流始终是 Gate 的答案，不是连接状态的一部分**。基座只维护传输层事实。

连接管理参数：连接建立后注册空闲超时（默认 5min 无活跃子流断开，移动端省电；可配置）；子流入站先取协议名查注册表，未登记直接按"未知协议"关闭（FD-3 第二道防线）。

### 4.4 relay 角色与准入 [M1]

同一二进制以 `fabric relay run --config relay.toml` 运行 relay + rendezvous 角色（与 9 章命令树口径统一，归一 PFR-S3-06①）：

- 监听同时开 QUIC（UDP 4001）与 TCP 4001，兼容封锁 UDP 的网络；
- 预留与限额：单 Peer 预留 2h、4Mbps，总预留 64 会话（防被当免费隧道）；
- **PeerId 准入（可选但生产建议开启）**：`allowed_peers` 名单与 rendezvous 允许名单同源配置；未配置时仅按配额限制（向后兼容），配置后名单外 PeerId 的预留请求直接拒绝——陌生流量既进不了登记点，也借不了中继带宽；
- 日常运维只关注流量快照（连接数 / 转发字节每 60s 一条 JSON）与日志滚动；多实例无状态横向扩展，按地域就近部署。

### 4.5 连接域参数总表

| 参数 | 默认 | 说明 |
| --- | --- | --- |
| listen.quic_port / tcp_port | 4001 / 4001 | 0 = 关闭对应传输 |
| mdns.query_interval | 5s | L1 发现 |
| rendezvous.lease / renew | 2h / 30min | L2 登记租约 |
| autonat.probe_interval / samples | 60s / 3 | NAT 状态置信 |
| dcutr.punch_timeout / retries | 10s / 2 | 打洞窗口 |
| relay.reserve_ttl / bandwidth / sessions | 2h / 4Mbps / 64 | 预留限额 |
| relay.allowed_peers | 空（仅配额） | 名单准入开关 |
| connection.idle_timeout | 5min | 无活跃子流断开 |
| connection.retry_interval | 30s | Offline 重试 |
| auth.tokens_file | ~/.fabric/tokens.toml | 口令哈希存储（4.6；服务端角色） |
| auth.rate_limit / ban_window | 5 次/分钟 / 10min | 验证失败限速与封禁窗口（4.6） |
| token.ttl | 24h | 临时口令默认有效期（`token create --ttl` 可覆盖） |
| group.role（v1.4） | false | 分组角色开关（`serve [group]`，4.7；创建者即管理员） |
| group.pool_file（v1.4） | ~/.fabric/group_pool.toml | 组权限池持久化（0600，重启恢复；4.7） |
| [ssh].port（v1.5） | 22 | 本机 sshd 出站目标（6.14；target=ssh 保留字授权时使用） |
| [[print]].backend（v1.5） | 无（缺省不启用） | 打印后端显式注册（6.15；cups = CUPS lp/lpstat 命令行；Windows 门控待环境） |

### 4.6 id+口令连接认证（v1.3 新增）

> 目标：把"两台机器互连"简化为**交换一个 16 字符短 id + 一个口令**；机制上是连接域准入（authentication），资源授权仍归 Gate（7.1），红线见 headnote 划界。

#### 4.6.1 短 id（对端标识简化）

- 短 id = `SHA-256(peer_id.to_bytes())` 前 8 字节的 hex（16 字符），由完整 PeerId **确定性导出**，无注册表、无碰撞协商；
- 用途：人可读配置（`[[peer]] id = "a1b2c3d4e5f60708"`）、防冒充校验（本端连接到的实际 PeerId 的短 id 必须与配置的目标短 id 前缀匹配，不匹配即断连——短 id 碰撞概率可忽略，校验为前缀比对而非信任依据，信任依据仍是完整 PeerId + Noise 握手）；
- 查询面（`fabric peers` / `id` 命令）同时透出短 id 与完整 PeerId。

#### 4.6.2 auth 协议与强制首协议语义

- 协议名 `/peercap/auth/1.0.0`（附录B 登记），请求-响应单次握手，线上格式 = 统一帧 META 帧 + JSON 信封（与 http/mqtt 转换器信封同构）：

```json
// 请求（发起端 → 服务端）
{"id": "<发起端短id>", "token": "<口令明文，仅经 Noise 加密子流传输>"}
// 响应（服务端 → 发起端）
{"ok": true}                    // 验证通过
{"ok": false, "error": "AUTH-001"}  // 口令错/未登记 | AUTH-002 信封非法 | AUTH-003 尝试过频
```

- **v1.7 握手扩展——双向能力交换（capabilities）**：请求与响应信封各增可选字段 `capabilities`（`Vec<协议名>`，serde `default` 空集 + 空省略，旧对端无该字段向后兼容）——请求 = 发起端 Registry 注册协议集上报，响应 = 应答端注册协议集回传，保证**单侧拨入场景双向能力都完整交换**；验证通过后双端各自登记对端能力（节点级内存 `peer_caps`，重复握手幂等覆盖、空集不覆盖既有值；不持久化——离线对端不进 peers 快照，能力随重连握手刷新）。消费方：`peers`/`status --json` 的 PeerView `capabilities` 字段（serde 空省略）与上层消费端授权树动作行数据源（FD-14）；无远端 allow 读取协议，能力集即对端注册事实，非授权承诺——实际可用性仍由登记方 Gate 裁决（授权中立红线不变）。

- **v2.0.1 握手扩展——双向授权简报（grant_brief）**：请求与响应信封各增可选字段 `grant_brief`（简报行数组，serde `default` 空集 + 空省略，旧对端无该字段向后兼容）——行 = 发送方 allow.toml 中**面向本次握手对端**的条目摘要（peer 精确匹配或 `*` 通配命中才入简报，不泄漏他端条目）：`{proto, target, usage_ttl?, usage_start?, share_ttl?, share_expires_at?}`（usage_ttl/share_ttl = 秒；usage_start = 该对端首用墙钟 Unix 秒，未首用缺省；share_expires_at = 固化到期 Unix 秒）——消费端由此可计算对端授权的剩余 TTL 与剩余进度，无需远端 allow 读取协议；验证通过后双端各自登记（节点级内存 `peer_grants`，与 peer_caps 同口径：重复握手幂等覆盖、空集不覆盖既有值；不持久化，随重连握手刷新——握手间隔内的授权/续期变更消费侧不实时感知，重连即对账）。消费方：PeerView `grants` 字段（serde 空省略）→ 绑定包消费端授权树剩余 TTL 显示面（PFA FD-14）。授权中立红线不变：简报 = 对端登记事实非授权承诺，实际可用性仍由登记方 Gate 裁决。

- **强制首协议**：连接建立后，服务端只允许对端先开 auth 子流；未验证连接尝试开任何业务子流（`/peercap/*`）直接 CLOSE 该子流（不拒 auth 子流）。该拦截在子流层实现，TCP 与 QUIC 统一覆盖；
- 验证状态 `verified` 为**连接级内存状态**（per-peer）：重连需重新验证；断连即失效；不持久化；
- 单向验证、双向可用：A 出示 C 的口令即完成 A→C 方向验证；C 反向向 A 开业务子流直接可用（C 已确认 A 持有自己签发的口令）。A 侧把"我主动连接且出示过口令的对端"视为已授权对端；
- relay / rendezvous 服务角色不受影响（其准入是 behaviour 协议 + allowed_peers 名单，非业务子流）。

#### 4.6.3 服务端凭据管理（口令）

- 口令哈希落盘：随机盐 + SHA-256，格式 `salt$hash`（明文口令不落盘、不回显）；文件默认 `~/.fabric/tokens.toml`，fabric.toml `[auth] tokens_file` 可指定：

```toml
# tokens.toml
[[token]]
id = "tk-01"          # 口令标识（grants 关联键）
name = "办公本"
hash = "<salt$hex>"
fixed = true          # 固定口令不过期
expires_at = 0        # 0 = 永久；否则 Unix 时间戳（fixed=false 默认 24h）
created_at = 1732771200
```

- CLI：`fabric token create [--fixed|--ttl 24h] [--name <名称>]`（输出一次性明文口令，仅此一次）、`fabric token list`（不回显明文）、`fabric token revoke <id>`；
- **过期/撤销连带撤销**：临时口令过期或被撤销 → 删 grants 中该 token 条目 + 删 allow.toml 中对应 peer 条目 + 该 peer verified 复位 + 断开存量连接（经 Command::Disconnect）。
- **多口令与身份口径（v1.4 澄清）**：口令仅认证身份、不绑定对端用途；支持按消费端分别签发多口令（`--name` 区分用途、可单独 `token revoke`），同一服务端可并存多个有效口令；资源授权仍由 Gate 白名单按 PeerId 裁定（allow.toml 条目与口令验证叠加，4.6.5）。"账号 id" = 短 id（4.6.1）；节点名仅本地备注，不进发现应答（4.1）。

#### 4.6.4 发起端凭据与持久目标表

- `fabric peer add <multiaddr> --id <短id> --token <口令> [--name <名称>]` 写入 fabric.toml `[[peer]]`：

```toml
[[peer]]
id = "a1b2c3d4e5f60708"   # 目标短 id（防冒充校验键）
addr = "/ip4/.../quic-v1/p2p/<完整PeerId>"
token = "<口令>"           # 发起端持有明文；服务端只存哈希
name = "家里NAS"
```

- `tunnel open` 支持 `--token <口令> --id <短id>` 临时直传（不落盘，一次性使用）；dial 建连成功后持有凭据（持久表或临时参数）即自动发起 auth 验证；
- `fabric peer list` / `fabric peer rm <短id>` 维护目标表。

#### 4.6.5 授权登记与 grants 表（与 Gate 的叠加关系）

- **口令验证通过 = 自动登记授权**：服务端 auth 模块经 fabric-convert 公开 API（AllowFileGate::load/add/save）向 allow.toml 追加 `peer=X proto=* target=*` 条目（已有该 peer 条目不重复）——替代手工 `allow add` 全协议放行；协议级/目标级 ACL 仍按 allow.toml 既有条目执行，Gate 体系零变更；
- **grants 表**（`~/.fabric/grants.toml`，auth 模块管理）：记录授权来源，支持过期连带撤销：

```toml
[[grant]]
peer = "<完整PeerId>"
token_id = "tk-01"     # 对应 tokens.toml 口令
expires_at = 0          # 0 = 永久（固定口令/手工 allow）
created_at = 1732771200
```

- `fabric peers` 输出授权来源列：固定口令 / 临时口令（含剩余有效期）/ 手工 allow；
- 失败治理：验证失败**立即断连整条连接**；同一对端 5 次失败/分钟 → 封禁 10 分钟（AUTH-003），计数独立于违规治理通道（5.3）。

#### 4.6.6 运行态快照文件（M2 IPC 前过渡通道）

- `fabric serve` 进程周期（60s 快照 tick）+ 关键事件后写 `~/.fabric/runtime.json`：`{updated_at, pid, peer_id, quic_port, tcp_port, peers: [...]}`（peers 元素含短 id、完整 PeerId、方向 out/in、是否经 relay、活跃会话列表 `/peercap/*` + bytes_rx/bytes_tx、授权来源）；
- `fabric peers` / `fabric status --json` 读该文件；stale 判定：pid 不存在或 updated_at 超期即提示"运行态过期"。M2 IPC 上线后此通道退役。

### 4.7 虚拟房间分组域（G 角色节点）（v1.4 新增）

> 目标：多端组建一个"虚拟云端房间"，成员凭组凭据入组，各自登记的权限条目汇聚为**组权限池**供组内互用。机制红线：**G 只做目录与协调，不做流量中转、不做授权裁决**——组内互用流量点对点直达（不可达按 4.2 relay 密文回退，端到端加密不降级），最终准入永远在登记方 Gate（7.1），默认拒绝兜底。房间业务语义（业务世代、配额、逐次确认）仍属上层（1.3 划界注记）。

#### 4.7.1 角色形态与组标识

- **G = 分组角色节点**：创建分组的端以分组角色常驻（`serve [group]`，与 relay 角色同进程常驻形态一致，4.4 口径）；**创建者 = 管理员**。分组与 relay/rendezvous 角色可同进程并存；
- **组 id = G 节点 PeerId 的短 id**（4.6.1 ShortId 形态），连接地址即 G 节点 multiaddr——不引入独立 id 体系；`group create` 输出"组 id（短 id）+ 组口令（一次性）"，分发给候选成员即可入组；
- **"虚拟云端"非托管服务**：G 是使用者自部署的普通节点（与 relay 角色同级），非中心服务端；G 离线 = 房间暂不可用（4.7.5），成员凭据不因此失效。

#### 4.7.2 组凭据（复用 4.6 认证）

- **入组 = 连接认证**：成员对 G 节点发起 4.6 id+口令连接认证，凭据为**组口令**；组口令的签发/校验/哈希落盘（0600）复用 tokens.toml 机制（4.6.3），验证失败限速封禁沿用 AUTH-001/002/003 口径（4.6.5，独立计数）；
- **角色位**：组口令含角色位（管理员 / 成员）；首版为**单个共享组口令**（成员均持同一口令、凭 `--name` 备注区分），管理员可轮换（`group rotate`：断开全部成员连接，成员凭新口令重入）；按成员独立签发组口令属后续批次；
- 验证通过后成员进入 G 的成员表（短 id / 完整 PeerId / 角色位 / 加入时间），并获发全量快照（4.7.3）。

#### 4.7.3 组权限池（目录）与组协调协议

**组权限池** = 成员登记条目的汇聚：`owner（登记方 PeerId）× proto × target × 双有效期（7.4）× revision`。**登记即对全组开放**（首版口径；条目级成员限定属后续批次）。池持久化于 G 节点 serve 配置目录（默认 `~/.fabric/group_pool.toml`，0600），G 重启后按持久化恢复。

**组协调协议 `/peercap/group/1.0.0`**（附录B 登记，正式命名定稿；META 信封 + JSON 请求-响应，编解码口径与 4.6.2 auth 信封同构）。动作集：

| 动作 | 方向 | 语义 |
| --- | --- | --- |
| register / update | 成员 → G | 登记条目 / 更新（含双有效期续期）；同 owner × proto × target 重复登记视为**覆盖更新**（幂等，与 peer add 语义一致） |
| revoke | 成员 → G | 撤销自己的条目（池内下线 + 广播） |
| leave / remove | 成员 → G / 管理员 → G | 自愿退出 / 管理员移除成员：其登记条目**整批回收**、在建会话断开 |
| snapshot | 成员 ↔ G | 全量快照（成员表 + 权限池 + revision），入组/重连后必拉 |
| use | 成员 → G | 使用申请应答：返回**登记方短 id + 登记方可达地址**（仅元数据，不携带内容）；消费端据此点对点直连，最终准入由登记方 Gate 裁决 |
| usage | 成员（登记方）→ G | 使用事件上报（7.4），汇聚组视图（成员贡献/消耗） |

- **推拉结合 + 单调 revision**：池与成员表维护单调递增 revision；变更即时推送在线成员（事件携带 revision+1）；入组/重连 AUTH 后拉全量快照；成员比对本地 revision 发现落后即重新拉快照补偿——不引入复杂一致性协议；
- **池写校验**：G 校验写操作来源 PeerId 与条目 owner 一致，不一致拒绝（GROUP-002）；成员只能改自己的条目；
- **到期回收双定时器**：共享有效期由 G 与登记方各自本地到期回收（广播仅同步可见性，互为冗余）；使用有效期由登记方按墙钟对每消费端执行（7.4）。

#### 4.7.4 成员治理

- 管理员（创建者）：移除成员（`group remove`）、轮换组口令（`group rotate`）；
- 成员：登记/更新/撤销**自己的**条目、自愿退出（`group leave`）；
- **成员永不自动移除**（不设离线超时）：离线成员的条目与使用统计保留；仅主动退出或管理员移除两种回收路径；
- 成员被移除/退出 → 其登记条目整批回收 + 在建会话断开 + 成员表除名（revision+1 广播）。

#### 4.7.5 离线语义

- **G 离线**：房间暂不可用（池不可写、新成员不可见、use 应答不可达）；成员可按本地缓存的池快照尝试点对点使用（最终仍由登记方 Gate 裁决）；登记/撤销动作本地排队，G 恢复后重试；
- **登记方离线**：其条目在池内仍可见（目录语义），但使用不可达（点对点拨号失败），不做任何代替；
- **权威源与兜底**：权限的真实准入在登记方 Gate（allow.toml），G 维护的池只是目录；目录与登记方白名单不一致时以登记方 Gate 为准——默认拒绝兜底不变。

#### 4.7.6 错误段位与 CLI

- 错误段位 `GROUP-`：001 组凭据/角色非法（非成员操作、管理员动作越权）、002 池写校验失败（非 owner 写入）、003 信封/协议违规；组口令验证失败沿用 AUTH- 段位；
- CLI 命令组见第 9 章 `group`；`fabric.toml` `[group]` 段参数见 4.5。

---

## 5. 会话域设计（fabric-convert）

### 5.1 子流与多路复用 [M1]

- 一切转换器会话 = 一条 libp2p 子流（QUIC 流或 yamux 流），协议名即转换器注册的 `/peercap/<name>/<semver>`；版本协商取双方共同最高版本。
- 子流建立是 O(1) 操作，上层无需关心底层是 QUIC 还是 yamux（FD-6）。
- 请求-响应类信令（上层 auth/ctrl/room 等）复用同一子流设施，编解码统一为 `u32 LE 长度前缀帧承载 + JSON 信封`，单帧上限 16 MiB。

### 5.2 统一帧格式（权威定义，附录B 同文）[M1]

```text
Frame {
  len:     u32 LE,          // payload 长度，≤ 1 MiB
  kind:    u8,              // 0x01 DATA | 0x02 CLOSE | 0x03 ACK | 0x04 PING | 0x05 META
  flags:   u8,              // 0x01 EOM | 0x02 URGENT
  payload: bytes
}
```

- **背压**：写侧经每子流 1 MiB 有界通道；读侧应用 governor 令牌桶（速率与突发 = 2×速率×0.1s），参数由上层按能力约束注入。
- **CLOSE**：优雅关闭（先发 CLOSE 帧再 abort 子流）；上层紧急切断等强拆路径可跳过 CLOSE 直接 abort（基座提供两种拆除接口）。
- **META**：会话元数据（job-id、块偏移等），不影响 DATA 序。
- **URGENT**：保留给上层控制类帧优先投递（如撤销通知）。

### 5.3 违规治理与未认证流量预算 [M1]

- **违规计数**：帧解码失败 / 超长 / 非法 kind 计协议违规，单连接累计 3 次即断开并计入本地事件流；上层收到 Violation 事件后自行决定是否拉黑。
- **未认证流量预算**：连接在**首次 Gate 放行通过前**，累计解码信封 ≤ 64 KiB 或 ≤ 8 帧；超限直接断连（计 NET-003 协议违规）。预算先于一切策略执行——恶意对端无法在通过任何准入之前消耗本机解码资源（对应上层复审项 F-S3-01 的权威落点）。
- **PING/keepalive**：子流级 0x04 帧保活；连接级依赖 QUIC keepalive / yamux ping。

### 5.4 会话事件流（EventSink）[M1]

基座不落审计，但把会话事实完整上抛，供上层落审计/计量：

```text
Event { SessionOpened{proto, peer, session_id}, SessionClosed{session_id, reason, bytes_tx, bytes_rx, duration},
        Violation{peer, kind, count}, PeerEvent{Connected/Disconnected(peer, via)} }
```

上层 PeerCap 的 AuditLogger 即 EventSink 的消费端（其《详细设计》6.1 SessionCtx.audit 的数据源）。

---

## 6. 转换域设计（协议转换引擎）

### 6.1 Converter trait 与注册表 [M2 起，随转换器扩充]

```rust
#[async_trait]
pub trait Converter: Send + Sync + 'static {
    /// 本转换器协议名，如 "/peercap/tcp/1.0.0"
    fn proto(&self) -> &'static str;
    /// 暴露清单展示用摘要（不含敏感字段）
    fn describe(&self, cfg: &ConverterConfig) -> Result<ResourceSummary>;
    /// 建立会话：Gate 已通过后才会被调用；实现只做资源适配与搬运
    async fn open(&self, ctx: BaseSessionCtx, stream: StreamRef) -> Result<()>;
    /// 强制关闭钩子（Gate 撤回 / 本地拆除）
    fn abort(&self, session_id: &str);
}

pub struct BaseSessionCtx {
    pub peer: PeerId,
    pub proto: &'static str,
    pub limits: Limits,            // 带宽/速率/并发（上层按约束实例化后注入）
    pub gate: GateHandle,          // 会话内周期复核（如令牌中途撤销）
    pub events: EventSink,         // 会话事件上抛
}
```

约定：`open` 返回即会话结束（内部自管循环）；实现内**禁止**发起任何未在 cfg 白名单内的本机连接（FD-3 第三道防线）；一切异常以 `FabricError` 上抛，由会话调度统一计违规与事件。

注册表：编译期注册内建转换器（feature 门控：`tcp`、`serial`…全默认开启，嵌入式构建可裁剪）；运行期仅允许注册白名单声明的扩展（基座不提供 WASM 宿主，动态扩展属上层）。`/peercap/` 前缀为保留前缀，重名注册拒绝。

### 6.2 TcpForward —— 端口转发 [M2]

**语义**：对端在本机打开"远程端口镜像"（tunnel acceptor 监听），本地应用连镜像端口，流量经加密子流到达本机侧真实目标。

- 会话流程：对端连接镜像端口 → 发起 `tcp.open` → **Gate 准入通过后才向目标发起真实 `TcpStream::connect`**（拒绝即不产生任何出站连接，防探测）→ `copy_bidirectional_with_limit` 双向搬运（governor 限速）→ 任一侧关闭 / Gate 撤回 / 空闲超时即结束并上抛 SessionClosed（字节数、时长）。
- 约束参数（上层注入）：目标 host:port 白名单（上层默认仅 127.0.0.1/32）、并发会话数（默认 2）、带宽 kbps、时段窗；空闲 5min 关闭。
- 错误段位：`TP-001..`（目标拒绝、会话超限、配置非法）——线上错误码与上层共用（附录C）。

### 6.3 UdpSession —— 数据报会话化转发 [M2]

- 会话表：`(peer, dst_ip, dst_port) → socket 五元组`，空闲 60s 回收；会话数上限限制表大小。
- **仅出站**：禁止广播 / 多播目标，禁止源地址伪装（防反射放大）。
- 限速按包速率（max_pps，默认 200）；会话时长上限默认 30min。
- 错误段位 `UDP-001..`；典型场景：DNS、SNMP、RTP 监控流。

### 6.4 UdsForward —— Unix socket / Named Pipe 转发 [M2]

- `uds.open {path}`：path 先 realpath 再对白名单核对，再校验本进程对 socket 的读写权限；Windows 等价物为 Named Pipe（路径写 `\\.\pipe\name`）。
- 转发语义与 TcpForward 相同（字节流双向）；默认会话 2、时长 30min。
- 错误段位 `UDS-001..`；典型目标：docker.sock、ssh-agent。

### 6.5 SerialTap —— 串口透传 [M2]

- 参数（上层注入白名单）：设备路径、波特率（默认集合 9600/19200/38400/57600/115200）、校验位、停止位；数据帧原样透传，不做协议解析。
- 独占：tokio-serial 打开期间持文件锁；本机占用中返回设备忙。
- **只读镜像缓冲**（机制，上层决定开启）：写内容同时写入环形缓冲（最近 1 MiB）供上层审计界面读取。
- 错误段位 `SER-001..`。

### 6.6 UsbTap —— USB 接口透传 [M3·可收缩]

- nusb 枚举 VID:PID → 打开设备 → claim 指定 interface（互斥：同一接口同一时刻至多一个会话，内存 Mutex + 本地标记）→ 控制 / 批量传输按 op 透传。
- 默认排除 mass-storage 类设备（防整盘暴露）；设备拔出即会话关闭并上抛事件。
- 平台差异：Android 支持评估中，必要时降级为"仅消费、不提供"。
- 错误段位 `USB-001..`。

### 6.7 BlockStream —— 文件块流 [M3]

**语义**：把文件系统访问封装为"分块 + 校验 + 续传"的双向流，是文件共享类上层的传输载体（目录浏览等 op 语义由上层定义在其上）。

- 256 KiB 块 + SHA-256 逐块校验；接收端 ACK 窗口 4 块；发送端按块重传。
- 断点续传：续传键 = `(job-id, 规范化路径, 块序号)`；job-id 由上层生成、经 META 信封承载、跨重连稳定（PSR-S3-04 定稿：原"会话 ID"口径因基座 session_id 每会话重新生成导致续传永不命中，已废弃）；未完成状态由上层持久化（基座只提供帧与校验机制）。
- 错误段位 `FS-001..`（路径越界、校验失败、块序号非法）。

### 6.8 HttpGw —— HTTP 反向代理网关 [M3]

**语义**：对端以"方法 + 路径"调用本机（或本机可达）HTTP 服务，基座做代理与出站目标收敛。

- **转发**：hyper 客户端向 `base` 发起请求；剥离对端请求中的 `Cookie/Authorization/Host` 头，附加固定受控头（默认 `X-Peercap-Jti`，可配置）用于追踪；响应体超 `max_resp_bytes`（默认 8 MiB）截断；上游超时默认 30s；RPM 限速（governor 滑窗）。
- **出站目标收敛三件套**（基座机制，参数与上层《详细设计》7.8/13.4 一致）：
  1. `base` 黑名单段签发期校验：`169.254.0.0/16`、`fe80::/10`、`0.0.0.0`/`::`（防云 metadata SSRF；环回与内网地址保留显式授权能力，不影响本机服务用例）；
  2. `base` 为域名时首次解析后**锁定 IP 集**，每次转发前解析结果必须仍落在集合内，漂移即拒绝（HTTP-003，防 DNS rebinding）；
  3. 上游 3xx **一律不跟随重定向**，原样返回对端（防跳转绕过 ACL）。
- 路径模板匹配：按段分词，`*` 仅匹配单段且仅允许出现在模板末段，`**` 一律拒绝；比较精确段大小写敏感；未命中默认拒绝。
- 错误段位 `HTTP-001..`（002 = ACL 未命中；003 = 出站目标校验失败 / 解析漂移）。

### 6.9 MqttGw —— MQTT 主题代理 [M3]

- 对端以 MQTT 客户端经子流接入，本机侧以"伪装客户端"连真实 broker：CONNECT 时 client_id 强制改写为 `fabric-<会话ID前8>`（防对端自选 ID 冒充他人）。
- PUB/SUB 双白名单（MQTT 规范通配 `+`/`#` 语义，`#` 仅末层；`$SYS` 等保留前缀默认拒绝）；QoS 上限 1；消息速率限速；RETAIN 转发打标。
- 错误段位 `MQTT-001..`。

### 6.10 TunIp —— L3 虚拟网卡（fabric-tun，实验）[M3·实验]

- **稳定虚拟 IP 分配**（权威定义）：`ip = 10.66.0.(BLAKE3("peercap-tun:" + mesh_id + ":" + peer_id) 取模 253 + 2)`，冲突时带计数器二次哈希探测；**分配与成员加入顺序无关，成员退出不改变他端 IP**（消除"按成员序分配"的漂移缺陷——上层复审项 F-S3-05 的权威落点）；映射表随上层成员名单分发。
- 隧道：boringtun 用户态 WireGuard 封载；会话密钥与成员集合由上层注入（基座不持有成员语义）。
- 路由：仅 mesh 内网段 `10.66.0.0/24` 进 TUN，不劫持系统默认路由；MTU 1280。
- **残留治理**：接口命名平台自适应（M3 实现期澄清，2026-11-27 用户确认）——Linux/Windows 按 `ftun-<mesh_id 前 10>` 创建（恰 15 字符合规 Linux IFNAMSIZ 上限；原 `fabric-tun-<mesh_id 前 8>` 为 19 字符必创建失败），macOS 由内核分配 utun 名、创建后本地记录映射；残留识别按"10.66.0.0/24 段内属主标记 + PID 状态文件"（命名约定在 macOS 失去落点）；进程启动自检检测并清理本进程残留接口与路由表项（仅清理属主为本机的）；SIGTERM/SIGINT 退出路径同步卸载（上层复审项 F-S3-07 的权威落点）。
- 平台权限：桌面管理员、Android VpnService；默认关闭。

### 6.11 新增一个转换器的标准四步 [全程]

| 步 | 动作 | 产出 |
| --- | --- | --- |
| 1 | 实现 Converter（proto/describe/open/abort） | fabric-convert/src/converters/<name>.rs |
| 2 | 协议名进附录B 与上层附录A（双向同步） | 协议名常量 |
| 3 | 错误段位分配（与上层共用总表） | 段位登记 |
| 4 | 单测 + 对拍器 + 性能基线 | 第 11 章用例编号 |

### 6.12 StreamCast —— 实时流域 [M3·可收缩]（v1.2 新增）

**语义**：把"本机产生的实时流"（屏幕画面、音视频、高频传感数据）以**有界延迟**搬运给对端。与 BlockStream（可靠块流）语义分立（FD-11）：StreamCast 丢帧优先于停顿，接收端永远消费"最新的画面"，不为追赶旧帧而停顿。采集、编码、解码、自适应控制器**全部属上层职责**——基座不感知帧语义、不引入编解码依赖（授权中立与依赖治理两条红线在实时流域不放松）；基座交付的是**传输、准入与调度机制**。

- **会话模型**：一次 cast 会话 = 一条子流（`/peercap/cast/1.0.0`）+ 角色（provider 发流 / viewer 观看）+ 参数（方向、档位上限、观众上限、时长上限）。provider 1:N viewer 经基座 fan-out（同一编码流组播给 N 个观众子流），观众数与会话数由 Limits 注入（默认并发观众 3、会话时长上限 60min）。实现口径（M3 澄清）：角色信封首帧 op 取 `{"op":"provide"|"watch"}`——对端拨入观看本机 channel 发 `provide`；7.1 的 `screen.start / screen.watch / screen.control` 三类语义属上层 PeerCap 场景经 Gate/StreamRequest 的准入策略映射，基座 StreamCast 层保持 provide/watch 通用口径。
- **双承载**：视频帧 datagram 优先（QUIC datagram，分片 ≤1200 B，帧头 12 B：session_id 4 + seq 4 + timestamp 4），乱序 / 丢失不重传——由上层以"最新帧优先"策略消化；控制与音频走可靠流（ACK 路径）。datagram 不可用（经 TCP+Noise 兼容传输）时整帧降级走 DATA 帧（payload ≤1 MiB 上限对单帧视频足够）。
- **观端反馈通道**：viewer → provider 每 500ms 一条 16 B 定长反馈帧（RTT / 丢包率 / 抖动 / 渲染缓冲水位），供上层自适应控制器消费——档位表与滞回阈值属上层策略（PFR 11 章 FR-SCM-03），基座只保证反馈通道的周期与可靠到达。
- **档位切换对齐**：provider 发 META 帧标记档位边界，viewer 以此丢弃跨档位旧帧（防花屏）；码率上限经 Limits 注入 governor 令牌桶承载。
- **撤销即断流**：Gate 周期复核（30s）对 cast 会话同样生效；Gate Deny / abort 强拆路径 ≤10s 内停止发送并向全部 viewer 上抛 SessionClosed（对齐上层撤销传播 ≤10s 口径）；viewer 侧残留 ≤1s 清屏提示。
- **中继口径**：cast 会话经 relay 时受单 Peer 4Mbps 预留约束（4.4），高码率由上层自适应降档消化；专用 relay 部署可经配置上调预留（默认值不变）。
- 错误段位 `CAST-001..`（CAST-001 会话超限、CAST-002 档位参数非法、CAST-003 反馈帧违规、CAST-004 fan-out 上限）。

**上层参考口径（屏幕共享）**：采集 API（Android MediaProjection / iOS ReplayKit Broadcast Extension 仅观看 / Windows WGC / macOS ScreenCaptureKit / Linux PipeWire portal）、硬编（MediaCodec / VideoToolbox / MF / VAAPI）、五档自适应阶梯（1080p60@8Mbps → 360p30@0.8Mbps）与滞回阈值、旋转重协商 ≤1s、观端 letterbox / 缩放、反控注入（Android 无障碍；iOS 仅观看）——全部登记于 PFR 11 章 FR-SCM（参数权威），架构挂 PFA 2.4；授权语义（confirm / 配额 / ACL）为上层 12 步管线叠加，基座零感知。

**v1.6 上层采集口径（Swallowdesk，权威见 8.7.3）**：v1 采集为桌面三平台（macOS/Windows/Linux）**Rust 侧统一实现**（scrap RustDesk fork 选型 + image crate JPEG 编码——spike 实测 720p 5.9ms/帧，帧直入 FrameSink 不跨 FFI）；档位三档 480p@10 / 720p@15（默认）/ 1080p@15 JPEG，五档自适应阶梯仍为 FR-SCM-02~08 follow-up 目标态；viewer 接入/断开经基座最小补 ViewerJoined/ViewerLeft 事件上抛（8.7.3）；Android/iOS 采集随移动端 FFI 绑定排期 follow-up。

### 6.13 SocksProxy —— 对端流量代理（v1.3 新增）

- **语义**：提供端授权后，消费端可经提供端出站访问**动态目标**——RFC 1928 SOCKS5 子集（无认证 0x00、仅 CONNECT、IPv4/域名/IPv6 三类地址；无 BIND / UDP ASSOCIATE）。"端 C 给了流量代理权限 → 端 A 可走端 C 的流量"。
- **线上模型**：每个 SOCKS5 CONNECT = 一条 `/peercap/socks/1.0.0` 子流，open 信封 `target = host:port`；目标解析在消费端完成（CLI 本地 SOCKS5 监听把 CONNECT 请求译为 open 信封），提供端转换器行为与 TcpForward 同款（连接上游 + 双向搬运 + EOM/CLOSE 收尾）；SOCKS5 reply 码是消费端本地协议态（05 00 成功 / 05 01 失败 / 05 02 被规则拒绝），非线上错误码。
- **权限口径（授权中立红线不变）**：代理权限 = Gate 白名单独立条目 `allow add --proto /peercap/socks/1.0.0 --target <单星通配|*>`（如 `10.0.0.*` 或 `*`；allow add 的 proto 为协议全名或 '*'，Gate 精确匹配），与端口镜像（proto tcp）分开授权；默认拒绝；Gate Deny → 子流拒绝（不产生出站连接，AC-M2-04 口径），消费端回 05 02 且会话继续。
- **CLI**：`tunnel open <local_port> --proto socks`（本地 SOCKS5 监听仅绑 127.0.0.1，不需要 --target）；serve `[[tunnel]]` 声明式同口径。
- 错误段位：`SK-`（SK-001 并发上限 / SK-002 白名单外目标 / SK-003 上游连接失败）；消费端本地 SOCKS5 解析违规（非法 greeting/request）直接断本地连接，不产生违规台账。

### 6.14 SshShare —— SSH 授权语义（v1.5 新增，tcp 端口特例）[M6·B3]

- **语义定位**：把本机 SSH 服务（sshd）以授权语义简化形态共享给对端。ssh = **tcp 端口特例、纯授权语义**——无新转换器、无新协议名、无新错误段位：线上复用 `/peercap/tcp/1.0.0` 子流（TcpForward，6.2 同款搬运与限速），open 信封 target 取**保留字面量 `ssh`**（区别于 host:port 形态与通配模板），提供端解析真实出站目标 = 本机 sshd（默认 `127.0.0.1:22`，fabric.toml `[ssh] port` 可配置）。
- **Gate 挂钩**：allow.toml 条目 `allow add <peer> --proto tcp --target ssh`——target=`ssh` 为**保留关键字**，仅匹配字面量 ssh、不落入 host:port / 通配模板匹配；提供端收 target=ssh 的 open 时先过 Gate 裁决，**未授权默认拒绝且不产生任何本机出站连接**（FD-3 第三道防线红线不变）。
- **CLI / serve**：`tunnel open <local_port> --via <peer> --proto ssh`（无需 --target）；serve `[[tunnel]] proto="ssh"` 声明式同口径；runtime 短名映射 `ssh → (proto=/peercap/tcp/1.0.0, target=ssh)`（与 6.13 socks 短名同机制）。
- 错误段位：复用 `TP-` 现行口径（目标拒绝 / sshd 不可达按 TP- 现行语义，不新增段位）。
- 验收：TC-F-B3-01/02（11 章）。

### 6.15 PrintGw —— 打印转换器（v1.5 新增）[M6·B3]

**语义定位**：对端可枚举本机打印机并提交打印任务——本机打印机以**授权名单形态**给对端用。协议名 `/peercap/print/1.0.0`（附录B 登记），request-response 信令形态（对齐 6.8 HttpGw：`u32 LE 长度前缀帧承载 + JSON 信封`编解码、单帧上限 16 MiB、违规 3 次断连；v1.5 修正：CBOR 表述与 6.8 现行实现不符，2026-11-30 用户确认统一 JSON）。

- **动作集（三动作）**：

| 动作 | 信封 | 语义 |
| --- | --- | --- |
| list | `{op:"list"}` | 返回本机打印机清单——**经 Gate 过滤后的可见集**：名称 / 默认标记 / 状态摘要；不可见打印机不进清单（防枚举探测） |
| submit | `{op:"submit", printer, title, data(mime+bytes)}` | 提交打印任务，返回 job_id；单任务负载上限 16 MiB（信封上限对齐） |
| status | `{op:"status", job_id}` | 任务状态查询：queued / printing / done / failed |

- **PrintBackend trait 抽象**（fabric-convert print.rs）：`async list() -> Vec<PrinterInfo>` / `async submit(PrintJob) -> Result<String>` / `async status(job_id) -> Result<JobStatus>`。**CupsBackend**（macOS/Linux）= `lpstat -p/-o` 枚举 + `lp -d <printer> -t <title>` 提交 + lpstat 查询（子进程调用 + 超时控制）；Windows 打印队列编译门控（feature 门控），实机待环境，**首版 Windows 构建不含 PrintGw**。
- **Gate 挂钩**：target = **打印机名单单星通配**（对齐 6.13 socks 口径）——`allow add <peer> --proto print --target "HP-*"` 或 `--target *`；list 仅返回 Gate 可见集，submit / status 按 printer 名单星通配精确裁决；**未授权默认拒绝**。
- **注册口径：显式注册**（对齐 HttpGw / MqttGw / StreamCast，**不进 Registry::builtin 静默集**）——打印后端强依赖本机打印环境，静默注册无意义；serve fabric.toml `[[print]]` 段（backend="cups"）声明式启用。
- **参数与限界**：单任务负载上限 16 MiB（信封上限对齐）、并发任务默认 2、RPM 限速（governor，对齐 6.8 httpapi 口径）——打印属**物理动作**，白名单 + 名单通配 + 限速三重收敛防滥用。
- 错误段位 `PRINT-001..`（PRINT-001 打印机不可见/不存在、PRINT-002 任务提交失败——后端拒绝/假脱机失败、PRINT-003 信封/参数违规）。
- 验收：TC-F-B3-03~06（11 章）。

---

## 7. 管控挂钩与本地安全基线

### 7.1 Gate 挂钩 [M1 骨架 → M2 完整]

```rust
pub trait Gate: Send + Sync + 'static {
    /// 子流建立 / 每个 op 信封 / 会话内周期复核时回调
    fn admit(&self, req: &StreamRequest) -> GateDecision;   // Allow | Deny(reason) | Pending(ticket)
}
pub struct StreamRequest {
    pub peer: PeerId,          // 对端身份（Noise 握手已验证）
    pub proto: &'static str,   // 目标转换器协议名
    pub op: Option<&str>,      // 请求-响应类信令携带；流式子流为 None
    pub params: OpParams,      // 资源参数（端口/路径/目标…），供上层核对
}
```

- **默认拒绝**：未注册 Gate 时，一切 admit 位置直接 Deny——基座"开箱即安全"，共享能力必须由显式注入的策略打开。
- **何时必问**：①子流建立（协议名 + 资源参数）；②请求-响应类每个 op；③流式会话周期复核（默认 30s，Gate 可借此撤回长会话——上层的撤销/总开关语义即挂在此处）。
- **Pending 语义**：Gate 可返回"待定"（如上层人工确认弹窗），基座挂起请求并计时（默认 60s 超时即 Deny），不阻塞其他会话。
- **cast 会话资源参数（v1.2）**：StreamRequest.params 携带方向（provider / viewer）、档位上限、观众上限与会话时长上限；op 取 `screen.start / screen.watch / screen.control` 三类准入语义（授权裁决为上层策略，confirm 映射建议见 PFR 11 章 FR-SCM-07）。
- fabric-cli 自带最小 Gate：`allow.toml` 白名单（PeerId × 协议名 × 资源模式），见第 9 章。
- **与连接认证的叠加（v1.3）**：id+口令验证通过（4.6）由 auth 模块自动向 allow.toml 追加全协议放行条目（替代手工 allow add）；协议级/目标级 ACL 仍按 allow.toml 既有条目与 Gate 裁决执行——口令解决"谁能连"，Gate 解决"连上后能用什么"，两者叠加、互不替代。

### 7.2 本地准入与出站防护 [M1]

- 入站：未登记协议名的子流网络层直接关闭；未通过 Gate 的转换请求不产生任何本机出站连接。**未完成 id+口令验证（4.6）的连接尝试开业务子流，直接 CLOSE 该子流（强制首协议，v1.3）**。
- 本地镜像监听（tunnel acceptor）默认只绑定 127.0.0.1，显式配置才对局域网开放。
- relay `allowed_peers` 名单准入（4.4）。
- 未认证流量预算（5.3）先于 Gate 执行。

### 7.3 基座威胁面与缓解（基座自查清单）

基座不含授权类威胁（令牌伪造、越权、转授权等属上层 STRIDE 清单）；基座自身的威胁面：

| 编号 | 类别 | 威胁场景 | 缓解措施 | 残余风险 |
| --- | --- | --- | --- | --- |
| FB-S1 | 仿冒 | 冒充对端 PeerId 建连 | Noise 握手验证静态密钥；PeerId = 公钥哈希；id+口令认证（4.6）要求持有服务端签发口令方可开业务子流，短 id 前缀比对防配置错连 | 口令泄露（凭据治理：TTL/撤销/失败断连缓解） |
| FB-S2 | 仿冒 | 口令在线爆破 | 验证失败立即断连整条连接 + 5 次/分钟封禁 10 分钟（AUTH-003，独立计数） | 分布式慢速爆破（生产建议固定口令限局域网 + 临时口令短 TTL） |
| FB-I1 | 信息泄露 | 中继 / 登记点窥探内容 | 端到端加密，relay 仅转发密文；rendezvous 仅存短租约地址 | 流量特征分析（时间/体积） |
| FB-I2 | 信息泄露 | mDNS 通告泄露团队/房间元数据 | 隐藏通告选项（4.1）；L2 发现不广播到链路本地 | 同网段仍可见节点存在 |
| FB-D1 | 拒绝服务 | 未认证连接洪水 / 畸形报文耗尽资源 | 未认证预算（64 KiB / 8 帧）+ 违规 3 次断连 + 每 Peer 并发上限 | 分布式洪泛（上游防火墙缓解） |
| FB-D2 | 拒绝服务 | relay 带宽被陌生人耗尽 | 预留限额 + allowed_peers 名单准入 | 名单未配置时的配额滥用（文档提示） |
| FB-D3 | 拒绝服务 | udp 转发被用作反射放大 | 仅出站、禁广播/多播、包速率与会话时长限额 | 低 |
| FB-I3 | 信息泄露 | HttpGw 被借道探测内网 / 云 metadata | 出站目标收敛三件套（6.8）：段位黑名单 + 域名 pin + 禁重定向 | 白名单内服务被滥访（上层 ACL 与配额缓解） |
| FB-E1 | 权限提升 | 转换器实现缺陷越权访问资源 | 转换器只认 cfg 白名单；Gate 拒绝不产生出站连接；CI 反向依赖检查 | 实现缺陷（fuzz 与代码评审缓解） |
| FB-E2 | 权限提升 | TUN 残留接口被其他进程利用 | 命名约定识别 + 启动自检清理 + 退出卸载（6.10） | 崩溃窗口（下次启动清理） |
| FB-S3（v1.4） | 仿冒 | 组成员冒用他人条目 / 管理员动作越权 | 池写校验来源 PeerId = 条目 owner（GROUP-002）；角色位随组口令（4.7.2）；权威准入在登记方 Gate，目录不一致以 Gate 为准（默认拒绝兜底） | 组口令泄露（与 FB-S1 同源缓解） |

### 7.4 权限条目双有效期与使用统计（v1.4 新增）

> **落位与红线划界**：双 TTL 与统计落在 fabric-cli 最小 Gate 的 `allow.toml` 条目（7.1 既有条目语义扩展）与 CLI 查询面——**Gate trait 与开放契约零变更**（自定义 Gate 的双 TTL 语义由上层自持）；本节属"独立使用形态的最小 Gate 实现"，不是授权语义类型入库（1.5 红线 1 划界不变）。

#### 7.4.1 AllowEntry 双有效期

`allow add` 条目新增两个可选字段 `usage_ttl` / `share_ttl`（allow.toml 条目级，**未设置 = 不过期**——向后兼容现状条目，显式设置才生效）：

| 有效期 | 作用对象 | 计时口径 | 到期效果 | 不影响 |
| --- | --- | --- | --- | --- |
| 使用有效期（usage_ttl） | 每消费端 × 权限条目 | 按**墙钟**自该端**首次使用**起 | **硬限制**：立即断开该端该权限在建会话 + 拒绝新子流 | 开放条目本身（保留）、其它消费端 |
| 共享有效期（share_ttl） | 权限条目本身 | 自**开放（登记）**起算 | **自动回收**：条目下线 + 断开在建会话 | 历史使用统计（保留可查） |

- **续期**：`allow renew <peer> --proto --target` 重置该消费端该权限的墙钟起点（条目保留语义下的恢复操作）；
- **组内登记条目**（4.7.3）：双 TTL 随登记进入组池；共享有效期由 G 与登记方各自本地到期回收（双定时器互为冗余）；使用有效期由登记方执行；
- 使用有效期裁决在登记方（Gate 放行入口 + 周期复核，7.1）：到点对该端该权限在建会话即时断开，此后新子流一律拒绝。

#### 7.4.2 使用事件与统计

- **事件面**：会话事件流（EventSink，5.4）新增权限维度记账——准入 / 关闭 / 时长 / 字节，本地事件日志持久化（默认 `~/.fabric/usage/`，**滚动保留 10k 条 / 10 MB**，聚合值不受滚动影响）；
- **双向上报**：使用事件**实时上报权限登记方**（复用事件通道；组内经 4.7 usage 动作汇聚组视图）——登记方与消费端各自维护本地统计，双向可见；
- **统计最小集**：次数、累计时长、字节量、最近一次时间；逐次明细（每会话）可查；
- **查询面扩展**：`fabric peers` / `status --json` 扩展权限维度——源端视角（开放权限 → 被哪些端用 → 次数/详情）、消费端视角（可用权限 → 我的用量）；组视图（组权限池 → 成员贡献/消耗）经 `group pool` 查询。三视图的 UI 呈现属上层应用（FFI/事件消费），CLI 为最小查询面（1.3 不做 UI）。

---

## 8. 对上层系统的接口契约

> 本章是上层消费面的权威定义；上层《PeerCap 详细设计》附录F 为其摘录。签名级以下细节（DDL、完整错误表）随 M1 启动在本仓库 docs/ 落地。

### 8.1 crate 清单与版本策略 [M1]

| crate | 内容 | 里程碑 |
| --- | --- | --- |
| fabric-node | 连接域全部（Swarm/发现/打洞/中继/连接状态机/事件流）+ 分组角色与组协调（4.7，M5） | M1 |
| fabric-convert | 会话域 + 转换域（帧/背压/违规治理/预算/Converter/注册表/九类转换器/镜像监听） | M1 骨架 → M3 全量 |
| fabric-tun | TunIp L3 数据面（实验，feature 门控） | M3 |
| fabric（facade） | 重导出常用类型，简化上层依赖声明（v1.9 起 = FFI 层内部唯一消费面） | M1 |
| fabric-ffi（v1.9 新增） | C ABI facade（cdylib + staticlib）：node/session/converter/codec/blockstream/cast 六模块 extern "C" 面 + fabric.h 契约头（机制权威 §8.8） | M4 |
| fabric_flutter（绑定包） | flutter_rust_bridge 注解层 + Dart 包（FFI 绑定 / 事件 Stream / GateProxy / 平台脚手架），**v1.9 起迁出基座 workspace、随 Swallowdesk 仓独立交付**（权威定义 PFR 10 章 FR-BIND / PFA 第 6 章） | 随上层仓演进（基座交付面改为 fabric-ffi 二进制资产） |

交付形态（v1.9 起）：上层消费面 = **C ABI 通用二进制资产**（fabric-ffi-{tag}-* 五端资产，§8.8；FR-BIND-08 ABI 版本锚定）。基座 crate 族自身仍经 **git 依赖锁定 rev** / semver 兼容承诺（破坏性变更须提前一个里程碑通告并双版本并行一个周期）供 FFI 之外的 Rust 消费者使用。

### 8.2 fabric-node 公开 API（签名级）

```rust
pub struct FabricNode { /* Swarm 句柄，全基座唯一 */ }
impl FabricNode {
    pub fn new(cfg: NodeConfig) -> Result<(Self, EventStream)>;
    pub async fn dial(&self, peer: &PeerId) -> Result<()>;
    pub async fn open_stream(&self, peer: &PeerId, proto: &str) -> Result<StreamRef>;
    pub fn set_idle_timeout(&self, secs: u64);
    pub fn local_peer_id(&self) -> &PeerId;
    pub fn short_id(&self) -> String;                              // 4.6.1 本端短 id（16 hex）
    pub async fn wait_verified(&self, peer: &PeerId, timeout: Duration) -> Result<()>;  // 4.6.2 等待出站方向验证完成
    pub fn peers_snapshot(&self) -> Vec<PeerView>;                 // 4.6.6 运行态查询（fabric peers / status --json 数据源）
}
// EventStream 变体：PeerConnected / PeerDisconnected / StreamInbound(proto, StreamRef) /
//                   Violation(peer, kind, count) / AddressChanged（触发重注册）/
//                   GroupEvent(v1.4，4.7：成员入组/移除/池变更 revision/使用上报——M5)
```

### 8.3 fabric-convert 公开 API

```rust
pub struct Registry { /* 转换器注册表 */ }
impl Registry {
    pub fn register(&mut self, c: Box<dyn Converter>) -> Result<(), FabricError>;  // 重名拒绝
    pub fn spawn_tunnel_acceptor(&self, listen: SocketAddr, target: TargetSpec) -> Result<TunnelId>;
}
pub trait Gate: Send + Sync + 'static { /* 7.1 */ }
pub struct FrameCodec;   // 附录B 帧的编解码器（上层可直接复用）
```

上层 PeerCap 的 ChannelHandler（其《详细设计》6.1）在 Converter 之上叠加 Capability / op 集 / ACL 模板；其 SessionCtx.audit 即 EventSink 消费端；其 PolicyEngine 即 Gate 实现。

### 8.4 fabric-tun 公开 API

```rust
pub struct TunMesh { /* TUN + boringtun */ }
impl TunMesh {
    /// 密钥与成员集合由上层注入，基座不持有成员语义。
    /// 注入物形态（v1.1）：local_key = 上层本端 X25519 私钥；
    /// members = (PeerId, 该成员 TUN 公钥) 表（由上层 roster 派生）。
    /// PeerId 以字符串文本承载（与会话域口径一致：fabric-tun 不依赖上层 crate，避免依赖环）；
    /// local_peer_id 为 M3 实现期增补（本端 IP 须经 stable_ip(mesh_id, 本端 peer_id) 推得，原签名缺本端身份输入）。
    pub fn new(local_key: &[u8; 32], local_peer_id: &str, mesh_id: &str, cidr: &str,
               members: &[(String, [u8; 32])]) -> Result<Self>;
    pub fn stable_ip(mesh_id: &str, peer_id: &str) -> Ipv4Addr;   // 6.10 稳定分配
    pub fn teardown(self);                                        // 含路由清理
}
```

### 8.5 章节归属明细（基座 ↔ 上层《详细设计》）

| 上层《详细设计》章节 | 基座交付内容 | 备注 |
| --- | --- | --- |
| 4.1~4.5 | fabric-node 全部机制 | 4.6 能力通告门控为上层叠加 |
| 6.4（帧与背压） | 帧格式权威定义（本方案附录B） | 双向同步（附录C） |
| 7.2~7.9 各节"机制"段 | 对应九类转换器 | 上层定义约束参数与 ACL 模板 |
| 9.6（TUN 数据面） | fabric-tun | 密钥派生/成员策略为上层 |

### 8.6 同步约束

帧格式、基座协议名清单（附录B：auth/group 信令协议 + 传输转换协议）、连接域默认参数在两项目文档间**双向同步**：基座侧变更须经上层回归（其对应用例）后合入；CI 校验两仓库协议名清单与帧常量一致（差异即构建失败）。错误码段位（NET-/TP-/UDP-/UDS-/SER-/USB-/HTTP-/MQTT-/FS-/CAST-/GROUP-）为线上契约，共同维护（FS- 补记闭环 PFR-S4-02；CAST- 随 6.12 新增；GROUP- 随 4.7 v1.4 新增）。

### 8.7 上层业务会话承载规范（v1.6 新增：chat / fs / cast；v1.8 增 rc；v2.0 增 clip）

**归属**：本节是上层 Swallowdesk 三大业务会话（文字消息 / 文件传输 / 屏幕共享）的**线上契约权威**——三个 Converter 全部在绑定包 fabric_flutter 注册（`Registry::new()` 自建注册表 + 显式 register，**不进 fabric-convert builtin**，基座零改动；应用协议归上层是 PF v1.5 L1013 既定口径）。基座交付的仍是传输、准入与调度机制（Converter trait / open_stream / blockstream / StreamCast / Gate），本节只定义上层信封、流程与策略。

**绑定包装配约束（批次①核实结论，2026-12-02）**：
- `Registry::builtin()` 内部的 StreamCast hub 实例**外部不可得**（fabric-convert converter.rs:143-159 自建）——绑定包必须 `let hub = Arc::new(CastHub::new())` 自持，经 `StreamCast::with_hub(cfg, hub.clone())` 注册进自建 `Registry::new()`，再注入 `FabricNode::new(config, gate, registry)`（registry 外部注入，node.rs:203-207；**无需基座补 hub getter**）。register 重名返回 `RegistryDuplicate`（chat/fs/cast 为新协议名无冲突）。
- `open_stream(addr, proto, timeout)` 无 params 参数——首帧 OpenRequest（附录B 帧 + params = Gate target 输入）由消费端上层按 5.2 信封构造发出。

#### 8.7.1 文字消息 /peercap/chat/1.0.0（绑定包 ChatConverter）

- **协议定位**：文字消息双向同步会话；双向对称（两侧均可发起），无 request-response 角色、无回执语义（送达确认属上层 UI 呈现，非线上契约）。
- **帧格式**（DATA 帧 payload 内信封，权威定义）：

  ```text
  DATA payload = [len: u32 LE][UTF-8 JSON]
  JSON = {"msgId": "<uuid>", "ts": <unix_ms>, "text": "<消息正文>"}
  ```

  - msgId：发送端生成的 uuid v4，幂等去重键（上层渲染层按 msgId 去重，网络层不重传不确认）；
  - ts：发送端墙钟 unix 毫秒（仅展示用途，不做顺序裁决——顺序以 DATA 帧到达序为准）；
  - text：UTF-8 消息正文（单帧上限受统一帧 1 MiB 约束，超限由上层分片为多条消息）。
- **会话模型**：一条子流承载整个聊天会话（不按消息建流）；converter open 会话建立后双端循环读帧，DATA → 上层 ChatMsgEvent{from, text, ts} 事件；CLOSE/EOM → 会话结束（上层标记离线）。
- **Gate**：target = `'*'`（无资源维度——连接准入即可收发，8.7.4）。
- **本地历史**：仅存本地（shared_preferences 限 200 条，P2P 无云端漫游）——上层职责，基座零感知。
- **本地化错误**：信封 JSON 解析失败 → 静默丢弃该帧并计数（不作协议违规断连——聊天是尽力而为面）；错误段位沿用 FS- 之外的通用帧治理，无专有段位。

#### 8.7.2 文件传输 /peercap/fs/1.0.0 上层承载细化（6.7 载体之上）

- **归属**：协议名 `/peercap/fs/1.0.0` 上层维护（附录B 注记既有口径）；绑定包 FsConverter 以 blockstream send_file/recv_file（fabric-convert blockstream.rs:244/375）包装，Converter 归上层、块流机制归基座。
- **send 流程**：上层生成 job_id（uuid，跨重连稳定）→ open_stream 拨号 + 首帧 OpenRequest（params = **规范化相对路径**）→ 对端 Gate 先验 → blockstream send_file（BEGIN META 携带 total_len；256KiB 块 + SHA-256 逐块校验；在途窗口 4 块）→ CLOSE("fs complete")。
- **recv 流程**：FsConverter open → blockstream recv_file 落盘至**接收目录**（上层设置项「默认接受文件目录」持久化，默认 `~/Downloads/Swallowdesk`）→ 每块校验 + set_watermark → 完成 clear。
- **断点续传**：ResumeKey = `(job_id, 规范化路径)`；v1 用 InMemoryResumeStore（同进程跨重连），持久化 store 登记 follow-up。
- **进度事件**：blockstream 无内建进度回调——经 `SessionStats`（send/recv 的 stats 参数）累计 add_tx/add_rx，上层 **100ms 轮询 snapshot** 发 TransferEvent（进度单调递增至 100%；发送侧总量以 BEGIN.total_len 计）。
- **512MiB 上层软限**：接收 Converter 收 Begin 后判 `total_len > 512 MiB` → 拒绝并断流（上层策略，提示对端与用户）；基座 MAX_TOTAL_LEN 1 TiB 不变（FS-001 口径不动）。发送端 UI 同步提示超限。
- **Gate**：target = OpenRequest params = 规范化相对路径模式（`'*'` 单段通配，allowfile glob_single_star 口径）；Gate 是**先验准入**（基于拨号声明），BEGIN 实际路径一致性 + 软限属接收 Converter **后验职责**（两层防御）。

#### 8.7.3 屏幕共享上层采集口径（6.12 v1.6 修订）

- **平台范围（用户全平台口径，2026-12-02）**：采集为**桌面三平台 macOS/Windows/Linux 统一实现**——Rust 侧采集 crate 选型经批次① spike 定稿：**scrap（RustDesk fork，git 依赖 libs/scrap）**（Windows DXGI / macOS CGDisplayStream + SCK feature 回退 / Linux X11 XShm，Wayland portal 实验性登记 follow-up）+ JPEG 编码用 image crate 内置（spike 实测 720p@q70 = 5.9ms/帧、占预算 9%，无需 turbojpeg C 构建链），**一套代码三平台编译**；Android/iOS 随移动端 FFI 绑定排期（requirement L22「全平台分批」既定口径，follow-up 登记非砍掉）。
- **帧管线**：Rust 采集 → JPEG 编码（质量 ~70）→ **FrameSink 直入**（fabric-convert cast.rs:264-286，单帧 ≤1 MiB-12）→ 基座 StreamCast 传输——**provide 方向帧流不跨 FFI**（原最大吞吐风险消除）；watch 方向 Rust→Dart FRB StreamSink→Flutter Image.memory 渲染，吞吐阈值 **≥10fps@720p**——批次① spike 实测验证：帧均 219KB → 720p@15 ≈ 3.3MB/s，StreamSink 底层 allo_isolate Vec<u8> 默认 DartExternalTypedData **零拷贝**（Dart 侧直接消费 Uint8List 直喂 Image.memory），属低负载（社区同通道 ~60FPS 视频案例）；**降级路径（480p@10fps / 纹理直送）无需启用，720p@15fps 直达可行**。
- **档位三档可选（UI 层）**：480p@10fps / **720p@15fps（默认）** / 1080p@15fps；自适应档位阶梯与反控仍为 FR-SCM-02~08 follow-up 目标态（6.12 原五档口径不变，作长期演进）。
- **运行时调节（v2.0 新增，TwinDesk 口径）**：原 `cast_provide(tier, screen_id)` 一次性指定、中途不可调——v2.0 新增绑定包 `cast_update(tier: Option<u32>, screen_id: Option<u32>)` FFI：进程级共享态（AtomicU32 tier + Mutex<Option<u32>> screen_id）随 Arc 传入采集线程，`capture_loop` 循环头读共享态——tier 变化即重算档位参数（帧间隔/目标高度即刻生效）、screen_id 变化即重枚举 Monitor 按 id 匹配（失败保持旧屏不退出循环）；无活动 provide 时报错（错误段位按现行 cast.rs 口径）。**质量显示（TwinDesk 口径）**：fps（帧到达间隔滑动平均）与码率（JPEG 字节累计/秒）由上层 Dart 侧帧到达统计（零基座改动）；**延迟**经 cast 转换器 op 白名单扩展 `stats`——观众端发 `{"op":"stats","ts":<ms>}`，provider 原样回 `{"op":"stats_ack","ts":同值}`（未知 op CAST-002 口径不变），观众端基座转 StatsRtt 事件上抛、上层展示 RTT。
- **viewer 接入/断开提示**：Feedback 首帧感知**判定不可靠**（首个反馈帧延迟 500ms / 反馈是网络指标非身份 / 断开无特征 / 多观众不可分）——**基座最小补 ViewerJoined/ViewerLeft 事件**：Channel 已有 viewers 计数且 fetch_add/fetch_sub 已在观众接入/断开点（cast.rs:404/:464），CastHub::provide 返回值增发事件通道（mpsc::Receiver），run_provider 在计数变更处 send `ViewerJoined{peer}` / `ViewerLeft{peer}`；改动面 cast.rs ~20 行 + 单测（基座最小补法原则，批次③步骤 1 前实施）。上层交互：Gate allow 直接可看（无请求-同意信令），**共享方（被看端）弹窗提示 viewer 接入/断开**。
- **平台细节**：macOS 屏幕录制 TCC 权限预检 + 引导（上层职责，开发宿主手动授权）；Windows DXGI / Linux X11 先行，**Wayland 缺口 v1 明示**（补位方案经 spike 核实后登记 follow-up）。

#### 8.7.4 上层会话协议 Gate target 口径（v1.6 三协议定稿 + v2.0 clip 增补）

| 协议 | target 语义 | v1 登记口径 | 校验层次 |
| --- | --- | --- | --- |
| /peercap/chat/1.0.0 | 无资源维度 | `'*'` | 连接准入即可收发 |
| /peercap/fs/1.0.0 | 规范化相对路径模式 | 设备页登记（`'*'` 通配或路径模式） | 先验 = Gate（拨号声明）；后验 = BEGIN 一致性 + 512MiB 软限（接收 Converter） |
| /peercap/cast/1.0.0 | channel 名模式 | `'*'`（档位/方向在第二帧 CastOp，非 Gate 维度） | 先验 = Gate；撤销经 Gate 周期复核 ≤10s 断流（6.12 既有） |
| /peercap/clip/1.0.0 | 无资源维度（v2.0 新增） | `'*'` | 连接准入即可推送（8.7.6） |

三协议全部经 Gate 审计——权限视图、使用统计、撤销传播与既有六协议**同维度一致**（不走 tcp 旁路，rejected Option B 口径）；设备页 protoOptions 同步增 chat/fs/cast 三项显示名。

#### 8.7.5 远程控制 /peercap/rc/1.0.0（绑定包 RcConverter，v1.8 新增）

- **协议定位**：远程控制输入事件承载（remote control）——控制端（viewer）把本机输入事件转发给被控端（provider）本机注入；**独立双向子流承载单向输入事件流**（对齐 chat 形态：无角色协商信封——open 即事件流，方向语义由拨号方决定：拨号方 = 控制端、拨入方 = 被控端）。上层 Swallowdesk "远程控制"业务落档（rustdesk / crossdesk 对标调研定稿，执行文档 127 条，2026-12-03），与 6.12 StreamCast 屏幕共享组合使用（观看画面 + 注入输入），协议面相互独立；RcConverter 归**上层绑定包 fabric_flutter 新增 rc.rs**（`Registry::new()` 自建注册表 + 显式 register，**不进 fabric-convert builtin**，基座零改动预期，对齐 chat 归属口径）。
- **信封格式**（DATA 帧 payload 内，权威定义；对齐 chat）：

  ```text
  DATA payload = [len: u32 LE][UTF-8 JSON]
  JSON = {"t": "<事件类型>", ...事件字段}
  ```

  线上键码 / 坐标标准 = crossdesk 调研口径：**坐标归一化**（0-1 浮点，与被控端分辨率解耦）、**键码平台无关**（特殊键统一 USB HID usage）。事件集（v1 六类）：
  - 鼠标移动 `{"t":"mm","x":<0-1 浮点>,"y":<0-1>}`；
  - 鼠标按下 / 抬起 `{"t":"md"|"mu","x":…,"y":…,"b":0|1|2}`（b：0=左 / 1=右 / 2=中）；
  - 滚轮 `{"t":"mw","dy":<i32 格数>}`；
  - 键盘按下 / 抬起 `{"t":"kd"|"ku","ch":"a","hid":<u32 USB HID usage>}`——ch = 可打印字符（Unicode）、hid = USB HID usage（特殊键），二者至少其一；**无 mods 字段**——修饰键作为独立 kd/ku 事件序列传输。

  **v2.0 事件集扩展（六类 → 十一类，TwinDesk 远程交互能力移植）**：
  - 触摸三件套 `{"t":"td"|"tm"|"tu","x":<0-1 浮点>,"y":<0-1>}`（TouchDown/TouchMove/TouchUp）——被控端注入映射 = 左键三件套（td → ButtonDown、tm → MouseMoveAbs、tu → ButtonUp），触摸即左键（ToDesk 口径，不引入独立触摸注入动作）；x/y 0-1 归一化校验与 mm 一致；
  - 捏合缩放 `{"t":"pz","s":<f32 缩放系数，>0>}`——被控端注入映射 = `s>1` 放大方向（Ctrl 按下 + 滚轮上 + Ctrl 释放）、`s<1` 缩小方向（Ctrl + 滚轮下），步数按 |s| 阈值折算（实现口径：每 0.5 步进一档）；s ≤ 0 或非数字 = 字段非法（RC-005）；
  - 媒体键 `{"t":"mk","code":<u8>}`——code 白名单 1~8：1=播放/暂停 2=下一曲 3=上一曲 4=音量+ 5=音量- 6=静音 7=亮度+ 8=亮度-；enigo Media 键映射表定义在 rc.rs（平台不支持时按注入失败 RC-004 既有链路计）；code 出白名单 = 字段非法（RC-005）。

  **速率与节流注记（v2.0）**：RateWindow 240 事件/s 不变——触摸 tm 连续事件由上层 Ticker 节流（每帧 ≤1 次，≤60/s）兜底，与 mousemove 同口径，不提高限速上限。
- **会话模型**：控制端 `open_tunnel_stream(addr, RC_PROTO, "*", …)` 拨号（Gate target 恒 `'*'`，对齐 chat）成功后持续发送输入事件流；被控端拨入读循环逐信封注入本机。一条子流承载整个控制会话（不按事件建流）；CLOSE / 子流关闭 → 会话结束——**无独立 idle 超时**（沿用绑定包 chat 先例，随子流关闭而结束）；拨号超时 15s（DIAL_TIMEOUT 对齐 chat / cast）。
- **被控端注入**：enigo 0.6.1 crate——ch → `Key::Unicode(ch)`（enigo 按当前布局翻译，三平台通用）；hid → enigo 命名变体映射表（Return / Backspace / Delete / Escape / Tab / Space / 方向键 / Home / End / PageUp / PageDown / F1-F12 / 修饰键 Control / Shift / Meta / Option 等，**映射表定义在 rc.rs**）；鼠标 b → `Button::Left / Right / Middle`；滚轮 dy → `scroll(dy, Axis::Vertical)`；坐标归一化 → 被控端主显示器 enigo Abs 坐标换算（macOS = CGEvent points 口径，Windows / Linux = 物理像素；spike 已证 enigo macOS Abs 直接 CGEvent post CGPoint，Retina 换算实现时实测校准）。
- **防御**：① **非法信封**（JSON 解析失败 / 事件类型未知 / 字段非法）→ report_violation 违规计数，**累计 3 次断连**（FR-SESS-04 口径）；② **被控端 RateWindow 高吞吐限速**：**240 事件/s 滑动窗口 1s**（mousemove 120Hz × 2 倍余量，批次② 定值落地；超限背压等待而非丢事件）；③ **注入失败上抛**（批次② 实测 + 用户决议 2026-12-03）：enigo 0.6.1 权限错误在**构造期**——macOS 无辅助功能 TCC 权限时 `Enigo::new()` 即失败（`NewConError::NoPermission`），注入期 `InputError` 五变体无权限形态；口径 = **init 降级**：构造失败不阻断 init，注入器降级为失败注入器（每次注入报 RC-004 + 引导文案"缺少辅助功能权限…系统设置 > 隐私与安全性 > 辅助功能"，对齐 cast ProviderError TCC 引导口径），app 其余功能不受影响；**注入期失败连续 5 次断会话**（MAX_INJECT_FAILS=5 定值落地）。
- **授权口径（用户决议 2026-12-03）**：Gate allow 条目准入（target='*'）+ 被控端弹窗提示"正在被控制"（**ControlledStart / ControlledStop 事件上抛**，对齐 cast ViewerJoined 口径）+ **被控端一键断开**（aborts 强拆信号 + CLOSE，对齐 chat FR-SESS-08 强拆路径；批次② 定稿：**强拆信号先行、CLOSE 尽力送达**——被控端读循环 select 在 CLOSE 帧与强拆信号同时就绪时随机分支，信号先行保证结束原因稳定为"一键断开"）。**不引入请求-同意信令**（与 cast 口径一致——Gate 放行即准入，UI 层提示 + 可断开）。
- **capabilities 交换**：注册即自动透出（PeerVerified 广播口径不变，v1.7 4.6.2 能力交换机制直接覆盖，无新增交换面）——对端 `peers` / grants 树可见 rc 能力行。
- **Gate**：target = `'*'`（无资源维度——连接准入即可控制，对齐 chat；经 Gate 审计不走 tcp 旁路，8.7.4 同维度一致）。
- **本地化错误**：错误段位 **RC-00x 定义在绑定包 rc.rs 内**（对齐 chat 错误段位归转换器文件的口径——非基座段位，不进附录B 基座错误段位清单）。

#### 8.7.6 剪贴板同步 /peercap/clip/1.0.0（绑定包 ClipConverter，v2.0 新增）

- **协议定位**：剪贴板文本双向同步会话（TwinDesk 口径：复制在一端、粘贴在另一端）——任一端剪贴板变更即推送到对端，双端对称（两侧均可发起，对齐 chat 双向形态）。归属**上层绑定包 fabric_flutter 新增 clip.rs**（`Registry::new()` 自建注册表 + 显式 register，不进 fabric-convert builtin，对齐 chat/rc 归属口径）；实现形态完整复用 chat 泛 FFI 泵模式（SessionQueue + ConverterCbs + SessionDataCbs + 事件总线）。
- **帧格式**（DATA 帧 payload 内信封，权威定义；对齐 chat）：

  ```text
  DATA payload = [len: u32 LE][UTF-8 JSON]
  JSON = {"ts": <unix_ms>, "text": "<剪贴板文本>"}
  ```

  - ts：发送端墙钟 unix 毫秒（展示用途，去重由上层内容 hash 比对承担）；
  - text：UTF-8 剪贴板文本（单帧上限受统一帧 1 MiB 约束；**文本先行**——图片剪贴板（base64 分片，TwinDesk 上限 10MB）登记 follow-up 不进本轮）。
- **会话模型**：一条子流承载整个同步会话；converter open 会话建立后双端循环读帧，DATA → 上层 ClipMsgEvent{from, text, ts} 事件；CLOSE/EOM → 会话结束。无角色协商信封（open 即同步流，对齐 chat/rc）。
- **Gate**：target = `'*'`（无资源维度——连接准入即可推送，8.7.4 v2.0 增补行；经 Gate 审计不走 tcp 旁路）。
- **防御**：非法信封（JSON 解析失败/字段缺失）→ 违规计数**累计 3 次断连**（FR-SESS-04 口径）；错误段位 **CLIP-001 信封非法、CLIP-002 拨号失败，定义在绑定包 clip.rs 内**（对齐 chat/rc 口径——非基座段位，不进附录B 基座错误段位清单）。
- **capabilities 交换**：注册即自动透出（v1.7 4.6.2 机制直接覆盖，无新增交换面）。
- **上层交互口径**：控制/会话侧开关化——开启后上层轮询系统剪贴板（内容 hash 比对防自回环）→ clip_send；收到 ClipMsgEvent → Clipboard.setData 本机剪贴板（防回环：本端刚推送的 hash 入 recent 集合，收到自己 hash 的事件不写入）。

### 8.8 C ABI FFI 通用二进制（fabric-ffi）（v1.9 新增）[M4]

**定位**：上层（Swallowdesk 绑定包 fabric_flutter 及其他外部项目）消费基座的**唯一二进制交付形态**——基座构建期产出 C ABI 通用二进制资产，上层经链接期静态/动态链接消费，Cargo 依赖面零基座 crate（FR-BIND-06 新口径：Rust 侧仅 FFI 声明）。facade crate（fabric）保持 FFI 内部唯一消费面（FR-BIND-06 精神延续），8.2~8.4 的 Rust 公开 API 章节仍为 facade 消费者权威。

**资产矩阵**（release.yml ffi-desktop / ffi-android / ffi-ios 三 job；资产名 `fabric-ffi-{tag}-*`，全部内含 fabric.h）：

| 端 | 资产 | 形态 |
| --- | --- | --- |
| macOS | fabric-ffi-{tag}-universal-apple-darwin.zip | 双架构 lipo 合并 universal dylib + staticlib（合并前不 strip 保符号完整性） |
| Linux / Windows | fabric-ffi-{tag}-x86_64-unknown-linux-gnu.zip / -x86_64-pc-windows-gnu.zip | per-triple .so / .dll（mingw-w64 交叉）+ 静态库 |
| Android | fabric-ffi-{tag}-android.zip | NDK 4 ABI（arm64-v8a / armeabi-v7a / x86_64 / i686）.so + .a |
| iOS | fabric-ffi-{tag}-ios.xcframework.zip | device + sim staticlib 双 slice xcframework（Apple 禁 app 携带第三方动态库） |

**fabric.h 契约头**：header.rs 内 `FABRIC_H` 契约文本为权威，经 `cargo run --release -p fabric-ffi --example extract_header` 导出；同步断言测试逐导出函数对 FABRIC_H grep 校验（手写不引 cbindgen——契约面小而稳定，断言测试足够）。

**FFI 设计机制**（同步阻塞式 C ABI，不做跨 ABI async）：

1. **句柄**：Rust 对象（node/registry/session/decoder/resume_store/cast_hub）入全局 `Mutex<HashMap<u64, Entry>>`，C 侧只见 u64；悬垂访问返回 `FFI_ERR_BAD_HANDLE`，显式 release 与创建成对出现。
2. **回调**：统一 `fn(user_data: *mut c_void, ...)` 签名；回调在基座 runtime 线程执行、须快速返回、指针参数随回调返回失效（上层回调内拷贝）；所有调用点包 `catch_unwind`（panic 不得跨 ABI 边界）。
3. **错误**：`int32` 返回码（0 成功 / 负数通用错 / 正数映射 FabricError），详情入线程局部 `LAST_ERROR`，经 `fabric_ffi_last_error()` 读取。
4. **异步桥**：全局 `OnceLock<tokio Runtime>`（multi_thread），同步 FFI 一律 `block_on`；事件泵 = node_new 后基座 spawn 将 `NodeEvent`（已补 Serialize/Deserialize）逐条 JSON 推 `event_fn` 回调。

**查询双轨**：高频复杂方法给显式函数（known_peers / peers_snapshot / token / allow / usage / group 等，JSON 进出）；低频同步方法统一 `ffi_call_json(node, method, args_json, out, cap)` 内部 match 分发（facade 权威不变）。异步动作（connect / dial / wait_verified 等）带 `timeout_ms` 参数。数据面 = open_tunnel 会话句柄（读泵逐 chunk 推 data_fn 回调 + 写桥 block_on）、FfiConverterBridge（跨 ABI 回调桥，converter 注册经 conv_cbs）、流式解码器 / 帧编码 / 块传输 / cast 各成句柄函数族——协议权威全部留基座。

**ABI 稳定性与版本锚定**（FR-BIND-08）：`ffi_version()` 返回 ABI 契约号；上层消费方显式 pin 基座资产 tag（Swallowdesk `FABRIC_FFI_TAG` 环境变量），升级须显式改 pin 且本地 DTO 契约对拍测试通过；基座侧 fabric.h 结构与符号变更 = BREAKING（CHANGELOG 通告制）。

**消费形态**：上层绑定包静态链接 staticlib 进自身 dylib（Swallowdesk：build.rs 按 FABRIC_FFI_DIR / vendor/ 查找 libfabric_ffi.a 静态链接，app 嵌入面不变）；外部通用项目经 cdylib dlopen + fabric.h 直调。

---

## 9. 独立使用形态（fabric-cli）[M1 骨架 → M3 完整]

基座不装任何上层系统即可使用：

```text
fabric
├── id init                        # 生成/导入身份（Ed25519，PeerId + 短 id 展示）
├── discover [--mdns|--rendezvous URL]     # 列出可达对端
├── allow add <peer> [--proto tcp --target 127.0.0.1:9090] [--usage-ttl <时长>] [--share-ttl <时长>]
│                    # 本地 Gate 白名单（手工放行；口令验证通过亦可自动登记）；双 TTL 可选、未设置 = 不过期（7.4）
├── allow renew <peer> --proto <协议> --target <资源>          # 使用有效期续期：重置该端该权限墙钟起点（7.4）
├── token create [--fixed|--ttl 24h] [--name <名称>]          # 签发口令：输出一次性明文；--ttl 默认 24h（4.6.3）
├── token list                      # 口令清单（不回显明文）
├── token revoke <id>               # 撤销口令：连带撤销 grants/allow/verified 并断连（4.6.3）
├── peer add <multiaddr> --id <短id> --token <口令> [--name <名称>]   # 持久目标表 fabric.toml [[peer]]（4.6.4）
├── peer list                       # 目标表清单
├── peer rm <短id>                  # 删除目标表条目
├── tunnel open <local_port> --via <peer> --proto tcp --target <host:port>
│                    [--token <口令> --id <短id>]    # --proto 含 socks（v1.3 6.13：动态目标流量代理，无需 --target；本地 SOCKS5 监听仅绑 127.0.0.1）
│                    [--token <口令> --id <短id>]    # --proto 含 ssh（v1.5 6.14：SSH 授权语义 tcp 端口特例，无需 --target；出站目标 = 本机 sshd）
│                    [--token <口令> --id <短id>]    # --token/--id 临时直传凭据，不落盘（4.6.4）
├── gw http --base http://127.0.0.1:8123 --allow "GET /api/*" --for <peer>
│                                  # --allow 接受 "METHOD /path"（前缀仅作标注，ACL 为路径维度）或纯路径 "/api/*"
├── gw mqtt --broker 127.0.0.1:1883 --sub "home/+/state" --for <peer>
├── print list --via <peer> [--target <模式>]                  # 枚举对端可见打印机（Gate 过滤后，6.15；--target = 打印机名单模式，与 allow 条目一致，缺省 "*"）
├── print submit --via <peer> [--target <模式>] --printer <名称> --file <路径> [--title <标题>]   # 提交打印任务
├── print status --via <peer> [--target <模式>] --job <job_id>   # 查询打印任务状态
├── tun up <mesh> --cidr 10.66.0.0/24 --peers <p1,p2>         # 实验特性
├── relay run --config relay.toml # 自建中继/登记点角色（与 4.4 口径统一）
├── group create                  # 创建分组：本端以分组角色常驻（serve [group]，4.7）；输出组 id（本端短 id）+ 组口令（一次性）
├── group join <G multiaddr> --token <组口令> [--name <备注>]   # 凭组 id + 口令入组（成员，AUTH 复用 4.6）
├── group grant --proto <协议> --target <资源> [--usage-ttl <时长>] [--share-ttl <时长>]   # 登记权限入组池（= allow add + 池登记同步，双 TTL 可选）
├── group revoke --proto <协议> --target <资源>   # 撤销登记（池内下线 + 在建会话断开）
├── group pool                    # 组权限池视图（owner × proto × target × 双有效期 × revision）
├── group members                 # 成员表（短 id / 角色位 / 加入时间）
├── group remove <成员短id>       # 管理员移除成员（条目整批回收 + 在建会话断开）
├── group leave                   # 自愿退出（自己的条目整批回收）
├── group rotate                  # 管理员轮换组口令（断开全部成员，凭新口令重入）
├── serve --config fabric.toml    # 声明式常驻形态：一份配置启动全部角色（权威定义 PFA 4.2，归一 PFR-S3-06②）
├── peers                          # 运行态对端视图：短 id/PeerId/方向/是否经 relay/活跃会话/授权来源（4.6.6，读 runtime.json）
└── status [--json]                # --json 含 peers 数组（与 fabric peers 同口径）
```

配置文件（`fabric.toml`）承载 listen / discovery / relay / idle 等连接域参数（键名与 4.5 一致）+ `[auth]` 段（tokens_file，4.6.3）+ `[group]` 段（role / pool_file，4.7）+ `[ssh]` 段（port，6.14）+ `[[print]]` 段（backend，6.15）+ `[[peer]]` 持久目标表（4.6.4）；`allow.toml` 是最小 Gate 的白名单（PeerId × 协议名 × 资源模式 + 条目级双有效期字段，7.4），未列出的请求一律拒绝；`tokens.toml` / `grants.toml` / `runtime.json` / `group_pool.toml` / 使用事件日志（`~/.fabric/usage/`，7.4）默认位于 `~/.fabric/`（路径可用 `[auth]` / `[group]` / `[gate]` 段覆盖）。

与同类工具的差异：

| 工具 | 加密隧道 | 跨 NAT | 多会话复用 | 协议转换/网关 | L3 |
| --- | --- | --- | --- | --- | --- |
| rathole / bore | 是 | 是 | 部分 | 否 | 否 |
| WireGuard 系 | 是 | 是 | — | 否 | 是 |
| fabric（本项目） | 是（E2E） | 是（打洞+中继） | 是（子流） | 是（9 类转换器） | 是（实验） |

---

## 10. 实施路线（M1~M4；M5 分组域、M6 B3 轻项为独立批次）

与上层 PeerCap 共用同一周轴（W1~W6）：基座里程碑 M# 与上层 W# 的对应关系如下，两项目在 W# 周末做联合集成验收。

| 里程碑 | 对齐周 | 目标 | 交付物 | 验收标准 |
| --- | --- | --- | --- | --- |
| M1 | W1 | 连接域 + 会话域骨架 + fabric-cli 骨架 | fabric-node 全量；帧/背压/违规治理/未认证预算；id/discover/allow/tunnel 最小集；id+口令连接认证（4.6：auth 协议/强制首协议/token/peer 命令/runtime.json 快照，v1.3） | 两台真机跨 NAT 建立加密连接互发 echo 流；未认证预算超限断连；无 Gate 时一切共享被拒；TC-F-AUTH-01~09 通过（v1.3） |
| M2 | W4 | 传输类转换器 + 准入强化 | TcpForward / UdpSession / UdsForward / SerialTap；Gate 周期复核与 Pending；relay allowed_peers | 回环吞吐 ≥ 1Gbps、跨机 ≥ 200Mbps；socat 虚拟串口对透传无错包；陌生 PeerId 预留被拒；Gate 拒绝不产生出站连接 |
| M3 | W5 | 网关与块流 + 设备与 L3 + 实时流 | HttpGw / MqttGw / BlockStream / StreamCast（可收缩）/ UsbTap（可收缩）/ TunIp；SSRF 收敛三件套；稳定 IP | httpbin/mosquitto 对拍通过；域名漂移与 3xx 用例拒绝；块流断点续传；cast 档位自适应与撤销断流用例通过；虚拟 IP 互通且成员退出后他端 IP 不变 |
| M4 | W6 | 加固与独立发布 | cargo-fuzz 全转换器；NAT 矩阵全量；性能加固；git tag + semver 承诺 | fuzz 48h 无 crash；NAT 矩阵通过率记录基线并出报告；上层 PeerCap W6 联调通过 |
| M5 | 独立批次（不对齐 W 轴） | 虚拟房间分组域 + 双有效期 + 使用统计（v1.4，依 requirement.md v0.2） | 4.7 全量（G 角色 / 组凭据 / 组协调协议 / 池持久化）+ 7.4（双 TTL / 使用事件与统计 / 查询扩展）+ CLI `group` 命令组与 `allow renew` | TC-F-GROUP-01~12 通过；组内流量零中转（G 面无业务流量）；目录与 Gate 双权威一致性用例通过；排期随 requirement.md 实现排期启动 |
| M6 | 独立批次（2026-11-30 排期确认） | B3 轻项：ssh 授权语义（6.14）+ PrintGw 打印转换器（6.15）+ print 命令族 | 6.14 SshShare（target=ssh 保留字授权 + tunnel open --proto ssh + [ssh].port）+ 6.15 PrintGw（PrintBackend / CupsBackend + 显式注册 [[print]]）+ CLI print 命令族（list/submit/status） | TC-F-B3-01~06 通过（11 章） |

收缩版（与上层 4 周收缩版对应）：基座裁剪至 M1 + M2（转换器仅 TcpForward），StreamCast / TunIp / HttpGw / MqttGw / BlockStream 顺延。

---

## 11. 测试与验收

| 层 | 手段 | 环境 | 里程碑 |
| --- | --- | --- | --- |
| 单元 | cargo test + proptest（帧编解码/续传键/稳定 IP 分配） | 纯内存 | 全程 |
| 集成 | 两节点 test harness（内存 swarm）；对拍器：iperf（吞吐）、httpbin（HttpGw）、mosquitto（MqttGw）、socat pty（SerialTap） | docker compose：node-a、node-b、relay、httpbin、mosquitto | M2 起 |
| 网络矩阵 | netem 丢包/限速；NAT 组合（full-cone / 受限 / 对称 × 双方）；relay 强制回退路径 | NAT 脚本矩阵 | M1、M4 |
| 混沌 | 随机断网 30s 重连、QUIC 连接迁移（切网卡）、relay 宕机切换、进程 kill 后 TUN 残留清理 | harness 注入 | M3→M4 |
| 安全 | cargo-fuzz（Frame / 各转换器解析器）；未认证洪水用例；反射放大用例 | CI 每夜 | M4 |
| 性能 | 回环 ≥ 1Gbps、跨机 ≥ 200Mbps；子流建立时延；断线重连 ≤ 30s；fabric 常驻内存 ≤ 40 MiB | 基线记录入库 | M2→M4 |

用例编号规则 `TC-F-##`，与上层 `TC-U-##` 分段；联合验收用例（上层消费基座 API 的端到端流）在上层第 15 章维护。

**连接认证验收项（v1.3，4.6）**：

| 编号 | 场景 | 预期 |
| --- | --- | --- |
| TC-F-AUTH-01 | 两节点：A 持正确口令连接 C | auth 验证通过（ok=true），allow.toml 自动登记 A，业务子流可开，grants 记录 token 来源 |
| TC-F-AUTH-02 | A 持错误口令连接 C | 响应 AUTH-001，整条连接立即断开 |
| TC-F-AUTH-03 | 未验证连接直接开业务子流 | 业务子流被 CLOSE（强制首协议），auth 子流不受影响 |
| TC-F-AUTH-04 | 信封非法（缺字段/坏 JSON） | 响应 AUTH-002 并断连 |
| TC-F-AUTH-05 | 同一对端 1 分钟内失败 5 次 | 第 5 次起 AUTH-003 封禁 10 分钟 |
| TC-F-AUTH-06 | 临时口令过期/撤销后对端重连 | 验证拒绝；已授权条目（grants/allow/verified）连带撤销、存量连接断开 |
| TC-F-AUTH-07 | C 反向向已验证的 A 开业务子流 | 直接可用（单向验证、双向可用） |
| TC-F-AUTH-08 | 配置短 id 与实际连接 PeerId 短 id 不匹配 | 连接拒绝（防冒充前缀比对） |
| TC-F-AUTH-09 | fabric peers / status --json | 短 id、方向、经 relay 与否、会话与字节、授权来源齐全；stale 运行态有提示 |
| TC-F-AUTH-10 | 双节点首连握手（v1.7） | 双方 peer_caps 各登记对端 Registry 注册协议集（AuthRequest.capabilities + AuthResponse.capabilities 两条路径）；旧对端（无字段信封）兼容为空集不覆盖既有登记 |
| TC-F-AUTH-11 | 双节点首连握手（v2.0.1） | 双方 peer_grants 各登记对端面向本端的 allow 条目简报（`*` 通配命中与对端首用墙钟 usage_start 一并携带；他端条目不入简报）；旧对端（无字段信封）兼容为空集不覆盖既有登记；无匹配授权简报为空集 |

**虚拟房间分组域与双有效期验收项（v1.4，4.7 / 7.4）**：

| 编号 | 场景 | 预期 |
| --- | --- | --- |
| TC-F-GROUP-01 | group create + 成员凭组口令入组 | 成员表一致（短 id / 角色位 / 加入时间），各成员快照 revision 相同 |
| TC-F-GROUP-02 | 成员登记权限（带双 TTL） | 池内可见（owner × proto × target × TTL），revision+1，在线成员即时收到变更推送 |
| TC-F-GROUP-03 | 离线成员重连 | AUTH 后按 revision 比对补拉快照，池视图与 G 一致 |
| TC-F-GROUP-04 | 成员写他人条目 / 非管理员执行 remove | GROUP-002 / GROUP-001 拒绝，池与成员表不变 |
| TC-F-GROUP-05 | 组内使用他人权限 | use 应答返回登记方短 id + 可达地址；点对点直连接通且不经 G 中转（G 面零业务流量）；登记方 Gate 二次判定生效 |
| TC-F-GROUP-06 | 管理员移除成员 | 该成员条目整批回收、在建会话断开、成员表除名（revision+1） |
| TC-F-GROUP-07 | 管理员轮换组口令 | 全部成员断开；旧口令入组 AUTH-001 拒绝；新口令重入成功 |
| TC-F-GROUP-08 | G 进程重启 | 池按持久化（0600）恢复，成员重连后 revision / 快照一致 |
| TC-F-GROUP-09 | 使用有效期到点（墙钟） | 该端该权限在建会话立即断开 + 新子流拒绝；条目保留；allow renew 后恢复 |
| TC-F-GROUP-10 | 共享有效期到期 | 条目自动下线（G 与登记方双定时器各自回收、互为冗余），在建会话断开；历史统计保留可查 |
| TC-F-GROUP-11 | 使用事件统计 | 登记方与消费端本地统计一致（次数/时长/字节/最近一次）；组视图经 usage 上报汇聚正确；双 TTL 未设置 = 不过期（向后兼容） |
| TC-F-GROUP-12 | 发现开关 | mDNS 默认关；显式开启后应答仅 PeerId + 地址，无权限信息 |

**B3 轻项验收用例（v1.5，6.14 / 6.15）**：

| 编号 | 场景 | 预期 |
| --- | --- | --- |
| TC-F-B3-01 | ssh 授权放行：授权 target=ssh 后 tunnel open --proto ssh 可连对端 sshd | 消费端经镜像端口连通提供端本机 sshd（出站目标 = 127.0.0.1:[ssh] port）；会话经 /peercap/tcp/1.0.0 子流正常交互（TcpForward 同款） |
| TC-F-B3-02 | ssh 非授权拒绝：未授权对端 open target=ssh 被拒且提供端零出站连接 | Gate 拒绝（TP- 目标拒绝口径）；提供端无任何对 127.0.0.1:22 的本机出站连接（防探测） |
| TC-F-B3-03 | print list 仅可见集：通配名单外打印机不出现在清单 | 清单仅含 Gate 可见打印机（名称/默认标记/状态摘要）；名单外打印机不进清单（防枚举探测） |
| TC-F-B3-04 | print submit 授权成功：授权打印机提交任务返回 job_id | 返回 job_id；本机假脱机出打印任务；status 轮询 queued → printing → done |
| TC-F-B3-05 | print submit 非授权拒绝：名单外打印机 PRINT-001 | 响应 PRINT-001（打印机不可见/不存在）；不产生本机打印动作 |
| TC-F-B3-06 | print status 与限速：状态查询正常；超 RPM 限速排队等待（v1.5 修正：滑窗口径） | status 查询正常返回任务状态；超出 RPM 限速的请求经 RateWindow 滑窗排队等待至窗口滑出后放行（不拒绝，对齐 6.8 httpapi 滑窗等待先例，http/mqtt/print 三处共用同一实现） |

---

## 12. 风险与开放问题

1. **对称 NAT 打洞率**：双方均为对称 NAT 时 dcutr 成功率低，只能依赖 relay；自建 relay 带宽成本按团队规模预算，M4 出实测通过率报告。
2. **libp2p 大版本升级**： Swarm 行为变更会波及全部上层；对策——fabric-node 是唯一 libp2p 消费面，升级在基座内消化并出变更说明，上层按 semver 无感。
3. **双文档同步成本**：帧格式与参数在上层《详细设计》仍有历史副本；M1 启动时完成迁移（附录C），此后单一权威 + CI 校验。
4. **nusb Android 支持**：仍在评估，必要时 Android 侧 UsbTap 降级为"仅消费、不提供"。
5. **boringtun 维护性**：用户态 WireGuard 实现的跟版成本；备选 wireguard-go 交叉编译（许可 MIT），仅作行为备选不引入代码。
6. **Windows Named Pipe 差异**：UdsForward 的等价语义在 Windows 上有安全描述符差异，M2 需专项用例。
7. **TUN 权限门槛**：桌面管理员 / Android VpnService，企业终端管控可能拦截；定位实验特性，默认关闭。
8. **基座独立发布的生态预期**：若无人复用，基座仍有"连接机制独立演进"的内部价值；不为追求外部使用者而扩大范围。
9. **分组 G 目录单点（v1.4）**：G 离线 = 房间暂不可用（池不可写、use 应答不可达、新成员不可见）；缓解——池持久化重启恢复 + 成员本地快照缓存可尝试点对点使用 + 登记/撤销动作排队重试 + 组内流量不依赖 G 在线；目录与 Gate 双权威以登记方 Gate 为准兜底（默认拒绝不变）。
10. **打印物理动作滥用（v1.5）**：PrintGw 打印属物理动作，对端刷任务可耗耗材/纸张/墨粉；缓解——Gate 打印机名单通配 + RPM 限速 + 16 MiB 负载上限 + 并发 2（6.15 三重收敛），未授权默认拒绝兜底。

---

## 附录A 术语表

| 术语 | 含义 |
| --- | --- |
| PeerFabric / 基座 | 本项目：端间通信协议转换共享基础能力平台 |
| fabric-node / fabric-convert / fabric-tun | 基座 crate：连接域 / 会话+转换域 / L3 数据面 |
| Gate 挂钩 | 基座暴露的准入回调接口；上层注入裁决逻辑，未注册默认拒绝 |
| StreamRequest | Gate 回调的请求上下文（对端/协议/op/资源参数） |
| Converter（转换器） | 一类资源共享的双向适配器（proto/describe/open/abort） |
| 转换器注册表 | 协议名 → Converter 实例的登记表；未登记协议网络层不可达 |
| StreamRef | 子流句柄，内置统一帧编解码 |
| EventSink | 会话事件上抛通道（开/关/字节数/违规），上层审计的数据源 |
| tunnel 镜像 | TcpForward 消费端在本机打开的"远程端口镜像"监听 |
| 未认证流量预算 | 首次 Gate 放行前的解码限额（64 KiB / 8 帧），超限断连 |
| 稳定虚拟 IP | 按 mesh_id + PeerId 哈希分配的 TUN 地址，与成员顺序无关 |
| allowed_peers | relay 角色的 PeerId 准入名单（与 rendezvous 名单同源） |
| 隐藏通告 | mDNS TXT 不携带房间标识的发现模式（仅 L2 发现） |
| StreamCast（实时流域） | 第九类转换器：有界延迟的实时流传输载体（datagram 优先 + 反馈通道 + fan-out）；采集/编解码属上层职责（6.12 / FD-11） |
| CastSession / 反馈通道 | 一次实时流会话（provider / viewer 角色）；viewer 每 500ms 上报 RTT / 丢包 / 抖动 / 缓冲水位的 16B 定长帧 |
| 档位（自适应阶梯） | 分辨率 / 帧率 / 码率的预设组合（1080p60@8Mbps → 360p30@0.8Mbps 五档）；档位表与滞回阈值属上层策略（PFR 11 章 FR-SCM-03），经 Gate 参数注入 Limits |
| fan-out | provider 一份编码流向 N 个 viewer 子流组播的基座机制（默认并发观众 3、会话时长上限 60min） |
| 短 id（v1.3） | PeerId 确定性摘要前 16 hex 字符（SHA-256(peer_id.to_bytes()) 前 8 字节）；人可读配置与防冒充前缀比对（4.6.1） |
| 连接口令（v1.3） | id+口令连接认证的凭据：服务端存盐+SHA-256 哈希（tokens.toml），发起端持明文（[[peer]] 或临时参数）；验证通过即自动登记授权（4.6） |
| grants 表（v1.3） | 授权来源登记（grants.toml：peer × token_id × 过期时间），支持临时口令过期/撤销的连带撤销与授权来源展示（4.6.5） |
| verified（v1.3） | 连接级内存状态：该对端已通过口令验证；断连即失效，重连需重新验证（4.6.2） |
| 虚拟房间分组 G（v1.4） | 承载分组角色的常驻节点（serve [group]）：成员表 + 组权限池目录 + 组协调协议；仅目录与协调，不中转流量、不做授权裁决（4.7） |
| 组权限池（v1.4） | 成员登记条目的汇聚（owner × proto × target × 双有效期 × revision）；登记即对全组开放；持久化 0600、重启恢复（4.7.3） |
| 组口令（v1.4） | 入组凭据（复用 4.6 口令机制），含角色位（管理员/成员）；首版单个共享口令 + 管理员轮换（4.7.2） |
| 组协调协议（v1.4） | /peercap/group/1.0.0：register/update/revoke/leave+remove/snapshot/use/usage 动作集；推拉结合 + 单调 revision（4.7.3） |
| 双有效期（v1.4） | AllowEntry 条目级 usage_ttl（每消费端按墙钟自首用起，到期硬限制、可续期）与 share_ttl（自开放起算，到期自动回收）；未设置 = 不过期（7.4.1） |
| 使用事件日志（v1.4） | 权限维度的会话记账（准入/关闭/时长/字节），本地持久化滚动保留（10k 条 / 10MB）+ 实时上报登记方（7.4.2） |
| 单调 revision（v1.4） | 组池与成员表的单调递增版本号；推拉结合的同步凭据，落后即补拉快照（4.7.3） |
| runtime.json（v1.3） | serve 进程运行态快照文件（~/.fabric/runtime.json），fabric peers / status --json 的 M2-IPC 前过渡数据源（4.6.6） |
| SshShare（v1.5） | SSH 授权语义：tcp 端口特例的纯授权语义——线上复用 /peercap/tcp/1.0.0、open 信封 target 保留字 ssh、出站目标 = 本机 sshd；无新转换器、无新协议名、无新错误段位（6.14） |
| PrintGw（v1.5） | 打印转换器：对端可枚举本机打印机（Gate 可见集）并提交打印任务；协议名 /peercap/print/1.0.0，动作集 list/submit/status，显式注册（serve [[print]]）（6.15） |
| PrintBackend（v1.5） | 打印后端抽象 trait（list/submit/status）；CupsBackend（macOS/Linux，lp/lpstat 命令行）为首个实现，Windows 打印队列编译门控待环境（6.15） |

## 附录B 基座协议名与统一帧格式（权威定义）

**统一帧 Frame**（见 5.2，两项目共同权威）：

```text
Frame { len: u32 LE (≤1 MiB), kind: u8 (0x01 DATA|0x02 CLOSE|0x03 ACK|0x04 PING|0x05 META),
        flags: u8 (0x01 EOM|0x02 URGENT), payload: bytes }
```

请求-响应类信令编解码：`u32 LE 长度前缀帧承载 + JSON 信封`，单帧上限 16 MiB，违规 3 次断连。

**基座拥有的协议名**（线上格式由本项目维护，前缀沿用 `peercap` 保持兼容）：

| 协议名 | 模式 | 转换器 | 里程碑 |
| --- | --- | --- | --- |
| /peercap/auth/1.0.0 | request-response（META + JSON 信封，v1.3 新增；v1.7 请求/响应信封增可选 `capabilities` 字段双向能力交换、v2.0.1 增可选 `grant_brief` 字段双向授权简报——PeerView.grants 消费面，4.6.2） | 连接认证（fabric-node auth 模块，4.6；非转换器） | M1.5 |
| /peercap/tcp/1.0.0 | 双向子流 | TcpForward | M2 |
| /peercap/udp/1.0.0 | 数据报子流 | UdpSession | M2 |
| /peercap/uds/1.0.0 | 双向子流 | UdsForward | M2 |
| /peercap/serial/1.0.0 | 双向子流 | SerialTap | M2 |
| /peercap/usb/1.0.0 | 双向子流 | UsbTap | M3 |
| /peercap/httpapi/1.0.0 | request-response | HttpGw | M3 |
| /peercap/mqtt/1.0.0 | 双向子流 | MqttGw | M3 |
| /peercap/cast/1.0.0 | datagram 优先 + 可靠流双承载 | StreamCast | M3 |
| /peercap/socks/1.0.0 | 双向子流（SocksProxy，v1.3 新增） | SocksProxy | v1.3 |
| /peercap/group/1.0.0 | request-response（META + JSON 信封，v1.4 新增，正式命名定稿） | 组协调（fabric-node group 模块，4.7；非转换器） | M5 |
| /peercap/print/1.0.0 | request-response（v1.5 新增） | PrintGw | M6 |
| /peercap/chat/1.0.0 | 双向子流（DATA payload 内 [len u32 LE][JSON] 信封，v1.6 新增） | 上层绑定包 ChatConverter（8.7.1；非基座内置，fabric_flutter 注册） | v1.6 |
| /peercap/rc/1.0.0 | 双向子流（DATA payload 内 [len u32 LE][JSON] 信封，v1.8 新增） | 上层绑定包 RcConverter（8.7.5；非基座内置，fabric_flutter 注册） | v1.8 |
| /peercap/clip/1.0.0 | 双向子流（DATA payload 内 [len u32 LE][JSON] 信封，v2.0 新增） | 上层绑定包 ClipConverter（8.7.6；非基座内置，fabric_flutter 注册） | v2.0 |

> 注：BlockStream（块流）是上层 `/peercap/fs/1.0.0`（上层维护）内部的传输载体机制，不单列协议名；TunIp 封载经成员间子流投递，承载协议名随 M3 定稿时登记（实验特性，登记前以内部帧标识）；ssh 授权语义经 `/peercap/tcp/1.0.0` 承载（PF 6.14），不单列协议名。`/peercap/chat/1.0.0` 为**上层绑定包注册协议**（v1.6，8.7.1 权威）：Converter 归 fabric_flutter、经 `Registry::new()` 显式注册（不进 fabric-convert builtin），附录B 仅登记线上契约（协议名 + 帧信封）；fs 上层承载细化与 cast 采集口径见 8.7.2 / 8.7.3（v1.6）。`/peercap/rc/1.0.0` 为**上层绑定包注册协议**（v1.8，8.7.5 权威）：同 chat 口径——Converter（RcConverter）归 fabric_flutter rc.rs、显式注册（不进 builtin），错误段位 RC-00x 定义在 rc.rs 内（非基座段位）。`/peercap/clip/1.0.0` 为**上层绑定包注册协议**（v2.0，8.7.6 权威）：同 chat/rc 口径——Converter（ClipConverter）归 fabric_flutter clip.rs、显式注册（不进 builtin），错误段位 CLIP-001~002 定义在 clip.rs 内（非基座段位）。

**基座错误段位**：NET-（001 不可达、002 握手失败、003 协议违规断连、004 relay 预留失败）+ AUTH-（v1.3：001 口令错/未登记、002 信封非法、003 尝试过频临时封禁）+ GROUP-（v1.4：001 组凭据/角色非法、002 池写校验失败（非 owner 写入）、003 信封/协议违规，4.7）+ 各转换器段位（TP-/UDP-/UDS-/SER-/USB-/HTTP-/MQTT-/FS-/CAST-/SK-/PRINT-，与上层共用线上错误码；SK- 随 6.13 v1.3 新增：001 并发上限、002 白名单外目标、003 上游连接失败；PRINT- 随 6.15 v1.5 新增：001 打印机不可见/不存在、002 任务提交失败（后端拒绝/假脱机失败）、003 信封/参数违规）。

## 附录C 与上层文档的映射与同步约束

| 本方案章节 | 上层《PeerCap 方案》 | 上层《详细设计》 | 里程碑 |
| --- | --- | --- | --- |
| 1.5 边界红线 | 1.4 项目分解 | 1.5 基座边界 | — |
| 3.4 机制/语义边界表 | 3.1 分层职责 | 1.5 边界表 | — |
| 4 连接域 | 4 发现与建连 | 4 网络层 | M1 |
| 5 会话域 | 8.2 报文信封（上层叠加） | 4.5 / 6.4 | M1 |
| 6 转换域 | 6.2 通用通道 / 8.3~8.6 | 6.1~6.4 / 7.2~7.9 / 9.6 | M2→M3 |
| 7.1 Gate | 6.5 开放判定链（上层实现） | 5.5 策略引擎 | M1→M2 |
| 8 接口契约 | 9.1 crate 表 | 附录F | M1 |
| 10 路线 | 13 实施路线（交付归属列） | 16.1 主分配表 | M1~M4 |

同步约束（8.6）：帧格式、协议名、默认参数两仓库双向同步，CI 校验一致；上层《详细设计》第 4/6/7/9 章中基座机制部分自 M1 起迁移至本仓库 docs/ 维护，上层文档保留消费视角与叠加语义。
