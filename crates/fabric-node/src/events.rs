//! EventStream 变体（PF 8.2：PeerConnected / PeerDisconnected / StreamInbound / Violation / AddressChanged）

use fabric_convert::peer::PeerId;

/// 连接域事件流（经 fabric facade 上抛给上层，FR-BIND-04 消费面；
/// FFI 事件泵逐条序列化为 JSON 推回调，FR-BIND-08）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum NodeEvent {
    PeerConnected(PeerId),
    PeerDisconnected(PeerId),
    /// 入站子流（协议名即转换器注册名，FR-SESS-01）
    StreamInbound { peer: PeerId, proto: String },
    Violation { peer: PeerId, kind: String, count: u32 },
    /// 会话关闭（FR-SESS-06：reason、bytes_tx/rx 完整上抛，供上层落审计与计量）
    SessionClosed {
        peer: PeerId,
        proto: String,
        reason: String,
        bytes_tx: u64,
        bytes_rx: u64,
    },
    /// 本机地址变化（触发 rendezvous 重注册，NFR-REL-02 租约续期依赖）
    AddressChanged(Vec<String>),
    /// AUTH 口令验证完成（PF v1.7 4.6.2：双向能力交换落账时点——上层据此重拉
    /// peers 快照/授权树，修复"PeerConnected 先于 AUTH 完成"的时序竞态）
    PeerVerified(PeerId),
}

// ---------- 单测（2026-11-30 缺口补齐：事件变体字段访问面） ----------

#[cfg(test)]
mod tests {
    use super::*;

    /// 事件变体构造与字段访问（FR-SESS-06 计量字段完整上抛；FR-SESS-05 违规计数）
    #[test]
    fn event_variants_carry_fields() {
        // 直接传 &str（.into() 会因多个 crate 的 From<&str> impl 产生类型歧义）
        let peer = PeerId::new("12D3KooWTestPeer");

        // SessionClosed 携带 reason 与双向字节计量
        let ev = NodeEvent::SessionClosed {
            peer: peer.clone(),
            proto: "/peercap/tcp/1.0.0".into(),
            reason: "idle".into(),
            bytes_tx: 128,
            bytes_rx: 64,
        };
        match ev {
            NodeEvent::SessionClosed { peer, reason, bytes_tx, bytes_rx, .. } => {
                assert_eq!(peer.as_str(), "12D3KooWTestPeer");
                assert_eq!(reason, "idle");
                assert_eq!(bytes_tx, 128);
                assert_eq!(bytes_rx, 64);
            }
            _ => panic!("应为 SessionClosed 变体"),
        }

        // Violation 携带违规类别与累计次数
        let ev = NodeEvent::Violation { peer, kind: "NET-003".into(), count: 3 };
        match ev {
            NodeEvent::Violation { kind, count, .. } => {
                assert_eq!(kind, "NET-003");
                assert_eq!(count, 3);
            }
            _ => panic!("应为 Violation 变体"),
        }

        // AddressChanged 携带本机地址清单
        let ev = NodeEvent::AddressChanged(vec!["/ip4/192.168.1.5/tcp/4001".into()]);
        match ev {
            NodeEvent::AddressChanged(addrs) => assert_eq!(addrs.len(), 1),
            _ => panic!("应为 AddressChanged 变体"),
        }
    }
}
