//! EventStream 变体（PF 8.2：PeerConnected / PeerDisconnected / StreamInbound / Violation / AddressChanged）

use fabric_convert::peer::PeerId;

/// 连接域事件流（经 fabric facade 上抛给上层，FR-BIND-04 消费面）
#[derive(Debug, Clone)]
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
}
