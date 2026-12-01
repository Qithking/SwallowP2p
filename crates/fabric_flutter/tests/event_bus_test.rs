//! 事件总线广播分发 + 事件映射测试（批次② Behavior A/B）。
//!
//! Source: plan/backend-integration.md 批次②步骤1-2 / spec AC-6。
//! 纯逻辑单测，不依赖真实节点：EventBus 用 tokio broadcast 承载
//! NodeEvent 多订阅者分发（批次①临时丢弃循环的升级替身）。

use std::time::Duration;

use fabric::NodeEvent;
use fabric_flutter::api::{EventBus, NodeEventDto};

/// 构造测试事件（PeerId::new 直传 &str，避免多 crate From<&str> 歧义）
fn peer_connected() -> NodeEvent {
    NodeEvent::PeerConnected(fabric::PeerId::new("12D3KooWTestPeer"))
}

/// Behavior A：一个事件发布后，所有订阅者各收到一份（broadcast 多消费者语义）
#[tokio::test]
async fn bus_broadcasts_event_to_every_subscriber() {
    let bus = EventBus::new(16);
    let mut rx1 = bus.subscribe();
    let mut rx2 = bus.subscribe();

    bus.publish(peer_connected());

    let e1 = tokio::time::timeout(Duration::from_secs(1), rx1.recv())
        .await
        .expect("订阅者1未超时")
        .expect("订阅者1收到事件");
    let e2 = tokio::time::timeout(Duration::from_secs(1), rx2.recv())
        .await
        .expect("订阅者2未超时")
        .expect("订阅者2收到事件");
    assert!(
        matches!(e1, NodeEvent::PeerConnected(_)),
        "订阅者1应为 PeerConnected"
    );
    assert!(
        matches!(e2, NodeEvent::PeerConnected(_)),
        "订阅者2应为 PeerConnected"
    );
}

/// Behavior A：无订阅者发布不 panic（send Err 忽略语义，事件循环永不因无人订阅而炸）
#[tokio::test]
async fn bus_publish_without_subscribers_never_panics() {
    let bus = EventBus::new(16);
    bus.publish(peer_connected());
    bus.publish(peer_connected());
}

/// Behavior A：lag 容错——订阅者不消费、超容量发布后 recv 返回 Lagged 而非 panic。
/// Dart 侧依赖此语义：收到 Lagged/漏事件时以"重拉全量快照"兜底（触发器原则）。
#[tokio::test]
async fn bus_lagged_receiver_yields_lagged_error() {
    let bus = EventBus::new(2);
    let mut rx = bus.subscribe();

    // 容量 2 连发 3 条：最早一条被覆盖，接收端报 Lagged
    bus.publish(peer_connected());
    bus.publish(peer_connected());
    bus.publish(peer_connected());

    let err = tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .expect("未超时")
        .expect_err("应返回 Lagged");
    assert!(
        matches!(err, tokio::sync::broadcast::error::RecvError::Lagged(_)),
        "应为 Lagged 错误，实际: {err:?}"
    );
    // Lagged 后缓冲余量内的消息仍可继续消费（不炸不断流）
    let next = rx.recv().await.expect("Lagged 后可继续消费");
    assert!(matches!(next, NodeEvent::PeerConnected(_)));
}

/// Behavior B：NodeEvent 六变体 → NodeEventDto 字段一一映射（FR-BIND-04 消费面）
#[test]
fn node_event_maps_to_dto_all_variants() {
    let peer = fabric::PeerId::new("12D3KooWTestPeer");

    // 上下线两变体：仅携带 peer_id（触发器原则：事件不带状态，Dart 侧重拉快照）
    match NodeEventDto::from(NodeEvent::PeerConnected(peer.clone())) {
        NodeEventDto::PeerConnected { peer_id } => assert_eq!(peer_id, peer.as_str()),
        other => panic!("应为 PeerConnected，实际: {other:?}"),
    }
    match NodeEventDto::from(NodeEvent::PeerDisconnected(peer.clone())) {
        NodeEventDto::PeerDisconnected { peer_id } => assert_eq!(peer_id, peer.as_str()),
        other => panic!("应为 PeerDisconnected，实际: {other:?}"),
    }

    // 入站子流：peer + 协议名
    match NodeEventDto::from(NodeEvent::StreamInbound {
        peer: peer.clone(),
        proto: "/peercap/tcp/1.0.0".into(),
    }) {
        NodeEventDto::StreamInbound { peer_id, proto } => {
            assert_eq!(peer_id, peer.as_str());
            assert_eq!(proto, "/peercap/tcp/1.0.0");
        }
        other => panic!("应为 StreamInbound，实际: {other:?}"),
    }

    // 违规：peer + 类别 + 累计次数（FR-SESS-05）
    match NodeEventDto::from(NodeEvent::Violation {
        peer: peer.clone(),
        kind: "NET-003".into(),
        count: 3,
    }) {
        NodeEventDto::Violation {
            peer_id,
            kind,
            count,
        } => {
            assert_eq!(peer_id, peer.as_str());
            assert_eq!(kind, "NET-003");
            assert_eq!(count, 3);
        }
        other => panic!("应为 Violation，实际: {other:?}"),
    }

    // 会话关闭：reason + 双向字节计量完整上抛（FR-SESS-06 审计口径）
    match NodeEventDto::from(NodeEvent::SessionClosed {
        peer: peer.clone(),
        proto: "/peercap/tcp/1.0.0".into(),
        reason: "idle".into(),
        bytes_tx: 128,
        bytes_rx: 64,
    }) {
        NodeEventDto::SessionClosed {
            peer_id,
            proto,
            reason,
            bytes_tx,
            bytes_rx,
        } => {
            assert_eq!(peer_id, peer.as_str());
            assert_eq!(proto, "/peercap/tcp/1.0.0");
            assert_eq!(reason, "idle");
            assert_eq!(bytes_tx, 128);
            assert_eq!(bytes_rx, 64);
        }
        other => panic!("应为 SessionClosed，实际: {other:?}"),
    }

    // 地址变化：地址清单
    match NodeEventDto::from(NodeEvent::AddressChanged(vec![
        "/ip4/127.0.0.1/tcp/4001".into()
    ])) {
        NodeEventDto::AddressChanged { addrs } => assert_eq!(addrs.len(), 1),
        other => panic!("应为 AddressChanged，实际: {other:?}"),
    }
}
