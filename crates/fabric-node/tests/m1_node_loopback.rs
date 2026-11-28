//! AC-M1-01 本地回环版：两节点经回环地址互发 echo 流（mdns 关闭，直接拨号）
//!
//! 覆盖：Swarm 装配 → 监听 → 拨号建连（FR-CONN-07 状态机）→ Gate 放行 → 统一帧 echo（FR-SESS-02）。

use std::sync::Arc;
use std::time::Duration;

use fabric_convert::prelude::*;
use fabric_node::{ConnState, FabricNode, NodeConfig};

/// 联调全放行 Gate（真实策略随部署注入）
struct AllowAll;

impl Gate for AllowAll {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Allow
    }
}

fn test_config(dir: &std::path::Path, quic_port: u16, tcp_port: u16) -> NodeConfig {
    NodeConfig {
        quic_port,
        tcp_port,
        mdns: false,
        key_file: Some(dir.join(format!("ed25519-{}-{quic_port}.key", tcp_port))),
        ..NodeConfig::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_nodes_echo_over_loopback() {
    let dir = std::env::temp_dir().join(format!("fabric-node-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // 回环端口（进程内散列，避免并发测试冲突）
    let base = 41000u16 + ((std::process::id() % 500) as u16) * 4;
    let _ = std::fs::remove_dir_all(&dir.join("old"));

    // 节点 A：服务端（QUIC + TCP 双栈监听）
    let (a, mut a_events) =
        FabricNode::new(test_config(&dir, base, base + 1), Some(Arc::new(AllowAll)), Registry::new())
            .expect("节点 A 创建");
    // 节点 B：客户端（只出站，不监听）
    let (b, mut b_events) =
        FabricNode::new(test_config(&dir, 0, 0), Some(Arc::new(AllowAll)), Registry::new())
            .expect("节点 B 创建");

    // A 等待监听地址就绪
    let mut a_listen: Option<String> = None;
    for _ in 0..100 {
        if !a.state().listen_addrs.is_empty() {
            a_listen = Some(a.state().listen_addrs[0].clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let a_listen = a_listen.expect("节点 A 监听就绪");

    // B → A 拨号（地址补 /p2p/<PeerId>）
    let dial_addr = format!("{a_listen}/p2p/{}", a.peer_id());
    b.dial(&dial_addr).await.expect("拨号成功");
    b.wait_connected(&a.peer_id(), Duration::from_secs(10))
        .await
        .expect("B 到 A 建连");
    assert_eq!(b.peer_state(&a.peer_id()), Some(ConnState::Connected));

    // echo 互发（AC-M1-01：加密子流双向 echo）
    let msg = "hello PeerFabric";
    let reply = b
        .echo(&dial_addr, msg.as_bytes(), Duration::from_secs(15))
        .await
        .expect("echo 往返");
    assert_eq!(reply, msg.as_bytes());

    // 事件事实核验（入站子流事件发生在服务端 A）
    let mut a_saw_peer = false;
    let mut a_saw_stream = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        while let Ok(ev) = a_events.try_recv() {
            match ev {
                fabric_node::NodeEvent::PeerConnected(_) => a_saw_peer = true,
                fabric_node::NodeEvent::StreamInbound { .. } => a_saw_stream = true,
                _ => {}
            }
        }
        if a_saw_peer && a_saw_stream {
            break;
        }
    }
    assert!(a_saw_peer, "A 应收到 PeerConnected");
    assert!(a_saw_stream, "A 应收到 StreamInbound");
    let _ = b_events;

    // 优雅停机（FR-SRV-03）
    b.shutdown().await.expect("B 优雅停机");
    a.shutdown().await.expect("A 优雅停机");
    let _ = std::fs::remove_dir_all(&dir);
}
