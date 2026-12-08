//! fabric-ffi —— C ABI 通用二进制 facade（FR-BIND-08 / PFA FD-15）
//!
//! 上层项目（Swallowdesk 绑定层 / 其他桌面与移动端）经本 crate 产出的
//! libfabric_ffi.dylib/.so/.a 消费基座，协议与业务逻辑零复制。
//!
//! 设计三机制 + 异步桥（实施计划 §二）：
//! - 句柄：Rust 对象入全局表，C 侧见 u64；悬垂 = FFI_ERR_BAD_HANDLE；显式 release 成对
//! - 回调：`fn(ud, ...)` 统一签名，基座 runtime 线程执行须快速返回，全部 catch_unwind
//! - 错误：int32 返回码（0 / 负数通用 / 正数 FabricError）+ TLS last_error
//! - 异步桥：全局 multi_thread Runtime，同步 FFI 一律 block_on
//!   （禁止上层在自身 async 上下文调用——上层写泵走专用阻塞线程）

// C ABI 导出函数按 fabric.h 契约直接写 out 指针参数（*mut）——clippy::not_unsafe_ptr_arg_deref
// 为 deny 级会中断编译。FFI 固有形态豁免：指针有效性由调用方保证（C 侧传真实缓冲），
// Rust 侧已统一"先查空后写入"（boundary 边界内 BAD_ARGS 前置校验）。
#![allow(clippy::not_unsafe_ptr_arg_deref)]

pub mod blockstream;
pub mod cast;
pub mod codec;
pub mod converter;
pub mod error;
pub mod header;
pub(crate) mod handle;
pub mod node;
pub mod session;
pub(crate) mod util;

/// ABI 版本号（fabric.h 注释与 ffi_version 双报；不兼容变更递增）
pub const ABI_VERSION: u32 = 2;

// ---------- 全局异步桥运行时 ----------

use std::sync::OnceLock;
use tokio::runtime::Runtime;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// 全局 multi_thread runtime（enable_all：事件泵 / 组协议 client / 后续数据面共用）
pub(crate) fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("fabric-ffi 全局 runtime 构建失败")
    })
}
