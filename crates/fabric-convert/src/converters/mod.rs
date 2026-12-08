//! M2 传输类转换器（PF v1.2 §6.2~6.5 / FR-CONV-02~05）：
//! - TcpForward（/peercap/tcp/1.0.0）端口转发
//! - UdpSession（/peercap/udp/1.0.0）数据报会话化转发（仅出站）
//! - UdsForward（/peercap/uds/1.0.0）Unix socket / Named Pipe 转发
//! - SerialTap（/peercap/serial/1.0.0）串口透传
//!
//! M3 网关类转换器（PF §6.8/§6.9）：
//! - HttpGw（/peercap/httpapi/1.0.0）HTTP 反向代理网关：base 为必填部署参数且构造期即校验
//!   （PF 6.8），不进 Registry::builtin()，部署方/CLI 构造后显式注册
//! - MqttGw（/peercap/mqtt/1.0.0）MQTT broker 受控访问网关：纳入 builtin（default 配置
//!   白名单空=全拒）；需定制 broker/白名单的部署方用 MqttGw::new(cfg) 显式构造注册
//!
//! 约定（PF 6.1）：open 只做资源适配与搬运；白名单内资源才可连接（FD-3 第三道防线）；
//! 数据面只做搬运与流控，零授权语义。

pub mod http;
pub mod mqtt;
pub mod print;
pub mod cast;
pub mod socks;
pub mod tcp;
pub mod udp;
pub mod uds;

#[cfg(feature = "serial")]
pub mod serial;

#[cfg(feature = "usb")]
pub mod usb;

pub use http::{DnsResolver, HttpApiRequest, HttpApiResponse, HttpGw, HttpGwConfig, TokioResolver};
pub use mqtt::{MqttGw, MqttGwConfig};
pub use print::{
    JobState, PrintBackend, PrintGw, PrintGwConfig, PrintRequest, PrintResponse, PrinterInfo,
};
// CupsBackend 依赖 CUPS 命令行（lpstat/lp），仅 macOS/Linux 可用；PrintGw 主体跨平台编译（backend 注入）
#[cfg(not(windows))]
pub use print::CupsBackend;
pub use cast::{
    CastConfig, CastEvent, CastHub, Feedback, FeedbackSlot, FrameSink, ProviderEvent, StreamCast,
    CAST_HEADER_LEN, frame_header, parse_frame_header,
};
pub use tcp::{TcpForward, TcpForwardConfig};
pub use socks::{SocksProxy, SocksProxyConfig};
pub use udp::{UdpSession, UdpSessionConfig};
pub use uds::{UdsForward, UdsForwardConfig};
#[cfg(feature = "serial")]
pub use serial::{SerialTap, SerialTapConfig};
#[cfg(feature = "usb")]
pub use usb::{UsbEvent, UsbTap, UsbTapConfig, UsbRequest, USB_RESP_HEADER_LEN, USB_REQ_HEADER_LEN};

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::converter::{Limits, SessionCtx, SessionIo, SessionStats};
use crate::error::FabricError;
use crate::frame::{Frame, FrameKind};

/// 会话中止信号（Gate 撤回 / 本地拆除 / 优雅停机经 Converter::abort 触发）
pub type AbortSignal = Arc<tokio::sync::Notify>;

/// 传输类转换器 open 信封（对端 → 本机首帧：META 承载的 JSON）。
/// 线上契约（附录B 扩展）：META `{"op":"open","target":...}`；本机准入通过后回 META
/// `{"op":"open","status":"ok"}`，拒绝走 CLOSE 帧——拒绝路径不产生任何出站连接（AC-M2-04）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenRequest {
    pub op: String,
    pub target: String,
}

impl OpenRequest {
    pub fn open(target: impl Into<String>) -> Self {
        Self { op: "open".into(), target: target.into() }
    }

    pub fn ok() -> Self {
        Self { op: "open".into(), target: "ok".into() }
    }

    /// 从 META 帧载荷解析（非法载荷即协议违规）
    pub fn parse(payload: &[u8]) -> Result<Self, FabricError> {
        serde_json::from_slice(payload)
            .map_err(|e| FabricError::ProtocolViolation(format!("open 信封非法: {e}")))
    }

    pub fn encode(&self) -> Result<Frame, FabricError> {
        Ok(Frame::new(
            FrameKind::Meta,
            0,
            serde_json::to_vec(self).map_err(|e| FabricError::Config(e.to_string()))?,
        )?)
    }
}

/// 资源白名单核对（'*' 单段通配；语义与 allow.toml 一致）
pub(crate) fn whitelist_allows(rules: &[String], resource: &str) -> bool {
    rules.iter().any(|r| crate::allowfile::glob_single_star(r, resource))
}

/// 读一帧（空闲超时结束会话）；CLOSE → Some(Close 帧) 由调用方分派；解码错误 → 协议违规。
/// （request-response 类转换器共用：HttpGw / PrintGw，PF 附录B 帧契约）
pub(crate) async fn read_frame(
    reader: &mut tokio_util::codec::FramedRead<
        tokio::io::ReadHalf<crate::converter::RawStream>,
        crate::frame::FrameCodec,
    >,
    idle: Duration,
) -> Result<Option<Frame>, FabricError> {
    match tokio::time::timeout(idle, reader.next()).await {
        Err(_) => Ok(None), // 空闲超时：会话自然结束
        Ok(None) => Ok(None),
        Ok(Some(Err(e))) => Err(FabricError::ProtocolViolation(format!("NET-003 帧解码失败: {e}"))),
        Ok(Some(Ok(f))) => Ok(Some(f)),
    }
}

/// 读取请求体：DATA 帧序列累计 declared_len 字节（提前 EOM / 超量均计违规）。
/// 缓冲硬上限 max：超出部分不进缓冲（丢弃）但继续收完声明长度，保持帧流同步，
/// 供调用方按信封声明回 413/PRINT-003（防恶意超大声明无上限累积内存）。
pub(crate) async fn read_body(
    reader: &mut tokio_util::codec::FramedRead<
        tokio::io::ReadHalf<crate::converter::RawStream>,
        crate::frame::FrameCodec,
    >,
    declared_len: usize,
    max: usize,
    idle: Duration,
) -> Result<Vec<u8>, FabricError> {
    let mut body = Vec::with_capacity(declared_len.min(max).min(64 * 1024));
    let mut total: usize = 0; // 实收字节总数（含被上限钳制丢弃的部分）
    while total < declared_len {
        let Some(f) = read_frame(reader, idle).await? else {
            return Err(FabricError::ProtocolViolation(
                "NET-003 body 未收完对端即关闭".into(),
            ));
        };
        match f.kind {
            FrameKind::Data => {
                total += f.payload.len();
                if total > declared_len {
                    return Err(FabricError::ProtocolViolation(
                        "NET-003 请求体超信封 body_len".into(),
                    ));
                }
                // 缓冲硬上限：超出 max 的载荷不进缓冲（丢弃），流继续收完保持同步
                let room = max.saturating_sub(body.len());
                body.extend_from_slice(&f.payload[..f.payload.len().min(room)]);
                if f.is_eom() && total < declared_len {
                    return Err(FabricError::ProtocolViolation(
                        "NET-003 提前 EOM（body 不完整）".into(),
                    ));
                }
            }
            FrameKind::Close => {
                return Err(FabricError::ProtocolViolation(
                    "NET-003 body 未收完收到 CLOSE".into(),
                ))
            }
            _ => {
                return Err(FabricError::ProtocolViolation(
                    "NET-003 body 期间出现非 DATA 帧".into(),
                ))
            }
        }
    }
    Ok(body)
}

/// 限速门（PF 5.2 令牌桶；0 = 不限速）
pub(crate) struct RateGate {
    inner: Option<std::sync::Mutex<crate::backpressure::TokenBucket>>,
}

impl RateGate {
    pub fn new(bandwidth_bps: u64) -> Self {
        Self {
            inner: if bandwidth_bps > 0 {
                Some(std::sync::Mutex::new(crate::backpressure::TokenBucket::new(bandwidth_bps)))
            } else {
                None
            },
        }
    }

    /// 按限速等待配额
    pub async fn take(&self, n: usize) {
        let Some(bucket) = &self.inner else { return };
        loop {
            let wait = {
                let mut b = bucket.lock().expect("poisoned");
                let (_granted, wait) = b.take(n);
                wait
            };
            if wait.is_zero() {
                return;
            }
            tokio::time::sleep(wait).await;
        }
    }
}

/// 通用双向搬运（TcpForward / UdsForward / SerialTap 共用）：
/// 对端统一帧（SessionIo）↔ 本机资源原始字节流；空闲超时结束会话（PF 6.2 空闲 5min）。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn pump_stream_to_io<T>(
    io: SessionIo,
    target: T,
    limits: &Limits,
    stats: &Arc<SessionStats>,
    abort: AbortSignal,
    on_violation: Option<Arc<dyn Fn(String) -> bool + Send + Sync>>,
) -> Result<(), FabricError>
where
    T: AsyncRead + AsyncWrite + Unpin + Send,
{
    let SessionIo { reader, writer } = io;
    let rate = Arc::new(RateGate::new(limits.bandwidth_bps));
    let (mut tr, mut tw) = tokio::io::split(target);
    let idle = limits.idle_timeout;

    // 方向一：对端 DATA 帧 → 本机资源（bytes_rx 记对端发来的载荷）
    let rate_up = rate.clone();
    let stats_up = stats.clone();
    let abort_up = abort.clone();
    let up = async move {
        let mut reader = reader;
        loop {
            let frame = tokio::select! {
                _ = abort_up.notified() => break,
                item = tokio::time::timeout(idle, reader.next()) => match item {
                    Err(_) => break, // 空闲超时（PF 6.2）
                    Ok(None) => break, // 对端关闭
                    Ok(Some(Err(e))) => {
                        // 帧解码失败计协议违规（FR-SESS-04）；达上限断连，否则继续
                        let disconnect =
                            on_violation.as_ref().map(|cb| cb(e.to_string())).unwrap_or(true);
                        if disconnect {
                            break;
                        }
                        continue;
                    }
                    Ok(Some(Ok(f))) => f,
                }
            };
            match frame.kind {
                FrameKind::Close => break,
                FrameKind::Data => {
                    let n = frame.payload.len();
                    stats_up.add_rx(n as u64);
                    rate_up.take(n).await;
                    if tw.write_all(&frame.payload).await.is_err() {
                        break;
                    }
                }
                // Ping 资源侧无对位；ACK/META 不影响 DATA 序
                _ => {}
            }
        }
        let _ = tw.shutdown().await;
    };

    // 方向二：本机资源 → 对端 DATA 帧（bytes_tx 记发往对端的载荷）
    let rate_down = rate.clone();
    let stats_down = stats.clone();
    let down = async move {
        let mut writer = writer;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = tokio::select! {
                _ = abort.notified() => break,
                n = tokio::time::timeout(idle, tr.read(&mut buf)) => match n {
                    Err(_) => break,
                    Ok(Err(_)) | Ok(Ok(0)) => break,
                    Ok(Ok(n)) => n,
                }
            };
            stats_down.add_tx(n as u64);
            rate_down.take(n).await;
            let Ok(f) = Frame::data(buf[..n].to_vec()) else { break };
            if writer.send(f).await.is_err() {
                break;
            }
        }
        let _ = writer.flush().await;
    };

    tokio::join!(up, down);
    Ok(())
}

/// 会话计数 guard：并发会话上限（PF 6.2 默认 2）
pub(crate) struct SessionGuard {
    count: Arc<std::sync::atomic::AtomicUsize>,
}

impl SessionGuard {
    /// 超限返回 Err（错误段位见 seg 描述）
    pub fn acquire(
        count: &Arc<std::sync::atomic::AtomicUsize>,
        max: usize,
        seg: &'static str,
    ) -> Result<Self, FabricError> {
        let prev = count.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if prev + 1 > max {
            count.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            return Err(FabricError::Config(format!("{seg}-001 会话超限（并发上限 {max}）")));
        }
        Ok(Self { count: count.clone() })
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.count.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// 中止信号登记表：session_id → 信号；abort(session_id) 触发会话自管循环退出
pub(crate) type AbortMap = std::sync::Mutex<std::collections::HashMap<String, AbortSignal>>;

/// 登记 / 注销 / 触发（转换器共用；三个方法映射 Converter::abort 语义）
pub(crate) fn abort_register(map: &AbortMap, sid: &str) -> AbortSignal {
    let sig = Arc::new(tokio::sync::Notify::new());
    map.lock().expect("poisoned").insert(sid.to_string(), sig.clone());
    sig
}

pub(crate) fn abort_unregister(map: &AbortMap, sid: &str) {
    map.lock().expect("poisoned").remove(sid);
}

pub(crate) fn abort_trigger(map: &AbortMap, sid: &str) {
    if let Some(sig) = map.lock().expect("poisoned").remove(sid) {
        sig.notify_waiters();
    }
}

/// 白名单拒绝的统一错误（各转换器带各自段位）
pub(crate) fn whitelist_error(seg: &'static str, resource: &str) -> FabricError {
    FabricError::Config(format!(
        "{seg}-002 资源不在白名单: {resource}（FD-3：白名单外禁止发起本机连接）"
    ))
}

/// TcpForward / SocksProxy 共用 open 主体（PF 6.2 / 6.13 同款行为）：
/// 白名单核对（FD-3）→ 并发上限 → 连接上游 → 双向搬运 + abort 登记注销。
/// `seg` = 错误段位前缀（"TP"/"SK"）；`connect_err` = 上游连接失败的 FabricError
/// 构造（变体与文案差异由调用方承载）。参数为两转换器实例与 cfg 的直传映射，
/// 显式豁免参数数上限告警（同 cli tunnel_open 口径）。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn tcp_relay_open(
    targets: &[String],
    limits: &Limits,
    active: &Arc<std::sync::atomic::AtomicUsize>,
    aborts: &AbortMap,
    ctx: &SessionCtx,
    io: SessionIo,
    seg: &'static str,
    connect_err: impl FnOnce(String, std::io::Error) -> FabricError,
) -> Result<(), FabricError> {
    // 白名单核对（FD-3：实现内禁止发起任何白名单外的本机连接）
    if !whitelist_allows(targets, &ctx.params) {
        return Err(whitelist_error(seg, &ctx.params));
    }
    // 并发会话上限（seg-001）
    let _guard = SessionGuard::acquire(active, limits.max_sessions, seg)?;

    // Gate 已通过（调度器保证）——此刻才允许连接目标
    let target = tokio::net::TcpStream::connect(&ctx.params)
        .await
        .map_err(|e| connect_err(ctx.params.clone(), e))?;
    target.set_nodelay(true).ok();

    let abort = abort_register(aborts, &ctx.session_id.to_string());
    let r = pump_stream_to_io(io, target, limits, &ctx.stats, abort, ctx.on_violation.clone()).await;
    abort_unregister(aborts, &ctx.session_id.to_string());
    r
}

/// RPM/消息速率滑窗限速（governor 滑窗口径：窗口内事件计数，超限等待至最早事件滑出）。
/// HttpGw（请求速率）与 MqttGw（PUBLISH 速率）共用；承载方用 tokio Mutex（std Guard 跨 await 非法）。
pub(crate) struct RateWindow {
    max: u32,
    window: Duration,
    events: std::collections::VecDeque<Instant>,
}

impl RateWindow {
    pub(crate) fn new(max: u32, window: Duration) -> Self {
        Self { max, window, events: std::collections::VecDeque::new() }
    }

    /// 窗口清理 + 配额获取；无配额则等待（滑动窗口滑出最早事件后放行）
    pub(crate) async fn acquire(&mut self) {
        loop {
            let now = Instant::now();
            while self
                .events
                .front()
                .is_some_and(|t| now.duration_since(*t) >= self.window)
            {
                self.events.pop_front();
            }
            if (self.events.len() as u32) < self.max {
                self.events.push_back(now);
                return;
            }
            let earliest = *self.events.front().expect("non-empty");
            let wait = self
                .window
                .saturating_sub(now.duration_since(earliest))
                + Duration::from_millis(5);
            tokio::time::sleep(wait).await;
        }
    }
}

/// 限速等待的安全最小间隔（防除零）
pub(crate) fn min_packet_interval(pps: u32) -> Duration {
    Duration::from_secs_f64(1.0 / (pps.max(1) as f64))
}

// ---------- 单测（2026-11-30 缺口补齐：白名单语义 / 中止登记表 / 帧读取边界） ----------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{FLAG_EOM, MAX_PAYLOAD_BYTES};
    use futures::SinkExt;
    use tokio::io::AsyncWriteExt;

    /// 白名单 '*' 单段通配语义（与 allow.toml glob 一致）
    #[test]
    fn whitelist_allows_glob_semantics() {
        assert!(whitelist_allows(&["127.0.0.1:9090".to_string()], "127.0.0.1:9090"), "精确匹配");
        assert!(whitelist_allows(&["HP-*".to_string()], "HP-LaserJet-1"), "单星前缀通配");
        assert!(whitelist_allows(&["*".to_string()], "anything"), "裸单星 = 任意资源");
        assert!(!whitelist_allows(&["HP-*".to_string()], "Canon-MX922"), "前缀不匹配拒绝");
        assert!(!whitelist_allows(&[], "any"), "空规则全拒");
    }

    /// 中止登记表生命周期：登记 → 触发（唤醒 waiter 并移除条目）→ 注销后触发无效
    #[tokio::test]
    async fn abort_map_lifecycle() {
        let map: AbortMap = std::sync::Mutex::new(std::collections::HashMap::new());
        let sig = abort_register(&map, "s1");
        let _other = abort_register(&map, "s2"); // 另一会话互不影响
        let wait = sig.notified(); // waiter 须在 trigger 前注册
        abort_trigger(&map, "s1");
        tokio::time::timeout(Duration::from_millis(100), wait)
            .await
            .expect("abort 触发应唤醒 waiter");

        // 触发即移除：重复 trigger 无副作用
        abort_trigger(&map, "s1");

        // 注销后触发不再通知
        let sig3 = abort_register(&map, "s3");
        abort_unregister(&map, "s3");
        let wait3 = sig3.notified();
        abort_trigger(&map, "s3");
        assert!(
            tokio::time::timeout(Duration::from_millis(20), wait3).await.is_err(),
            "注销后触发不得唤醒"
        );
    }

    /// read_frame 三分支：空闲超时 → None；对端关闭 → None；非法帧声明 → NET-003
    #[tokio::test]
    async fn read_frame_idle_eof_and_violation() {
        // 空闲（无数据、未关闭）→ None（会话自然结束语义）
        let (a, _b) = tokio::io::duplex(64);
        let io = crate::converter::SessionIo::new(Box::new(a));
        let mut reader = io.reader;
        assert!(matches!(read_frame(&mut reader, Duration::from_millis(30)).await, Ok(None)));

        // 对端关闭（EOF）→ None
        let (a, b) = tokio::io::duplex(64);
        drop(b);
        let io = crate::converter::SessionIo::new(Box::new(a));
        let mut reader = io.reader;
        assert!(matches!(read_frame(&mut reader, Duration::from_millis(100)).await, Ok(None)));

        // 非法帧声明（> MAX_PAYLOAD_BYTES）→ NET-003 协议违规
        let (mut a, b) = tokio::io::duplex(64);
        a.write_all(&((MAX_PAYLOAD_BYTES + 1) as u32).to_le_bytes()).await.unwrap();
        drop(a); // 关闭写端驱动 FramedRead 刷入缓冲
        let io = crate::converter::SessionIo::new(Box::new(b));
        let mut reader = io.reader;
        let err = read_frame(&mut reader, Duration::from_millis(100)).await.unwrap_err();
        assert!(err.to_string().contains("NET-003"), "非法声明应计协议违规: {err}");
    }

    /// read_body 边界：正常累计 / 提前 EOM 违规 / 超声明违规 / 超上限钳制丢弃但同步收完
    #[tokio::test]
    async fn read_body_normal_violation_and_clamp() {
        async fn send_frames(raw: tokio::io::DuplexStream, frames: Vec<Frame>) {
            let io = crate::converter::SessionIo::new(Box::new(raw));
            let mut writer = io.writer;
            for f in frames {
                writer.send(f).await.expect("发帧");
            }
        }

        // 1) 正常：declared=11（"hello "+​"world"），两帧 DATA（末帧带 EOM）累计 11 字节
        let (a, b) = tokio::io::duplex(256);
        send_frames(
            b,
            vec![
                Frame::new(FrameKind::Data, 0, b"hello ".to_vec()).unwrap(),
                Frame::new(FrameKind::Data, FLAG_EOM, b"world".to_vec()).unwrap(),
            ],
        )
        .await;
        let io = crate::converter::SessionIo::new(Box::new(a));
        let mut reader = io.reader;
        let body = read_body(&mut reader, 11, 64, Duration::from_millis(100)).await.unwrap();
        assert_eq!(body, b"hello world", "两帧 DATA 应累计为完整 body");

        // 2) 提前 EOM（declared=12 只发 3 字节即 EOM）→ NET-003
        let (a, b) = tokio::io::duplex(256);
        send_frames(b, vec![Frame::new(FrameKind::Data, FLAG_EOM, b"abc".to_vec()).unwrap()]).await;
        let io = crate::converter::SessionIo::new(Box::new(a));
        let mut reader = io.reader;
        let err = read_body(&mut reader, 12, 64, Duration::from_millis(100)).await.unwrap_err();
        assert!(err.to_string().contains("NET-003"), "提前 EOM 应计违规: {err}");

        // 3) 超声明（declared=4 发 6 字节）→ NET-003
        let (a, b) = tokio::io::duplex(256);
        send_frames(b, vec![Frame::new(FrameKind::Data, 0, b"123456".to_vec()).unwrap()]).await;
        let io = crate::converter::SessionIo::new(Box::new(a));
        let mut reader = io.reader;
        let err = read_body(&mut reader, 4, 64, Duration::from_millis(100)).await.unwrap_err();
        assert!(err.to_string().contains("NET-003"), "超声明应计违规: {err}");

        // 4) 超上限钳制：declared=14、max=4 → 返回前 4 字节（其余丢弃但同步收完，不违规）
        let (a, b) = tokio::io::duplex(256);
        send_frames(
            b,
            vec![
                Frame::new(FrameKind::Data, 0, b"12345678".to_vec()).unwrap(),
                Frame::new(FrameKind::Data, FLAG_EOM, b"90abcd".to_vec()).unwrap(),
            ],
        )
        .await;
        let io = crate::converter::SessionIo::new(Box::new(a));
        let mut reader = io.reader;
        let body = read_body(&mut reader, 14, 4, Duration::from_millis(100)).await.unwrap();
        assert_eq!(body, b"1234", "超出上限部分不进缓冲但流保持同步");
    }

    /// 限速安全最小间隔防除零：pps=0 按下限 1 处理（1 秒/包）
    #[test]
    fn min_packet_interval_floors_zero() {
        assert_eq!(min_packet_interval(0), Duration::from_secs(1));
        assert_eq!(min_packet_interval(10), Duration::from_millis(100));
    }
}

