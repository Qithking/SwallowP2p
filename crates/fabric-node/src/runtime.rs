//! 连接域运行时（PF v1.2 第 4 章）：Swarm 事件循环 / 三级发现 / 连接状态机维护 /
//! 入站子流会话（准入四道防线）/ echo 联调 / 优雅停机。
//!
//! 约束：全基座唯一 libp2p 消费面；Swarm 由本模块事件循环独占轮询（FD-4）。

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::future::Either;
use futures::{SinkExt, StreamExt};
use libp2p::core::muxing::StreamMuxerBox;
use libp2p::multiaddr::Protocol;
use libp2p::swarm::{Swarm, SwarmEvent};
use libp2p::{identity, noise, quic, tcp, yamux, Multiaddr, StreamProtocol, Transport};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{interval, MissedTickBehavior};
use tokio_util::codec::{FramedRead, FramedWrite};
use tokio_util::compat::FuturesAsyncReadCompatExt;

use fabric_convert::prelude::*;

use crate::behaviour::{protos, FabricBehaviour, FabricBehaviourEvent, BehaviourParts};
use crate::config::NodeConfig;
use crate::events::NodeEvent;
use crate::{ConnState, FabricNode};

/// rendezvous 租约（PF 4.1：地址租约 2h，30min 续租）
const RENDEZVOUS_TTL_SECS: u64 = 2 * 3600;
const RENDEZVOUS_RENEW_SECS: u64 = 30 * 60;
/// 流量快照间隔（NFR-OBS-02：每 60s 一条）
const SNAPSHOT_SECS: u64 = 60;
/// 优雅停机会话 CLOSE 等待窗口（FR-SRV-03：超时 abort）
const GRACEFUL_CLOSE_WINDOW: Duration = Duration::from_secs(3);
/// open 信封首帧超时（防慢速攻击占住会话槽）
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// Pending 挂起轮询间隔（FR-GATE-04）
const PENDING_POLL: Duration = Duration::from_millis(500);

/// 运行时循环命令（Dial / Shutdown / Disconnect / DhtLookup）
pub(crate) enum Command {
    Dial { addr: Multiaddr, resp: oneshot::Sender<Result<(), String>> },
    Shutdown { resp: oneshot::Sender<()> },
    /// 强制断连（auth 验证失败 / 撤销连带，PF v1.3 4.6）
    Disconnect { peer: String },
    /// DHT 按需查询（2026-12-08 降级链：绑定层 connect 未命中时触发；入参 = 设备代码 short_id）；
    /// 结果经 kad GetRecord 事件回流 add_known_peer，本命令只投递不等待
    DhtLookup { peer_id: String },
    /// kad 白名单补喂表（2026-12-09 网格污染治理）：auth 验证成功后由 auth 模块投递——
    /// identify 先于 AUTH 完成，设备对端须验证 mark 后经此命令入路由表
    KadFeed { peer: String },
}

/// M1 联调 echo 转换器：登记进注册表使 echo 协议可达（FR-GATE-05）。
/// echo 非九类转换器，联调与测试专用（AC-M1-01）。
pub struct EchoConverter;

#[async_trait::async_trait]
impl Converter for EchoConverter {
    fn proto(&self) -> &str {
        crate::behaviour::ECHO_PROTO
    }
    fn describe(&self) -> String {
        "echo 联调协议（M1）".into()
    }
    /// 统一帧回显：Data 原样回显（保留 EOM，EOM 后随 CLOSE），Ping/Pong，Close 结束
    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        let SessionIo { mut reader, mut writer } = io;
        while let Some(item) = reader.next().await {
            let frame = match item {
                Ok(f) => f,
                Err(e) => {
                    // 帧解码失败计协议违规（FR-SESS-04）：累计 3 次断连
                    if ctx.report_violation(e.to_string()) {
                        return Err(FabricError::ProtocolViolation(format!(
                            "违规 3 次断连（FR-SESS-04 / NET-003）: {e}"
                        )));
                    }
                    continue;
                }
            };
            match frame.kind {
                FrameKind::Data => {
                    let echo = Frame::new(FrameKind::Data, frame.flags, frame.payload.clone())?;
                    if writer.send(echo).await.is_err() {
                        return Ok(());
                    }
                    if frame.is_eom() {
                        if let Ok(f) = Frame::close("echo complete") {
                            let _ = writer.send(f).await;
                        }
                        return Ok(());
                    }
                }
                FrameKind::Ping => {
                    let _ = writer.send(Frame::new(FrameKind::Ping, 0, frame.payload)?).await;
                }
                FrameKind::Close => {
                    if let Ok(f) = Frame::close(frame.payload) {
                        let _ = writer.send(f).await;
                    }
                    return Ok(());
                }
                // ACK / META：不影响 DATA 序，忽略
                FrameKind::Ack | FrameKind::Meta => {}
            }
        }
        Ok(())
    }
    fn abort(&self, _session_id: &str) {}
}

// ---------- Swarm 装配 ----------

/// 构建双栈 Swarm（QUIC 优先 + TCP+Noise 兼容，FR-CONN-08）+ 中继回退传输 + 监听与登记点拨号
pub(crate) fn build_swarm(
    keypair: &identity::Keypair,
    cfg: &NodeConfig,
) -> Result<(Swarm<FabricBehaviour>, libp2p_stream::Control), FabricError> {
    let peer_id = keypair.public().to_peer_id();
    let (behaviour, relay_transport) =
        FabricBehaviour::new(BehaviourParts { keypair: keypair.clone(), cfg: cfg.clone() });
    let control = behaviour.stream.new_control();

    // QUIC 优先（连接迁移 + 快速重连）
    let quic_transport = quic::tokio::Transport::new(quic::Config::new(keypair));
    // TCP + Noise + yamux 兼容传输（老 NAT / 封锁 UDP 场景）
    let tcp_transport = tcp::tokio::Transport::new(tcp::Config::default().nodelay(true))
        .upgrade(libp2p::core::upgrade::Version::V1)
        .authenticate(
            noise::Config::new(keypair).map_err(|e| FabricError::Handshake(e.to_string()))?,
        )
        .multiplex(yamux::Config::default())
        .timeout(Duration::from_secs(20));

    // 传输组合（FD-6）：中继回退（/p2p-circuit：circuit 为原始字节流，需再升级 Noise+yamux）
    // > QUIC > TCP；统一包装 StreamMuxerBox
    let relay_upgraded = relay_transport
        .upgrade(libp2p::core::upgrade::Version::V1)
        .authenticate(
            noise::Config::new(keypair).map_err(|e| FabricError::Handshake(e.to_string()))?,
        )
        .multiplex(yamux::Config::default())
        .timeout(Duration::from_secs(20));
    let transport = relay_upgraded
        .or_transport(quic_transport)
        .or_transport(tcp_transport)
        .map(|out, _endpoint| match out {
            // 统一包装 StreamMuxerBox（FD-6 传输可替换）
            Either::Left(Either::Left((p, m))) => (p, StreamMuxerBox::new(m)),
            Either::Left(Either::Right((p, m))) => (p, StreamMuxerBox::new(m)),
            Either::Right((p, m)) => (p, StreamMuxerBox::new(m)),
        })
        .boxed();

    // DNS 传输包装（跨网段发现：公共 DHT bootstrap / relay 走 dnsaddr 域名形式）。
    // 依赖 tokio runtime 句柄做解析——非 runtime 上下文（纯单测构造节点）跳过包装，
    // 域名地址拨号自然失败（与既有 dns4 rendezvous 行为一致），不影响 loopback 测试。
    let transport: libp2p::core::transport::Boxed<(identity::PeerId, StreamMuxerBox)> =
        if tokio::runtime::Handle::try_current().is_ok() {
            libp2p::dns::tokio::Transport::system(transport)
                .map_err(|e| FabricError::Config(format!("DNS 传输装配失败: {e}")))?
                .boxed()
        } else {
            transport
        };

    let swarm_config = libp2p::swarm::Config::with_tokio_executor()
        .with_idle_connection_timeout(Duration::from_secs(cfg.idle_timeout_secs));
    let mut swarm = Swarm::new(transport, behaviour, peer_id, swarm_config);

    // 双栈监听（端口 0 = 关闭对应传输，FR-CONN-08）
    if cfg.quic_port > 0 {
        let addr: Multiaddr = format!("/ip4/0.0.0.0/udp/{}/quic-v1", cfg.quic_port)
            .parse()
            .expect("合法 QUIC multiaddr");
        swarm
            .listen_on(addr)
            .map_err(|e| FabricError::Config(format!("QUIC 监听失败: {e}")))?;
    }
    if cfg.tcp_port > 0 {
        let addr: Multiaddr = format!("/ip4/0.0.0.0/tcp/{}", cfg.tcp_port)
            .parse()
            .expect("合法 TCP multiaddr");
        swarm
            .listen_on(addr)
            .map_err(|e| FabricError::Config(format!("TCP 监听失败: {e}")))?;
    }

    // L2 登记点拨号（PF 4.1：跨网段首选）
    for r in &cfg.rendezvous {
        match parse_rendezvous_addr(r) {
            Ok(addr) => {
                if let Err(e) = swarm.dial(addr) {
                    tracing::warn!(target = %r, err = %e, "rendezvous 拨号失败");
                }
            }
            Err(()) => tracing::warn!(target = %r, "rendezvous 地址无法解析（支持 host:port 或 multiaddr）"),
        }
    }

    // L3 DHT 引导拨号（2026-12-08 降级链：dnsaddr 域名经 DNS 传输解析；地址须含 /p2p 段）。
    // 引导节点连接建立后由 identify 事件喂 kad 路由表并触发首次 kad.bootstrap()。
    if cfg.dht {
        for b in cfg.dht_bootstrap_or_default() {
            match b.parse::<Multiaddr>() {
                Ok(addr) => {
                    if extract_peer_id(&addr).is_none() {
                        tracing::warn!(target = %b, "DHT bootstrap 地址缺 /p2p 段，跳过");
                        continue;
                    }
                    if let Err(e) = swarm.dial(addr) {
                        tracing::warn!(target = %b, err = %e, "DHT bootstrap 拨号失败");
                    }
                }
                Err(_) => tracing::warn!(target = %b, "DHT bootstrap 地址无法解析"),
            }
        }
    }

    Ok((swarm, control))
}

/// rendezvous 地址解析：multiaddr 或 host:port（IPv4 用 /ip4，域名用 /dns4）
fn parse_rendezvous_addr(s: &str) -> Result<Multiaddr, ()> {
    if let Ok(a) = s.parse::<Multiaddr>() {
        return Ok(a);
    }
    if let Some((host, port)) = s.rsplit_once(':') {
        let proto = if host.parse::<std::net::Ipv4Addr>().is_ok() { "ip4" } else { "dns4" };
        return format!("/{proto}/{host}/tcp/{port}").parse::<Multiaddr>().map_err(|_| ());
    }
    Err(())
}

/// 从 multiaddr 提取 PeerId（须携带 /p2p/<id> 段）
pub(crate) fn extract_peer_id(addr: &Multiaddr) -> Option<libp2p::PeerId> {
    addr.iter().find_map(|p| match p {
        Protocol::P2p(id) => Some(id),
        _ => None,
    })
}

/// 通配监听地址映射为环回地址（/ip4/0.0.0.0 → /ip4/127.0.0.1；/ip6/:: → /ip6/::1）
fn substitute_loopback(addr: &Multiaddr) -> Multiaddr {
    addr.iter().fold(Multiaddr::empty(), |mut out, p| {
        let p = match p {
            Protocol::Ip4(ip) if ip.is_unspecified() => Protocol::Ip4("127.0.0.1".parse().expect("合法 IPv4")),
            Protocol::Ip6(ip) if ip.is_unspecified() => Protocol::Ip6("::1".parse().expect("合法 IPv6")),
            other => other,
        };
        out.push(p);
        out
    })
}

// ---------- 事件循环 ----------

pub(crate) fn spawn_loop(
    node: Arc<FabricNode>,
    mut swarm: Swarm<FabricBehaviour>,
    event_tx: mpsc::Sender<NodeEvent>,
    mut cmd_rx: mpsc::Receiver<Command>,
) {
    tokio::spawn(async move {
        let mut snapshot = interval(Duration::from_secs(SNAPSHOT_SECS));
        // 权限条目双 TTL 到期回收（PF v1.4 7.4.1）：与 group share sweeper 同节奏 30s
        let mut ttl_tick = interval(Duration::from_secs(30));
        snapshot.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut renew = interval(Duration::from_secs(RENDEZVOUS_RENEW_SECS));
        renew.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // Offline 重试调度（FR-CONN-07：Offline 重试 30s）
        let mut retry_tick = interval(Duration::from_secs(1));
        retry_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut offline_retry: HashMap<String, (Instant, Multiaddr)> = HashMap::new();
        // relay 兜底防环标记（2026-12-09 回归修复）：每 peer 仅发起一次兜底 circuit 拨号，
        // 建链成功后重置——否则"兜底失败→OutgoingConnectionError→再兜底"死循环饿死 Offline 重拨
        let mut relay_attempted: HashSet<String> = HashSet::new();
        // per-peer 活跃连接登记（同一对端可有多条并发连接：最后一条关闭才执行对端级清理）
        let mut peer_conns: HashMap<String, HashSet<libp2p::swarm::ConnectionId>> = HashMap::new();
        // DHT 首次 bootstrap 标记（2026-12-08 降级链：引导节点 identify 协商通过即触发一次）
        let mut kad_bootstrapped = false;
        // DHT 自发布节流（listen_addrs 变化触发用：60s 内不重复发布）
        let mut last_publish: Option<Instant> = None;
        // DHT 自发布定时器（publish_interval 周期重发布；interval 首 tick 立即到）
        let mut publish_tick = interval(Duration::from_secs(node.config().dht_publish_interval_secs.max(60)));
        publish_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                biased;
                cmd = cmd_rx.recv() => match cmd {
                    None | Some(Command::Shutdown { .. }) => {
                        if let Some(Command::Shutdown { resp }) = cmd {
                            graceful_close(&node).await;
                            tracing::info!("优雅停机完成（FR-SRV-03）：exit 0");
                            let _ = resp.send(());
                        }
                        break;
                    }
                    Some(Command::Dial { addr, resp }) => {
                        // 幂等拨号（稳定性修复）：对端已连接或连接在建（Dialing/Handshaking/Connected）
                        // 时跳过重复拨号——否则每次出站会话都新建一条连接且旧连接不关，
                        // 长期运行连接泄漏，并发场景下活跃连接被杀（churn 测试实证）。
                        let in_flight_pid = extract_peer_id(&addr);
                        let in_flight = in_flight_pid
                            .as_ref()
                            .and_then(|p| node.peer_state(&p.to_string()))
                            .is_some_and(|s| {
                                matches!(
                                    s,
                                    ConnState::Dialing | ConnState::Handshaking | ConnState::Connected
                                )
                            });
                        let r = if in_flight {
                            // 幂等命中恢复 PF v1.3 4.6.4「持有凭据即发起」语义：首连由对端
                            // 发起（本端为 Listener 侧）时自动验证不触发，连接复用后本端
                            // 永远缺 grants/allow 登记（反向拓扑入站子流被 FR-GATE-06 拒）。
                            // 等连接就绪后、本端未验证过对端才补发；无凭据 run_auth_client
                            // 自会跳过，重复验证由 server 端幂等（register_allow 短路）兜住。
                            if let Some(pid) = in_flight_pid {
                                let n = node.clone();
                                tokio::spawn(async move {
                                    let ps = pid.to_string();
                                    // 幂等命中可能处于 Dialing/Handshaking，等建连再补发
                                    if n.wait_connected(&ps, Duration::from_secs(5)).await.is_err() {
                                        return;
                                    }
                                    if n.auth.client_verified.is_verified(&ps) {
                                        return; // 本端已向对端完成过 client 验证，无需补发
                                    }
                                    if let Err(e) = crate::auth::run_auth_client(&n, pid).await {
                                        // 复用连接可能已承载对端已验证的业务，失败仅告警
                                        // 不断连（第零道防线由对端 Gate 兜底）
                                        tracing::warn!(peer = %ps, err = %e, "复用连接补发口令验证失败");
                                    }
                                });
                            }
                            Ok(())
                        } else {
                            swarm.dial(addr).map_err(|e| e.to_string())
                        };
                        let _ = resp.send(r);
                    }
                    Some(Command::Disconnect { peer }) => {
                        if let Ok(lp) = peer.parse::<libp2p::PeerId>() {
                            let _ = swarm.disconnect_peer_id(lp);
                            tracing::info!(%peer, "auth 失败/撤销连带，断连（PF v1.3 4.6）");
                        }
                    }
                    Some(Command::KadFeed { peer }) => {
                        // 验证成功补喂表（2026-12-09 网格污染治理）：地址取 known_peers 既有
                        // 登记（identify 时已入）；verified 防御判断防撤销链竞态漏断
                        if node.config().dht && (node.is_verified(&peer) || node.is_infra_peer(&peer)) {
                            if let Ok(lp) = peer.parse::<libp2p::PeerId>() {
                                let addrs = node
                                    .known_peers()
                                    .get(&peer)
                                    .map(|v| {
                                        v.iter()
                                            .filter_map(|a| a.parse::<Multiaddr>().ok())
                                            .collect::<Vec<_>>()
                                    })
                                    .unwrap_or_default();
                                if kad_feed(&mut swarm, &mut kad_bootstrapped, lp, addrs.into_iter()) {
                                    publish_self_record(&node, &mut swarm);
                                }
                            }
                        }
                    }
                    Some(Command::DhtLookup { peer_id }) => {
                        // 投递 kad.get_record：命中地址经 GetRecord 回流 add_known_peer（见 handle_behaviour_event）
                        if let Some(kad) = swarm.behaviour_mut().kademlia.as_mut() {
                            // get_record 返回 QueryId（无失败分支）；结果经 kad 事件回流
                            let _ = kad.get_record(dht_record_key(&peer_id));
                            tracing::info!(%peer_id, "DHT 按需查询已发起（降级链发现源）");
                        }
                    }
                },
                ev = swarm.select_next_some() => {
                    handle_swarm_event(ev, &node, &mut swarm, &event_tx, &mut offline_retry, &mut relay_attempted, &mut peer_conns, &mut kad_bootstrapped, &mut last_publish);
                }
                _ = publish_tick.tick() => {
                    // DHT 周期自发布（2026-12-08 降级链：跨网段发现数据源；listen_addrs 为空时仅发布中继地址）
                    if node.config().dht {
                        last_publish = Some(Instant::now());
                        publish_self_record(&node, &mut swarm);
                    }
                }
                _ = retry_tick.tick() => {
                    // Offline 重试：到期且仍未 Connected 的对端按已知地址重新拨号
                    let now = Instant::now();
                    let due: Vec<(String, Multiaddr)> = offline_retry
                        .iter()
                        .filter(|(peer, (deadline, _))| {
                            now >= *deadline
                                && node.peer_state(peer) != Some(ConnState::Connected)
                        })
                        .map(|(peer, (_, addr))| (peer.clone(), addr.clone()))
                        .collect();
                    for (peer, addr) in due {
                        tracing::info!(%peer, %addr, "Offline 重试拨号（FR-CONN-07）");
                        if swarm.dial(addr).is_ok() {
                            offline_retry.remove(&peer);
                        }
                    }
                }
                _ = snapshot.tick() => {
                    let st = node.state();
                    tracing::info!(
                        peer_id = %st.peer_id,
                        connections_active = st.connections_active,
                        connections_via_relay = st.connections_via_relay,
                        sessions_active = st.sessions_active,
                        bytes_tx = st.total_bytes_tx,
                        bytes_rx = st.total_bytes_rx,
                        "流量快照"
                    );
                    // 过期连带撤销（PF v1.3 4.6.3）+ 运行态快照文件（4.6.6，M2 IPC 前过渡通道）
                    for peer in node.auth.sweep_expired() {
                        // try_send 非阻塞：通道满时告警并跳过本 tick 该目标，不阻塞 sweep 主循环
                        if let Err(e) = node.cmd_tx.try_send(Command::Disconnect { peer }) {
                            tracing::warn!(err = %e, "sweep 断连命令发送失败，跳过本 tick 该目标");
                        }
                    }
                    write_runtime_snapshot(&node);
                }
                _ = renew.tick() => {
                    // rendezvous 租约续期（NFR-REL-02；地址变化重注册由 AddressChanged 承载，M2 完整化）
                    re_register_rendezvous(&node, &mut swarm);
                }
                _ = ttl_tick.tick() => {
                    // 权限条目双 TTL 到期回收（PF v1.4 7.4.1）：
                    // ① usage（按墙钟自首次使用起）：到期硬限制——立即断该端该条目在建会话，
                    //    此后新子流由 Gate admit 现算拒绝（条目保留，allow renew 重置墙钟）
                    for (peer, proto, target) in node.auth.allow_usage_expired(crate::auth::unix_now()) {
                        let closed = node.close_sessions_matching(&peer, &proto, &target);
                        tracing::info!(%peer, %proto, %target, sessions = closed,
                            "usage_ttl 到期：断开在建会话+拒新子流（条目保留，7.4.1）");
                    }
                    // ② share（自开放登记起算）：到期自动回收条目（下线落盘）+ 断在建会话；历史统计保留
                    for e in node.auth.sweep_allow_ttl(crate::auth::unix_now()) {
                        let closed = node.close_sessions_matching(&e.peer, &e.proto, &e.target);
                        tracing::info!(peer = %e.peer, proto = %e.proto, target = %e.target, sessions = closed,
                            "share_ttl 到期：条目下线并断开在建会话（统计保留，7.4.1）");
                    }
                }
            }
        }
    });
}

/// 对当前已连接的登记点重新注册（租约续期）
fn re_register_rendezvous(node: &Arc<FabricNode>, swarm: &mut Swarm<FabricBehaviour>) {
    let cfg = node.config();
    if cfg.rendezvous.is_empty() {
        return;
    }
    let ns = match libp2p::rendezvous::Namespace::new(cfg.rendezvous_namespace.clone()) {
        Ok(ns) => ns,
        Err(_) => return,
    };
    let ttl = RENDEZVOUS_TTL_SECS;
    for r in &cfg.rendezvous {
        if let Some(rp) = parse_rendezvous_addr(r).ok().and_then(|a| extract_peer_id(&a)) {
            if node.peer_state(&rp.to_string()) == Some(ConnState::Connected) {
                let _ = swarm.behaviour_mut().rendezvous.register(ns.clone(), rp, Some(ttl));
            }
        }
    }
}

/// 运行态快照文件（PF v1.3 4.6.6：`~/.fabric/runtime.json`，M2 IPC 前的 fabric peers/status 查询通道）。
/// 原子写（tmp → rename），失败仅记日志不中断事件循环。
fn write_runtime_snapshot(node: &Arc<FabricNode>) {
    let st = node.state();
    let updated_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let payload = serde_json::json!({
        "updated_at": updated_at,
        "pid": std::process::id(),
        "peer_id": st.peer_id,
        "quic_port": st.quic_port,
        "tcp_port": st.tcp_port,
        "peers": node.peers_snapshot(),
    });
    let path = crate::config::NodeConfig::default_fabric_dir().join("runtime.json");
    match serde_json::to_string_pretty(&payload) {
        Ok(raw) => {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, raw).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
                return;
            }
            tracing::warn!(path = %path.display(), "runtime.json 写入失败");
        }
        Err(e) => tracing::warn!(err = %e, "runtime.json 序列化失败"),
    }
}

/// 优雅停机（FR-SRV-03）：逐活跃会话发 CLOSE，等待退出（超时窗口后 abort 由会话侧执行）
async fn graceful_close(node: &Arc<FabricNode>) {
    let handles = node.close_all_sessions();
    for h in handles {
        let _ = h.send(()).await;
    }
    let deadline = Instant::now() + GRACEFUL_CLOSE_WINDOW;
    while node.sessions_active() > 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 移除 per-peer 活跃连接登记；返回是否为该对端最后一条活跃连接。
/// 无登记记录时防御性视为最后一条（避免事件错序时对端级清理被永久跳过）。
fn remove_conn_id(
    peer_conns: &mut HashMap<String, HashSet<libp2p::swarm::ConnectionId>>,
    peer: &str,
    conn_id: libp2p::swarm::ConnectionId,
) -> bool {
    match peer_conns.get_mut(peer) {
        Some(set) => {
            set.remove(&conn_id);
            if set.is_empty() {
                peer_conns.remove(peer);
                true
            } else {
                false
            }
        }
        None => true,
    }
}

fn handle_swarm_event(
    ev: SwarmEvent<FabricBehaviourEvent>,
    node: &Arc<FabricNode>,
    swarm: &mut Swarm<FabricBehaviour>,
    event_tx: &mpsc::Sender<NodeEvent>,
    offline_retry: &mut HashMap<String, (Instant, Multiaddr)>,
    relay_attempted: &mut HashSet<String>,
    peer_conns: &mut HashMap<String, HashSet<libp2p::swarm::ConnectionId>>,
    kad_bootstrapped: &mut bool,
    last_publish: &mut Option<Instant>,
) {
    match ev {
        SwarmEvent::ConnectionEstablished { peer_id, endpoint, connection_id, .. } => {
            offline_retry.remove(&peer_id.to_string());
            // 建链成功即重置 relay 兜底防环标记（下次断连失败允许重新兜底一次）
            relay_attempted.remove(&peer_id.to_string());
            // per-peer 活跃连接登记（多条并发连接场景）
            peer_conns
                .entry(peer_id.to_string())
                .or_default()
                .insert(connection_id);
            // /p2p-circuit 路径判定（中继回退事实，NFR-SEC-01 抓包口径）：
            // Listener 与 Dialer 统一口径，按对端回送地址是否含 /p2p-circuit 判断（relay 被动接受方）
            let via_relay = match &endpoint {
                libp2p::core::ConnectedPoint::Dialer { address, .. } => {
                    address.iter().any(|p| matches!(p, Protocol::P2pCircuit))
                }
                libp2p::core::ConnectedPoint::Listener { send_back_addr, .. } => {
                    send_back_addr.iter().any(|p| matches!(p, Protocol::P2pCircuit))
                }
            };
            // 连接方向（PF v1.3 4.6.6 查询面）+ 连接状态机（PF 4.3）：Handshaking → Connected
            let direction = match &endpoint {
                libp2p::core::ConnectedPoint::Dialer { .. } => crate::node::ConnDirection::Outbound,
                libp2p::core::ConnectedPoint::Listener { .. } => crate::node::ConnDirection::Inbound,
            };
            node.set_conn(&peer_id.to_string(), ConnState::Connected, direction, via_relay);
            node.conn_established(via_relay);
            let _ = event_tx.try_send(NodeEvent::PeerConnected(PeerId::new(peer_id.to_string())));
            // 出站自动口令验证（PF v1.3 4.6.4）：持有凭据即发起；失败断连
            if direction == crate::node::ConnDirection::Outbound {
                let n = node.clone();
                tokio::spawn(async move {
                    if let Err(e) = crate::auth::run_auth_client(&n, peer_id).await {
                        tracing::warn!(peer = %peer_id, err = %e, "出站口令验证失败");
                        let _ = n.cmd_tx.send(Command::Disconnect { peer: peer_id.to_string() }).await;
                    }
                });
            }
        }
        SwarmEvent::ConnectionClosed { peer_id, endpoint, connection_id, .. } => {
            let via_relay = match &endpoint {
                libp2p::core::ConnectedPoint::Dialer { address, .. } => {
                    address.iter().any(|p| matches!(p, Protocol::P2pCircuit))
                }
                libp2p::core::ConnectedPoint::Listener { send_back_addr, .. } => {
                    send_back_addr.iter().any(|p| matches!(p, Protocol::P2pCircuit))
                }
            };
            // 连接级计数每条关闭都递减（与建链口径对称）
            node.conn_closed(via_relay);
            // 对端级清理（remove_conn + verified 复位 + 断连事件）仅在该对端最后一条连接关闭时执行，
            // 避免并发多条连接时第一条关闭就误清 verified（PF v1.3 4.6.2）
            if remove_conn_id(peer_conns, &peer_id.to_string(), connection_id) {
                node.remove_conn(&peer_id.to_string());
                // verified 连接级状态：断连即复位，重连需重新验证（PF v1.3 4.6.2）
                node.auth.verified.clear(&peer_id.to_string());
                // 未认证预算台账：最后一条连接关闭即清理，重连获得全新预算（PF §5.3 连接生命周期语义）
                node.convert.budget_ledger.clear(&peer_id.to_string());
                let _ = event_tx.try_send(NodeEvent::PeerDisconnected(PeerId::new(peer_id.to_string())));
            }
        }
        SwarmEvent::NewListenAddr { address, .. } => {
            node.add_listen_addr(address.to_string());
            let _ = event_tx.try_send(NodeEvent::AddressChanged(vec![address.to_string()]));
            // 登记点注册前提：自身外部可达地址（rendezvous 注册记录须携带，
            // 且 libp2p 仅认 confirmed 地址）。0.0.0.0/:: 映射为环回地址——
            // 联调与同机场景够用；跨机真实地址发现依赖 identify observed（PF 4.1 L1/L2）
            let confirmed = substitute_loopback(&address);
            swarm.add_external_address(confirmed);
            // 监听地址变化即触发 DHT 自发布重发布（节流 60s：QUIC+TCP 两条监听避免重复发布）
            if node.config().dht && last_publish.map_or(true, |t| t.elapsed() >= Duration::from_secs(60)) {
                *last_publish = Some(Instant::now());
                publish_self_record(node, swarm);
            }
        }
        SwarmEvent::ExpiredListenAddr { address, .. } => {
            // 监听地址过期：从状态事实中移除（FR-CONN-07）
            tracing::debug!(%address, "监听地址过期");
            node.remove_listen_addr(&address.to_string());
        }
        SwarmEvent::OutgoingConnectionError { peer_id, error, .. } => {
            if let Some(p) = peer_id {
                node.set_conn(&p.to_string(), ConnState::Offline, crate::node::ConnDirection::Outbound, false);
                // 网格污染治理（2026-12-09）：失败重拨白名单——基础设施节点（bootstrap/登记点/
                // relay）与持凭据主动目标（auth.targets 命中）才进入 Offline 重试与 relay 兜底；
                // 其余失败（DHT 查询临时连接、库内维护拨号等）即止，不做任何自动重拨
                let p_str = p.to_string();
                let is_infra = node.is_infra_peer(&p_str);
                let has_target = node.auth.targets.get(&crate::auth::short_id_from_lp(&p)).is_some();
                if is_infra || has_target {
                    // relay 中继兜底（2026-12-08 降级链阶段4 / 2026-12-09 回归修复 + 公共中继回落）：
                    // 仅持凭据主动目标触发。relay 候选 = 用户显式配置 relay_addrs 优先，空时回落
                    // 内置 DEFAULT_RELAY_ADDRS 公共中继列表（2026-12-09：原逻辑仅判断 is_empty 跳过
                    // 兜底，现改为 relay_addrs_or_default() 统一取值——用户未配置也走公共中继兜底）。
                    // 每 peer 一次防环，建链后重置。中继成功后 dcutr 打洞升级直连（既有行为自动执行）。
                    let relay_candidates = node.config().relay_addrs_or_default();
                    if has_target && !relay_attempted.contains(&p_str) && !relay_candidates.is_empty() {
                        for relay in relay_candidates {
                            let Ok(ra) = relay.parse::<Multiaddr>() else { continue };
                            if extract_peer_id(&ra).is_none() {
                                continue;
                            }
                            let Ok(circuit) = format!("{ra}/p2p-circuit/p2p/{p}").parse::<Multiaddr>() else {
                                continue;
                            };
                            match swarm.dial(circuit) {
                                Ok(_) => {
                                    relay_attempted.insert(p_str.clone());
                                    tracing::info!(peer = %p, relay = %ra, "直连失败，relay 中继兜底拨号已发起（dcutr 打洞升级直连自动执行）");
                                    break;
                                }
                                Err(e) => tracing::debug!(relay = %ra, err = %e, "relay 兜底拨号发起失败，尝试下一候选"),
                            }
                        }
                    }
                    // Offline 重试调度（FR-CONN-07：retry_interval 30s 后按已知地址重拨）
                    let interval_secs = node.config().retry_interval_secs.max(1);
                    if let Some(addrs) = node.known_peers().get(&p_str) {
                        if let Some(addr) = addrs.first().and_then(|a| a.parse::<Multiaddr>().ok()) {
                            offline_retry.insert(p_str, (Instant::now() + Duration::from_secs(interval_secs), addr));
                        }
                    }
                }
            }
            tracing::warn!(err = %error, "拨号失败（Offline 重试间隔见 retry_interval）");
        }
        SwarmEvent::ListenerError { error, .. } => {
            tracing::error!(err = %error, "监听器错误");
        }
        SwarmEvent::Behaviour(bev) => {
            handle_behaviour_event(bev, node, swarm, event_tx, kad_bootstrapped);
        }
        _ => {}
    }
}

/// 服务角色名单准入（FR-CONN-10 / AC-M2-03）：allowed_peers 已配置且名单外 → 拒绝并断连
/// （libp2p relay/rendezvous 服务端无预接受钩子，以预留/登记达成后立即断连实现拒绝语义）
fn enforce_service_acl(
    node: &Arc<FabricNode>,
    swarm: &mut Swarm<FabricBehaviour>,
    peer: libp2p::PeerId,
    role: &str,
) {
    if !node.peer_allowed(&peer.to_string()) {
        tracing::info!(%peer, %role, "allowed_peers 名单外 PeerId 请求被拒并断连（AC-M2-03）");
        let _ = swarm.disconnect_peer_id(peer);
    }
}

/// 连上登记点即注册（PF 4.1）
fn maybe_register_rendezvous(
    node: &Arc<FabricNode>,
    swarm: &mut Swarm<FabricBehaviour>,
    peer_id: libp2p::PeerId,
) {
    let cfg = node.config();
    if cfg.rendezvous.is_empty() {
        return;
    }
    let is_rp = cfg
        .rendezvous
        .iter()
        .any(|r| parse_rendezvous_addr(r).ok().and_then(|a| extract_peer_id(&a)) == Some(peer_id));
    if !is_rp {
        return;
    }
    if let Ok(ns) = libp2p::rendezvous::Namespace::new(cfg.rendezvous_namespace.clone()) {
        if let Err(e) = swarm.behaviour_mut().rendezvous.register(ns, peer_id, Some(RENDEZVOUS_TTL_SECS)) {
            tracing::warn!(%peer_id, err = %e, "rendezvous 注册失败（FR-CONN-01）");
        }
    }
}

/// DHT 记录 key（2026-12-08 降级链）：应用专属命名空间 `/fabric/dev/<shortId>`。
/// key 用设备代码 short_id（sha256 前 8 字节 hex）——查询方只持有用户输入的设备代码，
/// 短 id 是单向哈希无法反推完整 PeerId，故发布与查询统一以 short_id 索引；
/// 完整 PeerId 在 value JSON 内（回流校验 sha 一致才登记，防伪造）。
fn dht_record_key(short_id: &str) -> libp2p::kad::RecordKey {
    libp2p::kad::RecordKey::new(&format!("/fabric/dev/{short_id}").into_bytes())
}

/// kad 显式喂表 + 首次 bootstrap（2026-12-09 网格污染治理：Manual 路由表模式唯一喂入口，
/// 仅白名单调用——基础设施 identify 喂表 / 设备验证成功补喂）。
/// 返回是否本次发起首次 bootstrap（调用方据此立即补发布）。
fn kad_feed(
    swarm: &mut Swarm<FabricBehaviour>,
    kad_bootstrapped: &mut bool,
    peer_id: libp2p::PeerId,
    addrs: impl IntoIterator<Item = Multiaddr>,
) -> bool {
    let mut bootstrapped_now = false;
    if let Some(kad) = swarm.behaviour_mut().kademlia.as_mut() {
        let mut fed = 0usize;
        for addr in addrs {
            kad.add_address(&peer_id, addr);
            fed += 1;
        }
        if fed > 0 && !*kad_bootstrapped {
            match kad.bootstrap() {
                Ok(_) => {
                    tracing::info!(peer = %peer_id, "DHT 首次 bootstrap 已发起（白名单喂表完成）");
                    *kad_bootstrapped = true;
                    bootstrapped_now = true;
                }
                Err(e) => tracing::debug!(err = %e, "DHT bootstrap 暂不可发起（等后续喂表）"),
            }
        }
    }
    bootstrapped_now
}

/// DHT 自发布（跨网段发现数据源）：key = /fabric/dev/<self short_id>，value = 地址清单 JSON。
/// 地址清单 = 本机 listen_addrs + 公共 relay 构造的 /p2p-circuit 中继地址，LAN 优先排序。
/// 触发：publish_tick 周期 + NewListenAddr 变化（60s 节流）。kad 路由表为空时查询将超时，仅告警。
fn publish_self_record(node: &Arc<FabricNode>, swarm: &mut Swarm<FabricBehaviour>) {
    let cfg = node.config();
    let Some(kad) = swarm.behaviour_mut().kademlia.as_mut() else { return };
    let self_pid = node.state().peer_id;
    let Some(self_short) = crate::short_id_of(&self_pid) else { return };
    let mut addrs: Vec<String> = node.state().listen_addrs.clone();
    // 中继兜底地址：对端经 relay 中继可达（relay client 拨 circuit 地址时自动建立 reservation）
    for relay in cfg.relay_addrs_or_default() {
        if let Ok(ra) = relay.parse::<Multiaddr>() {
            if extract_peer_id(&ra).is_some() {
                addrs.push(format!("{ra}/p2p-circuit/p2p/{self_pid}"));
            }
        }
    }
    crate::node::sort_lan_first(&mut addrs);
    let value = serde_json::json!({ "peer_id": self_pid, "addrs": addrs }).to_string();
    let record = libp2p::kad::Record {
        key: dht_record_key(&self_short),
        value: value.into_bytes(),
        publisher: None,
        expires: Some(Instant::now() + Duration::from_secs(cfg.dht_record_ttl_secs.max(300))),
    };
    match kad.put_record(record, libp2p::kad::Quorum::One) {
        Ok(_) => tracing::info!(short = %self_short, addrs = ?addrs, "DHT 自发布已发起（/fabric/dev 命名空间）"),
        Err(e) => tracing::warn!(err = %e, "DHT 自发布发起失败（路由表无引导节点时常见）"),
    }
}

/// 解析 /fabric/dev record：owner（完整 PeerId）取自 value JSON，
/// 校验 sha 派生 short 与 key 提取的 short 一致才回流（防伪造/防错挂）
fn parse_dev_record(key: &libp2p::kad::RecordKey, value: &[u8]) -> Option<(String, Vec<String>)> {
    let key_str = String::from_utf8_lossy(key.as_ref());
    let key_short = key_str.strip_prefix("/fabric/dev/")?.to_string();
    let json: serde_json::Value = serde_json::from_slice(value).ok()?;
    let pid = json.get("peer_id")?.as_str()?;
    if crate::short_id_of(pid).as_deref() != Some(key_short.as_str()) {
        return None;
    }
    let addrs: Vec<String> = json
        .get("addrs")?
        .as_array()?
        .iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    if addrs.is_empty() {
        return None;
    }
    Some((pid.to_string(), addrs))
}

fn handle_behaviour_event(
    bev: FabricBehaviourEvent,
    node: &Arc<FabricNode>,
    swarm: &mut Swarm<FabricBehaviour>,
    _event_tx: &mpsc::Sender<NodeEvent>,
    kad_bootstrapped: &mut bool,
) {
    match bev {
        // L1 发现（FR-CONN-01）：同网段零配置
        FabricBehaviourEvent::Mdns(libp2p::mdns::Event::Discovered(peers)) => {
            for (peer, addr) in peers {
                node.add_known_peer(peer.to_string(), addr.to_string());
            }
        }
        FabricBehaviourEvent::Mdns(libp2p::mdns::Event::Expired(peers)) => {
            for (peer, _) in peers {
                node.remove_known_peer(&peer.to_string());
            }
        }
        // L2 发现（FR-CONN-01）：注册成功即发现
        FabricBehaviourEvent::Rendezvous(libp2p::rendezvous::client::Event::Registered {
            rendezvous_node,
            ..
        }) => {
            let cfg = node.config();
            if let Ok(ns) = libp2p::rendezvous::Namespace::new(cfg.rendezvous_namespace.clone()) {
                swarm
                    .behaviour_mut()
                    .rendezvous
                    .discover(Some(ns), None, None, rendezvous_node);
            }
        }
        FabricBehaviourEvent::Rendezvous(libp2p::rendezvous::client::Event::Discovered {
            registrations,
            ..
        }) => {
            for reg in registrations {
                let peer = reg.record.peer_id().to_string();
                for addr in reg.record.addresses() {
                    node.add_known_peer(peer.clone(), addr.to_string());
                }
            }
        }
        FabricBehaviourEvent::Rendezvous(ev) => {
            tracing::debug!(?ev, "rendezvous client event");
        }
        // relay / rendezvous 服务角色：allowed_peers 名单准入（FR-CONN-10 / AC-M2-03）
        FabricBehaviourEvent::RelayServer(ev) => match ev {
            libp2p::relay::Event::ReservationReqAccepted { src_peer_id, .. }
            | libp2p::relay::Event::CircuitReqAccepted { src_peer_id, .. } => {
                enforce_service_acl(node, swarm, src_peer_id, "relay");
            }
            other => tracing::debug!(?other, "relay server event"),
        },
        FabricBehaviourEvent::RendezvousServer(ev) => {
            if let libp2p::rendezvous::server::Event::PeerRegistered { peer, .. } = ev {
                enforce_service_acl(node, swarm, peer, "rendezvous");
            } else {
                tracing::debug!(?ev, "rendezvous server event");
            }
        }
        FabricBehaviourEvent::Identify(identify_ev) => {
            // 协议协商完成事实（PF 4.1）：/rendezvous/1.0.0 协商通过后才注册——
            // ConnectionEstablished 时刻协议升级未完成，register 会 NoConnection
            if let libp2p::identify::Event::Received { peer_id, info, .. } = identify_ev {
                // 对端自报监听地址登记（4.7.3 use 应答"登记方可达地址"数据源；
                // LAN 优先排序复用 insert_lan_first；目录仅元数据，最终准入在登记方 Gate）
                for addr in &info.listen_addrs {
                    node.add_known_peer(peer_id.to_string(), addr.to_string());
                }
                // 对端设备别名登记（2026-12-03 别名广播：agent_version 自由字段携带，
                // 空串 = 对端未设置别名不登记；identify 在 AUTH 前完成，别名先于授权可得）
                // 观测插桩（双实例实测）：确认对端 identify 到达与 agent_version 载荷
                tracing::info!(peer = %peer_id, agent_version = %info.agent_version, "identify 收到对端自报");
                node.note_peer_alias(&peer_id.to_string(), &info.agent_version);
                if info.protocols.iter().any(|p| *p == "/rendezvous/1.0.0") {
                    maybe_register_rendezvous(node, swarm, peer_id);
                }
                // DHT 路由表喂入（2026-12-09 网格污染治理：白名单制）——Manual 路由表模式下
                // 仅基础设施节点（bootstrap/登记点/relay）在 identify 时直接喂表并触发首次
                // bootstrap（降级链 L3 入网）；设备对端先于 AUTH 验证完成、is_verified 必为
                // false，验证成功后经 Command::KadFeed 补喂
                if node.config().dht && info.protocols.iter().any(|p| *p == "/ipfs/kad/1.0.0") {
                    if node.is_infra_peer(&peer_id.to_string()) {
                        let addrs = info.listen_addrs.clone();
                        if kad_feed(swarm, kad_bootstrapped, peer_id, addrs.into_iter()) {
                            // 根因 2 修复（NET-001 实测）：启动时 NewListenAddr 触发的自发布因路由表空
                            // quorum failed 且 30min 内无重试；首次喂表后路由表已含引导节点，
                            // 立即重发布消除发布空窗（bootstrapped 标志保证只补发一次）
                            publish_self_record(node, swarm);
                        }
                    } else {
                        tracing::debug!(peer = %peer_id, "identify 对端非基础设施节点，不入 kad 路由表（验证成功后经 KadFeed 补喂）");
                    }
                }
            }
        }
        FabricBehaviourEvent::Autonat(ev) => tracing::debug!(?ev, "autonat"),
        FabricBehaviourEvent::Ping(ev) => {
            tracing::debug!(peer = %ev.peer, result = ?ev.result, "ping");
        }
        FabricBehaviourEvent::Dcutr(ev) => tracing::debug!(?ev, "dcutr 打洞"),
        FabricBehaviourEvent::Relay(ev) => tracing::debug!(?ev, "relay client"),
        // DHT 查询结果分流（2026-12-08 降级链）：GetRecord 命中 → 地址回流 known_peers；
        // 自发布/引导完成仅日志（绑定层文案判定不依赖 DHT 事件，靠 known_peers 轮询）
        FabricBehaviourEvent::Kademlia(libp2p::kad::Event::OutboundQueryProgressed { result, .. }) => {
            match result {
                libp2p::kad::QueryResult::GetRecord(Ok(libp2p::kad::GetRecordOk::FoundRecord(rec))) => {
                    // owner 以 key 提取为准（/fabric/dev/<pid>），value JSON peer_id 一致才回流（防伪造）
                    if let Some((owner, addrs)) = parse_dev_record(&rec.record.key, &rec.record.value) {
                        for addr in addrs {
                            node.add_known_peer(owner.clone(), addr);
                        }
                        tracing::info!(%owner, "DHT 查询命中：地址回流 known_peers（降级链发现源）");
                    }
                }
                libp2p::kad::QueryResult::GetRecord(Ok(libp2p::kad::GetRecordOk::FinishedWithNoAdditionalRecord { .. })) => {
                    tracing::debug!("DHT 查询完成：无更多记录");
                }
                libp2p::kad::QueryResult::GetRecord(Err(e)) => {
                    tracing::debug!(err = %e, "DHT 查询未命中（对端未发布或查询超时）");
                }
                libp2p::kad::QueryResult::PutRecord(Ok(_)) => tracing::debug!("DHT 自发布完成"),
                libp2p::kad::QueryResult::PutRecord(Err(e)) => {
                    tracing::warn!(err = %e, "DHT 自发布失败（路由表无可用节点时常见）");
                }
                libp2p::kad::QueryResult::Bootstrap(Ok(ok)) => {
                    tracing::info!(peer = %ok.peer, remaining = ok.num_remaining, "DHT bootstrap 完成");
                }
                libp2p::kad::QueryResult::Bootstrap(Err(e)) => {
                    tracing::warn!(err = %e, "DHT bootstrap 失败（公共引导节点不可达时常见，mDNS/LAN 不受影响）");
                }
                other => tracing::debug!(?other, "kademlia 查询结果"),
            }
        }
        FabricBehaviourEvent::Kademlia(ev) => tracing::debug!(?ev, "kademlia"),
        FabricBehaviourEvent::Stream(ev) => tracing::debug!(?ev, "stream"),
    }
}

// ---------- 入站子流（M2：统一会话入口，echo 无 op 信封、传输类首帧 META open） ----------

/// 入站子流接受循环（FR-SESS-01：协议名即转换器注册名；每协议一条 accept 流）
pub(crate) fn spawn_accept(
    node: Arc<FabricNode>,
    control: libp2p_stream::Control,
    event_tx: mpsc::Sender<NodeEvent>,
) {
    // 强制首协议（PF v1.3 4.6.2）：AUTH 入站验证服务器，先于一切业务协议
    spawn_auth_accept(node.clone(), control.clone());
    // 组协调协议（PF v1.4 4.7.3：G 处理动作集请求；成员处理 notify 推送；共用 accept 按 op 分流）
    spawn_group_accept(node.clone(), control.clone());
    // 共享有效期到期回收定时器（7.4：G 侧双定时器冗余之一；登记方侧属批次③）
    crate::group::spawn_group_share_sweeper(node.clone());
    // echo 联调协议（无 op 信封）
    spawn_proto_accept(
        node.clone(),
        control.clone(),
        crate::behaviour::ECHO_PROTO.to_string(),
        event_tx.clone(),
        false,
    );
    // 传输类转换器（M2：/peercap/tcp|udp|uds|serial，首帧 META open）
    for proto in node.convert.registry.protos() {
        if proto != crate::behaviour::ECHO_PROTO {
            spawn_proto_accept(node.clone(), control.clone(), proto.to_string(), event_tx.clone(), true);
        }
    }
}

/// AUTH 协议入站接受循环（PF v1.3 4.6.2：每条连接先过口令验证，通过后自动登记授权）
fn spawn_auth_accept(node: Arc<FabricNode>, mut control: libp2p_stream::Control) {
    tokio::spawn(async move {
        let protocol = match StreamProtocol::try_from_owned(crate::auth::AUTH_PROTO.to_string()) {
            Ok(p) => p,
            Err(_) => return,
        };
        let mut incoming = match control.accept(protocol) {
            Ok(inc) => inc,
            Err(e) => {
                tracing::error!(err = %e, "auth 入站接受失败");
                return;
            }
        };
        while let Some((peer, stream)) = incoming.next().await {
            let node = node.clone();
            tokio::spawn(async move {
                crate::auth::handle_auth_inbound(node, peer, stream).await;
            });
        }
    });
}

/// 组协调协议入站接受（PF v1.4 4.7.3：G 与成员共用 accept，op 分流见 handle_group_inbound）
fn spawn_group_accept(node: Arc<FabricNode>, mut control: libp2p_stream::Control) {
    tokio::spawn(async move {
        let protocol = match StreamProtocol::try_from_owned(crate::group::GROUP_PROTO.to_string()) {
            Ok(p) => p,
            Err(_) => return,
        };
        let mut incoming = match control.accept(protocol) {
            Ok(inc) => inc,
            Err(e) => {
                tracing::error!(err = %e, "group 入站接受失败");
                return;
            }
        };
        while let Some((peer, stream)) = incoming.next().await {
            let node = node.clone();
            tokio::spawn(async move {
                crate::group::handle_group_inbound(node, peer, stream).await;
            });
        }
    });
}

fn spawn_proto_accept(
    node: Arc<FabricNode>,
    mut control: libp2p_stream::Control,
    proto: String,
    event_tx: mpsc::Sender<NodeEvent>,
    needs_open_meta: bool,
) {
    tokio::spawn(async move {
        let mut incoming = match StreamProtocol::try_from_owned(proto.clone())
            .map_err(|e| FabricError::Config(e.to_string()))
            .and_then(|p| control.accept(p).map_err(|e| FabricError::Config(e.to_string())))
        {
            Ok(incoming) => incoming,
            Err(e) => {
                tracing::error!(%proto, err = %e, "入站子流接受失败");
                return;
            }
        };
        while let Some((peer, stream)) = incoming.next().await {
            let node = node.clone();
            let event_tx = event_tx.clone();
            let proto = proto.clone();
            tokio::spawn(async move {
                if let Err(e) = session_entry(node, event_tx, peer, stream, proto, needs_open_meta).await {
                    tracing::warn!(err = %e, "入站会话异常结束");
                }
            });
        }
    });
}

/// 入站会话统一入口：准入四道防线（注册表 → 预算 → Gate）+ Pending 计时（FR-GATE-04）+
/// 会话内 Gate 周期复核（FR-GATE-03③）+ 优雅停机 CLOSE + 会话事件（FR-SESS-06）。
async fn session_entry(
    node: Arc<FabricNode>,
    event_tx: mpsc::Sender<NodeEvent>,
    peer_lp: libp2p::PeerId,
    stream: libp2p::Stream,
    proto: String,
    needs_open_meta: bool,
) -> Result<(), FabricError> {
    let peer = PeerId::new(peer_lp.to_string());
    let mut io = SessionIo::new(Box::new(stream.compat()));

    // 第零道防线（PF v1.3 4.6.2 强制首协议）：未通过口令验证的连接拒开业务子流
    if !node.auth.verified.is_verified(&peer_lp.to_string()) {
        tracing::info!(peer = %peer_lp, %proto, "未验证连接拒开业务子流（强制首协议）");
        if let Ok(f) = Frame::close("auth required: 需先通过口令验证（PF v1.3 4.6）") {
            let _ = io.writer.send(f).await;
        }
        return Ok(());
    }

    // 第二道防线：传输类首帧 = META open 信封；未认证预算先于一切策略执行（FR-SESS-05）
    let mut params = String::new();
    if needs_open_meta {
        let frame = match tokio::time::timeout(OPEN_TIMEOUT, io.reader.next()).await {
            Err(_) => return Ok(()),
            Ok(None) | Ok(Some(Err(_))) => return Ok(()),
            Ok(Some(Ok(f))) => f,
        };
        let charged = frame.payload.len() + fabric_convert::frame::HEADER_LEN;
        // 预算先于一切策略执行（FR-SESS-05）：per-peer 台账跨子流累计（PF §5.3），超限断连（NET-003）
        if node
            .convert
            .budget_ledger
            .charge(&node.convert.budget, &peer.to_string(), charged)
            == BudgetVerdict::Exceeded
        {
            // 超限直接断连整条连接（NET-003），而非仅丢弃子流
            let _ = node.cmd_tx.send(Command::Disconnect { peer: peer_lp.to_string() }).await;
            return Err(FabricError::ProtocolViolation(
                "未认证流量预算超限（FR-SESS-05 / NET-003）".into(),
            ));
        }
        if frame.kind != FrameKind::Meta {
            return Err(FabricError::ProtocolViolation("首帧须为 META open 信封".into()));
        }
        params = OpenRequest::parse(&frame.payload)?.target;
    }

    // 第三道防线：Gate 准入（Pending 挂起计时，超时即 Deny；拒绝不产生任何出站连接，AC-M2-04）
    let req = StreamRequest {
        peer: peer.clone(),
        proto: proto.clone(),
        op: if needs_open_meta { Some("open".into()) } else { None },
        params: params.clone(),
    };
    let pending_timeout = Duration::from_secs(node.config().pending_timeout_secs);
    match resolve_gate(&node.convert.gate, &req, pending_timeout).await {
        GateDecision::Allow => {
            // 首次 Gate 放行后停止未认证计费（PF §5.3：预算只在放行前生效）
            node.convert.budget_ledger.discharge(&peer.to_string());
        }
        GateDecision::Deny { reason } => {
            tracing::info!(peer = %peer, %proto, %reason, "入站子流被拒绝（零出站连接，AC-M2-04）");
            if let Ok(f) = Frame::close(format!("denied: {reason}")) {
                let _ = io.writer.send(f).await;
            }
            return Ok(());
        }
        GateDecision::Pending { .. } => unreachable!("resolve_gate 不返回 Pending"),
    }

    // 准入通过：传输类回 META ok 应答（握手完成；此后为纯数据帧）
    // 使用统计准入记账（FR-STAT-01：登记方 Gate 放行时本地记账）+ 会话起点（时长口径，FR-STAT-03）
    node.usage.record_admit(
        crate::node::ConnDirection::Inbound,
        &peer.to_string(),
        &proto,
        &params,
    );
    let started = std::time::Instant::now();
    if needs_open_meta {
        if let Ok(f) = OpenRequest::ok().encode() {
            let _ = io.writer.send(f).await;
        }
    }
    let _ = event_tx.try_send(NodeEvent::StreamInbound { peer: peer.clone(), proto: proto.clone() });

    // PF v1.5 6.14 / FD-13：ssh = tcp 端口特例——Gate 已按保留字 target="ssh" 裁决，
    // 此处解析真实出站目标 = 本机 sshd（fabric.toml [ssh] port，默认 22），TcpForward
    // 同款搬运与限速；簿记/使用统计仍记保留字 "ssh"（授权语义单元口径）
    let converter_params = if proto == "/peercap/tcp/1.0.0" && params == "ssh" {
        format!("127.0.0.1:{}", node.config().ssh_port)
    } else {
        params.clone()
    };

    // 会话簿记 + converter open（open 返回即会话结束，PF 6.1）
    let sid = node.next_session_id();
    let stats = Arc::new(SessionStats::default());
    let (close_tx, mut close_rx) = mpsc::channel::<()>(1);
    node.register_session(
        sid,
        crate::node::SessionHandle {
            close_tx,
            peer: peer.to_string(),
            proto: proto.clone(),
            target: params.clone(),
            direction: crate::node::ConnDirection::Inbound,
            via_relay: node.peer_via_relay(&peer.to_string()),
            stats: stats.clone(),
        },
    );

    let converter = node
        .convert
        .registry
        .get(&proto)
        .ok_or_else(|| FabricError::Config(format!("协议 {proto} 未注册")))?;

    // 违规治理（FR-SESS-04）：帧解码失败计违规，累计 3 次断连并上抛事件
    let violation_tracker = std::sync::Arc::new(std::sync::Mutex::new(ViolationTracker::new()));
    let violation_tx = event_tx.clone();
    let violation_peer = peer.clone();
    let on_violation: Arc<dyn Fn(String) -> bool + Send + Sync> = Arc::new(move |kind| {
        let count = violation_tracker.lock().expect("poisoned").record();
        let _ = violation_tx.try_send(NodeEvent::Violation {
            peer: violation_peer.clone(),
            kind: kind.clone(),
            count,
        });
        count >= fabric_convert::violation::MAX_VIOLATIONS
    });

    let ctx = SessionCtx {
        session_id: sid,
        peer: peer.clone(),
        proto: proto.clone(),
        params: converter_params,
        limits: Limits::default(),
        stats,
        on_violation: Some(on_violation),
    };
    let stats = ctx.stats.clone();
    let conv = converter.clone();
    let task = tokio::spawn(async move { conv.open(ctx, io).await });

    // 会话内 Gate 周期复核（FR-GATE-03③：默认 30s，Deny 即撤回强拆）
    let recheck = tokio::spawn(recheck_loop(
        node.convert.gate.clone(),
        req,
        converter.clone(),
        sid.to_string(),
    ));

    tokio::pin!(task);
    let mut open_result: Result<(), FabricError> = Ok(());
    let mut shutdown = false;
    let reason = tokio::select! {
        _ = close_rx.recv() => {
            shutdown = true;
            String::new()
        }
        res = &mut task => {
            match res {
                Ok(r) => {
                    open_result = r;
                    open_result
                        .as_ref()
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "closed".to_string())
                }
                Err(_) => "aborted".to_string(),
            }
        }
    };
    if shutdown {
        // 优雅停机：强拆会话（converter.abort → 搬运循环退出）
        converter.abort(&sid.to_string());
        let _ = task.await;
    }
    let reason = if reason.is_empty() { "shutdown（FR-SRV-03 优雅停机）".to_string() } else { reason };
    recheck.abort();
    node.unregister_session(sid);
    let (bytes_tx, bytes_rx) = stats.snapshot();
    node.add_bytes(bytes_tx, bytes_rx);
    // 使用统计关闭记账（FR-STAT-01：时长/字节事实，源端视角）+ 组场景实时上报（FR-STAT-02）
    let secs = started.elapsed().as_secs();
    node.usage.record_close(
        crate::node::ConnDirection::Inbound,
        &peer.to_string(),
        &proto,
        &params,
        bytes_tx,
        bytes_rx,
        secs,
    );
    crate::usage::report_group_usage_if_group(
        &node,
        &peer.to_string(),
        &proto,
        &params,
        bytes_tx + bytes_rx,
        secs,
    );
    let _ = event_tx.try_send(NodeEvent::SessionClosed {
        peer,
        proto,
        reason,
        bytes_tx,
        bytes_rx,
    });
    open_result
}

/// Gate 决策解析（FR-GATE-04）：Pending 挂起轮询（不阻塞其他会话），超时即 Deny
async fn resolve_gate(
    gate: &Arc<dyn Gate>,
    req: &StreamRequest,
    pending_timeout: Duration,
) -> GateDecision {
    match gate.admit(req) {
        GateDecision::Pending { ticket } => {
            tracing::info!(peer = %req.peer, %ticket, "Gate Pending，挂起等待（超时 {}s）", pending_timeout.as_secs());
            let deadline = tokio::time::Instant::now() + pending_timeout;
            loop {
                tokio::time::sleep(PENDING_POLL).await;
                if tokio::time::Instant::now() >= deadline {
                    return GateDecision::Deny {
                        reason: format!("Pending 超时（FR-GATE-04：{}s 超时即 Deny）", pending_timeout.as_secs()),
                    };
                }
                match gate.admit(req) {
                    GateDecision::Pending { .. } => continue,
                    d => return d,
                }
            }
        }
        d => d,
    }
}

/// 会话内周期复核循环：Deny 即 converter.abort 强拆（Gate 撤回语义，PF 7.1）
async fn recheck_loop(
    gate: Arc<dyn Gate>,
    req: StreamRequest,
    converter: Arc<dyn Converter>,
    sid: String,
) {
    let mut tick = interval(gate.recheck_interval());
    tick.tick().await; // interval 首个 tick 立即完成，跳过
    loop {
        tick.tick().await;
        if let GateDecision::Deny { reason } = gate.admit(&req) {
            tracing::info!(%sid, %reason, "Gate 周期复核拒绝，撤回会话");
            converter.abort(&sid);
            return;
        }
    }
}

// ---------- 出站 echo 联调（AC-M1-01） ----------

/// 出站会话登记（PF v1.3 4.6.6 查询面：fabric peers 可见出站会话与字节统计）。
/// close_tx 仅为句柄占位（出站管道随子流结束自动退出，无外部强拆需求）。
fn register_outbound_session(
    node: &FabricNode,
    peer: &str,
    proto_full: &str,
    stats: Arc<SessionStats>,
) -> u64 {
    let sid = node.next_session_id();
    node.register_session(
        sid,
        crate::node::SessionHandle {
            close_tx: mpsc::channel(1).0,
            peer: peer.to_string(),
            proto: proto_full.to_string(),
            // 出站会话无资源参数语义（消费端发起；登记方双 TTL 断连只针对入站匹配）
            target: String::new(),
            direction: crate::node::ConnDirection::Outbound,
            via_relay: node.peer_via_relay(peer),
            stats,
        },
    );
    sid
}

/// 出站字节流镜像双向搬运（echo_pipe / transport_stream_pipe 共用）：上行本地读 →
/// DATA 帧（上行结束发 Close("pipe upstream end")），下行 DATA 帧 → 本地写（CLOSE /
/// 对端错误即止并 shutdown 本地写端）。任一方向结束 join 收敛（会话随子流关闭）。
async fn mirror_local_stream<R, W>(
    mut local_r: tokio::net::tcp::OwnedReadHalf,
    mut local_w: tokio::net::tcp::OwnedWriteHalf,
    mut writer: FramedWrite<W, FrameCodec>,
    reader: FramedRead<R, FrameCodec>,
) where
    W: tokio::io::AsyncWrite + Unpin,
    R: tokio::io::AsyncRead + Unpin,
{
    // 上行：本地字节 → DATA 帧（payload ≤ 1 MiB，FR-SESS-02）
    let up = async move {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match local_r.read(&mut buf).await {
                Ok(0) | Err(_) => {
                    if let Ok(f) = Frame::close("pipe upstream end") {
                        let _ = writer.send(f).await;
                    }
                    break;
                }
                Ok(n) => {
                    if let Ok(f) = Frame::data(buf[..n].to_vec()) {
                        if writer.send(f).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
    };
    // 下行：DATA 帧 → 本地字节；CLOSE 即结束
    let down = async move {
        let mut reader = reader;
        while let Some(item) = reader.next().await {
            match item {
                Ok(frame) => match frame.kind {
                    FrameKind::Data => {
                        if local_w.write_all(&frame.payload).await.is_err() {
                            break;
                        }
                    }
                    FrameKind::Close => break,
                    _ => {}
                },
                Err(_) => break,
            }
        }
        let _ = local_w.shutdown().await;
    };
    // 任一方向结束即结束（会话随子流关闭）
    tokio::join!(up, down);
}

/// 出站会话收尾簿记四连（echo_once / echo_pipe / transport_stream_pipe 共用）：
/// 注销会话 → 快照字节 → 累计上报 → 使用统计关闭记账（FR-STAT-01 消费端视角）。
fn finalize_outbound_session(
    node: &FabricNode,
    sid: u64,
    stats: &Arc<SessionStats>,
    started: std::time::Instant,
    peer: &str,
    proto: &str,
    target: &str,
) {
    node.unregister_session(sid);
    let (tx, rx) = stats.snapshot();
    node.add_bytes(tx, rx);
    node.usage.record_close(
        crate::node::ConnDirection::Outbound,
        peer,
        proto,
        target,
        tx,
        rx,
        started.elapsed().as_secs(),
    );
}

/// echo 客户端：拨号 → 等 Connected → 等口令验证 → 开子流 → 发 Data(EOM) → 收回显
pub(crate) async fn echo_once(
    node: &FabricNode,
    addr: &Multiaddr,
    msg: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, FabricError> {
    let peer = extract_peer_id(addr)
        .ok_or_else(|| FabricError::Config("地址须携带 /p2p/<PeerId> 段".into()))?
        .to_string();
    node.dial(&addr.to_string()).await?;
    node.wait_connected(&peer, timeout).await?;
    // 强制首协议（PF v1.3 4.6.4）：出站业务子流前置等待口令验证通过
    node.wait_verified(&peer, timeout).await?;

    let peer_id: libp2p::PeerId = peer.parse().expect("peer 已校验");
    let stream = open_stream_with_retry(&node.control, peer_id, protos::ECHO, timeout).await?;
    let stats = Arc::new(SessionStats::default());
    let sid = register_outbound_session(node, &peer, crate::behaviour::ECHO_PROTO, stats.clone());
    let started = std::time::Instant::now();
    let r = echo_exchange(stream, msg, timeout).await;
    finalize_outbound_session(node, sid, &stats, started, &peer, crate::behaviour::ECHO_PROTO, "");
    r
}

/// echo 隧道管道（M1 `tunnel open` 最小集，FR-CLI-01）：本地 TCP ↔ echo 子流双向搬运。
/// TcpForward 真实语义（Gate 通过后连接 target）由 M2 交付（PF 6.2）。
pub(crate) async fn echo_pipe(
    node: &FabricNode,
    addr: &Multiaddr,
    local: tokio::net::TcpStream,
    timeout: Duration,
) -> Result<(), FabricError> {
    let peer = extract_peer_id(addr)
        .ok_or_else(|| FabricError::Config("地址须携带 /p2p/<PeerId> 段".into()))?
        .to_string();
    node.dial(&addr.to_string()).await?;
    node.wait_connected(&peer, timeout).await?;
    // 强制首协议（PF v1.3 4.6.4）：出站业务子流前置等待口令验证通过
    node.wait_verified(&peer, timeout).await?;

    let peer_id: libp2p::PeerId = peer.parse().expect("peer 已校验");
    let stream = open_stream_with_retry(&node.control, peer_id, protos::ECHO, timeout).await?;
    let stats = Arc::new(SessionStats::default());
    let sid = register_outbound_session(node, &peer, crate::behaviour::ECHO_PROTO, stats.clone());
    let started = std::time::Instant::now();

    let (local_r, local_w) = local.into_split();
    let compat = stream.compat();
    let (r, w) = tokio::io::split(compat);
    mirror_local_stream(
        local_r,
        local_w,
        FramedWrite::new(w, FrameCodec),
        FramedRead::new(r, FrameCodec),
    )
    .await;
    finalize_outbound_session(node, sid, &stats, started, &peer, crate::behaviour::ECHO_PROTO, "");
    Ok(())
}

/// 开子流（连接刚建立时带重试；Control 需独占可变句柄，用克隆承载）
pub(crate) async fn open_stream_with_retry(
    control: &libp2p_stream::Control,
    peer: libp2p::PeerId,
    proto: libp2p::StreamProtocol,
    timeout: Duration,
) -> Result<libp2p::Stream, FabricError> {
    let mut ctrl = control.clone();
    let deadline = Instant::now() + timeout;
    loop {
        match ctrl.open_stream(peer, proto.clone()).await {
            Ok(s) => return Ok(s),
            Err(e) => {
                if Instant::now() >= deadline {
                    return Err(FabricError::NetUnreachable(format!("open_stream 失败: {e}")));
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

/// echo 数据交换：发 Data(EOM)，收回显直到 EOM / CLOSE
async fn echo_exchange(stream: libp2p::Stream, msg: &[u8], timeout: Duration) -> Result<Vec<u8>, FabricError> {    let (r, w) = tokio::io::split(stream.compat());
    let mut writer = FramedWrite::new(w, FrameCodec);
    let mut reader = FramedRead::new(r, FrameCodec);
    let deadline = Instant::now() + timeout;

    writer
        .send(Frame::new(FrameKind::Data, FLAG_EOM, msg.to_vec())?)
        .await
        .map_err(|e| FabricError::NetUnreachable(e.to_string()))?;

    let mut out = Vec::new();
    while Instant::now() < deadline {
        let remain = deadline.saturating_duration_since(Instant::now());
        let next = tokio::time::timeout(remain, reader.next())
            .await
            .map_err(|_| FabricError::NetUnreachable("echo 响应超时".into()))?;
        match next {
            None => return Err(FabricError::NetUnreachable("对端提前关闭".into())),
            Some(Err(e)) => return Err(FabricError::ProtocolViolation(e.to_string())),
            Some(Ok(frame)) => match frame.kind {
                FrameKind::Data => {
                    out.extend_from_slice(&frame.payload);
                    if frame.is_eom() {
                        return Ok(out);
                    }
                }
                FrameKind::Close => {
                    // 对端 Close = 拒绝/未完成回显（Gate Deny 发 Close，runtime.rs:853），
                    // 不得吞成 Ok（拒绝语义须上抛；正常回显以 EOM 结束不受影响）
                    return Err(FabricError::NetUnreachable(format!(
                        "对端拒绝: {}",
                        String::from_utf8_lossy(&frame.payload)
                    )));
                }
                _ => {}
            },
        }
    }
    Err(FabricError::NetUnreachable("echo 响应超时".into()))
}

// ---------- 出站传输类隧道（M2：tunnel open / serve [[tunnel]]，PF 6.2~6.5） ----------

/// 子流协议名解析：CLI 短名（tcp/udp/uds/serial/echo）→ 线上协议名（附录B）
fn full_proto(name: &str) -> String {
    match name {
        "tcp" => "/peercap/tcp/1.0.0".into(),
        "udp" => "/peercap/udp/1.0.0".into(),
        "uds" => "/peercap/uds/1.0.0".into(),
        "serial" => "/peercap/serial/1.0.0".into(),
        // PF v1.5 6.14 / FD-13：ssh = tcp 端口特例——线上复用 tcp 协议名，不新增协议名
        "ssh" => "/peercap/tcp/1.0.0".into(),
        "socks" => "/peercap/socks/1.0.0".into(),
        "echo" => crate::behaviour::ECHO_PROTO.into(),
        other => other.into(),
    }
}

/// 子流短名全量解析：短名 → (线上协议名, open 信封 target)。
/// socks（PF 6.13）动态目标由本地握手后填入；ssh（PF v1.5 6.14 / FD-13）target 固定
/// 保留字 "ssh"，CLI / serve 均无需 --target——提供端 Gate 按保留字裁决后解析为
/// 本机 sshd 地址（[ssh] port，默认 22）。
fn resolve_short_name(name: &str, target: &str) -> (String, String) {
    match name {
        "ssh" => (full_proto("ssh"), "ssh".into()),
        _ => (full_proto(name), target.into()),
    }
}

/// 打开传输类子流并完成 META open 握手（Allow → META ok；Deny → CLOSE，AC-M2-04）
pub(crate) async fn open_transport_stream(
    node: &FabricNode,
    addr: &Multiaddr,
    proto: &str,
    target: &str,
    timeout: Duration,
) -> Result<SessionIo, FabricError> {
    let peer = extract_peer_id(addr)
        .ok_or_else(|| FabricError::Config("地址须携带 /p2p/<PeerId> 段".into()))?
        .to_string();
    node.dial(&addr.to_string()).await?;
    node.wait_connected(&peer, timeout).await?;
    // 强制首协议（PF v1.3 4.6.4）：出站业务子流前置等待口令验证通过
    node.wait_verified(&peer, timeout).await?;

    // 短名解析（PF v1.5 6.14）：ssh → tcp 协议名 + target 保留字（CLI/serve 免 --target）
    let (proto_full, target) = resolve_short_name(proto, target);
    let peer_id: libp2p::PeerId = peer.parse().expect("peer 已校验");
    let protocol = StreamProtocol::try_from_owned(proto_full)
        .map_err(|e| FabricError::Config(e.to_string()))?;
    let stream = open_stream_with_retry(&node.control, peer_id, protocol, timeout).await?;
    let mut io = SessionIo::new(Box::new(stream.compat()));

    // 发送 open 信封（PF 6.2：Gate 准入前对端不产生任何出站连接）
    let envelope = OpenRequest::open(&target).encode()?;
    io.writer
        .send(envelope)
        .await
        .map_err(|e| FabricError::NetUnreachable(e.to_string()))?;

    // 握手应答：META ok → 就绪；CLOSE → 拒绝（含原因）
    let first = tokio::time::timeout(timeout, io.reader.next())
        .await
        .map_err(|_| FabricError::NetUnreachable("对端准入响应超时".into()))?;
    match first {
        None => Err(FabricError::NetUnreachable("对端关闭子流".into())),
        Some(Err(e)) => Err(FabricError::ProtocolViolation(e.to_string())),
        Some(Ok(frame)) => match frame.kind {
            FrameKind::Meta => Ok(io),
            FrameKind::Close => Err(FabricError::NetUnreachable(format!(
                "对端拒绝: {}",
                String::from_utf8_lossy(&frame.payload)
            ))),
            _ => Err(FabricError::ProtocolViolation("准入响应须为 META/CLOSE".into())),
        },
    }
}

/// 字节流镜像管道（tcp/uds/serial）：本地 TCP 镜像端口 ↔ 加密子流双向搬运
pub(crate) async fn transport_stream_pipe(
    node: &FabricNode,
    addr: &Multiaddr,
    proto: &str,
    target: &str,
    local: tokio::net::TcpStream,
    timeout: Duration,
) -> Result<(), FabricError> {
    // 短名解析（PF v1.5 6.14）：ssh 簿记/统计与信封同口径（proto=tcp 全名，target=保留字）
    let (proto_full, target) = resolve_short_name(proto, target);
    let SessionIo { reader, writer } =
        open_transport_stream(node, addr, proto, &target, timeout).await?;
    // 出站会话登记 + 字节统计（PF v1.3 4.6.6 查询面）
    let peer = extract_peer_id(addr)
        .ok_or_else(|| FabricError::Config("地址须携带 /p2p/<PeerId> 段".into()))?
        .to_string();
    let stats = Arc::new(SessionStats::default());
    let sid = register_outbound_session(node, &peer, &proto_full, stats.clone());
    let started = std::time::Instant::now();
    let (local_r, local_w) = local.into_split();

    mirror_local_stream(
        local_r,
        local_w,
        writer,
        reader,
    )
    .await;
    finalize_outbound_session(node, sid, &stats, started, &peer, &proto_full, &target);
    Ok(())
}

/// UDP 镜像隧道（UdpSession 客户侧，PF 6.3）：本地 UDP 端口 ↔ 数据报会话子流。
/// 回包转发给最近一次发送的本地地址（单消费者镜像语义）。
pub(crate) async fn transport_udp_pipe(
    node: &FabricNode,
    addr: &Multiaddr,
    target: &str,
    local: Arc<tokio::net::UdpSocket>,
    timeout: Duration,
) -> Result<(), FabricError> {
    let SessionIo { mut reader, mut writer } =
        open_transport_stream(node, addr, "/peercap/udp/1.0.0", target, timeout).await?;
    // 出站会话登记 + 字节统计（PF v1.3 4.6.6 查询面）
    let peer = extract_peer_id(addr)
        .ok_or_else(|| FabricError::Config("地址须携带 /p2p/<PeerId> 段".into()))?
        .to_string();
    let stats = Arc::new(SessionStats::default());
    let sid = register_outbound_session(node, &peer, "/peercap/udp/1.0.0", stats.clone());
    let started = std::time::Instant::now();
    let mut buf = vec![0u8; 64 * 1024];
    let mut last_sender: Option<SocketAddr> = None;

    loop {
        tokio::select! {
            item = reader.next() => match item {
                None | Some(Err(_)) => break,
                Some(Ok(frame)) => match frame.kind {
                    FrameKind::Data => {
                        if let Some(sa) = last_sender {
                            let _ = local.send_to(&frame.payload, sa).await;
                        }
                    }
                    FrameKind::Close => break,
                    _ => {}
                },
            },
            n = local.recv_from(&mut buf) => match n {
                Err(_) | Ok((0, _)) => break,
                Ok((n, from)) => {
                    last_sender = Some(from);
                    let Ok(f) = Frame::data(buf[..n].to_vec()) else { continue };
                    if writer.send(f).await.is_err() {
                        break;
                    }
                }
            },
        }
    }
    node.unregister_session(sid);
    let (tx, rx) = stats.snapshot();
    node.add_bytes(tx, rx);
    // 使用统计关闭记账（FR-STAT-01：消费端视角）
    node.usage.record_close(
        crate::node::ConnDirection::Outbound,
        &peer,
        "/peercap/udp/1.0.0",
        target,
        tx,
        rx,
        started.elapsed().as_secs(),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ⑫ per-peer 活跃连接登记：两条连接关一条不触发对端级清理，全关才触发
    #[test]
    fn peer_cleanup_only_after_all_connections_closed() {
        let mut conns: HashMap<String, HashSet<libp2p::swarm::ConnectionId>> = HashMap::new();
        let c1 = libp2p::swarm::ConnectionId::new_unchecked(1);
        let c2 = libp2p::swarm::ConnectionId::new_unchecked(2);

        // 两条并发连接建立登记
        conns.entry("peerA".to_string()).or_default().insert(c1);
        conns.entry("peerA".to_string()).or_default().insert(c2);

        // 关第一条：仍有活跃连接，不应触发对端级清理（verified 保留）
        assert!(!remove_conn_id(&mut conns, "peerA", c1));
        assert!(conns.contains_key("peerA"), "仍有活跃连接，登记不得清空");

        // 关第二条：全关，触发对端级清理
        assert!(remove_conn_id(&mut conns, "peerA", c2));
        assert!(!conns.contains_key("peerA"), "全关后登记应清空");
    }

    // ---------- 地址/协议名解析（2026-11-30 单测缺口补齐） ----------

    /// rendezvous 地址解析：multiaddr 直通 / IPv4 host:port → /ip4 / 域名 → /dns4 / 缺端口报错
    #[test]
    fn parse_rendezvous_addr_variants() {
        let direct = parse_rendezvous_addr("/ip4/1.2.3.4/tcp/4001").expect("multiaddr 直通");
        assert!(direct.to_string().contains("/ip4/1.2.3.4/tcp/4001"));
        let v4 = parse_rendezvous_addr("1.2.3.4:4001").expect("IPv4 host:port");
        assert_eq!(v4.to_string(), "/ip4/1.2.3.4/tcp/4001");
        let dns = parse_rendezvous_addr("example.com:4001").expect("域名 host:port");
        assert_eq!(dns.to_string(), "/dns4/example.com/tcp/4001");
        assert!(parse_rendezvous_addr("no-port-here").is_err(), "缺端口应拒绝");
    }

    /// PeerId 提取：须携带 /p2p/<id> 段
    #[test]
    fn extract_peer_id_requires_p2p_segment() {
        let pid = libp2p::PeerId::random();
        let with_id: Multiaddr = format!("/ip4/127.0.0.1/tcp/4001/p2p/{pid}").parse().expect("合法 multiaddr");
        assert_eq!(extract_peer_id(&with_id), Some(pid));
        let without: Multiaddr = "/ip4/127.0.0.1/tcp/4001".parse().expect("合法 multiaddr");
        assert_eq!(extract_peer_id(&without), None);
    }

    /// 通配监听地址仅将非特定地址映射为环回（0.0.0.0→127.0.0.1 / ::→::1）
    #[test]
    fn substitute_loopback_maps_unspecified_only() {
        let v4: Multiaddr = "/ip4/0.0.0.0/tcp/4001".parse().expect("合法 multiaddr");
        assert_eq!(substitute_loopback(&v4).to_string(), "/ip4/127.0.0.1/tcp/4001");
        let v6: Multiaddr = "/ip6/::/tcp/4001".parse().expect("合法 multiaddr");
        assert_eq!(substitute_loopback(&v6).to_string(), "/ip6/::1/tcp/4001");
        let specific: Multiaddr = "/ip4/192.168.1.5/tcp/4001".parse().expect("合法 multiaddr");
        assert_eq!(substitute_loopback(&specific).to_string(), "/ip4/192.168.1.5/tcp/4001");
    }

    /// 子流协议名解析：短名映射 + ssh 承载映射（PF v1.5 6.14）+ 完整名透传
    #[test]
    fn full_proto_short_name_and_ssh_carry_mapping() {
        assert_eq!(full_proto("tcp"), "/peercap/tcp/1.0.0");
        assert_eq!(full_proto("udp"), "/peercap/udp/1.0.0");
        assert_eq!(full_proto("uds"), "/peercap/uds/1.0.0");
        assert_eq!(full_proto("serial"), "/peercap/serial/1.0.0");
        // ssh = tcp 端口特例：线上复用 tcp 协议名，不新增协议名
        assert_eq!(full_proto("ssh"), "/peercap/tcp/1.0.0");
        assert_eq!(full_proto("socks"), "/peercap/socks/1.0.0");
        assert_eq!(full_proto("echo"), crate::behaviour::ECHO_PROTO);
        assert_eq!(full_proto("/peercap/httpapi/1.0.0"), "/peercap/httpapi/1.0.0");
    }

    /// 短名全量解析：ssh 固定保留字 target（忽略 CLI 传入），其余 target 透传
    #[test]
    fn resolve_short_name_ssh_reserved_target() {
        assert_eq!(resolve_short_name("ssh", "ignored"), ("/peercap/tcp/1.0.0".into(), "ssh".into()));
        assert_eq!(
            resolve_short_name("tcp", "127.0.0.1:22"),
            ("/peercap/tcp/1.0.0".into(), "127.0.0.1:22".into())
        );
    }
}
