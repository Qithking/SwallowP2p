//! FFI 错误码 + 线程局部 last_error + panic 边界（FR-BIND-08）
//!
//! 返回码口径：0 = 成功；负数 = FFI 层通用错；正数 = 基座业务错（FabricError）。
//! 错误详情统一入 TLS `LAST_ERROR`，经 `ffi_last_error()` 读取。

use std::cell::RefCell;
use std::ffi::CString;

// ---------- 返回码 ----------

pub const FFI_OK: i32 = 0;

/// 负数段：FFI 层通用错误
pub const FFI_ERR_BAD_HANDLE: i32 = -1; // 句柄不存在/已释放
pub const FFI_ERR_BAD_ARGS: i32 = -2; // 入参指针为空或非法
pub const FFI_ERR_BUF_TOO_SMALL: i32 = -3; // 输出缓冲不足（out=NULL 查询所需大小）
pub const FFI_ERR_TIMEOUT: i32 = -4; // 异步动作超时
pub const FFI_ERR_RUNTIME_GONE: i32 = -5; // 基座运行时通道关闭（节点已停机等）
pub const FFI_ERR_BAD_METHOD: i32 = -6; // ffi_call_json 未知方法名
pub const FFI_ERR_BAD_JSON: i32 = -7; // JSON 入参解析失败
pub const FFI_ERR_PANIC: i32 = -8; // panic 已拦截（不跨 dylib 边界）
pub const FFI_ERR_NO_FRAME: i32 = -9; // 解码器缓冲不足一帧（非致命，继续 feed 即可）

/// 正数段：基座 FabricError 映射（段位细分见变体文本，统一 1 起步）
pub const FFI_ERR_FABRIC: i32 = 1;

// ---------- last_error（TLS） ----------

thread_local! {
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::new("").unwrap());
}

/// 写入线程局部错误详情（C 字符串不兼容字符直接跳过，不影响返回码）
pub fn set_last_error(msg: impl AsRef<str>) {
    if let Ok(s) = CString::new(msg.as_ref()) {
        LAST_ERROR.with(|e| *e.borrow_mut() = s);
    }
}

pub(crate) fn clear_last_error() {
    LAST_ERROR.with(|e| *e.borrow_mut() = CString::new("").unwrap());
}

/// 基座错误 → 统一返回码 + last_error 文本
pub fn fabric_err(e: impl std::fmt::Display) -> i32 {
    set_last_error(e.to_string());
    FFI_ERR_FABRIC
}

/// 读取线程局部错误（指针随线程存活；线程切换后各自独立）
#[no_mangle]
pub extern "C" fn ffi_last_error() -> *const std::os::raw::c_char {
    LAST_ERROR.with(|e| e.borrow().as_ptr())
}

// ---------- panic 边界 ----------

/// 所有 FFI 出口统一包裹：清 last_error → catch_unwind → panic 转 FFI_ERR_PANIC。
/// （panic 不得跨 dylib 边界展开，FR-BIND-08 回调机制条款）
pub(crate) fn boundary(f: impl FnOnce() -> i32) -> i32 {
    clear_last_error();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(code) => code,
        Err(_) => {
            set_last_error("FFI 调用触发 panic（已拦截，不跨库边界）");
            FFI_ERR_PANIC
        }
    }
}

/// `?` 友好变体：闭包返回 Result<i32, i32>（错误码即返回码），unwrap 后走统一边界
pub(crate) fn boundary_r(f: impl FnOnce() -> Result<i32, i32>) -> i32 {
    boundary(|| match f() {
        Ok(c) => c,
        Err(c) => c,
    })
}
