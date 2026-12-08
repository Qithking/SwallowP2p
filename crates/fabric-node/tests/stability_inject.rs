//! 稳定性测试面扩展之三：协议时序异常注入（已认证对端视角的线上协议层压力）。
//!
//! 覆盖目标：非法/乱序/洪泛帧序列下提供端不死锁、不崩溃，注入后健康探针恢复成功。
//! 口径注记：帧边界级垃圾字节（codec 崩坏）不可经 SessionIo 注入（该面由
//! fabric-convert FrameCodec fuzz 覆盖，见执行文档 50 条 fuzz smoke 0 crash）。
//! 回环前置增量（跨机/实机场景见 .work/待办计划.md）。
//!
//! 口径同 stability_churn：临时目录隔离 + 62000 段端口散列；CLOSE 收尾防空闲超时挂死。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fabric_convert::prelude::*;
use fabric_node::{AuthConfig, FabricNode, NodeConfig, TokenStore};
use futures::{SinkExt, StreamExt};

const ECHO_PROTO: &str = "/peercap/echo/1.0.0";
const TCP_PROTO: &str = "/peercap/tcp/1.0.0";
const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
const STEP_TIMEOUT: Duration = Duration::from_secs(10);
/// 健康探针重试（注入触发断连治理后，B 侧幂等重拨恢复窗口）
const PROBE_TRIES: usize = 4;
/// 洪泛帧数（512 帧 × 1KB = 512KB 回环压力）
const FLOOD_FRAMES: usize = 512;

static PORT_SEQ: AtomicU16 = AtomicU16::new(0);

fn next_base() -> u16 {
    let base = 62000u16 + ((std::process::id() % 200) as u16) * 8;
    base + PORT_SEQ.fetch_add(4, Ordering::Relaxed)
}

struct AllowAll;

impl Gate for AllowAll {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Allow
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fabric-stab-inject-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

/// 统一错误转 String（探针 attempt 闭包 ? 链用；FrameError/FabricError/Elapsed 均 Display）
fn es<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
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

/// echo 健康探针：open → DATA 回显 → CLOSE；失败重试（含幂等重拨恢复窗口）
async fn echo_probe(b: &FabricNode, dial_addr: &str, tag: &str) {
    let mut last_err = String::new();
    for _ in 0..PROBE_TRIES {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let attempt = async {
            let mut io = b.open_stream(dial_addr, ECHO_PROTO, DIAL_TIMEOUT).await.map_err(es)?;
            let msg = format!("probe-{tag}");
            io.send(Frame::data(msg.clone().into_bytes()).map_err(es)?)
                .await
                .map_err(es)?;
            let echo = tokio::time::timeout(STEP_TIMEOUT, io.next())
                .await
                .map_err(es)?
                .ok_or("读侧 EOF")?
                .map_err(es)?;
            assert_eq!(echo.kind, FrameKind::Data, "探针应收回显");
            assert_eq!(echo.payload.as_ref(), msg.as_bytes(), "探针回显内容须一致");
            io.send(Frame::close("probe done").map_err(es)?).await.map_err(es)?;
            // EchoConverter 收 CLOSE 会回 CLOSE 应答帧再 EOF（runtime.rs Close 分支）：
            // 读到 CLOSE 帧 → 继续等 EOF；直接 EOF 亦可；均不得再收 DATA
            let end = tokio::time::timeout(STEP_TIMEOUT, io.next()).await.map_err(es)?;
            if let Some(Ok(f)) = end {
                assert_ne!(f.kind, FrameKind::Data, "探针 CLOSE 后不应再收 DATA");
                let _ = tokio::time::timeout(STEP_TIMEOUT, io.next()).await;
            }
            Ok::<(), String>(())
        };
        match attempt.await {
            Ok(()) => return,
            Err(e) => last_err = e,
        }
    }
    panic!("注入后健康探针失败（节点未存活）：{last_err}");
}

/// 注入执行包装：单步超时兜底（任何注入不得挂死）
async fn inject_step(name: &str, op: impl std::future::Future<Output = ()>) {
    tokio::time::timeout(STEP_TIMEOUT * 2, op)
        .await
        .unwrap_or_else(|_| panic!("注入步骤 {name} 超时挂死"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn protocol_timing_anomalies_keep_node_alive() {
    let dir = temp_dir("main");
    let base = next_base();
    // 口令须在 A 端的 tokens_file（node_cfg("a") → a-tokens.toml）签发，B 持明文
    let plaintext = {
        let mut tokens = TokenStore::load(&dir.join("a-tokens.toml")).expect("token 库加载");
        let (_rec, pt) = tokens.create("inject-it", false, 3600, None).expect("签发口令");
        pt
    };
    let (b, a, dial_addr) = {
        let (b, _ev) =
            FabricNode::new(node_cfg(&dir, "b", 0, 0), None, Registry::new()).expect("B 创建失败");
        let mut reg = Registry::new();
        let tcp_cfg = fabric_convert::converters::TcpForwardConfig {
            limits: Limits { max_sessions: 64, ..Limits::default() },
            ..fabric_convert::converters::TcpForwardConfig::default()
        };
        reg.register(Arc::new(fabric_convert::converters::TcpForward::new(tcp_cfg)))
            .expect("tcp 注册失败");
        let (a, _ev) =
            FabricNode::new(node_cfg(&dir, "a", base, base + 1), Some(Arc::new(AllowAll)), reg)
                .expect("A 创建失败");
        let a_addr = wait_listen(&a).await;
        let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
        let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
        b.add_credential(&a_short, &dial_addr, &plaintext, "inject-a");
        b.dial(&dial_addr).await.expect("B 拨号失败");
        b.wait_connected(&a.peer_id(), DIAL_TIMEOUT).await.expect("连接未建立");
        b.wait_verified(&a.peer_id(), DIAL_TIMEOUT).await.expect("口令验证失败");
        (b, a, dial_addr)
    };

    // 基线：注入前探针通过
    echo_probe(&b, &dial_addr, "baseline").await;

    // --- 场景 1：CLOSE 时序异常——子流建立后立即 CLOSE（无 open 信封）---
    {
        let dial_addr = dial_addr.clone();
        inject_step("pre_open_close", async {
            let mut io = b.open_stream(&dial_addr, ECHO_PROTO, DIAL_TIMEOUT).await.expect("子流建立");
            io.send(Frame::close("pre-open close").expect("close 帧")).await.expect("CLOSE 发送");
            // EchoConverter 收 CLOSE 会回 CLOSE 应答帧再 EOF：二者皆合法收尾，不得收 DATA
            let end = tokio::time::timeout(STEP_TIMEOUT, io.next()).await.expect("收尾超时");
            if let Some(Ok(f)) = end {
                assert_ne!(f.kind, FrameKind::Data, "立即 CLOSE 后不应收 DATA，实际 {f:?}");
                let _ = tokio::time::timeout(STEP_TIMEOUT, io.next()).await;
            }
        })
        .await;
        echo_probe(&b, &dial_addr, "s1").await;
    }

    // --- 场景 2：CLOSE 后再发帧（对已关闭子流写入）---
    {
        let dial_addr = dial_addr.clone();
        inject_step("close_then_frame", async {
            let mut io = b.open_stream(&dial_addr, ECHO_PROTO, DIAL_TIMEOUT).await.expect("子流建立");
            io.send(Frame::close("first close").expect("close 帧")).await.expect("首 CLOSE");
            // 对已关子流再发 DATA：发送失败（写侧已断）或被对端忽略，均不挂死
            let _ = io.send(Frame::data(b"late frame".to_vec()).expect("data 帧")).await;
        })
        .await;
        echo_probe(&b, &dial_addr, "s2").await;
    }

    // --- 场景 3：tcp 转换器——open 信封非法 JSON ---
    {
        let dial_addr = dial_addr.clone();
        inject_step("tcp_bad_open_json", async {
            let mut io = b.open_stream(&dial_addr, TCP_PROTO, DIAL_TIMEOUT).await.expect("子流建立");
            io.send(Frame::new(FrameKind::Meta, 0, b"{this is not json".to_vec()).expect("meta 帧"))
                .await
                .expect("畸形信封发送");
            // 转换器应拒绝（断子流：读侧 EOF/Err 或 CLOSE 应答），节点不崩
            let _ = tokio::time::timeout(STEP_TIMEOUT, io.next()).await;
        })
        .await;
        echo_probe(&b, &dial_addr, "s3").await;
    }

    // --- 场景 4：tcp 转换器——未知 op 信封 ---
    {
        let dial_addr = dial_addr.clone();
        inject_step("tcp_unknown_op", async {
            let mut io = b.open_stream(&dial_addr, TCP_PROTO, DIAL_TIMEOUT).await.expect("子流建立");
            io.send(Frame::new(FrameKind::Meta, 0, br#"{"op":"nonsense"}"#.to_vec()).expect("meta 帧"))
                .await
                .expect("未知 op 发送");
            let _ = tokio::time::timeout(STEP_TIMEOUT, io.next()).await;
        })
        .await;
        echo_probe(&b, &dial_addr, "s4").await;
    }

    // --- 场景 5：tcp 转换器——DATA 先于 open 信封（时序交错）---
    {
        let dial_addr = dial_addr.clone();
        inject_step("tcp_data_before_open", async {
            let mut io = b.open_stream(&dial_addr, TCP_PROTO, DIAL_TIMEOUT).await.expect("子流建立");
            io.send(Frame::data(b"early data".to_vec()).expect("data 帧")).await.expect("早发 DATA");
            io.send(Frame::new(FrameKind::Meta, 0, br#"{"op":"open","target":"127.0.0.1:1"}"#.to_vec()).expect("meta 帧"))
                .await
                .expect("后发信封");
            let _ = tokio::time::timeout(STEP_TIMEOUT, io.next()).await;
        })
        .await;
        echo_probe(&b, &dial_addr, "s5").await;
    }

    // --- 场景 6：单会话洪泛——512 帧 1KB DATA 连发（背压/回显压力）---
    // 发送与读取并发驱动（join!）：单向只发不读会填满接收缓冲 → A 回显写阻塞 →
    // A 停读 → B 发送阻塞，双向死锁；join 保证读侧持续腾空缓冲。
    {
        let dial_addr = dial_addr.clone();
        inject_step("echo_flood", async {
            let io = b.open_stream(&dial_addr, ECHO_PROTO, DIAL_TIMEOUT).await.expect("子流建立");
            let payload = vec![0x41u8; 1024];
            // split 读写两半（BiLock 共享底层），join 并发驱动防双向背压死锁
            let (mut tx, mut rx) = io.split();
            let send_all = async {
                for _ in 0..FLOOD_FRAMES {
                    let frame = Frame::data(payload.clone()).expect("data 帧");
                    if tx.send(frame).await.is_err() {
                        break; // 对端治理断子流：停止洪泛
                    }
                }
            };
            let read_all = async {
                let mut echoed = 0usize;
                loop {
                    match tokio::time::timeout(STEP_TIMEOUT, rx.next()).await {
                        Ok(Some(Ok(frame))) if frame.kind == FrameKind::Data => {
                            echoed += 1;
                            if echoed >= FLOOD_FRAMES {
                                break; // 收满即退，避免 CLOSE 前空等单帧超时
                            }
                        }
                        Ok(Some(Ok(_))) => continue,
                        _ => break, // EOF / Err / 超时
                    }
                }
                echoed
            };
            let (_, echoed) = futures::join!(send_all, read_all);
            assert!(echoed >= 1, "洪泛期间应收到回显帧（echo 协议失效）");
            // 发送半边发 CLOSE 收尾（防 5min 空闲超时挂测试进程），读半边等 EOF
            let _ = tx.send(Frame::close("flood done").expect("close 帧")).await;
            let _ = tokio::time::timeout(STEP_TIMEOUT, rx.next()).await;
            tracing::debug!(echoed, "echo_flood 完成");
        })
        .await;
        echo_probe(&b, &dial_addr, "s6").await;
    }

    // --- 收尾：会话表归零 + 节点仍健康 ---
    for _ in 0..50 {
        if a.state().sessions_active == 0 && b.state().sessions_active == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    echo_probe(&b, &dial_addr, "final").await;
    b.shutdown().await.expect("B 关闭失败");
    a.shutdown().await.expect("A 关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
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
