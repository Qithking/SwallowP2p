//! fabric —— PeerFabric facade（FD-9：三类消费者共用同一公开 API）
//!
//! 上层（Rust crate / 绑定包 / CLI）只依赖本 crate；重导出公开类型，
//! 禁止触及 fabric-node / fabric-convert 内部（FR-BIND-06）。

// 连接域（fabric-node）
pub use fabric_node::{
    group_leave, group_register, group_revoke, group_snapshot, identity_init, short_id_of,
    AuthConfig, ConnState, FabricNode, FileConfig, GroupConfig, GroupEntry, GroupMember, GroupRole,
    GroupUsageAgg, GrantBrief, NodeConfig, NodeEvent, PeerSection, PeerUsageSummary, PeerView, PrintSection,
    SessionView, SharedState, TokenRecord, TokenStore, UsageQuad,
};

// 本地 IPC 查询通道（PF 4.6.6 M2 IPC：cli 查询 serve 运行态水位；套接字文件名防路径漂移）
pub use fabric_node::config::IPC_SOCK_NAME;

// 会话域 + 转换域（fabric-convert）
pub use fabric_convert::prelude::*;

// BlockStream 文件块流公开面（FR-CONV-07 / PF 6.7，M3 · AC-M3-03 断点续传）：
// 上层 /peercap/fs/1.0.0 通道的传输载体——基座只提供帧与校验机制，
// 不注册进 Registry（PF 附录 B 注）；op 语义（目录浏览/分块传输）由上层定义。
// 本仓内以 crate 集成测试交付验收，真实消费者为上层项目（PC1 6.5 fs 通道）。
pub use fabric_convert::blockstream::{
    encode_ack, encode_block, normalize_path, recv_file, send_file, Begin, BlockStreamConfig,
    InMemoryResumeStore, ResumeKey, ResumeStore, ACK_WINDOW, BLOCK_SIZE, MAX_TOTAL_LEN,
    RETRANSMIT_DEFAULT,
};

// M2 内建传输类转换器约束参数（上层按能力约束注入，PF 6.2~6.5）
pub use fabric_convert::converters::{
    SerialTapConfig, TcpForwardConfig, UdpSessionConfig, UdsForwardConfig,
};

// PrintGw CUPS 后端（macOS/Linux；Windows 首版不含 PrintGw，编译门控）
#[cfg(not(windows))]
pub use fabric_convert::converters::CupsBackend;

// TunIp 域（fabric-tun，M3 FR-CONV-10）：稳定 IP 映射与网格常量
// （TUN-段位暂列内部命名，待协议名定稿后随 PF 附录 C 入册）
pub use fabric_tun::{
    assign_ip, build_mapping, iface_name, stable_ip, FabricTunError, MESH_CIDR, SALT_PREFIX,
    SLOT_MAX, SLOT_MIN, TUN_MTU,
};

// TUN 设备面（feature = "device" 显式开启；macOS 下 TunMesh 接受内核分配的 utun 名）
#[cfg(feature = "device")]
pub use fabric_tun::device::{cleanup_stale, spawn_signal_teardown, TunMesh};

/// 基座版本（status --json 的 version 字段）
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// 上层消费入口示例类型别名（绑定包 bridge 层直接引用）
pub type FabricRuntimeGate = dyn Gate;

#[cfg(test)]
mod tests {
    use super::*;

    /// 上层最小消费面核验：只经 facade 即可完成 Gate + Registry + 节点装配
    #[tokio::test]
    async fn facade_surface() {
        let registry = Registry::new();
        let gate: std::sync::Arc<FabricRuntimeGate> = std::sync::Arc::new(DefaultDenyGate);
        // 临时密钥 + 关闭监听（端口 0）与 mDNS：纯装配核验，不占用端口
        let dir = std::env::temp_dir().join(format!("fabric-facade-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = NodeConfig {
            quic_port: 0,
            tcp_port: 0,
            mdns: false,
            dht: false,
            key_file: Some(dir.join("ed25519.key")),
            ..NodeConfig::default()
        };
        let (_node, _events) = FabricNode::new(cfg, Some(gate), registry).unwrap();
        assert!(!VERSION.is_empty());
        // 帧契约常量经 facade 可达
        assert_eq!(fabric_convert::frame::MAX_PAYLOAD_BYTES, 1024 * 1024);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
