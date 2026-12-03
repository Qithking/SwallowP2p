//! auth 模块公开面单元测试（外部视角）：
//! 错误码/协议名常量契约（附录B）、短 id 派生一致性、限速器边界与 per-peer 隔离、
//! TokenStore 持久化与错误路径、GrantStore 幂等更新、TargetStore 装载、
//! AuthState 运行态通道（reload / register_allow / revoke_allow / own 短 id）。
//! 文件全部隔离进临时目录，不触碰真实 ~/.fabric。

use std::path::PathBuf;

use fabric_convert::prelude::AllowFileGate;
use fabric_node::auth::{
    AuthState, RateLimiter, TargetEntry, TargetStore, AUTH_ERR_BAD_ENVELOPE, AUTH_ERR_BAD_TOKEN,
    AUTH_ERR_RATE_LIMITED, AUTH_PROTO, RATE_LIMIT_MAX, short_id_from_lp,
};
use fabric_node::{GrantStore, NodeConfig, PeerSection, TokenStore};
use libp2p::PeerId as LpPeerId;

/// 唯一临时目录（按进程 + tag 隔离，测试结束清理）
fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fabric-auth-unit-{}-{tag}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// AuthState 隔离配置：tokens / allow 全部指向临时目录
fn auth_config(tag: &str) -> (PathBuf, NodeConfig) {
    let dir = temp_dir(tag);
    let mut cfg = NodeConfig::default();
    cfg.auth.tokens_file = Some(dir.join("tokens.toml"));
    cfg.allow_file = Some(dir.join("allow.toml"));
    (dir, cfg)
}

/// 错误码与协议名是对外协议面（附录B AUTH- 段位）：字面值变更即破坏互操作
#[test]
fn error_code_constants_match_appendix_b() {
    assert_eq!(AUTH_ERR_BAD_TOKEN, "AUTH-001");
    assert_eq!(AUTH_ERR_BAD_ENVELOPE, "AUTH-002");
    assert_eq!(AUTH_ERR_RATE_LIMITED, "AUTH-003");
    assert_eq!(AUTH_PROTO, "/peercap/auth/1.0.0");
}

/// 短 id 契约：16 位十六进制、不同 PeerId 派生不同值、字符串入口与 libp2p 入口一致
#[test]
fn short_id_unique_and_consistent() {
    let a = LpPeerId::random();
    let b = LpPeerId::random();
    let sa = short_id_from_lp(&a);
    let sb = short_id_from_lp(&b);
    assert_eq!(sa.len(), 16);
    assert_ne!(sa, sb, "不同 PeerId 须派生不同短 id（防冒充前缀比对前提）");
    assert_eq!(
        sa,
        fabric_node::short_id_of(&a.to_string()).unwrap(),
        "字符串入口与 libp2p 入口须派生同一短 id"
    );
}

/// 限速边界：失败次数 < RATE_LIMIT_MAX 时不得封禁（此前仅测过达到阈值封禁）
#[test]
fn rate_limiter_under_threshold_does_not_ban() {
    let rl = RateLimiter::default();
    for _ in 0..(RATE_LIMIT_MAX - 1) {
        rl.record_failure("peerU");
    }
    assert!(!rl.is_banned("peerU"), "阈值下（4 次）不得封禁");
    rl.clear("peerU");
    rl.record_failure("peerU");
    assert!(!rl.is_banned("peerU"), "clear 后计数归零，单次失败不封禁");
}

/// 限速 per-peer 隔离：peerX 达到阈值封禁不得牵连 peerY
#[test]
fn rate_limiter_counts_peers_independently() {
    let rl = RateLimiter::default();
    for _ in 0..RATE_LIMIT_MAX {
        rl.record_failure("peerX");
    }
    assert!(rl.is_banned("peerX"));
    assert!(!rl.is_banned("peerY"), "per-peer 独立计数");
}

/// fixed 口令永不过期：expires_at=0、验证通过、不参与 expired_ids、重载后仍有效
#[test]
fn fixed_token_never_expires() {
    let dir = temp_dir("fixed");
    let path = dir.join("tokens.toml");
    let mut store = TokenStore::load(&path).unwrap();
    let (rec, plaintext) = store.create("固定口令", true, 0, None).unwrap();
    assert_eq!(rec.expires_at, 0, "fixed 口令 expires_at=0 表示永久");
    assert!(store.verify(&plaintext).is_some());
    assert!(store.expired_ids().is_empty(), "fixed 口令不参与过期清单");
    // 重新载入（模拟 serve 重启）后仍可验证
    let back = TokenStore::load(&path).unwrap();
    assert!(back.verify(&plaintext).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 非法 tokens.toml 显式报错（错误路径无测试）
#[test]
fn token_store_rejects_malformed_file() {
    let dir = temp_dir("bad-tokens");
    let path = dir.join("tokens.toml");
    std::fs::write(&path, "[[token\nid =").unwrap();
    let err = TokenStore::load(&path).map(|_| ()).unwrap_err();
    assert!(err.to_string().contains("解析失败"), "须指明解析失败: {err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 同 peer 同 token 二次 upsert：幂等更新 expires_at 而非新增条目（落盘核验）
#[test]
fn grant_upsert_updates_expiry_in_place() {
    let dir = temp_dir("grant-upd");
    let tpath = dir.join("tokens.toml");
    let path = dir.join("grants.toml");
    let mut tokens = TokenStore::load(&tpath).unwrap();
    let (tk, _) = tokens.create("t", false, 3600, Some("tk-up".into())).unwrap();
    let mut grants = GrantStore::load(&path).unwrap();
    // upsert 的 expires_at 是绝对 Unix 时间戳（秒）：以当前时刻为基准构造两次未过期登记
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("系统时间早于 1970")
        .as_secs();
    grants.upsert("peerA", &tk.id, now + 111, false).unwrap();
    grants.upsert("peerA", &tk.id, now + 222, false).unwrap();
    // 重新载入核验：仍 1 条且 expires_at 更新为 now+222
    let back = GrantStore::load(&path).unwrap();
    let map = back.active(&tokens);
    assert_eq!(map.len(), 1, "幂等更新不得产生第二条");
    assert_eq!(map.get("peerA").unwrap().2, now + 222, "expires_at 应被更新");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 口令凭据落盘权限：tokens.toml / grants.toml 写入后收紧为 0600（审计 LOW 修复）
#[test]
fn credential_files_written_owner_only() {
    let dir = temp_dir("cred-perm");
    let tpath = dir.join("tokens.toml");
    let gpath = dir.join("grants.toml");
    let mut tokens = TokenStore::load(&tpath).unwrap();
    let (tk, _) = tokens.create("t", false, 3600, Some("tk-perm".into())).unwrap();
    let mut grants = GrantStore::load(&gpath).unwrap();
    grants.upsert("peerA", &tk.id, 9_999_999_999, false).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let tmode = std::fs::metadata(&tpath).unwrap().permissions().mode() & 0o777;
        let gmode = std::fs::metadata(&gpath).unwrap().permissions().mode() & 0o777;
        assert_eq!(tmode, 0o600, "tokens.toml 须为 0600，实际 {tmode:o}");
        assert_eq!(gmode, 0o600, "grants.toml 须为 0600，实际 {gmode:o}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// 非法 grants.toml 显式报错
#[test]
fn grant_store_rejects_malformed_file() {
    let dir = temp_dir("bad-grants");
    let path = dir.join("grants.toml");
    std::fs::write(&path, "grant = [[").unwrap();
    let err = GrantStore::load(&path).map(|_| ()).unwrap_err();
    assert!(err.to_string().contains("解析失败"), "须指明解析失败: {err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// TargetStore：未命中 None、命中取值、二次 upsert 覆盖旧条目
#[test]
fn target_store_upsert_overwrite_and_miss() {
    let ts = TargetStore::default();
    assert!(ts.get("a1b2c3d4e5f60708").is_none(), "未命中返回 None");
    ts.upsert(
        "a1b2c3d4e5f60708",
        TargetEntry { addr: "/ip4/1.1.1.1/tcp/1".into(), token: "t1".into(), name: "n1".into() },
    );
    assert_eq!(ts.get("a1b2c3d4e5f60708").unwrap().token, "t1");
    ts.upsert(
        "a1b2c3d4e5f60708",
        TargetEntry { addr: "/ip4/2.2.2.2/tcp/1".into(), token: "t2".into(), name: "n2".into() },
    );
    let e = ts.get("a1b2c3d4e5f60708").unwrap();
    assert_eq!(e.token, "t2", "upsert 覆盖旧条目");
    assert_eq!(e.addr, "/ip4/2.2.2.2/tcp/1");
}

/// [[peer]] → TargetStore：合法 16 hex 载入；非法短 id（长度≠16 / 非 hex）跳过
#[test]
fn target_store_load_config_skips_invalid_ids() {
    let ts = TargetStore::default();
    let mk = |id: &str| PeerSection { id: id.into(), addr: "x".into(), token: "t".into(), name: String::new() };
    ts.load_config(&[
        mk("a1b2c3d4e5f60708"),
        mk("A1B2C3D4E5F60709"),
        mk("short"),
        mk("zzzzzzzzzzzzzzzz"),
    ]);
    assert!(ts.get("a1b2c3d4e5f60708").is_some(), "合法 16 hex 载入");
    // 大写配置输入归一化为小写表键（short_id_from_lp 产出小写 hex，凭据必须命中）
    assert!(ts.get("a1b2c3d4e5f60709").is_some(), "大写 16 hex 归一化小写后载入");
    assert!(ts.get("A1B2C3D4E5F60709").is_none(), "大写原样键不落表");
    assert!(ts.get("short").is_none(), "长度≠16 的短 id 跳过");
    assert!(ts.get("zzzzzzzzzzzzzzzz").is_none(), "非 hex 的短 id 跳过");
}

/// serve 实例 reload_tokens：感知独立 CLI 进程签发的新口令（运行态 ↔ CLI 双进程契约）
#[test]
fn auth_state_reload_picks_up_cli_issuance() {
    let (dir, cfg) = auth_config("reload-add");
    let st = AuthState::new(&cfg, &LpPeerId::random()).unwrap();
    // 模拟 CLI 进程写同一 tokens.toml 签发新口令
    let plaintext = {
        let mut cli = TokenStore::load(&dir.join("tokens.toml")).unwrap();
        let (_, pt) = cli.create("cli", false, 3600, None).unwrap();
        pt
    };
    assert!(
        st.tokens.lock().expect("poisoned").verify(&plaintext).is_none(),
        "reload 前新口令不可见"
    );
    st.reload_tokens();
    assert!(
        st.tokens.lock().expect("poisoned").verify(&plaintext).is_some(),
        "reload 后须感知 CLI 签发"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// serve 实例 reload_tokens：感知独立 CLI 进程撤销口令（验证立即失效）
#[test]
fn auth_state_reload_picks_up_cli_revocation() {
    let (dir, cfg) = auth_config("reload-revoke");
    let st = AuthState::new(&cfg, &LpPeerId::random()).unwrap();
    let (rec, pt) = st
        .tokens
        .lock()
        .expect("poisoned")
        .create("临时口令", false, 3600, None)
        .unwrap();
    assert!(st.tokens.lock().expect("poisoned").verify(&pt).is_some());
    // 模拟 CLI revoke：重写 tokens.toml 删除该记录
    let mut cli = TokenStore::load(&dir.join("tokens.toml")).unwrap();
    assert!(cli.revoke(&rec.id).unwrap());
    st.reload_tokens();
    assert!(
        st.tokens.lock().expect("poisoned").verify(&pt).is_none(),
        "reload 后撤销的口令须失效"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// register_allow 幂等（重复登记不重复条目）+ 落盘 + revoke_allow 移除
#[test]
fn register_allow_idempotent_and_revocable() {
    let (dir, cfg) = auth_config("allow");
    let st = AuthState::new(&cfg, &LpPeerId::random()).unwrap();
    st.register_allow("peerA");
    st.register_allow("peerA");
    let path = dir.join("allow.toml");
    let view = AllowFileGate::load(&path).unwrap();
    let entries: Vec<_> = view.entries().iter().filter(|e| e.peer == "peerA").collect();
    assert_eq!(entries.len(), 1, "重复 register_allow 不产生重复条目");
    assert_eq!(entries[0].proto, "*", "自动登记为 peer×proto=*（全协议放行）");
    st.revoke_allow("peerA");
    let view = AllowFileGate::load(&path).unwrap();
    assert!(view.entries().iter().all(|e| e.peer != "peerA"), "revoke 后条目移除");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 批次④ 设备页绑定面：allow_add 双 TTL 登记（落盘保真）+ allow_revoke 精确匹配回收
#[test]
fn allow_add_double_ttl_persists_and_revoke_exact_removes() {
    let (dir, cfg) = auth_config("allow-add");
    let st = AuthState::new(&cfg, &LpPeerId::random()).unwrap();
    // 双 TTL 登记：usage_ttl=1800s、share_ttl=86400s（share_expires_at 登记时固化落盘）
    st.allow_add("peerA", "/peercap/tcp/1.0.0", "127.0.0.1:22", 1800, 86400)
        .expect("allow_add 登记成功");
    // 显式 0 = 不过期不设置（与 AllowEntry::with_usage_ttl/with_share_ttl 口径一致）
    st.allow_add("peerB", "/peercap/tcp/1.0.0", "127.0.0.1:22", 0, 0)
        .expect("allow_add 无 TTL 登记");

    let path = dir.join("allow.toml");
    let view = AllowFileGate::load(&path).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let a = view.entries().iter().find(|e| e.peer == "peerA").expect("peerA 条目落盘");
    assert_eq!(a.proto, "/peercap/tcp/1.0.0");
    assert_eq!(a.target, "127.0.0.1:22");
    assert_eq!(a.usage_ttl, Some(1800), "使用有效期落盘（秒）");
    assert_eq!(a.share_ttl, Some(86400), "共享有效期落盘（秒）");
    assert!(a.share_expires_at.is_some_and(|t| t > now), "共享到期时刻登记时固化");
    let b = view.entries().iter().find(|e| e.peer == "peerB").expect("peerB 条目落盘");
    assert!(b.usage_ttl.is_none() && b.share_ttl.is_none(), "0 = 不过期不设置");

    // 精确匹配回收（设备页二级行）：peerA 该条目移除，peerB 保留；返回移除数
    assert_eq!(st.allow_revoke("peerA", "/peercap/tcp/1.0.0", "127.0.0.1:22"), 1);
    let view = AllowFileGate::load(&path).unwrap();
    assert!(view.entries().iter().all(|e| e.peer != "peerA"), "回收后条目下线（落盘）");
    assert!(view.entries().iter().any(|e| e.peer == "peerB"), "其它条目不受影响");

    // 通配整体回收（设备页一级行 = 同 proto×target 跨对端下线）：peer="*" 跨端匹配
    assert_eq!(st.allow_revoke("*", "/peercap/tcp/1.0.0", "127.0.0.1:22"), 1);
    let view = AllowFileGate::load(&path).unwrap();
    assert!(
        !view
            .entries()
            .iter()
            .any(|e| e.proto == "/peercap/tcp/1.0.0" && e.target == "127.0.0.1:22"),
        "通配回收移除同组全部条目"
    );

    // 无匹配 = 0（绑定层转错误提示）
    assert_eq!(st.allow_revoke("ghost", "*", "*"), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// own_short_id 与自身 PeerId 派生一致（短 id 即防冒充比对键）
#[test]
fn own_short_id_derives_from_peer() {
    let (_, cfg) = auth_config("own-id");
    let own = LpPeerId::random();
    let st = AuthState::new(&cfg, &own).unwrap();
    assert_eq!(st.own_short_id, short_id_from_lp(&own));
    let _ = std::fs::remove_dir_all(temp_dir("own-id"));
}

/// 设备固定口令 upsert（2026-12-03）：verify 通过（fixed=true / expires_at=0）→
/// 轮换后旧明文失效、新明文通过 → 落盘重载仍可验证 → 至多一条设备固定口令
#[test]
fn fixed_token_upsert_verify_and_rotate() {
    let dir = temp_dir("fixed-upsert");
    let path = dir.join("tokens.toml");
    let mut store = TokenStore::load(&path).unwrap();
    let rec1 = store.upsert_fixed("固定口令", " my-pass-1 ").unwrap();
    assert_eq!(rec1.id, "tk-fixed", "设备固定口令固定 id，便于绑定层识别");
    assert!(rec1.fixed && rec1.expires_at == 0, "永久有效口径");
    assert!(store.verify("my-pass-1").is_some(), "trim 后明文可验证");

    // 轮换：旧明文失效、新明文通过、设备固定口令不并存
    store.upsert_fixed("固定口令", "my-pass-2").unwrap();
    assert!(store.verify("my-pass-1").is_none(), "轮换后旧明文须失效");
    assert!(store.verify("my-pass-2").is_some(), "轮换后新明文须通过");
    let fixed_n = store
        .list()
        .iter()
        .filter(|t| t.fixed && t.role.is_none())
        .count();
    assert_eq!(fixed_n, 1, "设备固定口令至多一条");

    // 落盘保真：重载后新明文仍可验证
    let back = TokenStore::load(&path).unwrap();
    assert!(back.verify("my-pass-2").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 设备固定口令轮换不牵连临时口令与组口令（upsert 只回收 role=None 的 fixed 记录）
#[test]
fn fixed_upsert_keeps_temp_and_group_tokens() {
    let dir = temp_dir("fixed-scope");
    let path = dir.join("tokens.toml");
    let mut store = TokenStore::load(&path).unwrap();
    let (_, temp_pt) = store.create("临时口令", false, 3600, None).unwrap();
    let (_, group_pt) = store
        .create_group(
            "group",
            fabric_node::group::GroupRole::Member,
            true,
            0,
            Some("group".into()),
        )
        .unwrap();
    store.upsert_fixed("固定口令", "fixed-pass").unwrap();

    assert!(
        store.verify(&temp_pt).is_some(),
        "临时口令不受固定口令轮换影响"
    );
    assert!(
        store.verify(&group_pt).is_some(),
        "组口令（fixed=true role=Some）不得被设备固定口令轮换回收"
    );
    assert!(store.verify("fixed-pass").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 设备固定口令错误路径：空明文 / 超 64 字符拒绝，且不落盘不破坏既有记录
#[test]
fn fixed_upsert_rejects_invalid_plaintext() {
    let dir = temp_dir("fixed-bad");
    let path = dir.join("tokens.toml");
    let mut store = TokenStore::load(&path).unwrap();
    store.upsert_fixed("固定口令", "good-pass").unwrap();
    assert!(store.upsert_fixed("固定口令", "   ").is_err(), "空明文拒绝");
    let long = "x".repeat(65);
    assert!(
        store.upsert_fixed("固定口令", &long).is_err(),
        "超 64 字符拒绝"
    );
    assert!(store.verify("good-pass").is_some(), "失败 upsert 不得破坏既有记录");
    let _ = std::fs::remove_dir_all(&dir);
}
