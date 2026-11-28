# 端间通信协议转换共享基座（PeerFabric）绑定层技术选型核查报告

> 版本 v1.0 ｜ 日期：2026-11-27 ｜ 文档类型：技术选型核查报告（独立专项，台账 ID：PFBT）｜ 交付形式：Markdown
> 触发指令（2026-11-27）：「fabric_flutter有没有其他替代方案，我要的是基础包，不是还依赖某个架构或是语言」——核查在册官方 Flutter 绑定包 fabric_flutter（FR-BIND-01：flutter_rust_bridge 注解层 + Dart 包）的替代途径，要求为**不绑定特定框架 / 实现语言的基础包**。
> 核查对象与边界：仅处置**绑定层实现载体**的选型。不改变 PFCL v1.0「维持 Rust 基座」结论（D-PFCL-01）——核心语言选型（PFCL）与绑定层载体选型（本报告）相互正交、可独立决策；本报告不重复 PFCL 已入册的连接域对比与外部核查项（cpp-libp2p / MsQuic 等）。
> 「基础包」判定口径（三判据）：① **语言中立**——绑定生成的源头不是某一种实现语言的源码注解，对任意可实现 C ABI 的核心语言等价可用；② **零框架锁定**——Dart 侧为 SDK 内置或官方一线包，不引入第三方绑定框架 / 运行时；③ **形态等同**——消费面与 FR-BIND-02 五端动态库产物一致（进程内 FFI，同一份 .so / .dylib / .dll / .xcframework）。
> 外部事实核查（访问日期 2026-11-27）：① flutter_rust_bridge 最新 stable 2.13.0（预发布 2.14.0-beta.2），活跃维护（pub.dev/packages/flutter_rust_bridge）；② ffigen 最新 23.0.0，官方 dart-lang 维护线（pub.dev/packages/ffigen）；③ Pigeon 最新 29.2.0（2026-11-11 发布），宿主侧代码生成支持 C++ 等语言（pub.dev/packages/pigeon）；④ **Native Assets（build hooks + code assets）已随 Flutter 3.38 / Dart 3.10 进入 stable**（flutter/flutter#129757）；⑤ dart:ffi 原生五端全支持、Web 不支持（dart-lang/sdk#61371；docs.flutter.dev/interop/bind-native-code）；⑥ NativeCallable.listener 为 dart:ffi 官方异步回调 API，可从任意线程触发、参数按值拷贝投递至宿主 isolate（dart:ffi API 文档）；⑦ cbindgen（mozilla/cbindgen，0.29.x）从 Rust 公开 C API 生成 C/C++11 头文件；⑧ UniFFI 官方目标语言为 Kotlin / Swift / Python（Ruby 为 legacy），Dart 仅有第三方绑定（mozilla.github.io/uniffi-rs）。

## 目录

1. 结论速览
2. 指令登记与核查口径
3. fabric_flutter 现状定性：锁定点在哪里
4. 替代方案全景核查（七条途径逐项判定）
5. 若切换中立基座：自建面与在册影响
6. 结论、建议与开放决策
7. 追踪矩阵
- 修订记录

---

## 1. 结论速览

| 问题 | 答案 |
| -- | -- |
| fabric_flutter 有没有其他替代方案 | **有**。官方生态一线替代为 **dart:ffi（SDK 内置）+ package:ffi + ffigen 组合**；另有 Native Assets（构建集成层，已进 stable，外部核查④）、Pigeon（平台通道向）、进程外守护进程 + IPC（架构级备选）三条正经途径；平台专属通道（jnigen / dart:js_interop）、UniFFI、社区绑定包均不满足判定口径 |
| 哪条满足「基础包，不依赖某个架构或语言」 | **唯一满足三判据的是 dart:ffi + package:ffi + ffigen**：绑定生成的源头是 **C ABI 头文件**（可由任意语言产出）而非某语言的源码注解；SDK 内置 + 官方一线包，零第三方框架；消费面即 FR-BIND-02 在册的五端动态库，产物形态与现行完全等同 |
| 换用它要付出什么 | flutter_rust_bridge（FRB）的自动化面全部转为自建：类型映射、异步 Gate 回调（NativeCallable.listener）、事件广播 Stream、平台脚手架；FR-BIND-01 / 03 / 04 的**实现载体表述**需随决策修订（机制语义——两层超时 / 事件变体 / Pending 透传——零变更）；FRB 跟版风险（PFA 8.4 风险 9）转为自维护成本 |
| 建议 | 与 PFCL 结论衔接：核心语言维持 Rust（D-PFCL-01）；绑定层走「**边界先行、载体后换**」默认路径——M1 同窗冻结一份 **C ABI facade 头草案**（这份头文件就是用户要的「基础包」的真实落点），FRB 降级为可替换的人体工学层继续服役；是否全面切换挂 D-PFBT-01 决策，触发条件与 PFCL 7.3 同窗联动 |

---

## 2. 指令登记与核查口径

### 2.1 指令登记（原文与解读）

| 日期 | 指令原文 | 解读与核查分解 |
| -- | -- | -- |
| 2026-11-27 | "fabric_flutter有没有其他替代方案，我要的是基础包，不是还依赖某个架构或是语言" | "fabric_flutter" 指在册官方 Flutter 绑定包（FR-BIND-01，flutter_rust_bridge 注解层 + Dart 包，PFA 第 6 章）；"还依赖某个架构或语言" 按「绑定生成管线以特定框架 / 实现语言为源头」解读——即用户诉求为**绑定层对核心实现语言保持可替换性**。分解：Q1 替代途径全景（第 4 章）；Q2 哪条是真正的基础包（第 1、4.8 节）；Q3 切换代价与在册影响（第 5 章）；Q4 结论与决策（第 6 章） |

### 2.2 判定口径

- 三判据见头部（语言中立 / 零框架锁定 / 形态等同）；判据 ③ 使「每端各写一份宿主实现」与「另起进程」两类途径天然出局；
- 在册约束对齐：FD-7（绑定层薄包装——绑定层仅包装 fabric facade 公开 API）、FD-9（三层交付面——crate 族 / 绑定包 / CLI 单一真源）、FR-BIND-02（五端动态库产物形态）、FR-BIND-06（反向依赖禁止 + 依赖审计 CI）；
- 外部事实仅引用头部已核查来源（①~⑧），未核实项以「需逐库核实」口径表述。

### 2.3 与 PFCL v1.0 的正交关系

PFCL 处置「核心用什么语言写」；本报告处置「绑定层用什么机制把核心暴露给 Dart」。两轴组合出四个象限：现行在册为（Rust 核心 × FRB 载体）；PFCL 结论钉住第一轴（核心维持 Rust，D-PFCL-01）；本报告钉住第二轴。两份报告共享一个合流点：**C ABI facade**——它既是中立绑定基础包的源头（第 4.1 节），也是 C++ 系复用方接入的交付面（PFCL D-PFCL-02），也是未来核心语言可替换性的契约锚。

---

## 3. fabric_flutter 现状定性：锁定点在哪里

### 3.1 在册事实

- FR-BIND-01（PFR 第 10 章）：官方 Flutter 绑定包 fabric_flutter = **flutter_rust_bridge 注解层（Rust）+ Dart 包**（类型映射 / 事件 Stream / GateProxy / 平台脚手架），随基座发布、独立 semver；
- PFA 第 6.1 节：绑定包三部分——① bridge crate（FRB 2.x 注解层，仅包装 fabric facade 公开 API，产物为五端动态库）；② Dart 包（类型映射 / 异步 Gate 回调经 isolate port / 事件广播 Stream / 平台脚手架）；③ GateProxy（Rust 侧 Gate trait 代理）；
- FD-7（PFA 2.3）：绑定层薄包装——仅包装 fabric facade 公开 API、禁止触及基座 crate 内部；
- PFA 8.4 风险 9：绑定层风险在册——flutter_rust_bridge 跟版、五端构建链维护成本、异步裁决桥接时序复杂度（落 PFR-S4-03）。

### 3.2 结构性锁定：FRB 的输入语言是 Rust

flutter_rust_bridge 的定位是「Flutter/Dart ↔ Rust 绑定生成器」（外部核查①），其生成管线的**输入是 Rust 源码注解**。由此得出两个结构性结论：

1. **FRB 无法充当「任意语言核心」的绑定基础包**——若核心换 C++ / Go，整条 FRB 链不可用（PFCL 第 5 章已将此计为 C++ / Go 路线的绑定层重建成本行）；
2. **锁定点不在 Dart 侧，而在生成管线的输入语言**——Dart 侧拿到的只是生成产物，Dart 侧并不「依赖 Rust」；因此解法的方向不是在 Dart 侧找 FRB 替代品，而是**把绑定源头从「语言源码注解」换成「语言无关的 C ABI 头文件」**。官方生态未见 C++↔Dart 等价生成器（以本报告核查范围为准），ffigen 消费 C 头文件是最近官方路径。

### 3.3 澄清：锁定的是「生成载体」而非「消费 API 面」

上层与任意 Flutter 复用方消费的是 fabric_flutter 的 Dart API（FabricNode 初始化 / 注册 Gate / 订阅事件 Stream——FR-BIND-05 复用三步）。该 API 面可在任何中立基座上**等价重建**：包名、复用三步、上层衔接（PC4 3.3 / 9.3）全部可保持不变。即：切换绑定载体是基座侧内部替换，**上层零感知**——这是第 5.2 节「切换的评审代价可控」结论的根据。

### 3.4 现状风险状态：风险在册、未到触发线

FRB 活跃维护（stable 2.13.0 / 预发布 2.14.0-beta.2，外部核查①），PFA 8.4 风险 9 登记的「跟版 / 构建链 / 桥接时序」三项均为**在册风险而非已兑现事件**；M1 绑定包骨架尚未开工。结论：当前不存在强制切换的工程触发事件，中立化应以「先冻结边界、载体择机切换」的演进方式处置（第 6.2 节）。

---

## 4. 替代方案全景核查（七条途径逐项判定）

### 4.0 候选清单

| 途径 | 定性 | 维护线 | 三判据 | 判定 |
| -- | -- | -- | -- | -- |
| A. dart:ffi + package:ffi + ffigen | 进程内 FFI 基础包（绑定源头 = C ABI 头文件） | SDK 内置 + 官方 dart-lang | ①✓②✓③✓ | **★ 唯一满足「基础包」定义** |
| B. Native Assets（build hooks + code assets） | 构建集成层（非绑定协议，与 A 或 FRB 正交组合） | 官方 Flutter / Dart | —（不绑定协议） | 构建胶水减负项，随 A（或现行 FRB）采用 |
| C. Pigeon | 平台通道类型安全代码生成 | 官方 Flutter | ①✗②✓③✗ | 不满足——宿主实现按端分裂 |
| D. jnigen / dart:js_interop | 平台专属通道（Android / Web） | 官方 Dart | ①✗②✓③✗ | 非目标（PFCL 4.3 同口径） |
| E. UniFFI | Rust 多语言绑定生成器 | Mozilla | ①✗（源头仍是 Rust）+ Dart 无官方目标 | 双重不满足（外部核查⑧） |
| F. 社区绑定包（dart_native 等第三方 C++ / ObjC 绑定） | 非官方维护线 | 社区 | ②✗ | 不作基座依赖候选（FR-BIND-06 依赖治理口径） |
| G. 进程外守护进程 + IPC（UDS / TCP JSON-RPC） | 架构级备选：协议即边界，绑定问题消失 | 自管 | ①✓②✓③✗ | 备选保留，不作客户端绑定基座 |

### 4.1 A：dart:ffi + package:ffi + ffigen —— 唯一满足三判据的基础包

**dart:ffi**（SDK 内置，无需 pub 依赖即可使用）：

- 绑定目标为 **C ABI 动态库**，与核心实现语言无关——C / C++（extern "C" 导出）、Rust（经 cbindgen 生成头，外部核查⑦）、Go（cgo c-shared，iOS 受限，PFCL 4.1 表同口径）、Zig 皆可产出被 dart:ffi 消费的库；
- 原生五端全支持，Web 不支持（外部核查⑤）——基座交付面无 Web（FR-BIND-02 五端口径），非障碍；
- 异步回调官方 API：**NativeCallable.listener**——可从任意线程触发，参数按值拷贝投递至宿主 isolate（外部核查⑥），是 Gate 异步裁决回投（FR-BIND-03）与事件广播（FR-BIND-04）在 FFI 上的机制基础；
- 内存管理：package:ffi（官方一线工具包：Arena / malloc / Utf8 等）+ 显式所有权约定。

**ffigen**（官方生成器，最新 23.0.0，外部核查②）：

- 输入为 **C 头文件** → 输出 Dart 绑定。头文件的来源即中立性的关键：Rust 核心经 cbindgen 自动生成、C++ 核心手写、任意语言皆可——**同一份头文件是「Dart 绑定源」也是「任意语言复用方接入源」**。

**形态**：进程内 FFI，消费面即 FR-BIND-02 在册的五端动态库产物（.so / .dylib / .dll / .xcframework），与现行完全等同（判据 ③ ✓）。

**局限**：FRB 的人体工学面（任意类型映射、错误转 Dart 异常、脚手架、代码生成全链）全部转为自建——详见第 5.1 节，这是 A 途径的全部代价。

### 4.2 B：Native Assets —— 构建集成层（与 A / FRB 正交组合）

- 定性：**构建钩子机制而非绑定协议**——在 `hook/build.dart` 里编译 / 挂载原生代码资产（外部核查④：build hooks + code assets 已随 Flutter 3.38 / Dart 3.10 进 stable）；
- 对绑定载体是**正交增量**：既可给 A 途径自动跑 cargo / cmake 构建并挂载产物，也可给现行 FRB 途径替换逐端手工胶水（FRB 官方文档亦已提供 Native Assets 模式）；
- 对在册链路：可承接 PFA 6.1 的「平台脚手架」段（Android gradle 打包 / 桌面动态库加载 / iOS xcframework 链接）以降低 PFA 8.4 风险 9 的「五端构建链维护成本」；不替代 FR-PLAT-03 五端交叉编译 CI，属其胶水减负项；
- 判定：随绑定载体决策一并处置（挂 D-PFBT-02 复核项），本身不构成「替代 FRB」的选项。

### 4.3 C：Pigeon —— 平台通道向，与「单一核心动态库」形态冲突

- 事实：官方活跃（29.2.0，2026-11-11 发布，外部核查③）；为 Flutter ↔ 宿主平台的**类型安全平台通道**代码生成器，宿主侧支持 Kotlin / Swift / Java / ObjC / C++ 等；
- 不满足的根因：宿主实现须**按端各写一份**（Windows C++ / macOS·iOS Swift / Android Kotlin）——等于把基座绑定层从「1 份 facade × 五端复用」变成「5 份宿主实现」，与 FD-9 三层交付面的单一真源、FR-BIND-02 单一核心动态库形态直接冲突；
- 适用面：调用系统能力的插件场景（与基座形态无关）；PFR / PFA 未登记该形态。

### 4.4 D：平台专属通道（jnigen / dart:js_interop）—— 非目标

jnigen 仅 Android（Java/Kotlin 宿主）、dart:js_interop 仅 Web——单平台通道天然不满足五端单库形态（判据 ③ ✗）；与 PFCL 4.3「KMP / Swift 连接域生态缺失」一笔带过同口径，非目标。

### 4.5 E：UniFFI —— 双重不满足

- 源头仍是 Rust 接口定义（UDL / proc-macro），语言中立判据 ① ✗；
- 官方目标语言为 Kotlin / Swift / Python（Ruby legacy），**Dart 仅有第三方绑定**（外部核查⑧）——判据 ② ✗；
- 相对 FRB 无增量优势（同为 Rust 源头，FRB 的 Dart 侧成熟度反超），不构成候选。

### 4.6 F：社区绑定包（dart_native 等第三方）—— 不入基座

第三方 C++ / ObjC 绑定包非官方维护线，基座作为独立复用项目对依赖治理有在册纪律（FR-BIND-06：绑定包依赖审计进 CI；PFCL 4.1 表「依赖治理」行同口径）——不作为基座依赖候选；判定不依赖其具体维护状态（避免以快照状态作长期结论）。

### 4.7 G：进程外守护进程 + IPC —— 语言彻底解耦的架构级备选

- 形态：核心作为独立进程运行，Dart 侧经 UDS / TCP JSON-RPC（或等价 IPC）接入——语言与框架彻底解耦，「绑定」问题整个消失，任何语言皆可；
- 在册先例：上层无头服务端已有同构形态——上层 peercapd 宿主经 UDS / Named Pipe JSON-RPC 控制面接受 Flutter UI 接入（FR-SRV-07，PFR 第 9 章；PC4 8.4 / PC2 11.1 口径）——但该形态服务于 **Linux 服务端**；客户端绑定在册形态为进程内动态库（PC4 2.2 / FR-BIND-02）；
- 不作客户端绑定基座的理由（判据 ③ ✗）：① 移动端代价——iOS 进程守护与后台生命周期限制、启动时序与状态恢复复杂度、包体与常驻内存水位（基座 NFR 常驻 ≤40 MiB 口径需重证）；② **Gate 桥接 2s 超时（FR-BIND-03 / PFA 6.2 两层超时纪律）跨进程后抖动放大**——IPC 往返 + 调度延迟叠加，默认拒绝语义被误触发的概率上升；
- 处置：保留为服务端形态既有选项（FR-SRV-07 已在册），不登记为客户端绑定路径。

### 4.8 判据符合性总表

| 途径 | ① 语言中立 | ② 零框架锁定 | ③ 形态等同 | 结论 |
| -- | -- | -- | -- | -- |
| A dart:ffi + package:ffi + ffigen | ✓（源头 = C ABI 头） | ✓（SDK 内置 + 官方一线包） | ✓（进程内，同 FR-BIND-02 产物） | **★ 唯一满足** |
| B Native Assets | 与载体正交 | ✓（官方） | ✓（仅构建面） | 组合采用项 |
| C Pigeon | ✗（宿主按端分裂） | ✓ | ✗（平台通道） | 不满足 |
| D jnigen / js_interop | ✗（平台专属） | ✓ | ✗ | 非目标 |
| E UniFFI | ✗（源 = Rust） | ✗（Dart 无官方目标） | — | 双重不满足 |
| F 社区包 | 视实现 | ✗（第三方维护线） | ✓ | 不入基座 |
| G 进程外化 | ✓（协议即边界） | ✓ | ✗（进程形态） | 备选保留（服务端） |

---

## 5. 若切换中立基座：自建面与在册影响

### 5.1 自建面清单（对照 FRB 现供给逐项）

| FRB 现供给（在册描述） | 中立基座（A 途径）下的等价实现 | 对应在册锚点 |
| -- | -- | -- |
| 注解层自动生成类型映射（StreamRequest / GateDecision / EventStream 变体 / BaseSessionCtx → Dart sealed class） | **C ABI facade 结构约定**：不透明句柄（u64 handle）+ 状态 / 决策枚举 + 字节缓冲（指针 + 长度，零拷贝）；ffigen 从 fabric_abi.h 生成 Dart 签名；sealed class 由绑定包薄封装层手工维护（一次成本——FD-7 本就要求绑定层极薄） | FR-BIND-01 / PFA 6.1 |
| 异步 Gate 裁决桥接（isolate port + 超时守护） | GateProxy 的 Rust 侧语义**零变更**（2s 桥接超时守护仍在基座侧，两层超时纪律不动）；转投通道改 NativeCallable.listener 回调 → Dart 裁决 → 经 facade 回注 Allow / Deny / Pending | FR-BIND-03 / PFA 6.2 |
| 事件流统一映射 Dart 广播 Stream | 事件端口回调（listener，任意线程）→ StreamController.broadcast 映射；EventStream / EventSink 全变体枚举不变 | FR-BIND-04 |
| 平台脚手架（Android gradle / 桌面 dlopen / iOS xcframework 链接） | 手工胶水保留，或由 Native Assets hooks 接管（4.2 / D-PFBT-02） | FR-BIND-02 / FR-PLAT-03 |
| 生成管线与一致性保障 | cbindgen（Rust → 头）与 ffigen（头 → Dart）双向生成链进 CI；头文件 ↔ facade 实现 ↔ Dart 生成物**三向一致性校验**（类比 PF 附录B 帧常量双仓 CI 校验惯例） | FR-BIND-06 / PFA 8.4 |
| Rust 上层直连（crate 族 git 依赖） | **零影响**——与绑定层无关 | FR-BIND-07 |

内存安全约定（A 途径新增性纪律）：句柄表（core 侧注册表）+ 显式 free 函数 + 谁分配谁释放原则；facade 边界禁止生命周期歧义（不传递栈指针、不隐式持有 Dart 侧内存）。

### 5.2 在册影响分级（按 D-PFBT-01 三种落点）

| 决策落点 | 在册影响 | 评审线影响 |
| -- | -- | -- |
| 维持 FRB（默认路径第 1 步：仅冻结 facade 头草案） | PFA 8.1 交付物矩阵补 fabric_abi.h 行（注记级）；其余零改动 | 不触发升版 |
| 全面切换 dart:ffi + ffigen | FR-BIND-01 实现载体表述修订（**包名与复用三步不变**，上层零感知）；PFA 6.1 / 6.2 组成与时序升版（isolate port → NativeCallable.listener 语义等价表述）；PF 8.1 行注记；PC4 3.3 同步；FD-7 更贴合（绑定层更薄） | 机制语义（两层超时 / 事件变体 / Pending 透传 / 复用三步）零变更 → **不触发 PFRV / PFCR / PFSR 升版**（同 PFCC 口径）；PFR / PFA 随动次版本 |
| G 进程外化 | 形态级变更：PFR FR-BIND-02 消费面重立、PC4 客户端部署形态重立、移动端生命周期风险重评 | 架构级变更，需专项复审；不登记为默认路径 |

### 5.3 与 PFCL 的合并效应（中立 facade 一鱼两吃）

facade 头草案一旦冻结（A-PFBT-1）：

1. **PFCL D-PFCL-02（C++ 系复用方接入路径）自动获得落点**——同一份 fabric_abi.h 即 C++ 复用方的接入头文件，无需等基座换语言；
2. **PFCL 7.3 重评触发条件成立时，语言迁移的绑定层成本清零**——PFCL 第 5 章曾将「flutter_rust_bridge 不可用 → Dart FFI 手写 C ABI 层重建（FR-BIND-01/03/04 全部重建）」列为 C++ 路线净新增工作量；facade 先行后，该项从「全部重建」收缩为「facade 实现随核心语言重写、头契约与 Dart 生成链保留」；
3. **核心语言可替换性成为在册事实而非口头承诺**——头文件进 CI 三向校验后，任何核心语言替换以「通过同一头契约」为验收门槛。

---

## 6. 结论、建议与开放决策

### 6.1 三问三答（对齐指令原文）

1. **「有没有其他替代方案？」**——有。正经替代共七条途径（第 4 章逐项判定）：官方生态一线替代为 dart:ffi + package:ffi + ffigen；Native Assets 为构建集成组合项；Pigeon、平台专属通道、UniFFI、社区包、进程外化各有结构性不满足点。
2. **「我要的是基础包，不依赖某个架构或语言」**——**dart:ffi + package:ffi + ffigen 就是这个基础包**：绑定源头是 C ABI 头文件（语言无关）、SDK 内置零第三方框架、消费面与现行五端动态库完全等同。三判据下无第二候选。
3. **「相较现在方案（fabric_flutter / FRB）怎么样」**——中立基础包以「FRB 自动化面全部自建」为代价换取「语言可替换 + 生成源头中立 + FRB 跟版风险出清」；机制语义与上层消费面均可零变更保住（5.1 / 5.2）；当前 FRB 活跃无风险兑现，故不建议立即硬切，建议边界先行（6.2）。

### 6.2 默认路径建议：「边界先行、载体后换」

- **M1 同窗冻结 fabric_abi.h v0（C ABI facade 头草案）**：会话生命周期 / 子流 / Gate 回调 / 事件四组签名 + 内存所有权约定——零实现成本（仅头文件与冒烟）；
- **FRB 继续作主绑定载体服役**（活跃 2.13.0，风险未兑现），fabric_flutter 包名与复用三步不变；
- 该头文件同时是：① dart:ffi + ffigen 的绑定源（**用户要的基础包的真实落点**）；② C++ 系复用方接入源（PFCL D-PFCL-02）；③ 核心语言可替换性的契约锚；
- 何时硬切由 D-PFBT-01 触发条件裁决（6.3），触发前硬切无收益。

### 6.3 开放决策登记

| 编号 | 决策项 | 状态与触发条件 |
| -- | -- | -- |
| D-PFBT-01 | 绑定层基座是否由 FRB 全面切换至 dart:ffi + package:ffi + ffigen 中立基座 | **默认维持 FRB + facade 头冻结（本报告建议）**；硬切触发条件（任一成立）：① M1~M3 期间 FRB 跟版实际受阻（大版本破坏、缺陷无修复窗口——PFA 8.4 风险 9 兑现）；② PFCL 7.3 重评触发条件成立、语言迁移立项；③ 非 Dart 非 Rust 复用方成为一等消费面（D-PFCL-02 升温）。三条件均与 PFCL 同窗联动 |
| D-PFBT-02 | 是否将 Native Assets hooks 纳入 FR-PLAT-03 五端构建链（替换逐端胶水） | M2 验收前复核登记；与绑定载体选择正交，不阻塞 M1（外部核查④：已进 stable，具备复核条件） |

### 6.4 行动项

| 编号 | 内容 | 时点 |
| -- | -- | -- |
| A-PFBT-1 | fabric_abi.h v0（C ABI facade 头草案：四组签名 + 所有权约定）+ dart:ffi 加载冒烟（Linux .so / Android .so 双端先证，对齐 FR-BIND-02 M1 口径）+ ffigen 生成冒烟；落 PFA 8.1 交付物矩阵（与 A-PF-5 合流） | M1 同窗 |
| A-PFBT-2 | Native Assets 稳定面复核结论登记（五端 hooks 覆盖 / 与 cargo 链组合验证），作为 D-PFBT-02 输入 | M2 验收前 |

---

## 7. 追踪矩阵

| 核查结论 | 在册锚点 | 外部核查 |
| -- | -- | -- |
| FRB 输入语言 = Rust，结构性不可中立化 | FR-BIND-01（注解层 = Rust）；PFA 6.1 | ①（pub.dev 定位：Flutter/Dart ↔ Rust 绑定生成器） |
| 唯一满足三判据的基础包 = dart:ffi + package:ffi + ffigen | FR-BIND-02（五端动态库产物）；PFA 6.1（平台脚手架）；FD-7（薄包装） | ⑤（dart:ffi 平台覆盖）、⑥（NativeCallable.listener）、②（ffigen 23.0.0）、⑦（cbindgen） |
| Native Assets 已进 stable，构建集成候选（与载体正交） | FR-PLAT-03（五端 CI）；PFA 8.4 风险 9（构建链维护成本） | ④（flutter/flutter#129757） |
| Pigeon 形态冲突（宿主按端分裂） | FD-9（三层交付面）；FR-BIND-02 | ③（pigeon 29.2.0 宿主 C++ 支持） |
| UniFFI 双重不满足（源 = Rust；Dart 无官方目标） | PFCL 4.1 绑定行同口径 | ⑧（mozilla.github.io/uniffi-rs） |
| 进程外化在册先例与边界（服务端形态，非客户端） | FR-SRV-07（PFR 第 9 章）；PC4 2.2（客户端进程内）；PC2 11.1 / PC4 8.4 | — |
| Gate 桥接两层超时语义在 facade 路线零变更 | FR-BIND-03；PFA 6.2；PFCR L-i（桥接层防线） | — |
| 切换载体上层零感知（包名 / 复用三步 / API 面不变） | FR-BIND-05；PC4 3.3 / 9.3 | — |
| facade 与 PFCL 合并效应（C++ 接入落点 / 迁移成本清零） | PFCL D-PFCL-01 / D-PFCL-02；PFCL 7.2 / 7.3 | — |
| 绑定层风险在册未兑现（FRB 活跃） | PFA 8.4 风险 9；PFR-S4-03 | ①（2.13.0 / 2.14.0-beta.2） |

---

## 修订记录

| 版本 | 日期 | 变更说明 |
| -- | -- | -- |
| v1.0 | 2026-11-27 | 初始发布（依指令"fabric_flutter有没有其他替代方案，我要的是基础包，不是还依赖某个架构或是语言"）：确立「基础包」三判据（语言中立 / 零框架锁定 / 形态等同）；fabric_flutter 锁定点定性（FRB 生成管线输入语言 = Rust，锁定载体而非消费 API 面）；七条替代途径全景判定——dart:ffi + package:ffi + ffigen 为唯一满足判据的基础包（外部核查 8 项入册：FRB 2.13.0 / ffigen 23.0.0 / pigeon 29.2.0 / Native Assets 进 stable（Flutter 3.38 + Dart 3.10）/ dart:ffi 平台覆盖与 Web 边界 / NativeCallable.listener / cbindgen / UniFFI 无官方 Dart 目标）；Native Assets 判定为与载体正交的构建集成项；进程外化保留为服务端形态既有选项（FR-SRV-07）；切换自建面清单对照 FR-BIND-01/03/04/06/07 逐条 + 在册影响三级分级；建议「边界先行、载体后换」默认路径（M1 冻结 fabric_abi.h v0，与 PFCL D-PFCL-02 合流）；开放决策 D-PFBT-01/02 与行动项 A-PFBT-1/2 登记；不触发 PFRV/PFCR/PFSR 升版 |
