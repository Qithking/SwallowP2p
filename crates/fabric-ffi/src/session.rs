//! 会话句柄（批次 1，FR-BIND-08）：消费端隧道（open_tunnel 读泵/写桥）与提供端
//! converter 会话共用基础设施。
//!
//! - 会话体两种形态（SessionBody）：
//!   Pumped —— writer 留写桥（ffi_session_write），reader 由泵逐帧推 data_fn；
//!   RawIo  —— SessionIo 完整保留（converter 未注册 data_fn 的流模式，供 blockstream 消费）
//! - 读泵：逐帧二进制回调（data_fn）；EOF/停机正常退出，帧错误 = 协议违规（泵返回 Err）
//! - 停机通道：mpsc（消息可缓存，无 Notify waiter 竞态）；ffi_session_close 与 converter
//!   abort 钩子共用同一条通道
//! - 收尾职责：消费端 = 泵包装任务自收尾（close_fn + 句柄移除）；
//!   提供端 = converter open await 泵结束后收尾（converter.rs）

use std::ffi::{c_char, c_void};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use fabric::{Frame, FrameCodec, FrameKind, RawStream, SessionCtx, SessionIo};
use futures::{SinkExt, StreamExt};
use tokio::io::{ReadHalf, WriteHalf};
use tokio::sync::mpsc;
use tokio_util::codec::{FramedRead, FramedWrite};

use crate::error::{boundary_r, fabric_err, FFI_ERR_BAD_ARGS, FFI_ERR_BAD_HANDLE, FFI_OK};
use crate::handle::{Entry, HANDLES};
use crate::runtime;
use crate::util::{push_close_fn, read_bytes, read_str, timeout_or_default, UdPtr};

/// 会话写桥类型（泵模式 writer；handle.rs 访问器复用）
pub(crate) type SessionWriter = Arc<Mutex<FramedWrite<WriteHalf<RawStream>, FrameCodec>>>;

/// 会话体（泵模式 / 裸流模式互斥）
pub(crate) enum SessionBody {
    /// 泵模式：writer 留写桥（写互斥由本锁承担；不持句柄表锁 block_on，防锁序死锁）；
    /// reader 由泵消费（消费端 = 包装任务自收尾；提供端 = converter open 直接 await 泵）
    Pumped { writer: SessionWriter },
    /// 流模式：SessionIo 完整保留（blockstream recv_file 消费）
    RawIo(SessionIo),
}

/// 会话句柄条目
pub(crate) struct SessionEntry {
    pub body: SessionBody,
    /// 提供端会话上下文（report_violation 用；消费端 None）
    pub ctx: Option<SessionCtx>,
    /// 主动停机通道（close/abort → 泵或 open 的 select 退出）
    pub close_tx: mpsc::Sender<()>,
}

/// 会话数据回调集（fabric.h `ffi_session_callbacks` 镜像；repr(C) ABI 锚定）
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SessionDataCbs {
    /// 数据帧回调：kind/flags + payload 二进制。指针参数仅回调期内有效（须拷贝）；
    /// 回调在基座 runtime 线程执行，须快速返回（FR-BIND-08）
    pub data_fn: Option<unsafe extern "C" fn(ud: *mut c_void, session: u64, kind: u8, flags: u8, data: *const u8, len: u32)>,
    /// 会话关闭回调：err 空串 = 正常（EOF/主动关闭），非空 = 协议违规文本
    pub close_fn: Option<unsafe extern "C" fn(ud: *mut c_void, session: u64, err: *const c_char)>,
}

// unsafe fn 指针无自动 Send/Sync：跨线程注册的安全性由上层按 FR-BIND-08 约定自保证
unsafe impl Send for SessionDataCbs {}
unsafe impl Sync for SessionDataCbs {}

/// 读泵循环：逐帧推 data_fn；停机（rx）/EOF 正常返回，帧错误返回违规文本。
/// 消费端由包装任务调用（自收尾）；提供端由 converter open 直接 await。
pub(crate) async fn pump_loop(
    mut reader: FramedRead<ReadHalf<RawStream>, FrameCodec>,
    session: u64,
    data_fn: Option<unsafe extern "C" fn(*mut c_void, u64, u8, u8, *const u8, u32)>,
    ud: UdPtr,
    mut close_rx: mpsc::Receiver<()>,
) -> Result<(), String> {
    loop {
        let item = tokio::select! {
            _ = close_rx.recv() => return Ok(()),
            item = reader.next() => item,
        };
        match item {
            Some(Ok(frame)) => {
                if let Some(f) = data_fn {
                    let (p, n) = (frame.payload.as_ptr(), frame.payload.len());
                    // 单条回调 panic 已拦截，不阻断泵（违规不丢账）
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                        f(ud.ptr(), session, frame.kind.to_u8(), frame.flags, p, n as u32)
                    }));
                }
            }
            Some(Err(e)) => return Err(e.to_string()), // 协议违规（FR-SESS-04）
            None => return Ok(()),                     // 对端 EOF
        }
    }
}

// ---------- 消费端隧道 ----------

/// 打开出站隧道（open_tunnel_stream）：reader 交读泵（data_fn 逐帧回调），
/// writer 留写桥（ffi_session_write）。close_fn 在泵退出时触发（EOF/违规/主动关闭）。
/// timeout_ms：0 = 缺省 30s（连接建立超时）。
#[no_mangle]
pub extern "C" fn ffi_open_tunnel(
    h: u64,
    addr: *const c_char,
    proto: *const c_char,
    target: *const c_char,
    timeout_ms: u64,
    cbs: SessionDataCbs,
    ud: *mut c_void,
    out_session: *mut u64,
) -> i32 {
    boundary_r(|| {
        let addr = read_str(addr)?;
        let proto = read_str(proto)?;
        let target = read_str(target)?;
        if out_session.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        let Some(node) = HANDLES.node(h) else { return Err(FFI_ERR_BAD_HANDLE) };
        let io = match runtime().block_on(
            node.open_tunnel_stream(addr, proto, target, timeout_or_default(timeout_ms)),
        ) {
            Ok(io) => io,
            Err(e) => return Err(fabric_err(e)),
        };
        // 拆 io：reader → 读泵；writer → 写桥（句柄先落表，泵回调需要 session 号）
        let SessionIo { reader, writer } = io;
        let (close_tx, close_rx) = mpsc::channel(1);
        let session = HANDLES.insert(Entry::Session(SessionEntry {
            body: SessionBody::Pumped { writer: Arc::new(Mutex::new(writer)) },
            ctx: None,
            close_tx,
        }));
        let ud = UdPtr(ud);
        // 消费端泵包装任务：自收尾（close_fn + 句柄移除）
        runtime().spawn(async move {
            let r = pump_loop(reader, session, cbs.data_fn, ud, close_rx).await;
            let err_text = r.err().unwrap_or_default();
            push_close_fn(cbs.close_fn, ud, session, &err_text);
            HANDLES.remove(session);
        });
        unsafe { *out_session = session };
        Ok(FFI_OK)
    })
}

// ---------- 写桥 / 关闭 / 违规上报 ----------

/// 写一帧（kind 须为 0x01..0x05；flags 仅 EOM|URGENT；payload ≤ 1 MiB）。
/// 阻塞至写完（背压传导对端窗口）；流模式（RawIo）会话不支持本调用。
#[no_mangle]
pub extern "C" fn ffi_session_write(h: u64, kind: u8, flags: u8, data: *const u8, len: u32) -> i32 {
    boundary_r(|| {
        let Some(k) = FrameKind::from_u8(kind) else {
            return Err(fabric_err(format!("非法帧类型: 0x{kind:02x}")));
        };
        let chunk = unsafe { read_bytes(data, len)? };
        let frame = match Frame::new(k, flags, Bytes::copy_from_slice(chunk)) {
            Ok(f) => f,
            Err(e) => return Err(fabric_err(e)),
        };
        let Some(writer) = HANDLES.session_writer(h) else {
            crate::error::set_last_error("句柄悬垂或会话为流模式（RawIo 不可写）");
            return Err(FFI_ERR_BAD_HANDLE);
        };
        let mut g = writer.lock().expect("poisoned");
        runtime().block_on(g.send(frame)).map_err(fabric_err)?;
        Ok(FFI_OK)
    })
}

/// 关闭会话：发 CLOSE 帧（尽力而为）→ 停泵 → 句柄移除 → close_fn 由泵包装任务触发。
/// reason 随 CLOSE 帧载荷交对端（≤ 1 MiB）。
#[no_mangle]
pub extern "C" fn ffi_session_close(h: u64, reason: *const c_char) -> i32 {
    boundary_r(|| {
        let reason = if reason.is_null() { "" } else { read_str(reason)? };
        let Some(entry) = HANDLES.take_session(h) else { return Err(FFI_ERR_BAD_HANDLE) };
        // CLOSE 帧尽力而为（写失败不影响关闭语义）
        let close = match Frame::close(reason) {
            Ok(f) => f,
            Err(e) => return Err(fabric_err(e)),
        };
        match entry.body {
            SessionBody::Pumped { writer } => {
                let mut g = writer.lock().expect("poisoned");
                let _ = runtime().block_on(g.send(close));
                // 泵包装任务自行退出并触发 close_fn（不在此 join，避免阻塞调用线程）
            }
            SessionBody::RawIo(mut io) => {
                let _ = runtime().block_on(io.writer.send(close));
            }
        }
        // 关闭停机通道通知泵 / converter open 退出（recv 端等全部 sender drop；
        // 原 `let _ = send(())` 的 future 从未 await、消息从未入队，显式 drop 语义等价）
        drop(entry.close_tx);
        Ok(FFI_OK)
    })
}

/// 上报协议违规（FR-SESS-04，仅提供端会话有治理面）：返回 1 = 已达上限应断连；
/// 0 = 未达上限或无治理面（消费端会话治理在对端）；悬垂句柄 = BAD_HANDLE（负数）
#[no_mangle]
pub extern "C" fn ffi_session_report_violation(h: u64, kind: *const c_char) -> i32 {
    boundary_r(|| {
        let kind = read_str(kind)?.to_string();
        Ok(match HANDLES.with_session(h, |s| {
            s.ctx.as_ref().map(|ctx| ctx.report_violation(kind.clone()))
        }) {
            None => FFI_ERR_BAD_HANDLE,
            Some(Some(true)) => 1,
            Some(_) => 0,
        })
    })
}
