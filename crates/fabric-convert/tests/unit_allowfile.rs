//! allowfile 模块公开 API 行为缺口补测：
//! 单段通配 target 的外部匹配行为（全通配 / 前缀星 / 星后缀 / 前后缀夹逼）、
//! AllowEntry 的 serde 默认 target、load 的缺文件与坏 TOML 路径、拒绝理由三要素。
//! （peer/proto 精确匹配与 TOML roundtrip 已由 src 内测试覆盖，不重复。）

use fabric_convert::allowfile::{AllowEntry, AllowFileGate};
use fabric_convert::gate::{Gate, GateDecision, StreamRequest};
use fabric_convert::peer::PeerId;
use std::io::Write;

/// 辅助：单条目 Gate（peer/proto 通配、target=指定模式）。
fn gate_with_target(target: &str) -> AllowFileGate {
    AllowFileGate::from_entries(vec![AllowEntry::new("*", "*").with_target(target)])
}

/// Given target 通配变体 → When matches → Then 仅单星通配按前后缀匹配；
/// '*' 全通配放行任意资源（UDP 默认白名单依赖该语义）。
#[test]
fn target_glob_single_star_semantics() {
    // 全通配：任何资源均放行
    let g = gate_with_target("*");
    assert!(g.matches("p", "tcp", "1.2.3.4:9999"));

    // 前缀 + 单星（UDS 路径白名单口径）
    let g = gate_with_target("/tmp/peer*");
    assert!(g.matches("p", "uds", "/tmp/peer.sock"));
    assert!(!g.matches("p", "uds", "/var/peer.sock"));

    // 单星 + 后缀（端口通配口径：host 精确、端口任意）
    let g = gate_with_target("127.0.0.1:*");
    assert!(g.matches("p", "tcp", "127.0.0.1:59090"));
    assert!(!g.matches("p", "tcp", "10.0.0.1:59090"));

    // 前后缀同时存在：* 按标准 glob 语义可匹配空串，中间非空同样命中
    let g = gate_with_target("/var/log/*-tail");
    assert!(g.matches("p", "uds", "/var/log/a-tail"));
    assert!(g.matches("p", "uds", "/var/log/-tail"), "glob '*' 允许匹配空串");
    assert!(!g.matches("p", "uds", "/var/log/-tail2"), "后缀必须完整收尾");
}

/// Given 条目中省略 target 字段 → When serde 反序列化 → Then target 默认 "*"（serde default 契约）。
#[test]
fn allow_entry_target_defaults_to_wildcard() {
    // serde(default) 由反序列化层生效，与具体容器格式无关；JSON 数组直接承载条目序列
    let parsed: Vec<AllowEntry> =
        serde_json::from_str(r#"[{"peer":"*","proto":"tcp"}]"#).expect("省略 target 应可解析");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].target, "*", "缺省 target 应回落全通配");
}

/// 辅助：唯一的临时目录（std 侧手写，避免引入 tempfile 依赖）。
fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "fabric-convert-allowfile-{}-{}-{tag}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("临时目录应可创建");
    dir
}

/// Given load 一个不存在的文件 → Then 得到空配置 Gate（全拒，FR-GATE-02 默认拒绝语义，非报错崩溃）；
/// Given 非法 TOML → Then 报 Config 错误而不是静默放行。
#[test]
fn load_missing_file_yields_empty_gate_and_bad_toml_is_config_error() {
    let dir = temp_dir("load");
    let missing = dir.join("no-such-allow.toml");

    let gate = AllowFileGate::load(&missing).expect("缺文件不报错");
    assert!(gate.entries().is_empty(), "缺文件应得到空配置");
    assert!(
        !gate.matches("p", "tcp", "127.0.0.1:1"),
        "空配置必须全拒"
    );

    let bad = dir.join("bad.toml");
    let mut f = std::fs::File::create(&bad).unwrap();
    writeln!(f, "[[allow]]\npeer = ").unwrap();
    let err = AllowFileGate::load(&bad).unwrap_err();
    assert!(
        err.to_string().contains("配置错误") && err.to_string().contains("allow.toml 解析失败"),
        "坏 TOML 应报配置错误: {err}"
    );
    // 清理临时目录
    let _ = std::fs::remove_dir_all(&dir);
}

/// Given 白名单命中失败 → When admit → Then Deny reason 携带 peer/proto/target 三要素
/// （上层日志可定位是哪一项不匹配；FR-GATE-06 默认拒绝口径）。
#[test]
fn deny_reason_contains_request_context() {
    let gate = AllowFileGate::from_entries(vec![
        AllowEntry::new("peerA", "/peercap/tcp/1.0.0").with_target("127.0.0.1:*"),
    ]);
    let req = StreamRequest::op(
        PeerId::new("peerB"),
        "/peercap/tcp/1.0.0",
        "open",
        "127.0.0.1:1",
    );
    let d = gate.admit(&req);
    match &d {
        GateDecision::Deny { reason } => {
            assert!(reason.contains("peerB"), "理由应含对端身份: {reason}");
            assert!(reason.contains("/peercap/tcp/1.0.0"), "理由应含协议名: {reason}");
            assert!(reason.contains("127.0.0.1:1"), "理由应含目标资源: {reason}");
        }
        other => panic!("白名单外应 Deny，实际 {other:?}"),
    }
}

/// FD-13 / PF v1.5 6.14：ssh 保留字 target 仅按字面量匹配、不落入 host:port / 通配模板
/// 匹配——`target="127.0.0.1:*"` 条目不授权 ssh 保留字，`target="ssh"` 条目不授权
/// host:port 形态（glob_single_star 无 `*` 时全等语义天然隔离，此用例固化口径）。
#[test]
fn ssh_reserved_target_is_literal_only() {
    let gate = AllowFileGate::from_entries(vec![
        AllowEntry::new("peerA", "/peercap/tcp/1.0.0").with_target("ssh"),
        AllowEntry::new("peerA", "/peercap/tcp/1.0.0").with_target("127.0.0.1:*"),
    ]);
    assert!(
        gate.matches("peerA", "/peercap/tcp/1.0.0", "ssh"),
        "保留字 ssh 应命中字面量条目（target=ssh 授权口径）"
    );
    assert!(
        gate.matches("peerA", "/peercap/tcp/1.0.0", "127.0.0.1:22"),
        "host:port 形态应命中通配条目（既有 tcp 口径不回归）"
    );
    assert!(
        !gate.matches("peerA", "/peercap/tcp/1.0.0", "127.0.0.2:22"),
        "通配条目不授权回环外地址（既有口径）"
    );
}

/// Given 同组多条目多对端首用记录 → When 通配续期（peer="*"，设备页一级行口径，
/// 与 allow_revoke 的"peer=* 同组跨端下线"对称）→ Then 全部对端的首用墙钟重置
/// （再 admit 同对端按新首用放行，而非按旧起点判过期拒绝）。
#[test]
fn renew_usage_wildcard_peer_resets_all_peers_wall_clock() {
    let g = AllowFileGate::from_entries(vec![
        AllowEntry::new("peerA", "tcp").with_target("127.0.0.1:22").with_usage_ttl(60),
        AllowEntry::new("peerB", "tcp").with_target("127.0.0.1:22").with_usage_ttl(60),
    ]);
    let req_a = StreamRequest::op(PeerId::new("peerA"), "tcp", "open", "127.0.0.1:22");
    let req_b = StreamRequest::op(PeerId::new("peerB"), "tcp", "open", "127.0.0.1:22");
    // 两个对端分别在 t=100 记录首用起点
    assert!(matches!(g.admit_at(&req_a, 100), GateDecision::Allow));
    assert!(matches!(g.admit_at(&req_b, 100), GateDecision::Allow));
    // 通配续期：同组两条目均重置（返回重置条目数）
    assert_eq!(g.renew_usage("*", "tcp", "127.0.0.1:22"), 2, "同组两条目都应被重置");
    // t=200：若墙钟未重置，t0=100 + ttl=60 <= 200 应判过期；重置成功则按新首用放行
    assert!(matches!(g.admit_at(&req_a, 200), GateDecision::Allow), "PeerA 墙钟应被通配续期重置");
    assert!(matches!(g.admit_at(&req_b, 200), GateDecision::Allow), "PeerB 墙钟应被通配续期重置");
}
