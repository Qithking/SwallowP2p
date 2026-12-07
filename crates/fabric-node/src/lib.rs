//! fabric-node —— PeerFabric 连接域（PF v1.2 第 4 章 / PFA v1.1 FD 决策）
//!
//! 职责（PF 3.2）：Swarm 生命周期、三级发现、打洞、中继、连接与子流管理、连接状态机。
//! 约束：全基座唯一 Swarm 持有者（FD-4）；唯一 libp2p 消费面（FD-1 依赖规则）；
//! 对上层只暴露 FabricNode API（PF 8.2）。

pub mod auth;
pub mod behaviour;
pub mod config;
pub mod events;
pub mod group;
/// 本地 IPC 查询通道（UDS，PF 4.6.6）：仅 unix 平台（Windows 首版不含，见 ipc.rs 模块注释）
#[cfg(unix)]
pub mod ipc;
pub mod node;
pub mod runtime;
pub mod usage;

pub use auth::{short_id_of, AuthRequest, AuthResponse, GrantBrief, GrantStore, TargetEntry,
    TokenRecord, TokenStore};

pub use behaviour::protos;
pub use config::{AuthConfig, AuthSection, FileConfig, GroupConfig, NodeConfig, PeerSection, PrintSection};
pub use events::NodeEvent;
pub use group::{
    group_leave, group_register, group_remove, group_request, group_revoke, group_snapshot,
    group_usage_report, group_use, GroupEntry, GroupError, GroupMember, GroupNotify, GroupRequest,
    GroupResponse, GroupRole, GroupState, GroupUsageAgg, GroupUsageEvent, LocalSnapshot, UseTarget,
    GROUP_ERR_BAD_ENVELOPE, GROUP_ERR_BAD_ROLE, GROUP_ERR_NOT_OWNER, GROUP_PROTO,
};
pub use node::{identity_init, ConnDirection, FabricNode, PeerView, SessionView, SharedState};
pub use runtime::EchoConverter;
pub use usage::{PeerUsageSummary, UsageLog, UsageQuad};

/// 对端连接状态机（PF 4.3，FR-CONN-07）：基座只维护传输层事实，
/// 是否放行某条子流始终是 Gate 的答案，不是连接状态的一部分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnState {
    /// 发现中（获得对端地址前）
    Discovering,
    /// 拨号中
    Dialing,
    /// 传输层已连上，Noise 握手 + identify 进行中
    Handshaking,
    /// Noise 握手完成，可复用子流
    Connected,
    /// 掉线（定时重试间隔见 NodeConfig.retry_interval_secs）
    Offline,
    /// 已关闭
    Closed,
}
