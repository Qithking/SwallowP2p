//! AC-6 双实例联调对端（#[ignore] 手动触发）：以独立身份 dial app 节点并保持。
//!
//! 用法（app 侧先 `fabric token create` 拿明文口令，flutter run 起实例）：
//! ```
//! APP_ADDR='/ip4/127.0.0.1/udp/4001/quic-v1/p2p/<app完整peerId>' \
//! APP_SHORT=<app短id> APP_TOKEN=<明文口令> HOLD_SECS=20 \
//! cargo test -p fabric_flutter --test ac6_peer_dial -- --ignored --nocapture
//! ```
//!
//! 对端 quic/tcp 均关（端口 0，纯出站，FR-CONN-08）；[[peer]] 表填 app 地址 +
//! 口令（出站 auth 凭据，PF v1.3 4.6.4）；连接建立后对端事件流亦收到
//! PeerConnected（双向事件链路证据）；hold 结束退出 → app 侧翻转 PeerDisconnected。

use std::time::Duration;

use fabric::{short_id_of, AuthConfig, FabricNode, NodeConfig, PeerSection, Registry};

#[tokio::test]
#[ignore]
async fn ac6_dial_app_and_hold() {
    let addr = std::env::var("APP_ADDR").expect("APP_ADDR=app multiaddr（须含 /p2p/ 段）");
    let app_short = std::env::var("APP_SHORT").expect("APP_SHORT=app 短 id");
    let token = std::env::var("APP_TOKEN").expect("APP_TOKEN=明文口令");
    let hold = std::env::var("HOLD_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(20);

    // 独立临时数据目录：对端身份与 app 分离（双实例口径）
    let dir = std::env::temp_dir().join(format!("fabric-ac6-peer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let cfg = NodeConfig {
        quic_port: 0,
        tcp_port: 0,
        key_file: Some(dir.join("ed25519.key")),
        // 独立 IPC 套接字：避免覆盖 app 实例的 ~/.fabric/ipc.sock
        ipc_sock: Some(dir.join("ipc.sock")),
        auth: AuthConfig {
            tokens_file: Some(dir.join("tokens.toml")),
        },
        peers: vec![PeerSection {
            id: app_short.clone(),
            addr,
            token,
            name: "swallowdesk-app".into(),
        }],
        ..Default::default()
    };

    // gate=None → AuthAllowGate 缺省；对端纯出站不开业务子流，白名单不影响 auth
    let (node, mut rx) = FabricNode::new(cfg, None, Registry::builtin()).expect("对端节点构建失败");
    let own = node.peer_id();
    println!(
        "[peer] 对端启动 shortId={} peerId={own} → dial app {app_short}",
        short_id_of(&own).unwrap_or_default()
    );
    // [[peer]] 表只喂出站凭据（node.rs auth.targets.load_config）；拨号显式发起（PF 8.2）
    node.dial(&node.config().peers[0].addr)
        .await
        .expect("dial 请求失败");

    // hold 窗口：观测对端侧事件流（PeerConnected 即连接建立 + auth 通过）
    let deadline = tokio::time::Instant::now() + Duration::from_secs(hold);
    let mut connected = false;
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(fabric::NodeEvent::PeerConnected(p))) =
            tokio::time::timeout(Duration::from_secs(1), rx.recv()).await
        {
            println!("[peer] PeerConnected {}（对端侧事件流证据）", p.as_str());
            connected = true;
        }
    }
    assert!(
        connected,
        "hold 窗口内未收到 PeerConnected——连接/auth 未建立"
    );
    println!("[peer] hold 结束退出 → app 侧应翻转 PeerDisconnected 并重拉快照");
}
