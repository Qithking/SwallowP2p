//! UdsForward —— Unix socket / Named Pipe 转发（PF v1.2 §6.4 / FR-CONV-04，协议名 /peercap/uds/1.0.0）
//!
//! - `open {path}`：path 对白名单核对后再连接（转发语义与 TcpForward 相同，字节流双向）
//! - Windows 等价物为 Named Pipe（路径写 `\\.\pipe\name`）
//! - 默认会话 2、时长 30min（Limits::default）

use std::sync::Arc;

use async_trait::async_trait;

use crate::converter::{Converter, SessionCtx, SessionIo};
use crate::converters::{
    abort_register, abort_trigger, abort_unregister, pump_stream_to_io, whitelist_allows,
    whitelist_error, AbortMap, SessionGuard,
};
use crate::error::FabricError;

/// UdsForward 约束参数（PF 6.4：上层注入）
#[derive(Debug, Clone)]
pub struct UdsForwardConfig {
    /// socket 路径白名单（'*' 单段通配；默认仅 /tmp/ 下——最小暴露）
    pub paths: Vec<String>,
    pub limits: crate::converter::Limits,
}

impl Default for UdsForwardConfig {
    fn default() -> Self {
        Self { paths: vec!["/tmp/*".into()], limits: crate::converter::Limits::default() }
    }
}

pub struct UdsForward {
    cfg: UdsForwardConfig,
    aborts: AbortMap,
    active: Arc<std::sync::atomic::AtomicUsize>,
}

impl Default for UdsForward {
    fn default() -> Self {
        Self::new(UdsForwardConfig::default())
    }
}

impl UdsForward {
    pub fn new(cfg: UdsForwardConfig) -> Self {
        Self { cfg, aborts: Default::default(), active: Arc::new(0.into()) }
    }
}

/// 连接本机 socket：unix = UnixStream；windows = Named Pipe（`\\.\pipe\name`）
#[cfg(unix)]
async fn connect_path(path: &str) -> std::io::Result<tokio::net::UnixStream> {
    tokio::net::UnixStream::connect(path).await
}

#[cfg(windows)]
async fn connect_path(path: &str) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    // Named Pipe 等价语义（PF 6.4）：路径形如 \\.\pipe\name
    tokio::net::windows::named_pipe::ClientOptions::new().open(path)
}

/// 白名单路径核对（unix 强化）：请求路径与白名单条目两侧均先做 std::fs::canonicalize
/// 规范化再比较，防 /tmp 与 /private/tmp（macOS 符号链接）、相对路径、软链别名等绕过；
/// canonicalize 失败（路径不存在）视为不匹配（拒绝）。
/// 含 '*' 通配的条目：对 '*' 之前的目录前缀 canonicalize 后重写条目，再按原 glob 语义匹配。
#[cfg(unix)]
fn path_allows(rules: &[String], path: &str) -> bool {
    let Ok(real) = std::fs::canonicalize(path) else { return false };
    let real = real.to_string_lossy();
    rules.iter().any(|r| {
        let (prefix, wild) = match r.find('*') {
            Some(i) => (&r[..i], Some(&r[i..])),
            None => (r.as_str(), None),
        };
        // 条目规范化失败（目录不存在）→ 该条目不匹配（默认拒绝）
        let Ok(dir) = std::fs::canonicalize(prefix.trim_end_matches('/')) else { return false };
        let dir = dir.to_string_lossy();
        match wild {
            // 无通配：规范化后精确比较（保留原语义）
            None => real == dir,
            // 有通配：目录前缀规范化后重写条目，复用单段通配语义
            Some(w) => whitelist_allows(&[format!("{dir}{w}")], &real),
        }
    })
}

/// 非 unix（Named Pipe `\\.\pipe\name` 非文件系统实体）：保持原字符串匹配语义
#[cfg(not(unix))]
fn path_allows(rules: &[String], path: &str) -> bool {
    whitelist_allows(rules, path)
}

#[async_trait]
impl Converter for UdsForward {
    fn proto(&self) -> &str {
        "/peercap/uds/1.0.0"
    }

    fn describe(&self) -> String {
        format!("UdsForward paths={:?} 并发={}", self.cfg.paths, self.cfg.limits.max_sessions)
    }

    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        if !path_allows(&self.cfg.paths, &ctx.params) {
            return Err(whitelist_error("UDS", &ctx.params));
        }
        let _guard =
            SessionGuard::acquire(&self.active, self.cfg.limits.max_sessions, "UDS")?;

        // Gate 已通过（调度器保证）——此刻才允许连接 socket
        let sock = connect_path(&ctx.params)
            .await
            .map_err(|e| FabricError::Uds(format!("UDS-001 socket 连接失败 {}: {e}", ctx.params)))?;

        let abort = abort_register(&self.aborts, &ctx.session_id.to_string());
        let r =
            pump_stream_to_io(io, sock, &self.cfg.limits, &ctx.stats, abort, ctx.on_violation.clone()).await;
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
    use crate::frame::FrameCodec;
    use futures::{SinkExt, StreamExt};

    fn ctx(params: &str) -> SessionCtx {
        SessionCtx {
            session_id: 1,
            peer: crate::peer::PeerId::new("12D3KooWPeer"),
            proto: "/peercap/uds/1.0.0".into(),
            params: params.into(),
            limits: crate::converter::Limits::default(),
            stats: Arc::new(SessionStats::default()),
            on_violation: None,
        }
    }

    fn io() -> SessionIo {
        let (a, _b) = tokio::io::duplex(16);
        SessionIo::new(Box::new(a))
    }

    #[tokio::test]
    async fn whitelist_rejects_out_of_tmp() {
        let c = UdsForward::default();
        let err = c.open(ctx("/var/run/docker.sock"), io()).await.unwrap_err();
        assert!(err.to_string().contains("UDS-002"), "实际: {err}");
    }

    /// canonicalize 强化回归：经白名单目录内的符号链接别名指向白名单外目标 → 拒绝（UDS-002）
    /// （旧字符串直比会放行 dir_in/alias，实际连接到白名单外的 secret.sock）
    #[cfg(unix)]
    #[tokio::test]
    async fn whitelist_rejects_symlink_alias_escape() {
        let base = std::env::temp_dir().join(format!("fabric-uds-alias-{}", std::process::id()));
        let dir_in = base.join("in"); // 白名单目录
        let dir_out = base.join("out"); // 白名单外目录
        std::fs::create_dir_all(&dir_in).unwrap();
        std::fs::create_dir_all(&dir_out).unwrap();
        // 白名单外真实文件 + 白名单目录内的别名符号链接
        let secret = dir_out.join("secret.sock");
        std::fs::write(&secret, b"").unwrap();
        let alias = dir_in.join("alias");
        let _ = std::fs::remove_file(&alias);
        std::os::unix::fs::symlink(&secret, &alias).unwrap();

        let c = UdsForward::new(crate::converters::UdsForwardConfig {
            paths: vec![format!("{}*", dir_in.display())],
            ..Default::default()
        });
        let err = c.open(ctx(alias.to_str().unwrap()), io()).await.unwrap_err();
        assert!(err.to_string().contains("UDS-002"), "符号链接穿越应被拒绝，实际: {err}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// canonicalize 强化不误拒合法路径：别名目录（符号链接指向白名单目录）内的真实文件
    /// 规范化后命中白名单 → 白名单通过，错误发生在连接阶段（UDS-001）
    #[cfg(unix)]
    #[tokio::test]
    async fn whitelist_allows_canonicalized_real_path() {
        let base = std::env::temp_dir().join(format!("fabric-uds-canon-{}", std::process::id()));
        let dir_real = base.join("real");
        std::fs::create_dir_all(&dir_real).unwrap();
        let real = dir_real.join("real.sock");
        std::fs::write(&real, b"").unwrap(); // 普通文件：白名单可过、connect 必失败
        let link_dir = base.join("link");
        let _ = std::fs::remove_file(&link_dir);
        std::os::unix::fs::symlink(&dir_real, &link_dir).unwrap();

        let c = UdsForward::new(crate::converters::UdsForwardConfig {
            paths: vec![format!("{}*", dir_real.display())],
            ..Default::default()
        });
        let err = c
            .open(ctx(link_dir.join("real.sock").to_str().unwrap()), io())
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(!msg.contains("UDS-002"), "规范化后不应误拒，实际: {msg}");
        assert!(msg.contains("UDS-001"), "应放行到连接阶段（UDS-001），实际: {msg}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn forward_unix_echo_socket() {
        // 本机 UDS echo 服务 → 经 UdsForward 全链路透传
        let dir = std::env::temp_dir().join(format!("fabric-uds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("echo.sock");
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else { return };
                tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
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

        // 白名单按测试目录注入（默认 /tmp/*；macOS temp_dir 在 /var/folders 下）
        let c = UdsForward::new(crate::converters::UdsForwardConfig {
            paths: vec![format!("{}*", dir.display())],
            ..Default::default()
        });
        let (a, b) = tokio::io::duplex(64 * 1024);
        let io = SessionIo::new(Box::new(b));
        let handle = tokio::spawn(async move { c.open(ctx(path.to_str().unwrap()), io).await });
        let (ar, aw) = tokio::io::split(a);
        let mut writer = tokio_util::codec::FramedWrite::new(aw, FrameCodec);
        writer
            .send(crate::frame::Frame::data(b"hello-uds".to_vec()).unwrap())
            .await
            .unwrap();
        let mut reader = tokio_util::codec::FramedRead::new(ar, FrameCodec);
        let mut got = Vec::new();
        // 原循环两分支均 break（clippy never_loop）：等价改写为单次超时读取
        if let Ok(Some(Ok(f))) =
            tokio::time::timeout(std::time::Duration::from_secs(3), reader.next()).await
        {
            if f.kind == crate::frame::FrameKind::Data {
                got.extend_from_slice(&f.payload);
            }
        }
        assert_eq!(got, b"hello-uds");
        // 发 CLOSE 结束会话（否则等待空闲超时）
        writer
            .send(crate::frame::Frame::close("test done").unwrap())
            .await
            .unwrap();
        let _ = handle.await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
