//! 错误段位 TUN-（暂列 fabric-tun crate 内部；承载协议名定稿时随 PF 附录C 入册，见 PF L707 注）。

#[derive(Debug, thiserror::Error)]
pub enum FabricTunError {
    /// TUN-001 稳定 IP 候选槽位耗尽（253 槽位全占）
    #[error("TUN-001 稳定 IP 分配失败：候选槽位耗尽（mesh={0}）")]
    SlotsExhausted(String),
    /// TUN-002 成员名单重复（同一 PeerId 不能持有两个 TUN 槽位）
    #[error("TUN-002 成员名单重复：{0}")]
    MemberDuplicated(String),
    /// TUN-003 参数非法（网段 / mesh_id / 成员公钥）
    #[error("TUN-003 参数非法：{0}")]
    InvalidParam(String),
    /// TUN-004 设备操作失败（TUN 创建 / 路由 / IO，feature=device）
    #[error("TUN-004 设备操作失败：{0}")]
    Device(String),
    /// TUN-005 权限不足（桌面管理员 / CAP_NET_ADMIN / Android VpnService，feature=device）
    #[error("TUN-005 权限不足：{0}")]
    Permission(String),
    /// TUN-006 残留治理失败（状态文件读写 / 清理，feature=device）
    #[error("TUN-006 残留治理失败：{0}")]
    Residual(String),
}
