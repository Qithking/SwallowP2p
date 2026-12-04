//! 帧编解码 FFI（批次 1，FR-BIND-08；协议权威 = 基座 PF 附录B，零复制）
//!
//! - 读侧：流式解码器句柄（Frame::decode 有跨调用缓冲状态，故取句柄式；
//!   上层 LocalCodec 经此转发，残余半包状态由句柄内部承接）
//! - 写侧：ffi_frame_encode 纯函数（一调用一帧，无状态）
//! - 释放：ffi_handle_free（句柄表统一轻句柄释放）

use std::sync::{Arc, Mutex};

use bytes::{Bytes, BytesMut};
use fabric::{Frame, FrameKind};

use crate::error::{boundary_r, fabric_err, FFI_ERR_BAD_ARGS, FFI_ERR_BAD_HANDLE, FFI_ERR_NO_FRAME, FFI_OK};
use crate::handle::{Entry, HANDLES};
use crate::util::{read_bytes, write_bytes};

// ---------- 解码器句柄（读侧流式） ----------

/// 流式解码器条目（半包缓冲跨调用保留；handle.rs 条目承载）
pub(crate) struct DecoderEntry {
    pub buf: Mutex<BytesMut>,
}

/// 创建流式解码器句柄（内部缓冲跨调用保留半包）
#[no_mangle]
pub extern "C" fn ffi_decoder_new(out_decoder: *mut u64) -> i32 {
    boundary_r(|| {
        if out_decoder.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        let h = HANDLES.insert(Entry::Decoder(Arc::new(DecoderEntry {
            buf: Mutex::new(BytesMut::new()),
        })));
        unsafe { *out_decoder = h };
        Ok(FFI_OK)
    })
}

/// 喂原始字节进解码器缓冲（数据在调用返回前已拷贝，指针可即时失效）
#[no_mangle]
pub extern "C" fn ffi_decoder_feed(h: u64, data: *const u8, len: u32) -> i32 {
    boundary_r(|| {
        let chunk = unsafe { read_bytes(data, len)? };
        let Some(entry) = HANDLES.decoder(h) else { return Err(FFI_ERR_BAD_HANDLE) };
        // 生命周期自洽：拷贝在锁内同步完成，chunk 不跨 await
        entry.buf.lock().expect("poisoned").extend_from_slice(chunk);
        Ok(FFI_OK)
    })
}

/// 弹出一帧：kind/flags 经 out_kind/out_flags 交出，payload 写 out 缓冲。
/// 缓冲协商：out=NULL → 所需字节数（正数）；cap 不足 → FFI_ERR_BUF_TOO_SMALL
/// （out_len 写所需大小）——两种协商帧均不放行（放回缓冲头），调用方扩容后重试取回同一帧；
/// 缓冲不足一帧 → FFI_ERR_NO_FRAME（非致命，继续 feed）；
/// 帧非法（非法类型/标志/超长）→ 正数段返回码 + last_error（协议违规，上层应断会话）
#[no_mangle]
pub extern "C" fn ffi_decoder_next(
    h: u64,
    out_kind: *mut u8,
    out_flags: *mut u8,
    out: *mut u8,
    cap: usize,
    out_len: *mut u32,
) -> i32 {
    boundary_r(|| {
        if out_kind.is_null() || out_flags.is_null() || out_len.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        let Some(entry) = HANDLES.decoder(h) else { return Err(FFI_ERR_BAD_HANDLE) };
        let mut buf = entry.buf.lock().expect("poisoned");
        let frame = match Frame::decode(&mut buf) {
            Ok(Some(f)) => f,
            Ok(None) => return Err(FFI_ERR_NO_FRAME),
            Err(e) => return Err(fabric_err(e)),
        };
        unsafe {
            *out_kind = frame.kind.to_u8();
            *out_flags = frame.flags;
        }
        let rc = write_bytes(&frame.payload, out, cap, out_len);
        if rc != FFI_OK {
            // 缓冲协商（out=NULL 所需正数 / cap 不足 BUF_TOO_SMALL）：帧放回缓冲头，
            // 调用方扩容后重试取回同一帧（协商不消费帧；罕见路径，仅协商时一次小拷贝）
            let mut back = BytesMut::new();
            frame.encode(&mut back);
            back.extend_from_slice(&buf);
            *buf = back;
        }
        Ok(rc)
    })
}

// ---------- 写侧纯函数 ----------

/// 编码一帧到输出缓冲（len u32 LE + kind + flags + payload；PF 附录B 权威格式）。
/// 缓冲协商：out=NULL → 所需字节数（正数）；cap 不足 → FFI_ERR_BUF_TOO_SMALL（out_len 写所需）。
/// 非法 kind（非 0x01..0x05）/ 非法 flags（超出 EOM|URGENT）/ payload 超 1 MiB → 正数段
#[no_mangle]
pub extern "C" fn ffi_frame_encode(
    kind: u8,
    flags: u8,
    payload: *const u8,
    len: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut u32,
) -> i32 {
    boundary_r(|| {
        let Some(k) = FrameKind::from_u8(kind) else {
            return Err(fabric_err(format!("非法帧类型: 0x{kind:02x}")));
        };
        let chunk = unsafe { read_bytes(payload, len)? };
        let frame = match Frame::new(k, flags, Bytes::copy_from_slice(chunk)) {
            Ok(f) => f,
            Err(e) => return Err(fabric_err(e)),
        };
        let mut buf = BytesMut::new();
        frame.encode(&mut buf);
        Ok(write_bytes(&buf, out, cap, out_len))
    })
}
