//! 稳定性测试面扩展之一：并发 churn 压力（会话 open/close 循环）。
//!
//! 覆盖目标：高频建/拆会话下 runtime 不死锁、会话表不泄漏（sessions_active 归零）、
//! 节点在压力后仍可正常建会话。回环前置增量（跨机/实机场景见 .work/待办计划.md）。
//!
//! 口径同 unit_budget：临时目录隔离 + 端口散列偏移（本文件用 60000 段避免与其它
//! 测试二进制的 50000 段并行冲突）；会话必须以 CLOSE 帧收尾（否则 5min 空闲超时挂死进程）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fabric_convert::prelude::*;
use fabric_node::{AuthConfig, FabricNode, NodeConfig, NodeEvent, TokenStore};
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

/// 测试进程 tracing 初始化（一次；RUST_LOG 控制级别，取证并发竞态用）
static LOG_INIT: std::sync::Once = std::sync::Once::new();
fn init_test_log() {
    LOG_INIT.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .try_init();
    });
}

/// tcp 转换器线上协议名（与 TcpForward::proto 一致）
const TCP_PROTO: &str = "/peercap/tcp/1.0.0";
/// 拨号 / 子流建立 / 单帧等待超时
const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
/// 串行 churn 轮数
const SERIAL_ROUNDS: usize = 30;
/// 并发 churn 会话数
const CONCURRENCY: usize = 16;

/// 本文件独立测试二进制，端口用 60000 段 + 进程散列（与 50000 段的 unit_* 错开）
static PORT_SEQ: AtomicU16 = AtomicU16::new(0);

fn next_base() -> u16 {
    let base = 60000u16 + ((std::process::id() % 200) as u16) * 8;
    base + PORT_SEQ.fetch_add(4, Ordering::Relaxed)
}

/// 联调全放行 Gate（被测对象是 churn 稳定性，Gate 直接放行）
struct AllowAll;

impl Gate for AllowAll {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Allow
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fabric-stab-churn-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

fn node_config(dir: &std::path::Path, quic: u16, tcp: u16) -> NodeConfig {
    NodeConfig {
        quic_port: quic,
        tcp_port: tcp,
        mdns: false,
        dht: false,
        key_file: Some(dir.join(format!("churn-{quic}-{tcp}.key"))),
        allow_file: Some(dir.join(format!("allow-{tcp}.toml"))),
        auth: AuthConfig { tokens_file: Some(dir.join(format!("tokens-{tcp}.toml"))) },
        ..NodeConfig::default()
    }
}

/// A 端预签发服务端口令（明文仅此一次）
fn issue_token(dir: &std::path::Path, tcp_port: u16) -> String {
    let tokens_file = dir.join(format!("tokens-{tcp_port}.toml"));
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (_rec, plaintext) = tokens.create("churn-it", false, 3600, None).expect("签发口令");
    drop(tokens);
    plaintext
}

async fn wait_listen(node: &FabricNode) -> String {
    for _ in 0..150 {
        if let Some(addr) = node.state().listen_addrs.first() {
            return addr.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("节点监听未就绪（wait_listen 超时）");
}

/// 装配 B（消费端）→ A（提供端，TcpForward）建链 + 口令验证（unit_budget 同口径）
async fn setup_pair(
    dir: &std::path::Path,
    base: u16,
) -> (Arc<FabricNode>, Arc<FabricNode>, String, mpsc::Receiver<NodeEvent>) {
    let plaintext = issue_token(dir, base + 1);
    let (b, _b_events) =
        FabricNode::new(node_config(dir, 0, 0), None, Registry::new()).expect("消费端节点创建失败");
    let mut reg = Registry::new();
    // 并发 churn 需要 ≥ CONCURRENCY 的会话上限（默认 max_sessions=2 会在 TP-001 拒绝第 3 路）
    let tcp_cfg = fabric_convert::converters::TcpForwardConfig {
        limits: Limits { max_sessions: CONCURRENCY * 2, ..Limits::default() },
        ..fabric_convert::converters::TcpForwardConfig::default()
    };
    reg.register(Arc::new(TcpForward::new(tcp_cfg))).expect("tcp 转换器注册失败");
    let (a, a_events) = FabricNode::new(node_config(dir, base, base + 1), Some(Arc::new(AllowAll)), reg)
        .expect("提供端节点创建失败");

    let a_addr = wait_listen(&a).await;
    let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    b.add_credential(&a_short, &dial_addr, &plaintext, "churn-a");
    b.dial(&dial_addr).await.expect("消费端拨号失败");
    b.wait_connected(&a.peer_id(), DIAL_TIMEOUT).await.expect("连接未建立");
    b.wait_verified(&a.peer_id(), DIAL_TIMEOUT).await.expect("口令验证应通过");
    (b, a, dial_addr, a_events)
}

/// 本机 TCP echo 上游：接受连接后原样回显，返回监听端口
async fn spawn_echo_upstream() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("echo 上游绑定失败");
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => break,
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                loop {
                    match sock.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if sock.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
    port
}

/// 单轮 churn 会话：open → META ok → DATA 回显 → CLOSE → 读侧 EOF。
/// 任一步超时即死锁证据（DIAL_TIMEOUT 显式兜底）。
async fn churn_round(b: &FabricNode, dial_addr: &str, target: &str, round: usize) {
    let mut io = b
        .open_stream(dial_addr, TCP_PROTO, DIAL_TIMEOUT)
        .await
        .expect("子流建立失败");
    // open 信封
    let open = format!(r#"{{"op":"open","target":"{target}"}}"#);
    io.send(Frame::new(FrameKind::Meta, 0, open.into_bytes()).expect("open 帧构造"))
        .await
        .expect("open 信封发送失败");
    // 应答 ok META
    let reply = tokio::time::timeout(DIAL_TIMEOUT, io.next())
        .await
        .expect("ok 应答等待超时（会话管线死锁）")
        .expect("读侧提前 EOF")
        .expect("读帧失败");
    assert_eq!(
        reply.kind,
        FrameKind::Meta,
        "第 {round} 轮应收 ok META 应答，实际 {:?} payload={:?} 连接水位={}",
        reply.kind,
        String::from_utf8_lossy(&reply.payload),
        b.state().connections_active,
    );
    // DATA 回显
    let msg = format!("ping-{round}");
    io.send(Frame::data(msg.clone().into_bytes()).expect("data 帧构造"))
        .await
        .expect("DATA 发送失败");
    let echo = tokio::time::timeout(DIAL_TIMEOUT, io.next())
        .await
        .expect("回显等待超时（转发链路死锁）")
        .expect("读侧提前 EOF")
        .expect("读帧失败");
    assert_eq!(echo.kind, FrameKind::Data, "第 {round} 轮应收 DATA 回显");
    assert_eq!(echo.payload.as_ref(), msg.as_bytes(), "回显内容须与发送一致");
    // CLOSE 收尾（防 5min 空闲超时挂测试进程），读侧 EOF 为会话关闭证据
    io.send(Frame::close("churn done").expect("close 帧构造")).await.expect("CLOSE 发送失败");
    let end = tokio::time::timeout(DIAL_TIMEOUT, io.next())
        .await
        .expect("CLOSE 后读侧收尾等待超时");
    assert!(end.is_none(), "CLOSE 后应无后续帧（EOF），实际 {end:?}");
}

/// 等待会话表归零（无泄漏证据）；5s 窗口
async fn wait_sessions_drain(node: &FabricNode) {
    for _ in 0..50 {
        if node.state().sessions_active == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("会话未归零（sessions_active={}，疑似会话泄漏）", node.state().sessions_active);
}

/// 串行 churn：30 轮 open/回显/CLOSE 循环，每轮独立建拆会话；
/// 结束后会话表归零 + 节点仍可再建一轮（压力后健康）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn serial_churn_sessions_no_leak_no_deadlock() {
    init_test_log();
    let dir = temp_dir("serial");
    let base = next_base();
    let (b, a, dial_addr, _a_events) = setup_pair(&dir, base).await;
    let echo_port = spawn_echo_upstream().await;
    let target = format!("127.0.0.1:{echo_port}");

    for round in 1..=SERIAL_ROUNDS {
        churn_round(&b, &dial_addr, &target, round).await;
    }
    // 无泄漏：全部 CLOSE 后会话表归零；连接水位回 1（open_stream 幂等拨号，不堆积连接）
    wait_sessions_drain(&a).await;
    wait_sessions_drain(&b).await;
    assert_eq!(
        b.state().connections_active,
        1,
        "串行 churn 后消费端连接须回 1（幂等拨号不堆积），实际 {}",
        b.state().connections_active
    );
    assert_eq!(
        a.state().connections_active,
        1,
        "串行 churn 后提供端连接须回 1，实际 {}",
        a.state().connections_active
    );
    // 压力后节点仍健康：再跑一轮完整会话
    churn_round(&b, &dial_addr, &target, SERIAL_ROUNDS + 1).await;

    b.shutdown().await.expect("消费端关闭失败");
    a.shutdown().await.expect("提供端关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 并发 churn：16 路并发会话同时 open/回显/CLOSE，全部成功；
/// 结束后会话表归零（并发会话清理无泄漏、无死锁）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_churn_sessions_no_leak_no_deadlock() {
    init_test_log();
    let dir = temp_dir("concurrent");
    let base = next_base();
    let (b, a, dial_addr, mut a_events) = setup_pair(&dir, base).await;
    let echo_port = spawn_echo_upstream().await;
    let target = format!("127.0.0.1:{echo_port}");

    let mut handles = Vec::new();
    for round in 1..=CONCURRENCY {
        let b = Arc::clone(&b);
        let dial_addr = dial_addr.clone();
        let target = target.clone();
        handles.push(tokio::spawn(async move {
            churn_round(&b, &dial_addr, &target, round).await;
        }));
    }
    for h in handles {
        h.await.expect("并发会话任务 panic");
    }
    // A 侧断连事实取证：并发期间不应有 PeerDisconnected（地址变更等事件属正常，忽略）
    loop {
        match a_events.try_recv() {
            Ok(NodeEvent::PeerDisconnected(peer)) => {
                panic!("并发期间提供端观测对端断连 {peer}（整连接异常死亡证据）")
            }
            Ok(_) => continue,
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                panic!("提供端事件流已关闭")
            }
        }
    }
    // 无泄漏：全部并发会话 CLOSE 后两侧会话表归零；连接水位回 1（并发拨号不产生并行连接）
    wait_sessions_drain(&a).await;
    wait_sessions_drain(&b).await;
    assert_eq!(
        b.state().connections_active,
        1,
        "并发 churn 后消费端连接须回 1（幂等拨号不产生并行连接），实际 {}",
        b.state().connections_active
    );
    assert_eq!(
        a.state().connections_active,
        1,
        "并发 churn 后提供端连接须回 1，实际 {}",
        a.state().connections_active
    );
    // 并发压力后节点仍健康
    churn_round(&b, &dial_addr, &target, CONCURRENCY + 1).await;

    b.shutdown().await.expect("消费端关闭失败");
    a.shutdown().await.expect("提供端关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
}
