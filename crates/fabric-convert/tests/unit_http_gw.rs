//! HttpGw 公开 API 行为缺口补测：
//! 签发期 base 校验（缺 scheme / 缺 host / 端口非法）、TokioResolver 的 IP 字面量直返与
//! 坏域名报错、请求/响应信封 serde roundtrip、端到端错误路径（method 非法 400 / 上游失败 502 /
//! 非 META 首帧与非法 JSON 信封 → NET-003 断连 / body 提前 EOM → NET-003）。
//! （ACL 模板 / 413 / DNS 漂移 / RPM 已由 src 内测试覆盖，不重复。）

use fabric_convert::converters::{
    DnsResolver, HttpApiRequest, HttpApiResponse, HttpGw, HttpGwConfig, TokioResolver,
};
use fabric_convert::converter::{Converter, Limits, SessionCtx, SessionIo, SessionStats};
use fabric_convert::error::FabricError;
use fabric_convert::frame::{Frame, FrameCodec, FrameKind};
use fabric_convert::peer::PeerId;
use futures::{SinkExt, StreamExt};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::codec::{FramedRead, FramedWrite};

/// 辅助：最小会话上下文（HTTP 网关 params 不承载资源，留空）。
fn ctx(session_id: u64) -> SessionCtx {
    SessionCtx {
        session_id,
        peer: PeerId::new("12D3KooWPeer"),
        proto: "/peercap/httpapi/1.0.0".into(),
        params: String::new(),
        limits: Limits::default(),
        stats: Arc::new(SessionStats::default()),
        on_violation: None,
    }
}

/// 辅助：构造网关（base 可用、ACL 命中 /api/* 单段通配——模板段数须与路径段数一致）。
fn gw(base: &str) -> HttpGw {
    HttpGw::new(HttpGwConfig {
        base: base.into(),
        path_templates: vec!["/api/*".into()],
        ..Default::default()
    })
    .expect("合法配置应可构造")
}

/// Given HttpGwConfig::default → Then 默认值与 PF 6.8 现状口径一致（base 留空——必填部署参数，
/// 空值无法构造实例，构造期即拒绝）。
#[test]
fn http_gw_config_default_contract() {
    let c = HttpGwConfig::default();
    assert!(c.base.is_empty(), "base 必填，default 留空");
    assert!(c.path_templates.is_empty(), "ACL 未配置 = 默认拒绝");
    assert_eq!(c.max_resp_bytes, 8 * 1024 * 1024);
    assert_eq!(c.max_req_bytes, 8 * 1024 * 1024);
    assert_eq!(c.upstream_timeout, Duration::from_secs(30));
    assert_eq!(c.rate_window, Duration::from_secs(60));
    assert_eq!(c.controlled_header, "X-Peercap-Jti");
}

/// Given 签发期非法 base → When HttpGw::new → Then 各形态分别报配置错误
/// （缺 scheme / 缺 host / 端口非法 / 黑名单段 HTTP-003），构造即拒绝（PF 6.8 三件套①）。
#[test]
fn http_gw_new_rejects_bad_base_at_issuance() {
    let mk = |base: &str| {
        HttpGw::new(HttpGwConfig { base: base.into(), ..Default::default() }).err()
    };
    let e = mk("127.0.0.1:8080").expect("缺 scheme 必须拒绝");
    assert!(e.to_string().contains("http://"), "实际: {e}");
    let e = mk("http://").expect("缺 host 必须拒绝");
    assert!(e.to_string().contains("缺 host"), "实际: {e}");
    let e = mk("http://127.0.0.1:notaport").expect("端口非法必须拒绝");
    assert!(e.to_string().contains("端口非法"), "实际: {e}");
    let e = mk("http://169.254.169.254/").expect("黑名单段必须拒绝");
    assert!(e.to_string().contains("HTTP-003"), "实际: {e}");
    // 合法 base 构造成功
    assert!(gw("http://127.0.0.1:8080/api").proto() == "/peercap/httpapi/1.0.0");
}

/// Given TokioResolver → Then IP 字面量直返（不查 DNS、无网络依赖）；坏域名报 Err。
#[tokio::test]
async fn tokio_resolver_ip_literal_and_bad_host() {
    let ips = TokioResolver.resolve("127.0.0.1").await.expect("IP 字面量应直返");
    assert_eq!(ips, vec!["127.0.0.1".parse::<std::net::IpAddr>().unwrap()], "字面量应原样返回");

    // .invalid 为保留 TLD，必 NXDOMAIN；断言报错且不 panic
    assert!(TokioResolver.resolve("no-such-host.invalid").await.is_err());
}

/// Given 请求/响应信封 → When serde roundtrip → Then 字段完整还原（线上 META JSON 契约）。
#[test]
fn request_response_envelopes_serde_roundtrip() {
    let mut headers = BTreeMap::new();
    headers.insert("content-type".to_string(), "application/json".to_string());
    let req = HttpApiRequest {
        method: "GET".into(),
        path: "/api/users?x=1".into(),
        headers: headers.clone(),
        body_len: 7,
    };
    let req2: HttpApiRequest =
        serde_json::from_slice(&serde_json::to_vec(&req).unwrap()).unwrap();
    assert_eq!(req2.method, "GET");
    assert_eq!(req2.path, "/api/users?x=1");
    assert_eq!(req2.body_len, 7);
    assert_eq!(req2.headers, headers);

    let resp = HttpApiResponse {
        status: 200,
        headers,
        body_len: 0,
        truncated: false,
        error: None,
    };
    let resp2: HttpApiResponse =
        serde_json::from_slice(&serde_json::to_vec(&resp).unwrap()).unwrap();
    assert_eq!(resp2.status, 200);
    assert_eq!(resp2.error, None);
}

/// 端到端：非法 method（非 RFC token，hyper 解析失败）→ 400 + "HTTP-001 method 非法"，
/// 会话继续（错误信封后循环不退出）。
#[tokio::test]
async fn e2e_illegal_method_returns_400_error_envelope() {
    let g = Arc::new(gw("http://127.0.0.1:1")); // method 校验在 forward 内，无需真实上游
    let (a, b) = tokio::io::duplex(64 * 1024);
    let handle = tokio::spawn(async move { g.open(ctx(1), SessionIo::new(Box::new(b))).await });
    let (ar, aw) = tokio::io::split(a);
    let mut writer = FramedWrite::new(aw, FrameCodec);
    let req = HttpApiRequest {
        // 非法 method = 非 RFC token（含空格）；"NOSUCH" 这类自定义 token 是合法扩展方法
        method: "BAD METHOD".into(),
        path: "/api/anything".into(),
        headers: BTreeMap::new(),
        body_len: 0,
    };
    writer
        .send(Frame::new(FrameKind::Meta, 0, serde_json::to_vec(&req).unwrap()).unwrap())
        .await
        .unwrap();

    let mut reader = FramedRead::new(ar, FrameCodec);
    let resp_frame = read_until(
        &mut reader,
        |f| f.kind == FrameKind::Meta,
        "应收到 META 响应信封",
    )
    .await;
    let resp: HttpApiResponse = serde_json::from_slice(&resp_frame.payload).unwrap();
    assert_eq!(resp.status, 400, "非法 method 应回 400");
    assert!(
        resp.error.as_deref().unwrap_or("").contains("HTTP-001"),
        "错误信封应带 HTTP-001 段位: {:?}",
        resp.error
    );

    // 会话继续：再发一帧合法请求（仍 502，因上游 :1 不可达），证明未断连
    let req2 = HttpApiRequest {
        method: "GET".into(),
        path: "/api/anything".into(),
        headers: BTreeMap::new(),
        body_len: 0,
    };
    writer
        .send(Frame::new(FrameKind::Meta, 0, serde_json::to_vec(&req2).unwrap()).unwrap())
        .await
        .unwrap();
    let resp_frame = read_until(
        &mut reader,
        |f| f.kind == FrameKind::Meta,
        "第二个请求应继续得到响应",
    )
    .await;
    let resp: HttpApiResponse = serde_json::from_slice(&resp_frame.payload).unwrap();
    assert_eq!(resp.status, 502, "上游不可达应回 502");
    assert!(resp.error.as_deref().unwrap_or("").contains("HTTP-001"));

    writer.send(Frame::close("done").unwrap()).await.unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
}

/// 端到端：首帧为 DATA（非 META）→ open 以 ProtocolViolation（NET-003）结束（断连语义）。
#[tokio::test]
async fn e2e_data_first_frame_is_protocol_violation() {
    let g = Arc::new(gw("http://127.0.0.1:8080"));
    let (a, b) = tokio::io::duplex(64 * 1024);
    let handle = tokio::spawn(async move { g.open(ctx(2), SessionIo::new(Box::new(b))).await });
    let (_ar, aw) = tokio::io::split(a);
    let mut writer = FramedWrite::new(aw, FrameCodec);
    writer.send(Frame::data(b"raw-bytes".to_vec()).unwrap()).await.unwrap();

    let r = tokio::time::timeout(Duration::from_secs(3), handle)
        .await
        .expect("应立即断连而非挂起")
        .expect("join 不应 panic");
    match r {
        Err(FabricError::ProtocolViolation(m)) => assert!(m.contains("NET-003"), "实际: {m}"),
        other => panic!("应以 NET-003 协议违规结束，实际 {other:?}"),
    }
}

/// 端到端：META 信封为非法 JSON → open 以 ProtocolViolation（NET-003）结束。
#[tokio::test]
async fn e2e_bad_json_meta_is_protocol_violation() {
    let g = Arc::new(gw("http://127.0.0.1:8080"));
    let (a, b) = tokio::io::duplex(64 * 1024);
    let handle = tokio::spawn(async move { g.open(ctx(3), SessionIo::new(Box::new(b))).await });
    let (_ar, aw) = tokio::io::split(a);
    let mut writer = FramedWrite::new(aw, FrameCodec);
    writer
        .send(Frame::new(FrameKind::Meta, 0, b"{broken".to_vec()).unwrap())
        .await
        .unwrap();

    let r = tokio::time::timeout(Duration::from_secs(3), handle)
        .await
        .expect("应立即断连而非挂起")
        .expect("join 不应 panic");
    match r {
        Err(FabricError::ProtocolViolation(m)) => {
            assert!(m.contains("NET-003") && m.contains("信封非法"), "实际: {m}")
        }
        other => panic!("应以 NET-003 协议违规结束，实际 {other:?}"),
    }
}

/// 端到端：声明 body_len=5 但载荷只 3 字节即带 EOM → open 以 ProtocolViolation（NET-003）结束
/// （body 提前 EOM 属请求撕裂，防半截请求透传上游）。
#[tokio::test]
async fn e2e_body_truncated_early_eom_is_protocol_violation() {
    let g = Arc::new(gw("http://127.0.0.1:8080"));
    let (a, b) = tokio::io::duplex(64 * 1024);
    let handle = tokio::spawn(async move { g.open(ctx(4), SessionIo::new(Box::new(b))).await });
    let (_ar, aw) = tokio::io::split(a);
    let mut writer = FramedWrite::new(aw, FrameCodec);
    let req = HttpApiRequest {
        method: "POST".into(),
        path: "/api/x".into(),
        headers: BTreeMap::new(),
        body_len: 5,
    };
    writer
        .send(Frame::new(FrameKind::Meta, 0, serde_json::to_vec(&req).unwrap()).unwrap())
        .await
        .unwrap();
    // 3 字节 + EOM：声明 5 却提前结束
    writer
        .send(Frame::new(FrameKind::Data, fabric_convert::frame::FLAG_EOM, b"abc".to_vec()).unwrap())
        .await
        .unwrap();

    let r = tokio::time::timeout(Duration::from_secs(3), handle)
        .await
        .expect("应立即断连而非挂起")
        .expect("join 不应 panic");
    match r {
        Err(FabricError::ProtocolViolation(m)) => assert!(m.contains("NET-003"), "实际: {m}"),
        other => panic!("应以 NET-003 协议违规结束，实际 {other:?}"),
    }
}

/// 辅助：从帧流读取直到谓词命中（跳过 PING 等无关帧），带整体超时保护。
async fn read_until<R>(
    reader: &mut FramedRead<R, FrameCodec>,
    pred: impl Fn(&Frame) -> bool,
    what: &'static str,
) -> Frame
where
    R: tokio::io::AsyncRead + Unpin,
{
    for _ in 0..32 {
        match tokio::time::timeout(Duration::from_secs(3), reader.next()).await {
            Ok(Some(Ok(f))) if pred(&f) => return f,
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(e))) => panic!("{what}: 解码错误 {e}"),
            Ok(None) => panic!("{what}: 流提前结束"),
            Err(_) => panic!("{what}: 等待超时"),
        }
    }
    panic!("{what}: 超过帧数上限仍未命中");
}
