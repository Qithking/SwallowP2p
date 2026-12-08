//! 组协调协议与权限池双节点集成测试（PF v1.4 4.7 / TC-F-GROUP 基线，M5 批次①验收）
//!
//! 场景：A = G（管理员，池权威）/ B、C = 成员。覆盖：入组（组口令含角色位，AUTH 后自动入组）→
//! 快照基准 → 登记/幂等覆盖 → notify 落后补拉 → use 解析 → usage 上报（不增 revision）→
//! 伪造 owner 拒绝（GROUP-002）→ 非管理员越权拒绝（GROUP-001）→ 管理员移除（条目整批回收）→
//! revoke 幂等 → 自愿 leave（条目整批回收）→ 非成员动作拒绝。
//! tokens/grants/池文件全部隔离进临时目录，回环端口按进程散列分配（44000 段，避开 auth_flow 42000 段）。

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fabric_convert::prelude::*;
use fabric_node::{
    group_register, group_remove, group_request, group_revoke, group_snapshot, group_usage_report,
    group_use, FabricNode, GroupRequest, GroupRole, GroupUsageEvent, NodeConfig, TokenStore,
    GROUP_ERR_BAD_ROLE, GROUP_ERR_NOT_OWNER,
};

/// 测试端口分配：每测试独占 8 端口（A quic/tcp + B/C 监听 + 预留），44000 段
fn next_base() -> u16 {
    static SEQ: AtomicU16 = AtomicU16::new(0);
    44000 + ((std::process::id() % 40) as u16) * 80 + SEQ.fetch_add(8, Ordering::SeqCst)
}

/// 联调全放行 Gate（组协议不走 Gate，与 auth_flow 同口径保底）
struct AllowAll;

impl Gate for AllowAll {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Allow
    }
}

/// 三端装配环境（A = G / B、C = 成员）
struct Env {
    a: Arc<FabricNode>,
    b: Arc<FabricNode>,
    c: Arc<FabricNode>,
    /// A 监听地址（含 /p2p/<PeerId>；组动作与 auth 均指向 G）
    dial_addr: String,
    dir: std::path::PathBuf,
}

impl Env {
    async fn shutdown(self) {
        let _ = self.c.shutdown().await;
        let _ = self.b.shutdown().await;
        let _ = self.a.shutdown().await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 装配：A 启用组池 + 预签发共享成员组口令；B/C 持组口令拨号（角色位经 AUTH 入组）
async fn setup() -> Env {
    let dir = std::env::temp_dir().join(format!(
        "fabric-group-it-{}-{}",
        std::process::id(),
        next_base()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let base = next_base();

    // A 端预签发组口令（首版共享口令，4.7.1：口令含角色位 member）
    let tokens_file = dir.join("tokens.toml");
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (_rec, group_token) = tokens
        .create_group("room", GroupRole::Member, false, 3600, None)
        .expect("签发组口令");
    drop(tokens);

    let a_cfg = NodeConfig {
        quic_port: base,
        tcp_port: base + 1,
        mdns: false,
        dht: false,
        key_file: Some(dir.join("a.key")),
        allow_file: Some(dir.join("allow-a.toml")),
        auth: fabric_node::AuthConfig { tokens_file: Some(tokens_file.clone()) },
        group: fabric_node::GroupConfig {
            enabled: true,
            pool_file: Some(dir.join("group_pool.toml")),
        },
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
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");

    // B/C 成员装配（本地监听使 use 应答可携带可达地址；enabled=false = 仅持快照缓存）
    let mk_member = |name: &str, port: u16| NodeConfig {
        quic_port: 0,
        tcp_port: port,
        mdns: false,
        dht: false,
        key_file: Some(dir.join(format!("{name}.key"))),
        allow_file: Some(dir.join(format!("allow-{name}.toml"))),
        ..NodeConfig::default()
    };
    let (b, _b_events) =
        FabricNode::new(mk_member("b", base + 2), Some(Arc::new(AllowAll)), Registry::new())
            .expect("节点 B 创建");
    let (c, _c_events) =
        FabricNode::new(mk_member("c", base + 3), Some(Arc::new(AllowAll)), Registry::new())
            .expect("节点 C 创建");
    b.add_credential(&a_short, &dial_addr, &group_token, "room");
    c.add_credential(&a_short, &dial_addr, &group_token, "room");

    Env { a, b, c, dial_addr, dir }
}

/// 成员拨号入组并等待双向验证（AUTH 通过 = 入组，4.7.2）
async fn join(member: &FabricNode, env: &Env, g_peer: &str) {
    member.dial(&env.dial_addr).await.expect("拨号成功");
    member
        .wait_verified(g_peer, Duration::from_secs(15))
        .await
        .expect("口令验证通过（入组）");
}

/// 轮询等待条件成立（默认 100ms × 80 次 = 8s 上限）
async fn poll_until(mut cond: impl FnMut() -> bool) -> bool {
    for _ in 0..80 {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    cond()
}

/// 组协议全动作链路（TC-F-GROUP 基线：动作集全量 / revision 补拉 / 幂等覆盖 / 非 owner 写入拒绝）
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn group_protocol_full_flow() {
    let env = setup().await;
    let g_peer = env.a.peer_id();
    let b_short = fabric_node::short_id_of(&env.b.peer_id()).expect("B 短 id");
    let c_short = fabric_node::short_id_of(&env.c.peer_id()).expect("C 短 id");

    // ---- 入组：AUTH 通过后 G 侧自动入组（管理员首条 + B + C = 3）----
    join(&env.b, &env, &g_peer).await;
    join(&env.c, &env, &g_peer).await;
    assert!(
        poll_until(|| env.a.group_view().1.len() == 3).await,
        "G 侧成员表应有 3 人（管理员 + B + C）"
    );
    let (rev0, members, _) = env.a.group_view();
    assert_eq!(members[0].role, GroupRole::Admin, "创建者 = 管理员首条");

    // ---- 快照基准（入组后必拉，4.7.3）：B 建立本地缓存 ----
    let snap = group_snapshot(&env.b, &env.dial_addr).await.expect("拉快照");
    assert_eq!(snap.revision, rev0, "快照 revision 与 G 侧一致");
    assert_eq!(snap.members.len(), 3);
    assert_eq!(snap.g_addr.as_deref(), Some(env.dial_addr.as_str()));

    // ---- 登记：B 登记条目 → rev+1；notify 推送触发 B 落后补拉 ----
    let rev1 = group_register(&env.b, &env.dial_addr, "/peercap/tcp/1.0.0", "1.2.3.4:5", 3600, 60)
        .await
        .expect("B 登记");
    assert_eq!(rev1, rev0 + 1, "登记单调递增 revision");
    // B 端缓存此刻仍落后（快照后未更新）：notify 推送 → 自动补拉追平
    assert!(
        poll_until(|| env.b.group_local_view().revision == rev1).await,
        "notify 落后补拉应追平 revision"
    );
    assert_eq!(env.b.group_local_view().entries.len(), 1);

    // ---- 幂等覆盖：同 owner×proto×target 再登记 = 覆盖更新，条目数不变 ----
    let rev2 = group_register(&env.b, &env.dial_addr, "/peercap/tcp/1.0.0", "1.2.3.4:5", 7200, 120)
        .await
        .expect("重复登记覆盖");
    assert_eq!(rev2, rev1 + 1, "覆盖更新仍递增 revision");
    let (_, _, entries) = env.a.group_view();
    assert_eq!(entries.len(), 1, "同 key 幂等覆盖不新增条目");
    assert_eq!(entries[0].usage_ttl_secs, 7200, "覆盖后有效期更新");

    // ---- C 登记 → 池内 2 条 ----
    group_register(&env.c, &env.dial_addr, "/peercap/tcp/1.0.0", "5.6.7.8:9", 0, 0)
        .await
        .expect("C 登记");
    assert_eq!(env.a.group_view().2.len(), 2);

    // ---- use 解析：返回登记方短 id + 可达地址（仅元数据）----
    let targets = group_use(&env.b, &env.dial_addr, "/peercap/tcp/1.0.0", "1.2.3.4:5", None)
        .await
        .expect("use 解析");
    assert_eq!(targets.len(), 1, "target 精确命中 B 条目");
    assert_eq!(targets[0].owner, b_short, "登记方短 id");
    assert!(!targets[0].addrs.is_empty(), "B 本地监听 → 可达地址非空");
    // owner 过滤：指定 C 短 id → 不命中 B 的条目
    let targets_c = group_use(
        &env.b,
        &env.dial_addr,
        "/peercap/tcp/1.0.0",
        "1.2.3.4:5",
        Some(&c_short),
    )
    .await
    .expect("use 带 owner 过滤");
    assert!(targets_c.is_empty(), "owner 过滤不匹配应返回空");

    // ---- usage 上报：汇聚组视图，不改目录不增 revision ----
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("系统时钟")
        .as_secs();
    let rev_before_usage = env.a.group_view().0;
    let accepted = group_usage_report(
        &env.b,
        &env.dial_addr,
        vec![GroupUsageEvent {
            owner: env.b.peer_id(),
            consumer: env.c.peer_id(),
            proto: "/peercap/tcp/1.0.0".into(),
            target: "1.2.3.4:5".into(),
            bytes: 1024,
            secs: 5,
            last_at: now,
        }],
    )
    .await
    .expect("usage 上报");
    assert_eq!(accepted, 1, "接受 1 条事件");
    assert_eq!(env.a.group_view().0, rev_before_usage, "usage 不增 revision");

    // ---- 池写校验（GROUP-002）：伪造 owner 的 register 被拒 ----
    let forged = group_request(
        &env.b,
        &env.dial_addr,
        &GroupRequest::Register {
            owner: g_peer.clone(), // 冒充 G 的 PeerId
            proto: "/peercap/tcp/1.0.0".into(),
            target: "9.9.9.9:1".into(),
            usage_ttl_secs: 0,
            share_ttl_secs: 0,
        },
    )
    .await
    .expect("伪造 owner 请求送达 G");
    assert!(!forged.ok, "伪造 owner 必须被拒");
    assert_eq!(
        forged.error.as_deref(),
        Some(GROUP_ERR_NOT_OWNER),
        "GROUP-002 非 owner 写入拒绝"
    );
    assert_eq!(env.a.group_view().2.len(), 2, "被拒写入不落池");

    // ---- 角色治理（GROUP-001）：非管理员发 remove 越权 ----
    let forbidden = group_remove(&env.b, &env.dial_addr, &c_short)
        .await
        .expect_err("非管理员 remove 必须被拒");
    assert_eq!(forbidden, GROUP_ERR_BAD_ROLE, "管理员动作越权拒绝");
    assert!(env.a.group_view().1.iter().any(|m| m.peer_id == env.c.peer_id()));

    // ---- 管理员移除 C（G 本机动作）：C 条目整批回收 + 成员表除名 ----
    let rev3 = env.a.group_remove_member(&c_short).expect("管理员移除 C");
    assert_eq!(rev3, Some(rev_before_usage + 1), "移除递增 revision");
    let (rev4, members4, entries4) = env.a.group_view();
    assert_eq!(members4.len(), 2, "C 已除名");
    assert_eq!(entries4.len(), 1, "C 条目整批回收");
    assert!(
        poll_until(|| env.b.group_local_view().revision == rev4).await,
        "移除广播 → B 补拉追平"
    );

    // ---- revoke：撤销自己条目 → rev+1；重复 revoke 幂等无变更 ----
    let rev5 = group_revoke(&env.b, &env.dial_addr, "/peercap/tcp/1.0.0", "1.2.3.4:5")
        .await
        .expect("B 撤销");
    assert_eq!(rev5, rev4 + 1);
    assert_eq!(env.a.group_view().2.len(), 0);
    let rev6 = group_revoke(&env.b, &env.dial_addr, "/peercap/tcp/1.0.0", "1.2.3.4:5")
        .await
        .expect("重复撤销幂等");
    assert_eq!(rev6, rev5, "条目不存在时幂等无变更");

    // ---- leave：自愿退出 → 条目整批回收（先重新登记一条）+ 成员表除名 ----
    group_register(&env.b, &env.dial_addr, "/peercap/tcp/1.0.0", "1.2.3.4:5", 0, 0)
        .await
        .expect("B 再登记");
    let rev7 = fabric_node::group_leave(&env.b, &env.dial_addr).await.expect("B 退出");
    let (rev8, members7, entries7) = env.a.group_view();
    assert_eq!(rev7, rev8, "leave 响应携带当前 revision");
    assert_eq!(members7.len(), 1, "仅剩管理员");
    assert_eq!(entries7.len(), 0, "退出者条目整批回收");

    // ---- 非成员动作拒绝（GROUP-001）：B 退出后再登记 / C 被移除后拉快照 ----
    let kicked = group_register(&env.b, &env.dial_addr, "/peercap/tcp/1.0.0", "1.2.3.4:5", 0, 0)
        .await
        .expect_err("非成员登记必须被拒");
    assert_eq!(kicked, GROUP_ERR_BAD_ROLE, "组凭据/角色非法");
    // ---- 被移除成员重连语义（4.7.2 既定行为）：remove = 除名 + 条目回收 + 断连（4.7.4），
    // 但首版共享组口令无法对单个成员撤销（4.7.1），C 凭有效口令重连 AUTH 通过后重新入组；
    // 彻底踢出持共享口令的成员须管理员 group rotate 轮换口令（4.7.1）----
    let rejoin = group_snapshot(&env.c, &env.dial_addr).await.expect("被移除成员凭有效共享口令重连重新入组");
    assert!(
        rejoin.members.iter().any(|m| m.peer_id == env.c.peer_id()),
        "C 重连 AUTH 通过后经 on_verified 重新入组"
    );
    assert_eq!(rejoin.members.len(), 2, "管理员 + 重新入组的 C");

    // ---- 池持久化事实：group_pool.toml 落盘（0600 由单测覆盖）----
    assert!(env.dir.join("group_pool.toml").exists(), "池文件须落盘");

    env.shutdown().await;
}
