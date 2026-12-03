//! 批次⑥ 统计页绑定面（AC-5）：四元组双视图树映射 + API 冒烟。
//!
//! 记账聚合语义（record_admit/record_close/views/peer_summary）已由 fabric-node
//! usage.rs 单测覆盖（M5 批次④）；绑定层不重造会话，测 DTO 树映射纯函数 +
//! 空/无记账账本 API 冒烟（并行下断言按 ac5 唯一标记负口径圈定）。

use fabric::{GroupUsageAgg, PeerUsageSummary, PeerView};
use fabric_flutter::api::{
    init_with_ports, out_stats_tree, usage_out_stats, usage_peer_summary, usage_use_stats,
    use_stats_tree,
};

/// 快照对端构造（短 id 解析链用；usage 字段统计树不消费）
fn pv(short: &str, pid: &str) -> PeerView {
    PeerView {
        short_id: short.to_string(),
        peer_id: pid.to_string(),
        direction: "in".to_string(),
        via_relay: false,
        sessions: vec![],
        grant: None,
        usage: Some(PeerUsageSummary::default()),
        capabilities: vec![],
    }
}

/// 记账聚合行构造（owner×consumer×proto×target 键 + 四元组值）
#[allow(clippy::too_many_arguments)]
fn agg(
    owner: &str,
    consumer: &str,
    proto: &str,
    target: &str,
    count: u64,
    bytes: u64,
    secs: u64,
    last_at: u64,
) -> GroupUsageAgg {
    GroupUsageAgg {
        owner: owner.to_string(),
        consumer: consumer.to_string(),
        proto: proto.to_string(),
        target: target.to_string(),
        count,
        bytes,
        secs,
        last_at,
    }
}

/// 源端统计树映射（「我的统计」）：proto 聚合跨 target 求和、last_at 取 max、
/// distinct consumer 计数、谁在使用明细按次数降序 + 短 id 快照解析。
#[test]
fn out_stats_tree_aggregates_by_proto() {
    let peers = vec![pv("S-A", "peerA"), pv("S-B", "peerB")];
    let source = vec![
        agg("self", "peerA", "tcp", "h:22", 3, 300, 30, 50),
        agg("self", "peerA", "tcp", "h:3389", 2, 100, 10, 60),
        agg("self", "peerB", "tcp", "h:22", 1, 50, 5, 40),
        agg("self", "peerB", "print", "printer.local", 4, 900, 0, 70),
    ];

    let out = out_stats_tree(&source, &peers);

    assert_eq!(out.len(), 2, "按 proto 聚合成行");
    let tcp = out.iter().find(|o| o.proto == "tcp").expect("tcp 行存在");
    assert_eq!(
        (tcp.count, tcp.bytes, tcp.secs, tcp.last_at),
        (6, 450, 45, 60),
        "跨 target 求和 / last_at 取 max"
    );
    assert_eq!(tcp.peers, 2, "使用设备数 = distinct consumer");
    assert_eq!(tcp.users.len(), 2, "谁在使用明细逐 consumer 一行");
    let a = tcp.users.iter().find(|u| u.peer_id == "peerA").unwrap();
    assert_eq!(
        (a.count, a.bytes, a.short_id.as_str()),
        (5, 400, "S-A"),
        "同 consumer 跨 target 求和 + 短 id 快照解析"
    );
    assert_eq!(tcp.users[0].peer_id, "peerA", "明细按次数降序");
    let print = out.iter().find(|o| o.proto == "print").expect("print 行存在");
    assert_eq!((print.count, print.secs), (4, 0), "admit-only 行 secs = 0 不造数据");
}

/// 消费端统计树映射（「使用统计」）：owner 建卡 + 卡级四元组求和、行按 proto
/// 聚合跨 target 求和、行/卡按次数降序。
#[test]
fn use_stats_tree_groups_by_owner_then_proto() {
    let peers = vec![pv("S-X", "peerX"), pv("S-Y", "peerY")];
    let consumer = vec![
        agg("peerX", "self", "tcp", "h:1", 2, 100, 5, 7),
        agg("peerX", "self", "tcp", "h:2", 1, 10, 1, 9),
        agg("peerX", "self", "cast", "s:0", 1, 1000, 120, 8),
        agg("peerY", "self", "udp", "h:3", 1, 0, 0, 3),
    ];

    let out = use_stats_tree(&consumer, &peers);

    assert_eq!(out.len(), 2, "按 owner 建卡");
    let x = out.iter().find(|s| s.peer_id == "peerX").expect("peerX 卡存在");
    assert_eq!(
        (x.count, x.bytes, x.secs, x.last_at),
        (4, 1110, 126, 9),
        "卡级四元组求和 / last_at 取 max"
    );
    assert_eq!(x.rows.len(), 2, "行按 proto 聚合（跨 target 求和）");
    let tcp = x.rows.iter().find(|r| r.proto == "tcp").expect("tcp 行存在");
    assert_eq!((tcp.count, tcp.bytes, tcp.last_at), (3, 110, 9), "行内求和 / last_at max");
    assert_eq!(x.rows[0].proto, "tcp", "行按次数降序（tcp 3 次 > cast 1 次）");
    assert_eq!(out[0].peer_id, "peerX", "卡按次数降序");
    let y = out.iter().find(|s| s.peer_id == "peerY").expect("peerY 卡存在");
    assert_eq!(
        (y.count, y.secs, y.rows.len()),
        (1, 0, 1),
        "admit-only 卡 secs = 0 不造数据"
    );
}

/// 统计 API 冒烟（全局节点，端口 0 关双栈）：无记账事实时视图/汇总可查且不造数据；
/// 记账只在 Gate 放行/会话关闭时发生，绑定层测试不产生真实会话 → 断言 ac5 唯一
/// 标记不存在（并行下其它测试即便产生记账行也不影响本断言）。
#[tokio::test]
async fn usage_views_api_smoke_without_usage_facts() {
    let dir = std::env::temp_dir().join(format!("fabric-ac5-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // 并行下节点已被其它测试占有时复用（重复 init 报错即走复用分支）
    let _ = init_with_ports(Some(dir.to_string_lossy().into_owned()), 0, 0).await;

    let out = usage_out_stats().await.expect("源端视图可查");
    let use_ = usage_use_stats().await.expect("消费端视图可查");
    assert!(
        !out.iter().any(|o| o.proto == "/peercap/ac5/1.0.0"),
        "ac5 唯一标记不进源端视图（无记账不造行）"
    );
    assert!(
        !use_.iter().any(|s| s.peer_id == "12D3KooWAc5Peer"),
        "ac5 唯一标记不进消费端视图"
    );

    let s = usage_peer_summary("12D3KooWAc5Peer".into())
        .await
        .expect("单对端汇总可查");
    assert_eq!(
        (s.as_source.count, s.as_source.bytes, s.as_consumer.count),
        (0, 0, 0),
        "无记账 = 零值四元组"
    );
}
