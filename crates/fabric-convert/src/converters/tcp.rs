//! TcpForward —— 端口转发（PF v1.2 §6.2 / FR-CONV-02，协议名 /peercap/tcp/1.0.0）
//!
//! 语义：对端在本机打开"远程端口镜像"（tunnel acceptor 监听），本地应用连镜像端口，
//! 流量经加密子流到达本机侧真实目标。**Gate 准入通过后才向目标发起真实连接**（AC-M2-04
//! 防探测：拒绝即不产生任何出站连接——拒绝路径由调度器承载，open 根本不会被调用）。

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::net::TcpStream;

use crate::converter::{Converter, Limits, SessionCtx, SessionIo};
use crate::converters::{
    abort_register, abort_trigger, abort_unregister, pump_stream_to_io, whitelist_allows,
    whitelist_error, AbortMap, SessionGuard,
};
use crate::error::FabricError;

/// TcpForward 约束参数（PF 6.2：上层注入；上层默认仅 127.0.0.1/32）
#[derive(Debug, Clone)]
pub struct TcpForwardConfig {
    /// 目标 host:port 白名单（'*' 单段通配；默认仅回环——FD-3）
    pub targets: Vec<String>,
    /// 连接超时
    pub connect_timeout: Duration,
    pub limits: Limits,
}

impl Default for TcpForwardConfig {
    fn default() -> Self {
        Self {
            targets: vec!["127.0.0.1:*".into()],
            connect_timeout: Duration::from_secs(10),
            limits: Limits::default(),
        }
    }
}

pub struct TcpForward {
    cfg: TcpForwardConfig,
    aborts: AbortMap,
    active: Arc<std::sync::atomic::AtomicUsize>,
}

impl Default for TcpForward {
    fn default() -> Self {
        Self::new(TcpForwardConfig::default())
    }
}

impl TcpForward {
    pub fn new(cfg: TcpForwardConfig) -> Self {
        Self { cfg, aborts: Default::default(), active: Arc::new(0.into()) }
    }
}

#[async_trait]
impl Converter for TcpForward {
    fn proto(&self) -> &str {
        "/peercap/tcp/1.0.0"
    }

    fn describe(&self) -> String {
        format!("TcpForward targets={:?} 并发={}", self.cfg.targets, self.cfg.limits.max_sessions)
    }

    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        // 白名单核对（FD-3：实现内禁止发起任何白名单外的本机连接）
        if !whitelist_allows(&self.cfg.targets, &ctx.params) {
            return Err(whitelist_error("TP", &ctx.params));
        }
        // 并发会话上限（TP-001）
        let _guard = SessionGuard::acquire(&self.active, self.cfg.limits.max_sessions, "TP")?;

        // Gate 已通过（调度器保证）——此刻才允许连接目标
        let target = TcpStream::connect(&ctx.params)
            .await
            .map_err(|e| FabricError::Tp(format!("TP-002 目标连接失败 {}: {e}", ctx.params)))?;
        target.set_nodelay(true).ok();

        let abort = abort_register(&self.aborts, &ctx.session_id.to_string());
        let r = pump_stream_to_io(io, target, &self.cfg.limits, &ctx.stats, abort, ctx.on_violation.clone()).await;
        abort_unregister(&self.aborts, &ctx.session_id.to_string());
        r
    }

    /// 强制关闭（Gate 撤回 / 本地拆除）
    fn abort(&self, session_id: &str) {
        abort_trigger(&self.aborts, session_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::{Registry, SessionStats};
    use crate::converters::OpenRequest;
    use crate::frame::FrameCodec;
    use futures::{SinkExt, StreamExt};
    use std::sync::atomic::AtomicU64;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn ctx(params: &str) -> SessionCtx {
        SessionCtx {
            session_id: 1,
            peer: crate::peer::PeerId::new("12D3KooWPeer"),
            proto: "/peercap/tcp/1.0.0".into(),
            params: params.into(),
            limits: Limits::default(),
            stats: Arc::new(SessionStats::default()),
            on_violation: None,
        }
    }

    #[tokio::test]
    async fn whitelist_rejects_non_loopback() {
        // 上层默认仅 127.0.0.1（PF 6.2）：外网目标必须在白名单显式授权
        let c = TcpForward::default();
        assert!(whitelist_allows(&c.cfg.targets, "127.0.0.1:9090"));
        assert!(!whitelist_allows(&c.cfg.targets, "10.0.0.5:22"));
        let err = c.open(ctx("10.0.0.5:22"), todo_io()).await.unwrap_err();
        assert!(err.to_string().contains("TP-002"), "实际: {err}");
    }

    #[tokio::test]
    async fn forward_loopback_echo_target() {
        // 本机真实目标：tokio echo TCP 服务 → 经 TcpForward 全链路透传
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

        let c = TcpForward::default();
        // 经内存双工管道模拟对端子流：一端写 DATA 帧，另一端由 converter 搬运到目标
        let (a, b) = tokio::io::duplex(64 * 1024);
        let io = SessionIo::new(Box::new(b));
        let handle = tokio::spawn(async move { c.open(ctx(&addr), io).await });
        let (ar, mut aw) = tokio::io::split(a);
        // 用 FrameCodec 写 open 后直写载荷（converter 收到帧即搬运）
        let mut writer = tokio_util::codec::FramedWrite::new(aw, FrameCodec);
        writer
            .send(crate::frame::Frame::data(b"hello-tcp".to_vec()).unwrap())
            .await
            .unwrap();
        let mut reader = tokio_util::codec::FramedRead::new(ar, FrameCodec);
        // 读取回显 DATA 帧
        let mut got = Vec::new();
        for _ in 0..20 {
            match tokio::time::timeout(Duration::from_secs(3), reader.next()).await {
                Ok(Some(Ok(f))) if f.kind == crate::frame::FrameKind::Data => {
                    got.extend_from_slice(&f.payload);
                    break;
                }
                Ok(Some(Ok(_))) => continue,
                _ => break,
            }
        }
        assert_eq!(got, b"hello-tcp");
        // 发 CLOSE 结束会话（否则等待空闲超时）
        writer
            .send(crate::frame::Frame::close("test done").unwrap())
            .await
            .unwrap();
        drop(writer);
        let _ = handle.await;
        let _ = Registry::new();
        let _ = OpenRequest::open("x");
        let _ = AtomicU64::new(0);
    }

    /// 占位 IO（白名单失败时 open 不会使用 IO）
    fn todo_io() -> SessionIo {
        let (a, _b) = tokio::io::duplex(16);
        SessionIo::new(Box::new(a))
    }
}
