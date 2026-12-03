//! fabric-convert —— PeerFabric 会话域 + 转换域（PF v1.2 第 5/6 章）
//!
//! M1 骨架范围（PFR v1.2 / PFA v1.2 第 8.1 里程碑矩阵）：
//! - 统一帧格式（FR-SESS-02，PF 附录B 权威）
//! - 未认证流量预算（FR-SESS-05，先于一切策略执行）
//! - 违规治理（FR-SESS-04，累计 3 次断开）
//! - 逐流背压（FR-SESS-03，写侧 1 MiB 有界通道 + 读侧 governor 令牌桶）
//! - Gate 挂钩（FR-GATE-01~04）+ 默认拒绝（FR-GATE-02）+ allow.toml 最小 Gate（FR-GATE-06）
//! - Converter trait + 编译期注册表（FR-CONV-01，重名注册拒绝）
//!
//! 红线（PFR 3.4）：本 crate 零授权语义——只定义"何时必须问"（Gate trait），不定义"答案是什么"。

pub mod allowfile;
pub mod backpressure;
pub mod blockstream;
pub mod budget;
pub mod converter;
pub mod converters;
pub mod error;
pub mod frame;
pub mod gate;
pub mod peer;
pub mod violation;

pub mod prelude {
    pub use crate::allowfile::{glob_single_star, AllowEntry, AllowFileGate};
    pub use crate::backpressure::{frame_channel, FrameRx, FrameTx, TokenBucket};
    pub use crate::blockstream::{
        Begin, BlockStreamConfig, InMemoryResumeStore, ResumeKey, ResumeStore, ACK_WINDOW,
        BLOCK_SIZE,
    };
    pub use crate::budget::{BudgetState, BudgetVerdict, UnauthBudget};
    pub use crate::converter::{
        Converter, Limits, RawStream, Registry, SessionCtx, SessionIo, SessionStats,
    };
    pub use crate::converters::{
        DnsResolver, HttpApiRequest, HttpApiResponse, HttpGw, HttpGwConfig, MqttGw, MqttGwConfig,
        PrintBackend, PrintGw, PrintGwConfig, PrinterInfo, OpenRequest, TcpForward, TokioResolver,
        UdpSession, UdsForward, CastConfig, CastEvent, ProviderEvent, parse_frame_header,
        CastHub, Feedback, FeedbackSlot, FrameSink, StreamCast, CAST_HEADER_LEN,
    };
    #[cfg(feature = "serial")]
    pub use crate::converters::SerialTap;
    #[cfg(feature = "usb")]
    pub use crate::converters::{UsbEvent, UsbTap, UsbTapConfig, UsbRequest};
    pub use crate::error::FabricError;
    pub use crate::frame::{Frame, FrameCodec, FrameError, FrameKind, FLAG_EOM, FLAG_URGENT};
    pub use crate::gate::{DefaultDenyGate, Gate, GateDecision, StreamRequest};
    pub use crate::GATE_RECHECK;
    pub use crate::peer::PeerId;
    pub use crate::violation::{ViolationTracker, MAX_VIOLATIONS};
}

/// Gate 周期复核默认间隔（FR-GATE-03③：默认 30s；撤销走 FR-GATE-03④ 撤销主动通道，不经此等待）
pub const GATE_RECHECK: std::time::Duration = std::time::Duration::from_secs(30);
