//! 未认证流量预算（FR-SESS-05 / NET-003）在 fabric-node 会话层的单测。
//!
//! fabric-node 会话层有两处预算记账接入点（非 pub，共享 per-peer 预算台账 BudgetLedger）：
//! - runtime.rs `session_entry`：Gate 准入前对首帧 META open 信封 charge；
//! - auth.rs `auth_server_flow`：口令验证前对 auth 请求帧 charge。
//!
//! 台账语义（PF v1.3 §5.3）：同一对端在首次 Gate 放行通过前跨子流累计记账，
//! 累计 ≤64KiB 或 ≤8 帧，超限直接断连整条连接；首次 Gate 放行后停止计费（discharge）；
//! 对端最后一条连接关闭时清理（重连获得全新预算）。
//!
//! 本文件用两层粒度覆盖：
//! 1. 语义单测：fabric-node 依赖的 BudgetState / UnauthBudget 契约（默认额度、帧数上限、
//!    HEADER_LEN 记账导致的单帧字节边界）；
//! 2. 会话层集成：经 pub API（open_stream）驱动真实 session_entry，验证跨子流累计、
//!    放行后停止计费、超限断连（NET-003）。
//!
//! 测试隔离同 m1/m2/m3 口径：tokens/grants/allow 全部落临时目录，不触碰真实 ~/.fabric。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fabric_convert::prelude::*;
use fabric_node::{AuthConfig, FabricNode, NodeConfig, NodeEvent, TokenStore};
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;

/// tcp 转换器线上协议名（与 TcpForward::proto 一致）
const TCP_PROTO: &str = "/peercap/tcp/1.0.0";
/// 拨号 / 子流建立超时
const DIAL_TIMEOUT: Duration = Duration::from_secs(15);

/// 并行测试组间端口偏移（本二进制内 4 个集成测试并行运行，每组占 4 个端口避免绑定冲突）
static PORT_SEQ: AtomicU16 = AtomicU16::new(0);

// ---------- 语义单测：fabric-node 会话层依赖的预算契约 ----------

/// 默认额度契约（FR-SESS-05 权威）：64 KiB 或 8 帧，任一超限即断连
#[test]
fn default_budget_is_64kib_or_8_frames() {
    let b = UnauthBudget::default();
    assert_eq!(b.max_bytes, 64 * 1024, "未认证字节预算应为 64 KiB");
    assert_eq!(b.max_frames, 8, "未认证帧数预算应为 8 帧");
}

/// 帧数上限：8 帧内 Allowed，第 9 帧 Exceeded（fabric-convert 未覆盖该维度）
#[test]
fn frame_count_exhausts_after_eight() {
    let mut s = BudgetState::new();
    let b = UnauthBudget::default();
    for n in 1..=b.max_frames {
        assert_eq!(s.charge(&b, 1), BudgetVerdict::Allowed, "第 {n} 帧内不得超限");
    }
    assert_eq!(s.charge(&b, 1), BudgetVerdict::Exceeded, "第 9 帧须超帧数上限");
}

/// 会话层以 `charged = payload.len() + HEADER_LEN` 记账且 per-peer 台账跨信封累计；
/// 单个信封的 payload 上限实为 max_bytes - HEADER_LEN，再多 1 字节即超限断连。
fn charge_payload(s: &mut BudgetState, b: &UnauthBudget, payload_len: usize) -> BudgetVerdict {
    s.charge(b, payload_len + fabric_convert::frame::HEADER_LEN)
}

#[test]
fn single_frame_byte_limit_accounts_for_header() {
    let b = UnauthBudget::default();
    let max_payload = b.max_bytes - fabric_convert::frame::HEADER_LEN;
    // payload == max_bytes - HEADER_LEN 时 charged 恰为 64 KiB，仍 Allowed
    assert_eq!(
        charge_payload(&mut BudgetState::new(), &b, max_payload),
        BudgetVerdict::Allowed,
        "payload 恰为上限时不得超限"
    );
    // payload 再多 1 字节 → charged = 64 KiB + 1 → Exceeded
    assert_eq!(
        charge_payload(&mut BudgetState::new(), &b, max_payload + 1),
        BudgetVerdict::Exceeded,
        "payload 超过上限（哪怕 1 字节）即须断连"
    );
}

// ---------- 会话层集成 ----------

/// 联调全放行 Gate（被测对象是会话层预算，Gate 直接放行）
struct AllowAll;

impl Gate for AllowAll {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Allow
    }
}

/// 全拒绝 Gate（拒绝不清理台账：churn 子流无法重置预算，用于累计语义验证）
struct DenyAll;

impl Gate for DenyAll {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Deny { reason: "测试全拒".into() }
    }
}

/// 临时目录（每次测试独占，先清理旧残留）
fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fabric-budget-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

/// 按进程散列分配基座端口，组间以 PORT_SEQ 偏移避免并行绑定冲突（m1/m2 口径）
fn next_base() -> u16 {
    let base = 50000u16 + ((std::process::id() % 200) as u16) * 8;
    base + PORT_SEQ.fetch_add(4, Ordering::Relaxed)
}

/// 节点配置（loopback + mdns 关闭 + 临时密钥；auth 文件隔离进临时目录）
fn node_config(dir: &std::path::Path, quic: u16, tcp: u16) -> NodeConfig {
    NodeConfig {
        quic_port: quic,
        tcp_port: tcp,
        mdns: false,
        dht: false,
        key_file: Some(dir.join(format!("budget-{quic}-{tcp}.key"))),
        allow_file: Some(dir.join(format!("allow-{tcp}.toml"))),
        auth: AuthConfig { tokens_file: Some(dir.join(format!("tokens-{tcp}.toml"))) },
        ..NodeConfig::default()
    }
}

/// A 端预签发服务端口令（PF v1.3 4.6.3：先于节点装配，明文仅此一次）
fn issue_token(dir: &std::path::Path, tcp_port: u16) -> String {
    let tokens_file = dir.join(format!("tokens-{tcp_port}.toml"));
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (_rec, plaintext) = tokens.create("budget-it", false, 3600, None).expect("签发口令");
    drop(tokens);
    plaintext
}

/// 等待监听地址就绪，返回首个监听 multiaddr
async fn wait_listen(node: &FabricNode) -> String {
    for _ in 0..150 {
        if let Some(addr) = node.state().listen_addrs.first() {
            return addr.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("节点监听未就绪（wait_listen 超时）");
}

/// 装配一对联调节点并完成建链 + 口令验证：B（消费端，纯出站）→ A（提供端，gate 决定准入）。
/// 返回 (b, a, dial_addr, a_events)：a_events 为提供端事件流，供断连事实观测（NET-003）。
async fn setup_pair(
    dir: &std::path::Path,
    base: u16,
    gate: Arc<dyn Gate>,
) -> (Arc<FabricNode>, Arc<FabricNode>, String, mpsc::Receiver<NodeEvent>) {
    let plaintext = issue_token(dir, base + 1);
    let (b, _b_events) =
        FabricNode::new(node_config(dir, 0, 0), None, Registry::new()).expect("消费端节点创建失败");
    let mut reg = Registry::new();
    reg.register(Arc::new(TcpForward::default())).expect("tcp 转换器注册失败");
    let (a, a_events) = FabricNode::new(node_config(dir, base, base + 1), Some(gate), reg)
        .expect("提供端节点创建失败");

    // 建链（m1/m2 同口径：wait_listen → /p2p/<PeerId> 拼接 → 凭据登记 → dial → wait_connected）
    let a_addr = wait_listen(&a).await;
    let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    b.add_credential(&a_short, &dial_addr, &plaintext, "budget-a");
    b.dial(&dial_addr).await.expect("消费端拨号失败");
    b.wait_connected(&a.peer_id(), DIAL_TIMEOUT).await.expect("连接未建立");
    // 强制首协议：open_stream 前置等待口令验证通过（与生产口径一致）
    b.wait_verified(&a.peer_id(), DIAL_TIMEOUT).await.expect("口令验证应通过");
    (b, a, dial_addr, a_events)
}

/// 应答判定结果（断言用中间态）
enum ProbeReply {
    /// 收到应答帧
    Frame(Frame),
    /// 读侧 EOF / IO 复位（断连语义，无应答帧）
    Eof,
}

/// 打开 tcp 子流并发送一个 open META 信封，返回首个应答帧（EOF / IO 复位归一为 Eof）。
async fn probe_open(b: &FabricNode, dial_addr: &str, payload: Vec<u8>) -> ProbeReply {
    let mut io = b.open_stream(dial_addr, TCP_PROTO, DIAL_TIMEOUT).await.expect("tcp 子流建立失败");
    let frame = Frame::new(FrameKind::Meta, 0, payload).expect("帧构造失败");
    // send 失败与读侧 EOF 同属断连证据：超大帧受 QUIC 流控约束，对端读到即超限断连，
    // 此时 send 可能仍在 await 中并随连接死亡而失败（高负载下偶发）
    if io.send(frame).await.is_err() {
        return ProbeReply::Eof;
    }
    match tokio::time::timeout(DIAL_TIMEOUT, io.next()).await {
        Ok(Some(Ok(f))) => ProbeReply::Frame(f),
        _ => ProbeReply::Eof,
    }
}

/// 构造合法 open 信封（JSON），用超长 target 撑起指定 payload 大小（过 parse、进预算记账）。
/// 23 字节前缀 `{"op":"open","target":"` + 2 字节后缀 `"}`。
fn open_payload_with_size(total: usize) -> Vec<u8> {
    let target = "A".repeat(total - 25);
    format!(r#"{{"op":"open","target":"{target}"}}"#).into_bytes()
}

/// 超限断连观测（NET-003）：消费提供端（A）事件流，等待 `PeerDisconnected(对端)` 事件。
/// A 侧事件流是断连事实的直接证据；不轮询 B 侧 peer_state——open_stream 每次探测都会
/// 重拨建并行连接，残留的 establishing 连接完成时会把 B 侧状态拉回 Connected，不可靠。
async fn wait_disconnect_event(a_events: &mut mpsc::Receiver<NodeEvent>, target_peer: &str) {
    // 50 × 100ms = 5s 观测窗口；单次短超时续期，避免单次长阻塞
    for _ in 0..50 {
        match tokio::time::timeout(Duration::from_millis(100), a_events.recv()).await {
            // A 断开的是对端（B），事件携带对端 PeerId
            Ok(Some(NodeEvent::PeerDisconnected(p))) if p.to_string() == target_peer => return,
            Ok(Some(_)) => {} // 其余事件 drain
            Ok(None) => panic!("提供端事件流已关闭（runtime 提前退出）"),
            Err(_) => {} // 本次 100ms 无事件，继续等
        }
    }
    panic!("预算超限应断连整条连接（NET-003）");
}

/// 单帧超限边界（回归守住原语义）：超大 META 首帧（payload 64 KiB，charged = 64 KiB + 6
/// > 64 KiB）→ 预算先于 Gate 执行 → 超限断连；消费端读侧只见 EOF/复位，绝不收到应答帧。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oversized_open_meta_disconnects_before_gate() {
    let dir = temp_dir("oversize");
    let base = next_base();
    let (b, a, dial_addr, _a_events) = setup_pair(&dir, base, Arc::new(AllowAll)).await;

    // 超大首帧（非合法 open 信封）：charge 在 parse 之前执行，超限即断
    let oversized = vec![0u8; 64 * 1024];
    assert!(
        matches!(probe_open(&b, &dial_addr, oversized).await, ProbeReply::Eof),
        "超大首帧须在 Gate 前超限断连"
    );

    b.shutdown().await.expect("消费端关闭失败");
    a.shutdown().await.expect("提供端关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 跨子流累计（PF §5.3 核心语义）：Gate 持续拒绝时台账跨子流累计（含每次探测经
/// open_stream 重拨建连附带的 auth 帧），额度 ≤8 帧必耗尽 → 超限断连（NET-003）。
/// 修复前每帧重置预算，churn 探测永不超限；本测试以"9 次探测内必超限"的界守住
/// 累计语义（每次探测至少记账 1 次 open 信封，8 帧额度在 9 次探测内必耗尽）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pre_gate_budget_accumulates_across_substreams() {
    let dir = temp_dir("accum");
    let base = next_base();
    let (b, a, dial_addr, mut a_events) = setup_pair(&dir, base, Arc::new(DenyAll)).await;

    // 合法 open 信封（过 parse 进预算记账；Gate 全拒只回 close，不清理台账）
    let payload = br#"{"op":"open","target":"127.0.0.1:1"}"#.to_vec();
    let mut exceeded = false;
    for i in 1..=9 {
        match probe_open(&b, &dial_addr, payload.clone()).await {
            ProbeReply::Frame(f) => {
                assert_eq!(f.kind, FrameKind::Close, "第 {i} 次探测应收 denied close")
            }
            ProbeReply::Eof => {
                exceeded = true;
                break;
            }
        }
    }
    assert!(exceeded, "持续拒绝下 churn 探测未触发预算超限（台账跨子流累计失效）");
    // 超限断连语义（NET-003）：提供端事件流观测 PeerDisconnected（对端）
    wait_disconnect_event(&mut a_events, &b.peer_id()).await;

    b.shutdown().await.expect("消费端关闭失败");
    a.shutdown().await.expect("提供端关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 首次 Gate 放行后停止计费（PF §5.3）：首个 open 放行即 discharge 台账；
/// 若停止失效，auth + 9 个 open 共 10 次记账会在第 9 次超限断连，后续 open 全部失败。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn budget_stops_after_first_gate_allow() {
    let dir = temp_dir("discharge");
    let base = next_base();
    let (b, a, dial_addr, _a_events) = setup_pair(&dir, base, Arc::new(AllowAll)).await;

    let payload = br#"{"op":"open","target":"127.0.0.1:1"}"#.to_vec();
    // 9 个 open 依次放行（每次记账后即 discharge 重置）；全部须收到 ok META 应答
    for i in 1..=9 {
        match probe_open(&b, &dial_addr, payload.clone()).await {
            ProbeReply::Frame(f) => {
                assert_eq!(f.kind, FrameKind::Meta, "第 {i} 个 open 应收 ok 应答")
            }
            ProbeReply::Eof => panic!("第 {i} 个 open 不应超限断连（放行后须停止计费）"),
        }
    }

    b.shutdown().await.expect("消费端关闭失败");
    a.shutdown().await.expect("提供端关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 跨子流字节累计（PF §5.3）：3 个 30 KiB open 信封累计约 92 KiB > 64 KiB → 第 3 个超限
/// 断连（帧数约 6 ≤ 8，字节维度先耗尽，验证两个维度独立生效）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pre_gate_byte_budget_accumulates_across_substreams() {
    let dir = temp_dir("accum-bytes");
    let base = next_base();
    let (b, a, dial_addr, mut a_events) = setup_pair(&dir, base, Arc::new(DenyAll)).await;

    // 前 2 个 30 KiB open 累计约 61.7 KiB（含各次探测重拨附带的 auth 帧）≤ 64 KiB，均收 denied close
    let payload = open_payload_with_size(30 * 1024);
    for i in 1..=2 {
        match probe_open(&b, &dial_addr, payload.clone()).await {
            ProbeReply::Frame(f) => {
                assert_eq!(f.kind, FrameKind::Close, "第 {i} 个 open 应收 denied close")
            }
            ProbeReply::Eof => panic!("第 {i} 个 open 不应超限断连"),
        }
    }
    // 第 3 个：累计字节超 64 KiB → 超限断连
    assert!(
        matches!(probe_open(&b, &dial_addr, payload.clone()).await, ProbeReply::Eof),
        "第 3 个 30KiB open 须超字节预算断连"
    );
    wait_disconnect_event(&mut a_events, &b.peer_id()).await;

    b.shutdown().await.expect("消费端关闭失败");
    a.shutdown().await.expect("提供端关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
}
