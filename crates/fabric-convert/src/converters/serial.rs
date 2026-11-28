//! SerialTap —— 串口透传（PF v1.2 §6.5 / FR-CONV-05，协议名 /peercap/serial/1.0.0）
//!
//! - 参数（上层注入白名单）：设备路径、波特率（默认集合 9600/19200/38400/57600/115200）
//! - 数据帧原样透传，不做协议解析
//! - 独占：打开期间持设备锁；本机占用中返回设备忙（SER-003）
//! - 只读镜像缓冲为机制预留（上层决定开启；M2 透传面不引入额外依赖）

use std::sync::Arc;

use async_trait::async_trait;
use tokio_serial::SerialPortBuilderExt;

use crate::converter::{Converter, SessionCtx, SessionIo};
use crate::converters::{
    abort_register, abort_trigger, abort_unregister, pump_stream_to_io, whitelist_allows,
    whitelist_error, AbortMap, SessionGuard,
};
use crate::error::FabricError;

/// 默认波特率集合（PF 6.5）
pub const DEFAULT_BAUDS: &[u32] = &[9600, 19200, 38400, 57600, 115200];
const DEFAULT_BAUD: u32 = 115200;

/// SerialTap 约束参数（PF 6.5：上层注入）
#[derive(Debug, Clone)]
pub struct SerialTapConfig {
    /// 设备路径白名单（'*' 单段通配；默认仅 /dev/tty.* / /dev/ttyUSB* / /dev/ttyS*）
    pub devices: Vec<String>,
    /// 允许的波特率集合
    pub bauds: Vec<u32>,
    pub limits: crate::converter::Limits,
}

impl Default for SerialTapConfig {
    fn default() -> Self {
        Self {
            devices: vec![
                "/dev/ttyUSB*".into(),
                "/dev/ttyS*".into(),
                "/dev/tty.usb*".into(),
                "/dev/tty.*".into(),
            ],
            bauds: DEFAULT_BAUDS.to_vec(),
            limits: crate::converter::Limits::default(),
        }
    }
}

pub struct SerialTap {
    cfg: SerialTapConfig,
    aborts: AbortMap,
    active: Arc<std::sync::atomic::AtomicUsize>,
}

impl Default for SerialTap {
    fn default() -> Self {
        Self::new(SerialTapConfig::default())
    }
}

/// 资源参数解析：`path` 或 `path@baud`（缺省 115200）
pub(crate) fn parse_params(params: &str) -> Result<(String, u32), FabricError> {
    match params.rsplit_once('@') {
        None => Ok((params.to_string(), DEFAULT_BAUD)),
        Some((path, baud)) => {
            let baud: u32 = baud
                .parse()
                .map_err(|_| FabricError::Ser(format!("SER-002 波特率非法: {baud}")))?;
            Ok((path.to_string(), baud))
        }
    }
}

impl SerialTap {
    pub fn new(cfg: SerialTapConfig) -> Self {
        Self { cfg, aborts: Default::default(), active: Arc::new(0.into()) }
    }
}

#[async_trait]
impl Converter for SerialTap {
    fn proto(&self) -> &str {
        "/peercap/serial/1.0.0"
    }

    fn describe(&self) -> String {
        format!("SerialTap devices={:?} bauds={:?}", self.cfg.devices, self.cfg.bauds)
    }

    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        let (path, baud) = parse_params(&ctx.params)?;
        // 设备白名单 + 波特率集合核对（SER-002 参数非法）
        if !whitelist_allows(&self.cfg.devices, &path) {
            return Err(whitelist_error("SER", &path));
        }
        if !self.cfg.bauds.contains(&baud) {
            return Err(FabricError::Ser(format!(
                "SER-002 波特率不在允许集合: {baud}（{:?}）",
                self.cfg.bauds
            )));
        }
        let _guard =
            SessionGuard::acquire(&self.active, self.cfg.limits.max_sessions, "SER")?;

        // Gate 已通过（调度器保证）——此刻才打开设备；独占语义由 OS 设备锁承载
        let port = tokio_serial::new(&path, baud).open_native_async()
            .map_err(|e| {
                let msg = e.to_string();
                if msg.contains("Permission denied") || msg.contains("busy") || msg.contains("Busy") {
                    FabricError::Ser(format!("SER-003 设备忙或无权限: {path}: {msg}"))
                } else {
                    FabricError::Ser(format!("SER-001 设备打开失败 {path}: {msg}"))
                }
            })?;

        let abort = abort_register(&self.aborts, &ctx.session_id.to_string());
        // 数据帧原样透传，不做协议解析（PF 6.5）
        let r = pump_stream_to_io(io, port, &self.cfg.limits, &ctx.stats, abort, ctx.on_violation.clone()).await;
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

    fn ctx(params: &str) -> SessionCtx {
        SessionCtx {
            session_id: 1,
            peer: crate::peer::PeerId::new("12D3KooWPeer"),
            proto: "/peercap/serial/1.0.0".into(),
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

    #[test]
    fn params_parse() {
        assert_eq!(parse_params("/dev/ttyUSB0").unwrap(), ("/dev/ttyUSB0".into(), 115200));
        assert_eq!(parse_params("/dev/ttyUSB0@9600").unwrap(), ("/dev/ttyUSB0".into(), 9600));
        assert!(parse_params("/dev/tty@abc").is_err());
    }

    #[tokio::test]
    async fn baud_not_in_set_rejected() {
        let c = SerialTap::default();
        let err = c.open(ctx("/dev/tty.usbserial@1234"), io()).await.unwrap_err();
        assert!(err.to_string().contains("SER-002"), "实际: {err}");
    }

    #[tokio::test]
    async fn device_out_of_whitelist_rejected() {
        let c = SerialTap::default();
        let err = c.open(ctx("/home/user/device"), io()).await.unwrap_err();
        assert!(err.to_string().contains("SER"), "实际: {err}");
    }
}
