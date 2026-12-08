//! node / runtime / behaviour 公开面单元测试（外部视角）：
//! identity_init 生成与幂等（FR-CLI-01）、非法密钥错误路径、multiaddr 参数校验错误路径（不触网）、
//! EchoConverter 与协议常量契约（附录B）、新节点初始查询面事实。
//! 密钥 / tokens / allow 全部隔离进临时目录；监听端口 0（不占端口）。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fabric_convert::prelude::{Converter, Registry};
use fabric_node::behaviour::protos;
use fabric_node::{AuthConfig, EchoConverter, FabricNode, NodeConfig, NodeEvent, identity_init};
use tokio::sync::mpsc;

/// 唯一临时目录（按进程 + tag 隔离，测试结束清理）
fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fabric-node-unit-{}-{tag}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 空闲节点：端口 0 双栈关闭、mdns 关、密钥/tokens/allow 全隔离（不触碰 ~/.fabric）
fn spawn_idle_node(tag: &str) -> (Arc<FabricNode>, mpsc::Receiver<NodeEvent>) {
    let dir = temp_dir(tag);
    let cfg = NodeConfig {
        quic_port: 0,
        tcp_port: 0,
        mdns: false,
        dht: false,
        key_file: Some(dir.join("ed25519.key")),
        allow_file: Some(dir.join("allow.toml")),
        auth: AuthConfig { tokens_file: Some(dir.join("tokens.toml")) },
        ..NodeConfig::default()
    };
    FabricNode::new(cfg, None, Registry::new()).expect("节点创建")
}

/// FR-CLI-01：首次生成密钥并落盘，同一文件二次调用派生同一 PeerId（幂等）
#[test]
fn identity_init_creates_then_reuses() {
    let dir = temp_dir("ident");
    let key = dir.join("ed25519.key");
    let first = identity_init(&key).expect("首启生成");
    assert!(!first.is_empty());
    assert!(key.exists(), "密钥须落盘");
    // 身份私钥落盘收紧为 0600（审计 LOW 修复）
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&key).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "身份私钥须为 0600，实际 {mode:o}");
    }
    let second = identity_init(&key).expect("二次加载");
    assert_eq!(first, second, "同一密钥文件须派生同一 PeerId（幂等）");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 密钥文件内容损坏 → identity_init 显式报错并指明解析失败
#[test]
fn identity_init_rejects_corrupt_key_file() {
    let dir = temp_dir("ident-bad");
    let key = dir.join("bad.key");
    std::fs::write(&key, b"not-a-protobuf-key").unwrap();
    let err = identity_init(&key).unwrap_err();
    assert!(
        err.to_string().contains("密钥文件解析失败"),
        "错误须指明密钥解析失败: {err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// FabricNode::new 遇损坏密钥文件：装配失败（节点不得带病启动）
#[test]
fn fabric_node_new_rejects_corrupt_key() {
    let dir = temp_dir("node-bad");
    let key = dir.join("bad.key");
    std::fs::write(&key, b"garbage").unwrap();
    let cfg = NodeConfig {
        key_file: Some(key),
        quic_port: 0,
        tcp_port: 0,
        mdns: false,
        dht: false,
        ..NodeConfig::default()
    };
    // map(|_| ())：仅关心 Result 的错误分支，避免对内部结构做 Debug 约束
    let r = FabricNode::new(cfg, None, Registry::new()).map(|_| ());
    let err = r.unwrap_err();
    assert!(err.to_string().contains("密钥文件解析失败"), "须指明密钥解析失败: {err}");
}

/// dial 参数校验：无法解析的 multiaddr 在拨号前即拒绝（不产生网络动作）
#[tokio::test]
async fn dial_rejects_unparseable_multiaddr() {
    let (node, _ev) = spawn_idle_node("dial-bad");
    let err = node.dial("不是-multiaddr").await.unwrap_err();
    assert!(
        err.to_string().contains("multiaddr"),
        "参数校验错误须上报 multiaddr 解析失败: {err}"
    );
    node.shutdown().await.unwrap();
}

/// echo 参数校验：无法解析的 multiaddr 直接报错（不触网）
#[tokio::test]
async fn echo_rejects_unparseable_multiaddr() {
    let (node, _ev) = spawn_idle_node("echo-bad");
    let r = node.echo("still-not-a-multiaddr", b"x", Duration::from_secs(1)).await;
    assert!(r.is_err());
    node.shutdown().await.unwrap();
}

/// open_stream：地址合法但缺 /p2p/<PeerId> 段 → 拨号前拒绝（PF v1.3 4.6 口径，与 echo/tunnel 一致）
#[tokio::test]
async fn open_stream_requires_p2p_segment() {
    let (node, _ev) = spawn_idle_node("open-nop2p");
    let r = node
        .open_stream("/ip4/127.0.0.1/tcp/1", "/peercap/echo/1.0.0", Duration::from_secs(1))
        .await
        .map(|_| ());
    let err = r.unwrap_err();
    assert!(
        err.to_string().contains("/p2p"),
        "须提示地址须携带 /p2p/<PeerId> 段: {err}"
    );
    node.shutdown().await.unwrap();
}

/// EchoConverter 契约：proto 与 behaviour 常量一致、值挂附录B 登记、describe 非空
#[test]
fn echo_converter_contract() {
    let conv = EchoConverter;
    assert_eq!(conv.proto(), fabric_node::behaviour::ECHO_PROTO);
    assert_eq!(conv.proto(), "/peercap/echo/1.0.0", "echo 协议名挂附录B 登记");
    assert!(!conv.describe().is_empty());
}

/// 协议常量契约：StreamProtocol 与字符串形式一致、L2 命名空间现状值
#[test]
fn protocol_constants_match_appendix_b() {
    assert_eq!(
        protos::ECHO.as_ref(),
        fabric_node::behaviour::ECHO_PROTO,
        "StreamProtocol 与字符串形式一致"
    );
    assert_eq!(fabric_node::behaviour::RENDEZVOUS_NAMESPACE, "fabric");
}

/// 新节点初始查询面事实（PF v1.3 4.6.6）：无连接/无会话/未验证/未封禁/无发现/无监听
#[tokio::test]
async fn fresh_node_initial_query_facts() {
    let (node, _ev) = spawn_idle_node("fresh");
    let peer = node.peer_id();
    assert!(!peer.is_empty());
    assert_eq!(node.peer_state("12D3KooWUnknown"), None);
    assert_eq!(node.peer_state(&peer), None, "自身亦无连接状态");
    assert!(!node.is_verified(&peer));
    assert!(!node.is_auth_banned(&peer));
    assert!(node.known_peers().is_empty());
    assert!(node.peers_snapshot().is_empty());
    assert!(node.state().listen_addrs.is_empty(), "端口 0 双栈关闭，无监听地址");
    node.shutdown().await.unwrap();
}
