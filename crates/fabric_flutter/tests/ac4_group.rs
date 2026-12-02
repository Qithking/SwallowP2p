//! 批次⑤ AC-4 分组页绑定面测试：组域视图映射（纯函数）+ G 面动作 + 成员面双实例流程。
//!
//! 并行口径与 ac3_allow 一致：NODE 全局单例被占则复用（OnceLock set 报"已初始化"即走
//! 复用分支）；组域动作全局一致（组口令单记录、组池单份），本文件只有 admin_face
//! 动 NODE 的组状态，member_face 的 G 是独立构造实例，互不干扰。

use fabric::{short_id_of, FabricNode, GroupConfig, NodeConfig, Registry};
use fabric_flutter::api;

/// 确保全局节点就绪（并行下被占则复用；端口 0 由系统分配无冲突）
async fn ensure_node(dir: &std::path::Path) {
    if let Err(e) = api::init_with_ports(Some(dir.to_string_lossy().into()), 0, 0).await {
        assert!(e.to_string().contains("已初始化"), "init 失败: {e}");
    }
}

// ---------- 纯函数：组地址 /p2p/ 段解析 ----------

#[test]
fn ac4_addr_segments() {
    // 正常 /p2p/ 段（QUIC multiaddr 尾段即 PeerId）
    let ok = "/ip4/127.0.0.1/udp/4001/quic-v1/p2p/12D3KooWTestPeer";
    assert_eq!(api::peer_id_of_addr(ok).unwrap(), "12D3KooWTestPeer");
    // 缺身份段
    assert!(api::peer_id_of_addr("/ip4/127.0.0.1/udp/4001").is_err());
    // 身份段为空
    assert!(api::peer_id_of_addr("/ip4/127.0.0.1/p2p/").is_err());
}

// ---------- 纯函数：成员表 / 池条目映射（R4 直传不造数据） ----------

#[test]
fn ac4_group_dto_mapping() {
    use fabric::{GroupEntry, GroupMember, GroupRole};
    let members = vec![
        GroupMember {
            peer_id: "12D3KooWAdminPeer".into(),
            short_id: "1111111111111111".into(),
            role: GroupRole::Admin,
            joined_at: 111,
        },
        GroupMember {
            peer_id: "12D3KooWMemberPeer".into(),
            short_id: "2222222222222222".into(),
            role: GroupRole::Member,
            joined_at: 222,
        },
    ];
    let entries = vec![GroupEntry {
        owner: "12D3KooWMemberPeer".into(),
        proto: "/peercap/echo/1.0.0".into(),
        target: "*".into(),
        usage_ttl_secs: 3600,
        share_ttl_secs: 0,
        registered_at: 333,
        share_expires_at: 0,
    }];
    let ms = api::group_members_dto(&members);
    assert_eq!(ms.len(), 2);
    assert_eq!(ms[0].role, "admin");
    assert_eq!(ms[1].role, "member");
    assert_eq!(ms[1].short_id, "2222222222222222");
    assert_eq!(ms[1].joined_at, 222);

    // peers 快照为空 → owner_short 回退 sha 派生（非空即可）
    let es = api::group_entries_dto(&entries, &[]);
    assert_eq!(es[0].proto, "/peercap/echo/1.0.0");
    assert_eq!(es[0].target, "*");
    assert_eq!(es[0].usage_ttl_secs, 3600);
    assert_eq!(es[0].share_ttl_secs, 0);
    assert_eq!(es[0].registered_at, 333);
    assert_eq!(es[0].share_expires_at, 0);
    assert!(!es[0].owner_short.is_empty());
}

// ---------- 流程：G 面动作（创建/池登记幂等/撤销/轮换） ----------

/// G 面动作主体（非独立测试）：NODE 全局节点的事件循环绑定创建它的 tokio runtime，
/// 测试结束 runtime drop 即事件循环死亡——跨测试复用 NODE 拨号必得 NET-001 应答丢失
/// （ac2_auth_connect 同口径：NODE 相关分支须在同一测试函数内顺序执行）。
async fn admin_face_body() {
    let dir = std::env::temp_dir().join(format!("ac4-admin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    ensure_node(&dir).await;

    // 未创建组：判定 false；G 视图 = 管理员首条（空池自愈）+ 空条目
    assert!(!api::group_created().unwrap());
    let v0 = api::group_my_view().unwrap();
    assert_eq!(v0.role, "admin");
    assert_eq!(v0.id, api::short_id());
    assert_eq!(v0.members.len(), 1);
    assert!(v0.entries.is_empty());

    // 创建分组：明文一次性 + 固定 id "group"；重复创建 GROUP-001 报错
    let created = api::group_create().unwrap();
    assert!(!created.plaintext.is_empty());
    assert_eq!(created.token.id, "group");
    assert!(api::group_created().unwrap());
    assert!(api::group_create().is_err());

    // 池登记 + 同 owner×proto×target 幂等覆盖（revision 递增、条目数不变）
    let gid = api::short_id();
    let rev1 = api::group_grant(
        gid.clone(),
        "/peercap/echo/1.0.0".into(),
        "*".into(),
        3600,
        0,
    )
    .await
    .unwrap();
    let rev2 = api::group_grant(
        gid.clone(),
        "/peercap/echo/1.0.0".into(),
        "*".into(),
        7200,
        600,
    )
    .await
    .unwrap();
    assert!(rev2 > rev1);
    let v1 = api::group_my_view().unwrap();
    assert_eq!(v1.entries.len(), 1);
    assert_eq!(v1.entries[0].usage_ttl_secs, 7200);
    assert_eq!(v1.entries[0].share_ttl_secs, 600);
    assert_eq!(v1.revision, rev2);
    // 「我共享的」口径：owner == 本端完整 PeerId
    assert_eq!(v1.entries[0].owner, api::peer_id());

    // 撤销：条目下线、revision 递增；再撤返回 None
    let revoked = api::group_revoke(gid.clone(), "/peercap/echo/1.0.0".into(), "*".into())
        .await
        .unwrap();
    assert!(revoked.is_some());
    assert!(api::group_my_view().unwrap().entries.is_empty());
    assert!(api::group_revoke(gid, "/peercap/echo/1.0.0".into(), "*".into())
        .await
        .unwrap()
        .is_none());

    // 轮换：新明文一次性 + 记录仍为固定 id "group"
    let rotated = api::group_rotate().unwrap();
    assert!(!rotated.plaintext.is_empty());
    assert_ne!(rotated.plaintext, created.plaintext);
    assert_eq!(rotated.token.id, "group");

    // NODE 常驻引用该 dir，测试结束不清理（temp 目录交由系统回收）
}

/// 进程散列测试端口段（ac2_auth_connect 口径；+4/+5 避开 ac2 占用的 base..base+3）
fn next_base() -> u16 {
    42000 + ((std::process::id() % 64) as u16) * 40
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ac4_group_admin_then_member_face() {
    // 前半：G 面动作（同 runtime 顺序执行，保 NODE 事件循环存活）
    admin_face_body().await;

    // ---------- 成员面双实例（外部 G 实例 + NODE 作成员） ----------
    // 外部 G 实例（不经 NODE 全局；enabled=true + 具体端口（FR-CONN-08：端口 0 = 关传输，
    // 无监听地址成员无法拨入）+ 关 mDNS，显式地址直连）
    let base = next_base();
    let g_dir = std::env::temp_dir().join(format!("ac4-g-{}", std::process::id()));
    std::fs::create_dir_all(&g_dir).unwrap();
    let (g_node, _rx) = FabricNode::new(
        NodeConfig {
            quic_port: base + 4,
            tcp_port: base + 5,
            mdns: false,
            key_file: Some(g_dir.join("ed25519.key")),
            allow_file: Some(g_dir.join("allow.toml")),
            ipc_sock: Some(g_dir.join("ipc.sock")),
            auth: fabric::AuthConfig {
                // 显式收口 G 临时目录（缺省落 ~/.fabric 与常驻身份共用，沙箱/隔离双不友好）
                tokens_file: Some(g_dir.join("tokens.toml")),
            },
            group: GroupConfig {
                enabled: true,
                pool_file: Some(g_dir.join("group_pool.toml")),
            },
            ..NodeConfig::default()
        },
        None,
        Registry::new(),
    )
    .unwrap();
    let (_, g_token) = g_node.group_token_issue().unwrap();

    // 等监听就绪（stability_soak wait_listen 口径）：取真实 QUIC 监听地址拼成员拨号地址
    let g_peer = g_node.peer_id().to_string();
    let mut g_addr = String::new();
    for _ in 0..150 {
        if let Some(addr) = g_node
            .state()
            .listen_addrs
            .iter()
            .find(|a| a.contains("/quic-v1"))
        {
            // 0.0.0.0 → 环回（同机联调口径，与 runtime NewListenAddr substitute_loopback 同语义）
            g_addr = format!("{}/p2p/{}", addr.replace("/ip4/0.0.0.0/", "/ip4/127.0.0.1/"), g_peer);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(!g_addr.is_empty(), "G 实例监听未就绪（3s 超时）");

    let g_short = short_id_of(&g_peer).unwrap();

    // NODE 作成员（并行下复用；join 的组是外部 G，不依赖 NODE 自身组状态）
    let m_dir = std::env::temp_dir().join(format!("ac4-member-{}", std::process::id()));
    std::fs::create_dir_all(&m_dir).unwrap();
    ensure_node(&m_dir).await;

    // 入组：凭组口令 + G 地址 → AUTH 通过自动入组（4.7.3）→ 快照（显式地址路径）
    let view = api::group_join(g_short.clone(), g_addr.clone(), g_token, 15).await.unwrap();
    assert_eq!(view.id, g_short);
    assert_eq!(view.role, "member");
    assert!(view.members.iter().any(|m| m.peer_id == api::peer_id()));
    assert!(view.members.iter().any(|m| m.role == "admin"));

    // 成员登记条目（自报 owner）→ G 权威视图可见 + revision 同步
    let rev = api::group_grant(
        g_short.clone(),
        "/peercap/tcp/1.0.0".into(),
        "127.0.0.1:19090".into(),
        0,
        0,
    )
    .await
    .unwrap();
    let (g_rev, _, g_entries) = g_node.group_view();
    assert_eq!(g_rev, rev);
    assert!(g_entries
        .iter()
        .any(|e| e.owner == api::peer_id() && e.target == "127.0.0.1:19090"));

    // 加入的组视图清单：实时快照（revision 与 G 一致）
    let joined = api::group_joined_views().await.unwrap();
    let mine = joined
        .iter()
        .find(|(id, _)| id == &g_short)
        .expect("已加入组应在清单");
    let snap = mine.1.as_ref().expect("G 在线快照可得");
    assert_eq!(snap.revision, g_rev);
    assert_eq!(snap.role, "member");

    // 成员面撤销 → G 权威视图条目下线
    let rv = api::group_revoke(
        g_short.clone(),
        "/peercap/tcp/1.0.0".into(),
        "127.0.0.1:19090".into(),
    )
    .await
    .unwrap();
    assert!(rv.is_some());
    assert!(g_node.group_view().2.is_empty());

    // 退出分组 → 本地条目删除（清单清空）+ G 成员表回收
    let lv = api::group_leave(g_short.clone()).await.unwrap();
    assert!(lv > 0);
    assert!(api::group_joined_views().await.unwrap().is_empty());
    assert!(g_node
        .group_view()
        .1
        .iter()
        .all(|m| m.peer_id != api::peer_id()));

    let _ = std::fs::remove_dir_all(&g_dir);
}
