//! M5 批次⑥ 验收对拍集成测试（TC-F-GROUP 落库；PF v1.4 §4.7 / PFR v1.2 §15.5 AC-M5 口径）
//!
//! 场景：g = G（管理员，池权威）/ p = 登记方（资源提供方）/ c = 消费端。
//! 对拍编号（与 docs PF v1.4 §11 TC 表对应）：
//! - TC-F-GROUP-05/11：use 解析 → 点对点直连（不经 G 中转）→ 会话收尾自动上报 → G 组视图汇聚；
//! - 双权威一致性（4.7.5）：G 池 = 目录，登记方 Gate = 准入裁决（目录有而白名单无 → 拒）；
//! - TC-F-GROUP-06：管理员移除成员（连接断开 + 条目整批回收 + 经 notify 补拉可见）；
//!   共享口令重入 = 重新入组（4.7.1 首版共享口令无 per-member 撤销，真正踢出靠 rotate）；
//! - TC-F-GROUP-07：rotate（断全员 + 旧口令失效 + 新口令重入且 revision/快照不变）；
//! - TC-F-GROUP-08：G 进程重启（池持久化恢复 + revision/成员/条目与重启前一致）。
//!
//! TC-F-GROUP-01~04/09/10/12 由 group_flow.rs（动作集/补拉/越权/TTL sweep）与
//! 批次③④⑤ 单测（Gate 语义/统计滚动/发现开关）覆盖，此处不重复。
//! tokens/grants/池文件全部隔离进临时目录，回环端口 45000 段（避开 group_flow 44000 / auth_flow 42000）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fabric_convert::prelude::*;
use fabric_node::{
    group_register, group_snapshot, group_use, FabricNode, GroupRole, NodeConfig, TokenStore,
};

/// M1 联调 echo 协议名（与 behaviour.rs ECHO_PROTO 一致）
const ECHO: &str = "/peercap/echo/1.0.0";

/// 日志初始化（默认静默；排查时 RUST_LOG=debug/--nocapture 观察 auth/group 链路）
fn init_log() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
}

/// 测试端口分配：每测试独占 8 端口，45000 段按进程散列
fn next_base() -> u16 {
    static SEQ: AtomicU16 = AtomicU16::new(0);
    45000 + ((std::process::id() % 40) as u16) * 80 + SEQ.fetch_add(8, Ordering::SeqCst)
}

/// G 与非 Gate 定制侧的全放行 Gate（组协议不走 Gate，与 group_flow 同口径保底）
struct AllowAll;

impl Gate for AllowAll {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Allow
    }
}

/// 三端装配环境（g = G / p = 登记方 / c = 消费端）
struct Env {
    g: Arc<FabricNode>,
    p: Arc<FabricNode>,
    c: Arc<FabricNode>,
    /// G 监听地址（含 /p2p/PeerId）
    g_dial: String,
    /// p 监听地址（含 /p2p/PeerId；c 点对点直连目标）
    p_dial: String,
    dir: PathBuf,
    /// G 签发的共享成员组口令（重启用例复用）
    group_token: String,
    /// G 节点配置快照（重启用例重建）
    g_cfg: NodeConfig,
}

/// 轮询等待条件成立（100ms × 80 次 = 8s 上限，末次复验）
async fn poll_until(mut cond: impl FnMut() -> bool) -> bool {
    for _ in 0..80 {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    cond()
}

/// 等待节点监听地址就绪
async fn wait_listen(node: &FabricNode) -> String {
    for _ in 0..100 {
        if !node.state().listen_addrs.is_empty() {
            return node.state().listen_addrs[0].clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("节点监听地址就绪超时");
}

/// 装配三端：g 组角色；p 的 Gate 用 entries 定制（双权威放行/拒绝分支共用装配）；
/// p 独立 token 库签发点对点口令（成员间直连凭登记方口令，组协议仅承载元数据）。
async fn setup(p_gate_entries: Vec<AllowEntry>) -> Env {
    init_log();
    let dir = std::env::temp_dir().join(format!(
        "fabric-group-verify-{}-{}",
        std::process::id(),
        next_base()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let base = next_base();

    // G 预签发共享成员组口令（4.7.1：口令含角色位 member）
    let g_tokens_file = dir.join("g-tokens.toml");
    let mut g_tokens = TokenStore::load(&g_tokens_file).expect("G token 库加载");
    let (_rec, group_token) = g_tokens
        .create_group("room", GroupRole::Member, false, 3600, None)
        .expect("签发组口令");
    drop(g_tokens);

    // p 独立 token 库：签发点对点口令（c 凭此直连 p；口令传播属上层语义，组协议不携带）
    let p_tokens_file = dir.join("p-tokens.toml");
    let mut p_tokens = TokenStore::load(&p_tokens_file).expect("p token 库加载");
    let (_rec, p_token) = p_tokens
        .create("c-access", true, 0, None)
        .expect("签发点对点口令");
    drop(p_tokens);

    let g_cfg = NodeConfig {
        quic_port: base,
        tcp_port: base + 1,
        mdns: false,
        dht: false,
        key_file: Some(dir.join("g.key")),
        allow_file: Some(dir.join("allow-g.toml")),
        auth: fabric_node::AuthConfig { tokens_file: Some(g_tokens_file) },
        group: fabric_node::GroupConfig { enabled: true, pool_file: Some(dir.join("group_pool.toml")) },
        ..NodeConfig::default()
    };
    let (g, _g_events) =
        FabricNode::new(g_cfg.clone(), Some(Arc::new(AllowAll)), Registry::new()).expect("G 创建");
    let g_listen = wait_listen(&g).await;
    let g_dial = format!("{g_listen}/p2p/{}", g.peer_id());
    let g_short = fabric_node::short_id_of(&g.peer_id()).expect("G 短 id 派生");

    // p（登记方）：Gate 按用例条目构造（双权威 = 登记方本地白名单裁决）
    let p_cfg = NodeConfig {
        quic_port: 0,
        tcp_port: base + 2,
        mdns: false,
        dht: false,
        key_file: Some(dir.join("p.key")),
        allow_file: Some(dir.join("allow-p.toml")),
        auth: fabric_node::AuthConfig { tokens_file: Some(p_tokens_file) },
        ..NodeConfig::default()
    };
    let (p, _p_events) = FabricNode::new(
        p_cfg,
        Some(Arc::new(AllowFileGate::from_entries(p_gate_entries))),
        Registry::new(),
    )
    .expect("p 创建");
    let p_listen = wait_listen(&p).await;
    let p_dial = format!("{p_listen}/p2p/{}", p.peer_id());
    let p_short = fabric_node::short_id_of(&p.peer_id()).expect("p 短 id 派生");

    let c_cfg = NodeConfig {
        quic_port: 0,
        tcp_port: base + 3,
        mdns: false,
        dht: false,
        key_file: Some(dir.join("c.key")),
        allow_file: Some(dir.join("allow-c.toml")),
        ..NodeConfig::default()
    };
    let (c, _c_events) =
        FabricNode::new(c_cfg, Some(Arc::new(AllowAll)), Registry::new()).expect("c 创建");

    // 凭据注入：p/c 组凭据（拨 G）；c 点对点凭据（直连 p）
    p.add_credential(&g_short, &g_dial, &group_token, "room");
    c.add_credential(&g_short, &g_dial, &group_token, "room");
    c.add_credential(&p_short, &p_dial, &p_token, "p-access");

    // 入组：AUTH 通过 = 入组（4.7.2），随后拉全量快照作本地基准
    for m in [&p, &c] {
        m.dial(&g_dial).await.expect("成员拨号 G");
        m.wait_verified(&g.peer_id(), Duration::from_secs(15))
            .await
            .expect("组口令验证通过（入组）");
        group_snapshot(m, &g_dial).await.expect("入组快照基准");
    }

    Env { g, p, c, g_dial, p_dial, dir, group_token, g_cfg }
}

/// 清理：全部节点停机 + 临时目录删除
async fn teardown(env: Env) {
    let _ = env.c.shutdown().await;
    let _ = env.p.shutdown().await;
    let _ = env.g.shutdown().await;
    let _ = std::fs::remove_dir_all(&env.dir);
}

/// p 登记 echo 条目并同步本地快照（usage 上报条件 = 本端条目匹配，4.7.5）
async fn register_entry(env: &Env) -> u64 {
    let rev = group_register(&env.p, &env.g_dial, ECHO, "", 3600, 60)
        .await
        .expect("登记 echo 条目");
    group_snapshot(&env.p, &env.g_dial).await.expect("登记后补拉");
    rev
}

/// TC-F-GROUP-05/11：use 解析 → c 直连 p 业务流通 → 收尾自动上报 → G 组视图汇聚；
/// 零中转（AC-M5-02）：G 停机后 c↔p 业务仍通（数据面不依赖 G 在线）。
#[tokio::test]
async fn tc05_use_direct_zero_relay_and_usage_view() {
    let env = setup(vec![AllowEntry::new("*", ECHO).with_target("*")]).await;
    register_entry(&env).await;

    // use 解析：返回登记方短 id + 可达地址（4.6.1 口径）
    let targets = group_use(&env.c, &env.g_dial, ECHO, "", None).await.expect("use 解析");
    let p_short = fabric_node::short_id_of(&env.p.peer_id()).expect("p 短 id");
    assert_eq!(targets.len(), 1, "echo 条目唯一登记方");
    assert_eq!(targets[0].owner, p_short, "use 应答 owner = 登记方短 id");
    assert!(!targets[0].addrs.is_empty(), "use 应答携带登记方可达地址（identify 自报登记）");

    // 点对点直连业务流（c 凭 p 口令 AUTH + p 本地白名单条目放行）
    let resp = env.c.echo(&env.p_dial, b"ping-zero-relay", Duration::from_secs(10)).await;
    assert_eq!(resp.expect("直连 echo 往返").as_slice(), b"ping-zero-relay", "业务流 c↔p 直达");

    // 会话收尾 → p 自动上报 → G 组视图汇聚（TC-F-GROUP-11 对拍：链路级四元组出现）
    let p_pid = env.p.peer_id();
    let c_pid = env.c.peer_id();
    let ok = poll_until(|| {
        env.g.group_usage_view().iter().any(|a| {
            a.owner == p_pid && a.consumer == c_pid && a.proto == ECHO && a.count >= 1
        })
    })
    .await;
    assert!(ok, "G 组视图应汇聚 (owner=p, consumer=c, echo) 使用事件");

    // 零中转终验：G 停机后业务流仍通（G 只做元数据协调，不承载组内流量）
    env.g.shutdown().await.expect("G 停机");
    let resp = env.c.echo(&env.p_dial, b"after-g-down", Duration::from_secs(10)).await;
    assert_eq!(resp.expect("G 停机后直连 echo").as_slice(), b"after-g-down", "组内流量零中转（G 离线不中断）");

    let _ = env.c.shutdown().await;
    let _ = env.p.shutdown().await;
    let _ = std::fs::remove_dir_all(&env.dir);
}

/// 双权威一致性（4.7.5）：G 池条目存在（目录）但登记方本地白名单不含消费端 →
/// 业务流被登记方 Gate 拒绝（Gate 为准 + 默认拒绝兜底），且无使用事件产生。
#[tokio::test]
async fn gate_overrides_directory_when_whitelist_missing() {
    // p 的白名单条目不包含 c（owner=占位短 id）——目录（G 池）与 Gate 不一致
    let env = setup(vec![AllowEntry::new("no-such-peer", ECHO).with_target("*")]).await;
    register_entry(&env).await;

    // 目录权威仍完成 use 解析（G 只管目录；owner = 登记方短 id）
    let targets = group_use(&env.c, &env.g_dial, ECHO, "", None).await.expect("use 解析");
    assert_eq!(
        targets[0].owner,
        fabric_node::short_id_of(&env.p.peer_id()).expect("p 短 id"),
        "目录解析正常"
    );

    // 准入权威裁决：登记方 Gate 拒绝（目录有而白名单无 → Gate 为准）
    let resp = env.c.echo(&env.p_dial, b"denied", Duration::from_secs(10)).await;
    assert!(resp.is_err(), "登记方 Gate 白名单缺失 → 业务流必须被拒");

    // Gate 拒绝路径零记账：无使用事件上报（record_admit 仅在 Gate 放行后）
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(env.g.group_usage_view().is_empty(), "Gate 拒绝不应产生任何使用事件");

    teardown(env).await;
}

/// TC-F-GROUP-07：rotate = 撤销全部组口令 → 重签 → 断开全员；
/// 旧口令重入失败（AUTH 拒），新口令重入成功且池快照/revision 不变。
#[tokio::test]
async fn tc07_rotate_reauth_with_snapshot_intact() {
    let env = setup(vec![AllowEntry::new("*", ECHO).with_target("*")]).await;
    let rev_before = register_entry(&env).await;
    let c_pid = env.c.peer_id();
    let g_pid = env.g.peer_id();

    // 管理员轮换（返回新口令明文，一次性输出）
    let new_token = env.g.group_rotate().expect("轮换组口令");

    // 旧口令已撤销：成员重入被 AUTH 拒（快照拉取失败）
    let old_fail = group_snapshot(&env.p, &env.g_dial).await;
    assert!(old_fail.is_err(), "旧组口令必须失效（AUTH 拒）");

    // 等待 rotate 断连完全传播：group_snapshot 的 Err 在组子流被拒时即返回，
    // 此刻 AUTH 判定尚未完成（竞速），立即重拨会撞上幂等拨号短路（对端仍记 Connected）
    let drained = poll_until(|| {
        env.p.state().connections_active == 0 && env.c.state().connections_active == 0
    })
    .await;
    assert!(drained, "rotate 后成员与 G 的连接已全部断开");

    // 新口令重入：p / c 均成功，快照 revision 与条目在轮换前后一致（rotate 只动凭据不动池）
    let g_short = fabric_node::short_id_of(&g_pid).unwrap();
    for m in [&env.p, &env.c] {
        m.add_credential(&g_short, &env.g_dial, &new_token, "room2");
        m.dial(&env.g_dial).await.expect("新口令拨号");
        m.wait_verified(&g_pid, Duration::from_secs(15)).await.expect("新口令验证通过");
        let snap = group_snapshot(m, &env.g_dial).await.expect("重入后快照");
        assert_eq!(snap.revision, rev_before, "rotate 不改变池 revision");
        assert!(snap.members.iter().any(|mm| mm.peer_id == m.peer_id()), "重入后成员表恢复");
    }
    assert!(
        env.g.group_view().1.iter().any(|m| m.peer_id == c_pid),
        "G 成员表含重入的 c"
    );

    teardown(env).await;
}

/// TC-F-GROUP-06：管理员移除成员 → G 侧断开 + 成员表除名 + 该成员登记条目整批回收
/// （经 notify 补拉对其他成员可见）；共享组口令仍有效 → 重连即重新入组（4.7.1 首版
/// 共享口令无 per-member 撤销，AUTH 与组准入分层；真正踢出靠 rotate）。
#[tokio::test]
async fn tc06_remove_member_disconnect_purge_and_rejoin() {
    let env = setup(vec![AllowEntry::new("*", ECHO).with_target("*")]).await;
    register_entry(&env).await;
    // c 也登记一条（作为"其登记条目"整批回收的观察对象）
    group_register(&env.c, &env.g_dial, ECHO, "c-only-target", 3600, 60)
        .await
        .expect("c 登记条目");
    group_snapshot(&env.p, &env.g_dial).await.expect("p 补拉（含 c 条目）");

    let c_pid = env.c.peer_id();
    let c_short = fabric_node::short_id_of(&c_pid).expect("c 短 id");

    // 管理员移除（本地权威动作：断开 + 除名 + 条目回收 + 广播 notify）
    let _ = env.g.group_remove_member(&c_short);

    // G 成员表除名
    let removed =
        poll_until(|| !env.g.group_view().1.iter().any(|m| m.peer_id == c_pid)).await;
    assert!(removed, "移除后 G 成员表不含 c");

    // 条目整批回收经 notify 补拉对 p 可见（p 快照 entries 无 c 的条目）
    let purged = poll_until(|| {
        !env.p.group_local_view().entries.iter().any(|e| e.owner == c_pid)
    })
    .await;
    assert!(purged, "c 登记条目整批回收（p 补拉快照不可见）");

    // 被移除成员重入：组口令仍有效（AUTH 通过）→ 重新入组（on_verified 幂等入表）
    env.c.dial(&env.g_dial).await.expect("重连（口令验证仍通过）");
    env.c
        .wait_verified(&env.g.peer_id(), Duration::from_secs(15))
        .await
        .expect("口令验证仍通过（AUTH 与组准入分层）");
    let rejoined = group_register(&env.c, &env.g_dial, ECHO, "", 3600, 60).await;
    assert!(
        rejoined.is_ok(),
        "共享口令重入应重新入组（GROUP-001 仅拒无凭据者）: {:?}",
        rejoined.err()
    );
    assert!(
        env.g.group_view().1.iter().any(|m| m.peer_id == c_pid),
        "重新入组后 G 成员表恢复含 c"
    );

    teardown(env).await;
}

/// TC-F-GROUP-08：G 进程重启 → 池 0600 持久化恢复 → 成员凭原组口令重入 →
/// revision / 成员 / 条目与重启前一致。
#[tokio::test]
async fn tc08_g_restart_pool_restore() {
    let env = setup(vec![AllowEntry::new("*", ECHO).with_target("*")]).await;
    register_entry(&env).await;
    let rev_before = env.p.group_local_view().revision;
    let entries_before = env.p.group_local_view().entries;
    let g_pid = env.g.peer_id();
    let g_short = fabric_node::short_id_of(&g_pid).expect("G 短 id");
    let group_token = env.group_token.clone();

    // G 停机（模拟进程重启；g_cfg 持久化路径与端口不变）
    env.g.shutdown().await.expect("G 停机");

    // 等待端口释放（shutdown 应答先于 swarm 收尾，socket 释放有微小竞速窗口）
    let quic_port = env.g_cfg.quic_port;
    let tcp_port = env.g_cfg.tcp_port;
    let freed = poll_until(|| {
        std::net::UdpSocket::bind(("127.0.0.1", quic_port)).is_ok()
            && std::net::TcpListener::bind(("127.0.0.1", tcp_port)).is_ok()
    })
    .await;
    assert!(freed, "G 停机后监听端口已释放");

    // G 重建（同 key / pool / tokens / 端口）
    let (g2, _g2_events) =
        FabricNode::new(env.g_cfg.clone(), Some(Arc::new(AllowAll)), Registry::new())
            .expect("G 重建");
    let g2_listen = wait_listen(&g2).await;
    let g2_dial = format!("{g2_listen}/p2p/{}", g2.peer_id());
    assert_eq!(g2.peer_id(), g_pid, "同密钥重建 → PeerId 不变");

    // 成员凭原组口令重入（tokens 库同文件恢复）
    for m in [&env.p, &env.c] {
        m.add_credential(&g_short, &g2_dial, &group_token, "room-restart");
        m.dial(&g2_dial).await.expect("重启后拨号");
        m.wait_verified(&g_pid, Duration::from_secs(15)).await.expect("原组口令重入");
        let snap = group_snapshot(m, &g2_dial).await.expect("重入快照");
        assert_eq!(snap.revision, rev_before, "revision 与重启前一致");
        // 条目集与重启前一致（0600 池恢复；按 owner/proto/target 比对）
        assert_eq!(snap.entries.len(), entries_before.len(), "条目数与重启前一致");
        for e in &entries_before {
            assert!(
                snap.entries.iter().any(|x| x.owner == e.owner
                    && x.proto == e.proto
                    && x.target == e.target),
                "条目恢复一致: {}",
                e.proto
            );
        }
    }
    // G 侧成员表恢复（池持久化含 g(admin)/p/c；重入幂等不再扩表）
    let g2_members = g2.group_view().1;
    assert!(
        g2_members.iter().any(|m| m.peer_id == env.p.peer_id())
            && g2_members.iter().any(|m| m.peer_id == env.c.peer_id()),
        "重启恢复后成员表含 p/c"
    );

    let _ = env.c.shutdown().await;
    let _ = env.p.shutdown().await;
    let _ = g2.shutdown().await;
    let _ = std::fs::remove_dir_all(&env.dir);
}
