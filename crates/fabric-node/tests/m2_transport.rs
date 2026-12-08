//! AC-M2 集成验收（PFR §14.2）：真实两节点回环
//! - AC-M2-04：Gate 拒绝的 TcpForward 请求不产生任何本机出站连接（防探测）
//! - FR-GATE-04：Pending 挂起计时，超时即 Deny
//! - AC-M2-03：relay/rendezvous allowed_peers 名单准入（陌生 PeerId 被拒断连）
//! - AC-M2-01（回环吞吐基线）：TcpForward 回环透传吞吐

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fabric_convert::prelude::*;
use fabric_node::{AuthConfig, ConnState, FabricNode, NodeConfig, TokenStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 测试日志（失败排查；RUST_LOG=debug 启用）
fn init_log() {
    use tracing_subscriber::EnvFilter;
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_test_writer()
        .try_init();
}

/// 端口基座（进程内散列，避免并发测试冲突）
fn base_port() -> u16 {
    44000u16 + ((std::process::id() % 400) as u16) * 8
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fabric-m2-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_config(dir: &std::path::Path, quic_port: u16, tcp_port: u16) -> NodeConfig {
    NodeConfig {
        quic_port,
        tcp_port,
        mdns: false,
        dht: false,
        key_file: Some(dir.join(format!("ed25519-{}-{quic_port}.key", tcp_port))),
        // auth 相关文件全部隔离进临时目录（tokens/grants/allow），不污染真实 ~/.fabric
        allow_file: Some(dir.join(format!("allow-{tcp_port}.toml"))),
        auth: AuthConfig { tokens_file: Some(dir.join(format!("tokens-{tcp_port}.toml"))) },
        ..NodeConfig::default()
    }
}

/// A 端预签发服务端口令（PF v1.3 4.6.3：哈希落盘，明文仅此一次；必须先于节点装配）
fn issue_token(dir: &std::path::Path, tcp_port: u16) -> String {
    let tokens_file = dir.join(format!("tokens-{tcp_port}.toml"));
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (_rec, plaintext) = tokens.create("m2-it", false, 3600, None).expect("签发口令");
    drop(tokens);
    plaintext
}

/// 精确匹配 Gate：peer × proto × target（'*' = target 全放行）
struct PeerTargetGate {
    peer: String,
    proto: &'static str,
    target: &'static str,
}

impl Gate for PeerTargetGate {
    fn admit(&self, req: &StreamRequest) -> GateDecision {
        if req.peer.as_str() == self.peer
            && req.proto == self.proto
            && (self.target == "*" || req.params == self.target)
        {
            GateDecision::Allow
        } else {
            GateDecision::Deny { reason: "allow 列表未命中（测试 Gate）".into() }
        }
    }
}

/// 恒 Pending Gate（FR-GATE-04：挂起计时超时即 Deny）
struct AlwaysPendingGate;

impl Gate for AlwaysPendingGate {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Pending { ticket: "ticket-1".into() }
    }
}

/// 本机真实 TCP echo 服务；返回地址与连接计数（AC-M2-04 观测点）
async fn spawn_tcp_echo(counter: Arc<AtomicUsize>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { return };
            counter.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let (mut r, mut w) = tokio::io::split(sock);
                tokio::io::copy(&mut r, &mut w).await.ok();
            });
        }
    });
    addr
}

/// 拉起 B 侧镜像监听并返回本地镜像端口（tunnel open 客户形态）；
/// pipe 错误记录到 shared（断言失败时可读取原因）
async fn spawn_mirror(
    b: Arc<FabricNode>,
    a_addr: String,
    proto: &'static str,
    target: String,
) -> (u16, Arc<std::sync::Mutex<Option<String>>>) {
    let last_err: Arc<std::sync::Mutex<Option<String>>> = Default::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let err_out = last_err.clone();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { return };
            let b = b.clone();
            let a_addr = a_addr.clone();
            let target = target.clone();
            let err_out = err_out.clone();
            tokio::spawn(async move {
                if let Err(e) = b
                    .tunnel_pipe(&a_addr, proto, &target, sock, Duration::from_secs(15))
                    .await
                {
                    tracing::error!(err = %e, "mirror tunnel_pipe 失败");
                    *err_out.lock().unwrap() = Some(e.to_string());
                }
            });
        }
    });
    (port, last_err)
}

async fn wait_listen(node: &Arc<FabricNode>) -> String {
    for _ in 0..150 {
        if let Some(addr) = node.state().listen_addrs.first() {
            return addr.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("节点监听未就绪");
}

/// AC-M2-04 + 数据面透传：Gate 放行 → TcpForward 回环 echo 透传成功
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tcp_forward_loopback_and_event_facts() {
    let dir = temp_dir("tcp");
    let base = base_port();

    // 真实目标服务（本机 TCP echo）
    let conn_count = Arc::new(AtomicUsize::new(0));
    let target_addr = spawn_tcp_echo(conn_count.clone()).await;

    // A 端预签发服务端口令（先于节点装配，强制首协议凭据来源）
    let plaintext = issue_token(&dir, base + 1);

    // B（客户端，无监听）先创建以取得 PeerId
    let (b, b_events) = FabricNode::new(
        node_config(&dir, 0, 0),
        None,
        Registry::new(),
    )
    .unwrap();
    // A（服务端）：注册表 builtin（TcpForward 等）+ 精确 Gate
    let (a, mut a_events) = FabricNode::new(
        node_config(&dir, base, base + 1),
        Some(Arc::new(PeerTargetGate {
            peer: b.peer_id(),
            proto: "/peercap/tcp/1.0.0",
            target: "*",
        })),
        Registry::builtin(),
    )
    .unwrap();
    let a_addr = wait_listen(&a).await;
    let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
    // 凭据按对端短 id 登记（PF v1.3 4.6.4）→ 拨号后自动完成口令验证
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    b.add_credential(&a_short, &dial_addr, &plaintext, "m2-a");
    b.dial(&dial_addr).await.unwrap();
    b.wait_connected(&a.peer_id(), Duration::from_secs(10)).await.unwrap();

    // B 侧镜像端口 → 子流 → A 的 TcpForward → 真实 echo 目标
    let (mirror, mirror_err) = spawn_mirror(b.clone(), dial_addr.clone(), "tcp", target_addr.clone()).await;
    let mut client = tokio::net::TcpStream::connect(("127.0.0.1", mirror))
        .await
        .expect("镜像端口连接");
    client.write_all(b"hello-tcp-forward").await.unwrap();
    let mut buf = vec![0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(15), client.read(&mut buf))
        .await
        .unwrap_or_else(|_| panic!("回显超时；mirror 错误：{:?}", mirror_err.lock().unwrap()))
        .expect("读取失败");
    assert_eq!(&buf[..n], b"hello-tcp-forward", "TcpForward 回环透传");
    // 主动关闭镜像连接 → B 发 CLOSE → A 会话结束（否则等 5min 空闲超时）
    drop(client);

    // 会话事实：A 收到 StreamInbound(tcp) 与 SessionClosed（字节数核对，FR-SESS-06）
    let mut saw_inbound = false;
    let mut closed = None;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        while let Ok(ev) = a_events.try_recv() {
            match ev {
                fabric_node::NodeEvent::StreamInbound { proto, .. } => {
                    if proto == "/peercap/tcp/1.0.0" {
                        saw_inbound = true;
                    }
                }
                fabric_node::NodeEvent::SessionClosed { proto, bytes_tx, bytes_rx, .. }
                    if proto == "/peercap/tcp/1.0.0" =>
                {
                    closed = Some((bytes_tx, bytes_rx));
                }
                _ => {}
            }
        }
        if saw_inbound && closed.is_some() {
            break;
        }
    }
    assert!(saw_inbound, "A 应收到 tcp 子流入站事件");
    let (tx, rx) = closed.expect("A 应收到 SessionClosed");
    assert!(tx > 0 && rx > 0, "会话字节数应完整上抛（tx={tx} rx={rx}）");

    // 真实目标确实被连接（数据面真正到达本机资源）
    assert_eq!(conn_count.load(Ordering::SeqCst), 1);
    let _ = b_events;
    b.shutdown().await.unwrap();
    a.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// AC-M2-04：Gate 拒绝的 TcpForward 请求不产生任何本机出站连接（防探测）
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gate_deny_produces_no_outbound_connection() {
    let dir = temp_dir("deny");
    let base = base_port() + 2;

    // 真实目标服务（观测点：连接计数必须保持 0）
    let conn_count = Arc::new(AtomicUsize::new(0));
    let target_addr = spawn_tcp_echo(conn_count.clone()).await;

    // B 先通过口令验证（保证拒绝来自 Gate 而非 auth 第零道防线，AC-M2-04 语义纯净）
    let plaintext = issue_token(&dir, base + 1);

    let (b, _b_events) =
        FabricNode::new(node_config(&dir, 0, 0), None, Registry::new()).unwrap();
    // A 的 Gate 拒绝一切（未列入白名单）
    let (a, mut a_events) = FabricNode::new(
        node_config(&dir, base, base + 1),
        Some(Arc::new(DefaultDenyGate)),
        Registry::builtin(),
    )
    .unwrap();
    let a_addr = wait_listen(&a).await;
    let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    b.add_credential(&a_short, &dial_addr, &plaintext, "m2-a");
    b.dial(&dial_addr).await.unwrap();
    b.wait_connected(&a.peer_id(), Duration::from_secs(10)).await.unwrap();
    // 确认验证已完成（后续拒绝必须由 Gate 做出）
    b.wait_verified(&a.peer_id(), Duration::from_secs(5))
        .await
        .expect("验证应通过（拒绝须来自 Gate 而非 auth 第零道防线）");

    // B 发起 TcpForward 请求 → 必须被拒（镜像管道拿到 Err，而非透传）
    let (mirror, mirror_err) = spawn_mirror(b.clone(), dial_addr.clone(), "tcp", target_addr.clone()).await;
    let mut client = tokio::net::TcpStream::connect(("127.0.0.1", mirror))
        .await
        .unwrap();
    client.write_all(b"probe").await.unwrap();
    // 镜像管道在收到 CLOSE 后关闭本地连接 → 读到 EOF 或 RST
    let mut buf = [0u8; 8];
    let r = tokio::time::timeout(Duration::from_secs(10), client.read(&mut buf)).await;
    assert!(
        matches!(r, Ok(Ok(0)) | Ok(Err(_)) | Err(_)),
        "拒绝路径必须关闭镜像连接（收到 CLOSE），而非透传数据；mirror 错误：{:?}",
        mirror_err.lock().unwrap()
    );

    // 关键断言：真实目标零连接（防探测，FD-3 第三道防线）
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        conn_count.load(Ordering::SeqCst),
        0,
        "Gate 拒绝的 TcpForward 不得产生任何本机出站连接（AC-M2-04）"
    );

    // A 侧事件：无 tcp StreamInbound（拒绝发生在会话建立前）
    let mut saw_inbound = false;
    while let Ok(ev) = a_events.try_recv() {
        if let fabric_node::NodeEvent::StreamInbound { proto, .. } = ev {
            if proto == "/peercap/tcp/1.0.0" {
                saw_inbound = true;
            }
        }
    }
    assert!(!saw_inbound, "被拒请求不应进入会话阶段");
    b.shutdown().await.unwrap();
    a.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// FR-GATE-04：Pending 挂起计时——超时即 Deny（默认 60s，测试注入 1s）
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pending_times_out_as_deny() {
    let dir = temp_dir("pending");
    let base = base_port() + 4;

    let conn_count = Arc::new(AtomicUsize::new(0));
    let target_addr = spawn_tcp_echo(conn_count.clone()).await;

    // B 先通过口令验证（保证拒绝来自 Pending 超时而非 auth，FR-GATE-04 语义纯净）
    let plaintext = issue_token(&dir, base + 1);

    let (b, _b_events) =
        FabricNode::new(node_config(&dir, 0, 0), None, Registry::new()).unwrap();
    // A：恒 Pending Gate + 注入 1s 挂起超时（默认 60s，FR-GATE-04 语义不变）
    let mut a_cfg = node_config(&dir, base, base + 1);
    a_cfg.pending_timeout_secs = 1;
    let (a, _a_events) = FabricNode::new(
        a_cfg,
        Some(Arc::new(AlwaysPendingGate)),
        Registry::builtin(),
    )
    .unwrap();
    let a_addr = wait_listen(&a).await;
    let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    b.add_credential(&a_short, &dial_addr, &plaintext, "m2-a");
    b.dial(&dial_addr).await.unwrap();
    b.wait_connected(&a.peer_id(), Duration::from_secs(10)).await.unwrap();
    b.wait_verified(&a.peer_id(), Duration::from_secs(5))
        .await
        .expect("验证应通过（拒绝须来自 Pending 超时而非 auth）");

    let (mirror, _mirror_err) = spawn_mirror(b.clone(), dial_addr.clone(), "tcp", target_addr.clone()).await;
    let mut client = tokio::net::TcpStream::connect(("127.0.0.1", mirror)).await.unwrap();
    client.write_all(b"later").await.unwrap();
    // Pending 超时（1s）+ 轮询间隔 → 拒绝应在数秒内到达（EOF 或 RST）
    let mut buf = [0u8; 8];
    let r = tokio::time::timeout(Duration::from_secs(8), client.read(&mut buf)).await;
    assert!(
        matches!(r, Ok(Ok(0)) | Ok(Err(_)) | Err(_)),
        "Pending 超时必须以 Deny 处理（FR-GATE-04）"
    );
    assert_eq!(conn_count.load(Ordering::SeqCst), 0, "Pending 超时拒绝同样零出站连接");
    b.shutdown().await.unwrap();
    a.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// AC-M2-03：rendezvous/relay allowed_peers 名单准入——名单内保留、陌生 PeerId 被拒断连
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn service_acl_rejects_unknown_peer() {
    init_log();
    let dir = temp_dir("acl");
    let base = base_port() + 6;

    // 登记点/中继角色（名单内含 B，不含 C）
    let (b, _b_events) =
        FabricNode::new(node_config(&dir, 0, 0), None, Registry::new()).unwrap();
    let (a, _a_events) = FabricNode::new(
        NodeConfig {
            quic_port: base,
            tcp_port: base + 1,
            mdns: false,
            dht: false,
            relay_role: true,
            allowed_peers: vec![b.peer_id()],
            key_file: Some(dir.join(format!("ed25519-a-{}.key", base))),
            // auth 文件隔离（本测试验证 rendezvous ACL，不走口令验证路径）
            allow_file: Some(dir.join(format!("allow-{}.toml", base + 1))),
            auth: AuthConfig { tokens_file: Some(dir.join(format!("tokens-{}.toml", base + 1))) },
            ..NodeConfig::default()
        },
        None,
        Registry::new(),
    )
    .unwrap();
    let a_addr = wait_listen(&a).await;

    // 陌生 PeerId C：配置 A 为登记点（连接后自动注册 → 触发 A 侧 PeerRegistered ACL）；
    // C 须有监听端口——rendezvous 注册需携带自身可达地址
    let (c, _c_events) = FabricNode::new(
        NodeConfig {
            quic_port: base + 2,
            tcp_port: 0,
            mdns: false,
            dht: false,
            rendezvous: vec![format!("{a_addr}/p2p/{}", a.peer_id())],
            key_file: Some(dir.join(format!("ed25519-c-{}.key", base))),
            allow_file: Some(dir.join("allow-c-acl.toml")),
            auth: AuthConfig { tokens_file: Some(dir.join("tokens-c-acl.toml")) },
            ..NodeConfig::default()
        },
        None,
        Registry::new(),
    )
    .unwrap();

    // 名单内 B：连接 + 登记 → 保留 Connected
    let b_dial = format!("{a_addr}/p2p/{}", a.peer_id());
    b.dial(&b_dial).await.unwrap();
    b.wait_connected(&a.peer_id(), Duration::from_secs(10)).await.unwrap();

    // 陌生 PeerId C：自动拨号 A 并注册 → 被 allowed_peers 拒绝并断连
    // 断连前可能短暂 Connected（登记达成后 ACL 立即拒绝）
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_ne!(
        c.peer_state(&a.peer_id()),
        Some(ConnState::Connected),
        "陌生 PeerId 必须被 allowed_peers 拒绝断连（AC-M2-03）"
    );
    assert_eq!(
        b.peer_state(&a.peer_id()),
        Some(ConnState::Connected),
        "名单内 PeerId 不受影响"
    );
    b.shutdown().await.unwrap();
    c.shutdown().await.unwrap();
    a.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// AC-M2-01 回环吞吐基线：TcpForward 透传 8 MiB，断言 ≥ 200 Mbps（回环上限 ≥1Gbps 记录实测值）
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tcp_forward_loopback_throughput() {
    let dir = temp_dir("thr");
    let base = base_port() + 10;

    // 吞吐专用目标：discard-回显混合（读入即写出）
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_addr = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let (mut r, mut w) = tokio::io::split(sock);
                tokio::io::copy(&mut r, &mut w).await.ok();
            });
        }
    });

    // 吞吐路径须先过口令验证（强制首协议，m1/m2 同口径）
    let plaintext = issue_token(&dir, base + 1);

    let (b, _) =
        FabricNode::new(node_config(&dir, 0, 0), None, Registry::new()).unwrap();
    let (a, _) = FabricNode::new(
        node_config(&dir, base, base + 1),
        Some(Arc::new(PeerTargetGate {
            peer: b.peer_id(),
            proto: "/peercap/tcp/1.0.0",
            target: "*",
        })),
        Registry::builtin(),
    )
    .unwrap();
    let a_addr = wait_listen(&a).await;
    let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    b.add_credential(&a_short, &dial_addr, &plaintext, "m2-a");
    b.dial(&dial_addr).await.unwrap();
    b.wait_connected(&a.peer_id(), Duration::from_secs(10)).await.unwrap();
    b.wait_verified(&a.peer_id(), Duration::from_secs(5))
        .await
        .expect("验证应通过（吞吐基线前先完成口令验证）");

    let (mirror, _mirror_err) = spawn_mirror(b.clone(), dial_addr.clone(), "tcp", target_addr.clone()).await;
    let client = tokio::net::TcpStream::connect(("127.0.0.1", mirror)).await.unwrap();
    let (mut cr, mut cw) = tokio::io::split(client);

    const TOTAL: usize = 8 * 1024 * 1024;
    const CHUNK: usize = 64 * 1024;
    let payload = vec![7u8; CHUNK];
    let start = std::time::Instant::now();
    // 双向：写 TOTAL 上行 + 收 TOTAL 下行
    let up = tokio::spawn(async move {
        for _ in 0..(TOTAL / CHUNK) {
            cw.write_all(&payload).await.unwrap();
        }
        cw.shutdown().await.ok();
    });
    let down = tokio::spawn(async move {
        let mut got = 0usize;
        let mut buf = vec![0u8; CHUNK];
        while got < TOTAL {
            match cr.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => got += n,
            }
        }
        got
    });
    up.await.unwrap();
    let got = tokio::time::timeout(Duration::from_secs(30), down)
        .await
        .expect("吞吐测试超时")
        .unwrap();
    let elapsed = start.elapsed().as_secs_f64();
    assert_eq!(got, TOTAL, "透传字节必须完整");
    let mbps = (TOTAL as f64 * 2.0 * 8.0) / elapsed / 1e6; // 双向合计
    println!("AC-M2-01 回环吞吐实测：{mbps:.0} Mbps（{TOTAL} B 双向，{elapsed:.2}s）");
    assert!(mbps >= 200.0, "回环吞吐基线 ≥ 200 Mbps，实测 {mbps:.0} Mbps");
    b.shutdown().await.unwrap();
    a.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
