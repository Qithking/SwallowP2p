//! 绑定注解层（FR-BIND-01）：进程内自起基座节点 + 全局单节点（ADR Option A）。
//!
//! 生命周期：`init()` 一次装配 `FabricNode`（缺省 Gate = AuthAllowGate：口令 + allow 准入），
//! 存入 `OnceLock` 后全 API 共享；事件 Receiver 由消费任务接管防堵事件循环
//! （批次②升级为 broadcast 分发）。DTO 手写在本文件（NodeEventDto 等批次②补充）。

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use fabric::{
    short_id_of, AllowEntry, AuthConfig, FabricNode, GroupConfig, GroupEntry, GroupMember,
    GroupRole, GroupUsageAgg, NodeConfig, NodeEvent, PeerSection, PeerView, Registry, SessionView,
    SharedState, TokenRecord,
};

/// 全局单节点（一个应用进程一个基座节点，ADR Option A）
static NODE: OnceLock<Arc<FabricNode>> = OnceLock::new();
/// 本机短 id（init 时算一次缓存，避免每次 SHA-256 重算）
static SHORT_ID: OnceLock<String> = OnceLock::new();
/// 全局事件总线（init 装配；subscribe_events 与未来多消费者共用）
static EVENT_BUS: OnceLock<EventBus> = OnceLock::new();
/// data_dir 保存点（init 记录；group_peers.toml 等绑定层自管文件的父目录）
static FABRIC_DIR: OnceLock<PathBuf> = OnceLock::new();

/// init 装配结果（身份面 + 监听端口）
#[derive(Clone)]
pub struct InitInfo {
    /// 完整 PeerId（libp2p 长身份串）
    pub peer_id: String,
    /// 本机设备代码（SHA-256 前 16 hex，UI 展示/连接对端用）
    pub short_id: String,
    pub quic_port: u16,
    pub tcp_port: u16,
}

/// 运行态快照（对应基座 status --json；计数窄化为 u32/u64 保跨端一致）
#[derive(Clone)]
pub struct StatusDto {
    pub peer_id: String,
    pub quic_port: u16,
    pub tcp_port: u16,
    pub connections_active: u32,
    pub connections_via_relay: u32,
    pub sessions_active: u32,
    pub total_bytes_tx: u64,
    pub total_bytes_rx: u64,
    /// 本机监听地址（对端直连用）
    pub listen_addrs: Vec<String>,
}

/// 单会话视图（PeerView.sessions 元）
#[derive(Clone)]
pub struct SessionDto {
    pub proto: String,
    /// out / in
    pub direction: String,
    pub via_relay: bool,
    pub bytes_tx: u64,
    pub bytes_rx: u64,
}

/// 单对端视图（peers 查询面；usage 四元组批次⑥统计页接入时再补）
#[derive(Clone)]
pub struct PeerDto {
    pub short_id: String,
    pub peer_id: String,
    /// out / in
    pub direction: String,
    pub via_relay: bool,
    pub sessions: Vec<SessionDto>,
    /// fixed-token / temp-token；None = 未登记授权
    pub grant: Option<String>,
    /// 对端协议能力集（AUTH 握手双向交换登记，PF v1.7；旧版本对端为空集）
    pub capabilities: Vec<String>,
}

/// 口令条目视图（token_list/temp_token_rotate 数据源；hash/role 不出绑定层——明文只在签发瞬间存在）
#[derive(Debug, Clone)]
pub struct TokenDto {
    pub id: String,
    pub name: String,
    /// 固定口令（批次③恒 false：用户自设固定口令属演示断层二，v1 首页仅临时口令）
    pub fixed: bool,
    /// 0 = 永久；否则 Unix 秒
    pub expires_at: u64,
    pub created_at: u64,
}

impl From<TokenRecord> for TokenDto {
    fn from(rec: TokenRecord) -> Self {
        Self {
            id: rec.id,
            name: rec.name,
            fixed: rec.fixed,
            expires_at: rec.expires_at,
            created_at: rec.created_at,
        }
    }
}

/// 临时口令签发结果（明文仅本次响应可见，重签/重启后不可再取）
#[derive(Debug, Clone)]
pub struct TokenCreated {
    pub token: TokenDto,
    pub plaintext: String,
}

impl From<&PeerView> for PeerDto {
    fn from(v: &PeerView) -> Self {
        Self {
            short_id: v.short_id.clone(),
            peer_id: v.peer_id.clone(),
            direction: v.direction.clone(),
            via_relay: v.via_relay,
            sessions: v.sessions.iter().map(session_dto).collect(),
            grant: v.grant.clone(),
            capabilities: v.capabilities.clone(),
        }
    }
}

fn session_dto(s: &SessionView) -> SessionDto {
    SessionDto {
        proto: s.proto.clone(),
        direction: s.direction.clone(),
        via_relay: s.via_relay,
        bytes_tx: s.bytes_tx,
        bytes_rx: s.bytes_rx,
    }
}

/// 基座事件（Dart 映射面，FR-BIND-04 消费面）：六变体与 NodeEvent 一一对应。
/// 上下线变体仅携带 peer_id——触发器原则：事件只驱动 Dart 侧重拉快照，不携带状态。
#[derive(Debug, Clone)]
pub enum NodeEventDto {
    PeerConnected {
        peer_id: String,
    },
    PeerDisconnected {
        peer_id: String,
    },
    /// 入站子流（协议名即转换器注册名）
    StreamInbound {
        peer_id: String,
        proto: String,
    },
    /// 协议违规（kind=错误段位，count=累计次数）
    Violation {
        peer_id: String,
        kind: String,
        count: u32,
    },
    /// 会话关闭（reason + 双向字节计量完整上抛，FR-SESS-06 审计口径）
    SessionClosed {
        peer_id: String,
        proto: String,
        reason: String,
        bytes_tx: u64,
        bytes_rx: u64,
    },
    /// 本机地址变化
    AddressChanged {
        addrs: Vec<String>,
    },
    /// AUTH 口令验证完成（PF v1.7：能力交换落账时点，触发上层重拉快照/授权树）
    PeerVerified {
        peer_id: String,
    },
}

impl From<NodeEvent> for NodeEventDto {
    fn from(ev: NodeEvent) -> Self {
        match ev {
            NodeEvent::PeerConnected(p) => Self::PeerConnected {
                peer_id: p.as_str().to_string(),
            },
            NodeEvent::PeerDisconnected(p) => Self::PeerDisconnected {
                peer_id: p.as_str().to_string(),
            },
            NodeEvent::StreamInbound { peer, proto } => Self::StreamInbound {
                peer_id: peer.as_str().to_string(),
                proto,
            },
            NodeEvent::Violation { peer, kind, count } => Self::Violation {
                peer_id: peer.as_str().to_string(),
                kind,
                count,
            },
            NodeEvent::SessionClosed {
                peer,
                proto,
                reason,
                bytes_tx,
                bytes_rx,
            } => Self::SessionClosed {
                peer_id: peer.as_str().to_string(),
                proto,
                reason,
                bytes_tx,
                bytes_rx,
            },
            NodeEvent::AddressChanged(addrs) => Self::AddressChanged { addrs },
            NodeEvent::PeerVerified(p) => Self::PeerVerified {
                peer_id: p.as_str().to_string(),
            },
        }
    }
}

/// 事件总线（批次②）：节点 mpsc 单消费 → broadcast 多订阅者分发。
/// lag 容错靠订阅方重拉全量快照兜底（触发器原则），Rust 侧只保证不炸不断流。
#[flutter_rust_bridge::frb(ignore)]
#[derive(Clone)]
pub struct EventBus {
    tx: tokio::sync::broadcast::Sender<NodeEvent>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _rx) = tokio::sync::broadcast::channel(capacity);
        Self { tx }
    }

    /// 新开一个订阅者（broadcast 语义：各自独立缓冲，互不影响）
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<NodeEvent> {
        self.tx.subscribe()
    }

    /// 发布事件（无订阅者时 send 返回 Err，忽略即可）
    pub fn publish(&self, event: NodeEvent) {
        let _ = self.tx.send(event);
    }
}

fn status_dto(s: &SharedState) -> StatusDto {
    StatusDto {
        peer_id: s.peer_id.clone(),
        quic_port: s.quic_port,
        tcp_port: s.tcp_port,
        connections_active: s.connections_active as u32,
        connections_via_relay: s.connections_via_relay as u32,
        sessions_active: s.sessions_active as u32,
        total_bytes_tx: s.total_bytes_tx,
        total_bytes_rx: s.total_bytes_rx,
        listen_addrs: s.listen_addrs.clone(),
    }
}

/// 取全局节点（未 init 时报错；chat/fs 拨号路径与测试共用）
/// （frb ignore：Arc<FabricNode> 不可跨 FFI，Dart 走顶层 api 函数；pub 供集成测试直接操作节点）
#[flutter_rust_bridge::frb(ignore)]
pub fn node() -> anyhow::Result<Arc<FabricNode>> {
    NODE.get()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("基座节点未初始化，请先调用 init"))
}

/// 按 short_id 反查对端拨号地址（connect phase1 同款轮询；对端拨入登记后可达）
pub(crate) async fn peer_addr_of(
    node: &Arc<FabricNode>,
    short_id: &str,
    timeout: Duration,
) -> anyhow::Result<String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        for (pid, addrs) in node.known_peers() {
            if short_id_of(&pid).as_deref() == Some(short_id) {
                if let Some(a) = addrs.first() {
                    return Ok(if a.contains("/p2p/") {
                        a.clone()
                    } else {
                        format!("{a}/p2p/{pid}")
                    });
                }
            }
        }
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!("未发现设备 {short_id}（known_peers 无匹配）");
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// 初始化基座节点（进程内自起，桌面端标准形态 R3）：data_dir 缺省 `~/.fabric`。
///
/// 凭据/授权/IPC 套接字全部跟随 data_dir，保证多实例（双实例联调）互不干扰；
/// 端口用基座缺省 4001 双栈。async：FabricNode::new 内部 tokio::spawn 需要
/// runtime 上下文，FRB async 函数运行在其托管 runtime 上（R2 验证点）。
pub async fn init(data_dir: Option<String>) -> anyhow::Result<InitInfo> {
    init_with_ports(data_dir, 4001, 4001).await
}

/// Rust 内部装配入口（冒烟测试用独立端口避开常驻 serve；FRB 忽略不生成）
#[flutter_rust_bridge::frb(ignore)]
pub async fn init_with_ports(
    data_dir: Option<String>,
    quic_port: u16,
    tcp_port: u16,
) -> anyhow::Result<InitInfo> {
    if NODE.get().is_some() {
        anyhow::bail!("基座节点已初始化，禁止重复 init");
    }
    let dir: PathBuf = data_dir
        .map(PathBuf::from)
        .unwrap_or_else(NodeConfig::default_fabric_dir);
    std::fs::create_dir_all(&dir)?;

    // 凭据/授权/IPC 全部收口 data_dir（与 serve 常驻进程隔离，R3）
    let cfg = NodeConfig {
        quic_port,
        tcp_port,
        key_file: Some(dir.join("ed25519.key")),
        allow_file: Some(dir.join("allow.toml")),
        ipc_sock: Some(dir.join("ipc.sock")),
        auth: AuthConfig {
            tokens_file: Some(dir.join("tokens.toml")),
        },
        // 组角色恒开（批次⑤ AC-4）：桌面节点 = 应用内常驻节点，天然承载组管理员
        // （空池仅管理员首条；组口令记录存在 = 已创建，plan R1 核实结论）
        group: GroupConfig {
            enabled: true,
            pool_file: Some(dir.join("group_pool.toml")),
        },
        // 加入的组恢复：group_peers.toml → targets（add_credential 内存态重启重建）
        peers: group_peers_load_from(&dir)
            .into_iter()
            .map(|r| PeerSection { id: r.id, addr: r.addr, token: r.token, name: r.name })
            .collect(),
        // mDNS 开启：设备代码 id = 唯一对接凭证、不限局域网（requirement §11 2.7，设计之初原则）；
        // v1 实现同网段 mDNS 自动发现，跨网段 rendezvous 属后续批次
        mdns: true,
        ..NodeConfig::default()
    };

    let _ = FABRIC_DIR.set(dir);

    // 接收目录管线（决议 2）：外部已设置（测试/设置页）则保留，否则默认 ~/Downloads/Swallowdesk
    crate::files::init_recv_dir(crate::files::default_recv_dir());

    // gate=None → 基座缺省 AuthAllowGate（口令 + allow 准入语义）；
    // 上层应用转换器注册（plan 批次②步骤3）：chat/fs 绑定包装配进应用注册表
    let mut registry = Registry::new();
    crate::chat::init_state(Arc::new(crate::chat::ChatConverter::new()), &mut registry)?;
    crate::files::init_state(Arc::new(crate::files::FsConverter::new()), &mut registry)?;
    crate::cast::init_state(&mut registry)?;
    let (node, mut event_rx) = FabricNode::new(cfg, None, registry)
        .map_err(|e| anyhow::anyhow!("基座节点装配失败: {e}"))?;

    // 批次②事件源接线：mpsc 单消费 → broadcast 多订阅者分发（替换批次①临时丢弃循环）
    let bus = EventBus::new(256);
    let _ = EVENT_BUS.set(bus.clone());
    tokio::spawn(async move {
        while let Some(ev) = event_rx.recv().await {
            bus.publish(ev);
        }
    });

    let peer_id = node.peer_id();
    let short = short_id_of(&peer_id).unwrap_or_default();
    let info = InitInfo {
        peer_id,
        short_id: short.clone(),
        quic_port,
        tcp_port,
    };

    let _ = NODE.set(node);
    let _ = SHORT_ID.set(short);
    Ok(info)
}

/// 事件流（批次②步骤1，AC-6）：订阅全局事件总线，经 FRB 流推给 Dart。
/// 每次调用独立订阅；lag 时跳过错失消息（Dart 侧订阅后立即拉全量快照兜底，
/// 触发器原则）；总线关闭（进程退出）才结束转发线程。
pub fn subscribe_events(
    sink: crate::frb_generated::StreamSink<NodeEventDto>,
) -> anyhow::Result<()> {
    let bus = EVENT_BUS
        .get()
        .ok_or_else(|| anyhow::anyhow!("基座节点未初始化，请先调用 init"))?;
    let mut rx = bus.subscribe();
    // 独立 OS 线程阻塞接收：不占 tokio runtime；sink.add 同步送 Dart port，
    // Dart 流关闭后 add 返回 Err，忽略即可（线程随总线关闭自然退出）
    std::thread::spawn(move || loop {
        match rx.blocking_recv() {
            Ok(ev) => {
                let _ = sink.add(NodeEventDto::from(ev));
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    });
    Ok(())
}

/// 本机设备代码（SHA-256 前 16 hex；未 init 返回空串）
pub fn short_id() -> String {
    SHORT_ID.get().cloned().unwrap_or_default()
}

/// 本机完整 PeerId（未 init 返回空串）
pub fn peer_id() -> String {
    NODE.get().map(|n| n.peer_id()).unwrap_or_default()
}

/// 运行态快照（status 面板数据源）
pub fn status() -> anyhow::Result<StatusDto> {
    Ok(status_dto(&node()?.state()))
}

/// 对端连接视图（传输页设备列表数据源）
pub fn peers() -> anyhow::Result<Vec<PeerDto>> {
    Ok(node()?.peers_snapshot().iter().map(PeerDto::from).collect())
}

/// 轮换临时口令（批次③步骤1，首页「刷新口令」与启动签发共用）：
/// 撤销全部旧临时口令 + 签发新口令。已准入设备（allow 登记）不受影响；
/// 新设备须凭新口令 AUTH。明文仅本次返回（TokenStore 只存 hash）。
pub fn temp_token_rotate(name: String, expires_secs: u32) -> anyhow::Result<TokenCreated> {
    let node = node()?;
    for old in node.token_list().iter().filter(|t| !t.fixed) {
        node.token_revoke(&old.id).map_err(|e| anyhow::anyhow!(e))?;
    }
    let (rec, plain) = node
        .token_create(&name, expires_secs as u64)
        .map_err(|e| anyhow::anyhow!(e))?;
    Ok(TokenCreated {
        token: rec.into(),
        plaintext: plain,
    })
}

/// 口令条目清单（不含哈希与明文）
pub fn token_list() -> anyhow::Result<Vec<TokenDto>> {
    Ok(node()?.token_list().into_iter().map(TokenDto::from).collect())
}

/// 撤销口令（撤销不存在 id 返回 false）
pub fn token_revoke(id: String) -> anyhow::Result<bool> {
    node()?.token_revoke(&id).map_err(|e| anyhow::anyhow!(e))
}

/// 凭设备代码 + 对端口令发起 AUTH 连接（批次③步骤2 / spec AC-2；v1 发现驱动口径）。
///
/// 一步式：mDNS 发现等待（known_peers 中 short_id 命中即得对端地址；2026-12-01 用户
/// 决策移除地址输入——设备代码 id 为唯一对接凭证、不限局域网，requirement §11 2.7；
/// v1 实现同网段 mDNS 发现，跨网段 rendezvous 属后续批次）→ 登记出站凭据（short_id
/// 索引）→ dial →
/// 等待 AUTH 验证。出站验证由基座自动发起（ConnectionEstablished → run_auth_client，
/// 凭据按对端短 id 命中才发起）。断连事实走事件总线订阅（口令错时对端验证失败快速
/// 断连，Connected 可能一闪而过，轮询 peer_state 会错过瞬态——auth_flow
/// TC-F-AUTH-02 同口径）。
/// 错误段位：AUTH-001 = 口令被拒（对端验证失败断连）；NET-001 = 同网段未发现 /
/// 对端不可达 / 超时。成功返回对端完整 PeerId（recents 记录与联调断言用）。
pub async fn connect(short_id: String, token: String, timeout_secs: u32) -> anyhow::Result<String> {
    let node = node()?;
    let bus = EVENT_BUS
        .get()
        .ok_or_else(|| anyhow::anyhow!("基座节点未初始化，请先调用 init"))?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs as u64);

    // 阶段 1：mDNS 发现等待——known_peers（发现即登记 PeerId→地址）按 short_id 反查。
    // short_id 是 PeerId 单向哈希无法反推，依赖发现事件回填映射；100ms 轮询至 deadline。
    let (peer, addr) = tokio::time::timeout_at(deadline, async {
        loop {
            for (pid, addrs) in node.known_peers() {
                if short_id_of(&pid).as_deref() == Some(short_id.as_str()) {
                    if let Some(a) = addrs.first() {
                        return (pid, a.clone());
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(|_| {
        anyhow::anyhow!("NET-001 同网段未发现设备 {short_id}（对端未运行或不在同一网络）")
    })?;

    // 阶段 2：登记凭据 + 拨号 + 等待 AUTH 验证（deadline 与阶段 1 共享，发现耗时计入总窗）
    let full_addr = if addr.contains("/p2p/") {
        addr
    } else {
        format!("{addr}/p2p/{peer}")
    };
    node.add_credential(&short_id, &full_addr, &token, "swallowdesk");
    node.dial(&full_addr)
        .await
        .map_err(|e| anyhow::anyhow!("NET-001 拨号失败: {e}"))?;

    let mut rx = bus.subscribe();
    let mut saw_connected = false;
    loop {
        if node.is_verified(&peer) {
            return Ok(peer);
        }
        // 事件驱动断连事实 + 50ms 轮询兜底（Lagged 漏事件时仍能凭超时退出）
        tokio::select! {
            ev = rx.recv() => match ev {
                Ok(NodeEvent::PeerConnected(p)) if p.as_str() == peer => saw_connected = true,
                Ok(NodeEvent::PeerDisconnected(p)) if p.as_str() == peer => anyhow::bail!(
                    "AUTH-001 口令验证未通过，对端断开了连接（口令错误或凭据失效）"
                ),
                _ => {}
            },
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                if tokio::time::Instant::now() >= deadline {
                    if saw_connected {
                        anyhow::bail!("NET-001 口令验证等待超时（对端未完成准入）");
                    }
                    anyhow::bail!("NET-001 等待对端建连超时（对端离线或地址不可达）");
                }
            }
        }
    }
}

// ===== 设备页绑定面（批次④ AC-3）：allow 树映射 + 动作 =====

/// 设备页源端树节点：proto×target 分组 + 每对端子行（AllowEntry 双 TTL 直传，剩余由展示层换算）
#[derive(Clone)]
pub struct ShareDto {
    pub proto: String,
    pub target: String,
    /// 共享到期 Unix 秒；None = 不过期（组内取最早非空，保守展示）
    pub share_expires_at: Option<u64>,
    pub children: Vec<ShareChildDto>,
}

/// 源端子行：一个对端在我方 (proto, target) 共享上的一条授权
#[derive(Clone)]
pub struct ShareChildDto {
    /// 完整 PeerId（续期/回收动作参数）
    pub peer_id: String,
    /// 设备代码（快照解析；离线对端回退 sha 派生）
    pub short_id: String,
    /// 使用有效期（秒，自首用起）；None = 未设置（剩余倒计时为运行态，不暴露）
    pub usage_ttl: Option<u64>,
    /// 该端对我方资源的累计使用次数（peer_summary as_source，按端聚合口径）
    pub used: u64,
}

/// 设备页消费端树节点：我连接的设备 → 该端资源在本端的记账事实
#[derive(Clone)]
pub struct GrantDto {
    pub peer_id: String,
    pub short_id: String,
    /// fixed-token / temp-token；None = 未登记授权
    pub grant: Option<String>,
    pub children: Vec<GrantChildDto>,
}

/// 消费端子行：按 proto 聚合的本端用量（跨 target 求和）
#[derive(Clone)]
pub struct GrantChildDto {
    pub proto: String,
    /// 本端使用该端资源的次数
    pub used: u64,
    /// 最近一次使用（Unix 秒）
    pub last_at: u64,
}

/// 源端树映射纯函数：分组 + 子行解析 + 通配扩展 + 记账事实。
/// - 分组键 = (proto, target)，保持登记序；组内到期取最早非空（保守展示）；
/// - 通配条目（peer="*"，组授权）扩展为快照内全部对端；
/// - 离线对端 short_id 回退 sha 派生；被用次数接快照 as_source 四元组。
#[flutter_rust_bridge::frb(ignore)]
pub fn shares_tree(entries: &[AllowEntry], peers: &[PeerView]) -> Vec<ShareDto> {
    // 分组阶段：保持登记序建组，组内到期取最早非空
    let mut groups: Vec<ShareDto> = Vec::new();
    for e in entries {
        match groups
            .iter_mut()
            .find(|g| g.proto == e.proto && g.target == e.target)
        {
            Some(g) => g.share_expires_at = min_opt(g.share_expires_at, e.share_expires_at),
            None => groups.push(ShareDto {
                proto: e.proto.clone(),
                target: e.target.clone(),
                share_expires_at: e.share_expires_at,
                children: Vec::new(),
            }),
        }
    }
    // 子行装配阶段：具体条目逐端一行；通配条目扩展为快照全部对端
    for e in entries {
        let group = groups
            .iter_mut()
            .find(|g| g.proto == e.proto && g.target == e.target)
            .expect("分组阶段已建组");
        if e.peer == "*" {
            for p in peers {
                group.children.push(ShareChildDto {
                    peer_id: p.peer_id.clone(),
                    short_id: p.short_id.clone(),
                    usage_ttl: e.usage_ttl,
                    used: src_used_of(p),
                });
            }
        } else if !group.children.iter().any(|c| c.peer_id == e.peer) {
            group.children.push(ShareChildDto {
                peer_id: e.peer.clone(),
                short_id: short_of(&e.peer, peers),
                usage_ttl: e.usage_ttl,
                used: peers
                    .iter()
                    .find(|p| p.peer_id == e.peer)
                    .map(src_used_of)
                    .unwrap_or(0),
            });
        }
    }
    groups
}

/// 消费端树映射纯函数：列全部连接的对端（in/out 均列——反向拨入的共享端同样需要动作入口）；
/// 子行 = 对端协议能力驱动（AUTH 握手双向交换，PF v1.7）+ 本端记账事实 merge：
/// 能力行缺省 used=0/last_at=0（真实事实非造数据——修复"首次使用前无记账即无入口"死锁）；
/// 记账有但能力无（旧版本对端无 capabilities 上报）→ 回退记账行（向后兼容）。
/// 对端授权清单本体 v1 不可读（无远端 allow 读取协议），能力集即对端注册事实。
#[flutter_rust_bridge::frb(ignore)]
pub fn grants_tree(peers: &[PeerView], consumer_usage: &[GroupUsageAgg]) -> Vec<GrantDto> {
    peers
        .iter()
        .map(|p| {
            let mut children: Vec<GrantChildDto> = Vec::new();
            // 能力行：对端 AUTH 上报的注册协议集（used=0 = 尚未使用的事实）
            for proto in &p.capabilities {
                if children.iter().any(|c| &c.proto == proto) {
                    continue;
                }
                children.push(GrantChildDto { proto: proto.clone(), used: 0, last_at: 0 });
            }
            // 记账 merge：used 求和 / last_at 取最近；无能力行的记账为旧对端回退路径
            for a in consumer_usage.iter().filter(|a| a.owner == p.peer_id) {
                match children.iter_mut().find(|c| c.proto == a.proto) {
                    Some(c) => {
                        c.used += a.count;
                        c.last_at = c.last_at.max(a.last_at);
                    }
                    None => children.push(GrantChildDto {
                        proto: a.proto.clone(),
                        used: a.count,
                        last_at: a.last_at,
                    }),
                }
            }
            children.sort_by(|x, y| x.proto.cmp(&y.proto));
            GrantDto {
                peer_id: p.peer_id.clone(),
                short_id: p.short_id.clone(),
                grant: p.grant.clone(),
                children,
            }
        })
        .collect()
}

fn min_opt(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x @ Some(_), None) => x,
        (None, y) => y,
    }
}

fn src_used_of(p: &PeerView) -> u64 {
    p.usage.as_ref().map(|u| u.as_source.count).unwrap_or(0)
}

/// 对端 short id：快照直取；非快照对端走 sha 派生；解析失败（非法 PeerId，
/// 运行态条目均为真实 PeerId，仅 CLI 手输异常触达）回退原串前 16 位作展示占位
fn short_of(peer: &str, peers: &[PeerView]) -> String {
    peers
        .iter()
        .find(|p| p.peer_id == peer)
        .map(|p| p.short_id.clone())
        .or_else(|| short_id_of(peer))
        .unwrap_or_else(|| peer.chars().take(16).collect())
}

/// 源端树（设备页「我的设备」tab）：allow.toml 重读后映射（CLI 直写文件即时可见）
pub async fn allow_entries() -> anyhow::Result<Vec<ShareDto>> {
    let node = node()?;
    let entries = node.allow_entries();
    let peers = node.peers_snapshot();
    Ok(shares_tree(&entries, &peers))
}

/// 消费端树（设备页「连接设备」tab）：快照 out 方向对端 + 本端消费记账视图
pub async fn grants() -> anyhow::Result<Vec<GrantDto>> {
    let node = node()?;
    let peers = node.peers_snapshot();
    let consumer = node.usage_views().1;
    Ok(grants_tree(&peers, &consumer))
}

/// 添加权限：peer×proto×target + 双 TTL（秒；0 = 不过期不设置），与 CLI allow add 同落盘路径
pub async fn allow_add(
    peer_id: String,
    proto: String,
    target: String,
    usage_ttl_secs: u64,
    share_ttl_secs: u64,
) -> anyhow::Result<()> {
    let node = node()?;
    node.allow_add(&peer_id, &proto, &target, usage_ttl_secs, share_ttl_secs)
        .map_err(|e| anyhow::anyhow!("AUTH-002 allow 登记失败: {e}"))
}

/// 续期：重置该消费端匹配条目的使用墙钟（0 命中 = 无匹配条目）
pub async fn allow_renew(peer_id: String, proto: String, target: String) -> anyhow::Result<()> {
    let node = node()?;
    if node.allow_renew(&peer_id, &proto, &target) == 0 {
        anyhow::bail!("AUTH-002 无匹配 allow 条目，续期未执行");
    }
    Ok(())
}

/// 回收：精确匹配移除；peer_id="*" 时同组跨端下线（设备页一级行回收）
pub async fn allow_revoke(peer_id: String, proto: String, target: String) -> anyhow::Result<()> {
    let node = node()?;
    if node.allow_revoke(&peer_id, &proto, &target) == 0 {
        anyhow::bail!("AUTH-002 无匹配 allow 条目，回收未执行");
    }
    Ok(())
}

// ===== 统计域（批次⑥ AC-5）：四元组双视图（FR-STAT-03/04） =====
//
// 记账事实 = GroupUsageAgg{owner,consumer,proto,target} × 四元组{count,bytes,secs,last_at}；
// 统计页展示口径 = proto 维度跨 target 求和（count/bytes/secs 可加，last_at 取 max），
// UI 特化字段（页数/文件数）无基座承载适配为四元组（R4 不造数据）。

/// 四元组（FR-STAT-03 最小集：次数/字节/时长/最近一次）
#[derive(Clone)]
pub struct UsageQuadDto {
    pub count: u64,
    pub bytes: u64,
    /// 累计时长（秒）
    pub secs: u64,
    /// 最近一次使用（Unix 秒）
    pub last_at: u64,
}

/// 单对端双向用量汇总（usage_peer_summary）
#[derive(Clone)]
pub struct PeerUsageDto {
    /// 源端视角：本机开放给该端的资源被用量
    pub as_source: UsageQuadDto,
    /// 消费端视角：本机使用该端资源的用量
    pub as_consumer: UsageQuadDto,
}

/// 源端统计——单权限（proto 聚合）行（「我的统计」占比表 + 谁在使用明细卡）
#[derive(Clone)]
pub struct OutStatDto {
    pub proto: String,
    /// 使用设备数（distinct consumer）
    pub peers: u32,
    pub count: u64,
    pub bytes: u64,
    pub secs: u64,
    pub last_at: u64,
    /// 谁在使用明细（consumer 维度四元组）
    pub users: Vec<UsageUserDto>,
}

/// 源端明细行：一个消费端在该权限上的用量
#[derive(Clone)]
pub struct UsageUserDto {
    pub peer_id: String,
    pub short_id: String,
    pub count: u64,
    pub bytes: u64,
    pub secs: u64,
    pub last_at: u64,
}

/// 消费端统计——单设备（owner 聚合）卡（「使用统计」按设备聚合）
#[derive(Clone)]
pub struct UseStatDto {
    pub peer_id: String,
    pub short_id: String,
    pub count: u64,
    pub bytes: u64,
    pub secs: u64,
    pub last_at: u64,
    /// 按权限（proto 聚合）行
    pub rows: Vec<UseRowDto>,
}

/// 消费端行：本端使用某权限的用量
#[derive(Clone)]
pub struct UseRowDto {
    pub proto: String,
    pub count: u64,
    pub bytes: u64,
    pub secs: u64,
    pub last_at: u64,
}

/// 源端统计树映射纯函数：proto 维度建组（跨 target 求和、last_at 取 max）→
/// consumer 维度「谁在使用」明细（次数降序 + 短 id 快照解析）。proto 字典序稳定输出。
#[flutter_rust_bridge::frb(ignore)]
pub fn out_stats_tree(source: &[GroupUsageAgg], peers: &[PeerView]) -> Vec<OutStatDto> {
    // 阶段 1：proto 建组 + 四元组求和
    let mut out: Vec<OutStatDto> = Vec::new();
    for a in source {
        match out.iter_mut().find(|o| o.proto == a.proto) {
            Some(o) => {
                o.count += a.count;
                o.bytes += a.bytes;
                o.secs += a.secs;
                o.last_at = o.last_at.max(a.last_at);
            }
            None => out.push(OutStatDto {
                proto: a.proto.clone(),
                peers: 0,
                count: a.count,
                bytes: a.bytes,
                secs: a.secs,
                last_at: a.last_at,
                users: Vec::new(),
            }),
        }
    }
    // 阶段 2：同 proto 下 consumer 明细（跨 target 再求和）+ 次数降序
    for o in &mut out {
        let mut users: Vec<UsageUserDto> = Vec::new();
        for a in source.iter().filter(|a| a.proto == o.proto) {
            match users.iter_mut().find(|u| u.peer_id == a.consumer) {
                Some(u) => {
                    u.count += a.count;
                    u.bytes += a.bytes;
                    u.secs += a.secs;
                    u.last_at = u.last_at.max(a.last_at);
                }
                None => users.push(UsageUserDto {
                    peer_id: a.consumer.clone(),
                    short_id: short_of(&a.consumer, peers),
                    count: a.count,
                    bytes: a.bytes,
                    secs: a.secs,
                    last_at: a.last_at,
                }),
            }
        }
        users.sort_by(|x, y| y.count.cmp(&x.count).then(x.peer_id.cmp(&y.peer_id)));
        o.peers = users.len() as u32;
        o.users = users;
    }
    out.sort_by(|x, y| x.proto.cmp(&y.proto));
    out
}

/// 消费端统计树映射纯函数：owner 维度建卡（四元组求和）→ proto 维度行
/// （跨 target 求和）；行/卡按次数降序。
#[flutter_rust_bridge::frb(ignore)]
pub fn use_stats_tree(consumer: &[GroupUsageAgg], peers: &[PeerView]) -> Vec<UseStatDto> {
    // 阶段 1：owner 建卡 + 四元组求和
    let mut out: Vec<UseStatDto> = Vec::new();
    for a in consumer {
        match out.iter_mut().find(|s| s.peer_id == a.owner) {
            Some(s) => {
                s.count += a.count;
                s.bytes += a.bytes;
                s.secs += a.secs;
                s.last_at = s.last_at.max(a.last_at);
            }
            None => out.push(UseStatDto {
                peer_id: a.owner.clone(),
                short_id: short_of(&a.owner, peers),
                count: a.count,
                bytes: a.bytes,
                secs: a.secs,
                last_at: a.last_at,
                rows: Vec::new(),
            }),
        }
    }
    // 阶段 2：卡内 proto 行（跨 target 求和）+ 次数降序
    for s in &mut out {
        let mut rows: Vec<UseRowDto> = Vec::new();
        for a in consumer.iter().filter(|a| a.owner == s.peer_id) {
            match rows.iter_mut().find(|r| r.proto == a.proto) {
                Some(r) => {
                    r.count += a.count;
                    r.bytes += a.bytes;
                    r.secs += a.secs;
                    r.last_at = r.last_at.max(a.last_at);
                }
                None => rows.push(UseRowDto {
                    proto: a.proto.clone(),
                    count: a.count,
                    bytes: a.bytes,
                    secs: a.secs,
                    last_at: a.last_at,
                }),
            }
        }
        rows.sort_by(|x, y| y.count.cmp(&x.count).then(x.proto.cmp(&y.proto)));
        s.rows = rows;
    }
    out.sort_by(|x, y| y.count.cmp(&x.count).then(x.peer_id.cmp(&y.peer_id)));
    out
}

/// UsageQuad → DTO 转换
fn quad_dto(q: &fabric::UsageQuad) -> UsageQuadDto {
    UsageQuadDto { count: q.count, bytes: q.bytes, secs: q.secs, last_at: q.last_at }
}

/// 源端统计视图（统计页「我的统计」AC-5）：我开通出去的权限被用量
pub async fn usage_out_stats() -> anyhow::Result<Vec<OutStatDto>> {
    let node = node()?;
    let (source, _) = node.usage_views();
    let peers = node.peers_snapshot();
    Ok(out_stats_tree(&source, &peers))
}

/// 消费端统计视图（统计页「使用统计」AC-5）：我使用别人的用量（按设备聚合）
pub async fn usage_use_stats() -> anyhow::Result<Vec<UseStatDto>> {
    let node = node()?;
    let (_, consumer) = node.usage_views();
    let peers = node.peers_snapshot();
    Ok(use_stats_tree(&consumer, &peers))
}

/// 单对端双向用量汇总（源端视角 as_source / 消费端视角 as_consumer，四元组×2）
pub async fn usage_peer_summary(peer_id: String) -> anyhow::Result<PeerUsageDto> {
    let node = node()?;
    let s = node.usage_peer_summary(&peer_id);
    Ok(PeerUsageDto {
        as_source: quad_dto(&s.as_source),
        as_consumer: quad_dto(&s.as_consumer),
    })
}


// ===== 分组域（批次⑤ AC-4）：G 面权威视图 + 成员面快照/动作 =====
//
// 组承载（plan R1 核实结论）：组角色 = NodeConfig.group.enabled（节点构造时定型），
// 桌面节点 init 恒以 G 角色起（空池仅管理员首条；组口令记录存在 = 已创建）；
// 「创建分组」= 签发组口令（固定 id "group"，明文一次性）+ 组 id = 本端短 id；
// 成员动作走 client 函数（group_snapshot/register/revoke/leave，fabric:: 全路径
// 调用避免与本模块同名 API 冲突），需与 G 已认证连接。

/// 加入的组条目（data_dir/group_peers.toml，[[peer]] 同 fabric.toml 格式；
/// add_credential 仅内存 upsert → init 重载 targets + 成员动作定位 G 地址/口令）
#[flutter_rust_bridge::frb(ignore)]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct GroupPeerRec {
    /// 组 id = G 短 id
    id: String,
    /// G multiaddr（含 /p2p/ 段）
    addr: String,
    /// 组口令明文（本端持有端只存明文，同 [[peer]] 口径）
    token: String,
    name: String,
}

#[flutter_rust_bridge::frb(ignore)]
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct GroupPeerFile {
    peer: Vec<GroupPeerRec>,
}

/// 读取加入的组条目（显式 dir 版：init 装配期用）
#[flutter_rust_bridge::frb(ignore)]
fn group_peers_load_from(dir: &std::path::Path) -> Vec<GroupPeerRec> {
    std::fs::read_to_string(dir.join("group_peers.toml"))
        .ok()
        .and_then(|raw| toml::from_str::<GroupPeerFile>(&raw).ok())
        .map(|f| f.peer)
        .unwrap_or_default()
}

/// 读取加入的组条目（运行期；文件缺失/损坏 = 空清单，不阻断其余组域功能）
fn group_peers_load() -> Vec<GroupPeerRec> {
    FABRIC_DIR
        .get()
        .map(|d| group_peers_load_from(d))
        .unwrap_or_default()
}

/// 写回加入的组条目（unix 0600，与 tokens.toml / fabric.toml 明文口径一致）
fn group_peers_save(recs: &[GroupPeerRec]) -> anyhow::Result<()> {
    let dir = FABRIC_DIR
        .get()
        .ok_or_else(|| anyhow::anyhow!("基座节点未初始化，请先调用 init"))?;
    let path = dir.join("group_peers.toml");
    std::fs::write(&path, toml::to_string_pretty(&GroupPeerFile { peer: recs.to_vec() })?)?;
    // 0600 收紧仅 unix 可表达；Windows 无 mode 语义（ACL 体系不同，由用户 profile 目录保护）
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// 组成员视图（成员表条目；基座无名字概念，展示层用短 id）
#[derive(Clone)]
pub struct GroupMemberDto {
    pub peer_id: String,
    pub short_id: String,
    /// admin / member
    pub role: String,
    /// 加入时间（Unix 秒）
    pub joined_at: u64,
}

/// 组权限池条目视图（owner×proto×target×双有效期）
#[derive(Clone)]
pub struct GroupEntryDto {
    /// 登记方完整 PeerId（== 本端 peer_id 即「我共享的」）
    pub owner: String,
    /// 登记方短 id（展示）
    pub owner_short: String,
    pub proto: String,
    pub target: String,
    /// 使用有效期秒（0 = 不过期，7.4 口径）
    pub usage_ttl_secs: u64,
    /// 共享有效期秒（0 = 不过期）
    pub share_ttl_secs: u64,
    /// 登记时间（Unix 秒）
    pub registered_at: u64,
    /// 共享到期 Unix 秒（0 = 不过期，GroupEntry 原口径）
    pub share_expires_at: u64,
}

/// 组视图（G 面权威视图 / 成员面快照统一形态；组名基座无承载，展示层用组 id）
#[derive(Clone)]
pub struct GroupViewDto {
    /// 组 id = G 节点短 id
    pub id: String,
    /// 本端在组内角色：admin / member
    pub role: String,
    pub revision: u64,
    pub members: Vec<GroupMemberDto>,
    pub entries: Vec<GroupEntryDto>,
}

/// 成员表映射（G 面与成员面共用；角色位 → admin/member 字符串）
#[flutter_rust_bridge::frb(ignore)]
pub fn group_members_dto(members: &[GroupMember]) -> Vec<GroupMemberDto> {
    members
        .iter()
        .map(|m| GroupMemberDto {
            peer_id: m.peer_id.clone(),
            short_id: m.short_id.clone(),
            role: match m.role {
                GroupRole::Admin => "admin".into(),
                GroupRole::Member => "member".into(),
            },
            joined_at: m.joined_at,
        })
        .collect()
}

/// 池条目映射（owner 短 id 经快照/sha 派生；「我共享的」由展示层比对 owner == peer_id()）
#[flutter_rust_bridge::frb(ignore)]
pub fn group_entries_dto(entries: &[GroupEntry], peers: &[PeerView]) -> Vec<GroupEntryDto> {
    entries
        .iter()
        .map(|e| GroupEntryDto {
            owner: e.owner.clone(),
            owner_short: short_of(&e.owner, peers),
            proto: e.proto.clone(),
            target: e.target.clone(),
            usage_ttl_secs: e.usage_ttl_secs,
            share_ttl_secs: e.share_ttl_secs,
            registered_at: e.registered_at,
            share_expires_at: e.share_expires_at,
        })
        .collect()
}

/// multiaddr /p2p/ 段解析（身份载体段；组地址必须含身份段）
#[flutter_rust_bridge::frb(ignore)]
pub fn peer_id_of_addr(addr: &str) -> anyhow::Result<String> {
    if !addr.contains("/p2p/") {
        anyhow::bail!("GROUP-001 地址缺少 /p2p/ 身份段: {addr}");
    }
    let seg = addr.rsplit("/p2p/").next().unwrap_or_default();
    if seg.is_empty() || seg.contains('/') {
        anyhow::bail!("GROUP-001 地址 /p2p/ 段非法: {addr}");
    }
    Ok(seg.to_string())
}

/// 「创建分组」判定：组口令记录存在（cli issue_group_token 同口径）
pub fn group_created() -> anyhow::Result<bool> {
    Ok(node()?.group_created())
}

/// 创建分组（签发组口令，明文一次性；已创建报错——轮换走 group_rotate）
pub fn group_create() -> anyhow::Result<TokenCreated> {
    let node = node()?;
    let (rec, plain) = node
        .group_token_issue()
        .map_err(|e| anyhow::anyhow!("GROUP-001 {e}"))?;
    Ok(TokenCreated { token: rec.into(), plaintext: plain })
}

/// 组口令轮换（管理员；新明文一次性；基座断开全部成员连接并复位组认证态，4.7.2）
pub fn group_rotate() -> anyhow::Result<TokenCreated> {
    let node = node()?;
    let plain = node.group_rotate().map_err(|e| anyhow::anyhow!("GROUP-003 {e}"))?;
    let rec = node
        .token_list()
        .into_iter()
        .find(|t| t.id == "group")
        .ok_or_else(|| anyhow::anyhow!("GROUP-003 轮换后组口令记录缺失"))?;
    Ok(TokenCreated { token: rec.into(), plaintext: plain })
}

/// 我的组视图（G 面权威视图；未创建组 = 仅管理员首条 + 空池，UI 以 group_created 决定展示）
pub fn group_my_view() -> anyhow::Result<GroupViewDto> {
    let node = node()?;
    let (rev, members, entries) = node.group_view();
    let peers = node.peers_snapshot();
    Ok(GroupViewDto {
        id: short_id(),
        role: "admin".into(),
        revision: rev,
        members: group_members_dto(&members),
        entries: group_entries_dto(&entries, &peers),
    })
}

/// 成员动作前置：确保与 G 已认证连接（已认证短路；重复拨号属正常竞态，Err 忽略）
async fn ensure_member_conn(node: &FabricNode, g_addr: &str, timeout_secs: u64) -> anyhow::Result<()> {
    let pid = peer_id_of_addr(g_addr)?;
    if node.is_verified(&pid) {
        return Ok(());
    }
    let _ = node.dial(g_addr).await;
    node.wait_verified(&pid, Duration::from_secs(timeout_secs))
        .await
        .map_err(|e| anyhow::anyhow!("GROUP-001 与组管理员认证未完成（对端离线或口令失效）: {e}"))
}

/// 成员面快照拉取（需与 G 已认证；G 离线 → Err 透传由调用方决定展示）
async fn member_snapshot(node: &FabricNode, g_addr: &str) -> anyhow::Result<GroupViewDto> {
    let pid = peer_id_of_addr(g_addr)?;
    let snap = fabric::group_snapshot(node, g_addr).await.map_err(anyhow::Error::msg)?;
    Ok(GroupViewDto {
        id: short_id_of(&pid).unwrap_or_default(),
        role: "member".into(),
        revision: snap.revision,
        members: group_members_dto(&snap.members),
        entries: group_entries_dto(&snap.entries, &node.peers_snapshot()),
    })
}

/// 入组（成员）：addr 须含 /p2p/ 段 → 凭据登记 + group_peers.toml 落盘（幂等 upsert）
/// → dial → AUTH（通过即自动入组 4.7.3）→ 快照返回（组 id = G 短 id）
/// 入组（成员面）：凭组口令 + G 地址 → AUTH 通过自动入组（4.7.3）→ 快照。
/// addr 为空走发现驱动（connect 阶段1 同款：组短 id 反查 known_peers，UI 凭组 id 入组）；
/// 显式地址直拨（双实例联调）。成功后条目落盘 group_peers.toml（重启重连）。
pub async fn group_join(
    group_id: String,
    addr: String,
    token: String,
    timeout_secs: u32,
) -> anyhow::Result<GroupViewDto> {
    let node = node()?;
    let addr = if addr.is_empty() {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs as u64);
        let found = tokio::time::timeout_at(deadline, async {
            loop {
                for (pid, addrs) in node.known_peers() {
                    if short_id_of(&pid).as_deref() == Some(group_id.as_str()) {
                        if let Some(a) = addrs.first() {
                            return (pid, a.clone());
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .map_err(|_| {
            anyhow::anyhow!("NET-001 同网段未发现组 {group_id}（G 节点未运行或不在同一网络）")
        })?;
        let (peer, a) = found;
        if a.contains("/p2p/") { a } else { format!("{a}/p2p/{peer}") }
    } else {
        addr
    };
    let pid = peer_id_of_addr(&addr)?;
    let g_short = short_id_of(&pid)
        .ok_or_else(|| anyhow::anyhow!("GROUP-001 组地址身份解析失败"))?;
    node.add_credential(&g_short, &addr, &token, "group");
    node.dial(&addr)
        .await
        .map_err(|e| anyhow::anyhow!("GROUP-001 拨号失败: {e}"))?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs as u64);
    while tokio::time::Instant::now() < deadline {
        if node.is_verified(&pid) {
            let mut recs = group_peers_load();
            let rec = GroupPeerRec { id: g_short, addr: addr.clone(), token, name: "group".into() };
            match recs.iter_mut().find(|r| r.id == rec.id) {
                Some(r) => *r = rec,
                None => recs.push(rec),
            }
            group_peers_save(&recs)?;
            return member_snapshot(&node, &addr).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    anyhow::bail!("GROUP-001 入组认证未完成（口令错误或对端离线）")
}

/// 加入的组视图清单：每条目惰性重连后实时拉快照（G 不可达 → None，R4 不造数据）
pub async fn group_joined_views() -> anyhow::Result<Vec<(String, Option<GroupViewDto>)>> {
    let node = node()?;
    let recs = group_peers_load();
    let mut futs = Vec::with_capacity(recs.len());
    for rec in recs {
        let node = node.clone();
        futs.push(tokio::spawn(async move {
            let view = match ensure_member_conn(&node, &rec.addr, 5).await {
                Ok(()) => member_snapshot(&node, &rec.addr).await.ok(),
                Err(_) => None,
            };
            (rec.id, view)
        }));
    }
    let mut out = Vec::with_capacity(futs.len());
    for f in futs {
        out.push(f.await.map_err(|e| anyhow::anyhow!("组视图任务失败: {e}"))?);
    }
    Ok(out)
}

/// 组池登记（自己的组 = G 本机权威动作；加入的组 = 成员面 group_register 自报 owner）。
/// 双 TTL 秒（0 = 不过期，7.4 口径）；同 owner×proto×target 幂等覆盖（revision 递增）
pub async fn group_grant(
    group_id: String,
    proto: String,
    target: String,
    usage_ttl_secs: u64,
    share_ttl_secs: u64,
) -> anyhow::Result<u64> {
    let node = node()?;
    if group_id == short_id() {
        return node
            .group_grant(&proto, &target, usage_ttl_secs, share_ttl_secs)
            .map_err(|e| anyhow::anyhow!("GROUP-002 组池登记失败（{}）", e.code()));
    }
    let rec = group_peers_load()
        .into_iter()
        .find(|r| r.id == group_id)
        .ok_or_else(|| anyhow::anyhow!("GROUP-002 未加入该组: {group_id}"))?;
    ensure_member_conn(&node, &rec.addr, 10).await?;
    fabric::group_register(&node, &rec.addr, &proto, &target, usage_ttl_secs, share_ttl_secs)
        .await
        .map_err(|e| anyhow::anyhow!("GROUP-002 组池登记失败: {e}"))
}

/// 组池撤销（自己的组 = G 本机动作；加入的组 = 成员面 group_revoke；条目不存在返回 None）
pub async fn group_revoke(group_id: String, proto: String, target: String) -> anyhow::Result<Option<u64>> {
    let node = node()?;
    if group_id == short_id() {
        return node
            .group_revoke(&proto, &target)
            .map_err(|e| anyhow::anyhow!("GROUP-002 组池撤销失败（{}）", e.code()));
    }
    let rec = group_peers_load()
        .into_iter()
        .find(|r| r.id == group_id)
        .ok_or_else(|| anyhow::anyhow!("GROUP-002 未加入该组: {group_id}"))?;
    ensure_member_conn(&node, &rec.addr, 10).await?;
    fabric::group_revoke(&node, &rec.addr, &proto, &target)
        .await
        .map(Some)
        .map_err(|e| anyhow::anyhow!("GROUP-002 组池撤销失败: {e}"))
}

/// 退出分组（成员面；管理员不可退出——基座 Leave 对 G 自身拒绝）。
/// 成功后删除本地条目（重启不再恢复该组）
pub async fn group_leave(group_id: String) -> anyhow::Result<u64> {
    let node = node()?;
    let rec = group_peers_load()
        .into_iter()
        .find(|r| r.id == group_id)
        .ok_or_else(|| anyhow::anyhow!("GROUP-001 未加入该组: {group_id}"))?;
    ensure_member_conn(&node, &rec.addr, 10).await?;
    let rev = fabric::group_leave(&node, &rec.addr)
        .await
        .map_err(|e| anyhow::anyhow!("GROUP-001 退出分组失败: {e}"))?;
    let recs: Vec<GroupPeerRec> = group_peers_load().into_iter().filter(|r| r.id != group_id).collect();
    group_peers_save(&recs)?;
    Ok(rev)
}

/// 移除成员（管理员，自己的组；条目整批回收 + 断开其连接，4.7.4）
pub fn group_remove_member(group_id: String, target_short_id: String) -> anyhow::Result<Option<u64>> {
    let node = node()?;
    if group_id != short_id() {
        anyhow::bail!("GROUP-001 仅组管理员（自己的组）可移除成员");
    }
    node.group_remove_member(&target_short_id)
        .map_err(|e| anyhow::anyhow!("GROUP-001 移除成员失败（{}）", e.code()))
}
