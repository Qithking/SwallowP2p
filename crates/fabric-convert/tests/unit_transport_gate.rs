//! 传输类转换器公开 API 行为缺口补测：
//! 五类配置 default 契约（白名单默认值 = FD-3 防线口径）、TCP 并发会话上限（TP-001）、
//! abort 强制关闭语义（FR-SESS-08）、UDP 白名单拒绝不产生出站连接。
//! （白名单通配语义 / 回环 echo 透传已由 src 内测试覆盖，不重复。）

use fabric_convert::converters::{
    CastConfig, MqttGwConfig, TcpForward, TcpForwardConfig, UdpSession, UdpSessionConfig,
    UdsForwardConfig,
};
use fabric_convert::converter::{Converter, Limits, SessionCtx, SessionIo, SessionStats};
use fabric_convert::peer::PeerId;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;

/// 辅助：构造最小会话上下文。
fn ctx(session_id: u64, params: &str, limits: Limits) -> SessionCtx {
    SessionCtx {
        session_id,
        peer: PeerId::new("12D3KooWPeer"),
        proto: "/peercap/tcp/1.0.0".into(),
        params: params.into(),
        limits,
        stats: Arc::new(SessionStats::default()),
        on_violation: None,
    }
}

/// 辅助：duplex 一端装配为会话 IO（白名单/上限拒绝路径不会真正使用 IO，但签名需要）。
fn todo_io() -> SessionIo {
    let (_a, b) = tokio::io::duplex(1024);
    SessionIo::new(Box::new(b))
}

/// Given 各转换器 default 配置 → Then 白名单默认值与 PF 6.2~6.5/6.9/6.12 现状口径一致
/// （FD-3：默认仅回环 / UDS 仅 /tmp / UDP 全放行由部署收紧 / MQTT 与 Cast 白名单空语义）。
#[test]
fn transport_config_defaults_match_spec() {
    let tcp = TcpForwardConfig::default();
    assert_eq!(tcp.targets, vec!["127.0.0.1:*".to_string()], "TCP 默认仅回环");
    assert_eq!(tcp.connect_timeout, Duration::from_secs(10));

    let udp = UdpSessionConfig::default();
    assert_eq!(udp.targets, vec!["*".to_string()], "UDP 默认全放行（单段通配不支持多星）");

    let uds = UdsForwardConfig::default();
    assert_eq!(uds.paths, vec!["/tmp/*".to_string()], "UDS 默认仅 /tmp");

    let mqtt = MqttGwConfig::default();
    assert_eq!(mqtt.broker, "127.0.0.1:1883");
    assert!(mqtt.pub_topics.is_empty() && mqtt.sub_topics.is_empty(), "MQTT 默认全拒");
    assert_eq!(mqtt.rate_window, Duration::from_secs(60));
    assert_eq!(mqtt.connect_timeout, Duration::from_secs(10));

    let cast = CastConfig::default();
    assert_eq!(cast.max_viewers, 3);
    assert_eq!(cast.max_sessions, 5, "cast 总并发 = 2 + max_viewers");
    assert_eq!(cast.session_timeout, Duration::from_secs(60 * 60));
    assert_eq!(cast.feedback_period, Duration::from_millis(500));
}

/// Given max_sessions=1 → When 第一个会话保持连接、第二个 open → Then 第二个立即报
/// "TP-001 会话超限"（上限核对在连接目标之前）；abort 后会话以 Ok 结束、名额释放。
#[tokio::test]
async fn tcp_session_limit_and_abort_semantics() {
    // 本机 echo 目标：让第一个会话保持连接占用名额
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                // 只保持连接不回写（占位即可）
                while (s.read(&mut buf).await).unwrap_or(0) > 0 {}
            });
        }
    });

    let cfg = TcpForwardConfig {
        limits: Limits { max_sessions: 1, ..Default::default() },
        ..Default::default()
    };
    let c = Arc::new(TcpForward::new(cfg));

    // 第一个会话：duplex 对端保持存活（若对端提前 drop，io.reader 立即 EOF 会话瞬间退出，
    // 名额会被释放，无法观测 TP-001），占住唯一名额（保持运行，不结束）
    let (keep1, b1) = tokio::io::duplex(1024);
    let c1 = c.clone();
    let addr1 = addr.clone();
    let h1 = tokio::spawn(async move {
        c1.open(ctx(1, &addr1, Limits::default()), SessionIo::new(Box::new(b1))).await
    });
    tokio::time::sleep(Duration::from_millis(150)).await; // 等待 connect 完成、guard 生效

    // 第二个会话：立即被 TP-001 拒绝（错误文本可定位）
    let (keep2, b2) = tokio::io::duplex(1024);
    let err = c
        .open(ctx(2, &addr, Limits::default()), SessionIo::new(Box::new(b2)))
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("TP-001") && msg.contains("会话超限"), "实际: {msg}");
    drop((keep1, keep2)); // 保持到断言之后，防止提前释放名额

    // abort 强制关闭：第一个会话以 Ok(()) 结束（FR-SESS-08 本地拆除路径）
    c.abort("1");
    tokio::time::timeout(Duration::from_secs(3), h1)
        .await
        .expect("abort 后会话应及时结束")
        .expect("join 不应 panic")
        .expect("abort 结束的会话应返回 Ok");

    // 名额已释放：第三个会话可正常 open（connect 成功进入搬运循环，随后 abort 收尾）
    let (keep3, b3) = tokio::io::duplex(1024);
    let addr3 = addr.clone();
    let h3 = tokio::spawn({
        let c = c.clone();
        async move { c.open(ctx(3, &addr3, Limits::default()), SessionIo::new(Box::new(b3))).await }
    });
    tokio::time::sleep(Duration::from_millis(150)).await;
    c.abort("3");
    tokio::time::timeout(Duration::from_secs(3), h3)
        .await
        .expect("abort 后会话应及时结束")
        .expect("join 不应 panic")
        .expect("重新 open 应成功");
    drop(keep3);
}

/// Given UDP 白名单外目标 → When open → Then 立即报 "UDP-002 资源不在白名单"
/// （核对在 bind/connect 之前：拒绝路径不产生任何出站连接，AC-M2-04 口径）。
#[tokio::test]
async fn udp_whitelist_rejects_before_any_socket() {
    let cfg = UdpSessionConfig {
        targets: vec!["127.0.0.1:*".into()],
        ..Default::default()
    };
    let c = UdpSession::new(cfg);
    // 8.8.8.8:53 是合法单播但不在白名单——必须被拒且不得实际发起 socket
    let err = c.open(ctx(1, "8.8.8.8:53", Limits::default()), todo_io()).await.unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("UDP-002") && msg.contains("白名单"), "实际: {msg}");
    assert!(!msg.contains("广播"), "白名单拒绝不应与广播/多播拒绝混淆: {msg}");
}
