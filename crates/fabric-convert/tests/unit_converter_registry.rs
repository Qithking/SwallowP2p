//! converter 基座（Registry / Limits / SessionCtx）与 open 信封公开 API 行为缺口补测：
//! Limits 默认契约、Registry protos 有序性与 get 实例返回、SessionCtx::report_violation
//! 回调透传语义、OpenRequest encode/parse roundtrip 与非法 JSON 拒绝。
//! （重名/非法名注册、内建覆盖面已由 src 内测试覆盖，不重复。）

use fabric_convert::converter::{Limits, SessionCtx, SessionStats, SessionIo};
use fabric_convert::converters::OpenRequest;
use fabric_convert::error::FabricError;
use fabric_convert::frame::{Frame, FrameKind};
use fabric_convert::peer::PeerId;
use fabric_convert::prelude::Registry;
use std::sync::Arc;
use std::time::Duration;

/// Given Limits::default → Then 与 PF 5.2/6.2 现状值一致（上层限额注入的基线口径）。
#[test]
fn limits_default_contract() {
    let l = Limits::default();
    assert_eq!(l.max_sessions, 2, "并发会话上限默认 2");
    assert_eq!(l.bandwidth_bps, 0, "0 = 不限速");
    assert_eq!(l.max_pps, 200, "UDP 包速率默认 200");
    assert_eq!(l.session_timeout, Duration::from_secs(30 * 60));
    assert_eq!(l.idle_timeout, Duration::from_secs(5 * 60));
}

/// Given Registry::builtin → Then protos 升序排列（status 输出依赖）且 get 返回
/// proto() 一致的实例（Arc 克隆共享）。
#[test]
fn registry_protos_sorted_and_get_returns_instance() {
    let r = Registry::builtin();
    let protos = r.protos();
    assert!(!protos.is_empty());
    let mut sorted = protos.clone();
    sorted.sort_unstable();
    assert_eq!(protos, sorted, "protos() 应按字典序返回");

    let got = r.get("/peercap/tcp/1.0.0").expect("内建协议应可取回");
    assert_eq!(got.proto(), "/peercap/tcp/1.0.0");
    assert!(got.describe().contains("TcpForward"), "describe 应可读: {}", got.describe());
    // get 未注册协议 → None
    assert!(r.get("/peercap/nope/1.0.0").is_none());
}

/// Given SessionCtx::on_violation → Then report_violation 透传回调返回值；
/// None = 不治理恒 false（测试场景口径）。
#[test]
fn session_ctx_report_violation_passes_through_callback() {
    // None 回调：恒 false（不断连）
    let ctx_none = SessionCtx {
        session_id: 1,
        peer: PeerId::new("p"),
        proto: "/peercap/tcp/1.0.0".into(),
        params: String::new(),
        limits: Limits::default(),
        stats: Arc::new(SessionStats::default()),
        on_violation: None,
    };
    assert!(!ctx_none.report_violation("bad frame".into()));

    // 计数回调：前 2 次 false、第 3 次 true（三振断连），透传语义
    let hits = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let h2 = hits.clone();
    let ctx_cb = SessionCtx {
        on_violation: Some(Arc::new(move |_kind| h2.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 >= 3)),
        ..ctx_none
    };
    assert!(!ctx_cb.report_violation("v1".into()));
    assert!(!ctx_cb.report_violation("v2".into()));
    assert!(ctx_cb.report_violation("v3".into()), "第 3 次违规回调应返回 true");
    assert_eq!(hits.load(std::sync::atomic::Ordering::Relaxed), 3);
}

/// Given OpenRequest → When encode 后经线上载荷 parse → Then op/target 完整还原，
/// 且 encode 产物为无标志 META 帧（附录B 扩展口径）；ok() 应答 op 恒为 "open"。
#[test]
fn open_request_roundtrip_over_meta_frame() {
    let req = OpenRequest::open("127.0.0.1:8080");
    let frame = req.encode().expect("open 信封编码应成功");
    assert_eq!(frame.kind, FrameKind::Meta);
    assert_eq!(frame.flags, 0, "META 信封不带标志位");

    let got = OpenRequest::parse(&frame.payload).expect("合法信封应可解析");
    assert_eq!(got.op, "open");
    assert_eq!(got.target, "127.0.0.1:8080");

    // 准入通过的应答信封：op=open（status 由 op 字段承载为 "open"/target=ok 形态）
    let ok = OpenRequest::ok();
    assert_eq!(ok.op, "open");
}

/// Given 非法 JSON 载荷 → When OpenRequest::parse → Then 报 ProtocolViolation（NET-003 口径）。
#[test]
fn open_request_parse_rejects_bad_payload() {
    let err = OpenRequest::parse(b"not-a-json").unwrap_err();
    assert!(matches!(err, FabricError::ProtocolViolation(_)), "实际: {err:?}");
    assert!(err.to_string().contains("NET-003"), "错误应带协议违规段位: {err}");
    // 合法 JSON 但缺字段同样拒绝
    assert!(OpenRequest::parse(b"{}").is_err());
}

/// Given 原始字节流 → When SessionIo 装配并双向驱动 → Then 外部写入的帧经 SessionIo.reader
/// 原样读出、SessionIo.writer 写出的帧经对端读出（调度器 ↔ converter 双向帧承载契约）。
#[tokio::test]
async fn session_io_frame_passes_through() {
    use futures::{SinkExt, StreamExt};
    use tokio_util::codec::{FramedRead, FramedWrite};

    let (a, b) = tokio::io::duplex(64 * 1024);
    let mut io = SessionIo::new(Box::new(b));
    let (ar, aw) = tokio::io::split(a);

    // 外部 → 会话：向 a 写半发 CLOSE 帧，SessionIo.reader（b 读半）应原样收到
    let mut writer = FramedWrite::new(aw, fabric_convert::frame::FrameCodec);
    writer
        .send(Frame::close("session done").unwrap())
        .await
        .expect("写 CLOSE 帧应成功");
    let got = tokio::time::timeout(Duration::from_secs(3), io.reader.next())
        .await
        .expect("3s 内应收到帧")
        .expect("流不应提前结束")
        .expect("解码不应失败");
    assert_eq!(got.kind, FrameKind::Close);
    assert!(got.is_eom(), "close 帧带 EOM 标志");

    // 会话 → 外部：SessionIo.writer 发 META 帧，对端 a 读半应原样收到
    let meta = Frame::new(FrameKind::Meta, 0, b"{}".to_vec()).unwrap();
    io.writer.send(meta.clone()).await.expect("写 META 帧应成功");
    let mut reader = FramedRead::new(ar, fabric_convert::frame::FrameCodec);
    let got = tokio::time::timeout(Duration::from_secs(3), reader.next())
        .await
        .expect("3s 内应收到帧")
        .expect("流不应提前结束")
        .expect("解码不应失败");
    assert_eq!(got, meta);
}
