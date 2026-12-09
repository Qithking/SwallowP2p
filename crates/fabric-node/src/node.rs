//! FabricNode：连接域核心（PF 8.2 公开 API + 4.3 连接状态机 + 4.1~4.2 发现与回退链）
//!
//! Swarm 唯一持有者（FD-4 单一 Swarm）；上层经 facade 消费。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use libp2p::identity;
use libp2p::multiaddr::Protocol;
use libp2p::Multiaddr;
use tokio::sync::mpsc;
use tokio_util::codec::Framed;
use tokio_util::compat::FuturesAsyncReadCompatExt;

use fabric_convert::prelude::*;

use crate::auth::{AuthAllowGate, AuthState};
use crate::behaviour::ECHO_PROTO;
use crate::config::NodeConfig;
use crate::events::NodeEvent;
use crate::group::{GroupEntry, GroupError, GroupMember, GroupState, GroupUsageAgg, LocalSnapshot};
use crate::{runtime, ConnState};

/// 事件通道深度
const EVENT_CHANNEL_DEPTH: usize = 128;

/// 判断 multiaddr 携带的 IP 是否局域网/本机网段（LAN 优先拨号排序用）。
/// IPv4：环回 / RFC1918 私网 / 169.254 链路本地；IPv6：环回 / fc00::/7 ULA / fe80::/10。
/// 非 IP 段（域名 /dns4 等）与无法解析的串按公网处理（排后）。
fn is_lan_addr(addr: &str) -> bool {
    match addr.parse::<Multiaddr>() {
        Ok(ma) => ma.iter().any(|p| match p {
            Protocol::Ip4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
            Protocol::Ip6(ip) => {
                let o = ip.octets();
                ip.is_loopback()
                    || (o[0] & 0xfe) == 0xfc
                    || (o[0] == 0xfe && (o[1] & 0xc0) == 0x80)
            }
            _ => false,
        }),
        Err(_) => false,
    }
}

/// LAN 优先插入：局域网地址插在公网地址之前（LAN 段内保持既有顺序），重复地址不重复登记。
fn insert_lan_first(list: &mut Vec<String>, addr: String) {
    if list.iter().any(|a| a == &addr) {
        return;
    }
    if is_lan_addr(&addr) {
        let pos = list
            .iter()
            .position(|a| !is_lan_addr(a))
            .unwrap_or(list.len());
        list.insert(pos, addr);
    } else {
        list.push(addr);
    }
}

/// LAN 优先整表排序（DHT 自发布地址清单用）：LAN 地址排前，段内保持既有顺序
pub(crate) fn sort_lan_first(list: &mut Vec<String>) {
    let (lan, wan): (Vec<_>, Vec<_>) = list.iter().cloned().partition(|a| is_lan_addr(a));
    *list = lan.into_iter().chain(wan).collect();
}

/// 共享运行态（status --json 数据源，PFA 5.3；FFI ffi_status 载荷，FR-BIND-08）
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct SharedState {
    pub peer_id: String,
    pub quic_port: u16,
    pub tcp_port: u16,
    pub connections_active: usize,
    pub connections_via_relay: usize,
    pub sessions_active: usize,
    pub total_bytes_tx: u64,
    pub total_bytes_rx: u64,
    /// 本机监听地址（NewListenAddr 事实）
    pub listen_addrs: Vec<String>,
}

/// 连接方向（fabric peers 查询面，PF v1.3 4.6.6）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnDirection {
    /// 本端主动拨号
    Outbound,
    /// 对端连入
    Inbound,
}

/// 对端连接记录：状态机（FR-CONN-07）+ 方向 + 是否经 relay（v1.3 4.6.6）
pub(crate) struct PeerConn {
    pub state: ConnState,
    pub direction: ConnDirection,
    pub via_relay: bool,
}

/// 活跃会话句柄（优雅停机 FR-SRV-03：逐会话发 CLOSE，超时 abort）+ 查询元数据（v1.3 4.6.6）。
/// target = 入站请求资源参数（双 TTL 到期断会话的条目匹配用，PF v1.4 7.4.1；出站 = 空串）
pub(crate) struct SessionHandle {
    pub(crate) close_tx: mpsc::Sender<()>,
    pub(crate) peer: String,
    pub(crate) proto: String,
    pub(crate) target: String,
    pub(crate) direction: ConnDirection,
    pub(crate) via_relay: bool,
    pub(crate) stats: Arc<SessionStats>,
}

/// peers 查询面单会话视图（status --json / fabric peers；cli 反序列化 runtime.json 复用，故补 Deserialize）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SessionView {
    pub proto: String,
    /// out / in（出站/入站子流方向，PF v1.3 4.6.6）
    pub direction: String,
    /// 该会话所在连接是否经 relay
    pub via_relay: bool,
    pub bytes_tx: u64,
    pub bytes_rx: u64,
}

/// peers 查询面单对端视图（PF v1.3 4.6.6：短 id / 方向 / 经 relay / 会话 / 授权来源；
/// cli 反序列化 runtime.json 复用，故补 Deserialize；usage = 权限维度用量汇总，FR-STAT-04）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PeerView {
    pub short_id: String,
    pub peer_id: String,
    /// out / in
    pub direction: String,
    pub via_relay: bool,
    pub sessions: Vec<SessionView>,
    /// fixed-token / temp-token；None = 未登记授权
    pub grant: Option<String>,
    /// 权限维度用量汇总（源端/消费端双视角四元组；None = 无记账事实，FR-STAT-04）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::usage::PeerUsageSummary>,
    /// 对端协议能力集（AUTH 握手双向交换登记，PF v1.7；旧版本对端为空集）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// 对端授权简报（AUTH 握手 grant_brief 双向交换登记，PF v2.0.1；旧版本对端为空集）——
    /// 上层消费端授权树剩余 TTL 显示面数据源（PFA FD-14）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<crate::auth::GrantBrief>,
    /// 对端设备别名（2026-12-03 别名广播：identify agent_version 交换；None = 未广播/旧版本对端）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
}

/// 会话域组件包（fabric-node 装配时注入；调度器在 runtime 层）
pub struct ConvertComponents {
    pub gate: Arc<dyn Gate>,
    pub registry: Registry,
    pub budget: UnauthBudget,
    /// per-peer 未认证预算台账（跨子流累计；auth/session_entry 共享记账）
    pub(crate) budget_ledger: BudgetLedger,
}

/// per-peer 未认证预算台账（PF v1.3 §5.3 / FR-SESS-05）：对端在首次 Gate 放行通过前，
/// 累计解码信封 ≤64KiB 或 ≤8 帧，超限直接断连（NET-003）。
/// 键粒度：libp2p-stream 的 accept 流不回报 ConnectionId（Item=(PeerId, Stream)），无法做
/// 连接级键；以 peer 为键与 auth.verified 同粒度——同一对端多条并发连接共享台账（只严不松），
/// 首次 Gate 放行后停止计费（discharge），对端最后一条连接关闭时清理（runtime 关闭分支）。
pub(crate) struct BudgetLedger {
    inner: Mutex<HashMap<String, BudgetState>>,
}

impl BudgetLedger {
    pub(crate) fn new() -> Self {
        Self { inner: Mutex::new(HashMap::new()) }
    }

    /// 记账：无台账则惰性建立（实现连接生命周期内跨子流累计，而非单帧重置）
    pub(crate) fn charge(&self, budget: &UnauthBudget, peer: &str, bytes: usize) -> BudgetVerdict {
        let mut g = self.inner.lock().expect("poisoned");
        let st = g.entry(peer.to_string()).or_default();
        st.charge(budget, bytes)
    }

    /// 首次 Gate 放行后停止计费（PF §5.3：预算只在放行前生效）
    pub(crate) fn discharge(&self, peer: &str) {
        self.inner.lock().expect("poisoned").remove(peer);
    }

    /// 对端最后一条连接关闭时清理（与 auth.verified 复位同口径；重连获得全新预算）
    pub(crate) fn clear(&self, peer: &str) {
        self.inner.lock().expect("poisoned").remove(peer);
    }
}

/// 连接域核心
pub struct FabricNode {
    config: NodeConfig,
    peer_id: PeerId,
    state: Arc<Mutex<SharedState>>,
    peers: Arc<Mutex<HashMap<String, PeerConn>>>,
    /// 发现结果缓存（discover 命令数据源；peer → multiaddr 列表）
    known_peers: Arc<Mutex<HashMap<String, Vec<String>>>>,
    /// 对端设备别名表（2026-12-03 别名广播：identify Received 登记；节点级保留不清除）
    peers_alias: Arc<Mutex<HashMap<String, String>>>,
    sessions: Arc<Mutex<HashMap<u64, SessionHandle>>>,
    session_seq: AtomicU64,
    /// 运行时循环命令通道（Dial / Shutdown / Disconnect；auth 模块断连复用）
    pub(crate) cmd_tx: mpsc::Sender<runtime::Command>,
    /// 子流控制句柄（出站 open_stream；libp2p_stream 句柄可克隆）
    pub(crate) control: libp2p_stream::Control,
    /// 会话域组件（Gate / 注册表 / 预算 / 违规治理）
    pub(crate) convert: Arc<ConvertComponents>,
    /// id+口令连接认证组件（PF v1.3 4.6）
    pub(crate) auth: Arc<AuthState>,
    /// 分组域组件（PF v1.4 4.7：组权限池 + 协调协议；G 角色持池，成员角色持本地快照缓存）
    pub(crate) group: Arc<GroupState>,
    /// 使用统计账本（PF v1.4 7.4.2 / FR-STAT-01：明细滚动日志 + 聚合持久化）
    pub(crate) usage: Arc<crate::usage::UsageLog>,
    /// 事件通道发送端（auth 模块 AUTH 完成时发 PeerVerified，PF v1.7 4.6.2）
    pub(crate) event_tx: mpsc::Sender<NodeEvent>,
}

impl FabricNode {
    /// 创建节点并启动事件循环（PF 8.2：`new` 返回节点与 EventStream）
    pub fn new(
        config: NodeConfig,
        gate: Option<Arc<dyn Gate>>,
        registry: Registry,
    ) -> Result<(Arc<Self>, mpsc::Receiver<NodeEvent>), FabricError> {
        // 1. 身份：key_file 加载或首次生成（PFA 4.2；缺省 ~/.fabric/ed25519.key）
        let keypair = load_or_create_key(&config)?;
        let lp_peer_id = keypair.public().to_peer_id();
        let peer_id = PeerId::new(lp_peer_id.to_string());

        // 2. auth 组件装配（PF v1.3 4.6：tokens/grants/allow 视图 + [[peer]] 目标表）
        let auth = AuthState::new(&config, &lp_peer_id)
            .map_err(|e| FabricError::Config(format!("auth 组件装配失败: {e}")))?;
        auth.targets.load_config(&config.peers);

        // 2.1 组域组件装配（PF v1.4 4.7：G 角色加载/新建组权限池；创建者 = 管理员成员首条）
        let group = Arc::new(crate::group::GroupState::new(&config, &lp_peer_id));

        // 2.2 使用统计账本装配（PF v1.4 7.4.2 / FR-STAT-01：~/.fabric/usage/ 明细滚动 + 聚合持久化）
        let usage = Arc::new(crate::usage::UsageLog::new(
            config.usage_dir(),
            &lp_peer_id.to_string(),
        ));

        // 3. Gate：显式注入 > auth 管理的 allow 视图（FR-GATE-06；验证通过自动登记后立即生效）> 缺省空 allow（全拒，FR-GATE-02）
        let gate: Arc<dyn Gate> = match gate {
            Some(g) => g,
            None => Arc::new(AuthAllowGate { auth: auth.clone() }),
        };

        // 3. 注册表：登记 M1 联调 echo 协议（未登记协议名的入站子流在网络层直接关闭，FR-GATE-05）
        let mut registry = registry;
        if !registry.contains(ECHO_PROTO) {
            registry.register(Arc::new(runtime::EchoConverter))?;
        }

        // 4. Swarm 装配（唯一 Swarm 持有者，FD-4）+ 双栈监听（FR-CONN-08）
        let (swarm, control) = runtime::build_swarm(&keypair, &config)?;

        let state = Arc::new(Mutex::new(SharedState {
            peer_id: peer_id.to_string(),
            quic_port: config.quic_port,
            tcp_port: config.tcp_port,
            ..Default::default()
        }));
        let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_DEPTH);
        let (cmd_tx, cmd_rx) = mpsc::channel::<runtime::Command>(32);

        let node = Arc::new(Self {
            config,
            peer_id,
            state,
            peers: Arc::new(Mutex::new(HashMap::new())),
            known_peers: Arc::new(Mutex::new(HashMap::new())),
            // 对端别名表（identify agent_version 交换登记；节点级保留，抗断连周期）
            peers_alias: Arc::new(Mutex::new(HashMap::new())),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            session_seq: AtomicU64::new(0),
            cmd_tx,
            control: control.clone(),
            convert: Arc::new(ConvertComponents {
                gate,
                registry,
                budget: UnauthBudget::default(),
                budget_ledger: BudgetLedger::new(),
            }),
            auth,
            group,
            usage,
            event_tx: event_tx.clone(),
        });

        // 5. 事件循环 + 入站子流接受循环 + 本地 IPC 查询通道（PF 4.6.6：M2 IPC 上线，
        //    runtime.json 快照退役为诊断口径；非 unix 平台无此通道）
        runtime::spawn_loop(node.clone(), swarm, event_tx.clone(), cmd_rx);
        runtime::spawn_accept(node.clone(), control, event_tx);
        #[cfg(unix)]
        crate::ipc::spawn_ipc(node.clone());

        Ok((node, event_rx))
    }

    /// 状态快照（status --json 数据源）
    pub fn state(&self) -> SharedState {
        self.state.lock().expect("poisoned").clone()
    }

    pub fn peer_id(&self) -> String {
        self.peer_id.to_string()
    }

    pub fn config(&self) -> &NodeConfig {
        &self.config
    }

    pub fn convert(&self) -> &Arc<ConvertComponents> {
        &self.convert
    }

    /// 发现结果快照（`fabric discover` 数据源）
    pub fn known_peers(&self) -> HashMap<String, Vec<String>> {
        self.known_peers.lock().expect("poisoned").clone()
    }

    /// 对端连接状态（FR-CONN-07）
    pub fn peer_state(&self, peer: &str) -> Option<ConnState> {
        self.peers.lock().expect("poisoned").get(peer).map(|p| p.state)
    }

    /// 拨号（PF 8.2：`dial`）；连接建立事实由 EventStream / wait_connected 承载。
    /// 参数为 multiaddr 字符串（须含 /p2p/<PeerId>；上层不接触 libp2p 类型，FD-1）
    pub async fn dial(&self, addr: &str) -> Result<(), FabricError> {
        let addr: Multiaddr = addr
            .parse()
            .map_err(|e| FabricError::Config(format!("multiaddr 解析失败: {e}")))?;
        let (resp_tx, resp_rx) = tokio::sync::oneshot::channel();
        self.cmd_tx
            .send(runtime::Command::Dial { addr, resp: resp_tx })
            .await
            .map_err(|_| FabricError::NetUnreachable("运行时已退出".into()))?;
        resp_rx
            .await
            .map_err(|_| FabricError::NetUnreachable("运行时应答丢失".into()))?
            .map_err(FabricError::NetUnreachable)
    }

    /// DHT 按需查询（2026-12-08 降级链发现源）：向运行时投递 kad.get_record（key=/fabric/dev/<short_id>），
    /// 命中地址经 GetRecord 事件回流 add_known_peer——上层经 known_peers/wait 轮询感知，本函数只投递不等待。
    /// 入参 = 设备代码 short_id（16 位 hex，发布/查询统一索引；完整 PeerId 形态则派生 short 后查询）
    pub async fn dht_lookup(&self, peer: &str) -> Result<(), FabricError> {
        let short = match peer.parse::<libp2p::PeerId>() {
            Ok(_) => crate::short_id_of(peer)
                .ok_or_else(|| FabricError::Config(format!("PeerId 短码派生失败: {peer}")))?,
            Err(_) => {
                // 短 id = sha256 前 8 字节 hex（16 字符）；单向哈希无法反推 PeerId，故直接作 key
                if peer.len() == 16 && peer.chars().all(|c| c.is_ascii_hexdigit()) {
                    peer.to_lowercase()
                } else {
                    return Err(FabricError::Config(format!(
                        "设备代码格式非法（应为 16 位 hex 或完整 PeerId）: {peer}"
                    )));
                }
            }
        };
        self.cmd_tx
            .send(runtime::Command::DhtLookup { peer_id: short })
            .await
            .map_err(|_| FabricError::NetUnreachable("运行时已退出".into()))
    }

    /// 等待对端 Connected（PF 4.3 状态机到达 Connected；dial 之后的上层等待原语）
    pub async fn wait_connected(&self, peer: &str, timeout: Duration) -> Result<(), FabricError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if self.peer_state(peer) == Some(ConnState::Connected) {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(FabricError::NetUnreachable(format!("等待 {peer} 建连超时")));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// echo 联调（AC-M1-01 本地可复现形态）：经加密子流互发数据并等待回显。
    /// addr 为 multiaddr 字符串（须携带 /p2p/<PeerId> 段）。
    pub async fn echo(
        &self,
        addr: &str,
        msg: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, FabricError> {
        let addr: Multiaddr = addr
            .parse()
            .map_err(|e| FabricError::Config(format!("multiaddr 解析失败: {e}")))?;
        runtime::echo_once(self, &addr, msg, timeout).await
    }

    /// echo 隧道管道（M1 `tunnel open` 最小集）：本地 TCP ↔ echo 子流双向搬运
    pub async fn echo_pipe(
        &self,
        addr: &str,
        local: tokio::net::TcpStream,
        timeout: Duration,
    ) -> Result<(), FabricError> {
        let addr: Multiaddr = addr
            .parse()
            .map_err(|e| FabricError::Config(format!("multiaddr 解析失败: {e}")))?;
        runtime::echo_pipe(self, &addr, local, timeout).await
    }

    /// 优雅停机（FR-SRV-03）：停收新连接 → 逐会话 CLOSE（超时 abort）→ 事件循环退出
    pub async fn shutdown(&self) -> Result<(), FabricError> {
        let (resp_tx, resp_rx) = tokio::sync::oneshot::channel();
        self.cmd_tx
            .send(runtime::Command::Shutdown { resp: resp_tx })
            .await
            .map_err(|_| FabricError::NetUnreachable("运行时已退出".into()))?;
        resp_rx
            .await
            .map_err(|_| FabricError::NetUnreachable("运行时应答丢失".into()))
    }

    // ---------- runtime 内部维护接口 ----------

    pub(crate) fn set_conn(&self, peer: &str, st: ConnState, direction: ConnDirection, via_relay: bool) {
        let mut peers = self.peers.lock().expect("poisoned");
        peers
            .entry(peer.to_string())
            .and_modify(|pc| {
                pc.state = st;
                pc.direction = direction;
                pc.via_relay = via_relay;
            })
            .or_insert_with(|| PeerConn { state: st, direction, via_relay });
    }

    /// 出站凭据登记（tunnel open --token/--id 临时直传；[[peer]] 已由 config 载入）
    pub fn add_credential(&self, short_id: &str, addr: &str, token: &str, name: &str) {
        self.auth.targets.upsert(
            short_id,
            crate::auth::TargetEntry {
                addr: addr.to_string(),
                token: token.to_string(),
                name: name.to_string(),
            },
        );
    }

    /// 等待对端口令验证通过（出站业务子流前置条件，PF v1.3 4.6.2）
    pub async fn wait_verified(&self, peer: &str, timeout: Duration) -> Result<(), FabricError> {
        self.auth
            .verified
            .wait(peer, timeout)
            .await
            .map_err(FabricError::NetUnreachable)
    }

    /// 对端是否已通过口令验证（PF v1.3 4.6.2 verified 连接级状态）
    pub fn is_verified(&self, peer: &str) -> bool {
        self.auth.verified.is_verified(peer)
    }

    /// 对端是否为基础设施节点（bootstrap / 登记点 / relay 服务器，2026-12-09 网格污染治理）：
    /// kad 喂表与失败重拨豁免白名单——基础设施维持连通性，终端设备只认口令验证
    pub fn is_infra_peer(&self, peer: &str) -> bool {
        let cfg = self.config();
        cfg.dht_bootstrap_or_default()
            .iter()
            .chain(cfg.rendezvous.iter())
            .chain(cfg.relay_addrs_or_default().iter())
            .any(|a| a.rsplit("/p2p/").next() == Some(peer))
    }

    /// 查询对端协议能力集（AUTH 握手双向交换登记；未握手或旧版本对端返回空集）
    pub fn peer_caps_of(&self, peer: &str) -> Vec<String> {
        self.auth.peer_caps_of(peer)
    }

    /// 查询对端授权简报（AUTH 握手 grant_brief 双向交换登记，PF v2.0.1；未握手或旧版本对端返回空集）
    pub fn peer_grants_of(&self, peer: &str) -> Vec<crate::auth::GrantBrief> {
        self.auth.peer_grants_of(peer)
    }

    /// 对端是否处于 auth 失败封禁窗口（PF v1.3 4.6.5，AUTH-003）
    pub fn is_auth_banned(&self, peer: &str) -> bool {
        self.auth.rate.is_banned(peer)
    }

    // ---------- 口令签发面（批次③绑定层数据源；CLI serve 实例走 IPC 通道） ----------

    /// 签发临时口令（明文仅返回一次；fixed 恒 false——用户自设固定口令走 token_fixed_set）
    pub fn token_create(
        &self,
        name: &str,
        ttl_secs: u64,
    ) -> Result<(crate::auth::TokenRecord, String), String> {
        self.auth
            .tokens
            .lock()
            .expect("tokens 锁中毒")
            .create(name, false, ttl_secs, None)
    }

    /// 设置/轮换设备固定口令（2026-12-03 GUI「固定口令」基座能力）：
    /// 用户自设明文 → 覆盖既有设备固定口令（组口令/临时口令不受影响），永久有效。
    /// 返回新记录（仅含哈希，明文不回显）。
    pub fn token_fixed_set(
        &self,
        name: &str,
        plaintext: &str,
    ) -> Result<crate::auth::TokenRecord, String> {
        self.auth
            .tokens
            .lock()
            .expect("tokens 锁中毒")
            .upsert_fixed(name, plaintext)
    }

    /// 口令条目清单（不含哈希与明文）
    pub fn token_list(&self) -> Vec<crate::auth::TokenRecord> {
        self.auth.tokens.lock().expect("tokens 锁中毒").list()
    }

    /// 撤销口令（撤销不存在 id 返回 false；撤销连带 grants 由 save/revoke 内部处理）
    pub fn token_revoke(&self, id: &str) -> Result<bool, String> {
        self.auth.tokens.lock().expect("tokens 锁中毒").revoke(id)
    }

    /// 手动触发过期口令连带撤销（grants→allow→verified；断连由运行时快照 tick 执行）。
    /// 返回被撤销的对端 PeerId 列表（PF v1.3 4.6.3 过期连带撤销）。
    pub fn sweep_expired_grants(&self) -> Vec<String> {
        self.auth.sweep_expired()
    }

    /// 组口令是否已签发（token 表存在 role 记录；「创建分组」判定，cli issue_group_token 同口径）
    pub fn group_created(&self) -> bool {
        self.auth
            .tokens
            .lock()
            .expect("poisoned")
            .list()
            .iter()
            .any(|t| t.role.is_some())
    }

    /// 签发共享组口令（固定 id "group"，与 group_rotate 重签同口径；明文一次性返回）。
    /// 已签发报错——重复轮换走 group_rotate（PF v1.4 4.7.1/4.7.2）。
    pub fn group_token_issue(&self) -> Result<(crate::auth::TokenRecord, String), String> {
        if self.group_created() {
            return Err("组口令已存在；如需轮换用 group_rotate（4.7.2）".into());
        }
        self.auth
            .tokens
            .lock()
            .expect("poisoned")
            .create_group("group", crate::group::GroupRole::Member, true, 0, Some("group".into()))
    }

    /// 组权限池权威视图（G 侧；revision + 成员表 + 池条目，集成测试 / 后续 CLI pool/members 数据源）
    pub fn group_view(&self) -> (u64, Vec<GroupMember>, Vec<GroupEntry>) {
        self.group.snapshot()
    }

    /// 成员端本地快照缓存视图（补拉观测；未拉取时 revision=0 且 g_addr=None）
    pub fn group_local_view(&self) -> LocalSnapshot {
        self.group.local_snapshot()
    }

    /// 组视图使用聚合（G 侧组视图汇聚，4.7.5；TC-F-GROUP-11 对拍 / 后续 CLI usage 数据源）
    pub fn group_usage_view(&self) -> Vec<GroupUsageAgg> {
        self.group.usage_view()
    }

    /// 管理员移除成员（G 本机动作，CLI `group remove` 数据面；目标以短 id 指定）。
    /// 成员被移除 → 其登记条目整批回收 + revision+1 广播在线成员（PF v1.4 4.7.4），
    /// 并断开该成员连接（第 9 章 remove 口径：条目整批回收 + 在建会话断开）。
    pub fn group_remove_member(&self, target_short_id: &str) -> Result<Option<u64>, GroupError> {
        let target = self
            .group
            .find_by_short(target_short_id)
            .ok_or(GroupError::BadRole)?;
        let changed = self.group.remove_member(&target.peer_id)?;
        if changed.is_some() {
            self.auth.verified.clear(&target.peer_id);
            let _ = self
                .cmd_tx
                .try_send(runtime::Command::Disconnect { peer: target.peer_id.clone() });
            crate::group::group_push_notify(self);
        }
        Ok(changed)
    }

    /// 管理员登记条目入组池（G 本机动作，CLI `group grant` 池侧；同 owner×proto×target 幂等覆盖）
    pub fn group_grant(
        &self,
        proto: &str,
        target: &str,
        usage_ttl_secs: u64,
        share_ttl_secs: u64,
    ) -> Result<u64, GroupError> {
        let own = self.group.own_peer_id().to_string();
        let rev = self.group.register(&own, proto, target, usage_ttl_secs, share_ttl_secs)?;
        crate::group::group_push_notify(self);
        Ok(rev)
    }

    /// 管理员撤销自己的池条目（G 本机动作，CLI `group revoke` 池侧；条目不存在返回 Ok(None)）
    pub fn group_revoke(&self, proto: &str, target: &str) -> Result<Option<u64>, GroupError> {
        let own = self.group.own_peer_id().to_string();
        let rev = self.group.revoke(&own, proto, target)?;
        if rev.is_some() {
            crate::group::group_push_notify(self);
        }
        Ok(rev)
    }

    /// 管理员轮换组口令（PF v1.4 4.7.2 `group rotate`）：撤销全部组口令 → 固定 id "group"
    /// 重签共享口令（成员角色位）→ 断开全部成员连接并复位认证态，成员凭新口令重入。
    /// 返回新口令明文（一次性输出，不落盘明文）。
    pub fn group_rotate(&self) -> Result<String, String> {
        if !self.group.enabled() {
            return Err("本端非分组角色（G），无法轮换组口令".into());
        }
        // 1. 运行态重读感知 CLI 侧直签 → 撤销全部组口令记录（revoke 内部落盘）
        self.auth.reload_tokens();
        {
            let mut tokens = self.auth.tokens.lock().expect("poisoned");
            let ids: Vec<String> = tokens
                .list()
                .iter()
                .filter(|t| t.role.is_some())
                .map(|t| t.id.clone())
                .collect();
            for id in ids {
                let _ = tokens.revoke(&id);
            }
        }
        // 2. 重签共享组口令（长期有效，轮换显式管理；create/rotate 均一次性输出明文）
        let (_, plaintext) = self.auth.tokens.lock().expect("poisoned").create_group(
            "group",
            crate::group::GroupRole::Member,
            true,
            0,
            Some("group".into()),
        )?;
        // 3. 断开全部成员连接 + 复位认证态（try_send 与 token 撤销连带断连同模式）
        for m in self.group.members() {
            if m.peer_id == self.group.own_peer_id() {
                continue;
            }
            self.auth.verified.clear(&m.peer_id);
            let _ = self.cmd_tx.try_send(runtime::Command::Disconnect { peer: m.peer_id });
        }
        Ok(plaintext)
    }

    pub(crate) fn peer_via_relay(&self, peer: &str) -> bool {
        self.peers
            .lock()
            .expect("poisoned")
            .get(peer)
            .map(|pc| pc.via_relay)
            .unwrap_or(false)
    }

    /// 运行态对端视图（fabric peers / status --json 数据源，PF v1.3 4.6.6）
    pub fn peers_snapshot(&self) -> Vec<PeerView> {
        let peers = self.peers.lock().expect("poisoned");
        let sessions = self.sessions.lock().expect("poisoned");
        let grants = self
            .auth
            .grants
            .lock()
            .expect("poisoned")
            .active(&self.auth.tokens.lock().expect("poisoned"));
        peers
            .iter()
            .map(|(peer, pc)| PeerView {
                short_id: crate::auth::short_id_of(peer).unwrap_or_default(),
                peer_id: peer.clone(),
                direction: match pc.direction {
                    ConnDirection::Outbound => "out".to_string(),
                    ConnDirection::Inbound => "in".to_string(),
                },
                via_relay: pc.via_relay,
                sessions: sessions
                    .values()
                    .filter(|h| h.peer == *peer)
                    .map(|h| {
                        let (bytes_tx, bytes_rx) = h.stats.snapshot();
                        SessionView {
                            proto: h.proto.clone(),
                            direction: match h.direction {
                                ConnDirection::Outbound => "out".to_string(),
                                ConnDirection::Inbound => "in".to_string(),
                            },
                            via_relay: h.via_relay,
                            bytes_tx,
                            bytes_rx,
                        }
                    })
                    .collect(),
                grant: grants.get(peer).map(|(src, _, _)| match src {
                    crate::auth::GrantSource::FixedToken => "fixed-token".to_string(),
                    crate::auth::GrantSource::TempToken => "temp-token".to_string(),
                }),
                // 权限维度用量汇总（FR-STAT-04；无记账事实时省略字段）
                usage: {
                    let s = self.usage.peer_summary(peer);
                    (s.as_source.count > 0 || s.as_consumer.count > 0).then_some(s)
                },
                // 对端协议能力集（AUTH 握手登记；消费端授权树动作行数据源）
                capabilities: self.auth.peer_caps_of(peer),
                // 对端授权简报（AUTH 握手 grant_brief 登记，PF v2.0.1；消费端授权树 TTL 显示面数据源）
                grants: self.auth.peer_grants_of(peer),
                // 对端设备别名（identify 广播登记；未广播/旧版本对端 = None）
                alias: self.peer_alias_of(peer),
            })
            .collect()
    }

    pub(crate) fn remove_conn(&self, peer: &str) {
        self.peers.lock().expect("poisoned").remove(peer);
    }

    /// 登记对端已知地址：局域网地址优先排列（LAN 段内保持发现顺序，公网/域名地址排后），
    /// 重复地址不重复登记。Offline 重试（OutgoingConnectionError）取列表头地址，
    /// 同网段对端因此优先尝试局域网直连（mDNS 发现地址 = LAN，rendezvous 外部地址排后）。
    pub(crate) fn add_known_peer(&self, peer: String, addr: String) {
        let mut map = self.known_peers.lock().expect("poisoned");
        insert_lan_first(map.entry(peer).or_default(), addr);
    }

    pub(crate) fn remove_known_peer(&self, peer: &str) {
        self.known_peers.lock().expect("poisoned").remove(peer);
    }

    /// 登记对端设备别名（2026-12-03 别名广播：identify agent_version 交换）。
    /// 上限 32 字符截断 + 去首尾空白；空串不登记（= 对端未设置别名）。
    pub(crate) fn note_peer_alias(&self, peer: &str, alias: &str) {
        let a = alias.trim();
        if a.is_empty() {
            return;
        }
        let a = a.chars().take(32).collect::<String>();
        self.peers_alias.lock().expect("poisoned").insert(peer.to_string(), a);
    }

    /// 读取对端别名（peers_snapshot 数据源；未登记 = None）
    pub fn peer_alias_of(&self, peer: &str) -> Option<String> {
        self.peers_alias.lock().expect("poisoned").get(peer).cloned()
    }

    pub(crate) fn next_session_id(&self) -> u64 {
        self.session_seq.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn register_session(&self, id: u64, handle: SessionHandle) {
        self.sessions.lock().expect("poisoned").insert(id, handle);
        self.state.lock().expect("poisoned").sessions_active =
            self.sessions.lock().expect("poisoned").len();
    }

    pub(crate) fn unregister_session(&self, id: u64) {
        self.sessions.lock().expect("poisoned").remove(&id);
        self.state.lock().expect("poisoned").sessions_active =
            self.sessions.lock().expect("poisoned").len();
    }

    pub(crate) fn close_all_sessions(&self) -> Vec<mpsc::Sender<()>> {
        self.sessions
            .lock()
            .expect("poisoned")
            .values()
            .map(|h| h.close_tx.clone())
            .collect()
    }

    /// 按权限条目匹配断开在建会话（PF v1.4 7.4.1 双 TTL 到期回收）：
    /// 仅入站会话（登记方承载的消费端会话）；peer/proto 精确或 "*" 通配；
    /// target 走单段通配（glob_single_star，与 allow 条目同语义）。
    /// 返回断开的会话数（CLOSE 发送尽力而为，会话闭合同步通道满则由超时 abort 兜底）。
    pub(crate) fn close_sessions_matching(&self, peer: &str, proto: &str, target: &str) -> usize {
        let hits: Vec<mpsc::Sender<()>> = self
            .sessions
            .lock()
            .expect("poisoned")
            .values()
            .filter(|h| {
                h.direction == ConnDirection::Inbound
                    && (peer == "*" || h.peer == peer)
                    && (proto == "*" || h.proto == proto)
                    && fabric_convert::allowfile::glob_single_star(target, &h.target)
            })
            .map(|h| h.close_tx.clone())
            .collect();
        let n = hits.len();
        for tx in hits {
            let _ = tx.try_send(());
        }
        n
    }

    /// allow renew（PF v1.4 7.4.1 使用有效期续期）：重置该消费端匹配条目的墙钟起点
    pub fn allow_renew(&self, peer: &str, proto: &str, target: &str) -> usize {
        self.auth.allow_renew(peer, proto, target)
    }

    /// allow 条目快照（批次④ 设备页源端树）：读前先重读 allow.toml，
    /// 使 CLI 直写文件的下位变更即时可见（CLI 直写文件后 serve reload 同口径）。
    pub fn allow_entries(&self) -> Vec<AllowEntry> {
        self.auth.reload_allow();
        self.auth.allow_view.read().expect("poisoned").entries().to_vec()
    }

    /// allow 首用记录读面（PF v2.0.1 TTL 显示面查询数据源）：
    /// (消费端 PeerId, 条目 peer 模式, 条目 proto 模式, 条目 target 模式, 首用 Unix 秒) 行。
    pub fn allow_usage_starts(&self) -> Vec<(String, String, String, String, u64)> {
        self.auth.allow_usage_starts()
    }

    /// allow 登记（批次④ 设备页添加权限）：peer×proto×target + 双 TTL（秒；0 = 不过期）
    pub fn allow_add(
        &self,
        peer: &str,
        proto: &str,
        target: &str,
        usage_ttl_secs: u64,
        share_ttl_secs: u64,
    ) -> Result<(), FabricError> {
        self.auth.allow_add(peer, proto, target, usage_ttl_secs, share_ttl_secs)
    }

    /// allow 回收（批次④ 设备页续期/回收）：精确匹配移除；peer="*" 同组跨端下线；0 = 无匹配
    pub fn allow_revoke(&self, peer: &str, proto: &str, target: &str) -> usize {
        self.auth.allow_revoke(peer, proto, target)
    }

    /// usage 双视图（批次④ 消费端树 / 批次⑥ 统计页共用）：返回 (源端, 消费端) 聚合行
    pub fn usage_views(&self) -> (Vec<GroupUsageAgg>, Vec<GroupUsageAgg>) {
        self.usage.views()
    }

    /// 单对端双向用量汇总（批次⑥ 统计页；FR-STAT-04 PeerUsageSummary 四元组×2）
    pub fn usage_peer_summary(&self, peer: &str) -> crate::usage::PeerUsageSummary {
        self.usage.peer_summary(peer)
    }

    pub(crate) fn sessions_active(&self) -> usize {
        self.sessions.lock().expect("poisoned").len()
    }

    /// 流量记账（会话层调用）
    pub(crate) fn add_bytes(&self, tx: u64, rx: u64) {
        let mut st = self.state.lock().expect("poisoned");
        st.total_bytes_tx += tx;
        st.total_bytes_rx += rx;
    }

    /// 连接计数维护
    pub(crate) fn conn_established(&self, via_relay: bool) {
        let mut st = self.state.lock().expect("poisoned");
        st.connections_active += 1;
        if via_relay {
            st.connections_via_relay += 1;
        }
    }

    pub(crate) fn conn_closed(&self, via_relay: bool) {
        let mut st = self.state.lock().expect("poisoned");
        st.connections_active = st.connections_active.saturating_sub(1);
        if via_relay {
            st.connections_via_relay = st.connections_via_relay.saturating_sub(1);
        }
    }

    pub(crate) fn add_listen_addr(&self, addr: String) {
        self.state.lock().expect("poisoned").listen_addrs.push(addr);
    }

    /// 监听地址过期移除（FR-CONN-07 状态事实维护）
    pub(crate) fn remove_listen_addr(&self, addr: &str) {
        self.state
            .lock()
            .expect("poisoned")
            .listen_addrs
            .retain(|a| a != addr);
    }

    /// relay/rendezvous 名单准入（FR-CONN-10 / AC-M2-03）：allowed_peers 未配置时仅按配额（向后兼容）
    pub(crate) fn peer_allowed(&self, peer: &str) -> bool {
        let list = &self.config.allowed_peers;
        list.is_empty() || list.iter().any(|p| p == peer)
    }

    /// 发起子流会话（PF 8.2 open_stream）：消费端按帧协议（附录 B）与提供端转换器交互。
    /// 返回 FrameCodec 分帧流，META/DATA 帧语义由上层按协议信封构造；
    /// addr 须携带 /p2p/<PeerId> 段（与 echo/tunnel 口径一致）。
    pub async fn open_stream(
        &self,
        addr: &str,
        proto: &str,
        timeout: Duration,
    ) -> Result<Framed<tokio_util::compat::Compat<libp2p::Stream>, FrameCodec>, FabricError> {
        let addr: Multiaddr = addr
            .parse()
            .map_err(|e| FabricError::Config(format!("multiaddr 解析失败: {e}")))?;
        let peer = runtime::extract_peer_id(&addr)
            .ok_or_else(|| FabricError::Config("地址须携带 /p2p/<PeerId> 段".into()))?
            .to_string();
        self.dial(&addr.to_string()).await?;
        self.wait_connected(&peer, timeout).await?;
        // 强制首协议（PF v1.3 4.6.4）：出站业务子流前置等待口令验证通过（与 echo/tunnel 口径一致）
        self.wait_verified(&peer, timeout).await?;
        let proto = libp2p::StreamProtocol::try_from_owned(proto.to_string())
            .map_err(|e| FabricError::Config(format!("协议名非法: {e}")))?;
        let stream =
            runtime::open_stream_with_retry(&self.control, peer.parse().expect("peer 已校验"), proto, timeout)
                .await?;
        Ok(Framed::new(stream.compat(), FrameCodec))
    }

    /// SOCKS 代理隧道子流（PF v1.3 §6.13）：消费端本地握手取得动态目标后发起 open
    /// 信封（target=host:port），准入由对端 Gate 白名单判定；返回 open 就绪的
    /// SessionIo 供上层回 SOCKS5 reply 后双向搬运。
    pub async fn open_tunnel_stream(
        &self,
        addr: &str,
        proto: &str,
        target: &str,
        timeout: Duration,
    ) -> Result<SessionIo, FabricError> {
        let addr: Multiaddr = addr
            .parse()
            .map_err(|e| FabricError::Config(format!("multiaddr 解析失败: {e}")))?;
        runtime::open_transport_stream(self, &addr, proto, target, timeout).await
    }

    /// 传输类隧道管道（M2 `tunnel open` / serve [[tunnel]]）：本地 TCP 镜像端口 ↔ 加密子流。
    /// 支持 proto ∈ {tcp, uds, serial}（字节流镜像）；v1.3 增 "ssh"（PF v1.5 6.14：
    /// tcp 端口特例，免 --target，target 由短名映射取保留字 "ssh"）。
    pub async fn tunnel_pipe(
        &self,
        addr: &str,
        proto: &str,
        target: &str,
        local: tokio::net::TcpStream,
        timeout: Duration,
    ) -> Result<(), FabricError> {
        let addr: Multiaddr = addr
            .parse()
            .map_err(|e| FabricError::Config(format!("multiaddr 解析失败: {e}")))?;
        runtime::transport_stream_pipe(self, &addr, proto, target, local, timeout).await
    }

    /// UDP 镜像隧道（M2）：本地 UDP 端口 ↔ 数据报会话子流（UdpSession，PF 6.3）
    pub async fn udp_tunnel_pipe(
        &self,
        addr: &str,
        target: &str,
        local: Arc<tokio::net::UdpSocket>,
        timeout: Duration,
    ) -> Result<(), FabricError> {
        let addr: Multiaddr = addr
            .parse()
            .map_err(|e| FabricError::Config(format!("multiaddr 解析失败: {e}")))?;
        runtime::transport_udp_pipe(self, &addr, target, local, timeout).await
    }
}

/// 身份密钥：加载或首次生成（PFA 4.2；Ed25519 protobuf 编码落盘）
fn load_or_create_key(cfg: &NodeConfig) -> Result<identity::Keypair, FabricError> {
    let path = cfg
        .key_file
        .clone()
        .unwrap_or_else(NodeConfig::default_key_file);
    if path.exists() {
        let bytes = std::fs::read(&path)?;
        identity::Keypair::from_protobuf_encoding(&bytes)
            .map_err(|e| FabricError::Config(format!("密钥文件解析失败 {:?}: {e}", path)))
    } else {
        let kp = identity::Keypair::generate_ed25519();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = kp
            .to_protobuf_encoding()
            .map_err(|e| FabricError::Config(format!("密钥编码失败: {e}")))?;
        std::fs::write(&path, bytes)?;
        // 身份私钥落盘收紧为 0600（敏感凭据不对外可读）
        crate::config::restrict_sensitive_permissions(&path);
        tracing::info!(key_file = %path.display(), "已生成新身份密钥");
        Ok(kp)
    }
}

/// 身份初始化（FR-CLI-01 `fabric id init`）：生成/加载密钥并返回 PeerId。
/// fabric-cli 是 libp2p 无关消费面（FD-1），故密钥操作收口在 fabric-node。
pub fn identity_init(key_file: &std::path::Path) -> Result<String, FabricError> {
    let cfg = NodeConfig { key_file: Some(key_file.to_path_buf()), ..Default::default() };
    let kp = load_or_create_key(&cfg)?;
    Ok(kp.public().to_peer_id().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_first_insert_orders_lan_before_public() {
        let mut list: Vec<String> = Vec::new();
        insert_lan_first(&mut list, "/dns4/example.com/tcp/4001".into());
        assert_eq!(list, ["/dns4/example.com/tcp/4001"]);
        // LAN 地址插到公网段之前
        insert_lan_first(&mut list, "/ip4/192.168.1.5/tcp/4001".into());
        assert_eq!(
            list,
            ["/ip4/192.168.1.5/tcp/4001", "/dns4/example.com/tcp/4001"]
        );
        // LAN 段内保持发现顺序：新 LAN 地址追加到 LAN 段末尾
        insert_lan_first(&mut list, "/ip4/127.0.0.1/tcp/4001".into());
        assert_eq!(list[0], "/ip4/192.168.1.5/tcp/4001");
        assert_eq!(list[1], "/ip4/127.0.0.1/tcp/4001");
        // 公网地址继续排尾部
        insert_lan_first(&mut list, "/ip4/8.8.8.8/tcp/4001".into());
        assert_eq!(list.last().unwrap(), "/ip4/8.8.8.8/tcp/4001");
        // 重复地址不重复登记
        insert_lan_first(&mut list, "/ip4/192.168.1.5/tcp/4001".into());
        assert_eq!(list.len(), 4);
    }

    #[test]
    fn is_lan_addr_classifies_network_scopes() {
        for a in [
            "/ip4/127.0.0.1/tcp/1",
            "/ip4/10.0.0.1/tcp/1",
            "/ip4/192.168.1.1/tcp/1",
            "/ip4/172.16.0.1/tcp/1",
            "/ip4/169.254.1.1/tcp/1",
            "/ip6/fd00::1/tcp/1",
            "/ip6/fe80::1/tcp/1",
        ] {
            assert!(is_lan_addr(a), "{a} 应判为局域网");
        }
        for a in [
            "/ip4/8.8.8.8/tcp/1",
            "/ip4/100.64.0.1/tcp/1",
            "/ip6/2001:db8::1/tcp/1",
            "/dns4/example.com/tcp/1",
            "不是合法multiaddr",
        ] {
            assert!(!is_lan_addr(a), "{a} 不应判为局域网");
        }
    }
}
