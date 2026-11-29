//! gate / peer / error 模块公开 API 行为缺口补测：
//! StreamRequest 构造契约（peer/proto/op/params 落位）、DefaultDenyGate 恒拒与理由、
//! PeerId 全部 trait 行为、FabricError NET-xxx 段位 Display 与 From<FrameError> 转换。

use fabric_convert::error::FabricError;
use fabric_convert::frame::FrameError;
use fabric_convert::gate::{DefaultDenyGate, Gate, GateDecision, StreamRequest};
use fabric_convert::peer::PeerId;

/// Given StreamRequest::op / ::subflow → Then peer/proto/op/params 原样落位（构造契约）。
#[test]
fn stream_request_constructors_set_fields() {
    let peer = PeerId::new("12D3KooWA");
    let op = StreamRequest::op(peer.clone(), "/peercap/tcp/1.0.0", "open", "127.0.0.1:80");
    assert_eq!(op.peer, peer);
    assert_eq!(op.proto, "/peercap/tcp/1.0.0");
    assert_eq!(op.op.as_deref(), Some("open"));
    assert_eq!(op.params, "127.0.0.1:80");

    // 流式子流：op 为 None、params 为空串（PF 5.2 口径）
    let sub = StreamRequest::subflow(peer, "/peercap/cast/1.0.0");
    assert_eq!(sub.proto, "/peercap/cast/1.0.0");
    assert_eq!(sub.op, None);
    assert_eq!(sub.params, "");
}

/// Given DefaultDenyGate（FR-GATE-02 开箱即安全兜底）→ When admit → Then 恒 Deny
/// 且 reason 含 "default-deny" 标记；GateDecision 变体支持相等比较（Deny reason 参与比较）。
#[test]
fn default_deny_gate_denies_with_reason_and_decision_eq() {
    let g = DefaultDenyGate;
    let d = g.admit(&StreamRequest::op(
        PeerId::new("12D3KooWA"),
        "/peercap/tcp/1.0.0",
        "open",
        "127.0.0.1:80",
    ));
    match &d {
        GateDecision::Deny { reason } => assert!(reason.contains("default-deny"), "实际: {reason}"),
        other => panic!("应恒 Deny，实际 {other:?}"),
    }
    // PartialEq 语义：Deny 相等取决于 reason；Allow 与 Deny 不相等
    assert_eq!(GateDecision::Allow, GateDecision::Allow);
    assert_ne!(GateDecision::Allow, d, "Allow 不应等于 Deny");
    assert_ne!(
        GateDecision::Deny { reason: "a".into() },
        GateDecision::Deny { reason: "b".into() },
        "不同 reason 的 Deny 不应相等"
    );
}

/// Given PeerId → Then new/as_str/Display/Clone/Eq/Ord 行为一致（会话日志与事件流依赖）。
#[test]
fn peer_id_traits() {
    let a = PeerId::new("abc");
    assert_eq!(a.as_str(), "abc");
    assert_eq!(a.to_string(), "abc", "Display 应输出原始串");
    let b = a.clone();
    assert_eq!(a, b);
    let c = PeerId::new("abd");
    assert!(a < c, "Ord 应按字符串字典序");
    // 同串不同实例相等且 Hash 一致（可作 HashMap 键）
    assert_eq!(PeerId::new("abc"), a);
    let mut m = std::collections::HashMap::new();
    m.insert(a.clone(), 1);
    assert_eq!(m.get(&PeerId::new("abc")), Some(&1));
}

/// Given FabricError 网络类变体 → Then Display 带正确 NET-xxx 段位（上层日志依赖该口径）；
/// Given FrameError → Then From 转换落在 FabricError::Frame 且文本带"帧错误"。
#[test]
fn fabric_error_display_and_frame_from() {
    assert!(FabricError::NetUnreachable("x".into()).to_string().contains("NET-001"));
    assert!(FabricError::Handshake("x".into()).to_string().contains("NET-002"));
    assert!(FabricError::ProtocolViolation("x".into()).to_string().contains("NET-003"));
    assert!(FabricError::RelayReservation("x".into()).to_string().contains("NET-004"));

    // 非法 kind 的 FrameError 经 From 进入 Frame 变体，文本保留原始信息
    let fe = FrameError::IllegalKind(0x7f);
    let converted: FabricError = fe.into();
    match &converted {
        FabricError::Frame(inner) => {
            assert!(inner.to_string().contains("0x7f"), "应保留非法 kind 值: {inner}");
        }
        other => panic!("FrameError 应转为 FabricError::Frame，实际 {other:?}"),
    }
}
