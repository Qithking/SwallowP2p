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
    setup_with(with_credential, wrong_token, ttl_secs, None, None).await
}

/// setup 的别名广播变体（2026-12-03 别名广播测试用）：两端可分别设置 NodeConfig.alias
async fn setup_with(
    with_credential: bool,
    wrong_token: bool,
    ttl_secs: u64,
    alias_a: Option<String>,
    alias_b: Option<String>,
) -> Env {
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
        dht: false,
        key_file: Some(dir.join("a.key")),
        allow_file: Some(dir.join("allow-a.toml")),
        auth: AuthConfig { tokens_file: Some(tokens_file.clone()) },
        alias: alias_a,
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
        dht: false,
        key_file: Some(dir.join("b.key")),
        allow_file: Some(dir.join("allow-b.toml")),
        auth: AuthConfig { tokens_file: Some(dir.join("tokens-b.toml")) },
        alias: alias_b,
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

/// 等待节点监听地址就绪并拼接拨号地址（含 /p2p/<PeerId>）
async fn wait_dial_addr(n: &FabricNode) -> String {
    for _ in 0..100 {
        if let Some(l) = n.state().listen_addrs.first() {
            return format!("{l}/p2p/{}", n.peer_id());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("节点监听地址未就绪");
}

/// 反向拨入复用连接补发验证（PF v1.3 4.6.4 恢复）：首连由 A 发起且 A 持 B 凭据
/// → A 侧 client 验证成功（AUTH 对偶完成：A.verified(B)=true 且 B.verified(A)=true，
/// B 侧服务端自动登记 A）。随后 B 拨 A 命中幂等复用——修复前补发判据用 verified
/// 已为 true 而跳过（verified 不区分方向：B 的 verified 只来自做过 server，B 尚未
/// 作为 client 向 A 验证过）→ A 侧（服务端）永不登记 B，B 拨入的业务子流被
/// FR-GATE-06 拒（cast_e2e 实证）；修复后以 client_verified 为判据补发 →
/// A 侧 grants/allow/verified 全部登记（AUTH 自动登记语义恢复对称）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reversed_dial_triggers_auth() {
    let dir = std::env::temp_dir().join(format!(
        "fabric-auth-it-{}-{}",
        std::process::id(),
        next_base()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let base = next_base();

    // A 预签发口令（B 持它向 A 验证）；B 装配后签发口令给 A（A 持它首连验证用）
    let tokens_file = dir.join("tokens.toml");
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (rec, correct) = tokens.create("auth-it-rev", false, 3600, None).expect("签发口令");
    let _ = rec;
    drop(tokens);

    // gate=None：走 AuthAllowGate（allow_view 判定生效），可验证自动登记行为
    let a_cfg = NodeConfig {
        quic_port: base,
        tcp_port: base + 1,
        mdns: false,
        dht: false,
        key_file: Some(dir.join("a.key")),
        allow_file: Some(dir.join("allow-a.toml")),
        auth: AuthConfig { tokens_file: Some(tokens_file.clone()) },
        ..NodeConfig::default()
    };
    let (a, _a_events) = FabricNode::new(a_cfg, None, Registry::new()).expect("节点 A 创建");

    let b_cfg = NodeConfig {
        quic_port: base + 2,
        tcp_port: base + 3,
        mdns: false,
        dht: false,
        key_file: Some(dir.join("b.key")),
        allow_file: Some(dir.join("allow-b.toml")),
        auth: AuthConfig { tokens_file: Some(dir.join("tokens-b.toml")) },
        ..NodeConfig::default()
    };
    let (b, _b_events) = FabricNode::new(b_cfg, None, Registry::new()).expect("节点 B 创建");

    let a_addr = wait_dial_addr(&a).await;
    let b_addr = wait_dial_addr(&b).await;
    // B 运行态签发口令给 A（A 首连 client 验证用）
    let (rec_b, b_token) = b.token_create("auth-it-rev-a", 3600).expect("B 签发口令");
    let _ = rec_b;
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id");
    let b_short = fabric_node::short_id_of(&b.peer_id()).expect("B 短 id");
    a.add_credential(&b_short, &b_addr, &b_token, "auth-it-rev");
    b.add_credential(&a_short, &a_addr, &correct, "auth-it-rev");

    // 1) 首连由 A 发起（A 持 B 凭据）：client 验证完成 → 对偶事实两端 verified、B 登记 A
    a.dial(&b_addr).await.expect("A 拨 B");
    let mut b_ok = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if b.is_verified(&a.peer_id()) {
            b_ok = true;
            break;
        }
    }
    assert!(b_ok, "首连后 B 应完成对 A 的服务端验证");
    assert!(
        b.allow_entries().iter().any(|e| e.peer == a.peer_id()),
        "B 侧 allow 表应自动登记 A"
    );

    // 2) B 反向拨 A：命中幂等复用（连接已由 A 建立）→ 修复点补发自动验证
    //    （修复前 verified(A)=true 误判"无需补发" → A 侧永不登记 B）
    b.dial(&a_addr).await.expect("B 拨 A");
    let mut verified = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if a.is_verified(&b.peer_id()) && a.allow_entries().iter().any(|e| e.peer == b.peer_id()) {
            verified = true;
            break;
        }
    }
    assert!(verified, "幂等复用应补发口令验证（A 侧登记 B 的 verified+allow）");

    // 3) 自动登记持久化：A 侧 allow.toml 含 B 条目
    let allow_txt =
        std::fs::read_to_string(dir.join("allow-a.toml")).expect("allow-a.toml 落盘");
    assert!(allow_txt.contains(&b.peer_id()), "自动登记应持久化到 allow.toml");

    let _ = b.shutdown().await;
    let _ = a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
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

/// AUTH 握手双向能力交换（PF v1.7）：首连 client 请求携带 AuthRequest.capabilities
/// → 服务端登记；服务端响应携带 AuthResponse.capabilities → 客户端登记。
/// 双节点缺省 registry 均自动注册 EchoConverter（node.rs builtin），双方
/// peer_caps_of(对端) 均应为 [ECHO_PROTO]——验证请求与响应两条上报路径。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn capabilities_exchanged_on_handshake() {
    let dir = std::env::temp_dir().join(format!(
        "fabric-auth-caps-{}-{}",
        std::process::id(),
        next_base()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let base = next_base();

    let tokens_file = dir.join("tokens.toml");
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (rec, correct) = tokens.create("auth-it-caps", false, 3600, None).expect("签发口令");
    let _ = rec;
    drop(tokens);

    let a_cfg = NodeConfig {
        quic_port: base,
        tcp_port: base + 1,
        mdns: false,
        dht: false,
        key_file: Some(dir.join("a.key")),
        allow_file: Some(dir.join("allow-a.toml")),
        auth: AuthConfig { tokens_file: Some(tokens_file.clone()) },
        ..NodeConfig::default()
    };
    let (a, _a_events) = FabricNode::new(a_cfg, None, Registry::new()).expect("节点 A 创建");
    let b_cfg = NodeConfig {
        quic_port: base + 2,
        tcp_port: base + 3,
        mdns: false,
        dht: false,
        key_file: Some(dir.join("b.key")),
        allow_file: Some(dir.join("allow-b.toml")),
        auth: AuthConfig { tokens_file: Some(dir.join("tokens-b.toml")) },
        ..NodeConfig::default()
    };
    let (b, _b_events) = FabricNode::new(b_cfg, None, Registry::new()).expect("节点 B 创建");

    let a_addr = wait_dial_addr(&a).await;
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id");
    b.add_credential(&a_short, &a_addr, &correct, "auth-it-caps");

    b.dial(&a_addr).await.expect("B 拨 A");
    // 首连握手完成：B（server）verified(A) 且 A（client）client_verified(B)
    let mut both = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if b.is_verified(&a.peer_id()) && a.is_verified(&b.peer_id()) {
            both = true;
            break;
        }
    }
    assert!(both, "首连后双向验证应完成");

    let echo = fabric_node::behaviour::ECHO_PROTO;
    // AuthRequest 路径：B（server）登记 A 的能力（A client 请求上报）
    assert_eq!(
        b.peer_caps_of(&a.peer_id()),
        vec![echo],
        "B 应经 AuthRequest.capabilities 登记对端能力"
    );
    // AuthResponse 路径：A（client）登记 B 的能力（B server 响应上报）
    assert_eq!(
        a.peer_caps_of(&b.peer_id()),
        vec![echo],
        "A 应经 AuthResponse.capabilities 登记对端能力"
    );

    let _ = b.shutdown().await;
    let _ = a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// 别名广播（2026-12-03）：identify agent_version 交换 → 对端 PeerView.alias 登记。
/// A 广播别名、B 不设置 → B 视角 A.alias=Some；A 视角 B.agent_version 为空串 = 未广播不登记。
/// 别名在 AUTH 之前即可得（identify 握手先于口令验证）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn alias_broadcast_via_identify() {
    let env = setup_with(true, false, 3600, Some("书房共享端".to_string()), None).await;
    env.b.dial(&env.dial_addr).await.expect("拨号成功");
    env.b
        .wait_connected(&env.a.peer_id(), Duration::from_secs(10))
        .await
        .expect("建连");

    // identify Received 异步到达：轮询 B 侧快照中 A 的 alias 登记事实
    let mut got: Option<String> = None;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        got = env
            .b
            .peers_snapshot()
            .iter()
            .find(|p| p.peer_id == env.a.peer_id())
            .and_then(|p| p.alias.clone());
        if got.is_some() {
            break;
        }
    }
    assert_eq!(
        got.as_deref(),
        Some("书房共享端"),
        "B 侧应经 identify 登记A 的广播别名"
    );
    // B 未设置别名（agent_version 空串）→ A 侧不登记
    let snap_a = env.a.peers_snapshot();
    let b_view = snap_a
        .iter()
        .find(|p| p.peer_id == env.b.peer_id())
        .expect("A 侧应有 B 视图");
    assert_eq!(b_view.alias, None, "B 未广播别名时 A 侧 alias 须为 None");
    env.shutdown().await;
}
