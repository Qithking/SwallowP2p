//! 对端流量代理集成验收（PF v1.3 §6.13 / FR-CONV-12）：真实两节点回环
//! - 授权目标：消费端 SOCKS5 客户端经提供端出站访问其可达资源（05 00 + 双向数据）
//! - 未授权目标：Gate 拒绝 → 05 02 且提供端零出站连接（防探测，AC-M2-04 同口径）

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fabric_cli::socks5;
use fabric_convert::prelude::*;
use fabric_node::{AuthConfig, FabricNode, NodeConfig, TokenStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 端口基座（进程内散列，避免与既有集成测试冲突）
fn base_port() -> u16 {
    48000u16 + ((std::process::id() % 400) as u16) * 8
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cli-socks-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_config(dir: &std::path::Path, quic_port: u16, tcp_port: u16) -> NodeConfig {
    NodeConfig {
        quic_port,
        tcp_port,
        mdns: false,
        dht: false,
        key_file: Some(dir.join(format!("ed25519-{}-{quic_port}.key", tcp_port))),
        // auth 相关文件全部隔离进临时目录，不污染真实 ~/.fabric
        allow_file: Some(dir.join(format!("allow-{tcp_port}.toml"))),
        auth: AuthConfig { tokens_file: Some(dir.join(format!("tokens-{tcp_port}.toml"))) },
        ..NodeConfig::default()
    }
}

/// 端 C（提供端）预签发服务端口令（先于节点装配，强制首协议凭据来源）
fn issue_token(dir: &std::path::Path, tcp_port: u16) -> String {
    let tokens_file = dir.join(format!("tokens-{tcp_port}.toml"));
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (_rec, plaintext) = tokens.create("socks-it", false, 3600, None).expect("签发口令");
    drop(tokens);
    plaintext
}

/// SOCKS 白名单 Gate：仅允许指定 peer 经 /peercap/socks/1.0.0 访问 target 前缀域
/// （单星通配语义与 AllowFileGate::glob_single_star 一致：target 形如 127.0.0.1:*）
struct SocksTargetGate {
    peer: String,
    target: &'static str,
}

impl Gate for SocksTargetGate {
    fn admit(&self, req: &StreamRequest) -> GateDecision {
        let proto_ok = req.proto == "/peercap/socks/1.0.0";
        // 单星通配（与 fabric-convert allowfile::glob_single_star 同款语义）：
        // '*' 匹配任意尾段，如 "127.0.0.1:*" 命中所有回环端口
        let target_ok = match self.target.split_once('*') {
            None => req.params.as_str() == self.target,
            Some((prefix, suffix)) => {
                req.params.len() >= prefix.len() + suffix.len()
                    && req.params.as_str().starts_with(prefix)
                    && req.params.as_str().ends_with(suffix)
            }
        };
        if req.peer.as_str() == self.peer && proto_ok && target_ok {
            GateDecision::Allow
        } else {
            GateDecision::Deny { reason: "socks 白名单未命中（测试 Gate）".into() }
        }
    }
}

/// 本机真实 TCP echo 服务；返回地址与连接计数（零出站断言观测点）
async fn spawn_tcp_echo(counter: Arc<AtomicUsize>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { return };
            counter.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let (mut r, mut w) = tokio::io::split(sock);
                tokio::io::copy(&mut r, &mut w).await.ok();
            });
        }
    });
    addr
}

/// 端 A（消费端）拉起 SOCKS 本地监听循环：accept → socks5::pipe（tunnel open --proto socks 客户形态）
async fn spawn_socks_listener(a: Arc<FabricNode>, c_addr: String) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { return };
            let a = a.clone();
            let c_addr = c_addr.clone();
            tokio::spawn(async move {
                // 集成测试诊断：open 失败原因打到 stderr（REP_GENERAL/05 02 分流依据）
                if let Err(e) = socks5::pipe(&a, &c_addr, sock, Duration::from_secs(15)).await {
                    eprintln!("[socks-pipe] open 失败: {e}");
                }
            });
        }
    });
    port
}

/// 两节点组网：C（提供端，SocksProxy builtin + Gate）与 A（消费端，无监听、口令验证）
async fn setup_two_nodes(
    dir: &std::path::Path,
    base: u16,
    gate_target: &'static str,
) -> (Arc<FabricNode>, Arc<FabricNode>, String, String) {
    let plaintext = issue_token(dir, base + 1);
    // 消费端 A 先创建以取得 PeerId（无监听端口）
    let (a, _a_events) = FabricNode::new(node_config(dir, 0, 0), None, Registry::new()).unwrap();
    // 提供端 C：builtin 注册表（含 SocksProxy）+ socks 白名单 Gate
    let (c, _c_events) = FabricNode::new(
        node_config(dir, base, base + 1),
        Some(Arc::new(SocksTargetGate { peer: a.peer_id(), target: gate_target })),
        Registry::builtin(),
    )
    .unwrap();
    let c_addr = wait_listen(&c).await;
    let dial_addr = format!("{c_addr}/p2p/{}", c.peer_id());
    let c_short = fabric_node::short_id_of(&c.peer_id()).expect("C 短 id 派生");
    a.add_credential(&c_short, &dial_addr, &plaintext, "socks-c");
    a.dial(&dial_addr).await.unwrap();
    a.wait_connected(&c.peer_id(), Duration::from_secs(10)).await.unwrap();
    (a, c, dial_addr, c_addr)
}

async fn wait_listen(node: &Arc<FabricNode>) -> String {
    for _ in 0..150 {
        if let Some(addr) = node.state().listen_addrs.first() {
            return addr.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("节点监听未就绪");
}

/// SOCKS5 客户端 CONNECT（RFC 1928 无认证 + IPv4 目标）：返回 reply 前两字节
async fn socks5_connect(
    sock: &mut tokio::net::TcpStream,
    host: [u8; 4],
    port: u16,
) -> [u8; 2] {
    // greeting：仅无认证
    sock.write_all(&[5, 1, 0]).await.unwrap();
    let mut ack = [0u8; 2];
    sock.read_exact(&mut ack).await.unwrap();
    assert_eq!(ack, [5, 0], "服务端应选择无认证方式");
    // CONNECT 请求（ATYP=01 IPv4）
    let mut req = vec![5, 1, 0, 1];
    req.extend_from_slice(&host);
    req.extend_from_slice(&port.to_be_bytes());
    sock.write_all(&req).await.unwrap();
    // RFC 1928 §6：reply 固定 VER REP RSV ATYP BND.ADDR(4) BND.PORT(2) 共 10 字节，
    // 须完整读出（仅读前 2 字节会污染后续数据流）
    let mut rep = [0u8; 10];
    sock.read_exact(&mut rep).await.unwrap();
    [rep[0], rep[1]]
}

/// FR-CONV-12 授权路径：端 A 经端 C 出站访问 echo 目标（05 00 + 双向数据）
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn socks_proxy_authorized_loopback() {
    let dir = temp_dir("ok");
    let base = base_port();

    // 端 C 可达的真实资源（本机 TCP echo）
    let conn_count = Arc::new(AtomicUsize::new(0));
    let target_addr = spawn_tcp_echo(conn_count.clone()).await;

    // 端 C 授权：socks 协议 + 127.0.0.1 全端口（单星通配）
    let (a, c, dial_addr, _c_addr) =
        setup_two_nodes(&dir, base, "127.0.0.1:*").await;

    // 端 A 本地 SOCKS 监听（tunnel open <port> --proto socks 客户形态）
    let local = spawn_socks_listener(a.clone(), dial_addr.clone()).await;

    // SOCKS5 客户端 CONNECT echo 目标
    let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", local)).await.unwrap();
    let (h, p) = parse_host_port(&target_addr);
    let rep = socks5_connect(&mut sock, h, p).await;
    assert_eq!(rep, [5, 0], "授权目标应回 05 00（CONNECT 成功）");

    // 双向数据：走端 C 的出站连接回显
    sock.write_all(b"hello-via-socks").await.unwrap();
    let mut buf = vec![0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(15), sock.read(&mut buf))
        .await
        .expect("回显超时")
        .expect("读取失败");
    assert_eq!(&buf[..n], b"hello-via-socks", "数据应经端 C 出站连接回显");
    assert_eq!(conn_count.load(Ordering::SeqCst), 1, "echo 目标应被端 C 连接一次");
    drop(sock);

    a.shutdown().await.unwrap();
    c.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// FR-CONV-12 拒绝路径：未授权目标 → 05 02 且提供端零出站连接（防探测）
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn socks_proxy_unauthorized_target_denied() {
    let dir = temp_dir("deny");
    let base = base_port() + 2;

    // 观测点：echo 目标连接计数必须保持 0
    let conn_count = Arc::new(AtomicUsize::new(0));
    let target_addr = spawn_tcp_echo(conn_count.clone()).await;

    // 端 C 授权域不含 echo 实际地址（127.0.0.9:* ≠ 127.0.0.1:*）
    let (a, c, dial_addr, _c_addr) =
        setup_two_nodes(&dir, base, "127.0.0.9:*").await;

    let local = spawn_socks_listener(a.clone(), dial_addr.clone()).await;

    // 客户端请求 echo 实际地址（授权域之外）
    let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", local)).await.unwrap();
    let (h, p) = parse_host_port(&target_addr);
    let rep = socks5_connect(&mut sock, h, p).await;
    assert_eq!(rep, [5, 2], "未授权目标应回 05 02（connection not allowed）");

    // 拒绝后服务端断开本地连接（EOF）
    let mut buf = [0u8; 8];
    let r = tokio::time::timeout(Duration::from_secs(10), sock.read(&mut buf)).await;
    assert!(matches!(r, Ok(Ok(0)) | Ok(Err(_))), "拒绝后应断开本地连接");

    // 关键断言：提供端零出站连接（Gate 拒绝发生在 open 阶段，AC-M2-04 同口径）
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        conn_count.load(Ordering::SeqCst),
        0,
        "未授权目标不得产生端 C 任何出站连接"
    );

    a.shutdown().await.unwrap();
    c.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// "host:port" → ([u8;4], port)：集成测试目标地址均为本机 IPv4
fn parse_host_port(addr: &str) -> ([u8; 4], u16) {
    let (h, p) = addr.rsplit_once(':').expect("host:port");
    let octets: Vec<u8> = h.split('.').map(|s| s.parse().unwrap()).collect();
    (octets.try_into().unwrap(), p.parse().unwrap())
}
