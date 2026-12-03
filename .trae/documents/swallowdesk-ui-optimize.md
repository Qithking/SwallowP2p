# Swallowdesk 界面优化 + 别名广播 + 固定口令（计划）

## Summary

三部分改动：
1. **基座（SwallowP2p）**：设备别名经 libp2p identify agent_version 广播（用户裁决：基座广播模式）；固定口令能力（用户裁决：本批次实现——基座 `TokenStore::create` 已支持 `fixed=true`，缺口仅在签发面）。
2. **绑定层（Swallowdesk/native/fabric_flutter）**：PeerDto.alias + init 别名参数 + token_fixed_set API + frb codegen。
3. **GUI（Swallowdesk/lib）**：8 项界面优化（自定义标题栏/rail 简化/首页设备代码区改造/输入框样式/传输页/设备页/分组页间距/统计页间距）。

## 现状分析（探索结论，文件:行号）

| 点位 | 现状 | 位置 |
|---|---|---|
| identify 构建 | 仅协议名+公钥，无 agent_version 注入 | SwallowP2p/crates/fabric-node/src/behaviour.rs:100-105 |
| identify 事件 | Received 只消费 listen_addrs/protocols，agent_version 未读 | SwallowP2p/crates/fabric-node/src/runtime.rs:656-668 |
| per-peer 存储 | PeerConn{state,direction,via_relay}（无别名）；peer_caps 用节点级 HashMap 模式（auth.rs:516，抗断连） | node.rs:89-93/185 |
| PeerView | short_id/peer_id/direction/via_relay/sessions/grant/usage/capabilities，无 alias | node.rs:122-137，构建于 peers_snapshot() node.rs:598-641 |
| 固定口令 | TokenStore::create(name,fixed,ttl,id) 已支持 fixed（auth.rs:141-163）；TokenRecord.fixed 字段（auth.rs:79-92）；verify 过期即拒（auth.rs:184-190） | 缺口 = node.rs:438-448 token_create 硬编码 false + 绑定层无 API + GUI home_page.dart:117 onTap:null |
| 临时口令轮换 | api.rs:420-432 temp_token_rotate 撤销 `!fixed` 旧口令——**固定口令天然不受轮换影响** | 已兼容 |
| 绑定 DTO | PeerDto api.rs:65-76 + From 转换 api.rs:109-121；init_with_ports 构造 NodeConfig api.rs:310-334；codegen 产物平铺 packages/fabric_flutter/lib/（api.dart PeerDto:529） | 改 Rust 后需重跑 codegen |
| GUI 数据 | PeerSnapshot repository.dart:24-42（无 alias）；TokenView fixed 字段已存在 repository.dart:45-62 | — |
| GUI 首页 | _paneMe home_page.dart:75-137：设备代码 84-91、固定口令行 107-119（Badge"待基座能力"+置灰按钮）、连接面板 _paneConnect 140-172（pwdCtl obscure） | — |
| 间距不统一 | 分组页 PageTabs 后 SizedBox(height:4) 直接卡片（groups_page.dart:35），设备/统计页 = 4+16（SectionHeader/KPI 前）；统计页 KPI 行后 height:4 太小（stats_page.dart:56） | — |

## 改动方案

### Part 1 基座 SwallowP2p

**1.1 别名广播（4 文件）**
- `crates/fabric-node/src/config.rs`：NodeConfig 加 `pub alias: Option<String>`（默认 None；中文注释：设备别名，经 identify agent_version 广播，重启生效）
- `behaviour.rs:100-105`：identify Config 加 `.with_agent_version(cfg.alias.clone().unwrap_or_default())`（None→空串，对端空串=无别名）
- `runtime.rs:656-668`：Identify(Received) 分支读 `info.agent_version`，trim 非空则 `node.note_peer_alias(peer_id, alias)`（新增 node.rs 方法，写 `peers_alias: Mutex<HashMap<String,String>>`——节点级保留，模式对齐 peer_caps，抗断连）
- `node.rs`：FabricNode 加字段 `peers_alias` + `note_peer_alias`/`peer_alias_of`（≤32 字符截断）；PeerView 加 `pub alias: Option<String>`；peers_snapshot() 填充

**1.2 固定口令（2 文件）**
- `auth.rs`：TokenStore 新增 `upsert_fixed(name, plaintext) -> Result<TokenRecord>`——撤销既有 fixed=true 记录（固定口令单条原则）+ hash_token 存新记录（fixed=true, expires_at=0）
- `node.rs`：新增 `pub fn token_fixed_set(&self, name: &str, plaintext: &str) -> Result<TokenView>`（调 upsert_fixed；node.rs:438 现有 token_create 不动）

**1.3 基座测试**
- 集成用例（tests/ 现有 ac 系列追加）：①双节点互连 → 对端 peers_snapshot 含 alias；②upsert_fixed 后 verify(明文) 通过 + 旧 fixed 失效 + temp 轮换不影响 fixed；③未设别名节点对端 alias=None

### Part 2 绑定层 Swallowdesk/native/fabric_flutter

- `src/api.rs:310-334`：init_with_ports 加可选参数 `alias: Option<String>` → 填入 NodeConfig.alias
- `api.rs:65-76/109-121`：PeerDto 加 `alias: Option<String>` + From 填充
- `api.rs` 新增 `pub fn token_fixed_set(name: String, plaintext: String) -> Result<TokenDto>`
- 重跑 `flutter_rust_bridge_codegen generate`（Swallowdesk 根，产物 packages/fabric_flutter/lib/）
- 回归：`cargo test -p fabric_flutter`（9 集成测试，ac2 在册环境性失败可忽略）

### Part 3 GUI Swallowdesk/lib

**3.1 自定义标题栏（需求 1）**
- pubspec.yaml 加 `window_manager: ^0.4.0`
- main.dart 启动：`windowManager.ensureInitialized()` + `setTitleBarStyle(TitleBarStyle.hidden)` + `setWindowButtonVisibility(false)`（隐藏 macOS 红绿灯）
- main.dart AppShell：右区改 `Column[TitleBar(高44, DragToMoveArea 拖动区 + 右端 最小化/最大化/关闭 三图标按钮), Expanded(页面)]`——标题栏仅在右侧内容区顶部，rail 贯通左侧

**3.2 rail 简化（需求 2）**：我的工作站卡只留 logo 占位（现有渐变圆改应用 logo 占位图形）+ Me.name，去掉状态行

**3.3 首页设备代码区（需求 3）**
- 设备代码行加复制图标按钮（Clipboard.setData + toast"已复制"）
- 设备代码后显示本机别名（`（别名）`文本）；别名编辑入口 → 对话框（校验 1~32 字符去空白）→ shared_preferences key=`device.alias` 持久化 + toast"重启后广播新别名"
- 固定口令行启用：点击设置 → 对话框（obscure 输入 + ≥6 位校验）→ `repo.tokenFixedSet` → Badge 换"固定口令·已启用" + 行内显示明文（与临时口令同款显示待遇）+ 可复制
- repository.dart：PeerSnapshot 加 alias 字段 + peers() 解析 + `aliasOf(shortId)` 显示规则 helper（广播别名优先，无则设备代码）+ tokenFixedSet/setAlias

**3.4 输入框样式（需求 4）**：theme.dart InputDecoration 统一——统一高度（contentPadding 垂直 12+）、圆角、边框色/焦点色、fill；全局生效含连接面板口令框

**3.5 传输页（需求 5）**：transfer_page.dart:131-152 搜索框加高（contentPadding）；会话列表与右区之间统一为一条分隔线（去双 border 保留单线）

**3.6 设备页（需求 6）**：device_page.dart
- 整行 InkWell 点击切换展开（保留原按钮亦可展开）
- 按钮间距（Wrap spacing）+ 文字与按钮布局（中间弹性 Spacer）
- 空列表提示：新公共组件 EmptyHint（居中图标 + 主文案 + 副文案）替换现有纯文本
- 连接设备行显示 `aliasOf` 别名优先

**3.7 分组页（需求 7）**：groups_page.dart:35/158 PageTabs 后 height:4 → height:16（对齐设备/统计页 tab→内容节奏）

**3.8 统计页（需求 8）**：stats_page.dart:56 KPI 行后 height:4 → height:14

## 假设与决策

- 别名广播运行期不可变（identify agent_version 构造期固定）→ 设置别名后"重启生效"，UI 明示
- 固定口令 = 不过期 + 单条（设新撤旧）；GUI session 内显示明文，重启后凭 tokenList fixed 标记显示"已启用"
- 未设别名/对端旧版本 → PeerSnapshot.alias=None → 显示设备代码（需求规则内含）
- macOS 红绿灯彻底隐藏（window_manager setWindowButtonVisibility(false)），窗口拖动依赖自定义标题栏
- 8 项 UI 中未点名的页面（如统计表格、会话列表别名显示）不动——需求外改动不擅自扩散
- git 两仓库均不提交（用户规则）
- flutter analyze 基线 19 条持平口径

## 验证

1. SwallowP2p：`cargo test --workspace`（新增 3 类用例全绿，ac2 在册环境性失败除外）+ `cargo clippy`
2. Swallowdesk：`cargo test -p fabric_flutter` + codegen 后 `flutter analyze`（19 基线）
3. 手动（DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer flutter run -d macos）：
   - 标题栏：红绿灯消失、右上三按钮可用、拖动区可拖窗口
   - 首页：复制设备代码 toast、设置别名→重启→冒烟对端 peers 快照含 alias、设置固定口令→行 Badge 变化
   - 固定口令端到端：冒烟测试进程改用固定口令 AUTH 成功（验证基座 verify 链）
   - 传输/设备/分组/统计四页视觉逐项核对 8 项需求
4. 执行文档落档（127 条）+ 待办计划更新；git 不提交

## 执行顺序（小步提交式，每步可测）

Step1 基座别名 → Step2 基座固定口令 → Step3 绑定层 + codegen → Step4 GUI 数据层（repository）→ Step5 GUI 标题栏（window_manager）→ Step6 GUI 首页 → Step7 GUI 四页 + theme → Step8 端到端验证 + 文档
