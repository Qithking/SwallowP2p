//! grants_tree 纯函数单测（消费端授权树：能力驱动子行 + 记账 merge + 旧对端回退）
//!
//! 背景（执行文档 124 条）：原实现子行只从消费记账事实生成，导致"首次使用前无记账
//! 即无入口"死锁；方向过滤只列 out 使反向拨入（in）的共享端无动作入口。PF v1.7
//! AUTH 握手双向交换 capabilities 后，子行改由对端能力驱动 + 记账 merge。

use fabric::{GroupUsageAgg, PeerView, SessionView};
use fabric_flutter::api::grants_tree;

/// PeerView 构造 helper（缺省字段按运行态最小集）
fn pv(peer_id: &str, direction: &str, capabilities: Vec<String>) -> PeerView {
    PeerView {
        short_id: peer_id.chars().take(16).collect(),
        peer_id: peer_id.to_string(),
        direction: direction.to_string(),
        via_relay: false,
        sessions: Vec::<SessionView>::new(),
        grant: None,
        usage: None,
        capabilities,
    }
}

/// 记账聚合行构造 helper（owner 视角）
fn agg(owner: &str, proto: &str, count: u64, last_at: u64) -> GroupUsageAgg {
    GroupUsageAgg {
        owner: owner.to_string(),
        consumer: "self".to_string(),
        proto: proto.to_string(),
        target: "*".to_string(),
        count,
        bytes: 0,
        secs: 0,
        last_at,
    }
}

#[test]
fn capability_row_without_usage() {
    // 对端上报能力 + 无记账 → 能力行缺省 used=0（首次入口修复核心场景）
    let peers = [pv("peerCap1", "in", vec!["/peercap/cast/1.0.0".into()])];
    let tree = grants_tree(&peers, &[]);
    assert_eq!(tree.len(), 1, "in 方向对端也应有动作入口");
    assert_eq!(tree[0].children.len(), 1);
    assert_eq!(tree[0].children[0].proto, "/peercap/cast/1.0.0");
    assert_eq!(tree[0].children[0].used, 0);
    assert_eq!(tree[0].children[0].last_at, 0);
}

#[test]
fn usage_merges_into_capability_row() {
    // 有能力 + 有记账 → merge（used 累加 / last_at 取最近），不产生重复行
    let peers = [pv(
        "peerCap2",
        "out",
        vec!["/peercap/chat/1.0.0".into(), "/peercap/cast/1.0.0".into()],
    )];
    let usage = [
        agg("peerCap2", "/peercap/chat/1.0.0", 3, 100),
        agg("peerCap2", "/peercap/chat/1.0.0", 2, 200),
    ];
    let tree = grants_tree(&peers, &usage);
    let children = &tree[0].children;
    assert_eq!(children.len(), 2, "chat 记账应 merge 进既有能力行");
    let chat = children.iter().find(|c| c.proto == "/peercap/chat/1.0.0").unwrap();
    assert_eq!(chat.used, 5);
    assert_eq!(chat.last_at, 200);
    let cast = children.iter().find(|c| c.proto == "/peercap/cast/1.0.0").unwrap();
    assert_eq!(cast.used, 0, "cast 未使用保持 used=0");
    // 子行按 proto 排序（确定性渲染序）
    assert!(children[0].proto < children[1].proto);
}

#[test]
fn legacy_peer_falls_back_to_usage_rows() {
    // 旧版本对端（无 capabilities 上报）+ 有记账 → 回退记账行（向后兼容现行为）
    let peers = [pv("peerOld", "out", vec![])];
    let usage = [agg("peerOld", "/peercap/echo/1.0.0", 7, 500)];
    let tree = grants_tree(&peers, &usage);
    assert_eq!(tree[0].children.len(), 1);
    assert_eq!(tree[0].children[0].proto, "/peercap/echo/1.0.0");
    assert_eq!(tree[0].children[0].used, 7);
    assert_eq!(tree[0].children[0].last_at, 500);
}

#[test]
fn disconnected_capability_only_peer_has_no_rows() {
    // 无能力无记账 → 无子行（对端未上报任何协议且从未使用）
    let peers = [pv("peerEmpty", "in", vec![])];
    let tree = grants_tree(&peers, &[]);
    assert!(tree[0].children.is_empty());
}
