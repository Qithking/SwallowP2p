//! UdpSession —— 数据报会话化转发（PF v1.2 §6.3 / FR-CONV-03，协议名 /peercap/udp/1.0.0）
//!
//! - 会话表：(peer, dst) → socket 五元组（本实现每会话一条独立 socket；空闲 60s 回收）
//! - **仅出站**：禁止广播 / 多播目标（防反射放大）；socket `connect` 锁定目标——
//!   只接收来自目标地址的回包，源地址伪装不可达
//! - 限速按包速率（max_pps 默认 200）；会话时长上限默认 30min

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use tokio::net::UdpSocket;

use crate::converter::{Converter, Limits, SessionCtx, SessionIo, SessionStats};
use crate::converters::{
    abort_register, abort_trigger, abort_unregister, min_packet_interval, whitelist_allows,
    whitelist_error, AbortMap, AbortSignal, SessionGuard,
};
use crate::error::FabricError;
use crate::frame::{Frame, FrameKind};

/// UdpSession 约束参数（PF 6.3：上层注入）
#[derive(Debug, Clone)]
pub struct UdpSessionConfig {
    pub targets: Vec<String>,
    pub limits: Limits,
}

impl Default for UdpSessionConfig {
    fn default() -> Self {
        // '*' 单段通配语义（与 allow.toml 一致）不支持多星模式，默认全放行由白名单收紧
        Self { targets: vec!["*".into()], limits: Limits::default() }
    }
}

pub struct UdpSession {
    cfg: UdpSessionConfig,
    aborts: AbortMap,
    active: Arc<std::sync::atomic::AtomicUsize>,
}

impl Default for UdpSession {
    fn default() -> Self {
        Self::new(UdpSessionConfig::default())
    }
}

/// 目标合法性：禁广播 / 多播（PF 6.3 仅出站红线）
fn is_unicast(addr: SocketAddr) -> bool {
    match addr.ip() {
        std::net::IpAddr::V4(v4) => !(v4.is_broadcast() || v4.is_multicast() || v4.is_unspecified()),
        std::net::IpAddr::V6(v6) => !(v6.is_multicast() || v6.is_unspecified()),
    }
}

impl UdpSession {
    pub fn new(cfg: UdpSessionConfig) -> Self {
        Self { cfg, aborts: Default::default(), active: Arc::new(0.into()) }
    }
}

#[async_trait]
impl Converter for UdpSession {
    fn proto(&self) -> &str {
        "/peercap/udp/1.0.0"
    }

    fn describe(&self) -> String {
        format!("UdpSession targets={:?} pps={}", self.cfg.targets, self.cfg.limits.max_pps)
    }

    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        // 目标解析 + 仅出站校验（UDP-001 非法目标 / UDP-003 广播多播拒绝 / UDP-002 白名单拒绝）
        let addr: SocketAddr = ctx
            .params
            .parse()
            .map_err(|_| FabricError::Udp(format!("UDP-001 目标非法: {}", ctx.params)))?;
        if !is_unicast(addr) {
            return Err(FabricError::Udp(format!(
                // 广播/多播拒绝独立段位（UDP-003）：与白名单拒绝（UDP-002）语义分离，防反射放大是独立安全红线
                "UDP-003 广播/多播目标拒绝（防反射放大）: {addr}"
            )));
        }
        if !whitelist_allows(&self.cfg.targets, &ctx.params) {
            return Err(whitelist_error("UDP", &ctx.params));
        }
        let _guard = SessionGuard::acquire(&self.active, self.cfg.limits.max_sessions, "UDP")?;

        // connect 锁定五元组：仅接收目标回包（防源地址伪装）
        let bind: SocketAddr = if addr.is_ipv4() {
            SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), 0)
        } else {
            SocketAddr::new("::".parse().expect("ipv6 unspecified"), 0)
        };
        let socket = UdpSocket::bind(bind)
            .await
            .map_err(|e| FabricError::Udp(format!("UDP-003 socket 分配失败: {e}")))?;
        socket
            .connect(addr)
            .await
            .map_err(|e| FabricError::Udp(format!("UDP-003 connect 失败 {addr}: {e}")))?;

        let abort = abort_register(&self.aborts, &ctx.session_id.to_string());
        let r = pump_session_to_udp(io, socket, &self.cfg.limits, &ctx.stats, abort, ctx.on_violation.clone()).await;
        abort_unregister(&self.aborts, &ctx.session_id.to_string());
        r
    }

    fn abort(&self, session_id: &str) {
        abort_trigger(&self.aborts, session_id);
    }
}

/// 数据报泵：DATA 帧 ↔ UDP 数据报（一帧 = 一报；保边界）
async fn pump_session_to_udp(
    io: SessionIo,
    socket: UdpSocket,
    limits: &Limits,
    stats: &Arc<SessionStats>,
    abort: AbortSignal,
    on_violation: Option<Arc<dyn Fn(String) -> bool + Send + Sync>>,
) -> Result<(), FabricError> {
    let SessionIo { mut reader, mut writer } = io;
    let min_interval = min_packet_interval(limits.max_pps);
    let mut last_send = Instant::now() - min_interval;
    let deadline = Instant::now() + limits.session_timeout;
    let idle = limits.idle_timeout.min(limits.session_timeout);
    let mut buf = vec![0u8; 64 * 1024];

    let outcome: Result<(), FabricError> = loop {
        if Instant::now() >= deadline {
            break Err(FabricError::Udp("UDP-004 会话时长超限（30min）".into()));
        }
        let remain = deadline.saturating_duration_since(Instant::now()).min(idle);
        tokio::select! {
            _ = abort.notified() => break Ok(()),
            item = tokio::time::timeout(remain, reader.next()) => {
                match item {
                    // 空闲 60s 无任何方向流量 → 会话回收（PF 6.3 会话表空闲回收）
                    Err(_) => break Ok(()),
                    Ok(None) => break Ok(()),
                    Ok(Some(Err(e))) => {
                        // 帧解码失败计协议违规（FR-SESS-04）；达上限断连，否则继续
                        let disconnect =
                            on_violation.as_ref().map(|cb| cb(e.to_string())).unwrap_or(true);
                        if disconnect {
                            break Ok(());
                        }
                        true
                    }
                    Ok(Some(Ok(frame))) => match frame.kind {
                        FrameKind::Close => break Ok(()),
                        FrameKind::Data => {
                            // 包速率限制（max_pps）
                            let elapsed = last_send.elapsed();
                            if elapsed < min_interval {
                                tokio::time::sleep(min_interval - elapsed).await;
                            }
                            last_send = Instant::now();
                            stats.add_rx(frame.payload.len() as u64);
                            if socket.send(&frame.payload).await.is_err() {
                                break Ok(());
                            }
                            true
                        }
                        _ => true,
                    },
                }
            }
            n = socket.recv(&mut buf) => {
                match n {
                    Err(_) | Ok(0) => break Ok(()),
                    Ok(n) => {
                        stats.add_tx(n as u64);
                        let Ok(f) = Frame::data(buf[..n].to_vec()) else { break Ok(()) };
                        if writer.send(f).await.is_err() {
                            break Ok(());
                        }
                        true
                    }
                }
            }
        };
    };
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use crate::converter::SessionStats;
    use crate::frame::FrameCodec;
    use futures::{SinkExt, StreamExt};

    fn ctx(params: &str) -> SessionCtx {
        SessionCtx {
            session_id: 1,
            peer: crate::peer::PeerId::new("12D3KooWPeer"),
            proto: "/peercap/udp/1.0.0".into(),
            params: params.into(),
            limits: Limits::default(),
            stats: Arc::new(SessionStats::default()),
            on_violation: None,
        }
    }

    fn io() -> SessionIo {
        let (a, _b) = tokio::io::duplex(16);
        SessionIo::new(Box::new(a))
    }

    #[tokio::test]
    async fn broadcast_multicast_rejected() {
        let c = UdpSession::default();
        let e1 = c.open(ctx("255.255.255.255:53"), io()).await.unwrap_err();
        assert!(e1.to_string().contains("UDP-003"));
        let e2 = c.open(ctx("224.0.0.1:5353"), io()).await.unwrap_err();
        assert!(e2.to_string().contains("UDP-003"));
    }

    #[tokio::test]
    async fn illegal_target_rejected() {
        let c = UdpSession::default();
        assert!(c.open(ctx("not-an-addr"), io()).await.is_err());
    }

    /// 数据报会话回环：本机 UDP echo 服务 ↔ 帧通道（保边界核验）
    #[tokio::test]
    async fn datagram_session_echo() {
        let server = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = server.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            loop {
                if let Ok((n, from)) = server.recv_from(&mut buf).await {
                    let _ = server.send_to(&buf[..n], from).await;
                }
            }
        });

        let c = UdpSession::default();
        let (_a, b) = tokio::io::duplex(64 * 1024);
        let io = SessionIo::new(Box::new(b));
        let handle = tokio::spawn(async move { c.open(ctx(&target), io).await });
        let (ar, aw) = tokio::io::split(_a);
        let mut writer = tokio_util::codec::FramedWrite::new(aw, FrameCodec);
        let mut reader = tokio_util::codec::FramedRead::new(ar, FrameCodec);

        // 三条不同长度数据报 → 必须按原边界返回
        for msg in [&b"one"[..], b"two-two", b"three-three-three"] {
            writer
                .send(crate::frame::Frame::data(msg.to_vec()).unwrap())
                .await
                .unwrap();
        }
        let mut got = Vec::new();
        for _ in 0..3 {
            match tokio::time::timeout(Duration::from_secs(3), reader.next()).await {
                Ok(Some(Ok(f))) if f.kind == crate::frame::FrameKind::Data => got.push(f.payload),
                _ => break,
            }
        }
        assert_eq!(
            got,
            vec![b"one".to_vec(), b"two-two".to_vec(), b"three-three-three".to_vec()],
            "数据报边界必须逐报保持"
        );
        // 发 CLOSE 结束会话（否则等待空闲超时）
        writer
            .send(crate::frame::Frame::close("test done").unwrap())
            .await
            .unwrap();
        let _ = handle.await;
    }
}
