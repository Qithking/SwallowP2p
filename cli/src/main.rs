//! fabric-cli —— PeerFabric 独立使用形态（PF v1.2 第 9 章 / FR-CLI-01）
//!
//! M1 最小集：id init / discover / allow / tunnel open（echo 联调）/ relay run / serve / status。
//! M2：tunnel open 扩展 tcp/udp/uds/serial + [[tunnel]] 声明式拉起。
//! M3：gw http / gw mqtt 端侧网关常驻命令（PF 9 章命令树 M3 行）。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use fabric::{
    AllowEntry, AllowFileGate, DefaultDenyGate, FabricNode, FileConfig, Gate, HttpGw, HttpGwConfig,
    MqttGw, MqttGwConfig, NodeConfig, NodeEvent, Registry,
};

#[derive(Parser)]
#[command(name = "fabric", version, about = "PeerFabric 独立使用形态：跨 NAT 加密隧道与协议网关基座")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 身份操作（Ed25519，PeerId 展示）
    Id {
        #[command(subcommand)]
        op: IdOp,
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
    /// 自建中继/登记点角色（PF 4.4：relay + rendezvous 同进程）
    Relay {
        /// relay 配置（fabric.toml 同构；[relay] role=true 生效）
        #[arg(long, default_value = "relay.toml")]
        config: PathBuf,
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
}

#[derive(Subcommand)]
enum IdOp {
    /// 生成身份（密钥已存在则展示现有 PeerId）
    Init {
        #[arg(long)]
        key_file: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum AllowOp {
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
enum TunnelOp {
    /// 打开远程端口镜像：本地端口流量经加密子流转发到对端
    Open {
        /// 本机镜像监听端口（默认仅绑定 127.0.0.1，FR-GATE-05）
        local_port: u16,
        /// 对端地址（须携带 /p2p/<PeerId> 段；可用 discover 输出）
        #[arg(long)]
        addr: String,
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
    },
}

/// gw 子命令（PF 9 章命令树 M3 行）：提供端（本机资源经网关暴露给授权对端）
#[derive(Subcommand)]
enum GwOp {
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

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Id { op: IdOp::Init { key_file } } => {
            // id init 无需日志（保持输出可解析）
            let path = key_file.unwrap_or_else(NodeConfig::default_key_file);
            let peer_id = fabric::identity_init(&path)
                .map_err(|e| anyhow::anyhow!("{e}"))
                .context("id init 失败")?;
            println!("PeerId: {peer_id}");
            println!("KeyFile: {}", path.display());
        }
        Cmd::Discover { config, timeout } => discover(config, timeout).await?,
        Cmd::Allow { op } => allow(op)?,
        Cmd::Tunnel { op: TunnelOp::Open { local_port, addr, proto, target, timeout, key_file } } => {
            tunnel_open(local_port, &addr, &proto, &target, timeout, key_file).await?
        }
        Cmd::Gw { op } => match op {
            GwOp::Http { base, allow, for_peers, config } => gw_http(&base, allow, &for_peers, &config).await?,
            GwOp::Mqtt { broker, sub, for_peers, config } => gw_mqtt(&broker, sub, &for_peers, &config).await?,
        },
        Cmd::Serve { config } => serve(config, false).await?,
        Cmd::Relay { config } => serve(config, true).await?,
        Cmd::Status { json, config } => status(json, config)?,
    }
    Ok(())
}

fn load_config(path: &PathBuf) -> Result<FileConfig> {
    FileConfig::load(path).map_err(|e| anyhow::anyhow!("{e}")).with_context(|| format!("读取 {}", path.display()))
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
async fn tunnel_open(
    local_port: u16,
    addr: &str,
    proto: &str,
    target: &str,
    timeout_secs: u64,
    key_file: Option<PathBuf>,
) -> Result<()> {
    init_tracing();
    match proto {
        "echo" => {}
        "tcp" | "udp" | "uds" | "serial" => {
            if target.is_empty() {
                bail!("--proto {proto} 需要 --target（对端白名单内资源）");
            }
        }
        other => bail!("不支持的协议 {other}（echo/tcp/udp/uds/serial）"),
    }
    // 隧道客户端只发起出站连接，无需监听端口（端口 0 = 关闭传输，FR-CONN-08）
    let cfg = NodeConfig { key_file, quic_port: 0, tcp_port: 0, ..NodeConfig::default() };
    let (node, _events) = FabricNode::new(cfg, None, Registry::builtin())
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("本端 PeerId: {}", node.peer_id());
    let timeout = Duration::from_secs(timeout_secs);
    let addr = addr.to_string();

    if proto == "udp" {
        // UDP 数据报镜像：本地 UDP 端口 ↔ UdpSession 子流（PF 6.3）
        let sock = tokio::net::UdpSocket::bind(("127.0.0.1", local_port))
            .await
            .with_context(|| format!("镜像监听 127.0.0.1:{local_port}/udp 失败"))?;
        let sock = Arc::new(sock);
        println!("镜像监听 127.0.0.1:{local_port}/udp ⇄ {addr}（target={target}；Ctrl-C 停止）");
        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    let _ = node.shutdown().await;
                    println!("已优雅停机，exit 0");
                    return Ok(());
                }
                r = node.udp_tunnel_pipe(&addr, target, sock.clone(), timeout) => {
                    if let Err(e) = r {
                        tracing::warn!(err = %e, "udp tunnel 管道结束，重试中");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        }
    }

    // 字节流镜像（echo/tcp/uds/serial）：本地 TCP 端口 ↔ 子流
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", local_port))
        .await
        .with_context(|| format!("镜像监听 127.0.0.1:{local_port} 失败"))?;
    println!("镜像监听 127.0.0.1:{local_port} ⇄ {addr}（proto={proto} target={target}；Ctrl-C 停止）");
    let proto = proto.to_string();
    let target = target.to_string();
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                let _ = node.shutdown().await;
                println!("已优雅停机，exit 0");
                return Ok(());
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((sock, peer_addr)) => {
                        let node = node.clone();
                        let addr = addr.clone();
                        let proto = proto.clone();
                        let target = target.clone();
                        tokio::spawn(async move {
                            let r = if proto == "echo" {
                                node.echo_pipe(&addr, sock, timeout).await
                            } else {
                                node.tunnel_pipe(&addr, &proto, &target, sock, timeout).await
                            };
                            if let Err(e) = r {
                                tracing::warn!(%peer_addr, err = %e, "tunnel 管道结束");
                            }
                        });
                    }
                    Err(e) => tracing::warn!(err = %e, "tunnel accept 失败"),
                }
            }
        }
    }
}

/// gw 白名单构造（PF 9 章 gw 命令口径）：--for 显式 peer 列表（target 通配）优先；
/// 其次 config 内 gate.allow_file（FR-GATE-06）；都无则默认拒绝（FR-GATE-02）
fn gw_gate(for_peers: &[String], proto: &str, config: &PathBuf) -> Result<Arc<dyn Gate>> {
    if !for_peers.is_empty() {
        let entries = for_peers
            .iter()
            .map(|p| AllowEntry::new(p.clone(), proto.to_string()).with_target("*".to_string()))
            .collect();
        return Ok(Arc::new(AllowFileGate::from_entries(entries)));
    }
    if let Ok(fc) = FileConfig::load(config) {
        if let Some(f) = fc.gate.allow_file {
            let gate = AllowFileGate::load(&f).map_err(|e| anyhow::anyhow!("{e}"))?;
            return Ok(Arc::new(gate));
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

    // 共享面：[[tunnel]] 拉起（M2 支持 echo/tcp/udp/uds/serial）
    for t in &fc.tunnel {
        match t.proto.as_str() {
            "echo" | "tcp" | "udp" | "uds" | "serial" => {}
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
            if t_proto == "udp" {
                let sock = match tokio::net::UdpSocket::bind(("127.0.0.1", local_port)).await {
                    Ok(s) => Arc::new(s),
                    Err(e) => {
                        tracing::error!(port = local_port, err = %e, "tunnel UDP 镜像监听失败");
                        return;
                    }
                };
                tracing::info!(port = local_port, target = %t_target, "tunnel udp 就绪");
                loop {
                    if let Err(e) = node2
                        .udp_tunnel_pipe(&t_addr, &t_target, sock.clone(), Duration::from_secs(20))
                        .await
                    {
                        tracing::warn!(err = %e, "udp tunnel 管道结束，重试中");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
                // 不可达
            }
            let listener = match tokio::net::TcpListener::bind(("127.0.0.1", local_port)).await {
                Ok(l) => l,
                Err(e) => {
                    tracing::error!(port = local_port, err = %e, "tunnel 镜像监听失败");
                    return;
                }
            };
            tracing::info!(proto = %t_proto, port = local_port, target = %t_target, "tunnel 就绪");
            loop {
                match listener.accept().await {
                    Ok((sock, peer_addr)) => {
                        let node = node2.clone();
                        let addr = t_addr.clone();
                        let proto = t_proto.clone();
                        let target = t_target.clone();
                        tokio::spawn(async move {
                            tracing::debug!(%peer_addr, "tunnel 连接进入");
                            let r = if proto == "echo" {
                                node.echo_pipe(&addr, sock, Duration::from_secs(20)).await
                            } else {
                                node.tunnel_pipe(&addr, &proto, &target, sock, Duration::from_secs(20)).await
                            };
                            if let Err(e) = r {
                                tracing::warn!(err = %e, "tunnel 管道结束");
                            }
                        });
                    }
                    Err(e) => tracing::warn!(err = %e, "tunnel accept 失败"),
                }
            }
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

/// status（FR-SRV-05 最小口径）：本地身份与配置快照；--json 供探活
fn status(json: bool, config: Option<PathBuf>) -> Result<()> {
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
        None => (4001, 4001, true, false),
    };
    if json {
        // status --json（FR-SRV-05 探活口径；M1 本地快照，运行时水位随服务端 IPC M2 扩展）
        println!(
            "{{\"peer_id\":\"{}\",\"quic_port\":{},\"tcp_port\":{},\"mdns\":{},\"relay_role\":{},\"version\":\"{}\"}}",
            peer_id.as_deref().unwrap_or_default(),
            quic_port,
            tcp_port,
            mdns,
            relay_role,
            fabric::VERSION,
        );
    } else {
        println!("version     : {}", fabric::VERSION);
        println!("peer_id     : {}", peer_id.as_deref().unwrap_or("（未初始化，运行 fabric id init）"));
        println!("listen      : quic={quic_port} tcp={tcp_port} mdns={mdns} relay={relay_role}");
        println!("key_file    : {}", key_file.display());
    }
    Ok(())
}
