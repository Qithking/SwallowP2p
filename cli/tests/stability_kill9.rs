//! 稳定性测试面扩展之二：kill -9 恢复（AC-M4-06 回环前置增量）。
//!
//! 场景：提供端 A 在测试进程内；消费端 B 为真实 `fabric serve` 子进程（[[tunnel]] 自动建链）。
//! 流程：建链验证 → kill -9 B（SIGKILL 硬杀，无优雅挥手）→ A 侧断连感知（TCP RST 路径）
//! → 重启 B（同身份密钥）→ 自动重拨 + tunnel 恢复 → 回显验证。
//! 实机部分（断电/TUN 自检/租约续期）见 .work/待办计划.md AC-M4-06 保留条目。
//!
//! 口径：临时目录隔离（HOME 指向临时目录防 ~/.fabric 污染）+ 端口散列偏移（61000 段）。

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fabric_convert::prelude::*;
use fabric_node::{AuthConfig, FabricNode, NodeConfig, NodeEvent, TokenStore};
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TCP_PROTO: &str = "/peercap/tcp/1.0.0";
const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
/// B serve 启动/tunnel 就绪轮询窗口（workspace 并行下子进程冷启动受 CPU 竞争影响，留足裕量）
const READY_TIMEOUT: Duration = Duration::from_secs(45);
/// 单次探测（连接+回显往返）超时；探测失败继续轮询
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// kill -9 后 A 侧断连感知窗口（TCP RST 即时，留裕量）
const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(15);

static PORT_SEQ: AtomicU16 = AtomicU16::new(0);

fn next_base() -> u16 {
    let base = 61000u16 + ((std::process::id() % 200) as u16) * 8;
    base + PORT_SEQ.fetch_add(6, Ordering::Relaxed)
}

struct AllowAll;

impl Gate for AllowAll {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Allow
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fabric-stab-kill9-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

/// 本机 TCP echo 上游：原样回显，返回监听端口
async fn spawn_echo_upstream() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("echo 上游绑定失败");
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => break,
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                loop {
                    match sock.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if sock.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
    port
}

/// A 侧 TCP 监听地址（kill -9 依赖 TCP 内核 RST 立即感知，不用 QUIC）
async fn a_tcp_addr(a: &FabricNode) -> String {
    for _ in 0..150 {
        if let Some(addr) = a.state().listen_addrs.iter().find(|x| x.contains("/tcp/")) {
            return addr.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("A 节点无 TCP 监听地址");
}

/// spawn fabric serve 子进程（HOME 隔离到临时目录）
fn spawn_serve(bin: &str, config: &std::path::Path, home: &std::path::Path) -> Child {
    Command::new(bin)
        .args(["serve", "--config", &config.to_string_lossy()])
        .env("HOME", home)
        .env("RUST_LOG", "warn")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("fabric serve 子进程拉起失败")
}

/// 轮询 B 的 tunnel 镜像端口：单连接发送 → 循环读满回显 → 全链路通视为就绪。
/// 探测整体受 PROBE_TIMEOUT 约束（readable 挂死/半包不拖垮轮询节奏）。
async fn wait_tunnel_ready(port: u16, payload: &str) -> bool {
    let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
    while tokio::time::Instant::now() < deadline {
        let probe = async {
            let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok()?;
            s.set_nodelay(true).ok();
            s.write_all(payload.as_bytes()).await.ok()?;
            let want = payload.as_bytes();
            let mut got = Vec::with_capacity(want.len());
            while got.len() < want.len() {
                let mut buf = [0u8; 256];
                // readable 无数据且对端不回时可能挂住：单步读受 PROBE_TIMEOUT 约束（超时错误忽略，try_read 处理）
                let _ = tokio::time::timeout(PROBE_TIMEOUT, s.readable()).await;
                match s.try_read(&mut buf) {
                    Ok(0) | Err(_) => return None::<()>, // EOF / RST
                    Ok(n) => got.extend_from_slice(&buf[..n]),
                }
            }
            if got[..want.len()] == *want {
                Some(())
            } else {
                None
            }
        };
        if tokio::time::timeout(PROBE_TIMEOUT, probe).await == Ok(Some(())) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    false
}

/// 收集事件流中等待指定事件（带超时）；返回 true 表示等到
async fn wait_event(
    events: &mut tokio::sync::mpsc::Receiver<NodeEvent>,
    want: &str,
    timeout: Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return false;
        }
        match tokio::time::timeout(deadline - now, events.recv()).await {
            Ok(Some(NodeEvent::PeerConnected(p))) if want == "connect" => {
                tracing::debug!(%p, "对端连入");
                return true;
            }
            Ok(Some(NodeEvent::PeerDisconnected(p))) if want == "disconnect" => {
                tracing::debug!(%p, "对端断连");
                return true;
            }
            Ok(Some(_)) => continue,
            Ok(None) | Err(_) => return false,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kill9_child_serve_recovers_after_restart() {
    let dir = temp_dir("child");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).expect("创建 HOME 失败");
    let base = next_base();
    let bin = env!("CARGO_BIN_EXE_fabric");

    // --- A 侧装配（测试进程内）：TcpForward + AllowAll + echo 上游 + 口令签发 ---
    let echo_port = spawn_echo_upstream().await;
    let a_tokens = dir.join("a-tokens.toml");
    let mut tokens = TokenStore::load(&a_tokens).expect("A token 库加载");
    let (_rec, plaintext) = tokens.create("kill9-it", false, 3600, None).expect("签发口令");
    drop(tokens);

    let a_cfg = NodeConfig {
        quic_port: base,
        tcp_port: base + 1,
        mdns: false,
        dht: false,
        key_file: Some(dir.join("a.key")),
        allow_file: Some(dir.join("a-allow.toml")),
        auth: AuthConfig { tokens_file: Some(a_tokens.clone()) },
        ipc_sock: Some(dir.join("a-ipc.sock")),
        ..NodeConfig::default()
    };
    let mut reg = Registry::new();
    reg.register(Arc::new(TcpForward::default())).expect("tcp 转换器注册失败");
    let (a, mut a_events) = FabricNode::new(a_cfg, Some(Arc::new(AllowAll)), reg).expect("A 节点创建失败");
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    let tcp_addr = a_tcp_addr(&a).await;
    let dial_addr = format!("{tcp_addr}/p2p/{}", a.peer_id());

    // --- B 侧 fabric.toml（[[peer]] 目标表 + [[tunnel]] 自动建链）---
    let b_mirror_port = base + 5;
    let b_config = dir.join("b-fabric.toml");
    let b_key = dir.join("b.key");
    let toml_text = format!(
        "[identity]\nkey_file = \"{}\"\n\n\
         [listen]\nquic_port = {}\ntcp_port = {}\n\n\
         [discovery]\nmdns = false\n\n\
         [auth]\ntokens_file = \"{}\"\n\n\
         [[peer]]\nid = \"{}\"\naddr = \"{}\"\ntoken = \"{}\"\nname = \"kill9-a\"\n\n\
         [[tunnel]]\nlocal_port = {}\nvia = \"{}\"\nproto = \"tcp\"\ntarget = \"127.0.0.1:{}\"\naddr = \"{}\"\n",
        b_key.display(),
        base + 3,
        base + 4,
        dir.join("b-tokens.toml").display(),
        a_short,
        dial_addr,
        plaintext,
        b_mirror_port,
        a.peer_id(),
        echo_port,
        dial_addr,
    );
    std::fs::write(&b_config, &toml_text).expect("B 配置写入失败");

    // --- 首次拉起 B：等 tunnel 镜像就绪（回显全链路通）---
    let mut child1 = spawn_serve(bin, &b_config, &home);
    assert!(
        wait_tunnel_ready(b_mirror_port, "before-kill").await,
        "B serve 首次拉起后 tunnel 未就绪（45s 窗口）"
    );
    assert!(
        wait_event(&mut a_events, "connect", READY_TIMEOUT).await,
        "A 侧应观测 B 首次连入"
    );

    // --- kill -9：SIGKILL 硬杀（无优雅挥手，与断电语义等价）---
    child1.kill().expect("SIGKILL 发送失败");
    let _ = child1.wait();
    assert!(
        wait_event(&mut a_events, "disconnect", DISCONNECT_TIMEOUT).await,
        "kill -9 后 A 侧应在 {}s 内感知对端消失（TCP RST 路径）",
        DISCONNECT_TIMEOUT.as_secs()
    );

    // --- 重启 B（同身份密钥 + 同口令）：自动重拨 + tunnel 恢复 ---
    let mut child2 = spawn_serve(bin, &b_config, &home);
    assert!(
        wait_tunnel_ready(b_mirror_port, "after-restart").await,
        "B 重启后 tunnel 未恢复（45s 窗口）"
    );
    assert!(
        wait_event(&mut a_events, "connect", READY_TIMEOUT).await,
        "A 侧应观测 B 重启后重新连入"
    );

    // --- 清理 ---
    let _ = child2.kill();
    let _ = child2.wait();
    let _ = a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// 进程内硬断补充口径：B 节点 shutdown（对端视角）后 A 感知断连，
/// B 重建节点（同密钥）重拨恢复验证——覆盖无法拉子进程环境下的最小回环。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_process_hard_reset_recovers() {
    let dir = temp_dir("inproc");
    let base = next_base();

    let a_cfg = NodeConfig {
        quic_port: base,
        tcp_port: base + 1,
        mdns: false,
        dht: false,
        key_file: Some(dir.join("a.key")),
        allow_file: Some(dir.join("a-allow.toml")),
        auth: AuthConfig { tokens_file: Some(dir.join("a-tokens.toml")) },
        ipc_sock: Some(dir.join("a-ipc.sock")),
        ..NodeConfig::default()
    };
    let mut reg = Registry::new();
    reg.register(Arc::new(TcpForward::default())).expect("tcp 转换器注册失败");
    let (a, mut a_events) = FabricNode::new(a_cfg, Some(Arc::new(AllowAll)), reg).expect("A 节点创建失败");
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    let tcp_addr = a_tcp_addr(&a).await;
    let dial_addr = format!("{tcp_addr}/p2p/{}", a.peer_id());

    let plaintext = {
        let mut tokens = TokenStore::load(&dir.join("a-tokens.toml")).expect("token 库加载");
        let (_rec, pt) = tokens.create("kill9-it2", false, 3600, None).expect("签发口令");
        pt
    };
    let b_key_path = dir.join("b.key");

    // --- 首建 B（同口径身份持久化），建链 + 验证 + 一轮会话 ---
    let (b1, _ev1) = FabricNode::new(
        NodeConfig {
            quic_port: 0,
            tcp_port: 0,
            mdns: false,
            dht: false,
            key_file: Some(b_key_path.clone()),
            allow_file: Some(dir.join("b-allow.toml")),
            auth: AuthConfig { tokens_file: Some(dir.join("b-tokens.toml")) },
            ..NodeConfig::default()
        },
        None,
        Registry::new(),
    )
    .expect("B1 节点创建失败");
    b1.add_credential(&a_short, &dial_addr, &plaintext, "kill9-a");
    b1.dial(&dial_addr).await.expect("B1 拨号失败");
    b1.wait_verified(&a.peer_id(), DIAL_TIMEOUT).await.expect("B1 口令验证失败");
    let mut io = b1.open_stream(&dial_addr, TCP_PROTO, DIAL_TIMEOUT).await.expect("B1 子流建立失败");
    io.send(Frame::close("done").expect("close 帧构造")).await.expect("B1 CLOSE 发送失败");
    let _ = tokio::time::timeout(DIAL_TIMEOUT, io.next()).await;
    drop(io);

    // --- 硬断：shutdown B1（连接死亡；A 侧应感知）---
    b1.shutdown().await.expect("B1 关闭失败");
    drop(b1);
    assert!(
        wait_event(&mut a_events, "disconnect", DISCONNECT_TIMEOUT).await,
        "硬断后 A 侧应感知对端消失"
    );

    // --- 重建 B2（同密钥同口令）重拨恢复 ---
    let (b2, _ev2) = FabricNode::new(
        NodeConfig {
            quic_port: 0,
            tcp_port: 0,
            mdns: false,
            dht: false,
            key_file: Some(b_key_path),
            allow_file: Some(dir.join("b2-allow.toml")),
            auth: AuthConfig { tokens_file: Some(dir.join("b2-tokens.toml")) },
            ..NodeConfig::default()
        },
        None,
        Registry::new(),
    )
    .expect("B2 节点创建失败");
    b2.add_credential(&a_short, &dial_addr, &plaintext, "kill9-a");
    b2.dial(&dial_addr).await.expect("B2 重拨失败");
    b2.wait_verified(&a.peer_id(), DIAL_TIMEOUT).await.expect("B2 口令验证失败");
    assert!(
        wait_event(&mut a_events, "connect", READY_TIMEOUT).await,
        "A 侧应观测 B 重连"
    );

    // 恢复后可再建会话
    let mut io2 = b2.open_stream(&dial_addr, TCP_PROTO, DIAL_TIMEOUT).await.expect("B2 子流建立失败");
    io2.send(Frame::close("done").expect("close 帧构造")).await.expect("B2 CLOSE 发送失败");
    let _ = tokio::time::timeout(DIAL_TIMEOUT, io2.next()).await;

    let _ = b2.shutdown().await;
    let _ = a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
