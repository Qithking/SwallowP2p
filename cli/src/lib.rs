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
    group_leave, group_register, group_revoke, group_snapshot, AllowEntry, AllowFileGate,
    DefaultDenyGate, FabricNode, FileConfig, Gate, GroupEntry, GroupMember, GroupRole, HttpGw,
    HttpGwConfig, MqttGw, MqttGwConfig, NodeConfig, NodeEvent, PeerSection, PrintSection, PeerView,
    Registry, short_id_of, TokenStore,
};

pub mod socks5;
pub mod print_client;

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
    /// 虚拟房间分组域（PF v1.4 第 9 章：create/join/grant/revoke/pool/members/remove/leave/rotate）
    Group {
        #[command(subcommand)]
        op: GroupOp,
    },
    /// 列出可达对端（三级发现结果快照）
    Discover {
        /// fabric.toml 路径（缺省使用默认参数；mDNS 默认关，显式开启生效）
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
    /// 打印网关客户端（PF v1.5 6.15/§9）：print list / submit / status
    Print {
        #[command(subcommand)]
        op: PrintOp,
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
    /// L3 mesh 数据面（PF §9 tun 行实验特性，6.10 TunIp；feature = tun 门控）
    #[cfg(feature = "tun")]
    Tun {
        #[command(subcommand)]
        op: TunOp,
    },
}

#[derive(Subcommand)]
pub enum IdOp {
    /// 生成身份（密钥已存在则展示现有 PeerId）
    Init {
        #[arg(long)]
        key_file: Option<PathBuf>,
    },
}

/// group 子命令（PF v1.4 第 9 章：虚拟房间分组域 CLI 口径；create 即 serve [group] 常驻形态）
#[derive(Subcommand)]
pub enum GroupOp {
    /// 创建分组：本端以分组角色常驻（serve [group]，4.7）；输出组 id（本端短 id）+ 组口令（一次性）
    Create {
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 凭组口令入组（成员，AUTH 复用 4.6）；成功后 G 登记 fabric.toml [[peer]]（后续组命令凭此定位）
    Join {
        /// G 节点 multiaddr（须含 /p2p/ 段；group create 启动时输出 PeerId）
        g_addr: String,
        /// 组口令（group create 输出）
        #[arg(long)]
        token: String,
        /// 备注（[[peer]].name；缺省 group，成员命令按此定位 G 条目）
        #[arg(long, default_value = "group")]
        name: String,
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 登记权限入组池（= allow add + 池登记同步，双 TTL 可选）
    Grant {
        #[arg(long)]
        proto: String,
        #[arg(long)]
        target: String,
        /// 使用有效期（1h/30m/30s/秒数；缺省不过期）
        #[arg(long)]
        usage_ttl: Option<String>,
        /// 共享有效期（自登记起算；缺省不过期）
        #[arg(long)]
        share_ttl: Option<String>,
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 撤销登记（池内下线；allow.toml 本地开放保留）
    Revoke {
        #[arg(long)]
        proto: String,
        #[arg(long)]
        target: String,
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 组权限池视图（owner × proto × target × 双有效期 × revision）
    Pool {
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 组视图使用统计（4.7.5 usage 动作汇聚：成员贡献/消耗四元组；仅分组角色端 serve 可查）
    Usage {
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 成员表（短 id / 角色位 / 加入时间）
    Members {
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 管理员移除成员（条目整批回收 + 在建会话断开）；仅分组角色端（serve 运行中）
    Remove {
        member_short_id: String,
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 自愿退出（自己的条目整批回收）；管理员不可退出
    Leave {
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 管理员轮换组口令（断开全部成员，凭新口令重入）；仅分组角色端（serve 运行中）
    Rotate {
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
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
        /// 使用有效期（按墙钟自该端首次使用起硬限制，7.4.1；1h/30m/30s/秒数；缺省不过期）
        #[arg(long)]
        usage_ttl: Option<String>,
        /// 共享有效期（自登记起算，到期自动回收条目，7.4.1；缺省不过期）
        #[arg(long)]
        share_ttl: Option<String>,
        #[arg(long, default_value = "allow.toml")]
        file: PathBuf,
    },
    /// 使用有效期续期（7.4.1）：重置该端匹配条目的墙钟起点（serve 运行中经 IPC 生效）
    Renew {
        peer: String,
        #[arg(long, default_value = "*")]
        proto: String,
        #[arg(long, default_value = "*")]
        target: String,
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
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
        /// 隧道协议：echo（联调）/ tcp / udp / uds / serial（M2 传输类转换器）/ socks（PF 6.13 动态代理）/ ssh（PF v1.5 6.14 授权语义 tcp 特例）
        #[arg(long, default_value = "echo")]
        proto: String,
        /// 资源目标（tcp: host:port / uds: path / serial: path[@baud] / udp: host:port；
        /// 须在对端白名单内，echo 联调忽略；socks / ssh 免 --target）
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

/// tun 子命令（PF §9 命令树 tun 行实验特性；feature = tun 门控，6.10 TunIp 数据面）
#[cfg(feature = "tun")]
#[derive(Subcommand)]
pub enum TunOp {
    /// 建立 L3 mesh 数据面（实验）：TUN 设备 + WG 封载常驻，信号触发同步卸载
    Up {
        /// mesh 标识（本端虚拟 IP 由 stable_ip(mesh, peer_id) 稳定派生）
        mesh: String,
        /// mesh 规划网段（仅支持 10.66.0.0/24，TUN-003）
        #[arg(long, default_value = "10.66.0.0/24")]
        cidr: String,
        /// 成员表 "peer_id=X25519公钥hex[,...]"（本端条目可省，TunMesh 自跳过）
        #[arg(long)]
        peers: String,
        /// 本端 X25519 私钥（64 hex；roster 由调用方派生，密钥生命周期不归 CLI 管理）
        #[arg(long)]
        tun_key: String,
        /// 本端身份密钥（幂等推导 PeerId；缺省 ~/.fabric/ed25519.key）
        #[arg(long)]
        key_file: Option<PathBuf>,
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

/// print 客户端子命令（PF v1.5 §6.15/§9）：open 信封 target = 打印机名单模式，
/// 与对端 allow 条目 target 一致（缺省 "*" 全量授权形态；名单授权须显式传）
#[derive(Subcommand)]
pub enum PrintOp {
    /// 枚举对端可见打印机（Gate 可见集：名单外打印机不进清单，防枚举探测）
    List {
        /// 提供端 multiaddr（须含 /p2p/ 段）
        #[arg(long)]
        via: String,
        /// 打印机名单模式（如 "HP-*"；与对端 allow 条目 target 一致，缺省 "*"）
        #[arg(long)]
        target: Option<String>,
        /// open 超时（秒）
        #[arg(long, default_value_t = 15)]
        timeout: u64,
        /// 临时凭据（短 id；与 --token 成对）
        #[arg(long)]
        id: Option<String>,
        /// 临时凭据（服务口令；与 --id 成对）
        #[arg(long)]
        token: Option<String>,
        /// fabric.toml 路径（身份/[[peer]] 凭据来源）
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 提交打印任务（数据经子流传输，网关侧单任务上限 16 MiB）
    Submit {
        /// 提供端 multiaddr（须含 /p2p/ 段）
        #[arg(long)]
        via: String,
        /// 打印机名单模式（与对端 allow 条目 target 一致，缺省 "*"）
        #[arg(long)]
        target: Option<String>,
        /// 目标打印机名（须匹配名单模式，否则 PRINT-001）
        #[arg(long)]
        printer: String,
        /// 打印文件路径
        #[arg(long)]
        file: PathBuf,
        /// 任务标题（缺省 fabric-print）
        #[arg(long)]
        title: Option<String>,
        /// open 超时（秒）
        #[arg(long, default_value_t = 15)]
        timeout: u64,
        /// 临时凭据（短 id；与 --token 成对）
        #[arg(long)]
        id: Option<String>,
        /// 临时凭据（服务口令；与 --id 成对）
        #[arg(long)]
        token: Option<String>,
        /// fabric.toml 路径（身份/[[peer]] 凭据来源）
        #[arg(long, default_value = "fabric.toml")]
        config: PathBuf,
    },
    /// 查询打印任务状态（仅本会话提交的任务可见）
    Status {
        /// 提供端 multiaddr（须含 /p2p/ 段）
        #[arg(long)]
        via: String,
        /// 打印机名单模式（与对端 allow 条目 target 一致，缺省 "*"）
        #[arg(long)]
        target: Option<String>,
        /// 任务 id（print submit 输出）
        #[arg(long)]
        job: String,
        /// open 超时（秒）
        #[arg(long, default_value_t = 15)]
        timeout: u64,
        /// 临时凭据（短 id；与 --token 成对）
        #[arg(long)]
        id: Option<String>,
        /// 临时凭据（服务口令；与 --id 成对）
        #[arg(long)]
        token: Option<String>,
        /// fabric.toml 路径（身份/[[peer]] 凭据来源）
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
        Cmd::Allow { op } => allow(op).await?,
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
        // print 客户端命令族（PF v1.5 §9：list / submit / status；open 信封 target = 打印机名单模式）
        Cmd::Print { op } => match op {
            PrintOp::List { via, target, timeout, id, token, config } => {
                print_list(&via, target, timeout, id, token, &config).await?
            }
            PrintOp::Submit { via, target, printer, file, title, timeout, id, token, config } => {
                print_submit(&via, target, &printer, &file, title, timeout, id, token, &config).await?
            }
            PrintOp::Status { via, target, job, timeout, id, token, config } => {
                print_status(&via, target, &job, timeout, id, token, &config).await?
            }
        },
        Cmd::Group { op } => group_op(op).await?,
        Cmd::Serve { config } => serve(config, false, false).await?,
        Cmd::Relay { config, op } => {
            // PFR-S3-06① 子命令口径优先：relay run --config x；无子命令时回退顶层
            // --config 直跑（旧口径兼容，两者最终同走 serve(force_relay=true)）
            let config = match op {
                Some(RelayOp::Run { config }) => config,
                None => config,
            };
            serve(config, true, false).await?
        }
        Cmd::Status { json, config } => status(json, config).await?,
        Cmd::Peers => peers_cmd().await?,
        // L3 数据面（PF §9 tun 行实验特性）：feature = tun 门控（6.10 TunIp）
        #[cfg(feature = "tun")]
        Cmd::Tun {
            op: TunOp::Up { mesh, cidr, peers, tun_key, key_file },
        } => tun_up(&mesh, &cidr, &peers, &tun_key, key_file).await?,
    }
    Ok(())
}

fn load_config(path: &PathBuf) -> Result<FileConfig> {
    FileConfig::load(path).map_err(|e| anyhow::anyhow!("{e}")).with_context(|| format!("读取 {}", path.display()))
}

// ---------- tun up（PF §9 命令树 tun 行实验特性；6.10 TunIp L3 数据面，feature = tun） ----------

/// 解析 64 hex 字符为 32 字节密钥（X25519 私钥/公钥共用）
#[cfg(feature = "tun")]
fn parse_hex32(s: &str, what: &str) -> Result<[u8; 32]> {
    let hex = s.trim();
    if hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("{what} 须为 64 位十六进制（32 字节 X25519 密钥）");
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)?;
    }
    Ok(out)
}

/// tun up（PF §9 tun 行）：创建 TUN 设备 + WG 封载常驻，信号触发同步卸载（§8.4）。
/// 本端身份复用 key_file（幂等 load_or_create，已存在不覆盖）；X25519 密钥与成员公钥
/// 由调用方显式给出（密钥生命周期不归 CLI 管理）；本端虚拟 IP 由 stable_ip 派生；
/// cidr 仅支持 10.66.0.0/24（TUN-003 校验在 TunMesh::new）。
#[cfg(feature = "tun")]
async fn tun_up(mesh: &str, cidr: &str, peers: &str, tun_key: &str, key_file: Option<PathBuf>) -> Result<()> {
    use fabric_tun::device::{wait_termination, TunMesh};
    let local_key = parse_hex32(tun_key, "--tun-key")?;
    let path = key_file.unwrap_or_else(NodeConfig::default_key_file);
    let local_peer_id = fabric::identity_init(&path).map_err(|e| anyhow::anyhow!("{e}"))?;
    // 成员表解析："peer_id=X25519公钥hex[,...]"（空 --peers = 单端实验，无隧道对端）
    let mut members = Vec::new();
    for item in peers.split(',').filter(|s| !s.trim().is_empty()) {
        let Some((pid, key)) = item.split_once('=') else {
            bail!("--peers 条目 '{item}' 须为 peer_id=X25519公钥hex 形态");
        };
        members.push((pid.trim().to_string(), parse_hex32(key, "--peers 公钥")?));
    }
    let m = TunMesh::new(&local_key, &local_peer_id, mesh, cidr, &members)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("TUN 已建立：iface={} 本端 IP={}", m.iface(), m.local_ip());
    println!("常驻中：Ctrl-C / SIGTERM 同步卸载退出");
    wait_termination().await; // §8.4：ctrl_c / SIGTERM 任一返回
    m.teardown(); // 同步幂等卸载（abort pump → 删路由 → 删状态文件），完成才退出
    Ok(())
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

/// allow.toml 白名单管理（FR-GATE-06 + 双有效期 7.4.1）
async fn allow(op: AllowOp) -> Result<()> {
    match op {
        AllowOp::Add { peer, proto, target, usage_ttl, share_ttl, file } => {
            let usage = match usage_ttl.as_deref() {
                Some(s) => parse_ttl(s)?,
                None => 0,
            };
            let share = match share_ttl.as_deref() {
                Some(s) => parse_ttl(s)?,
                None => 0,
            };
            let mut gate = AllowFileGate::load(&file).map_err(|e| anyhow::anyhow!("{e}"))?;
            // share 到期时刻随 with_share_ttl 登记时固化落盘（重启保真"自开放起算"）
            gate.add(
                AllowEntry::new(peer.clone(), proto.clone())
                    .with_target(target.clone())
                    .with_usage_ttl(usage)
                    .with_share_ttl(share),
            );
            gate.save(&file).map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("已写入 {}：peer={peer} proto={proto} target={target}", file.display());
            if usage > 0 {
                println!("usage_ttl={usage}s（自该端首次使用起硬限制，allow renew 续期）");
            }
            if share > 0 {
                println!("share_ttl={share}s（自登记起算，到期自动回收条目）");
            }
            // serve 运行中由 sweep_expired 周期重读 allow.toml 感知（≤60s）
        }
        AllowOp::Renew { peer, proto, target, config } => {
            let _ = load_config(&config)?; // 配置存在性校验（ipc.sock 路径由 HOME 布局决定）
            let sock = NodeConfig::default_fabric_dir().join(fabric::IPC_SOCK_NAME);
            let v = ipc_request(
                &sock,
                &serde_json::json!({ "op": "allow_renew", "peer": peer, "proto": proto, "target": target }),
            )
            .await
            .with_context(|| format!("serve 进程未响应（IPC {}）；使用有效期续期需 serve 运行中", sock.display()))?;
            if let Some(e) = v.get("error").and_then(|x| x.as_str()) {
                bail!("IPC 请求被拒绝：{e}");
            }
            let renewed = v.get("renewed").and_then(|x| x.as_u64()).unwrap_or(0);
            if renewed > 0 {
                println!("已续期 {renewed} 条：peer={peer} proto={proto} target={target}（墙钟起点已重置）");
            } else {
                bail!("无匹配的使用有效期条目（确认 peer/proto/target 与 allow.toml 登记一致）");
            }
        }
        AllowOp::List { file } => {
            let gate = AllowFileGate::load(&file).map_err(|e| anyhow::anyhow!("{e}"))?;
            if gate.entries().is_empty() {
                println!("{}：空（一切共享被拒——FR-GATE-02 默认拒绝）", file.display());
            } else {
                for e in gate.entries() {
                    println!("peer={} proto={} target={}", e.peer, e.proto, e.target);
                    if let Some(u) = e.usage_ttl {
                        println!("  usage_ttl={u}s（自该端首次使用起）");
                    }
                    if let Some(s) = e.share_ttl {
                        match e.share_expires_at {
                            Some(t) => println!("  share_ttl={s}s（自登记起算，到期 unix 秒={t}）"),
                            None => println!("  share_ttl={s}s（到期时刻未登记，视为不过期）"),
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// 客户端形态节点装配（tunnel open / print / 组动作四命令共用）：禁监听传输（FR-CONN-08：
/// quic/tcp 端口归零）+ builtin Registry + 无 Gate。`config` 文件存在时读入（[[peer]] 持久
/// 凭据一并生效），缺失回退默认配置（纯临时凭据形态）；`mdns_off` = 组动作单向下连口径
/// （显式关发现）；`key_file` 显式覆盖身份。事件流由调用方按形态处置（丢弃或 spawn 消化）。
fn client_node(
    config: &PathBuf,
    mdns_off: bool,
    key_file: Option<PathBuf>,
) -> Result<(Arc<FabricNode>, tokio::sync::mpsc::Receiver<NodeEvent>)> {
    let mut cfg = if config.exists() {
        load_config(config)?.to_node_config()
    } else {
        NodeConfig::default()
    };
    cfg.quic_port = 0;
    cfg.tcp_port = 0;
    if mdns_off {
        cfg.mdns = false;
    }
    if let Some(k) = key_file {
        cfg.key_file = Some(k);
    }
    let (node, events) = FabricNode::new(cfg, None, Registry::builtin())
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((node, events))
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
        // PF v1.5 6.14 / FD-13：ssh = tcp 端口特例——open 信封 target 取保留字 "ssh"，
        // 出站目标 = 提供端本机 sshd（[ssh] port，默认 22），授权走对端 Gate target=ssh 保留字
        "ssh" => {
            if !target.is_empty() {
                bail!("--proto ssh 无需 --target（出站目标 = 提供端本机 sshd，授权走对端 Gate target=ssh 保留字）");
            }
        }
        "tcp" | "udp" | "uds" | "serial" => {
            if target.is_empty() {
                bail!("--proto {proto} 需要 --target（对端白名单内资源）");
            }
        }
        other => bail!("不支持的协议 {other}（echo/tcp/udp/uds/serial/socks/ssh）"),
    }
    // [[peer]] 持久目标表接线（PF v1.3 4.6.4）：client_node 读入 fabric.toml（凭据/身份/
    // 发现参数一并生效），缺失时回退纯临时凭据形态；隧道客户端强制关闭监听传输（FR-CONN-08）
    let (node, _events) = client_node(config, false, key_file)?;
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

/// print 命令族公共装配（PF v1.5 §9）：节点装配（客户端形态关监听传输，FR-CONN-08）+
/// 临时凭据直传（与 tunnel open 同口径：成对提供、仅本进程内存登记）+ 子流 open
/// （open 信封 target = 打印机名单模式，须与对端 allow 条目 target 一致；缺省 "*"）
async fn print_connect(
    via: &str,
    target: Option<&str>,
    timeout_secs: u64,
    id: Option<String>,
    token: Option<String>,
    config: &PathBuf,
) -> Result<(Arc<FabricNode>, print_client::PrintClient)> {
    init_tracing();
    // 客户端口径同 tunnel open：config 存在读入否则默认配置，禁监听传输（FR-CONN-08）
    let (node, _events) = client_node(config, false, None)?;
    println!("本端 PeerId: {}", node.peer_id());
    match (&id, &token) {
        (Some(i), Some(t)) => {
            if !valid_short_id(i) {
                bail!("--id 须为 16 位十六进制短 id（服务端 fabric id init 输出 ShortId）");
            }
            node.add_credential(i, via, t, "print");
            println!("已登记临时凭据：目标短 id {i}");
        }
        (None, None) => {}
        _ => bail!("--token 与 --id 须成对提供"),
    }
    let client = print_client::PrintClient::connect(
        &node,
        via,
        target.unwrap_or("*"),
        Duration::from_secs(timeout_secs),
    )
    .await
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((node, client))
}

/// print list（PF v1.5 §9）：枚举对端 Gate 可见打印机（清单按名单模式过滤，名单外不进清单防枚举）
async fn print_list(
    via: &str,
    target: Option<String>,
    timeout: u64,
    id: Option<String>,
    token: Option<String>,
    config: &PathBuf,
) -> Result<()> {
    let (_node, mut client) =
        print_connect(via, target.as_deref(), timeout, id, token, config).await?;
    let printers = client.list().await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let mode = target.as_deref().unwrap_or("*");
    println!("可见打印机 {} 台（target={mode} 名单过滤）:", printers.len());
    for p in &printers {
        let def = if p.is_default { " (default)" } else { "" };
        println!("  {}{} [{}]", p.name, def, p.status);
    }
    Ok(())
}

/// print submit（PF v1.5 §9）：读文件 → 子流提交（网关侧单任务 16 MiB 上限裁决）→ 输出 job_id
// 参数与 print submit 命令树参数一一对应（9 个），保持直传形态，显式豁免参数数上限告警
#[allow(clippy::too_many_arguments)]
async fn print_submit(
    via: &str,
    target: Option<String>,
    printer: &str,
    file: &PathBuf,
    title: Option<String>,
    timeout: u64,
    id: Option<String>,
    token: Option<String>,
    config: &PathBuf,
) -> Result<()> {
    let data = tokio::fs::read(file)
        .await
        .with_context(|| format!("读取打印文件 {}", file.display()))?;
    let title = title.unwrap_or_else(|| "fabric-print".to_string());
    let (_node, mut client) =
        print_connect(via, target.as_deref(), timeout, id, token, config).await?;
    let job_id = client
        .submit(printer, &title, "application/octet-stream", &data)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("任务已提交：job_id={job_id}");
    Ok(())
}

/// print status（PF v1.5 §9）：查询任务状态（仅本会话提交的任务可见，跨会话不可见）
async fn print_status(
    via: &str,
    target: Option<String>,
    job: &str,
    timeout: u64,
    id: Option<String>,
    token: Option<String>,
    config: &PathBuf,
) -> Result<()> {
    let (_node, mut client) =
        print_connect(via, target.as_deref(), timeout, id, token, config).await?;
    let state = client.status(job).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    // JobState 序列化为小写（queued / printing / done / failed）
    let state = serde_json::to_string(&state).unwrap_or_else(|_| format!("{state:?}"));
    println!("任务 {job} 状态：{state}");
    Ok(())
}

/// [[print]] 装配（PF v1.5 6.15 / §4.5）：显式注册打印网关，缺省不装配。
/// backend 当前仅 "cups"（macOS/Linux）；Windows 编译门控首版不含，配置了不生效并告警
fn print_registry(sections: &[PrintSection]) -> Result<Registry> {
    let mut registry = Registry::builtin();
    #[cfg(not(windows))]
    {
        use fabric_convert::converters::print::CupsBackend;
        use fabric_convert::prelude::{PrintGw, PrintGwConfig};
        for p in sections {
            if p.backend != "cups" {
                bail!("[[print]] backend 仅支持 cups（当前：{}）", p.backend);
            }
            let mut pcfg = PrintGwConfig::with_backend(Arc::new(CupsBackend::default()));
            pcfg.rpm = p.rpm; // RPM 滑窗限速透传（0 = 不限，governor 等待语义对齐 6.8）
            registry
                .register(Arc::new(PrintGw::new(pcfg)))
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("print 网关就绪：backend=cups rpm={}", p.rpm);
        }
    }
    #[cfg(windows)]
    if !sections.is_empty() {
        tracing::warn!("[[print]] 在 Windows 上不生效（cups 后端首版未编译，PF v1.5 6.15）");
    }
    Ok(registry)
}

/// 常驻形态（FR-SRV-01 / AC-M1-04）：连接域 + Gate + 服务角色按 fabric.toml 拉起；
/// force_group=true 时以分组角色常驻（`group create`，PF v1.4 4.7：创建者 = 管理员）
async fn serve(config: PathBuf, force_relay: bool, force_group: bool) -> Result<()> {
    init_tracing();
    let mut fc = load_config(&config)?;
    if force_relay {
        fc.relay.role = true; // relay run：角色强制开启（PF 4.4 命令口径）
        println!("服务角色：relay + rendezvous（allowed_peers 名单准入 AC-M2-03；预留限额 2h / 4Mbps / 64 会话，PF 4.4）");
    }
    if force_group {
        fc.group.role = true; // group create：分组角色强制开启（PF v1.4 4.7）
    }
    let cfg = fc.to_node_config();
    let relay_role = cfg.relay_role;
    let tokens_file = cfg.tokens_file(); // group create 签发组口令用（cfg 随后 move 进节点）
    if !cfg.allowed_peers.is_empty() {
        println!("allowed_peers 名单：{} 个 PeerId", cfg.allowed_peers.len());
    }

    // [[print]] 装配（PF v1.5 6.15：显式注册，缺省不装配；backend/rpm 透传）
    let registry = print_registry(&fc.print)?;
    // M2：注册内建传输类转换器（PF 6.1：编译期注册内建转换器）
    let (node, mut events) = FabricNode::new(cfg, None, registry)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("fabric serve 启动：PeerId = {}", node.peer_id());
    if relay_role {
        println!("服务角色已启用");
    }
    if fc.group.role {
        // group create：组 id（本端短 id）+ 组口令一次性输出（PF v1.4 第 9 章）
        println!(
            "分组角色已启用：组 id = {}（本端短 id）",
            short_id_of(&node.peer_id()).unwrap_or_default()
        );
        issue_group_token(&tokens_file)?;
    }

    // 共享面：[[tunnel]] 拉起（M2 支持 echo/tcp/udp/uds/serial；v1.3 增 socks 动态代理、ssh 授权语义 tcp 特例 PF v1.5 6.14）
    for t in &fc.tunnel {
        match t.proto.as_str() {
            "echo" | "tcp" | "udp" | "uds" | "serial" | "socks" | "ssh" => {}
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
                // 对端设备别名（2026-12-03 别名广播）：identify 登记，未广播 = null
                "alias": p.alias,
            })
        })
        .collect()
}

/// 本地 IPC 实时请求（UDS + JSON 行协议；op=query 为运行态快照，PF v1.4 扩展组动作 op）。
/// 连接失败/读超时返回 None（服务未运行；非 unix 平台无此通道）
#[cfg(unix)]
async fn ipc_request(sock: &std::path::Path, req: &serde_json::Value) -> Option<serde_json::Value> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut stream = tokio::net::UnixStream::connect(sock).await.ok()?;
    let mut line = serde_json::to_string(req).ok()?;
    line.push('\n');
    stream.write_all(line.as_bytes()).await.ok()?;
    let mut reader = tokio::io::BufReader::new(stream);
    let mut resp = String::new();
    tokio::time::timeout(std::time::Duration::from_secs(3), reader.read_line(&mut resp))
        .await
        .ok()?
        .ok()?;
    serde_json::from_str(&resp).ok()
}

/// 非 unix 平台无 IPC 通道（Windows 后续以 Named Pipe 对齐；查询一律失败）
#[cfg(not(unix))]
async fn ipc_request(_sock: &std::path::Path, _req: &serde_json::Value) -> Option<serde_json::Value> {
    None
}

/// 运行态快照查询（op=query；PF v1.3 4.6.6）
async fn ipc_query(sock: &std::path::Path) -> Option<serde_json::Value> {
    ipc_request(sock, &serde_json::json!({ "op": "query" })).await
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
        // 权限维度用量汇总（FR-STAT-04：peers 查询面）；仅打印有记账事实的对端
        if let Some(u) = &p.usage {
            let fmt = |tag: &str, q: &fabric::UsageQuad, mark: bool| {
                if mark {
                    format!("{tag} {}笔/{}B/{}s", q.count, q.bytes, q.secs)
                } else {
                    format!("{tag} -")
                }
            };
            println!(
                "      usage {}  {}",
                fmt("源端", &u.as_source, u.as_source.count > 0),
                fmt("消费端", &u.as_consumer, u.as_consumer.count > 0),
            );
        }
    }
    Ok(())
}

// ---------- 组命令族（PF v1.4 第 9 章；serve [group] 形态） ----------

/// 组口令固定 id（共享口令单记录；rotate 同 id 重签，4.7.1 首版单个共享组口令）
const GROUP_TOKEN_ID: &str = "group";

/// 组上下文 [[peer]] 备注约定（join 缺省 name；成员命令按此定位 G 条目）
const GROUP_PEER_NAME: &str = "group";

/// group 子命令分派（create 即 serve [group] 常驻形态；其余为一次性命令）
async fn group_op(op: GroupOp) -> Result<()> {
    match op {
        GroupOp::Create { config } => serve(config, false, true).await,
        GroupOp::Join { g_addr, token, name, config } => {
            group_join(&g_addr, &token, &name, &config).await
        }
        GroupOp::Grant { proto, target, usage_ttl, share_ttl, config } => {
            group_grant(&proto, &target, usage_ttl.as_deref(), share_ttl.as_deref(), &config).await
        }
        GroupOp::Revoke { proto, target, config } => group_revoke_cmd(&proto, &target, &config).await,
        GroupOp::Pool { config } => group_pool(&config).await,
        GroupOp::Usage { config } => group_usage_cmd(&config).await,
        GroupOp::Members { config } => group_members(&config).await,
        GroupOp::Remove { member_short_id, config } => group_remove(&member_short_id, &config).await,
        GroupOp::Leave { config } => group_leave_cmd(&config).await,
        GroupOp::Rotate { config } => group_rotate(&config).await,
    }
}

/// 组口令签发/复用（group create：组口令一次性输出；已存在时不重复输出明文，提示 rotate）
fn issue_group_token(tokens_file: &std::path::Path) -> Result<()> {
    let mut store = TokenStore::load(tokens_file).map_err(|e| anyhow::anyhow!("{e}"))?;
    if store.list().iter().any(|t| t.role.is_some()) {
        println!("组口令已存在（不重复输出明文）；如需轮换用 fabric group rotate");
        return Ok(());
    }
    let (_, plaintext) = store
        .create_group(GROUP_TOKEN_ID, GroupRole::Member, true, 0, Some(GROUP_TOKEN_ID.into()))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("组口令（一次性输出，请妥善保管）：{plaintext}");
    Ok(())
}

/// multiaddr 尾段 /p2p/<PeerId> 提取（完整 PeerId 文本；verified 键形态）
fn peer_id_of_addr(addr: &str) -> Result<String> {
    let pid = addr.rsplit("/p2p/").next().unwrap_or("");
    if pid.is_empty() || pid.contains('/') {
        bail!("multiaddr 缺少 /p2p/ 段: {addr}");
    }
    Ok(pid.to_string())
}

/// 从 [[peer]] 表定位 G 条目（join 落盘约定：name=group 优先；唯一条目兜底；歧义报错）
fn find_g_peer(fc: &FileConfig) -> Result<PeerSection> {
    let marked: Vec<&PeerSection> =
        fc.peer.iter().filter(|p| p.name == GROUP_PEER_NAME).collect();
    let g = if marked.len() == 1 {
        Some(marked[0].clone())
    } else if fc.peer.len() == 1 {
        fc.peer.first().cloned()
    } else {
        None
    };
    g.ok_or_else(|| {
        anyhow::anyhow!("[[peer]] 表未定位到 G 条目：先 group join（name 缺省 group）")
    })
}

/// 成员会话：临时节点（禁监听/禁 mdns，同 tunnel open 客户端口径）→ 凭 [[peer]] G 条目
/// 拨号 + 组口令认证（AUTH 复用 4.6）；用毕显式 shutdown
struct MemberSession {
    node: Arc<FabricNode>,
    g: PeerSection,
}

/// 建立成员会话（组动作命令共用骨架：定位 G → 临时节点 → 拨号 → 等认证）
async fn member_session(config: &PathBuf) -> Result<MemberSession> {
    let fc = load_config(config)?;
    let g = find_g_peer(&fc)?;
    // 客户端口径 + mdns 关（组动作单向下连 G）
    let (node, mut events) = client_node(config, true, None)?;
    // 事件消化防通道堆积（连接事实由 wait_verified 承载，命令短命）
    tokio::spawn(async move { while events.recv().await.is_some() {} });
    node.add_credential(&g.id, &g.addr, &g.token, &g.name);
    node.dial(&g.addr).await.map_err(|e| anyhow::anyhow!("拨号 G 失败: {e}"))?;
    let pid = peer_id_of_addr(&g.addr)?;
    node.wait_verified(&pid, Duration::from_secs(15))
        .await
        .map_err(|e| anyhow::anyhow!("组口令认证失败（口令不正确或已轮换）: {e}"))?;
    Ok(MemberSession { node, g })
}

impl MemberSession {
    async fn shutdown(&self) {
        let _ = self.node.shutdown().await;
    }
}

/// G 侧组动作（serve [group] 运行中）：本地 IPC 发 op → 校验应答
async fn group_ipc(
    config: &PathBuf,
    op: &str,
    mut body: serde_json::Value,
) -> Result<serde_json::Value> {
    let _ = load_config(config)?; // 配置存在性校验（ipc.sock 路径由 HOME 布局决定）
    body["op"] = serde_json::json!(op);
    let sock = NodeConfig::default_fabric_dir().join(fabric::IPC_SOCK_NAME);
    let v = ipc_request(&sock, &body).await.with_context(|| {
        format!("serve 进程未响应（IPC {}）；分组角色端先 fabric group create 启动", sock.display())
    })?;
    if let Some(e) = v.get("error").and_then(|x| x.as_str()) {
        bail!("IPC 请求被拒绝：{e}");
    }
    if !v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
        let e = v.get("error").and_then(|x| x.as_str()).unwrap_or("未知错误");
        bail!("组动作失败：{e}");
    }
    Ok(v)
}

/// 成员角色标签（admin/member）
fn role_label(r: &GroupRole) -> &'static str {
    if matches!(r, GroupRole::Admin) {
        "admin"
    } else {
        "member"
    }
}

/// `group join`：凭组口令入组（AUTH 复用 4.6；AUTH 通过自动入组 4.7.3）；
/// 成功后 G 登记 fabric.toml [[peer]]（覆盖同 id 条目，幂等）
async fn group_join(g_addr: &str, token: &str, name: &str, config: &PathBuf) -> Result<()> {
    load_config(config)?; // 配置存在性校验（client_node 内同样读取，组口径必须有 fabric.toml）
    // 客户端口径 + mdns 关（同 member_session）
    let (node, mut events) = client_node(config, true, None)?;
    tokio::spawn(async move { while events.recv().await.is_some() {} });
    let pid = peer_id_of_addr(g_addr)?;
    // 本端短 id（组 id）；pid 刚解析成功，short_id_of 不会失败
    let short = short_id_of(&pid).unwrap_or_default();
    node.add_credential(&short, g_addr, token, name);
    node.dial(g_addr).await.map_err(|e| anyhow::anyhow!("拨号 G 失败: {e}"))?;
    node.wait_verified(&pid, Duration::from_secs(15))
        .await
        .map_err(|e| anyhow::anyhow!("组口令认证失败（口令不正确或已轮换）: {e}"))?;
    // 入组事实 = 全量快照拉取成功（AUTH 通过自动入组，4.7.3）
    let snap = group_snapshot(&node, g_addr)
        .await
        .map_err(|e| anyhow::anyhow!("入组失败: {e}"))?;
    println!(
        "已入组：组 id = {short}，成员 {} 个，池条目 {} 条（revision {}）",
        snap.members.len(),
        snap.entries.len(),
        snap.revision
    );
    let _ = node.shutdown().await;
    // G 登记 [[peer]]（后续 grant/leave/pool 等成员命令凭此定位 G 与组口令）
    let mut fc2 = load_config(config)?;
    if let Some(p) = fc2.peer.iter_mut().find(|p| p.id == short) {
        p.addr = g_addr.to_string();
        p.token = token.to_string();
        p.name = name.to_string();
    } else {
        fc2.peer.push(PeerSection {
            id: short,
            addr: g_addr.to_string(),
            token: token.to_string(),
            name: name.to_string(),
        });
    }
    fc2.save(config).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(())
}

/// `group grant`：= allow add（对全组开放 *×proto×target；权威准入在登记方 Gate 4.7.1）
/// + 池登记同步（G 角色 → IPC 本地登记；成员 → 短连接发 register）
async fn group_grant(
    proto: &str,
    target: &str,
    usage_ttl: Option<&str>,
    share_ttl: Option<&str>,
    config: &PathBuf,
) -> Result<()> {
    let usage = match usage_ttl {
        Some(s) => parse_ttl(s)?,
        None => 0,
    };
    let share = match share_ttl {
        Some(s) => parse_ttl(s)?,
        None => 0,
    };
    let fc = load_config(config)?;
    // 1. 本地 allow.toml（peer=* 单段通配 = 对全组开放）
    let allow_path = fc
        .gate
        .allow_file
        .clone()
        .unwrap_or_else(|| NodeConfig::default_fabric_dir().join("allow.toml"));
    let mut view = AllowFileGate::load(&allow_path).unwrap_or_default();
    // 本地开放条目与组池登记字段对齐（双 TTL：usage 自首用起、share 自登记起算，7.4.1）
    view.add(
        AllowEntry::new("*", proto)
            .with_target(target)
            .with_usage_ttl(usage)
            .with_share_ttl(share),
    );
    view.save(&allow_path)
        .map_err(|e| anyhow::anyhow!("allow.toml 写入失败: {e}"))?;
    // 2. 池登记同步
    if fc.group.role {
        let v = group_ipc(
            config,
            "group_grant",
            serde_json::json!({
                "proto": proto, "target": target,
                "usage_ttl_secs": usage, "share_ttl_secs": share,
            }),
        )
        .await?;
        println!(
            "已登记入组池（revision {}）：proto={proto} target={target}",
            v["revision"]
        );
    } else {
        let s = member_session(config).await?;
        let rev = group_register(&s.node, &s.g.addr, proto, target, usage, share)
            .await
            .map_err(|e| anyhow::anyhow!("池登记失败: {e}"))?;
        s.shutdown().await;
        println!("已登记入组池（revision {rev}）：proto={proto} target={target}");
    }
    Ok(())
}

/// `group revoke`：撤销登记（池内下线；allow.toml 本地开放保留——目录与权威准入解耦）
async fn group_revoke_cmd(proto: &str, target: &str, config: &PathBuf) -> Result<()> {
    let fc = load_config(config)?;
    if fc.group.role {
        let v = group_ipc(
            config,
            "group_revoke",
            serde_json::json!({ "proto": proto, "target": target }),
        )
        .await?;
        println!(
            "已撤销（revision {}）：proto={proto} target={target}",
            v["revision"]
        );
    } else {
        let s = member_session(config).await?;
        let rev = group_revoke(&s.node, &s.g.addr, proto, target)
            .await
            .map_err(|e| anyhow::anyhow!("撤销失败: {e}"))?;
        s.shutdown().await;
        println!("已撤销（revision {rev}）：proto={proto} target={target}");
    }
    Ok(())
}

/// 池视图数据源：G 角色 → IPC 池权威视图；成员 → 短连接拉全量快照（4.7.3）
async fn group_view_data(config: &PathBuf) -> Result<(String, u64, Vec<GroupMember>, Vec<GroupEntry>)> {
    let fc = load_config(config)?;
    if fc.group.role {
        let v = group_ipc(config, "group_view", serde_json::json!({})).await?;
        let members: Vec<GroupMember> = v
            .get("members")
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();
        let entries: Vec<GroupEntry> = v
            .get("entries")
            .and_then(|e| serde_json::from_value(e.clone()).ok())
            .unwrap_or_default();
        Ok((
            v["role"].as_str().unwrap_or("?").to_string(),
            v["revision"].as_u64().unwrap_or(0),
            members,
            entries,
        ))
    } else {
        let s = member_session(config).await?;
        let snap = group_snapshot(&s.node, &s.g.addr)
            .await
            .map_err(|e| anyhow::anyhow!("拉取快照失败: {e}"))?;
        s.shutdown().await;
        Ok(("member".to_string(), snap.revision, snap.members, snap.entries))
    }
}

/// `group pool`：组权限池视图（owner × proto × target × 双有效期 × revision）
async fn group_pool(config: &PathBuf) -> Result<()> {
    let (role, revision, members, entries) = group_view_data(config).await?;
    println!(
        "组视图（角色 {role}，revision {revision}）：成员 {} 个，池条目 {} 条",
        members.len(),
        entries.len()
    );
    for m in &members {
        println!("  member {} role={} joined_at={}", m.short_id, role_label(&m.role), m.joined_at);
    }
    for e in &entries {
        println!(
            "  entry owner={} proto={} target={} usage_ttl={}s share_ttl={}s share_expires_at={}",
            e.owner, e.proto, e.target, e.usage_ttl_secs, e.share_ttl_secs, e.share_expires_at
        );
    }
    Ok(())
}

/// `group members`：成员表（短 id / 角色位 / 加入时间；数据源同 pool）
async fn group_members(config: &PathBuf) -> Result<()> {
    let (role, revision, members, _) = group_view_data(config).await?;
    println!("成员表（角色 {role}，revision {revision}）{} 个：", members.len());
    for m in &members {
        println!("  {} role={} joined_at={}", m.short_id, role_label(&m.role), m.joined_at);
    }
    Ok(())
}

/// `group usage`：组视图使用统计（FR-STAT-04 三视图之组视图；4.7.5 usage 动作汇聚，
/// 登记方实时上报 → G 汇聚"成员贡献/消耗"；仅分组角色端 serve 可查）
async fn group_usage_cmd(config: &PathBuf) -> Result<()> {
    let v = group_ipc(config, "group_usage", serde_json::json!({})).await?;
    let list = v["usage"].as_array();
    println!(
        "组视图使用统计（角色 {}）{} 项：",
        v["role"].as_str().unwrap_or("g"),
        list.map_or(0, |a| a.len())
    );
    for a in list.into_iter().flatten() {
        println!(
            "  owner={} consumer={} proto={} target={} 次数={} 字节={}B 时长={}s last_at={}",
            a["owner"].as_str().unwrap_or(""),
            a["consumer"].as_str().unwrap_or(""),
            a["proto"].as_str().unwrap_or(""),
            a["target"].as_str().unwrap_or(""),
            a["count"].as_u64().unwrap_or(0),
            a["bytes"].as_u64().unwrap_or(0),
            a["secs"].as_u64().unwrap_or(0),
            a["last_at"].as_u64().unwrap_or(0),
        );
    }
    Ok(())
}

/// `group remove`：管理员移除成员（条目整批回收 + 在建会话断开）；仅分组角色端（serve 运行中）
async fn group_remove(short_id: &str, config: &PathBuf) -> Result<()> {
    let fc = load_config(config)?;
    if !fc.group.role {
        bail!("仅分组角色端（G，管理员）可执行 group remove");
    }
    let v = group_ipc(config, "group_remove", serde_json::json!({ "short_id": short_id })).await?;
    println!(
        "已移除成员 {short_id}（revision {}，其登记条目已整批回收）",
        v["revision"]
    );
    Ok(())
}

/// `group leave`：自愿退出（自己的条目整批回收）；管理员不可退出
async fn group_leave_cmd(config: &PathBuf) -> Result<()> {
    let fc = load_config(config)?;
    if fc.group.role {
        bail!("管理员（分组角色端）不可退出；如需逐个移除成员用 fabric group remove");
    }
    let s = member_session(config).await?;
    let rev = group_leave(&s.node, &s.g.addr)
        .await
        .map_err(|e| anyhow::anyhow!("退出失败: {e}"))?;
    s.shutdown().await;
    println!("已退出组（revision {rev}），本人登记条目已整批回收");
    Ok(())
}

/// `group rotate`：管理员轮换组口令（断开全部成员，凭新口令重入）；仅分组角色端（serve 运行中）
async fn group_rotate(config: &PathBuf) -> Result<()> {
    let fc = load_config(config)?;
    if !fc.group.role {
        bail!("仅分组角色端（G，管理员）可执行 group rotate");
    }
    let v = group_ipc(config, "group_rotate", serde_json::json!({})).await?;
    let token = v.get("token").and_then(|x| x.as_str()).unwrap_or("");
    println!("组口令已轮换（一次性输出，请妥善保管）：{token}");
    println!("全部成员已断开，须凭新口令重新 fabric group join");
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
            // 无 fabric.toml 时与缺省口径同源（NodeConfig::default：4001/4001/mDNS 默认关/relay 关），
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
        // 权限维度使用统计（FR-STAT-04）：源端（开放权限→被用）/ 消费端（可用权限→我的用量）双视图；
        // serve 不在时无数据（usage 为 null）
        let usage = ipc.as_ref().and_then(|v| {
            let self_pid = peer_id.as_deref().unwrap_or("");
            let aggs = v.get("usage")?.as_array()?;
            let split = |owner_side: bool| -> serde_json::Value {
                serde_json::Value::Array(
                    aggs.iter()
                        .filter(|a| {
                            let owner_eq = a.get("owner").and_then(|x| x.as_str()) == Some(self_pid);
                            (owner_eq == owner_side) && !self_pid.is_empty()
                        })
                        .cloned()
                        .collect(),
                )
            };
            Some(serde_json::json!({ "source": split(true), "consumer": split(false) }))
        });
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
            "usage": usage,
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
                // 权限维度使用统计概览（FR-STAT-04：明细见 status --json / group usage）
                if let Some(list) = v.get("usage").and_then(|u| u.as_array()) {
                    let src = list.iter().filter(|a| {
                        a.get("owner").and_then(|x| x.as_str()) == peer_id.as_deref()
                    }).count();
                    let con = list.iter().filter(|a| {
                        a.get("consumer").and_then(|x| x.as_str()) == peer_id.as_deref()
                    }).count();
                    println!("usage       : 源端 {src} 项 / 消费端 {con} 项（明细见 --json）");
                }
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
