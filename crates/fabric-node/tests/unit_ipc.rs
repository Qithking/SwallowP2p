//! 本地 IPC 查询通道集成测试（PF v1.3 4.6.6 M2 IPC）
//! 仅 unix 平台：UDS + JSON 行协议（Windows 无此通道，整文件不编译）
#![cfg(unix)]
//!
//! 覆盖：query 应答水位口径（未建链基线）与建链后 peers 视图 / 水位实时性。
//! sock 路径随节点配置进临时目录，避免并行测试对 `~/.fabric/ipc.sock` 的争用。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fabric_convert::prelude::*;
use fabric_node::{AuthConfig, FabricNode, NodeConfig, TokenStore};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

const DIAL_TIMEOUT: Duration = Duration::from_secs(10);

/// 测试组间端口偏移（m1/m2/unit_budget 同口径：进程散列基座 + 组间累加）
static PORT_SEQ: AtomicU16 = AtomicU16::new(0);

/// 临时目录（组间清理，防残留密钥/凭据污染）
fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fabric-ipc-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

fn next_base() -> u16 {
    let base = 50000u16 + ((std::process::id() % 200) as u16) * 8;
    base + PORT_SEQ.fetch_add(4, Ordering::Relaxed)
}

/// 节点配置（loopback + mdns 关闭 + 临时密钥；IPC sock 隔离进临时目录防并行争用）
fn node_config(dir: &std::path::Path, quic: u16, tcp: u16) -> NodeConfig {
    NodeConfig {
        quic_port: quic,
        tcp_port: tcp,
        mdns: false,
        dht: false,
        key_file: Some(dir.join(format!("ipc-{quic}-{tcp}.key"))),
        allow_file: Some(dir.join(format!("allow-{tcp}.toml"))),
        ipc_sock: Some(dir.join(format!("ipc-{tcp}.sock"))),
        auth: AuthConfig { tokens_file: Some(dir.join(format!("tokens-{tcp}.toml"))) },
        ..NodeConfig::default()
    }
}

/// A 端预签发服务端口令（PF v1.3 4.6.3：先于节点装配，明文仅此一次）
fn issue_token(dir: &std::path::Path, tcp_port: u16) -> String {
    let tokens_file = dir.join(format!("tokens-{tcp_port}.toml"));
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (_rec, plaintext) = tokens.create("ipc-it", false, 3600, None).expect("签发口令");
    drop(tokens);
    plaintext
}

/// 等待监听地址就绪，返回首个监听 multiaddr
async fn wait_listen(node: &FabricNode) -> String {
    for _ in 0..150 {
        if let Some(addr) = node.state().listen_addrs.first() {
            return addr.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("节点监听未就绪（wait_listen 超时）");
}

/// IPC sock 路径（与 node_config 的 key/allow 命名同目录派生）
fn ipc_sock(dir: &std::path::Path, tcp: u16) -> PathBuf {
    dir.join(format!("ipc-{tcp}.sock"))
}

/// IPC 客户端查询：连接 → 一行请求 → 一行应答 → JSON Value（JSON 行协议）
async fn ipc_query(sock: &std::path::Path) -> Option<Value> {
    let mut stream = tokio::net::UnixStream::connect(sock).await.ok()?;
    stream.write_all(b"{\"op\":\"query\"}\n").await.ok()?;
    let mut reader = tokio::io::BufReader::new(stream);
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(3), reader.read_line(&mut line))
        .await
        .ok()?
        .ok()?;
    serde_json::from_str(&line).ok()
}

/// 等待 sock 出现并查询（bind 失败仅记日志不 panic，故有 1s 就绪窗口）
async fn query_ready(sock: &std::path::Path) -> Value {
    for _ in 0..50 {
        if let Some(v) = ipc_query(sock).await {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("IPC 查询未就绪（{}）", sock.display());
}

/// 装配监听就绪的节点
async fn spawn_node(dir: &std::path::Path, quic: u16, tcp: u16) -> Arc<FabricNode> {
    let (node, _events) =
        FabricNode::new(node_config(dir, quic, tcp), None, Registry::new()).expect("节点创建失败");
    wait_listen(&node).await;
    node
}

/// 查询水位基线：未建链时连接/会话水位为 0、peers 为空、pid/peer_id 与本进程节点一致
#[tokio::test]
async fn ipc_query_reports_zero_watermark_baseline() {
    let dir = temp_dir("baseline");
    let base = next_base();
    let a = spawn_node(&dir, base, base + 1).await;

    let v = query_ready(&ipc_sock(&dir, base + 1)).await;
    assert_eq!(v["pid"].as_u64(), Some(std::process::id() as u64), "pid 应为同进程 serve");
    assert_eq!(v["peer_id"].as_str(), Some(a.peer_id().as_str()), "peer_id 应为节点身份");
    assert_eq!(v["connections_active"].as_u64(), Some(0), "未建链连接水位应为 0");
    assert_eq!(v["sessions_active"].as_u64(), Some(0), "无会话水位应为 0");
    assert_eq!(v["peers"].as_array().map(|p| p.len()), Some(0), "未建链 peers 应为空");
    assert_eq!(v["connections_via_relay"].as_u64(), Some(0), "直连不经 relay");

    let _ = a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// 建链后实时水位：connections_active ≥1、peers 视图含消费端、relay 水位为 0（直连）
#[tokio::test]
async fn ipc_query_reflects_connection_watermark() {
    let dir = temp_dir("conn");
    let base = next_base();
    let plaintext = issue_token(&dir, base + 1);
    // 消费端为纯出站（0/0 端口不监听），无需 wait_listen
    let (b, _b_events) =
        FabricNode::new(node_config(&dir, 0, 0), None, Registry::new()).expect("消费端节点创建失败");
    let a = spawn_node(&dir, base, base + 1).await;

    let a_addr = wait_listen(&a).await;
    let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    b.add_credential(&a_short, &dial_addr, &plaintext, "ipc-a");
    b.dial(&dial_addr).await.expect("拨号失败");
    b.wait_connected(&a.peer_id(), DIAL_TIMEOUT).await.expect("连接未建立");
    b.wait_verified(&a.peer_id(), DIAL_TIMEOUT).await.expect("口令验证应通过");

    let v = query_ready(&ipc_sock(&dir, base + 1)).await;
    assert!(
        v["connections_active"].as_u64().unwrap_or(0) >= 1,
        "建链后连接水位应 ≥1：{v:?}"
    );
    let peers = v["peers"].as_array().expect("peers 视图缺失");
    assert!(
        peers.iter().any(|p| p["peer_id"].as_str() == Some(b.peer_id().as_str())),
        "peers 应含消费端：{peers:?}"
    );
    assert_eq!(v["connections_via_relay"].as_u64(), Some(0), "直连不经 relay");

    b.shutdown().await.expect("B 关闭失败");
    a.shutdown().await.expect("A 关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
}
