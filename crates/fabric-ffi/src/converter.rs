//! 转换器回调桥（批次 1，跨 ABI 回调桥核心）：FfiConverterBridge: impl fabric::Converter
//!
//! - open(ctx, io)：data_fn 已注册 → 泵模式（reader 直接 await 泵循环、writer 留写桥）；
//!   未注册 → 流模式（SessionIo 完整入句柄表，供 blockstream recv_file 消费）
//! - 通知面：open_fn(ud, session, ctx_json) 一次；data_fn 逐帧；close_fn 一次（收尾）
//! - abort(session_id)：Gate 撤回强制关 → 停机通道 send（与 ffi_session_close 同路）
//! - ctx JSON：SessionCtx 无 Serialize，手工构造（Duration 口径 = 秒，FR-BIND-08）

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::sync::{Arc, Mutex};

use fabric::{Converter, FabricError, SessionCtx, SessionIo};
use tokio::sync::mpsc;

use crate::error::{boundary_r, FFI_OK};
use crate::handle::{Entry, HANDLES};
use crate::session::{pump_loop, SessionBody, SessionEntry};
use crate::util::{push_close_fn, read_str, UdPtr};

/// 转换器回调集（fabric.h `ffi_converter_callbacks` 镜像；repr(C) ABI 锚定）
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ConverterCbs {
    /// 会话打开：ctx_json = {session_id, peer, proto, params, limits}（Duration=秒）。
    /// session 参数为 FFI 会话句柄（ffi_session_write/close/report_violation 用）
    pub open_fn: Option<unsafe extern "C" fn(ud: *mut c_void, session: u64, ctx_json: *const c_char)>,
    /// 数据帧：kind/flags + payload 二进制（指针仅回调期内有效，须拷贝）
    pub data_fn: Option<unsafe extern "C" fn(ud: *mut c_void, session: u64, kind: u8, flags: u8, data: *const u8, len: u32)>,
    /// 会话关闭：err 空串 = 正常（EOF/主动关闭/abort），非空 = 协议违规文本
    pub close_fn: Option<unsafe extern "C" fn(ud: *mut c_void, session: u64, err: *const c_char)>,
}

// unsafe fn 指针无自动 Send/Sync：跨线程注册的安全性由上层按 FR-BIND-08 约定自保证
unsafe impl Send for ConverterCbs {}
unsafe impl Sync for ConverterCbs {}

/// FFI 转换器桥：proto 路由到本实例，open 内拆会话入句柄表并推回调
pub(crate) struct FfiConverterBridge {
    proto: String,
    cbs: ConverterCbs,
    ud: UdPtr,
    /// ctx.session_id → 停机通道（abort 钩子强制关；close 后移除）
    aborts: Mutex<HashMap<String, mpsc::Sender<()>>>,
}

// ud 裸指针跨线程注册的安全性由上层按 FR-BIND-08 约定自保证（与 ConverterCbs 同口径）
unsafe impl Send for FfiConverterBridge {}
unsafe impl Sync for FfiConverterBridge {}

#[async_trait::async_trait]
impl Converter for FfiConverterBridge {
    fn proto(&self) -> &str {
        &self.proto
    }

    fn describe(&self) -> String {
        format!("FFI bridge({})", self.proto)
    }

    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        let sid = ctx.session_id.to_string();
        // ctx 深拷贝入句柄表（SessionCtx 无 Clone；字段全 pub，逐项克隆共享 Arc）
        let ctx_copy = SessionCtx {
            session_id: ctx.session_id,
            peer: ctx.peer.clone(),
            proto: ctx.proto.clone(),
            params: ctx.params.clone(),
            limits: ctx.limits.clone(),
            stats: ctx.stats.clone(),
            on_violation: ctx.on_violation.clone(),
        };
        let (close_tx, mut close_rx) = mpsc::channel(1);
        let session;
        let r: Result<(), String>;
        if let Some(data_fn) = self.cbs.data_fn {
            // 泵模式：writer 留写桥，reader 随 open 同任务 await（open 返回即会话结束）
            let SessionIo { reader, writer } = io;
            session = HANDLES.insert(Entry::Session(SessionEntry {
                body: SessionBody::Pumped { writer: Arc::new(Mutex::new(writer)) },
                ctx: Some(ctx_copy),
                close_tx: close_tx.clone(),
            }));
            self.aborts.lock().expect("poisoned").insert(sid.clone(), close_tx);
            self.notify_open(session, &ctx);
            r = pump_loop(reader, session, Some(data_fn), self.ud, close_rx).await;
        } else {
            // 流模式：SessionIo 完整入表，等 ffi_session_close / abort 触发停机
            session = HANDLES.insert(Entry::Session(SessionEntry {
                body: SessionBody::RawIo(io),
                ctx: Some(ctx_copy),
                close_tx: close_tx.clone(),
            }));
            self.aborts.lock().expect("poisoned").insert(sid.clone(), close_tx);
            self.notify_open(session, &ctx);
            let _ = close_rx.recv().await;
            r = Ok(());
        }
        self.finish(session, sid, r)
    }

    fn abort(&self, session_id: &str) {
        // Gate 撤回强制关：关闭停机通道，open 的 recv 等全部 sender drop 后退出收尾
        // （原 `let _ = send(())` 的 future 从未 await、消息从未入队，靠 drop 语义不变）
        if let Some(tx) = self.aborts.lock().expect("poisoned").remove(session_id) {
            drop(tx);
        }
    }
}

impl FfiConverterBridge {
    /// 推送 open_fn（panic 拦截；ctx_json 手工构造，Duration 口径 = 秒）
    fn notify_open(&self, session: u64, ctx: &SessionCtx) {
        let ctx_json = serde_json::json!({
            "session_id": ctx.session_id,
            "peer": ctx.peer,
            "proto": ctx.proto,
            "params": ctx.params,
            "limits": serde_json::to_value(&ctx.limits).unwrap_or(serde_json::Value::Null),
        })
        .to_string();
        let cjson = CString::new(ctx_json).unwrap_or_default();
        if let Some(f) = self.cbs.open_fn {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                f(self.ud.ptr(), session, cjson.as_ptr())
            }));
        }
    }

    /// 收尾：abort 表移除 → close_fn 推送 → 句柄移除；违规 Err 转基座错误（NET-003）
    fn finish(&self, session: u64, sid: String, r: Result<(), String>) -> Result<(), FabricError> {
        self.aborts.lock().expect("poisoned").remove(&sid);
        let err_text = r.err().unwrap_or_default();
        push_close_fn(self.cbs.close_fn, self.ud, session, &err_text);
        HANDLES.remove(session);
        if err_text.is_empty() {
            Ok(())
        } else {
            Err(FabricError::ProtocolViolation(err_text))
        }
    }
}

/// 注册转换器回调桥到注册表句柄（proto 必须与内建协议不冲突，重名 = 正数段）。
/// 注册后本句柄被 node_new 消费前有效；C 侧回调/ud 生命周期由上层按 FR-BIND-08 保证。
#[no_mangle]
pub extern "C" fn ffi_registry_register_converter(
    registry: u64,
    proto: *const c_char,
    cbs: ConverterCbs,
    ud: *mut c_void,
) -> i32 {
    boundary_r(|| {
        let proto = read_str(proto)?.to_string();
        let bridge = Arc::new(FfiConverterBridge {
            proto,
            cbs,
            ud: UdPtr(ud),
            aborts: Mutex::new(HashMap::new()),
        });
        Ok(match HANDLES.registry_register(registry, bridge) {
            Ok(()) => FFI_OK,
            Err(c) => c,
        })
    })
}
