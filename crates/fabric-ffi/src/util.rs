//! FFI 进出辅助（批次 1 抽取自 node.rs，供数据面各模块共用）
//!
//! - C 字符串 / JSON 进出：read_str / read_json / write_cstr / json_out / json_out_res / u64_out
//! - C 二进制进出：read_bytes / write_bytes（session / codec / blockstream 用）
//! - 超时缺省：timeout_or_default（0 = 30s）

use std::ffi::{c_char, c_void, CStr, CString};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::error::{
    fabric_err, set_last_error, FFI_ERR_BAD_ARGS, FFI_ERR_BUF_TOO_SMALL, FFI_ERR_BAD_JSON,
    FFI_ERR_BAD_HANDLE, FFI_OK,
};
use crate::handle::HANDLES;

/// C 指针 → &str（空指针 / 非法 UTF-8 = BAD_ARGS）
pub(crate) fn read_str<'a>(p: *const c_char) -> Result<&'a str, i32> {
    if p.is_null() {
        return Err(FFI_ERR_BAD_ARGS);
    }
    unsafe { CStr::from_ptr(p) }.to_str().map_err(|_| FFI_ERR_BAD_ARGS)
}

/// C 指针 → JSON 反序列化（解析失败 = BAD_JSON，详情入 last_error）
pub(crate) fn read_json<T: DeserializeOwned>(p: *const c_char) -> Result<T, i32> {
    let s = read_str(p)?;
    serde_json::from_str(s)
        .map_err(|e| { set_last_error(format!("JSON 入参解析失败: {e}")); FFI_ERR_BAD_JSON })
}

/// NUL 结尾字符串写出：out=NULL 返回所需字节数（正数）；cap 不足 = BUF_TOO_SMALL
pub(crate) fn write_cstr(s: &str, out: *mut c_char, cap: usize) -> i32 {
    let need = s.len() + 1;
    if out.is_null() {
        return need as i32;
    }
    if need > cap {
        set_last_error(format!("输出缓冲不足：需 {need} 字节，cap={cap}"));
        return FFI_ERR_BUF_TOO_SMALL;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(s.as_ptr(), out.cast(), s.len());
        *out.add(s.len()) = 0;
    }
    FFI_OK
}

/// JSON 结果写出（紧凑序列化 + NUL）
pub(crate) fn json_out<T: Serialize>(v: T, out: *mut c_char, cap: usize) -> i32 {
    match serde_json::to_string(&v) {
        Ok(s) => write_cstr(&s, out, cap),
        Err(e) => fabric_err(format!("JSON 序列化失败: {e}")),
    }
}

/// Result<T, String> → JSON 写出（Err → 正数段返回码 + last_error）
pub(crate) fn json_out_res<T: Serialize>(r: Result<T, String>, out: *mut c_char, cap: usize) -> i32 {
    match r {
        Ok(v) => json_out(v, out, cap),
        Err(e) => fabric_err(e),
    }
}

/// u64 结果写出（revision 类；out 空指针 = BAD_ARGS）
pub(crate) fn u64_out(r: Result<u64, String>, out: *mut u64) -> i32 {
    match r {
        Ok(v) => {
            if out.is_null() {
                return FFI_ERR_BAD_ARGS;
            }
            unsafe { *out = v };
            FFI_OK
        }
        Err(e) => fabric_err(e),
    }
}

/// C 二进制指针 → &[u8]（null 且 len>0 = BAD_ARGS；null+len=0 = 空切片）
///
/// # Safety
/// 调用方保证 p 可读 len 字节（C ABI 契约，FR-BIND-08）
pub(crate) unsafe fn read_bytes<'a>(p: *const u8, len: u32) -> Result<&'a [u8], i32> {
    if p.is_null() {
        if len == 0 {
            return Ok(&[]);
        }
        return Err(FFI_ERR_BAD_ARGS);
    }
    Ok(std::slice::from_raw_parts(p, len as usize))
}

/// 二进制缓冲写出：out=NULL 返回所需字节数（正数）；cap 不足 = BUF_TOO_SMALL。
/// out_len 非空时写实际/所需长度（调用方可用其查大小后重试）
pub(crate) fn write_bytes(data: &[u8], out: *mut u8, cap: usize, out_len: *mut u32) -> i32 {
    if out_len.is_null() {
        return FFI_ERR_BAD_ARGS;
    }
    let need = data.len();
    if out.is_null() {
        unsafe { *out_len = need as u32 };
        return need as i32;
    }
    if need > cap {
        set_last_error(format!("输出缓冲不足：需 {need} 字节，cap={cap}"));
        unsafe { *out_len = need as u32 };
        return FFI_ERR_BUF_TOO_SMALL;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), out.cast(), need);
        *out_len = need as u32;
    }
    FFI_OK
}

/// 取节点克隆执行查询（悬垂句柄 = BAD_HANDLE）
pub(crate) fn with_node<T>(h: u64, f: impl FnOnce(&fabric::FabricNode) -> T) -> Result<T, i32> {
    HANDLES.node(h).map(|n| f(&n)).ok_or(FFI_ERR_BAD_HANDLE)
}

/// 取节点执行 Result 形查询（f 返回 Result<T, i32>；悬垂句柄 = BAD_HANDLE）
pub(crate) fn with_node_r<T>(h: u64, f: impl FnOnce(&fabric::FabricNode) -> Result<T, i32>) -> Result<T, i32> {
    match HANDLES.node(h) {
        Some(n) => f(&n),
        None => Err(FFI_ERR_BAD_HANDLE),
    }
}

/// 回调 ud 指针 Send 包装（C 回调线程安全由上层自管理，FR-BIND-08）。
/// 必须经 ptr() 整值访问：edition 2021 async 块按字段离散捕获，
/// 直接写 ud.0 会捕获裸 `*mut c_void` 字段，绕过 unsafe impl Send。
#[derive(Clone, Copy)]
pub(crate) struct UdPtr(pub(crate) *mut c_void);

unsafe impl Send for UdPtr {}

impl UdPtr {
    /// 取裸指针（整值访问入口，防止 async 块按字段捕获裸指针）
    pub(crate) fn ptr(self) -> *mut c_void {
        self.0
    }
}

/// 推送会话关闭回调（panic 拦截；err 空串 = 正常关闭）
pub(crate) fn push_close_fn(
    close_fn: Option<unsafe extern "C" fn(ud: *mut c_void, session: u64, err: *const c_char)>,
    ud: UdPtr,
    session: u64,
    err: &str,
) {
    if let Some(f) = close_fn {
        if let Ok(c) = CString::new(err) {
            let _ =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe { f(ud.ptr(), session, c.as_ptr()) }));
        }
    }
}

/// 异步超时缺省：0 = 30s
pub(crate) fn timeout_or_default(ms: u64) -> Duration {
    if ms == 0 { Duration::from_secs(30) } else { Duration::from_millis(ms) }
}

/// 通用 mpsc 回调泵骨架（node 事件 / cast 反馈 / cast 观众事件 / cast 观看四处同形聚合）：
/// loop + select!(stop 通知 | rx.recv())，停机通知或通道关闭即退出；item 分派由 `dispatch`
/// 闭包承载，返回 false = 提前退出（CastEvent::Closed 语义）。回调 panic 拦截由调用方
/// 在闭包内自担（单条失败不阻断泵，FR-BIND-08）。
pub(crate) fn spawn_cbs_pump<T, F>(
    mut rx: tokio::sync::mpsc::Receiver<T>,
    stop: std::sync::Arc<tokio::sync::Notify>,
    mut dispatch: F,
) -> tokio::task::JoinHandle<()>
where
    T: Send + 'static,
    F: FnMut(T) -> bool + Send + 'static,
{
    crate::runtime().spawn(async move {
        loop {
            let item = tokio::select! {
                _ = stop.notified() => break,
                it = rx.recv() => match it { Some(it) => it, None => break },
            };
            if !dispatch(item) {
                break;
            }
        }
    })
}
