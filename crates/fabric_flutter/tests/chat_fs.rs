//! 批次② chat/fs 绑定包测试（plan AC-2/AC-3/AC-6）。
//!
//! 拓扑：A = api::init_with_ports（全局单节点，suite 内 init 一次）；B = 外部
//! FabricNode 实例（mdns 关 + 固定端口 + temp dir，批次① ac4 双实例模式）。
//! NODE 单例 runtime 约束：单 #[tokio::test] 顺序执行全部 body，禁止并发测试。
//!
//! Gate deny 法（批次①核实）：AUTH 通过后对端自动登记 AllowEntry(peer,"*")，
//! 但已有该 peer 条目则跳过——预置 allow.toml（仅指定 proto）即阻断 chat/fs。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use fabric::{
    send_file, AuthConfig, Begin, BlockStreamConfig, Converter, FabricNode, Frame, FrameKind,
    Limits, NodeConfig, PeerId, PeerSection, Registry, ResumeKey, SessionCtx, SessionIo,
    SessionStats, FLAG_EOM,
};
use fabric_flutter::{api, chat, files};
use futures::{SinkExt, StreamExt};

/// 端口分配：48000 起，按 pid 分段 + 顺序递增（各 body 间隔 24 避残留）
static PORT_SEQ: AtomicU16 = AtomicU16::new(0);
fn next_port() -> u16 {
    let seq = PORT_SEQ.fetch_add(1, Ordering::Relaxed) as u32;
    // u32 计算避免 u16 溢出；48000+299*24+seq 远小于 65535
    (48000 + (std::process::id() % 300) * 24 + seq) as u16
}

/// A 实例 quic 端口（suite init 后登记；link_ab 构造 a_addr 用）
static A_PORT: OnceLock<u16> = OnceLock::new();

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ff-chatfs-{}-{tag}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

/// 构造 chat 信封 DATA 帧：`[len u32 LE][JSON {"msgId","ts","text"}]`
fn msg_frame(msg_id: &str, ts: i64, text: &str, eom: bool) -> Frame {
    let body = serde_json::json!({"msgId": msg_id, "ts": ts, "text": text}).to_string();
    let mut payload = Vec::with_capacity(4 + body.len());
    payload.extend_from_slice(&(body.len() as u32).to_le_bytes());
    payload.extend_from_slice(body.as_bytes());
    let flags = if eom { FLAG_EOM } else { 0 };
    Frame::new(FrameKind::Data, flags, payload).unwrap()
}

/// chat 转换器会话上下文（duplex 场景；peer 走 fallback 短名）
fn chat_ctx(peer: &str, session_id: u64) -> SessionCtx {
    SessionCtx {
        session_id,
        peer: PeerId::new(peer.to_string()),
        proto: chat::CHAT_PROTO.to_string(),
        params: "*".to_string(),
        limits: Limits::default(),
        stats: Arc::new(SessionStats::default()),
        on_violation: None,
    }
}

/// fs 转换器会话上下文（duplex 场景）
fn fs_ctx(peer: &str, session_id: u64, params: &str) -> SessionCtx {
    SessionCtx { proto: files::FS_PROTO.to_string(), params: params.to_string(), ..chat_ctx(peer, session_id) }
}

struct PeerB {
    short: String,
    token: String,
    /// B 的 dial 地址（link_ab ① A 侧 add_credential + dial 触发 A→B AUTH 用）
    addr: String,
    node: Arc<FabricNode>,
}

/// 外部 B 实例：chat+fs 转换器注册 + 可选预置 allow.toml（deny 用例只放行指定 proto）
/// + 预置 A 出站凭据（ac6 模式：B dial A 即发起 AUTH，A 入站验证通过后 mark(B)）
async fn spawn_b(tag: &str, allow_proto: Option<&str>, a_token: &str) -> PeerB {
    let dir = temp_dir(tag);
    let port = next_port();
    // deny 用例才预置 allow.toml（激活文件模式 Gate）；正常用例 allow_file=None
    // → B 走缺省 AuthAllowGate（AUTH 通过后自动登记 A，放行全部协议）
    let allow_file = allow_proto.map(|proto| {
        let path = dir.join("allow.toml");
        std::fs::write(
            &path,
            format!("[[allow]]\npeer = \"{}\"\nproto = \"{proto}\"\ntarget = \"*\"\n", api::peer_id()),
        )
        .unwrap();
        path
    });
    let a_addr = format!(
        "/ip4/127.0.0.1/udp/{}/quic-v1/p2p/{}",
        A_PORT.get().unwrap(),
        api::peer_id()
    );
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
            addr: a_addr,
            token: a_token.to_string(),
            name: format!("app-{tag}"),
        }],
        ..NodeConfig::default()
    };
    let mut registry = Registry::new();
    registry.register(Arc::new(chat::ChatConverter::new())).unwrap();
    registry.register(Arc::new(files::FsConverter::new())).unwrap();
    let (node, _rx) = FabricNode::new(cfg, None, registry).unwrap();
    let short = fabric::short_id_of(&node.peer_id()).unwrap();
    let token = node.token_create("test", 600).unwrap().1;
    let addr = format!("/ip4/127.0.0.1/udp/{port}/quic-v1/p2p/{}", node.peer_id());
    PeerB { short, token, addr, node }
}

/// 打通 A↔B（双向 AUTH）：
/// ① A rotate 签发临时口令（清旧——上一 body 的 B 连接连带撤销）→ B 预置 A 凭据装配 →
///    A 持 B 口令出站拨 B → A→B AUTH（B 入站验证通过 → B register_allow(A, proto=*)
///    自动登记 + B mark(A)，A mark(B)）——B 侧 Gate 放行 A 的后续业务子流；
/// ② api::connect 收口（阶段 1 反查 addr + 等 is_verified(B) 命中）；
/// ③ B 出站拨 A → B→A AUTH（A register_allow(B, proto=*)，duplex 反向消息放行）；
///    轮询 A 侧 grants 登记 B（grant 与 register_allow 同步完成）即放行就绪。
/// deny 用例（allow_proto=Some）：B 预置 allow.toml 已有 A 条目 → register_allow
/// 「已有条目不重复登记」跳过 → A 保持仅指定 proto 的窄授权（deny 语义依赖此规则）。
async fn link_ab(tag: &str, allow_proto: Option<&str>) -> PeerB {
    let issued = api::temp_token_rotate(format!("b-{tag}"), 600).unwrap();
    let b = spawn_b(tag, allow_proto, &issued.plaintext).await;
    let node = api::node().unwrap();
    node.add_credential(&b.short, &b.addr, &b.token, "swallowdesk");
    node.dial(&b.addr).await.unwrap();
    api::connect(b.short.clone(), b.token.clone(), 15).await.unwrap();
    let a_addr =
        format!("/ip4/127.0.0.1/udp/{}/quic-v1/p2p/{}", A_PORT.get().unwrap(), api::peer_id());
    b.node.dial(&a_addr).await.unwrap();
    // 等 B→A AUTH 完成：A 侧 grants 登记 B（register_allow 前一行）≈ 放行就绪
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

/// 按时间窗收集事件（broadcast 泛型；订阅点之后的事件全收）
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

#[tokio::test(flavor = "multi_thread")]
async fn chat_fs_suite() {
    // 测试接收目录（进程级覆盖默认 ~/Downloads/Swallowdesk；init_recv_dir 幂等）
    let recv = temp_dir("recv");
    std::fs::create_dir_all(&recv).unwrap();
    files::init_recv_dir(recv);

    // A = api 全局单节点（测试进程内 init 一次）
    let a_dir = temp_dir("a");
    let pa = next_port();
    let info = api::init_with_ports(Some(a_dir.to_string_lossy().to_string()), pa, pa)
        .await
        .unwrap();
    let _ = A_PORT.set(info.quic_port);

    body_chat_loopback().await;
    body_chat_gate_deny().await;
    body_chat_envelope_duplex().await;
    body_fs_loopback().await;
    body_fs_gate_deny().await;
    body_fs_soft_limit_reject().await;
    body_fs_duplex_receive().await;
}

/// ① 双实例原文互发：chat_send 两条（第二条复用既有会话）→ B 侧事件原文/ts/来源
async fn body_chat_loopback() {
    let b = link_ab("chat-ok", None).await;
    let mut rx = chat::subscribe_chat_bus().unwrap();

    let id1 = chat::chat_send(b.short.clone(), "你好，世界".into()).await.unwrap();
    let id2 = chat::chat_send(b.short.clone(), "第二条消息".into()).await.unwrap();
    assert!(!id1.is_empty() && !id2.is_empty());
    assert_ne!(id1, id2);
    assert!(chat::chat_has_session(b.short.clone()).unwrap(), "chat_send 应复用既有会话");

    let got = recv_some(&mut rx, 2, Duration::from_secs(10)).await;
    assert_eq!(got.len(), 2, "应收到两条消息事件");
    assert_eq!(got[0].text, "你好，世界");
    assert_eq!(got[1].text, "第二条消息");
    assert_eq!(got[0].from, api::short_id(), "事件来源应为发送方 A 的设备代码");
    assert!(got[0].ts > 0, "信封 ts 应为正");
}

/// ② chat Gate deny：B 预置仅放行 tcp → AUTH 通过但 chat_send 被拒且无消息事件
async fn body_chat_gate_deny() {
    let b = link_ab("chat-deny", Some("/peercap/tcp/1.0.0")).await;
    let mut rx = chat::subscribe_chat_bus().unwrap();

    let err = chat::chat_send(b.short.clone(), "不该送达".into()).await.unwrap_err();
    assert!(err.to_string().contains("拒绝"), "chat_send 应被对端 Gate 拒绝: {err}");
    let got = recv_some(&mut rx, 1, Duration::from_secs(2)).await;
    assert!(got.is_empty(), "deny 场景不应产生消息事件");
}

/// ③ 信封双工语义（无节点）：非法信封静默丢弃 + 合法送达 + EOM 结束会话
async fn body_chat_envelope_duplex() {
    let conv = Arc::new(chat::ChatConverter::new());
    let (a, b) = tokio::io::duplex(65536);
    let mut client = SessionIo::new(Box::new(a));
    let peer = "12D3KooWDuplexTestPeer";
    // spawn 要求 'static：clone Arc 后 move 进任务
    let conv_task = conv.clone();
    let open = tokio::spawn(async move {
        conv_task.open(chat_ctx(peer, 1), SessionIo::new(Box::new(b))).await
    });
    let mut rx = chat::subscribe_chat_bus().unwrap();

    // 非法信封（非 [len][json] 格式）：静默丢弃不断连
    client
        .writer
        .send(Frame::new(FrameKind::Data, 0, b"garbage-not-envelope".to_vec()).unwrap())
        .await
        .unwrap();
    // 合法信封 ×1，再合法 + EOM → 会话结束
    client.writer.send(msg_frame("m1", 111, "第一条", false)).await.unwrap();
    client.writer.send(msg_frame("m2", 222, "第二条", true)).await.unwrap();

    let got = recv_some(&mut rx, 2, Duration::from_secs(5)).await;
    assert_eq!(got.len(), 2, "非法信封丢弃、合法信封送达、EOM 后恰好结束");
    assert_eq!(got[0].text, "第一条");
    assert_eq!(got[0].ts, 111);
    assert_eq!(got[1].text, "第二条");
    assert_eq!(got[0].from, peer, "拨入方向 from = ctx.peer 短名（fallback 原文）");

    open.await.unwrap().unwrap();
}

/// ④ fs 全链路：1MiB 样本 fs_send → 字节级一致（sha256 等价）+ 进度 + 完成
async fn body_fs_loopback() {
    let b = link_ab("fs-ok", None).await;
    let mut rx = files::subscribe_transfer_bus().unwrap();

    let src = temp_dir("fs-src").join("sample_1m.bin");
    let payload: Vec<u8> = (0..1_048_576u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&src, &payload).unwrap();

    let job = files::fs_send(b.short.clone(), src.to_string_lossy().to_string()).await.unwrap();
    assert!(!job.is_empty());

    let dst = PathBuf::from(files::get_recv_dir().unwrap()).join("sample_1m.bin");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !dst.exists() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(dst.exists(), "接收文件未落盘");
    let got = std::fs::read(&dst).unwrap();
    assert_eq!(got.len(), payload.len(), "字节长度应一致");
    assert_eq!(got, payload, "字节级一致（逐块 sha256 校验通过）");

    // 必达事件 4 条：B 终值 Progress / B Done / A 终值 Progress / A Done（publish 有序）；
    // 100ms 轮询 Progress 可能插前若干条，want=5 覆盖 ≤3 条插入时仍含 Done
    let evs = recv_some(&mut rx, 5, Duration::from_secs(5)).await;
    assert!(
        evs.iter().any(|e| matches!(e, files::TransferEvent::Progress { bytes, .. } if *bytes > 0)),
        "应有非零进度事件"
    );
    assert!(
        evs.iter().any(|e| matches!(e, files::TransferEvent::Done { job_id, .. } if job_id == &job)),
        "应有完成事件"
    );
}

/// ⑤ fs Gate deny：B 预置仅放行 chat → fs_send 被拒且无传输事件
async fn body_fs_gate_deny() {
    let b = link_ab("fs-deny", Some("/peercap/chat/1.0.0")).await;
    let mut rx = files::subscribe_transfer_bus().unwrap();

    let src = temp_dir("fs-deny-src").join("deny.bin");
    std::fs::write(&src, b"deny me").unwrap();
    let err = files::fs_send(b.short.clone(), src.to_string_lossy().to_string()).await.unwrap_err();
    assert!(err.to_string().contains("拒绝"), "fs_send 应被对端 Gate 拒绝: {err}");
    assert!(
        recv_some(&mut rx, 1, Duration::from_secs(2)).await.is_empty(),
        "deny 不产生传输事件"
    );
}

/// ⑥ fs 软限拒绝（duplex）：BEGIN 虚标 513MiB → open Err + 发送端读 EOF + Rejected + 不落盘
async fn body_fs_soft_limit_reject() {
    let conv = Arc::new(files::FsConverter::new());
    let (a, b) = tokio::io::duplex(65536);
    let mut client = SessionIo::new(Box::new(a));
    // spawn 要求 'static：clone Arc 后 move 进任务
    let conv_task = conv.clone();
    let open = tokio::spawn(async move {
        conv_task.open(fs_ctx("12D3KooWSoftLimitPeer", 2, "big.bin"), SessionIo::new(Box::new(b))).await
    });
    let mut rx = files::subscribe_transfer_bus().unwrap();

    // BEGIN 虚标 513MiB（不实发数据）
    let key = ResumeKey::new("soft-limit-job", "big.bin").unwrap();
    let begin = Begin::new(&key, 513 * 1024 * 1024);
    client
        .writer
        .send(Frame::new(FrameKind::Meta, 0, serde_json::to_vec(&begin).unwrap()).unwrap())
        .await
        .unwrap();

    let res = open.await.unwrap();
    assert!(res.is_err(), "超软限 open 应 Err：{:?}", res);

    // 软限拒绝不发 CLOSE → 子流直接关闭 → 发送端 reader None（确定性失败，v1 口径）
    let next = tokio::time::timeout(Duration::from_secs(3), client.reader.next()).await.unwrap();
    assert!(next.is_none(), "发送端应读到 EOF 而非 CLOSE 帧");

    let evs = recv_some(&mut rx, 1, Duration::from_secs(2)).await;
    assert!(
        evs.iter().any(|e| matches!(e, files::TransferEvent::Rejected { name, .. } if name == "big.bin")),
        "应有软限拒绝事件"
    );
    assert!(
        !PathBuf::from(files::get_recv_dir().unwrap()).join("big.bin").exists(),
        "拒绝场景不得落盘"
    );
}

/// ⑦ fs duplex 接收（真传输 700KB）：BEGIN 重放装配 + 字节一致 + 进度单调 + Done
async fn body_fs_duplex_receive() {
    let conv = Arc::new(files::FsConverter::new());
    let (a, b) = tokio::io::duplex(256 * 1024);
    let client = SessionIo::new(Box::new(a));
    // spawn 要求 'static：clone Arc 后 move 进任务
    let conv_task = conv.clone();
    let open = tokio::spawn(async move {
        conv_task.open(fs_ctx("12D3KooWDuplexRxPeer", 3, "rx.bin"), SessionIo::new(Box::new(b))).await
    });
    let mut rx = files::subscribe_transfer_bus().unwrap();

    let payload: Vec<u8> = (0..700_000u32).map(|i| ((i * 7) % 256) as u8).collect();
    let key = ResumeKey::new("duplex-job", "rx.bin").unwrap();
    let begin = Begin::new(&key, payload.len() as u64);
    let res = send_file(
        client,
        std::io::Cursor::new(payload.clone()),
        begin,
        BlockStreamConfig::default(),
        Arc::new(SessionStats::default()),
        None,
    )
    .await;
    assert!(res.is_ok(), "send_file 应完成：{:?}", res.err());
    open.await.unwrap().unwrap();

    let dst = PathBuf::from(files::get_recv_dir().unwrap()).join("rx.bin");
    let got = std::fs::read(&dst).unwrap();
    assert_eq!(got, payload, "duplex 接收字节级一致");

    let evs = recv_some(&mut rx, 4, Duration::from_secs(3)).await;
    let mut last = 0u64;
    for e in &evs {
        if let files::TransferEvent::Progress { bytes, .. } = e {
            assert!(*bytes >= last, "进度应单调不回退：{bytes} < {last}");
            last = *bytes;
        }
    }
    assert!(last > 0, "应至少一条非零进度");
    assert!(
        evs.iter().any(|e| matches!(e, files::TransferEvent::Done { name, .. } if name == "rx.bin")),
        "应有完成事件"
    );
}
