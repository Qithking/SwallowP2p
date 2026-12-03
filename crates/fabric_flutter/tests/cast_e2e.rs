//! 批次③ cast 绑定包 e2e 测试（plan 批次③ TDD：帧回环/事件/deny/stop 双端/主动停止）。
//!
//! 拓扑（api 单节点约束，照抄 chat_fs.rs 模式）：A = api::init_with_ports 全局节点
//! （绑定包 cast_provide/cast_watch/cast_stop 完整路径）；B = 外部 FabricNode（手动
//! hub.provide 注入假帧模拟采集 / 手写观看读循环模拟 cast_watch 核心链路）。
//!
//! 方向语义：共享方 channel = 本端 short_id，观看方拨号 params=对端 short_id +
//! op="provide" 信封（本机 viewer 消费对端 provide）。FrameSink.send 自动填 12B 头
//! （stream=0 + seq 自增 + ts），观众端剥头后得裸载荷（seq 从 0 递增）。
//!
//! NODE 单例 runtime 约束：单 #[tokio::test] 顺序执行全部 body，禁止并发测试。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use fabric::{
    AuthConfig, CastConfig, CastHub, FabricNode, Frame, FrameKind, NodeConfig, PeerSection,
    ProviderEvent, Registry, StreamCast, parse_frame_header, short_id_of, CAST_HEADER_LEN,
};
use fabric_flutter::{api, cast, files};
use futures::{SinkExt, StreamExt};

/// 端口分配：48000 起，按 pid 分段 + 顺序递增（照抄 chat_fs.rs，各 body 间隔 24）
static PORT_SEQ: AtomicU16 = AtomicU16::new(0);
fn next_port() -> u16 {
    let seq = PORT_SEQ.fetch_add(1, Ordering::Relaxed) as u32;
    (48000 + (std::process::id() % 300) * 24 + seq) as u16
}

/// A 实例 quic 端口（suite init 后登记；B 拨 A 构造地址用）
static A_PORT: OnceLock<u16> = OnceLock::new();

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ff-cast-{}-{tag}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

/// A 的直拨地址（B 手写观看拨号用）
fn a_addr() -> String {
    format!(
        "/ip4/127.0.0.1/udp/{}/quic-v1/p2p/{}",
        A_PORT.get().unwrap(),
        api::peer_id()
    )
}

/// op="provide" 角色信封（本机 viewer 消费对端 provide）
fn op_provide() -> Frame {
    Frame::new(FrameKind::Meta, 0, br#"{"op":"provide"}"#.to_vec()).unwrap()
}

struct PeerB {
    short: String,
    token: String,
    addr: String,
    node: Arc<FabricNode>,
    /// B 端 cast hub（body 内 provide 注册 channel = B short_id）
    hub: Arc<CastHub>,
}

/// 外部 B 实例：cast 转换器注册 + 可选预置 allow.toml（deny 用例只放行指定 proto）
/// + 预置 A 出站凭据（chat_fs.rs 同款：B dial A 即发起 AUTH）
async fn spawn_b(tag: &str, allow_proto: Option<&str>, a_token: &str) -> PeerB {
    let dir = temp_dir(tag);
    let port = next_port();
    // deny 用例才预置 allow.toml（激活文件模式 Gate）；正常用例缺省 AuthAllowGate
    let allow_file = allow_proto.map(|proto| {
        let path = dir.join("allow.toml");
        std::fs::write(
            &path,
            format!("[[allow]]\npeer = \"{}\"\nproto = \"{proto}\"\ntarget = \"*\"\n", api::peer_id()),
        )
        .unwrap();
        path
    });
    let cfg = NodeConfig {
        quic_port: port,
        tcp_port: port,
        mdns: false,
        key_file: Some(dir.join("ed25519.key")),
        allow_file,
        ipc_sock: Some(dir.join("ipc.sock")),
        auth: AuthConfig { tokens_file: Some(dir.join("tokens.toml")) },
        peers: vec![PeerSection {
            id: api::short_id(),
            addr: a_addr(),
            token: a_token.to_string(),
            name: format!("app-{tag}"),
        }],
        ..NodeConfig::default()
    };
    // B 自持 cast hub（StreamCast 显式注册，与 api 节点装配口径一致）
    let hub = Arc::new(CastHub::new());
    let mut registry = Registry::new();
    registry
        .register(Arc::new(StreamCast::with_hub(CastConfig::default(), hub.clone())))
        .unwrap();
    let (node, _rx) = FabricNode::new(cfg, None, registry).unwrap();
    let short = short_id_of(&node.peer_id()).unwrap();
    let token = node.token_create("test", 600).unwrap().1;
    let addr = format!("/ip4/127.0.0.1/udp/{port}/quic-v1/p2p/{}", node.peer_id());
    PeerB { short, token, addr, node, hub }
}

/// 打通 A↔B（双向 AUTH，chat_fs.rs link_ab 同款，注释详见彼处）
async fn link_ab(tag: &str, allow_proto: Option<&str>) -> PeerB {
    let issued = api::temp_token_rotate(format!("b-{tag}"), 600).unwrap();
    let b = spawn_b(tag, allow_proto, &issued.plaintext).await;
    let node = api::node().unwrap();
    node.add_credential(&b.short, &b.addr, &b.token, "swallowdesk");
    node.dial(&b.addr).await.unwrap();
    api::connect(b.short.clone(), b.token.clone(), 15).await.unwrap();
    b.node.dial(&a_addr()).await.unwrap();
    // 等 B→A AUTH 完成：A 侧 grants 登记 B ≈ 放行就绪
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let ready = api::peers()
            .unwrap()
            .iter()
            .any(|p| p.short_id == b.short && p.grant.is_some());
        if ready || tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    b
}

/// 按时间窗收集事件（照抄 chat_fs.rs recv_some）
async fn recv_some<T: Clone>(
    rx: &mut tokio::sync::broadcast::Receiver<T>,
    want: usize,
    timeout: Duration,
) -> Vec<T> {
    let mut got = Vec::new();
    let deadline = tokio::time::Instant::now() + timeout;
    while got.len() < want {
        let t = deadline.saturating_duration_since(tokio::time::Instant::now());
        if t.is_zero() {
            break;
        }
        match tokio::time::timeout(t, rx.recv()).await {
            Ok(Ok(ev)) => got.push(ev),
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            _ => break,
        }
    }
    got
}

/// B 手写观看（协议级模拟 cast_watch 核心链路）：拨 A + op=provide 信封，
/// 返回读写端（B 作为观众：读 provider 帧下行，可选发 16B 反馈帧上行）
async fn b_watch_a(b: &PeerB, a_short: &str) -> fabric::SessionIo {
    let mut io = b
        .node
        .open_tunnel_stream(&a_addr(), cast::CAST_PROTO, a_short, Duration::from_secs(15))
        .await
        .unwrap();
    io.writer.send(op_provide()).await.unwrap();
    io
}

#[tokio::test(flavor = "multi_thread")]
async fn cast_e2e_suite() {
    // A = api 全局单节点（测试进程内 init 一次）；fs 接收目录指到 temp（api 装配 files）
    let recv = temp_dir("recv");
    std::fs::create_dir_all(&recv).unwrap();
    files::init_recv_dir(recv);
    let a_dir = temp_dir("a");
    let pa = next_port();
    let info = api::init_with_ports(Some(a_dir.to_string_lossy().to_string()), pa, pa)
        .await
        .unwrap();
    let _ = A_PORT.set(info.quic_port);

    body_frame_loopback().await;
    body_viewer_events().await;
    body_cast_watch_deny().await;
    body_stop_provider().await;
    body_stop_watch().await;
}

/// t1 帧回环：B provide 注入假帧 → A cast_watch（绑定包读循环剥头）→ 帧流 seq 递增
async fn body_frame_loopback() {
    let b = link_ab("cast-ok", None).await;
    // B 注册 channel（=B short_id）：A 拨号 params=B short_id 命中
    let (sink, _fb, _ev) = b.hub.provide(&b.short).unwrap();
    let mut frames = cast::subscribe_frame_bus().unwrap();

    cast::cast_watch(b.short.clone()).await.unwrap();
    // 等 A 读循环 + B 端观众会话 subscribe 完成（broadcast 无历史，防丢首帧）
    tokio::time::sleep(Duration::from_millis(200)).await;
    sink.send(b"frame-0".to_vec()).unwrap();
    sink.send(b"frame-1".to_vec()).unwrap();
    sink.send(b"frame-2".to_vec()).unwrap();

    let got = recv_some(&mut frames, 3, Duration::from_secs(10)).await;
    assert_eq!(got.len(), 3, "应收到 3 帧，实际 {}", got.len());
    for (i, f) in got.iter().enumerate() {
        assert_eq!(f.from, b.short, "帧来源应为共享方 B 的设备代码");
        assert_eq!(f.seq, i as u32, "seq 应从 0 递增");
        assert_eq!(f.data, format!("frame-{i}").into_bytes(), "剥 12B 头后裸载荷应一致");
    }
}

/// t2 观众接入/断开事件（决议 4 弹窗数据源）：A provide → B 拨入观看 →
/// A 收 ViewerJoined{B} + B 收到帧 → B 主动断开 → A 收 ViewerLeft{B}
async fn body_viewer_events() {
    let b = link_ab("cast-ev", None).await;
    // 订阅先行（cast_provide_inner 内 ViewerJoined 由事件循环 publish，防丢）
    let mut events = cast::subscribe_cast_bus().unwrap();
    // A provide（tier=None 只注册不采集，测试注入假帧）
    let sink = cast::cast_provide_inner(None).await.unwrap().unwrap();
    let a_short = api::short_id();

    // B 手写观看 + 等观众会话就绪后注入一帧
    let mut io = b_watch_a(&b, &a_short).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    sink.send(b"ev-frame".to_vec()).unwrap();
    // B 收帧：12B 头（seq=0）+ 裸载荷
    let f = tokio::time::timeout(Duration::from_secs(5), io.reader.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(f.kind, FrameKind::Data);
    let (_, seq, _) = parse_frame_header(&f.payload).unwrap();
    assert_eq!(seq, 0);
    assert_eq!(&f.payload[CAST_HEADER_LEN..], b"ev-frame");

    // A 收 ViewerJoined（共享方弹窗提示）
    let got = recv_some(&mut events, 1, Duration::from_secs(5)).await;
    assert_eq!(got.len(), 1, "实际 {got:?}");
    assert!(
        matches!(&got[0], cast::CastEventDto::ViewerJoined { peer } if peer == &b.short),
        "实际 {:?}",
        got[0]
    );

    // B 主动断开（写端 drop → provider 会话 EOF 退出）→ A 收 ViewerLeft
    drop(io);
    let got = recv_some(&mut events, 1, Duration::from_secs(5)).await;
    assert_eq!(got.len(), 1, "实际 {got:?}");
    assert!(
        matches!(&got[0], cast::CastEventDto::ViewerLeft { peer } if peer == &b.short),
        "实际 {:?}",
        got[0]
    );

    // 清理 A 侧共享状态（provide 表进程级，后续 body 需复位）
    cast::cast_stop().unwrap();
}

/// t3 Gate deny：B 预置仅放行 tcp → A cast_watch 出站拨号被 B Gate 拒（AC-6）
async fn body_cast_watch_deny() {
    let b = link_ab("cast-deny", Some("/peercap/tcp/1.0.0")).await;
    let mut frames = cast::subscribe_frame_bus().unwrap();

    let err = cast::cast_watch(b.short.clone()).await.unwrap_err();
    assert!(
        err.to_string().contains("拒绝") || err.to_string().contains("拨号"),
        "应被对端 Gate 拒绝: {err}"
    );
    let got = recv_some(&mut frames, 1, Duration::from_secs(2)).await;
    assert!(got.is_empty(), "deny 场景不应产生帧: {got:?}");
}

/// t4 cast_stop 双端停止（AC-4）：A provide → B 观看收帧 → A cast_stop（注销
/// channel → 观众会话广播 Closed）→ B 读循环退出 + A 收 ViewerLeft
async fn body_stop_provider() {
    let b = link_ab("cast-stop", None).await;
    // 订阅先行防丢 ViewerJoined
    let mut events = cast::subscribe_cast_bus().unwrap();
    let sink = cast::cast_provide_inner(None).await.unwrap().unwrap();
    let a_short = api::short_id();

    let mut io = b_watch_a(&b, &a_short).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    sink.send(b"stop-frame".to_vec()).unwrap();
    let f = tokio::time::timeout(Duration::from_secs(5), io.reader.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(f.kind, FrameKind::Data, "B 观看就绪旁证");

    // A cast_stop：采集标志 + hub.take_provider → B 观众会话退出
    // tier=None 注入的 sink 由测试释放——等价生产采集循环退出时的 Sender drop
    // （broadcast 任一克隆存活则观众帧流不 EOF，run_provider 永不退出）
    cast::cast_stop().unwrap();
    drop(sink);
    // B 读循环收 EOF 或 CLOSE（子流塌陷）
    let ended = tokio::time::timeout(Duration::from_secs(5), io.reader.next()).await.unwrap();
    assert!(
        ended.is_none() || matches!(&ended, Some(Ok(f)) if f.kind == FrameKind::Close),
        "B 应收会话结束信号，实际 {ended:?}"
    );
    // A 收齐 Joined + Left（Left 为 cast_stop 双端停止的共享方侧事件）
    let got = recv_some(&mut events, 2, Duration::from_secs(5)).await;
    assert_eq!(got.len(), 2, "实际 {got:?}");
    assert!(matches!(&got[0], cast::CastEventDto::ViewerJoined { .. }));
    assert!(
        matches!(&got[1], cast::CastEventDto::ViewerLeft { peer } if peer == &b.short),
        "实际 {:?}",
        got[1]
    );
}

/// t5 cast_stop_watch 主动停止（AC-4 对端路径）：B provide → A cast_watch 收帧 →
/// A cast_stop_watch（发 CLOSE）→ B（provider）收 ViewerLeft + A 不上抛 WatchEnded
async fn body_stop_watch() {
    let b = link_ab("cast-stopw", None).await;
    let (sink, _fb, mut b_ev) = b.hub.provide(&b.short).unwrap();
    let mut frames = cast::subscribe_frame_bus().unwrap();
    let mut events = cast::subscribe_cast_bus().unwrap();

    cast::cast_watch(b.short.clone()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    sink.send(b"sw-frame".to_vec()).unwrap();
    let got = recv_some(&mut frames, 1, Duration::from_secs(5)).await;
    assert_eq!(got.len(), 1, "A 观看收帧旁证，实际 {got:?}");
    assert_eq!(got[0].data, b"sw-frame".to_vec());

    // A 主动停止观看 → 读循环发 CLOSE → B 会话退出 → ViewerLeft
    cast::cast_stop_watch(b.short.clone()).await.unwrap();
    // B 侧先收接入事件（观看拨入时入队），再等停止后的 ViewerLeft
    let ev = tokio::time::timeout(Duration::from_secs(5), b_ev.recv()).await.unwrap().unwrap();
    assert!(matches!(ev, ProviderEvent::ViewerJoined { .. }), "接入事件: {ev:?}");
    let ev = tokio::time::timeout(Duration::from_secs(5), b_ev.recv()).await.unwrap().unwrap();
    assert!(matches!(ev, ProviderEvent::ViewerLeft { .. }), "实际 {ev:?}");
    // A 主动路径不应上抛 WatchEnded（cast.rs 收尾 is_some 防双事件口径）
    let got = recv_some(&mut events, 1, Duration::from_secs(2)).await;
    assert!(got.is_empty(), "主动停止不应产生 WatchEnded: {got:?}");
}
