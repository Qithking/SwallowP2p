//! fabric-cli —— PeerFabric 独立使用形态（PF v1.2 第 9 章 / FR-CLI-01）
//!
//! M1 最小集：id init / discover / allow / tunnel open（echo 联调）/ relay run / serve / status。
//! M2：tunnel open 扩展 tcp/udp/uds/serial + [[tunnel]] 声明式拉起。
//! M3：gw http / gw mqtt 端侧网关常驻命令（PF 9 章命令树 M3 行）。
//!
//! 结构说明：bin（src/main.rs）为薄入口仅接线 `run()`，全部实现位于本 lib，
//! 使纯函数（parse_ttl / gw_gate）与命令树类型（Cli 及子枚举）可被 tests/ 以
//! 外部视角测试。最小 pub 面：run / parse_ttl / gw_gate / 命令树类型；
//! mirror_tunnel / tunnel_open / serve / status 等输出与常驻实现保持私有。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use fabric::{
    AllowEntry, AllowFileGate, DefaultDenyGate, FabricNode, FileConfig, Gate, HttpGw, HttpGwConfig,
    MqttGw, MqttGwConfig, NodeConfig, NodeEvent, PeerSection, PeerView, Registry, TokenStore,
};

pub mod socks5;

/// 顶层命令树（clap derive，#[command(...)] 属性随迁移原样保留）
#[derive(Parser)]
#[command(name = "fabric", version, about = "PeerFabric 独立使用形态：跨 NAT 加密隧道与协议网关基座")]
pub struct Cli {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand)]
pub enum Cmd {
    /// 身份操作（Ed25519，PeerId 展示）
    Id {
        #[command(subcommand)]
        op: IdOp,
    },
    /// 服务端口令管理（PF v1.3 4.6.3：签发/列出/撤销）
    Token {
        #[command(subcommand)]
        op: TokenOp,
    },
    /// 持久目标表管理（PF v1.3 4.6.4：写入 fabric.toml [[peer]]）
    Peer {
        #[command(subcommand)]
        op: PeerOp,
    },
    /// 列出可达对端（三级发现结果快照）
    Discover {
        /// fabric.toml 路径（缺省使用默认参数 + mDNS）
        #[arg(long)]
        config: Option<PathBuf>,
        /// 发现等待时长（秒）
        #[arg(long, default_value_t = 10)]
        timeout: u64,
    },
    /// 本地 Gate 白名单（FR-GATE-06 allow.toml）
    Allow {
        #[command(subcommand)]
        op: AllowOp,
    },
    /// 远程端口镜像（消费端；M1 最小集走 echo 联调协议）
    Tunnel {
        #[command(subcommand)]
        op: TunnelOp,
    },
    /// 端侧网关常驻命令（PF 9 章命令树 M3 行）：gw http / gw mqtt
    Gw {
        #[command(subcommand)]
        op: GwOp,
    },
    /// 自建中继/登记点角色（PF 4.4：relay + rendezvous 同进程；PFR-S3-06① 统一子命令口径）
    Relay {
        /// relay 配置（fabric.toml 同构；[relay] role=true 生效）——旧口径 fallback：
        /// 无子命令时使用（保持 fabric relay --config relay.toml 直跑可用）
        #[arg(long, default_value = "relay.toml")]
        config: PathBuf,
        #[command(subcommand)]
        op: Option<RelayOp>,
    },
    /// 声明式常驻形态：一份配置启动全部角色（FR-SRV-01，PFA 4.2）
    Serve {
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 本地状态快照（FR-SRV-05 最小口径；--json 供探活）
    Status {
        #[arg(long)]
        json: bool,
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// 连接查询面（PF v1.3 4.6.6：读 serve 运行态快照，短 id/方向/relay/会话/授权）
    Peers,
}

#[derive(Subcommand)]
pub enum IdOp {
    /// 生成身份（密钥已存在则展示现有 PeerId）
    Init {
        #[arg(long)]
        key_file: Option<PathBuf>,
    },
}

/// token 子命令（PF v1.3 4.6.3：服务端口令哈希落盘，明文仅签发时输出一次）
#[derive(Subcommand)]
pub enum TokenOp {
    /// 签发口令（输出一次性明文口令，仅此一次；缺省临时口令 TTL 24h）
    Create {
        #[arg(long, default_value = "")]
        name: String,
        /// 固定口令（不过期；与 --ttl 互斥语义，fixed 优先）
        #[arg(long)]
        fixed: bool,
        /// 临时口令有效期（如 24h / 30m / 30s / 纯数字秒；缺省 24h）
        #[arg(long, default_value = "24h")]
        ttl: String,
        /// fabric.toml 路径（读 [auth].tokens_file；缺省 ~/.fabric/tokens.toml）
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 列出口令记录（不回显明文）
    List {
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 撤销口令（服务端已授权对端将过期连带撤销并断连）
    Revoke {
        id: String,
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
}

/// peer 子命令（PF v1.3 4.6.4：发起端持久目标表）
#[derive(Subcommand)]
pub enum PeerOp {
    /// 登记目标对端（写入 fabric.toml [[peer]]；同短 id 覆盖更新）
    Add {
        /// 对端 multiaddr（须含 /p2p/ 段）
        addr: String,
        /// 目标短 id（16 hex；服务端 fabric id init 输出 ShortId）
        #[arg(long)]
        id: String,
        /// 口令明文（服务端 fabric token create 输出）
        #[arg(long)]
        token: String,
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 列出目标表
    List {
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 移除目标（按短 id）
    Rm {
        id: String,
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
}

#[derive(Subcommand)]
pub enum AllowOp {
    /// 增加白名单条目（peer × proto × 资源模式，'*' 单段通配）
    Add {
        peer: String,
        #[arg(long, default_value = "*")]
        proto: String,
        #[arg(long, default_value = "*")]
        target: String,
        #[arg(long, default_value = "allow.toml")]
        file: PathBuf,
    },
    /// 列出白名单条目
    List {
        #[arg(long, default_value = "allow.toml")]
        file: PathBuf,
    },
}

#[derive(Subcommand)]
pub enum TunnelOp {
    /// 打开远程端口镜像：本地端口流量经加密子流转发到对端
    Open {
        /// 本机镜像监听端口（默认仅绑定 127.0.0.1，FR-GATE-05）
        local_port: u16,
        /// 对端地址（须携带 /p2p/<PeerId> 段；可用 discover 输出；架构文档命令树口径为 --via，
        /// --addr 为旧用法别名保持兼容）
        #[arg(long, alias = "addr")]
        via: String,
        /// 隧道协议：echo（联调）/ tcp / udp / uds / serial（M2 传输类转换器）
        #[arg(long, default_value = "echo")]
        proto: String,
        /// 资源目标（tcp: host:port / uds: path / serial: path[@baud] / udp: host:port；
        /// 须在对端白名单内，echo 联调忽略）
        #[arg(long, default_value = "")]
        target: String,
        /// 子流建连超时（秒）
        #[arg(long, default_value_t = 20)]
        timeout: u64,
        /// 本端身份密钥（多实例时各自指定；缺省 ~/.fabric/ed25519.key）
        #[arg(long)]
        key_file: Option<PathBuf>,
        /// 目标短 id（16 hex；与 --token 成对提供则临时直传凭据，不落盘，PF v1.3 4.6.4）
        #[arg(long)]
        id: Option<String>,
        /// 口令明文（服务端 fabric token create 输出；一次性使用）
        #[arg(long)]
        token: Option<String>,
        /// 配置文件路径（缺省读 [[peer]] 持久目标表作凭据来源，PF v1.3 4.6.4）
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
}

/// relay 子命令（PFR-S3-06① 统一口径：fabric relay run --config relay.toml）
#[derive(Subcommand)]
pub enum RelayOp {
    /// 启动 relay + rendezvous 服务角色（配置 [relay] role=true 生效）
    Run {
        /// relay 配置（fabric.toml 同构；[relay] role=true 生效）
        #[arg(long, default_value = "relay.toml")]
        config: PathBuf,
    },
}

/// gw 子命令（PF 9 章命令树 M3 行）：提供端（本机资源经网关暴露给授权对端）
#[derive(Subcommand)]
pub enum GwOp {
    /// HTTP 反向代理网关：对端经 /peercap/httpapi/1.0.0 访问本机（可达）HTTP 服务
    Http {
        /// 上游 base URL（仅 http://，如 http://127.0.0.1:8123）
        #[arg(long)]
        base: String,
        /// 路径模板白名单（如 "GET /api/*" 或 "/api/*"，可多次；METHOD 前缀仅作标注，
        /// ACL 校验为路径维度；'*' 仅单段且仅末段；空 = 全拒）
        #[arg(long = "allow")]
        allow: Vec<String>,
        /// 授权对端 PeerId（可多次；缺省读 config 的 gate.allow_file）
        #[arg(long = "for")]
        for_peers: Vec<String>,
        /// fabric.toml 路径（连接域参数 + allow 文件缺省来源）
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// MQTT broker 受控访问网关：对端以 MQTT 客户端经子流接入本机可达 broker
    Mqtt {
        /// 真实 broker 地址 host:port（缺省 127.0.0.1:1883）
        #[arg(long, default_value = "127.0.0.1:1883")]
        broker: String,
        /// 订阅白名单（MQTT 通配语义，如 "home/+/state"，可多次；空 = 全拒）
        #[arg(long = "sub")]
        sub: Vec<String>,
        /// 授权对端 PeerId（可多次；缺省读 config 的 gate.allow_file）
        #[arg(long = "for")]
        for_peers: Vec<String>,
        /// fabric.toml 路径（连接域参数 + allow 文件缺省来源）
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();
}

/// 命令分派入口（bin 薄入口 fabric_cli::run 调用）。
/// 退出码语义保持拆分前口径：Ok(()) → 退出码 0；Err 上抛给 main 的 Termination
/// → 打印错误并以退出码 1 结束（与拆分前 `#[tokio::main] async fn main() -> Result<()>` 一致）
pub async fn run() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Id { op: IdOp::Init { key_file } } => {
            // id init 无需日志（保持输出可解析）
            let path = key_file.unwrap_or_else(NodeConfig::default_key_file);
            let peer_id = fabric::identity_init(&path)
                .map_err(|e| anyhow::anyhow!("{e}"))
                .context("id init 失败")?;
            println!("PeerId: {peer_id}");
            // 短 id 透出（PF v1.3：查询面同时透出短 id 与完整 PeerId）
            println!("ShortId: {}", fabric::short_id_of(&peer_id).unwrap_or_default());
            println!("KeyFile: {}", path.display());
        }
        Cmd::Token { op } => token_op(op)?,
        Cmd::Peer { op } => peer_op(op)?,
        Cmd::Discover { config, timeout } => discover(config, timeout).await?,
        Cmd::Allow { op } => allow(op)?,
        Cmd::Tunnel {
            op: TunnelOp::Open { local_port, via, proto, target, timeout, key_file, id, token, config },
        } => {
            tunnel_open(local_port, &via, &proto, &target, timeout, key_file, id, token, &config)
                .await?
        }
        Cmd::Gw { op } => match op {
            GwOp::Http { base, allow, for_peers, config } => gw_http(&base, allow, &for_peers, &config).await?,
            GwOp::Mqtt { broker, sub, for_peers, config } => gw_mqtt(&broker, sub, &for_peers, &config).await?,
        },
        Cmd::Serve { config } => serve(config, false).await?,
        Cmd::Relay { config, op } => {
            // PFR-S3-06① 子命令口径优先：relay run --config x；无子命令时回退顶层
            // --config 直跑（旧口径兼容，两者最终同走 serve(force_relay=true)）
            let config = match op {
                Some(RelayOp::Run { config }) => config,
                None => config,
            };
            serve(config, true).await?
        }
        Cmd::Status { json, config } => status(json, config).await?,
        Cmd::Peers => peers_cmd().await?,
    }
    Ok(())
}

fn load_config(path: &PathBuf) -> Result<FileConfig> {
    FileConfig::load(path).map_err(|e| anyhow::anyhow!("{e}")).with_context(|| format!("读取 {}", path.display()))
}

/// 解析 tokens.toml 路径（PF v1.3 4.6.3）：config [auth].tokens_file > ~/.fabric/tokens.toml
fn tokens_file_of(config: &PathBuf) -> Result<PathBuf> {
    let fc = load_config(config)?;
    Ok(fc
        .auth
        .tokens_file
        .unwrap_or_else(|| NodeConfig::default_fabric_dir().join("tokens.toml")))
}

/// TTL 解析（PF 4.6.3 CLI 口径）：24h / 30m / 30s / 纯数字（秒）；
/// h/m 换算统一 checked 乘法，溢出显式报错（替代普通乘法 debug panic / release 回绕）
pub fn parse_ttl(s: &str) -> Result<u64> {
    let secs = if let Some(h) = s.strip_suffix('h') {
        h.parse::<u64>().map(|n| n.checked_mul(3600))
    } else if let Some(m) = s.strip_suffix('m') {
        m.parse::<u64>().map(|n| n.checked_mul(60))
    } else if let Some(sec) = s.strip_suffix('s') {
        sec.parse::<u64>().map(Some)
    } else {
        s.parse::<u64>().map(Some)
    };
    // 解析失败（非法格式）与换算溢出（checked 乘法返回 None）分别报清晰错误
    match secs.with_context(|| format!("非法 ttl {s}（示例：24h / 30m / 30s / 86400）"))? {
        Some(n) => Ok(n),
        None => bail!("ttl 溢出（{s}）：换算秒数超出 u64 上限"),
    }
}

/// 短 id 轻校验（16 hex；权威校验在 auth 模块短 id 比对）
fn valid_short_id(id: &str) -> bool {
    id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit())
}

/// token 子命令实现（PF v1.3 4.6.3）
fn token_op(op: TokenOp) -> Result<()> {
    match op {
        TokenOp::Create { name, fixed, ttl, config } => {
            let ttl_secs = parse_ttl(&ttl)?;
            let path = tokens_file_of(&config)?;
            let mut store = TokenStore::load(&path).map_err(|e| anyhow::anyhow!("{e}"))?;
            let (rec, plaintext) = store
                .create(&name, fixed, ttl_secs, None)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("口令已签发：id={}", rec.id);
            println!("明文口令（仅此一次，妥善保存）：{plaintext}");
            if fixed {
                println!("类型：固定口令（不过期）");
            } else {
                println!("类型：临时口令，expires_at={}", rec.expires_at);
            }
        }
        TokenOp::List { config } => {
            let path = tokens_file_of(&config)?;
            let store = TokenStore::load(&path).map_err(|e| anyhow::anyhow!("{e}"))?;
            let list = store.list();
            if list.is_empty() {
                println!("无口令记录（{}）", path.display());
            } else {
                for t in list {
                    let exp = if t.fixed || t.expires_at == 0 {
                        "永久".to_string()
                    } else {
                        format!("{}", t.expires_at)
                    };
                    println!("id={} name={} fixed={} expires_at={exp}", t.id, t.name, t.fixed);
                }
            }
        }
        TokenOp::Revoke { id, config } => {
            let path = tokens_file_of(&config)?;
            let mut store = TokenStore::load(&path).map_err(|e| anyhow::anyhow!("{e}"))?;
            let removed = store.revoke(&id).map_err(|e| anyhow::anyhow!("{e}"))?;
            if removed {
                println!("已撤销口令 {id}（服务端已授权对端将过期连带撤销并断连）");
            } else {
                println!("口令 {id} 不存在");
            }
        }
    }
    Ok(())
}

/// peer 子命令实现（PF v1.3 4.6.4：fabric.toml [[peer]] 持久目标表）
fn peer_op(op: PeerOp) -> Result<()> {
    match op {
        PeerOp::Add { addr, id, token, name, config } => {
            if !valid_short_id(&id) {
                bail!("--id 须为 16 位十六进制短 id（服务端 fabric id init 输出 ShortId）");
            }
            let mut fc = load_config(&config)?;
            fc.peer.retain(|p| p.id != id); // 同短 id 覆盖更新（幂等登记）
            fc.peer.push(PeerSection { id: id.clone(), addr: addr.clone(), token, name });
            fc.save(&config).map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("已写入 {}：id={id} addr={addr}", config.display());
        }
        PeerOp::List { config } => {
            let fc = load_config(&config)?;
            if fc.peer.is_empty() {
                println!("目标表为空（fabric peer add 登记）");
            } else {
                for p in &fc.peer {
                    println!("id={} name={} addr={}", p.id, p.name, p.addr);
                }
            }
        }
        PeerOp::Rm { id, config } => {
            let mut fc = load_config(&config)?;
            let before = fc.peer.len();
            fc.peer.retain(|p| p.id != id);
            if fc.peer.len() == before {
                println!("目标 {id} 不存在");
                return Ok(());
            }
            fc.save(&config).map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("已移除目标 {id}");
        }
    }
    Ok(())
}

/// 三级发现快照（PF 4.1）：启动节点 → 等待发现 → 打印 known peers
async fn discover(config: Option<PathBuf>, timeout_secs: u64) -> Result<()> {
    init_tracing();
    let cfg = match &config {
        Some(p) => load_config(p)?.to_node_config(),
        None => NodeConfig::default(),
    };
    let (node, mut events) = FabricNode::new(cfg, None, Registry::new())
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("本端 PeerId: {}", node.peer_id());
    println!("等待发现（{timeout_secs}s）……");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
    while tokio::time::Instant::now() < deadline {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            ev = events.recv() => {
                match ev {
                    Some(NodeEvent::PeerConnected(p)) => println!("  [连接] {p}"),
                    Some(NodeEvent::AddressChanged(addrs)) => {
                        for a in addrs { println!("  [监听] {a}"); }
                    }
                    _ => {}
                }
            }
        }
    }
    let known = node.known_peers();
    if known.is_empty() {
        println!("未发现任何对端（同网段需对端开启 mDNS；跨网段需配置 rendezvous）");
    } else {
        println!("发现 {} 个对端：", known.len());
        for (peer, addrs) in &known {
            println!("  {peer}");
            for a in addrs {
                println!("    - {a}");
            }
        }
    }
    let _ = node.shutdown().await;
    Ok(())
}

/// allow.toml 白名单管理（FR-GATE-06）
fn allow(op: AllowOp) -> Result<()> {
    match op {
        AllowOp::Add { peer, proto, target, file } => {
            let mut gate = AllowFileGate::load(&file).map_err(|e| anyhow::anyhow!("{e}"))?;
            gate.add(AllowEntry::new(peer.clone(), proto.clone()).with_target(target.clone()));
            gate.save(&file).map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("已写入 {}：peer={peer} proto={proto} target={target}", file.display());
        }
        AllowOp::List { file } => {
            let gate = AllowFileGate::load(&file).map_err(|e| anyhow::anyhow!("{e}"))?;
            if gate.entries().is_empty() {
                println!("{}：空（一切共享被拒——FR-GATE-02 默认拒绝）", file.display());
            } else {
                for e in gate.entries() {
                    println!("peer={} proto={} target={}", e.peer, e.proto, e.target);
                }
            }
        }
    }
    Ok(())
}

/// tunnel open（FR-CLI-01）：本地镜像端口 ↔ 加密子流。
/// echo 联调形态（M1）；tcp/uds/serial 字节流镜像 + udp 数据报镜像（M2 传输类转换器）。
// 参数与 tunnel open 命令树参数一一对应（9 个），保持直传形态，显式豁免参数数上限告警
#[allow(clippy::too_many_arguments)]
async fn tunnel_open(
    local_port: u16,
    via: &str,
    proto: &str,
    target: &str,
    timeout_secs: u64,
    key_file: Option<PathBuf>,
    id: Option<String>,
    token: Option<String>,
    config: &PathBuf,
) -> Result<()> {
    init_tracing();
    match proto {
        "echo" => {}
        "socks" => {
            if !target.is_empty() {
                bail!("--proto socks 无需 --target（目标由 SOCKS5 客户端 CONNECT 动态决定，授权走对端 Gate 白名单）");
            }
        }
        "tcp" | "udp" | "uds" | "serial" => {
            if target.is_empty() {
                bail!("--proto {proto} 需要 --target（对端白名单内资源）");
            }
        }
        other => bail!("不支持的协议 {other}（echo/tcp/udp/uds/serial/socks）"),
    }
    // [[peer]] 持久目标表接线（PF v1.3 4.6.4）：fabric.toml 存在则读入（凭据/身份/发现参数
    // 一并生效），缺失时回退纯临时凭据形态；隧道客户端强制关闭监听传输（FR-CONN-08）
    let mut cfg = if config.exists() {
        load_config(config)?.to_node_config()
    } else {
        NodeConfig::default()
    };
    cfg.quic_port = 0;
    cfg.tcp_port = 0;
    if let Some(k) = key_file {
        cfg.key_file = Some(k);
    }
    let (node, _events) = FabricNode::new(cfg, None, Registry::builtin())
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("本端 PeerId: {}", node.peer_id());
    let timeout = Duration::from_secs(timeout_secs);
    let via = via.to_string();

    // 临时凭据直传（PF v1.3 4.6.4：--token/--id 成对提供，仅本进程内存登记，不落盘）
    match (&id, &token) {
        (Some(i), Some(t)) => {
            if !valid_short_id(i) {
                bail!("--id 须为 16 位十六进制短 id（服务端 fabric id init 输出 ShortId）");
            }
            node.add_credential(i, &via, t, "tunnel-open");
            println!("已登记临时凭据：目标短 id {i}");
        }
        (None, None) => {}
        _ => bail!("--token 与 --id 须成对提供"),
    }

    // 镜像循环与 serve 的 [[tunnel]] 拉起共用（mirror_tunnel）：udp 数据报镜像 + 字节流
    // accept 镜像逻辑同构，仅交互形态差异经 MirrorStyle 注入，两处日志/停机语义如实保留
    mirror_tunnel(node, local_port, &via, proto, target, timeout, MirrorStyle::Interactive).await
}

/// 隧道镜像调用形态（差异注入点）：tunnel open 交互形态 vs serve [[tunnel]] 守护形态
#[derive(Clone, Copy, PartialEq)]
enum MirrorStyle {
    /// tunnel open：println 就绪提示、Ctrl-C 优雅停机、管道结束日志带 peer_addr
    Interactive,
    /// serve：tracing 就绪日志、无独立停机（外层统一）、连接进入 debug 日志
    Daemon,
}

/// 隧道镜像共用骨架（FR-CLI-01 tunnel open / serve [[tunnel]]）：udp 走数据报镜像
/// （UdpSession 子流 + 失败 1s 重试，PF 6.3），其余走本地 TCP accept 分派
/// echo_pipe/tunnel_pipe。bind 失败：Interactive 返回 Err（CLI 报错退出），
/// Daemon 记 error 后结束该隧道任务（serve 原语义，恒返回 Ok）
async fn mirror_tunnel(
    node: Arc<FabricNode>,
    local_port: u16,
    addr: &str,
    proto: &str,
    target: &str,
    timeout: Duration,
    style: MirrorStyle,
) -> Result<()> {
    if proto == "udp" {
        // UDP 数据报镜像：本地 UDP 端口 ↔ UdpSession 子流（PF 6.3）
        let sock = match tokio::net::UdpSocket::bind(("127.0.0.1", local_port)).await {
            Ok(s) => Arc::new(s),
            Err(e) => match style {
                MirrorStyle::Interactive => {
                    return Err(anyhow::Error::new(e)
                        .context(format!("镜像监听 127.0.0.1:{local_port}/udp 失败")));
                }
                MirrorStyle::Daemon => {
                    tracing::error!(port = local_port, err = %e, "tunnel UDP 镜像监听失败");
                    return Ok(());
                }
            },
        };
        match style {
            MirrorStyle::Interactive => {
                println!("镜像监听 127.0.0.1:{local_port}/udp ⇄ {addr}（target={target}；Ctrl-C 停止）");
            }
            MirrorStyle::Daemon => {
                tracing::info!(port = local_port, target = %target, "tunnel udp 就绪");
            }
        }
        loop {
            // Interactive 形态独有 Ctrl-C 优雅停机；Daemon 形态由 serve 外层统一停机
            if style == MirrorStyle::Interactive {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        let _ = node.shutdown().await;
                        println!("已优雅停机，exit 0");
                        return Ok(());
                    }
                    r = node.udp_tunnel_pipe(addr, target, sock.clone(), timeout) => {
                        if let Err(e) = r {
                            tracing::warn!(err = %e, "udp tunnel 管道结束，重试中");
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                    }
                }
            } else if let Err(e) = node.udp_tunnel_pipe(addr, target, sock.clone(), timeout).await {
                tracing::warn!(err = %e, "udp tunnel 管道结束，重试中");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }

    // 字节流镜像（echo/tcp/uds/serial）：本地 TCP 端口 ↔ 子流
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", local_port)).await {
        Ok(l) => l,
        Err(e) => match style {
            MirrorStyle::Interactive => {
                return Err(anyhow::Error::new(e)
                    .context(format!("镜像监听 127.0.0.1:{local_port} 失败")));
            }
            MirrorStyle::Daemon => {
                tracing::error!(port = local_port, err = %e, "tunnel 镜像监听失败");
                return Ok(());
            }
        },
    };
    match style {
        MirrorStyle::Interactive => {
            println!("镜像监听 127.0.0.1:{local_port} ⇄ {addr}（proto={proto} target={target}；Ctrl-C 停止）");
        }
        MirrorStyle::Daemon => {
            tracing::info!(proto = %proto, port = local_port, target = %target, "tunnel 就绪");
        }
    }
    loop {
        let accepted = if style == MirrorStyle::Interactive {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    let _ = node.shutdown().await;
                    println!("已优雅停机，exit 0");
                    return Ok(());
                }
                a = listener.accept() => a,
            }
        } else {
            listener.accept().await
        };
        match accepted {
            Ok((sock, peer_addr)) => {
                let node = node.clone();
                let addr = addr.to_string();
                let proto = proto.to_string();
                let target = target.to_string();
                tokio::spawn(async move {
                    // Daemon 形态独有连接进入 debug 日志（serve 原语义）
                    if style == MirrorStyle::Daemon {
                        tracing::debug!(%peer_addr, "tunnel 连接进入");
                    }
                    let r = if proto == "echo" {
                        node.echo_pipe(&addr, sock, timeout).await
                    } else if proto == "socks" {
                        // SOCKS 代理：先本地握手拿动态目标，再 open 子流（PF v1.3 §6.13）
                        socks5::pipe(&node, &addr, sock, timeout).await
                    } else {
                        node.tunnel_pipe(&addr, &proto, &target, sock, timeout).await
                    };
                    if let Err(e) = r {
                        // Interactive 形态管道结束日志带 peer_addr（tunnel open 原语义）
                        match style {
                            MirrorStyle::Interactive => {
                                tracing::warn!(%peer_addr, err = %e, "tunnel 管道结束");
                            }
                            MirrorStyle::Daemon => {
                                tracing::warn!(err = %e, "tunnel 管道结束");
                            }
                        }
                    }
                });
            }
            Err(e) => tracing::warn!(err = %e, "tunnel accept 失败"),
        }
    }
}

/// gw 白名单构造（PF 9 章 gw 命令口径）：--for 显式 peer 列表（target 通配）优先；
/// 其次 config 内 gate.allow_file（FR-GATE-06）；都无则默认拒绝（FR-GATE-02）
pub fn gw_gate(for_peers: &[String], proto: &str, config: &PathBuf) -> Result<Arc<dyn Gate>> {
    if !for_peers.is_empty() {
        let entries = for_peers
            .iter()
            .map(|p| AllowEntry::new(p.clone(), proto.to_string()).with_target("*".to_string()))
            .collect();
        return Ok(Arc::new(AllowFileGate::from_entries(entries)));
    }
    // config 读取/解析失败不静默吞错：显式警告后回退默认拒绝 Gate（FR-GATE-02），
    // 保证 gw 启动行为确定；此处 tracing 尚未初始化（run_gw 内才 init），警告走 stdout
    match FileConfig::load(config) {
        Ok(fc) => {
            if let Some(f) = fc.gate.allow_file {
                let gate = AllowFileGate::load(&f).map_err(|e| anyhow::anyhow!("{e}"))?;
                return Ok(Arc::new(gate));
            }
        }
        Err(e) => {
            println!("警告：读取 {} 失败（{e}），回退默认拒绝 Gate（一切共享被拒——FR-GATE-02）", config.display());
            return Ok(Arc::new(DefaultDenyGate));
        }
    }
    println!("警告：未提供 --for 且 config 无 gate.allow_file，使用默认拒绝 Gate（一切共享被拒——FR-GATE-02）");
    Ok(Arc::new(DefaultDenyGate))
}

/// gw 命令公共骨架：装配节点（显式 Gate + Registry）→ 打印 → 事件消费 → 信号优雅停机
async fn run_gw(
    config: &PathBuf,
    gate: Arc<dyn Gate>,
    registry: Registry,
    banner: &str,
) -> Result<()> {
    init_tracing();
    let cfg = load_config(config)?.to_node_config();
    let (node, mut events) = FabricNode::new(cfg, Some(gate), registry)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("fabric gw 启动：PeerId = {}", node.peer_id());
    println!("{banner}");
    println!("SIGTERM/SIGINT 优雅停机（FR-SRV-03）");
    tokio::spawn(async move {
        while let Some(ev) = events.recv().await {
            tracing::info!(?ev, "事件");
        }
    });
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = wait_sigterm() => {}
    }
    node.shutdown().await.map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("已优雅停机，exit 0");
    Ok(())
}

/// gw http（PF 9 章命令树 M3 行）：提供端注册 HttpGw 后常驻
async fn gw_http(
    base: &str,
    allow: Vec<String>,
    for_peers: &[String],
    config: &PathBuf,
) -> Result<()> {
    // PF 9 章命令树形态 "GET /api/*"：剥离 METHOD 前缀（HttpGw ACL 为路径维度，METHOD
    // 仅作可读性标注不参与校验）；纯路径形态原样保留
    let templates = allow
        .into_iter()
        .map(|t| match t.split_once(' ') {
            Some((m, rest)) if m.chars().all(|c| c.is_ascii_uppercase()) && !rest.is_empty() => rest.to_string(),
            _ => t,
        })
        .collect();
    let gw = HttpGw::new(HttpGwConfig {
        base: base.to_string(),
        path_templates: templates,
        ..Default::default()
    })
    .context("gw http 构造失败（base/allow 签发期校验未过，PF 6.8）")
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut registry = Registry::new();
    registry.register(Arc::new(gw)).map_err(|e| anyhow::anyhow!("{e}"))?;
    let gate = gw_gate(for_peers, "/peercap/httpapi/1.0.0", config)?;
    let banner = format!(
        "HTTP 网关就绪：base={base}，路径白名单见 --allow（对端经 /peercap/httpapi/1.0.0 访问）"
    );
    run_gw(config, gate, registry, &banner).await
}

/// gw mqtt（PF 9 章命令树 M3 行）：提供端注册 MqttGw 后常驻
async fn gw_mqtt(
    broker: &str,
    sub: Vec<String>,
    for_peers: &[String],
    config: &PathBuf,
) -> Result<()> {
    let mut registry = Registry::new();
    registry
        .register(Arc::new(MqttGw::new(MqttGwConfig {
            broker: broker.to_string(),
            sub_topics: sub,
            ..Default::default()
        })))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let gate = gw_gate(for_peers, "/peercap/mqtt/1.0.0", config)?;
    let banner = format!(
        "MQTT 网关就绪：broker={broker}，订阅白名单见 --sub（对端经 /peercap/mqtt/1.0.0 接入）"
    );
    run_gw(config, gate, registry, &banner).await
}

/// 常驻形态（FR-SRV-01 / AC-M1-04）：连接域 + Gate + 服务角色按 fabric.toml 拉起
async fn serve(config: PathBuf, force_relay: bool) -> Result<()> {
    init_tracing();
    let mut fc = load_config(&config)?;
    if force_relay {
        fc.relay.role = true; // relay run：角色强制开启（PF 4.4 命令口径）
        println!("服务角色：relay + rendezvous（allowed_peers 名单准入 AC-M2-03；预留限额 2h / 4Mbps / 64 会话，PF 4.4）");
    }
    let cfg = fc.to_node_config();
    let relay_role = cfg.relay_role;
    if !cfg.allowed_peers.is_empty() {
        println!("allowed_peers 名单：{} 个 PeerId", cfg.allowed_peers.len());
    }

    // M2：注册内建传输类转换器（PF 6.1：编译期注册内建转换器）
    let (node, mut events) = FabricNode::new(cfg, None, Registry::builtin())
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("fabric serve 启动：PeerId = {}", node.peer_id());
    if relay_role {
        println!("服务角色已启用");
    }

    // 共享面：[[tunnel]] 拉起（M2 支持 echo/tcp/udp/uds/serial；v1.3 增 socks 动态代理）
    for t in &fc.tunnel {
        match t.proto.as_str() {
            "echo" | "tcp" | "udp" | "uds" | "serial" | "socks" => {}
            other => {
                tracing::warn!(proto = %other, "不支持的隧道协议，该隧道跳过");
                continue;
            }
        }
        if t.addr.is_empty() {
            tracing::warn!(via = %t.via, "tunnel 缺少 addr 提示且无自动发现匹配，跳过");
            continue;
        }
        let node2 = node.clone();
        let local_port = t.local_port;
        let t_addr = t.addr.clone();
        let t_proto = t.proto.clone();
        let t_target = t.target.clone();
        tokio::spawn(async move {
            // 守护形态复用 tunnel open 的镜像骨架：bind 失败内部记 error 后结束本任务，
            // 恒返回 Ok（与原 spawn 内 return 语义一致）
            let _ = mirror_tunnel(
                node2,
                local_port,
                &t_addr,
                &t_proto,
                &t_target,
                Duration::from_secs(20),
                MirrorStyle::Daemon,
            )
            .await;
        });
        println!(
            "tunnel {}：127.0.0.1:{} ⇄ {}（target={}）",
            t.proto, t.local_port, t.addr, t.target
        );
    }

    println!("SIGTERM/SIGINT 优雅停机（FR-SRV-03）");
    // 事件消费（NFR-OBS-01：结构化日志由 tracing 承载）
    tokio::spawn(async move {
        while let Some(ev) = events.recv().await {
            tracing::info!(?ev, "事件");
        }
    });
    // 信号处理
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = wait_sigterm() => {}
    }
    node.shutdown().await.map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("已优雅停机，exit 0");
    Ok(())
}

/// SIGTERM 等待（unix）；非 unix 平台永不触发
async fn wait_sigterm() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    }
    #[cfg(not(unix))]
    std::future::pending::<()>().await;
}

/// 读取 serve 写出的运行态快照（不存在/损坏返回 None）：返回（updated_at, pid, peers）。
/// peers 查询面视图直接复用 fabric-node 的 PeerView/SessionView（PF v1.3 4.6.6），
/// 不再维护 cli 侧镜像结构体
fn runtime_snapshot() -> Option<(u64, u32, Vec<PeerView>)> {
    // 快照顶层壳：仅承载元信息反序列化；peers 数组即 fabric-node PeerView 的序列化形状
    #[derive(serde::Deserialize)]
    struct Snap {
        updated_at: u64,
        pid: u32,
        #[serde(default)]
        peers: Vec<PeerView>,
    }
    let path = NodeConfig::default_fabric_dir().join("runtime.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let snap: Snap = serde_json::from_str(&raw).ok()?;
    Some((snap.updated_at, snap.pid, snap.peers))
}

/// 探活 JSON 的 peers 形状（TC-F-AUTH-09 口径）：fabric-node PeerView 的会话对象
/// 含会话级 via_relay 键，探活 JSON 形状保持既有口径（不含该键），故逐键重建剥离
fn probe_peers(ps: &[PeerView]) -> Vec<serde_json::Value> {
    ps.iter()
        .map(|p| {
            serde_json::json!({
                "short_id": p.short_id,
                "peer_id": p.peer_id,
                "direction": p.direction,
                "via_relay": p.via_relay,
                "sessions": p
                    .sessions
                    .iter()
                    .map(|s| {
                        serde_json::json!({
                            "proto": s.proto,
                            "direction": s.direction,
                            "bytes_tx": s.bytes_tx,
                            "bytes_rx": s.bytes_rx,
                        })
                    })
                    .collect::<Vec<_>>(),
                "grant": p.grant,
            })
        })
        .collect()
}

/// 本地 IPC 实时查询（PF v1.3 4.6.6 M2 IPC）：UDS + JSON 行协议——请求一行
/// `{"op":"query"}`，应答一行 JSON（pid / 身份 / 端口 / 连接与会话水位 / peers 视图，
/// 与 runtime.json 快照同口径）。连接失败返回 None（服务未运行；非 unix 平台无此通道）
#[cfg(unix)]
async fn ipc_query(sock: &std::path::Path) -> Option<serde_json::Value> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut stream = tokio::net::UnixStream::connect(sock).await.ok()?;
    stream.write_all(b"{\"op\":\"query\"}\n").await.ok()?;
    let mut reader = tokio::io::BufReader::new(stream);
    let mut line = String::new();
    tokio::time::timeout(std::time::Duration::from_secs(3), reader.read_line(&mut line))
        .await
        .ok()?
        .ok()?;
    serde_json::from_str(&line).ok()
}

/// 非 unix 平台无 IPC 通道（Windows 后续以 Named Pipe 对齐；查询一律失败）
#[cfg(not(unix))]
async fn ipc_query(_sock: &std::path::Path) -> Option<serde_json::Value> {
    None
}

/// fabric peers（PF v1.3 4.6.6）：短 id/方向/relay/会话/授权来源。M2 IPC 实时查询
/// 取自 serve 进程内存态，无文件快照的 stale 问题（文件通道退役为诊断口径）
async fn peers_cmd() -> Result<()> {
    let sock = NodeConfig::default_fabric_dir().join(fabric::IPC_SOCK_NAME);
    let v = ipc_query(&sock)
        .await
        .with_context(|| format!("服务未运行或无响应（IPC {}）；先启动 fabric serve", sock.display()))?;
    if let Some(e) = v.get("error").and_then(|x| x.as_str()) {
        anyhow::bail!("IPC 查询被拒绝：{e}");
    }
    let pid = v.get("pid").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let peers: Vec<PeerView> = v
        .get("peers")
        .and_then(|p| serde_json::from_value(p.clone()).ok())
        .unwrap_or_default();
    println!("serve pid={} peers={} (IPC 实时)", pid, peers.len());
    for p in &peers {
        println!(
            "  {}  {}  dir={} relay={} grant={}",
            p.short_id,
            p.peer_id,
            p.direction,
            if p.via_relay { "yes" } else { "no" },
            p.grant.as_deref().unwrap_or("未登记授权")
        );
        for s in &p.sessions {
            println!("      {} dir={} tx={}B rx={}B", s.proto, s.direction, s.bytes_tx, s.bytes_rx);
        }
    }
    Ok(())
}

/// status（FR-SRV-05 最小口径）：本地身份与配置快照；--json 供探活。
/// serve 运行态 M2 IPC 实时查询优先（PF v1.3 4.6.6）；IPC 无响应/错误应答时回落
/// runtime.json 快照（文件通道退役为诊断口径），输出明确标注避免探活误判
async fn status(json: bool, config: Option<PathBuf>) -> Result<()> {
    let key_file = NodeConfig::default_key_file();
    let peer_id = if key_file.exists() {
        fabric::identity_init(&key_file).ok()
    } else {
        None
    };
    let fc = config.and_then(|p| FileConfig::load(&p).ok());
    let (quic_port, tcp_port, mdns, relay_role) = match &fc {
        Some(f) => {
            let n = f.to_node_config();
            (n.quic_port, n.tcp_port, n.mdns, n.relay_role)
        }
        None => {
            // 无 fabric.toml 时与缺省口径同源（NodeConfig::default：4001/4001/mDNS 开/relay 关），
            // 避免硬编码与 fabric-node 默认值漂移
            let d = NodeConfig::default();
            (d.quic_port, d.tcp_port, d.mdns, d.relay_role)
        }
    };
    // serve 运行态：IPC 实时查询；错误应答（{"error":...}）与连接失败同视为 serve 不在
    let sock = NodeConfig::default_fabric_dir().join(fabric::IPC_SOCK_NAME);
    let ipc = ipc_query(&sock).await.filter(|v| v.get("error").is_none());
    if json {
        // status --json（FR-SRV-05 探活 + PF v1.3 4.6.6 peers 数组）：IPC 命中时
        // serve_alive=true 附实时水位；未命中回落快照，serve_alive=false 水位为 null。
        // peers 经 probe_peers 剥离会话级 via_relay（TC-F-AUTH-09 探活形状口径）
        let (serve_alive, conn, sess, peers) = match ipc {
            Some(v) => {
                let ps: Vec<PeerView> = v
                    .get("peers")
                    .and_then(|p| serde_json::from_value(p.clone()).ok())
                    .unwrap_or_default();
                (
                    true,
                    v.get("connections_active").and_then(|x| x.as_u64()),
                    v.get("sessions_active").and_then(|x| x.as_u64()),
                    probe_peers(&ps),
                )
            }
            None => (
                false,
                None,
                None,
                runtime_snapshot().map(|(_, _, ps)| probe_peers(&ps)).unwrap_or_default(),
            ),
        };
        let obj = serde_json::json!({
            "peer_id": peer_id.as_deref().unwrap_or_default(),
            "quic_port": quic_port,
            "tcp_port": tcp_port,
            "mdns": mdns,
            "relay_role": relay_role,
            "version": fabric::VERSION,
            "serve_alive": serve_alive,
            "connections_active": conn,
            "sessions_active": sess,
            "peers": peers,
        });
        println!("{obj}");
    } else {
        println!("version     : {}", fabric::VERSION);
        println!("peer_id     : {}", peer_id.as_deref().unwrap_or("（未初始化，运行 fabric id init）"));
        println!("listen      : quic={quic_port} tcp={tcp_port} mdns={mdns} relay={relay_role}");
        println!("key_file    : {}", key_file.display());
        match ipc {
            // M2 IPC 实时行：取自 serve 进程内存态，无快照 stale 问题（PF 4.6.6）
            Some(v) => {
                let pid = v.get("pid").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                let peers = v.get("peers").and_then(|p| p.as_array()).map_or(0, |a| a.len());
                let conn = v.get("connections_active").and_then(|x| x.as_u64()).unwrap_or(0);
                let sess = v.get("sessions_active").and_then(|x| x.as_u64()).unwrap_or(0);
                println!("serve       : pid={pid} peers={peers} conn={conn} sess={sess}（IPC 实时）");
            }
            // 快照诊断行：serve 不在时以最近 runtime.json 提示，标注诊断口径
            // （TC-F-AUTH-09：stale 运行态有提示，不作存活依据）
            None => {
                if let Some((updated_at, pid, ps)) = runtime_snapshot() {
                    println!(
                        "serve       : pid={pid} peers={} updated_at={updated_at}（快照诊断：serve 未运行）",
                        ps.len()
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ttl_normal_values() {
        assert_eq!(parse_ttl("30s").unwrap(), 30);
        assert_eq!(parse_ttl("5m").unwrap(), 300);
        assert_eq!(parse_ttl("24h").unwrap(), 86400);
        assert_eq!(parse_ttl("86400").unwrap(), 86400);
    }

    #[test]
    fn parse_ttl_overflow_returns_err_not_panic() {
        // 未知后缀 'd' + 超出 u64 位数的数值 → Err 而非 panic
        assert!(parse_ttl("999999999999999999999d").is_err());
        // h/m 换算乘法溢出（普通乘法在 debug 构建会 panic，release 会回绕）
        assert!(parse_ttl("9999999999999999999h").is_err());
        assert!(parse_ttl("999999999999999999m").is_err());
    }

    #[test]
    fn relay_run_subcommand_parses_config() {
        let cli = Cli::try_parse_from(["fabric", "relay", "run", "--config", "relay.toml"]).unwrap();
        match cli.cmd {
            Cmd::Relay { config, op } => {
                // 顶层 --config 保持默认值兜底
                assert_eq!(config, PathBuf::from("relay.toml"));
                match op {
                    Some(RelayOp::Run { config }) => assert_eq!(config, PathBuf::from("relay.toml")),
                    None => panic!("op 应为 Some(RelayOp::Run)"),
                }
            }
            _ => panic!("应为 Relay 命令"),
        }
    }

    #[test]
    fn relay_without_subcommand_op_is_none() {
        // 旧口径 fallback：无子命令时 op=None，走顶层 --config 直跑
        let cli = Cli::try_parse_from(["fabric", "relay", "--config", "relay.toml"]).unwrap();
        match cli.cmd {
            Cmd::Relay { config, op } => {
                assert!(op.is_none());
                assert_eq!(config, PathBuf::from("relay.toml"));
            }
            _ => panic!("应为 Relay 命令"),
        }
    }

    #[test]
    fn tunnel_open_accepts_via_and_legacy_addr_alias() {
        // 新口径 --via 与旧用法别名 --addr 均可解析（兼容承诺）
        let cases = [
            ["fabric", "tunnel", "open", "8080", "--via", "/ip4/10.0.0.1/tcp/4001/p2p/12D3KooWTEST"],
            ["fabric", "tunnel", "open", "8080", "--addr", "/ip4/10.0.0.1/tcp/4001/p2p/12D3KooWTEST"],
        ];
        for args in cases {
            let cli = Cli::try_parse_from(args).unwrap();
            match cli.cmd {
                Cmd::Tunnel { op: TunnelOp::Open { via, .. } } => assert!(via.contains("/p2p/")),
                _ => panic!("应为 Tunnel open 命令"),
            }
        }
    }

    /// IPC 负路径（PF 4.6.6）：sock 不存在（serve 未运行）→ 查询返回 None，
    /// 上层据此走快照回落 / 报“服务未运行”，不得 panic
    #[tokio::test]
    async fn ipc_query_missing_sock_returns_none() {
        let dir = std::env::temp_dir().join(format!("fabric-cli-ipc-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sock = dir.join("absent-ipc.sock");
        assert!(ipc_query(&sock).await.is_none(), "不存在的 sock 须返回 None");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
