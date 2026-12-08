//! fabric-tun 设备面（feature="device"，PF 6.10 / §8.4）。
//!
//! [`TunMesh`] 组合三类资源构成 L3 mesh 数据面：
//! - TUN 设备：tun-rs 创建并配置地址/MTU（Linux/Windows 按 `ftun-<mesh前10>` 命名，
//!   macOS 不传名、接受内核分配的 utun 名并以实际名为准做记录）；
//! - WireGuard 封载：boringtun `noise::Tunn` 每 peer 一个状态机。刻意不启用 boringtun
//!   自带的 device 模块（它自己创建 TUN，会与本模块 tun-rs 创建的设备冲突），
//!   TUN/UDP 接线由本模块的两个 pump 任务完成；
//! - UDP 承载：随机端口 socket，对端 endpoint 由首个入站包学习（§8.4 members 不含
//!   endpoint，故采用"被动等待对端先握手"模式）。
//!
//! 数据面为实验特性骨架：结构与错误路径完整（错误一律 tracing 记录、不 panic），
//! WG 会话定时器（重握手/persistent keepalive）未接周期驱动，真机联测后续跟进。

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use boringtun::noise::{Tunn, TunnResult};
use serde::{Deserialize, Serialize};
use tun_rs::AsyncDevice;

use crate::{FabricTunError, MESH_CIDR, TUN_MTU};

/// WG 封装单包最大开销（16 字节 DATA 头 + 16 字节 Poly1305 tag，boringtun 文档口径）
const WG_OVERHEAD: usize = 32;
/// TUN 收发缓冲大小：65535 为 IPv4 单包理论上限（MTU 1280，取上限防御对端超发）
const TUN_BUF_SIZE: usize = 65535;
/// decapsulate 后 flush 队列包的最大轮数（防对端异常数据导致无限循环）
const FLUSH_ROUNDS: usize = 8;
/// 状态文件目录名（系统临时目录下，§8.4 残留治理）
const STATE_DIR_NAME: &str = "fabric-tun";

/// 状态文件内容（§8.4 残留治理凭据，serde_json 序列化）
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct MeshState {
    /// 写入时属主进程号
    pid: u32,
    mesh_id: String,
    /// 实际接口名（macOS 为内核分配的 utunN）
    iface: String,
    /// 诊断字段：mesh 占用的地址段（架构文档 v1.1 状态文件示例口径），
    /// 供人工排查残留（crash 后定位 utunN 所属网段）；当前清理路径仅消费 iface
    cidr: String,
}

/// 单 peer 数据面条目：boringtun 会话状态机（`encapsulate`/`decapsulate` 为 `&mut`
/// 接口，跨 pump 任务共享须经 [`Mutex`]）+ 已学习的对端 UDP endpoint
struct PeerEntry {
    tunn: Tunn,
    /// 对端 endpoint：入站包来源学习；未知时出站包暂缓发送
    endpoint: Option<SocketAddr>,
}

/// mesh 设备面共享状态（TunMesh 与 pump 任务、信号卸载路径共享）
struct MeshInner {
    /// 实际接口名（macOS 为内核分配的 utunN，PF 6.10 以实际名为准）
    iface: String,
    mesh_id: String,
    local_ip: Ipv4Addr,
    /// peer 会话表（公钥 → 状态机）；短临界区使用，不跨 await 持锁
    peers: Mutex<HashMap<[u8; 32], PeerEntry>>,
    /// 出站路由表（成员虚拟 IP → 公钥），构建后只读，Arc 共享
    routes: Arc<HashMap<Ipv4Addr, [u8; 32]>>,
    /// pump 任务句柄，卸载时 abort
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// 卸载幂等标记：teardown(self) 与信号路径（Arc 共享）都会触发 cleanup
    torn_down: AtomicBool,
}

/// mesh 设备面句柄（§8.4 公开契约）。
///
/// 内部状态以 `Arc` 承载，使 [`TunMesh::teardown`] 与 [`spawn_signal_teardown`]
/// 的信号路径可并发触发同一份幂等清理。
pub struct TunMesh {
    inner: Arc<MeshInner>,
}

/// IO 错误按权限归类（TUN-001..006 段位）：权限不足 → TUN-005 引导提权排查，
/// 其余 → TUN-004 设备面故障
fn map_dev_io(e: &std::io::Error, what: &str) -> FabricTunError {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        FabricTunError::Permission(format!("{what}：{e}"))
    } else {
        FabricTunError::Device(format!("{what}：{e}"))
    }
}

impl TunMesh {
    /// 创建 mesh 设备面（§8.4 契约）。必须在 tokio runtime 上下文中调用。
    ///
    /// 流程：参数校验 → TUN 设备创建（含地址/MTU）→ mesh 路由（best-effort）→
    /// 状态文件落盘 → WG peer 建立 → pump 任务接线。
    pub fn new(
        local_key: &[u8; 32],
        local_peer_id: &str,
        mesh_id: &str,
        cidr: &str,
        members: &[(String, [u8; 32])],
    ) -> Result<Self, FabricTunError> {
        // 参数校验先于一切副作用（TUN-003：仅允许 mesh 规划网段）
        if cidr != MESH_CIDR {
            return Err(FabricTunError::InvalidParam(format!(
                "TUN-003 网段非法：{cidr}，仅支持 {MESH_CIDR}（PF 6.10 规划）"
            )));
        }
        // pump 任务与 UDP socket 异步化均依赖 runtime；提前校验避免 from_std panic
        tokio::runtime::Handle::try_current().map_err(|_| {
            FabricTunError::Device("TUN-004 TunMesh::new 需在 tokio runtime 上下文中调用".into())
        })?;
        let local_ip = crate::stable_ip(mesh_id, local_peer_id);

        // TUN 设备：非 macOS 用规划名；macOS 上内核要求 utun 名，不传名让内核分配
        let builder = tun_rs::DeviceBuilder::new()
            .mtu(TUN_MTU)
            .ipv4(local_ip, 24, None);
        #[cfg(not(target_os = "macos"))]
        let builder = builder.name(crate::iface_name(mesh_id));
        let sync_dev = builder
            .build_sync()
            .map_err(|e| map_dev_io(&e, "TUN 设备创建失败"))?;
        // 实际接口名：macOS 为内核分配的 utunN（须读取实际名做记录与路由）
        let iface = sync_dev
            .name()
            .map_err(|e| map_dev_io(&e, "读取 TUN 接口名失败"))?;
        let dev = Arc::new(
            AsyncDevice::new(sync_dev).map_err(|e| map_dev_io(&e, "TUN 设备异步化失败"))?,
        );

        // 路由：仅 mesh 网段指向本接口（不劫持默认路由；失败仅告警不中断）
        route_add(&iface, local_ip);

        // 状态文件先落盘（§8.4 残留治理）：pump 接线前即有凭据可被 cleanup_stale 治理
        let state = MeshState {
            pid: std::process::id(),
            mesh_id: mesh_id.to_string(),
            iface: iface.clone(),
            cidr: cidr.to_string(),
        };
        write_state(mesh_id, &state)?;

        // WG peers：本端私钥 + 对端公钥建状态机；虚拟 IP 建出站路由表
        let mut peers = HashMap::new();
        let mut routes = HashMap::new();
        for (i, (peer_id, pub_key)) in members.iter().enumerate() {
            // 自身不建隧道：本机流量走 loopback，不经过 TUN
            if peer_id == local_peer_id {
                continue;
            }
            let tunn = Tunn::new(
                // 无 PSK；keepalive/重握手由上层周期驱动（实验骨架未接定时器）
                boringtun::x25519::StaticSecret::from(*local_key),
                boringtun::x25519::PublicKey::from(*pub_key),
                None,
                None,
                i as u32,
                None,
            );
            let ip = crate::stable_ip(mesh_id, peer_id);
            routes.insert(ip, *pub_key);
            peers.insert(*pub_key, PeerEntry {
                tunn,
                endpoint: None,
            });
        }

        // UDP 承载 socket（随机端口）；from_std 需 runtime 上下文（前已校验）
        let udp = std::net::UdpSocket::bind(("0.0.0.0", 0))
            .map_err(|e| map_dev_io(&e, "WG UDP socket 绑定失败"))?;
        udp.set_nonblocking(true)
            .map_err(|e| map_dev_io(&e, "WG UDP socket 非阻塞设置失败"))?;
        let udp = Arc::new(
            tokio::net::UdpSocket::from_std(udp)
                .map_err(|e| map_dev_io(&e, "WG UDP socket 异步化失败"))?,
        );

        let inner = Arc::new(MeshInner {
            iface: iface.clone(),
            mesh_id: mesh_id.to_string(),
            local_ip,
            peers: Mutex::new(peers),
            routes: Arc::new(routes),
            tasks: Mutex::new(Vec::new()),
            torn_down: AtomicBool::new(false),
        });

        // pump 任务接线（§8.4）：出站 TUN→WG→UDP，入站 UDP→WG→TUN
        let handle = tokio::runtime::Handle::current();
        let tasks = [
            handle.spawn(pump_out(
                dev.clone(),
                udp.clone(),
                inner.routes.clone(),
                inner.clone(),
            )),
            handle.spawn(pump_in(dev, udp, inner.clone())),
        ];
        if let Ok(mut t) = inner.tasks.lock() {
            t.extend(tasks);
        }
        tracing::info!(
            iface = %inner.iface,
            local_ip = %inner.local_ip,
            mesh_id,
            peers = inner.routes.len(),
            "TUN mesh 设备面已启动（PF 6.10）"
        );
        Ok(Self { inner })
    }

    /// 实际 TUN 接口名（macOS 为内核分配的 utunN，§8.4）
    pub fn iface(&self) -> &str {
        &self.inner.iface
    }

    /// 本端在 mesh 网段内的虚拟 IP（stable_ip 规划值，§8.4）
    pub fn local_ip(&self) -> Ipv4Addr {
        self.inner.local_ip
    }

    /// 同步 best-effort 卸载（§8.4）：abort pump 任务、删 mesh 路由、删状态文件。
    /// TUN 接口随 pump 任务终止（AsyncDevice drop 关闭 fd）而消亡。
    pub fn teardown(self) {
        self.inner.cleanup();
    }
}

impl MeshInner {
    /// 共享卸载（teardown 与信号路径共用，幂等）：abort pump → 删路由 → 删状态文件
    fn cleanup(&self) {
        if self.torn_down.swap(true, Ordering::SeqCst) {
            return;
        }
        // abort pump 任务（间接 drop AsyncDevice/UdpSocket）；锁中毒视为不可恢复，跳过
        let tasks = self
            .tasks
            .lock()
            .map(|mut g| g.drain(..).collect::<Vec<_>>())
            .unwrap_or_default();
        for t in tasks {
            t.abort();
        }
        route_del(&self.iface);
        let path = state_path(&self.mesh_id);
        if let Err(e) = std::fs::remove_file(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(
                    error = %e,
                    path = %path.display(),
                    "TUN-006 状态文件删除失败（仅记录）"
                );
            }
        }
        tracing::info!(iface = %self.iface, mesh_id = %self.mesh_id, "TUN mesh 已卸载");
    }
}

/// 出站 pump：TUN 读 → 按虚拟 IP 查 peer → WG 封装 → UDP 发（§8.4）。
///
/// 持锁区只含同步的 encapsulate 调用与 endpoint 摘取，不跨 await，避免死锁；
/// 对端 endpoint 未知时包已入 WG 队列，待入站握手后随队列 flush 补发。
async fn pump_out(
    dev: Arc<AsyncDevice>,
    udp: Arc<tokio::net::UdpSocket>,
    routes: Arc<HashMap<Ipv4Addr, [u8; 32]>>,
    inner: Arc<MeshInner>,
) {
    let mut buf = vec![0u8; TUN_BUF_SIZE];
    let mut enc = vec![0u8; TUN_BUF_SIZE + WG_OVERHEAD];
    loop {
        let n = match dev.recv(&mut buf).await {
            Ok(n) if n > 0 => n,
            Ok(_) => continue,
            Err(e) => {
                tracing::warn!(error = %e, "TUN 读取失败（best-effort 继续）");
                continue;
            }
        };
        let Some(IpAddr::V4(dst)) = Tunn::dst_address(&buf[..n]) else {
            tracing::debug!("丢弃非 IPv4 mesh 包");
            continue;
        };
        let Some(key) = routes.get(&dst).copied() else {
            tracing::debug!(%dst, "目的虚拟 IP 非成员，丢弃");
            continue;
        };
        let send_to = {
            let mut peers = match inner.peers.lock() {
                Ok(p) => p,
                Err(_) => {
                    tracing::error!("peer 表锁中毒，出站 pump 退出");
                    return;
                }
            };
            let Some(entry) = peers.get_mut(&key) else {
                continue;
            };
            match entry.tunn.encapsulate(&buf[..n], &mut enc) {
                TunnResult::WriteToNetwork(pkt) => {
                    // endpoint 学习前暂缓发送（包已在 WG 队列，见模块头说明）
                    entry.endpoint.map(|ep| (pkt.len(), ep))
                }
                TunnResult::Err(e) => {
                    tracing::debug!(error = ?e, "WG 封装失败，丢弃");
                    None
                }
                // encapsulate 只产出网络包或错误；tunnel 写回仅出现在 decapsulate 侧
                TunnResult::Done | TunnResult::WriteToTunnelV4(..)
                | TunnResult::WriteToTunnelV6(..) => None,
            }
        };
        if let Some((len, ep)) = send_to {
            // UDP 发送失败 best-effort：丢包由 WG 会话层可靠性策略兜底（骨架）
            let _ = udp.send_to(&enc[..len], ep).await;
        }
    }
}

/// 入站 pump：UDP 收 → 逐 peer 尝试解封 → 明文 IP 包写回 TUN；
/// 解封成功的 peer 学习 endpoint（§8.4"被动等待对端先握手"模式）。
///
/// 握手包只有目标 peer 的私钥能解开，数据包按 receiver_idx 匹配需要额外索引，
/// 骨架统一逐 peer 尝试（成员规模为实验级，可接受）。
async fn pump_in(
    dev: Arc<AsyncDevice>,
    udp: Arc<tokio::net::UdpSocket>,
    inner: Arc<MeshInner>,
) {
    let mut buf = vec![0u8; TUN_BUF_SIZE];
    let mut dec = vec![0u8; TUN_BUF_SIZE];
    loop {
        let (n, src) = match udp.recv_from(&mut buf).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %e, "WG UDP 接收失败（best-effort 继续）");
                continue;
            }
        };
        // 收集结果，TUN 写与 UDP 回发均在锁外 await（短临界区约束）
        let mut to_tun: Vec<Vec<u8>> = Vec::new();
        let mut to_net: Vec<(Vec<u8>, SocketAddr)> = Vec::new();
        {
            let mut peers = match inner.peers.lock() {
                Ok(p) => p,
                Err(_) => {
                    tracing::error!("peer 表锁中毒，入站 pump 退出");
                    return;
                }
            };
            for entry in peers.values_mut() {
                let first = entry
                    .tunn
                    .decapsulate(Some(src.ip()), &buf[..n], &mut dec);
                // 空数据包调用触发队列 flush（boringtun send_queued_packet 约定；
                // flush 仅产出网络包，隧道写回只来自首个解封结果，故 tun 无需 mut）
                let (learned, mut net, tun) = match first {
                    TunnResult::Err(_) => continue,
                    TunnResult::WriteToNetwork(p) => (true, vec![p.to_vec()], Vec::new()),
                    TunnResult::WriteToTunnelV4(p, _) => (true, Vec::new(), vec![p.to_vec()]),
                    TunnResult::WriteToTunnelV6(p, _) => (true, Vec::new(), vec![p.to_vec()]),
                    TunnResult::Done => (true, Vec::new(), Vec::new()),
                };
                for _ in 0..FLUSH_ROUNDS {
                    match entry.tunn.decapsulate(Some(src.ip()), &[], &mut dec) {
                        TunnResult::WriteToNetwork(p) => net.push(p.to_vec()),
                        _ => break,
                    }
                }
                if learned {
                    entry.endpoint = Some(src);
                }
                to_net.extend(net.into_iter().map(|p| (p, src)));
                to_tun.extend(tun);
            }
        }
        for pkt in to_tun {
            // TUN 写失败 best-effort：包已解密，丢失仅影响本次投递（骨架）
            let _ = dev.send(&pkt).await;
        }
        for (pkt, ep) in to_net {
            let _ = udp.send_to(&pkt, ep).await;
        }
    }
}

/// 信号卸载等待：ctrl_c 与 unix SIGTERM 任一触发即返回（§8.4；CLI 等内嵌调用方共用）
#[cfg(unix)]
pub async fn wait_termination() {
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(mut term) => {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {},
                _ = term.recv() => {},
            }
        }
        Err(e) => {
            // 信号掩码受限等场景：降级为仅 ctrl_c，卸载路径不中断
            tracing::warn!(error = %e, "SIGTERM 挂接失败，仅依赖 ctrl_c 卸载");
            let _ = tokio::signal::ctrl_c().await;
        }
    }
}

/// 信号卸载等待：非 unix 平台仅 ctrl_c（§8.4；CLI 等内嵌调用方共用）
#[cfg(not(unix))]
pub async fn wait_termination() {
    let _ = tokio::signal::ctrl_c().await;
}

/// 信号卸载（§8.4）：任一终止信号触发即执行共享清理（幂等，可与 teardown 并发）。
/// 必须在 tokio runtime 上下文中调用。
pub fn spawn_signal_teardown(mesh: Arc<TunMesh>) {
    tokio::spawn(async move {
        wait_termination().await;
        tracing::info!("收到退出信号，执行 TUN mesh 卸载（PF 6.10 信号卸载）");
        mesh.inner.cleanup();
    });
}

/// best-effort 执行外部命令：成功/失败仅记日志，不 panic、不阻塞清理流程
fn run_quiet(cmd: &mut Command, what: &str) {
    match cmd.output() {
        Ok(out) if out.status.success() => {
            tracing::debug!(what, "命令执行成功");
        }
        Ok(out) => {
            tracing::warn!(
                what,
                stderr = %String::from_utf8_lossy(&out.stderr).trim(),
                "命令执行失败（best-effort 忽略）"
            );
        }
        Err(e) => {
            tracing::warn!(what, error = %e, "命令启动失败（best-effort 忽略）");
        }
    }
}

/// 添加 mesh 路由：仅 10.66.0.0/24 指向本接口（PF 6.10，不劫持默认路由）。
/// tun-rs 未暴露公开路由 API，按平台 shell 命令 best-effort。
fn route_add(iface: &str, local_ip: Ipv4Addr) {
    #[cfg(target_os = "linux")]
    run_quiet(
        Command::new("ip").args(["route", "add", MESH_CIDR, "dev", iface]),
        "添加 mesh 路由",
    );
    #[cfg(target_os = "macos")]
    run_quiet(
        Command::new("route").args(["add", "-net", MESH_CIDR, "-interface", iface]),
        "添加 mesh 路由",
    );
    #[cfg(target_os = "windows")]
    run_quiet(
        Command::new("netsh").args([
            "interface",
            "ip",
            "add",
            "route",
            MESH_CIDR,
            iface,
            &local_ip.to_string(),
        ]),
        "添加 mesh 路由",
    );
    // local_ip 仅 Windows netsh 需要（作为路由网关）；其余平台消除 unused 告警
    #[cfg(not(target_os = "windows"))]
    let _ = local_ip;
}

/// 删除 mesh 路由（teardown/残留治理共用，best-effort）
fn route_del(iface: &str) {
    #[cfg(target_os = "linux")]
    run_quiet(
        Command::new("ip").args(["route", "del", MESH_CIDR, "dev", iface]),
        "删除 mesh 路由",
    );
    #[cfg(target_os = "macos")]
    run_quiet(
        Command::new("route").args(["delete", "-net", MESH_CIDR, "-interface", iface]),
        "删除 mesh 路由",
    );
    #[cfg(target_os = "windows")]
    run_quiet(
        Command::new("netsh").args(["interface", "ip", "delete", "route", MESH_CIDR, iface]),
        "删除 mesh 路由",
    );
}

/// 死属主接口清理：Linux 需显式删 TUN 设备；macOS utun / Windows wintun 随
/// 属主进程 fd 关闭由内核自动销毁，无需命令（平台事实）
#[cfg(target_os = "linux")]
fn iface_remove(iface: &str) {
    run_quiet(
        Command::new("ip").args(["link", "del", iface]),
        "删除残留 TUN 接口",
    );
}

/// 非 Linux 平台无接口清理命令（见 [`iface_remove`] 注释）
#[cfg(not(target_os = "linux"))]
fn iface_remove(_iface: &str) {}

/// 进程存活探测（§8.4 best-effort 口径）
#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    use std::process::Stdio;
    // kill -0 只探测信号可达性、不投递；非 0 退出码（含无权限 EPERM）一律视为已死。
    // 状态文件 pid 均由本 crate 写入，同属主场景下可接受。
    // 输出重定向至 null：/bin/kill 对非法 pid 的报错仅是探测结果，无需进用户视野
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// 进程存活探测（Windows 无 kill -0，tasklist 过滤查询 best-effort）
#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
        .unwrap_or(false)
}

/// 状态文件目录：系统临时目录下 fabric-tun（§8.4）
fn state_dir() -> PathBuf {
    std::env::temp_dir().join(STATE_DIR_NAME)
}

/// 状态文件路径：blake3(mesh_id) 十六进制前 16 字符 + ".state"（§8.4）
fn state_path(mesh_id: &str) -> PathBuf {
    let hex = blake3::hash(mesh_id.as_bytes()).to_hex();
    state_dir().join(format!("{}.state", &hex.as_str()[..16]))
}

/// 写状态文件（§8.4 残留治理凭据，TUN-006 口径）
fn write_state(mesh_id: &str, state: &MeshState) -> Result<(), FabricTunError> {
    std::fs::create_dir_all(state_dir()).map_err(|e| {
        FabricTunError::Residual(format!("TUN-006 状态文件目录创建失败：{e}"))
    })?;
    let json = serde_json::to_string(state)
        .map_err(|e| FabricTunError::Residual(format!("TUN-006 状态文件序列化失败：{e}")))?;
    std::fs::write(state_path(mesh_id), json)
        .map_err(|e| FabricTunError::Residual(format!("TUN-006 状态文件写入失败：{e}")))?;
    Ok(())
}

/// 残留治理（§8.4）：扫描状态目录，属主已退出的 mesh 记 best-effort 清理
/// （路由/接口 shell 命令，失败仅告警）并删除其状态文件；属主存活则保留。
/// 返回清理条数；目录不存在视为无残留。
pub fn cleanup_stale() -> Result<usize, FabricTunError> {
    let dir = state_dir();
    if !dir.is_dir() {
        return Ok(0);
    }
    let entries =
        std::fs::read_dir(&dir).map_err(|e| FabricTunError::Residual(format!(
            "TUN-006 状态目录扫描失败：{e}"
        )))?;
    let mut cleaned = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        // MSRV 1.80：不用 is_none_or（1.82+）；无扩展名或非 .state 的文件一律跳过
        if path.extension().map_or(true, |ext| ext != "state") {
            continue;
        }
        let state = match std::fs::read_to_string(&path)
            .ok()
            .and_then(|c| serde_json::from_str::<MeshState>(&c).ok())
        {
            Some(s) => s,
            None => {
                // 损坏/半写的状态文件同样属残留：删除并计数
                tracing::warn!(path = %path.display(), "状态文件损坏，按残留清理");
                let _ = std::fs::remove_file(&path);
                cleaned += 1;
                continue;
            }
        };
        if process_alive(state.pid) {
            continue;
        }
        tracing::info!(
            pid = state.pid,
            iface = %state.iface,
            mesh_id = %state.mesh_id,
            "发现属主已退出的残留 mesh 状态，执行 best-effort 清理"
        );
        route_del(&state.iface);
        iface_remove(&state.iface);
        let _ = std::fs::remove_file(&path);
        cleaned += 1;
    }
    Ok(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试专用 mesh_id（各用例唯一，避免并行测试共用状态文件相互干扰）
    const MESH_ROUNDTRIP: &str = "tun-test-roundtrip";
    const MESH_DEAD: &str = "tun-test-dead-pid";
    const MESH_ALIVE: &str = "tun-test-alive-pid";

    /// 状态文件写入/读取 roundtrip：字段原样还原（§8.4 残留治理凭据）
    #[test]
    fn state_roundtrip() {
        let state = MeshState {
            pid: std::process::id(),
            mesh_id: MESH_ROUNDTRIP.to_string(),
            iface: "utun42".to_string(),
            cidr: MESH_CIDR.to_string(),
        };
        write_state(MESH_ROUNDTRIP, &state).expect("状态文件写入应成功");
        let raw = std::fs::read_to_string(state_path(MESH_ROUNDTRIP)).expect("读取应成功");
        let parsed: MeshState = serde_json::from_str(&raw).expect("反序列化应成功");
        assert_eq!(parsed, state, "状态文件内容应原样还原");
        std::fs::remove_file(state_path(MESH_ROUNDTRIP)).expect("清理测试文件");
    }

    /// 死 pid 的状态文件应被 cleanup_stale 删除（pid 4000000000 超出进程号范围，
    /// kill -0 必失败；断言只针对状态文件增删，不涉及真实接口操作）
    #[test]
    fn cleanup_stale_removes_dead_pid() {
        let dead = MeshState {
            pid: 4_000_000_000,
            mesh_id: MESH_DEAD.to_string(),
            iface: "utun41".to_string(),
            cidr: MESH_CIDR.to_string(),
        };
        write_state(MESH_DEAD, &dead).expect("状态文件写入应成功");
        // 并行测试可能已代为清理，故仅断言文件最终不存在
        let _ = cleanup_stale();
        assert!(
            !state_path(MESH_DEAD).exists(),
            "死属主状态文件应被清理"
        );
    }

    /// 存活 pid（本进程）的状态文件应被 cleanup_stale 保留
    #[test]
    fn cleanup_stale_keeps_alive_pid() {
        let alive = MeshState {
            pid: std::process::id(),
            mesh_id: MESH_ALIVE.to_string(),
            iface: "utun40".to_string(),
            cidr: MESH_CIDR.to_string(),
        };
        write_state(MESH_ALIVE, &alive).expect("状态文件写入应成功");
        let _ = cleanup_stale();
        assert!(
            state_path(MESH_ALIVE).exists(),
            "存活属主状态文件应保留"
        );
        std::fs::remove_file(state_path(MESH_ALIVE)).expect("清理测试文件");
    }

    /// 网段校验（TUN-003）：非 10.66.0.0/24 直接拒绝，且校验先于一切副作用
    #[test]
    fn invalid_cidr_rejected() {
        // TunMesh 未实现 Debug（boringtun Tunn 无 Debug），用 match 提取错误
        let err = match TunMesh::new(&[0u8; 32], "self", "tun-test-cidr", "10.0.0.0/8", &[]) {
            Err(e) => e,
            Ok(_) => panic!("非法网段应拒绝"),
        };
        assert!(
            err.to_string().starts_with("TUN-003"),
            "错误段位应为 TUN-003，实际：{err}"
        );
    }
}
