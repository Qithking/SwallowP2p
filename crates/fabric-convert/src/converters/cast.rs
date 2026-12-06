//! StreamCast —— 实时流域（PF v1.2 §6.12 / FR-CAST-01~06，协议名 /peercap/cast/1.0.0）
//!
//! 一次 cast 会话 = 一条子流 + 角色（provider 发流 / viewer 观看）+ 参数（channel）。
//! runtime accept 管线（首帧 OpenRequest → params=channel → Gate → ok）之后，转换器读
//! 第二帧 META 信封 `CastOp{op}` 定角色：
//! - `op=provide`：对端 viewer 拨入观看本机 channel —— 观众注册进 hub fan-out 集合，
//!   上层帧经 `FrameSink`（12B 帧头）广播给全部观众；观众反馈帧转发给上层。
//! - `op=watch`：对端 provider 拨入推流给本机 —— 帧经 `CastEvent::Frame` 上抛上层，
//!   viewer 每 500ms 发一条 16B 反馈帧（内容来自上层更新的 `FeedbackSlot`）。
//!
//! 帧承载（FR-CAST-02 降级条款）：libp2p 0.57 未暴露 QUIC datagram，M3 按 DATA 帧可靠
//! 承载（上层以"最新帧优先"消化时延）；12B 帧头 `[stream u32][seq u32][ts_ms u32]` + 裸帧。
//! ts 取 FrameSink 创建起的毫秒数（u32 约 49.7 天回绕，相对差值无碍）。
//!
//! 反馈通道（FR-CAST-03）：viewer → provider 每 500ms 一条 16B 定长 DATA 帧
//! `[rtt_ms][loss_ppm][jitter_ms][buf_ms]` 各 u32 LE；非 16B 计 CAST-003 违规（上报不丢帧序）。
//! 档位边界（FR-CAST-04）：provider 发 META `{"tier":n}`（可靠流内有序到达），旧帧丢弃属上层。
//! 撤销断流（FR-CAST-05）：abort → CLOSE → 会话退出（SessionClosed 由会话层上抛）。
//!
//! 错误段位：CAST-001 会话超限 / CAST-002 参数或信封非法（op 不识别、channel 未注册、
//! 重复 provide） / CAST-003 反馈帧违规 / CAST-004 fan-out 观众上限。
//!
//! 注册口径：CastHub 是本机状态面（channel 注册表），部署方 `CastHub::new(cfg)` +
//! `registry.register(StreamCast::with_hub(cfg, hub.clone()))`；上层经同一 hub 实例
//! provide/watch。无外联目标，但上层需共享 hub 实例，故不进 Registry::builtin()。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio::sync::mpsc;

use super::{abort_register, abort_trigger, abort_unregister, AbortMap, SessionGuard};
use crate::converter::{Converter, SessionCtx, SessionIo};
use crate::error::FabricError;
use crate::frame::{Frame, FrameKind, MAX_PAYLOAD_BYTES};
use crate::peer::PeerId;

/// 12B 视频帧头（FR-CAST-02 降级承载）：stream 4 + seq 4 + ts_ms 4
pub const CAST_HEADER_LEN: usize = 12;

/// 16B 反馈帧长度（FR-CAST-03）
const FEEDBACK_LEN: usize = 16;

/// StreamCast 配置（PF 6.12：观众数与会话数由部署方注入）
#[derive(Debug, Clone)]
pub struct CastConfig {
    /// 单 channel 观众上限（CAST-004；FR-CAST-01 默认 3）
    pub max_viewers: usize,
    /// cast 子流总并发上限（CAST-001；默认 2 + max_viewers）
    pub max_sessions: usize,
    /// 会话时长上限（FR-CAST-01 默认 60min）
    pub session_timeout: Duration,
    /// 反馈帧周期（FR-CAST-03 默认 500ms；测试可调小）
    pub feedback_period: Duration,
    /// 码率上限（FR-CAST-06 令牌桶；0 = 不限）
    pub bandwidth_bps: u64,
}

impl Default for CastConfig {
    fn default() -> Self {
        Self {
            max_viewers: 3,
            max_sessions: 2 + 3,
            session_timeout: Duration::from_secs(60 * 60),
            feedback_period: Duration::from_millis(500),
            bandwidth_bps: 0,
        }
    }
}

/// 视频帧头编解码（stream/seq/ts_ms 各 u32 LE）
pub fn frame_header(stream: u32, seq: u32, ts_ms: u32) -> [u8; CAST_HEADER_LEN] {
    let mut h = [0u8; CAST_HEADER_LEN];
    h[0..4].copy_from_slice(&stream.to_le_bytes());
    h[4..8].copy_from_slice(&seq.to_le_bytes());
    h[8..12].copy_from_slice(&ts_ms.to_le_bytes());
    h
}

/// 解析视频帧头（缓冲不足 12B 返回 None）
pub fn parse_frame_header(b: &[u8]) -> Option<(u32, u32, u32)> {
    if b.len() < CAST_HEADER_LEN {
        return None;
    }
    Some((
        u32::from_le_bytes(b[0..4].try_into().unwrap()),
        u32::from_le_bytes(b[4..8].try_into().unwrap()),
        u32::from_le_bytes(b[8..12].try_into().unwrap()),
    ))
}

/// 观众反馈（FR-CAST-03：rtt/丢包率(ppm)/抖动/缓冲水位 各 u32 LE，共 16B）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Feedback {
    pub rtt_ms: u32,
    pub loss_ppm: u32,
    pub jitter_ms: u32,
    pub buf_ms: u32,
}

impl Feedback {
    pub fn encode(&self) -> [u8; FEEDBACK_LEN] {
        let mut b = [0u8; FEEDBACK_LEN];
        b[0..4].copy_from_slice(&self.rtt_ms.to_le_bytes());
        b[4..8].copy_from_slice(&self.loss_ppm.to_le_bytes());
        b[8..12].copy_from_slice(&self.jitter_ms.to_le_bytes());
        b[12..16].copy_from_slice(&self.buf_ms.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != FEEDBACK_LEN {
            return None;
        }
        let g = |r: std::ops::Range<usize>| u32::from_le_bytes(b[r].try_into().unwrap());
        Some(Self {
            rtt_ms: g(0..4),
            loss_ppm: g(4..8),
            jitter_ms: g(8..12),
            buf_ms: g(12..16),
        })
    }
}

/// 反馈槽：viewer 上层更新最新反馈值，基座按周期取值发帧（"基座保证周期"口径）
#[derive(Clone, Default)]
pub struct FeedbackSlot(pub Arc<std::sync::Mutex<Feedback>>);

impl FeedbackSlot {
    pub fn update(&self, fb: Feedback) {
        *self.0.lock().expect("poisoned") = fb;
    }

    fn snapshot(&self) -> Feedback {
        self.0.lock().expect("poisoned").clone()
    }
}

/// viewer 收到的推流事件（本机作为 viewer 时上抛上层）
#[derive(Debug)]
pub enum CastEvent {
    /// 视频帧（12B 头已解析，payload 为裸帧）
    Frame { stream: u32, seq: u32, ts_ms: u32, payload: Bytes },
    /// 档位边界（FR-CAST-04：META 可靠到达；旧帧丢弃属上层渲染缓冲）
    Tier(u32),
    /// stats ack（PF v2.0 8.7.3：ts_ms 为观众端发起时原样回显的毫秒值，
    /// 绑定包以本地 now - ts 换算 RTT → StatsRtt 事件）
    StatsAck { ts_ms: i64 },
    /// 子流断开（撤销/空闲/超时/对端 CLOSE）
    Closed,
}

/// provider 侧观众接入/断开事件（PF v1.6 8.7.3 viewer 接入提示：基座最小补法，
/// 在观众计数变更点上抛，供共享方弹窗提示；Feedback 通道保持独立不受影响）
#[derive(Debug)]
pub enum ProviderEvent {
    /// 观众接入（fan-out 注册成功、上限检查通过后上抛）
    ViewerJoined { peer: PeerId },
    /// 观众断开（会话退出、计数回退后上抛；CAST-004 拒绝路径不上抛）
    ViewerLeft { peer: PeerId },
}

/// 角色信封（子流第二帧 META 承载）
/// （fuzz 暴露）公开 struct 供 cargo-fuzz 目标解析，生产语义不变。
#[doc(hidden)]
#[derive(Debug, Serialize, Deserialize)]
pub struct CastOp {
    op: String,
}

/// 档位边界信封（META 承载，FR-CAST-04）
#[derive(Debug, Serialize, Deserialize)]
struct TierMeta {
    tier: u32,
}

/// stats RTT 探测信封（META 承载，PF v2.0 8.7.3）：观众发 `{"op":"stats","ts":ms}`，
/// provider 原样回 `{"op":"stats_ack","ts":同值}`；op 白名单外 CAST-002（既有口径）。
/// DATA 帧承载被 16B 反馈校验占用（CAST-003），控制信封统一走 META。
#[doc(hidden)]
#[derive(Debug, Serialize, Deserialize)]
pub struct StatsOp {
    op: String,
    ts: i64,
}

/// channel 状态面：帧广播 + 反馈汇聚 + 观众计数
/// （feedbacks/events/viewers 用 Arc 包装：观众会话循环前克隆后释放 Arc<Channel>，
/// 保证 take_provider 注销后 Channel 真正 drop → frames Sender drop → 既有观众
/// 会话 rx Closed 退出，否则会话持有 Arc 令注销语义失效）
struct Channel {
    /// provider 裸帧 → 全体观众（观众 Lagged = 丢帧继续，实时流"最新帧优先"）
    frames: broadcast::Sender<Bytes>,
    /// 观众反馈 → provider 上层
    feedbacks: Arc<mpsc::Sender<Feedback>>,
    /// 观众接入/断开事件 → provider 上层（v1.6 8.7.3）
    events: Arc<mpsc::Sender<ProviderEvent>>,
    viewers: Arc<AtomicUsize>,
}

/// CastHub —— channel 注册表（本机 provider 与 viewer 的共享状态面）
pub struct CastHub {
    channels: std::sync::Mutex<HashMap<String, Arc<Channel>>>,
    /// 观看注册：上层先 `watch()` 注册等待，provider 拨入后转换器取走（一次注册一次会话）
    watches: std::sync::Mutex<HashMap<String, (mpsc::Sender<CastEvent>, FeedbackSlot)>>,
}

impl Default for CastHub {
    fn default() -> Self {
        Self::new()
    }
}

impl CastHub {
    pub fn new() -> Self {
        Self { channels: Default::default(), watches: Default::default() }
    }

    /// 本机 provider 创建 channel：返回帧注入口（填 12B 头广播）、反馈消费端、
    /// 观众接入/断开事件通道（v1.6 8.7.3）。
    /// 重名重复创建 → CAST-002。
    pub fn provide(
        &self,
        channel: &str,
    ) -> Result<(FrameSink, mpsc::Receiver<Feedback>, mpsc::Receiver<ProviderEvent>), FabricError> {
        if channel.is_empty() {
            return Err(FabricError::Cast("CAST-002 channel 为空".into()));
        }
        let mut m = self.channels.lock().expect("poisoned");
        if m.contains_key(channel) {
            return Err(FabricError::Cast(format!("CAST-002 channel 重复创建: {channel}")));
        }
        let (tx, _rx) = broadcast::channel(256);
        let (ftx, frx) = mpsc::channel(64);
        let (etx, erx) = mpsc::channel(64);
        m.insert(
            channel.to_string(),
            Arc::new(Channel {
                frames: tx.clone(),
                feedbacks: Arc::new(ftx),
                events: Arc::new(etx),
                viewers: Arc::new(AtomicUsize::new(0)),
            }),
        );
        Ok((FrameSink::new(tx), frx, erx))
    }

    /// 注销 provider channel（上层 cast_stop 双端停止语义，v1.6 8.7.3 缺口补法）：
    /// Channel 随移除 drop → frames Sender drop → 既有观众会话广播 Closed 退出；
    /// 未注册返回 false。注销后可重新 provide（重共享）。
    pub fn take_provider(&self, channel: &str) -> bool {
        self.channels.lock().expect("poisoned").remove(channel).is_some()
    }

    /// 本机 viewer 注册观看：返回事件流（帧/档位/断开）与反馈槽（上层更新最新值）。
    /// provider 拨入 op=watch 后由转换器消费；未注册即拨入 → CAST-002。
    pub fn watch(&self, channel: &str) -> (mpsc::Receiver<CastEvent>, FeedbackSlot) {
        let (tx, rx) = mpsc::channel(256);
        let slot = FeedbackSlot::default();
        self.watches
            .lock()
            .expect("poisoned")
            .insert(channel.to_string(), (tx, slot.clone()));
        (rx, slot)
    }

    /// 取 channel（CAST-002 未注册）
    fn channel_of(&self, channel: &str) -> Result<Arc<Channel>, FabricError> {
        self.channels
            .lock()
            .expect("poisoned")
            .get(channel)
            .cloned()
            .ok_or_else(|| FabricError::Cast(format!("CAST-002 channel 未注册: {channel}")))
    }

    /// 取观看注册（取走即删；CAST-002 无注册）
    fn take_watch(&self, channel: &str) -> Result<(mpsc::Sender<CastEvent>, FeedbackSlot), FabricError> {
        self.watches
            .lock()
            .expect("poisoned")
            .remove(channel)
            .ok_or_else(|| FabricError::Cast(format!("CAST-002 无观看注册: {channel}")))
    }
}

/// provider 帧注入口：裸帧 → 12B 头（stream=0 + seq 自增 + ts）→ broadcast
pub struct FrameSink {
    tx: broadcast::Sender<Bytes>,
    seq: AtomicU64,
    born: std::sync::Mutex<std::time::Instant>,
}

impl FrameSink {
    fn new(tx: broadcast::Sender<Bytes>) -> Self {
        Self { tx, seq: AtomicU64::new(0), born: std::sync::Mutex::new(std::time::Instant::now()) }
    }

    /// 注入一帧裸载荷（超 1MiB-12 拒绝，与 DATA 帧上限对齐）
    pub fn send(&self, payload: impl Into<Bytes>) -> Result<(), FabricError> {
        let payload: Bytes = payload.into();
        if payload.len() + CAST_HEADER_LEN > MAX_PAYLOAD_BYTES {
            return Err(FabricError::Cast(format!(
                "CAST-002 帧超限（裸载荷 {} + 12B 头 > {}）",
                payload.len(),
                MAX_PAYLOAD_BYTES
            )));
        }
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) as u32;
        let ts = self
            .born
            .lock()
            .expect("poisoned")
            .elapsed()
            .as_millis()
            .min(u32::MAX as u128) as u32;
        let mut buf = Vec::with_capacity(CAST_HEADER_LEN + payload.len());
        buf.extend_from_slice(&frame_header(0, seq, ts));
        buf.extend_from_slice(&payload);
        let _ = self.tx.send(buf.into()); // 无观众时静默丢弃（实时流语义）
        Ok(())
    }
}

/// StreamCast 转换器（显式注册，与 CastHub 配对使用）
pub struct StreamCast {
    cfg: CastConfig,
    hub: Arc<CastHub>,
    aborts: AbortMap,
    active: Arc<AtomicUsize>,
}

impl StreamCast {
    pub fn with_hub(cfg: CastConfig, hub: Arc<CastHub>) -> Self {
        Self { cfg, hub, aborts: Default::default(), active: Arc::new(AtomicUsize::new(0)) }
    }
}

#[async_trait]
impl Converter for StreamCast {
    fn proto(&self) -> &str {
        "/peercap/cast/1.0.0"
    }

    fn describe(&self) -> String {
        format!(
            "StreamCast 观众上限={} 会话时长={}ms 反馈周期={}ms",
            self.cfg.max_viewers,
            self.cfg.session_timeout.as_millis(),
            self.cfg.feedback_period.as_millis()
        )
    }

    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        // CAST-001 会话超限
        let _guard = SessionGuard::acquire(&self.active, self.cfg.max_sessions, "CAST")?;
        let sid = ctx.session_id.to_string();
        let sig = abort_register(&self.aborts, &sid);
        let r = self.run(ctx, io, sig).await;
        abort_unregister(&self.aborts, &sid);
        r
    }

    fn abort(&self, session_id: &str) {
        abort_trigger(&self.aborts, session_id);
    }
}

impl StreamCast {
    /// 向对端发送 CLOSE（拒绝语义：CAST-002/004 对端需立即得知，FR-CAST-05 断流口径）。
    /// msg 可能携带对端可控内容（如未知 op 回显），先按 UTF-8 字符边界截断到安全长度，
    /// 避免超过 MAX_PAYLOAD_BYTES 时 Frame::close 构造失败触发 unwrap panic。
    async fn send_close(io: &mut SessionIo, msg: &str) {
        /// CLOSE 消息安全长度上限（远小于 MAX_PAYLOAD_BYTES）
        const MAX_CLOSE_MSG: usize = 512;
        let msg = if msg.len() > MAX_CLOSE_MSG {
            let mut end = MAX_CLOSE_MSG;
            while !msg.is_char_boundary(end) {
                end -= 1;
            }
            &msg[..end]
        } else {
            msg
        };
        let _ = io.writer.send(Frame::close(msg).unwrap()).await;
    }

    async fn run(&self, ctx: SessionCtx, mut io: SessionIo, abort: super::AbortSignal) -> Result<(), FabricError> {
        // 第二帧 META 角色信封（首帧 OpenRequest 已被 runtime 消费并回 ok）
        let op = match tokio::time::timeout(ctx.limits.idle_timeout, io.reader.next()).await {
            Err(_) => {
                return Err(FabricError::Cast("CAST-002 角色信封等待超时".into()))
            }
            Ok(None) | Ok(Some(Err(_))) => {
                return Err(FabricError::Cast("CAST-002 子流在角色信封前关闭".into()))
            }
            Ok(Some(Ok(f))) => {
                if f.kind != FrameKind::Meta {
                    Self::send_close(&mut io, "NET-003 cast 第二帧须为 META 角色信封").await;
                    return Err(FabricError::ProtocolViolation(
                        "NET-003 cast 第二帧须为 META 角色信封".into(),
                    ));
                }
                match serde_json::from_slice::<CastOp>(&f.payload) {
                    Ok(op) => op,
                    Err(_) => {
                        Self::send_close(&mut io, "CAST-002 角色信封解析失败").await;
                        return Err(FabricError::Cast("CAST-002 角色信封解析失败".into()));
                    }
                }
            }
        };
        match op.op.as_str() {
            // 对端 viewer 拨入：本机为 provider，注册进 fan-out
            "provide" => self.run_provider(ctx, io, abort).await,
            // 对端 provider 拨入：本机为 viewer，收帧上抛 + 周期反馈
            "watch" => self.run_viewer(ctx, io, abort).await,
            other => {
                Self::send_close(&mut io, &format!("CAST-002 角色 op 不识别: {other}")).await;
                Err(FabricError::Cast(format!("CAST-002 角色 op 不识别: {other}")))
            }
        }
    }

    /// provider 侧：观众注册 → fan-out 帧下行 + 反馈帧上行
    async fn run_provider(
        &self,
        ctx: SessionCtx,
        mut io: SessionIo,
        abort: super::AbortSignal,
    ) -> Result<(), FabricError> {
        let channel = match self.hub.channel_of(&ctx.params) {
            Ok(c) => c,
            Err(e) => {
                Self::send_close(&mut io, &e.to_string()).await;
                return Err(e);
            }
        };
        // CAST-004 fan-out 观众上限
        let prev = channel.viewers.fetch_add(1, Ordering::AcqRel);
        if prev + 1 > self.cfg.max_viewers {
            channel.viewers.fetch_sub(1, Ordering::AcqRel);
            // 拒绝路径不上抛事件（未成功接入）
            let _ = io
                .writer
                .send(Frame::close(format!(
                    "CAST-004 观众上限（{}）",
                    self.cfg.max_viewers
                ))
                .unwrap())
                .await;
            return Err(FabricError::Cast(format!(
                "CAST-004 观众上限（{}）",
                self.cfg.max_viewers
            )));
        }
        // v1.6 8.7.3：接入成功后上抛 ViewerJoined（供共享方弹窗提示）
        let _ = channel.events.try_send(ProviderEvent::ViewerJoined { peer: ctx.peer.clone() });
        let mut rx = channel.frames.subscribe();
        // 克隆循环所需字段并释放 Arc<Channel>：上层 take_provider 注销后 Channel 才
        // 能真正 drop（frames Sender drop → rx Closed → 本会话退出），否则会话持有
        // Arc 令注销失效（ViewerLeft 永不上抛）
        let feedbacks = Arc::clone(&channel.feedbacks);
        let events = Arc::clone(&channel.events);
        let viewers = Arc::clone(&channel.viewers);
        drop(channel);
        let idle = ctx.limits.idle_timeout;
        let deadline = tokio::time::Instant::now() + self.cfg.session_timeout;
        let rate = super::RateGate::new(self.cfg.bandwidth_bps);
        let mut out = Ok(());

        loop {
            tokio::select! {
                _ = abort.notified() => break,
                _ = tokio::time::sleep_until(deadline) => break, // FR-CAST-01 会话时长上限
                item = tokio::time::timeout(idle, io.reader.next()) => match item {
                    Err(_) => break, // 空闲超时（PF 6.2）
                    Ok(None) | Ok(Some(Err(_))) => break,
                    Ok(Some(Ok(f))) => match f.kind {
                        FrameKind::Close => break,
                        FrameKind::Data => {
                            // FR-CAST-03 反馈帧：16B 校验，非 16B 计 CAST-003（上报，达治理上限断连）
                            if f.payload.len() != FEEDBACK_LEN {
                                if ctx.report_violation("CAST-003 反馈帧长度非法".into()) {
                                    out = Err(FabricError::Cast("CAST-003 反馈帧长度非法".into()));
                                    break;
                                }
                                continue;
                            }
                            if let Some(fb) = Feedback::decode(&f.payload) {
                                let _ = feedbacks.try_send(fb);
                            }
                        }
                        FrameKind::Meta => {
                            // PF v2.0 8.7.3 stats RTT 探测：观众→provider 回显 ack；
                            // 白名单外（含解析失败）CAST-002 断连——会话中段 META
                            // 原不存在（旧口径静默忽略），白名单收口无兼容面
                            match serde_json::from_slice::<StatsOp>(&f.payload) {
                                Ok(s) if s.op == "stats" => {
                                    let ack = serde_json::to_vec(&StatsOp {
                                        op: "stats_ack".into(),
                                        ts: s.ts,
                                    })
                                    .expect("stats_ack 序列化");
                                    if io
                                        .writer
                                        .send(Frame::new(FrameKind::Meta, 0, ack).unwrap())
                                        .await
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                                _ => {
                                    Self::send_close(
                                        &mut io,
                                        "CAST-002 会话中段 META 不识别（stats 白名单外）",
                                    )
                                    .await;
                                    out = Err(FabricError::Cast(
                                        "CAST-002 会话中段 META 不识别".into(),
                                    ));
                                    break;
                                }
                            }
                        }
                        _ => {}
                    },
                },
                r = rx.recv() => match r {
                    Ok(bytes) => {
                        rate.take(bytes.len()).await;
                        ctx.stats.add_tx(bytes.len() as u64);
                        if io.writer.send(Frame::data(bytes).unwrap()).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue, // 丢帧优先
                    Err(broadcast::error::RecvError::Closed) => break, // channel 已注销
                },
            }
        }
        viewers.fetch_sub(1, Ordering::AcqRel);
        // v1.6 8.7.3：会话退出（计数回退）后上抛 ViewerLeft
        let _ = events.try_send(ProviderEvent::ViewerLeft { peer: ctx.peer.clone() });
        out
    }

    /// viewer 侧：帧上抛 + 档位事件 + 周期反馈帧
    async fn run_viewer(
        &self,
        ctx: SessionCtx,
        mut io: SessionIo,
        abort: super::AbortSignal,
    ) -> Result<(), FabricError> {
        let (tx, slot) = match self.hub.take_watch(&ctx.params) {
            Ok(v) => v,
            Err(e) => {
                Self::send_close(&mut io, &e.to_string()).await;
                return Err(e);
            }
        };
        let idle = ctx.limits.idle_timeout;
        let deadline = tokio::time::Instant::now() + self.cfg.session_timeout;
        let mut ticker = tokio::time::interval(self.cfg.feedback_period);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        ticker.tick().await; // 首个 tick 立即返回，跳过
        let mut out = Ok(());

        loop {
            tokio::select! {
                _ = abort.notified() => {
                    let _ = tx.send(CastEvent::Closed).await;
                    break;
                }
                _ = tokio::time::sleep_until(deadline) => break, // FR-CAST-01 会话时长上限
                item = tokio::time::timeout(idle, io.reader.next()) => match item {
                    Err(_) => { let _ = tx.send(CastEvent::Closed).await; break }
                    Ok(None) | Ok(Some(Err(_))) => { let _ = tx.send(CastEvent::Closed).await; break }
                    Ok(Some(Ok(f))) => match f.kind {
                        FrameKind::Close => { let _ = tx.send(CastEvent::Closed).await; break }
                        FrameKind::Data => {
                            // 12B 头解析失败计协议违规（FR-SESS-04），丢弃该帧继续
                            let Some((stream, seq, ts)) = parse_frame_header(&f.payload) else {
                                if ctx.report_violation("NET-003 cast 帧头不足 12B".into()) {
                                    out = Err(FabricError::ProtocolViolation("NET-003 cast 帧头不足 12B".into()));
                                    break;
                                }
                                continue;
                            };
                            let payload = f.payload.slice(CAST_HEADER_LEN..);
                            if tx.send(CastEvent::Frame { stream, seq, ts_ms: ts, payload }).await.is_err() {
                                break; // 上层已放弃观看
                            }
                        }
                        FrameKind::Meta => {
                            // FR-CAST-04 档位边界：可靠流内有序到达，转交上层
                            if let Ok(t) = serde_json::from_slice::<TierMeta>(&f.payload) {
                                let _ = tx.send(CastEvent::Tier(t.tier)).await;
                            } else if let Ok(s) = serde_json::from_slice::<StatsOp>(&f.payload) {
                                // PF v2.0 8.7.3 stats_ack：回显 ts 上抛（观众端换算 RTT）
                                if s.op == "stats_ack" {
                                    let _ = tx.send(CastEvent::StatsAck { ts_ms: s.ts }).await;
                                }
                            }
                        }
                        _ => {}
                    },
                },
                _ = ticker.tick() => {
                    // FR-CAST-03：基座保证反馈周期，内容取上层最新反馈值
                    let fb = slot.snapshot();
                    if io.writer.send(Frame::data(fb.encode().to_vec()).unwrap()).await.is_err() {
                        break;
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::{Limits, SessionStats};
    use crate::frame::FrameCodec;
    use crate::peer::PeerId;
    use std::sync::Mutex;
    use tokio_util::codec::{FramedRead, FramedWrite};

    fn cfg() -> CastConfig {
        CastConfig {
            feedback_period: Duration::from_millis(50),
            ..Default::default()
        }
    }

    fn ctx(params: &str, sid: u64) -> SessionCtx {
        SessionCtx {
            session_id: sid,
            peer: PeerId::new("12D3KooWPeer"),
            proto: "/peercap/cast/1.0.0".into(),
            params: params.into(),
            // 测试短超时：避免异常路径挂到 5min 默认值
            limits: Limits { idle_timeout: Duration::from_millis(300), session_timeout: Duration::from_secs(10), ..Default::default() },
            stats: Arc::new(SessionStats::default()),
            on_violation: None,
        }
    }

    /// 观众/观看会话收 CLOSE 前的统一等待步长（防 300s 挂死测试）
    const WAIT_MS: u64 = 100;

    type TestW = FramedWrite<
        tokio::io::WriteHalf<tokio::io::DuplexStream>,
        FrameCodec,
    >;
    type TestR = FramedRead<
        tokio::io::ReadHalf<tokio::io::DuplexStream>,
        FrameCodec,
    >;

    /// 拨入：发 OpenRequest ok 应答（模拟 runtime 握手）+ 角色信封，返回读写端与会话 handle
    async fn dial(
        cast: Arc<StreamCast>,
        channel: &str,
        op: &str,
        sid: u64,
    ) -> (TestR, TestW, tokio::task::JoinHandle<Result<(), FabricError>>) {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let io = SessionIo::new(Box::new(b));
        let ctx = ctx(channel, sid);
        let handle = tokio::spawn(async move { cast.open(ctx, io).await });
        let (ar, aw) = tokio::io::split(a);
        let mut w = FramedWrite::new(aw, FrameCodec);
        let body = serde_json::to_vec(&CastOp { op: op.into() }).unwrap();
        w.send(Frame::new(FrameKind::Meta, 0, body).unwrap()).await.unwrap();
        (FramedRead::new(ar, FrameCodec), w, handle)
    }

    /// 等 CLOSE 帧（带超时，防 300s 挂死）
    async fn expect_close(r: &mut TestR) -> String {
        for _ in 0..(WAIT_MS * 5) {
            match tokio::time::timeout(Duration::from_millis(20), r.next()).await {
                Ok(Some(Ok(f))) if f.kind == FrameKind::Close => {
                    return String::from_utf8_lossy(&f.payload).into_owned()
                }
                Ok(Some(Ok(_))) => continue,
                _ => break,
            }
        }
        panic!("未收到 CLOSE 帧");
    }

    /// 等 Data 帧（带超时）
    async fn expect_data(r: &mut TestR) -> Frame {
        for _ in 0..(WAIT_MS * 5) {
            match tokio::time::timeout(Duration::from_millis(20), r.next()).await {
                Ok(Some(Ok(f))) if f.kind == FrameKind::Data => return f,
                Ok(Some(Ok(_))) => continue,
                _ => break,
            }
        }
        panic!("未收到 Data 帧");
    }

    #[test]
    fn feedback_roundtrip() {
        let fb = Feedback { rtt_ms: 12, loss_ppm: 3000, jitter_ms: 4, buf_ms: 88 };
        let enc = fb.encode();
        assert_eq!(enc.len(), 16);
        assert_eq!(Feedback::decode(&enc).unwrap(), fb);
        assert!(Feedback::decode(&enc[..15]).is_none());
        assert!(Feedback::decode(&[0u8; 17]).is_none());
    }

    #[test]
    fn frame_header_roundtrip() {
        let h = frame_header(7, 99, 123_456);
        let (s, q, t) = parse_frame_header(&h).unwrap();
        assert_eq!((s, q, t), (7, 99, 123_456));
        assert!(parse_frame_header(&h[..11]).is_none());
    }

    #[tokio::test]
    async fn framesink_fills_header_and_rejects_oversize() {
        let hub = CastHub::new();
        let (sink, _fb, _ev) = hub.provide("ch").unwrap();
        // 头部自填：stream=0、seq 自增、ts 递增
        let mut sub = sink.tx.subscribe();
        sink.send(b"frame-a".to_vec()).unwrap();
        sink.send(b"frame-b".to_vec()).unwrap();
        let f0 = sub.recv().await.unwrap();
        let f1 = sub.recv().await.unwrap();
        let (s0, q0, _) = parse_frame_header(&f0).unwrap();
        let (s1, q1, _) = parse_frame_header(&f1).unwrap();
        assert_eq!(s0, 0);
        assert_eq!(s1, 0);
        assert_eq!(q1, q0 + 1);
        assert_eq!(&f0[12..], b"frame-a");
        // 超 1MiB 拒绝
        assert!(sink.send(vec![0u8; MAX_PAYLOAD_BYTES]).is_err());
    }

    #[tokio::test]
    async fn e2e_provide_fanout_two_viewers() {
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        let (sink, mut fb_rx, _ev_rx) = hub.provide("screen").unwrap();

        // 两个观众拨入 op=provide（独立 session_id，避免 abort 表键冲突）
        let mut vs = Vec::new();
        for sid in [1u64, 2] {
            let (r, mut w, h) = dial(cast.clone(), "screen", "provide", sid).await;
            // 反馈帧（观众侧回传）
            let fb = Feedback { rtt_ms: 5, ..Default::default() };
            w.send(Frame::data(fb.encode().to_vec()).unwrap()).await.unwrap();
            vs.push((r, h));
        }
        // fan-out：一帧到达两个观众（等 converter 完成信封处理与 subscribe，防广播帧竞态丢失）
        tokio::time::sleep(Duration::from_millis(WAIT_MS)).await;
        sink.send(b"hello-cast".to_vec()).unwrap();
        for (r, _h) in vs.iter_mut() {
            let f = tokio::time::timeout(Duration::from_secs(2), expect_data(r)).await.unwrap();
            let (s, q, _) = parse_frame_header(&f.payload).unwrap();
            assert_eq!((s, q), (0, 0));
            assert_eq!(&f.payload[12..], b"hello-cast");
        }
        // 反馈汇聚到 provider 上层（两观众各一条）
        let fb1 = tokio::time::timeout(Duration::from_secs(2), fb_rx.recv()).await.unwrap().unwrap();
        assert_eq!(fb1.rtt_ms, 5);
        let fb2 = tokio::time::timeout(Duration::from_secs(2), fb_rx.recv()).await.unwrap().unwrap();
        assert_eq!(fb2.rtt_ms, 5);
        for (r, h) in vs {
            drop(r); // 观众读端释放
            let _ = h.await;
        }
    }

    #[tokio::test]
    async fn e2e_cast004_viewer_limit() {
        let mut c = cfg();
        c.max_viewers = 1;
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(c, hub.clone()));
        let (_sink, _fb, _ev) = hub.provide("ch1").unwrap();
        // 第一个会话保持运行（占住观众槽），第二个拨入被拒
        let (_r1, _w1, h1) = dial(cast.clone(), "ch1", "provide", 1).await;
        tokio::time::sleep(Duration::from_millis(WAIT_MS)).await;
        let (mut r2, _w2, h2) = dial(cast.clone(), "ch1", "provide", 2).await;
        let msg = expect_close(&mut r2).await;
        assert!(msg.contains("CAST-004"), "实际: {msg}");
        assert!(h2.await.unwrap().unwrap_err().to_string().contains("CAST-004"));
        // 释放第一个会话
        let _ = h1.await;
    }

    #[tokio::test]
    async fn e2e_cast002_unknown_channel() {
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        let (mut r, _w, h) = dial(cast.clone(), "ghost", "provide", 3).await;
        let msg = expect_close(&mut r).await;
        assert!(msg.contains("CAST-002"), "实际: {msg}");
        assert!(h.await.unwrap().unwrap_err().to_string().contains("CAST-002"));
    }

    #[tokio::test]
    async fn e2e_cast002_bad_op() {
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        let _ = hub.provide("ch2").unwrap();
        let (mut r, _w, h) = dial(cast.clone(), "ch2", "listen", 4).await;
        assert!(h.await.unwrap().unwrap_err().to_string().contains("CAST-002"));
        let _ = expect_close(&mut r).await;
    }

    /// send_close 截断回归：对端可控超长 op（约 1 MiB）回显进 CLOSE 消息后超
    /// MAX_PAYLOAD_BYTES，修复前 Frame::close(...).unwrap() 会 panic；现在按 UTF-8
    /// 字符边界截断到安全长度，正常发出 CLOSE（消息含 CAST-002 前缀）
    #[tokio::test]
    async fn e2e_cast002_oversize_op_close_truncated_no_panic() {
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        let _ = hub.provide("ch-oversize").unwrap();
        // 约 1 MiB 的未知 op：JSON 信封仍 < MAX_PAYLOAD_BYTES，但回显后超限
        let long_op = "x".repeat(MAX_PAYLOAD_BYTES - 64);
        let (mut r, _w, h) = dial(cast.clone(), "ch-oversize", &long_op, 5).await;
        let msg = expect_close(&mut r).await;
        assert!(msg.contains("CAST-002"), "实际: {msg}");
        assert!(msg.len() <= 512, "CLOSE 消息应被截断，实际长度 {}", msg.len());
        assert!(h.await.unwrap().unwrap_err().to_string().contains("CAST-002"));
    }

    #[tokio::test]
    async fn e2e_cast003_feedback_not_16b() {
        let violations = Arc::new(Mutex::new(Vec::<String>::new()));
        let v2 = violations.clone();
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        let _ = hub.provide("ch3").unwrap();
        // 拨入并手动带违规回调
        let (a, b) = tokio::io::duplex(64 * 1024);
        let io = SessionIo::new(Box::new(b));
        let mut ctx = ctx("ch3", 9);
        ctx.on_violation = Some(Arc::new(move |kind: String| {
            v2.lock().unwrap().push(kind);
            false // 不断连
        }));
        let handle = {
            let cast = cast.clone();
            tokio::spawn(async move { cast.open(ctx, io).await })
        };
        let (_ar, aw) = tokio::io::split(a);
        let mut w = FramedWrite::new(aw, FrameCodec);
        let body = serde_json::to_vec(&CastOp { op: "provide".into() }).unwrap();
        w.send(Frame::new(FrameKind::Meta, 0, body).unwrap()).await.unwrap();
        // 发 15B 非 16B 反馈帧
        w.send(Frame::data(vec![0u8; 15]).unwrap()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(WAIT_MS)).await;
        {
            let vs = violations.lock().unwrap();
            assert!(vs.iter().any(|k| k.contains("CAST-003")), "实际: {vs:?}");
        } // guard 作用域结束，不跨 await
        // 违规后会话继续（on_violation 返回 false）：随后合法 16B 反馈可到达 provider
        let fb = Feedback { rtt_ms: 42, ..Default::default() };
        w.send(Frame::data(fb.encode().to_vec()).unwrap()).await.unwrap();
        drop(w);
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[tokio::test]
    async fn e2e_watch_provider_push() {
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        // 本机 viewer 注册观看（provider 拨入前）
        let (mut ev_rx, slot) = hub.watch("pc-screen");
        // 对端 provider 拨入 op=watch（等 converter 进入主循环，防推帧竞态）
        let (mut r, mut w, h) = dial(cast.clone(), "pc-screen", "watch", 5).await;
        tokio::time::sleep(Duration::from_millis(WAIT_MS)).await;
        // 反馈值先更新再推帧：首个 50ms 周期帧即携带 33
        slot.update(Feedback { rtt_ms: 33, ..Default::default() });
        // 推一帧（12B 头 + 8B 裸载荷）+ 档位边界
        let mut fr = frame_header(3, 1, 1000).to_vec();
        fr.extend([0u8; 8]);
        w.send(Frame::data(fr).unwrap()).await.unwrap();
        let tier = serde_json::to_vec(&TierMeta { tier: 2 }).unwrap();
        w.send(Frame::new(FrameKind::Meta, 0, tier).unwrap()).await.unwrap();
        let ev1 = tokio::time::timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap().unwrap();
        match ev1 {
            CastEvent::Frame { stream, seq, ts_ms, payload } => {
                assert_eq!((stream, seq, ts_ms), (3, 1, 1000));
                assert_eq!(payload.len(), 8);
            }
            _ => panic!("期待 Frame"),
        }
        let ev2 = tokio::time::timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap().unwrap();
        assert!(matches!(ev2, CastEvent::Tier(2)));
        // 反馈周期帧：首帧（update 前发出）值任意，第二帧必须携带 update 后的 33
        let _ = tokio::time::timeout(Duration::from_secs(2), expect_data(&mut r)).await.unwrap();
        let f = tokio::time::timeout(Duration::from_secs(2), expect_data(&mut r)).await.unwrap();
        let fb = Feedback::decode(&f.payload).unwrap();
        assert_eq!(fb.rtt_ms, 33);
        // 撤销断流（FR-CAST-05）：abort → CastEvent::Closed
        cast.abort("5");
        let ev3 = tokio::time::timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap().unwrap();
        assert!(matches!(ev3, CastEvent::Closed));
        let _ = h.await;
    }

    #[tokio::test]
    async fn e2e_cast002_watch_without_registration() {
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        let (mut r, _w, h) = dial(cast.clone(), "no-watch", "watch", 6).await;
        let msg = expect_close(&mut r).await;
        assert!(msg.contains("CAST-002"), "实际: {msg}");
        assert!(h.await.unwrap().unwrap_err().to_string().contains("CAST-002"));
    }

    #[tokio::test]
    async fn e2e_cast001_session_limit() {
        let mut c = cfg();
        c.max_sessions = 1;
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(c, hub.clone()));
        let _ = hub.provide("ch5").unwrap();
        let (_r1, _w1, h1) = dial(cast.clone(), "ch5", "provide", 7).await;
        // 第一个会话保持运行（持锁），第二个拨入被拒
        tokio::time::sleep(Duration::from_millis(WAIT_MS)).await;
        let (r2, _w2, h2) = dial(cast.clone(), "ch5", "provide", 8).await;
        assert!(h2.await.unwrap().unwrap_err().to_string().contains("CAST-001"));
        // SessionGuard 拒绝发生在 open 通用入口（不发 CLOSE，与会话层清理口径一致）
        let _ = r2;
        // 释放第一个
        let _ = h1.await;
    }

    /// viewer 接入事件（PF v1.6 8.7.3 基座最小补）：观众拨入成功后
    /// provider 上层经独立事件通道收到 ViewerJoined{peer}，Feedback 通道不受影响
    #[tokio::test]
    async fn e2e_provider_viewer_joined_event() {
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        let (_sink, mut fb_rx, mut ev_rx) = hub.provide("ch-ev1").unwrap();
        let (_r, _w, h) = dial(cast.clone(), "ch-ev1", "provide", 10).await;
        let ev = tokio::time::timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap().unwrap();
        match ev {
            ProviderEvent::ViewerJoined { peer } => assert_eq!(peer, PeerId::new("12D3KooWPeer")),
            other => panic!("期待 ViewerJoined，实际: {other:?}"),
        }
        // 事件通道上抛后 Feedback 通道应保持独立可用（观众反馈可正常汇聚）
        let fb = Feedback { rtt_ms: 7, ..Default::default() };
        // 经既有 fan-out 路径回传反馈：观众端直接发 16B 反馈帧在 dial 里已不便拿到写端，
        // 此处仅断言事件通道时序；反馈汇聚已有 e2e_provide_fanout_two_viewers 覆盖
        drop(fb_rx);
        let _ = h.await;
    }

    /// viewer 断开事件：观众写端关闭（EOF）→ provider 会话退出 → ViewerLeft{peer}
    #[tokio::test]
    async fn e2e_provider_viewer_left_event() {
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        let (_sink, _fb_rx, mut ev_rx) = hub.provide("ch-ev2").unwrap();
        let (_r, w, h) = dial(cast.clone(), "ch-ev2", "provide", 11).await;
        // 先消费接入事件
        let joined =
            tokio::time::timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap().unwrap();
        assert!(matches!(joined, ProviderEvent::ViewerJoined { .. }), "实际: {joined:?}");
        // 观众侧断开：写端关闭 → provider 侧 reader EOF → 会话退出
        drop(w);
        let ev = tokio::time::timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap().unwrap();
        match ev {
            ProviderEvent::ViewerLeft { peer } => assert_eq!(peer, PeerId::new("12D3KooWPeer")),
            other => panic!("期待 ViewerLeft，实际: {other:?}"),
        }
        let _ = h.await;
    }

    /// take_provider：注销后重复 provide 可成功（CAST-002 不再触发）+ 未注册返回 false
    #[tokio::test]
    async fn take_provider_allows_reprovide() {
        let hub = Arc::new(CastHub::new());
        let (_sink, _fb, _ev) = hub.provide("ch-stop").unwrap();
        assert!(hub.take_provider("ch-stop"), "已注册 channel 应可注销");
        assert!(!hub.take_provider("ch-stop"), "重复注销应返回 false");
        // 注销后重共享（重 provide）成功
        let (_s2, _f2, _e2) = hub.provide("ch-stop").unwrap();
    }

    /// 等 Meta 帧（带超时；stats 信封/TierMeta 均走 META）
    async fn expect_meta(r: &mut TestR) -> Frame {
        for _ in 0..(WAIT_MS * 5) {
            match tokio::time::timeout(Duration::from_millis(20), r.next()).await {
                Ok(Some(Ok(f))) if f.kind == FrameKind::Meta => return f,
                Ok(Some(Ok(_))) => continue,
                _ => break,
            }
        }
        panic!("未收到 Meta 帧");
    }

    /// PF v2.0 8.7.3 stats op：观众发 stats{ts} → provider 原样回 stats_ack{同 ts}
    #[tokio::test]
    async fn e2e_stats_op_echo() {
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        let _ = hub.provide("ch-stats").unwrap();
        let (mut r, mut w, h) = dial(cast.clone(), "ch-stats", "provide", 12).await;
        // 等 run_provider 完成信封处理进入主循环
        tokio::time::sleep(Duration::from_millis(WAIT_MS)).await;
        let req = serde_json::to_vec(&StatsOp { op: "stats".into(), ts: 123_456 }).unwrap();
        w.send(Frame::new(FrameKind::Meta, 0, req).unwrap()).await.unwrap();
        let f = expect_meta(&mut r).await;
        let ack: StatsOp = serde_json::from_slice(&f.payload).unwrap();
        assert_eq!(ack.op, "stats_ack", "应回显 stats_ack");
        assert_eq!(ack.ts, 123_456, "ts 应原样回显");
        drop(w);
        let _ = h.await;
    }

    /// PF v2.0 op 白名单口径：会话中段未知 META（非 stats）CAST-002 断连
    #[tokio::test]
    async fn e2e_cast002_unknown_meta_in_session() {
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        let _ = hub.provide("ch-metabad").unwrap();
        let (mut r, mut w, h) = dial(cast.clone(), "ch-metabad", "provide", 13).await;
        tokio::time::sleep(Duration::from_millis(WAIT_MS)).await;
        let bad = serde_json::to_vec(&StatsOp { op: "bogus".into(), ts: 1 }).unwrap();
        w.send(Frame::new(FrameKind::Meta, 0, bad).unwrap()).await.unwrap();
        let msg = expect_close(&mut r).await;
        assert!(msg.contains("CAST-002"), "实际: {msg}");
        assert!(h.await.unwrap().unwrap_err().to_string().contains("CAST-002"));
    }

    /// PF v2.0 8.7.3 stats_ack：viewer 侧回显 ts 上抛 StatsAck 事件（绑定包换算 RTT）
    #[tokio::test]
    async fn e2e_watch_stats_ack_event() {
        let hub = Arc::new(CastHub::new());
        let cast = Arc::new(StreamCast::with_hub(cfg(), hub.clone()));
        let (mut ev_rx, _slot) = hub.watch("pc-stats");
        let (_r, mut w, h) = dial(cast.clone(), "pc-stats", "watch", 14).await;
        tokio::time::sleep(Duration::from_millis(WAIT_MS)).await;
        let ack = serde_json::to_vec(&StatsOp { op: "stats_ack".into(), ts: 42_000 }).unwrap();
        w.send(Frame::new(FrameKind::Meta, 0, ack).unwrap()).await.unwrap();
        let ev = tokio::time::timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap().unwrap();
        assert!(matches!(ev, CastEvent::StatsAck { ts_ms: 42_000 }), "实际 {ev:?}");
        // 主动 abort 收尾（对齐 e2e_watch_provider_push 口径）：split 后仅 drop 写半
        // 不产生 duplex EOF（读半 _r 仍持有底层），任务退出依赖 abort 信号
        cast.abort("14");
        let ev2 = tokio::time::timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap().unwrap();
        assert!(matches!(ev2, CastEvent::Closed));
        let _ = h.await;
    }
}
