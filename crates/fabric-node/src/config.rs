//! 连接域参数（FR-CONN-09：全量可配置；键名与 PF 4.5 参数总表一致）
//!
//! `FileConfig` 承载 fabric.toml 声明式模型（PFA 4.2 权威节结构），映射为内部扁平 `NodeConfig`。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 内置公共 DHT 引导节点（libp2p/IPFS 官方 bootstrap，dnsaddr 形式）。
/// 大陆等网络环境可能不可达（DNS 污染），可经 fabric.toml [discovery] dht_bootstrap 覆盖。
/// 内置 DHT 引导节点（libp2p 官方公共 bootstrap；PeerId 锚定 `_dnsaddr.bootstrap.libp2p.io`
/// TXT 实测权威值，守卫测试 builtin_bootstrap_pins_official_peer_ids 防篡改——
/// dnsaddr 拨号按 /p2p 段过滤 TXT 结果，ID 错一格即 No Matching Records Found 全失败）
pub const DEFAULT_DHT_BOOTSTRAP: &[&str] = &[
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmNnooDu7bfjPFoTZYxMNLWUQJyrVwtbZg5gBMjTezGAJN",
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmQCU2EcMqAqQPR2i9bChDtGNJchTbq5TbXJJ16u19uLTa",
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmbLHAnMoJPWSCR5Zhtx6BHJX9KiKNN6tpvbUcqanj75Nb",
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmcZf59bWwK5XFi76CZX8cbJ4BhTzzA3gU1ZjYZcYW3dwt",
];

/// 内置公共 relay 中继候选（libp2p 官方 bootstrap 节点，同时提供 circuit relay v2 hop 服务）。
/// 优先级：用户显式配置 relay_addrs > 此内置列表。内置节点全不可达时上层明确回落 NET-002 文案，不静默失败。
/// 与 DEFAULT_DHT_BOOTSTRAP 同列表同口径（dnsaddr 形式 + 权威 PeerId），libp2p 按 dnsaddr TXT
/// 自动解析实际地址（QUIC 优先 + TCP 兼容）。大陆等 DNS 污染环境可能不可达，可经 fabric.toml
/// [discovery] relay_addrs 覆盖为自建 relay 或其他可达公共中继。
pub const DEFAULT_RELAY_ADDRS: &[&str] = &[
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmNnooDu7bfjPFoTZYxMNLWUQJyrVwtbZg5gBMjTezGAJN",
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmQCU2EcMqAqQPR2i9bChDtGNJchTbq5TbXJJ16u19uLTa",
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmbLHAnMoJPWSCR5Zhtx6BHJX9KiKNN6tpvbUcqanj75Nb",
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmcZf59bWwK5XFi76CZX8cbJ4BhTzzA3gU1ZjYZcYW3dwt",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeConfig {
    /// QUIC (UDP) 监听端口；0 = 关闭该传输（FR-CONN-08）
    pub quic_port: u16,
    /// TCP 监听端口；0 = 关闭该传输
    pub tcp_port: u16,
    /// 身份密钥文件（Ed25519 protobuf 编码）；None = 默认 `~/.fabric/ed25519.key`（PFA 4.2：缺省时首次启动生成）
    pub key_file: Option<PathBuf>,
    /// L1 mDNS 同网段发现开关（FR-CONN-01；缺省开——mDNS → DHT → relay 降级链入口）
    pub mdns: bool,
    /// L2 rendezvous 登记点地址（跨网段首选）
    pub rendezvous: Vec<String>,
    /// L3 Kademlia DHT（缺省开：跨网段发现走公共 DHT 发布/查询）
    pub dht: bool,
    /// DHT 引导节点 multiaddr 列表（含 /p2p 段；空 = 走 DEFAULT_DHT_BOOTSTRAP 内置公共列表）
    pub dht_bootstrap: Vec<String>,
    /// relay 中继候选 multiaddr 列表（含 /p2p/<PeerId> 段）。
    /// 用户显式配置时优先使用；空 = 回落内置 DEFAULT_RELAY_ADDRS 公共中继列表。
    /// 兜底拨号逻辑（runtime.rs）：先判断 relay_addrs_or_default() 非空才发起 circuit 拨号。
    pub relay_addrs: Vec<String>,
    /// DHT 地址重发布周期（秒；默认 1800 = 30min）
    pub dht_publish_interval_secs: u64,
    /// DHT 发布记录 TTL（秒；默认 7200 = 2h）
    pub dht_record_ttl_secs: u64,
    /// L2 命名空间（现状值挂 D-REQ-01③）
    pub rendezvous_namespace: String,
    /// 空闲超时：5min 无活跃子流断开（FR-CONN-07）
    pub idle_timeout_secs: u64,
    /// Offline 重试间隔（FR-CONN-07）
    pub retry_interval_secs: u64,
    /// Gate Pending 挂起超时（FR-GATE-04：默认 60s 超时即 Deny）
    pub pending_timeout_secs: u64,
    /// relay 准入名单（allowed_peers 未配置时仅按配额，FR-CONN-10；名单拒绝执行为 M2 AC-M2-03）
    pub allowed_peers: Vec<String>,
    /// 本地 Gate 白名单文件（FR-GATE-06 allow.toml；None = 无白名单 = 全拒）
    pub allow_file: Option<PathBuf>,
    /// relay + rendezvous 服务角色（PF 4.4：`fabric relay run` / fabric.toml [relay] role=true）
    pub relay_role: bool,
    /// 本地 IPC 查询套接字（PF 4.6.6 M2 IPC；None = `~/.fabric/ipc.sock` 缺省布局）
    pub ipc_sock: Option<PathBuf>,
    /// 设备别名（2026-12-03 别名广播）：经 identify agent_version 字段广播给对端，
    /// 对端在 peers 快照 alias 字段展示（显示规则：别名优先，无则设备代码）。
    /// 构造期固定——运行中修改需节点重启生效；None/空 = 不广播（对端显示设备代码）
    pub alias: Option<String>,
    /// id+口令连接认证（PF v1.3 4.6：服务端凭据路径等）
    pub auth: AuthConfig,
    /// 持久目标表（[[peer]]：短 id + 地址 + 口令；PF v1.3 4.6.4，FileConfig.peer 透传）
    pub peers: Vec<PeerSection>,
    /// 分组角色（PF v1.4 4.7：G = 分组角色节点；crate 层内部参数，
    /// fabric.toml [group] 段映射与 serve [group] 形态属批次②）
    pub group: GroupConfig,
    /// SSH 授权语义出站目标端口（PF v1.5 6.14 / FD-13：target=ssh 保留字授权时连接本机 sshd）
    pub ssh_port: u16,
}

/// [auth] 段（PF v1.3 4.6.3；None 路径 = ~/.fabric/ 缺省布局）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthConfig {
    /// 口令哈希存储；None = `~/.fabric/tokens.toml`（grants.toml 同目录）
    pub tokens_file: Option<PathBuf>,
}

/// 分组角色内部参数（PF v1.4 4.7；fabric.toml [group] 段映射属批次②）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupConfig {
    /// true = 本节点以 G（分组角色）运行：创建者 = 管理员（4.7.1）
    pub enabled: bool,
    /// 组权限池持久化文件；None = `~/.fabric/group_pool.toml`（0600，4.7.3）
    pub pool_file: Option<PathBuf>,
}

/// [ssh] 段（PF v1.5 6.14 / FD-13：ssh = tcp 端口特例纯授权语义）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SshSection {
    /// 本机 sshd 端口（target=ssh 保留字授权时的真实出站目标；缺省 22）
    pub port: u16,
}

impl Default for SshSection {
    fn default() -> Self {
        Self { port: 22 }
    }
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            quic_port: 4001,
            tcp_port: 4001,
            key_file: None,
            // mDNS / DHT 缺省开（2026-12-08 裁决：mDNS → P2P 打洞 → 中继兜底降级链入口；
            // 推翻 requirement.md v0.2"自动发现开关默认关"，同步写回需求文档）
            mdns: true,
            rendezvous: Vec::new(),
            dht: true,
            // DHT 引导 / relay 候选缺省走内置公共列表（转 Vec 时留空由消费方取默认，见 dht_bootstrap_or_default）
            dht_bootstrap: DEFAULT_DHT_BOOTSTRAP.iter().map(|s| s.to_string()).collect(),
            relay_addrs: DEFAULT_RELAY_ADDRS.iter().map(|s| s.to_string()).collect(),
            dht_publish_interval_secs: 1800,
            dht_record_ttl_secs: 7200,
            rendezvous_namespace: "fabric".to_string(),
            idle_timeout_secs: 300,
            retry_interval_secs: 30,
            pending_timeout_secs: 60,
            allowed_peers: Vec::new(),
            allow_file: None,
            relay_role: false,
            ipc_sock: None,
            // 别名缺省不广播（显示回退设备代码）
            alias: None,
            auth: AuthConfig::default(),
            peers: Vec::new(),
            group: GroupConfig::default(),
            ssh_port: 22,
        }
    }
}

impl NodeConfig {
    /// 默认身份密钥路径 `~/.fabric/ed25519.key`
    pub fn default_key_file() -> PathBuf {
        Self::default_fabric_dir().join("ed25519.key")
    }

    /// `~/.fabric`（缺省凭据/授权/运行态目录）
    pub fn default_fabric_dir() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        Path::new(&home).join(".fabric")
    }

    /// 口令存储路径（缺省 `~/.fabric/tokens.toml`）
    pub fn tokens_file(&self) -> PathBuf {
        self.auth
            .tokens_file
            .clone()
            .unwrap_or_else(|| Self::default_fabric_dir().join("tokens.toml"))
    }

    /// 组权限池路径（缺省 `~/.fabric/group_pool.toml`；PF v1.4 4.7.3）
    pub fn group_pool_file(&self) -> PathBuf {
        self.group
            .pool_file
            .clone()
            .unwrap_or_else(|| Self::default_fabric_dir().join("group_pool.toml"))
    }

    /// DHT 引导节点列表（空 = 回退内置 DEFAULT_DHT_BOOTSTRAP；统一「未配置即内置公共列表」语义）
    pub fn dht_bootstrap_or_default(&self) -> Vec<String> {
        if self.dht_bootstrap.is_empty() {
            DEFAULT_DHT_BOOTSTRAP.iter().map(|s| s.to_string()).collect()
        } else {
            self.dht_bootstrap.clone()
        }
    }

    /// relay 中继候选列表（空 = 回退内置 DEFAULT_RELAY_ADDRS）
    pub fn relay_addrs_or_default(&self) -> Vec<String> {
        if self.relay_addrs.is_empty() {
            DEFAULT_RELAY_ADDRS.iter().map(|s| s.to_string()).collect()
        } else {
            self.relay_addrs.clone()
        }
    }

    /// 使用统计目录（缺省 `~/.fabric/usage/`；PF v1.4 7.4.2 / FR-STAT-01）
    pub fn usage_dir(&self) -> PathBuf {
        Self::default_fabric_dir().join("usage")
    }
}

// ---------- fabric.toml 声明式模型（PFA 4.2） ----------

/// fabric.toml 文件模型（节结构与 PFA 4.2 一致；键名与 PF 4.5 参数总表一致）
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FileConfig {
    pub identity: IdentitySection,
    pub listen: ListenSection,
    pub discovery: DiscoverySection,
    pub gate: GateSection,
    pub relay: RelaySection,
    /// 共享面：远程端口镜像（[[tunnel]]；M1 仅 echo 联调，TcpForward M2 交付）
    pub tunnel: Vec<TunnelSection>,
    /// id+口令连接认证（[auth]；PF v1.3 4.6.3）
    pub auth: AuthSection,
    /// 持久目标表（[[peer]]：短 id + 地址 + 口令；PF v1.3 4.6.4）
    pub peer: Vec<PeerSection>,
    /// 虚拟房间分组域（[group]：role / pool_file；PF v1.4 4.7）
    pub group: GroupSection,
    /// SSH 授权语义（[ssh]：target=ssh 保留字授权时的本机 sshd 端口；PF v1.5 6.14 / FD-13）
    pub ssh: SshSection,
    /// 打印网关（[[print]]：backend / rpm；PF v1.5 6.15——显式注册，缺省不装配）
    pub print: Vec<PrintSection>,
}

/// [[print]] 节（PF v1.5 6.15）：每条 = 一个显式注册的打印网关；backend 当前仅 "cups"
/// （macOS/Linux；Windows 编译门控首版不含，配置了也不生效并告警）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PrintSection {
    /// 打印后端（缺省 "cups"）
    pub backend: String,
    /// RPM 滑窗限速（0 = 不限；governor 对齐 6.8 口径）
    pub rpm: u32,
}

impl Default for PrintSection {
    fn default() -> Self {
        Self { backend: "cups".into(), rpm: 0 }
    }
}

/// [[tunnel]] 节（PFA 4.2；M1 支持 proto="echo" 联调隧道；v1.3 增 socks / ssh 免 --target 短名）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelSection {
    pub local_port: u16,
    /// 对端 PeerId
    pub via: String,
    /// M1 仅 "echo"（联调）；"tcp" 由 TcpForward M2 交付；v1.3 增 "socks"（PF 6.13）/ "ssh"（PF v1.5 6.14）
    pub proto: String,
    /// 资源目标（echo 联调隧道忽略；tcp 形态为 host:port；socks / ssh 免 --target）
    pub target: String,
    /// 可选对端 multiaddr 提示（含 /p2p/ 段；缺省走发现）
    #[serde(default)]
    pub addr: String,
}

impl Default for TunnelSection {
    fn default() -> Self {
        Self {
            local_port: 0,
            via: String::new(),
            proto: "echo".into(),
            target: String::new(),
            addr: String::new(),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IdentitySection {
    /// 缺省时首次启动生成（PFA 4.2）
    pub key_file: Option<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ListenSection {
    pub quic_port: u16,
    pub tcp_port: u16,
}

impl Default for ListenSection {
    fn default() -> Self {
        Self { quic_port: 4001, tcp_port: 4001 }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoverySection {
    /// mDNS 缺省开（2026-12-08 裁决：mDNS → DHT → relay 降级链入口；显式 mdns = false 关闭）
    pub mdns: bool,
    pub rendezvous: Vec<String>,
    pub dht: bool,
    /// DHT 引导节点列表（空 = 内置公共列表 DEFAULT_DHT_BOOTSTRAP）
    pub dht_bootstrap: Vec<String>,
    /// relay 中继候选列表（空 = 内置公共列表 DEFAULT_RELAY_ADDRS）
    pub relay_addrs: Vec<String>,
    /// DHT 地址重发布周期（秒；0 = 内置默认 1800）
    pub dht_publish_interval_secs: u64,
    /// DHT 发布记录 TTL（秒；0 = 内置默认 7200）
    pub dht_record_ttl_secs: u64,
}

impl Default for DiscoverySection {
    fn default() -> Self {
        Self {
            // fabric.toml 缺字段 = 缺省开（与 NodeConfig::default 口径一致；显式 false 才关闭）
            mdns: true,
            rendezvous: Vec::new(),
            dht: true,
            dht_bootstrap: Vec::new(),
            relay_addrs: Vec::new(),
            dht_publish_interval_secs: 0,
            dht_record_ttl_secs: 0,
        }
    }
}

impl DiscoverySection {
    /// 发布周期取值（0 = 未配置回退默认 1800）
    pub fn publish_interval_or_default(&self) -> u64 {
        if self.dht_publish_interval_secs == 0 { 1800 } else { self.dht_publish_interval_secs }
    }

    /// 记录 TTL 取值（0 = 未配置回退默认 7200）
    pub fn record_ttl_or_default(&self) -> u64 {
        if self.dht_record_ttl_secs == 0 { 7200 } else { self.dht_record_ttl_secs }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GateSection {
    /// 最小 Gate 白名单（FR-GATE-06）；缺省 = 全拒（FR-GATE-02）
    pub allow_file: Option<PathBuf>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RelaySection {
    /// true 时随 serve 一并拉起 relay + rendezvous 服务角色（PF 4.4）
    pub role: bool,
}

/// [auth] 节（PF v1.3 4.6.3）
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthSection {
    /// 口令哈希存储路径；缺省 `~/.fabric/tokens.toml`
    pub tokens_file: Option<PathBuf>,
}

/// [group] 节（PF v1.4 4.7：虚拟房间分组域；role 形态复用 [relay] role）
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupSection {
    /// true 时以分组角色（G）运行：持组权限池目录，创建者 = 管理员（4.7.1）
    pub role: bool,
    /// 组权限池持久化文件；缺省 `~/.fabric/group_pool.toml`（0600）
    pub pool_file: Option<PathBuf>,
}

/// [[peer]] 持久目标表条目（PF v1.3 4.6.4：`fabric peer add` 写入）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PeerSection {
    /// 目标短 id（16 hex；防冒充前缀比对键）
    pub id: String,
    /// 目标 multiaddr（须含 /p2p/ 段）
    pub addr: String,
    /// 口令明文（发起端持有；服务端只存哈希）
    pub token: String,
    /// 备注名
    pub name: String,
}

impl FileConfig {
    /// 解析 fabric.toml；文件不存在时返回默认配置（开发/联调友好）
    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
        toml::from_str(&raw).map_err(|e| format!("fabric.toml 解析失败: {e}"))
    }

    /// 映射为连接域扁平参数
    pub fn to_node_config(&self) -> NodeConfig {
        NodeConfig {
            quic_port: self.listen.quic_port,
            tcp_port: self.listen.tcp_port,
            key_file: self.identity.key_file.clone(),
            mdns: self.discovery.mdns,
            rendezvous: self.discovery.rendezvous.clone(),
            dht: self.discovery.dht,
            dht_bootstrap: self.discovery.dht_bootstrap.clone(),
            relay_addrs: self.discovery.relay_addrs.clone(),
            dht_publish_interval_secs: self.discovery.publish_interval_or_default(),
            dht_record_ttl_secs: self.discovery.record_ttl_or_default(),
            allow_file: self.gate.allow_file.clone(),
            relay_role: self.relay.role,
            auth: AuthConfig { tokens_file: self.auth.tokens_file.clone() },
            peers: self.peer.clone(),
            group: GroupConfig { enabled: self.group.role, pool_file: self.group.pool_file.clone() },
            ssh_port: self.ssh.port,
            ..NodeConfig::default()
        }
    }

    /// 写回 fabric.toml（peer add / peer rm 持久化目标表）
    ///
    /// [[peer]] 段含口令明文：落盘后收紧为 0600（敏感凭据不对外可读）
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        let s = toml::to_string_pretty(self).map_err(|e| format!("fabric.toml 序列化失败: {e}"))?;
        std::fs::write(path, s).map_err(|e| format!("fabric.toml 写入失败: {e}"))?;
        restrict_sensitive_permissions(path);
        Ok(())
    }
}

/// IPC 套接字文件名（`~/.fabric/` 下；cli 客户端与 node 服务端共用，防路径漂移）。
/// 跨平台常量（通道本身仅 unix，见 ipc 模块）：cli 引用与 fabric re-export 不断链
pub const IPC_SOCK_NAME: &str = "ipc.sock";

/// 敏感凭据落盘收口（口令/授权/身份密钥文件共用）：Unix 下收紧为 0600。
/// 非 Unix 平台无 POSIX 权限位，跳过（依赖目录隔离）。
pub(crate) fn restrict_sensitive_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            let mut perm = meta.permissions();
            perm.set_mode(0o600);
            let _ = std::fs::set_permissions(path, perm);
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DHT 内置引导/中继 PeerId 守卫（2026-12-08 NET-001 RCA）：
    /// 实施时曾写入「前缀正确、后缀错误」的伪 PeerId——dnsaddr 拨号会按 /p2p 段
    /// 过滤 TXT 解析结果，无匹配 → 4 个 bootstrap 全失败（No Matching Records Found）
    /// → 路由表空 → 自发布 quorum failed / 查询无节点 → 跨网段发现瘫痪（NET-001）。
    /// 权威值锚定 `_dnsaddr.bootstrap.libp2p.io` TXT 实测（sv15/ny5/am6/sg1），写死防再篡改。
    #[test]
    fn builtin_bootstrap_pins_official_peer_ids() {
        const OFFICIAL: [(&str, &str); 4] = [
            ("QmNnooDu7bfjPFoTZYxMNLWUQJyrVwtbZg5gBMjTezGAJN", "sv15"),
            ("QmQCU2EcMqAqQPR2i9bChDtGNJchTbq5TbXJJ16u19uLTa", "ny5"),
            ("QmbLHAnMoJPWSCR5Zhtx6BHJX9KiKNN6tpvbUcqanj75Nb", "am6"),
            ("QmcZf59bWwK5XFi76CZX8cbJ4BhTzzA3gU1ZjYZcYW3dwt", "sg1"),
        ];
        for (id, site) in OFFICIAL {
            // bootstrap 与 relay 同列表口径：两者都必须含权威 PeerId
            assert!(
                DEFAULT_DHT_BOOTSTRAP.iter().any(|a| a.contains(id)),
                "DEFAULT_DHT_BOOTSTRAP 缺权威 PeerId（{site}）: {id}"
            );
            assert!(
                DEFAULT_RELAY_ADDRS.iter().any(|a| a.contains(id)),
                "DEFAULT_RELAY_ADDRS 缺权威 PeerId（{site}）: {id}"
            );
            // 每条 multiaddr 的 /p2p 段必须完整等于权威值（防段残缺）
            let addr = DEFAULT_DHT_BOOTSTRAP
                .iter()
                .find(|a| a.contains(id))
                .expect("已由上一断言保证存在");
            let tail = addr.rsplit("/p2p/").next().unwrap();
            assert_eq!(tail, id, "multiaddr /p2p 段与权威值不一致: {addr}");
        }
    }

    #[test]
    fn file_config_roundtrip() {
        let dir = std::env::temp_dir().join(format!("fabric-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("fabric.toml");
        let raw = r#"
[identity]
key_file = "/tmp/ed25519.key"

[listen]
quic_port = 5001
tcp_port = 5002

[discovery]
mdns = false
rendezvous = ["relay.example.com:4001"]

[gate]
allow_file = "/tmp/allow.toml"

[relay]
role = true
"#;
        std::fs::write(&p, raw).unwrap();
        let cfg = FileConfig::load(&p).unwrap();
        let nc = cfg.to_node_config();
        assert_eq!(nc.quic_port, 5001);
        assert_eq!(nc.tcp_port, 5002);
        assert!(!nc.mdns, "显式 mdns = false 仍生效（可关闭）");
        assert_eq!(nc.rendezvous, vec!["relay.example.com:4001".to_string()]);
        assert_eq!(nc.key_file.as_deref(), Some(Path::new("/tmp/ed25519.key")));
        assert!(nc.relay_role);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_file_defaults() {
        let cfg = FileConfig::load("/nonexistent/fabric.toml").unwrap();
        let nc = cfg.to_node_config();
        assert_eq!(nc.quic_port, 4001);
        // 2026-12-08 裁决：mDNS / DHT 缺省开（降级链入口），显式 mdns = false 才关闭
        assert!(nc.mdns, "mDNS 缺省开");
        assert!(nc.dht, "DHT 缺省开");
        // 未配置 bootstrap / relay → 内置公共列表兜底
        assert!(nc.dht_bootstrap_or_default().iter().all(|a| a.contains("/p2p/")), "内置 bootstrap 须含 /p2p 段");
        assert!(nc.relay_addrs_or_default().iter().all(|a| a.contains("/p2p/")), "内置 relay 须含 /p2p 段");
        assert_eq!(nc.dht_publish_interval_secs, 1800);
        assert_eq!(nc.dht_record_ttl_secs, 7200);
    }

    #[test]
    fn auth_and_peer_sections() {
        let dir = std::env::temp_dir().join(format!("fabric-cfg-auth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("fabric.toml");
        let raw = r#"
[auth]
tokens_file = "/tmp/my-tokens.toml"

[[peer]]
id = "a1b2c3d4e5f60708"
addr = "/ip4/192.168.1.5/udp/4001/quic-v1/p2p/12D3KooWTest"
token = "secret-token"
name = "家里NAS"
"#;
        std::fs::write(&p, raw).unwrap();
        let cfg = FileConfig::load(&p).unwrap();
        assert_eq!(cfg.auth.tokens_file.as_deref(), Some(Path::new("/tmp/my-tokens.toml")));
        assert_eq!(cfg.peer.len(), 1);
        assert_eq!(cfg.peer[0].id, "a1b2c3d4e5f60708");
        assert_eq!(cfg.peer[0].name, "家里NAS");
        let nc = cfg.to_node_config();
        assert_eq!(nc.tokens_file(), PathBuf::from("/tmp/my-tokens.toml"));
        // 缺省 tokens 路径
        let nc2 = FileConfig::default().to_node_config();
        assert!(nc2.tokens_file().ends_with(".fabric/tokens.toml"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn peer_add_save_roundtrip() {
        let dir = std::env::temp_dir().join(format!("fabric-cfg-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("fabric.toml");
        let mut cfg = FileConfig::default();
        cfg.peer.push(PeerSection {
            id: "0123abcdabcd0123".into(),
            addr: "/ip4/10.0.0.2/tcp/4001/p2p/12D3KooWX".into(),
            token: "t".into(),
            name: "n".into(),
        });
        cfg.save(&p).unwrap();
        let back = FileConfig::load(&p).unwrap();
        assert_eq!(back.peer.len(), 1);
        assert_eq!(back.peer[0].id, "0123abcdabcd0123");
        // [[peer]] 含口令明文：落盘后须收紧为 0600（审计 LOW 修复）
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "含口令的 fabric.toml 须为 0600，实际 {mode:o}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
