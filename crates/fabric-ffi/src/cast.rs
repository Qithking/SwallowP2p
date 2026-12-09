//! cast 本地共享面 FFI（批次 1，PF 6.12 桥接）：hub / provide / watch / sink / feedback
//!
//! - hub 句柄：帧扇出中心（与 StreamCast converter 经 ffi_registry_register_cast 绑定）
//! - provide：FrameSink 句柄 + 反馈泵（feedback_fn）+ 观众事件泵（viewer_fn）
//! - watch：CastEvent 泵（frame_fn / tier_fn / closed_fn）+ FeedbackSlot 句柄
//! - 跨节点观看路径（批次 1 测试用例口径）：上层经 ffi_open_tunnel 拨入后写角色信封
//!   META（op=watch / op=provide）+ 帧流；批次 2 交付专用 ffi_cast_dial（CastOp 信封封装）
//! - parse_header：12B 帧头解析纯函数（上层 LocalCodec / 渲染缓冲转发用）
//! - 泵生命周期：全部注册进 hub 条目泵集合，ffi_handle_free(hub) 统一停泵

use std::ffi::{c_char, c_void, CString};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};

use fabric::{CastConfig, CastEvent, CastHub, Feedback, ProviderEvent, StreamCast};
#[cfg(not(windows))]
use fabric::{CupsBackend, PrintGw, PrintGwConfig};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::error::{boundary_r, fabric_err, set_last_error, FFI_ERR_BAD_ARGS, FFI_ERR_BAD_HANDLE, FFI_OK};
use crate::handle::{Entry, HANDLES};
use crate::util::{read_bytes, read_str, spawn_cbs_pump, UdPtr};

/// hub 条目：hub 本体 + 回调泵集合（ffi_handle_free 统一停）
pub(crate) struct CastHubEntry {
    pub hub: Arc<CastHub>,
    pub pumps: Mutex<Vec<CastPump>>,
}

/// cast 回调泵（stop 通知 + join；hub 释放时统一停）
pub(crate) struct CastPump {
    pub stop: Arc<Notify>,
    pub join: JoinHandle<()>,
}

/// provider 侧回调（fabric.h `ffi_cast_provider_callbacks` 镜像；repr(C) ABI 锚定）
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CastProvideCbs {
    /// 观众反馈（FR-CAST-03：rtt / 丢包 ppm / 抖动 / 缓冲水位）
    pub feedback_fn: Option<
        unsafe extern "C" fn(ud: *mut c_void, rtt_ms: u32, loss_ppm: u32, jitter_ms: u32, buf_ms: u32),
    >,
    /// 观众接入 / 离开（joined = 1/0；peer 指针仅回调期内有效，须拷贝）
    pub viewer_fn: Option<unsafe extern "C" fn(ud: *mut c_void, joined: i32, peer: *const c_char)>,
}

// unsafe fn 指针无自动 Send/Sync：跨线程注册的安全性由上层按 FR-BIND-08 约定自保证
unsafe impl Send for CastProvideCbs {}
unsafe impl Sync for CastProvideCbs {}

/// viewer 侧回调（CastEvent 投影；fabric.h `ffi_cast_watch_callbacks` 镜像）
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CastWatchCbs {
    /// 视频帧（12B 头已解析投影；data 指针仅回调期内有效，须拷贝）
    pub frame_fn: Option<
        unsafe extern "C" fn(ud: *mut c_void, stream: u32, seq: u32, ts_ms: u32, data: *const u8, len: u32),
    >,
    /// 档位边界通知（FR-CAST-04）
    pub tier_fn: Option<unsafe extern "C" fn(ud: *mut c_void, tier: u32)>,
    /// 子流断开（撤销 / 空闲 / 超时 / 对端 CLOSE）
    pub closed_fn: Option<unsafe extern "C" fn(ud: *mut c_void)>,
}

unsafe impl Send for CastWatchCbs {}
unsafe impl Sync for CastWatchCbs {}

// ---------- hub / converter 绑定 ----------

/// 创建 cast hub 句柄（帧扇出中心；经 ffi_registry_register_cast 绑到 StreamCast converter）
#[no_mangle]
pub extern "C" fn ffi_cast_hub_new(out_hub: *mut u64) -> i32 {
    boundary_r(|| {
        if out_hub.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        let h = HANDLES.insert(Entry::CastHub(CastHubEntry {
            hub: Arc::new(CastHub::new()),
            pumps: Mutex::new(Vec::new()),
        }));
        unsafe { *out_hub = h };
        Ok(FFI_OK)
    })
}

/// 注册 StreamCast converter（绑 hub 句柄）到注册表。内建注册表已含 cast 协议
/// （自带 hub）→ 重名注册 = 正数段；跨节点测试请用非内建注册表 + 本函数。
#[no_mangle]
pub extern "C" fn ffi_registry_register_cast(registry: u64, hub: u64) -> i32 {
    boundary_r(|| {
        let Some(hub) = HANDLES.cast_hub(hub) else { return Err(FFI_ERR_BAD_HANDLE) };
        let cast = Arc::new(StreamCast::with_hub(CastConfig::default(), hub));
        // 注册结果原样传播：重名等业务错 = 正数段（fabric.h 契约），不得吞成 BAD_HANDLE
        HANDLES.registry_register(registry, cast)?;
        Ok(FFI_OK)
    })
}

/// 注册 PrintGw converter（注入 CUPS 后端）到注册表（PF 6.15，macOS/Linux）。
/// CupsBackend 调用 lpstat/lp 子进程——Windows 首版不含 PrintGw（编译门控）。
/// 注册结果原样传播：重名等业务错 = 正数段。
#[cfg(not(windows))]
#[no_mangle]
pub extern "C" fn ffi_registry_register_print(registry: u64) -> i32 {
    boundary_r(|| {
        let backend = Arc::new(CupsBackend::default());
        let print = Arc::new(PrintGw::new(PrintGwConfig::with_backend(backend)));
        HANDLES.registry_register(registry, print)?;
        Ok(FFI_OK)
    })
}

/// Windows 桩：PrintGw 不支持 Windows（CUPS 不可用），返回 BAD_ARGS。
#[cfg(windows)]
#[no_mangle]
pub extern "C" fn ffi_registry_register_print(_registry: u64) -> i32 {
    crate::error::FFI_ERR_BAD_ARGS
}

// ---------- provider 侧 ----------

/// provider 注册：hub.provide → FrameSink 句柄 + 反馈泵 + 观众事件泵。
/// channel 会话数超限 / 非法 = 正数段。
#[no_mangle]
pub extern "C" fn ffi_cast_provide(
    hub: u64,
    channel: *const c_char,
    cbs: CastProvideCbs,
    ud: *mut c_void,
    out_sink: *mut u64,
) -> i32 {
    boundary_r(|| {
        let channel = read_str(channel)?.to_string();
        if out_sink.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        let Some(hub_arc) = HANDLES.cast_hub(hub) else { return Err(FFI_ERR_BAD_HANDLE) };
        let (sink, fb_rx, ev_rx) = match hub_arc.provide(&channel) {
            Ok(v) => v,
            Err(e) => return Err(fabric_err(e)),
        };
        let ud = UdPtr(ud);
        // 反馈泵：观众 Feedback 逐条推 feedback_fn（FR-CAST-03）
        let fb_stop = Arc::new(Notify::new());
        let fb_join: JoinHandle<()> = spawn_cbs_pump(fb_rx, fb_stop.clone(), move |fb| {
            if let Some(f) = cbs.feedback_fn {
                let _ = std::panic::catch_unwind(AssertUnwindSafe(|| unsafe {
                    f(ud.ptr(), fb.rtt_ms, fb.loss_ppm, fb.jitter_ms, fb.buf_ms)
                }));
            }
            true
        });
        // 观众事件泵：接入 / 离开（PF v1.6 8.7.3 共享提示）
        let ev_stop = Arc::new(Notify::new());
        let ev_join: JoinHandle<()> = spawn_cbs_pump(ev_rx, ev_stop.clone(), move |ev| {
            let (joined, peer_s) = match ev {
                ProviderEvent::ViewerJoined { peer } => (1, peer.to_string()),
                ProviderEvent::ViewerLeft { peer } => (0, peer.to_string()),
            };
            if let Some(f) = cbs.viewer_fn {
                if let Ok(c) = CString::new(peer_s) {
                    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| unsafe {
                        f(ud.ptr(), joined, c.as_ptr())
                    }));
                }
            }
            true
        });
        HANDLES.cast_hub_push_pump(hub, CastPump { stop: fb_stop, join: fb_join });
        HANDLES.cast_hub_push_pump(hub, CastPump { stop: ev_stop, join: ev_join });
        let sink_h = HANDLES.insert(Entry::CastSink(Arc::new(sink)));
        unsafe { *out_sink = sink_h };
        Ok(FFI_OK)
    })
}

/// 推送一帧进扇出通道（payload = 12B 帧头 + 裸帧数据；帧头经 ffi_frame_header 构造
/// 或上层自有编码器产出）。通道满 / provider 已拆 = 正数段。
#[no_mangle]
pub extern "C" fn ffi_cast_sink_push(sink: u64, data: *const u8, len: u32) -> i32 {
    boundary_r(|| {
        let chunk = unsafe { read_bytes(data, len)? };
        let Some(s) = HANDLES.cast_sink(sink) else { return Err(FFI_ERR_BAD_HANDLE) };
        s.send(chunk.to_vec()).map_err(fabric_err)?;
        Ok(FFI_OK)
    })
}

/// 取消 provider 注册（会话拆除；返回 1 = 本机持有并已拆，0 = 不持有）
#[no_mangle]
pub extern "C" fn ffi_cast_take_provider(hub: u64, channel: *const c_char) -> i32 {
    boundary_r(|| {
        let channel = read_str(channel)?;
        let Some(hub) = HANDLES.cast_hub(hub) else { return Err(FFI_ERR_BAD_HANDLE) };
        Ok(i32::from(hub.take_provider(channel)))
    })
}

// ---------- viewer 侧 ----------

/// viewer 注册：hub.watch → CastEvent 泵（closed 后自退）+ FeedbackSlot 句柄。
/// 上层经 ffi_cast_feedback_update 更新最新反馈，基座按周期取值发反馈帧。
#[no_mangle]
pub extern "C" fn ffi_cast_watch(
    hub: u64,
    channel: *const c_char,
    cbs: CastWatchCbs,
    ud: *mut c_void,
    out_slot: *mut u64,
) -> i32 {
    boundary_r(|| {
        let channel = read_str(channel)?.to_string();
        if out_slot.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        let Some(hub_arc) = HANDLES.cast_hub(hub) else { return Err(FFI_ERR_BAD_HANDLE) };
        let (ev_rx, slot) = hub_arc.watch(&channel);
        let ud = UdPtr(ud);
        let stop = Arc::new(Notify::new());
        let join: JoinHandle<()> = spawn_cbs_pump(ev_rx, stop.clone(), move |ev| {
            match ev {
                CastEvent::Frame { stream, seq, ts_ms, payload } => {
                    if let Some(f) = cbs.frame_fn {
                        let (p, n) = (payload.as_ptr(), payload.len());
                        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| unsafe {
                            f(ud.ptr(), stream, seq, ts_ms, p, n as u32)
                        }));
                    }
                }
                CastEvent::Tier(t) => {
                    if let Some(f) = cbs.tier_fn {
                        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| unsafe {
                            f(ud.ptr(), t)
                        }));
                    }
                }
                CastEvent::StatsAck { .. } => {
                    // PF v2.0 8.7.3 stats ack：通用观看泵不上抛——观看端 RTT
                    // 统计归上层绑定包观看会话（watch_in_data 回显换算口径，
                    // fps/码率上层 Dart 统计零基座）；此泵为通用 dlopen 消费面
                }
                CastEvent::Closed => {
                    if let Some(f) = cbs.closed_fn {
                        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| unsafe {
                            f(ud.ptr())
                        }));
                    }
                    return false; // 频道关闭退出泵
                }
            }
            true
        });
        // 先注册泵后插句柄（先查后插）：泵注册失败路径不留下孤儿 slot 条目
        let stop2 = stop.clone();
        if !HANDLES.cast_hub_push_pump(hub, CastPump { stop, join }) {
            // 泵未入集合不会被 hub 释放时统一停：显式通知退出，防孤儿任务
            stop2.notify_one();
            return Err(FFI_ERR_BAD_HANDLE); // hub 释放竞态
        }
        let slot_h = HANDLES.insert(Entry::CastSlot(slot));
        unsafe { *out_slot = slot_h };
        Ok(FFI_OK)
    })
}

/// 更新观众反馈槽（基座按 CastConfig.feedback_period 取值发反馈帧）
#[no_mangle]
pub extern "C" fn ffi_cast_feedback_update(
    slot: u64,
    rtt_ms: u32,
    loss_ppm: u32,
    jitter_ms: u32,
    buf_ms: u32,
) -> i32 {
    boundary_r(|| {
        let Some(s) = HANDLES.cast_slot(slot) else { return Err(FFI_ERR_BAD_HANDLE) };
        s.update(Feedback { rtt_ms, loss_ppm, jitter_ms, buf_ms });
        Ok(FFI_OK)
    })
}

// ---------- 纯函数 ----------

/// 解析 12B 视频帧头（stream/seq/ts_ms 各 u32 LE）；缓冲不足 12B = BAD_ARGS
#[no_mangle]
pub extern "C" fn ffi_cast_parse_header(
    data: *const u8,
    len: u32,
    out_stream: *mut u32,
    out_seq: *mut u32,
    out_ts: *mut u32,
) -> i32 {
    boundary_r(|| {
        let chunk = unsafe { read_bytes(data, len)? };
        if out_stream.is_null() || out_seq.is_null() || out_ts.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        match fabric::parse_frame_header(chunk) {
            Some((s, q, t)) => {
                unsafe {
                    *out_stream = s;
                    *out_seq = q;
                    *out_ts = t;
                }
                Ok(FFI_OK)
            }
            None => {
                set_last_error("帧头缓冲不足 12 字节");
                Err(FFI_ERR_BAD_ARGS)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handle::ffi_handle_free;
    use crate::node::{ffi_registry_free, ffi_registry_new};

    /// 回归（FFI-ERR-01）：重名注册必须返回正数段业务码（RegistryDuplicate 映射），
    /// 不得吞成 FFI_ERR_BAD_HANDLE（fabric.h 契约：注册表重名 = 正数段）。
    #[test]
    fn register_cast_duplicate_returns_fabric_code() {
        let _g = crate::handle::TEST_GUARD.lock().expect("poisoned");
        let (mut reg, mut hub) = (0u64, 0u64);
        assert_eq!(ffi_registry_new(0, &mut reg), FFI_OK);
        assert_eq!(ffi_cast_hub_new(&mut hub), FFI_OK);
        // 首次注册成功
        assert_eq!(ffi_registry_register_cast(reg, hub), FFI_OK);
        // 重名注册 → 正数段（而非 BAD_HANDLE）
        let rc = ffi_registry_register_cast(reg, hub);
        assert!(rc > 0, "重名注册应返回正数段 FabricError 码，实际 {rc}");
        assert_eq!(ffi_handle_free(hub), FFI_OK);
        assert_eq!(ffi_registry_free(reg), FFI_OK);
    }
}
