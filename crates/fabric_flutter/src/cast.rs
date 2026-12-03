//! cast 绑定包（plan 批次③）：`/peercap/cast/1.0.0` 上层屏幕共享（桌面三平台统一）。
//!
//! 方向语义（基座 StreamCast，PF v1.6 §8.7.3）：
//! - 共享方（被看端）：cast_provide 注册 channel（=本端 short_id）+ 采集帧直入 FrameSink，
//!   被动等观众拨入（对端发 op="provide" 信封）；ViewerJoined/Left 经事件流上抛（决议 4 弹窗）
//! - 观看方：cast_watch 拨号对端（params=channel=对端 short_id）发 op="provide" 信封，
//!   自管读循环剥 12B 帧头后经帧流推 Dart（Image.memory 渲染）；
//!   cast_stop_watch 发 CLOSE → 对端会话退出 → ViewerLeft 双端停止（AC-4）
//! 档位（决议 1）：0=480p@10fps / 1=720p@15fps（默认）/ 2=1080p@15fps，JPEG q70。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use fabric::{
    CastConfig, CastHub, Frame, FrameKind, FrameSink, Limits, PeerId, ProviderEvent, Registry,
    SessionCtx, SessionStats, StreamCast, parse_frame_header, short_id_of, CAST_HEADER_LEN,
};
use futures::{SinkExt, StreamExt};
use tokio::sync::Notify;

use crate::bus::Bus;
use crate::frb_generated::StreamSink;

/// 协议名（基座 StreamCast 注册名；Gate target=channel 名模式）
pub const CAST_PROTO: &str = "/peercap/cast/1.0.0";

/// 出站拨号/会话建立超时
const DIAL_TIMEOUT: Duration = Duration::from_secs(15);

/// cast 事件（CAST_BUS；共享方收 Viewer*，观看方收 WatchEnded，错误收 ProviderError）
#[derive(Debug, Clone)]
pub enum CastEventDto {
    /// 观众接入（共享方弹窗提示，决议 4）
    ViewerJoined {
        /// 观众设备代码
        peer: String,
    },
    /// 观众断开（共享方弹窗提示，决议 4）
    ViewerLeft {
        /// 观众设备代码
        peer: String,
    },
    /// 观看结束（对端 CLOSE/断连/主动停止）
    WatchEnded {
        /// 共享方设备代码
        peer: String,
        /// 结束原因（中文短语，UI 展示）
        reason: String,
    },
    /// 共享侧错误（采集初始化失败等；message 为引导文案）
    ProviderError {
        /// 错误描述（TCC 授权引导等）
        message: String,
    },
}

/// 一帧屏幕画面（FRAME_BUS → Dart Image.memory 渲染）
#[derive(Debug, Clone)]
pub struct CastFrameDto {
    /// 共享方设备代码
    pub from: String,
    /// 帧序号（12B 头 seq，单调递增）
    pub seq: u32,
    /// JPEG 编码字节（StreamSink zero-copy → Uint8List，spike 结论）
    pub data: Vec<u8>,
}

/// cast 事件总线（共享方/观看方共用，事件类型区分方向）
static CAST_BUS: OnceLock<Bus<CastEventDto>> = OnceLock::new();
/// 观看方向帧总线（读循环 → Dart 帧流）
static FRAME_BUS: OnceLock<Bus<CastFrameDto>> = OnceLock::new();

/// 本端共享句柄（provide 中）
struct ProvideHandle {
    /// channel 名（=本端 short_id）
    channel: String,
    /// 采集循环停止标志
    stop: Arc<AtomicBool>,
}

/// 观看会话表条目（停止信号；writer 在读循环内持锁）
struct WatchHandle {
    /// 停止信号（cast_stop_watch notify → 读循环发 CLOSE 后退出）
    stop: Arc<Notify>,
}

struct CastState {
    /// 与 StreamCast 转换器共享的 hub（provide 注册、观众事件/反馈来源）
    hub: Arc<CastHub>,
    /// 本端共享句柄（None = 未共享）
    provide: Mutex<Option<ProvideHandle>>,
    /// 本端观看表（peer → 停止信号）
    watches: Mutex<HashMap<String, WatchHandle>>,
}

static CAST_STATE: OnceLock<Arc<CastState>> = OnceLock::new();

fn cast_bus() -> &'static Bus<CastEventDto> {
    CAST_BUS.get_or_init(|| Bus::new(64))
}

fn frame_bus() -> &'static Bus<CastFrameDto> {
    FRAME_BUS.get_or_init(|| Bus::new(256))
}

fn cast_state() -> anyhow::Result<Arc<CastState>> {
    CAST_STATE
        .get()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("基座节点未初始化，请先调用 init"))
}

// ---------- init 注册 ----------

/// init 注册入口（api.rs init_with_ports 装配时调用）：CastHub 自持注入 StreamCast
/// （核实结论 b：Registry::builtin 的 StreamCast 内部 hub 不可得，必须 with_hub 自持）
pub(crate) fn init_state(registry: &mut Registry) -> anyhow::Result<()> {
    let hub = Arc::new(CastHub::new());
    let conv = StreamCast::with_hub(CastConfig::default(), hub.clone());
    registry
        .register(Arc::new(conv))
        .map_err(|e| anyhow::anyhow!("cast 转换器注册失败: {e}"))?;
    CAST_STATE
        .set(Arc::new(CastState {
            hub,
            provide: Mutex::new(None),
            watches: Mutex::new(HashMap::new()),
        }))
        .map_err(|_| anyhow::anyhow!("cast 状态重复初始化"))?;
    Ok(())
}

// ---------- 共享方（被看端） ----------

/// 开启屏幕共享（决议 1 档位：0=480p@10 / 1=720p@15 / 2=1080p@15）。
/// 注册 channel（=本端 short_id）+ 启动采集循环直入 FrameSink；观众接入/断开
/// 经事件流上抛（ViewerJoined/ViewerLeft，决议 4 弹窗提示）。
pub async fn cast_provide(tier: u32) -> anyhow::Result<()> {
    cast_provide_inner(Some(tier)).await?;
    Ok(())
}

/// 内部装配（tier=None 时只注册不采集，供测试注入假帧 / 本地预览扩展）
#[flutter_rust_bridge::frb(ignore)]
pub async fn cast_provide_inner(tier: Option<u32>) -> anyhow::Result<Option<FrameSink>> {
    let st = cast_state()?;
    let mut g = st.provide.lock().unwrap();
    if g.is_some() {
        anyhow::bail!("本端已在屏幕共享中（cast_stop 后可重新开启）");
    }
    let channel = crate::api::short_id();
    let (sink, mut fb_rx, mut ev_rx) =
        st.hub.provide(&channel).map_err(|e| anyhow::anyhow!("cast channel 注册失败: {e}"))?;
    let stop = Arc::new(AtomicBool::new(false));
    // 观众接入/断开事件 → 事件总线（PeerId → short_id 字符串）
    tokio::spawn(async move {
        loop {
            let ev = match ev_rx.recv().await {
                Some(ev) => ev,
                None => break, // channel 关闭（hub.provide 接收端已取走或丢弃）
            };
            match ev {
                ProviderEvent::ViewerJoined { peer } => {
                    cast_bus().publish(CastEventDto::ViewerJoined {
                        peer: short_id_of(peer.as_str())
                            .unwrap_or_else(|| peer.as_str().to_string()),
                    });
                }
                ProviderEvent::ViewerLeft { peer } => {
                    cast_bus().publish(CastEventDto::ViewerLeft {
                        peer: short_id_of(peer.as_str())
                            .unwrap_or_else(|| peer.as_str().to_string()),
                    });
                }
            }
        }
    });
    // 反馈通道排空（v1 不展示延迟，防 64 缓冲满）
    tokio::spawn(async move {
        while fb_rx.recv().await.is_some() {}
    });
    // sink 单一所有权：tier=Some 采集独占（Ok(None)）；tier=None 测试注入独占（Ok(Some)）
    match tier {
        Some(t) => {
            spawn_capture(sink, t, stop.clone());
            *g = Some(ProvideHandle { channel, stop });
            Ok(None)
        }
        None => {
            *g = Some(ProvideHandle { channel, stop });
            Ok(Some(sink))
        }
    }
}

/// 停止屏幕共享（stop 双端停止：注销 channel → frames Sender drop →
/// 既有观众会话广播 Closed 退出；采集循环随标志退出）
pub fn cast_stop() -> anyhow::Result<()> {
    let st = cast_state()?;
    let Some(handle) = st.provide.lock().unwrap().take() else {
        return Ok(()); // 幂等：未共享时无操作
    };
    handle.stop.store(true, Ordering::Release);
    st.hub.take_provider(&handle.channel);
    Ok(())
}

// ---------- 观看方 ----------

/// 观看对端屏幕（决议 4：Gate allow 直接可看、无请求-同意信令）。
/// 拨号对端（params=channel=对端 short_id）发 op="provide" 信封，
/// 帧经读循环剥 12B 头后推帧流（subscribe_cast_frames 渲染）。
pub async fn cast_watch(short_id: String) -> anyhow::Result<()> {
    let st = cast_state()?;
    if st.watches.lock().unwrap().contains_key(&short_id) {
        anyhow::bail!("已在观看 {short_id} 的屏幕");
    }
    let node = crate::api::node()?;
    let addr = crate::api::peer_addr_of(&node, &short_id, DIAL_TIMEOUT).await?;
    // 出站拨号：发起方 Gate 判定（proto=cast，target=channel=对端 short_id）
    let io = node
        .open_tunnel_stream(&addr, CAST_PROTO, &short_id, DIAL_TIMEOUT)
        .await
        .map_err(|e| anyhow::anyhow!("拨号 {short_id} 失败: {e}"))?;
    // 角色信封：op=provide（本机 viewer 消费对端 provide；基座 StreamCast::open 读首帧定角色）
    let mut writer = io.writer;
    let op = Frame::new(FrameKind::Meta, 0, br#"{"op":"provide"}"#.to_vec())
        .map_err(|e| anyhow::anyhow!("cast 信封构造失败: {e}"))?;
    writer.send(op).await.map_err(|e| anyhow::anyhow!("cast 信封发送失败: {e}"))?;
    // 停止信号登记 + 读循环接管（writer move 进循环，停止时发 CLOSE 双端退出）
    let stop = Arc::new(Notify::new());
    st.watches.lock().unwrap().insert(short_id.clone(), WatchHandle { stop: stop.clone() });
    let peer = short_id.clone();
    let st = st.clone(); // 读循环持 Arc 访问观看表（对端断开或停止时清理登记）
    tokio::spawn(async move {
        let mut reason = "对端断开".to_string();
        let mut writer = writer;
        let mut reader = io.reader;
        loop {
            let item = tokio::select! {
                item = reader.next() => item,
                _ = stop.notified() => {
                    reason = "已停止观看".to_string();
                    // CLOSE 立即通知对端（run_provider 退出 → ViewerLeft 上抛，双端停止）
                    if let Ok(f) = Frame::close("停止观看") {
                        let _ = writer.send(f).await;
                    }
                    break;
                }
            };
            match item {
                Some(Ok(frame)) => match frame.kind {
                    FrameKind::Close => {
                        reason = "对端停止共享".to_string();
                        break;
                    }
                    FrameKind::Data => {
                        // 12B 头（stream+seq+ts_ms）后即 JPEG payload；头解析失败整帧丢弃
                        if frame.payload.len() >= CAST_HEADER_LEN {
                            if let Some((_, seq, _)) = parse_frame_header(&frame.payload) {
                                frame_bus().publish(CastFrameDto {
                                    from: peer.clone(),
                                    seq,
                                    data: frame.payload[CAST_HEADER_LEN..].to_vec(),
                                });
                            }
                        }
                    }
                    _ => {}
                },
                Some(Err(_)) => break,
                None => break,
            }
        }
        // 会话收尾：仅当表条目仍在（非 cast_stop_watch 主动路径）时上抛结束事件
        if st.watches.lock().unwrap().remove(&peer).is_some() {
            cast_bus().publish(CastEventDto::WatchEnded { peer, reason });
        }
    });
    Ok(())
}

/// 停止观看（stop 双端停止的对端主动路径：notify 读循环发 CLOSE → 对端退出）
pub async fn cast_stop_watch(short_id: String) -> anyhow::Result<()> {
    let st = cast_state()?;
    if let Some(h) = st.watches.lock().unwrap().remove(&short_id) {
        h.stop.notify_one();
    }
    Ok(())
}

// ---------- 订阅（Dart 侧） ----------

/// 订阅 cast 事件流（共享方 Viewer* 弹窗 / 观看方 WatchEnded / ProviderError 引导）
pub fn subscribe_cast_events(sink: StreamSink<CastEventDto>) -> anyhow::Result<()> {
    let mut rx = cast_bus().subscribe();
    std::thread::spawn(move || loop {
        match rx.blocking_recv() {
            Ok(ev) => {
                let _ = sink.add(ev);
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    });
    Ok(())
}

/// 订阅观看帧流（JPEG 字节流 → Image.memory；zero-copy 传递）
pub fn subscribe_cast_frames(sink: StreamSink<CastFrameDto>) -> anyhow::Result<()> {
    let mut rx = frame_bus().subscribe();
    std::thread::spawn(move || loop {
        match rx.blocking_recv() {
            Ok(f) => {
                let _ = sink.add(f);
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    });
    Ok(())
}

/// 测试订阅（Rust 侧原始总线）
#[flutter_rust_bridge::frb(ignore)]
pub fn subscribe_cast_bus() -> anyhow::Result<tokio::sync::broadcast::Receiver<CastEventDto>> {
    Ok(cast_bus().subscribe())
}

/// 测试订阅（Rust 侧原始帧总线）
#[flutter_rust_bridge::frb(ignore)]
pub fn subscribe_frame_bus() -> anyhow::Result<tokio::sync::broadcast::Receiver<CastFrameDto>> {
    Ok(frame_bus().subscribe())
}

// ---------- 档位与采集（决议 1/6：桌面三平台 Rust 侧统一） ----------

/// 档位参数（目标高, 帧率）
fn tier_params(tier: u32) -> (u32, u32) {
    match tier {
        0 => (480, 10),
        1 => (720, 15),
        _ => (1080, 15),
    }
}

/// 启动采集线程（同步循环：Capturer 阻塞取帧 + 编码，不经 async runtime）
fn spawn_capture(sink: FrameSink, tier: u32, stop: Arc<AtomicBool>) {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        let (target_h, fps) = tier_params(tier);
        std::thread::spawn(move || {
            if let Err(e) = capture_loop(sink, target_h, fps, stop) {
                // 采集异常（TCC 授权缺失等）上抛引导事件后结束
                cast_bus().publish(CastEventDto::ProviderError {
                    message: format!("屏幕采集异常: {e}"),
                });
            }
        });
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        // 移动端采集随移动端 FFI 绑定排期（requirement L22 分批口径，follow-up）
        let _ = (sink, tier, stop);
    }
}

/// 采集循环（桌面三平台）：xcap 截屏（RGBA 直出）+ 等比缩放 → JPEG q70 → FrameSink
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn capture_loop(
    sink: FrameSink,
    target_h: u32,
    fps: u32,
    stop: Arc<AtomicBool>,
) -> anyhow::Result<()> {
    use xcap::Monitor;
    let monitor = Monitor::all()
        .map_err(|e| anyhow::anyhow!("显示器枚举失败: {e}"))?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("无可用显示器"))?;
    let interval = Duration::from_millis((1000 / fps.max(1)) as u64);
    loop {
        if stop.load(Ordering::Acquire) {
            break Ok(());
        }
        // 同步截屏（RGBA 直出，宽高随帧实际值；失败多为 TCC 屏幕录制授权缺失）
        let rgba = match monitor.capture_image() {
            Ok(img) => img,
            Err(e) => break Err(anyhow::anyhow!("截屏失败（macOS 需屏幕录制授权）: {e}")),
        };
        let jpeg = encode_frame(&rgba, target_h)?;
        // broadcast 无活跃 receiver（观众尚未接入）时 send 必 Err——属常态而非
        // 注销信号，丢帧继续采集待观众；cast_stop 经 stop 标志在循环头退出
        let _ = sink.send(jpeg);
        std::thread::sleep(interval);
    }
}

/// 编码：RGBA → 等比缩放至目标高（仅缩小）→ JPEG q70
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn encode_frame(rgba: &image::RgbaImage, target_h: u32) -> anyhow::Result<Vec<u8>> {
    use image::ExtendedColorType;
    use image::codecs::jpeg::JpegEncoder;
    use image::imageops::FilterType;
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        anyhow::bail!("帧尺寸异常: {w}×{h}");
    }
    let mut out = Vec::with_capacity(128 * 1024);
    let mut enc = JpegEncoder::new_with_quality(&mut out, 70);
    if target_h < h {
        // 等比缩小（档位 480p/720p/1080p 低于源高时）
        let tw = (((w as u64) * (target_h as u64)) / (h as u64)).max(1) as u32;
        let scaled = image::imageops::resize(rgba, tw, target_h, FilterType::Triangle);
        enc.encode(scaled.as_raw(), tw, target_h, ExtendedColorType::Rgba8)?;
    } else {
        enc.encode(rgba.as_raw(), w, h, ExtendedColorType::Rgba8)?;
    }
    Ok(out)
}

// ---------- 测试辅助 ----------

/// 会话上下文构造（duplex 测试共用；peer 不合法时 short_id_of 走 fallback）
#[flutter_rust_bridge::frb(ignore)]
pub fn test_ctx(peer: &str, proto: &str, params: &str) -> SessionCtx {
    SessionCtx {
        session_id: 1,
        peer: PeerId::new(peer.to_string()),
        proto: proto.to_string(),
        params: params.to_string(),
        limits: Limits::default(),
        stats: Arc::new(SessionStats::default()),
        on_violation: None,
    }
}
