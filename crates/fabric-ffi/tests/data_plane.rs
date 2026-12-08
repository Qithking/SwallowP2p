//! 数据面 FFI 集成测试（批次 1 验收：FR-BIND-08 五模块四回环）
//!
//! 全部经 C ABI 驱动真实基座（两节点回环：token 签发 + AuthAllowGate 验证通过自动登记）：
//! - codec_roundtrip：帧编解码器（半包 feed / NO_FRAME / 缓冲协商 / 轻句柄释放）
//! - session_loopback：转换器泵模式 echo 回环（open_tunnel → converter data_fn 回写）
//! - blockstream_file_loopback：块流传输（重放流喂 700KiB → recv_read 弹块 → BEGIN 比对）
//! - cast_loopback：cast 共享面（watch 注册 → 拨入推流 → 帧回调 + 反馈帧回程 + Closed）

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use fabric::short_id_of;
use serde_json::{json, Value};

use fabric_ffi::blockstream::{
    ffi_blockstream_job_info, ffi_blockstream_job_wait, ffi_blockstream_recv_file,
    ffi_blockstream_recv_read, ffi_blockstream_send, ffi_blockstream_send_chunk,
    ffi_blockstream_send_end,
};
use fabric_ffi::cast::{
    ffi_cast_feedback_update, ffi_cast_hub_new, ffi_cast_watch, ffi_registry_register_cast,
    CastWatchCbs,
};
use fabric_ffi::codec::{ffi_decoder_feed, ffi_decoder_new, ffi_decoder_next, ffi_frame_encode};
use fabric_ffi::converter::{ffi_registry_register_converter, ConverterCbs};
use fabric_ffi::node::{
    ffi_add_credential, ffi_dial, ffi_node_new, ffi_node_shutdown, ffi_status, ffi_token_create,
    ffi_wait_connected, ffi_wait_verified, NodeCbs,
};
use fabric_ffi::session::{ffi_open_tunnel, ffi_session_close, ffi_session_write, SessionDataCbs};
use fabric_ffi::{error::ffi_last_error, node::ffi_registry_new};

/// 轻句柄释放（handle 模块 pub(crate)：按 C 消费者姿态 extern 链接声明）
unsafe extern "C" {
    fn ffi_handle_free(h: u64) -> i32;
}

/// 事件等待上限（回调事件经 mpsc 投影；超时即断言失败）
const EV_TIMEOUT: Duration = Duration::from_secs(5);
/// 隧道 / 传输建立超时（FFI timeout_ms 口径）
const TUNNEL_MS: u64 = 15_000;
/// 帧类型常量（frame.rs 权威：Data=0x01 / Close=0x02 / Ack=0x03 / Ping=0x04 / Meta=0x05）
const KIND_DATA: u8 = 0x01;
const KIND_META: u8 = 0x05;

// ---------- FFI 基础 helpers ----------

/// C 字符串
fn cs(s: &str) -> CString {
    CString::new(s).expect("字符串含 NUL")
}

/// 读 out/cap 缓冲内的 C 字符串（json_out 写入后）
fn read_out(buf: &[u8]) -> String {
    unsafe { CStr::from_ptr(buf.as_ptr().cast::<c_char>()).to_string_lossy().into_owned() }
}

/// TLS last_error 文本（失败诊断）
fn last_err() -> String {
    unsafe {
        let p = ffi_last_error();
        if p.is_null() { "<none>".into() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
    }
}

/// 断言 FFI 调用成功（失败时附 last_error）
fn expect_ok(rc: i32, what: &str) {
    assert_eq!(rc, 0, "{what} 失败: rc={rc} last_error={}", last_err());
}

/// 事件通道带超时收取
fn recv_ev<T>(rx: &Receiver<T>, what: &str) -> T {
    rx.recv_timeout(EV_TIMEOUT).unwrap_or_else(|_| panic!("等待 {what} 超时"))
}

// ---------- 节点装配（两节点回环样板） ----------

/// 端口基址序列（原子递增 +2：quic/tcp 相邻端口，防并行测试冲突）
static PORT_SEQ: AtomicU16 = AtomicU16::new(30_000);

fn next_port() -> u16 {
    PORT_SEQ.fetch_add(2, Ordering::Relaxed)
}

/// 临时工作目录（tokens/key 全落系统临时目录，测试隔离）
fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ffi-dp-{}-{}", tag, std::process::id()));
    std::fs::create_dir_all(&d).expect("临时目录创建失败");
    d
}

/// 节点 cfg JSON（serde default 补齐；ipc/allow 不设 = 不启动 IPC / Gate 自动登记口径；
/// dht 显式 false——防止基座默认开后测试拨公共 DHT bootstrap 触网）
fn cfg_json(dir: &Path, tag: &str, quic: u16, tcp: u16) -> String {
    json!({
        "quic_port": quic, "tcp_port": tcp, "mdns": false, "dht": false,
        "key_file": dir.join(format!("{tag}.key")),
        "auth": { "tokens_file": dir.join(format!("{tag}-tokens.toml")) },
    })
    .to_string()
}

/// 新建节点（registry_h = 0 走内建注册表；非 0 则消费该注册表句柄）
fn new_node(dir: &Path, tag: &str, quic: u16, tcp: u16, registry_h: u64) -> u64 {
    let cfg = cs(&cfg_json(dir, tag, quic, tcp));
    let mut node = 0u64;
    let rc = unsafe {
        ffi_node_new(cfg.as_ptr(), registry_h, NodeCbs { event_fn: None }, std::ptr::null_mut(), &mut node)
    };
    expect_ok(rc, "ffi_node_new");
    node
}

/// 签发临时口令（返回明文，仅此一次可见）
fn issue_token(node: u64, tag: &str) -> String {
    let arg = cs(&json!({ "name": tag, "ttl_secs": 3600 }).to_string());
    let mut buf = vec![0u8; 4096];
    let rc = unsafe { ffi_token_create(node, arg.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
    expect_ok(rc, "ffi_token_create");
    let v: Value = serde_json::from_str(&read_out(&buf)).expect("token JSON 解析");
    v["plaintext"].as_str().expect("plaintext 字段缺失").to_string()
}

/// 轮询等监听地址就绪（150×20ms 口径），返回 (peer_id, listen_addr)
fn wait_listen(node: u64) -> (String, String) {
    let mut buf = vec![0u8; 64 * 1024];
    for _ in 0..150 {
        let rc = unsafe { ffi_status(node, buf.as_mut_ptr().cast(), buf.len()) };
        expect_ok(rc, "ffi_status");
        let v: Value = serde_json::from_str(&read_out(&buf)).expect("status JSON 解析");
        if let Some(addr) = v["listen_addrs"].as_array().and_then(|a| a.first()).and_then(|s| s.as_str()) {
            return (v["peer_id"].as_str().expect("peer_id 缺失").into(), addr.into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("节点监听未就绪（3s）");
}

/// 拨入方建链：凭据登记 + dial + 等连接/验证（返回 dial_addr）
fn pair_up(b: u64, a_peer: &str, a_addr: &str, plaintext: &str) -> String {
    let dial_addr = format!("{a_addr}/p2p/{a_peer}");
    let short = short_id_of(a_peer).expect("短 id 派生失败");
    let arg = cs(&json!({
        "short_id": short, "addr": dial_addr, "token": plaintext, "name": "it",
    }).to_string());
    expect_ok(unsafe { ffi_add_credential(b, arg.as_ptr()) }, "ffi_add_credential");
    let (addr, peer) = (cs(&dial_addr), cs(a_peer));
    expect_ok(unsafe { ffi_dial(b, addr.as_ptr(), TUNNEL_MS) }, "ffi_dial");
    expect_ok(unsafe { ffi_wait_connected(b, peer.as_ptr(), TUNNEL_MS) }, "ffi_wait_connected");
    expect_ok(unsafe { ffi_wait_verified(b, peer.as_ptr(), TUNNEL_MS) }, "ffi_wait_verified");
    dial_addr
}

// ---------- 会话事件回调（消费端 data_fn/close_fn 统一投影） ----------

/// 会话事件（SessEv 通道统一承载：两测试的 ud 均为同一 Sender）
#[derive(Debug)]
enum SessEv {
    Frame { kind: u8, flags: u8, payload: Vec<u8> },
    Closed(String),
}

/// 数据帧回调：payload 拷贝后投递（回调线程须快速返回，禁 block_on）
unsafe extern "C" fn sess_data(ud: *mut c_void, _s: u64, kind: u8, flags: u8, data: *const u8, len: u32) {
    let tx = &*(ud.cast::<mpsc::Sender<SessEv>>());
    let payload = std::slice::from_raw_parts(data, len as usize).to_vec();
    let _ = tx.send(SessEv::Frame { kind, flags, payload });
}

/// 关闭回调：err 文本拷贝后投递
unsafe extern "C" fn sess_close(ud: *mut c_void, _s: u64, err: *const c_char) {
    let tx = &*(ud.cast::<mpsc::Sender<SessEv>>());
    let text = if err.is_null() { String::new() } else { CStr::from_ptr(err).to_string_lossy().into_owned() };
    let _ = tx.send(SessEv::Closed(text));
}

/// 回调共享态装配：Sender 入 Box 裸指针（测试结束 shutdown 后回收）
fn sess_ud() -> (*mut c_void, Receiver<SessEv>) {
    let (tx, rx) = mpsc::channel();
    (Box::into_raw(Box::new(tx)).cast::<c_void>(), rx)
}

// ---------- 测试 1：帧编解码回环 ----------

/// 半包 feed / NO_FRAME / 缓冲协商 / 非法 kind / 轻句柄释放（纯 FFI，无节点）
#[test]
fn codec_roundtrip() {
    const PAYLOAD: &[u8] = b"frame-payload-01";
    // encode 缓冲协商：out=NULL 返回所需字节数（out_len 仍须有效指针承载长度）
    let mut need_len = 0u32;
    let need = unsafe {
        ffi_frame_encode(KIND_DATA, 0, PAYLOAD.as_ptr(), PAYLOAD.len() as u32, std::ptr::null_mut(), 0, &mut need_len)
    };
    assert!(need > 0, "协商应返回所需字节数，实际 {need}");
    let mut enc = vec![0u8; need as usize];
    let mut enc_len = 0u32;
    expect_ok(unsafe {
        ffi_frame_encode(KIND_DATA, 0, PAYLOAD.as_ptr(), PAYLOAD.len() as u32, enc.as_mut_ptr(), enc.len(), &mut enc_len)
    }, "ffi_frame_encode");
    assert_eq!(enc_len as usize, 4 + 2 + PAYLOAD.len(), "编码总长不符");

    // 半包 feed：前半无帧（NO_FRAME=-9），补齐后弹出完整帧
    let mut dec = 0u64;
    expect_ok(unsafe { ffi_decoder_new(&mut dec) }, "ffi_decoder_new");
    let half = enc_len as usize / 2;
    expect_ok(unsafe { ffi_decoder_feed(dec, enc.as_ptr(), half as u32) }, "feed 前半");
    let (mut kind, mut flags) = (0u8, 0u8);
    let mut out = vec![0u8; 4096];
    let mut out_len = 0u32;
    assert_eq!(
        unsafe { ffi_decoder_next(dec, &mut kind, &mut flags, out.as_mut_ptr(), out.len(), &mut out_len) },
        -9, "半包应返回 NO_FRAME"
    );
    expect_ok(unsafe { ffi_decoder_feed(dec, enc.as_ptr().add(half), (enc_len as usize - half) as u32) }, "feed 后半");
    expect_ok(unsafe { ffi_decoder_next(dec, &mut kind, &mut flags, out.as_mut_ptr(), out.len(), &mut out_len) }, "next 补齐后");
    assert_eq!((kind, out_len), (KIND_DATA, PAYLOAD.len() as u32));
    assert_eq!(&out[..out_len as usize], PAYLOAD, "解码 payload 不符");

    // 缓冲协商：重新 feed 完整帧，cap=1 不足 → BUF_TOO_SMALL(-3)（out_len 写所需大小，协商不消费帧）
    expect_ok(unsafe { ffi_decoder_feed(dec, enc.as_ptr(), enc_len) }, "feed 整帧");
    let rc = unsafe { ffi_decoder_next(dec, &mut kind, &mut flags, out.as_mut_ptr(), 1, &mut out_len) };
    assert_eq!(rc, -3, "缓冲不足应 BUF_TOO_SMALL，实际 {rc}");
    assert_eq!(out_len, PAYLOAD.len() as u32, "out_len 应写所需大小");
    // 扩容重试：同一帧可完整取回
    let mut out2 = vec![0u8; PAYLOAD.len()];
    expect_ok(unsafe { ffi_decoder_next(dec, &mut kind, &mut flags, out2.as_mut_ptr(), out2.len(), &mut out_len) }, "扩容重试");
    assert_eq!(&out2[..], PAYLOAD, "重试应取回同一帧");

    // 非法 kind（0x06 不在协议集）= 正数段基座错误
    let rc = unsafe {
        ffi_frame_encode(0x06, 0, PAYLOAD.as_ptr(), PAYLOAD.len() as u32, out.as_mut_ptr(), out.len(), &mut enc_len)
    };
    assert!(rc > 0, "非法 kind 应为基座错误，实际 {rc}");

    // 轻句柄释放：free 后再 feed = BAD_HANDLE(-1)
    expect_ok(unsafe { ffi_handle_free(dec) }, "ffi_handle_free");
    assert_eq!(unsafe { ffi_decoder_feed(dec, enc.as_ptr(), 1) }, -1, "悬垂句柄应 BAD_HANDLE");
}

// ---------- 测试 2：会话回环 ----------

/// echo 数据回调：spawn 独立线程回写 DATA 帧（ffi_session_write 内部 block_on，回调线程禁用）
unsafe extern "C" fn echo_data(_ud: *mut c_void, session: u64, kind: u8, flags: u8, data: *const u8, len: u32) {
    if kind != KIND_DATA {
        return; // 仅回写 DATA 帧（对端 CLOSE 等透传不 echo）
    }
    let payload = std::slice::from_raw_parts(data, len as usize).to_vec();
    std::thread::spawn(move || {
        expect_ok(unsafe { ffi_session_write(session, KIND_DATA, flags, payload.as_ptr(), payload.len() as u32) }, "echo 回写");
    });
}

/// 会话回环：B open_tunnel 写 3 帧 → A converter echo 回写 → B 收齐回显 → 主动关闭双端收尾
#[test]
fn session_loopback() {
    let dir = temp_dir("sess");
    // A：非内建注册表 + 数据回调 converter（data_fn 已注册 = 泵模式逐帧回调）。
    // 注意：不可用 /peercap/echo/1.0.0（内建 ECHO_PROTO = 无 op 信封联调协议，入站
    // needs_open_meta=false 不回 META ok，与 open_tunnel 的传输类握手语义冲突 → 准入超时）
    let mut reg = 0u64;
    expect_ok(unsafe { ffi_registry_new(0, &mut reg) }, "ffi_registry_new");
    let echo_cbs = ConverterCbs { open_fn: None, data_fn: Some(echo_data), close_fn: None };
    let proto = cs("/peercap/data/1.0.0");
    expect_ok(unsafe { ffi_registry_register_converter(reg, proto.as_ptr(), echo_cbs, std::ptr::null_mut()) }, "register_converter");
    let a = new_node(&dir, "a", next_port(), next_port(), reg);

    // B：消费端（内建注册表，无监听）
    let plaintext = issue_token(a, "sess");
    let (a_peer, a_addr) = wait_listen(a);
    let b = new_node(&dir, "b", 0, 0, 0);
    let dial_addr = pair_up(b, &a_peer, &a_addr, &plaintext);

    // B 打开出站隧道（open 信封由基座内部处理；reader 交读泵 / writer 留写桥）
    let (ud, rx) = sess_ud();
    let mut session = 0u64;
    let (addr_c, target_c) = (cs(&dial_addr), cs("echo-target"));
    expect_ok(unsafe {
        ffi_open_tunnel(b, addr_c.as_ptr(), proto.as_ptr(), target_c.as_ptr(), TUNNEL_MS,
                        SessionDataCbs { data_fn: Some(sess_data), close_fn: Some(sess_close) }, ud, &mut session)
    }, "ffi_open_tunnel");
    assert_ne!(session, 0, "会话句柄应非零");

    // 写 3 帧 → 等 echo 回显（回写线程乱序，按 payload 集合断言）
    for i in 0..3u8 {
        let payload = format!("msg-{i}").into_bytes();
        expect_ok(unsafe { ffi_session_write(session, KIND_DATA, i, payload.as_ptr(), payload.len() as u32) }, "session_write");
    }
    let mut echoed = Vec::new();
    for _ in 0..3 {
        match recv_ev(&rx, "echo 帧") {
            SessEv::Frame { kind, payload, .. } => {
                assert_eq!(kind, KIND_DATA, "回显应为 DATA 帧");
                echoed.push(String::from_utf8(payload).expect("UTF-8"));
            }
            SessEv::Closed(e) => panic!("会话提前关闭: {e}"),
        }
    }
    echoed.sort();
    assert_eq!(echoed, ["msg-0", "msg-1", "msg-2"], "回显内容不符");

    // 主动关闭：本端泵停 → Closed("")；对端收 CLOSE 帧 + EOF 后 converter 收尾
    let reason = cs("done");
    expect_ok(unsafe { ffi_session_close(session, reason.as_ptr()) }, "session_close");
    match recv_ev(&rx, "Closed") {
        SessEv::Closed(e) => assert_eq!(e, "", "正常关闭 err 应为空"),
        other => panic!("期待 Closed，实际 {other:?}"),
    }

    // 清理（shutdown 后回调不再触发，ud 才可回收）
    drop(unsafe { Box::from_raw(ud.cast::<mpsc::Sender<SessEv>>()) });
    expect_ok(unsafe { ffi_node_shutdown(b) }, "shutdown b");
    expect_ok(unsafe { ffi_node_shutdown(a) }, "shutdown a");
}

// ---------- 测试 3：块流传输回环 ----------

/// 提供端共享态（open_fn → job 句柄；进度泵 → 累计字节）
struct FsUd {
    job_tx: mpsc::Sender<u64>,
    rx_bytes: AtomicU64,
}

/// 提供端 open 回调：流模式会话直接承接 recv_file（内无 block_on，回调线程安全）
unsafe extern "C" fn fs_open(ud: *mut c_void, session: u64, _ctx_json: *const c_char) {
    let shared = &*(ud.cast::<FsUd>());
    let mut job = 0u64;
    let rc = ffi_blockstream_recv_file(session, 0, Some(fs_progress), ud, &mut job);
    assert_eq!(rc, 0, "recv_file 承接失败: rc={rc}");
    let _ = shared.job_tx.send(job);
}

/// 接收进度回调（250ms 泵；runtime 线程，仅动原子量）
unsafe extern "C" fn fs_progress(ud: *mut c_void, bytes: u64) {
    (*(ud.cast::<FsUd>())).rx_bytes.store(bytes, Ordering::Relaxed);
}

/// 发送进度共享态（progress 泵 → 累计字节）
static SEND_BYTES: AtomicU64 = AtomicU64::new(0);

unsafe extern "C" fn send_progress(_ud: *mut c_void, bytes: u64) {
    SEND_BYTES.store(bytes, Ordering::Relaxed);
}

/// 块流回环：B 发送 700KiB（重放流从头喂块）→ A converter 承接 recv_file →
/// recv_read 弹块比对 → 双端 job_wait → BEGIN 比对 → 进度泵断言
#[test]
fn blockstream_file_loopback() {
    const TOTAL: usize = 700 * 1024;
    const CHUNK: usize = 64 * 1024;
    let dir = temp_dir("fs");
    // A：非内建注册表 + fs converter（open_fn-only = 流模式，io 整体入表供承接）
    let mut reg = 0u64;
    expect_ok(unsafe { ffi_registry_new(0, &mut reg) }, "ffi_registry_new");
    let fs_cbs = ConverterCbs { open_fn: Some(fs_open), data_fn: None, close_fn: None };
    let proto = cs("/peercap/fs/1.0.0");
    let (job_tx, job_rx) = mpsc::channel();
    let shared = Box::into_raw(Box::new(FsUd { job_tx, rx_bytes: AtomicU64::new(0) }));
    expect_ok(unsafe { ffi_registry_register_converter(reg, proto.as_ptr(), fs_cbs, shared.cast()) }, "register fs converter");
    let a = new_node(&dir, "a", next_port(), next_port(), reg);

    let plaintext = issue_token(a, "fs");
    let (a_peer, a_addr) = wait_listen(a);
    let b = new_node(&dir, "b", 0, 0, 0);
    let dial_addr = pair_up(b, &a_peer, &a_addr, &plaintext);

    // 发起发送（open_tunnel + send_file 后台任务；重放流技巧）→ 等 A 侧承接 job
    let begin = cs(&json!({ "job_id": "it-job-1", "path": "test.bin", "total_len": TOTAL }).to_string());
    let mut job_b = 0u64;
    let (addr_c, target_c) = (cs(&dial_addr), cs("test.bin"));
    expect_ok(unsafe {
        ffi_blockstream_send(b, addr_c.as_ptr(), proto.as_ptr(), target_c.as_ptr(), TUNNEL_MS,
                             begin.as_ptr(), Some(send_progress), std::ptr::null_mut(), &mut job_b)
    }, "ffi_blockstream_send");
    let job_a = job_rx.recv_timeout(EV_TIMEOUT).expect("A 侧承接 job 句柄");

    // 从头喂满 total_len（64KiB 分块，模 251 填充；管道满时 send_file 消费背压消化）
    let mut block = vec![0u8; CHUNK];
    let mut fed = 0usize;
    while fed < TOTAL {
        let n = (TOTAL - fed).min(CHUNK);
        for (j, byte) in block[..n].iter_mut().enumerate() {
            *byte = ((fed + j) % 251) as u8;
        }
        expect_ok(unsafe { ffi_blockstream_send_chunk(job_b, block.as_ptr(), n as u32) }, "send_chunk");
        fed += n;
    }
    expect_ok(unsafe { ffi_blockstream_send_end(job_b) }, "send_end");

    // 弹块至 EOF（缓冲复用；0 长度 = recv_file 写毕关端，即传输完成）
    let mut received = Vec::with_capacity(TOTAL);
    let mut rbuf = vec![0u8; CHUNK];
    loop {
        let mut n = 0u32;
        expect_ok(unsafe { ffi_blockstream_recv_read(job_a, rbuf.as_mut_ptr(), rbuf.len() as u32, &mut n) }, "recv_read");
        if n == 0 {
            break;
        }
        received.extend_from_slice(&rbuf[..n as usize]);
    }
    assert_eq!(received.len(), TOTAL, "接收总长不符");
    assert!(
        received.iter().enumerate().all(|(i, byte)| *byte == (i % 251) as u8),
        "接收内容与喂入填充（模 251）不符"
    );

    // 双端任务收尾 + BEGIN 信息比对 + 进度泵断言（send=已发 / recv=已收 ≥ total）
    expect_ok(unsafe { ffi_blockstream_job_wait(job_a, 10_000) }, "job_wait A");
    expect_ok(unsafe { ffi_blockstream_job_wait(job_b, 10_000) }, "job_wait B");
    let mut info_buf = vec![0u8; 4096];
    expect_ok(unsafe { ffi_blockstream_job_info(job_a, info_buf.as_mut_ptr().cast(), info_buf.len()) }, "job_info");
    let v: Value = serde_json::from_str(&read_out(&info_buf)).expect("BEGIN JSON 解析");
    assert_eq!(
        (v["job_id"].as_str(), v["path"].as_str(), v["total_len"].as_u64()),
        (Some("it-job-1"), Some("test.bin"), Some(TOTAL as u64)),
        "BEGIN 信息不符"
    );
    // 进度泵 250ms 周期推送：job_wait 完成时最后一帧可能未推，轮询等待达标（3s 上限）
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let sent = SEND_BYTES.load(Ordering::Relaxed);
        let recvd = unsafe { (*shared).rx_bytes.load(Ordering::Relaxed) };
        if sent >= TOTAL as u64 && recvd >= TOTAL as u64 {
            break;
        }
        assert!(Instant::now() < deadline, "进度未达 total: sent={sent} recv={recvd}");
        std::thread::sleep(Duration::from_millis(50));
    }

    // 清理：job 轻句柄 + ud 回收 + 节点停机
    expect_ok(unsafe { ffi_handle_free(job_a) }, "free job_a");
    expect_ok(unsafe { ffi_handle_free(job_b) }, "free job_b");
    drop(unsafe { Box::from_raw(shared) });
    expect_ok(unsafe { ffi_node_shutdown(b) }, "shutdown b");
    expect_ok(unsafe { ffi_node_shutdown(a) }, "shutdown a");
}

// ---------- 测试 4：cast 共享面回环 ----------

/// cast 观众事件（CastEvent 投影）
#[derive(Debug)]
enum CastEv {
    Frame { stream: u32, seq: u32, ts_ms: u32, payload: Vec<u8> },
    Tier(u32),
    Closed,
}

/// 视频帧回调（12B 头已解析投影；payload 拷贝后投递）
unsafe extern "C" fn watch_frame(ud: *mut c_void, stream: u32, seq: u32, ts_ms: u32, data: *const u8, len: u32) {
    let tx = &*(ud.cast::<mpsc::Sender<CastEv>>());
    let payload = std::slice::from_raw_parts(data, len as usize).to_vec();
    let _ = tx.send(CastEv::Frame { stream, seq, ts_ms, payload });
}

unsafe extern "C" fn watch_tier(ud: *mut c_void, tier: u32) {
    let tx = &*(ud.cast::<mpsc::Sender<CastEv>>());
    let _ = tx.send(CastEv::Tier(tier));
}

unsafe extern "C" fn watch_closed(ud: *mut c_void) {
    let tx = &*(ud.cast::<mpsc::Sender<CastEv>>());
    let _ = tx.send(CastEv::Closed);
}

/// cast 回环：B 观众注册（watch + 反馈槽）→ A 拨入推流（watch 信封 + 3 帧 + tier）→
/// 帧回调 / 档位 / 反馈帧回程（500ms 周期）/ 主动关闭 Closed
#[test]
fn cast_loopback() {
    let dir = temp_dir("cast");
    // B：非内建注册表 + cast converter（hub 绑定）→ 监听方节点
    let mut reg = 0u64;
    expect_ok(unsafe { ffi_registry_new(0, &mut reg) }, "ffi_registry_new");
    let mut hub = 0u64;
    expect_ok(unsafe { ffi_cast_hub_new(&mut hub) }, "ffi_cast_hub_new");
    expect_ok(unsafe { ffi_registry_register_cast(reg, hub) }, "register_cast");
    let b = new_node(&dir, "b", next_port(), next_port(), reg);

    let plaintext = issue_token(b, "cast");
    let (b_peer, b_addr) = wait_listen(b);

    // B 观众注册（provider 拨入前）+ 反馈槽更新（rtt=7 应随首条反馈帧回程）
    let (ctx_tx, ctx_rx) = mpsc::channel();
    let watch_ud = Box::into_raw(Box::new(ctx_tx)).cast::<c_void>();
    let mut slot = 0u64;
    let watch_cbs = CastWatchCbs {
        frame_fn: Some(watch_frame), tier_fn: Some(watch_tier), closed_fn: Some(watch_closed),
    };
    let channel = cs("screen");
    expect_ok(unsafe { ffi_cast_watch(hub, channel.as_ptr(), watch_cbs, watch_ud, &mut slot) }, "ffi_cast_watch");
    expect_ok(unsafe { ffi_cast_feedback_update(slot, 7, 0, 0, 0) }, "feedback_update");

    // A：拨入方（无监听；provider 推流侧）
    let a = new_node(&dir, "a", 0, 0, 0);
    let dial_addr = pair_up(a, &b_peer, &b_addr, &plaintext);

    // A 打开 cast 隧道（泵模式收反馈帧）→ 第二帧 META 角色信封
    // （cast.rs 口径：op=watch = 拨入方为 provider 推流给对端 viewer）
    let (fb_ud, fb_rx) = sess_ud();
    let mut session = 0u64;
    let (addr_c, proto_c, target_c) = (cs(&dial_addr), cs("/peercap/cast/1.0.0"), cs("screen"));
    expect_ok(unsafe {
        ffi_open_tunnel(a, addr_c.as_ptr(), proto_c.as_ptr(), target_c.as_ptr(), TUNNEL_MS,
                        SessionDataCbs { data_fn: Some(sess_data), close_fn: Some(sess_close) }, fb_ud, &mut session)
    }, "ffi_open_tunnel cast");
    let op = cs(r#"{"op":"watch"}"#);
    expect_ok(unsafe { ffi_session_write(session, KIND_META, 0, op.as_ptr().cast::<u8>(), op.as_bytes().len() as u32) }, "watch 信封");
    // 等 viewer 主循环进位（cast.rs 测试 WAIT_MS=100 口径，防推帧竞态丢失）
    std::thread::sleep(Duration::from_millis(200));

    // 推 3 个 DATA 帧（12B 帧头 [stream u32][seq u32][ts_ms u32] LE + 裸载荷）+ 档位 META
    for seq in 0..3u32 {
        let mut payload = Vec::with_capacity(12 + 7);
        payload.extend_from_slice(&0u32.to_le_bytes());
        payload.extend_from_slice(&seq.to_le_bytes());
        payload.extend_from_slice(&(1000 + seq).to_le_bytes());
        payload.extend_from_slice(format!("frame-{seq}").as_bytes());
        expect_ok(unsafe { ffi_session_write(session, KIND_DATA, 0, payload.as_ptr(), payload.len() as u32) }, "cast 帧");
    }
    let tier = cs(r#"{"tier":2}"#);
    expect_ok(unsafe { ffi_session_write(session, KIND_META, 0, tier.as_ptr().cast::<u8>(), tier.as_bytes().len() as u32) }, "tier 信封");

    // B 断言：3 帧有序到达（stream=0 / seq=0..2）+ payload + 档位
    for seq in 0..3u32 {
        match recv_ev(&ctx_rx, "cast 帧") {
            CastEv::Frame { stream, seq: q, ts_ms, payload } => {
                assert_eq!((stream, q, ts_ms), (0, seq, 1000 + seq), "帧头投影不符");
                assert_eq!(payload, format!("frame-{seq}").as_bytes(), "帧载荷不符");
            }
            other => panic!("期待 cast 帧，实际 {other:?}"),
        }
    }
    match recv_ev(&ctx_rx, "tier") {
        CastEv::Tier(t) => assert_eq!(t, 2, "档位不符"),
        other => panic!("期待 Tier，实际 {other:?}"),
    }

    // A 断言：观众反馈帧（16B 定长 DATA，500ms 周期）携带 slot 最新值 rtt=7
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut got_fb = false;
    while Instant::now() < deadline {
        match fb_rx.recv_timeout(deadline - Instant::now()) {
            Ok(SessEv::Frame { kind: KIND_DATA, payload, .. }) if payload.len() == 16 => {
                assert_eq!(u32::from_le_bytes(payload[0..4].try_into().unwrap()), 7, "反馈 rtt 应为 slot 最新值");
                got_fb = true;
                break;
            }
            Ok(_) => continue, // 周期内其他帧（理论上无）跳过继续等
            Err(e) => panic!("反馈帧等待失败: {e}"),
        }
    }
    assert!(got_fb, "3s 内未收到 16B 反馈帧");

    // A 主动关闭 → B 收 CLOSE → Closed 事件；A 泵停收尾
    let reason = cs("viewer done");
    expect_ok(unsafe { ffi_session_close(session, reason.as_ptr()) }, "session_close");
    match recv_ev(&ctx_rx, "Closed") {
        CastEv::Closed => {}
        other => panic!("期待 Closed，实际 {other:?}"),
    }

    // 清理：hub/slot 轻句柄 + ud 回收 + 节点停机
    expect_ok(unsafe { ffi_handle_free(hub) }, "free hub");
    expect_ok(unsafe { ffi_handle_free(slot) }, "free slot");
    drop(unsafe { Box::from_raw(watch_ud.cast::<mpsc::Sender<CastEv>>()) });
    drop(unsafe { Box::from_raw(fb_ud.cast::<mpsc::Sender<SessEv>>()) });
    expect_ok(unsafe { ffi_node_shutdown(a) }, "shutdown a");
    expect_ok(unsafe { ffi_node_shutdown(b) }, "shutdown b");
}
