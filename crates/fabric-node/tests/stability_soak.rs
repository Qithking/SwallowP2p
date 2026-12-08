//! 稳定性测试面扩展之四：短时 soak 回环版（#[ignore] 长测试，手动触发）。
//!
//! 覆盖目标：30s 持续 echo 会话建/拆回环下，内存（RSS）增长有界、打开句柄数不泄漏、
//! 会话/连接水位归位。跨机/实机长时 soak 见 .work/待办计划.md（回环前置已完成，实机部分保留）。
//!
//! 触发方式：cargo test -p fabric-node --test stability_soak -- --ignored
//! 口径同 stability_churn：临时目录隔离 + 63000 段端口散列；CLOSE 收尾防空闲超时挂死。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fabric_convert::prelude::*;
use fabric_node::{AuthConfig, FabricNode, NodeConfig, TokenStore};
use futures::{SinkExt, StreamExt};

const ECHO_PROTO: &str = "/peercap/echo/1.0.0";
const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
const STEP_TIMEOUT: Duration = Duration::from_secs(10);
/// soak 时长
const SOAK_DURATION: Duration = Duration::from_secs(30);
/// RSS 增长上限（回环负载不应显著增长；余量容忍 allocator 碎片）
const RSS_GROWTH_LIMIT_KB: u64 = 64 * 1024;
/// fd 泄漏余量（会话句柄随 CLOSE 释放；偶发瞬时 fd 允许少量波动）
const FD_LEAK_TOLERANCE: usize = 16;

/// 测试进程 tracing 初始化（一次；RUST_LOG 控制级别）
static LOG_INIT: std::sync::Once = std::sync::Once::new();
fn init_test_log() {
    LOG_INIT.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .try_init();
    });
}

static PORT_SEQ: AtomicU16 = AtomicU16::new(0);

fn next_base() -> u16 {
    let base = 63000u16 + ((std::process::id() % 200) as u16) * 8;
    base + PORT_SEQ.fetch_add(4, Ordering::Relaxed)
}

struct AllowAll;

impl Gate for AllowAll {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Allow
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fabric-stab-soak-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

fn node_cfg(dir: &std::path::Path, tag: &str, quic: u16, tcp: u16) -> NodeConfig {
    NodeConfig {
        quic_port: quic,
        tcp_port: tcp,
        mdns: false,
        dht: false,
        key_file: Some(dir.join(format!("{tag}.key"))),
        allow_file: Some(dir.join(format!("{tag}-allow.toml"))),
        auth: AuthConfig { tokens_file: Some(dir.join(format!("{tag}-tokens.toml"))) },
        ..NodeConfig::default()
    }
}

async fn wait_listen(node: &FabricNode) -> String {
    for _ in 0..150 {
        if let Some(addr) = node.state().listen_addrs.first() {
            return addr.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("节点监听未就绪（wait_listen 超时）");
}

/// 本进程 RSS（KB）：原生采样优先（ps 口径在部分沙箱环境恒报 0，仅兜底）。
/// 仅 macos/linux：Windows 无 ps 与 /proc，恒 0——soak 断言按 0 增长自然通过（fd 同理 unwrap_or(0)）
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rss_kb() -> u64 {
    let native = rss_kb_native();
    if native > 0 {
        return native;
    }
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps 调用失败");
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or(0)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn rss_kb() -> u64 {
    0
}

/// macOS：mach task_info 采样 RSS；Linux：/proc/self/statm 常驻页数换算；其它平台返回 0 走 ps 兜底
/// （libc 的 mach 系列标 deprecated 建议 mach2 crate；测试专用采样不值得引入新依赖，allow 收口）
#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn rss_kb_native() -> u64 {
    use std::mem;
    unsafe {
        let mut info: libc::mach_task_basic_info_data_t = mem::zeroed();
        let mut count = libc::MACH_TASK_BASIC_INFO_COUNT;
        let kr = libc::task_info(
            libc::mach_task_self(),
            libc::MACH_TASK_BASIC_INFO,
            &mut info as *mut _ as libc::task_info_t,
            &mut count,
        );
        if kr == libc::KERN_SUCCESS {
            (info.resident_size / 1024) as u64
        } else {
            0
        }
    }
}

#[cfg(target_os = "linux")]
fn rss_kb_native() -> u64 {
    let raw = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    let pages = raw
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let page_kb = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64 / 1024;
    pages * page_kb.max(1)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn rss_kb_native() -> u64 {
    0
}

/// 本进程打开句柄数（macOS /dev/fd 与 Linux /proc/self/fd 同构 read_dir 口径）
fn open_fd_count() -> usize {
    #[cfg(target_os = "macos")]
    let dir = "/dev/fd";
    #[cfg(not(target_os = "macos"))]
    let dir = "/proc/self/fd";
    std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0)
}

/// 单轮 soak 会话：open → DATA(序号) 回显校验 → CLOSE → 收尾（CLOSE 应答帧 / EOF 均合法）。
/// EchoConverter 收 CLOSE 会回 CLOSE 应答帧再 EOF（runtime.rs Close 分支）。
async fn soak_round(b: &FabricNode, dial_addr: &str, round: usize) {
    let mut io = b.open_stream(dial_addr, ECHO_PROTO, DIAL_TIMEOUT).await.expect("子流建立");
    let msg = format!("soak-{round}");
    io.send(Frame::data(msg.clone().into_bytes()).expect("data 帧"))
        .await
        .expect("DATA 发送失败");
    let echo = tokio::time::timeout(STEP_TIMEOUT, io.next())
        .await
        .expect("回显等待超时（管线死锁）")
        .expect("读侧提前 EOF")
        .expect("读帧失败");
    assert_eq!(echo.kind, FrameKind::Data, "第 {round} 轮应收 DATA 回显");
    assert_eq!(echo.payload.as_ref(), msg.as_bytes(), "回显内容须与发送一致");
    io.send(Frame::close("soak round done").expect("close 帧")).await.expect("CLOSE 发送失败");
    let end = tokio::time::timeout(STEP_TIMEOUT, io.next()).await.expect("收尾超时");
    if let Some(Ok(f)) = end {
        assert_ne!(f.kind, FrameKind::Data, "CLOSE 后不应再收 DATA，实际 {f:?}");
    }
}

/// 等待会话表归零（无泄漏证据）；5s 窗口
async fn wait_sessions_drain(node: &FabricNode) {
    for _ in 0..50 {
        if node.state().sessions_active == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("会话未归零（sessions_active={}，疑似会话泄漏）", node.state().sessions_active);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "长测试（约 30s）：cargo test -p fabric-node --test stability_soak -- --ignored 手动触发"]
async fn echo_soak_loopback_memory_and_handle_stable() {
    init_test_log();
    let dir = temp_dir("main");
    let base = next_base();
    let plaintext = {
        let mut tokens = TokenStore::load(&dir.join("a-tokens.toml")).expect("token 库加载");
        let (_rec, pt) = tokens.create("soak-it", false, 3600, None).expect("签发口令");
        pt
    };
    let (b, a, dial_addr) = {
        // B（消费端）无 Gate 无注册；A（提供端）AllowAll（echo 由 FabricNode::new 自动补注册）
        let (b, _ev) =
            FabricNode::new(node_cfg(&dir, "b", 0, 0), None, Registry::new()).expect("B 创建失败");
        let (a, _ev) =
            FabricNode::new(node_cfg(&dir, "a", base, base + 1), Some(Arc::new(AllowAll)), Registry::new())
                .expect("A 创建失败");
        let a_addr = wait_listen(&a).await;
        let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
        let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
        b.add_credential(&a_short, &dial_addr, &plaintext, "soak-a");
        b.dial(&dial_addr).await.expect("B 拨号失败");
        b.wait_connected(&a.peer_id(), DIAL_TIMEOUT).await.expect("连接未建立");
        b.wait_verified(&a.peer_id(), DIAL_TIMEOUT).await.expect("口令验证失败");
        (b, a, dial_addr)
    };

    let rss_start = rss_kb();
    let fd_start = open_fd_count();
    let deadline = Instant::now() + SOAK_DURATION;
    let mut rounds = 0usize;
    let mut rss_peak = rss_start;

    // 持续回环：按 deadline 循环（轮数不预设），每轮完整 open/回显/CLOSE 生命周期
    while Instant::now() < deadline {
        soak_round(&b, &dial_addr, rounds + 1).await;
        rounds += 1;
        if rounds % 50 == 0 {
            let r = rss_kb();
            rss_peak = rss_peak.max(r);
            tracing::debug!(rounds, rss_kb = r, "soak 进行中");
        }
    }

    let rss_end = rss_kb();
    let fd_end = open_fd_count();
    let rss_growth = rss_end.saturating_sub(rss_start);

    // 水位归位：会话归零 + 连接回 1（幂等拨号单连接）
    wait_sessions_drain(&a).await;
    wait_sessions_drain(&b).await;
    assert_eq!(b.state().connections_active, 1, "soak 后消费端连接须回 1");
    assert_eq!(a.state().connections_active, 1, "soak 后提供端连接须回 1");

    // 资源平稳：RSS 增长有界 + fd 不泄漏 + soak 后仍可建会话
    assert!(
        rss_growth <= RSS_GROWTH_LIMIT_KB,
        "RSS 增长超界：start={rss_start}KB end={rss_end}KB peak={rss_peak}KB 增长={rss_growth}KB（上限 {RSS_GROWTH_LIMIT_KB}KB）"
    );
    assert!(
        fd_end <= fd_start + FD_LEAK_TOLERANCE,
        "打开句柄疑似泄漏：start={fd_start} end={fd_end}（余量 {FD_LEAK_TOLERANCE}）"
    );
    soak_round(&b, &dial_addr, rounds + 1).await; // 压力后健康

    tracing::info!(
        rounds,
        rss_start_kb = rss_start,
        rss_end_kb = rss_end,
        rss_peak_kb = rss_peak,
        fd_start,
        fd_end,
        "soak 完成"
    );
    b.shutdown().await.expect("B 关闭失败");
    a.shutdown().await.expect("A 关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
}
