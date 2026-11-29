//! id+口令认证两端集成测试（PF v1.3 4.6 / TC-F-AUTH-02~05）
//!
//! 场景：口令错误断连（AUTH-002）/ 未验证拒业务（AUTH-004）/ 过期连带撤销（AUTH-005）/
//! 失败限速封禁（AUTH-003）。服务端 A 预签发口令；客户端 B 持凭据拨号；
//! tokens/grants/allow 全部隔离进临时目录，回环端口按进程散列分配。

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fabric_convert::prelude::*;
use fabric_node::{AuthConfig, FabricNode, NodeConfig, TokenStore};

/// 测试端口分配：每个测试独占 4 端口（A quic + A tcp + 预留），42000 段
fn next_base() -> u16 {
    static SEQ: AtomicU16 = AtomicU16::new(0);
    42000 + ((std::process::id() % 50) as u16) * 40 + SEQ.fetch_add(4, Ordering::SeqCst)
}

/// 联调全放行 Gate（auth 才是本组测试的被测对象）
struct AllowAll;

impl Gate for AllowAll {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Allow
    }
}

/// 两端装配环境（A 服务端 / B 客户端）
struct Env {
    a: Arc<FabricNode>,
    b: Arc<FabricNode>,
    /// A 监听地址（含 /p2p/<PeerId>）
    dial_addr: String,
    /// A 端正确口令明文
    correct: String,
    /// A 端 tokens/grants 文件所在目录
    dir: std::path::PathBuf,
}

impl Env {
    async fn shutdown(self) {
        let _ = self.b.shutdown().await;
        let _ = self.a.shutdown().await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 装配：A 双栈监听 + 预签发口令（TTL 可调）；B 拨号目标 + 凭据登记
/// - `with_credential=false`：B 不登记凭据（未验证拒业务场景）
/// - `wrong_token=true`：B 登记错误口令（口令错断连 / 限速场景）
async fn setup(with_credential: bool, wrong_token: bool, ttl_secs: u64) -> Env {
    let dir = std::env::temp_dir().join(format!(
        "fabric-auth-it-{}-{}",
        std::process::id(),
        next_base()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let base = next_base();

    // A 端预签发口令（先于节点装配，AuthState::new 装载同一 tokens 文件）
    let tokens_file = dir.join("tokens.toml");
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (rec, correct) = tokens.create("auth-it", false, ttl_secs, None).expect("签发口令");
    let _ = rec;
    drop(tokens);

    let a_cfg = NodeConfig {
        quic_port: base,
        tcp_port: base + 1,
        mdns: false,
        key_file: Some(dir.join("a.key")),
        allow_file: Some(dir.join("allow-a.toml")),
        auth: AuthConfig { tokens_file: Some(tokens_file.clone()) },
        ..NodeConfig::default()
    };
    let (a, _a_events) =
        FabricNode::new(a_cfg, Some(Arc::new(AllowAll)), Registry::new()).expect("节点 A 创建");

    // A 等待监听地址就绪
    let mut listen: Option<String> = None;
    for _ in 0..100 {
        if !a.state().listen_addrs.is_empty() {
            listen = Some(a.state().listen_addrs[0].clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let listen = listen.expect("节点 A 监听就绪");
    let dial_addr = format!("{listen}/p2p/{}", a.peer_id());

    let b_cfg = NodeConfig {
        quic_port: 0,
        tcp_port: 0,
        mdns: false,
        key_file: Some(dir.join("b.key")),
        allow_file: Some(dir.join("allow-b.toml")),
        auth: AuthConfig { tokens_file: Some(dir.join("tokens-b.toml")) },
        ..NodeConfig::default()
    };
    let (b, _b_events) =
        FabricNode::new(b_cfg, Some(Arc::new(AllowAll)), Registry::new()).expect("节点 B 创建");

    let used = if wrong_token { format!("wrong-{}", correct) } else { correct.clone() };
    if with_credential {
        let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
        b.add_credential(&a_short, &dial_addr, &used, "auth-it");
    }

    Env { a, b, dial_addr, correct, dir }
}

/// TC-F-AUTH-02（AUTH-002）：口令错误 → 服务端拒绝 → 客户端断连，业务不可用
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_token_disconnects() {
    let env = setup(true, true, 3600).await;
    env.b.dial(&env.dial_addr).await.expect("拨号成功");
    // 验证失败 → run_auth_client 主动断连（AUTH-002）速度极快，Connected 可能一闪而过，
    // 不以建连状态为前置，直接轮询断连事实
    let _ = env.b.wait_connected(&env.a.peer_id(), Duration::from_secs(3)).await;

    // 验证失败后断连：peer_state 归 None（ConnectionClosed → remove_conn）
    let mut disconnected = false;
    for _ in 0..80 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if env.b.peer_state(&env.a.peer_id()).is_none() {
            disconnected = true;
            break;
        }
    }
    assert!(disconnected, "口令错误应触发断连");
    assert!(!env.b.is_verified(&env.a.peer_id()), "错误口令不得通过验证");
    env.shutdown().await;
}

/// TC-F-AUTH-03（AUTH-004）：未登记凭据 → 连接可建立但业务子流被拒（第零道防线）
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unverified_business_rejected() {
    let env = setup(false, false, 3600).await;
    env.b.dial(&env.dial_addr).await.expect("拨号成功");
    env.b
        .wait_connected(&env.a.peer_id(), Duration::from_secs(10))
        .await
        .expect("建连");
    // 无凭据 → 出站 auth 客户端跳过 → 服务端 verified 恒 false → echo 前置等待超时
    let r = env.b.echo(&env.dial_addr, b"hi", Duration::from_secs(20)).await;
    assert!(r.is_err(), "未验证对端业务子流必须被拒");
    assert!(!env.b.is_verified(&env.a.peer_id()));
    env.shutdown().await;
}

/// TC-F-AUTH-04（AUTH-005）：临时口令过期 → sweep 连带撤销 grants/allow/verified
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn expired_token_revokes_grant() {
    // TTL=5s：节点装配+拨号+验证+echo 须在窗口内完成，5s 为高负载预留余量
    // （3s 在 workspace 并行下偶发超限属既有 flaky，2026-11-29 加固）
    let env = setup(true, false, 5).await;
    env.b.dial(&env.dial_addr).await.expect("拨号成功");
    let reply = env
        .b
        .echo(&env.dial_addr, b"before-expiry", Duration::from_secs(15))
        .await
        .expect("过期前验证通过，echo 可用");
    assert_eq!(reply, b"before-expiry");
    assert!(env.b.is_verified(&env.a.peer_id()));

    // 过期后手动触发连带撤销（运行时快照 tick 每 60s 自动执行同一逻辑）
    tokio::time::sleep(Duration::from_millis(5300)).await;
    let revoked = env.a.sweep_expired_grants();
    assert_eq!(revoked, vec![env.b.peer_id()], "过期口令应连带撤销对端授权");
    // 服务端权威视角：verified 随撤销清除（B 端 verified 依赖断连事件复位，见 TC-F-AUTH-02）
    assert!(!env.a.is_verified(&env.b.peer_id()), "服务端 verified 应随撤销清除");

    // grants.toml 事实核验：该对端授权记录已移除
    let grants =
        fabric_node::GrantStore::load(&env.dir.join("grants.toml")).expect("grants 读取");
    let tokens =
        fabric_node::TokenStore::load(&env.dir.join("tokens.toml")).expect("tokens 读取");
    let active = grants.active(&tokens);
    assert!(
        !active.contains_key(&env.b.peer_id()),
        "过期后 grants 不应再有该对端"
    );
    env.shutdown().await;
}

/// TC-F-AUTH-05（AUTH-003）：60s 窗口内 5 次口令失败 → 封禁 10 分钟，正确口令也被拒
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rate_limit_bans_after_five_failures() {
    let env = setup(true, true, 3600).await;
    // 5 次错误口令拨号（每次等验证失败断连）
    for i in 0..5 {
        let r = env.b.dial(&env.dial_addr).await;
        if r.is_err() {
            break; // 封禁生效后拨号本身也可能被拒
        }
        let _ = env
            .b
            .wait_connected(&env.a.peer_id(), Duration::from_secs(10))
            .await;
        // 等服务端验证失败 → 断连
        for _ in 0..80 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if env.b.peer_state(&env.a.peer_id()).is_none() {
                break;
            }
        }
        let _ = i;
    }
    // 服务端视角：对端进入封禁窗口（AUTH-003）
    assert!(
        env.a.is_auth_banned(&env.b.peer_id()),
        "5 次失败后应进入封禁窗口"
    );

    // 封禁期内换正确口令也被拒（连上即被服务端断开，verified 不可达）
    let a_short = fabric_node::short_id_of(&env.a.peer_id()).expect("A 短 id");
    env.b.add_credential(&a_short, &env.dial_addr, &env.correct, "auth-it");
    if env.b.dial(&env.dial_addr).await.is_ok() {
        let _ = env.b.wait_connected(&env.a.peer_id(), Duration::from_secs(5)).await;
        for _ in 0..80 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if env.b.peer_state(&env.a.peer_id()).is_none() {
                break;
            }
        }
        assert!(!env.b.is_verified(&env.a.peer_id()), "封禁期内正确口令也不得通过");
    }
    env.shutdown().await;
}
