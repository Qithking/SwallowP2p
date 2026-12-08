//! 块流传输 FFI（批次 1，PF 6.7 桥接）：文件传输协议在 FFI 层的桥接
//!
//! - BEGIN 重放流技巧：上层经 ffi_blockstream_send_chunk 把文件流式喂进内部管道，
//!   send_file 的 src = 管道读半部；续传高水位 w 由对端 ACK 决定，前 w 块的重放数据
//!   由 send_file 内部读丢弃消化（上层无感知，从头喂即可）
//! - recv 侧：recv_file 的 sink = 管道写半部，上层经 ffi_blockstream_recv_read 弹出块
//! - 进度回调：FFI 自建 SessionStats + 250ms 轮询泵（send=tx / recv=rx 累计字节）
//! - 提供端（对端拨入推送）：converter 流模式会话 + ffi_blockstream_recv_file
//!   （会话 io 被 recv_file 消费，任务结束自动通知 converter open 收尾）

use std::ffi::{c_char, c_void};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fabric::{Begin, FabricError, InMemoryResumeStore, ResumeKey, SessionStats};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::error::{
    boundary_r, fabric_err, set_last_error, FFI_ERR_BAD_ARGS, FFI_ERR_BAD_HANDLE,
    FFI_ERR_TIMEOUT, FFI_OK,
};
use crate::handle::{Entry, HANDLES};
use crate::runtime;
use crate::util::{json_out, read_bytes, read_json, read_str, timeout_or_default, UdPtr};

/// 进度回调（bytes = 累计字节：send = 已发 / recv = 已收）
pub type ProgressFn = Option<unsafe extern "C" fn(ud: *mut c_void, bytes: u64)>;

/// 发送任务句柄条目
pub(crate) struct BlockSendEntry {
    /// send_file 任务（wait 消费）
    pub join: Mutex<Option<JoinHandle<Result<(), FabricError>>>>,
    /// 上层喂数据的管道写半部（send_end 后 None）
    pub feed: Mutex<Option<DuplexStream>>,
    /// 强制中止（send_file 按重传间隔感知，非即时）
    pub abort: Arc<Notify>,
    /// 进度泵停机
    pub pstop: Arc<Notify>,
}

/// 接收任务句柄条目
pub(crate) struct BlockRecvEntry {
    /// recv_file 任务（wait 消费）
    pub join: Mutex<Option<JoinHandle<Result<(), FabricError>>>>,
    /// 上层读块数据的管道读半部（EOF = 传输完成）
    pub read: Mutex<Option<DuplexStream>>,
    /// BEGIN 信息（recv_file 返回后可查；传输中不可用）
    pub info: Arc<Mutex<Option<Begin>>>,
    /// 强制中止（recv_file 感知）
    pub abort: Arc<Notify>,
    /// 进度泵停机
    pub pstop: Arc<Notify>,
}

/// 进度轮询泵：250ms 周期，值变化时推送（单条回调 panic 已拦截）。
/// 停机（notify_one permit 必达）退出前补推终值——快速传输（<250ms）下
/// 首个 tick 前泵即被停，不补推则全程一次都不推送。
fn spawn_progress(
    stats: Arc<SessionStats>,
    tx: bool,
    progress_fn: ProgressFn,
    ud: UdPtr,
    stop: Arc<Notify>,
) -> JoinHandle<()> {
    runtime().spawn(async move {
        let mut last = u64::MAX;
        loop {
            tokio::select! {
                _ = stop.notified() => break,
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
            let (t, r) = stats.snapshot();
            let cur = if tx { t } else { r };
            if cur != last {
                last = cur;
                if let Some(f) = progress_fn {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                        f(ud.ptr(), cur)
                    }));
                }
            }
        }
        // 终值补推（值变化才推，与节流一致）：job_wait/句柄释放后调用方仍能读到最终累计
        let (t, r) = stats.snapshot();
        let cur = if tx { t } else { r };
        if cur != last {
            if let Some(f) = progress_fn {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                    f(ud.ptr(), cur)
                }));
            }
        }
    })
}

// ---------- 断点续传存储 ----------

/// 创建内存断点续传存储句柄（测试与嵌入示例；上层持久化用文件/DB 自行实现，
/// 机制面 = ResumeStore trait 留在基座，本批仅交出 InMemory 实现）
#[no_mangle]
pub extern "C" fn ffi_resume_store_new(out_store: *mut u64) -> i32 {
    boundary_r(|| {
        if out_store.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        let h = HANDLES.insert(Entry::ResumeStore(Arc::new(InMemoryResumeStore::default())));
        unsafe { *out_store = h };
        Ok(FFI_OK)
    })
}

// ---------- 发送端（主动推送） ----------

/// 发起块流发送（open_tunnel + send_file 后台任务）：
/// begin_json = {"job_id": "...", "path": "...", "total_len": N}（op 由基座填 fs-begin）。
/// 返回任务句柄；随后经 ffi_blockstream_send_chunk 从头喂文件内容（重放流由基座消化），
/// 喂满 total_len 字节后调 ffi_blockstream_send_end，经 ffi_blockstream_job_wait 收尾。
#[no_mangle]
pub extern "C" fn ffi_blockstream_send(
    node: u64,
    addr: *const c_char,
    proto: *const c_char,
    target: *const c_char,
    timeout_ms: u64,
    begin_json: *const c_char,
    progress_fn: ProgressFn,
    ud: *mut c_void,
    out_job: *mut u64,
) -> i32 {
    boundary_r(|| {
        // 先查后插：out_job=NULL 提前拒绝，防止任务/管道先入句柄表泄漏
        if out_job.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        let addr = read_str(addr)?;
        let proto = read_str(proto)?;
        let target = read_str(target)?;
        let bin: InSendBegin = read_json(begin_json)?;
        let Some(node) = HANDLES.node(node) else { return Err(FFI_ERR_BAD_HANDLE) };
        let io = match runtime().block_on(
            node.open_tunnel_stream(addr, proto, target, timeout_or_default(timeout_ms)),
        ) {
            Ok(io) => io,
            Err(e) => return Err(fabric_err(e)),
        };
        // BEGIN 重放流：src = 管道读半部（上层经 chunk 喂）
        let (pipe_r, pipe_w) = tokio::io::duplex(64 * 1024);
        let key = match ResumeKey::new(&bin.job_id, &bin.path) {
            Ok(k) => k,
            Err(e) => return Err(fabric_err(e)),
        };
        let begin = Begin::new(&key, bin.total_len);
        let stats = Arc::new(SessionStats::default());
        let abort = Arc::new(Notify::new());
        let pstop = Arc::new(Notify::new());
        let job = HANDLES.insert(Entry::BlockSend(Arc::new(BlockSendEntry {
            join: Mutex::new(Some(runtime().spawn(fabric::send_file(
                io, pipe_r, begin, Default::default(), stats.clone(), Some(abort.clone()),
            )))),
            feed: Mutex::new(Some(pipe_w)),
            abort,
            pstop: pstop.clone(),
        })));
        spawn_progress(stats, true, progress_fn, UdPtr(ud), pstop);
        unsafe { *out_job = job };
        Ok(FFI_OK)
    })
}

/// 喂文件内容进重放流（阻塞至数据进入管道缓冲；管道满时等 send_file 消费）。
/// 须从 offset 0 起按序喂满 total_len 字节（续传跳过由基座按对端 ACK 消化）。
#[no_mangle]
pub extern "C" fn ffi_blockstream_send_chunk(job: u64, data: *const u8, len: u32) -> i32 {
    boundary_r(|| {
        let chunk = unsafe { read_bytes(data, len)? };
        let Some(entry) = HANDLES.block_send(job) else { return Err(FFI_ERR_BAD_HANDLE) };
        let mut g = entry.feed.lock().expect("poisoned");
        let Some(w) = g.as_mut() else {
            set_last_error("数据已喂完（send_end 已调用）");
            return Err(FFI_ERR_BAD_ARGS);
        };
        // 生命周期自洽：写完成在 block_on 内同步返回
        let res = runtime().block_on(async {
            w.write_all(chunk).await?;
            w.flush().await
        });
        res.map_err(fabric_err)?;
        Ok(FFI_OK)
    })
}

/// 数据喂完（关闭管道写半部 → src EOF）。须在喂满 total_len 后调用，
/// 提前调用会使 send_file 读块失败（UnexpectedEof → 任务报错）。
#[no_mangle]
pub extern "C" fn ffi_blockstream_send_end(job: u64) -> i32 {
    boundary_r(|| {
        let Some(entry) = HANDLES.block_send(job) else { return Err(FFI_ERR_BAD_HANDLE) };
        *entry.feed.lock().expect("poisoned") = None;
        Ok(FFI_OK)
    })
}

// ---------- 接收端（消费端主动拉取 / 提供端承接推送） ----------

/// 发起块流接收（消费端主动拉取：open_tunnel + recv_file 后台任务）。
/// resume_store = 断点续传存储句柄（0 = 临时 InMemory）；块数据经
/// ffi_blockstream_recv_read 弹出，BEGIN 经 ffi_blockstream_job_info（完成后）查询。
#[no_mangle]
pub extern "C" fn ffi_blockstream_recv(
    node: u64,
    addr: *const c_char,
    proto: *const c_char,
    target: *const c_char,
    timeout_ms: u64,
    resume_store: u64,
    progress_fn: ProgressFn,
    ud: *mut c_void,
    out_job: *mut u64,
) -> i32 {
    boundary_r(|| {
        // 先查后插：out_job=NULL 提前拒绝，防止任务/管道先入句柄表泄漏
        if out_job.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        let addr = read_str(addr)?;
        let proto = read_str(proto)?;
        let target = read_str(target)?;
        let Some(node) = HANDLES.node(node) else { return Err(FFI_ERR_BAD_HANDLE) };
        let store: Arc<dyn fabric::ResumeStore> = if resume_store == 0 {
            Arc::new(InMemoryResumeStore::default())
        } else {
            match HANDLES.resume_store(resume_store) {
                Some(s) => s,
                None => return Err(FFI_ERR_BAD_HANDLE),
            }
        };
        let io = match runtime().block_on(
            node.open_tunnel_stream(addr, proto, target, timeout_or_default(timeout_ms)),
        ) {
            Ok(io) => io,
            Err(e) => return Err(fabric_err(e)),
        };
        // sink = 管道写半部；上层经 recv_read 弹出块写盘
        let (pipe_r, pipe_w) = tokio::io::duplex(64 * 1024);
        let stats = Arc::new(SessionStats::default());
        let abort = Arc::new(Notify::new());
        let pstop = Arc::new(Notify::new());
        let info: Arc<Mutex<Option<Begin>>> = Arc::new(Mutex::new(None));
        let info2 = info.clone();
        let abort2 = abort.clone();
        let stats_task = stats.clone();
        let join = runtime().spawn(async move {
            let r = fabric::recv_file(io, pipe_w, store, stats_task, Some(abort2)).await;
            if let Ok((b, _)) = &r {
                *info2.lock().expect("poisoned") = Some(b.clone());
            }
            r.map(|(_, _)| ())
        });
        let job = HANDLES.insert(Entry::BlockRecv(Arc::new(BlockRecvEntry {
            join: Mutex::new(Some(join)),
            read: Mutex::new(Some(pipe_r)),
            info,
            abort,
            pstop: pstop.clone(),
        })));
        spawn_progress(stats, false, progress_fn, UdPtr(ud), pstop);
        unsafe { *out_job = job };
        Ok(FFI_OK)
    })
}

/// 承接对端推送（提供端）：在 converter 流模式（RawIo）会话上跑 recv_file。
/// 会话句柄随即失效（io 被任务消费）；任务结束自动通知 converter open 收尾。
#[no_mangle]
pub extern "C" fn ffi_blockstream_recv_file(
    session: u64,
    resume_store: u64,
    progress_fn: ProgressFn,
    ud: *mut c_void,
    out_job: *mut u64,
) -> i32 {
    boundary_r(|| {
        // 先查后插：out_job=NULL 提前拒绝（否则会话先被消费 + 任务入表泄漏）
        if out_job.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        let Some(entry) = HANDLES.take_raw_io_session(session) else {
            set_last_error("句柄悬垂或会话为泵模式（reader 已被读泵消费）");
            return Err(FFI_ERR_BAD_HANDLE);
        };
        let store: Arc<dyn fabric::ResumeStore> = if resume_store == 0 {
            Arc::new(InMemoryResumeStore::default())
        } else {
            match HANDLES.resume_store(resume_store) {
                Some(s) => s,
                None => return Err(FFI_ERR_BAD_HANDLE),
            }
        };
        let (pipe_r, pipe_w) = tokio::io::duplex(64 * 1024);
        let stats = Arc::new(SessionStats::default());
        let abort = Arc::new(Notify::new());
        let pstop = Arc::new(Notify::new());
        let info: Arc<Mutex<Option<Begin>>> = Arc::new(Mutex::new(None));
        let info2 = info.clone();
        let abort2 = abort.clone();
        let stats_task = stats.clone();
        let close_tx = entry.close_tx.clone();
        let join = runtime().spawn(async move {
            let r = fabric::recv_file(entry.io, pipe_w, store, stats_task, Some(abort2)).await;
            if let Ok((b, _)) = &r {
                *info2.lock().expect("poisoned") = Some(b.clone());
            }
            // io 已耗尽：关闭停机通道通知 converter open 收尾（close_fn + 句柄清理）。
            // recv 端等全部 sender drop 后退出——原 `let _ = send(())` 的 future 从未
            // await、消息从未入队，实际退出机制一直是通道关闭，显式 drop 语义等价
            drop(close_tx);
            r.map(|(_, _)| ())
        });
        let job = HANDLES.insert(Entry::BlockRecv(Arc::new(BlockRecvEntry {
            join: Mutex::new(Some(join)),
            read: Mutex::new(Some(pipe_r)),
            info,
            abort,
            pstop: pstop.clone(),
        })));
        spawn_progress(stats, false, progress_fn, UdPtr(ud), pstop);
        unsafe { *out_job = job };
        Ok(FFI_OK)
    })
}

/// 弹出接收到的块数据（阻塞至有数据；返回 0 长度 = EOF，即传输完成）。
/// 上层按序写盘；EOF 后可经 ffi_blockstream_job_wait 确认校验结果。
#[no_mangle]
pub extern "C" fn ffi_blockstream_recv_read(
    job: u64,
    out: *mut u8,
    cap: u32,
    out_len: *mut u32,
) -> i32 {
    boundary_r(|| {
        if out.is_null() || out_len.is_null() {
            return Err(FFI_ERR_BAD_ARGS);
        }
        let Some(entry) = HANDLES.block_recv(job) else { return Err(FFI_ERR_BAD_HANDLE) };
        let mut g = entry.read.lock().expect("poisoned");
        let Some(r) = g.as_mut() else {
            set_last_error("读半部已耗尽（EOF 已上报）");
            return Err(FFI_ERR_BAD_ARGS);
        };
        // 生命周期自洽：读完成在 block_on 内同步返回
        let mut buf = vec![0u8; cap as usize];
        let n = match runtime().block_on(r.read(&mut buf)) {
            Ok(n) => n,
            Err(e) => return Err(fabric_err(e)),
        };
        unsafe {
            std::ptr::copy_nonoverlapping(buf.as_ptr(), out.cast(), n);
            *out_len = n as u32;
        }
        Ok(FFI_OK)
    })
}

// ---------- 任务面：信息 / 等待 / 中止 ----------

/// 查询接收任务的 BEGIN 信息（JSON；任务完成前 = BAD_ARGS）。
/// 完成态：job_wait 返回 Ok 后 Begin 即为最终值。
#[no_mangle]
pub extern "C" fn ffi_blockstream_job_info(job: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary_r(|| {
        let Some(entry) = HANDLES.block_recv(job) else { return Err(FFI_ERR_BAD_HANDLE) };
        let g = entry.info.lock().expect("poisoned");
        Ok(match g.as_ref() {
            Some(b) => json_out(b, out, cap),
            None => {
                set_last_error("任务尚未完成（Begin 未定）");
                FFI_ERR_BAD_ARGS
            }
        })
    })
}

/// 等待任务结束（timeout_ms：0 = 缺省 30s）。返回后进度泵已停。
/// 发送端 Ok = 全块 ACK；接收端 Ok = 校验通过。
#[no_mangle]
pub extern "C" fn ffi_blockstream_job_wait(job: u64, timeout_ms: u64) -> i32 {
    boundary_r(|| {
        let t = timeout_or_default(timeout_ms);
        // send / recv 两类任务任一匹配；类型不符（含悬垂）= BAD_HANDLE
        let r = match HANDLES.job_join(job) {
            None => return Err(FFI_ERR_BAD_HANDLE),
            Some(join) => runtime().block_on(async { tokio::time::timeout(t, join).await }),
        };
        // 停进度泵（notify_one permit 存储语义：泵 tick 处理中的通知不丢失，必达停机）
        if let Some(p) = HANDLES.job_pstop(job) {
            p.notify_one();
        }
        Ok(match r {
            Err(_) => {
                set_last_error("任务等待超时（任务仍在后台运行，可 abort）");
                FFI_ERR_TIMEOUT
            }
            Ok(Err(join_err)) => fabric_err(format!("任务 panic: {join_err}")),
            Ok(Ok(Err(e))) => fabric_err(e),
            Ok(Ok(Ok(()))) => FFI_OK,
        })
    })
}

/// 强制中止任务（send_file/recv_file 按各自周期感知，非即时；句柄仍在，须 job_wait 收尾）
#[no_mangle]
pub extern "C" fn ffi_blockstream_job_abort(job: u64) -> i32 {
    boundary_r(|| {
        let Some(abort) = HANDLES.job_abort(job) else { return Err(FFI_ERR_BAD_HANDLE) };
        // notify_one permit 存储语义：任务非等待点发出的中止通知不丢失
        abort.notify_one();
        Ok(FFI_OK)
    })
}

/// BEGIN 入参 DTO（op 由基座填，上层不可指定）
#[derive(serde::Deserialize)]
struct InSendBegin {
    job_id: String,
    path: String,
    total_len: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    /// 合法 BEGIN 入参（悬垂句柄路径会先解析它）
    fn begin_json() -> CString {
        CString::new(r#"{"job_id":"j","path":"p","total_len":0}"#).unwrap()
    }

    fn s(v: &str) -> CString {
        CString::new(v).unwrap()
    }

    const DANGLING: u64 = 9_999_999_999; // 悬垂句柄（NEXT_ID 单调递增，测试进程不可达）

    /// 泄漏断言独占句柄表窗口（并行测试共享全局表，计数会互相污染）
    fn lock() -> std::sync::MutexGuard<'static, ()> {
        crate::handle::TEST_GUARD.lock().expect("poisoned")
    }

    /// 回归（FFI-LEAK-02）：out_job=NULL 必须先拒——任务/管道/进度泵不得先入句柄表。
    /// 悬垂句柄路径同时锁定错误码契约：BAD_ARGS（入参空指针）优先于 BAD_HANDLE。
    #[test]
    fn send_null_out_rejects_without_leak() {
        let _g = lock();
        let (addr, proto, target, begin) = (s("a"), s("tcp"), s("t"), begin_json());
        let before = HANDLES.len();
        let rc = ffi_blockstream_send(DANGLING, addr.as_ptr(), proto.as_ptr(), target.as_ptr(), 1, begin.as_ptr(), None, std::ptr::null_mut(), std::ptr::null_mut());
        assert_eq!(rc, FFI_ERR_BAD_ARGS, "out_job=NULL 返回码必须是 BAD_ARGS");
        assert_eq!(HANDLES.len(), before, "out_job=NULL 不得留下句柄条目");
    }

    #[test]
    fn recv_null_out_rejects_without_leak() {
        let _g = lock();
        let (addr, proto, target) = (s("a"), s("tcp"), s("t"));
        let before = HANDLES.len();
        let rc = ffi_blockstream_recv(DANGLING, addr.as_ptr(), proto.as_ptr(), target.as_ptr(), 1, 0, None, std::ptr::null_mut(), std::ptr::null_mut());
        assert_eq!(rc, FFI_ERR_BAD_ARGS, "out_job=NULL 返回码必须是 BAD_ARGS");
        assert_eq!(HANDLES.len(), before, "out_job=NULL 不得留下句柄条目");
    }

    #[test]
    fn recv_file_null_out_rejects_without_leak() {
        let _g = lock();
        let before = HANDLES.len();
        let rc = ffi_blockstream_recv_file(DANGLING, 0, None, std::ptr::null_mut(), std::ptr::null_mut());
        assert_eq!(rc, FFI_ERR_BAD_ARGS, "out_job=NULL 返回码必须是 BAD_ARGS");
        assert_eq!(HANDLES.len(), before, "out_job=NULL 不得留下句柄条目");
    }
}
