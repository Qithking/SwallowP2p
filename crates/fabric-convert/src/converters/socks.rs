//! SocksProxy —— 对端流量代理（PF v1.3 §6.13 / FR-CONV-12，协议名 /peercap/socks/1.0.0）
//!
//! 语义：提供端授权（Gate 白名单 proto=socks + target 单星通配）后，消费端经本地
//! SOCKS5 监听把 CONNECT 请求译为 open 信封（target=host:port），本转换器行为与
//! TcpForward 同款：Gate 准入通过后连接上游 + 双向搬运。目标解析在消费端完成，
//! 本侧不感知 SOCKS5 字节语义（那是消费端本地协议态）。

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::net::TcpStream;

use super::{
    abort_register, abort_trigger, abort_unregister, pump_stream_to_io, whitelist_allows,
    whitelist_error, AbortMap, SessionGuard,
};
use crate::converter::{Converter, Limits, SessionCtx, SessionIo};
use crate::error::FabricError;

/// SocksProxy 约束参数（与 TcpForward 同构：Gate 管准入，本白名单为 FD-3 纵深防御）
#[derive(Debug, Clone)]
pub struct SocksProxyConfig {
    /// 目标 host:port 白名单（'*' 单段通配；默认仅回环——FD-3）
    pub targets: Vec<String>,
    /// 连接超时
    pub connect_timeout: Duration,
    pub limits: Limits,
}

impl Default for SocksProxyConfig {
    fn default() -> Self {
        Self {
            targets: vec!["127.0.0.1:*".into()],
            connect_timeout: Duration::from_secs(10),
            limits: Limits::default(),
        }
    }
}

pub struct SocksProxy {
    cfg: SocksProxyConfig,
    aborts: AbortMap,
    active: Arc<std::sync::atomic::AtomicUsize>,
}

impl Default for SocksProxy {
    /// Registry::builtin() 注册口径（PF 6.1 / 6.13）：default 配置 = 仅回环纵深防御
    fn default() -> Self {
        Self {
            cfg: SocksProxyConfig::default(),
            aborts: Default::default(),
            active: Arc::new(0.into()),
        }
    }
}

#[async_trait]
impl Converter for SocksProxy {
    fn proto(&self) -> &str {
        "/peercap/socks/1.0.0"
    }

    fn describe(&self) -> String {
        format!(
            "SocksProxy targets={:?} 并发={}",
            self.cfg.targets, self.cfg.limits.max_sessions
        )
    }

    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        // 白名单核对（FD-3：实现内禁止发起任何白名单外的本机连接）
        if !whitelist_allows(&self.cfg.targets, &ctx.params) {
            return Err(whitelist_error("SK", &ctx.params));
        }
        // 并发会话上限（SK-001）
        let _guard = SessionGuard::acquire(&self.active, self.cfg.limits.max_sessions, "SK")?;

        // Gate 已通过（调度器保证）——此刻才允许连接目标
        let target = TcpStream::connect(&ctx.params)
            .await
            .map_err(|e| FabricError::Sk(format!("SK-003 上游连接失败 {}: {e}", ctx.params)))?;
        target.set_nodelay(true).ok();

        let abort = abort_register(&self.aborts, &ctx.session_id.to_string());
        let r = pump_stream_to_io(io, target, &self.cfg.limits, &ctx.stats, abort, ctx.on_violation.clone()).await;
        abort_unregister(&self.aborts, &ctx.session_id.to_string());
        r
    }

    fn abort(&self, session_id: &str) {
        abort_trigger(&self.aborts, session_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::SessionStats;
    use crate::frame::{Frame, FrameCodec, FrameKind};
    use futures::{SinkExt, StreamExt};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_util::codec::{FramedRead, FramedWrite};

    fn ctx(params: &str) -> SessionCtx {
        SessionCtx {
            session_id: 1,
            peer: crate::peer::PeerId::new("12D3KooWPeer"),
            proto: "/peercap/socks/1.0.0".into(),
            params: params.into(),
            limits: Limits::default(),
            stats: Arc::new(SessionStats::default()),
            on_violation: None,
        }
    }

    /// 内嵌 echo TCP 上游（同 tcp.rs 测试样板）
    async fn echo_upstream() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else { return };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    loop {
                        match s.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if s.write_all(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn whitelist_rejects_out_of_scope_target() {
        // FD-3 纵深防御：默认仅回环，出站范围由 Gate（proto=socks + target 模板）控制
        let c = SocksProxy { cfg: SocksProxyConfig::default(), aborts: Default::default(), active: Arc::new(0.into()) };
        let err = c.open(ctx("10.0.0.5:443"), todo_io()).await.unwrap_err();
        assert!(err.to_string().contains("SK-002"), "实际: {err}");
    }

    #[tokio::test]
    async fn proxy_loopback_echo_target() {
        // SOCKS CONNECT 已被消费端译为 open 信封 target=host:port：全链路透传 echo
        let addr = echo_upstream().await;
        let c = SocksProxy { cfg: SocksProxyConfig::default(), aborts: Default::default(), active: Arc::new(0.into()) };
        let (a, b) = tokio::io::duplex(64 * 1024);
        let io = SessionIo::new(Box::new(b));
        let handle = tokio::spawn(async move { c.open(ctx(&addr), io).await });
        let (ar, aw) = tokio::io::split(a);
        let mut writer = FramedWrite::new(aw, FrameCodec);
        writer
            .send(Frame::data(b"hello-socks".to_vec()).unwrap())
            .await
            .unwrap();
        let mut reader = FramedRead::new(ar, FrameCodec);
        let mut got = Vec::new();
        for _ in 0..20 {
            match tokio::time::timeout(Duration::from_secs(3), reader.next()).await {
                Ok(Some(Ok(f))) if f.kind == FrameKind::Data => {
                    got.extend_from_slice(&f.payload);
                    break;
                }
                Ok(Some(Ok(_))) => continue,
                _ => break,
            }
        }
        assert_eq!(got, b"hello-socks");
        writer
            .send(Frame::close("socks test done").unwrap())
            .await
            .unwrap();
        drop(writer);
        let _ = handle.await;
    }

    /// 占位 IO（白名单失败时 open 不会使用 IO）
    fn todo_io() -> SessionIo {
        let (a, _b) = tokio::io::duplex(16);
        SessionIo::new(Box::new(a))
    }
}
