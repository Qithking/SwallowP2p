//! AC-2 绑定层测试（批次③）：口令签发面 + 凭口令连接三分支。
//!
//! Source: plan/backend-integration.md 批次③步骤1-2 / spec AC-2。
//! app 节点经 api::init_with_ports 全局装配（OnceLock 进程内唯一）；
//! 对端为同进程独立 FabricNode::new 装配（不经 api 层，避免全局冲突）。
//! 分支须在单测试函数内顺序执行：NODE 全局互斥，多测试并行会互踩。
//!
//! 三分支口径（spec AC-2）：
//! 1. 凭对口令连接 → 成功，对端以固定授权形态出现在连接设备页
//! 2. 口令错 → AUTH-001 拒绝（对端快速断连，verified 永不标记）
//! 3. 对端离线 → NET-001 建连超时

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use fabric::{short_id_of, AuthConfig, FabricNode, NodeConfig, Registry, TokenStore};

use fabric_flutter::api::{self, TokenDto};

/// 进程散列测试端口段（多进程并行 cargo test 不互抢）
fn next_base() -> u16 {
    42000 + ((std::process::id() % 64) as u16) * 40
}

/// 等节点监听就绪并返回可 dial 的 loopback 地址（多网卡下 listen_addrs 顺序不定，
/// 非环回地址在双实例联调中可能不可达，优先取 /ip4/127.0.0.1/）
async fn wait_listen(node: &FabricNode, what: &str) -> String {
    for _ in 0..150 {
        let addrs = node.state().listen_addrs.clone();
        if let Some(loopback) = addrs.iter().find(|a| a.contains("/ip4/127.0.0.1/")) {
            return loopback.clone();
        }
        if !addrs.is_empty() {
            return addrs[0].clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what} 监听就绪超时");
}

/// 独立装配一个对端节点（gate=None → AuthAllowGate 缺省：口令 + allow 准入）
fn spawn_peer(dir: &Path, quic: u16, tcp: u16) -> Arc<FabricNode> {
    let cfg = NodeConfig {
        quic_port: quic,
        tcp_port: tcp,
        key_file: Some(dir.join("ed25519.key")),
        allow_file: Some(dir.join("allow.toml")),
        ipc_sock: Some(dir.join("ipc.sock")),
        auth: AuthConfig {
            tokens_file: Some(dir.join("tokens.toml")),
        },
        mdns: false,
        ..NodeConfig::default()
    };
    FabricNode::new(cfg, None, Registry::new())
        .expect("对端节点装配失败")
        .0
        .into()
}

/// 在 tokens 文件预签发一条口令返回明文（对端节点装配前写文件，AuthState 启动装载）
fn mint_token(tokens_file: &Path, name: &str) -> String {
    let mut ts = TokenStore::load(tokens_file).expect("TokenStore 装载失败");
    let (_rec, plain) = ts.create(name, false, 3600, None).expect("签发口令失败");
    plain
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ac2_token_face_and_connect_three_branches() {
    let base = next_base();
    let root = std::env::temp_dir().join(format!("ac2-{}", std::process::id()));

    // ---------- 口令面（批次③步骤1） ----------
    // app 装配（全局单节点，端口占 base/base+1）
    api::init_with_ports(Some(root.join("app").display().to_string()), base, base + 1)
        .await
        .expect("app 节点装配失败");

    // 启动签发：temp_token_rotate 清旧临时口令 + 签发新口令（明文仅返回一次）
    let issued = api::temp_token_rotate("swallowdesk".to_string(), 3600).expect("临时口令签发失败");
    assert!(!issued.token.id.is_empty(), "口令条目应有 id");
    assert!(!issued.plaintext.is_empty(), "明文仅签发时可见，不应为空");
    assert_eq!(issued.token.name, "swallowdesk");
    assert!(!issued.token.fixed, "绑定层只签临时口令（固定口令属演示断层二）");
    assert!(issued.token.expires_at > issued.token.created_at, "临时口令应有过期时间");

    // 列表含新条目；重签后旧临时条目被清理（tokens.toml 不堆积）
    let listed = api::token_list().expect("token_list 失败");
    assert!(listed.iter().any(|t: &TokenDto| t.id == issued.token.id));
    let reissued = api::temp_token_rotate("swallowdesk".to_string(), 3600).expect("临时口令重签失败");
    assert_ne!(reissued.token.id, issued.token.id, "重签应产生新条目");
    let temps = api::token_list()
        .expect("token_list 失败")
        .iter()
        .filter(|t| !t.fixed)
        .count();
    assert_eq!(temps, 1, "rotate 后临时口令应只剩一条，实际 {temps}");

    // 撤销 + 撤销不存在 id 返回 false
    assert!(api::token_revoke(reissued.token.id.clone()).expect("token_revoke 失败"));
    assert!(!api::token_revoke("no-such-id".to_string()).expect("token_revoke 失败"));

    // ---------- 连接面三分支（批次③步骤2 / spec AC-2） ----------
    // 对端 P1（对口令）/ P2（错口令分支用）：独立目录独立 tokens，端口错开。
    // 口令先于节点装配签发（auth_flow 范式：AuthState::new 装载同一 tokens 文件）
    std::fs::create_dir_all(root.join("p1")).expect("p1 目录");
    std::fs::create_dir_all(root.join("p2")).expect("p2 目录");
    let p1_token = mint_token(&root.join("p1").join("tokens.toml"), "p1-correct");
    let _p2_token = mint_token(&root.join("p2").join("tokens.toml"), "p2-correct");
    let p1 = spawn_peer(&root.join("p1"), base + 2, base + 3);
    let p2 = spawn_peer(&root.join("p2"), base + 4, base + 5);
    let p1_addr = format!("{}/p2p/{}", wait_listen(&p1, "P1").await, p1.peer_id());
    let p2_addr = format!("{}/p2p/{}", wait_listen(&p2, "P2").await, p2.peer_id());
    let p1_short = short_id_of(&p1.peer_id()).expect("P1 short_id");
    let p2_short = short_id_of(&p2.peer_id()).expect("P2 short_id");

    // 分支 1：凭对口令连接 → 成功返回对端完整 PeerId
    let connected = api::connect(p1_short.clone(), p1_addr.clone(), p1_token.clone(), 10)
        .await
        .expect("凭对口令连接应成功");
    assert_eq!(connected, p1.peer_id(), "connect 应返回对端完整 PeerId");

    // 分支 2：口令错 → AUTH-001 拒绝（对端验证失败快速断连）
    let wrong = api::connect(p2_short.clone(), p2_addr, "wrong-token".to_string(), 10)
        .await
        .expect_err("口令错应失败");
    assert!(
        wrong.to_string().contains("AUTH-001"),
        "口令错应报 AUTH-001 拒绝语义，实际: {wrong}"
    );

    // 分支 3：对端离线 → NET-001 建连超时（P1 shutdown 后地址不可达）
    p1.shutdown().await.expect("P1 shutdown 失败");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let offline = api::connect(p1_short, p1_addr, p1_token, 4)
        .await
        .expect_err("对端离线应失败");
    assert!(
        offline.to_string().contains("NET-001"),
        "对端离线应报 NET-001 建连语义，实际: {offline}"
    );
}
