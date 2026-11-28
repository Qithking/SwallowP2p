//! 连接域参数（FR-CONN-09：全量可配置；键名与 PF 4.5 参数总表一致）
//!
//! `FileConfig` 承载 fabric.toml 声明式模型（PFA 4.2 权威节结构），映射为内部扁平 `NodeConfig`。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeConfig {
    /// QUIC (UDP) 监听端口；0 = 关闭该传输（FR-CONN-08）
    pub quic_port: u16,
    /// TCP 监听端口；0 = 关闭该传输
    pub tcp_port: u16,
    /// 身份密钥文件（Ed25519 protobuf 编码）；None = 默认 `~/.fabric/ed25519.key`（PFA 4.2：缺省时首次启动生成）
    pub key_file: Option<PathBuf>,
    /// L1 mDNS 同网段零配置发现（FR-CONN-01）
    pub mdns: bool,
    /// L2 rendezvous 登记点地址（跨网段首选）
    pub rendezvous: Vec<String>,
    /// L3 Kademlia DHT（可选，默认关闭）
    pub dht: bool,
    /// L2 命名空间（现状值挂 D-REQ-01③）
    pub rendezvous_namespace: String,
    /// 隐藏通告（FR-CONN-02）：mDNS TXT 不携带上层业务标识
    pub mdns_hidden: bool,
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
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            quic_port: 4001,
            tcp_port: 4001,
            key_file: None,
            mdns: true,
            rendezvous: Vec::new(),
            dht: false,
            rendezvous_namespace: "fabric".to_string(),
            mdns_hidden: true,
            idle_timeout_secs: 300,
            retry_interval_secs: 30,
            pending_timeout_secs: 60,
            allowed_peers: Vec::new(),
            allow_file: None,
            relay_role: false,
        }
    }
}

impl NodeConfig {
    /// 默认身份密钥路径 `~/.fabric/ed25519.key`
    pub fn default_key_file() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        Path::new(&home).join(".fabric").join("ed25519.key")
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
}

/// [[tunnel]] 节（PFA 4.2；M1 支持 proto="echo" 联调隧道）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelSection {
    pub local_port: u16,
    /// 对端 PeerId
    pub via: String,
    /// M1 仅 "echo"（联调）；"tcp" 由 TcpForward M2 交付
    pub proto: String,
    /// 资源目标（echo 联调隧道忽略；tcp 形态为 host:port）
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
    pub mdns: bool,
    pub rendezvous: Vec<String>,
    pub dht: bool,
}

impl Default for DiscoverySection {
    fn default() -> Self {
        Self { mdns: true, rendezvous: Vec::new(), dht: false }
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
            allow_file: self.gate.allow_file.clone(),
            relay_role: self.relay.role,
            ..NodeConfig::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!nc.mdns);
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
        assert!(nc.mdns);
    }
}
