//! 绑定注解层（FR-BIND-01）：进程内自起基座节点 + 全局单节点（ADR Option A）。
//!
//! 生命周期：`init()` 一次装配 `FabricNode`（缺省 Gate = AuthAllowGate：口令 + allow 准入），
//! 存入 `OnceLock` 后全 API 共享；事件 Receiver 由消费任务接管防堵事件循环
//! （批次②升级为 broadcast 分发）。DTO 手写在本文件（NodeEventDto 等批次②补充）。

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use fabric::{
    short_id_of, AuthConfig, FabricNode, NodeConfig, NodeEvent, PeerView, Registry, SessionView,
    SharedState,
};

/// 全局单节点（一个应用进程一个基座节点，ADR Option A）
static NODE: OnceLock<Arc<FabricNode>> = OnceLock::new();
/// 本机短 id（init 时算一次缓存，避免每次 SHA-256 重算）
static SHORT_ID: OnceLock<String> = OnceLock::new();
/// 全局事件总线（init 装配；subscribe_events 与未来多消费者共用）
static EVENT_BUS: OnceLock<EventBus> = OnceLock::new();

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

/// 取全局节点（未 init 时报错）
fn node() -> anyhow::Result<Arc<FabricNode>> {
    NODE.get()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("基座节点未初始化，请先调用 init"))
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
        // mDNS 缺省关（发现开关最小化，与基座口径一致）
        mdns: false,
        ..NodeConfig::default()
    };

    // gate=None → 基座缺省 AuthAllowGate（口令 + allow 准入语义）
    let (node, mut event_rx) = FabricNode::new(cfg, None, Registry::new())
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
