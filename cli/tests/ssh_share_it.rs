//! M6 批次② 集成测试：ssh = tcp 端口特例纯授权语义（PF v1.5 6.14 / FD-13 / TC-F-B3-01~03）
//!
//! 覆盖：
//! - 授权路径：对端 Gate target=ssh 保留字放行 → tunnel pipe（免 --target）双向搬运，
//!   提供端出站连接本机 sshd（测试以 TCP echo 假冒 sshd，[ssh] port 指向其端口，连接计数=1）
//! - 未授权拒绝：无 allow 条目 → open 被拒（CLOSE）且提供端零出站（默认拒绝兜底）
//! - 保留字隔离：allow 条目为 host:port 通配形态（127.0.0.1:*）不授权 ssh 保留字
//!   （字面量语义、不落入通配模板匹配）
//!
//! 组网骨架与 cli/tests/socks_proxy_it.rs 同款（两真实节点 + 口令凭据 + 出站计数观测）。

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fabric_convert::allowfile::{AllowEntry, AllowFileGate};
use fabric_convert::prelude::*;
use fabric_node::{AuthConfig, FabricNode, NodeConfig, TokenStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 端口基座（进程内散列，独立端口段避免与 socks 等集成测试冲突）
fn base_port() -> u16 {
    52000u16 + ((std::process::id() % 400) as u16) * 8
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cli-ssh-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_config(dir: &Path, quic_port: u16, tcp_port: u16, sshd_port: u16) -> NodeConfig {
    NodeConfig {
        quic_port,
        tcp_port,
        mdns: false,
        dht: false,
        key_file: Some(dir.join(format!("ed25519-{}-{quic_port}.key", tcp_port))),
        // auth 相关文件全部隔离进临时目录，不污染真实 ~/.fabric
        allow_file: Some(dir.join(format!("allow-{tcp_port}.toml"))),
        auth: AuthConfig { tokens_file: Some(dir.join(format!("tokens-{tcp_port}.toml"))) },
        // FD-13：target=ssh 保留字授权时的真实出站目标 = 本机 sshd（测试指向 fake sshd）
        ssh_port: sshd_port,
        ..NodeConfig::default()
    }
}

/// 提供端预签发服务端口令（先于节点装配，强制首协议凭据来源）
fn issue_token(dir: &Path, tcp_port: u16) -> String {
    let tokens_file = dir.join(format!("tokens-{tcp_port}.toml"));
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (_rec, plaintext) = tokens.create("ssh-it", false, 3600, None).expect("签发口令");
    drop(tokens);
    plaintext
}

/// 本机真实 TCP echo 服务（假冒 sshd）；返回地址与连接计数（零出站断言观测点）
async fn spawn_fake_sshd(counter: Arc<AtomicUsize>) -> String {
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

/// 两节点组网：C（提供端，builtin 注册表含 TcpForward + Gate 白名单 + [ssh] port）
/// 与 A（消费端，无监听端口、口令验证）。entries 为 Gate 白名单条目（target 保留字或通配）。
async fn setup_two_nodes(
    dir: &Path,
    base: u16,
    sshd_port: u16,
    entries: Vec<AllowEntry>,
) -> (Arc<FabricNode>, Arc<FabricNode>, String) {
    let plaintext = issue_token(dir, base + 1);
    // 消费端 A 先创建以取得 PeerId（无监听端口）
    let (a, _a_events) = FabricNode::new(node_config(dir, 0, 0, sshd_port), None, Registry::new())
        .unwrap();
    // 提供端 C：builtin 注册表（TcpForward 承载 ssh）+ Gate 白名单（FD-13 保留字 / 通配条目）
    let gate = AllowFileGate::from_entries(entries);
    let (c, _c_events) = FabricNode::new(
        node_config(dir, base, base + 1, sshd_port),
        Some(Arc::new(gate)),
        Registry::builtin(),
    )
    .unwrap();
    let c_addr = wait_listen(&c).await;
    let dial_addr = format!("{c_addr}/p2p/{}", c.peer_id());
    let c_short = fabric_node::short_id_of(&c.peer_id()).expect("C 短 id 派生");
    a.add_credential(&c_short, &dial_addr, &plaintext, "ssh-c");
    a.dial(&dial_addr).await.unwrap();
    a.wait_connected(&c.peer_id(), Duration::from_secs(10)).await.unwrap();
    (a, c, dial_addr)
}

/// 端 A（消费端）拉起本地镜像监听循环：accept → tunnel_pipe（tunnel open --proto ssh 客户形态，
/// 免 --target，PF v1.5 6.14：target 由 runtime 短名映射保留字 "ssh"）
async fn spawn_ssh_mirror(a: Arc<FabricNode>, c_addr: String) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { return };
            let a = a.clone();
            let c_addr = c_addr.clone();
            tokio::spawn(async move {
                // 集成测试诊断：open 失败原因打到 stderr
                if let Err(e) = a.tunnel_pipe(&c_addr, "ssh", "", sock, Duration::from_secs(15)).await
                {
                    eprintln!("[ssh-pipe] open 失败: {e}");
                }
            });
        }
    });
    port
}

async fn wait_listen(node: &Arc<FabricNode>) -> String {
    for _ in 0..150 {
        if let Some(addr) = node.state().listen_addrs.first() {
            return addr.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("提供端 150 次轮询内未就绪监听地址");
}

/// TC-F-B3-01 授权路径：Gate target=ssh 保留字放行 → 数据双向搬运 →
/// 提供端出站连接本机 sshd（fake echo）恰好 1 次。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_share_allow_path_forwards_to_local_sshd() {
    let dir = temp_dir("allow");
    let counter = Arc::new(AtomicUsize::new(0));
    let sshd_addr = spawn_fake_sshd(counter.clone()).await;
    let sshd_port: u16 = sshd_addr.rsplit(':').next().unwrap().parse().unwrap();
    // 提供端白名单：target=ssh 保留字条目（allow add --proto tcp --target ssh 生产口径）
    let (a, _c, dial_addr) = setup_two_nodes(
        &dir,
        base_port(),
        sshd_port,
        vec![AllowEntry::new("*", "/peercap/tcp/1.0.0").with_target("ssh")],
    )
    .await;

    let mirror_port = spawn_ssh_mirror(a, dial_addr).await;
    let mut conn =
        tokio::net::TcpStream::connect(format!("127.0.0.1:{mirror_port}")).await.unwrap();

    // 双向搬运断言：写 → 提供端 TcpForward → fake sshd 回显 → 读
    conn.write_all(b"hello-ssh").await.unwrap();
    let mut buf = [0u8; 9];
    tokio::time::timeout(Duration::from_secs(10), conn.read_exact(&mut buf))
        .await
        .expect("回显超时（隧道未通）")
        .unwrap();
    assert_eq!(&buf, b"hello-ssh", "ssh 隧道应双向搬运（TcpForward 同款）");

    // 出站观测：提供端连接本机 sshd 恰好 1 次（Gate 放行 + [ssh].port 解析）
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(counter.load(Ordering::SeqCst), 1, "提供端应连接本机 sshd 恰一次");
    drop(conn);
}

/// TC-F-B3-02 未授权拒绝：无 allow 条目 → open 被拒（CLOSE）且提供端零出站
/// （默认拒绝兜底：未授权不产生任何本机 sshd 连接，防探测口径）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_share_denied_when_no_allow_entry() {
    let dir = temp_dir("deny");
    let counter = Arc::new(AtomicUsize::new(0));
    let sshd_addr = spawn_fake_sshd(counter.clone()).await;
    let sshd_port: u16 = sshd_addr.rsplit(':').next().unwrap().parse().unwrap();
    // 提供端白名单为空 = 默认全拒（FR-GATE-02）
    let (a, _c, dial_addr) = setup_two_nodes(&dir, base_port() + 2, sshd_port, vec![]).await;

    let res = a.open_tunnel_stream(&dial_addr, "ssh", "", Duration::from_secs(10)).await;
    assert!(res.is_err(), "未授权 ssh open 应被提供端拒绝");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(counter.load(Ordering::SeqCst), 0, "默认拒绝 = 零出站（不连本机 sshd）");
}

/// TC-F-B3-03 保留字隔离：allow 条目为 host:port 通配形态（127.0.0.1:*）不授权
/// ssh 保留字——PF v1.5 6.14"仅匹配字面量 ssh、不落入 host:port / 通配模板匹配"。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_reserved_target_not_authorized_by_host_port_wildcard() {
    let dir = temp_dir("reserved");
    let counter = Arc::new(AtomicUsize::new(0));
    let sshd_addr = spawn_fake_sshd(counter.clone()).await;
    let sshd_port: u16 = sshd_addr.rsplit(':').next().unwrap().parse().unwrap();
    // 提供端白名单：host:port 通配条目（既有 tcp 共享口径）——不覆盖 ssh 保留字
    let (a, _c, dial_addr) = setup_two_nodes(
        &dir,
        base_port() + 4,
        sshd_port,
        vec![AllowEntry::new("*", "/peercap/tcp/1.0.0").with_target("127.0.0.1:*")],
    )
    .await;

    let res = a.open_tunnel_stream(&dial_addr, "ssh", "", Duration::from_secs(10)).await;
    assert!(res.is_err(), "host:port 通配条目不应授权 ssh 保留字（字面量隔离）");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(counter.load(Ordering::SeqCst), 0, "保留字隔离 = 零出站");
}
